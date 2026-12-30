# Changelog

## 0.7.2

- Explicit bounded cancellable Deep Search in the native FM: filename/directory search in a selected local folder tree, without full-text reading or index. Typing remains one-level filter.
- Generation-safe relative-path results, cooperative cancellation on navigation/query edits/Escape/close, one worker only while a requested search is active or retiring. Progress, skip/error and truncation state.
- Local/reparse/path checks before traversal and actions, bounded memory/entries/depth, portable filesystem/lifecycle integration tests.
- Preserve v0.7.1 dock/watchdog/recovery and FM startup safety. Windows runtime and RAM remain pending verification.

## 0.7.1

- Correct watchdog transport: no mixed kernel peek and buffered standard-input reads. Phase-aware bounded pipe protocol and subprocess regression tests. Preserve authenticated pre-mutation journal, exact work-area ownership and fail-closed restoration.
- FM path/address synchronization, clearer validation, ASCII Filter cue, neutral edit/drive border and own icon.
- Dock translucent tint and exact shape, compact edge/rim and DPI 200% geometry. No independent dock backdrop; FM Mica unaffected.
- Windows visual, actual replacement and RAM checks remain separate from build/portable tests.

## 0.7.0

- Replace stacked AppBar reservation with guarded primary-monitor work-area transaction; exact physical snapshot/readback, bounded session recovery record and conservative restore without persistent system profile writes.
- Refine icon-first dock: tighter glyph controls, reduced tint, rounded clip, hover/running markers, resource icons and generic window fallback, compact status and clock.
- FM: neutral unselected rows, direct-parent native header handling, owned folder/file glyphs, compact two-row controls, one-line status.
- Read-only work-area measurement helper and Windows visual/restore QA checklist. Build and portable validation are recorded separately; Windows runtime and RAM v0.7 are pending.

## 0.6.0

- Default dock now bottom-centered, floating, icon-oriented, with strict glass/layout/window_style settings and full/top/label fallback.
- Native DWM glass capability check, bounded premultiplied renderer and opaque fallback; independent replacement reservation geometry.
- FM native report ListView, dark/light palette, main-window Mica request, updated controls and typography.
- Preserve status, existing shortcuts/file safety and temporary guard-based replacement.
- Linux logic tests and Windows cross-build; no Windows visual or RAM claim for this version.

## 0.5.0

- Optional status compile feature + runtime config, off by default; native source/battery and whole-system memory sample using existing health tick.
- Stronger hover/active indicators, coalesced refresh after window actions, visible duplicate-instance feedback before any replacement.
- FM Esc filter clear, exact selected metadata and guarded explicit Show in Explorer; existing optional favorites kept.
- Minimal read-only CI workflow, Linux and Windows jobs; not deployed or executed on GitHub in this delivery.
- Preserve independent guard, no additional persistent shell changes or background modules. Native Windows runtime and RAM v0.5 still pending.

## 0.4.0

- Key-specific config validation diagnostics, density presets, contrast theme, stronger active marker.
- Click-only configured-pin/Files Quick Launch; a lazy native tooltip created only after actual clipped-title hover.
- FM filter shortcut alias, clearer errors and optional bounded local favorites loaded from explicit read-only TOML.
- No new global hook, background scanner, daemon, telemetry/updater or persistent shell changes.
- Native Windows runtime and RAM of this version remain pending.

## 0.3.0

- Read-only config check/print commands; explicit diagnostics for wrong keys and finite clock presets.
- Bar: native title tooltip, edge-aware DPI updates and fail-closed replacement on display topology changes.
- FM: keyboard routing, parent and copy-name actions, bounded per-process local favorites.
- Preserve temporary replace and independent recovery; no new network, persistence or background scanner.
- Cross-build and portable checks completed; real Windows stability/handle/RAM tests for this version still pending.

## 0.2.0

- Bar: window icons, bounded ownership cache, top/bottom placement, pinned local GUI apps (optional configuration), explicit middle-button and context actions on window snapshots.
- File browser: local drive chooser, bounded navigation history with Back/Forward, path navigation, name/size/modified sort and concise status information.
- Safety: preserved independent watchdog, explicit replacement only, no persistent changes; PID checks for window actions and bounded local executable launch.
- Keep one separate file browser process. No background FM instance, no new telemetry/updater/services. Optional pinned apps are launched by clicks only.
- This release is cross-built and portable-tested. Windows runtime and RAM measurements for **0.2.0** remain pending.

## 0.1.0

- Initial native bar and file browser. Overlay mode by default, explicit temporary replacement, safe restore helper.
- User later reported successful actual Windows smoke tests of dark/light overlay and file browser, CLI/help/version, close, and restore (without claiming a replacement crash test).
