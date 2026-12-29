# Nhật ký phiên bản (Changelog) — Zalux Mod

Tài liệu này ghi nhận đầy đủ ghi chú phát hành của **Zalux Mod** (`minhkhang1008/zalux-mod`) cùng toàn bộ lịch sử phát hành từ dự án gốc **Zalux** (`todo-laterx/zalux-r`).

---

## [v1.6.1] - 2026-12-29

Giảm mạnh lượng RAM sử dụng khi trò chuyện bình thường và khi chạy nền trên khay hệ thống.

### Tối ưu bộ nhớ và hình ảnh

- Chỉ tải ảnh xem trước cho các tin nhắn, album và kết quả tìm kiếm đang nằm trong vùng hiển thị. Chọn độ phân giải xem trước vừa khung hình để tránh giải mã lặp lại cùng một ảnh trong cuộc trò chuyện.
- Giới hạn số ảnh giải mã đồng thời, xử lý GIF động theo từng khung thay vì giữ toàn bộ khung thô trong RAM, và loại bỏ ngay khung hình video chưa kịp hiển thị khi cửa sổ đang ẩn.
- Trì hoãn sao chép danh sách tin nhắn khi tìm kiếm trong hội thoại đến khi người dùng ngừng gõ và hủy các yêu cầu tìm kiếm cũ.

### Chạy nền và giải phóng bộ nhớ

- Tự thu gọn bộ nhớ đệm khi cửa sổ chính bị ẩn hoặc che khuất quá 30 giây mà không ảnh hưởng tới hội thoại đang mở hay bản nháp.
- Bổ sung bước dọn dẹp sau khi đóng cửa sổ cuối cùng và khi đóng thông báo bật lên lúc đang chạy nền, ngăn tác vụ tải muộn nạp lại ảnh và bộ đệm tin nhắn đã xóa.
- Trên macOS, trả các vùng nhớ ảnh lớn về hệ điều hành nhanh hơn sau khi giải phóng.

[Toàn bộ thay đổi từ v1.6.0](https://github.com/minhkhang1008/zalux-mod/compare/v1.6.0...v1.6.1)

## [v1.6.0] - 2026-12-27

Zalux Mod cập nhật lên nền Zalux 1.6.0 và tự tạm dừng nhạc, video khi có cuộc gọi đến.

### Cuộc gọi và media

- Khi có cuộc gọi cá nhân hoặc nhóm, Zalux Mod tạm dừng video và tin nhắn thoại trong ứng dụng. Với trình phát bên ngoài, ứng dụng chỉ yêu cầu phát tiếp nếu vẫn nhận diện được nội dung đã tạm dừng sau khi bạn cúp máy, từ chối hoặc bỏ lỡ cuộc gọi.
- Trên macOS, cài `media-control` bằng `brew install media-control`. Trên Linux, cài `playerctl`. Windows dùng phiên media của hệ thống. Với YouTube, trình duyệt cần hỗ trợ điều khiển media qua hệ điều hành.
- Sửa lỗi chuông chờ tiếp tục phát sau khi nhận cuộc gọi hoặc khi cuộc gọi nhóm thất bại. Cải thiện việc chuyển camera giữa các hồ sơ và giữ lựa chọn micrô, loa khi rút thiết bị.

### Tài khoản và trò chuyện

- Dùng tối đa ba hồ sơ đăng nhập riêng. Mỗi hồ sơ có thư mục dữ liệu và khóa mã hóa riêng. Khi đổi nơi lưu dữ liệu, hãy thoát các hồ sơ khác trước khi khởi động lại.
- Lọc tin nhắn trong hội thoại theo loại nội dung, người gửi và thời gian. Mở liên kết mời nhóm và đánh dấu tất cả hội thoại đã đọc.
- Chuyển tiếp đúng các tin đã chọn ngay cả khi có tin mới. Giữ nguyên dấu tiếng Việt khi tải và giải nén thư mục.

### Hiệu năng và cửa sổ

- Giảm bộ nhớ dùng cho OCR, trình xem ảnh và bộ nhớ đệm khi chạy nền. Cải thiện tốc độ tìm kiếm lịch sử trò chuyện.
- Hỗ trợ khởi động thu nhỏ cùng hệ thống và sửa lỗi khôi phục kích thước cửa sổ trên Wayland.

## [v1.5.1] - 2026-12-26

### Sửa lỗi

- **Tải và mở thư mục trong tin nhắn** — Khắc phục lỗi khiến ứng dụng có thể thoát khi bạn bấm vào thư mục có tên tiếng Việt như “bài ôn 3”. Zalux Mod giữ nguyên dấu trong tên thư mục khi tải về và giải nén.

## [v1.5.0] - 2026-12-25

Zalux Mod cập nhật lên nền Zalux 1.5.0, bổ sung công cụ chụp màn hình, nhận diện chữ và tuỳ chỉnh cuộc gọi.

### Điểm mới

- **Chụp màn hình và OCR** — Chọn vùng chụp, thêm chú thích, sao chép hoặc gửi vào hội thoại. Bạn có thể ẩn cửa sổ Zalux Mod khi chụp và trích xuất chữ ngay trên ảnh bằng OCR cục bộ.
- **Phím tắt** — Vào Cài đặt → Phím tắt để đổi tổ hợp phím chụp màn hình, tìm kiếm và khoá ứng dụng.
- **Âm thanh và cuộc gọi** — Kiểm tra micrô, loa và camera, bật lọc tiếng ồn, chọn bộ lọc hoặc hình nền cho cuộc gọi video.

### Sửa lỗi và cải tiến

- **VietQR** — Khắc phục tình trạng một lần gửi hiện hai thẻ trong hội thoại của người gửi. Vẫn phân biệt các lần gửi riêng biệt tới cùng một tài khoản.
- **Cảm xúc** — Giữ nút thả nhanh ổn định khi bấm liên tiếp. Bạn có thể rê chuột chậm từ nút tim lên thanh biểu tượng và bấm **×** để gỡ toàn bộ cảm xúc của mình trên tin nhắn đó.
- **Video** — Cải thiện tua và phát lại video ngắn, tránh dùng tệp tải dở hoặc trang báo lỗi làm video.
- **Điều hướng** — Sửa vị trí khi nhảy đến tin nhắn trong hội thoại có tiêu đề ngày hoặc nhóm ảnh.
- **Hội thoại** — Cải thiện đồng bộ tin chưa đọc khi cửa sổ mất tiêu điểm, thông báo khi được nhắc tên, chuyển tiếp album và hiển thị tên tệp.

[Toàn bộ thay đổi từ v1.4.0](https://github.com/minhkhang1008/zalux-mod/compare/v1.4.0...v1.5.0)

---

## [v1.4.0] - 2026-12-21

Bản cập nhật lớn bổ sung trình tạo và cắt nhạc chuông trực quan, hỗ trợ đa kết nối API & đăng nhập tài khoản trực tiếp cho `@AI`, cùng tab **Cài đặt → Dữ liệu** giúp di chuyển thư mục lưu trữ và nhập lịch sử cục bộ từ Zalo PC.

### Điểm mới & Cải tiến

- **Trình tạo & cắt nhạc chuông trong Cài đặt → Âm thanh:** Mở tệp MP3, WAV PCM hoặc FLAC (tối đa 128 MiB, 1–2 kênh), hiển thị dạng sóng để kéo chọn điểm đầu/cuối hoặc di chuyển đoạn cắt (tối đa 60 giây trong giờ đầu), nhập mốc thời gian theo giây, chỉnh âm lượng 10–200%, bật hiệu ứng Fade in/out, nghe thử không chặn giao diện chính và xuất thành tệp WAV mới giữ nguyên tệp gốc.
- **Quản lý đa kết nối API & đăng nhập tài khoản cho `@AI`:**
  - Lưu nhiều nhà cung cấp và nhiều khoá API riêng biệt (chọn **+ Nhà cung cấp** hoặc **+ Khoá API**), tìm kiếm và chuyển nhanh model ngay trong Cài đặt hoặc bằng cách bấm tên model trong ô soạn tin `@AI`.
  - Bổ sung preset **Z.ai · Flash miễn phí** (`glm-4.7-flash` / `glm-4.5-flash`) và hướng dẫn cấu hình **LM Studio** cục bộ.
  - Hỗ trợ đăng nhập **ChatGPT** trực tiếp qua trình duyệt (OAuth PKCE, hỗ trợ đa tài khoản, dùng Responses API đọc tệp, ảnh, tin trích dẫn và tra cứu hội thoại), hỗ trợ **Codex CLI** (tuỳ chọn gửi 20 tin nhắn gần nhất để tóm tắt hội thoại), sẵn sàng hạ tầng **Google Gemini OAuth** và gỡ bỏ **Gemini CLI** đã ngừng hỗ trợ người dùng cá nhân.
- **Tab Cài đặt → Dữ liệu mới:**
  - **Đổi vị trí lưu trữ dữ liệu:** Di chuyển an toàn toàn bộ tài khoản, lịch sử, tệp quản lý và cài đặt sang thư mục/ổ đĩa khác lúc khởi động (xác thực SHA-256 + `PRAGMA quick_check`, tự cập nhật đường dẫn cục bộ, giữ lại bản cũ và hỗ trợ *Khởi động lại* sạch hoặc *Về mặc định*).
  - **Nhập dữ liệu cục bộ từ Zalo PC:** Hỗ trợ đọc `transcript.jsonl`, tệp `.zip` chứa bản ghi hoặc thư mục đối chiếu tệp đính kèm theo kích thước và mã kiểm tra MD5 (tối đa 64 MiB / 100.000 tin mỗi lượt).
  - **Đồng bộ từ điện thoại:** Lưu mốc đồng bộ thành công gần nhất theo từng tài khoản, giữ nguyên watermark khi từ chối/huỷ đồng bộ lại toàn bộ và thêm hộp thoại xác nhận trước khi chạy *Đồng bộ lại toàn bộ*.
- **Ổn định & Kiểm thử:** Chống mang nhầm khoá API khi đổi URL/nhà cung cấp, tránh chạy song song đồng bộ và nhập dữ liệu cục bộ, xử lý tệp chỉ đọc khi di chuyển dữ liệu và mở rộng bộ kiểm thử tự động trên cả Linux, Windows, macOS.

**Full Changelog**: https://github.com/minhkhang1008/zalux-mod/compare/v1.3.5...v1.4.0

---

## [v1.3.5] - 2026-12-20

- Sửa lỗi khung trắng quanh biểu tượng Zalux Mod trên Dock của macOS. Giữ nguyên vị trí chữ `Zx` và nhãn `MOD` của bản v1.3.4.

**Full Changelog**: https://github.com/minhkhang1008/zalux-mod/compare/v1.3.4...v1.3.5

---

## [v1.3.4] - 2026-12-20

Bản cập nhật làm mới biểu tượng ứng dụng `Zx MOD` (chữ cân đối hơn trong bong bóng thoại) trên mọi nền tảng và bổ sung Nhật ký phiên bản đầy đủ cho cả Zalux Mod lẫn bản gốc.

### Điểm mới & Cải tiến

- **Biểu tượng `Zx MOD` cân đối hơn:** Căn lại vị trí chữ `Zx` và nhãn `MOD` nằm giữa bong bóng thoại, áp dụng đồng bộ cho icon macOS, Windows (`.ico` 7 kích thước), Linux, khay hệ thống, màn hình đăng nhập/khoá ứng dụng và trang giới thiệu.
- **Nhật ký phiên bản đầy đủ:** Cửa sổ Release Notes trong ứng dụng nay hiển thị ghi chú chi tiết của toàn bộ phiên bản, từ `v1.0.0` của bản gốc đến các bản Zalux Mod, thay vì chỉ có dòng Full Changelog.
- **Tự động tạo ghi chú phát hành:** Quy trình phát hành tự lấy nội dung từ `CHANGELOG.md` để điền vào GitHub Release và `latest.json`, không còn Release trống.
- **Tăng giới hạn tải lịch sử phiên bản** trong ứng dụng từ 15 lên 30 bản.

**Full Changelog**: https://github.com/minhkhang1008/zalux-mod/compare/v1.3.3...v1.3.4

---

## [v1.3.3] - 2026-12-19

Bản cập nhật tập trung nâng cao tốc độ thao tác trả lời tin nhắn (nhấp đúp để trả lời nhanh, nhấn `Esc` tự dọn `@tag`) và khắc phục triệt để các lỗi cửa sổ thông báo nổi `NSPanel` trên macOS, kèm trọn bộ tính năng của Zalux Mod trên nền Zalux v1.3.1.

### Điểm mới & Sửa lỗi trên v1.3.3 (Mod)

- **Nhấp đúp tin nhắn để trả lời nhanh & nhấn `Esc` huỷ trả lời thông minh:** Nhấp đúp trực tiếp vào bất kỳ bong bóng tin nhắn nào để mở khung trả lời (tự gắn `@tag` người gửi khi ở trong nhóm); nhấn `Esc` để thoát chế độ trả lời và tự động gỡ `@tag` vừa chèn tự động để ô soạn thảo luôn gọn sạch.
- **Sửa lỗi cửa sổ thông báo nổi `NSPanel` trên macOS:** Chặn tái sử dụng nhầm con trỏ `NSPanel` cũ sau khi đóng, xoá bỏ viền kính mờ (glass rim) của hệ điều hành và dọn triệt để các popup thông báo "zombie" bị kẹt trên màn hình.

### Tổng hợp tính năng Bản Mod (Zalux Mod trên nền Zalux v1.3.1)

- **Trợ lý riêng tư `@AI` trực tiếp trong luồng chat:** Gọi `@AI` ngay tại ô soạn thảo (nhận diện cú pháp chặt, không bắt nhầm tên tiếng Việt như `@Ái`), hiển thị thẻ trả lời riêng "Chỉ mình bạn thấy" hỗ trợ đầy đủ giao diện Sáng/Tối, stream SSE mượt tương thích mọi endpoint OpenAI-compatible (Cloud và Local Ollama/LM Studio). Tích hợp vòng lặp công cụ tự động tối đa 7 bước: tìm kiếm FTS5 lịch sử chat, đọc mạch tin lân cận, đọc tệp đính kèm (Text/Code/CSV/PDF/Word `.docx`/Excel `.xlsx`/Ảnh), tìm kiếm Web chống SSRF, kèm chip trích dẫn bấm nhảy thẳng tới tin nhắn gốc và nút *Sao chép* / *Chèn vào ô chat*.
- **Trích xuất chữ từ ảnh (OCR) & Đọc PDF cục bộ:** Kết nối trực tiếp Apple `Vision.framework` (`VNRecognizeTextRequest` mức `Accurate` hỗ trợ `vi-VN` + `en-US`) và `PDFKit.framework` trên macOS (xả 100% RAM qua `autoreleasepool`), kết hợp bộ trích xuất văn bản PDF thuần Rust an toàn trên Windows và Linux.
- **Thông báo nổi Obsidian Prism HUD thích ứng màu Avatar:** Xếp chồng tối đa 4 tin nhắn liên tiếp ở góc trên bên phải kèm avatar thật của hội thoại/nhóm (chỉ gộp tóm tắt khi có từ 5+ tin dồn dập trong 3 giây); tự trích xuất màu chủ đạo từ avatar/logo để nhuộm nền kính, viền sáng, vầng hào quang avatar và thanh đếm ngược 5 giây; tự co chiều cao gọn gàng (66px cho tin 1 dòng, 84px cho tin 2 dòng) không để lộ khung bóng nền; nổi trên ứng dụng nền mà không kéo cửa sổ chính lên trước, kèm nút **Gửi thử thông báo** trong Cài đặt.
- **Bong bóng Markdown & Công thức toán LaTeX:** Tự động nhận diện và hiển thị Markdown chi tiết (tiêu đề, đậm/nghiêng, danh sách, bảng, trích dẫn, khối mã) cùng công thức toán LaTeX (`$...$`, `$$...$$`, `\(...\)`, `\[...\]`) trong bong bóng tin nhắn GPUI ở 120Hz, giữ nguyên dữ liệu tin nhắn gốc và có nút chuyển nhanh `Markdown` ↔ `Plain text` cho từng tin.
- **Gợi ý `@mention` bám theo con trỏ, giữ nháp Lightbox & Bình chọn có xác nhận:** Popup gợi ý `@mention` hiển thị đúng toạ độ con trỏ gõ; nhấn `Esc` đóng cửa sổ xem ảnh Lightbox tự động chuyển nội dung đang nhập dở về ô chat chính; thanh biểu cảm nhanh (Quick Reaction) tự mở hướng vào lòng khung chat không bị cắt mép; thêm nút **Xác nhận** rõ ràng khi bình chọn Poll trong nhóm.
- **Tạo & gửi nhanh thẻ ngân hàng / mã chuyển khoản VietQR:** Modal quản lý và gửi tài khoản ngân hàng ngay trên thanh công cụ chat, hỗ trợ lưu/sửa/xoá danh sách tài khoản thường dùng, tìm kiếm ngân hàng tiếng Việt không dấu và sinh mã QR chuyển khoản trực tiếp.
- **Bộ âm báo & nhạc chuông ứng dụng quen thuộc:** Thay thế 25 tệp âm thanh Mixkit cũ (tự dọn tệp cũ khi nâng cấp mà giữ nguyên âm thanh riêng của người dùng) bằng bộ âm báo và nhạc chuông quen thuộc (*Messenger, iMessage, macOS Glass, iOS Note/Rebound/Tritone, Discord, Telegram, WhatsApp, Slack, Teams, Samsung, Windows 11, FaceTime, Pixel, Zalo*).
- **Thương hiệu độc lập `Zalux Mod`, Bảo mật Vault & Kênh tự cập nhật riêng:** Dùng tên hiển thị **Zalux Mod**, định danh `io.github.minhkhang1008.ZaluxMod` và bộ biểu tượng `Zx MOD` riêng; củng cố kho khoá Envelope Encryption (`master_key` duy nhất trong OS Keyring dẫn xuất HKDF-SHA256 cho AES-256-GCM session & SQLCipher); kiểm tra cập nhật độc lập từ `minhkhang1008/zalux-mod` có xác thực SHA-256 + Ed25519.

### Nền tảng Bản gốc tích hợp (Zalux v1.3.1 — todo-laterx/zalux-r)

- **Cửa sổ xem ảnh/video riêng & Trả lời theo thời gian thực:** Mở ảnh/video ở cửa sổ riêng nhớ vị trí và kích thước, phóng to/kéo video như ảnh, trả lời kèm sticker/emoji ngay trong cửa sổ xem ảnh với panel phản hồi cập nhật trực tiếp.
- **Tiện ích hội thoại & Mạng:** Ghim nhóm Tin nhắn từ người lạ, xem trước và tham gia nhóm từ link mời ngay trong ứng dụng, badge số tin chưa đọc trên thanh tác vụ Windows, gom gọn chuỗi tin nhắn mã hoá đầu cuối E2EE, tự dùng proxy hệ thống/biến môi trường và đủ bộ phím tắt cửa sổ macOS/Windows/Linux.
- **Sửa lỗi & Ổn định từ bản gốc:** Đồng bộ giờ gửi theo máy chủ chống lệch đồng hồ máy, sửa tin đã xoá/dấu đã nhận/chưa đọc/âm báo, gửi sticker trong hội thoại tự huỷ, gửi file âm thanh kèm cảnh báo dung lượng, đồng bộ tên gợi nhớ & tag tên trong chú thích ảnh, hiển thị đủ nội dung thẻ OA, ổn định cuộc gọi Windows/video xoay màn hình, bong bóng ôm sát chữ và thông báo macOS chuẩn hệ thống.

**Full Changelog**: https://github.com/minhkhang1008/zalux-mod/compare/v1.3.2...v1.3.3

---

## [v1.3.2] - 2026-12-19

Bản phát hành công khai đầu tiên của **Zalux Mod** (`minhkhang1008/zalux-mod`), xây dựng trên nền **Zalux v1.3.1** (`todo-laterx/zalux-r`) và bổ sung trọn bộ tính năng mở rộng `@AI`, OCR/PDF cục bộ, thông báo nổi Obsidian Prism HUD thích ứng màu avatar, bong bóng Markdown + LaTeX, gửi thẻ ngân hàng VietQR cùng bộ âm báo ứng dụng quen thuộc.

### Tính năng & Chỉnh sửa của Bản Mod (Zalux Mod)

- **Trợ lý riêng tư `@AI` trực tiếp trong luồng chat:** Gọi `@AI` ngay trong ô soạn thảo (bắt cú pháp chặt, không nhầm tên tiếng Việt như `@Ái`), hiển thị thẻ trả lời riêng "Chỉ mình bạn thấy" hỗ trợ cả 2 giao diện Sáng và Tối, stream SSE mượt (~45ms) tương thích mọi endpoint OpenAI-compatible (Cloud và Local Ollama/LM Studio). Tích hợp vòng lặp gọi công cụ tự động tối đa 7 bước: tìm kiếm FTS5 lịch sử chat, đọc mạch tin lân cận, đọc tài liệu (Text/Code/CSV/PDF/Word `.docx`/Excel `.xlsx`/Ảnh), tìm kiếm Web chống SSRF, kèm chip trích dẫn nhảy thẳng tới tin nhắn gốc (kể cả khác hội thoại) và nút *Dừng* / *Sao chép* / *Chèn vào ô chat*.
- **Nhận diện chữ từ ảnh (OCR) & Đọc PDF cục bộ:** Tích hợp trực tiếp Apple `Vision.framework` (`VNRecognizeTextRequest` mức `Accurate` hỗ trợ `vi-VN` + `en-US`) và `PDFKit.framework` trên macOS (bọc `autoreleasepool` xả sạch RAM ngay khi trả về), cùng bộ phân tích văn bản PDF thuần Rust an toàn trên Windows và Linux.
- **Thông báo nổi Obsidian Prism HUD thích ứng màu Avatar:** Xếp chồng tối đa 4 thẻ thông báo liên tiếp ở góc trên bên phải kèm avatar thật của người gửi/nhóm (chỉ gộp tóm tắt khi có từ 5+ tin dồn dập trong 3 giây); tự trích xuất màu chủ đạo từ avatar/logo để nhuộm nền kính chéo, viền sáng, vầng hào quang avatar và thanh đếm ngược 5 giây; tự co chiều cao gọn gàng (66px cho tin 1 dòng, 84px cho tin 2 dòng) và loại bỏ khung viền bóng tối nền; nổi trên ứng dụng nền qua borderless non-activating `NSPanel` trên macOS mà không kéo cửa sổ chính lên trước; bổ sung nút **Gửi thử thông báo** trong Cài đặt.
- **Bong bóng Markdown & Công thức toán LaTeX:** Tự động nhận diện và hiển thị Markdown (tiêu đề, đậm/nghiêng, danh sách, bảng, trích dẫn, khối mã) cùng công thức toán LaTeX (`$...$`, `$$...$$`, `\(...\)`, `\[...\]`) trong bong bóng tin nhắn GPUI ở 120Hz, giữ nguyên hoàn toàn dữ liệu gốc và có nút chuyển qua lại `Markdown` ↔ `Plain text` theo từng tin nhắn.
- **Gợi ý `@mention` bám theo con trỏ, Lightbox giữ nháp & Bình chọn có xác nhận:** Popup gợi ý `@mention` hiển thị ngay tại toạ độ con trỏ soạn thảo; nhấn `Esc` đóng Lightbox tự động giữ và chuyển nội dung đang gõ dở về ô chat chính; thanh biểu cảm nhanh (Quick Reaction) tự neo hướng vào lòng khung chat tránh đè avatar hoặc bị cắt mép; thêm nút **Xác nhận** rõ ràng khi bình chọn Poll nhóm.
- **Tạo & gửi nhanh thẻ ngân hàng / mã chuyển khoản VietQR:** Modal chọn ngân hàng, lưu/sửa/xoá danh sách tài khoản ngân hàng thường dùng, tìm kiếm không dấu và gửi thẻ kèm mã VietQR chuyển khoản trực tiếp trong hội thoại.
- **Bộ âm báo & nhạc chuông ứng dụng quen thuộc:** Thay thế 25 tệp âm thanh Mixkit cũ (tự dọn tệp cũ khi nâng cấp mà không chạm vào tệp riêng của người dùng) bằng bộ âm báo ngắn gọn và nhạc chuông quen thuộc (*Messenger, iMessage, macOS Glass, iOS Note/Rebound/Tritone, Discord, Telegram, WhatsApp, Slack, Teams, Samsung, Windows 11, FaceTime, Pixel, Zalo*).
- **Thương hiệu độc lập `Zalux Mod`, Bảo mật Vault & Kênh tự cập nhật riêng:** Đổi tên hiển thị sang **Zalux Mod**, định danh `io.github.minhkhang1008.ZaluxMod`, áp dụng bộ biểu tượng `Zx MOD` riêng cho Windows/macOS/Linux; củng cố kho khoá Envelope Encryption (`master_key` duy nhất trong OS Keyring dẫn xuất HKDF-SHA256 cho AES-256-GCM session & SQLCipher); trỏ trình tự cập nhật sang `minhkhang1008/zalux-mod` có xác thực SHA-256 + Ed25519.

### Tính năng & Sửa lỗi từ Bản gốc tích hợp (Zalux v1.3.1 — todo-laterx/zalux-r)

- **Cửa sổ xem ảnh/video riêng (#170):** Mở ảnh và video ở cửa sổ riêng, nhớ vị trí và kích thước, hỗ trợ phóng to/kéo video, trả lời kèm sticker/emoji ngay trong cửa sổ và cập nhật panel phản hồi liên quan theo thời gian thực.
- **Ghim Tin nhắn từ người lạ, Link mời nhóm & Windows Taskbar (#97, #122, #138, #105):** Ghim nhóm Tin nhắn từ người lạ lên đầu danh sách, xem trước và tham gia nhóm từ link mời ngay trong ứng dụng, hiển thị số chưa đọc trên thanh tác vụ Windows và gom gọn chuỗi tin nhắn mã hoá đầu cuối E2EE.
- **Phím tắt cửa sổ đa nền tảng & Proxy hệ thống (#180–#183, #185):** Đủ phím tắt thu nhỏ/phóng to/toàn màn hình/`Cmd+W` ẩn xuống nền/`Cmd+Q` xác nhận 2 lần trên macOS; `F11`/`Ctrl+Q`/`Ctrl+,` trên Windows và Linux; tự động đi theo proxy hệ điều hành hoặc biến môi trường.
- **Ổn định giờ gửi, đồng bộ, cuộc gọi & bong bóng (#184, #173, #146–#169, #99):** Cập nhật giờ gửi theo máy chủ chống lệch đồng hồ máy, sửa tin đã xoá/dấu đã nhận/chưa đọc/âm báo, gửi sticker trong hội thoại tự huỷ, gửi file âm thanh có báo giới hạn dung lượng, đồng bộ tên gợi nhớ & tag tên trong chú thích ảnh, hiển thị đủ nội dung OA, ổn định cuộc gọi Windows và xoay màn hình video, bong bóng ôm sát chữ và thông báo macOS bấm mở đúng hội thoại.

**Full Changelog**: https://github.com/minhkhang1008/zalux-mod/compare/v1.3.1...v1.3.2

---

## [v1.3.1] - 2026-12-18

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 18/12/2026.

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

**Cảm ơn đóng góp của cộng đồng:** @kobevn9x, @nguyenhuy158, @nqtam6666.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.3.0...v1.3.1

---

## [v1.3.0] - 2026-12-16

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 16/12/2026.

Bản cập nhật lớn tập trung vào cá nhân hoá giao diện và trải nghiệm dùng hằng ngày trên mọi kích thước màn hình: bố cục cửa sổ hẹp kiểu mobile kèm thanh điều hướng viên nang nổi, phóng to giao diện đến 200%, hình nền trò chuyện (mẫu SVG dựng sẵn và ảnh tuỳ chỉnh mã hoá tại chỗ), phông chữ .ttf tuỳ chọn, chế độ Đen thuần OLED, bấm sao chép voucher/khối mã, cùng nhiều bản vá ổn định cho video call, GIF, QR và Windows CI/Release.

### Tính năng mới & Cải tiến

- **Bố cục cửa sổ hẹp kiểu Mobile & Thanh điều hướng viên nang nổi (#143):** tự động chuyển sang bố cục một khung gọn gàng khi cửa sổ nhỏ hơn 900px, kết hợp thanh điều hướng viên nang nổi (Floating Morphing Capsule Dock) có vòm sáng trượt lò xo, phản lực mép đàn hồi, tự ẩn khi cuộn xuống, tự nhô báo tin mới trong 2.6 giây và giữ giọt nước slime bám mép trái.
- **Tỷ lệ hiển thị (App Zoom) đến 200% (#116):** hỗ trợ 6 mức chuẩn (80%, 90%, 100%, 110%, 125%, 150%) bằng thanh kéo phân nấc dùng chung, cho phép nhập trực tiếp phần trăm đến 200% và dùng phím tắt `Ctrl/Cmd +` / `-` / `0`.
- **Hình nền trò chuyện chung & riêng từng hội thoại (#106, #131, #136, #143):** chọn nhanh 5 mẫu hình nền SVG nhẹ ngay trong Thiết lập → Chung hoặc nhập ảnh riêng (JPEG/PNG/WebP tối đa 16 MB, 24 MP) mã hoá AES-256-GCM tại chỗ theo từng tài khoản; tuỳ chỉnh Độ đậm, Độ sáng, Làm mờ theo thời gian thực.
- **Chế độ Đen thuần OLED & Phông chữ tuỳ chỉnh (#125, #130):** thêm tuỳ chọn nền đen thuần OLED cho giao diện tối và cho phép nhập tệp phông chữ `.ttf` ngay trong danh sách chọn phông (kiểm tra tính hợp lệ, lưu theo SHA-256 và cảnh báo nếu thiếu dấu tiếng Việt).
- **Bấm sao chép Voucher & Khối mã (#141):** tự nhận diện mã giảm giá / mã nội tuyến (`code`) để bấm sao chép nhanh; hiển thị khối mã có badge màu theo ngôn ngữ hoặc tên tệp (`SQL`, `JSON`, `BASH`, `RS`, `init.sql`, `.env`), nút sao chép tại chỗ và phím tắt `Ctrl+Shift+M`.
- **Khoá ứng dụng & Lối tắt tiện lợi (#120, #121, #131, #133):** mở rộng PIN khoá ứng dụng sang 4, 6 hoặc 8 chữ số; thêm lối tắt Tài liệu của tôi (Cloud) ở cụm dưới thanh Rail; ghi nhớ kích thước cửa sổ hẹp (từ 500x560) và vị trí cửa sổ.

### Sửa lỗi & Ổn định

- **Tin nhắn, GIF & Bôi đen văn bản (#110, #115, #137, #139):** ưu tiên hiển thị tên gợi nhớ (alias) trong tin nhắn nhóm, trích dẫn và gợi ý `@mention`; hỗ trợ bôi đen văn bản trong tin nhắn định dạng RTF; sửa lỗi GIF từ kho GIF bị đứng hình.
- **Xoá hội thoại & OA (#118, #126):** sửa lỗi hội thoại Zalo OA vẫn hiện lại sau khi xoá; chụp mốc dữ liệu khi xoá để không làm mất tin nhắn mới đến đồng thời.
- **Video call & Đăng nhập QR (#124, #135):** sửa lỗi video call bị treo sau khung hình đầu tiên trên FFmpeg 7/8/9; tự dựng ảnh QR cục bộ khi máy chủ xoay mã đăng nhập chỉ trả `ntk` kèm `uid`.
- **An toàn tương tác & Windows CI/Release (#144, #145):** siết đồng bộ tầng hiển thị modal trên mobile, giữ Link Preview / Bank Card cho tin có khối mã, chuẩn hoá biên UTF-8 và tách riêng từng bước kiểm thử trên Windows CI/Release.

**Cảm ơn đóng góp của cộng đồng:** @khaivn1996, @nqtam6666, @kobevn9x, @thanhnndev, @cadoan-del, @henryuseai-svg.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.2.1...v1.3.0

---

## [v1.2.1] - 2026-12-14

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 14/12/2026.

Bản cập nhật tập trung vào trải nghiệm nhắn tin và quản lý media: khoá ứng dụng đa nền tảng, lưu ảnh/video/thư mục chắc chắn hơn, soạn tin Aa nhiều cấp chuẩn Zalo, tìm kiếm và thông báo thông minh hơn, cùng nhiều bản vá ổn định cho cả Linux, Windows và macOS.

### Tính năng mới & Cải tiến

- **Khoá ứng dụng đa nền tảng (App Lock):** đặt mã PIN/passcode riêng (băm Argon2id), khoá nhanh bằng `Ctrl+L` / `Cmd+L`, tự khoá khi nhàn rỗi hoặc thu gọn; mở khoá bằng xác thực hệ điều hành (Windows Hello, Touch ID/mật khẩu trên macOS, Polkit trên Linux); ẩn nội dung thông báo desktop khi đang khoá; màn khoá giao diện thẻ kính tối giản với keypad 3×4.
- **Lưu media linh hoạt (#82, #83, #93, #95, #107):** "Lưu tất cả (N)" gom cả cụm ảnh/video vào thư mục riêng trong Downloads và tự mở thư mục; chuột phải từng ảnh trong album để lưu riêng; ghi nhớ trạng thái "đã lưu / Mở thư mục" theo tài khoản; Windows Save As giữ đúng phần mở rộng.
- **Soạn tin Aa nâng cao (#0099, #107):** tin dài hơn 2000 UTF-16 tự tách chuỗi tin nối tiếp giữ định dạng/mention; danh sách bullet/numbered đa cấp với `Tab`/`Shift+Tab`, `Shift+Enter` nối list cùng cấp.
- **Video lỗi & tải lại (#84, #0104, #0110):** báo rõ khi video hỏng/EOF 0 frame, tự dọn cache rác, bổ sung nút "Tải lại" và không phát nền nếu lightbox đã đóng.
- **Sidebar & tìm kiếm (#98, #92, #68, #76):** badge `@` cho hội thoại có mention chưa đọc; tìm kiếm ưu tiên người và nhóm khớp tên theo hoạt động gần nhất; double-click cuộn mượt lên đầu danh sách.
- **Khay hệ thống & cửa sổ (#59, #47, #88, #90):** tuỳ chọn khởi động thu nhỏ xuống khay, bấm icon khay để mở/ẩn cửa sổ chat, đồng bộ kích thước icon tray/taskbar/Dock theo từng OS và DPI.
- **Đăng nhập QR & phiên (#79, #57, #85):** QR xoay tự cập nhật, tự tạo phiên mới khi hết hạn, tự đăng xuất về màn QR khi phiên chết; sửa lỗi QR tự refresh liên tục sau khi quét trên Windows.
- **Hiệu năng & ổn định (#75, #77):** tối ưu bảng Storage (giảm lock, bớt syscall NTFS) và Info panel (ảo hoá danh sách thành viên, phân trang, poll off UI thread).
- **Linux & kết nối (#67, #70, #71, #72):** thêm cờ `--lavapipe` cho máy gặp màn hình đen; nút Thử lại khi gửi tin lỗi kết nối trên cả 3 OS; sửa nhảy vị trí cuộn khi đồng bộ; clipboard Linux ưu tiên `wl-copy`/`xclip`/`xsel`.

### Sửa lỗi khác

- Sửa panic khi gửi bullet list, marker list bị gửi literal, đổi cấp list mất thụt lề.
- Sửa lỗi tìm kiếm tự đóng khi di chuột khỏi sidebar; menu chuột phải hết nhấp nháy; sửa thứ tự tin nhắn dài khi gửi và sửa mở nhầm thư mục cha sau khi lưu cụm ảnh.

**Cảm ơn đóng góp của cộng đồng:** @nguyenhuy158, @nqtam6666, @khaivn1996.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.2.0...v1.2.1

---

## [v1.2.0] - 2026-12-13

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 13/12/2026.

Bản cập nhật lớn tập trung vào cá nhân hoá giao diện và trải nghiệm nhắn tin gọn gàng: chế độ ẩn danh sách chat với giọt nước slime 120Hz, hệ thống đổi màu chủ đạo (Primary) kèm bảng chọn màu 2D HSV chuẩn tương phản, gửi thư mục chuẩn Zalo PC, gửi danh thiếp Zalo và hiển thị emoji inline ngay khi soạn tin.

### Tính năng mới & Cải tiến giao diện

- **Chế độ thu gọn danh sách chat với giọt nước slime 120Hz (#31):** ẩn toàn bộ thanh điều hướng và danh sách hội thoại (`Ctrl+B` / `Cmd+B` hoặc bấm giọt nước), hỗ trợ 2 chế độ mở (`Bấm` hoặc `Rê mép trái`), kéo thả đàn hồi dọc viền, xem nhanh tin chưa đọc với stack tối đa 4 thẻ tin có cầu chất lỏng Metaball.
- **Đổi màu chủ đạo (Primary) & Bảng chọn màu 2D HSV (#31):** chọn nhanh 7 bộ màu dựng sẵn hoặc pha màu bất kỳ bằng khung vuông 2D HSV trong Thiết lập → Chung, tự động đổi màu đối lập theo chuẩn tương phản WCAG.
- **Gửi & nhận thư mục chuẩn Zalo PC (#36):** gộp nút đính kèm thành menu `Gửi tệp` / `Gửi thư mục`, đóng gói chuẩn Zalo PC, hiển thị bong bóng thư mục riêng và tự giải nén mở trực tiếp khi bấm.
- **Gửi danh thiếp Zalo ngay trên thanh soạn thảo (#65):** mở danh sách bạn bè theo chữ cái và nhãn phân loại, hỗ trợ `Gửi kèm số điện thoại` và giữ nguyên tên/avatar khi mở trò chuyện từ danh thiếp.
- **Hiển thị emoji Zalo inline khi gõ & giữ định dạng `Aa` (#61, #62, #64):** gõ emoticon/shortcode như `:D`, `:v`, `/-heart` hiển thị icon Zalo ngay trong khung soạn thảo và lưu kiểu chữ `Aa` qua các lần mở lại.
- **Nâng cấp Thùng rác, Danh sách hội thoại & Cảm xúc (#63):** bổ sung thanh cuộn dọc, nút `Dọn sạch` thùng rác và `Xoá hẳn` từng tin có xác nhận 2 bước, popup danh sách người thả cảm xúc khi rê chuột.
- **Hiển thị tin nhắn mã hoá đầu cuối E2EE (#56):** nhận diện và hiển thị khung thông báo có biểu tượng ổ khoá rõ ràng thay vì chuỗi ký tự mã hoá thô.

### Sửa lỗi & Củng cố độ ổn định

- **Tăng tốc gửi nhiều tệp & tối ưu bộ nhớ tải lên:** đệm sự kiện hoàn tất sớm (`file_done`), đọc tệp theo luồng từng khối 2 MB thay vì nạp cả tệp vào RAM.
- **Bảo vệ giải nén thư mục & dữ liệu cục bộ:** chặn zip-bomb, loại symlink và tên tệp dành riêng trên Windows, đồng bộ transaction SQLite (`IMMEDIATE`) cho Thùng rác và đẩy ghi cấu hình/autostart ra luồng nền.
- **An toàn phiên đăng nhập & Kiểm thử đa nền tảng (#55, #58):** cảnh báo khi khôi phục phiên cũ chưa mã hoá, bổ sung bộ test CI tự động trên Linux, Windows và macOS.
- **Sửa lỗi tương tác hàng ngày:** tự cuộn xuống đáy khi gửi tệp, sửa gõ và lọc tiếng Việt có dấu khi tạo nhóm/mời thành viên, gia cố kéo thả giọt nước và chọn màu HSV.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.1.2...v1.2.0

---

## [v1.1.2] - 2026-12-12

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 12/12/2026.

Bản cập nhật tập trung hoàn thiện trải nghiệm hàng ngày trên Linux, Windows và macOS: đại tu bộ giao diện modal/bộ lọc, đồng bộ nhóm và tên gợi nhớ hai chiều theo thời gian thực, khắc phục xem video và gọi video trên macOS, sửa lỗi gõ tiếng Việt X11/Unikey và nâng cấp độ nét ảnh đại diện.

### Tính năng mới & Cải tiến giao diện

- **Tìm tài khoản qua số điện thoại ngay trên Sidebar (#33):** nhập đủ số điện thoại sẽ tự động tra cứu kết quả ngay trên ô tìm kiếm (tôn trọng thiết lập quyền riêng tư của tài khoản Zalo).
- **Bộ lọc Phân loại dạng dropdown nổi:** mở phủ lên danh sách hội thoại không làm đẩy bố cục, tự đổi icon thông minh khi đang lọc và hỗ trợ xoá nhanh bộ lọc.
- **Đại tu bộ Modal & Popup thống nhất:** làm mới giao diện 2 cột cho Tạo nhóm, Mời thành viên, Chuyển tiếp; tách riêng popup Tạo nhắc hẹn & Giao việc đồng bộ với Bình chọn.
- **Hội thoại nhóm chuẩn Zalo:** căn giữa thông báo hệ thống nhóm kèm avatar mini, bổ sung thẻ chào tạo nhóm mới (`Vẫy tay chào` + dải sticker chào), cập nhật sĩ số và thông tin nhóm tức thì.
- **Sửa tên gợi nhớ, tên & mô tả nhóm trực tiếp trên Popup (#32, #51) & Click avatar Sidebar (#52):** sửa inline mượt không nhảy chiều cao, click avatar ở Sidebar mở thẳng hội thoại.
- **Xoá tin ở phía tôi an toàn hơn (Soft-Trash):** lưu sẵn bản sao cục bộ vào Thùng rác để xem lại hoặc khôi phục khi cần; đưa nút `Ẩn tin nhắn` ra menu chính.

### Sửa lỗi & Tối ưu đa nền tảng

- **macOS Video & Gọi video (#35, #37):** đóng gói sẵn FFmpeg 9.1 (ghim phiên bản & SHA-256) trong `Zalux.app`, tự động dự phòng định dạng pixel `avfoundation`, chống treo hình cuộc gọi dài và chặn lưu nhầm trang lỗi CDN thành video hỏng.
- **Tiếng Việt trên Linux X11 & Windows (#12, #42):** khắc phục chữ `đ`/`Đ`/`ă`/`Ă` ở XIM Compound Text, lọc danh sách trực tiếp khi đang gõ dấu IME, giữ chuẩn manifest `asInvoker` + `PerMonitorV2`.
- **Đồng bộ & Đăng nhập QR ổn định hơn (#43, #45):** củng cố luồng cookie QR, lưu và tự giải phóng `syncId` mồ côi, xử lý phân trang queue offline và chống treo chỉ mục FTS5.
- **Tên gợi nhớ, Chuyển tiếp & Avatar sắc nét (#38, #48, #49):** đồng bộ tên gợi nhớ hai chiều từ điện thoại, chuột phải Chuyển tiếp trực tiếp từ ảnh/tệp/link trong khung Thông tin & Lightbox, tải avatar HD 256px và bản gốc trên Lightbox.
- **Cải tiến lõi & Quyền riêng tư (#29, #39):** lưu nháp theo từng hội thoại, ảnh gốc trong tin thu hồi/trích dẫn, tôn trọng `lockSendMsg` trong nhóm, mở link ngoài không chặn UI Windows.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.1.1...v1.1.2

---

## [v1.1.1] - 2026-12-11

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 11/12/2026.

Bản cập nhật tập trung khắc phục các lỗi trọng yếu từ phản hồi cộng đồng sau `v1.1.0`: đăng nhập QR trên Windows/iOS, phát tin nhắn thoại E2EE + waveform thời gian thực, trạng thái Đã nhận / Đã xem, cuộc gọi âm thanh, hiệu năng sau đồng bộ lớn, ổn định gõ tiếng Việt trên Linux X11 và trải nghiệm thông báo trên macOS.

### Sửa lỗi & Cải tiến nổi bật

- **Phát tin nhắn thoại E2EE & thanh sóng âm thời gian thực (#21, #26):** giải mã tin nhắn thoại AES-256-GCM ở luồng nền, chuyển mã WAV nền qua `ffmpeg` phát mượt trên cả 3 hệ điều hành, hiển thị sóng âm thật và thanh tiến trình chạy mượt.
- **Khắc phục lỗi đăng nhập QR (`getLoginInfo` lỗi 102) (#27):** xử lý đúng payload quét QR từ iOS/Zalo mới và cô lập cookie store riêng cho phiên đăng nhập QR.
- **Hiển thị trạng thái Đã nhận / Đã xem & đồng bộ cảm xúc (#25):** 1 tick = Đã nhận, 2 tick = Đã xem, chuột phải xem chi tiết danh sách; bổ sung tuỳ chọn Cài đặt → Quyền riêng tư → Hiển thị trạng thái "Đã xem" và đồng bộ `clearUnreads`.
- **Khắc phục lỗi gọi điện bên kia không nghe tiếng (#24):** hỗ trợ đầy đủ định dạng mẫu âm thanh `cpal`, tự dự phòng cấu hình thiết bị mặc định và thêm nhánh thu âm dự phòng trên Linux.
- **Khắc phục đơ/lag sau đồng bộ lớn & quyền riêng tư (#18):** chống đóng băng giao diện sau đồng bộ trên Windows; tạo mã QR ngân hàng hoàn toàn offline ngay trong ứng dụng.
- **Khắc phục văng ứng dụng khi gõ tiếng Việt trên Linux X11 (#20, #22).**
- **Hiển thị & tìm kiếm My Documents / Cloud của tôi (#23), chọn văn bản trong tin nhắn có `@mention` (#19) và sửa hộp thoại thông báo macOS (#26).**

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.1.0...v1.1.1

---

## [v1.1.0] - 2026-12-11

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 11/12/2026.

Bản nâng cấp lớn tập trung vào trải nghiệm đa nền tảng Windows · macOS · Linux, tăng tốc đồng bộ tin nhắn, tối ưu RAM/VRAM khi xem ảnh & video, cùng nhiều bản vá bảo mật và đóng góp từ cộng đồng.

### Tính năng mới & Cải tiến UX

- **Windows sẵn sàng gọi & xem video ngay sau khi cài:** đóng gói kèm `ffmpeg.exe` và `ffprobe.exe` (ghim phiên bản & SHA-256) trong cả bộ cài và bản Portable `.zip`.
- **Hỗ trợ `@All` & nâng cấp `@mention` trong nhóm (#14):** popup gợi ý hiển thị `@All` ở đầu danh sách, điều hướng phím đầy đủ và giải mã mention khi đồng bộ Sync2.
- **Chống mở trùng ứng dụng (#9), thông báo Windows chuẩn thương hiệu (#15) & cửa sổ CSD/resize trên Ubuntu/GNOME Wayland (#16).**
- **Font chữ sắc nét & Xem trước thay đổi phiên bản:** tích hợp bộ font OFL (*Inter*, *Be Vietnam Pro*), bổ sung khung *Xem thay đổi phiên bản* ngay trong mục Hệ thống cùng cải tiến macOS (Dock badge, menu chuẩn, CoreText `sbix` emoji).
- **Menu chuột phải & kho ảnh/video đồng nhất:** thống nhất thao tác chuột phải giữa khung chat, Lightbox và kho lưu trữ.

### Tối ưu hiệu năng, Đồng bộ & Bộ nhớ (RAM / VRAM)

- **Tăng tốc đồng bộ tin nhắn:** tải trước song song tối đa 3 lô từ CDN, giải mã protobuf trên luồng nền (`spawn_blocking`), gộp giao dịch lô SQLite và backfill FTS5 nền.
- **Tối ưu RAM sau khi xem ảnh & video:** sửa rò rỉ GPU texture atlas, giới hạn giải mã 720p, chấm dứt `ffmpeg` tức thì, xả RAM/VRAM sau khi đóng Lightbox và giới hạn tổng dung lượng GIF động (≤ 16 MB).

### Sửa lỗi & Bảo mật

- **Sửa lỗi tin nhắn gửi đi không cập nhật ngay / nhảy thứ tự (#11), gọi video đến trên Windows, xem ảnh Cloud và realtime reaction.**
- **Tăng cường bảo mật (#8):** tệp tạm độc quyền `0600`/`0700`, giới hạn stream ảnh/`zinstantData`/HTML depth, khoá `-protocol_whitelist file` cho FFmpeg, dọn sạch dữ liệu tạm khi Đăng xuất + Xoá dữ liệu và ghim commit SHA toàn bộ GitHub Actions.
- **Ghi chú hệ thống (#13):** Windows yêu cầu tối thiểu Windows 10 phiên bản 1903 (build 18362) hoặc Windows 11 x64.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.0.1...v1.1.0

---

## [v1.0.1] - 2026-12-10

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 10/12/2026.

### Sửa lỗi & Cải tiến

- **Khắc phục các vấn đề cộng đồng đầu tiên sau khi ra mắt (#1–#4):** sửa lỗi đăng nhập QR, ổn định luồng đồng bộ tin nhắn, cải thiện chất lượng cuộc gọi, sửa tương tác giao diện và hoàn thiện tương thích trên macOS.
- **Hoàn thiện tài liệu & câu chữ tiếng Việt:** chỉnh sửa câu chữ giao diện và tài liệu giới thiệu cho tự nhiên hơn.

**Full Changelog**: https://github.com/todo-laterx/zalux-r/compare/v1.0.0...v1.0.1

---

## [v1.0.0] - 2026-12-10

Bản phát hành gốc từ dự án Zalux (todo-laterx/zalux-r) · Ngày phát hành gốc: 10/12/2026.

### Cột mốc phát hành đầu tiên

- **Ứng dụng nhắn tin & gọi điện thuần Rust + GPUI đa nền tảng:** biên dịch thẳng xuống DirectX (Windows), Metal (macOS) và Vulkan (Linux) không dùng Electron hay WebView, tối ưu RAM (~270 MB) và tốc độ khung hình 120Hz.
- **Nhắn tin, đồng bộ & media trọn vẹn:** đăng nhập QR, giải mã đồng bộ và sticker thuần Rust không cần WASM, gom cụm ảnh/video hỗ trợ tải và xoá hàng loạt, hiển thị bong bóng cuộc gọi và thẻ OA/ZNS v2.
- **Gọi thoại & gọi video thuần Rust:** hỗ trợ gọi 1:1, họp nhóm và chia sẻ màn hình với âm thanh gốc theo từng hệ điều hành (PipeWire / WASAPI / CoreAudio).
- **Bảo mật dữ liệu tại chỗ & Tự cập nhật:** mã hoá cơ sở dữ liệu bằng SQLCipher AES-256 kết hợp OS Keyring, tìm kiếm ngoại tuyến FTS5 tiếng Việt không dấu, cơ chế tự cập nhật có xác thực SHA-256 + Ed25519 và phát hành mở theo giấy phép GNU GPL v3.0 (`GPL-3.0-only`).

**Full Changelog**: https://github.com/todo-laterx/zalux-r/commits/v1.0.0
