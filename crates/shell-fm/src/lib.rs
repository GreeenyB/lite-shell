//! Standalone local directory browser, without a shell command interpreter.
#![deny(unsafe_op_in_unsafe_fn)]
#[cfg(all(windows, feature = "fm"))]
mod native;
#[cfg(all(windows, feature = "fm"))]
pub use native::{run, show_error};
#[cfg(any(test, all(windows, feature = "fm")))]
mod model {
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
    }
    pub fn label(s: &OsStr) -> String {
        // Preserve actual OsString separately so no operation uses a lossy display name.
        s.to_string_lossy().chars().map(|c|if c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'){'�'}else{c}).collect()
    }
    pub fn ordinary(s: &OsStr) -> bool {
        let s = s.to_string_lossy();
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
    pub fn matches(entries: &[Entry], q: &str) -> Vec<usize> {
        let q = q.to_lowercase();
        entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || label(&e.name).to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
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
                Entry {
                    name: "ẢNH.PNG".into(),
                    kind: Kind::File,
                },
                Entry {
                    name: "docs".into(),
                    kind: Kind::Dir,
                },
                Entry {
                    name: "other".into(),
                    kind: Kind::Blocked,
                },
            ];
            assert_eq!(matches(&e, "ảnh"), vec![0]);
            assert_eq!(matches(&e, "DOC"), vec![1]);
            assert!(matches(&e, "*").is_empty());
            assert_eq!(matches(&e, ""), vec![0, 1, 2]);
            assert_eq!(e[1].kind, Kind::Dir);
            assert_eq!(LIMIT, 4096);
        }
    }
}
