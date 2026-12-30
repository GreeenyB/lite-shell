//! End-to-end no-GUI CLI tests. These commands exercise the same parser and
//! file loader as the app entry point, without starting the desktop adapter.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
struct Scratch(PathBuf);
static ID: AtomicUsize = AtomicUsize::new(0);
impl Scratch {
    fn new() -> Self {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lite-config-test-{}-{}-{}",
            std::process::id(),
            t,
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_lite-shell"))
}
fn check(path: &Path) -> Output {
    bin().arg("--check-config").arg(path).output().unwrap()
}
#[test]
fn print_roundtrip_and_read_only() {
    let out = bin().arg("--print-default-config").output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let cfg = std::str::from_utf8(&out.stdout).unwrap();
    assert_eq!(
        shell_core::Config::parse(cfg).unwrap(),
        shell_core::Config::default()
    );
    let temp = Scratch::new();
    let path = temp.file("with spaces.toml", &out.stdout);
    let checked = check(&path);
    assert!(checked.status.success(), "{:?}", checked);
    assert!(String::from_utf8_lossy(&checked.stdout).contains("Config OK"));
    assert_eq!(fs::read(path).unwrap(), out.stdout);
}
#[test]
fn reject_wrong_position_and_invalid_clock() {
    let temp = Scratch::new();
    let path = temp.file("invalid.toml", b"position = 'bottom'");
    let x = check(&path);
    assert_eq!(x.status.code(), Some(1));
    let msg = String::from_utf8_lossy(&x.stderr);
    assert!(
        msg.contains("position") && msg.contains("edge") && msg.contains("--print-default-config"),
        "{msg}"
    );
    let path = temp.file("clock.toml", b"clock_format = 'long arbitrary custom'");
    assert_eq!(check(&path).status.code(), Some(1));
}
#[test]
fn rejects_unreadable_types_and_oversized_input() {
    let temp = Scratch::new();
    for p in [
        temp.0.clone(),
        temp.0.join("not-present.toml"),
        temp.file("not-utf8.toml", [0xf0, 0xff]),
        temp.file("over-cap.toml", vec![b' '; shell_core::CONFIG_CAP + 1]),
    ] {
        assert_eq!(check(&p).status.code(), Some(1), "{p:?}");
    }
}
#[test]
fn no_conflicting_modes() {
    let temp = Scratch::new();
    let path = temp.file("valid.toml", b"edge = 'top'");
    // Must reject before any GUI code can be reached, even on Windows.
    for x in [
        bin()
            .arg("--print-default-config")
            .arg("--replace-bar")
            .output()
            .unwrap(),
        bin()
            .arg("--check-config")
            .arg(&path)
            .arg("--try")
            .output()
            .unwrap(),
    ] {
        assert_eq!(x.status.code(), Some(1));
    }
}
#[cfg(unix)]
#[test]
fn no_symlink_follow() {
    let temp = Scratch::new();
    let real = temp.file("actual.toml", b"edge = 'top'");
    let link = temp.0.join("alias.toml");
    std::os::unix::fs::symlink(real, &link).unwrap();
    assert_eq!(check(&link).status.code(), Some(1));
}

#[test]
fn literal_wrong_key_gets_matching_cli_hint() {
    let temp = Scratch::new();
    let wrong = temp.file("clock.toml", b"clock='hm'");
    let out = check(&wrong);
    assert_eq!(out.status.code(), Some(1));
    let msg = String::from_utf8_lossy(&out.stderr);
    assert!(
        msg.contains("Hint: use top-level clock_format =")
            && !msg.contains("Hint: use top-level edge ="),
        "{msg}"
    );
    let wrong = temp.file("foo.toml", b"my_position='clock'");
    let out = check(&wrong);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Hint: check the key spelling"));
}
