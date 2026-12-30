//! Platform-independent configuration, command line and module contracts.
#![forbid(unsafe_code)]
use serde::Deserialize;
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fmt,
    path::PathBuf,
};
pub const CONFIG_CAP: usize = 16 * 1024;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Modules {
    pub bar: bool,
    pub fm: bool,
}
impl Default for Modules {
    fn default() -> Self {
        Self {
            bar: true,
            fm: true,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Only has effect with --replace-bar; never removes native secondary bars by default.
    pub hide_secondary: bool,
    pub theme: Theme,
    pub modules: Modules,
}
impl Config {
    pub fn parse(s: &str) -> Result<Self> {
        if s.len() > CONFIG_CAP {
            return Err(Error("config exceeds 16 KiB".into()));
        }
        toml::from_str(s.trim_start_matches('\u{feff}'))
            .map_err(|e| Error(format!("Invalid config: {e}")))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Try,
    Replace,
    Restore,
    Files(Option<PathBuf>),
    Watchdog(u32),
    Help,
    Version,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cli {
    pub mode: Mode,
    pub config: Option<PathBuf>,
}
pub fn parse_cli<I: IntoIterator<Item = OsString>>(args: I) -> Result<Cli> {
    let mut it = args.into_iter().peekable();
    let mut mode = None;
    let mut config = None;
    while let Some(a) = it.next() {
        let flag = a.to_str().ok_or_else(|| Error("invalid option".into()))?;
        let new = match flag {
            "--try" => Mode::Try,
            "--replace-bar" => Mode::Replace,
            "--restore" => Mode::Restore,
            "--help" | "-h" => Mode::Help,
            "--version" | "-V" => Mode::Version,
            "--fm" => {
                let path = it
                    .next_if(|p| !p.to_string_lossy().starts_with('-'))
                    .map(PathBuf::from);
                Mode::Files(path)
            }
            "--config" => {
                let p = it
                    .next()
                    .filter(|p| !p.is_empty() && !p.to_string_lossy().starts_with('-'))
                    .ok_or_else(|| Error("--config needs a local file path".into()))?;
                if config.replace(p.into()).is_some() {
                    return Err(Error("duplicate --config".into()));
                }
                continue;
            }
            "--watchdog" => {
                let p = it
                    .next()
                    .and_then(|s| s.to_str()?.parse::<u32>().ok())
                    .filter(|&p| p != 0)
                    .ok_or_else(|| Error("invalid watchdog args".into()))?;
                Mode::Watchdog(p)
            }
            _ => return Err(Error(format!("Unknown option {flag:?}; try --help"))),
        };
        if mode.replace(new).is_some() {
            return Err(Error("Choose only one operating mode".into()));
        }
    }
    let mode = mode.unwrap_or(Mode::Try);
    if matches!(mode, Mode::Watchdog(_) | Mode::Restore) && config.is_some() {
        return Err(Error("Recovery modes do not use config".into()));
    }
    Ok(Cli { mode, config })
}
pub fn parse_args(args: &[&str]) -> Result<Cli> {
    parse_cli(args.iter().map(|v| OsStr::new(v).to_os_string()))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: isize,
    pub title: String,
}
#[derive(Default)]
pub struct State {
    pub windows: Vec<WindowInfo>,
    pub files_enabled: bool,
    pub clock: String,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    OpenFiles,
    ToggleWindow(isize),
    Quit,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Click(usize),
    Tick,
    Shutdown,
}
#[derive(Default)]
pub struct ActionBus(VecDeque<Action>);
impl ActionBus {
    pub fn push(&mut self, a: Action) -> Result<()> {
        if self.0.len() >= 64 {
            Err(Error("action queue full".into()))
        } else {
            self.0.push_back(a);
            Ok(())
        }
    }
    pub fn pop(&mut self) -> Option<Action> {
        self.0.pop_front()
    }
}
#[derive(Default)]
pub struct Context {
    pub state: State,
    pub bus: ActionBus,
}
#[derive(Default)]
pub struct View {
    pub labels: Vec<String>,
}
pub trait Module {
    fn init(&mut self, c: &mut Context) -> Result<()>;
    fn on_event(&mut self, event: &Event, c: &mut Context) -> Result<()>;
    fn render(&self, state: &State) -> View;
    fn shutdown(&mut self, c: &mut Context);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_arguments_safe() {
        assert_eq!(parse_args(&[]).unwrap().mode, Mode::Try)
    }
    #[test]
    fn explicit_modes() {
        for (s, m) in [
            ("--try", Mode::Try),
            ("--replace-bar", Mode::Replace),
            ("--restore", Mode::Restore),
            ("--version", Mode::Version),
            ("--help", Mode::Help),
        ] {
            assert_eq!(parse_args(&[s]).unwrap().mode, m)
        }
    }
    #[test]
    fn fm_arg() {
        assert_eq!(
            parse_args(&["--fm", "dossier été"]).unwrap().mode,
            Mode::Files(Some("dossier été".into()))
        )
    }
    #[test]
    fn bare_fm_leaves_switch() {
        let c = parse_args(&["--fm", "--config", "c.toml"]).unwrap();
        assert_eq!(c.mode, Mode::Files(None));
        assert_eq!(c.config, Some("c.toml".into()))
    }
    #[test]
    fn conflicting_modes() {
        assert!(parse_args(&["--try", "--replace-bar"]).is_err())
    }
    #[test]
    fn unknown_cli_rejected() {
        assert!(parse_args(&["--install"]).is_err())
    }
    #[test]
    fn missing_paths() {
        assert!(parse_args(&["--config"]).is_err());
        assert!(parse_args(&["--config", "--try"]).is_err())
    }
    #[test]
    fn dupe_config() {
        assert!(parse_args(&["--config", "one", "--config", "two"]).is_err())
    }
    #[test]
    fn reserved_mode() {
        assert!(parse_args(&["--watchdog", "0"]).is_err());
        assert!(parse_args(&["--watchdog", "3", "--config", "a"]).is_err())
    }
    #[test]
    fn config_default() {
        assert_eq!(Config::parse("").unwrap(), Config::default())
    }
    #[test]
    fn theme_and_runtime_gate() {
        let c = Config::parse("theme='light'\n[modules]\nfm=false").unwrap();
        assert_eq!(c.theme, Theme::Light);
        assert!(!c.modules.fm && c.modules.bar)
    }
    #[test]
    fn rejects_typos() {
        for s in [
            "theme='neon'",
            "modules.fms=true",
            "bar=false",
            "theme=1",
            "[modules]\nfm=1",
        ] {
            assert!(Config::parse(s).is_err(), "{s}")
        }
    }
    #[test]
    fn bounded_config() {
        assert!(Config::parse(&" ".repeat(CONFIG_CAP + 1)).is_err())
    }
    #[test]
    fn bom() {
        assert_eq!(
            Config::parse("\u{feff}theme='light'").unwrap().theme,
            Theme::Light
        )
    }
    #[test]
    fn fifo() {
        let mut q = ActionBus::default();
        q.push(Action::ToggleWindow(7)).unwrap();
        q.push(Action::Quit).unwrap();
        assert_eq!(q.pop(), Some(Action::ToggleWindow(7)));
        assert_eq!(q.pop(), Some(Action::Quit));
        assert_eq!(q.pop(), None)
    }
    #[test]
    fn backpressure() {
        let mut q = ActionBus::default();
        for _ in 0..64 {
            q.push(Action::OpenFiles).unwrap()
        }
        assert!(q.push(Action::Quit).is_err());
        q.pop();
        assert!(q.push(Action::Quit).is_ok())
    }
}

#[cfg(test)]
mod desktop_policy {
    use super::*;
    #[test]
    fn secondary_trays_require_explicit_consent() {
        assert!(!Config::parse("").unwrap().hide_secondary);
        assert!(Config::parse("hide_secondary=true").unwrap().hide_secondary);
        assert_eq!(
            parse_args(&["--config", "all-trays.toml"]).unwrap().mode,
            Mode::Try
        );
    }
}
