# lite-shell 0.6.0 • Windows x64

Dock native Win32/DWM/GDI, trình quản lý file cục bộ bằng Rust. Mặc định chuyển sang dock nổi, căn giữa phía dưới, icon cửa sổ và theme tối. Không WebView, không engine giao diện nặng, không dịch vụ nền.

**Bản build thử nghiệm.** Đã build/cross-check trên Linux; chưa chạy giao diện v0.6.0 hoặc đo RAM của bản này trên Windows. Không cần quyền admin. Explorer vẫn chạy và luôn dùng chế độ --try trước khi thử thay thế thanh tác vụ tạm thời.

## 1. Chạy từ ZIP

Giải nén cả thư mục vào ổ cục bộ đáng tin cậy, giữ hai EXE cạnh nhau trong bin.

~~~powershell
Get-FileHash .\bin\lite-shell.exe -Algorithm SHA256
Get-FileHash .\bin\lite-fm.exe -Algorithm SHA256
.\bin\lite-shell.exe --version
.\bin\lite-shell.exe --try
~~~

Hash của từng file nằm trong SHA256SUMS. Hai EXE chưa ký Authenticode; không dùng hash như chữ ký nhà phát hành, không tắt Defender/SmartScreen, không cấp quyền admin. Có thể tự build từ source.

--try giữ nguyên thanh Windows, không thay vùng làm việc. Dock nổi nằm trong vùng làm việc của màn chính, nên nếu thanh Windows nằm dưới thì dock sẽ ở phía trên thanh đó. Exit hoặc Ctrl+C để thoát. Mở một bản thứ hai chỉ báo đã chạy, không ảnh hưởng trạng thái bản trước.

## 2. Cấu hình hình thức mới

~~~powershell
.\bin\lite-shell.exe --print-default-config
.\bin\lite-shell.exe --check-config .\lite-shell.example.toml
.\bin\lite-shell.exe --print-default-config | Set-Content -Encoding utf8 .\my-settings.toml
.\bin\lite-shell.exe --try --config .\my-settings.toml
~~~

File UTF-8, tối đa 16 KiB, đường dẫn ổ cục bộ. --check-config chỉ đọc/kiểm tra schema, không mở GUI hoặc chạy pin. Khóa không hợp lệ trả lỗi với gợi ý; `edge` và `clock_format` là tên khóa đúng.

| Khóa | Mặc định | Giá trị |
|---|---|---|
| theme | dark | dark, light, contrast |
| edge | bottom | bottom, top |
| glass | true | true, false |
| layout | floating | floating (nổi, căn giữa), full (dải toàn cạnh) |
| window_style | icons | icons, compact (icon + tên ngắn), labels |
| density | normal | compact, normal, tall |
| clock_format | hm | hm, hms, ymd-hm, dmy-hm |
| quick_launch | false | Bật nút Launch cho pin/Files |
| status | false | Thông tin pin/nguồn/RAM hệ thống, cần feature status |
| hide_secondary | false | Chỉ có tác dụng trong --replace-bar |

Muốn thử lại dải toàn cạnh và tên cửa sổ:

~~~toml
theme = "dark"
edge = "top"
glass = false
layout = "full"
window_style = "labels"
density = "compact"
quick_launch = false
status = false
hide_secondary = false

[modules]
bar = true
fm = true
~~~

### Glass và khả năng tương thích

Dock dùng các thuộc tính DWM documented (rounded corners, dark mode, transient Acrylic backdrop) ở Windows 11 hỗ trợ. Đường alpha của redirection bitmap yêu cầu build 26100+ và BGRA premultiplied; nếu OS/API không hỗ trợ, composition không dùng được hoặc glass=false, chương trình dùng fallback GDI opaque thay vì lạm dụng layered window và backdrop cùng lúc. FM ưu tiên Mica main-window với vùng điều khiển native có màu rõ ràng. Theme contrast ưu tiên opaque dù glass=true; Windows cũng có thể quyết định material đặc hoặc trong theo thiết lập hệ thống, không bảo đảm blur trong mọi chế độ. Hai DIB 32-bit chỉ cấp phát cho đường per-pixel, mỗi DIB giới hạn 1.048.576 pixel (tổng vùng bit tối đa 8 MiB); ví dụ dock 800×48 px cần khoảng 300 KiB chỉ cho vùng bit của hai DIB, không phải private working set. Dock opaque không cấp phát cặp DIB alpha. **Chưa thấy hình thực tế trên Windows**, cần smoke test.

Tài liệu API: [DWMWINDOWATTRIBUTE (Microsoft Learn)](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute), [DWM_SYSTEMBACKDROP_TYPE](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type). Backdrop yêu cầu build 22621+, redirection alpha build 26100+. Không dùng các hook dark/theme undocumented.

### Cửa sổ, pin, launcher

- Click trái chuyển/thu nhỏ, click giữa thu nhỏ. Click phải: Restore/Minimize/Close/Cancel, không force kill. Windows có thể từ chối đưa một cửa sổ lên trước. Tooltip tên cửa sổ khi rê chuột; icon thiếu dùng fallback. Cache HICON hữu hạn, copy/destroy icon thuộc sở hữu đúng cách.
- Pin tối đa 8 EXE GUI tin cậy, chỉ khởi chạy khi click. Khi nhiều mục, dùng nút chuyển trang. Nút Files/Exit và thao tác cần thiết được ưu tiên khi kẹp trong chiều rộng. Quick Launch là dải lựa chọn modeless chỉ gồm pin đã cấu hình và Files nếu bật, không quét app/index.
- Pin không dùng shell string. EXE phải là đường dẫn tuyệt đối local đã xác minh, không UNC, reparse, device, script/shortcut hay các host lệnh thông thường. Args là danh sách đối số riêng. Chỉ cấu hình ứng dụng và đối số do bạn tin cậy.

~~~toml
[[pins]]
label = "Editor"
path = 'C:\Tools\Editor\editor.exe'
args = []
~~~

### Status tùy chọn

`status = true` khi muốn dùng. Bản giao build có feature status, config mặc định false; bản build không bật feature sẽ từ chối chạy bar với status=true. Khi off không tạo sampler/call API status. Khi on, lấy mẫu ban đầu và khoảng 15 giây qua health timer sẵn có; `SYS RAM n% free` là RAM vật lý khả dụng của toàn hệ thống, không phải private working set của dock. Tile có thể ẩn khi bar hẹp hoặc launcher mở.

## 3. FM

~~~powershell
.\bin\lite-shell.exe --fm "$env:USERPROFILE\Documents"
.\bin\lite-fm.exe --theme dark
.\bin\lite-fm.exe --theme light --no-glass "$env:USERPROFILE\Documents"
~~~

Mặc định theme dark, glass yêu cầu bật; khi mở qua bar hoặc CLI shell, nhận theme (contrast ánh xạ dark/opaque) và glass của shell. Native Win32 report ListView với hàng/cột rõ ràng, chọn toàn hàng, yêu cầu double-buffer và manifest Common Controls v6 nhúng trong EXE; toolbar/address/filter/status theo palette sáng/tối. Một số phần native (ví dụ dialog hệ thống, combo/header theo Windows) có thể vẫn lấy theme của OS; không can thiệp undocumented dark hooks. Mica không được xác nhận trực tiếp trên Windows.

- Chọn ổ local, Back/Forward/Parent, address, lọc Ctrl+F hoặc Ctrl+L, Esc xóa lọc (giữ hành vi dropdown), sort, Copy name/path, status file bytes/modified UTC/attributes R/H. F5 cập nhật. Không quét đệ quy, không tính size thư mục.
- Chỉ mở định dạng văn bản/hình/media/PDF đã cho phép qua ứng dụng mặc định; không sửa/xóa/di chuyển file, không chạy EXE/shortcut/script. File association do hệ điều hành và người dùng quản lý.
- Show in Explorer chỉ gửi yêu cầu **chọn** mục trong system explorer.exe, grammar cố định `/select,"PATH"` từ đường dẫn đã kiểm. Không fallback mở mục, dù EXE/ZIP; tên chứa comma, percent, quote/control hay path UNC/device/reparse bị từ chối. Kiểm thực tế Explorer highlight trên Windows trước khi tin chức năng đã chạy đúng.
- FM chạy process riêng; không khởi chạy nền khi không dùng, đóng FM để giải phóng process. Mở FM lần hai có thông báo. Một số thư mục/ổ quá chậm có thể block FM trong lúc người dùng yêu cầu đọc, không block dock riêng.

### Favorites local tùy chọn

~~~toml
[[favorites]]
path = 'C:\Users\You\Documents'

[[favorites]]
path = 'D:\Work'
~~~

~~~powershell
.\bin\lite-fm.exe --theme dark --favorites .\my-folders.toml
~~~

Giới hạn 16 KiB/12 mục saved, 12 pin phiên; không tự đọc file nếu thiếu flag, không ghi/watch favorites. Dùng đường dẫn thật. Saved không chỉnh/xóa trong FM; sửa TOML rồi đóng/mở lại. Không truyền saved favorites tự động từ dock. Xem crates/shell-fm/README.md. Có thể build FM không parser Favorites bằng --no-default-features --features fm.

## 4. Thay thế thanh tạm thời (chỉ thử sau --try)

~~~powershell
.\bin\lite-shell.exe --replace-bar --config .\my-settings.toml
# Terminal thứ hai cùng session:
.\bin\lite-shell.exe --restore
~~~

Chỉ một mode. --replace-bar giữ một helper độc lập và chỉ ẩn các native tray được xác minh sau handshake. Mặc định primary-only. hide_secondary=true phải tự chọn; không có dock thay thế từng màn phụ. AppBar reservation của Windows tạm giữ dải cạnh; drawable dock/các ô nằm trong vùng đã thương lượng. Không sửa SPI work area vĩnh viễn, không thay Winlogon hoặc kết thúc Explorer. Thay đổi topology làm thoát replacement và phục hồi (không tự re-hide).

Exit hoặc Ctrl+C. Nếu treo, --restore ở terminal khác; nếu cần kết thúc riêng tiến trình UI, giữ helper còn sống. Nếu cả hai bị kill thì --restore force-show native Explorer tray sống còn không có snapshot hoàn toàn; nếu Explorer treo, Task Manager → Restart Windows Explorer. Không bảo đảm mọi crash/hung/OS failure được khôi phục tuyệt đối. Đừng cài Startup hoặc làm shell mặc định.

## 5. Build và kiểm tra

Rust 1.101.0 và linker phù hợp x64. Từ PowerShell ở thư mục Cargo.toml:

~~~powershell
cargo fmt --all --check
cargo test --workspace --locked --all-features
cargo build --release --locked -p shell-app -p shell-fm --features shell-app/status
.\target\release\lite-shell.exe --try
# Build dock không status và không mở FM từ shell:
cargo build --release --locked -p shell-app --no-default-features --features bar
# FM không parser favorites:
cargo build --release --locked -p shell-fm --no-default-features --features fm
~~~

Linux cross-build target x86_64-pc-windows-gnu dùng linker MinGW và windres tương thích (nhúng manifest FM) như BUILD_REPORT.md. CI workflow read-only Linux fmt/test/clippy và Windows check/test --no-run có trong ZIP, chưa chạy trên GitHub.

## 6. Smoke test Windows thật / RAM

1. --try trước: bottom/floating/icons và top/full/labels; dark/light/contrast; glass true/false, hệ thống Transparency Effects bật/tắt, high contrast, DPI 100/125/150/200%, một/hai màn, rất nhiều cửa sổ, hover/icon fallback, đọc/click Exit và Files. Dock không chiếm toàn màn, không che native tray, không xuất hiện ô đen/halo chữ/icon. So sánh actual visual với fallback.
2. FM dark/light: header/list/columns/edit/dropdown/buttons/status đủ tương phản, resize/DPI; sort, back/forward, filter Esc, metadata đúng byte/UTC, copy, Favorites và Show in Explorer trên file vô hại có spaces/Unicode; chọn EXE/ZIP nhưng không chạy và reject comma/%/reparse. Không dùng file lạ.
3. Chỉ trong VM/tài khoản thử, kiểm --replace-bar / Exit / Ctrl+C / --restore; giữ helper và kill riêng UI, đổi topology, Explorer restart, DPI. Taskbar và vùng làm việc phục hồi; dock không tự ẩn tray mới.
4. Khi không có cửa sổ tooltip/hover, khi nhiều icon, khi status off/on, khi FM đóng/mở và resize: theo dõi Private working set, Private bytes, USER/GDI objects, handles trong Task Manager. Chờ 60 giây mỗi pha, lặp lại nhiều lần. Không lấy dung lượng EXE thay số RAM.

~~~powershell
.\tools\measure-ram.ps1 -Phase native
.\tools\measure-ram.ps1 -Phase try
.\tools\measure-ram.ps1 -Phase replacement
.\tools\measure-ram.ps1 -Phase fm-open
.\tools\measure-ram.ps1 -Phase after-exit
~~~

Chạy mỗi lệnh ở pha thực tế tương ứng. Script ghi local CSV; PrivateWorkingSetB khác PrivateBytesB (commit), SystemAvailableB có page cache/ứng dụng khác tác động. Kể cả guard trong số đo replacement. Không có số RAM v0.6.0 đo thật trong bản bàn giao, mức mục tiêu nhỏ chỉ là mục tiêu.

**Giới hạn an toàn:** không Winlogon`Shell`, SYSTEM, Scheduled Task, registry persistence, PowerShell profile, Defender exclusion, updater, telemetry/network riêng hoặc injection. Không phải sandbox; file association, chương trình được ghim, tiến trình cùng user/OS ngoài trust boundary. Xem ARCHITECTURE.md và BUILD_REPORT.md.
