# Báo cáo build và kiểm tra • lite-shell 0.7.2

**Trạng thái:** Deep Search có source, hai EXE Windows x64 và tài liệu/test; hoàn tất build, lint và các filesystem/worker test trên Dot cloud. Chưa chạy GUI FM hoặc đo RAM/độ trễ trên Windows thật. Hosted CI chưa chạy.

## 1. Phạm vi và cách dùng

V0.7.2 chỉ thêm Deep Search trong FM, giữ bản vá watchdog pipe, work area/recovery journal và dock của 0.7.1. Đối chiếu với ZIP 0.7.1 đã xác thực SHA-256 `336ab55071e0dae837915a9d06a3d5858995da68efb8395a113ab80eb4e034a7`: **22/22 file source/manifest/test trong shell-platform và shell-bar byte-identical**; shell-core/app chỉ đổi chuỗi phiên bản, Cargo.lock chỉ đổi 5 workspace version fields, CI/QA scripts/ICO/build.rs không đổi (verification/scope-audit.txt). Dependency tree shell-app không link shell-fm, FM vẫn process riêng.

- Gõ trong Filter: lọc literal không phân biệt hoa thường ngay ở danh sách một cấp đang cache, không quét thêm filesystem. **Enter với focus Filter và tên tìm không rỗng** mới bắt đầu Deep Search; không khởi động đệ quy tự động khi nhập chữ, F5 hoặc startup.
- Ví dụ vào **C:\\**, gõ **AppData**, Enter. Cho phép tìm chủ động ngay trên root ổ local hợp lệ (fixed/removable/RAM), với các giới hạn giống thư mục con. Không cho tìm UNC/network/device/ADS, drive-relative, reparse/junction/symlink. Không scan hệ thống C: trên Linux/cloud; thử thật trên Windows mới xác nhận.
- Tìm theo **tên tệp và tên thư mục** (Unicode lowercase substring, không content, không bỏ dấu/chuẩn hóa tổ hợp Unicode), kết quả ghi relative path để phân biệt tên trùng. Nếu cap hoặc thư mục bị từ chối, danh sách có thể không đủ; AppData có thể nằm ngoài phần được duyệt trong một lượt C:\\, thu hẹp scope về C:\\Users hoặc folder cần tìm. Không hứa tìm hết tệp trên ổ.
- Filter đổi, Esc (ngoài native popup đang dùng Esc cho popup), điều hướng/cập nhật, đóng FM hủy lượt tìm, trở về shallow view hoặc folder mới. Chọn kết quả: Open thư mục, file allowlist; Copy path nguyên full path, Copy name basename; Show in Explorer chọn item qua policy cũ. Không mở file EXE/script hay chạy lệnh từ tên file.
- Status tiến độ/số visited, matches, skip/error/truncation; title ghi active/final reason để không mất trạng thái khi status dành cho selected metadata. Khi đã hủy task và I/O cũ vẫn đang trả về, Enter mới có thể báo Busy; chủ động thử lại sau, không có queued worker hoặc auto restart. 

## 2. Giới hạn và ownership

Engine mới `crates/shell-fm/src/search.rs` (stdlib, không dependency mới); `scan()` headless cho test, UI dùng `start()/poll()`. Native FM (`native.rs`, model, visual) chỉ tạo worker từ shortcut Enter. Xử lý trên worker read-only; UI không join, không chờ filesystem từ worker, không gửi pointer dữ liệu qua HWND.

| Trần mặc định | Giá trị / ý nghĩa |
|---|---|
| Độ sâu thư mục | 16 cấp bên dưới root (root depth 0; enumerate entries của directory đã mở) |
| Visited | 50.000 DirEntry đã nhận, gồm lỗi/skip; không ước đoán tổng tệp |
| Admitted matches | 500 kết quả (file/folder); cap hit được ghi là Limited/partial |
| Individual logical path bytes | 4096 (absolute/relative; Windows đếm UTF-16 bytes) |
| Total logical path budget | 2 MiB; tính root, path trong iterator stack/current/new iterator và cumulative admitted result path bytes |
| Open iterator stack | <=64, mặc định độ sâu làm nó nhỏ hơn |
| UI pending+result count | <=500, append <=32 rows/100 ms rồi sort/rebuild một lần ở terminal |
| Query | Filter UI 256 UTF-16 units; engine trước fold <=1024 UTF-8 bytes, không rỗng/NUL |

Mức hard API: depth <=32, visited <=100.000, results <=2.000, path <=4096 bytes, total path <=4 MiB, stack <=64. Native UI chỉ dùng default fixed caps; không có CLI override để bỏ giới hạn. Đây là trần **logical path budget**, không phải đo RSS/RAM process; có overhead của metadata, allocator, native ListView/text, query và OS iterator, đều được giới hạn số mục/path. Kết quả relative được giữ riêng với display text; display và metadata có thể có copy nhưng count/length bounded. Không có ảnh/thumb/index/content hay truy cập file dữ liệu.

Engine iterative DFS giữ ReadDir stack hữu hạn, không thu gom toàn bộ children của thư mục lớn. Trước bất kỳ filesystem walk trên Windows: lexical path là absolute ordinary drive-letter, GetDriveTypeW loại network/unknown/optical, kiểm native guard_local và từng ancestor symlink_metadata/reparse. Kiểm lại trước mở từng iterator/entry, skip symlink/junction/reparse/special path, ordinary names; metadata/permission errors được đếm, không dùng tên hiển thị để dựng path. Check cancellation mỗi item/giữa các ancestry checks/validator và trước publish. Cùng quyền người dùng có thể thay path giữa các syscall (TOCTOU); đây không phải filesystem sandbox, không hứa truy cập/lifetime nguyên tử. I/O đồng bộ local có thể bị driver/ổ chậm; một operation đang block chỉ hủy hoàn toàn khi trả về.

Một permit AtomicBool toàn process FM được RAII giữ từ trước spawn đến sau kết thúc traversal và terminal publication; không chạy hai lượt tìm đồng thời, Busy nếu worker đang retiring. Panic unwind được bắt để xuất lý do worker failed, permit giải phóng. SearchTask.cancel/drop không join; UI drop handle khi hủy, worker còn I/O giữ permit; không daemon/idle scanner, không UI pointers/heap message. Mailbox mutex try_lock phía UI, không I/O dưới lock, hits chuyển sở hữu vec và cumulative path/matches capped; progress atomic snapshots khi active, final summary exact. Timer 100ms chỉ active search, kill khi cancel/finalize, callback app thread append tối đa32 rows mỗi tick; no worker UI mutation. UI giữ immutable root/generation, generation và list epoch loại stale result/click; append ổn định index, final bounded sort rebuild. Navigation, query changes, Esc, F5 và WM_CLOSE hủy; selected actions kiểm relative components, starts_with root/current generation, revalidate actual full path/kind trước open/copy/reveal. Cho phép full drive chỉ từ Enter nonempty cùng bounds, không tự quét all-drive.

## 3. Toolchain và kiểm thử

- Debian 13 x86-64; Rust/Cargo 1.101.0, fmt/Clippy; LLVM-MinGW 20261215 MSVCRT LLVM 23.1.8 và GCC GNU cross-runtime 14.2.0. VM cloud đã reconnect, toolchain reprovision user-space với official checksums và signed Debian metadata; baseline exact ZIP được khôi phục và kiểm 77 hashes. Hello Linux chạy PASS; Hello Windows GNU PE32+ x64 linked SHA-256 `1579b2e31765597ddb3af144450069f0a71fb1d5271a7a069b37fb7568de5d86`, chưa chạy.
- Release opt-level=s, LTO, codegen-units=1, strip=true, panic=unwind. Workspace version 0.7.2; locked dependencies giữ nguyên. Status compile opt-in bản gửi, runtime mặc định off; FM favorites-config feature vẫn tách. Không thêm dependency mới; riêng FM native dependencies và search module chỉ activate khi feature fm. No-feature Windows check/test-link cũng xác nhận clean. GNU linker target-compatible + GCC runtime library và windres để nhúng icon/manifest, MSVC CI chưa chạy.
- Toolchain cross: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc`, rustflags `-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build`; không gói toolchain/artifacts.

| Kiểm tra source cuối | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace --all-features Linux | **135/135 PASS**: core 37, bar 24, platform unit 24 + subprocess 7, FM model 27 + deep search integration 9, app 1 + CLI 6 |
| cargo test --locked --offline --workspace Linux default | **124/124 PASS**; bar 20, không 7 guard protocol integration |
| cargo test --locked --offline -p shell-fm --no-default-features --features fm | **34/34 PASS**, không parser favorites |
| cargo test --locked --offline -p shell-fm --all-features --test deep_search | **9/9 PASS** (đã tính trong 135 và 124) |
| cargo test --locked --offline -p shell-platform --features protocol-tests --test guard_pipe | **7/7 PASS** (đã tính trong 135) |
| cargo clippy --locked --offline --workspace --all-targets [--all-features] -- -D warnings (Linux default/all) | PASS, 0 warning |
| Cùng Clippy với --target x86_64-pc-windows-gnu default/all | PASS, 0 warning |
| FM no-favorites Clippy Linux + Windows --all-targets -D warnings | PASS |
| Feature check shell-app none/bar/fm/status (riêng, trên Linux + Windows); shell-fm không feature (hai targets) | **10/10 PASS** |
| cargo test --locked --offline --workspace --all-features --target x86_64-pc-windows-gnu --no-run | PASS 9 test executables link; Win32/path-semantics tests chưa chạy |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app | PASS ordinary compile-off |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm --features shell-app/status | PASS 2 EXE |
| CLI Linux | --version 0.7.2 / help / print & check default/example/variant; invalid config/mode/bogus từ chối |
| GUI Windows 10/11, root search thật, cancel/permission, RAM/handles, hosted CI | **Chờ kiểm thử thực tế** |

9 integration tests thực chạy filesystem tạm, không scan dữ liệu cá nhân/system drive. Cụ thể: (1) tên tiếng Việt + path/kind/size chính xác qua thư mục con; (2) query blank/whitespace không scan; (3) pre-cancel không hit; (4) validator root/child denied; (5) Unix symlink cycle/outside/root không follow; (6) visited/result/depth/stack caps; (7) per-path/total bytes caps chính xác logical native; (8) một worker bị chặn có cancel, generation mới Busy trước permit release, sau đó generation mới đúng; (9) Drop không join, mailbox result cap. Test model thêm exact relative path/epoch và Enter shortcut. Windows-only CPU path test cho C:\\ / D:\\ + AppData nonempty accepted, blank/drive-relative/root-relative/UNC/device rejected; link được, không thực thi Windows và không quét ổ C thật. Tests permission bằng injected validator (deterministic), không thay quyền hệ thống. Guard regression 7 actual Linux subprocess fixture giữ từ 0.7.1, rerun PASS; không chạy Win32 guard hoặc journal. Historical root-cause log read-ahead Linux 0.7.1 được giữ với tên riêng, không claim rerun.

## 4. Hai PE đã build

| File | Bytes (dung lượng file, không phải RAM) | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 738816 | 383cc81481e7dee628c397edd4d015d604a0c1e57010f471814a2d7719d6679e |
| bin/lite-fm.exe | 664576 | 86ffcf14858882bc866eae143a0e6107ca00c2803cb477049225e2d975e57486 |

Native PE32+ x64, shell CUI/FM GUI, DllCharacteristics 0x8160 ASLR/high-entropy/NX. FM RT_MANIFEST type24 ID1 CommonControls6, LiteFiles0.7.2.0 asInvoker/uiAccess=false và RT_GROUP_ICON type14 ID101 đủ 7 image bytes từ ICO cũ. Kiểm import/resource độc lập không thấy các checked network, registry-write, force-kill, injection, layered/AppBar imports; expected thread/filesystem imports trong FM không chứng minh có idle worker. Shell không link FM/search. Ordinary status compile-off không import GetSystemPowerStatus/GlobalMemoryStatusEx; shipped feature-on vẫn default runtime false. Không DLL ngoài/fixture binary/test artifact, EXE unsigned. Đây là static audit không thay Windows runtime.

## 5. Review và bước thử thật

Các worker độc lập xây engine, native integration, integration tests; review riêng source trước freeze và PE/report sau build. Sửa thêm cap accounting khi path current và iterator mới cùng tồn tại, cancel trong ancestry checks, terminal cancellation/generation/epoch, bỏ retained UI task mailbox, query/refresh/close cancel, exact path action guards, trạng thái partial, Linux Clippy cfg-specific reparse predicate và fm feature gate cho native dependencies (no-feature không link search/platform). Cho phép explicit C:\\ / D:\\ nonempty theo feedback và rerun toàn gate. Không thay source dock/watchdog/recovery. Cùng user có path race, volume I/O chậm, Windows native control/driver behavior và actual RAM chưa đo; no admin/Winlogon/SYSTEM/Scheduled Task/Defender/PowerShell profile/registry persistence, updater/telemetry/network riêng, background scanner hoặc index. CI read-only source, pinned Rust/checkout và locked dependencies, chưa hosted run, không sửa repo từ xa.

Dùng bin/lite-fm.exe --theme dark, nhập đường dẫn local, thử shallow vs Deep Search Enter, relative path duplicate, Unicode, copy/open/reveal, Esc/navigation/close, root-only explicit và Busy nếu cancel I/O chưa trả. Xem WINDOWS_QA.md checklist. Đo thread count/private WS/handles trước, khi tìm, sau cancel/idle và đóng FM; không lấy file size hay 2MiB logical path budget thay RAM đo thật. Dock/replace tiếp tục quy trình an toàn bản cũ; v0.7.2 không khẳng định Windows regression đã chạy.

SHA256SUMS phủ mọi file release trừ chính manifest, ZIP hash ngoài gửi riêng. verification/ chứa các final test/log thật, prefix đường dẫn môi trường đã rút gọn.
