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

const CARD_W: f32 = 356.0;
const CARD_H_SINGLE: f32 = 66.0;
const CARD_H_MULTI: f32 = 84.0;
const CARD_RADIUS: f32 = 16.0;
const CARD_GAP: f32 = 10.0;
const SHADOW_PAD_X: f32 = 18.0;
const SHADOW_PAD_Y: f32 = 18.0;
const POPUP_W: f32 = CARD_W + SHADOW_PAD_X * 2.0;
const SCREEN_MARGIN_X: f32 = 2.0;
const SCREEN_MARGIN_Y: f32 = 0.0;
const MAX_VISIBLE_TOASTS: usize = 4;
const TOAST_TTL_MS: u64 = 5_000;
const TICK_MS: u64 = 75;

const MACOS_PANEL_TAG_PREFIX: &str = "__zalux_notification_popup_";

fn macos_panel_tag(seq: u64) -> String {
    format!("{MACOS_PANEL_TAG_PREFIX}{seq}__")
}

thread_local! {
    static NEXT_PANEL_SEQ: Cell<u64> = const { Cell::new(1) };
    static ACTIVE_PANEL_SEQ: Cell<u64> = const { Cell::new(0) };
    #[cfg(target_os = "macos")]
    static ACTIVE_PANEL_CACHE: Cell<(u64, usize)> = const { Cell::new((0, 0)) };
}

fn next_panel_seq() -> u64 {
    NEXT_PANEL_SEQ.with(|cell| {
        let seq = cell.get();
        let next = seq.wrapping_add(1).max(1);
        cell.set(next);
        seq
    })
}

fn panel_seq_is_active(expected_seq: u64) -> bool {
    expected_seq != 0 && ACTIVE_PANEL_SEQ.get() == expected_seq
}

#[cfg(target_os = "macos")]
unsafe fn is_live_gpui_panel(win: *mut objc2::runtime::AnyObject) -> bool {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    // `MacWindow::drop` synchronously sets `[native_window setDelegate: nil]` before deferring
    // `[window close]`. A dropped GPUI panel therefore always has a null delegate.
    let delegate: *mut AnyObject = unsafe { msg_send![win, delegate] };
    !delegate.is_null()
}

#[cfg(target_os = "macos")]
fn with_macos_panel(expected_seq: u64, f: impl FnOnce(*mut objc2::runtime::AnyObject)) -> bool {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSArray, NSString};

    if !panel_seq_is_active(expected_seq) {
        return false;
    }

    autoreleasepool(|_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let app = NSApplication::sharedApplication(mtm);
        let (cached_seq, cached_ptr) = ACTIVE_PANEL_CACHE.get();
        let target = NSString::from_str(&macos_panel_tag(expected_seq));
        // SAFETY: MainThreadMarker guarantees AppKit main thread; `windows` returns an NSArray of
        // NSWindow/NSPanel instances owned by NSApplication.
        unsafe {
            let windows: Retained<NSArray<AnyObject>> = msg_send![&*app, windows];
            if cached_seq == expected_seq && cached_ptr != 0 {
                for i in (0..windows.count()).rev() {
                    let win = windows.objectAtIndex(i);
                    let ptr = Retained::as_ptr(&win) as usize;
                    if ptr == cached_ptr {
                        if is_live_gpui_panel(ptr as *mut AnyObject) {
                            f(ptr as *mut AnyObject);
                            return true;
                        }
                        break;
                    }
                }
                ACTIVE_PANEL_CACHE.set((0, 0));
            }
            for i in (0..windows.count()).rev() {
                let win = windows.objectAtIndex(i);
                let ptr = Retained::as_ptr(&win) as *mut AnyObject;
                if !is_live_gpui_panel(ptr) {
                    continue;
                }
                let title: Option<Retained<NSString>> = msg_send![&*win, title];
                if title.as_deref().is_some_and(|t| t.isEqualToString(&target)) {
                    ACTIVE_PANEL_CACHE.set((expected_seq, ptr as usize));
                    f(ptr);
                    return true;
                }
            }
        }
        false
    })
}

/// Synchronously clears the panel tag and orders the panel off-screen before GPUI drops the window
/// so no deferred task or subsequent toast can ever match or resurrect a closing `NSPanel`.
#[cfg(target_os = "macos")]
fn retire_macos_panel(seq: u64) {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSArray, NSString};

    if ACTIVE_PANEL_SEQ.get() == seq {
        ACTIVE_PANEL_SEQ.set(0);
    }
    let (cached_seq, cached_ptr) = ACTIVE_PANEL_CACHE.get();
    if cached_seq == seq {
        ACTIVE_PANEL_CACHE.set((0, 0));
    }

    autoreleasepool(|_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let target = NSString::from_str(&macos_panel_tag(seq));
        let empty = NSString::from_str("");
        let null_sender: *mut AnyObject = std::ptr::null_mut();
        unsafe {
            let windows: Retained<NSArray<AnyObject>> = msg_send![&*app, windows];
            for i in (0..windows.count()).rev() {
                let win = windows.objectAtIndex(i);
                let ptr = Retained::as_ptr(&win) as *mut AnyObject;
                let matches_ptr = cached_seq == seq && cached_ptr != 0 && ptr as usize == cached_ptr;
                let matches_title = if matches_ptr {
                    true
                } else {
                    let title: Option<Retained<NSString>> = msg_send![&*win, title];
                    title.as_deref().is_some_and(|t| t.isEqualToString(&target))
                };
                if matches_title {
                    let _: () = msg_send![ptr, setTitle: &*empty];
                    let _: () = msg_send![ptr, orderOut: null_sender];
                }
            }
        }
    });
}

/// Defensive sweep that hides any orphaned notification `NSPanel` whose GPUI `MacWindow` has
/// already been dropped (`delegate == nil`), preventing zombie overlays under any race condition.
#[cfg(target_os = "macos")]
fn sweep_dead_macos_panels() {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSArray, NSString};

    autoreleasepool(|_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let prefix = NSString::from_str(MACOS_PANEL_TAG_PREFIX);
        let empty = NSString::from_str("");
        let null_sender: *mut AnyObject = std::ptr::null_mut();
        unsafe {
            let windows: Retained<NSArray<AnyObject>> = msg_send![&*app, windows];
            for i in 0..windows.count() {
                let win = windows.objectAtIndex(i);
                let ptr = Retained::as_ptr(&win) as *mut AnyObject;
                // Only ever sweep dropped `NSPanel` instances (`delegate == nil`); never touch
                // live GPUI windows or non-panel windows (e.g., Main / Lightbox windows).
                let is_panel: Bool = msg_send![ptr, isKindOfClass: class!(NSPanel)];
                if !is_panel.as_bool() || is_live_gpui_panel(ptr) {
                    continue;
                }
                let title: Option<Retained<NSString>> = msg_send![&*win, title];
                let has_tag = title.as_deref().is_some_and(|t| {
                    let matched: Bool = msg_send![t, hasPrefix: &*prefix];
                    matched.as_bool()
                });
                if has_tag {
                    let _: () = msg_send![ptr, setTitle: &*empty];
                    let _: () = msg_send![ptr, orderOut: null_sender];
                }
            }
        }
    });
}

/// Applies borderless non-activating `NSPanel` styling and pins the top-right corner when resizing.
///
/// MUST run outside `Window::update` (via `cx.spawn`) so AppKit's synchronous `GPUIView::setFrameSize:`
/// -> `resize_callback` can mutably borrow GPUI's `Window` to update `viewport_size` for newly added cards.
#[cfg(target_os = "macos")]
fn sync_macos_panel_frame(expected_seq: u64, new_size: gpui::Size<Pixels>) -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    const NONACTIVATING_BORDERLESS: usize = 1 << 7; // NSWindowStyleMask::Borderless | NonactivatingPanel
    const NS_WINDOW_ANIMATION_BEHAVIOR_NONE: isize = 2;

    let new_w = f32::from(new_size.width) as f64;
    let new_h = f32::from(new_size.height) as f64;
    let margin_x = f32::from(px(SCREEN_MARGIN_X)) as f64;
    let margin_y = f32::from(px(SCREEN_MARGIN_Y)) as f64;
    with_macos_panel(expected_seq, |win| unsafe {
        let mask: usize = msg_send![win, styleMask];
        if mask != NONACTIVATING_BORDERLESS {
            let _: () = msg_send![win, setStyleMask: NONACTIVATING_BORDERLESS];
        }
        let _: () = msg_send![win, setAnimationBehavior: NS_WINDOW_ANIMATION_BEHAVIOR_NONE];
        let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![win, setOpaque: Bool::NO];
        let _: () = msg_send![win, setBackgroundColor: clear];
        let _: () = msg_send![win, setHasShadow: Bool::NO];
        let _: () = msg_send![win, invalidateShadow];
        let _: () = msg_send![win, setCanHide: Bool::NO];
        let _: () = msg_send![win, setHidesOnDeactivate: Bool::NO];

        let mut screen: *mut AnyObject = msg_send![win, screen];
        if screen.is_null() {
            screen = msg_send![class!(NSScreen), mainScreen];
        }
        let frame = if !screen.is_null() {
            let vis: NSRect = msg_send![screen, visibleFrame];
            NSRect::new(
                NSPoint::new(
                    vis.origin.x + vis.size.width - new_w - margin_x,
                    vis.origin.y + vis.size.height - new_h - margin_y,
                ),
                NSSize::new(new_w, new_h),
            )
        } else {
            let old: NSRect = msg_send![win, frame];
            let top = old.origin.y + old.size.height;
            let right = old.origin.x + old.size.width;
            NSRect::new(
                NSPoint::new(right - new_w, top - new_h),
                NSSize::new(new_w, new_h),
            )
        };
        let _: () = msg_send![win, setFrame: frame, display: Bool::YES];
        let _: () = msg_send![win, orderFrontRegardless];
    })
}

/// Checks whether the global macOS pointer is currently inside the popup panel's screen frame.
/// Prevents `hovered` from latching `true` if `mouseExited:` is missed on menu bar / Space switches.
#[cfg(target_os = "macos")]
fn is_macos_panel_cursor_inside(expected_seq: u64) -> bool {
    use objc2::{class, msg_send};
    use objc2_foundation::{NSPoint, NSRect};

    let mut inside = false;
    let found = with_macos_panel(expected_seq, |win| unsafe {
        let mouse: NSPoint = msg_send![class!(NSEvent), mouseLocation];
        let frame: NSRect = msg_send![win, frame];
        inside = mouse.x >= frame.origin.x
            && mouse.x <= frame.origin.x + frame.size.width
            && mouse.y >= frame.origin.y
            && mouse.y <= frame.origin.y + frame.size.height;
    });
    found && inside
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

fn is_multiline_body(body: &str) -> bool {
    let trimmed = body.trim();
    if trimmed.contains('\n') {
        return true;
    }
    let mut em = 0.0f32;
    for ch in trimmed.chars() {
        em += match ch {
            ' ' | '.' | ',' | ':' | ';' | '!' | '|' | 'i' | 'l' | 'I' | '1' | '\'' | '"' => 0.30,
            'W' | 'M' | 'w' | 'm' | '@' | '%' | '#' => 0.95,
            c if c as u32 >= 0x2E80 => 1.15,
            c if c.is_ascii_uppercase() => 0.72,
            c if c.is_ascii_digit() => 0.62,
            _ => 0.55,
        };
        if em > 20.5 {
            return true;
        }
    }
    false
}

fn card_height_for(item: &DesktopToastPayload) -> f32 {
    if is_multiline_body(&item.body) {
        CARD_H_MULTI
    } else {
        CARD_H_SINGLE
    }
}

fn popup_size_for_entries(entries: &[Entry]) -> gpui::Size<Pixels> {
    let cards_h = if entries.is_empty() {
        CARD_H_SINGLE
    } else {
        entries
            .iter()
            .map(|e| card_height_for(&e.payload))
            .sum::<f32>()
            + CARD_GAP * entries.len().saturating_sub(1) as f32
    };
    size(px(POPUP_W), px(SHADOW_PAD_Y * 2.0 + cards_h))
}

fn popup_window_bounds_for_size(size: gpui::Size<Pixels>, cx: &App) -> Bounds<Pixels> {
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
    #[cfg(target_os = "macos")]
    sweep_dead_macos_panels();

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
    ACTIVE_PANEL_SEQ.set(0);
    #[cfg(target_os = "macos")]
    ACTIVE_PANEL_CACHE.set((0, 0));
    PENDING_TOASTS.with_borrow_mut(|queue| append(queue, entry));
    if POPUP_OPENING.replace(true) {
        return;
    }
    let init_size = PENDING_TOASTS.with_borrow(|q| popup_size_for_entries(q));
    let bounds = popup_window_bounds_for_size(init_size, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        // Keep the macOS NSPanel off-screen until `sync_macos_panel_frame` strips `Titled`
        // so macOS never composites the translucent glass window rim behind the toast card.
        show: !cfg!(target_os = "macos"),
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("zalux-mod-notification".to_string()),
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
                        view.retire(window);
                        return;
                    }
                    POPUP_WIN.set(Some(handle));
                    ACTIVE_PANEL_SEQ.set(view.panel_seq);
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
        let updated = handle.update(cx, |view, window, _| view.retire(window));
        if updated.is_err() {
            ACTIVE_PANEL_SEQ.set(0);
            #[cfg(target_os = "macos")]
            ACTIVE_PANEL_CACHE.set((0, 0));
        }
    } else {
        ACTIVE_PANEL_SEQ.set(0);
        #[cfg(target_os = "macos")]
        ACTIVE_PANEL_CACHE.set((0, 0));
    }
    #[cfg(target_os = "macos")]
    sweep_dead_macos_panels();
}

struct NotificationPopupView {
    store: Entity<AppStore>,
    panel_seq: u64,
    entries: Vec<Entry>,
    hovered: bool,
    ticker_running: bool,
}

impl NotificationPopupView {
    fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel_seq = next_panel_seq();
        ACTIVE_PANEL_SEQ.set(panel_seq);
        #[cfg(target_os = "macos")]
        {
            ACTIVE_PANEL_CACHE.set((0, 0));
            window.set_window_title(&macos_panel_tag(panel_seq));
        }
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&store, window, |this, _, event, window, cx| {
            if matches!(event, AppEvent::ZoomChanged) && !this.entries.is_empty() {
                this.schedule_window_resize(window, popup_size_for_entries(&this.entries), cx);
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            panel_seq,
            entries: Vec::new(),
            hovered: false,
            ticker_running: false,
        }
    }

    fn retire(&mut self, window: &mut Window) {
        self.ticker_running = false;
        self.entries.clear();
        if ACTIVE_PANEL_SEQ.get() == self.panel_seq {
            POPUP_WIN.set(None);
            ACTIVE_PANEL_SEQ.set(0);
        }
        #[cfg(target_os = "macos")]
        retire_macos_panel(self.panel_seq);
        window.remove_window();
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
            let panel_seq = self.panel_seq;
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                // Run BEFORE `cx.update` so neither GPUI `App` nor `Window` is borrowed when
                // AppKit synchronously fires `GPUIView::setFrameSize:` -> `resize_callback`.
                if !panel_seq_is_active(panel_seq) {
                    return;
                }
                let synced = sync_macos_panel_frame(panel_seq, new_size);
                let mut needs_retry = false;
                let _ = cx.update(|cx| {
                    if !panel_seq_is_active(panel_seq) {
                        return;
                    }
                    if let Some(handle) = POPUP_WIN.get() {
                        let _ = handle.update(cx, |view, window, cx| {
                            if view.panel_seq != panel_seq || view.entries.is_empty() {
                                return;
                            }
                            if !synced {
                                // Re-tag the window in case AppKit had not committed the initial
                                // title yet, then retry borderless ordering outside the borrow.
                                window.set_window_title(&macos_panel_tag(panel_seq));
                                window.resize(new_size);
                                needs_retry = true;
                            }
                            window.refresh();
                            cx.notify();
                        });
                    }
                });
                if needs_retry && panel_seq_is_active(panel_seq) {
                    let _ = sync_macos_panel_frame(panel_seq, new_size);
                }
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
                    #[cfg(target_os = "macos")]
                    if this.hovered && !is_macos_panel_cursor_inside(this.panel_seq) {
                        this.hovered = false;
                    }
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
            self.retire(window);
        } else {
            self.schedule_window_resize(window, popup_size_for_entries(&self.entries), cx);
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
        let multiline = is_multiline_body(&item.body);
        let card_h = if multiline {
            CARD_H_MULTI
        } else {
            CARD_H_SINGLE
        };
        let avatar_sz = if multiline { 42.0 } else { 38.0 };
        let pod_sz = avatar_sz + 4.0;
        let spine_h = if multiline { 34.0 } else { 26.0 };

        let avatar_ring_cut = if pal.is_dark {
            hex(0x10192b)
        } else {
            hex(0xf6f9fe)
        };
        let avatar_inner = if item.is_cloud {
            div()
                .size(px(avatar_sz))
                .rounded_full()
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(hexa(pal.accent_rgb, 0.28), 0.0),
                    linear_color_stop(hexa(pal.accent_rgb, 0.12), 1.0),
                ))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(IconKind::Cloud, avatar_sz * 0.48, pal.accent_fg))
                .into_any_element()
        } else if item.is_group {
            render_group_avatar(
                &self.store,
                &item.avatar,
                &item.avatar_name,
                &item.member_avatars,
                item.member_count,
                avatar_sz,
                avatar_ring_cut,
                pal,
                cx,
            )
        } else {
            render_avatar(
                &self.store,
                &item.avatar,
                &item.avatar_name,
                avatar_sz,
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
        // Nền & viền đục 100% (`hex`) để không bao giờ bị bóng đổ phía sau rò qua mép bo tròn.
        let grad_start = if pal.is_dark {
            hex(mix_rgb(0x121a2d, accent, 0.34))
        } else {
            hex(mix_rgb(0xffffff, accent, 0.16))
        };
        let grad_end = if pal.is_dark {
            hex(mix_rgb(0x090d18, accent_2, 0.10))
        } else {
            hex(mix_rgb(0xf4f7fd, accent_2, 0.05))
        };
        let rim_idle = hex(if pal.is_dark {
            mix_rgb(0x243047, accent, 0.48)
        } else {
            mix_rgb(0xd5dfec, accent, 0.38)
        });
        let rim_hover = hex(if pal.is_dark {
            mix_rgb(0x243047, accent, 0.78)
        } else {
            mix_rgb(0xcbd5e1, accent, 0.72)
        });
        let top_sheen_left = hexa(
            mix_rgb(0xffffff, accent, 0.42),
            if pal.is_dark { 0.46 } else { 0.88 },
        );
        let top_sheen_right = hexa(0xffffff, 0.02);

        let avatar_pod = div()
            .size(px(pod_sz))
            .flex_none()
            .rounded_full()
            .p(px(2.0))
            .bg(hexa(accent, if pal.is_dark { 0.22 } else { 0.12 }))
            .border_1()
            .border_color(hexa(accent_hi, if pal.is_dark { 0.46 } else { 0.32 }))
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

        let body = if multiline {
            div()
                .text_size(px(12.0))
                .line_height(px(16.5))
                .text_color(pal.text2)
                .line_clamp(2)
                .overflow_hidden()
                .child(item.body.clone())
        } else {
            div()
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(pal.text2)
                .truncate()
                .whitespace_nowrap()
                .child(item.body.clone())
        };

        let left_spine = div()
            .w(px(3.0))
            .h(px(spine_h))
            .flex_none()
            .rounded_full()
            .bg(linear_gradient(
                180.0,
                linear_color_stop(hex(accent_hi), 0.0),
                linear_color_stop(hex(accent_2), 1.0),
            ));

        let top_sheen = div()
            .absolute()
            .top_0()
            .left(px(CARD_RADIUS))
            .right(px(CARD_RADIUS))
            .h(px(1.0))
            .bg(linear_gradient(
                90.0,
                linear_color_stop(top_sheen_left, 0.0),
                linear_color_stop(top_sheen_right, 1.0),
            ));

        let progress_bar = div()
            .absolute()
            .bottom(px(1.0))
            .left(px(CARD_RADIUS))
            .h(px(2.0))
            .rounded_full()
            .w(px(((CARD_W - CARD_RADIUS * 2.0) * progress).max(0.0)))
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
            .h(px(card_h))
            .rounded(px(CARD_RADIUS))
            .overflow_hidden()
            .bg(linear_gradient(
                138.0,
                linear_color_stop(grad_start, 0.0),
                linear_color_stop(grad_end, 1.0),
            ))
            .border_1()
            .border_color(rim_idle)
            .hover(move |style| style.border_color(rim_hover))
            .shadow(vec![BoxShadow {
                // `blur_radius * 3 + offset_y = 15.5px < SHADOW_PAD (18px)` để bóng tan hẳn 0%
                // bên trong khung cửa sổ, không bao giờ bị cắt thành khung chữ nhật đen mờ.
                color: hexa(0x020617, if pal.is_dark { 0.22 } else { 0.10 }),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(4.5),
                spread_radius: px(0.0),
                inset: false,
            }])
            .flex()
            .items_center()
            .pl(px(10.0))
            .pr(px(12.0))
            .gap(px(10.0))
            .cursor_pointer()
            .child(top_sheen)
            .child(left_spine)
            .child(avatar_pod)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(if multiline { 3.5 } else { 2.0 }))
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

    #[test]
    fn single_vs_multiline_card_height_adapts_to_body_length() {
        assert!(!is_multiline_body("1 line notification"));
        assert!(!is_multiline_body("[Hình ảnh]"));
        assert!(is_multiline_body("WWW WWW WWW WWW WWW WWW WWW WWW WWW"));
        assert!(is_multiline_body("Dòng một\nDòng hai"));
        assert!(is_multiline_body(
            "Thông báo hoạt động bình thường! Bạn sẽ nhận được banner khi có tin nhắn mới."
        ));

        let make_entry = |id: u64, body: &str| Entry {
            id,
            remaining_ms: TOAST_TTL_MS,
            payload: DesktopToastPayload {
                thread_id: "t".into(),
                title: "Mẹ Yêu".into(),
                body: body.into(),
                avatar: String::new(),
                avatar_name: "Mẹ Yêu".into(),
                member_avatars: Vec::new(),
                member_count: 0,
                is_group: false,
                is_cloud: false,
                is_summary: false,
                is_test: false,
            },
        };
        let one = vec![make_entry(1, "1 line notification")];
        let mixed = vec![
            make_entry(1, "1 line notification"),
            make_entry(2, "Tin nhắn dài hơn hẳn để chắc chắn xuống thành hai dòng hiển thị"),
        ];
        assert_eq!(
            f32::from(popup_size_for_entries(&one).height),
            SHADOW_PAD_Y * 2.0 + CARD_H_SINGLE
        );
        assert_eq!(
            f32::from(popup_size_for_entries(&mixed).height),
            SHADOW_PAD_Y * 2.0 + CARD_H_SINGLE + CARD_GAP + CARD_H_MULTI
        );
    }

    #[test]
    fn panel_tags_are_unique_and_retired_seq_is_rejected() {
        let s1 = next_panel_seq();
        let s2 = next_panel_seq();
        assert_ne!(s1, s2);
        let t1 = macos_panel_tag(s1);
        let t2 = macos_panel_tag(s2);
        assert_ne!(t1, t2);
        assert!(t1.starts_with(MACOS_PANEL_TAG_PREFIX));
        assert!(t2.starts_with(MACOS_PANEL_TAG_PREFIX));

        ACTIVE_PANEL_SEQ.set(s1);
        assert!(panel_seq_is_active(s1));
        assert!(!panel_seq_is_active(s2));
        assert!(!panel_seq_is_active(0));

        ACTIVE_PANEL_SEQ.set(0);
        assert!(!panel_seq_is_active(s1));

        ACTIVE_PANEL_SEQ.set(s2);
        assert!(!panel_seq_is_active(s1));
        assert!(panel_seq_is_active(s2));
        ACTIVE_PANEL_SEQ.set(0);
    }
}
