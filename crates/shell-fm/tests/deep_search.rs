#![cfg(feature = "fm")]
//! Independent portable filesystem/worker regressions. All files are created
//! inside private temporary fixtures; no system directories or real shell.
use shell_fm::{
    model::Kind,
    search::{self, SearchHit, SearchLimits, SearchPoll, SearchSummary, SearchTask, StopReason},
};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let base = std::env::temp_dir();
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("lite-search-test-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    #[cfg(unix)]
                    let path = fs::canonicalize(path).unwrap();
                    return Self(path);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("temp fixture unavailable: {e}"),
            }
        }
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn file(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn dir(&self, relative: &str) {
        fs::create_dir_all(self.0.join(relative)).unwrap();
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        // Remove only our uniquely created fixture. remove_dir_all does not
        // traverse directory symlinks.
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn logical_path_bytes(path: &Path) -> usize {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().count() * 2
    }
    #[cfg(not(windows))]
    {
        path.as_os_str().as_encoded_bytes().len()
    }
}
fn allow(_: &Path) -> io::Result<()> {
    // Engine still independently rejects symlinks/reparse points.
    Ok(())
}
fn deny_blocked(p: &Path) -> io::Result<()> {
    if p.components()
        .any(|c| c == Component::Normal(OsStr::new("blocked")))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fixture validator denied blocked subtree",
        ));
    }
    Ok(())
}
fn deny_root(_: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "fixture validator rejected root",
    ))
}
fn run(root: &Temp, query: &str, limits: SearchLimits) -> SearchPoll {
    search::scan(root.path(), query, limits, allow, &AtomicBool::new(false)).unwrap()
}
fn summary(p: &SearchPoll) -> &SearchSummary {
    p.done.as_ref().expect("synchronous scan has final summary")
}
fn rels(hits: &[SearchHit]) -> BTreeSet<PathBuf> {
    hits.iter().map(|h| h.relative_path.clone()).collect()
}
fn assert_relative_identity(root: &Temp, hits: &[SearchHit]) {
    let mut distinct = BTreeSet::new();
    for hit in hits {
        assert!(hit.relative_path.is_relative());
        assert!(hit
            .relative_path
            .components()
            .all(|c| matches!(c, Component::Normal(_))));
        assert!(distinct.insert(hit.relative_path.clone()));
        let full = root.path().join(&hit.relative_path);
        assert!(full.starts_with(root.path()));
        let metadata = fs::symlink_metadata(full).unwrap();
        assert!(!metadata.file_type().is_symlink());
        match hit.kind {
            Kind::File => {
                assert!(metadata.is_file());
                assert_eq!(hit.size, Some(metadata.len()));
            }
            Kind::Dir => assert!(metadata.is_dir()),
            Kind::Blocked => panic!("blocked entity emitted as searchable hit"),
        }
    }
}

#[test]
fn nested_unicode_name_matches_keep_exact_path_and_kind() {
    let t = Temp::new();
    t.file("Tầng một/Thư mục con/Nhật ký trạng thái.TXT", b"abc");
    t.file("Khác/TRẠNG THÁI.log", b"x");
    t.file("does-not-match.bin", b"x");
    let p = run(&t, "trẠng THÁI", SearchLimits::default());
    assert_eq!(summary(&p).reason, StopReason::Complete);
    assert_eq!(
        rels(&p.hits),
        BTreeSet::from([
            PathBuf::from("Tầng một/Thư mục con/Nhật ký trạng thái.TXT"),
            PathBuf::from("Khác/TRẠNG THÁI.log"),
        ])
    );
    assert_relative_identity(&t, &p.hits);
    assert_eq!(summary(&p).progress.matches, 2);
}

#[cfg(unix)]
#[test]
fn symlink_cycles_outside_targets_and_symlink_root_are_never_followed() {
    use std::os::unix::fs::symlink;
    let root = Temp::new();
    let outside = Temp::new();
    root.file("safe/needle.txt", b"allowed");
    outside.file("needle-outside.txt", b"forbidden");
    symlink(root.path(), root.path().join("safe/cycle")).unwrap();
    symlink(outside.path(), root.path().join("external")).unwrap();
    symlink(
        outside.path().join("needle-outside.txt"),
        root.path().join("needle-link.txt"),
    )
    .unwrap();
    let p = run(&root, "needle", SearchLimits::default());
    assert_eq!(
        rels(&p.hits),
        BTreeSet::from([PathBuf::from("safe/needle.txt")])
    );
    assert!(summary(&p).progress.skipped >= 3);
    assert_relative_identity(&root, &p.hits);
    // A known symlink root must be rejected BEFORE separate directory policy.
    fn must_not_validate_blocked(_: &Path) -> io::Result<()> {
        panic!("known symlink reached the external directory validator")
    }
    let alias = outside.path().join("alias");
    symlink(root.path(), &alias).unwrap();
    let denied = search::scan(
        &alias,
        "needle",
        SearchLimits::default(),
        must_not_validate_blocked,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(denied.hits.is_empty());
    assert_eq!(summary(&denied).reason, StopReason::RootRejected);
}

#[test]
fn supplied_local_policy_is_applied_to_children_and_root() {
    let t = Temp::new();
    t.file("allowed/needle.txt", b"ok");
    t.file("blocked/more/needle.txt", b"deny");
    let p = search::scan(
        t.path(),
        "needle",
        SearchLimits::default(),
        deny_blocked,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        rels(&p.hits),
        BTreeSet::from([PathBuf::from("allowed/needle.txt")])
    );
    assert!(summary(&p).progress.skipped + summary(&p).progress.errors >= 1);
    let denied = search::scan(
        t.path(),
        "needle",
        SearchLimits::default(),
        deny_root,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(summary(&denied).reason, StopReason::RootRejected);
    assert!(denied.hits.is_empty());
}

#[test]
fn visited_result_depth_and_queue_limits_bound_traversal() {
    let t = Temp::new();
    for i in 0..24 {
        t.file(&format!("needle-{i:02}.txt"), b"x");
    }
    t.file("level1/level2/needle-deep.txt", b"x");
    let p = run(
        &t,
        "needle",
        SearchLimits {
            max_results: 3,
            ..SearchLimits::default()
        },
    );
    assert_eq!(p.hits.len(), 3);
    assert!(summary(&p).limits_hit.results);
    assert_eq!(summary(&p).reason, StopReason::Limited);

    let p = run(
        &t,
        "needle",
        SearchLimits {
            max_visited: 5,
            ..SearchLimits::default()
        },
    );
    assert!(summary(&p).progress.visited <= 5);
    assert!(summary(&p).limits_hit.visited);
    assert!(p.hits.len() <= 5);

    let p = run(
        &t,
        "needle",
        SearchLimits {
            max_depth: 0,
            ..SearchLimits::default()
        },
    );
    assert!(!rels(&p.hits).contains(&PathBuf::from("level1/level2/needle-deep.txt")));
    assert!(summary(&p).limits_hit.depth);

    // BFS queue cap is not the old open-iterator depth cap. A single
    // pending directory is allowed even down a chain; sibling admission
    // is tested separately below without assuming ReadDir enumeration order.
    let p = run(
        &t,
        "needle",
        SearchLimits {
            max_stack: 1,
            ..SearchLimits::default()
        },
    );
    assert!(rels(&p.hits).contains(&PathBuf::from("level1/level2/needle-deep.txt")));
    assert!(!summary(&p).limits_hit.stack);
}

#[test]
fn shallow_user_folder_is_found_before_a_large_deeper_branch_exhausts_visits() {
    let t = Temp::new();
    // A small C:-like *temporary fixture*, not the real drive root. Thus the
    // system-folder skip policy is intentionally not active in this test:
    // shallow success requires the breadth-first order, not simply pruning.
    t.dir("Users/Asus/AppData");
    for i in 0..3500 {
        t.file(&format!("Windows/WinSxS/deep-{i:04}.dat"), b"");
    }
    let p = run(
        &t,
        "asus",
        SearchLimits {
            max_visited: 64,
            ..SearchLimits::default()
        },
    );
    assert!(rels(&p.hits).contains(&PathBuf::from("Users").join("Asus")));
    assert_eq!(summary(&p).progress.policy_skipped, 0);
    assert!(summary(&p).limits_hit.visited);
    assert_eq!(summary(&p).reason, StopReason::Limited);
    assert!(summary(&p).progress.visited <= 64);
    assert_relative_identity(&t, &p.hits);
}
#[test]
fn discovery_depth_never_decreases_across_sibling_branches() {
    let t = Temp::new();
    t.file("needle-root.txt", b"");
    t.file("needle-a/needle-middle/needle-leaf.txt", b"a");
    t.file("needle-b/needle-leaf.txt", b"b");
    t.file("needle-c/unmatched/needle-leaf.txt", b"c");
    let p = run(&t, "needle", SearchLimits::default());
    assert_eq!(summary(&p).reason, StopReason::Complete);
    assert_eq!(p.hits.len(), 8);
    let levels = p
        .hits
        .iter()
        .map(|h| h.relative_path.components().count())
        .collect::<Vec<_>>();
    assert!(
        levels.windows(2).all(|w| w[0] <= w[1]),
        "not breadth-first: {levels:?}"
    );
    assert_relative_identity(&t, &p.hits);
}
#[test]
fn pending_queue_cap_does_not_hide_already_enumerated_shallow_matches() {
    let t = Temp::new();
    for n in ["needle-a", "needle-b", "needle-c"] {
        t.file(&format!("{n}/nested-needle.txt"), b"x");
    }
    t.file("needle-root.txt", b"");
    let p = run(
        &t,
        "needle",
        SearchLimits {
            max_stack: 1,
            ..SearchLimits::default()
        },
    );
    let names = rels(&p.hits);
    for n in ["needle-a", "needle-b", "needle-c", "needle-root.txt"] {
        assert!(
            names.contains(&PathBuf::from(n)),
            "missing shallow result {n}"
        );
    }
    assert_eq!(
        p.hits
            .iter()
            .filter(|h| h.relative_path.components().count() == 2)
            .count(),
        1
    );
    assert!(summary(&p).limits_hit.stack);
    assert_eq!(summary(&p).reason, StopReason::Limited);
    assert!(summary(&p).progress.skipped >= 2);
    assert_relative_identity(&t, &p.hits);
}
#[test]
fn exact_drive_root_pruning_policy_can_be_checked_without_scanning_real_root() {
    let exact = [
        PathBuf::from("$rECYCLE.Bin"),
        PathBuf::from("System Volume Information"),
        PathBuf::from("windows").join("WINSXS"),
        PathBuf::from("Windows").join("Installer"),
        PathBuf::from("Windows").join("SoftwareDistribution"),
    ];
    for relative in exact {
        assert!(search::root_policy_skip(true, &relative), "{relative:?}");
        assert!(
            !search::root_policy_skip(false, &relative),
            "explicit folder scope must not auto-prune: {relative:?}"
        );
    }
    for relative in [
        PathBuf::from("Users"),
        PathBuf::from("Users").join("Asus"),
        PathBuf::from("MyWindows").join("WinSxS"),
        PathBuf::from("Windows").join("WinSxS-copy"),
        PathBuf::from("custom").join("$Recycle.Bin"),
        PathBuf::from("Windows").join("System32"),
    ] {
        assert!(
            !search::root_policy_skip(true, &relative),
            "unexpected prune: {relative:?}"
        );
    }
}

#[test]
fn individual_and_total_path_byte_limits_are_enforced() {
    let t = Temp::new();
    t.file("needle-short.txt", b"x");
    // Both a plausible normal path and a deliberately overlong path. Each
    // component stays within common filesystem component limits.
    let long = format!("{}/{}/needle-long.txt", "a".repeat(170), "b".repeat(170));
    t.file(&long, b"x");
    let max_path = logical_path_bytes(t.path()) + 128;
    let p = run(
        &t,
        "needle",
        SearchLimits {
            max_path_bytes: max_path,
            ..SearchLimits::default()
        },
    );
    assert!(rels(&p.hits).contains(&PathBuf::from("needle-short.txt")));
    assert!(!rels(&p.hits).contains(&PathBuf::from(long)));
    assert!(summary(&p).limits_hit.path_bytes);

    for i in 0..30 {
        t.file(&format!("needle-result-path-{i:03}.txt"), b"x");
    }
    // Keep caps above the fixture root itself on long TEMP paths.
    let cap = logical_path_bytes(t.path()) * 2 + 256;
    let p = run(
        &t,
        "needle",
        SearchLimits {
            max_path_bytes: cap,
            max_total_path_bytes: cap,
            ..SearchLimits::default()
        },
    );
    let bytes: usize = p
        .hits
        .iter()
        .map(|h| logical_path_bytes(&h.relative_path))
        .sum();
    assert!(bytes <= cap);
    assert!(summary(&p).limits_hit.total_path_bytes);
}

#[test]
fn pre_cancelled_scan_emits_no_hits() {
    let t = Temp::new();
    t.file("needle.txt", b"x");
    let p = search::scan(
        t.path(),
        "needle",
        SearchLimits::default(),
        allow,
        &AtomicBool::new(true),
    )
    .unwrap();
    assert!(p.hits.is_empty());
    assert_eq!(summary(&p).reason, StopReason::Cancelled);
}

#[test]
fn empty_or_whitespace_query_is_rejected_before_scan() {
    let t = Temp::new();
    for query in ["", " \t"] {
        assert!(search::scan(
            t.path(),
            query,
            SearchLimits::default(),
            allow,
            &AtomicBool::new(false)
        )
        .is_err());
    }
}

// Single-worker permit is process-wide. Serialize async-only integration
// tests while leaving pure synchronous tests parallel.
static ASYNC_TEST: Mutex<()> = Mutex::new(());
static ENTERED: AtomicBool = AtomicBool::new(false);
static RELEASE: AtomicBool = AtomicBool::new(false);
struct ReleaseOnDrop;
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        RELEASE.store(true, Ordering::Release);
    }
}
fn held_validator(p: &Path) -> io::Result<()> {
    // Hold only a child-directory check, not root preflight. Model a slow
    // local filesystem without touching system paths or hanging indefinitely.
    if p.file_name() == Some(OsStr::new("gate")) {
        ENTERED.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(4);
        while !RELEASE.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}
fn wait_entered() {
    let until = Instant::now() + Duration::from_secs(2);
    while !ENTERED.load(Ordering::Acquire) {
        assert!(
            Instant::now() < until,
            "worker never validated child fixture"
        );
        thread::sleep(Duration::from_millis(5));
    }
}
fn drain(task: &SearchTask, generation: u64) -> (Vec<SearchHit>, SearchSummary) {
    let until = Instant::now() + Duration::from_secs(4);
    let mut hits = Vec::new();
    loop {
        assert!(Instant::now() < until, "worker did not retire");
        if let Some(p) = task.poll() {
            assert_eq!(p.generation, generation);
            hits.extend(p.hits);
            if let Some(done) = p.done {
                return (hits, done);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
}
fn start_retry(generation: u64, root: &Temp, query: &str, limits: SearchLimits) -> SearchTask {
    start_retry_with(generation, root, query, limits, allow)
}
fn start_retry_with(
    generation: u64,
    root: &Temp,
    query: &str,
    limits: SearchLimits,
    validator: search::PathValidator,
) -> SearchTask {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        match search::start(
            generation,
            root.path().to_owned(),
            query.to_owned(),
            limits,
            validator,
        ) {
            Ok(task) => return task,
            Err(e) => {
                assert_eq!(
                    e.kind(),
                    io::ErrorKind::WouldBlock,
                    "unexpected worker start error: {e}"
                );
                assert!(Instant::now() < until, "worker permit never released: {e}");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[test]
fn cancel_retiring_worker_rejects_new_generation_then_releases_permit() {
    let _lock = ASYNC_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let _release = ReleaseOnDrop;
    ENTERED.store(false, Ordering::Release);
    RELEASE.store(false, Ordering::Release);
    let old_root = Temp::new();
    let fresh_root = Temp::new();
    old_root.dir("gate");
    old_root.file("gate/old-needle.txt", b"old");
    fresh_root.file("fresh-needle.txt", b"new");
    let old = start_retry_with(
        100,
        &old_root,
        "needle",
        SearchLimits::default(),
        held_validator,
    );
    assert_eq!(old.generation(), 100);
    wait_entered();
    old.cancel();
    // Cancel doesn't falsely free the single-worker permit while blocked I/O
    // is still unwinding. Rapid subsequent query starts fail Busy.
    for generation in 101..106 {
        assert!(search::start(
            generation,
            fresh_root.path().to_owned(),
            "needle".into(),
            SearchLimits::default(),
            allow,
        )
        .is_err());
    }
    RELEASE.store(true, Ordering::Release);
    let (_, finished) = drain(&old, 100);
    assert_eq!(finished.reason, StopReason::Cancelled);
    drop(old);
    let fresh = start_retry(106, &fresh_root, "needle", SearchLimits::default());
    let (hits, done) = drain(&fresh, 106);
    assert_eq!(done.reason, StopReason::Complete);
    assert_eq!(
        rels(&hits),
        BTreeSet::from([PathBuf::from("fresh-needle.txt")])
    );
    assert_relative_identity(&fresh_root, &hits);
}

#[test]
fn drop_does_not_join_worker_and_mailbox_results_remain_bounded() {
    let _lock = ASYNC_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let _release = ReleaseOnDrop;
    ENTERED.store(false, Ordering::Release);
    RELEASE.store(false, Ordering::Release);
    let root = Temp::new();
    root.dir("gate");
    let old = start_retry_with(
        200,
        &root,
        "needle",
        SearchLimits::default(),
        held_validator,
    );
    wait_entered();
    let now = Instant::now();
    drop(old);
    assert!(
        now.elapsed() < Duration::from_secs(1),
        "dropping task blocked on worker join"
    );
    assert!(search::start(
        201,
        root.path().to_owned(),
        "needle".into(),
        SearchLimits::default(),
        allow,
    )
    .is_err());
    RELEASE.store(true, Ordering::Release);
    for i in 0..80 {
        root.file(&format!("needle-{i:03}.txt"), b"x");
    }
    let fast = start_retry(
        202,
        &root,
        "needle",
        SearchLimits {
            max_results: 7,
            ..SearchLimits::default()
        },
    );
    // Deliberately leave mailbox unpolled briefly, then drain. Results still
    // belong to exact generation and never exceed the configured cap.
    thread::sleep(Duration::from_millis(50));
    let (hits, done) = drain(&fast, 202);
    assert_eq!(hits.len(), 7);
    assert!(done.limits_hit.results);
    assert_relative_identity(&root, &hits);
}

// The gate is reached only when the worker begins opening a queued nested
// directory. BFS has already enumerated the entire root, regardless of its
// filesystem-specific sibling order. No elapsed-time performance claim:
// the gate establishes a causal before-completion observation.
fn stream_validator(p: &Path) -> io::Result<()> {
    if p.file_name() == Some(OsStr::new("hold")) {
        ENTERED.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(6);
        while !RELEASE.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}
#[test]
fn a_shallow_hit_is_pollable_while_next_directory_validation_is_blocked() {
    let _lock = ASYNC_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let _release = ReleaseOnDrop;
    ENTERED.store(false, Ordering::Release);
    RELEASE.store(false, Ordering::Release);
    let root = Temp::new();
    root.file("shallow-needle.txt", b"shallow");
    root.file("gate/hold/deep-needle.txt", b"deep");
    let task = start_retry_with(
        300,
        &root,
        "needle",
        SearchLimits::default(),
        stream_validator,
    );
    wait_entered();
    let until = Instant::now() + Duration::from_secs(2);
    let mut streamed = Vec::new();
    while !rels(&streamed).contains(&PathBuf::from("shallow-needle.txt")) {
        assert!(
            Instant::now() < until,
            "shallow result not published before blocked directory"
        );
        assert!(
            !task.is_finished(),
            "the test gate did not keep the scan incomplete"
        );
        if let Some(p) = task.poll() {
            assert_eq!(p.generation, 300);
            assert!(
                p.done.is_none(),
                "final report published before gate release"
            );
            streamed.extend(p.hits);
        }
        thread::yield_now();
    }
    assert!(!rels(&streamed).contains(&PathBuf::from("gate").join("hold").join("deep-needle.txt")));
    RELEASE.store(true, Ordering::Release);
    let (rest, done) = drain(&task, 300);
    streamed.extend(rest);
    assert_eq!(done.reason, StopReason::Complete);
    assert_eq!(
        rels(&streamed),
        BTreeSet::from([
            PathBuf::from("shallow-needle.txt"),
            PathBuf::from("gate").join("hold").join("deep-needle.txt")
        ])
    );
    assert_relative_identity(&root, &streamed);
}
