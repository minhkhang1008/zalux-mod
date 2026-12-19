//! Thông báo desktop qua GPUI trên macOS và dịch vụ hệ thống trên nền tảng khác.
//!
//! notify-rust dùng zbus thuần Rust — **không cần libnotify/notify-send** lúc
//! chạy; desktop không có notification server thì `show()` trả Err và bị
//! tự bỏ qua an toàn khi môi trường thiếu notification daemon. Quy tắc hiển thị:
//!
//! - chỉ bắn cho **tin nhắn đến** (`type == message`, không phải tin mình
//!   gửi), khi **cửa sổ không focus**, honour setting `notifications`;
//! - title = sender → thread name → fallback, cắt 80 ký tự;
//!   body = preview có emoji unicode (Zalo `[...]` → 🙂), cắt 140;
//! - **click → `system-event {action:"open-thread", thread_id}`** vào event
//!   pump của App (tương đương `zalo:event:notification-click`);
//! - dedupe tin trùng (15 s), cooldown 3 s/thread, và **gộp burst ≥5 tin**
//!   thành notification tổng hợp "N tin nhắn mới" (tham chiếu không có lớp
//!   này — bổ sung theo yêu cầu chống spam).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::json;

use super::window_state::{self, ShellSettings};
use super::{EventTx, IncomingMessage};

/// Cửa sổ dedupe: trùng ID trong cùng hội thoại (dự phòng bằng nội dung) trong khoảng này → bỏ.
pub const DEDUPE_WINDOW_MS: i64 = 15_000;
/// Thời gian im lặng để bắt đầu chuỗi tin mới.
pub const THREAD_COOLDOWN_MS: i64 = 3_000;
pub const INDIVIDUAL_BURST_ALLOWANCE: u32 = 4;
/// Số tin tích trong cooldown để buộc phát notification tổng hợp.
pub const BURST_LIMIT: u32 = 5;
/// Khoảng tối thiểu giữa 2 notification tổng hợp của cùng thread.
pub const SUMMARY_MIN_INTERVAL_MS: i64 = 20_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationRequest {
    pub title: String,
    pub body: String,
    pub thread_id: String,
    /// ID DBus ổn định (FNV hash thread + ID hoặc nội dung) — server thay notification
    /// cùng id thay vì xếp chồng.
    pub dbus_id: u32,
    /// true = notification tổng hợp "N tin nhắn mới".
    pub is_summary: bool,
}

// ---------------------------------------------------------------------------
// Pure filtering / dedupe — unit-test được, không cần DBus
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct FilterState {
    /// (thread, ID hoặc đầu nội dung) → last ts cho dedupe trùng lặp.
    seen: HashMap<(String, String), i64>,
    thread_last_event: HashMap<String, i64>,
    thread_burst_count: HashMap<String, u32>,
    /// ts gần nhất của notification **tổng hợp** theo thread.
    thread_summary_fire: HashMap<String, i64>,
}

impl FilterState {
    pub fn decide(
        &mut self,
        cfg: &ShellSettings,
        focused: bool,
        msg: &IncomingMessage,
        now_ms: i64,
    ) -> Option<NotificationRequest> {
        if !cfg.notifications || msg.mine || msg.muted || (focused && !cfg.notify_when_focused) {
            return None;
        }
        let body = notification_body(msg);
        if body.is_empty() && msg.thread_name.is_empty() && msg.sender.is_empty() {
            return None;
        }

        let id = msg.msg_id.trim();
        let key = (
            msg.thread_id.clone(),
            if id.is_empty() {
                format!("body:{}", body.chars().take(80).collect::<String>())
            } else {
                format!("id:{id}")
            },
        );
        if let Some(&last) = self.seen.get(&key) {
            if now_ms - last < DEDUPE_WINDOW_MS {
                return None; // bản trùng (double push/retry) — bỏ
            }
        }
        self.seen.insert(key, now_ms);
        // Giới hạn bộ nhớ map: dọn mục quá cũ.
        if self.seen.len() > 512 {
            self.seen
                .retain(|_, ts| now_ms - *ts < DEDUPE_WINDOW_MS * 4);
        }

        let last_ev = self
            .thread_last_event
            .get(&msg.thread_id)
            .copied()
            .unwrap_or(i64::MIN / 2);
        let prev_burst = if now_ms.saturating_sub(last_ev) >= THREAD_COOLDOWN_MS {
            0
        } else {
            self.thread_burst_count
                .get(&msg.thread_id)
                .copied()
                .unwrap_or(0)
        };
        let burst_count = prev_burst + 1;
        self.thread_last_event.insert(msg.thread_id.clone(), now_ms);
        self.thread_burst_count
            .insert(msg.thread_id.clone(), burst_count);
        let lang = crate::i18n::Lang::from_code(&cfg.lang);
        if burst_count <= INDIVIDUAL_BURST_ALLOWANCE {
            let title = notification_title_for(msg, lang);
            let shown_body = if cfg.notify_hide_preview {
                crate::i18n::t(lang, "Bạn có tin nhắn mới", "You have a new message").to_string()
            } else {
                body_or_fallback(&body, lang)
            };
            return Some(NotificationRequest {
                title,
                body: shown_body,
                thread_id: msg.thread_id.clone(),
                dbus_id: dbus_id(&msg.thread_id, if id.is_empty() { &body } else { id }),
                is_summary: false,
            });
        }

        let last_summary = self
            .thread_summary_fire
            .get(&msg.thread_id)
            .copied()
            .unwrap_or(i64::MIN / 2);
        if burst_count >= BURST_LIMIT
            && now_ms.saturating_sub(last_summary) >= SUMMARY_MIN_INTERVAL_MS
        {
            self.thread_summary_fire
                .insert(msg.thread_id.clone(), now_ms);
            let title = notification_title_for(msg, lang);
            let summary_body = if lang.is_en() {
                format!("{burst_count} new messages")
            } else {
                format!("{burst_count} tin nhắn mới")
            };
            return Some(NotificationRequest {
                title,
                body: summary_body,
                thread_id: msg.thread_id.clone(),
                dbus_id: dbus_id(&msg.thread_id, "summary"),
                is_summary: true,
            });
        }
        None
    }
}

fn body_or_fallback(body: &str, lang: crate::i18n::Lang) -> String {
    if body.trim().is_empty() {
        crate::i18n::t(lang, "(tin nhắn mới)", "(new message)").to_string()
    } else {
        body.to_string()
    }
}

fn is_raw_sender_id(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    (t.len() == 32 && t.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
        || (t.len() >= 8 && t.bytes().all(|b| b.is_ascii_digit()))
}

fn notification_title_for(msg: &IncomingMessage, lang: crate::i18n::Lang) -> String {
    let tname = msg.thread_name.trim();
    let sender = msg.sender.trim();
    let src: String = if msg.is_group {
        // Nhóm: tiêu đề LUÔN mang tiền tố [Nhóm]/[Group] + tên nhóm,
        // KHÔNG BAO GIỜ fallback sang tên cá nhân người gửi như chat 1-1.
        if !tname.is_empty() {
            format!("[{}] {}", crate::i18n::t(lang, "Nhóm", "Group"), tname)
        } else {
            crate::i18n::t(lang, "Tin nhắn nhóm mới", "New group message").to_string()
        }
    } else if !sender.is_empty() && !is_raw_sender_id(sender) {
        sender.to_string()
    } else if !tname.is_empty() {
        tname.to_string()
    } else {
        crate::i18n::t(lang, "Tin nhắn mới", "New message").to_string()
    };
    src.chars().take(80).collect()
}

/// title = tên nhóm (nếu là nhóm) hoặc tên người gửi/hội thoại (1-1); cắt 80.
pub fn notification_title(msg: &IncomingMessage) -> String {
    notification_title_for(msg, crate::i18n::current())
}

/// body = preview đã map emoji (nhóm thêm tiền tố `"{Người gửi}: "`), cắt 140.
pub fn notification_body(msg: &IncomingMessage) -> String {
    let mapped = emoji_preview(&msg.text);
    let trimmed = mapped.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let full = if msg.is_group {
        let sender = msg.sender.trim();
        if !sender.is_empty() && !is_raw_sender_id(sender) {
            format!("{sender}: {trimmed}")
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };
    let mut out: String = full.chars().take(140).collect();
    if full.chars().count() > 140 {
        out.push('…');
    }
    out
}

fn dbus_id(thread_id: &str, body: &str) -> u32 {
    fn fnv(s: &str) -> u32 {
        let mut h: u32 = 0x811C_9DC5;
        for b in s.as_bytes() {
            h ^= *b as u32;
            h = h.wrapping_mul(0x0100_0193);
        }
        h
    }
    let id = fnv(thread_id) ^ fnv(body).rotate_left(7);
    if id == 0 {
        1 // id 0 = "auto-assign" phía server, tránh
    } else {
        id
    }
}

/// Map mã smiley Zalo `[...]` sang emoji unicode cho preview notification.
/// Token `[...]` **lạ được giữ nguyên** (nhiều label media của
/// `api::preview_text` như "[Sticker]", "[Ảnh]" mang nghĩa, không phải
/// emoji). Bảng cố ý nhỏ, dẫn xuất từ bộ emoji chuẩn Unicode — không chứa
/// asset độc quyền Zalo.
pub fn emoji_preview(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let (before, tail) = rest.split_at(open);
        out.push_str(before);
        let Some(close) = tail[1..].find(']') else {
            out.push_str(tail);
            return finish(out);
        };
        let code = &tail[1..close + 1];
        match lookup_emoji(code) {
            Some(emoji) => out.push_str(emoji),
            None => out.push_str(&tail[..close + 2]), // giữ nguyên "[code]"
        }
        rest = &tail[close + 2..];
    }
    out.push_str(rest);
    finish(out)
}

fn finish(s: String) -> String {
    // collapse khoảng trắng thừa do token bị gỡ
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        let space = ch.is_whitespace();
        if space && last_space {
            continue;
        }
        last_space = space;
        if space {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn lookup_emoji(code: &str) -> Option<&'static str> {
    EMOJI_MAP.iter().find(|(c, _)| *c == code).map(|(_, e)| *e)
}

/// Bảng `[code]` Zalo → unicode emoji (tên code hay gặp trong chat text;
/// không map được thì token bị gỡ khỏi preview).
pub const EMOJI_MAP: &[(&str, &str)] = &[
    ("smiley", "🙂"),
    ("cheeky", "😳"),
    ("pioneer", "😆"),
    ("laugh", "😄"),
    ("wink", "😉"),
    ("love", "😍"),
    ("kiss", "😘"),
    ("careless", "😌"),
    ("heart", "❤️"),
    ("broken", "💔"),
    ("anger", "😠"),
    ("sad", "😢"),
    ("sweat", "😓"),
    ("cry", "😭"),
    ("shy", "☺️"),
    ("sleepy", "😪"),
    ("shame", "😊"),
    ("tell", "🤭"),
    ("face", "😌"),
    ("gripe", "😑"),
    ("kms", "😂"),
    ("lol", "🤣"),
    ("hi", "👋"),
    ("notme", "🙅"),
    ("ok", "👌"),
    ("no", "👎"),
    ("yes", "👍"),
    ("thumbup", "👍"),
    ("heart_eyes", "😍"),
    ("clap", "👏"),
    ("rose", "🌹"),
    ("fire", "🔥"),
    ("star", "⭐"),
    ("cake", "🎂"),
    ("coffee", "☕"),
    ("beer", "🍺"),
    ("sbs", "🤐"),
    ("groggy", "😵"),
    ("think", "🤔"),
    ("boom", "💥"),
    ("batteries", "🔋"),
    ("silicon", "😬"),
    ("hug", "🤗"),
    ("muscle", "💪"),
    ("pray", "🙏"),
];

// ---------------------------------------------------------------------------
// State + backend (DBus)
// ---------------------------------------------------------------------------

static STATE: OnceLock<Mutex<FilterState>> = OnceLock::new();
static SINK: OnceLock<Mutex<Option<EventTx>>> = OnceLock::new();
static LAST_SOUND_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
const SOUND_DEBOUNCE_MS: i64 = 600;

fn state() -> &'static Mutex<FilterState> {
    STATE.get_or_init(|| Mutex::new(FilterState::default()))
}

fn should_play_incoming_sound(cfg: &ShellSettings, msg: &IncomingMessage, now: i64) -> bool {
    if !cfg.sound || msg.mine || msg.muted {
        return false;
    }
    // Đang trò chuyện ngay trong hội thoại này thì không kêu (trừ khi bật
    // thông báo cả khi cửa sổ đang focus) — #123.
    if msg.active_thread && !cfg.notify_when_focused {
        return false;
    }
    let prev = LAST_SOUND_MS.load(std::sync::atomic::Ordering::Relaxed);
    if prev > 0 && now.saturating_sub(prev) < SOUND_DEBOUNCE_MS {
        return false;
    }
    LAST_SOUND_MS.store(now, std::sync::atomic::Ordering::Relaxed);
    true
}

pub(super) fn set_event_tx(tx: EventTx) {
    if let Ok(mut s) = SINK.get_or_init(|| Mutex::new(None)).lock() {
        *s = Some(tx);
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Điểm gọi từ App khi có `chat-event` type=message. Non-blocking: filter
/// chạy tại chỗ (mutex ngắn), DBus round-trip đẩy sang thread phụ để không
/// nghẽn event pump.
///
/// Âm báo tin nhắn đến: khi bật âm thanh và hội thoại không tắt thông báo, tin nhắn mới
/// phát tiếng (debounce 600ms chống dội) — trừ tin thuộc đúng hội thoại đang mở trên cửa sổ
/// chính khi chưa bật `notify_when_focused` (#123). Popup desktop tuân thủ `notifications`
/// & `notify_when_focused` theo trạng thái focus cửa sổ như trước.
pub fn notify_incoming(msg: IncomingMessage) {
    let focused = super::tray::window_focused();
    let cfg = window_state::settings();
    let now = now_ms();
    if should_play_incoming_sound(&cfg, &msg, now) {
        super::sound::play_notification_sound();
    }
    let req = {
        let Ok(mut st) = state().lock() else {
            return;
        };
        st.decide(&cfg, focused, &msg, now)
    };
    let Some(req) = req else { return };
    #[cfg(target_os = "macos")]
    emit_desktop_toast(&req, &msg);
    #[cfg(not(target_os = "macos"))]
    std::thread::spawn(move || show(&req));
}

/// Phát một notification hệ thống + nối callback click → `system-event`.
/// Linux dùng DBus (`zbus` thuần Rust).
#[cfg(target_os = "linux")]
fn show(req: &NotificationRequest) {
    use tracing::debug;
    use notify_rust::{Hint, Notification};

    let open_lbl = crate::i18n::tr("Mở hội thoại", "Open chat");
    let mut n = Notification::new();
    n.appname("Zalux Mod")
        .summary(&req.title)
        .body(&req.body)
        .hint(Hint::Category("im.received".to_string()))
        .hint(Hint::DesktopEntry("zalux-mod".to_string()))
        .id(req.dbus_id)
        // Đăng ký cả "default" (click trực tiếp vào body notification) và "open-thread"
        // (nút hành động) để bấm bất kỳ đâu cũng mở hội thoại và nổi Zalux Mod lên trước.
        .action("default", open_lbl)
        .action("open-thread", open_lbl);

    let thread_id = req.thread_id.clone();
    match n.show() {
        Ok(handle) => {
            handle.wait_for_action(move |action: &str| {
                // "default"/"open-thread" = người dùng click; "__closed" bỏ.
                if action == "__closed" {
                    return;
                }
                // Qua poller main thread: raise window trước rồi mới bật
                // event (fallback emit thẳng khi shell không khả dụng).
                super::tray::request_open_thread(thread_id);
            });
        }
        Err(e) => debug!("[shell] notification DBus lỗi ({e:?}) — bỏ qua"),
    }
}

/// AppUserModelID cố định của Zalux Mod trên Windows (dùng chung cho HKCU registry,
/// shortcut Start Menu Inno Setup và Windows Toast notifications).
#[cfg(target_os = "windows")]
pub const WINDOWS_AUMID: &str = "io.github.minhkhang1008.ZaluxMod";

/// Đăng ký AppUserModelID trong HKCU (`Software\Classes\AppUserModelId\io.github.minhkhang1008.ZaluxMod`)
/// với `DisplayName = "Zalux Mod"` + `IconUri` trỏ tới `zalux.png` và gọi
/// `SetCurrentProcessExplicitAppUserModelID`. Không cần quyền quản trị, hoạt động cho cả
/// bản cài đặt Setup lẫn bản Portable `.zip`.
#[cfg(target_os = "windows")]
pub fn ensure_windows_aumid_registered() {
    use std::ptr;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let data_dir = super::window_state::shell_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let icon_path = data_dir.join("zalux-mod.png");
    let icon_bytes = include_bytes!("../../assets/zalux.png");
    if std::fs::read(&icon_path).ok().as_deref() != Some(icon_bytes.as_slice()) {
        let _ = std::fs::write(&icon_path, icon_bytes);
    }

    let subkey = to_wide(&format!(
        "Software\\Classes\\AppUserModelId\\{WINDOWS_AUMID}"
    ));
    let mut hkey: HKEY = ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_WRITE,
            ptr::null(),
            &mut hkey,
            ptr::null_mut(),
        )
    };
    if rc == 0 && !hkey.is_null() {
        let set_sz = |name: &str, val: &str| {
            let wn = to_wide(name);
            let wv = to_wide(val);
            unsafe {
                let _ = RegSetValueExW(
                    hkey,
                    wn.as_ptr(),
                    0,
                    REG_SZ,
                    wv.as_ptr() as *const u8,
                    (wv.len() * std::mem::size_of::<u16>()) as u32,
                );
            }
        };
        set_sz("DisplayName", "Zalux Mod");
        if let Some(icon_str) = icon_path.to_str() {
            set_sz("IconUri", icon_str);
        }
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }

    let aumid_w = to_wide(WINDOWS_AUMID);
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(aumid_w.as_ptr());
    }
}

#[cfg(not(target_os = "windows"))]
pub fn ensure_windows_aumid_registered() {}

#[cfg(target_os = "windows")]
fn show(req: &NotificationRequest) {
    use notify_rust::{Notification, NotificationResponse};
    use tracing::debug;

    let mut n = Notification::new();
    n.app_id(WINDOWS_AUMID)
        .appname("Zalux Mod")
        .summary(&req.title)
        .body(&req.body);

    let thread_id = req.thread_id.clone();
    match n.show() {
        Ok(handle) => {
            let _ = handle.wait_for_response(move |resp: &NotificationResponse| match resp {
                NotificationResponse::Default | NotificationResponse::Action(_) => {
                    super::tray::request_open_thread(thread_id.clone());
                }
                _ => {}
            });
        }
        Err(e) => debug!("[shell] Windows toast lỗi ({e:?}) — bỏ qua"),
    }
}

pub fn init_desktop_notifications() {
    #[cfg(target_os = "macos")]
    {
        mac::install();
        if window_state::settings().notifications {
            request_notification_permission_if_needed();
        }
    }
}

/// Gọi sau khi `NSApplication` / vòng lặp GPUI đã khởi động trên luồng chính để chắc chắn
/// delegate & quyền `UNUserNotificationCenter` được gắn đúng vào tiến trình đang chạy.
pub fn on_app_launched() {
    #[cfg(target_os = "macos")]
    init_desktop_notifications();
}

pub fn request_notification_permission_if_needed() {
    #[cfg(target_os = "macos")]
    mac::request_permission();
}

/// Định dạng ID cũ của thông báo macOS, giữ cho kiểm thử hồi quy.
#[cfg(test)]
fn unique_message_identifier(thread_id: &str, ts_ms: i64, seq: u64) -> String {
    format!("zalux-msg-{thread_id}-{ts_ms}-{seq}")
}

/// Kết quả kiểm tra, gửi thử và tự sửa lỗi thông báo desktop.
#[derive(Clone, Debug)]
pub struct NotificationDiagReport {
    pub ok: bool,
    pub warning: bool,
    pub summary: String,
    pub settings_patched: bool,
    pub can_open_os_settings: bool,
}

/// Mở trực tiếp mục Cài đặt Thông báo của hệ điều hành cho Zalux Mod.
pub fn open_os_notification_settings() {
    #[cfg(target_os = "macos")]
    {
        let _ = open::that_detached(
            "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=io.github.minhkhang1008.ZaluxMod",
        );
    }
    #[cfg(target_os = "windows")]
    {
        let _ = open::that_detached("ms-settings:notifications");
    }
}

fn reset_filter_and_sound_state() {
    if let Ok(mut st) = state().lock() {
        *st = FilterState::default();
    }
    LAST_SOUND_MS.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Gửi thông báo thử nghiệm, tự bắt lỗi cấu hình / quyền hệ thống và tự khắc phục các lỗi
/// có thể sửa ngay (bật lại cờ thông báo trong app, dọn cooldown/dedupe, gắn lại delegate,
/// tự xin quyền macOS khi trạng thái là `NotDetermined`).
///
/// Chạy trên luồng nền (`spawn_blocking`), không bao giờ chặn luồng UI GPUI.
pub fn test_and_fix_notifications(lang: crate::i18n::Lang) -> NotificationDiagReport {
    use crate::i18n::t;

    reset_filter_and_sound_state();

    let mut cfg = window_state::settings();
    let mut settings_patched = false;
    let mut fixes: Vec<&str> = Vec::new();
    if !cfg.notifications {
        cfg = super::SystemManager::update_shell_settings(json!({ "notifications": true }));
        settings_patched = true;
        fixes.push(t(
            lang,
            "Đã tự bật Thông báo desktop trong Zalux Mod",
            "Auto-enabled Desktop notifications in Zalux Mod",
        ));
    }

    if cfg.sound {
        super::sound::play_notification_sound();
    }

    let title = t(lang, "Zalux Mod · Thông báo thử", "Zalux Mod · Test notification");
    let body = t(
        lang,
        "Thông báo hoạt động bình thường! Bạn sẽ nhận được banner khi có tin nhắn mới.",
        "Desktop notifications are working! You will see banners for new messages.",
    );

    #[cfg(target_os = "macos")]
    {
        let mut native_calls_denied = false;
        if mac::bundled() {
            mac::install();
            if let Some(status) = mac::query_settings() {
                if status.is_not_determined() {
                    mac::request_permission();
                } else if status.is_denied() {
                    native_calls_denied = true;
                }
            }
        }
        if !has_event_sink() {
            return NotificationDiagReport {
                ok: false,
                warning: false,
                summary: t(
                    lang,
                    "Giao diện thông báo chưa sẵn sàng.",
                    "The notification interface is not ready.",
                )
                .into(),
                settings_patched,
                can_open_os_settings: native_calls_denied,
            };
        }
        emit_system_event(json!({
            "action": "desktop-toast", "thread_id": "", "title": title, "body": body, "test": true
        }));
        let mut parts: Vec<String> = Vec::new();
        if !fixes.is_empty() {
            parts.push(fixes.join(" · "));
        }
        parts.push(
            t(
                lang,
                "Đã gửi thông báo thử thành công!",
                "Test notification sent successfully!",
            )
            .to_string(),
        );
        let mut warning = !cfg.notify_when_focused;
        if !cfg.notify_when_focused {
            parts.push(
                t(
                    lang,
                    "Lưu ý: 'Thông báo cả khi đang mở cửa sổ' đang tắt — tin mới chỉ hiện banner khi bạn chuyển sang ứng dụng khác.",
                    "Note: 'Notify while window is focused' is off — banners only appear when Zalux Mod is in the background.",
                )
                .to_string(),
            );
        }
        if native_calls_denied {
            warning = true;
            parts.push(
                t(
                    lang,
                    "Quyền thông báo hệ thống macOS đang tắt — hãy mở Cài đặt hệ thống để bật lại cho thông báo cuộc gọi đến.",
                    "macOS system notification permission is denied — open OS Settings to re-enable native incoming call alerts.",
                )
                .to_string(),
            );
        }
        NotificationDiagReport {
            ok: true,
            warning,
            summary: parts.join(" "),
            settings_patched,
            can_open_os_settings: native_calls_denied,
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let mut n = notify_rust::Notification::new();
        #[cfg(target_os = "windows")]
        n.app_id(WINDOWS_AUMID);
        n.appname("Zalux Mod").summary(title).body(body);
        match n.show() {
            Ok(_) => {
                let mut parts: Vec<String> = Vec::new();
                if !fixes.is_empty() {
                    parts.push(fixes.join(" · "));
                }
                parts.push(
                    t(
                        lang,
                        "Đã gửi thông báo thử thành công!",
                        "Test notification sent successfully!",
                    )
                    .to_string(),
                );
                let warning = !cfg.notify_when_focused;
                if warning {
                    parts.push(
                        t(
                            lang,
                            "Lưu ý: 'Thông báo cả khi đang mở cửa sổ' đang tắt — tin mới chỉ hiện khi chuyển sang ứng dụng khác.",
                            "Note: 'Notify while window is focused' is off — banners only appear when Zalux Mod is in the background.",
                        )
                        .to_string(),
                    );
                }
                NotificationDiagReport {
                    ok: true,
                    warning,
                    summary: parts.join(" "),
                    settings_patched,
                    can_open_os_settings: cfg!(target_os = "windows"),
                }
            }
            Err(err) => NotificationDiagReport {
                ok: false,
                warning: false,
                summary: format!(
                    "{}: {err}",
                    t(
                        lang,
                        "Không gửi được thông báo hệ thống",
                        "Failed to deliver system notification",
                    )
                ),
                settings_patched,
                can_open_os_settings: cfg!(target_os = "windows"),
            },
        }
    }
}

#[cfg(target_os = "macos")]
fn has_event_sink() -> bool {
    SINK.get()
        .and_then(|s| s.lock().ok())
        .is_some_and(|s| s.as_ref().is_some_and(|tx| !tx.is_closed()))
}

#[cfg(target_os = "macos")]
fn emit_desktop_toast(req: &NotificationRequest, msg: &IncomingMessage) {
    emit_system_event(json!({
        "action": "desktop-toast", "thread_id": req.thread_id, "title": req.title,
        "body": req.body, "sender_uid": msg.sender_uid, "avatar": msg.avatar,
        "session_gen": msg.session_gen,
        "is_group": msg.is_group, "is_summary": req.is_summary, "test": false
    }));
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn show(req: &NotificationRequest) {
    let _ = notify_rust::Notification::new()
        .appname("Zalux Mod")
        .summary(&req.title)
        .body(&req.body)
        .show();
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{emit_system_event, json, OnceLock};
    use crate::system::tray;
    use block2::{DynBlock, RcBlock};
    use objc2::{
        define_class, msg_send,
        rc::{autoreleasepool, Retained},
        runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject},
        AnyThread,
    };
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSError, NSSet, NSString};
    use objc2_user_notifications::*;
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    const CALL_ID: &str = "zalux-incoming-call";
    const CATEGORY: &str = "ZALUX_INCOMING_CALL";
    static CALL_GEN: AtomicU64 = AtomicU64::new(0);

    pub(super) fn bundled() -> bool {
        NSBundle::mainBundle().bundleIdentifier().is_some_and(|id| id.length() > 0)
    }

    #[derive(Clone, Copy, Debug)]
    pub(super) struct MacNotifStatus {
        pub auth: UNAuthorizationStatus,
    }

    impl MacNotifStatus {
        pub(super) fn is_not_determined(self) -> bool {
            self.auth == UNAuthorizationStatus::NotDetermined
        }
        pub(super) fn is_denied(self) -> bool {
            self.auth == UNAuthorizationStatus::Denied
        }
    }

    fn format_nserror(error: *mut NSError) -> String {
        if error.is_null() {
            return String::new();
        }
        // SAFETY: `error` is a valid non-null NSError pointer supplied by Objective-C callback.
        let err = unsafe { &*error };
        format!(
            "{} (code {}): {}",
            err.domain(),
            err.code(),
            err.localizedDescription()
        )
    }

    pub(super) fn query_settings() -> Option<MacNotifStatus> {
        autoreleasepool(|_| {
            if !bundled() {
                return None;
            }
            let (tx, rx) = mpsc::sync_channel(1);
            let done = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
                autoreleasepool(|_| {
                    // SAFETY: `settings` is a valid non-null UNNotificationSettings instance.
                    let s = unsafe { settings.as_ref() };
                    let _ = tx.try_send(MacNotifStatus {
                        auth: s.authorizationStatus(),
                    });
                });
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .getNotificationSettingsWithCompletionHandler(&done);
            rx.recv_timeout(Duration::from_secs(3)).ok()
        })
    }

    fn call_action(action: &str, group: bool) -> Option<&'static str> {
        match (action, group) {
            ("accept", false) => Some("call-accept"),
            ("accept", true) => Some("group-call-accept"),
            ("decline", false) => Some("call-decline"),
            ("decline", true) => Some("group-call-decline"),
            _ => None,
        }
    }

    fn respond(response: &UNNotificationResponse) {
        let info = response.notification().request().content().userInfo();
        let value = |key: &str| {
            info.objectForKey(&NSString::from_str(key))?
                .downcast::<NSString>().ok().map(|s| s.to_string())
        };
        let action = response.actionIdentifier();
        // SAFETY: framework constant is valid for the process lifetime.
        let clicked = action.isEqualToString(unsafe { UNNotificationDefaultActionIdentifier });
        if let Some(call_id) = value("call_id") {
            let act_str = action.to_string();
            if let Some(event) = call_action(&act_str, value("is_group").as_deref() == Some("1")) {
                emit_system_event(json!({"action": event, "call_id": call_id}));
                if act_str == "decline" {
                    return;
                }
            } else if clicked {
                tray::request_show_main();
            } else {
                return;
            }
        } else if let Some(thread_id) = value("thread_id").filter(|_| clicked) {
            tray::request_open_thread(thread_id);
        } else if value("test_noti").is_some() && clicked {
            tray::request_show_main();
        } else {
            return;
        }
        NSRunningApplication::currentApplication()
            .activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
    }

    define_class!(
        #[unsafe(super = NSObject)]
        #[name = "ZaluxNotificationDelegate"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}
        // SAFETY: selectors and block signatures match UNUserNotificationCenterDelegate.
        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn present(&self, _center: &UNUserNotificationCenter, _note: &UNNotification,
                done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
                autoreleasepool(|_| done.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,)));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse,
                done: &DynBlock<dyn Fn()>) {
                autoreleasepool(|_| {
                    respond(response);
                    done.call(());
                });
            }
        }
    );

    pub(super) fn install() {
        autoreleasepool(|_| {
            if !bundled() { return; }
            // The notification center keeps only a weak reference.
            static DELEGATE: OnceLock<Retained<Delegate>> = OnceLock::new();
            let delegate = DELEGATE.get_or_init(|| {
                let this = Delegate::alloc().set_ivars(());
                // SAFETY: stateless NSObject subclass with inherited initializer.
                unsafe { msg_send![super(this), init] }
            });
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.setDelegate(Some(ProtocolObject::from_ref(&**delegate)));
            let lang = crate::i18n::current();
            let action = |id: &str, title: &str, options| {
                UNNotificationAction::actionWithIdentifier_title_options(
                    &NSString::from_str(id), &NSString::from_str(title), options)
            };
            let actions = NSArray::from_retained_slice(&[
                action("accept", crate::i18n::t(lang, "Nghe máy", "Answer"), UNNotificationActionOptions::Foreground),
                action("decline", crate::i18n::t(lang, "Từ chối", "Decline"), UNNotificationActionOptions::Destructive),
            ]);
            let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                &NSString::from_str(CATEGORY), &actions, &NSArray::new(), UNNotificationCategoryOptions::empty());
            center.setNotificationCategories(&NSSet::from_retained_slice(&[category]));
        });
    }

    pub(super) fn request_permission() {
        autoreleasepool(|_| {
            if !bundled() { return; }
            install();
            let done = RcBlock::new(|_granted: Bool, error: *mut NSError| {
                if !error.is_null() {
                    tracing::warn!("macOS notification authorization failed: {}", format_nserror(error));
                }
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge, &done);
        });
    }

    pub(super) enum Payload<'a> {
        Call(&'a str, bool),
    }

    pub(super) fn post(title: &str, body: &str, payload: Payload<'_>) {
        if let Err(err) = post_checked(title, body, payload) {
            tracing::warn!("[shell] macOS notification delivery failed: {err}");
        }
    }

    pub(super) fn post_checked(title: &str, body: &str, payload: Payload<'_>) -> Result<(), String> {
        autoreleasepool(|_| {
            if !bundled() {
                let output = std::process::Command::new("/usr/bin/osascript")
                    .args([
                        "-e",
                        "on run argv",
                        "-e",
                        "display notification (item 2 of argv) with title (item 1 of argv)",
                        "-e",
                        "end run",
                        "--",
                        title,
                        body,
                    ])
                    .output()
                    .map_err(|e| format!("osascript spawn error: {e}"))?;
                if output.status.success() {
                    return Ok(());
                }
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(if stderr.is_empty() {
                    format!("osascript exited with {}", output.status)
                } else {
                    stderr
                });
            }
            install();
            let call_gen_snapshot = CALL_GEN.load(Ordering::SeqCst);
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(title));
            content.setBody(&NSString::from_str(body));
            // Leave sound nil. Zalux Mod owns sound playback and mute preferences.
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let (id, info) = match payload {
                Payload::Call(call_id, group) => {
                    // Dọn banner cuộc gọi cũ trước khi bắn cuộc gọi mới để macOS luôn hiện banner mới.
                    let ids = NSArray::from_retained_slice(&[NSString::from_str(CALL_ID)]);
                    center.removePendingNotificationRequestsWithIdentifiers(&ids);
                    center.removeDeliveredNotificationsWithIdentifiers(&ids);
                    content.setCategoryIdentifier(&NSString::from_str(CATEGORY));
                    (
                        CALL_ID.to_owned(),
                        NSDictionary::<NSString, NSString>::from_slices::<NSString>(
                            &[&NSString::from_str("call_id"), &NSString::from_str("is_group")],
                            &[
                                &NSString::from_str(call_id),
                                &NSString::from_str(if group { "1" } else { "0" }),
                            ],
                        ),
                    )
                }
            };
            // SAFETY: erase immutable dictionary generics. All keys and values are
            // NSString instances, valid property-list objects for userInfo.
            unsafe {
                content.setUserInfo(&Retained::cast_unchecked(info));
            }
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &NSString::from_str(&id),
                &content,
                None,
            );
            let (tx, rx) = mpsc::sync_channel(1);
            let done = RcBlock::new(move |error: *mut NSError| {
                autoreleasepool(|_| {
                    let res = if !error.is_null() {
                        Err(format_nserror(error))
                    } else {
                        Ok(())
                    };
                    let _ = tx.try_send(res);
                });
            });
            if CALL_GEN.load(Ordering::SeqCst) != call_gen_snapshot {
                return Ok(());
            }
            center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
            rx.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|_| {
                Err("Hết thời gian chờ phản hồi từ macOS Notification Center (3s)".into())
            })
        })
    }

    pub(super) fn close_call() {
        CALL_GEN.fetch_add(1, Ordering::SeqCst);
        autoreleasepool(|_| {
            if !bundled() { return; }
            let ids = NSArray::from_retained_slice(&[NSString::from_str(CALL_ID)]);
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.removePendingNotificationRequestsWithIdentifiers(&ids);
            center.removeDeliveredNotificationsWithIdentifiers(&ids);
        });
    }

    #[test]
    fn routes_only_explicit_call_actions() {
        for (group, prefix) in [(false, "call"), (true, "group-call")] {
            for action in ["accept", "decline"] {
                assert_eq!(call_action(action, group).unwrap(), format!("{prefix}-{action}"));
            }
            assert_eq!(call_action("dismiss", group), None);
            assert_eq!(call_action("default", group), None);
        }
    }
}

/// Đưa `system-event open-thread` thẳng vào event pump (bỏ qua raise window)
/// — dùng khi tray poller không tồn tại.
pub(super) fn fallback_open_thread(thread_id: &str) {
    emit_system_event(json!({ "action": "open-thread", "thread_id": thread_id }));
}

fn emit_system_event(payload: serde_json::Value) {
    let Ok(guard) = SINK.get_or_init(|| Mutex::new(None)).lock() else {
        return;
    };
    if let Some(tx) = guard.as_ref() {
        let _ = tx.send(("system-event".to_string(), payload));
    }
}

/// ID cố định cho thông báo cuộc gọi đến (Urgency::Critical nổi trên mọi cửa sổ Wayland/X11).
#[cfg(target_os = "linux")]
const INCOMING_CALL_NOTIF_ID: u32 = 0x5A4C_CA11;

/// Hiện thông báo cuộc gọi đến mức `Critical` có nút **Nghe máy** / **Từ chối** trực tiếp
/// mà KHÔNG kéo cửa sổ chat chính lên trước.
pub fn notify_incoming_call(call_id: String, caller: String, video: bool, is_group: bool) {
    #[cfg(target_os = "linux")]
    {
        std::thread::spawn(move || {
            use tracing::debug;
            use notify_rust::{Hint, Notification, Timeout, Urgency};

            let lang = crate::i18n::current();
            let prefix = if is_group {
                if video {
                    crate::i18n::t(lang, "Cuộc gọi video nhóm đến", "Incoming group video call")
                } else {
                    crate::i18n::t(lang, "Cuộc gọi nhóm đến", "Incoming group call")
                }
            } else if video {
                crate::i18n::t(lang, "Cuộc gọi video đến", "Incoming video call")
            } else {
                crate::i18n::t(lang, "Cuộc gọi thoại đến", "Incoming voice call")
            };
            let title = format!("{prefix} · {caller}");
            let body = crate::i18n::t(
                lang,
                "Bấm Nghe máy hoặc Từ chối trực tiếp tại đây.",
                "Click Answer or Decline directly here.",
            );
            let accept_lbl = crate::i18n::t(lang, "Nghe máy", "Answer");
            let decline_lbl = crate::i18n::t(lang, "Từ chối", "Decline");
            let mut n = Notification::new();
            n.appname("Zalux Mod")
                .summary(&title)
                .body(body)
                .id(INCOMING_CALL_NOTIF_ID)
                .timeout(Timeout::Never)
                .hint(Hint::Urgency(Urgency::Critical))
                .hint(Hint::Category("call.incoming".to_string()))
                .hint(Hint::DesktopEntry("zalux-mod".to_string()))
                .hint(Hint::Resident(true))
                .action("accept", accept_lbl)
                .action("decline", decline_lbl);

            match n.show() {
                Ok(handle) => {
                    handle.wait_for_action(move |action: &str| match action {
                        "accept" => emit_system_event(json!({
                            "action": if is_group { "group-call-accept" } else { "call-accept" },
                            "call_id": call_id,
                        })),
                        "decline" => emit_system_event(json!({
                            "action": if is_group { "group-call-decline" } else { "call-decline" },
                            "call_id": call_id,
                        })),
                        _ => {}
                    });
                }
                Err(e) => debug!("[shell] incoming call notification DBus lỗi: {e:?}"),
            }
        });
    }
    #[cfg(target_os = "macos")]
    {
        std::thread::spawn(move || {
            let lang = crate::i18n::current();
            let prefix = if is_group {
                if video {
                    crate::i18n::t(lang, "Cuộc gọi video nhóm đến", "Incoming group video call")
                } else {
                    crate::i18n::t(lang, "Cuộc gọi nhóm đến", "Incoming group call")
                }
            } else if video {
                crate::i18n::t(lang, "Cuộc gọi video đến", "Incoming video call")
            } else {
                crate::i18n::t(lang, "Cuộc gọi thoại đến", "Incoming voice call")
            };
            let title = format!("{prefix} · {caller}");
            let body = crate::i18n::t(
                lang,
                "Bấm Nghe máy hoặc Từ chối trực tiếp tại đây.",
                "Click Answer or Decline directly here.",
            );
            mac::post(&title, body, mac::Payload::Call(&call_id, is_group));
        });
    }
    #[cfg(target_os = "windows")]
    {
        std::thread::spawn(move || {
            let lang = crate::i18n::current();
            let prefix = if is_group {
                if video {
                    crate::i18n::t(lang, "Cuộc gọi video nhóm đến", "Incoming group video call")
                } else {
                    crate::i18n::t(lang, "Cuộc gọi nhóm đến", "Incoming group call")
                }
            } else if video {
                crate::i18n::t(lang, "Cuộc gọi video đến", "Incoming video call")
            } else {
                crate::i18n::t(lang, "Cuộc gọi thoại đến", "Incoming voice call")
            };
            let title = format!("{prefix} · {caller}");
            let body = crate::i18n::t(
                lang,
                "Mở cửa sổ cuộc gọi nổi để nghe máy hoặc từ chối.",
                "Open the floating call window to answer or decline.",
            );
            let mut n = notify_rust::Notification::new();
            n.app_id(WINDOWS_AUMID);
            n.appname("Zalux Mod").summary(&title).body(body);
            if let Ok(handle) = n.show() {
                let _ = handle.wait_for_response(|resp: &notify_rust::NotificationResponse| {
                    if matches!(
                        resp,
                        notify_rust::NotificationResponse::Default
                            | notify_rust::NotificationResponse::Action(_)
                    ) {
                        super::tray::request_show_main();
                    }
                });
            }
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = call_id;
        std::thread::spawn(move || {
            let lang = crate::i18n::current();
            let prefix = if is_group {
                if video {
                    crate::i18n::t(lang, "Cuộc gọi video nhóm đến", "Incoming group video call")
                } else {
                    crate::i18n::t(lang, "Cuộc gọi nhóm đến", "Incoming group call")
                }
            } else if video {
                crate::i18n::t(lang, "Cuộc gọi video đến", "Incoming video call")
            } else {
                crate::i18n::t(lang, "Cuộc gọi thoại đến", "Incoming voice call")
            };
            let title = format!("{prefix} · {caller}");
            let body = crate::i18n::t(
                lang,
                "Mở cửa sổ cuộc gọi nổi để nghe máy hoặc từ chối.",
                "Open the floating call window to answer or decline.",
            );
            let _ = notify_rust::Notification::new()
                .appname("Zalux Mod")
                .summary(&title)
                .body(body)
                .show();
        });
    }
}

/// Tự đóng thông báo cuộc gọi đến khi đã nghe máy, từ chối hoặc cuộc gọi kết thúc.
pub fn close_incoming_call_notification() {
    #[cfg(target_os = "macos")]
    std::thread::spawn(mac::close_call);
    #[cfg(target_os = "linux")]
    {
        std::thread::spawn(|| {
            use notify_rust::{Notification, Timeout};
            // Gửi replace nhanh với timeout 1ms để đóng sạch banner Critical trên mọi DE.
            let _ = Notification::new()
                .appname("Zalux Mod")
                .id(INCOMING_CALL_NOTIF_ID)
                .summary("")
                .body("")
                .timeout(Timeout::Milliseconds(1))
                .show()
                .map(|h| h.close());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(thread: &str, sender: &str, text: &str) -> IncomingMessage {
        IncomingMessage {
            thread_id: thread.into(),
            thread_name: format!("Tên {thread}"),
            sender: sender.into(),
            text: text.into(),
            is_group: false,
            mine: false,
            muted: false,
            active_thread: false,
            ..Default::default()
        }
    }

    #[test]
    fn group_notification_uses_group_name_as_title_and_prefixes_sender_in_body() {
        let mut st = FilterState::default();
        let gm = IncomingMessage {
            thread_id: "g1".into(),
            thread_name: "Nhóm Cư Dân Phú Đông".into(),
            sender: "Thái Trang".into(),
            text: "Chào mọi người".into(),
            is_group: true,
            mine: false,
            muted: false,
            active_thread: false,
            ..Default::default()
        };
        let req = st
            .decide(&cfg(), false, &gm, 1_000_000)
            .expect("phải bắn notification nhóm");
        assert_eq!(req.title, "[Nhóm] Nhóm Cư Dân Phú Đông");
        assert_eq!(req.body, "Thái Trang: Chào mọi người");

        let mut en_cfg = cfg();
        en_cfg.lang = "en".into();
        let req_en = st
            .decide(&en_cfg, false, &gm, 1_000_000 + DEDUPE_WINDOW_MS + THREAD_COOLDOWN_MS)
            .expect("phải bắn notification nhóm (EN)");
        assert_eq!(req_en.title, "[Group] Nhóm Cư Dân Phú Đông");
        assert_eq!(req_en.body, "Thái Trang: Chào mọi người");
    }

    #[test]
    fn group_notification_without_thread_name_never_falls_back_to_sender() {
        let mut st = FilterState::default();
        let gm = IncomingMessage {
            thread_id: "g2".into(),
            thread_name: String::new(),
            sender: "Thái Trang".into(),
            text: "Alo cả nhà".into(),
            is_group: true,
            mine: false,
            muted: false,
            active_thread: false,
            ..Default::default()
        };
        let req = st
            .decide(&cfg(), false, &gm, 2_000_000)
            .expect("phải bắn notification nhóm ngay cả khi chưa có tên nhóm");
        assert_eq!(req.title, "Tin nhắn nhóm mới");
        assert_ne!(req.title, "Thái Trang");
        assert_eq!(req.body, "Thái Trang: Alo cả nhà");

        let mut en_cfg = cfg();
        en_cfg.lang = "en".into();
        let req_en = st
            .decide(&en_cfg, false, &gm, 2_000_000 + DEDUPE_WINDOW_MS + THREAD_COOLDOWN_MS)
            .expect("phải bắn notification nhóm (EN)");
        assert_eq!(req_en.title, "New group message");
        assert_eq!(req_en.body, "Thái Trang: Alo cả nhà");
    }

    fn cfg() -> ShellSettings {
        ShellSettings::default()
    }

    #[test]
    fn skips_focused_own_muted_and_disabled() {
        let mut st = FilterState::default();
        let now = 1_000_000;
        // focused
        assert!(st
            .decide(&cfg(), true, &msg("a", "Bob", "hi"), now)
            .is_none());
        // mine
        let mut m = msg("a", "Bob", "hi");
        m.mine = true;
        assert!(st.decide(&cfg(), false, &m, now).is_none());
        // muted
        let mut m = msg("a", "Bob", "hi");
        m.muted = true;
        assert!(st.decide(&cfg(), false, &m, now).is_none());
        // notifications off
        let mut c = cfg();
        c.notifications = false;
        assert!(st.decide(&c, false, &msg("a", "Bob", "hi"), now).is_none());
    }

    #[test]
    fn emits_correct_title_and_body() {
        let mut st = FilterState::default();
        let m = msg("t1", "An", "Em ơi, đi ăn [smiley] không?");
        let r = st.decide(&cfg(), false, &m, 1000).unwrap();
        assert_eq!(r.title, "An");
        assert_eq!(r.body, "Em ơi, đi ăn 🙂 không?");
        assert_eq!(r.thread_id, "t1");
        assert!(!r.is_summary);
        // fallback title khi không sender → thread name
        let m2 = msg("t2", "", "abc");
        let r2 = st.decide(&cfg(), false, &m2, 1000).unwrap();
        assert_eq!(r2.title, "Tên t2");
        // body media preview
        let m3 = msg("t3", "B", "[Sticker]");
        let r3 = st.decide(&cfg(), false, &m3, 1000).unwrap();
        assert_eq!(r3.body, "[Sticker]");
    }

    #[test]
    fn truncates_like_reference() {
        let long_body: String = "a".repeat(200);
        let mut st = FilterState::default();
        let r = st
            .decide(&cfg(), false, &msg("t", &"n".repeat(100), &long_body), 0)
            .unwrap();
        assert_eq!(r.title.chars().count(), 80);
        // 140 ký tự + ký tự đàn (…)
        assert_eq!(r.body.chars().count(), 141);
        assert!(r.body.ends_with('…'));
    }

    #[test]
    fn dedupe_identical_within_window() {
        let mut st = FilterState::default();
        let m = msg("t", "A", "trùng nhau");
        assert!(st.decide(&cfg(), false, &m, 0).is_some());
        assert!(st.decide(&cfg(), false, &m, 1_000).is_none()); // dedupe
                                                                // quá cửa sổ dedupe + quá cooldown thread → được phát lại
        assert!(st
            .decide(&cfg(), false, &m, DEDUPE_WINDOW_MS + THREAD_COOLDOWN_MS)
            .is_some());
    }

    #[test]
    fn allows_three_and_four_rapid_messages_individually() {
        let mut st = FilterState::default();
        for now in [0, 400, 900, 1200] {
            assert!(
                !st.decide(&cfg(), false, &msg("t", "A", &now.to_string()), now)
                    .unwrap()
                    .is_summary
            );
        }
    }

    #[test]
    fn three_identical_photo_previews_with_distinct_msg_ids_all_notify() {
        let mut st = FilterState::default();
        let mut photo = msg("t", "A", "[Hình ảnh]");
        for (now, id) in [(0, "m1"), (400, "m2"), (900, "m3")] {
            photo.msg_id = id.into();
            let req = st.decide(&cfg(), false, &photo, now).unwrap();
            assert!(!req.is_summary);
            assert_eq!(req.dbus_id, dbus_id("t", id));
        }
        photo.msg_id = " m1 ".into();
        assert!(st.decide(&cfg(), false, &photo, 1000).is_none());
    }

    fn assert_burst(c: &ShellSettings, summary: &str) {
        let mut st = FilterState::default();
        for i in 1..=10 {
            let req = st.decide(c, false, &msg("t", "A", &format!("m{i}")), i * 900);
            match i {
                1..=4 => assert!(!req.unwrap().is_summary),
                5 => {
                    let req = req.unwrap();
                    assert!(req.is_summary);
                    assert_eq!(req.body, summary);
                }
                _ => assert!(req.is_none()),
            }
        }
        assert!(
            !st.decide(c, false, &msg("t", "A", "next"), 9000 + THREAD_COOLDOWN_MS)
                .unwrap()
                .is_summary
        );
    }

    #[test]
    fn burst_collapses_into_summary() {
        assert_burst(&cfg(), "5 tin nhắn mới");
    }

    #[test]
    fn continuous_burst_repeats_summary_only_after_interval() {
        let mut st = FilterState::default();
        let c = cfg();
        for i in 1..=25 {
            let req = st.decide(&c, false, &msg("t", "A", &format!("m{i}")), i * 1000);
            match i {
                1..=4 => assert!(!req.unwrap().is_summary),
                5 | 25 => assert_eq!(req.unwrap().body, format!("{i} tin nhắn mới")),
                _ => assert!(req.is_none()),
            }
        }
    }

    #[test]
    fn distinct_threads_do_not_share_cooldown() {
        let mut st = FilterState::default();
        assert!(st.decide(&cfg(), false, &msg("a", "A", "x"), 0).is_some());
        assert!(st.decide(&cfg(), false, &msg("b", "B", "x"), 0).is_some());
    }

    #[test]
    fn emoji_preview_maps_known_keeps_unknown() {
        assert_eq!(emoji_preview("ok [smiley] [thumbup]"), "ok 🙂 👍");
        // token lạ (kể cả label media "[Sticker]") giữ nguyên
        assert_eq!(
            emoji_preview("hello [khongco]world"),
            "hello [khongco]world"
        );
        assert_eq!(emoji_preview("[Sticker]"), "[Sticker]");
        // ngoac mở không đóng → giữ nguyên
        assert_eq!(
            emoji_preview("[ tim kiem khong dong"),
            "[ tim kiem khong dong"
        );
        assert_eq!(emoji_preview("a[b]  b[c]"), "a[b] b[c]");
    }

    #[test]
    fn dbus_id_stable_and_nonzero() {
        let a = dbus_id("thread", "body");
        let b = dbus_id("thread", "body");
        let c = dbus_id("other", "body");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(dbus_id("", ""), 0);
    }

    #[test]
    fn empty_body_falls_back_to_placeholder() {
        let mut st = FilterState::default();
        let mut m = msg("t", "A", "   ");
        m.text = String::new();
        let r = st.decide(&cfg(), false, &m, 0).unwrap();
        assert_eq!(r.body, "(tin nhắn mới)");
    }

    #[test]
    fn respects_notify_when_focused_and_hide_preview() {
        let mut st = FilterState::default();
        let mut c = cfg();
        c.notify_when_focused = true;
        c.notify_hide_preview = true;
        let r = st
            .decide(&c, true, &msg("t", "Lan", "Mã OTP 123456"), 10_000)
            .expect("notify_when_focused=true phải cho phép bắn khi focus");
        assert_eq!(r.title, "Lan");
        assert_eq!(r.body, "Bạn có tin nhắn mới");
    }

    #[test]
    fn localizes_english_notifications() {
        let mut st = FilterState::default();
        let mut c = cfg();
        c.lang = "en".into();
        c.notify_hide_preview = true;
        let r = st.decide(&c, false, &msg("t", "Lan", "Secret"), 0).unwrap();
        assert_eq!(r.body, "You have a new message");

        c.notify_hide_preview = false;
        let mut empty = msg("t2", "Bob", "");
        empty.text.clear();
        let r2 = st.decide(&c, false, &empty, 0).unwrap();
        assert_eq!(r2.body, "(new message)");

        assert_burst(&c, "5 new messages");
    }

    #[test]
    fn incoming_sound_gated_for_active_thread_with_debounce() {
        LAST_SOUND_MS.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut c = cfg();
        c.sound = true;
        c.notify_when_focused = false;
        let m = msg("t1", "Lan", "hi");
        assert!(should_play_incoming_sound(&c, &m, 10_000));
        // Trong cửa sổ debounce 600ms không phát chồng
        assert!(!should_play_incoming_sound(&c, &m, 10_300));
        // Sau 600ms phát lại bình thường
        assert!(should_play_incoming_sound(&c, &m, 10_700));
        // Tin của mình hoặc hội thoại mute hoặc tắt sound -> im lặng
        let mut mine = m.clone();
        mine.mine = true;
        assert!(!should_play_incoming_sound(&c, &mine, 20_000));
        let mut muted = m.clone();
        muted.muted = true;
        assert!(!should_play_incoming_sound(&c, &muted, 20_000));
        c.sound = false;
        assert!(!should_play_incoming_sound(&c, &m, 20_000));
        c.sound = true;
        // #123: đang mở đúng hội thoại nhận tin -> không kêu khi chưa bật notify_when_focused.
        let mut active_msg = m.clone();
        active_msg.active_thread = true;
        assert!(!should_play_incoming_sound(&c, &active_msg, 30_000));
        // Bật notify_when_focused -> kêu cả trong hội thoại đang mở.
        c.notify_when_focused = true;
        assert!(should_play_incoming_sound(&c, &active_msg, 32_000));
    }

    #[test]
    fn unique_message_identifier_prevents_macos_banner_suppression() {
        let a = unique_message_identifier("t1", 1_700_000_000_000, 1);
        let b = unique_message_identifier("t1", 1_700_000_000_000, 2);
        assert_ne!(a, b);
        assert!(a.starts_with("zalux-msg-t1-"));
        assert!(b.starts_with("zalux-msg-t1-"));
    }
}
