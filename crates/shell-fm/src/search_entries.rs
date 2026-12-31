//! Explicit search worker directory enumeration. The caller checks each
//! directory's local path and full ancestor chain before opening, and checks
//! again before actions; enumeration is not a sandbox against path races.
use std::{ffi::OsString, io, path::Path, time::SystemTime};

#[derive(Debug)]
pub(crate) struct SearchEntry {
    pub(crate) name: OsString,
    pub(crate) is_dir: bool,
    /// Reparse/symlink, special, offline or recall object: do not traverse.
    pub(crate) is_reparse: bool,
    /// File bytes only, not a directory length.
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
}

#[cfg(any(windows, test))]
mod metadata {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    pub(super) fn combine(high: u32, low: u32) -> u64 {
        (u64::from(high) << 32) | u64::from(low)
    }

    const EPOCH_1601_TO_1970_TICKS: u64 = 116_444_736_000_000_000;
    const TICKS_PER_SECOND: u64 = 10_000_000;

    pub(super) fn last_write(high: u32, low: u32) -> Option<SystemTime> {
        let ticks = combine(high, low);
        // Zero = unsupported last-write timestamp. Reject sentinel/out of
        // valid FILETIME conversion range; preserve nonzero pre-1970 dates.
        if ticks == 0 || ticks > i64::MAX as u64 {
            return None;
        }
        let delta = ticks.abs_diff(EPOCH_1601_TO_1970_TICKS);
        let duration = Duration::new(
            delta / TICKS_PER_SECOND,
            ((delta % TICKS_PER_SECOND) * 100) as u32,
        );
        if ticks < EPOCH_1601_TO_1970_TICKS {
            UNIX_EPOCH.checked_sub(duration)
        } else {
            UNIX_EPOCH.checked_add(duration)
        }
    }

    // WinNT.h attribute constants: reparse, device, offline, recall-on-open,
    // recall-on-data-access. Do not open content or trigger a recall.
    const BLOCKED: u32 = 0x400 | 0x40 | 0x1000 | 0x40000 | 0x400000;
    pub(super) fn classify(attrs: u32) -> (bool, bool) {
        (attrs & 0x10 != 0, attrs & BLOCKED != 0)
    }

    pub(super) fn name_units(buf: &[u16]) -> io::Result<Option<&[u16]>> {
        let end = buf
            .iter()
            .position(|v| *v == 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Unterminated find name"))?;
        match &buf[..end] {
            [] => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Empty find name",
            )),
            [46] | [46, 46] => Ok(None),
            name => Ok(Some(name)),
        }
    }

    pub(super) fn unsupported_large_fetch(code: Option<i32>) -> bool {
        // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_INVALID_PARAMETER.
        // Never retry for nonexistent paths, permissions or sharing errors.
        matches!(code, Some(1 | 50 | 87))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn exact_metadata_and_unknown_times() {
            assert_eq!(combine(1, 17), 4_294_967_313);
            assert_eq!(combine(u32::MAX, u32::MAX), u64::MAX);
            assert_eq!(classify(0x80), (false, false));
            assert_eq!(classify(0x10), (true, false));
            for attrs in [0x400, 0x40, 0x1000, 0x40000, 0x400000] {
                assert_eq!(classify(attrs), (false, true));
                assert_eq!(classify(attrs | 0x10), (true, true));
            }
            let convert = |ticks: u64| last_write((ticks >> 32) as u32, ticks as u32);
            assert_eq!(convert(0), None);
            assert_eq!(convert(u64::MAX), None);
            assert_eq!(convert(EPOCH_1601_TO_1970_TICKS), Some(UNIX_EPOCH));
            assert_eq!(
                convert(EPOCH_1601_TO_1970_TICKS + 12_345_678),
                UNIX_EPOCH.checked_add(Duration::new(1, 234_567_800))
            );
            assert_eq!(
                convert(EPOCH_1601_TO_1970_TICKS - 1),
                UNIX_EPOCH.checked_sub(Duration::from_nanos(100))
            );
        }

        #[test]
        fn bounded_utf16_and_dot_entries() {
            let mut buf = [0u16; 260];
            buf[..4].copy_from_slice(&[0x0110, 0xd83d, 0xdcbe, 0xd800]);
            // Exact, including potentially invalid Unicode; the caller rejects
            // nonordinary actionable names instead of using a lossy label.
            assert_eq!(name_units(&buf).unwrap(), Some(&buf[..4]));
            assert!(name_units(&[65, 66]).is_err());
            assert!(name_units(&[0]).is_err());
            assert_eq!(name_units(&[46, 0]).unwrap(), None);
            assert_eq!(name_units(&[46, 46, 0]).unwrap(), None);
            assert_eq!(name_units(&[46, 65, 0]).unwrap(), Some(&[46, 65][..]));
            buf.fill(65);
            buf[259] = 0;
            assert_eq!(name_units(&buf).unwrap().unwrap().len(), 259);
        }

        #[test]
        fn fallback_only_optional_flag_unsupported() {
            for code in [1, 50, 87] {
                assert!(unsupported_large_fetch(Some(code)));
            }
            for code in [2, 3, 5, 18, 32, 123, 206, 995] {
                assert!(!unsupported_large_fetch(Some(code)));
            }
            assert!(!unsupported_large_fetch(None));
        }
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::model::ordinary;
    use metadata::{classify, combine, last_write, name_units, unsupported_large_fetch};
    use std::{
        fs,
        mem::zeroed,
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            fs::MetadataExt,
        },
        path::{Component, PathBuf, Prefix},
        ptr::null,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::*,
    };

    fn invalid(message: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, message)
    }

    /// Only an internally generated extended-length drive path is allowed.
    /// It is made of validated ordinary components and a final literal '*'.
    fn match_pattern(path: &Path) -> io::Result<Vec<u16>> {
        let mut parts = path.components();
        let drive = match parts.next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) if d.is_ascii_alphabetic() => d.to_ascii_uppercase(),
                _ => return Err(invalid("Unsupported search directory")),
            },
            _ => return Err(invalid("Absolute local directory required")),
        };
        if parts.next() != Some(Component::RootDir) {
            return Err(invalid("Absolute local directory required"));
        }
        let root = [u16::from(drive), 58, 92, 0];
        let mut out = vec![92u16, 92, 63, 92, u16::from(drive), 58, 92];
        const MAX_PATTERN_UNITS: usize = 32767;
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(invalid("Unsupported search path component"));
            };
            if !ordinary(name) {
                return Err(invalid("Unsupported search path component"));
            }
            for unit in name.encode_wide() {
                if out.len() >= MAX_PATTERN_UNITS - 3 {
                    return Err(invalid("Search directory path too long"));
                }
                out.push(unit);
            }
            out.push(92);
        }
        if out.len() > MAX_PATTERN_UNITS - 2 {
            return Err(invalid("Search directory path too long"));
        }
        out.extend([42, 0]);
        if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6) {
            return Err(invalid(
                "Search directory is not on a supported local drive",
            ));
        }
        Ok(out)
    }

    fn checked_dir(path: &Path) -> io::Result<()> {
        let md = fs::symlink_metadata(path)?;
        let (_, blocked) = classify(md.file_attributes());
        if blocked || md.file_type().is_symlink() || !md.is_dir() {
            return Err(invalid("Search target is not an ordinary local directory"));
        }
        Ok(())
    }

    struct Find(HANDLE);
    impl Drop for Find {
        fn drop(&mut self) {
            unsafe { FindClose(self.0) };
        }
    }

    fn begin(pattern: &[u16], flags: u32) -> io::Result<(Find, WIN32_FIND_DATAW)> {
        let mut data: WIN32_FIND_DATAW = unsafe { zeroed() };
        // https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-findfirstfileexw
        let h = unsafe {
            FindFirstFileExW(
                pattern.as_ptr(),
                FindExInfoBasic,
                (&mut data as *mut WIN32_FIND_DATAW).cast(),
                FindExSearchNameMatch,
                null(),
                flags,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok((Find(h), data))
    }

    pub(crate) struct SearchEntries {
        handle: Option<Find>,
        first: Option<WIN32_FIND_DATAW>,
        directory: PathBuf,
    }

    pub(crate) fn read_dir(path: &Path) -> io::Result<SearchEntries> {
        let pattern = match_pattern(path)?;
        // Caller validates full chain; check leaf immediately before I/O.
        checked_dir(path)?;
        let opened = match begin(&pattern, FIND_FIRST_EX_LARGE_FETCH) {
            Err(error) if unsupported_large_fetch(error.raw_os_error()) => {
                checked_dir(path)?;
                begin(&pattern, 0)
            }
            result => result,
        };
        let (handle, first) = match opened {
            Ok((handle, first)) => (Some(handle), Some(first)),
            Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {
                // No wildcard matches can also mean the folder vanished.
                // Recheck before calling this an empty directory.
                checked_dir(path)?;
                (None, None)
            }
            Err(error) => return Err(error),
        };
        Ok(SearchEntries {
            handle,
            first,
            directory: path.to_owned(),
        })
    }

    impl Iterator for SearchEntries {
        type Item = io::Result<SearchEntry>;
        fn next(&mut self) -> Option<Self::Item> {
            loop {
                let mut data;
                if let Some(first) = self.first.take() {
                    data = first;
                } else {
                    let handle = self.handle.as_ref()?;
                    data = unsafe { zeroed() };
                    // https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-findnextfilew
                    if unsafe { FindNextFileW(handle.0, &mut data) } == 0 {
                        let error = io::Error::last_os_error();
                        // Close on every terminal outcome; also Drop on
                        // cancellation or early return.
                        self.handle = None;
                        if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                            return checked_dir(&self.directory).err().map(Err);
                        }
                        return Some(Err(error));
                    }
                }
                let units = match name_units(&data.cFileName) {
                    Ok(Some(name)) => name,
                    Ok(None) => continue,
                    Err(error) => return Some(Err(error)),
                };
                let (is_dir, is_reparse) = classify(data.dwFileAttributes);
                return Some(Ok(SearchEntry {
                    name: OsString::from_wide(units),
                    is_dir,
                    is_reparse,
                    size: if is_dir || is_reparse {
                        0
                    } else {
                        combine(data.nFileSizeHigh, data.nFileSizeLow)
                    },
                    modified: if is_reparse {
                        None
                    } else {
                        last_write(
                            data.ftLastWriteTime.dwHighDateTime,
                            data.ftLastWriteTime.dwLowDateTime,
                        )
                    },
                }));
            }
        }
    }
}

#[cfg(not(windows))]
mod native {
    use super::*;
    use std::{fs, path::PathBuf};

    fn checked_dir(path: &Path) -> io::Result<()> {
        let md = fs::symlink_metadata(path)?;
        if md.file_type().is_symlink() || !md.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Search target is not an ordinary directory",
            ));
        }
        Ok(())
    }

    pub(crate) struct SearchEntries {
        items: Option<fs::ReadDir>,
        directory: PathBuf,
    }

    pub(crate) fn read_dir(path: &Path) -> io::Result<SearchEntries> {
        checked_dir(path)?;
        Ok(SearchEntries {
            items: Some(fs::read_dir(path)?),
            directory: path.to_owned(),
        })
    }

    impl Iterator for SearchEntries {
        type Item = io::Result<SearchEntry>;
        fn next(&mut self) -> Option<Self::Item> {
            let entry = match self.items.as_mut()?.next() {
                Some(Ok(entry)) => entry,
                Some(Err(error)) => return Some(Err(error)),
                None => {
                    self.items = None;
                    return checked_dir(&self.directory).err().map(Err);
                }
            };
            // Portable fallback only. Windows does not open individual files
            // for metadata; it uses the returned WIN32_FIND_DATAW.
            let md = match fs::symlink_metadata(entry.path()) {
                Ok(md) => md,
                Err(error) => return Some(Err(error)),
            };
            let ty = md.file_type();
            let is_dir = ty.is_dir();
            let is_reparse = ty.is_symlink() || !(ty.is_file() || is_dir);
            Some(Ok(SearchEntry {
                name: entry.file_name(),
                is_dir,
                is_reparse,
                size: if ty.is_file() { md.len() } else { 0 },
                modified: if is_reparse { None } else { md.modified().ok() },
            }))
        }
    }
}

pub(crate) use native::read_dir;

// Use the same classification for every ancestor of a directory and its
// enumerated entries: explicit paths must not bypass offline/recall policy.
#[cfg(windows)]
pub(super) fn blocked_attributes(attrs: u32) -> bool {
    metadata::classify(attrs).1
}
