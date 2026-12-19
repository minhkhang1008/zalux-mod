//! Non-activating desktop notifications. Only the GPUI thread owns the stack.
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    div, point, size, Animation, AnimationExt as _, AnyElement, App, AsyncApp, Bounds, Context,
    Entity, FontWeight, MouseButton, Pixels, SharedString, Window, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions,
};

use super::common::{render_avatar, render_group_avatar};
use super::icons::{icon, IconKind};
use super::theme::{current_ui_font_family, emoji_font_fallbacks, palette};
use crate::app::{chat_actions, events::resume_from_background, AppEvent, AppStore};
use crate::ui::zoom::px;

const POPUP_W: f32 = 356.0;
const CARD_H: f32 = 78.0;
const CARD_GAP: f32 = 8.0;
const SCREEN_MARGIN_X: f32 = 14.0;
const SCREEN_MARGIN_Y: f32 = 12.0;
const MAX_VISIBLE_TOASTS: usize = 4;
const TOAST_TTL_MS: u64 = 5_000;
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
        // SAFETY: MainThreadMarker guarantees we are on AppKit's main thread;
        // `windows` returns an NSArray of NSWindow/NSPanel objects owned by NSApplication.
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

#[cfg(target_os = "macos")]
fn configure_macos_panel(window: &mut Window) {
    use objc2::msg_send;
    use objc2::runtime::Bool;

    window.set_window_title(MACOS_PANEL_TAG);
    let _ = with_macos_panel(|win| unsafe {
        let _: () = msg_send![win, setCanHide: Bool::NO];
        let _: () = msg_send![win, setHidesOnDeactivate: Bool::NO];
        let _: () = msg_send![win, orderFrontRegardless];
    });
}

fn resize_keeping_top_right(window: &mut Window, new_size: gpui::Size<Pixels>) {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSPoint, NSRect, NSSize};

        let new_w = f32::from(new_size.width) as f64;
        let new_h = f32::from(new_size.height) as f64;
        let resized = with_macos_panel(|win| unsafe {
            let old: NSRect = msg_send![win, frame];
            let top = old.origin.y + old.size.height;
            let right = old.origin.x + old.size.width;
            let frame = NSRect::new(
                NSPoint::new(right - new_w, top - new_h),
                NSSize::new(new_w, new_h),
            );
            let _: () = msg_send![win, setCanHide: Bool::NO];
            let _: () = msg_send![win, setHidesOnDeactivate: Bool::NO];
            let _: () = msg_send![win, setFrame: frame, display: Bool::YES];
            let _: () = msg_send![win, orderFrontRegardless];
        });
        if resized {
            return;
        }
    }
    window.resize(new_size);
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
    let total_h = CARD_H * count as f32 + CARD_GAP * count.saturating_sub(1) as f32;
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
    let bounds = popup_window_bounds(1, cx);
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
        configure_macos_panel(window);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&store, window, |this, _, event, window, cx| {
            if matches!(event, AppEvent::ZoomChanged) && !this.entries.is_empty() {
                resize_keeping_top_right(window, popup_size(this.entries.len()));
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

    fn ensure_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ticker_running || self.entries.is_empty() {
            return;
        }
        self.ticker_running = true;
        cx.spawn_in(window, async move |weak, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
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
        let before = self.entries.len();
        append(&mut self.entries, entry);
        if before != self.entries.len() {
            self.sync_window(window, cx);
        } else {
            self.ensure_ticker(window, cx);
            #[cfg(target_os = "macos")]
            let _ = with_macos_panel(|win| unsafe {
                use objc2::msg_send;
                use objc2::runtime::Bool;
                let _: () = msg_send![win, setHidesOnDeactivate: Bool::NO];
                let _: () = msg_send![win, orderFrontRegardless];
            });
            cx.notify();
        }
    }

    fn sync_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            self.ticker_running = false;
            POPUP_WIN.set(None);
            window.remove_window();
        } else {
            resize_keeping_top_right(window, popup_size(self.entries.len()));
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
        let pal = palette(&s.shell_settings.theme);
        let now = crate::i18n::t(s.lang(), "bây giờ", "now");
        let card_bg = pal.surface;
        let item = &entry.payload;
        let id = entry.id;
        let avatar = if item.is_cloud {
            div()
                .size(px(44.0))
                .rounded_full()
                .bg(pal.accent_soft)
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
                card_bg,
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

        let group = SharedString::from(format!("toast-{id}"));
        let close = div()
            .id(("dismiss-toast", id))
            .size(px(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .text_size(px(16.0))
            .text_color(pal.muted)
            .opacity(0.)
            .group_hover(group.clone(), |style| style.opacity(1.))
            .hover(|style| style.bg(pal.surface3).text_color(pal.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.dismiss(id, window, cx);
            }))
            .child("×");
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(20.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pal.text)
                    .child(item.title.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(pal.muted)
                    .child(now),
            )
            .child(close);
        let body = div()
            .text_size(px(12.0))
            .line_height(px(16.0))
            .text_color(pal.text2)
            .line_clamp(2)
            .overflow_hidden()
            .child(item.body.clone());
        let thread_id = item.thread_id.clone();
        div()
            .id(("toast", id))
            .group(group)
            .relative()
            .flex_none()
            .w_full()
            .h(px(CARD_H))
            .rounded(px(15.0))
            .bg(card_bg)
            .border_1()
            .border_color(pal.border)
            .flex()
            .items_center()
            .px(px(12.0))
            .gap(px(11.0))
            .cursor_pointer()
            .child(div().size(px(44.0)).flex_none().child(avatar))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(header)
                    .child(body),
            )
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
                Animation::new(Duration::from_millis(180)),
                |card, delta| card.opacity(delta).left(px(10.0 * (1.0 - delta))),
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
}
