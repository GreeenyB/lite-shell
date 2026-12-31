# Kiểm thử v0.8.1 trên Windows thật

Các bước dưới đây là checklist cần thực hiện, **chưa phải kết quả kiểm thử trên Windows**. Build x64 và test portable có trong BUILD_REPORT.md. Không cần admin. Dùng thư mục local đáng tin cậy; không đặt app thành shell đăng nhập hoặc Startup. Chuẩn bị sẵn terminal thứ hai với lệnh `lite-shell.exe --restore` trước khi thử thay thế.

## 0. Tái hiện hai lỗi người dùng đã báo

Windows 11 build 26300, màn 2880×1800, scale 200%. Bắt đầu bằng `--try`. Đóng mọi lite-shell/FM instance lần trước. Đọc-only work area trước khi chạy replacement; chuẩn bị terminal thứ hai để --restore. Khi v0.8.1 bị từ chối, giữ nguyên console diagnostic (giai đoạn send request / await READY / validate READY journal / send GO / await ACTIVE / restore và exit code), không ép work area. Lỗi timeout trước GO ở v0.7.0 phù hợp với việc buffered stdin đã đọc trước request; regression tests Linux tái hiện giao dịch pipe tương đương, không phải Windows runtime. Nếu vẫn timeout ở v0.8.1, giai đoạn lỗi mới là bằng chứng cần gửi.

Mở FM từ terminal bằng đường dẫn thật (thay ví dụ bằng folder đang tồn tại):

~~~powershell
.\bin\lite-fm.exe --theme dark "D:\Work\My Project"
~~~

Địa chỉ phải hiện nguyên path đã load, ngay cả trên DPI 200%; danh sách có entries nếu folder không rỗng. Thử C:\, D:\, path local có khoảng trắng và dấu tiếng Việt. Thử Go/Enter, Back/Forward, chọn drive, không tự nhảy folder từ notification cũ. Nếu path không có hoặc không hợp lệ, phải báo rõ không mở được thay vì trình bày nội dung sai. Filter cue đọc được ASCII, address/filter không viền bevel trắng; kiểm cả focus keyboard. Chụp ảnh cả dock và FM. Không tuyên bố test thực tế PASS trước khi người dùng quan sát.

## 1. Dock ở chế độ an toàn

1. Mở `bin\lite-shell.exe --try` (bottom / floating / icons / glass mặc định).
2. Dùng Settings → Display → Scale: 100%, 125%, 150%, 200%. Mỗi mức, thử 900 px, 1024 px, 1280 px, 1920 px bề rộng khả dụng nếu màn hình hỗ trợ. Không cần đổi độ phân giải nếu không tiện: có thể dùng màn thật khác hoặc môi trường VM.
3. Quan sát nền/tint, hai góc ngoài và đường viền; khi Transparency Effects bật, ghi hình thực tế trước và sau đổi nền. Không chấp nhận khoảng góc trắng/xám vuông, halo quanh chữ/icon, hoặc vùng click ở ngoài silhouette. Dock yêu cầu native tint trong suốt, không hứa blur; nếu DWM từ chối alpha, dock opaque sạch vẫn là kết quả fallback hợp lệ.
4. Mở nhiều app tin cậy; hover qua glyph và icon (đợi 450 ms), chọn window, minimize, right-click menu/Cancel, nhiều mục để thử phân trang. Kiểm fallback icon và nhãn tooltip có đúng HWND/window đang hiển thị dù cửa sổ vừa đóng. Quick/Files/Exit nếu bật phải còn dùng được sau resize/DPI. Thử glyph không có chữ dài ở mode icons, compact/labels nếu đổi config.
5. Thử light/dark/contrast, glass=false, top/full. Thử status off/on (RAM hệ thống used, battery/AC; data thật hoặc dấu chưa biết) và bốn clock_format. Chú ý các hàng ngày/giờ không bị cắt.
6. Thử màn phụ, đổi primary/scale trong --try; native tray luôn còn, work area không đổi do lite-shell.

## 2. FM

Mở hai lần: dark mặc định và `--theme light`; lần sau đóng instance cũ trước.

| Kiểm tra | Tiêu chí |
|---|---|
| 900/1024/1280/1920 width tại 100/125/150/200% nếu khả dụng | Hai toolbar không đè lên nhau; nút, drive, address, filter, favorites còn truy cập được; status một dòng |
| Dark ListView | Nền trung tính; chỉ mục chọn mới có highlight; thử deselect, chọn mục khác, hover; đọc tên/size/modified |
| Header | Dark header/divider, chữ đủ tương phản, click từng cột vẫn sort; hover cột, resize, tiêu đề không nhảy nền trắng bất ngờ |
| Icons | Folder/file nhỏ, không có prefix [DIR]; xem thư mục hỗn hợp và tên Unicode |
| Status | Đúng selected bytes/UTC/attributes R/H hoặc dấu chưa biết; folder size không bịa; báo lỗi ngắn khi cần |
| Native controls | Keyboard Tab, Alt+Left/Right, Ctrl+F/Ctrl+L, Esc/F5; combo/scrollbar vẫn dùng được và đọc rõ. Một số phần do OS vẽ có thể lấy theme hệ thống |
| File safety | Local folder, sort, Back/Forward, favorites, copy path/name, Open file vô hại, Show in Explorer một file có khoảng trắng. Không chạy EXE/script/ZIP, không thử file lạ; UNC/reparse bị giới hạn |

Chụp ảnh cả dock và FM lúc đang maximized sau bước 3 để thấy mép dưới.

### Deep Search (v0.8.1 BFS)

Tạo thư mục thử local riêng dưới Documents, có tên tiếng Việt, khoảng trắng, hai thư mục con chứa cùng tên file TXT và một thư mục tên khớp từ khóa. Không dùng thư mục hệ thống, ổ mạng hoặc dữ liệu lạ. Tạo nhánh nhiều tầng với nhiều file trống trong folder thử và folder nông `Users\Asus`; kiểm hit nông xuất hiện trước hit sâu và ngay khi traversal còn chạy (discovery order), không tự resort/clear selection lúc kết thúc. Sort theo cột sau khi tìm xong. Thử đúng phản hồi đã báo: mở `C:\`, gõ `Asus`, Enter; xem progress/partial/skip và `Users\Asus` nếu tồn tại. Không hứa tìm hết ổ; thu hẹp `C:\Users` nếu chạm cap. Không tạo/xóa file ở hệ thống để thử policy.

1. Mở folder gốc trong FM. Gõ từ khóa vào Filter: chỉ mục ở tầng hiện tại được lọc, không hiện tệp chỉ có ở thư mục con; không hiện tiến độ deep.
2. Giữ focus Filter, Enter: tìm tên đệ quy, status báo tiến độ sau đó số kết quả/skip/error/truncation; đường dẫn tương đối giúp phân biệt hai file cùng tên. Open file TXT vô hại, Copy name, Copy path, Show in Explorer phải đúng kết quả đã chọn; thử mở thư mục con từ list kết quả.
3. Search thử thư mục nhiều cấp (chỉ dữ liệu thử). Khi đang tìm: gõ query khác, Esc, chọn drive/navigate, đóng FM. UI không chờ join và không hiển thị kết quả generation cũ. Enter query mới liên tục không sinh nhiều thread search; nếu I/O cũ chưa trả về, status báo đang dừng/chờ, yêu cầu Enter lại khi sẵn sàng.
4. Filter trống không bắt đầu deep; root của ổ không bị tự quét. Nếu muốn tìm trên C:\, chỉ khi bạn gõ tên cụ thể (ví dụ AppData) rồi Enter mới chạy với cùng cap; kiểm được hủy, nếu chưa thấy trong giới hạn thì dùng folder hẹp hơn (C:\Users). Thử root reparse/junction, nhánh bị từ chối truy cập, query không có kết quả, Unicode/space. Không đi theo link, lỗi/skip/truncation được báo trung thực. Nếu cần tạo junction thử, chỉ dùng thư mục dữ liệu thử hoặc VM; không thay quyền thư mục hệ thống.
5. Quan sát Task Manager threads/private working set của FM trước, trong, sau tìm, 10 lượt start/cancel, close lúc search đang chạy; không có process/search daemon hay index mới. I/O local chậm có thể khiến worker cũ hủy chậm nhưng UI phải vẫn phản hồi. Không suy ra RAM hoặc không leak từ một ảnh.

Đây là checklist runtime chưa chạy trên Windows cloud. Khả năng quản lý input, kết quả và cap được test portable, không thay cho quan sát trực tiếp.

## 3. Work area thật — không suy ra từ ảnh

Lệnh đọc-only (không thay đổi hệ thống):

~~~powershell
.\tools\check-workarea.ps1
~~~

Nó hỏi SPI_GETWORKAREA, so với GetMonitorInfoW về cùng primary monitor physical RECT, in bốn cạnh dành chỗ. Nếu API không đồng ý, bỏ mẫu và chạy lại sau khi layout ổn định. Script chưa thực thi trên Windows trong lượt build cloud.

Thực hiện lần lượt và lưu kết quả:

- **Native trước khi chạy**: ghi Monitor, WorkArea, Left/Top/Right/BottomReserved. Chụp maximized FM hoặc app tin cậy.
- **--try**: giá trị phải giữ nguyên do lite-shell; nếu Windows có appbar khác cập nhật trong lúc đo thì ghi nhận đó là thay đổi bên ngoài.
- Exit --try. Chạy **--replace-bar** với cấu hình muốn thử; nếu app từ chối vì snapshot mơ hồ thì không ép. Đợi layout ổn định, chạy script. Phần reservation của native tray cũ không được cộng thêm một lần nữa. Các appbar ở cạnh khác giữ nguyên. Maximized app mới (hoặc restore/remaximize app hiện có) phải kết thúc gần dock thay vì để dải wallpaper ở giữa. Với `SPI_SETWORKAREA` flag 0, app đã maximized từ trước có thể cần restore/remaximize để nhận vùng mới; phân biệt với RECT thực tế đọc được.
- Exit bình thường: script phải khớp RECT ban đầu nếu monitor/Explorer và quyền sở hữu không đổi; native tray trở lại. Thử Ctrl+C tương tự.
- Trong tài khoản thử/VM: khi --replace chạy, Terminate **chỉ parent UI**, giữ watchdog. Đợi ngắn, kiểm tray và RECT; nếu chưa hồi phục, `--restore` ở terminal đã chuẩn bị. Không end cả hai process trên máy đang làm việc.
- Thử `--restore` khi chạy replacement — UI phải đóng, tray trở lại hoặc báo rõ không xác nhận được. Thử DPI/topology/Explorer restart trong môi trường thử. Không chấp nhận áp RECT primary cũ vào thiết bị khác hoặc ép ghi đè vùng mới do appbar khác quản lý.
- Thử cả hai process mất chỉ trong VM (không có tài liệu chưa lưu). Chạy `--restore` và kiểm journal khớp điều kiện. Nếu bị từ chối vì snapshot cũ, không sửa/giả mạo journal; Task Manager → restart Windows Explorer. Nếu cần sign out/in. Recovery theo điều kiện không phải bảo đảm giao dịch ở mọi race/OS failure.

Ưu tiên nguyên tắc không đụng vào vùng mới của màn khác hoặc ứng dụng khác hơn ép khôi phục sai. Báo lỗi nếu hai RECT khác nhau sau khi đã ổn định. Không suy diễn restore thành công chỉ từ ảnh hay exit code.

### V0.8 tùy chọn và flyout

- Config thử: `accent="purple"`, `animations=true`, `quick_launch=true`, `status=true`, tùy chọn `bluetooth=true` nếu feature build hỗ trợ. Chạy an toàn --try trước. Hover/press/active phản hồi ngắn, không animation liên tục khi idle; Windows Accessibility → Animation effects off phải giảm/tắt animation. Thử sáu accent, density, DPI, full layout toàn cạnh.
- Click clock/status: panel chỉ tạo khi mở, Escape/click ngoài đóng, calendar đúng ngày/tháng. Kiểm volume hiện actual default endpoint, +/- hoặc mute chỉ đổi khi click (có thiết bị âm thanh thật); không đặt giá trị khi mở panel. Nếu không có endpoint, báo unavailable. Bluetooth false không probe periodic; true chỉ property cache local, không pair/discover; thiết bị chưa chắc connected không hiện. Unknown/missing không suy thành 0% hoặc 100%.
- Quick Launch search pin/cửa sổ snapshot, Enter focus/launch đúng mục đã hiển thị, stale window bị từ chối, Esc đóng. Không tự chạy input tự do. Task Manager theo dõi flyout open/close lặp nhiều lần và idle.
- Normal replacement: dùng check-workarea.ps1 so trước/sau; density normal dự kiến reserve khoảng 48–52 logical DIP, full width. Auto-hide (chỉ thử khi có recovery sẵn): config `auto_hide=true` + --replace-bar, actual work area có 0 reserve tăng thêm cho dock, bên khác nguyên margin. Rê vào vùng cạnh để hiện, rời dock để ẩn, mở flyout vẫn thao tác được, không SPI khi reveal/hide. Xác nhận chuyển động dọc tối đa 8 DIP/150 ms vẫn trong vùng đã xác thực, reentry dừng hide, không chọn nhầm target khi đang trượt. Animation effects off/animations=false hiện/ẩn trực tiếp; edge sensor hiện xuyên suốt chuyển động. Chuyển monitor/DPI, exit/Ctrl+C/--restore và kill riêng UI trong VM kiểm recovery. Nếu edge reveal không đáng tin, thoát --restore, không cố ép. Không dùng EXE cũ để đọc record height 0; restore bằng 0.8 trước downgrade.
- FM duplicate: mở một instance, thử chạy lần thứ hai với local path khác, phải báo instance tồn tại và exit 3 (không điều khiển cửa sổ cũ). Đóng instance, chạy lại exact D:\... thật; startup path hiển thị/đọc lại chính xác. Kết quả lần chạy người dùng trước đây có thể là duplicate, không kết luận nguyên nhân Windows nếu chưa tái hiện.

## 4. Resource & RAM (chưa đo v0.8.1)

- Task Manager Details: thêm Private working set, Commit size, Handles, Threads, USER objects, GDI objects.
- Idle 60 giây; hover icon/menu 100 lần; mở/đóng 20 cửa sổ; phân trang; bật/tắt status qua restart; resize, đổi DPI và theme; mở/đóng FM 20 vòng. Quan sát giá trị quay về plateau, ghi rõ thời lượng/số thao tác. HICON thuộc USER objects.
- `tools\measure-ram.ps1` đo ở pha native/try/replacement/fm-open/after-exit; replacement phải tính cả watchdog. Ghi trước/sau cùng điều kiện; EXE size và vùng bit DIB không phải private working set.
- Không hứa mức RAM hoặc không-leak chỉ từ short idle. Nếu tăng không dừng, chụp counters + pha thao tác và báo lại.

## Báo cáo lại tối thiểu

Windows build / DPI / số màn; config; ảnh dock 2 cạnh + FM list đã chọn một mục; output check-workarea native/try/replacement/exit; RAM/handle/GDI/USER; đường phục hồi đã thử và kết quả PASS/FAIL/chưa thử riêng từng mục.
