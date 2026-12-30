# Lite Files 0.4.0

A small **separate process**, using standard Win32 controls and GDI system fonts. No recursive indexing, thumbnails, file writes/deletes, configuration writes, telemetry, updater or shell interpreter. The bar does not link the FM renderer. Omitting this binary removes the FM from the distribution; closing it frees its process memory. Native controls follow Windows system settings.

**Start:** `lite-fm.exe [LOCAL_DIRECTORY]`, or `lite-shell.exe --fm [LOCAL_DIRECTORY]` if enabled. Bare relative paths resolve against the launching folder. Drive-relative paths and explicit `..` components are rejected. Defaults to a local user profile, otherwise an accessible local directory. A second launch foregrounds the current instance and does not change its folder or configuration. Close it before launching with a different favorites file.

| Action | Control / keyboard |
|---|---|
| Switch drive | Drive selector (fixed, removable or RAM), F5 updates list |
| Navigate directly | Edit address and press Enter / Go; Alt+D focuses and selects the address |
| Back / Forward | Buttons or Alt+Left / Alt+Right |
| Open parent folder | Parent, Backspace in list, or Alt+Up |
| Open selected directory or supported file | Double-click, Open, Enter in list |
| Sort | Name, Size or Modified selector; direction button displays current order (A-Z/Z-A, Small/Large, Old/New) |
| Filter current listing (literal substring, case-insensitive) | Type in filter; Ctrl+F or Ctrl+L focuses filter, Enter returns to list |
| Copy original absolute Unicode path | Copy path or Ctrl+C in list |
| Copy original filename alone | Copy name or Ctrl+Shift+C in list |
| Pin current directory for this session | Pin here |
| Go to / remove pinned directory | Select a favorite or pin, then Open pin / Remove (session pins only) |
| Refresh current directory/drives / clear filter | F5 |
| Navigate / close | Tab, Shift+Tab; Enter or Space activates focused button; Alt+F4 |

History navigation shortcuts work while the main window, list, address, filter, button or closed combo has keyboard focus. An open native dropdown preserves its own arrow/Enter/Escape behavior; close or commit it before navigating history. AltGr text input and editing shortcuts in address/filter are not hijacked. Holding down a shortcut does not repeatedly open documents or race through the navigation history.

Back/Forward history keeps at most 32 successful previous/next locations in this session. Failed directory loads do not commit a history move. New navigation after going Back clears Forward. Relative addresses are resolved inside the current directory, without canonicalization before local-path checks. Selection clears when filtering, sorting or loading a directory so an old index cannot accidentally open a different file. Session pins hold at most 12 directory paths, with exact-path duplicate detection. Only validated local directories may be pinned, and each pin is revalidated when opened. They are never saved to disk and disappear when the FM closes. Removing a pin does not affect the directory or files. Failed file/folder operations report an explicit status; unsuccessful directory loads leave the current folder and navigation history unchanged.

## Optional saved favorites (read-only)

The default build includes the `favorites-config` feature. Nothing is loaded automatically. To use saved favorites, create your own UTF-8 TOML file at a regular local path and explicitly open a new FM session:

```powershell
.\lite-fm.exe --favorites "C:\Users\You\favorites.toml" "C:\Users\You\Documents"
```

Example `favorites.toml` (replace paths with accessible folders on your PC):

```toml
[[favorites]]
path = 'C:\Users\You\Documents'
label = "Documents" # optional, 1–32 visible characters

[[favorites]]
path = 'D:\Work'
```

Only this file is read, and **never written**, created, updated, or watched by Lite Files. It must be valid UTF-8 TOML of at most 16 KiB with at most 12 saved directory entries. Unknown fields and invalid labels/paths are errors. Slash direction, letter case of the drive, and one optional trailing separator are normalized for deduplication; path component case is preserved (case-sensitive directories may exist). All saved targets must be accessible local regular directories at startup and are checked again every time they are opened. A malformed, inaccessible, network or reparse-based config/target produces a clear startup error, rather than a surprise fallback.

The existing Favorites/pins selector distinguishes `[saved]` items from `[session]` items; labels never hide the full configured path. Open pin works on both, but Remove only changes session pins. No settings are sent to the bar; launching FM from the bar without the explicit flag has no saved favorites. To change saved entries, edit the TOML yourself and start a new FM session. Session pins remain volatile and separate.

To omit TOML/serde support from the file-manager build:

```powershell
cargo build --release -p shell-fm --no-default-features --features fm
```

That binary rejects `--favorites` with a clear error. The default shipped binary may contain parser code pages, but does not parse or read any TOML without the explicit flag. No resident favorites service or additional UI controls are allocated for saved folders.

The list includes **file size, UTC modified time and name**. Sizes use binary units, directories and unavailable file sizes show `--`; unavailable, out-of-range or pre-1970 timestamps show `--`. Directories sort before files; blocked entries and unknown sizes/times sort last within their group irrespective of direction. The status counts displayed versus loaded entries and sums their known regular-file sizes (not folder contents).

Only the first **4096** enumerated entries in the current directory are collected, then sorted. The status line says when the listing is partial. Search applies only to this bounded list; it does not scan other directories. Enumeration is synchronous and a slow removable disk may stall the FM temporarily without blocking the separate bar. There is no file watcher or automatic rename tracking. An unusually small window asks to be resized rather than overlapping controls.

**Open policy:** Local drive-letter paths on fixed/removable/RAM drives only. UNC, mapped network drives, device paths, reparse points (including junctions and cloud placeholders), reserved Windows filenames and deceptive control/bidi path components are rejected. The Open action permits `txt log md pdf png jpg jpeg bmp webp gif csv wav mp3 mp4` only, with the explicit `open` verb and no parameters or elevation request. Other files can still have their path or name copied. Labels replace control/bidirectional characters for safe display; path and clipboard operations use the original Unicode filename.

This is not a sandbox or a guarantee that a document is harmless. OS file associations and apps that display selected files are trusted by the current user and may behave independently (including networking). Path and attributes are rechecked before opening, but a separate same-user process actively racing a path replacement is outside this MVP's protection model. Do not use it as an elevation boundary or for browsing attacker-controlled folders.

**Windows smoke test:** In a temporary local folder, create subfolders, Unicode-named TXT documents of different sizes, and a harmless dummy file with a non-allowlisted extension. Use the address bar, Back/Forward, Parent and drive selector. Try history shortcuts from focused list, address, filter, closed combo and button; confirm plain arrows/Enter still select open dropdown options, Ctrl+F and Ctrl+L focus the filter, Ctrl+C copies text in an edit, and Ctrl+Shift+C copies the selected filename in the list. Try nonexistent, UNC and reparse-point addresses; the current listing/history should stay unchanged. Compare Name, Size, Modified sorts in both directions; check displayed counts and sizes. Pin a folder, navigate away, open the pin, then remove it. Confirm pins disappear after closing, and failed pin navigation changes neither listing nor history. Create an explicit saved-favorites file and check the combined selector, immutable Remove state, unchanged TOML file and clear rejection of unsafe/invalid paths. Filter by mixed case, copy original path/name, compare pasted Unicode text, open the TXT in its default application, and confirm the dummy is refused. Close the FM and verify the bar remains usable and no FM process remains. Check responsiveness and legibility at 100% and 150% DPI, including window resizing. No native Windows interaction or RAM reduction is claimed from cross-compilation.
