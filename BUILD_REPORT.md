# Build & review • lite-shell v0.1.0

**Kết luận:** đủ source và 2 binary x64 để **thử `--try` trên Windows thật**. Build + test logic đã chạy trên Linux; chưa chạy Windows GUI, chưa đo RAM hoặc xác nhận recovery trên Windows 10/11 thực tế. Đây không phải thay Explorer hoàn toàn hay khuyến nghị cài làm shell mặc định.

## Toolchain

- Host Debian 13.7 x86_64; toolchain user-space, không root. rustc 1.101.0 (4fe83d837), cargo 1.101.0 (6b5fa4792); LLVM 23.1.8.
- Windows target: x86_64-pc-windows-gnu. LLVM-MinGW 20261215 (MSVCRT) + GCC cross-runtime 14.2.0 (Debian x86-64/posix) để liên kết các thư viện unwind. Rustup checksum đã đối chiếu; gói runtime lấy từ chỉ mục Debian kiểm chữ ký/hash. Không cần phát hành thêm DLL riêng.
- Trước khi build dự án: chương trình Hello World chạy được trên Linux và cross-link thành Windows PE32+ x86-64, SHA-256 `2ff1a17d7d0e885d5ed9ac5cbeb53ac58ef2c1cb8bbdb9e0d0c56fd8b948e387`. Không thực thi PE trong cloud.
- Release: opt-level="s", LTO, codegen-units=1, strip=true, **panic="unwind"**. Cargo.lock ghim phiên bản; dùng `--offline --locked` sau khi cache đủ crate.
- GNU cross-build: đặt `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc`; bản này link thêm `-L native=<GCC14-lib-dir>` trong `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS` và dùng `--remap-path-prefix=<scratch>=/build` để không lưu đường dẫn workspace riêng trong executable. Giữ bin/ cạnh nhau sau khi giải nén.

## Trên source cuối

| Kiểm tra / lệnh | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace (Linux) | **30 passed, 0 failed**: shell-core 17, shell-bar 4, shell-fm 4, shell-platform 4, shell-app 1. |
| cargo clippy --locked --offline --workspace --all-targets -- -D warnings | PASS |
| Cùng lệnh Clippy + --target x86_64-pc-windows-gnu trước dấu -- | PASS |
| cargo test --locked --offline --workspace --target x86_64-pc-windows-gnu --no-run | PASS, link test binaries; không phải đã chạy test Win32 |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm | PASS, hai PE32+ x64 |
| cargo check -p shell-app --locked --offline --target x86_64-pc-windows-gnu --no-default-features | PASS; cả cấu hình thêm --features bar và thêm --features fm kiểm tra riêng |
| CLI portable | --help / --version OK, tùy chọn không hợp lệ trả lỗi |
| Đo RAM thật, smoke GUI/DPI, taskbar/Explorer restart | **Chờ Windows thật**, xem README |

**Bộ test kiểm gì:** TOML/CLI (giới hạn kích thước, key sai, xung đột, default không thay thế, hide_secondary opt-in), queue FIFO/bão hòa, config path chặn device/stream, hitboxes bảo đảm không chồng/tràn ở các bề rộng và DPI, phân trang cửa sổ, nút bị tắt không phát action, giới hạn + lọc thư mục + tên Unicode/điều khiển + policy loại file, guard protocol/chọn primary/secondary và từ chối snapshot không hợp lệ. Đây là test logic; không mô phỏng thành công toàn bộ Explorer.

## Output thật

| File | Kích thước file, không phải RAM | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 565 248 B (552 KiB), subsystem CUI để dùng CLI/Ctrl+C | 799295275e7b536adc471abb1173ce3e31389c40d1f6c50ec5107158e10486c2 |
| bin/lite-fm.exe | 296 960 B (290 KiB), subsystem GUI | afeab9078ca58075eaf91d038e494fd6a38d35ec7260e094de28d58f9c51304b |

Cả 2 PE có DllCharacteristics 0x8160 (dynamic base, high entropy VA, NX). Kiểm import thường: cả hai chỉ import thư viện hệ thống Windows. Không thấy WinHTTP/WinINet/Winsock trong import trực tiếp của hai binary dự án; điều này **không** chứng minh mọi Windows handler/OS không bao giờ dùng mạng. Không phát hiện DLL phụ ngoài các DLL Windows và CRT có trong hệ thống. Chưa ký binary; không cấp quyền admin. 

## Các điểm đã rà độc lập và sửa trước khi giao

- **Work area & nhiều màn:** lần rà đầu, hide tất cả taskbar dù chỉ có bar mới ở màn chính. Đã đổi sang primary-only mặc định; xử lý taskbar phụ là lựa chọn TOML rõ ràng. Chỉ động vào taskbar sau khi đối chiếu HWND, lớp cửa sổ, PID và đường dẫn tiến trình Explorer của Windows. Sau khi ready, helper xác nhận mục tiêu, quyền sở hữu, trạng thái thực tế và tín hiệu hủy trước từng thao tác.
- **Khôi phục có thể quan sát:** trước đây lỗi khôi phục ở Drop có thể im lặng; hiện đường thoát bình thường gọi finish trả Result sau khi bỏ AppBar; destructor dự phòng ghi lỗi không panic. Handle thật của tiến trình + pipe handshake cộng snapshot hai phía; helper không chạy từ PATH. Hai tiến trình bị kill cùng lúc hoặc Explorer treo vẫn cần --restore/Task Manager.
- **UI và tài nguyên:** RAII cho mutex/event/process handles; không đóng stock GDI objects; font tự tạo được gỡ/chuyển và giải phóng; WM_PAINT/BeginPaint/EndPaint đi cặp; WinEvent callback chỉ gửi thông báo gộp tới message pump. FM không giữ bộ nhớ riêng khi tiến trình đã thoát. Clipboard chỉ ghi đường dẫn khi người dùng chọn copy, không ghi log clipboard; chuyển ownership cho Windows khi đặt thành công.
- **Input & quyền:** config local strict, kích thước tối đa 16 KiB; FM không duyệt ổ mạng/reparse point/kích hoạt shortcut hoặc script; hoạt động mở file gọi `ShellExecuteW` với `open`, đường dẫn đầy đủ, không ghép lệnh. Không can thiệp Winlogon/Scheduled Tasks/SYSTEM/Defender/PowerShell profile, không có network/update/telemetry hay driver. Xác thực đường dẫn này không phải ranh giới bảo mật với tiến trình thù địch cùng user đang thay đổi file.
- **Giới hạn:** AppBar dựa trên shell Windows, không hứa reclaim vùng bottom vốn do Explorer giữ. Không có khay hệ thống/Start/Search thay thế. Thay đổi topology, auto-hide, RDP; đóng parent hoặc helper bất thường, khôi phục work area khi crash và private working set phải kiểm trực tiếp. Script đo RAM kèm theo đã rà source, chưa chạy Windows PowerShell thật.

Thư mục verification/ chứa đầu ra chạy thật (thay prefix đường dẫn build bằng <project>/<toolchain>).

SHA256SUMS chứa hash của tất cả file phát hành **trừ chính manifest**. ZIP ngoài cùng có hash riêng trong tin nhắn bàn giao.
