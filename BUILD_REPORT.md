# Báo cáo build và kiểm tra • lite-shell 0.4.0

**Trạng thái:** đủ source và hai EXE Windows x64, sẵn sàng thử **--try**. Build/test/lint trên Dot cloud thành công. Không chạy GUI v0.4.0 trên Windows thật, chưa đo RAM hoặc xác minh hiệu quả lazy tooltip, favorites, multi-monitor recovery thực tế ở bản này.

## Toolchain / lệnh

- Debian 13 x86-64; Rust/Cargo 1.101.0, rustfmt và clippy; LLVM-MinGW 20261215 MSVCRT LLVM 23.1.8 + GCC cross-runtime 14.2.0 cài user-space, không root. Đối chiếu checksum chính thức installer/linker và metadata/chữ ký/hash runtime Debian.
- Hello World chạy Linux và cross-link Windows PE32+ x64 trước project. Hello EXE SHA-256 `afd5a95372fe53a5a28eb852dd4adf192f2e61b6860ba3a3d44abb316f27786b`. Không thực thi PE trên cloud.
- Release `opt-level="s"`, LTO, codegen-units=1, strip=true, **panic="unwind"**. Cargo.lock ghim dependency, không thêm crate bên thứ ba mới; FM tùy chọn parser TOML/serde dùng dependency đã có trong workspace.
- Nếu dùng linker kết hợp tương tự: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc`, `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build"`. Toolchain không phát hành trong ZIP.

## Kết quả trên source cuối

| Kiểm tra | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace (Linux) | **75/75 PASS**; core 33, bar 10, platform 10, FM 15, app 1 + CLI integration 6 |
| cargo test --locked --offline -p shell-fm --no-default-features --features fm | **13/13 PASS**; parser favorites loại khỏi cấu hình |
| cargo clippy --locked --offline --workspace --all-targets -- -D warnings | PASS, không cảnh báo |
| cargo clippy --locked --offline --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings | PASS, không cảnh báo |
| Clippy FM --no-default-features --features fm (Linux và Windows x64) | PASS, không cảnh báo |
| cargo test --locked --offline --workspace --no-run --target x86_64-pc-windows-gnu | PASS, cross-link test binary, chưa chạy Windows |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm | PASS, hai EXE |
| cargo check --locked --offline -p shell-app --target x86_64-pc-windows-gnu --no-default-features | PASS, không feature, thêm bar riêng, thêm fm riêng |
| CLI Linux thật | --version 0.4.0, --help, --print-default-config và --check-config mặc định/ví dụ OK; lỗi position, clock, unknown_key có hint tương ứng; --bogus trả lỗi |
| Win32 GUI, visual/DPI/tooltip/launcher/favorite behavior, RAM/handle và crash recovery v0.4 | **Chờ Windows thật** |

Test mới kiểm chính xác key trong diagnostic (kể cả tên khóa được trích dẫn gây nhầm, giá trị chứa từ khóa), density/contrast/launcher mặc định, bounds layout và phân trang, alias Ctrl+F, CLI favorites có/không feature, strict TOML/cap/đường dẫn/ánh xạ saved/session. Kiểm fmt và lint lại sau chỉnh cấu trúc module portable để loại cảnh báo dependency không dùng ở Linux (không tắt lint).

## Hai binary đã build

| File | Kích thước file (không phải RAM) | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 659,456 B (644.0 KiB) | cb3ecb312f01cf9c25e7c50840353f45432d233ee8183ae4a9e21694798c6f7b |
| bin/lite-fm.exe | 513,024 B (501.0 KiB) | 5962a1e18bf2e17d36eea2fe0e8295b9d958dc8394fb0e21e18737768bdfb3cb |

Cả hai PE32+ x64 DllCharacteristics 0x8160 (ASLR/high-entropy VA/NX). lite-shell CUI cho CLI/Ctrl+C, lite-fm GUI. Static import chỉ DLL hệ thống Windows (comctl32 cho tooltip, native controls). Không thấy WinHTTP/WinINet/Winsock, API inject, set global Windows hook, terminate process hoặc registry write trong import scan trực tiếp. Đây không phải bảo đảm hành vi chương trình bên ngoài được mở hoặc toàn OS. EXE chưa ký Authenticode. Không có DLL phụ phát hành kèm.

FM bản giao gồm feature favorites-config nên chứa code parser TOML; khi không có cờ --favorites thì không đọc/parse file hay khởi tạo module nền. Nếu cần loại parser lúc build, dùng `cargo build -p shell-fm --release --no-default-features --features fm`. Không suy ra private working set từ kích thước EXE.

## Rà soát độc lập

- **Diagnostic:** chỉ phân tích message lỗi của parser; đối chiếu nguyên khóa, không tìm từ "clock"/"position" trong toàn bộ dòng giá trị người dùng. Check/Print vẫn thoát trước native GUI và guard, không ghi config. Cấu hình giới hạn 16 KiB, strict schema, không tự kích hoạt replacement.
- **Density/UI:** preset hữu hạn 26/32/40 logic, font scale riêng theo DPI, clamp chiều cao 1..256 px phù hợp AppBar. Active marker và contrast palette dùng GDI stock brush, font do chương trình tạo được xóa đúng; giữ BeginPaint/EndPaint. Windows thật cần kiểm legibility/contrast ở nhiều DPI.
- **Quick Launch:** runtime mặc định false, modeless ngay cùng bar, 12s tự đóng qua health timer sẵn có và Back. Nội dung chỉ danh sách đã ghim hoặc Files bật; không index, không daemon, thread, hotkey toàn cục hay arbitrary shell. Click theo frame đã paint; dùng launcher cục bộ kiểm path/args trước mỗi lần launch. Không mở file nguy hiểm ngoài policy hoặc nâng quyền.
- **Lazy tooltip:** một native track tooltip HWND và một Unicode buffer được tạo chỉ sau dwell 450 ms ở clipped title hợp lệ; kiểm lại identity và WindowFromPoint; cập nhật/leave/click/DPI/exit giải phóng. Giữ owned UTF16 đến khi Windows destroy; nếu thất bại giữ pointer, log không panic và ngừng thử tạo lại. Cache icon CopyIcon/DestroyIcon giữ ownership và giới hạn như trước. Candidate labels giới hạn 64; vẫn có khung dữ liệu title/layout cần cho hiển thị; không hứa 0 byte overhead. Chưa đo USER/GDI objects hay handle của bar khi idle/hover ở bản này.
- **Guard:** giữ độc lập watchdog, actual monitor topology và fail-closed, không ẩn lại tray mới, chỉ phục hồi HWND Explorer đã xác minh. Reposition/density không sửa work area bằng SPI_SETWORKAREA hoặc registry. Cleanup tooltip trước AppBar bỏ reservation và sau đó guard.finish; Ctrl+C/restore như trước. Cần Windows thật khi Explorer treo, adapter màn đổi, crash và auto-hide.
- **FM:** Ctrl+F cùng Ctrl+L trong owned context, giữ AltGr/điều khiển native; lỗi load/open/copy/pin có ngữ cảnh. Favorites riêng phát động bởi --favorites, giới hạn 16 KiB UTF-8/12 mục; đường config regular local, từ chối reparse/UNC/device/ADS. Parse strict, loại duplicate theo normalized drive/slash/trailing separator, giữ nguyên case phần thư mục vì có volume case-sensitive. Mọi saved path phải hợp lệ lúc load và kiểm lại lúc mở; saved immutable trong UI, session pins riêng max12; không ghi/watch file. Không đọc favorites khi thiếu flag; mở FM từ bar không nạp favorites riêng. Đóng FM rồi chạy lại để thay đổi.
- Không thay Winlogon shell, registry persistence, Scheduled Task, SYSTEM, PowerShell profile, Defender exclusions, driver, updater/network/telemetry. Vẫn không có live RAM widget/search toàn hệ thống/thumbnail; no daemon. Separate process FM khi mở thôi. Các đường dẫn và chính sách không biến app thành security sandbox trước chương trình thù địch cùng tài khoản hoặc file association.

## Mốc người dùng cung cấp (v0.3.0)

Windows 11 Home Single Language build 26300, máy RAM 16 GB. Theo người dùng: --try dark/top PrivWS 1,15 MB, private bytes 1,75 MB, WS 9,91 MB, 117 handles/4 threads, ổn định trong 8 giây quan sát, WM_CLOSE sạch; light/bottom dmy-hm PrivWS 1,13 MB, private bytes 1,61 MB, 117 handles; FM PrivWS 1,31 MB, private bytes 1,91 MB, WS 12,98 MB, 144 handles/4 threads, không còn tiến trình sau đóng. CLI valid/print/restore/version exit 0. Hints sai khóa clock được báo lại ở v0.3 và sửa trong v0.4. Đây là mốc cũ do người dùng báo, không chứng minh v0.4 nhẹ hơn hoặc khôi phục chắc chắn. Hãy đo v0.4 riêng ở idle, hover, quick launch, FM có/không file favorites và sau lặp thao tác nhiều lần (đồng thời USER/GDI objects).

verification/ chứa log thật của v0.4 (prefix đường dẫn máy build đã thay placeholder). SHA256SUMS bao phủ tất cả file phát hành trừ chính manifest. Hash ZIP ngoài gửi riêng.
