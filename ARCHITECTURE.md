# Architecture • 0.5

One Cargo workspace; no background service, network runtime, plugin loader, graphics framework, or replacement of the login shell. Explorer.exe stays alive. Single interactive session, standard user, Windows 10/11 x64.

| Part | Ownership / interface |
|---|---|
| shell-core | Pure Rust: strict small TOML config, CLI, state, bounded action FIFO and Module trait; no Win32, threads, handles or unsafe. Portable unit tests run on Linux. |
| shell-platform | Windows-only task/window inspection, feature-gated RAII out-of-context WinEvent subscription, activation, session singleton, stop event, authenticated child recovery helper, tray checks, edge-aware AppBar RAII, and direct pinned executable launch by explicit action. |
| shell-bar | Core Module implementation maps clicks to actions. A native window runs GetMessage and draws with GDI. Out-of-context WinEvent hooks coalesce changes; bounded clock and density presets, lazy title tooltip and optional click-only quick launch do not require another global hook or periodic timer. The optional status feature owns a sampler only if status=true; the existing health tick schedules infrequent native power/system-memory queries. No status probe or sampler when disabled. A launcher action selects a trusted configured pin or Files, not an indexed app or shell command. The bar holds an owned, bounded live-window icon cache. Middle clicks and nonmodal context actions operate on captured HWND/PID identities so stale actions can be rejected; there is no loop enumerating windows on each clock tick. A low-frequency timer updates time/observes session health. |
| shell-fm | Separate executable lite-fm.exe: native edit/list/button controls, bounded local directory model with finite history, local drive picker, sort/filter and selected-item metadata, optional explicitly loaded read-only favorites, plus explicit guarded selection in system Explorer; explicit file actions. Standard OS file association, no shell command construction. |
| shell-app | CLI/config composition root. Normal shell mode starts one bar; replacement adds a second, non-UI recovery process. --fm only starts the sibling process. |

## Lifecycle

1. Parse flags; --check-config and --print-default-config return before Windows GUI/guard startup. No flag or --try never hides Explorer or reserves the work area. Config may disable features but cannot authorize replacement.
2. Validate config and acquire a per-session mutex; initialize one optional Module with Context (small state store + bounded bus). Native events map into actions; domain code never receives pointers. Message pump sleeps when no work is pending.
3. Only explicit --replace-bar arms the recovery child and snapshots genuinely visible Windows Explorer tray windows. Only the primary tray is selected unless the config explicitly opts into hiding secondary trays, which lack replacement bars. Child authenticates process and private-pipe handshake; no arbitrary HWNDs accepted on command line. It observes a real process handle (not PID reuse polling). If arming fails, replacement stops. After confirmation, the chosen top/bottom bar negotiates an AppBar work-area reservation on the primary monitor. Replacement monitors actual display topology and returns to the native tray if topology changes; try mode derives layout from read-only work-area/monitor geometry.
4. Normal stop removes the AppBar reservation and closes the helper pipe; the child re-shows surviving trays it hid. Rust drops run under panic=unwind. Console Ctrl+C requests normal exit. The helper handles abrupt parent termination; the parent detects helper exit and attempts restoration using its backup. Neither mechanism promises recovery after both are killed, a hung Explorer, a power failure or reboot.
5. FM runs only when requested, not in-process, and has no daemon. Closing all FM processes releases their private memory. Runtime switches suppress behavior/allocations; they do not guarantee exactly zero additional resident bytes in a build containing a feature. Compile-time flags plus separate binaries are the way to exclude a module.

## Add a module without growing default cost

Make a small new workspace crate. Keep its model/actions testable without Windows; add a Win32-only adapter where required. Implement init/on_event/render/shutdown, map input to typed actions, and close all resources at the owner boundary. Add an **optional** dependency/feature in shell-app and explicit config opt-in. Do not auto-register a thread, timer, route, window class or state when disabled. Prefer a separate process for occasional features. Add tests for disabled/init failure/shutdown and repeat private working-set + system measurements on Windows.

## Security and trust limits

This software is not a sandbox. Use an ordinary user and a trusted, user-owned install directory. Standard Windows DLLs/associated handlers are outside the application's trust boundary. File actions are direct user gestures, local paths only, and opening untrusted documents still carries the risk of the chosen viewer. File links/reparse points, UNC/device paths and executable/shortcut types are intentionally restricted in the file browser. The separate config pin launcher accepts explicit local .exe paths only and executes structured arguments after user interaction; not a security sandbox. Never install in a directory writable by untrusted users. This is not a secure desktop; same-user processes can interact with windows/events, and Windows may refuse foreground activation under focus-stealing rules. Recovery involves Explorer only; no global hooks that inject DLLs, persistent registry edits, services, startup entries or elevated helpers.

## CI

The included read-only GitHub workflow pins checkout by upstream commit and installs the same pinned official Rust toolchain. Linux runs formatting, portable tests and lint with all features; Windows checks and links tests without starting a GUI. It neither publishes nor uploads build outputs. Workflow execution on GitHub is separate from the recorded local cloud validation.
