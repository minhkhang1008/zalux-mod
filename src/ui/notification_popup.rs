//! Non-activating desktop notifications ("Obsidian Prism HUD").
//! Only the GPUI thread owns the toast stack.
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    div, linear_color_stop, linear_gradient, point, size, Animation, AnimationExt as _, AnyElement,
    App, AsyncApp, Bounds, BoxShadow, Context, Entity, FontWeight, MouseButton, Pixels,
    SharedString, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowHandle, WindowKind, WindowOptions,
};

use super::common::{avatar_seed_rgb, render_avatar, render_group_avatar};
use super::icons::{icon, IconKind};
use super::theme::{
    current_ui_font_family, emoji_font_fallbacks, hex, hexa, mix_rgb, palette,
    readable_accent_fg_rgb, rgb_to_hsv,
};
use crate::app::{chat_actions, events::resume_from_background, media_cache, AppEvent, AppStore};
use crate::ui::zoom::px;

const CARD_W: f32 = 360.0;
const CARD_H: f32 = 88.0;
const CARD_GAP: f32 = 10.0;
const SHADOW_PAD_X: f32 = 14.0;
const SHADOW_PAD_Y: f32 = 12.0;
const POPUP_W: f32 = CARD_W + SHADOW_PAD_X * 2.0;
const SCREEN_MARGIN_X: f32 = 6.0;
const SCREEN_MARGIN_Y: f32 = 4.0;
const MAX_VISIBLE_TOASTS: usize = 4;
const TOAST_TTL_MS: u64 = 5_000;
const TICK_MS: u64 = 75;

#[cfg(target_os = "macos")]
const MACOS_PANEL_TAG: &str = "__zalux_notification_popup__";

#[cfg(target_os = "macos")]
fn with_macos_panel(f: impl FnOnce(*mut objc2::runtime::AnyObject)) -> bool {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSArray, NSString};

    autoreleasepool(|_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let app = NSApplication::sharedApplication(mtm);
        let target = NSString::from_str(MACOS_PANEL_TAG);
        // SAFETY: MainThreadMarker guarantees AppKit main thread; `windows` returns an NSArray of
        // NSWindow/NSPanel instances owned by NSApplication.
        unsafe {
            let windows: Retained<NSArray<AnyObject>> = msg_send![&*app, windows];
            for i in 0..windows.count() {
                let win = windows.objectAtIndex(i);
                let title: Option<Retained<NSString>> = msg_send![&*win, title];
                if title.as_deref().is_some_and(|t| t.isEqualToString(&target)) {
                    f(Retained::as_ptr(&win) as *mut AnyObject);
                    return true;
                }
            }
        }
        false
    })
}

/// Applies borderless non-activating `NSPanel` styling and pins the top-right corner when resizing.
///
/// MUST run outside `Window::update` (via `cx.spawn`) so AppKit's synchronous `GPUIView::setFrameSize:`
/// -> `resize_callback` can mutably borrow GPUI's `Window` to update `viewport_size` for newly added cards.
#[cfg(target_os = "macos")]
fn sync_macos_panel_frame(new_size: gpui::Size<Pixels>) -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    const NONACTIVATING_BORDERLESS: usize = 1 << 7; // NSWindowStyleMask::Borderless | NonactivatingPanel

    let new_w = f32::from(new_size.width) as f64;
    let new_h = f32::from(new_size.height) as f64;
    with_macos_panel(|win| unsafe {
        let mask: usize = msg_send![win, styleMask];
        if mask != NONACTIVATING_BORDERLESS {
            let _: () = msg_send![win, setStyleMask: NONACTIVATING_BORDERLESS];
        }
        let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![win, setOpaque: Bool::NO];
        let _: () = msg_send![win, setBackgroundColor: clear];
        let _: () = msg_send![win, setHasShadow: Bool::NO];
        let _: () = msg_send![win, setCanHide: Bool::NO];
        let _: () = msg_send![win, setHidesOnDeactivate: Bool::NO];

        let old: NSRect = msg_send![win, frame];
        let top = old.origin.y + old.size.height;
        let right = old.origin.x + old.size.width;
        let frame = NSRect::new(
            NSPoint::new(right - new_w, top - new_h),
            NSSize::new(new_w, new_h),
        );
        let _: () = msg_send![win, setFrame: frame, display: Bool::YES];
        let _: () = msg_send![win, orderFrontRegardless];
    })
}

#[derive(Clone, Debug)]
pub struct DesktopToastPayload {
    pub thread_id: String,
    pub title: String,
    pub body: String,
    pub avatar: String,
    pub avatar_name: String,
    pub member_avatars: Vec<String>,
    pub member_count: i64,
    pub is_group: bool,
    pub is_cloud: bool,
    pub is_summary: bool,
    pub is_test: bool,
}

thread_local! {
    static POPUP_WIN: Cell<Option<WindowHandle<NotificationPopupView>>> = const { Cell::new(None) };
    static POPUP_OPENING: Cell<bool> = const { Cell::new(false) };
    static PENDING_TOASTS: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static NEXT_TOAST_ID: Cell<u64> = const { Cell::new(1) };
}

struct Entry {
    id: u64,
    payload: DesktopToastPayload,
    remaining_ms: u64,
}

fn usable_avatar_url(url: &str) -> bool {
    let trimmed = url.trim();
    !trimmed.is_empty() && !trimmed.ends_with("/default")
}

/// Trả về cặp màu `(primary, secondary)` trích từ logo cuộc trò chuyện (ảnh đại diện 1-1,
/// ảnh nhóm riêng, cụm avatar thành viên nhóm, hoặc màu chữ cái mặc định).
fn resolve_card_accent_rgb(item: &DesktopToastPayload, fallback_accent: u32) -> (u32, u32) {
    if item.is_cloud {
        return (fallback_accent, fallback_accent);
    }
    if usable_avatar_url(&item.avatar) {
        return match media_cache::avatar_dominant_rgb(&item.avatar, 128) {
            Some(rgb) => (rgb, rgb),
            None => (fallback_accent, fallback_accent),
        };
    }
    if item.is_group {
        let usable_members: Vec<&str> = item
            .member_avatars
            .iter()
            .map(String::as_str)
            .filter(|u| usable_avatar_url(u))
            .take(3)
            .collect();
        if !usable_members.is_empty() {
            let mut loaded: Vec<(f32, u32)> = usable_members
                .iter()
                .filter_map(|u| media_cache::avatar_dominant_rgb(u, 128))
                .map(|rgb| {
                    let (_, s, v) = rgb_to_hsv(rgb);
                    (s * (0.4 + 0.6 * v), rgb)
                })
                .collect();
            if loaded.is_empty() {
                return (fallback_accent, fallback_accent);
            }
            loaded.sort_by(|a, b| b.0.total_cmp(&a.0));
            let primary = loaded[0].1;
            let secondary = loaded
                .get(1)
                .map(|(_, c2)| mix_rgb(primary, *c2, 0.35))
                .unwrap_or(primary);
            return (primary, secondary);
        }
    }
    let seed = if item.avatar_name.trim().is_empty() {
        &item.title
    } else {
        &item.avatar_name
    };
    let c = avatar_seed_rgb(seed);
    (c, c)
}

fn append(entries: &mut Vec<Entry>, entry: Entry) {
    let toast = &entry.payload;
    if toast.is_summary && !toast.thread_id.is_empty() {
        entries.retain(|e| e.payload.thread_id != toast.thread_id);
    }
    entries.push(entry);
    if entries.len() > MAX_VISIBLE_TOASTS {
        entries.remove(0);
    }
}

fn popup_size(count: usize) -> gpui::Size<Pixels> {
    let n = count.max(1);
    let total_h =
        SHADOW_PAD_Y * 2.0 + CARD_H * n as f32 + CARD_GAP * n.saturating_sub(1) as f32;
    size(px(POPUP_W), px(total_h))
}

fn popup_window_bounds(card_count: usize, cx: &App) -> Bounds<Pixels> {
    let size = popup_size(card_count);
    let Some(display) = cx
        .primary_display()
        .or_else(|| cx.displays().into_iter().next())
    else {
        return Bounds::centered(None, size, cx);
    };
    let vis = display.visible_bounds();
    let x = vis.origin.x + vis.size.width - px(POPUP_W) - px(SCREEN_MARGIN_X);
    let y = vis.origin.y + px(SCREEN_MARGIN_Y);
    Bounds::new(point(x, y), size)
}

pub fn push_toast(store: Entity<AppStore>, toast: DesktopToastPayload, cx: &mut App) {
    let entry = Entry {
        id: NEXT_TOAST_ID.with(|id| id.replace(id.get().wrapping_add(1))),
        payload: toast,
        remaining_ms: TOAST_TTL_MS,
    };
    if let Some(handle) = POPUP_WIN.get().filter(|handle| handle.read(cx).is_ok()) {
        let _ = handle.update(cx, |view, window, cx| view.push(entry, window, cx));
        return;
    }
    POPUP_WIN.set(None);
    PENDING_TOASTS.with_borrow_mut(|queue| append(queue, entry));
    if POPUP_OPENING.replace(true) {
        return;
    }
    let init_count = PENDING_TOASTS.with_borrow(|q| q.len().max(1));
    let bounds = popup_window_bounds(init_count, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("zalux-r-notification".to_string()),
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        cx.new(|cx| NotificationPopupView::new(store, window, cx))
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = opening.await;
        POPUP_OPENING.set(false);
        let pending = PENDING_TOASTS.take();
        match result {
            Ok(handle) => cx.update(|cx| {
                let _ = handle.update(cx, |view, window, cx| {
                    // Lock/logout can clear the queue before open_window completes.
                    if pending.is_empty() {
                        window.remove_window();
                        return;
                    }
                    POPUP_WIN.set(Some(handle));
                    view.entries = pending;
                    view.sync_window(window, cx);
                });
            }),
            Err(error) => tracing::warn!("Could not open notification window: {error}"),
        }
    })
    .detach();
}

pub fn close_all(cx: &mut App) {
    PENDING_TOASTS.take();
    if let Some(handle) = POPUP_WIN.take() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

struct NotificationPopupView {
    store: Entity<AppStore>,
    entries: Vec<Entry>,
    hovered: bool,
    ticker_running: bool,
}

impl NotificationPopupView {
    fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        #[cfg(target_os = "macos")]
        window.set_window_title(MACOS_PANEL_TAG);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&store, window, |this, _, event, window, cx| {
            if matches!(event, AppEvent::ZoomChanged) && !this.entries.is_empty() {
                this.schedule_window_resize(window, popup_size(this.entries.len()), cx);
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            entries: Vec::new(),
            hovered: false,
            ticker_running: false,
        }
    }

    fn schedule_window_resize(
        &self,
        window: &mut Window,
        new_size: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "macos")]
        {
            let _ = window;
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                // Run BEFORE `cx.update` so neither GPUI `App` nor `Window` is borrowed when
                // AppKit synchronously fires `GPUIView::setFrameSize:` -> `resize_callback`.
                let synced = sync_macos_panel_frame(new_size);
                let _ = cx.update(|cx| {
                    if let Some(handle) = POPUP_WIN.get() {
                        let _ = handle.update(cx, |_, window, cx| {
                            if !synced {
                                window.resize(new_size);
                            }
                            window.refresh();
                            cx.notify();
                        });
                    }
                });
            })
            .detach();
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = cx;
            window.resize(new_size);
        }
    }

    fn ensure_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ticker_running || self.entries.is_empty() {
            return;
        }
        self.ticker_running = true;
        cx.spawn_in(window, async move |weak, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(TICK_MS))
                    .await;
                let elapsed = last.elapsed().as_millis() as u64;
                last = Instant::now();
                let tick = weak.update_in(cx, |this, window, cx| {
                    if !this.hovered {
                        let before = this.entries.len();
                        this.entries.retain_mut(|entry| {
                            entry.remaining_ms = entry.remaining_ms.saturating_sub(elapsed);
                            entry.remaining_ms > 0
                        });
                        if before != this.entries.len() {
                            this.sync_window(window, cx);
                        } else {
                            // Update live countdown hairline smoothly.
                            cx.notify();
                        }
                    }
                    if this.entries.is_empty() {
                        this.ticker_running = false;
                        false
                    } else {
                        true
                    }
                });
                if !matches!(tick, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn push(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        append(&mut self.entries, entry);
        self.sync_window(window, cx);
    }

    fn sync_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            self.ticker_running = false;
            POPUP_WIN.set(None);
            window.remove_window();
        } else {
            self.schedule_window_resize(window, popup_size(self.entries.len()), cx);
            self.ensure_ticker(window, cx);
            cx.notify();
        }
    }

    fn dismiss(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.entries.retain(|entry| entry.id != id);
        self.sync_window(window, cx);
    }

    fn card(&self, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let s = self.store.read(cx);
        let lang = s.lang();
        let pal = palette(&s.shell_settings.theme);
        let now = crate::i18n::t(lang, "bây giờ", "now");
        let item = &entry.payload;
        let id = entry.id;
        let progress = (entry.remaining_ms as f32 / TOAST_TTL_MS as f32).clamp(0.0, 1.0);

        let avatar_ring_cut = if pal.is_dark {
            hex(0x10192b)
        } else {
            hex(0xf6f9fe)
        };
        let avatar_inner = if item.is_cloud {
            div()
                .size(px(44.0))
                .rounded_full()
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(hexa(pal.accent_rgb, 0.28), 0.0),
                    linear_color_stop(hexa(pal.accent_rgb, 0.12), 1.0),
                ))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(IconKind::Cloud, 21.0, pal.accent_fg))
                .into_any_element()
        } else if item.is_group {
            render_group_avatar(
                &self.store,
                &item.avatar,
                &item.avatar_name,
                &item.member_avatars,
                item.member_count,
                44.0,
                avatar_ring_cut,
                pal,
                cx,
            )
        } else {
            render_avatar(
                &self.store,
                &item.avatar,
                &item.avatar_name,
                44.0,
                false,
                pal,
                cx,
            )
        };

        // Gọi sau `render_avatar`/`render_group_avatar` để nếu ảnh là `data:image/` hoặc đã sẵn cache
        // thì trích màu ngay ở frame đầu, còn ảnh mạng sẽ tự cập nhật qua `cx.observe(&store)`.
        let (accent, accent_2) = resolve_card_accent_rgb(item, pal.accent_rgb);
        let accent_hi = mix_rgb(accent, 0xffffff, 0.36);
        let accent_fg = hex(readable_accent_fg_rgb(accent, pal.is_dark));
        let grad_start = if pal.is_dark {
            hexa(mix_rgb(0x111829, accent, 0.30), 0.96)
        } else {
            hexa(mix_rgb(0xffffff, accent, 0.14), 0.98)
        };
        let grad_end = if pal.is_dark {
            hexa(mix_rgb(0x080c16, accent_2, 0.10), 0.95)
        } else {
            hexa(mix_rgb(0xf4f7fd, accent_2, 0.05), 0.97)
        };
        let rim_idle = hexa(
            mix_rgb(0x94a3b8, accent, 0.56),
            if pal.is_dark { 0.34 } else { 0.24 },
        );
        let rim_hover = hexa(accent, if pal.is_dark { 0.70 } else { 0.58 });
        let top_sheen_left = hexa(
            mix_rgb(0xffffff, accent, 0.42),
            if pal.is_dark { 0.48 } else { 0.90 },
        );
        let top_sheen_right = hexa(0xffffff, 0.02);

        let avatar_pod = div()
            .size(px(50.0))
            .flex_none()
            .rounded_full()
            .p(px(2.0))
            .bg(hexa(accent, if pal.is_dark { 0.20 } else { 0.12 }))
            .border_1()
            .border_color(hexa(accent_hi, if pal.is_dark { 0.44 } else { 0.32 }))
            .flex()
            .items_center()
            .justify_center()
            .child(avatar_inner);

        let clean_title = if item.is_group {
            item.title
                .strip_prefix("[Nhóm] ")
                .or_else(|| item.title.strip_prefix("[Group] "))
                .unwrap_or(&item.title)
                .to_string()
        } else {
            item.title.clone()
        };

        let badge_label = if item.is_test {
            Some(crate::i18n::t(lang, "Thử", "Test"))
        } else if item.is_group {
            Some(crate::i18n::t(lang, "Nhóm", "Group"))
        } else {
            None
        };

        let group = SharedString::from(format!("toast-{id}"));
        let close = div()
            .id(("dismiss-toast", id))
            .size(px(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .text_color(pal.muted)
            .opacity(0.0)
            .group_hover(group.clone(), |style| style.opacity(1.0))
            .hover(|style| {
                style
                    .bg(hexa(accent, if pal.is_dark { 0.22 } else { 0.14 }))
                    .text_color(pal.text)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.dismiss(id, window, cx);
            }))
            .child(icon(IconKind::Close, 11.0, pal.muted));

        let mut title_row = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .flex_initial()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pal.text)
                    .child(clean_title),
            );
        if let Some(badge) = badge_label {
            title_row = title_row.child(
                div()
                    .flex_none()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(6.0))
                    .bg(hexa(accent, if pal.is_dark { 0.18 } else { 0.11 }))
                    .border_1()
                    .border_color(hexa(accent, if pal.is_dark { 0.36 } else { 0.24 }))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(accent_fg)
                    .child(badge),
            );
        }

        let header = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(21.0))
            .child(title_row)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .size(px(5.0))
                            .rounded_full()
                            .bg(hex(mix_rgb(accent, 0x38bdf8, 0.35))),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(pal.muted)
                            .child(now),
                    ),
            )
            .child(close);

        let body = div()
            .text_size(px(12.2))
            .line_height(px(16.5))
            .text_color(pal.text2)
            .line_clamp(2)
            .overflow_hidden()
            .child(item.body.clone());

        let left_spine = div()
            .w(px(3.0))
            .h(px(38.0))
            .flex_none()
            .rounded_full()
            .bg(linear_gradient(
                180.0,
                linear_color_stop(hex(accent_hi), 0.0),
                linear_color_stop(hex(accent_2), 1.0),
            ));

        let avatar_aura = div()
            .absolute()
            .left(px(-16.0))
            .top(px(-6.0))
            .size(px(100.0))
            .rounded_full()
            .bg(hexa(accent, if pal.is_dark { 0.15 } else { 0.09 }));

        let top_sheen = div()
            .absolute()
            .top_0()
            .left(px(18.0))
            .right(px(18.0))
            .h(px(1.0))
            .bg(linear_gradient(
                90.0,
                linear_color_stop(top_sheen_left, 0.0),
                linear_color_stop(top_sheen_right, 1.0),
            ));

        let progress_bar = div()
            .absolute()
            .bottom_0()
            .left_0()
            .h(px(2.0))
            .w(px(CARD_W * progress))
            .bg(linear_gradient(
                90.0,
                linear_color_stop(hexa(accent, 0.25), 0.0),
                linear_color_stop(hexa(accent_hi, if self.hovered { 0.92 } else { 0.72 }), 1.0),
            ));

        let thread_id = item.thread_id.clone();
        div()
            .id(("toast", id))
            .group(group)
            .relative()
            .flex_none()
            .w(px(CARD_W))
            .h(px(CARD_H))
            .rounded(px(18.0))
            .overflow_hidden()
            .bg(linear_gradient(
                138.0,
                linear_color_stop(grad_start, 0.0),
                linear_color_stop(grad_end, 1.0),
            ))
            .border_1()
            .border_color(rim_idle)
            .hover(move |style| style.border_color(rim_hover))
            .shadow(vec![
                BoxShadow {
                    color: hexa(0x020617, if pal.is_dark { 0.52 } else { 0.14 }),
                    offset: point(px(0.0), px(8.0)),
                    blur_radius: px(18.0),
                    spread_radius: px(0.0),
                    inset: false,
                },
                BoxShadow {
                    color: hexa(accent, if pal.is_dark { 0.18 } else { 0.10 }),
                    offset: point(px(0.0), px(2.0)),
                    blur_radius: px(12.0),
                    spread_radius: px(0.0),
                    inset: false,
                },
            ])
            .flex()
            .items_center()
            .pl(px(10.0))
            .pr(px(12.0))
            .gap(px(10.0))
            .cursor_pointer()
            .child(avatar_aura)
            .child(top_sheen)
            .child(left_spine)
            .child(avatar_pod)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(header)
                    .child(body),
            )
            .child(progress_bar)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.dismiss(id, window, cx);
                let store = this.store.clone();
                let has_target = !thread_id.is_empty();
                resume_from_background(store.clone(), !has_target, cx);
                store.update(cx, |s, cx| {
                    s.close_overlay_modals();
                    s.rail_tab = 0;
                    cx.emit(AppEvent::FocusMainWindow);
                });
                if has_target {
                    chat_actions::select_thread(store, thread_id.clone(), cx);
                }
            }))
            .with_animation(
                SharedString::from(format!("toast-in-{id}")),
                Animation::new(Duration::from_millis(200)),
                |card, delta| {
                    let ease = 1.0 - (1.0 - delta).powi(3);
                    card.opacity(ease).left(px(14.0 * (1.0 - ease)))
                },
            )
            .into_any_element()
    }
}

impl Render for NotificationPopupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::zoom::sync_rem_size(window, cx);
        let mut root = div()
            .id("desktop-toasts")
            .size_full()
            .bg(gpui::transparent_black())
            .px(px(SHADOW_PAD_X))
            .py(px(SHADOW_PAD_Y))
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .font_family(current_ui_font_family())
            .on_hover(cx.listener(|this, hovered, _, _| this.hovered = *hovered));
        root.text_style().font_fallbacks = Some(emoji_font_fallbacks());
        root.children(self.entries.iter().map(|entry| self.card(entry, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_evicts_oldest_and_summary_only_replaces_its_thread() {
        let mut entries = Vec::new();
        for (id, thread, summary) in [
            (1, "a", false),
            (2, "b", false),
            (3, "a", false),
            (4, "b", false),
            (5, "a", false),
            (6, "b", true),
        ] {
            append(
                &mut entries,
                Entry {
                    id,
                    remaining_ms: TOAST_TTL_MS,
                    payload: DesktopToastPayload {
                        thread_id: thread.into(),
                        title: String::new(),
                        body: String::new(),
                        avatar: String::new(),
                        avatar_name: String::new(),
                        member_avatars: Vec::new(),
                        member_count: 0,
                        is_group: false,
                        is_cloud: false,
                        is_summary: summary,
                        is_test: false,
                    },
                },
            );
            if id == 5 {
                assert_eq!(entries.len(), 4);
                assert_eq!(entries[0].id, 2);
            }
        }
        assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), [3, 5, 6]);
    }

    #[test]
    fn resolve_card_accent_uses_seed_without_photo_and_fallback_for_cloud() {
        let base = DesktopToastPayload {
            thread_id: "t1".into(),
            title: "Minh Khang".into(),
            body: "hello".into(),
            avatar: String::new(),
            avatar_name: "Minh Khang".into(),
            member_avatars: Vec::new(),
            member_count: 0,
            is_group: false,
            is_cloud: false,
            is_summary: false,
            is_test: false,
        };
        let expected = avatar_seed_rgb("Minh Khang");
        assert_eq!(resolve_card_accent_rgb(&base, 0x0b7cff), (expected, expected));

        let mut cloud = base.clone();
        cloud.is_cloud = true;
        assert_eq!(resolve_card_accent_rgb(&cloud, 0x0b7cff), (0x0b7cff, 0x0b7cff));
    }
}
