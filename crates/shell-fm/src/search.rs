//! Explicit, bounded, breadth-first, filename-only deep search. Native UI uses start() and
//! never joins a worker. No indexer, service, content reads, or network walk.
use crate::model::{ordinary, Kind};
#[path = "search_entries.rs"]
mod entries;
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fmt,
    fs::{self, Metadata},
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
const MAX_STACK: usize = 1024;

/// Additional directory-only policy, invoked after independent ancestry checks.
pub type PathValidator = fn(&Path) -> io::Result<()>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchLimits {
    /// Maximum directory depth beneath the chosen root; zero scans its immediate children.
    pub max_depth: usize,
    pub max_visited: usize,
    pub max_results: usize,
    /// Logical bytes in an individual absolute or relative OS path.
    pub max_path_bytes: usize,
    /// Cumulative admitted result-path bytes plus logical root, pending,
    /// active directory/iterator, and candidate path bytes.
    /// This is not a measurement of process memory.
    pub max_total_path_bytes: usize,
    /// Pending directory queue count (legacy API field name). BFS opens
    /// exactly one directory iterator at a time, independent of this cap.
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
            max_stack: 512,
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
            (self.stack, "queued directories"),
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
    /// Exact system subtrees not entered on a selected Windows drive root.
    /// This is a subset of skipped; the directory entry itself can match.
    pub policy_skipped: u64,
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
/// True only for an exact ordinary Windows drive root, never a folder
/// whose last component merely has a system-looking name.
fn is_drive_root(root: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let mut c = root.components();
        matches!(c.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(v) if v.is_ascii_alphabetic()))
            && c.next() == Some(Component::RootDir)
            && c.next().is_none()
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        false
    }
}
/// Skip descent only on these exact relative directory paths for an explicit
/// drive-root scan. Match the directory name before this check. Starting
/// inside such a directory, or finding a same-name directory elsewhere,
/// does not use this policy. Pure component check, no filesystem access.
pub fn root_policy_skip(drive_root: bool, relative: &Path) -> bool {
    if !drive_root {
        return false;
    }
    let mut c = relative.components();
    let Some(Component::Normal(first)) = c.next() else {
        return false;
    };
    match (c.next(), c.next()) {
        (None, None) => {
            first.eq_ignore_ascii_case("$Recycle.Bin")
                || first.eq_ignore_ascii_case("System Volume Information")
        }
        (Some(Component::Normal(second)), None) if first.eq_ignore_ascii_case("Windows") => {
            ["WinSxS", "Installer", "SoftwareDistribution"]
                .iter()
                .any(|n| second.eq_ignore_ascii_case(*n))
        }
        _ => false,
    }
}
fn promote_users(drive_root: bool, depth: usize, name: &OsStr) -> bool {
    drive_root && depth == 0 && name.eq_ignore_ascii_case("Users")
}
/// Name is already validated as one ordinary component. Compute joined
/// logical bytes before allocating the candidate PathBuf. Recheck actual
/// cost after joining (handles platform separator normalization safely).
fn candidate_cost(parent: &Path, parent_cost: usize, name: &OsStr) -> Option<usize> {
    #[cfg(windows)]
    let separator = {
        use std::os::windows::ffi::OsStrExt;
        if parent
            .as_os_str()
            .encode_wide()
            .last()
            .is_some_and(|c| c == 47 || c == 92)
        {
            0
        } else {
            2
        }
    };
    #[cfg(unix)]
    let separator = {
        use std::os::unix::ffi::OsStrExt;
        if parent.as_os_str().as_bytes().last() == Some(&b'/') {
            0
        } else {
            1
        }
    };
    #[cfg(not(any(windows, unix)))]
    let separator = {
        if parent
            .as_os_str()
            .to_string_lossy()
            .ends_with(std::path::MAIN_SEPARATOR)
        {
            0
        } else {
            4
        }
    };
    parent_cost
        .checked_add(separator)?
        .checked_add(path_bytes(Path::new(name)))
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
fn blocked_directory(meta: &Metadata) -> bool {
    let link = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        link || entries::blocked_attributes(meta.file_attributes())
    }
    #[cfg(not(windows))]
    link
}
/// Full-chain lstat before a directory is opened; reject any known symlink,
/// junction, reparse, device, offline or recall ancestor before invoking the
/// additional policy. The native iterator rechecks the leaf immediately
/// before enumeration. This is not an adversarial filesystem sandbox.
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
            if blocked_directory(&md) {
                return Err(invalid("Blocked or reparse directory not followed."));
            }
            if !md.is_dir() {
                return Err(invalid("Search path is not a real directory."));
            }
            last = Some(md);
        }
    }
    let last = last.ok_or_else(|| invalid("No local directory metadata."))?;
    check()?;
    validator(path)?;
    check()?;
    Ok(last)
}
struct Pending {
    path: PathBuf,
    depth: usize,
    cost: usize,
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
    // Retain immutable root plus one pending root path. A second logical
    // active-directory copy is budgeted before opening an iterator below.
    if exceeds(limits.max_total_path_bytes, &[root_cost, root_cost]) {
        flags.total_path_bytes = true;
        return finish(progress, StopReason::Limited, flags, None);
    }
    if let Err(e) = validate_lexical_root(root).and_then(|_| validate_local_volume(root)) {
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
    let drive_root = is_drive_root(root);
    let mut pending = VecDeque::from([Pending {
        path: root.to_owned(),
        depth: 0,
        cost: root_cost,
    }]);
    let mut pending_bytes = root_cost;
    // Result paths remain charged for the entire scan, including paths
    // already drained into the GUI. Polling never frees admission budget.
    let mut result_bytes = 0usize;

    // FIFO BFS: enumerate all shallow folders before deeper descendants.
    // Pending entries are only local paths+depth, NOT open OS handles.
    // Exactly one iterator exists in the outer loop's lexical scope.
    'walk: while let Some(folder) = pending.pop_front() {
        pending_bytes -= folder.cost;
        if stopped(cancel) {
            break;
        }
        if progress.visited >= limits.max_visited as u64 {
            flags.visited = true;
            break;
        }
        let active_cost = folder.cost;
        // Account current PathBuf plus a logical iterator/validation path
        // while open. Windows backend need not physically retain that path;
        // the conservative ledger also covers the portable ReadDir backend.
        if exceeds(
            limits.max_total_path_bytes,
            &[
                root_cost,
                pending_bytes,
                active_cost,
                active_cost,
                result_bytes,
            ],
        ) {
            flags.total_path_bytes = true;
            skip(&mut progress, false);
            publish(None, progress);
            // Keep visiting already-admitted, potentially shorter paths.
            continue;
        }
        // Validate root/local volume and every opened directory's ancestry.
        // Never walk a queued reparse/symlink replacement. No per-file
        // metadata call on Windows; snapshot entry attrs are returned by
        // the enumeration backend, and the UI separately revalidates every
        // selected result at action time. Same-user path races remain
        // outside the guarantee of an adversarial filesystem sandbox.
        if let Err(e) = safe_directory(&folder.path, validator, cancel) {
            if stopped(cancel) {
                break;
            }
            if folder.depth == 0 {
                progress.errors += 1;
                return finish(
                    progress,
                    StopReason::RootRejected,
                    flags,
                    Some(short_error(e)),
                );
            }
            skip(&mut progress, true);
            publish(None, progress);
            continue;
        }
        if stopped(cancel) {
            break;
        }
        let mut iter = match entries::read_dir(&folder.path) {
            Ok(iter) => iter,
            Err(e) => {
                if stopped(cancel) {
                    break;
                }
                if folder.depth == 0 {
                    progress.errors += 1;
                    return finish(progress, StopReason::IoError, flags, Some(short_error(e)));
                }
                skip(&mut progress, true);
                publish(None, progress);
                continue;
            }
        };
        loop {
            if stopped(cancel) {
                break 'walk;
            }
            if progress.visited >= limits.max_visited as u64 {
                // Don't fetch an extra entry just to detect EOF at the cap.
                flags.visited = true;
                break 'walk;
            }
            let Some(next) = iter.next() else {
                break;
            };
            progress.visited += 1;
            if stopped(cancel) {
                publish(None, progress);
                break 'walk;
            }
            let entry = match next {
                Ok(entry) => entry,
                Err(_) => {
                    skip(&mut progress, true);
                    publish(None, progress);
                    continue;
                }
            };
            let name = entry.name;
            // Backend marks every reparse, symlink or unsupported special
            // entry as blocked. Never descend or emit these as safe results.
            if entry.is_reparse || !ordinary(&name) {
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            }
            let directory = entry.is_dir;
            let promote = directory
                && folder.depth < limits.max_depth
                && promote_users(drive_root, folder.depth, &name);
            let Some(predicted) = candidate_cost(&folder.path, active_cost, &name) else {
                flags.path_bytes = true;
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            };
            if predicted > limits.max_path_bytes {
                flags.path_bytes = true;
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            }
            let no_room = exceeds(
                limits.max_total_path_bytes,
                &[
                    root_cost,
                    pending_bytes,
                    active_cost,
                    active_cost,
                    result_bytes,
                    predicted,
                ],
            );
            let queue_full = pending.len() >= limits.max_stack;
            // Drive-root Users may be moved ahead of other depth-1 folders.
            // If that same-depth queue filled first, evict exactly one tail
            // only when its released bytes admit Users. Never reorder
            // across depths or silently remove a user-visible result.
            if promote && (queue_full || no_room) {
                let evict = pending.back().is_some_and(|tail| {
                    tail.depth == folder.depth + 1
                        && !exceeds(
                            limits.max_total_path_bytes,
                            &[
                                root_cost,
                                pending_bytes - tail.cost,
                                active_cost,
                                active_cost,
                                result_bytes,
                                predicted,
                            ],
                        )
                });
                if evict {
                    let tail = pending.pop_back().expect("checked queue tail");
                    pending_bytes -= tail.cost;
                    flags.stack |= queue_full;
                    flags.total_path_bytes |= no_room;
                    skip(&mut progress, false);
                }
            }
            if exceeds(
                limits.max_total_path_bytes,
                &[
                    root_cost,
                    pending_bytes,
                    active_cost,
                    active_cost,
                    result_bytes,
                    predicted,
                ],
            ) {
                flags.total_path_bytes = true;
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            }
            let path = folder.path.join(&name);
            let cost = path_bytes(&path);
            if cost > limits.max_path_bytes {
                flags.path_bytes = true;
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            }
            if exceeds(
                limits.max_total_path_bytes,
                &[
                    root_cost,
                    pending_bytes,
                    active_cost,
                    active_cost,
                    result_bytes,
                    cost,
                ],
            ) {
                flags.total_path_bytes = true;
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            }
            let Ok(relative) = path.strip_prefix(root) else {
                skip(&mut progress, false);
                publish(None, progress);
                continue;
            };
            // Match the directory itself BEFORE considering whether its
            // subtree can be queued or omitted by the system-root policy.
            // Queue exhaustion must not hide an otherwise valid shallow hit.
            if name.to_string_lossy().to_lowercase().contains(needle) {
                let rel_cost = path_bytes(relative);
                if rel_cost > limits.max_path_bytes {
                    flags.path_bytes = true;
                    skip(&mut progress, false);
                } else if exceeds(
                    limits.max_total_path_bytes,
                    &[
                        root_cost,
                        pending_bytes,
                        active_cost,
                        active_cost,
                        result_bytes,
                        cost,
                        rel_cost,
                    ],
                ) {
                    flags.total_path_bytes = true;
                    skip(&mut progress, false);
                } else {
                    if stopped(cancel) {
                        publish(None, progress);
                        break 'walk;
                    }
                    result_bytes += rel_cost;
                    progress.matches += 1;
                    publish(
                        Some(SearchHit {
                            relative_path: relative.to_path_buf(),
                            kind: if directory { Kind::Dir } else { Kind::File },
                            size: (!directory).then_some(entry.size),
                            modified: entry.modified,
                        }),
                        progress,
                    );
                    if progress.matches >= limits.max_results as u64 {
                        flags.results = true;
                        break 'walk;
                    }
                }
            }
            if directory {
                if root_policy_skip(drive_root, relative) {
                    progress.policy_skipped += 1;
                    skip(&mut progress, false);
                } else if folder.depth >= limits.max_depth {
                    flags.depth = true;
                    skip(&mut progress, false);
                } else if pending.len() >= limits.max_stack {
                    flags.stack = true;
                    skip(&mut progress, false);
                    // Continue this directory and all admitted FIFO entries.
                } else if stopped(cancel) {
                    publish(None, progress);
                    break 'walk;
                } else {
                    // Move the candidate into the queue without cloning:
                    // its path was already charged above. Opening it later
                    // rechecks the entire budget plus iterator copy.
                    pending_bytes += cost;
                    let next = Pending {
                        path,
                        depth: folder.depth + 1,
                        cost,
                    };
                    if promote {
                        pending.push_front(next);
                    } else {
                        pending.push_back(next);
                    }
                }
            }
            publish(None, progress);
        }
        // No next directory is opened until this iterator has been dropped.
        drop(iter);
    }
    drop(pending);
    let reason = if stopped(cancel) {
        StopReason::Cancelled
    } else if flags.any() || progress.policy_skipped > 0 {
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
    policy_skipped: AtomicU64,
}
impl Counters {
    fn store(&self, p: SearchProgress) {
        self.visited.store(p.visited, Ordering::Release);
        self.matches.store(p.matches, Ordering::Release);
        self.skipped.store(p.skipped, Ordering::Release);
        self.errors.store(p.errors, Ordering::Release);
        self.policy_skipped
            .store(p.policy_skipped, Ordering::Release);
    }
    fn load(&self) -> SearchProgress {
        let matches = self.matches.load(Ordering::Acquire);
        let errors = self.errors.load(Ordering::Acquire);
        let policy_skipped = self.policy_skipped.load(Ordering::Acquire);
        SearchProgress {
            visited: self.visited.load(Ordering::Acquire).max(matches),
            matches,
            skipped: self.skipped.load(Ordering::Acquire).max(policy_skipped),
            errors,
            policy_skipped,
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
/// only when synchronous local enumeration/metadata I/O returns; no GUI join.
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

#[cfg(test)]
mod bfs_policy_tests {
    use super::*;
    #[test]
    fn root_policy_matches_only_exact_case_insensitive_directory_paths() {
        assert!(root_policy_skip(true, Path::new("$rEcYcLe.BiN")));
        assert!(root_policy_skip(
            true,
            Path::new("system volume INFORMATION")
        ));
        for child in ["winsxs", "INSTALLER", "SoftwareDistribution"] {
            assert!(root_policy_skip(true, &Path::new("wInDoWs").join(child)));
            assert!(!root_policy_skip(true, &Path::new("Other").join(child)));
            assert!(!root_policy_skip(false, &Path::new("Windows").join(child)));
            assert!(!root_policy_skip(
                true,
                &Path::new("Folder").join("Windows").join(child)
            ));
        }
        assert!(!root_policy_skip(true, Path::new("WinSxS")));
        assert!(!root_policy_skip(false, Path::new("$Recycle.Bin")));
        assert!(!root_policy_skip(
            true,
            &Path::new("$Recycle.Bin").join("child")
        ));
        assert!(!root_policy_skip(
            true,
            &Path::new("Users").join("Asus").join("$Recycle.Bin")
        ));
    }
    #[test]
    fn users_priority_is_drive_root_and_depth_one_only() {
        assert!(promote_users(true, 0, OsStr::new("uSeRs")));
        assert!(!promote_users(true, 1, OsStr::new("Users")));
        assert!(!promote_users(false, 0, OsStr::new("Users")));
        assert!(!promote_users(true, 0, OsStr::new("Users-old")));
    }
}
