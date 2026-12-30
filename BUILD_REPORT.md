# Báo cáo build và kiểm tra • lite-shell 0.5.0

**Trạng thái:** đủ mã nguồn, hai EXE Windows x64 và CI workflow, sẵn sàng thử bản --try. Build/test/lint và PE kiểm trong Dot cloud thành công. Chưa chạy GUI v0.5.0 trên Windows thật, chưa đo RAM/handle của bản này, chưa xác nhận Explorer highlight thực tế, chưa chạy hosted GitHub Actions.

## Toolchain

- Debian 13 x86-64; Rust/Cargo 1.101.0, rustfmt/clippy; LLVM-MinGW 20261215 MSVCRT LLVM 23.1.8 + GCC cross-runtime 14.2.0. Cài user-space, không root, đối chiếu checksum installer/linker chính thức và metadata/chữ ký/hash runtime Debian.
- Trước project build, Hello World chạy Linux thành công và cross-link PE32+ Windows x64. Hello EXE SHA-256 `24cb23ad78bad6f596e0f0223d595293833fd4c827837f01b9f5c476a2cc0a2f`. Không thực thi trên Windows ở cloud.
- Release `opt-level="s"`, LTO, codegen-units=1, strip=true, **panic="unwind"**. Cargo.lock ghim dependency; không thêm crate bên thứ ba mới. Status compiled opt-in: source mặc định off; EXE shell kèm ZIP build với `--features shell-app/status`, config mặc định vẫn status=false. Bản FM kèm ZIP có feature favorites-config; không đọc TOML nếu thiếu flag.
- GNU cross-link kết hợp dùng `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc` và `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build"`. Không gói toolchain cùng sản phẩm.

## Kết quả trên source cuối

| Kiểm tra | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace --all-features (Linux) | **84/84 PASS**, 0 failed: core 34, bar 14, platform 10, FM 19, app 1 + CLI integration 6 |
| cargo test --locked --offline --workspace (Linux, status compile-off mặc định) | **80/80 PASS** (bar 10, các nhóm còn lại như trên) |
| cargo test --locked --offline -p shell-fm --no-default-features --features fm | **17/17 PASS**, parser Favorites đã loại |
| cargo clippy --locked --offline --workspace --all-targets [--all-features] -- -D warnings (Linux, cả default lẫn all-features) | PASS, không cảnh báo |
| Cùng Clippy với --target x86_64-pc-windows-gnu (default và all-features) | PASS, không cảnh báo |
| Clippy FM feature-off Linux & Windows, --all-targets -D warnings | PASS |
| cargo test --locked --offline --workspace --all-features --no-run --target x86_64-pc-windows-gnu | PASS, cross-link test harness, không chạy Win32 |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app | PASS bản ordinary status compile-off |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm --features shell-app/status | PASS, hai EXE bản giao |
| cargo check --locked --offline -p shell-app --target x86_64-pc-windows-gnu --no-default-features (không feature, bar riêng, fm riêng, status riêng) | PASS |
| PE import audit feature-off / feature-on | PASS: ordinary shell **không** import GetSystemPowerStatus hoặc GlobalMemoryStatusEx; bản giao có đúng 2 API này. Runtime-off lazy gating còn được kiểm từ source, chưa đo Windows |
| CLI Linux thật | --version 0.5.0 / --help / print default và check config mặc định/ví dụ/status=true hợp lệ; sai position/clock/unknown_key và xung đột mode trả lỗi, --bogus trả lỗi |
| Win32 GUI, RAM/handles, power/nguồn, Explorer highlight, recovery và CI hosted | **Chờ Windows thật / CI thực chạy** |

Test mới phủ status mặc định false, đọc giả lập hợp lệ/unknown/no battery/overflows, layout opt-in/narrow; FM Escape theo focus, exact metadata formatting, fragment Explorer cho Unicode/spaces/EXE/ZIP và từ chối thành phần bất thường. Kiểm lại sau khi sửa syntax chọn mục theo grammar Explorer.

## Bản nhị phân đã build

| File | Kích thước file (không phải RAM) | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 664,064 B (648.5 KiB) | ef56b0181880f2190b0a9fa361b544f8b9fd71507bb276c220656efe89acdf4a |
| bin/lite-fm.exe | 585,728 B (572.0 KiB) | 39beed0345aee389376875ff7f9db079f01fca2e7d3047a8c08768fa4761c594 |

PE32+ x64; hai DllCharacteristics 0x8160 (ASLR/high entropy/NX). lite-shell CUI cho CLI/Ctrl+C, lite-fm GUI. Import trực tiếp DLL hệ thống Windows; không thấy WinHTTP/WinINet/Winsock hay API registry write/inject/terminate process. Không phát hành phụ thuộc DLL bên ngoài, EXE chưa ký Authenticode. Kiểm import không phải cam kết hành vi của toàn OS hoặc chương trình người dùng ghim.

## Rà soát độc lập, an toàn và giới hạn

- **Status:** `status` compile feature opt-in. Feature-off không có module query/field/native imports nêu trên. Bản feature-on có Option<Box<StatusState>> lazy closure, chỉ tạo sampler hoặc gọi API nếu TOML status=true. Initial + 15s qua HEALTH tick 1s sẵn có, không thêm timer/thread/network; giá trị thay đổi mới yêu cầu redraw. Label AC/NO AC/AC ?, BAT n%/NO BAT/BAT ?, SYS RAM n% free hoặc ?. RAM là phần trăm available/total vật lý, không phải process RAM. Unknown/failed API không bịa số. Tile bị ẩn khi quá hẹp/launcher để không phá điều khiển. Chưa đo power/GUI Windows.
- **Bar:** marker window active, pin và hover dùng stock brush/GDI ownership cũ; invalidates chỉ khi hover thay đổi. Sau focus/minimize/close lên lịch coalesced refresh bằng timer sự kiện sẵn có, không polling vòng nền mới. HICON CopyIcon/DestroyIcon bounded và title tooltip lazy/dwell ownership như trước; safe HWND/PID snapshot. Duplicate tiến trình báo đã chạy trước acquire guard/UI, không kích hoạt class HWND của tiến trình khác. FM duplicate cũng dùng thông báo thay vì tìm/focus một class HWND tùy ý. Không thay watchdog/restore.
- **FM metadata:** Esc chỉ xóa lọc khi focus phù hợp, giữ native popup combo; capture một metadata snapshot trên LBN_SELCHANGE, revalidate local/kind/reparse, byte chính xác file, thời gian UTC đến giây, R/H theo bit thuộc tính, mất metadata hoặc thư mục size --. Không đọc file/scan folder để tính size thư mục, không IO mỗi paint. Snapshot không cam kết liên tục cập nhật nếu file thay đổi sau selection.
- **Show in Explorer:** explicit button, chỉ file/folder thường và loại đang chọn xác minh lại. Resolves `explorer.exe` từ GetWindowsDirectoryW, kiểm executable local regular không reparse, CWD system Windows. Explorer có grammar riêng; đúng một fragment `/select,"<validated absolute path>"` được tạo sau lexical validation, truyền trực tiếp đúng system executable (không shell). Từ chối comma, percent, quote/control/bidi, root/trailing/repeated separators, UNC/device/ADS/reserved/dot và actual reparse/missing. Không fallback mở hoặc chạy file chặn; kể cả EXE/ZIP chỉ yêu cầu chọn. Rà độc lập nhận ra dạng hai argv có thể có khoảng trắng không xác nhận; sửa thành exact grammar cố định, có test Unicode/spaces. Thành công spawn chỉ là đã gửi yêu cầu; cần Windows thật để xác nhận Explorer thực sự highlight, đặc biệt EXE/ZIP không chạy. Không bảo đảm hành vi extension/preview riêng của Explorer hoặc race từ tiến trình thù địch cùng user.
- **CI:** workflow `.github/workflows/ci.yml` bao gồm Linux default/all-features/FM parser-off tests, fmt và clippy; Windows hosted runner check default/all-feature và no-run test all-feature. Pin checkout exact SHA `11bd71901bbe5b1630ceea73d27597364c9af683` (đã kiểm public upstream ref v4.2.2), persist-credentials false, contents:read, push/pull_request, pinned Rust 1.101.0, locked Cargo dependencies, không secret/release/upload hoặc write permissions. Chỉ review nội dung và test cloud, chưa chạy hosted CI hoặc sửa repo từ xa. Hosted runner OS image có thể đổi.
- **Giữ constraint:** không thay Winlogon shell, registry persistence, Scheduled Tasks, SYSTEM, Defender exclusions, PowerShell profile, driver, updater, background index hoặc telemetry/network riêng. Không có module daemon. FM riêng process; Favorites explicit readonly giữ giới hạn. Không suy ra RAM khi module tắt bằng kích cỡ file. Không cấp admin, không promise recovery nếu cả app/guard hoặc Explorer bị kill/treo. Native Windows smoke còn bắt buộc.

## Mốc do người dùng cung cấp cho phiên bản trước (v0.4.0)

Windows 11 Home Single Language build 26300, máy RAM 16 GB. Người dùng báo bar --try mặc định Private Working Set 1,11 MB, Private Bytes 1,58 MB, WS 9,53 MB, 114 handles/4 threads, quan sát 8 giây ổn định và WM_CLOSE sạch. Compact + quick_launch + pin Notepad 1,14/1,66 MB, 114 handles. FM thường 1,30/1,91 MB, WS 13,16 MB, 144 handles; FM Favorites 1,27/1,87 MB, 138 handles. CLI wrong position/clock/foo đúng hint, restore exit 0, không treo. Đây chỉ là mốc ngắn do người dùng báo cho v0.4, không phải đo v0.5 hay chứng minh không có leak. Chạy lại `tools/measure-ram.ps1`, riêng status off/on, idle ≥60s, hover, lặp click/Show in Explorer, theo dõi USER/GDI objects và đo hồi phục thật.

verification/ chứa log thật của lượt v0.5 (prefix workspace riêng thay placeholder). SHA256SUMS bao phủ mọi file phát hành trừ chính manifest. Hash ZIP ngoài gửi riêng.
