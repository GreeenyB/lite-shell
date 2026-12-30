# Báo cáo build và kiểm tra • lite-shell 0.3.0

**Trạng thái:** đủ source và hai EXE Windows x64, sẵn sàng **thử --try**. Linux tests và Windows target cross-build đã chạy trên Dot cloud. Chưa chạy GUI v0.3.0 trên Windows thật, chưa đo RAM/handle của bản này hay xác nhận khôi phục taskbar thật.

## Toolchain / tái lập

- Debian 13 x86-64, toolchain user-space không root. Rust/Cargo 1.101.0, rustfmt và clippy; LLVM-MinGW 20261215 MSVCRT (LLVM 23.1.8) + GCC cross-runtime 14.2.0. Cài từ nguồn chính thức và kiểm checksum/chứng cứ chỉ mục Debian cho runtime.
- Trước build, Hello World chạy Linux thành công và tạo Windows PE32+ x64. SHA-256 Hello EXE: `4129f23458195e3d48b1c40752daf4fe508e031afc13c274a58002ae2deb5dc4`. Không thực thi EXE Windows trên cloud.
- Release **opt-level="s", LTO, codegen-units=1, strip=true, panic="unwind"**. Cargo.lock ghim dependency. Cấu hình GNU cross-link kết hợp: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc`, `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build"`. Không chứa toolchain trong ZIP. Build trên máy Windows theo README.

## Kết quả trên source cuối

| Kiểm tra | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace (Linux) | **65/65 PASS**, 0 failed: core 29, bar 9, platform 10, FM 11, app 1 + 5 CLI integration |
| cargo clippy --locked --offline --workspace --all-targets -- -D warnings | PASS, không cảnh báo |
| cargo clippy --locked --offline --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings | PASS, không cảnh báo |
| cargo test --locked --offline --workspace --no-run --target x86_64-pc-windows-gnu | PASS, cross-link test harness; không chạy Win32 |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm | PASS, 2 EXE |
| cargo check --locked --offline -p shell-app --target x86_64-pc-windows-gnu --no-default-features | PASS, cả không feature, thêm bar và thêm fm riêng |
| CLI Linux thật | --version 0.3.0 / --help / --print-default-config OK; template in ra và file ví dụ được --check-config chấp nhận. Key position sai có gợi ý edge. File quá lớn, không UTF-8, đường dẫn symlink và mode xung đột bị từ chối; --bogus trả lỗi. |
| GUI, đa màn hình, DPI đổi trực tiếp, crash restore, RAM và USER/GDI objects v0.3 | **Chờ Windows thật** |

Các ca mới: clock format hữu hạn, TOML mặc định round-trip, no-GUI mode xung đột, pin host/device tên không hợp lệ, integration thật gọi binary Linux và kiểm file không đổi; bố trí đồng hồ, topology monitor order/primary đổi và cấu hình không xác minh được; FM định tuyến phím tắt theo focus, AltGr/native combo, hướng sort và pins giới hạn 12.

## Hai binary

| File | Kích thước file (không phải RAM) | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 649,728 B (634.5 KiB) | cb276ec5afcd01d9c11aecae7176da149b3672b4a2aff33b709d0cbd359c55ce |
| bin/lite-fm.exe | 322,048 B (314.5 KiB) | 8b8a8305a8869b441a3b440e21da342d11d258647bdf9d59ac080d81c339578c |

Cả hai PE32+ x64, DllCharacteristics 0x8160 (dynamic base, high entropy, NX). lite-shell CUI cho CLI/Ctrl+C; lite-fm GUI. Kiểm import trực tiếp chỉ thư viện hệ thống (thêm comctl32 cho native tooltip của bar); không thấy WinHTTP/WinINet/Winsock trong bảng import trực tiếp. Không có DLL phụ phát hành kèm. EXE chưa ký Authenticode; không nâng quyền. Kiểm import không bảo đảm hành vi của ứng dụng liên kết hoặc các chương trình do người dùng ghim.

## Rà soát độc lập và sửa

- **Điều khiển CLI**: print/check xử lý và kết thúc trước GUI/native/guard. Cấm xung đột mode, giới hạn 16 KiB UTF-8, strict schema và path cục bộ trên Windows, kiểm reparse/thiết bị/ADS. Bổ sung 5 integration tests chạy thực tế binary trên Linux. Check không thử chạy hoặc thăm dò sự tồn tại EXE ghim; khi click vẫn xác minh path. Same-user TOCTOU không phải sandbox.
- **Native tooltip**: dùng common controls, TTF_SUBCLASS chỉ trên cửa sổ bar thuộc app, không hook tiến trình ngoài. Giữ tối đa 64 tiêu đề Unicode NUL-terminated và boxed storage cố định trước AddTool; native HWND hủy trước giải phóng. Rà độc lập phát hiện rủi ro hiếm nếu native add/destroy trả lỗi; sửa lưu buffer trước call, không panic khi ghi lỗi, giữ ownership và tắt thử tạo lại khi cleanup lỗi. Không tạo tooltip HWND nếu không có tiêu đề bị cắt. Cần thử hover/đổi trang DPI và theo dõi USER/GDI objects thật.
- **Guard / AppBar**: snapshot monitor device name, rcMonitor và primary (không lấy rcWork đã bị AppBar đổi), giới hạn số monitor; kiểm trước và trong arm, kiểm định kỳ theo cadence sẵn có (≤1 Hz topology checks trong helper). Nếu WM_DISPLAYCHANGE khi replace, topology thay đổi hoặc taskbar không còn như snapshot, dừng replacement; xóa AppBar rồi khôi phục những thanh cũ còn hợp lệ, không chase/ẩn thanh Explorer mới. Target mất hoặc thuộc owner khác được bỏ qua; target còn tồn tại nhưng không xác minh được báo lỗi thay vì xác nhận restore giả. Không ghi SPI_SETWORKAREA/registry. Đổi DPI không đổi topology thì bố cục/negotiation mới nếu guard còn khỏe. Cần Windows thật cho multi-monitor, auto-hide, display hotplug, hung Explorer, crash.
- **FM**: Alt history theo đúng focus native, AltGr và popup combo giữ hành vi native; tránh repeat activation. Pin thư mục tối đa 12 chỉ trong bộ nhớ phiên, kiểm local path trước mở; xóa pin không xóa file. Copy name/path qua CF_UNICODETEXT và ownership clipboard; Parent/sort/history tôn trọng lựa chọn và revalidation. Chặn UNC, reparse, đường dẫn device, script và executable trong FM. File association là ngoài trust boundary.
- **Giữ nhỏ và an toàn**: FM vẫn process riêng, không resident nếu không chạy. Không daemon, index, network/telemetry/updater hoặc thay Winlogon shell, registry persistence, Scheduled Task, SYSTEM, PowerShell profile, ngoại lệ Defender. Không có thêm dependency runtime ngoài DLL Windows. Tạm chưa thêm widget RAM live, nút quick launcher riêng (pins đã có) hoặc thumbnail để ưu tiên RAM và tránh tăng rủi ro chưa đo.

## Mốc đo do người dùng cung cấp, không phải v0.3

Trên Windows 11 Home Single Language build 26300, máy 16 GB RAM, **v0.2.0** người dùng báo: bar --try dark/top Private Working Set 0,98 MB, Private Bytes 1,54 MB, WS 9,07 MB, 107 handles, 4 threads, không thấy tăng trong 8 giây; light/bottom và một pin Notepad 0,96/1,41 MB; FM 1,32/1,90 MB, WS 12,92 MB, 144 handles, 4 threads. Người dùng báo WM_CLOSE sạch, không còn tiến trình, CLI restore/help/version exit 0 và bogus exit 1. Mốc ngắn này không chứng minh không có leak hoặc thay thanh/khôi phục crash; không suy ra RAM v0.3. Đo lại bằng tools/measure-ram.ps1 và theo dõi USER/GDI objects qua nhiều vòng.

verification/ chứa log thật (đường dẫn riêng đã thay bằng placeholder). SHA256SUMS bao phủ các file phát hành trừ chính manifest. Hash ZIP ngoài gửi riêng.
