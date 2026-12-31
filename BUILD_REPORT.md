# Báo cáo build và kiểm tra • lite-shell 0.8.1

**Trạng thái:** bản sửa Deep Search riêng cho LiteFM. Source, hai EXE Windows x64, portable tests, Clippy và Windows GNU cross-link/build hoàn tất trên Dot cloud. **Chưa chạy 0.8.1 trên Windows thật; không có benchmark tốc độ/RAM hoặc kết quả tìm trên ổ C: thật.** Hosted CI chưa chạy. Dùng --try trước với dock; cài mới bằng cách giải nén thư mục riêng, không ghi đè EXE đang chạy.

## 1. Vấn đề, nguyên nhân và phạm vi

Người dùng báo v0.7.2 tìm `Asus` từ `C:\` đạt giới hạn 50.000 mục nhưng không hiện `C:\Users\Asus`. Source cũ dùng DFS (mở một nhánh rồi đi sâu trước sibling); vì vậy các cây lớn nhiều tầng có thể dùng hết ngân sách visit trước khi đến thư mục nông cần tìm. Đây là cơ chế xác định từ source và phù hợp hiện tượng người dùng báo, không phải trace đo thực tế trên máy Windows. V0.8.1 thay đổi thứ tự traversal, giảm chi phí metadata per file trên Windows, tránh một số subtree hệ thống ở drive root và giữ các hit đang stream hiện ngay. Nếu vẫn gặp cap/quyền/I/O, kết quả vẫn có thể thiếu; thử phạm vi hẹp hơn `C:\Users` hoặc folder cần tìm.

| Phần | Thay đổi |
|---|---|
| `crates/shell-fm/src/search.rs` | FIFO BFS, queue/path budget, root-only exact skip, ưu tiên Users trong cùng depth 1, count policy skips, trước mở directory xác minh đầy đủ ancestry và local-volume, một worker và một directory iterator |
| `crates/shell-fm/src/search_entries.rs` | Adapter native Windows FindFirstFileExW / FindNextFileW và FindClose RAII; parser dữ liệu enumerated/count/FILETIME/UTF16, portable std::fs; các test type/flag |
| `crates/shell-fm/src/native.rs`, `visual.rs` | Append streaming discovery order, không auto sort/rebuild lúc terminal, sort sau khi xong, BFS indicator, giữ selection/row identity, hiển thị policy_skipped/partial; generation checks/cancel vẫn giữ |
| `crates/shell-fm/tests/deep_search.rs` | 14 integration tests, 5 ca mới và cập nhật queue/cap/cancellation regression |
| `README`, `CHANGELOG`, `WINDOWS_QA`, `ARCHITECTURE`, FM README | Cách dùng, giới hạn, trạng thái kiểm chứng mới |
| `Cargo.toml`, `Cargo.lock`, `shell-app/main.rs`, `shell-core/lib.rs`, native FM manifest | Version-only 0.8.1 |

So baseline chính xác *v0.8.0 version 1* ZIP 1.156.061 byte SHA-256 `af34deef44dd44e415cabf07797f81872750f0df08e63db3fcae5ce8881e189c`: 26/26 file crate/source/test trong **shell-bar + shell-platform byte-identical**. Core/app/Cargo/manifest chỉ bump version, 44/44 third-party locked name/version/checksum giữ nguyên; CI, FM app icon, resource build script, model/CLI, QA PowerShell scripts, dependency notices byte-identical. Không thêm Cargo dependency. Vẫn giữ animation/auto-hide/restore guard/Quick Control/Quick Launch/audio/BT của 0.8.0. Không sửa remote GitHub. Bằng chứng `verification/scope-audit.txt`.

## 2. Cách hoạt động và giới hạn

1. Gõ Filter ở thư mục hiện tại chỉ lọc một cấp đã load. Enter tại Filter, query nonempty, lexical absolute local drive-letter folder/root hợp lệ mới tạo Deep Search. Không đọc nội dung file, không scan tự động ổ đĩa khi gõ, không full-text indexing, MFT, dịch vụ nền, admin, telemetry/network/updater. Trên Windows GetDriveTypeW chỉ chấp nhận fixed/removable/RAM, từ chối drive-relative, UNC/network/device/raw namespace/ADS/nonordinary; local path và ancestor được xác minh trước từng directory open. Linux helper không quét `/` host và dùng temp fixtures.
2. Duyệt một directory, emit matching entries từ dữ liệu enumerate, enqueue child folder hợp lệ. Sau đó pop front của FIFO và xử lý directory kế. Discovery depth không giảm; không chạy DFS, không mở nhiều iterator cùng lúc. Khi root được xác định đúng drive root, cái tên `Users` (case-insensitive) được ưu tiên trong queue depth 1, không vượt depth; nếu cap đã đầy có thể bỏ đúng một tail cùng depth khi đủ logical budget và đánh dấu Limited. Không hứa ưu tiên mọi profile/installation path tùy biến. Không sort toàn bộ filesystem.
3. Root-only policy không đi xuống `$Recycle.Bin`, `System Volume Information`, `Windows\WinSxS`, `Windows\Installer`, `Windows\SoftwareDistribution` (exact relative components, case-insensitive ASCII). Matching chính directory vẫn có thể hiện nếu là entry hợp lệ và không bị blocked attrs; skip chỉ descent, đếm policy skips/partial. Explicit scope bên trong system directory không tự bị prune; user folder trùng tên ở path khác không bị prune. AppData hidden bình thường vẫn eligible, không loại theo hidden flag. Không traverse known reparse/symlink/device/offline/recall và unsupported special.
4. Windows native backend chỉ tạo mẫu wildcard `*` với internal extended drive prefix từ ordinary drive-letter/components đã kiểm và local drive type; không nhận device path/wildcard user nhập. `FindFirstFileExW(FindExInfoBasic,FindExSearchNameMatch,...,FIND_FIRST_EX_LARGE_FETCH)`; fallback flags=0 chỉ mã unsupported 1/50/87 (INVALID_FUNCTION, NOT_SUPPORTED, INVALID_PARAMETER), không retry quyền/path sai. `FindNextFileW`, `FindClose` RAII kể cả cap/cancel/error; ERROR_NO_MORE_FILES là EOF có leaf check, ERROR_FILE_NOT_FOUND khi mở được kiểm lại directory để không báo rỗng sai; lỗi khác terminal per-directory, đếm và continue admitted queue. `WIN32_FIND_DATAW` name từ bounded NUL UTF16 exact OsString; `.`/`..` skip, attributes & size low/high (u64), FILETIME 100ns converted checked relative epoch, zero/out-of-range unknown; directory size không bịa. Không metadata syscall native trên mỗi file; validate ancestry trước descent, leaf ngay trước API/retry/EOF và exact selected path/kind trước Open/Copy/Reveal/metadata action. Known blocked ancestor bị từ chối trước additional directory-only validator. Tên hiển thị không dùng làm action path. No direct content read or recall request; same-user races và driver/metadata I/O không thể bảo đảm không hydrate/block, không phải sandbox.
5. Cancellation/generation/worker permit giữ thiết kế trước: count+path admission bounded, one worker permit, cooperative cancellation giữa items/ancestor checks. UI detach/cancel immediately, no join nếu synchronous I/O đang block; không tạo worker mới cho tới permit trả, no idle worker/index. `SearchTask` mailbox `try_lock`, publish từng hit trong khi scanning; UI timer 100ms chỉ active, append tối đa32 hàng/tick và cap500. Không resort hoặc clear/rebuild toàn bộ list khi hoàn tất; giữ discovery BFS order và selection, headers không giả sort indicator. Explicit sort sau terminal có thể reorder; trong active search báo chờ. Query change/Enter mới thành công/navigation/Esc/F5/WM_CLOSE invalidate generation và stale rows. Relative paths exact, action policy cũ không chạy EXE/script. Native open/GUI behavior cần smoke test thật.

| Giới hạn | Mặc định | Hard API cap |
|---|---:|---:|
| Depth (root depth 0) | 16 | 32 |
| Visited yielded entries | 50.000 | 100.000 |
| Admitted matches | 500 | 2.000 |
| Individual logical absolute/relative path | 4096 B | 4096 B |
| Tổng logical path budget | 2 MiB | 4 MiB |
| Pending-directory queue (`max_stack` field legacy) | 512 | 1024 |
| Traversal directory iterator đang mở | 1 | 1 |

Logical bytes charge immutable root, pending paths, active directory plus logical iterator/validation copy, current candidate (prejoin prediction+actual recheck), cumulative admitted relative result paths (không free khi UI drain). Giới hạn path/queue làm skip branch không abort phần FIFO đã nhận; hit shallow vẫn có thể emit nếu result/path budget còn. Visit/result limit stop, không extra fetch để detect EOF. 2MiB là logical path budget, không phải private working set; còn allocation overhead, UTF16 pattern, native ListView, OS handles/cache. Queue/path/visit/depth/result/policy flag rõ partial. Errors/skip count không ước đoán những file chưa duyệt. Không có CLI override để bỏ cap trong FM UI.

## 3. Test đã chạy và toolchain

- Debian 13 x86-64 cloud riêng (VM reconnect, khôi phục baseline exact manifest), toolchain user-space chính thức xác thực checksums/signed Debian metadata. Rust/Cargo1.101.0, rustfmt/Clippy, LLVM-MinGW20261215 MSVCRT LLVM23.1.8 + GCC runtime14.2.0. Hello build/run Linux PASS; x64 Windows GNU `Hello` PE link PASS SHA `ce896d31addde9c6376c343535187916549170a3ebcbac51eea0397557122e6e`, chưa thực thi. Cargo fetch `--locked` rồi các gate offline. Release opt-level=s, LTO, codegen-units=1, strip=true, panic=unwind; cross linker `x86_64-w64-mingw32-gcc`, GNU runtime native dir và windres như bản trước, remap build paths. Không gói toolchain/cache.

| Kiểm tra | Kết quả thực tế |
|---|---|
| `cargo fmt --all --check` | PASS |
| `cargo test --locked --offline --workspace --all-features` Linux | **167/167 PASS**: core38, bar39, platform28+8 subprocess, FM33+14 filesystem integration, app1+6 CLI |
| Linux workspace default | **155/155 PASS** |
| FM lean `--no-default-features --features fm` | **45/45 PASS** |
| Deep Search regression `-p shell-fm --all-features --test deep_search` | **14/14 PASS** (subset) |
| Guard pipe regression | 8/8 PASS (subset) |
| Clippy Linux default/all + Windows target default/all `--all-targets -- -D warnings` | PASS, 0 warning |
| FM no-favorites Clippy Linux/Windows | PASS |
| Feature check none/bar/fm/status/audio/bluetooth shell-app + no-feature FM trên hai targets | 14/14 PASS |
| `cargo test --locked --offline --workspace --all-features --target x86_64-pc-windows-gnu --no-run` | PASS 9 test EXEs link, không run Win32 |
| Windows GNU release ordinary / shipped status+audio+BT | PASS, 2 shipped PE |
| CLI no-GUI 15 invocations actual Linux | PASS success/error exit codes, version0.8.1/default/example/invalid fields |
| Native actual C: search, elapsed time, RAM, UI behavior, cancel I/O device, hosted CI | **CHỜ TEST WINDOWS THẬT** |

Ca kiểm mới (actual portable temp-tree, không dữ liệu máy user):
- Fixture 3.500 file trong `Windows/WinSxS/` sâu + `Users/Asus/AppData/`, cap visited64. `Users/Asus` được admit, summary Limited do visit cap, policy_skipped=0 vì temp scope không phải drive root. Chứng minh shallow result tồn tại dưới cap trên fixture này, không benchmark tốc độ và không khẳng định DFS sẽ fail mọi thứ tự enumerate. Test riêng kiểm discovery depth **không giảm** qua các sibling, thực sự BFS.
- Queue cap1 vẫn emit mọi matching shallow entries (3 dir + root file), chỉ 1 subtree queued, flag queue/partial. Exact root policy helper test case-insens/relative vs explicit non-root/nested user name; không quét ổ C thật. `Users` promotion test exact drive root + depth0.
- Streaming gate đồng bộ: thư mục tiếp theo bị validator block, poll lấy được `shallow-needle.txt` khi worker còn chưa xong, không nhận terminal report trước release; release mới có deep hit/final. Kiểm causal streaming, không dựa vào benchmark wall-clock.
- Metadata tests 64-bit size, pre/post Unix epoch 100ns/zero/sentinel, UTF16 bounded/dot names, blocked attributes và fallback error codes. Native pure Win lexical tests cross-link. Symlink/cycle/outside-root/blocked ancestor trước callback, path budgets, query blank/cancel, generation Busy/release, mailbox/drop không join regression PASS. Native OS enumeration APIs và Windows-specific behavior không được execute ở cloud.

## 4. Binaries và static audit

| File | Bytes file (không phải RAM) | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 819200 | 9fe09dfc6a13b1e79a5da6e11a518fac2abd88fdade49f5d48ec3b2ba996f897 |
| bin/lite-fm.exe | 673792 | 3479afdf9ca0f6eae1298954dae8ae537fed162dc782e73e50e910495618ea76 |

PE32+ x64 shell CUI/FM GUI, DllCharacteristics0x8160 ASLR/high-entropy/NX. Native FM imports FindFirstFileExW/FindNextFileW/FindClose. Source dependency graph shell-app không link FM scanner; Rust std có thể import directory APIs trong shell dù không có scanner. FM RT_MANIFEST type24 ID1 version0.8.1.0 CommonControls6 asInvoker/uiAccess=false, RT_GROUP_ICON101 đủ 7 frame byte-identical ICO. Checked native imports không match trực tiếp network/registry-write/force-kill/injection/AppBar/layered/global hook; feature-off absent 5 expected status/audio/BT APIs, shipped compile-on present (status/BT default config false). Kiểm static không phải sandbox hoặc chứng minh Windows runtime/an toàn tuyệt đối. Unsigned EXEs; không bật admin/tắt Defender. Không thay Winlogon/SYSTEM/Scheduled Task/PowerShell profile, không startup/persistent changes.

## 5. Review và test tiếp

Independent worker review nguồn trước freeze: FIFO cấp queue/cost, exact Users priority/policy directory itself matching, bounded Win32 wildcard, fallback/error/FindClose lifetime, reparse/offline/recall consistency in entries+ancestor before directory-only validator, persistent generation/permit/cancel, stream append stable và không final rebuild. Fix unused import, shared blocked-attrs helper và regression symlink ancestor trước callback; chạy lại full gate 0 warnings. Toàn bộ dock, guard, audio/BT không đổi source. Nếu v0.8.0 đang replacement/zero reserve, đóng và xác nhận restore trước khi thay EXE; journal cũ still same 0.8 semantics, không downgrade nếu chưa restore. Tệp đã được kiểm từ ZIP và SHA manifest, independent archive verification riêng.

Chạy `bin\lite-fm.exe --theme dark C:\` từ thư mục giải nén, gõ `Asus` Enter, xác nhận hit đúng `Users\Asus` nếu thư mục có thật, progress/thời điểm hit trước kết thúc và status Limited/policy count. Thu hẹp `C:\Users` khi cần. Test thêm Unicode/spaces, size/modified UTC, exact copy/open/reveal, sort sau khi finish, Esc/query/nav/close cancel, Busy chỉ khi I/O worker cũ chưa trả. Không khẳng định lỗi đã sửa trên Windows trước smoke test. Đo elapsed thực với cùng scope, query, caps/cache conditions; RAM PrivateWorkingSet/PrivateBytes, handles/thread và CPU trong idle/search/after-cancel, không dùng byte EXE hay logical path cap làm số RAM. User từng báo 0.7.2 FM 1.61 MB/151 handles; đó là quan sát phiên bản cũ, **0.8.1 chưa đo**. Chi tiết WINDOWS_QA.md. Không nộp benchmark tự tạo, không thay đổi repo từ xa.

SHA256SUMS phủ mọi file release trừ chính manifest; ZIP hash gửi ngoài. verification/ chứa các final logs thật, chỉ rút gọn prefix môi trường.
