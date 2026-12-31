//! Standalone local directory browser, without a shell command interpreter.
#![deny(unsafe_op_in_unsafe_fn)]
#[cfg(all(windows, feature = "fm"))]
mod native;
#[cfg(feature = "fm")]
pub mod search;
#[cfg(all(windows, feature = "fm"))]
pub use model::{parse_cli, FmArgs};
#[cfg(all(windows, feature = "fm"))]
pub use native::{run, show_error};
// Portable file-manager policy, CLI, and view-model API. Kept separate from
// native window and file-system access; available to Linux tests and helpers.
#[cfg(any(test, feature = "fm", feature = "favorites-config"))]
pub mod model {
    use std::ffi::{OsStr, OsString};
    pub const LIMIT: usize = 4096;
    #[derive(Copy, Clone, Ord, PartialOrd, Eq, PartialEq, Debug)]
    pub enum Kind {
        Dir,
        File,
        Blocked,
    }
    pub struct Entry {
        pub name: OsString,
        pub kind: Kind,
        pub size: Option<u64>,
        pub modified: Option<std::time::SystemTime>,
        folded: String,
    }
    impl Entry {
        pub fn new(
            name: OsString,
            kind: Kind,
            size: Option<u64>,
            modified: Option<std::time::SystemTime>,
        ) -> Self {
            let folded = label(&name).to_lowercase();
            Self {
                name,
                kind,
                size,
                modified,
                folded,
            }
        }
    }
    pub fn label(s: &OsStr) -> String {
        // Preserve actual OsString separately so no operation uses a lossy display name.
        s.to_string_lossy().chars().map(|c|if c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'){'�'}else{c}).collect()
    }
    pub fn ordinary(s: &OsStr) -> bool {
        let Some(s) = s.to_str() else {
            return false;
        };
        // Reject invisible/bidi overrides in actionable paths. Display-only entries
        // can still be listed and copied, without opening or navigation.
        if label(s.as_ref()) != s {
            return false;
        }
        if s.is_empty()
            || s.ends_with(['.', ' '])
            || s.chars()
                .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        {
            return false;
        }
        let b = s
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches(' ')
            .to_uppercase();
        if matches!(
            b.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        ) {
            return false;
        }
        !["COM", "LPT"].iter().any(|p| {
            b.strip_prefix(p).is_some_and(|x| {
                matches!(
                    x,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    }

    /// Windows lexical grammar, independent of the host on which unit tests
    /// run. Actual drive type, reparse points and existence are checked by
    /// guard_local on Windows before directory access.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DirectoryForm {
        DriveAbsolute,
        Relative,
    }
    pub fn directory_form(raw: &OsStr) -> Result<DirectoryForm, String> {
        let s = raw
            .to_str()
            .ok_or_else(|| "Directory address contains invalid Unicode.".to_owned())?;
        if s.is_empty() {
            return Err("Address is empty; enter a local directory.".into());
        }
        let b = s.as_bytes();
        let absolute = b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/');
        if !absolute && matches!(b[0], b'\\' | b'/') {
            return Err("UNC, device and drive-root-relative paths are not accepted.".into());
        }
        let rest = if absolute { &s[3..] } else { s };
        // Permit ordinary relative paths and harmless '.' separators; never
        // accept parent traversal, drive-relative paths, devices or ADS.
        if rest
            .split(['\\', '/'])
            .any(|part| !part.is_empty() && part != "." && !ordinary(part.as_ref()))
        {
            return Err("Use an absolute local drive-letter path or an ordinary relative directory (no '..', devices or ADS).".into());
        }
        Ok(if absolute {
            DirectoryForm::DriveAbsolute
        } else {
            DirectoryForm::Relative
        })
    }
    /// A duplicate process must never report a successful new launch. The
    /// existing session stays untouched; only the new caller gets the error.
    pub fn ensure_new_instance(already_exists: bool) -> std::io::Result<()> {
        if already_exists {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Lite Files is already running in this session. Use its existing window, or close it before starting another folder. No new window was opened.",
            ));
        }
        Ok(())
    }
    pub fn navigation_events_allowed(ready: bool, programmatic_edit: bool) -> bool {
        ready && !programmatic_edit
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum GoAddress {
        IgnoreBeforeReady,
        RestoreCurrent,
        Navigate,
    }
    pub fn go_address_intent(ready: bool, raw: &OsStr) -> GoAddress {
        if !ready {
            GoAddress::IgnoreBeforeReady
        } else if raw.is_empty() {
            GoAddress::RestoreCurrent
        } else {
            GoAddress::Navigate
        }
    }
    pub fn can_open(s: &OsStr) -> bool {
        ordinary(s)
            && std::path::Path::new(s)
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|e| {
                    [
                        "txt", "log", "md", "pdf", "png", "jpg", "jpeg", "bmp", "webp", "gif",
                        "csv", "wav", "mp3", "mp4",
                    ]
                    .iter()
                    .any(|x| e.eq_ignore_ascii_case(x))
                })
    }

    /// A search result carries an original relative OS path, never an
    /// absolute path or a string parsed from the ListView display.
    pub fn safe_search_relative(raw: &OsStr) -> bool {
        let Some(s) = raw.to_str() else {
            return false;
        };
        !s.is_empty()
            && s.len() <= 4096
            && s.split(['\\', '/'])
                .all(|p| !p.is_empty() && ordinary(p.as_ref()))
    }
    pub fn search_event_current(active: Option<u64>, task: u64, event: u64) -> bool {
        active == Some(task) && task == event
    }
    pub fn matches(entries: &[Entry], q: &str) -> Vec<usize> {
        let q = q.to_lowercase();
        entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || e.folded.contains(&q))
            .map(|(i, _)| i)
            .collect()
    }

    pub const HISTORY_LIMIT: usize = 32;
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Travel {
        Back,
        Forward,
    }
    #[derive(Default, Debug)]
    pub struct History {
        back: std::collections::VecDeque<std::path::PathBuf>,
        forward: std::collections::VecDeque<std::path::PathBuf>,
    }
    impl History {
        fn push(q: &mut std::collections::VecDeque<std::path::PathBuf>, p: std::path::PathBuf) {
            if q.len() >= HISTORY_LIMIT {
                q.pop_front();
            }
            q.push_back(p);
        }
        pub fn visit(&mut self, current: &std::path::Path, next: &std::path::Path) {
            if !current.as_os_str().is_empty() && current != next {
                Self::push(&mut self.back, current.to_owned());
                self.forward.clear();
            }
        }
        // Inspect before reading disk; commit only after a successful directory load.
        pub fn peek(&self, d: Travel) -> Option<&std::path::Path> {
            match d {
                Travel::Back => self.back.back(),
                Travel::Forward => self.forward.back(),
            }
            .map(|p| p.as_path())
        }
        pub fn commit(&mut self, d: Travel, current: std::path::PathBuf) {
            let (from, to) = match d {
                Travel::Back => (&mut self.back, &mut self.forward),
                Travel::Forward => (&mut self.forward, &mut self.back),
            };
            if from.pop_back().is_some() {
                Self::push(to, current);
            }
        }
    }
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
    pub enum SortKey {
        #[default]
        Name,
        Size,
        Modified,
    }
    #[derive(Clone, Copy, Default, Debug)]
    pub struct Sort {
        pub key: SortKey,
        pub descending: bool,
    }
    pub fn compare_entries(a: &Entry, b: &Entry, sort: Sort) -> std::cmp::Ordering {
        let primary = match sort.key {
            SortKey::Name => directional(name_order(a, b), sort.descending),
            SortKey::Size => optional_order(a.size, b.size, sort.descending),
            SortKey::Modified => optional_order(a.modified, b.modified, sort.descending),
        };
        a.kind
            .cmp(&b.kind)
            .then(primary)
            .then_with(|| name_order(a, b))
    }
    pub fn order(entries: &mut [Entry], sort: Sort) {
        entries.sort_unstable_by(|a, b| compare_entries(a, b, sort));
    }
    fn name_order(a: &Entry, b: &Entry) -> std::cmp::Ordering {
        a.folded.cmp(&b.folded).then_with(|| a.name.cmp(&b.name))
    }
    fn directional(c: std::cmp::Ordering, descending: bool) -> std::cmp::Ordering {
        if descending {
            c.reverse()
        } else {
            c
        }
    }
    fn optional_order<T: Ord>(a: Option<T>, b: Option<T>, desc: bool) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        match (a, b) {
            (Some(a), Some(b)) => directional(a.cmp(&b), desc),
            (Some(_), None) => Less,
            (None, Some(_)) => Greater,
            (None, None) => Equal,
        }
    }
    pub fn size_text(n: u64) -> String {
        if n < 1024 {
            return format!("{n} B");
        }
        let units = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
        let mut divisor = 1024u64;
        for unit in units {
            if n / divisor < 1024 || divisor >= 1 << 60 {
                // Integer rounding; do not overflow even for u64::MAX.
                let whole = n / divisor;
                let frac = ((n % divisor) as u128 * 10 + (divisor / 2) as u128) / divisor as u128;
                if frac == 10 {
                    return format!("{}.0 {unit}", whole + 1);
                }
                return format!("{whole}.{frac} {unit}");
            }
            divisor *= 1024;
        }
        unreachable!("u64 fits at EiB")
    }
    pub fn modified_text(t: Option<std::time::SystemTime>) -> String {
        modified_format(t, false)
    }
    pub fn modified_text_seconds(t: Option<std::time::SystemTime>) -> String {
        modified_format(t, true)
    }
    fn modified_format(t: Option<std::time::SystemTime>, seconds: bool) -> String {
        // UTC, deliberately independent of locale and daylight-saving transitions.
        let Some(n) = t
            .and_then(|x| x.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|x| x.as_secs())
        else {
            return "--".into();
        };
        let days = n / 86400;
        if days > 2_932_896 {
            return "--".into();
        }
        let z = days as i64 + 719468;
        let era = z / 146097;
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = y + i64::from(month <= 2);
        let minute = format!(
            "{year:04}-{month:02}-{day:02} {:02}:{:02}",
            (n % 86400) / 3600,
            (n % 3600) / 60
        );
        if seconds {
            format!("{minute}:{:02}Z", n % 60)
        } else {
            minute
        }
    }

    /// Snapshot for one explicitly selected local entry. No recursive directory
    /// sizing: folder size is never inferred from metadata.len().
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Attributes {
        pub read_only: bool,
        pub hidden: bool,
    }
    #[derive(Clone, Copy, Debug)]
    pub struct SelectedDetails {
        pub kind: Kind,
        pub bytes: Option<u64>,
        pub modified: Option<std::time::SystemTime>,
        pub attributes: Option<Attributes>,
    }
    pub fn selected_status(d: SelectedDetails) -> String {
        let kind = match d.kind {
            Kind::Dir => "Folder",
            Kind::File => "File",
            Kind::Blocked => "Unavailable",
        };
        let size = if d.kind == Kind::File {
            d.bytes
                .map(|n| format!("{n} B"))
                .unwrap_or_else(|| "--".into())
        } else {
            "--".into()
        };
        let date = if d.kind == Kind::Blocked {
            "--".into()
        } else {
            modified_text_seconds(d.modified)
        };
        let (ro, hidden) = if d.kind != Kind::Blocked {
            d.attributes
                .map(|a| {
                    (
                        if a.read_only { "Y" } else { "N" },
                        if a.hidden { "Y" } else { "N" },
                    )
                })
                .unwrap_or(("?", "?"))
        } else {
            ("?", "?")
        };
        format!("{kind} | {size} | {date} | R:{ro} H:{hidden}")
    }

    /// Only the known Explorer selection switch and one absolute, ordinary
    /// local drive-letter path. The caller still validates actual drive type,
    /// reparse points and file existence before spawning.
    ///
    /// Explorer has its own comma-delimited grammar, not the usual CRT argv
    /// parser. Return one precisely constrained application-specific fragment
    /// with the quote immediately after the fixed switch comma. Never feed
    /// this to a command shell, arbitrary program, or general raw-argument API.
    pub fn explorer_select_fragment(path: &OsStr) -> Result<OsString, String> {
        let s = path
            .to_str()
            .ok_or_else(|| "Selection path is not valid Unicode.".to_owned())?;
        let b = s.as_bytes();
        if b.len() < 4
            || s.encode_utf16().count() > 4096
            || !b[0].is_ascii_alphabetic()
            || b[1] != b':'
            || !matches!(b[2], b'/' | b'\\')
        {
            return Err(
                "Only a selected ordinary local file/folder (not a drive root) can be shown."
                    .into(),
            );
        }
        let rest = &s[3..];
        if rest.contains([',', '%']) || rest.split(['\\', '/']).any(|part| !ordinary(part.as_ref()))
        {
            return Err("Explorer selection rejects commas, percent signs, reserved names, dot components, controls and ambiguous paths.".into());
        }
        // Normalize separators and preserve component spelling. The checks
        // disallow embedded quotes, commas, percent signs, any control/bidi
        // character, and final backslashes; the closing quote cannot be escaped.
        let path = format!(
            "{}:\\{}",
            char::from(b[0].to_ascii_uppercase()),
            rest.replace('/', "\\")
        );
        Ok(format!(r#"/select,"{path}""#).into())
    }
    pub fn bytes_in_view(entries: &[Entry], indices: &[usize]) -> u64 {
        indices
            .iter()
            .filter_map(|i| entries.get(*i).and_then(|e| e.size))
            .fold(0u64, u64::saturating_add)
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum FmTheme {
        #[default]
        Dark,
        Light,
    }
    #[derive(Clone, Copy, Debug)]
    pub struct Palette {
        pub background: u32,
        pub surface: u32,
        pub raised: u32,
        pub pressed: u32,
        pub border: u32,
        pub text: u32,
        pub muted: u32,
        pub accent: u32,
        pub selection: u32,
        pub selected_text: u32,
    }
    pub const fn colorref_rgb(rgb: u32) -> u32 {
        ((rgb & 0xff0000) >> 16) | (rgb & 0x00ff00) | ((rgb & 0xff) << 16)
    }
    pub fn palette(theme: FmTheme) -> Palette {
        match theme {
            FmTheme::Dark => Palette {
                background: 0x202020,
                surface: 0x1e2025,
                raised: 0x26282e,
                pressed: 0x333842,
                border: 0x383c45,
                text: 0xd8dce3,
                muted: 0xa8afba,
                accent: 0x79c0ff,
                selection: 0x234b70,
                selected_text: 0xf6faff,
            },
            FmTheme::Light => Palette {
                background: 0xf4f6fa,
                surface: 0xffffff,
                raised: 0xe9eef5,
                pressed: 0xdce6f3,
                border: 0xbcc9da,
                text: 0x18243a,
                muted: 0x526478,
                accent: 0x0d5da8,
                selection: 0xd5e8ff,
                selected_text: 0x132e50,
            },
        }
    }
    pub fn sort_from_column(sort: Sort, col: i32) -> Option<Sort> {
        let key = match col {
            0 => SortKey::Name,
            1 => SortKey::Size,
            2 => SortKey::Modified,
            _ => return None,
        };
        Some(Sort {
            key,
            descending: sort.key == key && !sort.descending,
        })
    }
    pub fn view_cells(e: &Entry) -> [String; 3] {
        let size = match e.kind {
            Kind::File => e.size.map(size_text).unwrap_or_else(|| "--".into()),
            Kind::Dir => "Folder".into(),
            Kind::Blocked => "--".into(),
        };
        [label(&e.name), size, modified_text(e.modified)]
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct BoxRect {
        pub x: i32,
        pub y: i32,
        pub w: i32,
        pub h: i32,
    }
    #[derive(Clone, Copy, Debug)]
    pub struct FmLayout {
        pub first: [BoxRect; 7],
        pub second: [BoxRect; 7],
        pub list: BoxRect,
        pub status: BoxRect,
        pub columns: [i32; 3],
        pub compact: bool,
    }
    /// Pixel layout for exactly two toolbar rows. Width reduction changes
    /// button captions/widths, not the actions available in their menus.
    pub fn fm_layout(width: i32, height: i32, dpi: u32) -> Option<FmLayout> {
        let dpi = dpi.clamp(96, 768) as i32;
        let u = |n: i32| n * dpi / 96;
        if width < u(410) || height < u(182) {
            return None;
        }
        let margin = u(8);
        let gap = u(4);
        let row_h = u(26);
        let compact = width < u(650);
        let filter = (width / 4).clamp(u(84), u(220));
        let nav = [
            u(30),
            u(30),
            u(30),
            u(60),
            width - 2 * margin - 6 * gap - 3 * u(30) - u(60) - u(42) - filter,
            u(42),
            filter,
        ];
        let buttons = (if compact {
            [44, 58, 50, 49, 55, 58, 54]
        } else {
            [58, 120, 74, 82, 82, 76, 96]
        })
        .map(u);
        let mut first = [BoxRect::default(); 7];
        let mut second = first;
        let mut x = margin;
        for (i, w) in nav.into_iter().enumerate() {
            first[i] = BoxRect {
                x,
                y: margin,
                w,
                h: row_h,
            };
            x += w + gap;
        }
        x = margin;
        for (i, w) in buttons.into_iter().enumerate() {
            second[i] = BoxRect {
                x,
                y: margin + row_h + gap,
                w,
                h: row_h,
            };
            x += w + gap;
        }
        let status = BoxRect {
            x: margin,
            y: height - u(24) - margin,
            w: width - 2 * margin,
            h: u(24),
        };
        let top = margin + 2 * row_h + 2 * gap;
        let list = BoxRect {
            x: margin,
            y: top,
            w: width - 2 * margin,
            h: status.y - top - gap,
        };
        // Reserve room for the native vertical scrollbar; retain useful name
        // width at small client sizes without shrinking the metadata headings.
        let cols_total = (list.w - u(22)).max(u(300));
        let size = u(86);
        let modified = u(if compact { 140 } else { 160 });
        Some(FmLayout {
            first,
            second,
            list,
            status,
            columns: [cols_total - size - modified, size, modified],
            compact,
        })
    }
    pub fn entry_icon(kind: Kind) -> i32 {
        match kind {
            Kind::Dir => 0,
            Kind::File => 1,
            Kind::Blocked => 2,
        }
    }
    #[derive(Debug, PartialEq, Eq)]
    pub struct FmArgs {
        pub start: Option<std::path::PathBuf>,
        pub favorites: Option<std::path::PathBuf>,
        pub theme: FmTheme,
        pub glass: bool,
    }
    pub fn parse_cli<I: IntoIterator<Item = OsString>>(args: I) -> Result<FmArgs, String> {
        let mut it = args.into_iter().peekable();
        let mut favorites = None;
        let mut theme = None;
        let mut glass = None;
        while it
            .peek()
            .is_some_and(|x| x.to_string_lossy().starts_with('-'))
        {
            let flag = it.next().expect("peek above");
            match flag.to_str(){
                Some("--theme")=>{
                    if theme.is_some(){return Err("Duplicate --theme.".into());}
                    theme=Some(match it.next().as_deref().and_then(OsStr::to_str){
                        Some("dark")=>FmTheme::Dark,Some("light")=>FmTheme::Light,
                        _=>return Err("--theme requires dark or light.".into())
                    });
                },
                Some("--glass"|"--no-glass")=>{
                    if glass.is_some(){return Err("Choose either --glass or --no-glass once.".into());}
                    glass=Some(flag=="--glass");
                },
                Some("--favorites")=>{
                    if favorites.is_some(){return Err("Duplicate --favorites.".into());}
                    if !cfg!(feature="favorites-config"){
                        return Err("This build omits favorites-config. Rebuild with --features fm,favorites-config.".into());
                    }
                    favorites=Some(it.next().filter(|x|!x.is_empty()&&!x.to_string_lossy().starts_with('-'))
                        .ok_or_else(||"Missing local TOML filename after --favorites.".to_owned())?.into());
                },
                _=>return Err("Usage: lite-fm.exe [--theme dark|light] [--glass|--no-glass] [--favorites LOCAL_TOML_PATH] [LOCAL_DIRECTORY]".into())
            }
        }
        let start = it.next().map(std::path::PathBuf::from);
        if it.next().is_some() || start.as_ref().is_some_and(|p| p.as_os_str().is_empty()) {
            return Err("Usage: lite-fm.exe [--theme dark|light] [--glass|--no-glass] [--favorites LOCAL_TOML_PATH] [LOCAL_DIRECTORY]".into());
        }
        Ok(FmArgs {
            start,
            favorites,
            theme: theme.unwrap_or_default(),
            glass: glass.unwrap_or(true),
        })
    }
    #[cfg(feature = "favorites-config")]
    pub const SAVED_LIMIT: usize = 12;
    #[cfg(feature = "favorites-config")]
    pub const FAVORITES_CONFIG_CAP: usize = 16 * 1024;
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct SavedFavorite {
        pub path: std::path::PathBuf,
        pub label: Option<String>,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PinRow {
        Saved(usize),
        Session(usize),
    }
    pub fn pin_row(row: usize, saved_len: usize, session_len: usize) -> Option<PinRow> {
        if row < saved_len {
            return Some(PinRow::Saved(row));
        }
        let i = row - saved_len;
        (i < session_len).then_some(PinRow::Session(i))
    }
    #[cfg(feature = "favorites-config")]
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct FavoritesInput {
        favorites: Vec<FavoriteInput>,
    }
    #[cfg(feature = "favorites-config")]
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct FavoriteInput {
        path: String,
        label: Option<String>,
    }
    #[cfg(feature = "favorites-config")]
    fn local_favorite_shape(s: &str) -> Option<String> {
        let b = s.as_bytes();
        if b.len() < 3
            || s.encode_utf16().count() > 4096
            || !b[0].is_ascii_alphabetic()
            || b[1] != b':'
            || !matches!(b[2], b'/' | b'\\')
        {
            return None;
        }
        let rest = &s[3..];
        // Exactly one optional trailing separator; repeated separators, dot
        // components, devices, ADS and non-local namespace syntax are rejected.
        let rest = rest.strip_suffix(['\\', '/']).unwrap_or(rest);
        if !rest.is_empty() && rest.split(['\\', '/']).any(|n| !ordinary(n.as_ref())) {
            return None;
        }
        if rest.is_empty() && !s[3..].is_empty() {
            return None;
        }
        Some(format!(
            "{}:\\{}",
            char::from(b[0].to_ascii_uppercase()),
            rest.replace('/', "\\")
        ))
    }
    #[cfg(feature = "favorites-config")]
    pub fn parse_saved_favorites(s: &str) -> Result<Vec<SavedFavorite>, String> {
        if s.len() > FAVORITES_CONFIG_CAP {
            return Err("Favorites TOML exceeds 16 KiB.".into());
        }
        let input: FavoritesInput = toml::from_str(s.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("Invalid favorites TOML: {}", e.message()))?;
        if input.favorites.len() > SAVED_LIMIT {
            return Err("At most 12 saved favorites are allowed.".into());
        }
        let mut saved = Vec::<SavedFavorite>::new();
        for (i, item) in input.favorites.into_iter().enumerate() {
            let raw=local_favorite_shape(&item.path).ok_or_else(||format!("Saved favorite #{} requires an absolute local drive-letter directory without reserved path components.",i+1))?;
            if item.label.as_ref().is_some_and(|x| {
                x.trim().is_empty() || x.chars().count() > 32 || label(x.as_ref()) != *x
            }) {
                return Err(format!(
                    "Saved favorite #{} label must contain 1–32 visible characters.",
                    i + 1
                ));
            }
            let path: std::path::PathBuf = raw.into();
            if saved.iter().any(|x| x.path == path) {
                continue;
            }
            saved.push(SavedFavorite {
                path,
                label: item.label,
            });
        }
        Ok(saved)
    }
    pub const PIN_LIMIT: usize = 12;
    #[derive(Debug, Default)]
    pub struct Pins {
        paths: Vec<std::path::PathBuf>,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PinResult {
        Added,
        Duplicate,
        Full,
    }
    impl Pins {
        pub fn paths(&self) -> &[std::path::PathBuf] {
            &self.paths
        }
        pub fn add(&mut self, path: std::path::PathBuf) -> PinResult {
            if self.paths.contains(&path) {
                return PinResult::Duplicate;
            }
            if self.paths.len() >= PIN_LIMIT {
                return PinResult::Full;
            }
            self.paths.push(path);
            PinResult::Added
        }
        pub fn remove(&mut self, index: usize) -> bool {
            if index >= self.paths.len() {
                return false;
            }
            self.paths.remove(index);
            true
        }
    }
    pub fn direction_text(sort: Sort) -> &'static str {
        match (sort.key, sort.descending) {
            (SortKey::Name, false) => "↑ A-Z",
            (SortKey::Name, true) => "↓ Z-A",
            (SortKey::Size, false) => "↑ Small",
            (SortKey::Size, true) => "↓ Large",
            (SortKey::Modified, false) => "↑ Old",
            (SortKey::Modified, true) => "↓ New",
        }
    }
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Focus {
        Root,
        List,
        Address,
        Filter,
        Combo,
        ComboPopup,
        Button,
        Other,
    }
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Key {
        Left,
        Right,
        Up,
        Tab,
        Enter,
        Backspace,
        Escape,
        C,
        D,
        F,
        L,
        F5,
        Other,
    }
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
    pub struct Modifiers {
        pub control: bool,
        pub alt: bool,
        pub shift: bool,
    }
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Shortcut {
        Travel(Travel),
        Parent,
        Tab(bool),
        FocusAddress,
        FocusFilter,
        DeepSearch,
        Activate,
        GoAddress,
        CopyPath,
        CopyName,
        ClearFilter,
        Refresh,
        ClickButton,
    }
    pub fn shortcut(focus: Focus, key: Key, m: Modifiers) -> Option<Shortcut> {
        // Do not hijack keys in another window, AltGr, or unknown modifiers.
        if focus == Focus::Other || (m.alt && m.control) {
            return None;
        }
        if focus == Focus::ComboPopup {
            // Let the focused native dropdown commit/cancel its own selection;
            // Tab still moves between controls. No history action races selection.
            return if key == Key::Tab && !m.alt && !m.control {
                Some(Shortcut::Tab(m.shift))
            } else {
                None
            };
        }
        if m.alt {
            return match key {
                Key::Left => Some(Shortcut::Travel(Travel::Back)),
                Key::Right => Some(Shortcut::Travel(Travel::Forward)),
                Key::Up => Some(Shortcut::Parent),
                Key::D => Some(Shortcut::FocusAddress),
                _ => None,
            };
        }
        if m.control {
            return match (focus, key) {
                (_, Key::L | Key::F) => Some(Shortcut::FocusFilter),
                (Focus::List, Key::C) if m.shift => Some(Shortcut::CopyName),
                (Focus::List, Key::C) => Some(Shortcut::CopyPath),
                _ => None,
            };
        }
        match (focus, key) {
            (_, Key::Escape) => Some(Shortcut::ClearFilter),
            (_, Key::Tab) => Some(Shortcut::Tab(m.shift)),
            (_, Key::F5) => Some(Shortcut::Refresh),
            (Focus::Address, Key::Enter) => Some(Shortcut::GoAddress),
            (Focus::Filter, Key::Enter) => Some(Shortcut::DeepSearch),
            (Focus::List, Key::Enter) => Some(Shortcut::Activate),
            (Focus::List, Key::Backspace) => Some(Shortcut::Parent),
            (Focus::Button, Key::Enter) => Some(Shortcut::ClickButton),
            _ => None,
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn docs_not_programs() {
            for x in ["a.txt", "Ảnh.JPG", "x.y.PdF"] {
                assert!(can_open(x.as_ref()));
            }
            for x in [
                "readme",
                "photo.jpg.exe",
                "a.pdf.lnk",
                "a.url",
                "a.js",
                "a.bat",
                "a.rdp",
                "a.svg",
                "a:stream.txt",
                "NUL.txt",
            ] {
                assert!(!can_open(x.as_ref()));
            }
        }
        #[test]
        fn reject_device_names() {
            for x in [
                "..",
                "a.",
                "a ",
                "C:",
                "COM1.txt",
                "LPT³.txt",
                "NUL .txt",
                "a\u{202e}txt",
                "CONOUT$",
                r"a\b",
                "a/b",
                "a|b",
            ] {
                assert!(!ordinary(x.as_ref()));
            }
            assert!(ordinary("component.txt".as_ref()));
        }
        #[test]
        fn neutralize_bidi() {
            let n = OsString::from("a\u{202e}txt");
            assert_eq!(label(&n), "a�txt");
            assert_eq!(n, "a\u{202e}txt");
        }
        #[test]
        fn search_literal() {
            let e = vec![
                Entry::new("ẢNH.PNG".into(), Kind::File, None, None),
                Entry::new("docs".into(), Kind::Dir, None, None),
                Entry::new("other".into(), Kind::Blocked, None, None),
            ];
            assert_eq!(matches(&e, "ảnh"), vec![0]);
            assert_eq!(matches(&e, "DOC"), vec![1]);
            assert!(matches(&e, "*").is_empty());
            assert_eq!(matches(&e, ""), vec![0, 1, 2]);
            assert_eq!(e[1].kind, Kind::Dir);
            assert_eq!(LIMIT, 4096);
        }

        #[test]
        fn history_back_forward_branch_cap() {
            use std::path::{Path, PathBuf};
            let mut h = History::default();
            for n in 0..45 {
                h.visit(Path::new(&format!("{n}")), Path::new(&format!("{}", n + 1)));
            }
            assert_eq!(h.back.len(), HISTORY_LIMIT);
            assert_eq!(h.peek(Travel::Back), Some(Path::new("44")));
            // Failing to load a target leaves both sides unchanged.
            assert_eq!(h.peek(Travel::Back), Some(Path::new("44")));
            h.commit(Travel::Back, PathBuf::from("45"));
            assert_eq!(h.peek(Travel::Forward), Some(Path::new("45")));
            h.commit(Travel::Forward, PathBuf::from("44"));
            h.commit(Travel::Back, PathBuf::from("45"));
            h.visit(Path::new("44"), Path::new("new"));
            assert_eq!(h.peek(Travel::Forward), None);
        }
        #[test]
        fn size_and_time_sort_stable_groups() {
            use std::time::{Duration, UNIX_EPOCH};
            let t = UNIX_EPOCH;
            let mut e = vec![
                Entry::new("b.txt".into(), Kind::File, Some(10), Some(t)),
                Entry::new(
                    "a.txt".into(),
                    Kind::File,
                    Some(20),
                    Some(t + Duration::from_secs(1)),
                ),
                Entry::new("zdir".into(), Kind::Dir, None, None),
                Entry::new("unknown".into(), Kind::File, None, None),
                Entry::new("blocked".into(), Kind::Blocked, None, None),
            ];
            for key in [SortKey::Size, SortKey::Modified] {
                order(
                    &mut e,
                    Sort {
                        key,
                        descending: true,
                    },
                );
                assert_eq!(
                    e.iter()
                        .map(|x| x.name.to_str().unwrap())
                        .collect::<Vec<_>>(),
                    ["zdir", "a.txt", "b.txt", "unknown", "blocked"]
                );
                order(
                    &mut e,
                    Sort {
                        key,
                        descending: false,
                    },
                );
                assert_eq!(
                    e.iter()
                        .map(|x| x.name.to_str().unwrap())
                        .collect::<Vec<_>>(),
                    ["zdir", "b.txt", "a.txt", "unknown", "blocked"]
                );
            }
            order(
                &mut e,
                Sort {
                    key: SortKey::Name,
                    descending: false,
                },
            );
            assert_eq!(e[1].name, "a.txt");
            assert_eq!(bytes_in_view(&e, &[1, 2, 3]), 30);
        }
        #[test]
        fn dates_utc() {
            use std::time::{Duration, UNIX_EPOCH};
            assert_eq!(modified_text(Some(UNIX_EPOCH)), "1970-01-01 00:00");
            assert_eq!(
                modified_text(Some(UNIX_EPOCH + Duration::from_secs(951782400))),
                "2000-02-29 00:00"
            );
            assert_eq!(
                modified_text(Some(
                    UNIX_EPOCH + Duration::from_secs(946684800 + 13 * 3600 + 51 * 60)
                )),
                "2000-01-01 13:51"
            );
            assert_eq!(modified_text(None), "--");
        }
        #[test]
        fn concise_sizes() {
            assert_eq!(size_text(0), "0 B");
            assert_eq!(size_text(1023), "1023 B");
            assert_eq!(size_text(1536), "1.5 KiB");
            assert_eq!(size_text(1048576), "1.0 MiB");
            assert_eq!(size_text(u64::MAX), "16.0 EiB");
        }

        #[test]
        fn pins_capacity_and_remove() {
            let mut p = Pins::default();
            for i in 0..PIN_LIMIT {
                assert_eq!(p.add(format!("dir{i}").into()), PinResult::Added);
            }
            assert_eq!(p.add("dir0".into()), PinResult::Duplicate);
            assert_eq!(p.add("extra".into()), PinResult::Full);
            assert!(p.remove(0));
            assert!(!p.remove(usize::MAX));
            assert_eq!(p.add("extra".into()), PinResult::Added);
            assert_eq!(p.paths().len(), PIN_LIMIT);
            assert_eq!(p.paths()[0], std::path::PathBuf::from("dir1"));
        }
        #[test]
        fn shortcuts_by_focus_and_modifiers() {
            let alt = Modifiers {
                alt: true,
                ..Default::default()
            };
            let ctrl = Modifiers {
                control: true,
                ..Default::default()
            };
            let ctrl_shift = Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            };
            let altgr = Modifiers {
                control: true,
                alt: true,
                ..Default::default()
            };
            let plain = Modifiers::default();
            assert_eq!(
                shortcut(Focus::List, Key::F, ctrl),
                Some(Shortcut::FocusFilter)
            );
            for f in [
                Focus::Root,
                Focus::List,
                Focus::Filter,
                Focus::Address,
                Focus::Combo,
                Focus::Button,
            ] {
                assert_eq!(
                    shortcut(f, Key::Left, alt),
                    Some(Shortcut::Travel(Travel::Back))
                );
                assert_eq!(
                    shortcut(f, Key::Right, alt),
                    Some(Shortcut::Travel(Travel::Forward))
                );
                assert_eq!(shortcut(f, Key::Up, alt), Some(Shortcut::Parent));
                assert_eq!(shortcut(f, Key::Left, altgr), None);
                assert_eq!(shortcut(f, Key::F5, plain), Some(Shortcut::Refresh));
            }
            assert_eq!(
                shortcut(Focus::List, Key::C, ctrl),
                Some(Shortcut::CopyPath)
            );
            assert_eq!(
                shortcut(Focus::List, Key::C, ctrl_shift),
                Some(Shortcut::CopyName)
            );
            assert_eq!(shortcut(Focus::Address, Key::C, ctrl), None);
            assert_eq!(shortcut(Focus::Filter, Key::Backspace, plain), None);
            assert_eq!(
                shortcut(Focus::List, Key::Backspace, plain),
                Some(Shortcut::Parent)
            );
            assert_eq!(
                shortcut(Focus::Address, Key::Enter, plain),
                Some(Shortcut::GoAddress)
            );
            assert_eq!(
                shortcut(Focus::Filter, Key::Enter, plain),
                Some(Shortcut::DeepSearch)
            );
            assert_eq!(shortcut(Focus::Combo, Key::Enter, plain), None);
            assert_eq!(shortcut(Focus::Other, Key::Left, alt), None);
            assert_eq!(shortcut(Focus::Combo, Key::Up, plain), None);
            assert_eq!(
                shortcut(Focus::Button, Key::Enter, plain),
                Some(Shortcut::ClickButton)
            );
            assert_eq!(
                shortcut(Focus::List, Key::D, alt),
                Some(Shortcut::FocusAddress)
            );
            assert_eq!(
                shortcut(Focus::List, Key::L, ctrl),
                Some(Shortcut::FocusFilter)
            );
            assert_eq!(shortcut(Focus::Combo, Key::Other, plain), None);
            assert_eq!(shortcut(Focus::ComboPopup, Key::Enter, plain), None);
            assert_eq!(shortcut(Focus::ComboPopup, Key::Left, alt), None);
            assert_eq!(
                shortcut(Focus::ComboPopup, Key::Tab, plain),
                Some(Shortcut::Tab(false))
            );
            assert_eq!(
                shortcut(
                    Focus::Root,
                    Key::Tab,
                    Modifiers {
                        shift: true,
                        ..plain
                    }
                ),
                Some(Shortcut::Tab(true))
            );
        }
        #[test]
        fn direction_label_is_contextual() {
            assert_eq!(direction_text(Sort::default()), "↑ A-Z");
            assert_eq!(
                direction_text(Sort {
                    key: SortKey::Name,
                    descending: true
                }),
                "↓ Z-A"
            );
            assert_eq!(
                direction_text(Sort {
                    key: SortKey::Size,
                    descending: false
                }),
                "↑ Small"
            );
            assert_eq!(
                direction_text(Sort {
                    key: SortKey::Modified,
                    descending: true
                }),
                "↓ New"
            );
        }

        #[test]
        fn cli_favorites_explicit() {
            let call = |args: &[&str]| parse_cli(args.iter().map(|s| OsString::from(*s)));
            let none = call(&[]).unwrap();
            assert!(none.start.is_none() && none.favorites.is_none());
            assert_eq!(
                call(&["folder"]).unwrap().start,
                Some(std::path::PathBuf::from("folder"))
            );
            assert!(call(&["--favorites"]).is_err());
            assert!(call(&["--unknown"]).is_err());
            assert!(call(&["folder", "--favorites", "x.toml"]).is_err());
            #[cfg(feature = "favorites-config")]
            {
                let a = call(&["--favorites", "x.toml", "folder"]).unwrap();
                assert_eq!(a.favorites, Some("x.toml".into()));
                assert_eq!(a.start, Some("folder".into()));
                assert!(call(&["--favorites", "x.toml", "--favorites", "y.toml"]).is_err());
            }
            #[cfg(not(feature = "favorites-config"))]
            assert!(call(&["--favorites", "x.toml"])
                .unwrap_err()
                .contains("omits"));
        }
        #[test]
        fn saved_session_mapping() {
            let saved = SavedFavorite {
                path: "saved".into(),
                label: None,
            };
            assert_eq!(saved.path, std::path::PathBuf::from("saved"));
            assert!(saved.label.is_none());
            assert_eq!(pin_row(0, 2, 1), Some(PinRow::Saved(0)));
            assert_eq!(pin_row(1, 2, 1), Some(PinRow::Saved(1)));
            assert_eq!(pin_row(2, 2, 1), Some(PinRow::Session(0)));
            assert_eq!(pin_row(0, 0, 1), Some(PinRow::Session(0)));
            assert_eq!(pin_row(3, 2, 1), None);
            assert_eq!(pin_row(usize::MAX, 2, 1), None);
        }
        #[cfg(feature = "favorites-config")]
        #[test]
        fn strict_saved_toml() {
            let valid = r#"
[[favorites]]
path = 'c:/Users/You/Documents'
label = "Tài liệu"
[[favorites]]
path = 'C:\Users\You\Documents\'
label = "Duplicate ignored"
[[favorites]]
path = 'D:\'
"#;
            let saved = parse_saved_favorites(valid).unwrap();
            assert_eq!(saved.len(), 2);
            assert_eq!(
                saved[0].path,
                std::path::PathBuf::from(r"C:\Users\You\Documents")
            );
            assert_eq!(saved[0].label.as_deref(), Some("Tài liệu"));
            assert_eq!(saved[1].path, std::path::PathBuf::from(r"D:\"));
            assert!(parse_saved_favorites("favorites=[]").unwrap().is_empty());
            assert!(parse_saved_favorites("[[favorites]]\npath='C:/foo'\ncommand='x'").is_err());
            assert!(parse_saved_favorites("[[favorites]]\npath='C:/foo'\nlabel=''").is_err());
            assert!(
                parse_saved_favorites("[[favorites]]\npath='C:/foo'\nlabel='a\u{202e}b'").is_err()
            );
            assert!(parse_saved_favorites(&" ".repeat(FAVORITES_CONFIG_CAP + 1)).is_err());
            let too_many = "[[favorites]]\npath='C:/foo'\n".repeat(SAVED_LIMIT + 1);
            assert!(parse_saved_favorites(&too_many).is_err());
        }
        #[cfg(feature = "favorites-config")]
        #[test]
        fn strict_local_shape() {
            for path in [
                r"\\server\share",
                r"\\?\C:\foo",
                r"C:foo",
                r"\foo",
                r"C:\..\foo",
                r"C:\foo:stream",
                r"C:\CON",
                r"C:\a\\b",
                r"C:\\",
                r"C:\a.",
                r"C:\a ",
                "C:\\a\u{202e}b",
                "C:\\folder\u{0000}x",
                "relative",
            ] {
                assert!(local_favorite_shape(path).is_none(), "{path:?}");
            }
            assert_eq!(
                local_favorite_shape("c:/Tài liệu/"),
                Some(r"C:\Tài liệu".into())
            );
            assert_eq!(local_favorite_shape(r"C:\"), Some(r"C:\".into()));
        }

        #[test]
        fn escape_filter_and_popup_ownership() {
            let plain = Modifiers::default();
            for focus in [
                Focus::Root,
                Focus::List,
                Focus::Address,
                Focus::Filter,
                Focus::Combo,
                Focus::Button,
            ] {
                assert_eq!(
                    shortcut(focus, Key::Escape, plain),
                    Some(Shortcut::ClearFilter)
                );
            }
            assert_eq!(shortcut(Focus::ComboPopup, Key::Escape, plain), None);
            assert_eq!(shortcut(Focus::Other, Key::Escape, plain), None);
            assert_eq!(
                shortcut(Focus::List, Key::Escape, Modifiers { alt: true, ..plain }),
                None
            );
            assert_eq!(
                shortcut(
                    Focus::Address,
                    Key::Escape,
                    Modifiers {
                        control: true,
                        ..plain
                    }
                ),
                None
            );
        }
        #[test]
        fn selected_exact_metadata_and_unknowns() {
            use std::time::{Duration, UNIX_EPOCH};
            let d = SelectedDetails {
                kind: Kind::File,
                bytes: Some(123456789),
                modified: Some(UNIX_EPOCH + Duration::from_secs(3661)),
                attributes: Some(Attributes {
                    read_only: true,
                    hidden: false,
                }),
            };
            assert_eq!(
                selected_status(d),
                "File | 123456789 B | 1970-01-01 01:01:01Z | R:Y H:N"
            );
            assert_eq!(
                selected_status(SelectedDetails {
                    kind: Kind::Dir,
                    ..d
                }),
                "Folder | -- | 1970-01-01 01:01:01Z | R:Y H:N"
            );
            assert_eq!(
                selected_status(SelectedDetails {
                    kind: Kind::Blocked,
                    ..d
                }),
                "Unavailable | -- | -- | R:? H:?"
            );
            assert_eq!(
                selected_status(SelectedDetails {
                    kind: Kind::File,
                    bytes: None,
                    modified: None,
                    attributes: None
                }),
                "File | -- | -- | R:? H:?"
            );
            assert!(selected_status(SelectedDetails {
                bytes: Some(u64::MAX),
                ..d
            })
            .contains("18446744073709551615 B"));
        }
        #[test]
        fn explorer_selection_exact_fragment() {
            // Explorer parses its own comma-delimited switch grammar; the
            // helper emits exactly one narrowly scoped application argument.
            let p = r"C:\Program Files\Tài liệu\test app.exe";
            assert_eq!(
                explorer_select_fragment(p.as_ref()).unwrap(),
                OsString::from(r#"/select,"C:\Program Files\Tài liệu\test app.exe""#)
            );
            assert_eq!(
                explorer_select_fragment("d:/A B/file.zip".as_ref()).unwrap(),
                OsString::from(r#"/select,"D:\A B\file.zip""#)
            );
        }
        #[test]
        fn explorer_selection_rejects_ambiguity() {
            for p in [
                r"\\server\share\item",
                r"\\?\C:\x",
                r"C:foo",
                r"C:\",
                r"C:\folder\",
                r"C:\a,b\file.exe",
                r"C:\a\file,name.txt",
                r"C:\%USERPROFILE%\file.exe",
                r"C:\file%name.exe",
                r"C:\a\file:stream",
                r"C:\..\file",
                r"C:\.\file",
                r"C:\NUL",
                r"C:\a\\b",
                r#"C:\a"b"#,
                "C:\\a\nb",
                "C:\\a\u{202e}b",
                "relative.exe",
                "C:\\foo.",
            ] {
                assert!(explorer_select_fragment(p.as_ref()).is_err(), "{p:?}");
            }
        }

        #[test]
        fn fm_theme_flags_and_defaults() {
            let call = |args: &[&str]| parse_cli(args.iter().map(|s| OsString::from(*s)));
            let d = call(&[]).unwrap();
            assert_eq!(d.theme, FmTheme::Dark);
            assert!(d.glass);
            let light = call(&["--theme", "light", "--no-glass", "folder"]).unwrap();
            assert_eq!(light.theme, FmTheme::Light);
            assert!(!light.glass);
            assert_eq!(light.start, Some("folder".into()));
            assert!(call(&["--theme", "blue"]).is_err());
            assert!(call(&["--theme", "light", "--theme", "dark"]).is_err());
            assert!(call(&["--glass", "--no-glass"]).is_err());
            assert!(call(&["folder", "--theme", "light"]).is_err());
            #[cfg(feature = "favorites-config")]
            assert_eq!(
                call(&["--glass", "--favorites", "x.toml", "--theme", "light"])
                    .unwrap()
                    .favorites,
                Some("x.toml".into())
            );
        }
        #[test]
        fn report_cells_and_column_sort() {
            let t = std::time::UNIX_EPOCH;
            let e = Entry::new("Tài liệu.PDF".into(), Kind::File, Some(1536), Some(t));
            assert_eq!(
                view_cells(&e),
                ["Tài liệu.PDF", "1.5 KiB", "1970-01-01 00:00"]
            );
            let dir = Entry::new("Folder".into(), Kind::Dir, Some(999), None);
            assert_eq!(view_cells(&dir), ["Folder", "Folder", "--"]);
            let sort = sort_from_column(Sort::default(), 0).unwrap();
            assert_eq!(sort.key, SortKey::Name);
            assert!(sort.descending);
            let by_size = sort_from_column(sort, 1).unwrap();
            assert_eq!(by_size.key, SortKey::Size);
            assert!(!by_size.descending);
            assert_eq!(sort_from_column(by_size, 2).unwrap().key, SortKey::Modified);
            assert!(sort_from_column(sort, -1).is_none());
            assert!(sort_from_column(sort, 3).is_none());
        }
        #[test]
        fn palette_solid_text_contrast() {
            fn lum(rgb: u32) -> f64 {
                let c = |s: u32| {
                    let x = ((rgb >> s) & 255) as f64 / 255.;
                    if x <= 0.04045 {
                        x / 12.92
                    } else {
                        ((x + 0.055) / 1.055).powf(2.4)
                    }
                };
                0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0)
            }
            for theme in [FmTheme::Dark, FmTheme::Light] {
                let p = palette(theme);
                for (fg, bg) in [
                    (p.text, p.background),
                    (p.text, p.surface),
                    (p.text, p.raised),
                    (p.text, p.pressed),
                    (p.muted, p.raised),
                    (p.selected_text, p.selection),
                ] {
                    let a = lum(fg);
                    let b = lum(bg);
                    assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5);
                }
            }
        }

        #[test]
        fn compact_two_rows_fit_reference_sizes() {
            for w in [900, 1024, 1280, 1920] {
                for dpi in [96, 120, 144, 192] {
                    let client = w - 16 * dpi as i32 / 96;
                    let l = fm_layout(client, 720, dpi).unwrap();
                    for row in [l.first, l.second] {
                        for b in row {
                            assert!(b.w > 0 && b.h > 0 && b.x >= 0 && b.x + b.w <= client);
                        }
                        assert!(row
                            .windows(2)
                            .all(|pair| pair[0].x + pair[0].w <= pair[1].x));
                    }
                    assert!(l.first[0].y + l.first[0].h < l.second[0].y);
                    assert!(l.second[0].y + l.second[0].h < l.list.y);
                    assert!(l.list.y + l.list.h < l.status.y);
                    assert_eq!(l.status.h, 24 * dpi as i32 / 96);
                    assert!(l.columns.iter().all(|w| *w > 0));
                }
            }
            assert!(fm_layout(200, 200, 96).is_none());
        }
        #[test]
        fn neutral_palette_and_glyph_kinds() {
            let dark = palette(FmTheme::Dark);
            assert_eq!(dark.surface, 0x1e2025);
            assert_eq!(dark.raised, 0x26282e);
            assert_eq!(dark.text, 0xd8dce3);
            assert_eq!(dark.border, 0x383c45);
            assert_eq!(colorref_rgb(dark.surface), 0x25201e);
            assert_eq!(colorref_rgb(dark.raised), 0x2e2826);
            assert_eq!(colorref_rgb(dark.text), 0xe3dcd8);
            assert_eq!(entry_icon(Kind::Dir), 0);
            assert_eq!(entry_icon(Kind::File), 1);
            assert_eq!(entry_icon(Kind::Blocked), 2);
        }

        #[test]
        fn explicit_windows_cli_path_survives_theme() {
            for path in [
                r"C:\",
                r"D:\",
                r"D:\UIT\lite-shell\lite-shell-v0.1",
                r"D:\Tài liệu\Folder name",
            ] {
                let args =
                    parse_cli(["--theme", "dark", path].into_iter().map(OsString::from)).unwrap();
                assert_eq!(args.theme, FmTheme::Dark);
                assert_eq!(args.start.unwrap().as_os_str(), OsStr::new(path));
                assert_eq!(
                    directory_form(OsStr::new(path)),
                    Ok(DirectoryForm::DriveAbsolute)
                );
            }
        }
        #[test]
        fn duplicate_reports_a_failed_new_launch() {
            assert!(ensure_new_instance(false).is_ok());
            let error = ensure_new_instance(true).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
            assert!(error.to_string().contains("No new window was opened"));
        }
        #[test]
        fn directory_address_grammar_and_startup_gate() {
            for p in [".", r"folder\Tài liệu", "relative path"] {
                assert_eq!(directory_form(p.as_ref()), Ok(DirectoryForm::Relative));
            }
            for p in [
                "",
                r"D:relative",
                r"\root",
                r"\\server\folder",
                r"\\?\D:\folder",
                r"D:\..\file",
                r"D:\CON",
                r"D:\file:ads",
                "D:\\foo\u{202e}bar",
            ] {
                assert!(directory_form(p.as_ref()).is_err(), "{p:?}");
            }
            assert_eq!(
                go_address_intent(false, r"D:\UIT".as_ref()),
                GoAddress::IgnoreBeforeReady
            );
            assert_eq!(
                go_address_intent(true, "".as_ref()),
                GoAddress::RestoreCurrent
            );
            assert_eq!(
                go_address_intent(true, r"D:\UIT".as_ref()),
                GoAddress::Navigate
            );
            assert!(!navigation_events_allowed(false, false));
            assert!(!navigation_events_allowed(true, true));
            assert!(navigation_events_allowed(true, false));
        }
        #[cfg(windows)]
        #[test]
        fn windows_path_semantics_compile_and_run() {
            use std::path::{Component, Path, Prefix};
            for p in [r"C:\", r"D:\", r"D:\Tài liệu\Folder name"] {
                let path = Path::new(p);
                assert!(path.is_absolute());
                assert!(
                    matches!(path.components().next(),Some(Component::Prefix(x))if matches!(x.kind(),Prefix::Disk(_)))
                );
                assert_eq!(
                    directory_form(path.as_os_str()),
                    Ok(DirectoryForm::DriveAbsolute)
                );
            }
            assert!(!Path::new(r"D:relative").is_absolute());
            assert_eq!(
                Path::new(r"D:\UIT").join("Folder name"),
                Path::new(r"D:\UIT\Folder name")
            );
        }

        #[test]
        fn search_relative_and_generation_guards() {
            assert!(safe_search_relative(r"folder\Tài liệu.txt".as_ref()));
            assert!(safe_search_relative("folder/nested/file.txt".as_ref()));
            for p in [
                "",
                "../escape",
                r"\root",
                r"C:\folder",
                r"\\server\file",
                r"folder\..\outside",
                r"folder\NUL",
                r"folder\file:ads",
            ] {
                assert!(!safe_search_relative(p.as_ref()), "{p:?}");
            }
            assert!(!safe_search_relative("x".repeat(4097).as_ref()));
            assert!(search_event_current(Some(7), 7, 7));
            assert!(!search_event_current(None, 7, 7));
            assert!(!search_event_current(Some(8), 7, 7));
            assert!(!search_event_current(Some(8), 8, 7));
            assert_eq!(
                shortcut(Focus::Filter, Key::Enter, Modifiers::default()),
                Some(Shortcut::DeepSearch)
            );
        }
    }
}
