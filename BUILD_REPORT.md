# Báo cáo build và kiểm tra • lite-shell 0.7.1

**Trạng thái:** bản vá source và hai EXE Windows x64 được build/test/lint trên Dot cloud. Chưa chạy GUI, replacement/recovery thực tế, kiểm góc DWM hoặc đo RAM của v0.7.1 trên Windows. Hosted CI chưa chạy.

## 1. Chẩn đoán từ phản hồi kit Windows

Môi trường người dùng báo: Windows 11 build 26300, 2880×1800, scale 200%. Bản 0.7.0 báo watchdog handshake expired trước GO, sau khoảng 9s, không có journal. FM báo Invalid directory address nhưng address trống dù đưa đường dẫn thư mục local vào CLI. Dock vẫn có tai góc xám và tint nặng. Đây là phản hồi thực của bản cũ; các xử lý sau chưa được kiểm lại trên Windows.

### Watchdog: lỗi thiết kế pipe xác định được

Trong source 0.7.0, `read_by()` dùng PeekNamedPipe để kiểm dữ liệu trong kernel rồi gọi Read của Rust `io::stdin()`. Parent ghi handshake 4 byte rồi payload 5 byte; chúng có thể nằm cùng một lượt dữ liệu 9 byte. Stdin của Rust là shared BufReader: lần đọc 4 byte có thể lấy cả 9 khỏi kernel, giữ 5 byte trong bộ đệm user-space. Lần peek tiếp theo nhìn thấy 0 và chờ mãi, không đọc 5 byte đã có trong buffer. Việc này xảy ra trước parse request/journal/READY/GO, khớp tình huống timeout và không có journal. Đây là lỗi transport có căn cứ source; **chưa xác nhận rằng chính lần chạy Windows của người dùng đã xảy ra read-ahead**.

Kiểm độc lập trên Linux bằng Rust 1.101.0 và một subprocess thực, giữ writer mở, ghi chung 9 byte; FIONREAD thực tế trả:

~~~
raw_available_before=9, raw_available_after_4byte_stdin_read=0, buffered_request=[1, 48, 0, 0, 0]
~~~

Log lệnh/đầu ra thật: verification/stdin-read-ahead-linux.txt. Kiểm này tái hiện cơ chế buffered read, không thực thi Win32 guard.

Bản vá: `shell-platform/src/native.rs` sync_pipe/PipeReader/PipeWriter dùng hai anonymous pipe CreatePipe đồng bộ riêng (non-inheritable endpoints phía parent, chuyển chỉ hai child-end tương ứng vào Stdio). Child đọc GetStdHandle dạng borrowed; không dùng Rust Stdin/Stdout buffered hoặc raw ReadFile trên ChildStdout có thể dùng OVERLAPPED. Reader độc quyền chỉ đọc min(available, số byte cần, cap frame) bằng raw ReadFile, tuyệt đối không read-ahead. WriteFile truyền trực tiếp, không cần FlushFileBuffers blocking. Frame request 9 byte, READY 13 byte, GO/ACTIVE 1 byte, diagnostic cap 512 byte trong `guard_protocol.rs`. Phase deadline riêng, kiểm STOP/peer process và EOF, thông báo `send request`, `await READY`, `validate READY journal`, `send GO`, `await ACTIVE`, lỗi recovery hoặc exit status cụ thể khi biết. Không chỉ tăng timeout.

Trình tự an toàn **không đổi**: guard xác thực parent/image/lease→capture primary RECT/topology/DPI/tray→durable private journal→READY→parent độc lập đối chiếu journal, identity, geometry→GO→child kiểm lại ownership, hide→SPI transient flags 0/readback→ACTIVE. Không GO thì không ủy quyền hide/SET. Mất ACTIVE hay crash chỉ khôi phục theo journal/ownership đã xác thực. Recovery/geometry/topology code giữ nguyên. Trust boundary vẫn là peer cùng chương trình/same user; kiểm expected frame, không quảng cáo rằng mọi trailing traffic độc hại được chặn trước mutation; extra traffic sau active đóng guard. Không kiểm ACL/disk journal hoặc kill/recovery trên Win32 thật trong cloud.

### File manager: đồng bộ path và view

Source cũ parse CLI theo OsString và giữ đường dẫn tuyệt đối; dòng Invalid directory address được tạo bởi go_address khi đọc edit và resolve một giá trị rỗng/không hợp lệ, **không chứng minh parser đã bỏ đường dẫn CLI**. Source cũ gọi SetWindowTextW trước layout đầu tiên với edit nhỏ, bỏ qua kết quả/readback, commit cwd/history trước khi xác nhận editor; có rủi ro địa chỉ hiển thị và listing không đồng bộ. Thời điểm/trigger chính xác của ảnh lỗi Windows chưa được tái hiện.

Sửa tại `shell-fm/src/native.rs` set_editor_text/sync_navigation_editors/verify_startup_address/go_address: prevalidate local path, layout trước đặt text, checked Unicode SetWindowTextW và WM_GETTEXT exact UTF-16 readback, reset caret về phần đầu, verify startup sau ShowWindow trước cho phép navigation, gate notification startup/programmatic. Error path giữ folder/history cũ; nếu rollback editor thất bại, fail closed (không thao tác trên mapping cũ) cho đến sync hợp lệ. Go trống khôi phục current address, không đổi cwd; không phá active user edit khi resize. Không tự thay explicit invalid directory thành folder mặc định. Portable grammar/CLI path tests cho C:\\, D:\\, spaces và tiếng Việt, từ chối drive-relative/UNC/device/ADS/traversal; Win32 build link thêm path-semantics test, chưa chạy Windows. Local drive/ancestor reparse validation, bounded listing và file safety giữ nguyên.
- Cue ASCII `Filter...` bằng EM_SETCUEBANNER, bỏ client-edge bevel cho input, border trung tính do parent paint bên ngoài native control; scrollbars/buttons và một số phần native OS có thể theo theme hệ thống. Không ordinal theme undocumented.
- Icon mới tự thiết kế trong lite-fm.ico, 7 kích thước 16/24/32/48/64/128/256, nhúng GNU RC RT_GROUP_ICON ID101 và RT_ICON, shared LoadIconW/LoadImageW LR_SHARED + WM_SETICON trên chính cửa sổ, không DestroyIcon shared handle. MSVC dùng rc.exe nếu có; thiếu SDK resource compiler thì fallback stock icon, không tuyên bố đã build MSVC. Kiểm actual PE resources bên dưới. Không thêm recursive search trong bản vá này.

### Dock: tint và silhouette trên DPI cao

Bản vá bỏ riêng lớp system backdrop của dock (BACKDROP_NONE, margins0, border NONE và corner DO_NOT_ROUND; DWM alpha bật sau khi xác nhận hỗ trợ build>=26100 và reset an toàn). Native tint trong suốt từ premultiplied redirection surface, **không phải Acrylic blur/frosted backdrop**. FM vẫn documented Mica. Nếu DWM/alpha unsupported, GDI opaque; nếu lần enable có trạng thái mơ hồ không reset được, đóng an toàn. Không layered/backdrop mix hoặc API/private ordinal.
- Region Win32 union các horizontal mask bands của **cùng** rounded_coverage>0 mà compositor dùng, giới hạn <=232 rows, xóa vùng tạm và chuyển ownership cho USER32 chỉ khi SetWindowRgn thành công. Trước show/resize, hit-test và paint mapping theo shape; cache tránh tạo GDI lại khi không đổi shape. Không bảo đảm compositor/OS shadow ngoài surface trên mọi build.
- Radius 14 DIP (28 physical px tại 200%), margin 7, pad/gap/cluster 8/4/9 DIP, neutral dark RGB 22,24,30, tint gradient alpha 0xA0→0xAA (0.627–0.667), rim 1 physical px alpha 36→13 (~0.14→0.05). Glyph stroke 2 px ở 200%, label/clock slots bounded. Portable tests đối chiếu mọi pixel mask/alpha ở 100/125/150/200% và geometry/hitbox 2880×1800@192 DPI; không phải actual screenshot. Hai lazy DIB 32-bit vẫn cap 1,048,576 pixels mỗi surface, tổng vùng bit <=8 MiB, no desktop buffer; không phải process RAM. Chưa xác nhận tai góc biến mất bằng ảnh thật.

## 2. Toolchain và build

- Debian 13 x86-64; Rust/Cargo 1.101.0, rustfmt 1.12.0, Clippy 0.1.101; LLVM-MinGW 20261215 MSVCRT LLVM 23.1.8 và GCC GNU cross-runtime 14.2.0. User-space, checksum installer/linker và metadata/chữ ký/hash runtime Debian kiểm.
- Hello Linux build/run PASS; Hello Windows GNU cross-link PE32+ x64 PASS SHA-256 `b66a0308fa8ddd45332444a8fb179ae398c6ef562968a07a0b61e24f3bce98b1`, không execute.
- Release giữ opt-level=s, LTO, codegen-units=1, strip=true, panic=unwind. Cargo.lock ghim dependency, không thêm crate bên thứ ba. Shipped shell build feature status, config mặc định off. FM feature favorites-config vẫn riêng. Test-only fixture cần protocol-tests, không chứa Win32 mutation, không gói fixture executable.
- GNU linker `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc`; rustflags `-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build`. Windres target-compatible nhúng manifest/icon; MSVC manifest embed riêng và optional RC. Không gói toolchain.

| Kiểm tra source cuối | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace --all-features Linux | **125/125 PASS**: core 37, bar 24, platform unit 24 + integration subprocess 7, FM 26, app 1 + CLI 6 |
| cargo test --locked --offline --workspace Linux (default feature) | **114/114 PASS**, bar 20, không 7 protocol-tests integration |
| cargo test --locked --offline -p shell-fm --no-default-features --features fm | **24/24 PASS**, parser favorites off |
| cargo test --locked --offline -p shell-platform --features protocol-tests --test guard_pipe | **7/7 PASS** riêng; 7 test này đã được tính trong 125 |
| cargo clippy --locked --offline --workspace --all-targets [--all-features] -- -D warnings (Linux cả default/all) | PASS, 0 warnings |
| Cùng Clippy với --target x86_64-pc-windows-gnu (default/all) | PASS, 0 warnings |
| Clippy FM feature-off Linux + Windows --all-targets -D warnings | PASS |
| cargo check --locked --offline -p shell-app --no-default-features (none/bar/fm/status riêng, cả Linux/Windows) | **8/8 PASS** |
| cargo test --locked --offline --workspace --all-features --target x86_64-pc-windows-gnu --no-run | PASS link 8 test executables, chưa chạy Windows |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app | PASS ordinary status compile-off |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm --features shell-app/status | PASS hai EXE bản giao |
| CLI Linux thật | --version 0.7.1, help, print/check default/example/variant, config cũ parse, invalid position/clock/layout/window_style/glass/mode/bogus bị từ chối |
| Windows replacement/FM GUI/restore/DWM/RAM/hosted CI | **Chờ đo thực tế / runtime** |

Subprocess integration dùng chung codec production và mock child stdin/stdout **thực** trên Linux, có timed reader adapter, 3s reaping cap và RAII chỉ kill test fixture nếu cần. Cases: coalesced request, fragmented, EOF before GO, malformed request/READY, mock snapshot missing/mismatch/wrong GO không enter, lost ACTIVE yêu cầu cleanup mock, early exit/portable timeout. Không chạm taskbar, work area, ACL hay journal thật; native deadline Windows không được chạy. Log guard-pipe-regression.txt và host logs. Thêm 5 unit codec tests (bao gồm mô hình read-ahead fail) trong nhóm platform. 

## 3. PE và resource thực tế

| File | Bytes (dung lượng file, không phải RAM) | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 738816 | 919eeeaaaf0e69442fb630869173a7d54c8d3eaff297a8b6b617192629b50a5f |
| bin/lite-fm.exe | 627200 | a5701567a3d47fa73fed27992759d60ba1828b53cbb5fdcbc15bd46b10c6fc7e |

Cả hai PE32+ x64, DllCharacteristics 0x8160 ASLR/high-entropy/NX; shell CUI, FM GUI. Static import và resource walker kiểm:
- Shell có CreatePipe, PeekNamedPipe, ReadFile, WriteFile, DWM/DIB, SPI và monitor DPI APIs. Standard library có thể có thêm API I/O nội bộ; source review xác nhận production guard chỉ dùng raw sync pipe path đã mô tả. Không có SHAppBarMessage/UpdateLayeredWindow; không thấy các import direct network, registry-write, injection/force-kill được rà.
- Ordinary compile-off shell không import GetSystemPowerStatus/GlobalMemoryStatusEx; feature-on EXE này có cả hai nhưng runtime mặc định off.
- FM RT_MANIFEST type24 ID1: LiteShell.LiteFiles v0.7.1.0, Common Controls6, asInvoker/uiAccess=false. RT_GROUP_ICON type14 ID101 có cả 7 RT_ICON nguyên byte với ICO source; ICO SHA `55932b3f38e852da2afe0f5befe729ef87b84636c123e38a2c7018d017c81227`.
- Không gói DLL ngoài/fixture, EXE chưa ký Authenticode. Không suy ra hành vi mọi Windows/handler từ import list.

## 4. Review độc lập, an toàn và runtime cần thử

Review read-only cả transport, shared protocol, startup path/sync, paint/HICON ownership, documented glass preflight và exact HRGN, FM resource and rollback gate; sửa các lỗi lint/compile, bounded subprocess timeout, missing journal/wrong GO cases, rollback fail-closed, alpha disable fallback và test compositor missing argument trước full gate rerun. Không thay logic primary-only SPI/work-area/recovery journal, không re-enable hide_secondary. `--try` đọc-only. `SPI_SETWORKAREA` flags0 tránh đồng bộ broadcast tới hung app trong guard; app đã maximized trước có thể cần restore/remaximize. Đo work area native/try/replace/exit bằng tools/check-workarea.ps1; không chỉnh stale journal, không giết cả hai tiến trình ngoài VM, --restore/Explorer restart nếu cần. No admin, Winlogon/registry persistence, Scheduled Task/SYSTEM, Defender/PowerShell profile, direct network/updater/telemetry. CI contents:read pinned toolchain+checkout, không secret/publish/upload; hosted CI chưa run.

Tài liệu API: [Rust Stdin](https://doc.rust-lang.org/std/io/struct.Stdin.html), [Rust stdio source](https://doc.rust-lang.org/src/std/io/stdio.rs.html), [PeekNamedPipe](https://learn.microsoft.com/windows/win32/api/namedpipeapi/nf-namedpipeapi-peeknamedpipe), [ReadFile](https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-readfile), [DWM attributes](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute), [SetWindowTextW](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setwindowtextw).

**Windows thực tế cần người dùng xác nhận.** Xem WINDOWS_QA.md bước tái hiện 2 lỗi, phase output và 2880×1800@200%. Kiểm `--try` trước, FM exact local path, rồi replacement có recovery sẵn. Chưa có ảnh v0.7.1, RAM/handles, đo thật góc/tint hoặc kết quả kill/restore. Không hứa 1–2 MB hay không còn tai xám. 

SHA256SUMS bao phủ mọi file release trừ chính manifest; hash ZIP ngoài gửi riêng. verification/ chứa log final đã rút prefix đường dẫn môi trường.
