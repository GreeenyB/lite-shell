# lite-shell 0.8.1 • Windows x64

Dock native Win32/DWM/GDI, trình quản lý file cục bộ bằng Rust. Dock nổi căn giữa phía dưới, icon cửa sổ và theme tối. v0.8 thêm animation ngắn theo sự kiện, accent, auto-hide opt-in, Quick Control/Quick Launch native; v0.8.1 cập nhật riêng Deep Search trong FM, giữ nguyên cơ chế phục hồi work area và dock. Không WebView, không engine giao diện nặng, không dịch vụ nền.

**Bản build thử nghiệm.** Đã build/cross-check trên Linux; chưa chạy giao diện v0.8.1 hoặc đo RAM của bản này trên Windows. Không cần quyền admin. Explorer vẫn chạy và luôn dùng chế độ --try trước khi thử thay thế thanh tác vụ tạm thời.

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

File UTF-8, tối đa 16 KiB, đường dẫn ổ cục bộ. --check-config chỉ đọc/kiểm tra schema, không mở GUI hoặc chạy pin. Khóa không hợp lệ trả lỗi với gợi ý; kiểm tra này không xác nhận feature có được build trong EXE hay không; `edge` và `clock_format` là tên khóa đúng.

| Khóa | Mặc định | Giá trị |
|---|---|---|
| theme | dark | dark, light, contrast |
| accent | blue | blue, purple, emerald, rose, amber, slate |
| animations | true | Animation hover/press/active 150 ms nếu Windows cho phép |
| auto_hide | false | Chỉ hiệu lực với --replace-bar; --try giữ dock nổi |
| bluetooth | false | Chi tiết pin Bluetooth on-demand (cần feature bluetooth) |
| edge | bottom | bottom, top |
| glass | true | true, false |
| layout | floating | floating (nổi, căn giữa), full (dải toàn cạnh) |
| window_style | icons | icons, compact (icon + tên ngắn), labels |
| density | normal | compact, normal, tall |
| clock_format | hm | hm, hms, ymd-hm, dmy-hm |
| quick_launch | false | Bật Launcher cho pin/Files/cửa sổ |
| status | false | Thông tin pin/nguồn/RAM hệ thống, cần feature status |
| hide_secondary | false | Giữ false: Chỉ thay taskbar chính; true được parse cho config cũ nhưng --replace-bar từ chối |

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

Dock dùng 150 ms easing theo thay đổi hover/press/active, animation timer 16 ms chỉ tồn tại trong burst; tắt khi kết thúc và tắt nếu Windows không cho phép Animation effects (hoặc `animations=false`). Nhấn/thả trên cùng target mới kích hoạt; các accent áp dụng marker/pill và flyout. Không đo hoặc bảo đảm CPU idle bằng 0 (vẫn có health/clock).

### Glass và khả năng tương thích

Dock dùng native DWM redirection bitmap có alpha premultiplied trên Windows 11 build 26100+, với tint và silhouette bo góc do ứng dụng vẽ. Dock đặt backdrop hệ thống NONE, không thêm lớp Acrylic rectangle độc lập; đây là tint trong suốt, **không phải cam kết blur Acrylic**. Nếu OS/API không hỗ trợ, composition không dùng được hoặc glass=false, dùng GDI opaque. Không trộn layered window với backdrop. FM ưu tiên Mica main-window với vùng điều khiển native có màu rõ ràng. Theme contrast ưu tiên opaque dù glass=true; Windows cũng có thể quyết định material đặc hoặc trong theo thiết lập hệ thống, không bảo đảm blur trong mọi chế độ. Hai DIB 32-bit chỉ cấp phát cho đường per-pixel, mỗi DIB giới hạn 1.048.576 pixel (tổng vùng bit tối đa 8 MiB); ví dụ dock 800×48 px cần khoảng 300 KiB chỉ cho vùng bit của hai DIB, không phải private working set. Dock opaque không cấp phát cặp DIB alpha. **Chưa thấy hình thực tế trên Windows**, cần smoke test.

Tài liệu API: [DWMWINDOWATTRIBUTE (Microsoft Learn)](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute), [DWM_SYSTEMBACKDROP_TYPE](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type). Mica cho FM cần build 22621+, redirection alpha cho dock cần build 26100+. Không dùng các hook dark/theme undocumented.

### Cửa sổ, pin, launcher

- Click trái chuyển/thu nhỏ, click giữa thu nhỏ. Click phải: Restore/Minimize/Close/Cancel, không force kill. Windows có thể từ chối đưa một cửa sổ lên trước. Glyph Quick/Files/Exit nhỏ gọn, tooltip tên đầy đủ khi rê chuột. Window icon lấy từ cửa sổ/class trước, rồi thử icon tài nguyên từ EXE cục bộ đã kiểm; fallback glyph cửa sổ vector. Cache HICON hữu hạn, copy/destroy icon thuộc sở hữu đúng cách.
- Pin tối đa 8 EXE GUI tin cậy, chỉ khởi chạy khi click. Khi nhiều mục, dùng nút chuyển trang. Nút Files/Exit và thao tác cần thiết được ưu tiên khi kẹp trong chiều rộng. Quick Launch click mở danh sách modeless bounded pin, Files nếu bật và cửa sổ đang chạy có đủ điều kiện. Filter chỉ tìm trong snapshot label này; Enter chọn hành động đã xác thực, Esc đóng. Không daemon/index, không shell string hoặc hotkey toàn cục.
- Pin không dùng shell string. EXE phải là đường dẫn tuyệt đối local đã xác minh, không UNC, reparse, device, script/shortcut hay các host lệnh thông thường. Args là danh sách đối số riêng. Chỉ cấu hình ứng dụng và đối số do bạn tin cậy.

~~~toml
[[pins]]
label = "Editor"
path = 'C:\Tools\Editor\editor.exe'
args = []
~~~

### Status tùy chọn

`status = true` khi muốn dùng. Bản giao build có feature status, config mặc định false; bản build không bật feature sẽ từ chối chạy bar với status=true. Khi off không tạo sampler/call API status định kỳ; người dùng mở Quick Control chủ động có thể dùng đọc on-demand nếu status feature được build. Khi on, lấy mẫu ban đầu và khoảng 15 giây qua health timer sẵn có; `RAM n%` là tỷ lệ RAM vật lý đang dùng của toàn hệ thống (total − available); tooltip nói rõ system RAM used, không phải private working set của dock. Tile có thể ẩn khi bar hẹp.

### Quick Control / Quick Launch

Click đồng hồ hoặc status để mở Quick Control native trên dock: tháng hiện tại, trạng thái nguồn/pin/system RAM (nếu feature status), audio endpoint mặc định và pin Bluetooth tùy chọn. Mở panel là đọc dữ liệu, không thay đổi âm lượng; chỉ click +/- (5 điểm phần trăm) hoặc mute mới yêu cầu Core Audio thay đổi mức scalar hữu hạn, đọc–chỉnh–đọc lại trên cùng endpoint mỗi thao tác. Trạng thái hiển thị là snapshot, mở lại để cập nhật nếu default endpoint thay đổi. Audio/BT không sẵn sàng thì UI báo unavailable. Nếu `bluetooth=false`, không query Bluetooth; khi bật, chỉ query các property OS cache địa phương trên lần mở panel theo thao tác click, không quét radio, pair hay kết nối. Chỉ thiết bị xác nhận Bluetooth và connected mới có thể hiện; battery không có hợp lệ hiển thị unknown. Các API đồng bộ Windows có thể mất thời gian; chỉ tối đa 64 candidate/8 kết quả, giới hạn thời gian mềm giữa các lần gọi; không phải timeout cứng cho driver. Windows có thể không đưa các property AEP về PnP cache, nên không thấy dòng nào nghĩa là dữ liệu không sẵn sàng, không phải xác nhận không có thiết bị.

`quick_launch=true` bật panel tìm nhanh trong pin tin cậy và live window snapshot; không phải search ứng dụng cài đặt. Click/Enter là thao tác người dùng, target HWND/PID và path pin kiểm lại trước hành động. Panel dùng màu tối/sáng/accent native opaque để control, chữ và vùng chọn rõ; không dùng backdrop trong suốt cho child controls của panel. Escape/outside đóng panel; không giữ worker/timer/COM/bitmap flyout khi không cần. Không có hotkey toàn cục trong bản này.

## 3. FM

~~~powershell
.\bin\lite-shell.exe --fm "$env:USERPROFILE\Documents"
.\bin\lite-fm.exe --theme dark
.\bin\lite-fm.exe --theme light --no-glass "$env:USERPROFILE\Documents"
~~~

Mặc định theme dark, glass yêu cầu bật; nếu FM khác đang chạy, lần mở mới trả exit 3 với thông báo rõ (không tự focus HWND bất kỳ); đường dẫn CLI được giữ Unicode và kiểm local/reparse. Đường dẫn hiển thị phải khớp nơi đã load; lỗi đọc hoặc đặt địa chỉ báo rõ. Khi mở qua bar hoặc CLI shell, nhận theme (contrast ánh xạ dark/opaque) và glass của shell. Native Win32 report ListView với hàng/cột rõ ràng, chọn toàn hàng, yêu cầu double-buffer và manifest Common Controls v6 nhúng trong EXE; toolbar/address/filter/status theo palette sáng/tối. ListView dùng nền trung tính cho hàng thường và highlight riêng hàng chọn, header vẽ màu tối/sáng tại parent trực tiếp, glyph folder/file nhỏ, 2 toolbar gọn và status 1 dòng. Một số phần native (ví dụ scrollbar, combo popup/dialog hệ thống) có thể vẫn lấy theme của OS; không gọi ordinal uxtheme undocumented. Không cam kết mọi widget Windows có dark chrome. Mica không được xác nhận trực tiếp trên Windows.

- Chọn ổ local, Back/Forward/Parent, address, lọc Ctrl+F hoặc Ctrl+L, Esc xóa lọc (giữ hành vi dropdown), sort, Copy name/path, status file bytes/modified UTC/attributes R/H. F5 cập nhật. Lọc thường chỉ trong thư mục đang mở, không tính size thư mục. Deep Search chỉ chạy khi người dùng chủ động yêu cầu trên truy vấn không rỗng.
- Chỉ mở định dạng văn bản/hình/media/PDF đã cho phép qua ứng dụng mặc định; không sửa/xóa/di chuyển file, không chạy EXE/shortcut/script. File association do hệ điều hành và người dùng quản lý.
- Show in Explorer chỉ gửi yêu cầu **chọn** mục trong system explorer.exe, grammar cố định `/select,"PATH"` từ đường dẫn đã kiểm. Không fallback mở mục, dù EXE/ZIP; tên chứa comma, percent, quote/control hay path UNC/device/reparse bị từ chối. Kiểm thực tế Explorer highlight trên Windows trước khi tin chức năng đã chạy đúng.
- FM chạy process riêng; không khởi chạy nền khi không dùng, đóng FM để giải phóng process. Mở FM lần hai có thông báo. Một số thư mục/ổ quá chậm có thể block FM trong lúc người dùng yêu cầu đọc, không block dock riêng.

### Deep Search (tìm tên đệ quy)

Gõ trong ô Filter vẫn lọc tức thời các mục ở thư mục hiện tại. Nhấn **Enter khi ô Filter có focus**, có từ khóa không rỗng, để tìm theo tên tệp/thư mục đệ quy bên dưới folder/ổ local hợp lệ. Không đọc nội dung file, không tạo index, không tự quét ổ khi gõ. Ví dụ mở `C:\`, gõ `Asus`, Enter. V0.8.1 duyệt **BFS (breadth-first), theo từng tầng từ nông đến sâu**, thay vì đi sâu một nhánh trước. Nếu tìm từ đúng drive root, thư mục Users được ưu tiên trong cùng tầng, không vượt tầng. Điều này tăng cơ hội tìm `C:\Users\Asus` trước các nhánh sâu như Windows, nhưng không bảo đảm mọi lượt tìm trên cả ổ đều tìm thấy. Thu hẹp scope về `C:\Users` nếu chạm giới hạn.

Windows dùng `FindFirstFileExW(FindExInfoBasic, FindExSearchNameMatch, FIND_FIRST_EX_LARGE_FETCH)` / `FindNextFileW` và `FindClose` RAII; nếu OS/filesystem từ chối LARGE_FETCH vì không hỗ trợ, thử flags=0. Đọc size/modified/attributes/tên UTF-16 từ bản ghi directory, không gọi metadata từng file trong traversal. Vẫn xác minh root/ancestor trước mở từng thư mục và path thực trước thao tác Open/Copy/Reveal. Linux tests dùng `std::fs` cho logic; native Win32 enumeration chỉ cross-compile/link trong cloud, không có benchmark thực.

Chỉ khi bắt đầu từ **đúng drive root**, không đi xuống các directory hệ thống có relative path chính xác (không phân biệt hoa thường): `$Recycle.Bin`, `System Volume Information`, `Windows\WinSxS`, `Windows\Installer`, `Windows\SoftwareDistribution`. Tên directory vẫn có thể xuất hiện khi khớp query. Khởi đầu chủ động bên trong chúng hoặc folder người dùng trùng tên không bị chính sách root-only này loại; kiểm tra local/reparse/quyền vẫn áp dụng. AppData không bị loại chỉ vì hidden. Có số skips/partial rõ ràng.

Kết quả relative path stream theo thứ tự khám phá BFS, từng batch nhỏ vào UI khi worker còn chạy, không chờ hết traversal hoặc sắp xếp toàn bộ lúc kết thúc. Sau khi tìm xong vẫn có thể Sort theo cột. Chọn rồi dùng Open / Copy name / Copy path / Show in Explorer. Điều hướng, sửa filter, Esc hoặc đóng FM hủy lượt hiện tại; stale result generation không quay lại. Nếu I/O local trước đó còn block, chờ trả về mới bắt đầu lượt khác; UI không join hay tích tụ worker, không daemon/index/background search idle.

Giữ giới hạn mặc định 16 cấp / 50.000 mục / 500 kết quả, 4096 logical bytes mỗi path, tổng logical path budget 2 MiB, queue tối đa 512 thư mục chờ (không phải RAM tổng). Chỉ một iterator directory mở; khi queue/path cap không thể thêm subtree thì đánh dấu Limited/partial và vẫn xử lý phần đã nhận/các hit còn trong giới hạn. Không đi theo symlink/junction/reparse/UNC/device; Windows bỏ qua các entry hoặc ancestor có thuộc tính offline/recall/device đã biết. Action revalidate; metadata/driver I/O không bảo đảm không hydrate nếu có race. Không phải sandbox chống same-user path races; synchronous local I/O và path dài phụ thuộc OS/filesystem. Chi tiết và test trong [crates/shell-fm/README.md](crates/shell-fm/README.md) và [WINDOWS_QA.md](WINDOWS_QA.md). Runtime Windows/RAM cần đo thật.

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

Chỉ một mode. v0.8 chỉ thay taskbar của **màn chính**; `hide_secondary=true` bị từ chối trước khi thay đổi. Không thêm AppBar reservation vào vùng đã được Windows giảm. Parent và helper độc lập xác thực session/Explorer và snapshot chính xác physical work-area RECT + monitor/tray. Chỉ khi handshake, snapshot và recovery record hợp lệ, helper mới tạm ẩn native tray và dùng `SPI_SETWORKAREA` (không lưu user profile). Vùng mới lấy từ monitor và chỉ gỡ phần reservation cũ khớp chính xác về hình học với native tray cũ; giữ cạnh khác. Đối chiếu readback; geometry mơ hồ, thay đổi ngoài ownership hoặc topology/DPI/scale khác thì fail closed. Nếu appbar khác tạo vùng hoàn toàn trùng hình học, không thể luôn phân biệt được chỉ từ RECT. `--try` không ghi work area. Không thay Winlogon hoặc kết thúc Explorer.

Exit hoặc Ctrl+C. Nếu treo, --restore ở terminal khác, giữ helper còn sống khi kết thúc riêng UI. Journal local recovery nhỏ chỉ dùng khi cần phục hồi; chỉ áp lại snapshot khi đồng nhất session/desktop/monitor/DPI/scale/Explorer và vùng hiện tại phù hợp ownership, không áp RECT cũ lên màn khác. Journal không startup, không registry, không daemon. Nếu cả hai tiến trình mất và không còn xác nhận đúng record/ownership, --restore không đoán RECT; dùng Task Manager → Restart Windows Explorer, nếu cần sign out/in. File recovery (tối đa 4 KiB, ACL bảo vệ tài khoản hiện tại + SYSTEM) nằm trong LocalAppData với tên LiteShell-workarea-v07-<session>-<logon>.journal; sau khôi phục xác nhận, file được xóa. Nếu snapshot cũ bị từ chối, đừng chỉnh tọa độ trong đó. Chỉ xóa đúng file recovery cũ sau khi đã xác nhận Explorer và work area trở lại bình thường, không còn tiến trình lite-shell/guard đang chạy. Không bảo đảm mọi crash/hung/OS failure hay race với ứng dụng khác đều được khôi phục tự động. Không cài Startup hoặc làm shell mặc định.

Normal replacement density normal: 48 DIP hàng dock, floating thêm 2 DIP mỗi phía theo chiều đứng = 52 DIP; full dành 48 DIP và phủ bề ngang work area hợp lệ (không làm mất margin bên cạnh). Geometry thực có làm tròn DPI; cửa sổ maximize cũ có thể phải maximize lại.

Với `auto_hide=true`, chỉ replacement mới dành thêm **0 px** cho dock: helper giữ snapshot và áp exact base work area đã gỡ margin native tray khớp hình học. Dock hiện/ẩn không gọi thêm SPI hoặc đổi work area. Cảm biến cạnh là HWND cục bộ độc lập và mỏng 1–4 px; kiểm tra hiện đúng trước khi ẩn dock, kiểm tra dock hiện trước khi ẩn sensor. Ẩn sau rời dock một khoảng ngắn (220 ms, 850 ms grace sau reveal); flyout đang mở giữ dock hiện. Auto-hide có chuyển động dọc 150 ms, tối đa 8 DIP bên trong base work area (16 px ở scale 200%), không đưa HWND ra ngoài màn/đè margin khác; sensor hiện suốt hai phase và chỉ ẩn khi dock đã về vị trí nghỉ. Đây là chuyển động tuck/reveal ngắn, không phải trượt toàn bộ dock ra ngoài cạnh. Khi Windows tắt animation/config off hoặc timer lỗi thì hiện/ẩn trực tiếp, rê chuột trở lại khi dock đang ẩn sẽ hủy chuyển động ẩn. Không giữ timer chuyển động khi idle. Nếu không thể tạo/duy trì đường reveal an toàn, replacement phải đóng và khôi phục. --try với config auto_hide vẫn là overlay luôn thấy, không ẩn native tray. Đổi monitor/DPI/identity hoặc work area ngoài ownership làm dừng replacement, không tự ghi lại nhiều lần.

Nếu recovery zero-reservation 0.8 bị gián đoạn, dùng **lite-shell 0.8.1 --restore** trước khi thay EXE/downgrade (bản 0.7.x không đọc được record height 0). Chỉ thử auto-hide trong môi trường có đường phục hồi; không bảo đảm mọi OS failure.

Bản sửa 0.7.1 bỏ việc trộn peek byte trong pipe kernel với Rust Stdin buffered ở watchdog. Hai giao dịch greeting/request có thể đến trong cùng một burst; phần request bị đọc trước vào bộ đệm user-space rồi lần peek tiếp theo chờ mãi, chưa tới READY/GO hoặc tạo journal. Đây là lỗi thiết kế xác định trong source 0.7.0, phù hợp timeout được báo, nhưng chưa xác nhận bằng trace Windows. Pipe native mới đọc unbuffered đúng số byte, có phase/deadline và thông tin lỗi. Nếu thay thế bị từ chối, sao chép lỗi console đầy đủ (giai đoạn và exit) để chẩn đoán; đừng tăng timeout, ép journal hoặc tự chỉnh work area.

Do dùng SPI không lưu profile, app đang maximized có thể cần restore/remaximize để nhận vùng mới; `tools\check-workarea.ps1` là kiểm tra read-only so work-area thực trước/sau với monitor. Xem [WINDOWS_QA.md](WINDOWS_QA.md) để chạy kiểm tra an toàn. Không kết luận gap hết trên Windows chỉ từ kiểm tra build/logic.

## 5. Build và kiểm tra

Rust 1.101.0 và linker phù hợp x64. Từ PowerShell ở thư mục Cargo.toml:

~~~powershell
cargo fmt --all --check
cargo test --workspace --locked --all-features
cargo build --release --locked -p shell-app -p shell-fm --features shell-app/status,shell-app/audio,shell-app/bluetooth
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

Chạy mỗi lệnh ở pha thực tế tương ứng. Script ghi local CSV; PrivateWorkingSetB khác PrivateBytesB (commit), SystemAvailableB có page cache/ứng dụng khác tác động. Kể cả guard trong số đo replacement. Không có số RAM v0.8.1 đo thật trong bản bàn giao, mức mục tiêu nhỏ chỉ là mục tiêu. Checklist chi tiết: [WINDOWS_QA.md](WINDOWS_QA.md).

**Giới hạn an toàn:** không Winlogon`Shell`, SYSTEM, Scheduled Task, registry persistence, PowerShell profile, Defender exclusion, updater, telemetry/network riêng hoặc injection. Không phải sandbox; file association, chương trình được ghim, tiến trình cùng user/OS ngoài trust boundary. Xem ARCHITECTURE.md và BUILD_REPORT.md.
