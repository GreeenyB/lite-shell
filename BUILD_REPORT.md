# Báo cáo build và kiểm tra • lite-shell 0.7.0

**Trạng thái:** source, hai EXE Windows x64, cấu hình và workflow CI đã build/test/lint trên Dot cloud; sẵn sàng thử bằng `--try`. Chưa chạy GUI, đo RAM, xác nhận work-area recovery hoặc hiệu ứng DWM của v0.7.0 trên Windows thật. Hosted CI chưa chạy.

## Toolchain và bản release

- Debian 13 x86-64; Rust/Cargo 1.101.0, rustfmt 1.12.0, Clippy 0.1.101; LLVM-MinGW 20261215 MSVCRT LLVM 23.1.8 và GCC GNU cross-runtime 14.2.0. Cài user-space, đối chiếu checksum installer/linker chính thức và metadata/chữ ký/hash runtime Debian.
- Hello Linux biên dịch và chạy PASS trước project. Hello Windows GNU link PE32+ x64 PASS, SHA-256 `de7796505f78df541a2f2a688f0bfe6797dcc52202c3d0cf82044b70a12e590e`; không chạy EXE Windows trong cloud.
- Release giữ `opt-level="s"`, LTO, codegen-units=1, strip=true, **panic="unwind"**. Cargo.lock ghim dependency, không thêm crate bên thứ ba. Bản giao build với `--features shell-app/status`, config mặc định status=false. FM favorites-config là feature tách; không tự đọc TOML nếu thiếu flag.
- GNU cross-link: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<prefix>/bin/x86_64-w64-mingw32-gcc` và `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=<GCC14-lib-dir> --remap-path-prefix=<workspace>=/build"`. Windows GNU cần windres (target-prefixed hoặc WINDRES) để nhúng manifest. MSVC dùng /MANIFEST:EMBED với /MANIFESTINPUT; chưa link MSVC tại cloud. Không gói toolchain.

## Kết quả kiểm chứng trên source cuối

| Kiểm tra | Kết quả |
|---|---|
| cargo fmt --all --check | PASS |
| cargo test --locked --offline --workspace --all-features (Linux) | **110/110 PASS**; core 37, bar 23, platform 19, FM 24, app 1 + CLI integration 6 |
| cargo test --locked --offline --workspace (Linux, status compile-off) | **106/106 PASS**, bar 19; các nhóm còn lại như trên |
| cargo test --locked --offline -p shell-fm --no-default-features --features fm | **22/22 PASS**, không parser favorites |
| cargo clippy --locked --offline --workspace --all-targets [--all-features] -- -D warnings (Linux, default và all-features) | PASS, 0 warnings |
| Cùng Clippy với --target x86_64-pc-windows-gnu (default và all-features) | PASS, 0 warnings |
| Clippy FM feature-off Linux & Windows --all-targets -D warnings | PASS |
| cargo check --locked --offline -p shell-app --no-default-features (none / bar / fm / status riêng, Linux + Windows GNU) | **8/8 PASS** |
| cargo test --locked --offline --workspace --all-features --target x86_64-pc-windows-gnu --no-run | PASS, link 7 test executable, không chạy Win32 |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app | PASS bản ordinary status compile-off |
| cargo build --locked --offline --release --target x86_64-pc-windows-gnu -p shell-app -p shell-fm --features shell-app/status | PASS, hai EXE bản giao |
| PE audit status | ordinary shell không import GetSystemPowerStatus/GlobalMemoryStatusEx; bản giao import cả hai, runtime mặc định off |
| PE audit work area/visual | Có SystemParametersInfoW, GetScaleFactorForMonitor, DWM/DIB, ExtractIconExW, ImageList_Add, SetWindowSubclass. Không SHAppBarMessage/UpdateLayeredWindow; FM RT_MANIFEST type 24 ID1, Common Controls v6.0.0.0, LiteFiles0.7.0.0, asInvoker/uiAccess=false |
| CLI Linux thật | --version 0.7.0, --help, print/check mặc định/ví dụ/variant, parse config cũ; sai position/clock/unknown/layout/window_style/glass, xung đột mode và bogus trả lỗi |
| Windows GUI, snapshot/restore sau kill, DPI/display change thực tế, RAM/handles, hosted CI | **Chờ Windows thật / GitHub CI** |

Portable tests mới: work-area từ monitor và phần reservation khớp hình học native tray, không chồng hai vùng ở 100/125/150/200% DPI; giữ các cạnh khác; từ chối margin mơ hồ, quyết định restore chỉ khi identity và vùng sở hữu còn khớp; CPU compositor thực tế kiểm alpha 0 ngoài góc, RGB ≤ A, premultiplied panel/tint/rim, active/hover và coverage. Hộp hit dock không chồng khi hẹp; clock không bị bỏ chỉ do một cửa sổ; bar kiểm số RAM used và unknown/battery. FM test hai toolbar mốc 900/1024/1280/1920, DPI 100/125/150/200, palette trung tính/selected, COLORREF, glyph và tên không prefix. Đây là kiểm tra dữ liệu/logic xác định, **không thực thi API Win32 hay đo ảnh Windows**. Journal ACL/record native được review và cross-link, không có tuyên bố đã kill/restore thành công trên Windows. Log thực trong verification/.

## Bản nhị phân đã build (dung lượng file, không phải RAM)

| File | Bytes | SHA-256 |
|---|---:|---|
| bin/lite-shell.exe | 734208 | b2d6d31194a3832354202d9b77287a92b5ae48d90cac7cbba141c22105f7528b |
| bin/lite-fm.exe | 603136 | a962b5e66c23e7de76e716c2393037aa3ae4b5a9c5bf299bb0c5f911ce56fece |

PE32+ x64, DllCharacteristics 0x8160 (ASLR/high-entropy/NX), shell CUI, FM GUI. Import trực tiếp DLL hệ thống Windows. Security/ACL APIs phục vụ journal, không ghi Registry. Kiểm import độc lập không thấy API trực tiếp khai thác injection/force-kill, network hoặc registry-write đã rà; đây không phải chứng minh mọi hành vi OS/handler. Không gói DLL ngoài, EXE chưa ký Authenticode.

## Work-area và recovery

- Báo lỗi khoảng trống dưới cửa sổ maximized là đầu vào thực tế. Đường đặt AppBar sau hide có khả năng cộng dồn vùng Windows đã giữ; ảnh riêng lẻ không đo được RECT nên chưa xác nhận chính xác nguyên nhân. V0.7 bỏ native AppBar khỏi source và PE. Dùng PMv2 thực tế (kiểm effective context), SPI_GETWORKAREA physical primary và GetMonitorInfoW rcWork độc lập phải đồng ý. Snapshot monitor/tray trước hide ở parent + guard, cùng DPI và scale. Phần base chỉ thu hồi margin khớp đúng tray rectangle, giữ unrelated margins và từ chối geometry mơ hồ. Các appbar bên ngoài trùng hoàn toàn cùng rectangle có thể không phân biệt được; đây là kiểm ownership bảo thủ chứ không bảo đảm toàn OS.
- Replacement primary-only, hide_secondary=true từ chối trước mutation; --try đọc-only, không SET/hide. Guard xác thực parent process/HANDLE và private-pipe handshake. Journal durable create-new, local fixed drive không reparse, protected ACL chủ tài khoản hiện tại + SYSTEM, file link kiểm, cap 4 KiB, record strict scope (WinSta0 Default, SID/authentication ID/session), topology/primary RECT/DPI/scale và Explorer tray HWND/PID/creation time. Parent tự đọc snapshot trước GO, lưu bản memory. Chỉ guard bình thường được SET transient (flags 0, không SPIF_UPDATEINIFILE), kiểm live tray/ownership ngay trước khi hide/SET và đọc lại exact. Không có AppBar thứ hai hoặc tọa độ arbitrary từ CLI.
- Normal exit/Ctrl+C/panic unwind hoặc parent chết, guard re-show tray ban đầu và restore exact original khi current == owned, cùng identity/topology/DPI. Nếu chỉ hide trước SET, cho tray tự khôi phục margin; không ghi đè region chưa sở hữu. Guard chết trước thì parent chỉ recovery sau khi child thực sự thoát; record memory/disk phải khớp. --restore active signal STOP, đợi lease release và ACK; ACK thiếu/sai thì fresh repair lease + kiểm journal, không trả lời khẳng định exact nếu không có bằng chứng. Journal hỗ trợ trường hợp cả hai mất nhưng chỉ khi scope/monitor/Explorer/expected rect hợp lệ; stale/ngoài ownership không SET. Có thể re-show genuine primary khi người dùng yêu cầu; trường hợp visibility-only thông báo rõ. Xóa record sau restore xác nhận; file stale có thể cần xử lý sau khi Explorer được phục hồi. Không startup/daemon, không sửa persistent setting. Races với app cùng quyền, thay đổi ngoài kiểm soát, Explorer/OS treo hoặc journal bị mất vẫn không thể bảo đảm recovery.
- SPI flags 0 tránh broadcast đồng bộ tới app có thể treo (đặc biệt parent đang đợi guard). App đã maximized trước có thể cần restore/remaximize; kiểm actual work-area bằng tools/check-workarea.ps1, không suy ra qua wallpaper. Script chỉ GET + GetMonitorInfoW, PMv2 tạm thời và khôi phục context; chưa chạy Windows.
- Tài liệu API: [SystemParametersInfoW](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-systemparametersinfow), [Multiple monitor metrics](https://learn.microsoft.com/windows/win32/gdi/multiple-monitor-system-metrics), [WM_SETTINGCHANGE](https://learn.microsoft.com/windows/win32/winmsg/wm-settingchange). Không có cập nhật profile.

## Dock glyph, alpha và FM

- Dock bottom/floating/icons mặc định, top/full/labels vẫn được. Margin 7 DIP, control glyph grid/folder/exit, tooltip label đầy đủ, active cyan #60CDFF và indicator mảnh, nền active/hover alpha 31/20. Date dùng hai dòng với slot cố định; status nhỏ gọn battery actual/no-battery/unknown và RAM physical used% (not process RAM), tooltip nêu rõ. Status compile/runtime opt-in, default off. Khi off không query API status. HICON từ 2 WM_GETICON timeout 8ms mỗi lần, class small/large, rồi extract icon resource từ EXE trong local fixed drive đã xác minh ordinary path/reparse/identity; một extraction/frame, cache hữu hạn, DestroyIcon cho owned và trả icon không dùng. Local disk chậm có thể gây trễ; không dùng shell extension. Generic outlined window glyph nếu thiếu icon.
- DWM documented backdrop build >=22621, redirection alpha build >=26100, system policy quyết định blur. Native region hữu hạn đúng kích thước w/h, SetWindowRgn thành công chuyển ownership, thất bại delete và fail closed. DWM dock border NONE/corner preference DO_NOT_ROUND để tự clip góc; FM vẫn material/fallback theo OS. Glass=false/contrast/unsupported opaque, reset alpha và margin an toàn trước GDI trực tiếp. DWM HRGN có thể ảnh hưởng eligibility của backdrop trên Windows; ảnh thực mới xác nhận hiệu ứng và tai góc. Không UpdateLayeredWindow.
- Dock alpha dark 0xA5/light 0xB8, rim 41/255, active/hover lớp mờ; GDI nội dung black/white gray antialias tái tạo coverage, premultiply BGRA rồi source-over. Ngoài round silhouette đảm bảo alpha/RGB = 0 trong CPU pixel path, không xác nhận composited DWM pixels sau xuất. Hai DIB top-down lazy, mỗi DIB ≤1,048,576 pixel; tổng vùng bit ≤8 MiB (800×48 khoảng 300 KiB, không phải RAM process). No desktop framebuffer. Deselect/delete bitmap/DC, brush/font, region và icon ownership được review.
- FM native Light/Dark: neutral #1E2025 background/list, selection riêng theo LVM_GETITEMSTATE và exact current selected row, không dùng CDIS focus để quyết định toàn hàng. Header của native ListView nhận trực tiếp WM_NOTIFY qua subclass, dark/light customdraw, divider và trailing band, hover/pressed riêng header; removal vào WM_NCDESTROY. Owned ILC_COLOR32 image list + ImageList_Add bitmap BGRA corners=0, LVS_SHAREIMAGELISTS quản lý sở hữu và tháo trước drop; không dùng ImageList_AddMasked với 32bpp. Folder có glyph và luôn có text Folder ở Size (vẫn rõ nếu icon không cấp phát), không prefix vào tên thật. Hai toolbar, menu nhỏ duy trì Copy/Sort/Favorites, 24 DIP status một dòng. Không undocumented ordinal dark hook: native scrollbar/combo/dialog có thể dùng theme OS. DWM Mica yêu cầu hợp lệ chứ không hứa toàn client trong suốt. Giữ focus/keyboard, epoch/revalidate, local paths, readonly favorites và explicit select-in-Explorer. No file modification/delete/move, không chạy EXE/script được chọn trong FM.
- Nguồn kiểm tra độc lập trước release đã soi residual AppBar, premultiplied renderer, GDI/USER/HICON/HIMAGELIST ownership, reentrant notifications, bounded paths/metadata, scope/journal and recovery races. Sửa bổ sung thật: missing ACK không giả success, DPI+scale snapshot, 32bpp image-list alpha thay mask không hỗ trợ, neutral row state và header direct-parent drawing, hitbox/region failure, lint/target feature APIs. Full test/lint/link chạy lại source cuối. Không kết luận GUI hoặc không-leak trước Windows runtime.
- API chính thức: [DWM attributes](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute), [rounded corners](https://learn.microsoft.com/windows/apps/desktop/modernize/ui/apply-rounded-corners), [WM_NOTIFY](https://learn.microsoft.com/windows/win32/controls/wm-notify), [ExtractIconExW](https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-extracticonexw).
- Giữ giới hạn: không admin, không Winlogon/registry persistence/Scheduled Tasks/SYSTEM/Defender/PowerShell profile, không background index/telemetry/updater/network riêng. CI source contents:read, checkout pinned, persist-credentials=false, pinned Rust, locked tests, không secret/publish/upload; hosted CI chưa thực thi. Không thay repo từ xa.

## Việc còn chờ đo

V0.7 không có số RAM đo thật; không hứa 1–2 MB, độ trong, không leak, hay gap đã biến mất. Xem WINDOWS_QA.md cho 100/125/150/200% DPI, 900/1024/1280/1920, glyph/header/scrollbar và kiểm canary work-area native/try/replace/exit/kill/restore. Luôn thử --try trước; chỉ test replacement trong môi trường có đường recovery. Đo private working set, private bytes, USER/GDI objects, handles cả shell và helper; FM đóng riêng. 

SHA256SUMS bao phủ mọi file phát hành trừ chính manifest; hash ZIP ngoài gửi riêng. verification/ là log thực tế của lượt này, prefix đường dẫn môi trường đã rút gọn.
