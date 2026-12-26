# Phát hành Zalux Mod

Chỉ phát hành lên `minhkhang1008/zalux-mod`. Kiểm tra URL của `origin`, dùng `gh ... -R minhkhang1008/zalux-mod` hoặc đặt `GH_REPO=minhkhang1008/zalux-mod`. GitHub CLI có thể chọn nhầm upstream của fork.

## Chọn chế độ

Ưu tiên chế độ, phiên bản, nền tảng và giới hạn người dùng nêu rõ. Với “ship it”, xem toàn bộ thay đổi từ bản stable gần nhất, gồm các commit chưa phát hành và phần việc được giao trong working tree.

- Chọn `hotfix` và tăng PATCH khi chỉ sửa lỗi nhỏ, có phạm vi hẹp và tương thích ngược. Ví dụ từ 1.5.0 lên 1.5.1 để sửa lỗi mở thư mục. Kiểm thử, tài liệu và điều chỉnh quy trình phát hành đi kèm không tự biến bản vá thành bản tính năng.
- Chọn `full` khi người dùng nói “phát hành phiên bản mới”, có tính năng mới, cập nhật nền upstream, thay đổi dependency lớn, migration, thay đổi xác thực, bảo mật hoặc nhiều thay đổi khó đánh giá. Tăng MINOR cho tính năng, PATCH cho bản chỉ sửa lỗi, MAJOR khi phá vỡ tương thích. Nếu chỉ phân vân về chế độ, chọn `full`.
- Báo ngắn gọn chế độ, phiên bản và lý do. Không hỏi lại khi phạm vi đã rõ. Không tạo bản trùng khi không có thay đổi cần phát hành. Nếu đã có run hoặc draft cho đúng phiên bản và commit, kiểm tra và tiếp tục từ đó. Dừng nếu trùng phiên bản với nội dung khác hoặc không thể tách công việc không liên quan.

## Chuẩn bị

1. Đối chiếu `git status -sb`, `git fetch origin main --tags`, HEAD, `origin/main`, `gh release list` và các run đang chạy. Không force push hoặc đưa thay đổi ngoài phạm vi vào bản phát hành.
2. Đồng bộ `[package].version` của zalux-r trong Cargo.toml và Cargo.lock, thêm mục `## [vX.Y.Z] - YYYY-MM-DD` trong CHANGELOG.md bằng tiếng Việt. Kiểm tra ghi chú bằng scripts/extract-release-notes.py. Giữ nguyên số phiên bản nền upstream trong README nếu nền không thay đổi.
3. Chạy đủ kiểm tra trong AGENTS.md và .agents/rules/verification.md bằng Rust stable. Xem diff, stage đúng các tệp cần ship, commit và push lên origin/main. Nếu nhánh được bảo vệ, tuân thủ quy trình PR của repo. Xác minh SHA trên main khớp commit cần phát hành.

## Build, ký và công bố

Dùng Cross-Platform Release trên main cho cả hai chế độ để tận dụng cache và kiểm tra bản nháp trước khi công bố. Thay MODE bằng hotfix hoặc full và TAG bằng vX.Y.Z. Chọn đủ năm job cho bản ổn định mặc định.

```sh
gh workflow run release.yml -R minhkhang1008/zalux-mod --ref main \
  -f mode="$MODE" -f draft_release_tag="$TAG" \
  -f build_linux_deb_appimage=true -f build_linux_rpm=true \
  -f build_windows=true -f build_macos_arm64=true -f build_macos_x64=true
```

- Không push tag riêng. Push tag v* kích hoạt một lượt full tự công bố. Nếu chỉ build thử thì bỏ draft_release_tag. Nếu chỉ định một số nền tảng, chỉnh từng cờ và giữ prerelease khi thiếu đích cập nhật. RPM đơn lẻ chỉ hỗ trợ tải artifact.
- Xác định run bằng workflow, sự kiện workflow_dispatch, SHA và phiên bản. Theo dõi run và CI của đúng commit đến khi thành công. Nếu lỗi, đọc log, xử lý nguyên nhân và chạy lại phần cần thiết. Không công bố khi kiểm thử thất bại hoặc SHA không khớp.
- Dùng `gh release view "$TAG" --json targetCommitish,isDraft,isPrerelease,assets,body`. Đối chiếu SHA, ghi chú, gói cài đặt, latest.json, SHA256SUMS.txt và chữ ký của các gói cập nhật. Kiểm tra phiên bản, URL và checksum khớp gói tương ứng. Xem docs/PACKAGING.md. Không xuất khóa bí mật.
- Nếu chỉ yêu cầu draft thì dừng tại bản nháp. Khi người dùng yêu cầu ship bản ổn định và đã kiểm tra xong, chạy `gh release edit "$TAG" --draft=false --latest` với GH_REPO đã đặt. Với bản thử nghiệm, dùng `--draft=false --prerelease --latest=false`. Không chuyển bản thiếu nền tảng cập nhật thành Latest.
- Kiểm tra lại tag trỏ đúng SHA, trạng thái công khai, gói tải và manifest trên GitHub sau khi công bố. Báo link release, chế độ, kết quả và giới hạn còn lại. Không coi việc dispatch hay tạo draft là đã ship.
