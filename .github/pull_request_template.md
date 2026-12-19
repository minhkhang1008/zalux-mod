## Mô tả thay đổi
<!-- Mô tả ngắn gọn PR này giải quyết vấn đề gì, nguyên nhân gốc (nếu là sửa lỗi) và cách xử lý. Không để trống. -->

- Issue liên quan: `Fixes #...` / `Refs #...` (nếu có)

## Ghi chú / Trao đổi thêm (tuỳ chọn)
<!-- Chia sẻ thêm bối cảnh, lý do chọn hướng triển khai này, các edge case cần lưu ý hoặc điểm bạn muốn thảo luận thêm với maintainer. -->

## Thay đổi giao diện (nếu có)
<!-- Bắt buộc đính kèm ảnh chụp trước/sau ở cả chế độ Tối và Sáng khi chỉnh sửa `src/ui/`. -->

- [ ] Không thay đổi giao diện
- [ ] Có thay đổi giao diện (đã đính kèm ảnh Tối & Sáng ở trên)

## Kiểm tra bắt buộc trước khi gửi PR
- [ ] **1 PR = 1 vấn đề độc lập** (không gộp nhiều tính năng/lỗi không liên quan), commit dùng Conventional Commits (`fix(...)`, `feat(...)`).
- [ ] Đã đọc [CONTRIBUTING.md](https://github.com/todo-laterx/zalux-r/blob/main/CONTRIBUTING.md), [AGENTS.md](https://github.com/todo-laterx/zalux-r/blob/main/AGENTS.md) và [docs/DESIGN_PHILOSOPHY.md](https://github.com/todo-laterx/zalux-r/blob/main/docs/DESIGN_PHILOSOPHY.md) (tính năng mới / đổi UI lớn đã thảo luận trước trên Issue).
- [ ] **An toàn & kiến trúc:** Không chặn luồng UI GPUI, không lưu secret/cookie/mật khẩu dạng rõ xuống đĩa, tách `#[cfg(target_os = "...")]` cho code đặc thù OS, tuân thủ chính sách Privacy & Anti-Abuse.
- [ ] **Đã tự kiểm chứng thực tế** luồng chạy thật (không chỉ dựa vào mã do AI sinh) và chạy xanh toàn bộ lệnh sau:
  - `cargo check`
  - `cargo test`
  - `cargo test -p zalo-app`
  - `cargo clippy --bin zalux-r -- -D clippy::correctness -D clippy::let_underscore_future`
