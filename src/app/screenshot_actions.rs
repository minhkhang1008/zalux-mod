//! Điều phối chụp màn hình (Slice S6): yêu cầu chụp, hoàn tất gửi/đính kèm,
//! sao chép, lưu PNG và đóng phiên. Mọi I/O nặng chạy trên `spawn_bg` /
//! `spawn_blocking`, không chặn luồng UI GPUI.

use gpui::{App, AsyncApp, Entity};

use crate::app::{AppEvent, AppStore, chat_actions, spawn_bg};
use crate::i18n::t;
use crate::system::screenshot;

/// Yêu cầu bắt đầu chụp màn hình; no-op khi chưa đăng nhập, đang khoá app,
/// đang chụp hoặc đã có phiên chờ xử lý.
pub fn request_screenshot(store: Entity<AppStore>, exclude_zalux: bool, cx: &mut App) {
    {
        let s = store.read(cx);
        if !s.logged_in
            || s.app_lock.locked()
            || s.screenshot_capturing
            || s.screenshot_session.is_some()
        {
            return;
        }
    }
    store.update(cx, |_, cx| {
        cx.emit(AppEvent::StartScreenshotCapture { exclude_zalux });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreenshotDelivery {
    Discard,
    SendNow,
    AttachDraft,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_screenshot_delivery(
    logged_in: bool,
    locked: bool,
    current_session_gen: u64,
    expected_session_gen: u64,
    send_immediately: bool,
    active_thread_id: Option<&str>,
    target_thread_id: Option<&str>,
    active_group_send_locked: bool,
) -> ScreenshotDelivery {
    if !logged_in || locked || current_session_gen != expected_session_gen {
        return ScreenshotDelivery::Discard;
    }
    let active_nonempty = active_thread_id.is_some_and(|t| !t.trim().is_empty());
    if send_immediately
        && active_nonempty
        && !active_group_send_locked
        && target_thread_id.is_none_or(|t| active_thread_id == Some(t))
    {
        ScreenshotDelivery::SendNow
    } else {
        ScreenshotDelivery::AttachDraft
    }
}

/// Ghi PNG ảnh chụp ra đĩa rồi gửi ngay (`send_immediately` + có hội thoại mở,
/// không bị khoá gửi nhóm) hoặc đính kèm vào khung soạn tin hiện tại.
pub fn complete_screenshot_send_or_attach(
    store: Entity<AppStore>,
    rgba: image::RgbaImage,
    send_immediately: bool,
    expected_session_gen: u64,
    target_thread_id: Option<String>,
    cx: &mut App,
) {
    let store_bg = store.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let write_result = spawn_bg(async move {
            tokio::task::spawn_blocking(move || screenshot::write_rgba_to_temp_png(&rgba)).await
        })
        .await;
        let path = match write_result {
            Ok(Ok(Ok(path))) => path,
            Ok(Ok(Err(err))) => {
                store_bg.update(cx, |s, cx| {
                    let lang = s.lang();
                    s.show_toast(
                        if lang.is_en() {
                            format!("Could not save screenshot: {err}")
                        } else {
                            format!("Không lưu được ảnh chụp màn hình: {err}")
                        },
                        true,
                        cx,
                    );
                });
                return;
            }
            Ok(Err(join_err)) => {
                store_bg.update(cx, |s, cx| {
                    let lang = s.lang();
                    s.show_toast(
                        if lang.is_en() {
                            format!("Could not save screenshot: {join_err}")
                        } else {
                            format!("Không lưu được ảnh chụp màn hình: {join_err}")
                        },
                        true,
                        cx,
                    );
                });
                return;
            }
            Err(_) => {
                store_bg.update(cx, |s, cx| {
                    let lang = s.lang();
                    s.show_toast(
                        t(
                            lang,
                            "Tác vụ lưu ảnh chụp bị huỷ.",
                            "Screenshot save task was cancelled.",
                        ),
                        true,
                        cx,
                    );
                });
                return;
            }
        };
        let path_str = path.to_string_lossy().into_owned();
        let target_for_decision = target_thread_id.clone();
        let discarded = cx.update(|cx| {
            let delivery = {
                let s = store_bg.read(cx);
                resolve_screenshot_delivery(
                    s.logged_in,
                    s.app_lock.locked(),
                    s.session_gen,
                    expected_session_gen,
                    send_immediately,
                    s.active.as_deref(),
                    target_for_decision.as_deref(),
                    s.is_active_group_send_locked(),
                )
            };
            match delivery {
                ScreenshotDelivery::Discard => true,
                ScreenshotDelivery::SendNow => {
                    chat_actions::send_files_now(store_bg.clone(), vec![path_str], cx);
                    false
                }
                ScreenshotDelivery::AttachDraft => {
                    chat_actions::queue_pending_files(store_bg.clone(), vec![path_str], cx);
                    store_bg.update(cx, |_, cx| {
                        cx.emit(AppEvent::FocusComposer);
                    });
                    false
                }
            }
        });
        if discarded {
            let discard_path = path.clone();
            let _ = spawn_bg(async move {
                tokio::task::spawn_blocking(move || {
                    let _ = std::fs::remove_file(&discard_path);
                })
                .await
            })
            .await;
        }
    })
    .detach();
}

/// Sao chép ảnh chụp vào clipboard hệ thống trên nền, báo toast kết quả.
pub fn copy_screenshot_to_clipboard(
    store: Entity<AppStore>,
    rgba: image::RgbaImage,
    cx: &mut App,
) {
    let store_bg = store.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = spawn_bg(async move {
            tokio::task::spawn_blocking(move || screenshot::copy_rgba_to_clipboard(&rgba)).await
        })
        .await;
        let (msg, is_error) = match result {
            Ok(Ok(Ok(()))) => (
                (
                    "Đã sao chép ảnh chụp vào bộ nhớ tạm",
                    "Screenshot copied to clipboard",
                ),
                false,
            ),
            Ok(Ok(Err(err))) => {
                store_bg.update(cx, |s, cx| {
                    let lang = s.lang();
                    s.show_toast(
                        if lang.is_en() {
                            format!("Could not copy screenshot: {err}")
                        } else {
                            format!("Không sao chép được ảnh chụp: {err}")
                        },
                        true,
                        cx,
                    );
                });
                return;
            }
            Ok(Err(join_err)) => {
                store_bg.update(cx, |s, cx| {
                    let lang = s.lang();
                    s.show_toast(
                        if lang.is_en() {
                            format!("Could not copy screenshot: {join_err}")
                        } else {
                            format!("Không sao chép được ảnh chụp: {join_err}")
                        },
                        true,
                        cx,
                    );
                });
                return;
            }
            Err(_) => {
                store_bg.update(cx, |s, cx| {
                    let lang = s.lang();
                    s.show_toast(
                        t(
                            lang,
                            "Tác vụ sao chép ảnh chụp bị huỷ.",
                            "Screenshot copy task was cancelled.",
                        ),
                        true,
                        cx,
                    );
                });
                return;
            }
        };
        let _ = msg;
        store_bg.update(cx, |s, cx| {
            let lang = s.lang();
            s.show_toast(t(lang, msg.0, msg.1), is_error, cx);
        });
    })
    .detach();
}

/// Mở hộp thoại Lưu PNG rồi ghi file tại đường dẫn người dùng chọn.
pub fn save_screenshot_png(store: Entity<AppStore>, rgba: image::RgbaImage, cx: &mut App) {
    let store_bg = store.clone();
    let ts = crate::system::unix_ms();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter("PNG", &["png"])
            .set_file_name(format!("zalux-screenshot-{ts}.png"));
        let Some(file) = dialog.save_file().await else {
            return;
        };
        let path = file.path().to_path_buf();
        let result = spawn_bg(async move {
            tokio::task::spawn_blocking(move || {
                let bytes = screenshot::encode_rgba_png(&rgba)?;
                std::fs::write(&path, bytes).map_err(|e| format!("ghi PNG: {e}"))?;
                Ok::<(), String>(())
            })
            .await
        })
        .await;
        store_bg.update(cx, |s, cx| {
            let lang = s.lang();
            match result {
                Ok(Ok(Ok(()))) => {
                    s.show_toast(
                        t(lang, "Đã lưu ảnh chụp màn hình", "Screenshot saved"),
                        false,
                        cx,
                    );
                }
                Ok(Ok(Err(err))) => {
                    s.show_toast(
                        if lang.is_en() {
                            format!("Could not save screenshot: {err}")
                        } else {
                            format!("Không lưu được ảnh chụp màn hình: {err}")
                        },
                        true,
                        cx,
                    );
                }
                Ok(Err(join_err)) => {
                    s.show_toast(
                        if lang.is_en() {
                            format!("Could not save screenshot: {join_err}")
                        } else {
                            format!("Không lưu được ảnh chụp màn hình: {join_err}")
                        },
                        true,
                        cx,
                    );
                }
                Err(_) => {
                    s.show_toast(
                        t(
                            lang,
                            "Tác vụ lưu ảnh chụp bị huỷ.",
                            "Screenshot save task was cancelled.",
                        ),
                        true,
                        cx,
                    );
                }
            }
        });
    })
    .detach();
}

/// Đóng phiên chụp; LUÔN khôi phục cửa sổ chính nếu phiên chụp ở chế độ ẩn Zalux.
pub fn close_screenshot_session(store: Entity<AppStore>, cx: &mut App) {
    let exclude_zalux = store.update(cx, |s, cx| {
        let exclude_zalux = s
            .screenshot_session
            .take()
            .is_some_and(|sess| sess.exclude_zalux);
        s.screenshot_capturing = false;
        cx.notify();
        exclude_zalux
    });
    if exclude_zalux {
        store.update(cx, |_, cx| {
            cx.emit(AppEvent::FocusMainWindow);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{resolve_screenshot_delivery, ScreenshotDelivery};

    fn resolve(
        logged_in: bool,
        locked: bool,
        current: u64,
        expected: u64,
        send_now: bool,
        active: Option<&str>,
        target: Option<&str>,
        group_locked: bool,
    ) -> ScreenshotDelivery {
        resolve_screenshot_delivery(
            logged_in, locked, current, expected, send_now, active, target, group_locked,
        )
    }

    #[test]
    fn delivery_discards_when_logged_out_locked_or_stale_session() {
        assert_eq!(
            resolve(false, false, 7, 7, true, Some("t1"), Some("t1"), false),
            ScreenshotDelivery::Discard
        );
        assert_eq!(
            resolve(true, true, 7, 7, true, Some("t1"), Some("t1"), false),
            ScreenshotDelivery::Discard
        );
        assert_eq!(
            resolve(true, false, 8, 7, true, Some("t1"), Some("t1"), false),
            ScreenshotDelivery::Discard
        );
        assert_eq!(
            resolve(true, false, 6, 7, false, None, None, false),
            ScreenshotDelivery::Discard
        );
    }

    #[test]
    fn delivery_sends_now_only_on_exact_target_match() {
        // Target khớp hội thoại đang mở.
        assert_eq!(
            resolve(true, false, 7, 7, true, Some("t1"), Some("t1"), false),
            ScreenshotDelivery::SendNow
        );
        // Không có target chốt từ đầu phiên: gửi vào hội thoại đang mở.
        assert_eq!(
            resolve(true, false, 7, 7, true, Some("t1"), None, false),
            ScreenshotDelivery::SendNow
        );
        // Người dùng đã chuyển hội thoại: KHÔNG gửi nhầm, chỉ gắn nháp.
        assert_eq!(
            resolve(true, false, 7, 7, true, Some("t2"), Some("t1"), false),
            ScreenshotDelivery::AttachDraft
        );
    }

    #[test]
    fn delivery_attach_draft_for_all_other_cases() {
        // Không yêu cầu gửi ngay.
        assert_eq!(
            resolve(true, false, 7, 7, false, Some("t1"), Some("t1"), false),
            ScreenshotDelivery::AttachDraft
        );
        // Không có hội thoại đang mở / id rỗng / toàn khoảng trắng.
        assert_eq!(
            resolve(true, false, 7, 7, true, None, None, false),
            ScreenshotDelivery::AttachDraft
        );
        assert_eq!(
            resolve(true, false, 7, 7, true, Some(""), Some(""), false),
            ScreenshotDelivery::AttachDraft
        );
        assert_eq!(
            resolve(true, false, 7, 7, true, Some("  "), None, false),
            ScreenshotDelivery::AttachDraft
        );
        // Nhóm đang khoá gửi.
        assert_eq!(
            resolve(true, false, 7, 7, true, Some("t1"), Some("t1"), true),
            ScreenshotDelivery::AttachDraft
        );
    }
}
