# Changelog

## 0.2.0

- Bar: window icons, bounded ownership cache, top/bottom placement, pinned local GUI apps (optional configuration), explicit middle-button and context actions on window snapshots.
- File browser: local drive chooser, bounded navigation history with Back/Forward, path navigation, name/size/modified sort and concise status information.
- Safety: preserved independent watchdog, explicit replacement only, no persistent changes; PID checks for window actions and bounded local executable launch.
- Keep one separate file browser process. No background FM instance, no new telemetry/updater/services. Optional pinned apps are launched by clicks only.
- This release is cross-built and portable-tested. Windows runtime and RAM measurements for **0.2.0** remain pending.

## 0.1.0

- Initial native bar and file browser. Overlay mode by default, explicit temporary replacement, safe restore helper.
- User later reported successful actual Windows smoke tests of dark/light overlay and file browser, CLI/help/version, close, and restore (without claiming a replacement crash test).
