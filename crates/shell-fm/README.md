# Lite Files 0.7.0

A small **separate process**, using a native Win32 report ListView, native input controls and compact GDI painting. Segoe UI Variable Text is used when GDI exposes that family, with Segoe UI/system font fallback. No recursive indexing, thumbnails, file writes/deletes, configuration writes, telemetry, updater or shell interpreter. The bar does not link the FM renderer. Omitting this binary removes the FM from the distribution; closing it frees its process memory. Dark and light palettes keep the client surface and input controls legible. Unselected rows use neutral backgrounds, a selected row alone uses the selection tint, and the header is painted at its ListView parent. Small folder/file glyphs are owned by a single local image list. Two compact toolbar rows and one-line status use bounded geometry; native controls and scrollbars can still follow the OS theme. Native window chrome, resize, selection and menus retain operating-system behavior. The default dark report surface uses neutral #1E2025, with #26282E header and #D8DCE3 text; only the actual selected row receives blue selection treatment.

**Start:** `lite-fm.exe [--theme dark|light] [--glass|--no-glass] [LOCAL_DIRECTORY]`, or `lite-shell.exe --fm [LOCAL_DIRECTORY]` if enabled. Bare relative paths resolve against the launching folder. Drive-relative paths and explicit `..` components are rejected. Defaults to a local user profile, otherwise an accessible local directory. A second launch displays an already-running notice and does not activate an arbitrary window or alter the existing instance. Use the existing window, or close it before launching with another folder or favorites file.

| Action | Control / keyboard |
|---|---|
| Switch drive | Drive selector (fixed, removable or RAM), F5 updates list |
| Navigate directly | Edit address and press Enter / Go; Alt+D focuses and selects the address |
| Back / Forward | ← / → or Alt+Left / Alt+Right |
| Open parent folder | ↑, Backspace in list, or Alt+Up |
| Open selected directory or supported file | Double-click, Open, Enter in list |
| Sort | Click Name, Size or Modified UTC column to sort/toggle, or use Sort menu and direction button (A-Z/Z-A, Small/Large, Old/New) |
| Filter current listing (literal substring, case-insensitive) | Type in filter; Ctrl+F or Ctrl+L focuses filter, Enter returns to list |
| Copy original absolute Unicode path | Copy → Copy path or Ctrl+C in list |
| Copy original filename alone | Copy → Copy name or Ctrl+Shift+C in list |
| Reveal selected item without opening it | Show in Explorer / Reveal (explicit click/keyboard activation of the button) |
| Clear current filter without changing folder/address/history | Esc; an open combo retains native Esc/cancel |
| Pin current directory for this session | Favorites / Pins → Pin current folder (session) |
| Go to / remove pinned directory | Favorites / Pins menu → choose saved/session entry or Remove session item |
| Refresh current directory/drives / clear filter | Refresh / F5 |
| Navigate / close | Tab, Shift+Tab; Enter or Space activates focused button; Alt+F4 |

History navigation shortcuts work while the main window, list, address, filter, button or closed combo has keyboard focus. An open native dropdown preserves its own arrow/Enter/Escape behavior; close or commit it before navigating history. AltGr text input and editing shortcuts in address/filter are not hijacked. Holding down a shortcut does not repeatedly open documents or race through the navigation history.

Back/Forward history keeps at most 32 successful previous/next locations in this session. Failed directory loads do not commit a history move. New navigation after going Back clears Forward. Relative addresses are resolved inside the current directory, without canonicalization before local-path checks. Selection clears when filtering, sorting or loading a directory so an old index cannot accidentally open a different file. Esc clears a nonempty current filter without closing the browser, changing the folder, replacing typed address text, or changing focus. Native dropdown popups keep their own Esc/cancel behavior. Session pins hold at most 12 directory paths, with exact-path duplicate detection. Only validated local directories may be pinned, and each pin is revalidated when opened. They are never saved to disk and disappear when the FM closes. Removing a pin does not affect the directory or files. Failed file/folder operations report an explicit status; unsuccessful directory loads leave the current folder and navigation history unchanged.

## Theme and material

The standalone FM starts dark with glass requested by default. Choose a light palette or turn glass off:

```powershell
.\lite-fm.exe --theme light --no-glass
.\lite-fm.exe --theme dark --glass
```

The bar forwards its selected theme and glass policy to FM when launching it. Changing that policy does not modify an already-running FM; close and relaunch it. A system main Mica backdrop is requested through documented DWM attributes on a supported Windows 11 build. Unsupported/denied DWM attributes fall back to the same opaque dark/light palette. The title and system-managed background may show the material when available; the actual GDI controls remain deliberately opaque and readable. No extended negative frame margins or per-pixel alpha renderer are used in FM. The native common-controls v6 manifest requests the modern report implementation; actual ListView double buffering and DWM appearance depend on the running Windows system. Native controls use documented color/custom-draw/owner-draw messages; the two toolbar rows adapt to available client width, and compact action menus retain access to all commands. Native menus and scrollbar colors can still follow operating-system settings (including a lighter system scrollbar); no undocumented dark-mode ordinals or hooks are employed. Solid palette contrast, RGB-to-COLORREF conversion and two-row geometry at 900/1024/1280/1920-pixel widths and 100–200% DPI are unit-tested; real font/layout, selection, header and material behavior need validation on Windows.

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

The compact Favorites/Pins menu distinguishes saved and session entries (numbered and labeled for clarity); paths may be shortened visually, but selected paths retain their exact values. Opening either type revalidates the directory; removal is offered only for session pins. No settings are sent to the bar; launching FM from the bar without the explicit flag has no saved favorites. To change saved entries, edit the TOML yourself and start a new FM session. Session pins remain volatile and separate.

To omit TOML/serde support from the file-manager build:

```powershell
cargo build --release -p shell-fm --no-default-features --features fm
```

That binary rejects `--favorites` with a clear error. The default shipped binary may contain parser code pages, but does not parse or read any TOML without the explicit flag. No resident favorites service or additional UI controls are allocated for saved folders.

The actual native report columns are **Name, Size, Modified UTC**, with full-row single selection and requested double buffering through documented ListView styles. The name column uses small private generic folder/file/unavailable glyph images; there is no shell icon or thumbnail extraction. No DIR text prefixes. If optional glyph allocation fails, Folder in Size and the selected status still distinguish directories. Native header drawing is routed through a same-thread subclass of its real ListView parent; its background and empty trailing band use the palette, and selection colors are derived from the actual selected item state rather than focus or hover flags. Sorting by a header updates the toolbar sort indicator. Native row and subitem hit areas allow selection/double-click across the entire row. Old row notifications are rejected when the listing generation changes. If native row insertion/reset fails, the model mapping is cleared rather than risk activating stale rows. Sizes use binary units, directories and unavailable file sizes show `--`; unavailable, out-of-range or pre-1970 timestamps show `--`. Directories sort before files; blocked entries and unknown sizes/times sort last within their group irrespective of direction. One 24-DIP status line shows displayed/loaded entries and known regular-file totals when nothing is selected, and changes to selected-item metadata when a row is selected: exact bytes for a regular file, modified UTC with seconds, and flags R (read-only) / H (hidden). Y/N are values from metadata; unknown is ?. Directory size is always `--`, never a fabricated recursive total. Unavailable/changed/reparse items show unknown metadata. This is a selection-time snapshot, not a file watcher or a recursive scan; reselect or F5 after external changes.

Only the first **4096** enumerated entries in the current directory are collected, then sorted. The status line says when the listing is partial. Search applies only to this bounded list; it does not scan other directories. Enumeration is synchronous and a slow removable disk may stall the FM temporarily without blocking the separate bar. There is no file watcher or automatic rename tracking. An unusually small window asks to be resized rather than overlapping controls.

**Open policy:** Local drive-letter paths on fixed/removable/RAM drives only. UNC, mapped network drives, device paths, reparse points (including junctions and cloud placeholders), reserved Windows filenames and deceptive control/bidi path components are rejected. The Open action permits `txt log md pdf png jpg jpeg bmp webp gif csv wav mp3 mp4` only, with the explicit `open` verb and no parameters or elevation request. Other files can still have their path or name copied. Labels replace control/bidirectional characters for safe display; path and clipboard operations use the original Unicode filename.

**Show in Explorer** requests selection of an existing local ordinary file or folder, including file extensions normally not directly opened by this browser (e.g. EXE or ZIP). It revalidates the selected path and type, resolves the system `explorer.exe` from the Windows directory API, validates that executable, and supplies exactly one tightly constrained Explorer-specific argument of the form `/select,"ABSOLUTE_PATH"`. Explorer uses its own comma-delimited parser rather than normal CRT argv; the fixed fragment keeps the opening quote adjacent to the selection switch. It is constructed only after path grammar validation and passed directly to the fixed system executable via Windows CommandExt; there is no command interpreter, general raw-argument input, arbitrary executable, or fallback opening the selected item. Names containing commas, percent signs (which Explorer may expand), quotes, control characters, ambiguous trailing/repeated separators, device/ADS/UNC syntax and reparse points are rejected. Spaces and ordinary Unicode names remain supported. Selection is a handoff to the operating system; launch success alone does not prove the intended highlight, and Explorer itself may use its own configured extensions/preview behavior. The actual Windows /select behavior must be confirmed on the target Windows system before treating it as tested.

This is not a sandbox or a guarantee that a document is harmless. OS file associations and apps that display selected files are trusted by the current user and may behave independently (including networking). Path and attributes are rechecked before opening, but a separate same-user process actively racing a path replacement is outside this MVP's protection model. Do not use it as an elevation boundary or for browsing attacker-controlled folders.

**Windows smoke test:** Compare dark/light and glass/no-glass at 100%, 125%, 150%, and 200% scaling; at 900/1024/1280/1920-pixel widths verify exactly two toolbar rows, all actions reachable via compact native menus, one status line, readable dark header including trailing band, neutral unselected rows before/after hover, a single blue selected row, folder/file glyphs, disabled buttons, keyboard focus, resize, column alignment and header sorting. On unsupported/disabled system backdrops, verify readable opaque fallback. In a temporary local folder, create subfolders, Unicode-named TXT documents of different sizes, and a harmless dummy file with a non-allowlisted extension. Use address, ←/→/↑, drive selector, Refresh, Copy/Sort/Favorites menus. Try Esc clearing filters from list, address, filter and closed combo without closing the window, and test that Esc on an open combo cancels the combo first. Try history shortcuts from focused list, address, filter, closed combo and button; confirm plain arrows/Enter still select open dropdown options, Ctrl+F and Ctrl+L focus the filter, Ctrl+C copies text in an edit, and Ctrl+Shift+C copies the selected filename in the list. Try nonexistent, UNC and reparse-point addresses; the current listing/history should stay unchanged. Compare Name, Size, Modified sorts in both directions; check displayed counts, exact selected bytes, UTC modification seconds and hidden/read-only flags against Windows file properties. Select a regular local EXE/ZIP with spaces in its name and use Show in Explorer: verify it is highlighted without activation; comma- and percent-containing names must produce a rejection. Also check the already-running FM notice. Pin a folder, navigate away, open the pin, then remove it. Confirm pins disappear after closing, and failed pin navigation changes neither listing nor history. Create an explicit saved-favorites file and check the combined selector, immutable Remove state, unchanged TOML file and clear rejection of unsafe/invalid paths. Filter by mixed case, copy original path/name, compare pasted Unicode text, open the TXT in its default application, and confirm the dummy is refused. Close the FM and verify the bar remains usable and no FM process remains. Check responsiveness and legibility at 100% and 150% DPI, including window resizing. No native Windows interaction, real visual material/contrast measurements, or RAM reduction is claimed from cross-compilation.
