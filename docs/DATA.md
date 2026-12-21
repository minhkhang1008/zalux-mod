# Dữ liệu trên máy tính

Mở **Cài đặt → Dữ liệu** để xem vị trí dữ liệu của Zalux Mod, đổi thư mục tải xuống, đồng bộ từ điện thoại hoặc nhập dữ liệu cục bộ.

## Đồng bộ

Chọn **Đồng bộ ngay** rồi **Bắt đầu đồng bộ** để lấy phần lịch sử còn thiếu. Nếu cần yêu cầu lại toàn bộ lịch sử mà điện thoại có thể cung cấp, chọn **Đồng bộ lại toàn bộ** và xác nhận. Có thể đóng hộp thoại để chạy nền. Thời điểm đồng bộ thành công được lưu riêng cho từng tài khoản từ phiên bản có tính năng này.

## Đổi vị trí lưu trữ

Chọn **Đổi vị trí**, chọn thư mục cha trên ổ đĩa có đủ chỗ cho một bản sao và kiểm tra đường dẫn đích. Zalux tạo thư mục riêng, không ghi đè thư mục đã có. Chọn **Khởi động lại** hoặc thoát hẳn rồi mở lại. Lần mở này có thể lâu vì Zalux kiểm tra và sao chép tệp trước khi mở cửa sổ chính.

Tất cả tài khoản, lịch sử, tệp do ứng dụng quản lý và cài đặt cùng chuyển. Các tệp bạn đã lưu ra ngoài và thư mục tải xuống vẫn ở nguyên chỗ. Nếu đặt thư mục tải xuống trong thư mục dữ liệu, hãy tách hai thư mục trước khi chuyển.

- Giữ ổ đĩa kết nối khi sử dụng. Nếu Zalux không tìm thấy thư mục đã chọn, kết nối lại đúng ổ và mở lại ứng dụng.
- Kiểm tra các tài khoản và tệp sau khi chuyển. Bản cũ vẫn chiếm dung lượng và chứa dữ liệu riêng tư. Giữ an toàn bản này. Không xoá cả thư mục mặc định vì Zalux vẫn dùng tệp định vị và khoá tại đó.
- **Về mặc định** tạo một bản mới trong thư mục mặc định. Bản cũ không bị ghi đè.
- Kho khoá của hệ điều hành vẫn ở máy hiện tại. Thao tác này không tạo bản sao lưu có thể đăng nhập trên máy khác.

## Nhập từ Zalo PC

Chọn **Chọn bản xuất** để mở một tệp JSONL hoặc ZIP chứa các tệp `transcript.jsonl`. Chọn **Chọn thư mục** để tìm các bản ghi và đối chiếu tệp đính kèm. Có thể chọn riêng thư mục của một hội thoại. Xem số hội thoại, tin nhắn và tệp trước khi xác nhận. Khi huỷ, các lô đã ghi vẫn được giữ lại. Có thể nhập lại để tiếp tục.

| Nguồn | Khả năng hiện tại |
|---|---|
| JSONL đọc được | Tin văn bản của một hội thoại trong mỗi tệp. Mỗi dòng tin nhóm phải có mã chủ tài khoản phù hợp. Với trò chuyện riêng thiếu mã này, cần có tin đã gửi trùng với lịch sử của chính bạn. |
| ZIP | Đọc trực tiếp các mục có tên `transcript.jsonl`. Không giải nén vào thư mục dữ liệu. |
| Tệp đã tải | Liên kết với tin nhắn tệp có sẵn khi tên, kích thước và mã kiểm tra đều khớp. |
| Dữ liệu nội bộ được bảo vệ, bản sao lưu độc quyền, zCloud | Chưa hỗ trợ nhập trực tiếp. Có thể đồng bộ bằng điện thoại nếu lịch sử vẫn còn trên đó. |

Giới hạn mỗi lần nhập là 64 MiB văn bản JSONL, 100.000 tin được xét để nhập và 1 MiB mỗi dòng. Không lấy thông tin đăng nhập, không gửi tin nhắn và không tải tệp từ đường dẫn trong bản ghi.

### Ví dụ JSONL

Một dòng cho mỗi tin. Các mã là chuỗi chữ số, thời điểm tính bằng mili giây Unix. Mã nhóm có tiền tố `g`. Chỉ nhận tin văn bản với loại `1` hoặc `webchat`. Ví dụ này minh hoạ định dạng trao đổi mà Zalux đọc được.

```json
{"ownerUid":"11","threadId":"g22","threadName":"Lớp học","msgId":"123","senderId":"33","senderName":"An","timestamp":1700000000000,"type":1,"text":"Xin chào"}
```
