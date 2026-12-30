# Báo cáo build và kiểm tra • lite-shell 0.2.0

**Trạng thái:** đủ mã nguồn và hai EXE Windows x64, sẵn sàng **thử chế độ --try**. Linux test và Windows target cross-build đã chạy trên Dot cloud. Chưa chạy GUI v0.2.0 trên Windows, chưa xác nhận việc thay thanh/khôi phục thật hoặc RAM thực tế v0.2.0.

## Toolchain và cấu hình build

- Debian 13 x86-64, toolchain user-space, không dùng root. Rust/Cargo 1.101.0; LLVM-MinGW 20261215 (MSVCRT, LLVM 23.1.8), GCC cross-runtime 14.2.0.
- Rust toolchain và std hai target cài từ nguồn chính thức; checksum installer/LLVM và thư viện runtime Debian được đối chiếu.
- Trước build dự án, chương trình Hello World chạy trên Linux thành công và tạo PE32+ x64 Windows: SHA-256 `7167fe1422b0a16aabf2b901528d3d5c256edcbfcab73eaf876e5fddeb2fdaec`. Không thực thi EXE Windows trên cloud.
- Release: opt-level="s", LTO, codegen-units=1, strip=true, **panic="unwind"**.
- Cargo.lock khóa phiên bản. Đặt `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc` và `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build"` khi dùng bộ linker kết hợp như bản đóng gói. Tùy môi trường có thể dùng bộ GNU MinGW hoặc MSVC Windows phù hợp khác.

## Kết quả trên source đã đóng băng

| Kiểm tra | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace (Linux) | **45/45 PASS**, 0 failed: shell-core 22, shell-platform 7, shell-bar 7, shell-fm 8, shell-app 1 |
| cargo clippy --locked --offline --workspace --all-targets -- -D warnings | PASS, không cảnh báo |
| cargo clippy --locked --offline --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings | PASS, không cảnh báo |
| cargo test --locked --offline --workspace --no-run --target x86_64-pc-windows-gnu | PASS, link test harness, không chạy Windows |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm | PASS, 2 EXE |
| cargo check -p shell-app --no-default-features --target x86_64-pc-windows-gnu --locked --offline | PASS, cả không feature, thêm bar hoặc thêm fm riêng |
| CLI portable | --version 0.2.0 / --help OK; --bogus lỗi |
| Smoke GUI, khôi phục thật, handle leak, RAM v0.2.0 | **Chờ Windows thật**, xem README |

Test mới phủ kiểu Edge, giới hạn và cấu trúc pins, đường dẫn sai, kiểm tra PID cho thao tác native, hình học AppBar dưới/trên, phân trang và thứ tự cửa sổ ổn định, lịch sử điều hướng có giới hạn, sort theo metadata, định dạng size và UTC. Không phải mô phỏng đầy đủ hành vi Explorer.

## Hai binary đã build

| File | Dung lượng file (không phải RAM) | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 624,128 B (609.5 KiB) | 03930b6bf956cee59cec43d5089dd74301e4afb9b1919b64e5c9c875a4e7cad3 |
| bin/lite-fm.exe | 316,928 B (309.5 KiB) | 12a985f680665b69dfa9d69f328d2539002b50678365586005b8ee3e0c1e4121 |

PE32+ x64. lite-shell subsystem CUI để giữ CLI/Ctrl+C; lite-fm subsystem GUI. DllCharacteristics 0x8160 (dynamic base, high-entropy VA, NX). Kiểm import trực tiếp thấy thư viện hệ thống Windows, không thấy thư viện WinHTTP/WinINet/Winsock. Kiểm này không thể chứng minh hành vi của mọi ứng dụng bên ngoài được mở. EXE chưa ký Authenticode. Không có DLL phụ phát hành kèm.

## Rà soát độc lập

- **Icons:** chỉ lấy HICON mượn bằng API cửa sổ với timeout và fallback class; CopyIcon tạo bản sở hữu, chỉ DestroyIcon bản sở hữu. Cache tối đa 64 mục, frame giữ tham chiếu hợp lệ qua paint, không giải phóng brush/font stock. Không scan executable/COM để tạo icon. Cần đo USER/GDI objects thật để xác minh hành vi lâu dài.
- **Thao tác cửa sổ:** xử lý snapshot HWND/PID đã paint, đối chiếu owner/eligibility trước thao tác; click giữa thu nhỏ, action strip click phải không modal; chỉ WM_CLOSE khi chọn Close, không cưỡng chế kết thúc ứng dụng. Không phải biên bảo mật trước tiến trình thù địch cùng user.
- **Top/bottom và recovery:** chế độ --try chỉ đọc work area/vị trí native tray để đặt overlay. --replace-bar có guard trước khi AppBar; primary-only mặc định, tùy chọn phụ rõ ràng; không ghi SPI_SETWORKAREA vĩnh viễn. Chọn vị trí tôn trọng vùng Explorer cấp. Cần thử Windows auto-hide, multiple monitors, kill/crash, restart Explorer.
- **Pins:** tối đa 8, args hữu hạn. Xác minh .exe đường dẫn drive-letter cục bộ và kiểm từng component không reparse; chặn device path, ADS và một số command/script hosts. Chạy trực tiếp một ứng dụng do người dùng tin cậy, không shell quoting tự chế, không nâng quyền. Không biến launcher thành sandbox chống EXE hoặc đối số độc hại.
- **FM:** riêng process, drive picker local, lịch sử hạn 32 mỗi phía và chỉ commit khi đọc thư mục thành công, sort/filter reset selection, dùng OsString gốc; kiểm lại đường dẫn trước mở; clipboard chuyển ownership đúng. Không đọc đệ quy, không ghi/xóa tệp, không thêm persistence/network.
- **Giới hạn:** không dùng Winlogon shell, task/service SYSTEM, Scheduled Task, registry persistence, Defender exclusions, PowerShell profile, cập nhật tự động, telemetry hoặc driver. App có thể bị ứng dụng ngoài hoặc Explorer lỗi ảnh hưởng; không bảo đảm khôi phục nếu cả app/guard bị kill cùng lúc. Date/RAM telemetry trên bar và thumbnail chưa đưa vào để không tăng chi phí chưa đo.

## Mốc kiểm thử của người dùng

Mốc tham khảo **v0.1.0** do người dùng báo trên Windows 11 Home Single Language build 26300, RAM máy 16 GB: bar ở --try dark/light private working set khoảng 0,96–0,98 MB; private bytes 1,43–1,55 MB; FM private working set khoảng 1,30 MB, private bytes 1,89 MB. Người dùng báo close sạch, CLI và restore chạy. Đây không phải số đo của v0.2.0, không phải test thay thanh/crash. Cần chạy cùng quy trình `tools/measure-ram.ps1` để đánh giá bản mới.

Thư mục verification/ chứa log kiểm tra của bản v0.2.0 (prefix workspace cục bộ đã được thay bằng placeholder). SHA256SUMS bao phủ mọi file trong gói trừ chính manifest. Hash ngoài ZIP được gửi riêng.
