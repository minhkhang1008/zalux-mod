# Kịch bản phát hành Zalux 1.3.1

Tài liệu này là bản nháp để duyệt trước khi phát hành. Chưa có bước nào trong tài liệu này được tự động thực hiện.

## Bản 1.3.1 có gì mới cho người dùng

* Xem ảnh và video ở cửa sổ riêng, phóng to thu nhỏ và kéo ảnh thoải mái. Cửa sổ nhớ vị trí và kích thước lần mở trước.
* Khi đang xem ảnh, trả lời ngay trong cửa sổ đó. Các tin đã trả lời ảnh sẽ tự hiện thêm vào khi có người gửi mới.
* Gửi sticker và emoji ngay trong khung trả lời, gửi xong chọn tiếp được ngay.
* Tin nhắn của mình hiện đúng giờ của người nhận, kể cả khi đồng hồ trên máy tính bị lệch.
* Gửi file âm thanh đính kèm được bình thường. Khi file quá lớn, thông báo ghi rõ dung lượng file và giới hạn cho phép.
* Ghim được nhóm Tin nhắn từ người lạ lên đầu danh sách. Tên gợi nhớ đồng bộ ở mọi nơi và khi tag sẽ dùng tên gợi nhớ.
* Tag tên trong nhóm có thông báo cho người được tag, kể cả khi tên nằm trong chú thích của ảnh.
* Bong bóng tin nhắn ôm sát chữ, hết khoảng trống thừa bên phải không đều nhau.
* Trên máy Mac: thông báo hiện đúng, bấm vào thông báo mở đúng hội thoại, có đủ phím tắt cửa sổ như các ứng dụng Mac khác.
* Trên Windows và Linux: thêm phím tắt toàn màn hình và thoát ứng dụng có hỏi xác nhận bằng cách bấm hai lần.
* Ứng dụng tự đi theo cách vào mạng của máy tính (proxy của hệ điều hành hoặc biến môi trường) nếu mạng bắt buộc phải đi qua proxy, giúp đăng nhập được ở những mạng trước đây hay bị treo.

## Chưa có trong bản này

* Đọc nội dung tin nhắn mã hoá đầu cuối vẫn đang chờ kiểm chứng với tài khoản thật. Bản này mới có phần nhận diện và gom gọn các tin mã hoá đó.
* Gói sticker tự tạo vẫn chưa làm.
* Nâng giới hạn gửi file lớn hơn 100 MB vẫn đang xem xét theo giới hạn phía máy chủ, chưa hứa hẹn trong bản này.

## Việc cần làm trước khi phát hành

1. Số phiên bản đã được nâng lên 1.3.1 trong tệp cấu hình chính của dự án.
2. Chạy đủ các kiểm tra tự động: kiểm tra biên dịch, chạy toàn bộ bài kiểm tra, kiểm tra độ sạch của thường lệ lập trình. Tất cả phải xanh.
3. Kiểm tra bằng tay trên máy thật ba hệ điều hành:
   * Đăng nhập bằng mã QR trên một tài khoản mới.
   * Gửi và nhận tin nhắn chữ, ảnh, file âm thanh và sticker.
   * Mở ảnh ở cửa sổ riêng, trả lời nhanh, xem phản hồi liên quan tự thêm tin mới.
   * Gọi thoại và gọi video một đối một, xoay màn hình giữa cuộc gọi.
   * Cập nhật thử từ bản 1.3.0 lên bản mới này bằng cơ chế tự cập nhật trong ứng dụng.
4. Đọc lại ghi chú phát hành bên dưới cho dễ hiểu, không dùng từ chuyên môn khó hiểu.

## Cách phát hành

1. Đẩy nhánh chính lên máy chủ và chờ kiểm tra tự động xanh hết.
2. Tạo nhãn phiên bản `v1.3.1` tại đúng dòng mã sẽ phát hành rồi đẩy nhãn lên.
3. Hệ thống tự build cho cả ba hệ điều hành, ký gói cập nhật, tạo trang phát hành kèm các file tải xuống và tệp thông tin cập nhật để các bản cũ tự nhận ra bản mới.
4. Mở trang phát hành, kiểm tra đủ các file tải xuống quen thuộc của các bản trước: bản cài cho Windows, bản zip cho Windows không cần cài, bản cho máy Mac dùng chip mới và chip cũ, các bản cho Linux, kèm tệp tổng hợp chữ ký và mã kiểm tra của từng file.
5. Công khai trang phát hành.
6. Mở một bản 1.3.0 cũ và xác nhận ứng dụng tự báo có bản cập nhật 1.3.1, tải về và khởi động lại thành công.

## Ghi chú phát hành dự kiến

Zalux v1.3.1

Bản cập nhật tập trung vào việc xem và trả lời ảnh ngay trong cửa sổ xem ảnh, sửa lệch giờ tin nhắn, ổn định cuộc gọi và thông báo, đồng thời giúp đăng nhập được trên nhiều mạng khó tính hơn.

### Tính năng mới & Cải tiến

- **Cửa sổ xem ảnh riêng (#170):** ảnh và video mở ở cửa sổ riêng, nhớ vị trí và kích thước lần mở trước. Dưới ảnh hiện người gửi, giờ gửi và chú thích của tin nhắn gốc.
- **Trả lời ngay khi đang xem ảnh (#170):** bấm Bình luận để hiện khung trả lời giống khung chat chính, có trích dẫn, gửi sticker và emoji ngay trong khung, gửi xong chọn tiếp được ngay.
- **Phản hồi liên quan cập nhật theo thời gian thực (#170):** các tin đã trả lời ảnh (kể cả trả lời lồng nhau) hiện trong panel bên phải, có tin mới là tự thêm vào mà không cần đóng mở lại ảnh. Bấm vào từng tin sẽ mở khung trả lời đúng tin đó.
- **Xem video lớn hơn (#170):** thanh điều khiển video nằm sát dải ảnh nhỏ bên dưới nên khung video to hơn. Cuộn chuột, bấm đúp và kéo để phóng to, thu nhỏ và di chuyển khung hình như với ảnh.
- **Ghim nhóm Tin nhắn từ người lạ (#97):** nhóm này ghim được lên đầu danh sách hội thoại giống các hội thoại thường.
- **Tham gia nhóm từ link mời ngay trong ứng dụng (#122):** bấm link mời nhóm sẽ hiện xem trước thông tin nhóm và tham gia ngay, thay vì mở trình duyệt.
- **Số chưa đọc trên biểu tượng Windows (#138):** nút Zalux trên thanh tác vụ của Windows hiện số tin chưa đọc.
- **Tin nhắn mã hoá đầu cuối gọn hơn (#105):** chuỗi các tin mã hoá được gom thành một thẻ gọn duy nhất và có banner đầu hội thoại để không bị tràn màn hình bởi các bong bóng khó đọc.
- **Phím tắt cửa sổ tiện lợi hơn (#180, #181, #182, #183):** trên máy Mac có thêm thu nhỏ cửa sổ, phóng to cửa sổ, toàn màn hình bằng Ctrl+Cmd+F, đóng cửa sổ bằng Cmd+W mà ứng dụng vẫn chạy nền và mở lại từ biểu tượng ở Dock, thoát ứng dụng bằng Cmd+Q bấm hai lần. Trên Windows và Linux có thêm F11 toàn màn hình, Ctrl+Q thoát có hỏi xác nhận và Ctrl+, mở Cài đặt.
- **Tự đi theo cách vào mạng của máy tính (#185):** ứng dụng tự dùng proxy của hệ điều hành hoặc biến môi trường khi mạng yêu cầu, giúp đăng nhập và tải nội dung được trên các mạng công ty, trường học hay phải đi qua proxy.

### Sửa lỗi & Ổn định

- **Lệch giờ tin nhắn (#184):** tin nhắn của mình được cập nhật theo giờ máy chủ khi máy chủ trả về, nên người nhận thấy đúng giờ gửi kể cả khi đồng hồ trên máy tính bị lệch.
- **Tin đã xoá và dấu đã nhận (#150, #151):** tin đã xoá trên điện thoại không còn hiện lại sau khi tải lại trang cũ. Dấu đã nhận được lưu bền, không mất khi mở lại hội thoại.
- **Chưa đọc và âm báo (#149, #123):** số chưa đọc của hội thoại khác không còn bị mất khi có tin cùng mốc thời gian. Ứng dụng không phát tiếng báo khi đang đọc chính hội thoại đó, trừ khi bạn bật tùy chọn riêng trong Cài đặt.
- **Sticker trong hội thoại tự huỷ (#129):** gửi sticker được trong các hội thoại có tin nhắn tự xoá sau một thời gian.
- **Gửi file âm thanh (#152):** file âm thanh đính kèm gửi được dưới dạng tệp, thông báo khi vượt dung lượng ghi rõ số MB và giới hạn cho phép theo cả tiếng Việt và tiếng Anh.
- **Tên gợi nhớ và tag tên (#146, #169):** tên gợi nhớ đồng bộ và thắng tên gốc ở mọi nơi hiển thị. Tag tên dùng tên gợi nhớ giống Zalo gốc. Tag trong chú thích của ảnh cũng gửi được thông báo cho người được tag.
- **Nội dung OA (#166):** thẻ thông tin từ các tài khoản chính thức hiện đúng nội dung thật thay vì dòng chữ chung chung, và hiện đủ ảnh đại diện.
- **Cuộc gọi ổn định hơn (#147):** sửa lỗi giật và ngắt tiếng trên Windows khi driver âm thanh báo bận tạm thời, sửa lỗi đứng hình video khi đối phương xoay màn hình hoặc đổi độ phân giải giữa cuộc gọi.
- **Thông báo trên máy Mac (#99):** thông báo hiện đúng như các ứng dụng Mac khác, bấm vào thông báo mở đúng hội thoại. Thông báo cuộc gọi đến cũng được xử lý theo cùng cơ chế mới này.
- **Bong bóng ôm sát chữ (#173):** sửa khoảng trống thừa không đều bên phải bong bóng tin nhắn, kể cả các đoạn có tag tên.
- **Icon cảm xúc và sticker ở khung chính:** mở picker ngay tại khung đang tương tác, kể cả khi cửa sổ xem ảnh đang mở ở nền.

**Cảm ơn đóng góp của cộng đồng:** @kobevn9x, @nguyenhuy158, @nqtam6666. Cảm ơn @nguyenhuy158 đã kiểm tra thông báo trên máy Mac thật và báo lại chi tiết, cùng các bạn đã gửi báo cáo lỗi kèm hình ảnh giúp bản sửa đúng trọng tâm hơn.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.3.0...v1.3.1

## Sau khi phát hành

1. Comment vào các vấn đề đã sửa để mời người báo lỗi kiểm tra lại trên bản 1.3.1.
2. Theo dõi lỗi mới phát sinh trong vài ngày đầu. Nếu có lỗi nặng, phát hành bản vá nhỏ 1.3.2 thay vì sửa lại bản 1.3.1 đã phát hành.
3. Các vấn đề còn mở như đọc tin mã hoá đầu cuối, gói sticker riêng và giới hạn file lớn tiếp tục xử lý ở các đợt sau.
