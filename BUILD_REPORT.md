# Báo cáo build và kiểm tra • lite-shell 0.6.0

**Trạng thái:** source, hai EXE Windows x64, cấu hình và workflow CI đã build/test/lint trên Dot cloud; sẵn sàng thử bằng `--try`. Chưa chạy GUI hoặc đo RAM của v0.6.0 trên Windows thật. Chưa xác nhận hiệu ứng Acrylic/Mica, DPI/giãn màn, biểu hiện ListView hoặc reserve/restore AppBar trên kit Windows. Hosted CI chưa chạy.

## Toolchain và bản release

- Debian 13 x86-64; Rust/Cargo 1.101.0, rustfmt 1.12.0, Clippy 0.1.101; LLVM-MinGW 20261215 MSVCRT LLVM 23.1.8 và GCC GNU cross-runtime 14.2.0. Cài user-space, đối chiếu checksum installer/linker chính thức và metadata/chữ ký/hash runtime Debian.
- Hello Linux biên dịch và chạy PASS trước project. Hello Windows GNU link PE32+ x64 PASS, SHA-256 `d09118c7f3582ea71bb9e0c3be66b7545989007dd0f7e913e0cd4cd64e20aa69`; không chạy EXE Windows trong cloud.
- Release giữ `opt-level="s"`, LTO, codegen-units=1, strip=true, **panic="unwind"**. Cargo.lock ghim dependency; không thêm crate bên thứ ba. Bản gửi build với `--features shell-app/status`, config mặc định vẫn status=false. FM favorites-config là feature tách; không đọc favorites TOML nếu thiếu flag.
- GNU cross-link: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc` và `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build"`. Toolchain Windows GNU cần windres (target-prefixed hoặc WINDRES) để nhúng manifest. MSVC dùng /MANIFEST:EMBED với /MANIFESTINPUT; chưa link MSVC tại cloud. Không gói toolchain.

## Kết quả kiểm chứng trên source cuối

| Kiểm tra | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace --all-features (Linux) | **100/100 PASS**; core 37, bar 19, platform 15, FM 22, app 1 + CLI integration 6 |
| cargo test --locked --offline --workspace (Linux, status compile-off) | **96/96 PASS**, bar 15; các nhóm còn lại như trên |
| cargo test --locked --offline -p shell-fm --no-default-features --features fm | **20/20 PASS**, không parser favorites |
| cargo clippy --locked --offline --workspace --all-targets [--all-features] -- -D warnings (Linux default và all-features) | PASS, 0 warnings |
| Cùng Clippy với --target x86_64-pc-windows-gnu (default và all-features) | PASS, 0 warnings |
| Clippy FM feature-off Linux & Windows --all-targets -D warnings | PASS |
| cargo check --locked --offline -p shell-app --no-default-features (none / bar / fm / status riêng, Linux + Windows GNU) | **8/8 PASS** |
| cargo test --locked --offline --workspace --all-features --target x86_64-pc-windows-gnu --no-run | PASS, link 7 test executable, không chạy Win32 |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app | PASS, ordinary compile-off |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm --features shell-app/status | PASS, hai EXE bản giao |
| PE audit status | ordinary shell không import GetSystemPowerStatus và GlobalMemoryStatusEx; bản kèm có cả hai, runtime default off |
| PE audit DWM / native manifest | PASS, DwmSetWindowAttribute/DwmExtendFrameIntoClientArea/CreateDIBSection/BitBlt của dock; không UpdateLayeredWindow; RT_MANIFEST type 24 ID1, Common Controls v6.0.0.0, asInvoker/uiAccess=false trong FM |
| CLI Linux thật | --version 0.6.0, --help, print/check mặc định/ví dụ/variant; sai position/clock/unknown/layout/window_style/glass và mode xung đột/bogus trả lỗi |
| Windows GUI, visual, RAM, resource counters, DPI, restore thực tế, hosted CI | **Chờ Windows thật / GitHub CI** |

Test mới kiểm định default bottom/floating, ba kiểu window_style, centering/width/margins/rounding, clip và hitbox không chồng, pagination cho 100/125/150/200% DPI và các biên; tính premultiply, RGB không vượt alpha, alpha 0, phép source-over, pixel coverage cạnh bo và phục hồi coverage từ composite đen/trắng. Các test pixel chạy trên dữ liệu giả lập xác định, không phải ảnh chụp DWM. FM thêm test strict theme, palette/tương phản và formatting native. Log thật trong verification/. Không lấy số test Windows đã link làm số test đã chạy.

## Bản nhị phân đã build (dung lượng file, không phải RAM)

| File | Bytes | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 693248 | a2eb400882da602e732b7a4365cee00ac54c32f4ecdcd44d9fbb7877cd8fe6e4 |
| bin/lite-fm.exe | 598528 | 2bde1c3ddee4f424b13d7c6075d9f311133c24100dbffe8e17426c60a079ce4a |

PE32+ x64, DllCharacteristics 0x8160 (ASLR/high-entropy/NX), shell CUI cho CLI/Ctrl+C, FM GUI. Kiểm import độc lập chỉ thấy DLL hệ thống Windows và không thấy API trực tiếp kết nối mạng/ghi registry/inject/force-kill được rà. Không gói DLL ngoài, EXE chưa ký Authenticode. Kiểm import không chứng minh mọi hành vi của OS hoặc ứng dụng mà người dùng mở.

## Rà soát thiết kế và an toàn

- Dock nổi lấy kích thước theo mật độ, vị trí, cụm ứng dụng và cửa sổ, icon/HICON được copy và cache hữu hạn. Căn giữa trong vùng monitor/working area, ưu tiên Exit/Files và điều khiển, phân trang khi nhiều cửa sổ. Các nhãn dài dùng tooltip lazy trên hover; native Windows xử lý sự kiện, không thêm thread/timer nền. WM_DPICHANGED cập nhật font và hình học; topology thay đổi khi replacement thì đóng, không đuổi theo taskbar mới.
- DWM dùng API documented: dark attr 20, rounded attr 33, Acrylic transient attr 38 trên build 22621+, backdrop Mica cho FM. Alpha redirection attr 39 chỉ khi build 26100+ và DWM hỗ trợ; phiên bản OS lấy bằng RtlGetVersion. Theme contrast/high contrast, glass=false, không hỗ trợ hoặc lỗi có thể chuyển GDI opaque. Khi không xác nhận được đã reset alpha an toàn, đóng và khôi phục thay vì ghi GDI không premultiply. Không kết hợp WS_EX_LAYERED với backdrop. DWM/thiết lập Windows quyết định material thực tế; không có lời hứa blur trong mọi trường hợp.
- Renderer dock lazy dùng **hai DIB top-down 32-bit**, một black/white pass cho nội dung GDI để tái tạo coverage màu/chữ/icon, premultiply BGRA và source-over lên panel opacity/bo góc; ngoài biên alpha=0 và RGB=0. GdiFlush đồng bộ trước đọc pixel; BitBlt copy kết quả. Mỗi DIB ≤1.048.576 pixel, tổng vùng bit ≤8 MiB; dock 800×48 px tương ứng 307.200 B (300 KiB) của hai vùng bit, **không phải RAM process**. Không có framebuffer toàn desktop. Đường opaque không cấp phát cặp DIB alpha. Hủy chọn bitmap trước DeleteDC/DeleteObject, kiểm biên và kết quả GDI, khôi phục trạng thái trước thoát. Cần kiểm halo chữ, alpha trái/phải, composition toggle trên Windows.
- --try chỉ đọc work area/tray để giữ khoảng trống, không đổi taskbar. --replace-bar giữ watchdog độc lập được xác nhận trước hide, thêm HWND reservation riêng không hiển thị để AppBar đặt dải toàn cạnh và dock nổi ở cạnh đó. Drop AppBar/reservation trước guard finish; fallback lỗi có báo chứ không giả success. Không ghi work area vĩnh viễn. Topology/identity/timeout bảo thủ; không đảm bảo khôi phục nếu cả shell+guard bị kill hoặc Explorer treo; --restore và thủ tục khẩn cấp trong README. Reservation HWND ẩn và hành vi Explorer phải được thử Windows thật.
- FM là process riêng, native report ListView ba cột, FullRowSelect, double-buffer, manifest Common Controls v6 nhúng PE đã kiểm; dùng Segoe UI Variable Text nếu có, fallback Segoe UI/system, palette control/toolbar/read-only status; chọn dark/light và Mica/fallback. WM_DRAWITEM/header SaveDC/RestoreDC; danh sách/caption point to bounded owned UTF-16 trong synchronous API; kiểm epoch/index để không mở mục stale sau refresh. Path vẫn guard local/không UNC/device/ADS/reparse, favorites explicit read-only bounded, Esc/Back/Forward/sort/status/open parent/copy path/Show in Explorer được giữ. Một số vùng native có thể theo OS theme; không dùng dark hook undocumented. Mica không ép body phải trong suốt.
- Status vẫn feature opt-in, lazy runtime off, sample chậm qua timer hiện có, dữ liệu RAM physical available/total không phải RAM process. Không có daemon, mạng, telemetry, updater. Không sửa Winlogon, registry persistence, Scheduled Task, SYSTEM, Defender, PowerShell profile, driver hoặc yêu cầu admin. 
- Review độc lập soát ownership HANDLE/HICON/GDI, opaque fallback, cửa sổ guard, kích thước và hitbox DPI, list map/fail-closed, manifest và binary. Source sửa trước final build: restore borrowed DC, guard alpha rollback, sai hitbox ở cửa sổ bo góc, kiểm ListView reset/count, DIB ownership và FillRect status. Portable tests/lint/cross-link chạy lại sau sửa. Không xác nhận hành vi Win32 runtime.
- CI source chỉ quyền contents:read, checkout pin SHA `11bd71901bbe5b1630ceea73d27597364c9af683`, persist-credentials false, pinned Rust, --locked, Linux fmt/test/clippy và Windows check/test --no-run. Không thay đổi repo từ xa, không secrets/release/upload; hosted CI chưa chạy.

API chính thức: [DWMWINDOWATTRIBUTE](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute), [DWM_SYSTEMBACKDROP_TYPE](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type). Áp dụng backdrop từ build 22621, redirection alpha build 26100; alpha bitmap bắt buộc premultiplied.

## Việc còn chờ đo

Đây là bản thay đổi giao diện lớn, chưa thể khẳng định RAM 1–2 MB hoặc hiệu ứng glass thực tế. Bắt đầu --try trên Windows, thử bottom/floating/icons, top/full/labels, contrast, glass=false, bật/tắt Transparency Effects, DPI 100/125/150/200%, nhiều cửa sổ và hai màn hình; kiểm nhãn/lệnh Files/Exit, kiểm cả marker/tooltip/icon. Đo private working set, private bytes, USER/GDI objects/handles và quan sát ≥60 giây; lặp lại nhiều pha resize, mở/đóng cửa sổ, FM theme. Chỉ khi --try tốt mới thử --replace-bar có đường --restore sẵn; kiểm exit, Ctrl+C, hard-kill shell riêng và topology, tuyệt đối không kill cả watchdog. 

SHA256SUMS bao phủ mọi file phát hành trừ chính manifest; hash ZIP ngoài gửi riêng. verification/ là log thực tế của lượt này, đã rút gọn prefix đường dẫn môi trường.
