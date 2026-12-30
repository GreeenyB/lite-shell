//! Explicit, bounded, filename-only deep search. Native UI uses start() and
//! never joins a worker. No indexer, service, content reads, or network walk.
use crate::model::{ordinary, Kind};
use std::{
    fmt,
    fs::{self, Metadata, ReadDir},
    io,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, TryLockError,
    },
    thread::{self, JoinHandle},
    time::SystemTime,
};

const MAX_QUERY_BYTES: usize = 1024;
const MAX_DEPTH: usize = 32;
const MAX_VISITED: usize = 100_000;
const MAX_RESULTS: usize = 2000;
const MAX_PATH_BYTES: usize = 4096;
const MAX_TOTAL_PATH_BYTES: usize = 4 * 1024 * 1024;
const MAX_STACK: usize = 64;

pub type PathValidator = fn(&Path) -> io::Result<()>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchLimits {
    /// Maximum directory depth beneath the chosen root; zero scans its immediate children.
    pub max_depth: usize,
    pub max_visited: usize,
    pub max_results: usize,
    /// Logical bytes in an individual absolute or relative OS path.
    pub max_path_bytes: usize,
    /// Cumulative admitted result-path bytes plus logical root/stack/current path bytes.
    /// This is not a measurement of process memory.
    pub max_total_path_bytes: usize,
    /// Number of simultaneously open directory iterators, including the root.
    pub max_stack: usize,
}
impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            max_depth: 16,
            max_visited: 50_000,
            max_results: 500,
            max_path_bytes: 4096,
            max_total_path_bytes: 2 * 1024 * 1024,
            max_stack: 64,
        }
    }
}
impl SearchLimits {
    fn validate(self) -> io::Result<()> {
        if self.max_depth > MAX_DEPTH
            || !(1..=MAX_VISITED).contains(&self.max_visited)
            || !(1..=MAX_RESULTS).contains(&self.max_results)
            || !(1..=MAX_PATH_BYTES).contains(&self.max_path_bytes)
            || !(1..=MAX_TOTAL_PATH_BYTES).contains(&self.max_total_path_bytes)
            || !(1..=MAX_STACK).contains(&self.max_stack)
        {
            return Err(invalid("Deep search limits are out of bounds."));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LimitFlags {
    pub depth: bool,
    pub visited: bool,
    pub results: bool,
    pub path_bytes: bool,
    pub total_path_bytes: bool,
    pub stack: bool,
}
impl LimitFlags {
    pub fn any(self) -> bool {
        self.depth
            || self.visited
            || self.results
            || self.path_bytes
            || self.total_path_bytes
            || self.stack
    }
    /// Reports every cap encountered, including caps on subtrees skipped before descent.
    pub fn description(self) -> String {
        [
            (self.depth, "depth"),
            (self.visited, "visited entries"),
            (self.results, "results"),
            (self.path_bytes, "individual path bytes"),
            (self.total_path_bytes, "total path bytes"),
            (self.stack, "open directories"),
        ]
        .into_iter()
        .filter_map(|(hit, name)| hit.then_some(name))
        .collect::<Vec<_>>()
        .join(", ")
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchProgress {
    /// Every yielded DirEntry, including failed-to-read and skipped entries.
    pub visited: u64,
    /// Number of admitted matching results (not an estimate of remaining matches).
    pub matches: u64,
    /// Entries or subtrees skipped by policy, errors, or limits.
    pub skipped: u64,
    /// Failed validation/metadata/directory operations; a subset of skips except root errors.
    pub errors: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Complete,
    Cancelled,
    Limited,
    RootRejected,
    IoError,
    WorkerFailed,
}
impl StopReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Complete => "Finished",
            Self::Cancelled => "Cancelled",
            Self::Limited => "Limited",
            Self::RootRejected => "Root rejected",
            Self::IoError => "I/O error",
            Self::WorkerFailed => "Worker failed",
        }
    }
}
impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSummary {
    pub progress: SearchProgress,
    pub reason: StopReason,
    pub limits_hit: LimitFlags,
    pub error: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// Exact relative OS path; never assembled from the lossy display label.
    pub relative_path: PathBuf,
    pub kind: Kind,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPoll {
    pub generation: u64,
    /// Newly admitted hits, moved out of the mailbox once per poll.
    pub hits: Vec<SearchHit>,
    pub progress: SearchProgress,
    /// Remains available after completion; GUI ignores stale generations.
    pub done: Option<SearchSummary>,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
#[cfg(windows)]
fn path_bytes(path: &Path) -> usize {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().count().saturating_mul(2)
}
#[cfg(unix)]
fn path_bytes(path: &Path) -> usize {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().len()
}
#[cfg(not(any(windows, unix)))]
fn path_bytes(path: &Path) -> usize {
    path.as_os_str().to_string_lossy().len().saturating_mul(4)
}
fn exceeds(cap: usize, parts: &[usize]) -> bool {
    parts
        .iter()
        .try_fold(0usize, |sum, n| sum.checked_add(*n))
        .is_none_or(|sum| sum > cap)
}
fn validate_lexical_root(root: &Path) -> io::Result<()> {
    if !root.is_absolute() {
        return Err(invalid("Deep search requires an absolute local directory."));
    }
    #[cfg(windows)]
    {
        use crate::model::{directory_form, DirectoryForm};
        if directory_form(root.as_os_str()).ok() != Some(DirectoryForm::DriveAbsolute) {
            return Err(invalid(
                "UNC/device/relative search roots are not accepted.",
            ));
        }
        if !matches!(root.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(v) if v.is_ascii_alphabetic()))
        {
            return Err(invalid(
                "Only ordinary local drive-letter paths are accepted.",
            ));
        }
    }
    for part in root.components() {
        match part {
            Component::Normal(name) if ordinary(name) => {}
            Component::RootDir => {}
            #[cfg(windows)]
            Component::Prefix(p) if matches!(p.kind(), std::path::Prefix::Disk(_)) => {}
            _ => return Err(invalid("Invalid or reserved search-root component.")),
        }
    }
    // Windows drive roots are permitted ONLY through the explicit, nonempty
    // request with the same finite limits and native local-volume policy.
    // The non-Windows test/helper path never walks the host filesystem root.
    #[cfg(not(windows))]
    if !root.components().any(|p| matches!(p, Component::Normal(_))) {
        return Err(invalid(
            "The portable search helper does not scan the host root.",
        ));
    }
    Ok(())
}
/// Actual drive-type check is performed only by the worker, before metadata.
fn validate_local_volume(root: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        // Reject network/unknown/optical volumes before the caller validator
        // or any metadata operation. This is independent of the GUI guard.
        use std::path::Prefix;
        let letter = match root.components().next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(v) if v.is_ascii_alphabetic() => v,
                _ => {
                    return Err(invalid(
                        "Only ordinary local drive-letter paths are accepted.",
                    ))
                }
            },
            _ => return Err(invalid("A local drive-letter root is required.")),
        };
        let drive = [letter.to_ascii_uppercase() as u16, 58, 92, 0];
        let kind =
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(drive.as_ptr()) };
        if !matches!(kind, 2 | 3 | 6) {
            return Err(invalid("This drive type is not searched."));
        }
    }
    #[cfg(not(windows))]
    let _ = root;
    Ok(())
}
/// CPU-only request validation before starting a worker.
fn check_request(root: &Path, query: &str, limits: SearchLimits) -> io::Result<String> {
    limits.validate()?;
    if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES || query.contains('\0') {
        return Err(invalid(
            "Enter a nonempty search name of at most 1024 UTF-8 bytes.",
        ));
    }
    if path_bytes(root) > MAX_PATH_BYTES {
        return Err(invalid("Search root exceeds the hard path size cap."));
    }
    validate_lexical_root(root)?;
    let q = query.to_lowercase();
    if q.len() > MAX_QUERY_BYTES.saturating_mul(4) {
        return Err(invalid("Folded search text exceeds the supported size."));
    }
    Ok(q)
}
fn reparse_or_symlink(meta: &Metadata) -> bool {
    let link = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        link || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    link
}
/// Full-chain lstat before a directory is opened; never follow a known
/// symlink, junction or reparse point. The caller performs its own native
/// safety check first, including drive type and ordinary ancestors.
fn safe_directory(
    path: &Path,
    validator: PathValidator,
    cancel: &AtomicBool,
) -> io::Result<Metadata> {
    let check = || {
        if stopped(cancel) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Search cancelled.",
            ))
        } else {
            Ok(())
        }
    };
    check()?;
    validator(path)?;
    check()?;
    let mut here = PathBuf::new();
    let mut last = None;
    for part in path.components() {
        check()?;
        here.push(part.as_os_str());
        if matches!(part, Component::RootDir | Component::Normal(_)) {
            if let Component::Normal(name) = part {
                if !ordinary(name) {
                    return Err(invalid("Invalid directory component."));
                }
            }
            let md = fs::symlink_metadata(&here)?;
            if reparse_or_symlink(&md) {
                return Err(invalid("Symlink or reparse directory not followed."));
            }
            if !md.is_dir() {
                return Err(invalid("Search path is not a real directory."));
            }
            last = Some(md);
        }
    }
    last.ok_or_else(|| invalid("No local directory metadata."))
}
struct Frame {
    // ReadDir retains its own directory path/OS handle. Track its logical
    // absolute path bytes even though its internal allocation is OS-specific.
    iter: ReadDir,
    depth: usize,
    path_bytes: usize,
}
fn short_error(error: impl fmt::Display) -> String {
    error.to_string().chars().take(240).collect()
}
fn finish(
    progress: SearchProgress,
    reason: StopReason,
    limits_hit: LimitFlags,
    error: Option<String>,
) -> SearchSummary {
    SearchSummary {
        progress,
        reason,
        limits_hit,
        error,
    }
}
fn stopped(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Acquire)
}
fn skip(progress: &mut SearchProgress, error: bool) {
    progress.skipped += 1;
    if error {
        progress.errors += 1;
    }
}
fn run_scan(
    root: &Path,
    needle: &str,
    limits: SearchLimits,
    validator: PathValidator,
    cancel: &AtomicBool,
    mut publish: impl FnMut(Option<SearchHit>, SearchProgress),
) -> SearchSummary {
    let mut progress = SearchProgress::default();
    let mut flags = LimitFlags::default();
    if stopped(cancel) {
        return finish(progress, StopReason::Cancelled, flags, None);
    }
    let root_cost = path_bytes(root);
    if root_cost > limits.max_path_bytes {
        flags.path_bytes = true;
        return finish(progress, StopReason::Limited, flags, None);
    }
    if exceeds(limits.max_total_path_bytes, &[root_cost, root_cost]) {
        flags.total_path_bytes = true;
        return finish(progress, StopReason::Limited, flags, None);
    }
    if let Err(e) = validate_lexical_root(root)
        .and_then(|_| validate_local_volume(root))
        .and_then(|_| safe_directory(root, validator, cancel))
    {
        if stopped(cancel) {
            return finish(progress, StopReason::Cancelled, flags, None);
        }
        progress.errors += 1;
        return finish(
            progress,
            StopReason::RootRejected,
            flags,
            Some(short_error(e)),
        );
    }
    if stopped(cancel) {
        return finish(progress, StopReason::Cancelled, flags, None);
    }
    let first = match fs::read_dir(root) {
        Ok(iter) => iter,
        Err(e) => {
            if stopped(cancel) {
                return finish(progress, StopReason::Cancelled, flags, None);
            }
            progress.errors += 1;
            return finish(progress, StopReason::IoError, flags, Some(short_error(e)));
        }
    };
    let mut stack = vec![Frame {
        iter: first,
        depth: 0,
        path_bytes: root_cost,
    }];
    let mut stack_bytes = root_cost;
    let mut result_bytes = 0usize;

    // Iterative DFS retains at most one directory iterator per depth and
    // never collects a directory's entire children or follows links.
    while !stack.is_empty() {
        if stopped(cancel) {
            break;
        }
        if progress.visited >= limits.max_visited as u64 {
            // At the cap we deliberately do not fetch another entry just
            // to detect EOF. Completion cannot be guaranteed beyond it.
            flags.visited = true;
            break;
        }
        let (depth, next) = {
            let frame = stack.last_mut().expect("nonempty DFS stack");
            (frame.depth, frame.iter.next())
        };
        let Some(next) = next else {
            if let Some(frame) = stack.pop() {
                stack_bytes -= frame.path_bytes;
            }
            continue;
        };
        progress.visited += 1;
        if stopped(cancel) {
            publish(None, progress);
            break;
        }
        let entry = match next {
            Ok(entry) => entry,
            Err(_) => {
                skip(&mut progress, true);
                publish(None, progress);
                continue;
            }
        };
        let name = entry.file_name();
        if !ordinary(&name) {
            skip(&mut progress, false);
            publish(None, progress);
            continue;
        }
        let path = entry.path();
        let cost = path_bytes(&path);
        if cost > limits.max_path_bytes {
            flags.path_bytes = true;
            skip(&mut progress, false);
            publish(None, progress);
            continue;
        }
        if exceeds(
            limits.max_total_path_bytes,
            &[root_cost, stack_bytes, result_bytes, cost],
        ) {
            flags.total_path_bytes = true;
            skip(&mut progress, false);
            publish(None, progress);
            break;
        }
        if stopped(cancel) {
            publish(None, progress);
            break;
        }
        // Cheap final-component type check prevents contacting the caller
        // validator for a known symlink. DirEntry::file_type does not follow links.
        let ty = match entry.file_type() {
            Ok(ty) => ty,
            Err(_) => {
                skip(&mut progress, true);
                publish(None, progress);
                continue;
            }
        };
        if ty.is_symlink() {
            skip(&mut progress, false);
            publish(None, progress);
            continue;
        }
        if stopped(cancel) {
            publish(None, progress);
            break;
        }
        if validator(&path).is_err() {
            skip(&mut progress, true);
            publish(None, progress);
            continue;
        }
        if stopped(cancel) {
            publish(None, progress);
            break;
        }
        let md = match fs::symlink_metadata(&path) {
            Ok(md) => md,
            Err(_) => {
                skip(&mut progress, true);
                publish(None, progress);
                continue;
            }
        };
        if reparse_or_symlink(&md) || (!md.is_dir() && !md.is_file()) {
            skip(&mut progress, false);
            publish(None, progress);
            continue;
        }
        let directory = md.is_dir();
        // Case-insensitive filename/folder-name contains, never file contents.
        if name.to_string_lossy().to_lowercase().contains(needle) {
            let Ok(rel) = path.strip_prefix(root) else {
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            };
            let rel_cost = path_bytes(rel);
            if rel_cost > limits.max_path_bytes {
                flags.path_bytes = true;
                skip(&mut progress, false);
                publish(None, progress);
            } else {
                if exceeds(
                    limits.max_total_path_bytes,
                    &[root_cost, stack_bytes, result_bytes, cost, rel_cost],
                ) {
                    flags.total_path_bytes = true;
                    skip(&mut progress, false);
                    publish(None, progress);
                    break;
                }
                if stopped(cancel) {
                    publish(None, progress);
                    break;
                }
                result_bytes += rel_cost;
                progress.matches += 1;
                publish(
                    Some(SearchHit {
                        relative_path: rel.to_path_buf(),
                        kind: if directory { Kind::Dir } else { Kind::File },
                        size: (!directory).then_some(md.len()),
                        modified: md.modified().ok(),
                    }),
                    progress,
                );
                if progress.matches >= limits.max_results as u64 {
                    flags.results = true;
                    break;
                }
            }
        }
        if directory {
            if depth >= limits.max_depth {
                flags.depth = true;
                skip(&mut progress, false);
            } else if stack.len() >= limits.max_stack {
                flags.stack = true;
                skip(&mut progress, false);
            } else if exceeds(
                limits.max_total_path_bytes,
                &[root_cost, stack_bytes, result_bytes, cost, cost],
            ) {
                // The current PathBuf and the new ReadDir's retained path
                // coexist until this iteration ends. Account both before
                // opening the iterator; no transient logical over-budget.
                flags.total_path_bytes = true;
                skip(&mut progress, false);
                publish(None, progress);
                break;
            } else {
                if stopped(cancel) {
                    publish(None, progress);
                    break;
                }
                // Revalidate full ancestry and actual directory metadata as
                // close as possible to opening the next iterator. The path
                // can still be swapped by a concurrent same-user process;
                // this is not an adversarial filesystem sandbox.
                match safe_directory(&path, validator, cancel) {
                    Ok(_) if !stopped(cancel) => match fs::read_dir(&path) {
                        Ok(iter) => {
                            stack_bytes += cost;
                            stack.push(Frame {
                                iter,
                                depth: depth + 1,
                                path_bytes: cost,
                            });
                        }
                        Err(_) => skip(&mut progress, true),
                    },
                    Ok(_) => {}
                    Err(_) if stopped(cancel) => {}
                    Err(_) => skip(&mut progress, true),
                }
            }
        }
        publish(None, progress);
    }
    // Dropping the stack releases all outstanding ReadDir handles.
    drop(stack);
    let reason = if stopped(cancel) {
        StopReason::Cancelled
    } else if flags.any() {
        StopReason::Limited
    } else {
        StopReason::Complete
    };
    finish(progress, reason, flags, None)
}

/// Headless synchronous entry point for deterministic tests and non-GUI callers.
/// The GUI must use start() and poll(), not this function.
pub fn scan(
    root: &Path,
    query: &str,
    limits: SearchLimits,
    validator: PathValidator,
    cancel: &AtomicBool,
) -> io::Result<SearchPoll> {
    let needle = check_request(root, query, limits)?;
    let mut hits = Vec::new();
    let summary = run_scan(root, &needle, limits, validator, cancel, |hit, _| {
        if let Some(hit) = hit {
            hits.push(hit);
        }
    });
    Ok(SearchPoll {
        generation: 0,
        hits,
        progress: summary.progress,
        done: Some(summary),
    })
}
#[derive(Default)]
struct Counters {
    visited: AtomicU64,
    matches: AtomicU64,
    skipped: AtomicU64,
    errors: AtomicU64,
}
impl Counters {
    fn store(&self, p: SearchProgress) {
        self.visited.store(p.visited, Ordering::Release);
        self.matches.store(p.matches, Ordering::Release);
        self.skipped.store(p.skipped, Ordering::Release);
        self.errors.store(p.errors, Ordering::Release);
    }
    fn load(&self) -> SearchProgress {
        let matches = self.matches.load(Ordering::Acquire);
        let errors = self.errors.load(Ordering::Acquire);
        SearchProgress {
            visited: self.visited.load(Ordering::Acquire).max(matches),
            matches,
            skipped: self.skipped.load(Ordering::Acquire),
            errors,
        }
    }
}
#[derive(Default)]
struct Mailbox {
    hits: Vec<SearchHit>,
    done: Option<SearchSummary>,
}
#[derive(Default)]
struct Shared {
    cancel: AtomicBool,
    progress: Counters,
    mailbox: Mutex<Mailbox>,
}
static ACTIVE: AtomicBool = AtomicBool::new(false);
struct Permit;
impl Permit {
    fn acquire() -> io::Result<Self> {
        ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Previous search is still stopping.",
                )
            })
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
    }
}
/// One active recursive worker per process. A cancelled worker can retire
/// only when synchronous local ReadDir/metadata I/O returns; no GUI join.
pub struct SearchTask {
    generation: u64,
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
}
impl SearchTask {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Release);
    }
    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }
    pub fn poll(&self) -> Option<SearchPoll> {
        let mut mailbox = match self.shared.mailbox.try_lock() {
            Ok(m) => m,
            Err(TryLockError::WouldBlock) => return None,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
        };
        let hits = std::mem::take(&mut mailbox.hits);
        let done = mailbox.done.clone();
        let progress = done
            .as_ref()
            .map_or_else(|| self.shared.progress.load(), |s| s.progress);
        Some(SearchPoll {
            generation: self.generation,
            hits,
            progress,
            done,
        })
    }
}
impl Drop for SearchTask {
    fn drop(&mut self) {
        // JoinHandle drop detaches; process termination never waits for a
        // blocked local I/O operation. Permit remains held until worker exits.
        self.cancel();
    }
}
pub fn start(
    generation: u64,
    root: PathBuf,
    query: String,
    limits: SearchLimits,
    validator: PathValidator,
) -> io::Result<SearchTask> {
    // No root filesystem access or worker allocation for an empty/invalid query.
    let needle = check_request(&root, &query, limits)?;
    let permit = Permit::acquire()?;
    let shared = Arc::new(Shared::default());
    let worker = Arc::clone(&shared);
    let thread = thread::Builder::new()
        .name("lite-fm-search".into())
        .spawn(move || {
            let _permit = permit;
            let mut summary = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_scan(
                    &root,
                    &needle,
                    limits,
                    validator,
                    &worker.cancel,
                    |hit, p| {
                        worker.progress.store(p);
                        if let Some(hit) = hit {
                            // No I/O or GUI calls under this lock. The vector is bounded
                            // by the scanner's cumulative result count and byte budget,
                            // even if the GUI never polls and drains it.
                            let mut m = worker.mailbox.lock().unwrap_or_else(|p| p.into_inner());
                            m.hits.push(hit);
                        }
                    },
                )
            }))
            .unwrap_or_else(|_| {
                finish(
                    worker.progress.load(),
                    StopReason::WorkerFailed,
                    LimitFlags::default(),
                    Some("Search worker stopped unexpectedly.".into()),
                )
            });
            // Cancel after traversal but before terminal publication still wins;
            // the GUI also independently ignores stale generations.
            if stopped(&worker.cancel) && summary.reason != StopReason::WorkerFailed {
                summary.reason = StopReason::Cancelled;
                summary.error = None;
            }
            worker.progress.store(summary.progress);
            worker
                .mailbox
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .done = Some(summary);
            // Permit is released after all traversal/result publication ends.
        })?;
    Ok(SearchTask {
        generation,
        shared,
        thread,
    })
}

#[cfg(all(test, windows))]
mod windows_request_tests {
    use super::*;
    #[test]
    fn explicit_drive_root_uses_same_bounded_name_request() {
        // CPU-only request validation. Never traverse a real system drive in a test.
        let limits = SearchLimits::default();
        for root in [r"C:\", r"D:\"] {
            assert_eq!(
                check_request(Path::new(root), "AppData", limits).unwrap(),
                "appdata"
            );
            assert!(check_request(Path::new(root), "", limits).is_err());
        }
        assert!(check_request(Path::new(r"C:relative"), "AppData", limits).is_err());
        assert!(check_request(Path::new(r"\server\share"), "AppData", limits).is_err());
        assert!(check_request(Path::new(r"\\server\share"), "AppData", limits).is_err());
        assert!(check_request(Path::new(r"\\?\C:\"), "AppData", limits).is_err());
    }
}
