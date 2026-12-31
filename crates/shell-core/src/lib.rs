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
    Contrast,
}
/// Finite accent choices: no arbitrary brushes or executable config.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    #[default]
    Blue,
    Purple,
    Emerald,
    Rose,
    Amber,
    Slate,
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
/// Floating dock defaults to the bottom; prior top placement remains explicit.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Top,
    #[default]
    Bottom,
}
/// Deliberately finite clock layouts; no format interpreter or locale dependency.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClockFormat {
    #[default]
    Hm,
    Hms,
    YmdHm,
    DmyHm,
}
/// Fixed density presets; the platform converts logical size to physical pixels.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Tall,
}
/// Geometry of the visible dock, independent of the guarded replacement work area.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockLayout {
    #[default]
    Floating,
    Full,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowStyle {
    #[default]
    Icons,
    Compact,
    Labels,
}
pub const DEFAULT_CONFIG_TOML: &str = concat!(
    "# lite-shell 0.8.1 default configuration\n",
    "theme = \"dark\"\n",
    "accent = \"blue\"\n",
    "# Auto-hide is applied only in explicit replacement mode.\n",
    "auto_hide = false\n",
    "# Short event animations; Windows accessibility can disable them.\n",
    "animations = true\n",
    "edge = \"bottom\"\n",
    "glass = true\n",
    "layout = \"floating\"\n",
    "window_style = \"icons\"\n",
    "clock_format = \"hm\"\n",
    "density = \"normal\"\n",
    "quick_launch = false\n",
    "# Optional periodic status tile; no periodic probes while disabled.\n",
    "status = false\n",
    "# Optional Bluetooth battery properties, on-demand flyout only.\n",
    "bluetooth = false\n",
    "# v0.7 replacement is primary-only; keep false.\nhide_secondary = false\n",
    "# Pins are empty by default; append [[pins]] tables to define trusted executables.\n",
    "[modules]\n",
    "bar = true\n",
    "fm = true\n"
);
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedApp {
    pub label: String,
    /// Only an explicit absolute local .exe path (validated again immediately before launch).
    pub path: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Only has effect with --replace-bar; never removes native secondary bars by default.
    pub hide_secondary: bool,
    pub theme: Theme,
    pub accent: Accent,
    pub auto_hide: bool,
    pub animations: bool,
    pub bluetooth: bool,
    pub edge: Edge,
    pub glass: bool,
    pub layout: DockLayout,
    pub window_style: WindowStyle,
    pub clock_format: ClockFormat,
    pub density: Density,
    pub quick_launch: bool,
    pub status: bool,
    pub pins: Vec<PinnedApp>,
    pub modules: Modules,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            hide_secondary: false,
            theme: Theme::default(),
            accent: Accent::default(),
            auto_hide: false,
            animations: true,
            bluetooth: false,
            edge: Edge::default(),
            glass: true,
            layout: DockLayout::default(),
            window_style: WindowStyle::default(),
            clock_format: ClockFormat::default(),
            density: Density::default(),
            quick_launch: false,
            status: false,
            pins: Vec::new(),
            modules: Modules::default(),
        }
    }
}
impl Config {
    pub fn parse(s: &str) -> Result<Self> {
        if s.len() > CONFIG_CAP {
            return Err(Error("config exceeds 16 KiB".into()));
        }
        let c: Self = toml::from_str(s.trim_start_matches('\u{feff}')).map_err(|e| {
            // e.message() is the parser's diagnostic, not Display's echoed
            // source line. Parse the complete unknown-field delimiter rather
            // than searching for user-provided text or substrings in a value.
            Error(format!(
                "Invalid config: {e}{}",
                unknown_field_hint(e.message())
            ))
        })?;
        if c.pins.len() > 8 {
            return Err(Error("at most 8 pins".into()));
        }
        for pin in &c.pins {
            if pin.label.trim().is_empty()
                || pin.label.chars().count() > 24
                || pin.label.chars().any(hidden_char)
            {
                return Err(Error("pin label must be 1–24 visible characters".into()));
            }
            if !pin_shape(&pin.path.to_string_lossy()) {
                return Err(Error(
                    "pin must be an absolute local .exe application path (no device names, aliases or script hosts)".into(),
                ));
            }
            if pin.args.len() > 16
                || pin.args.iter().any(|a| a.contains('\0'))
                || pin
                    .args
                    .iter()
                    .map(|a| a.encode_utf16().count() + 1)
                    .sum::<usize>()
                    > 4096
            {
                return Err(Error("pin arguments exceed limits or contain NUL".into()));
            }
        }
        Ok(c)
    }
}
fn unknown_field_hint(message: &str) -> &'static str {
    let Some(tail) = message.strip_prefix("unknown field `") else {
        return "";
    };
    // Serde emits an unknown key then the static expected-fields suffix. From
    // the right, a quoted key that itself contains a delimiter remains one key.
    match tail.rsplit_once("`, expected ").map(|(key,_)|key) {
        Some("position")=>"\nHint: use top-level edge = \"top\" or \"bottom\" (not position). See --print-default-config.",
        Some("clock")=>"\nHint: use top-level clock_format = \"hm\", \"hms\", \"ymd-hm\" or \"dmy-hm\" (not clock). See --print-default-config.",
        _=>"\nHint: check the key spelling and section; use --print-default-config for valid settings.",
    }
}
fn hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
}
fn ordinary_pin_component(part: &str) -> bool {
    let base = part
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|p| {
        base.strip_prefix(p).is_some_and(|d| {
            matches!(
                d,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
fn pin_shape(path: &str) -> bool {
    let b = path.as_bytes();
    if b.len() < 7
        || b.len() > 1024
        || !b[0].is_ascii_alphabetic()
        || b[1] != b':'
        || !matches!(b[2], b'/' | b'\\')
    {
        return false;
    }
    let rest = &path[3..];
    rest.rsplit(['\\', '/']).next().is_some_and(|p| {
        p.len() > 4
            && p.as_bytes()[p.len() - 4..].eq_ignore_ascii_case(b".exe")
            && ![
                "cmd.exe",
                "powershell.exe",
                "pwsh.exe",
                "wscript.exe",
                "cscript.exe",
                "mshta.exe",
                "rundll32.exe",
                "regsvr32.exe",
            ]
            .iter()
            .any(|blocked| p.eq_ignore_ascii_case(blocked))
    }) && rest.split(['\\', '/']).all(|p| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && !p.ends_with(['.', ' '])
            && ordinary_pin_component(p)
            && !p
                .chars()
                .any(|c| hidden_char(c) || r#"<>:"|?*"#.contains(c))
    })
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Try,
    Replace,
    Restore,
    Files(Option<PathBuf>),
    CheckConfig(PathBuf),
    PrintDefaultConfig,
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
            "--print-default-config" => Mode::PrintDefaultConfig,
            "--check-config" => {
                let path = it
                    .next()
                    .filter(|p| !p.is_empty() && !p.to_string_lossy().starts_with('-'))
                    .ok_or_else(|| {
                        Error("--check-config requires a local config file path".into())
                    })?;
                Mode::CheckConfig(path.into())
            }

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
    if config.is_some() && !matches!(mode, Mode::Try | Mode::Replace | Mode::Files(_)) {
        return Err(Error(
            "--config is only valid with --try, --replace-bar or --fm".into(),
        ));
    }
    Ok(Cli { mode, config })
}
pub fn parse_args(args: &[&str]) -> Result<Cli> {
    parse_cli(args.iter().map(|v| OsStr::new(v).to_os_string()))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: isize,
    pub pid: u32,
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

#[cfg(test)]
mod v02_config_tests {
    use super::*;
    #[test]
    fn defaults_current_dock() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.edge, Edge::Bottom);
        assert!(c.pins.is_empty());
    }
    #[test]
    fn structured_arguments_are_preserved() {
        let c = Config::parse(
            r#"
 edge = "bottom"
 [[pins]]
 label = "Editor"
 path = 'C:\Apps\edit.exe'
 args = ["--flag","ab cd","&;literal",""]
 "#,
        )
        .unwrap();
        assert_eq!(c.edge, Edge::Bottom);
        assert_eq!(c.pins[0].args, ["--flag", "ab cd", "&;literal", ""]);
        assert_eq!(c.pins[0].path.to_string_lossy(), r"C:\Apps\edit.exe");
    }
    #[test]
    fn bad_paths_are_rejected() {
        for path in [
            r"foo.exe",
            r"\\server\a.exe",
            r"C:app.exe",
            r"C:\dir\..\a.exe",
            r"C:\a.exe:stream",
            r"C:\a.cmd",
            r"C:\a.exe.lnk",
            "C:/test/mmm🍀",
        ] {
            assert!(!pin_shape(path), "{path}");
        }
        assert!(pin_shape(r"D:\Ứng dụng\a.EXE"));
    }
    #[test]
    fn bounded_config_pins() {
        let pin = r#"
 [[pins]]
 label="test"
 path='C:\a.exe'
 "#;
        assert!(Config::parse(&pin.repeat(9)).is_err());
    }
    #[test]
    fn config_bad_pins() {
        let cfg = r#"[[pins]]
 label = "Editor"
 path = 'C:\app.exe'
 "#;
        assert!(Config::parse(
            &(cfg.to_owned()
                + "args=['x']
command='execute'")
        )
        .is_err());
        assert!(Config::parse(&(cfg.to_owned() + r#"args=["\u0000"]"#)).is_err());
    }
}

#[cfg(test)]
mod v03_tests {
    use super::*;
    #[test]
    fn check_obvious_invalid_pins() {
        for name in [
            "NUL.exe",
            "COM1.exe",
            "LPT².exe",
            "CMD.EXE",
            "powershell.exe",
        ] {
            assert!(!pin_shape(&format!(r"C:\Apps\{name}")));
        }
    }
    #[test]
    fn printed_template_round_trips() {
        assert_eq!(
            Config::parse(DEFAULT_CONFIG_TOML).unwrap(),
            Config::default()
        )
    }
    #[test]
    fn clock_values() {
        for (input, fmt) in [
            ("hm", ClockFormat::Hm),
            ("hms", ClockFormat::Hms),
            ("ymd-hm", ClockFormat::YmdHm),
            ("dmy-hm", ClockFormat::DmyHm),
        ] {
            assert_eq!(
                Config::parse(&format!("clock_format = '{input}'"))
                    .unwrap()
                    .clock_format,
                fmt
            )
        }
        assert!(Config::parse("clock_format='%n'").is_err());
    }
    #[test]
    fn check_mode_preserves_path() {
        assert_eq!(
            parse_args(&["--check-config", "config with spaces.toml"])
                .unwrap()
                .mode,
            Mode::CheckConfig("config with spaces.toml".into())
        );
    }
    #[test]
    fn no_gui_mode_mixes() {
        for args in [
            vec!["--check-config"],
            vec!["--check-config", "--try"],
            vec!["--check-config", "a.toml", "--replace-bar"],
            vec!["--print-default-config", "--config", "a.toml"],
            vec!["--config", "a.toml", "--check-config", "b.toml"],
        ] {
            assert!(parse_args(&args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn print_mode() {
        assert_eq!(
            parse_args(&["--print-default-config"]).unwrap().mode,
            Mode::PrintDefaultConfig
        )
    }
    #[test]
    fn wrong_position_explained() {
        let msg = Config::parse("position='bottom'").unwrap_err().0;
        assert!(
            msg.contains("position")
                && msg.contains("edge")
                && msg.contains("--print-default-config")
        );
    }
}

#[cfg(test)]
mod v04_tests {
    use super::*;
    #[test]
    fn exact_key_hints() {
        let p = Config::parse("position='bottom'").unwrap_err().0;
        let c = Config::parse("clock='hm'").unwrap_err().0;
        let arbitrary = Config::parse("clockwise='hm'").unwrap_err().0;
        let value = Config::parse("theme='unknown field `clock`'")
            .unwrap_err()
            .0;
        assert!(p.contains("Hint: use top-level edge ="));
        assert!(
            c.contains("Hint: use top-level clock_format =")
                && !c.contains("Hint: use top-level edge =")
        );
        assert!(arbitrary.contains("Hint: check the key spelling"));
        assert!(!value.contains("Hint:"));
    }
    #[test]
    fn weird_quoted_key_gets_generic_hint() {
        let err = Config::parse(r#"'clock`, expected x' = "hm""#)
            .unwrap_err()
            .0;
        assert!(err.contains("Hint: check the key spelling"), "{err}");
    }
    #[test]
    fn density_and_launcher_config() {
        assert_eq!(Config::parse("").unwrap().density, Density::Normal);
        assert!(!Config::parse("").unwrap().quick_launch);
        for (input, expected) in [
            ("compact", Density::Compact),
            ("normal", Density::Normal),
            ("tall", Density::Tall),
        ] {
            let c = Config::parse(&format!(
                "density='{input}'\nquick_launch=true\ntheme='contrast'"
            ))
            .unwrap();
            assert_eq!(c.density, expected);
            assert!(c.quick_launch);
            assert_eq!(c.theme, Theme::Contrast);
        }
        assert!(Config::parse("density=99").is_err());
    }
    #[test]
    fn current_print_template_still_roundtrips() {
        assert_eq!(
            Config::parse(DEFAULT_CONFIG_TOML).unwrap(),
            Config::default()
        );
    }
}

#[cfg(test)]
mod v05_status_tests {
    use super::*;
    #[test]
    fn status_is_explicitly_off() {
        assert!(!Config::default().status);
        assert!(!Config::parse("").unwrap().status);
        assert!(!Config::parse(DEFAULT_CONFIG_TOML).unwrap().status);
        assert!(Config::parse("status=true").unwrap().status);
        assert!(Config::parse("status='auto'").is_err());
    }
}

#[cfg(test)]
mod v06_dock_tests {
    use super::*;
    #[test]
    fn visual_defaults_and_roundtrip() {
        let c = Config::parse(DEFAULT_CONFIG_TOML).unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.edge, Edge::Bottom);
        assert_eq!(c.layout, DockLayout::Floating);
        assert_eq!(c.window_style, WindowStyle::Icons);
        assert!(c.glass);
    }
    #[test]
    fn explicit_legacy_and_styles() {
        let c =
            Config::parse("edge='top'\nlayout='full'\nglass=false\nwindow_style='labels'").unwrap();
        assert_eq!(c.edge, Edge::Top);
        assert_eq!(c.layout, DockLayout::Full);
        assert_eq!(c.window_style, WindowStyle::Labels);
        assert!(!c.glass);
        assert_eq!(
            Config::parse("window_style='compact'")
                .unwrap()
                .window_style,
            WindowStyle::Compact
        );
    }
    #[test]
    fn strict_dock_schema() {
        for s in [
            "layout='wide'",
            "window_style='list'",
            "glass='on'",
            "edge='middle'",
            "glass_mode=true",
        ] {
            assert!(Config::parse(s).is_err(), "{s}")
        }
    }
}

#[cfg(test)]
mod v08_config_tests {
    use super::*;
    #[test]
    fn finite_accents_and_explicit_optional_modules() {
        let default = Config::parse(DEFAULT_CONFIG_TOML).unwrap();
        assert_eq!(default, Config::default());
        assert_eq!(default.accent, Accent::Blue);
        assert!(!default.auto_hide && default.animations && !default.bluetooth);
        for (token, accent) in [
            ("blue", Accent::Blue),
            ("purple", Accent::Purple),
            ("emerald", Accent::Emerald),
            ("rose", Accent::Rose),
            ("amber", Accent::Amber),
            ("slate", Accent::Slate),
        ] {
            let c = Config::parse(&format!(
                "accent='{token}'\nauto_hide=true\nanimations=false\nbluetooth=true"
            ))
            .unwrap();
            assert_eq!(c.accent, accent);
            assert!(c.auto_hide && !c.animations && c.bluetooth);
        }
        for bad in [
            "accent='#123456'",
            "accent='random'",
            "auto_hide='yes'",
            "animations=1",
            "bluetooth='auto'",
        ] {
            assert!(Config::parse(bad).is_err());
        }
    }
}
