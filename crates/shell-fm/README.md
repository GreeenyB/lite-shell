# Lite Files (lite-fm.exe)

A small **separate process**, using standard Win32 controls and GDI system fonts, not an Explorer extension. No recursive indexing, thumbnails, file writes/deletes, configuration writes, telemetry, updater or shell interpreter. The bar does not link the FM renderer. Omitting this binary removes the FM from the distribution; closing it frees its process memory. Native controls follow Windows system settings rather than the custom bar palette.

**Start:** `lite-fm.exe [LOCAL_DIRECTORY]`, or `lite-shell.exe --fm [LOCAL_DIRECTORY]` if enabled. Bare relative paths resolve against the launching folder; drive-relative paths and explicit `..` are rejected. Defaults to a local user profile. A second launch foregrounds the current instance and does not change its folder.

| Action | Control / keyboard |
|---|---|
| Select and open a folder or supported file | Double-click, Open, Enter in list |
| Move up | Up or Backspace in list |
| Filter current listing (literal substring, case-insensitive) | Type in filter; Ctrl+L focuses filter, Enter returns to list |
| Copy original absolute Unicode path | Copy path or Ctrl+C in list |
| Refresh current directory / clear filter | F5 |
| Navigate / close | Tab, Shift+Tab, Alt+F4 |

Only the first **4096** enumerated entries in the current directory are collected, then sorted (directories first). The status line explicitly says when the listing is partial. Search applies only to this bounded list; it does not scan other directories. Enumeration is synchronous and a slow removable disk may stall the FM temporarily without blocking the separate bar. There is no file watcher or automatic rename tracking.

**Open policy:** Local drive-letter paths on fixed/removable/RAM drives only. UNC, mapped network drives, device paths, reparse points (including junctions and cloud placeholders) and reserved Windows filenames are rejected. The Open action permits `txt log md pdf png jpg jpeg bmp webp gif csv wav mp3 mp4` only, with the explicit `open` verb and no parameters or elevation request. Other files can still have their path copied. Labels replace control/bidirectional characters for safe display; path operations use the original Unicode filename.

This is not a sandbox or a guarantee that a document is harmless. OS file associations and apps that display selected files are trusted by the current user and may behave independently (including networking). Path and attributes are rechecked before opening, but a separate same-user process actively racing a path replacement is outside this MVP's protection model. Do not use it as an elevation boundary or for browsing attacker-controlled folders.

**Windows smoke test:** In a temporary local folder, create a subfolder, Unicode-named TXT document, and harmless dummy file with a non-allowlisted extension. Filter by mixed case, open/up, copy the path, compare the pasted Unicode name, open the TXT in its default application, and confirm the dummy is refused. Close the FM and verify the bar remains usable and no FM process remains. Check responsiveness and legibility after switching monitors between 100% and 150% DPI. No native Windows interaction or RAM reduction is claimed from cross-compilation.
