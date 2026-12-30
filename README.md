# lite-shell 0.5.0 • Windows x64

Thanh tác vụ Win32/GDI và trình duyệt tệp cục bộ bằng Rust, không cài dịch vụ hay đổi Windows shell. Mục tiêu là ít tài nguyên; đây **không phải** tuyên bố tiết kiệm RAM so với Explorer. Explorer vẫn chạy. Chỉ dùng bản thử trong tài khoản người dùng thông thường; không cần Run as Administrator.

## Chạy từ ZIP

Giải nén **cả thư mục** vào ổ cục bộ đáng tin cậy, giữ hai EXE cạnh nhau trong bin. Mở PowerShell ở thư mục đã giải nén:

~~~powershell
Get-FileHash .\bin\lite-shell.exe -Algorithm SHA256
Get-FileHash .\bin\lite-fm.exe -Algorithm SHA256
.\bin\lite-shell.exe --help
.\bin\lite-shell.exe --try
~~~

Đối chiếu hash với SHA256SUMS. Hai EXE là build của dự án, **không ký Authenticode**; hash không phải chữ ký nhà phát hành. Không tắt SmartScreen/Defender và không cấp quyền admin. Có thể tự build từ source bên dưới.

**Chạy --try trước:** thanh mặc định ở cạnh trên màn chính; `edge = "bottom"` để đặt phía dưới vùng work area, **không** giấu thanh Windows và không giữ chỗ làm việc. Nhấn tên cửa sổ để chuyển đến, nhấn cửa sổ đang active để thu nhỏ; nếu hết chỗ dùng nút chuyển trang. Windows có thể từ chối đưa cửa sổ lên trước. Nút Files mở trình duyệt tệp; Exit đóng thanh. Theme của thanh có light/dark; FM dùng điều khiển native theo Windows.

~~~powershell
.\bin\lite-shell.exe --try --config .\lite-shell.example.toml
.\bin\lite-shell.exe --fm "$env:USERPROFILE\Documents"
.\bin\lite-shell.exe --replace-bar
# Lệnh này chạy từ terminal thứ hai cùng phiên đăng nhập để khôi phục:
.\bin\lite-shell.exe --restore
~~~

Chỉ chọn **một** chế độ mỗi lần. Đóng --try trước khi dùng --replace-bar. Không có tùy chọn trong TOML tự động bật thay thế. Config mặc định không đọc thêm tệp nào. Với --config, dùng file UTF-8 trên ổ cục bộ (≤16 KiB); trường lạ gây lỗi. Ví dụ: `theme = "light"`, bên dưới mục `[modules]` đặt `fm = false` để bỏ nút Files và vô hiệu hóa lệnh --fm. Điều đó không ngăn người dùng trực tiếp chạy chương trình `lite-fm.exe` riêng đã cài. Đặt bar=false thì chế độ thanh từ chối chạy trước khi can thiệp Explorer.

**--replace-bar** chỉ là ẩn cửa sổ thanh Explorer tạm thời, không kết thúc Explorer, không thay Winlogon. Chế độ này dùng thêm một tiến trình lite-shell.exe để khôi phục nếu tiến trình giao diện bị đóng đột ngột. Mặc định chỉ ẩn thanh Explorer chính; thanh phụ vẫn dùng được. Nếu muốn ẩn cả các thanh phụ dù không có thanh thay thế trên các màn đó, đặt khóa cấp cao nhất `hide_secondary = true` trong TOML **trước** `[modules]`. Bộ giám sát ghi nhận những thanh đang hiển thị được chọn; tạo một AppBar ở cạnh `edge` đã chọn trên **màn chính** sau khi bộ giám sát đã sẵn sàng. Không ghi vĩnh viễn vùng làm việc; Windows/Explorer phân chia vùng này với các AppBar khác. Taskbar gốc có thể còn giữ mép dưới khi đang ẩn. Với bottom, Windows có quyền thương lượng lại vùng giữ chỗ; không ép bar đè lên vùng đó. Không có thanh thay thế riêng trên từng màn phụ. Ở --try không có tiến trình khôi phục.

**Khôi phục:** Exit hoặc Ctrl+C ở cửa sổ terminal của tiến trình. Nếu giao diện không phản hồi, chạy --restore trong terminal thứ hai; nếu cần, kết thúc riêng tiến trình giao diện trong Task Manager, **để helper còn chạy**. Trường hợp đã dừng cả hai, --restore là phương án cuối để yêu cầu các thanh Explorer hợp lệ hiện lại; không còn snapshot ban đầu nên có thể làm hiện cả thanh trước đó đã ẩn. Nếu Explorer treo thì dùng Ctrl+Shift+Esc → chọn Windows Explorer → Restart. Không kết thúc cả cây tiến trình trong thử nghiệm crash bình thường. Khi đăng xuất/khởi động lại, do không có thiết lập tự chạy, Windows tiếp tục dùng Explorer mặc định. Không hứa khôi phục tuyệt đối nếu Explorer lỗi, helper và app cùng bị kill hoặc phiên bị đóng bất thường.

## Cấu hình, đồng hồ và kiểm tra từ v0.3

- `--check-config <file>`: chỉ đọc và kiểm tra TOML, schema và giới hạn trường. Không mở GUI, không khởi chạy, không thay đổi Explorer. Exit code 0 khi hợp lệ, 1 khi lỗi. Không cần EXE ghim tồn tại trên máy kiểm tra; đường dẫn và file được kiểm tra lại khi người dùng click pin.
- `--print-default-config`: in TOML mặc định hợp lệ ra stdout, không tạo file hay GUI. Có thể chuyển vào file UTF-8 để chỉnh. Khóa vị trí đúng là `edge`, không phải `position`.
- Chọn đồng hồ qua `clock_format`: `hm` (ví dụ 08:45, mặc định), `hms` (08:45:32), `ymd-hm` (2026-12-31 08:45) hoặc `dmy-hm` (31/12/2026 08:45). Đây là bốn preset hữu hạn, không chạy ký hiệu tùy ý. Tooltip Unicode native cho tiêu đề cửa sổ bị cắt khi rê chuột.
- An toàn khi đổi cấu hình màn hình: chế độ --try cập nhật bố cục/DPI; ở --replace-bar, thay đổi topology màn hình làm ứng dụng thoát và thực hiện đường khôi phục trước khi người dùng chạy lại. Không re-hide taskbar mới do Explorer tạo.
- FM cải thiện điều hướng bằng phím tắt trong native controls, thêm Copy name, Open parent và tối đa 12 favorites thư mục cục bộ trong phiên (Pin here, Open pin, Remove; không lưu đĩa).

~~~powershell
.\bin\lite-shell.exe --print-default-config
.\bin\lite-shell.exe --check-config .\lite-shell.example.toml
# Tạo một file config mới UTF-8 cho riêng bạn:
.\bin\lite-shell.exe --print-default-config | Set-Content -Encoding utf8 .\my-settings.toml
.\bin\lite-shell.exe --check-config .\my-settings.toml
.\bin\lite-shell.exe --try --config .\my-settings.toml
~~~

## Mới trong 0.5.0

- Status tùy chọn, tắt theo mặc định. Đặt `status = true` ở cấp top-level TOML nếu muốn xem thông tin nguồn/battery và phần trăm RAM vật lý còn khả dụng của **toàn hệ thống**. Bản EXE phát hành được build kèm feature `status`; build thông thường không mặc định bật feature này. Khi tắt, không tạo bộ sampler và không gọi API power/memory. Khi bật, lấy mẫu ban đầu và khoảng mỗi 15 giây bằng health timer sẵn có (không thread/timer riêng), hiển thị trạng thái không xác định thay vì số bịa cho máy không có pin/API thất bại.
- Bar có chỉ báo hover và active rõ, thao tác focus/minimize/close yêu cầu cập nhật danh sách khi cần. Nếu mở lite-shell lần thứ hai trong cùng phiên, tiến trình thứ hai báo đã chạy, không đụng vào AppBar/watchdog của tiến trình trước.
- FM: Esc xóa lọc khi phù hợp với focus (không đóng app, không phá phím Esc của dropdown đang mở); trạng thái mục chọn có byte chính xác cho file, thời gian sửa, cờ read-only/hidden khi đọc được. Không tính dung lượng thư mục đệ quy. **Show in Explorer** chỉ chọn mục địa phương đã xác minh, bằng đường dẫn explorer.exe hệ thống và một đối số chọn mục theo cú pháp cố định `/select,"PATH"`; không dùng shell hay fallback mở/chạy file đã bị policy FM chặn. Cần thử hành vi highlight thật trên Windows. Tên có dấu phẩy/dấu phần trăm/dấu nháy, đường dẫn device, UNC, reparse hoặc không xác minh được sẽ bị từ chối.
- CI tối giản trong `.github/workflows/ci.yml`: Linux fmt/test/clippy, job Windows thật check/test --no-run, chỉ quyền contents:read, không secret/artifact upload/release. Workflow nằm trong ZIP nhưng **chưa chạy trên GitHub**; chỉ kiểm local/cloud và review nội dung.

Ví dụ bật status (đặt trước `[modules]`):
~~~toml
status = true
~~~
Tắt bằng `status = false`. Nếu dùng build không có feature status, chế độ bar sẽ báo lỗi cấu hình trước khi mở GUI; `--check-config` kiểm schema chứ không chạy native. Trạng thái `SYS RAM n% free` là phần trăm RAM vật lý khả dụng của hệ thống, không phải RAM của lite-shell. Khi thanh quá hẹp hoặc đang mở launcher, tile status có thể ẩn để giữ chỗ cho điều khiển; không ghi telemetry.

## Tính năng giao diện từ 0.4

- Sửa gợi ý khi TOML có khóa sai: `position` → `edge`; `clock` → `clock_format`; các khóa khác cho hướng dẫn chung. Không chấp nhận alias sai.
- `density = "compact"`, `"normal"` (mặc định) hoặc `"tall"`: chiều cao bar 26/32/40 đơn vị logic trước khi scale DPI, giới hạn 256 px vật lý khi DPI cực cao. Chỉ báo cửa sổ active rõ hơn. `theme = "contrast"` thêm màu trung tính tương phản cao, còn dark/light trước đây vẫn dùng.
- `quick_launch = true` (mặc định false): nút Launch mở dải chọn ứng dụng modeless, dựa trên tối đa 8 pin đã cấu hình và Files nếu bật. Tự đóng sau khoảng 12 giây không thao tác, hoặc khi bấm Back/mở ứng dụng. Không quét tự động, không giao diện dòng lệnh, không daemon/index; chỉ mở khi người dùng nhấn lựa chọn. Tắt thì các nút pin hoạt động như v0.3.
- Tooltip chỉ khởi tạo một native control sau khoảng 450 ms rê chuột trên tiêu đề cửa sổ bị cắt; hủy khi rời hoặc mục thay đổi. Tránh tải toàn bộ tooltip nền và không thêm timer định kỳ hay thread.
- FM: Ctrl+F hoặc Ctrl+L đến ô lọc thư mục, thông báo lỗi thao tác rõ hơn. Favorites tùy chọn từ TOML riêng chỉ đọc (không tự lưu/đọc), tách với pin tạm phiên.

### Ví dụ settings

~~~toml
theme = "contrast"
edge = "top"
clock_format = "hm"
density = "compact"
quick_launch = true
status = false
hide_secondary = false

[modules]
bar = true
fm = true
~~~

Nếu Quick Launch không có pin và Files tắt, nút không xuất hiện. Chỉ ưu tiên các EXE được tự cấu hình và tin cậy.

## Tính năng thanh tác vụ

- Icon của cửa sổ hiển thị cùng tên, tối đa 64 khóa cache (kể cả trường hợp không lấy được icon), tối đa 32 icon trong frame. Tối đa 4 lần truy vấn mỗi lần dựng frame, timeout 12 ms mỗi WM_GETICON, dùng timer sẵn có để bổ sung mục chưa tải. Nếu icon không có hoặc thay đổi khi HWND/PID không đổi, nút chữ hoặc icon đang cache vẫn dùng được. Không scan nền icon trên đĩa.
- Click trái chuyển/thu nhỏ như trước. Click giữa thu nhỏ; click phải vào cửa sổ để chọn Restore / Minimize / Close / Cancel. Close gửi yêu cầu đóng bình thường; ứng dụng vẫn có thể hỏi lưu hoặc từ chối. Không kill tiến trình.
- Cấu hình vị trí bar **top / bottom**. `--try` giữ work area gốc và đặt bar theo mép vùng làm việc; `--replace-bar` chỉ giữ chỗ sau khi helper sẵn sàng.
- Ghim tối đa 8 ứng dụng qua TOML ở đầu danh sách phân trang; danh sách rỗng mặc định, không khởi chạy nền. Alias, shortcut, script, đường dẫn tương đối, ổ mạng và reparse point không hỗ trợ.

Ví dụ file TOML riêng (thay đường dẫn bằng **EXE GUI thực trên máy của bạn**):

~~~toml
theme = "dark"
edge = "bottom"
clock_format = "hms"
hide_secondary = false

[modules]
bar = true
fm = true

[[pins]]
label = "Editor"
path = 'C:\Tools\Editor\editor.exe'
args = []
~~~

Dấu nháy đơn quanh path giúp dùng dấu gạch chéo ngược Windows trực tiếp. Chỉ sửa config của chính mình và giữ ở thư mục tin cậy. Pins dùng `Command::new(path).args(args)` trực tiếp, không shell expansion, không tạo lệnh chuỗi, không gọi nâng quyền. Args là từng đối số, không phải câu lệnh. Chặn một số chương trình host lệnh/script thường gặp; không bảo đảm mọi ứng dụng được ghim hoặc các đối số của nó đều an toàn. Tệp EXE phải được người dùng tin cậy; file association và hành vi ứng dụng là ngoài giới hạn của lite-shell. Mặc định **không có pin nào**. Chưa thêm widget RAM riêng của tiến trình, danh mục app tìm kiếm toàn hệ thống hoặc thumbnail trong bar để tránh phát sinh polling/tài nguyên chưa đo.

## Trình duyệt tệp

Dùng `lite-fm.exe [đường-dẫn-thư-mục-cục-bộ]` hoặc nút Files. Hiển thị thư mục đang xem, chọn ổ cục bộ, nhập đường dẫn đến thư mục, Back/Forward để quay lại/tiến tới lịch sử gần đây, Up để lên, double-click hoặc Enter để vào thư mục/mở tệp; Backspace lên một cấp, F5 tải lại, Ctrl+L hoặc Ctrl+F để lọc tên trong **thư mục hiện tại**, Ctrl+C (khi focus danh sách) để chép đường dẫn. Sắp xếp theo tên, kích thước hoặc thời gian sửa, có trạng thái mục/size; không tìm kiếm đệ quy. Cố ý giới hạn 4.096 mục trên mỗi lần đọc; nên dùng Explorer đầy đủ với thư mục lớn hoặc ổ mạng. Không xóa/sửa/di chuyển tệp, không preview tệp, không tự chạy chương trình/script. Chỉ mở loại văn bản, hình, media hoặc PDF trong allowlist bằng ứng dụng mặc định; các tệp khác có thể copy path. Các đường UNC/thiết bị/ổ mạng/reparse point không hỗ trợ. Ứng dụng mặc định có thể tự truy cập mạng; lite-shell không tự tạo kết nối. Tuyệt đối không xem allowlist là công cụ cách ly tài liệu lạ.

### Favorites từ TOML riêng (tùy chọn)

Tạo file UTF-8 cục bộ, ví dụ `my-folders.toml`:

~~~toml
[[favorites]]
path = 'C:\Users\You\Documents'

[[favorites]]
path = 'D:\Work'
~~~

~~~powershell
.\bin\lite-fm.exe --favorites .\my-folders.toml
~~~

Dùng đường dẫn thật. Chỉ đọc file khi nêu cờ `--favorites`. Các mục đã lưu và pin phiên hiển thị khác nhau trong cùng selector; xóa pin phiên không xóa mục TOML. Sửa file bằng editor rồi mở lại FM nếu muốn thay đổi. Đường dẫn được kiểm trước khi dùng và kiểm lại lúc mở; không thêm index, không viết favorites hay cache. Không tự truyền favorites từ bar; dùng lệnh riêng trên. Tối đa 12 mục cấu hình + 12 pin phiên. Xem README của crate shell-fm về giới hạn chi tiết. Nếu tự build FM không muốn parser favorites: `cargo build --release -p shell-fm --no-default-features --features fm`.

## Tự build và test

Build giao kèm dùng Rust 1.101.0; nếu tự build, cần Rust tương thích Cargo.lock và bộ linker x64 cho Windows (ví dụ MSVC Build Tools với Windows SDK để build bằng Rust MSVC). Không phải cài toolchain để chạy EXE sẵn. Mở PowerShell ở thư mục chứa Cargo.toml:

~~~powershell
cargo test --workspace --locked --all-features
cargo build --release --locked -p shell-app -p shell-fm --features shell-app/status
.\target\release\lite-shell.exe --try
# Chỉ thanh, không tính năng khởi chạy FM; đừng phân phối EXE FM:
cargo build --release --locked -p shell-app --no-default-features --features bar
~~~

Linux: `cargo test --workspace --locked --all-features`. Để cross-build cần std Rust cho `x86_64-pc-windows-gnu` và trình liên kết GNU MinGW x64 tương thích trên PATH, rồi `cargo build --target x86_64-pc-windows-gnu --release --locked -p shell-app -p shell-fm --features shell-app/status`. Chi tiết phiên bản/lệnh build bản đính kèm: BUILD_REPORT.md. Không có installer, updater, autostart, thay đổi registry/bảo mật hoặc dịch vụ. Không có môi trường nền cho module chưa khởi chạy. Cờ biên dịch bỏ mã feature; với feature còn trong binary nhưng bị tắt lúc chạy, **không hứa 0 byte RAM**.

## Checklist Windows thật (chưa chạy trên cloud)

1. Thử --try trên tài khoản thường. So sánh vị trí/cỡ cửa sổ maximize và trạng thái taskbar với trước khi chạy. Mở, đổi tên, thu nhỏ, đóng cửa sổ; kiểm tra danh sách và nút. Thử DPI 100/150/200%, hai màn; chọn light/dark.
2. Mở FM, vào/lên thư mục có dấu, lọc, mở một .txt vô hại, copy path, F5; đóng FM và xác nhận PID riêng biến mất. Không mở tệp không tin cậy.
3. Ghi nhận taskbar từng màn và work area ban đầu; chuẩn bị terminal để chạy --restore. Bật --replace-bar; kiểm tra maximize, Exit/ Ctrl+C. Lặp lại với --restore. Nếu sai, chưa dùng như giao diện hằng ngày.
4. Trong VM/tài khoản thử, đóng riêng tiến trình thanh (không phải helper) và quan sát taskbar khôi phục. Thử khi Explorer restart hoặc thay đổi màn hình; thoát và mở lại nếu topology thay đổi. Kiểm tra có thể mở Task Manager. Không đặt ứng dụng vào Startup.
5. Với bar: set edge=bottom trong --try (native tray vẫn hiển thị); thử pin EXE GUI tin cậy với/không args, từ chối file sai; mở một ứng dụng không có icon, đóng rồi mở nhiều cửa sổ, thử icon cache. Click phải rồi Cancel; click giữa và Restore; thử Close trên ứng dụng thử không có dữ liệu chưa lưu. FM thử chọn ổ, Back/Forward sau khi đi nhánh mới, sort tăng/giảm và Unicode dài, lọc và F5.
6. Kiểm tra CLI và đổi màn hình: `--print-default-config` rồi `--check-config` template; thử khóa sai position và giá trị clock không hợp lệ. Check-config không tạo cửa sổ. Rê chuột trên nút tên dài và đổi trang; thử tất cả preset clock, nhiều DPI. Trong VM, thử đổi độ phân giải/kết nối màn khi replacement để theo dõi đường khôi phục. Đừng kỳ vọng tự re-hide. FM thử Alt+Left/Right cả khi focus edit/list/combo, Copy name/path, Open parent và favorites; favorites mất khi đóng phiên.
7. Kiểm tra v0.4: thử theme contrast, cả 3 density ở DPI 100/150/200%; quick_launch tắt/bật có và không pin/module Files. Click Launch rồi Back/Cancel, thử pin tin cậy. Hover nhiều title dài, đổi trang, di chuột khỏi thanh, xem tooltip không chiếm focus và không còn khi thoát. Thử Ctrl+F và file favorites hợp lệ/sai; chặn UNC/reparse và duplicate.
8. Kiểm tra v0.5: bật/tắt status để xem nguồn/pin và RAM hệ thống khi có/không có pin, so với Windows; giữ idle ít nhất 60 giây. Thử duplicate launch, hover và focus/minimize/close. FM thử Esc với filter đang nhập và dropdown, file Unicode/kích thước chính xác, file read-only/hidden, folder không có size, Show in Explorer trên file hợp lệ và đường dẫn comma/reparse/UNC bị từ chối. Xác minh Explorer chỉ chọn mục chứ không chạy file.
9. Theo dõi USER objects và GDI objects trong Task Manager Details, cùng Private working set. Mở/đóng nhiều cửa sổ, lật trang, đổi focus để kiểm tra bộ nhớ/handle ổn định sau khi cache cập nhật, không tăng vô hạn.
10. So sánh RAM và ghi lại build Windows, số màn/DPI, số cửa sổ, trạng thái FM, thời gian ổn định, cấu hình TOML. Đừng kết luận từ dung lượng EXE.

### Đo RAM

Để nguyên các cửa sổ, chờ 60 giây ở mỗi pha, chạy cùng số mẫu, lặp lại vài vòng để giảm nhiễu. Dùng script local ở terminal khác (không đổi execution policy của máy):

~~~powershell
.\tools\measure-ram.ps1 -Phase native
# Sau khi khởi động --try:
.\tools\measure-ram.ps1 -Phase try
# Đóng --try, bật --replace-bar:
.\tools\measure-ram.ps1 -Phase replacement
# Mở FM rồi:
.\tools\measure-ram.ps1 -Phase fm-open
# Đóng FM và bar:
.\tools\measure-ram.ps1 -Phase after-exit
~~~

CSV lưu `PrivateWorkingSetB` (RAM riêng đang resident), `PrivateBytesB` (commit riêng, không phải RAM resident), số PID cho từng nhóm **bao gồm cả helper**, `SystemAvailableB`, `SystemUsedApproxB`, `SystemCommittedB`. Không cộng bộ nhớ shared giữa các tiến trình rồi gọi đó là RAM tiết kiệm. Hãy so sánh trung vị của cùng pha với native, nhìn cả hệ thống và tiến trình Explorer; page cache/ứng dụng nền có thể làm nhiễu. Không có số đo RAM Windows thật trong bản bàn giao.

Xem ARCHITECTURE.md để thêm module. Xem BUILD_REPORT.md để phân biệt phần đã test và phần cần test thật.

V0.5 không thay Start/Search/notification area hoặc toàn bộ desktop. --try là overlay có thể che hàng pixel đầu của ứng dụng; --replace-bar mới xin giữ chỗ. Các nút trên thanh dùng chuột để tránh lấy focus khi đang gõ ở cửa sổ khác.
