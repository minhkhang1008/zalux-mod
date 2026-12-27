# Zalux Mod (`zalux-mod`)

> **Ứng dụng nhắn tin & gọi điện máy tính viết thuần Rust trên GPUI.**  
> Không Electron · Không WebView · Một tệp thực thi gọn nhẹ cho **Windows · macOS · Linux**.

> [!NOTE]
> **Ghi nhận nguồn gốc & Bản quyền:** Đây là bản **fork/mod cộng đồng** của [`@minhkhang1008`](https://github.com/minhkhang1008) phát triển dựa trên mã nguồn gốc [**Zalux (`todo-laterx/zalux-r`)**](https://github.com/todo-laterx/zalux-r) theo giấy phép **GNU GPL v3.0 (`GPL-3.0-only`)**. Đây **không phải** bản phát hành chính thức của dự án Zalux gốc. Theo [TRADEMARK.md](TRADEMARK.md), bản mod đã dùng tên hiển thị **Zalux Mod**, mã định danh `io.github.minhkhang1008.ZaluxMod` và biểu tượng riêng.

[**Dự án gốc (`todo-laterx/zalux-r`)**](https://github.com/todo-laterx/zalux-r) · [**Tải về bản Mod**](https://github.com/minhkhang1008/zalux-mod/releases/latest) · [**Ghi chú phát hành**](https://github.com/minhkhang1008/zalux-mod/releases) · [**Lộ trình (Roadmap)**](ROADMAP.md) · [**Triết lý UI/UX**](docs/DESIGN_PHILOSOPHY.md)

Zalux được xây dựng từ gốc bằng **Rust** và **GPUI** (engine dựng giao diện GPU của Zed), biên dịch thẳng xuống API đồ họa gốc của từng hệ điều hành (**DirectX** trên Windows, **Metal** trên macOS, **Vulkan** trên Linux) để giữ giao diện mượt mà, đầy đủ tính năng làm việc hằng ngày mà không gánh thêm lớp trình duyệt nhúng cồng kềnh.

---

## Điểm mới trên bản Mod (`zalux-mod`)

Bản Mod tích hợp Zalux **`v1.6.0`** với tối đa ba hồ sơ đăng nhập độc lập, tìm kiếm theo loại tin, người gửi và thời gian, mở liên kết mời nhóm, đánh dấu tất cả đã đọc và khởi động thu nhỏ. Bản này cũng cập nhật cách quản lý camera, micrô, chuông chờ, bộ nhớ đệm và cửa sổ xem ảnh.

**Tự tạm dừng media khi có cuộc gọi đến.** Khi cuộc gọi cá nhân hoặc nhóm đổ chuông, Zalux Mod tạm dừng video trong ứng dụng và yêu cầu trình phát hệ thống tạm dừng. Khi bạn từ chối, bỏ lỡ hoặc kết thúc cuộc gọi, ứng dụng chỉ yêu cầu phát tiếp nếu vẫn nhận diện được đúng nội dung đã tạm dừng. YouTube cần được trình duyệt đưa vào bảng điều khiển media của hệ điều hành.

- Trên macOS, cài `media-control` bằng `brew install media-control` và kiểm tra bằng `media-control test`. Ứng dụng tìm công cụ trong `/opt/homebrew/bin` và `/usr/local/bin`.
- Trên Linux, cài `playerctl` để điều khiển các trình phát hỗ trợ MPRIS.
- Trên Windows, ứng dụng dùng phiên media hiện hành của Windows.

### Các tùy chỉnh khác của bản Mod

- **Trợ lý `@AI` trực tiếp trong khung chat:** Gọi `@AI` ngay trong hội thoại kèm bong bóng trả lời riêng (`ai_bubble`), hệ thống công cụ hỗ trợ theo ngữ cảnh (`ai_agent` / `ai_tools`) và tuỳ chỉnh trong Cài đặt.
- **Trích xuất văn bản từ ảnh (OCR) & Lightbox cải tiến:** Nhận diện chữ trực tiếp trên ảnh (`system/ocr`); nhấn `Esc` đóng Lightbox tự động giữ và chuyển nội dung đang gõ về khung soạn tin nhắn.
- **Thông báo nổi *Obsidian Prism HUD* thích ứng màu Avatar:** Xếp chồng tối đa 4 tin nhắn liên tiếp kèm avatar người gửi/nhóm (tự gộp khi có 5+ tin dồn dập trong 3 giây), trích xuất màu chủ đạo từ avatar/logo để nhuộm hiệu ứng kính, viền sáng và thanh đếm ngược 5 giây, tự co chiều cao gọn cho tin 1 dòng / 2 dòng, nổi trên ứng dụng nền (macOS borderless `NSPanel`) mà không kéo cửa sổ chính lên trước, kèm nút *Gửi thử thông báo* trong Cài đặt.
- **Bong bóng Markdown đầy đủ, `@mention` theo con trỏ & trả lời nhanh:** Render Markdown chi tiết trong bong bóng chat (`bubbles/markdown`), menu gợi ý `@mention` bám theo toạ độ con trỏ soạn thảo, **double-click tin nhắn để trả lời nhanh**, **nhấn `Esc` để thoát trả lời kèm tự gỡ `@tag`** và nút xác nhận rõ ràng khi bình chọn Poll.
- **Tạo & gửi nhanh mã chuyển khoản VietQR:** Modal chọn ngân hàng, nhập số tài khoản/số tiền và sinh mã QR chuyển khoản ngay trong hội thoại (`bank_qr` / `send_bank_modal`).
- **Bộ âm báo & nhạc chuông mở rộng:** Thêm âm thông báo và nhạc chuông quen thuộc (macOS Glass, iMessage, iOS Note/Rebound/Tritone, Discord, Telegram, Messenger, Slack, Teams, WhatsApp, Windows 11, FaceTime, Zalo…).
- **Kênh kiểm tra cập nhật tách biệt:** Tự động kiểm tra bản phát hành từ `minhkhang1008/zalux-mod` thay vì ghi đè bằng bản gốc.
- **Quản lý dữ liệu (Cài đặt → Dữ liệu):** Đổi vị trí thư mục lưu trữ dữ liệu an toàn lúc khởi động, xác nhận trước khi đồng bộ lại toàn bộ lịch sử từ điện thoại, và nhập lịch sử/tệp đính kèm cục bộ từ Zalo PC (`transcript.jsonl` / `.zip` / thư mục) — xem [docs/DATA.md](docs/DATA.md).

---

## Tạo nhạc chuông và kết nối tài khoản AI

- Vào **Cài đặt → Âm thanh & Cuộc gọi → Nhạc chuông & Thông báo → Chọn tệp** để mở MP3, WAV PCM hoặc FLAC (tối đa 128 MiB, một hoặc hai kênh). Kéo hai tay nắm trên dạng sóng để chọn điểm đầu và cuối. Kéo phần giữa để di chuyển cả đoạn, hoặc nhấn vào vị trí khác trên dạng sóng để chuyển nhanh. Bạn có thể nhập mốc thời gian theo giây, chỉnh âm lượng và bật hiệu ứng âm thanh lớn dần ở đầu, nhỏ dần ở cuối rồi nghe thử. Nếu để trống mốc cuối, Zalux lấy tối đa 30 giây từ mốc đầu. **Lưu và dùng** tạo bản WAV mới, giữ nguyên tệp gốc. Mỗi đoạn dài tối đa 60 giây trong giờ đầu của bản thu.
- Trong **Cài đặt → Hệ thống → @AI → API / Local**, chọn nhà cung cấp, đặt tên cho kết nối rồi nhập khoá API. Chọn **Lấy danh sách Model** hoặc nhập mã model thủ công, sau đó chọn **Lưu và sử dụng**. Máy chủ cục bộ có thể để trống khoá.
- Chọn **+ Nhà cung cấp** để thêm dịch vụ khác. Để dùng hai khoá của cùng nhà cung cấp, chọn model của kết nối đó rồi bấm **+ Khoá API** và đặt tên khác, chẳng hạn *Cá nhân* và *Công việc*. Mỗi kết nối có danh sách model riêng. Tìm và chọn model để chuyển cả nhà cung cấp lẫn khoá. Khi gõ `@AI`, bấm tên model trong ô soạn tin để mở lại bộ chọn. Kiểm tra kết nối không thay đổi lựa chọn hiện tại.
- Vào **Cài đặt → Hệ thống → @AI → Tiếp tục với ChatGPT**. Hoàn tất đăng nhập và cấp quyền trong trình duyệt mặc định, sau đó quay lại Zalux. Tài khoản phải đủ điều kiện [dùng gói ChatGPT trong ứng dụng](https://developers.openai.com/siwc/token-sharing-open-source/sign-in). Không cần cài Codex CLI.
- **Google Gemini** xuất hiện khi bản dựng có mã ứng dụng Google OAuth. Chế độ này sử dụng hạn mức dự án Gemini API. Nếu bản dựng chưa hỗ trợ đăng nhập Google, bạn vẫn có thể chọn Gemini và nhập khoá API.
- Khi đăng nhập qua trình duyệt, Zalux mã hoá thông tin phiên bằng kho khoá hệ điều hành và gọi trực tiếp API của nhà cung cấp. Chọn **Đăng xuất** để thu hồi phiên. **Đổi kết nối → API / Local** chỉ đổi chế độ, vẫn giữ thông tin đăng nhập.
- Chế độ tài khoản mặc định tắt. Khi dùng ChatGPT qua trình duyệt, `@AI` hỗ trợ đọc tệp, ảnh, tin nhắn được trích dẫn và tra cứu hội thoại như chế độ API / Local. Câu hỏi, ngữ cảnh, nội dung tệp và kết quả tra cứu có thể được gửi đến OpenAI. Bạn có thể tắt tìm kiếm web và tìm chéo hội thoại trong phần quyền truy cập. Hội thoại ẩn hoặc có mã PIN luôn bị chặn. Gemini chỉ nhận câu hỏi và văn bản được trích dẫn.
- Nếu trình duyệt báo `3p_login_workspace_scope_denied`, quay lại Zalux và huỷ lần đăng nhập đang chờ. Chọn **Đổi kết nối → Tài khoản ChatGPT khác** để đăng ký tài khoản mới, hoặc chọn đúng tài khoản đã lưu. Nếu không gian làm việc giới hạn quyền truy cập, hãy liên hệ quản trị viên.
- [Codex CLI](https://developers.openai.com/codex/cli/) là lựa chọn bổ sung nếu đã cài trên máy. Zalux kiểm tra phiên riêng bằng `codex login status` sau khi đăng nhập và khi mở lại mục @AI. Mặc định, CLI chỉ nhận câu hỏi và tin trích dẫn. Để dùng `@AI tóm tắt cuộc trò chuyện`, bật **Gửi 20 tin nhắn gần nhất** trong cài đặt @AI. Khi bật, mỗi câu hỏi gửi kèm tối đa 20 tin gần nhất của hội thoại đang mở. CLI có thể lưu lịch sử riêng và dùng hơn 70 MB RAM khi chạy.
- Zalux đã gỡ Gemini CLI sau khi [Google ngừng hỗ trợ đăng nhập cho người dùng cá nhân](https://developers.google.com/gemini-code-assist/docs/deprecations/code-assist-individuals). Nếu từng chọn Gemini CLI, hãy chọn lại nhà cung cấp trước khi bật @AI.

**Cấu hình Google cho người phát hành.** Bật [Gemini API và đăng ký OAuth](https://ai.google.dev/gemini-api/docs/oauth) loại Desktop app. Đặt `ZALUX_GOOGLE_DESKTOP_CLIENT_ID` khi biên dịch hoặc trong GitHub Actions Variables của repo. Có thể đặt thêm `ZALUX_GOOGLE_QUOTA_PROJECT` nếu dự án yêu cầu. Nếu cấu hình Google đòi hỏi client secret khi đổi mã, tiến trình Zalux cần nhận `ZALUX_GOOGLE_DESKTOP_CLIENT_SECRET` lúc chạy. Không đưa bí mật vào mã nguồn hoặc gói cài đặt. Kiểm thử quyền truy cập và hạn mức của dự án trước khi phát hành.

### Dùng @AI miễn phí trong Zalux Mod

Mở **Cài đặt → Hệ thống → @AI**, bật trợ lý và chọn **Đổi kết nối → API / Local** nếu đang ở chế độ tài khoản. Chọn **+ Nhà cung cấp** để thêm kết nối mới mà không ảnh hưởng các khoá đã lưu.

**Z.ai · Flash miễn phí** phù hợp khi máy ít RAM. Bạn cần sao chép khoá một lần.

1. Chọn **Z.ai · Flash miễn phí**. Zalux điền sẵn địa chỉ và model `glm-4.7-flash`.
2. Nhấn [Tạo khoá Z.ai](https://z.ai/manage-apikey/apikey-list) để mở trình duyệt. Đăng ký hoặc đăng nhập, tạo **Standard API Key** và sao chép khoá. Giữ kín khoá, đừng dán vào hội thoại.
3. Quay lại Zalux, dán vào **API Key**, nhấn **Kiểm tra kết nối** rồi **Lưu và sử dụng**. Nếu model đầu tiên không khả dụng, thử `glm-4.5-flash`. Khi gặp lỗi 429, chờ rồi thử lại.
4. Trong ô soạn tin, thử `@AI Viết lời chúc sinh nhật ngắn gọn`.

Z.ai có thể nhận câu hỏi, ngữ cảnh, tệp và kết quả tra cứu của trợ lý. Tránh gửi dữ liệu riêng tư. Xem [hướng dẫn tạo khoá](https://docs.z.ai/guides/overview/quick-start), [điều khoản](https://docs.z.ai/legal-agreement/terms-of-use) và [bảng giá](https://docs.z.ai/guides/overview/pricing). Hạn mức và giá có thể thay đổi. FlashX có tính phí.

**LM Studio** chạy trên máy, không cần tài khoản đám mây hay trả phí theo lượt gọi.

1. Cài [LM Studio](https://lmstudio.ai/), tải và nạp một model nhỏ phù hợp với RAM của máy. Mở [Developer → Start Server](https://lmstudio.ai/docs/developer/core/server), giữ máy chủ ở localhost.
2. Trong Zalux chọn **LM Studio**. Để trống **API Key** nếu máy chủ không yêu cầu xác thực. Nhấn **Lấy danh sách Model**, chọn model đã nạp, **Kiểm tra kết nối** rồi **Lưu và sử dụng**.
3. Khi dùng xong, dỡ model hoặc thoát LM Studio để giải phóng RAM. Zalux không tự chạy LM Studio.


## Điểm nổi bật

- **Nhẹ gánh tài nguyên, giao diện tinh gọn 120Hz:** Khoảng **~270 MB RAM** ngay cả với kho lịch sử & media lớn (nhẹ hơn ~6× so với mức 1.5–1.8 GB ở app Electron), hỗ trợ theme **Sáng**, **Tối**, **Theo hệ thống**, **đổi màu chủ đạo (Primary)** toàn ứng dụng, tay nắm thu gọn Sidebar dạng **giọt nước Slime hữu cơ** kèm bong bóng xem nhanh tin chưa đọc.
- **Nghe gọi đầy đủ 1:1 & họp nhóm:** Engine gọi thoại/video viết thuần Rust (Opus, H.264, SRTP/Zavi SFU) hỗ trợ gọi 1:1, họp nhóm, **chia sẻ màn hình**, âm thanh trực tiếp qua hệ thống (PipeWire / WASAPI / CoreAudio) và khung trả lời nhanh ngay khi từ chối cuộc gọi.
- **Nhắn tin & làm việc trọn vẹn:**
  - Định dạng văn bản phong phú (`Aa` / ZStyle, hỗ trợ **danh sách bullet / đánh số đa cấp** `Tab` / `Shift+Tab`, dán HTML/Markdown giữ định dạng, tách tự động tin nhắn dài vượt giới hạn giao thức).
  - Hiển thị **emoji sprite Zalo inline** ngay khi soạn tin, **badge `@` xanh** khi được nhắc tên ở hội thoại chưa đọc, **bình chọn nhóm (Poll)** có nhân bản nhanh, nhắc hẹn, thẻ OA/ZNS v2 & VietQR.
  - Gom cụm ảnh/video + **Lightbox** toàn màn hình (thu phóng, xoay, dải thumbnail), **lưu từng ảnh riêng hoặc tải cả cụm vào một thư mục** kèm mở nhanh thư mục và nút tải lại khi video lỗi.
- **Bảo mật, khoá ứng dụng & quyền riêng tư tại chỗ:**
  - **Khoá ứng dụng (App Lock)** giao diện *Centered Glass Card* dùng mã PIN 6 số (Argon2id) kết hợp **xác thực hệ điều hành** (Touch ID / Windows Hello / PolicyKit), tự khoá khi nhàn rỗi (`Ctrl+L` / `Cmd+L`) và ẩn nội dung thông báo khi đang khoá.
  - Chặn gửi trạng thái *Đang soạn tin*, *Đã nhận*, *Đã xem*; lưu lại **tin nhắn đã thu hồi** và thùng rác ngay trên thanh điều hướng.
  - Ẩn hội thoại bảo vệ bằng **mã PIN 4 số (Argon2id)**, mở khoá trực tiếp từ ô tìm kiếm.
  - Mã hoá cục bộ bằng **SQLCipher AES-256** kết hợp khoá chủ lưu trong **OS Keyring** (Secret Service / Windows Credential Manager / Apple Keychain), tìm kiếm ngoại tuyến **FTS5 tiếng Việt không dấu < 50 ms**.
- **Bộ tiện ích thực tế & tự cập nhật:**
  - **Quản lý dữ liệu & dung lượng:** Phân tách rõ tệp hội thoại, cache ảnh xem trước và cơ sở dữ liệu tin nhắn; dọn sạch bộ đệm không mất lịch sử.
  - **Quản lý bạn bè & tương tác:** Lọc bạn bè 0 tin nhắn / ít tương tác / theo nhãn để dọn gọn danh bạ.
  - **Đồng bộ lịch sử từ điện thoại:** Quy trình 3 bước rõ ràng, đồng bộ hàng trăm hội thoại trong một phiên.
  - **Tự động cập nhật:** Kiểm tra bản mới từ GitHub Releases ngay trong mục *Hệ thống*, xác thực **SHA-256 + Ed25519** trước khi cài.

> Xem các tính năng đang và sắp phát triển (Chụp màn hình & chỉnh sửa tại chỗ, OCR đa nền tảng, AI Agent Bridge chủ động, Kho Theme nhiều layer, Mini-CRM/Tracking, Đa hồ sơ cô lập…) tại [**ROADMAP.md**](ROADMAP.md).

---

## Tải về đa nền tảng

Tải bản Mod tại [**GitHub Releases (`minhkhang1008/zalux-mod`)**](https://github.com/minhkhang1008/zalux-mod/releases) hoặc xem bản chính thức tại [**`todo-laterx/zalux-r`**](https://github.com/todo-laterx/zalux-r/releases/latest):

| Hệ điều hành | Đồ họa GPU | Gói cài đặt | Tự động cập nhật |
|---|---|---|---|
| **Windows** (10 1903+ / 11 x64) | DirectX GPUI | `Zalux-Mod-Setup-x64.exe` (Cài đặt) · `zalux-mod-windows-x64.zip` (Portable) | Hỗ trợ trực tiếp |
| **macOS** (Apple Silicon & Intel) | Metal GPUI | `Zalux-Mod-macos-arm64.dmg` · `Zalux-Mod-macos-x64.dmg` · `.app.tar.gz` | Hỗ trợ trực tiếp |
| **Linux** (x86_64 · Wayland & X11) | Vulkan GPUI | `Zalux-Mod-*-x86_64.AppImage` · `.deb` (Ubuntu/Debian) · `.rpm` (Fedora) | Hỗ trợ trực tiếp trên `.AppImage` |

> **Linux gặp màn hình đen?** Thoát hẳn Zalux Mod từ khay hệ thống rồi thử `zalux-mod --lavapipe` (với AppImage, thêm `--lavapipe` sau tên tệp). Chế độ này cần Mesa Lavapipe và có thể dùng nhiều CPU hơn. Mở lại như bình thường để dùng GPU. Nếu đã đặt `VK_DRIVER_FILES` hoặc `VK_ICD_FILENAMES`, Zalux Mod giữ cấu hình đó.

> **Lưu ý Windows:** Zalux yêu cầu tối thiểu **Windows 10 phiên bản 1903 (build 18362)** trở lên (hoặc Windows 11 x64) do GPUI sử dụng API DPI `GetSystemMetricsForDpi` (từ Windows 10 1607) và thư viện ICU tích hợp sẵn của hệ điều hành (từ 1903). Các bản đời cũ hơn như Windows 10 LTSC 2015 (1507) hiện chưa được hỗ trợ.

---

## Cấu trúc dự án

```text
src/                       Giao diện GPUI, AppStore, tích hợp hệ thống & auto-updater
  src/main.rs              Khởi chạy GPUI + Tokio, quản lý cửa sổ chính & cửa sổ gọi
  src/app/                 AppStore, event pump realtime, actions (chat/social/media/call/updater)
  src/ui/                  Thành phần giao diện thuần GPUI (rail, sidebar, chat, composer, settings…)
  src/system/              System tray, dock badge, thông báo, âm thanh, window_state, updater
crates/
  crates/zalo-core/        Giao thức lõi: login QR, mã hóa, HTTP envelope, WS, sync-v2, call
  crates/zalo-app/         AppCore, SQLCipher + FTS5, realtime, sync, call 1:1 & nhóm, media
  crates/zalo-media/       Codec & thiết bị âm thanh/hình ảnh (Opus, H.264, PipeWire/cpal)
scripts/                   Đóng gói Linux (.AppImage/.deb/.rpm) & sinh latest.json có ký Ed25519
docs/                      Triết lý UI/UX (DESIGN_PHILOSOPHY.md), đóng gói (PACKAGING.md) & trang giới thiệu (site/)
ROADMAP.md                 Lộ trình các tính năng dự kiến & hướng kiến trúc chung
```

Tất cả crate nằm trọn trong workspace này, không phụ thuộc kho mã ngoài.

---

## Tự biên dịch & kiểm thử

```bash
# Chạy chế độ phát triển
cargo run

# Kiểm tra biên dịch, clippy và toàn bộ unit test
cargo check
cargo test
cargo test -p zalo-app
cargo clippy --bin zalux-r -- -D clippy::correctness -D clippy::let_underscore_future
```

Xem chi tiết thư viện hệ thống và cách đóng gói từng nền tảng tại [docs/PACKAGING.md](docs/PACKAGING.md).

---

## Phát hành & Tự cập nhật (Auto-Update)

Khi push tag `v*` (ví dụ `v1.0.0`), workflow [.github/workflows/release.yml](.github/workflows/release.yml) tự động biên dịch cho Linux, Windows và macOS, sinh `latest.json` + `SHA256SUMS.txt` qua [scripts/generate-latest-json.py](scripts/generate-latest-json.py) và xuất bản GitHub Release.

Để bật xác thực chữ ký số **Ed25519**, cấu hình 2 GitHub Secrets trong repo:
- `UPDATER_SIGNING_KEY`: khóa bí mật Ed25519 (seed 32 byte Base64 hoặc PEM) dùng để ký mã SHA-256 trong `latest.json`.
- `UPDATER_PUBLIC_KEY`: khóa công khai Ed25519 (32 byte Base64) được nhúng vào binary qua biến môi trường biên dịch `ZALUX_UPDATER_PUBKEY`.

---

## Giấy phép, Nhãn hiệu & Đóng góp

- **Mã nguồn mở:** Phát hành theo giấy phép **GNU GPL v3.0 (`GPL-3.0-only`)** — xem [LICENSE](LICENSE). Bạn có thể tự do xem mã nguồn, tự biên dịch, kiểm chứng bảo mật và đóng góp; mọi bản phân phối lại có sửa đổi đều phải giữ mở mã nguồn theo cùng giấy phép.
- **Nhãn hiệu:** Tên gọi **"Zalux"** và biểu trưng chính thức được bảo vệ theo [TRADEMARK.md](TRADEMARK.md). Các bản fork công khai có thay đổi hành vi cần đổi tên và icon riêng để tránh gây nhầm lẫn.
- **Đóng góp, Lộ trình & Bảo mật:** Xem [ROADMAP.md](ROADMAP.md), [docs/DESIGN_PHILOSOPHY.md](docs/DESIGN_PHILOSOPHY.md), [CONTRIBUTING.md](CONTRIBUTING.md) và [SECURITY.md](SECURITY.md).
- **Quy chuẩn quyền riêng tư & giới hạn nền tảng:** Zalux chỉ hỗ trợ quản lý dữ liệu hợp lệ của chính tài khoản đang đăng nhập. Dự án **không tiếp nhận** mọi yêu cầu vượt quyền riêng tư của người dùng khác (tìm tài khoản đã ẩn thông tin, nhắn tin/kết bạn vượt thiết lập chặn) hoặc vượt giới hạn máy chủ, spam và tự động hóa nuôi tài khoản.

## Miễn trừ trách nhiệm & Lưu ý pháp lý

- **Tính chất dự án:** Zalux là dự án nghiên cứu kỹ thuật mã nguồn mở độc lập, phi lợi nhuận, **không thuộc, không được tài trợ hay liên kết** dưới bất kỳ hình thức nào với Công ty Cổ phần VNG hoặc Zalo. Tên gọi **"Zalo"** là nhãn hiệu đã đăng ký của Công ty Cổ phần VNG và chỉ được nhắc tới nhằm mô tả khả năng tương thích.
- **Rủi ro tài khoản:** Việc sử dụng ứng dụng khách (client) từ bên thứ ba không nằm trong danh sách phần mềm được Zalo phê duyệt chính thức. Dù ứng dụng phục vụ nhắn tin cá nhân thông thường, không can thiệp hạ tầng máy chủ và không hỗ trợ spam hay tự động hóa, việc đăng nhập vẫn tiềm ẩn nguy cơ bị hệ thống tự động của nền tảng hạn chế hoặc khóa tài khoản. **Người dùng tự chịu hoàn toàn trách nhiệm về mọi rủi ro đối với tài khoản của mình.**
- **Bảo mật dữ liệu:** Ứng dụng hoạt động hoàn toàn cục bộ (*local-first*), mã hóa dữ liệu ngay trên máy người dùng; không thu thập, không lưu trữ và không truyền tải thông tin đăng nhập hay nội dung tin nhắn về bất kỳ máy chủ trung gian nào (ngoài kết nối trực tiếp tới máy chủ Zalo, ứng dụng chỉ truy vấn GitHub Releases công khai khi kiểm tra bản cập nhật).
- **Cung cấp nguyên trạng (AS-IS):** Theo Điều 15 và 16 của giấy phép **GNU GPL v3.0**, phần mềm được cung cấp nguyên trạng không kèm bất kỳ cam kết hay bảo đảm nào; tác giả và cộng đồng đóng góp không chịu trách nhiệm pháp lý đối với mọi thiệt hại trực tiếp hoặc gián tiếp phát sinh từ việc sử dụng phần mềm.
