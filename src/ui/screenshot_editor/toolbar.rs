//! Hai cụm công cụ neo theo góc phải vùng chọn (Slice S7):
//! - Góc TRÊN-PHẢI: pill OCR (`ScanText` + "Đọc chữ"/"OCR") với hook
//!   `ocr_busy`/`trigger_ocr` sạch cho slice OCR nối sau.
//! - Góc DƯỚI-PHẢI: dock kính mờ nhiều hàng trong `BAR_W` — hàng 1 gồm 11
//!   công cụ chú thích + Undo/Redo/Xoá hết, hàng 2 thuộc tính theo ngữ cảnh
//!   (8 màu, 4 cỡ, tuỳ chọn Blur/Step/Bubble), hàng 3 hành động kết thúc.
//!
//! Nút mặc định theo `shell_settings.screenshot_default_send` tô nền
//! `pal.accent`. Mọi click đều `stop_propagation` để không vẽ nhầm xuống
//! canvas. Kích thước ước lượng dùng cho neo được xuất hằng số dùng chung.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement, StatefulInteractiveElement as _, Styled, Window, div,
};
use gpui_component::tooltip::Tooltip;
use std::rc::Rc;

use crate::app::screenshot_raster::{AnnotationKind, BubbleStyle, BlurMode, DrawTool};
use crate::i18n::{Lang, t};
use crate::ui::icons::{IconKind, icon};
use crate::ui::screenshot_editor::FinishAction;
use crate::ui::screenshot_editor::ScreenshotEditorView;
use crate::ui::screenshot_editor::state::{EditorState, PRESET_COLORS};
use crate::ui::stepped_slider::{CompactSteppedSlider, Scale};
use crate::ui::theme::{Palette, hex};
use crate::ui::zoom::px;

/// Bề ngang của dock dưới-phải (để neo đúng góc, không cắt nút cuối).
pub const BAR_W: f32 = 488.0;
/// Bề cao cụm OCR góc trên-phải.
pub const OCR_W: f32 = 132.0;
pub const OCR_H: f32 = 36.0;

/// Chiều cao dock dưới-phải theo việc có hiện hàng thuộc tính hay không
/// (khớp đúng 3 hàng / 2 hàng + padding + divider của dock).
pub fn bottom_bar_height(show_attr: bool) -> f32 {
    if show_attr { 128.0 } else { 88.0 }
}

/// Hàng thuộc tính phụ hiện khi đang ở công cụ vẽ hoặc đang chọn annotation.
pub fn shows_attr_row(state: &EditorState) -> bool {
    state.tool != DrawTool::Select || state.selected_ann_id.is_some()
}

fn vert_sep(pal: Palette) -> gpui::AnyElement {
    div()
        .w(px(1.0))
        .h(px(20.0))
        .mx(px(3.0))
        .flex_shrink_0()
        .bg(pal.border_strong)
        .into_any_element()
}

/// Cụm OCR góc trên-phải vùng chọn.
pub fn render_ocr_pill(
    view: Entity<ScreenshotEditorView>,
    pal: Palette,
    lang: Lang,
    ocr_busy: bool,
) -> gpui::AnyElement {
    let label = if ocr_busy {
        t(lang, "Đang đọc…", "Reading…")
    } else {
        t(lang, "Đọc chữ", "OCR")
    };
    let mut el = div()
        .id("editor-ocr-pill")
        .h(px(OCR_H))
        .px(px(12.0))
        .rounded_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .bg(pal.glass)
        .border_1()
        .border_color(pal.border_strong)
        .shadow_lg()
        .occlude()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            view.update(cx, |this, cx| this.trigger_ocr(cx));
        })
        .child(icon(IconKind::ScanText, 16.0, pal.accent_fg))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pal.text)
                .child(label.to_string()),
        );
    if ocr_busy {
        el = el.opacity(0.65);
    }
    el.into_any_element()
}

fn tool_tooltip(tool: DrawTool, lang: Lang) -> &'static str {
    match tool {
        DrawTool::Select => t(lang, "Chọn / Di chuyển (V)", "Select / Move (V)"),
        DrawTool::Rect => t(lang, "Hình chữ nhật (R)", "Rectangle (R)"),
        DrawTool::Ellipse => t(lang, "Elip / Tròn (O)", "Ellipse / Circle (O)"),
        DrawTool::Arrow => t(lang, "Mũi tên (A)", "Arrow (A)"),
        DrawTool::Line => t(lang, "Đường thẳng (L)", "Line (L)"),
        DrawTool::Pen => t(lang, "Bút vẽ tự do (P)", "Freehand Pen (P)"),
        DrawTool::Highlighter => t(lang, "Bút dạ quang (H)", "Highlighter (H)"),
        DrawTool::Text => t(lang, "Chữ (T)", "Text (T)"),
        DrawTool::SpeechBubble => t(lang, "Bong bóng chú thích (S)", "Speech Bubble (S)"),
        DrawTool::StepNumber => t(lang, "Đánh số bước ①②③ (N)", "Step Numbering (N)"),
        DrawTool::Blur => t(lang, "Che mờ / Mosaic (B)", "Blur / Mosaic (B)"),
    }
}

/// Một nút công cụ (icon 30px, active tô `accent_soft`, có tooltip rõ phím tắt).
#[allow(clippy::too_many_arguments)]
fn tool_button(
    view: Entity<ScreenshotEditorView>,
    idx: usize,
    tool: DrawTool,
    icon_kind: IconKind,
    active: bool,
    pal: Palette,
    lang: Lang,
) -> gpui::AnyElement {
    let tip = tool_tooltip(tool, lang);
    div()
        .id(("editor-tool", idx))
        .w(px(28.0))
        .h(px(30.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(if active { pal.accent_soft } else { gpui::transparent_black() })
        .when(active, |d| d.border_1().border_color(pal.accent_border))
        .text_color(if active { pal.accent_fg } else { pal.text2 })
        .cursor_pointer()
        .hover(move |s| s.bg(if active { pal.accent_soft } else { pal.surface2 }))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_click(move |_, _, cx| {
            view.update(cx, |this, cx| this.set_tool(tool, cx));
        })
        .child(icon(icon_kind, 15.5, if active { pal.accent_fg } else { pal.text2 }))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn small_icon_button(
    view: Entity<ScreenshotEditorView>,
    id: &'static str,
    icon_kind: IconKind,
    tip: &'static str,
    enabled: bool,
    pal: Palette,
    action: SmallAction,
) -> gpui::AnyElement {
    let fg = if enabled { pal.text2 } else { pal.muted };
    div()
        .id(id)
        .w(px(28.0))
        .h(px(30.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(pal.surface2))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_click(move |_, _, cx| {
            view.update(cx, |this, cx| match action {
                SmallAction::Undo => this.undo(cx),
                SmallAction::Redo => this.redo(cx),
                SmallAction::Clear => this.clear_all(cx),
            });
        })
        .child(icon(icon_kind, 15.5, fg))
        .into_any_element()
}

#[derive(Clone, Copy)]
enum SmallAction {
    Undo,
    Redo,
    Clear,
}

#[allow(clippy::too_many_arguments)]
fn action_button(
    view: Entity<ScreenshotEditorView>,
    id: &'static str,
    icon_kind: IconKind,
    label: String,
    tip: &'static str,
    primary: bool,
    pal: Palette,
    action: FinishActionOrCancel,
    pad_x: f32,
) -> gpui::AnyElement {
    let (bg, fg) = if primary {
        (pal.accent, pal.accent_ink)
    } else {
        (gpui::transparent_black(), pal.text2)
    };
    let mut btn = div()
        .id(id)
        .h(px(30.0))
        .px(px(pad_x))
        .rounded(px(7.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .flex_shrink_0()
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(if primary { pal.accent2 } else { pal.surface2 }))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_click(move |_, window, cx| {
            let v = view.clone();
            v.update(cx, |this, cx| match action {
                FinishActionOrCancel::Finish(a) => this.finish_action(a, window, cx),
                FinishActionOrCancel::Cancel => this.cancel_close(window, cx),
            });
        })
        .child(icon(icon_kind, 15.0, fg));
    if !label.is_empty() {
        btn = btn.child(
            div()
                .text_size(px(11.0))
                .font_weight(if primary { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
                .text_color(fg)
                .whitespace_nowrap()
                .flex_shrink_0()
                .child(label),
        );
    }
    btn.into_any_element()
}

#[derive(Clone, Copy)]
enum FinishActionOrCancel {
    Finish(FinishAction),
    Cancel,
}

fn chip(
    id: (&'static str, usize),
    label: String,
    active: bool,
    pal: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    div()
        .id(id)
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(if active { pal.accent } else { pal.surface2 })
        .text_color(if active { pal.accent_ink } else { pal.text2 })
        .cursor_pointer()
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(if active { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
                .text_color(if active { pal.accent_ink } else { pal.text2 })
                .whitespace_nowrap()
                .flex_shrink_0()
                .child(label),
        )
        .into_any_element()
}

/// Tooltip của slider cỡ nét vẽ: bề dày nét theo từng nấc.
fn fmt_stroke_step(v: i16, _lang: Lang) -> String {
    ["2.5px", "4px", "7px", "11px"][v.clamp(0, 3) as usize].to_string()
}

/// Tooltip của slider cỡ chữ/bong bóng: cỡ chữ theo từng nấc.
fn fmt_font_step(v: i16, _lang: Lang) -> String {
    ["16px", "21px", "28px", "36px"][v.clamp(0, 3) as usize].to_string()
}

/// Tooltip của slider cỡ tem số: bán kính tem theo từng nấc.
fn fmt_step_step(v: i16, _lang: Lang) -> String {
    ["13px", "16px", "21px", "26px"][v.clamp(0, 3) as usize].to_string()
}

/// Tooltip của slider mức mờ khi che: Nhẹ / Vừa / Mạnh.
fn fmt_blur_strength(v: i16, lang: Lang) -> String {
    match v.clamp(0, 2) {
        0 => t(lang, "Nhẹ", "Light"),
        1 => t(lang, "Vừa", "Medium"),
        _ => t(lang, "Mạnh", "Strong"),
    }
    .to_string()
}

/// Hàng thuộc tính phụ: 8 màu + 4 cỡ + tuỳ chọn theo ngữ cảnh.
fn attr_row(
    view: &Entity<ScreenshotEditorView>,
    state: &EditorState,
    pal: Palette,
    lang: Lang,
) -> gpui::AnyElement {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(4.0))
        .h(px(30.0));

    // Ngữ cảnh: annotation đang chọn thắng phím công cụ hiện hành.
    let selected_kind = state
        .selected_ann_id
        .and_then(|id| state.annotation(id))
        .map(|a| &a.kind);
    let is_blur_ctx = matches!(selected_kind, Some(AnnotationKind::Blur { .. }))
        || (selected_kind.is_none() && state.tool == DrawTool::Blur);
    let is_step_ctx = matches!(selected_kind, Some(AnnotationKind::StepNumber { .. }))
        || (selected_kind.is_none() && state.tool == DrawTool::StepNumber);
    let is_bubble_ctx = matches!(selected_kind, Some(AnnotationKind::SpeechBubble { .. }))
        || (selected_kind.is_none() && state.tool == DrawTool::SpeechBubble);
    let is_text_ctx = matches!(selected_kind, Some(AnnotationKind::Text { .. }))
        || (selected_kind.is_none() && state.tool == DrawTool::Text);

    // Blur không dùng màu/cỡ nét: chỉ hiện Mosaic/Làm mờ + mức độ, siêu gọn.
    if is_blur_ctx {
        let (cur_mode, cur_strength) = match selected_kind {
            Some(AnnotationKind::Blur { mode, strength, .. }) => (*mode, *strength),
            _ => (state.blur_mode, state.blur_strength),
        };
        let v = view.clone();
        row = row.child(chip(
            ("editor-blur-mode", 0),
            "Mosaic".to_string(),
            cur_mode == BlurMode::Mosaic,
            pal,
            move |_w, cx| v.update(cx, |this, cx| this.set_blur_mode(BlurMode::Mosaic, cx)),
        ));
        let v = view.clone();
        row = row.child(chip(
            ("editor-blur-mode", 1),
            t(lang, "Làm mờ", "Blur").to_string(),
            cur_mode == BlurMode::BoxBlur,
            pal,
            move |_w, cx| v.update(cx, |this, cx| this.set_blur_mode(BlurMode::BoxBlur, cx)),
        ));
        row = row.child(vert_sep(pal));
        let v = view.clone();
        row = row.child(
            div()
                .w(px(108.0))
                .flex_shrink_0()
                .child(CompactSteppedSlider {
                    id: "editor-blur-strength-slider".into(),
                    scale: Scale::Progressive,
                    steps: &[0, 1, 2],
                    value: cur_strength.min(2) as i16,
                    default: 1,
                    format: fmt_blur_strength,
                    on_change: Rc::new(move |val, cx| {
                        v.update(cx, |this, cx| {
                            this.set_blur_strength(val.clamp(0, 2) as u8, cx)
                        })
                    }),
                    disabled: false,
                    pal,
                    lang,
                }),
        );
        return row.into_any_element();
    }

    for (i, &rgb) in PRESET_COLORS.iter().enumerate() {
        let selected = state.current_color == rgb;
        let v = view.clone();
        row = row.child(
            div()
                .id(("editor-color", i))
                .w(px(15.0))
                .h(px(15.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(hex(rgb))
                .border_2()
                .border_color(if selected { pal.text } else { pal.border_strong })
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    v.update(cx, |this, cx| this.set_color(rgb, cx));
                }),
        );
    }

    row = row.child(vert_sep(pal));

    // Slider cỡ dùng chung (compact 116px): tooltip theo ngữ cảnh — chữ/
    // bong bóng đọc cỡ chữ, tem đọc bán kính tem, còn lại đọc bề dày nét.
    let size_format: fn(i16, Lang) -> String = if is_bubble_ctx || is_text_ctx {
        fmt_font_step
    } else if is_step_ctx {
        fmt_step_step
    } else {
        fmt_stroke_step
    };
    let v = view.clone();
    row = row.child(
        div()
            .w(px(116.0))
            .flex_shrink_0()
            .child(CompactSteppedSlider {
                id: "editor-size-slider".into(),
                scale: Scale::Progressive,
                steps: &[0, 1, 2, 3],
                value: state.size_level.min(3) as i16,
                default: 1,
                format: size_format,
                on_change: Rc::new(move |val, cx| {
                    v.update(cx, |this, cx| {
                        this.set_size_level(val.clamp(0, 3) as u8, cx)
                    })
                }),
                disabled: false,
                pal,
                lang,
            }),
    );

    if is_step_ctx {
        row = row.child(vert_sep(pal));
        row = row.child(
            div()
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .flex_shrink_0()
                .bg(hex(state.current_color))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .whitespace_nowrap()
                        .flex_shrink_0()
                        .text_color(hex(crate::app::screenshot_raster::contrast_ink_rgb(state.current_color)))
                        .child(format!("#{}", state.next_step)),
                ),
        );
        let v = view.clone();
        row = row.child(chip(
            ("editor-step-reset", 0),
            t(lang, "Về 1", "Reset").to_string(),
            false,
            pal,
            move |_w, cx| v.update(cx, |this, cx| this.reset_step(cx)),
        ));
    }

    if is_bubble_ctx {
        row = row.child(vert_sep(pal));
        let cur = match selected_kind {
            Some(AnnotationKind::SpeechBubble { style, .. }) => *style,
            _ => state.bubble_style,
        };
        for (idx, (style, vi, en)) in [
            (BubbleStyle::Light, "Sáng", "Light"),
            (BubbleStyle::Accent, "Màu", "Color"),
            (BubbleStyle::Dark, "Tối", "Dark"),
        ]
        .iter()
        .enumerate()
        {
            let v = view.clone();
            let st = *style;
            row = row.child(chip(
                ("editor-bubble-style", idx),
                t(lang, vi, en).to_string(),
                cur == st,
                pal,
                move |_w, cx| v.update(cx, |this, cx| this.set_bubble_style(st, cx)),
            ));
        }
    }

    row.into_any_element()
}

/// Dock công cụ góc dưới-phải vùng chọn: hàng 1 công cụ + lịch sử, hàng 2
/// thuộc tính theo ngữ cảnh (khi hiện), hàng 3 hành động kết thúc.
pub fn render_bottom_toolbar(
    view: Entity<ScreenshotEditorView>,
    state: &EditorState,
    pal: Palette,
    lang: Lang,
    screenshot_default_send: bool,
    _cx: &mut Context<ScreenshotEditorView>,
) -> gpui::AnyElement {
    let show_attr = shows_attr_row(state);
    let mut bar = div()
        .id("editor-bottom-toolbar")
        .w(px(BAR_W))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(8.0))
        .rounded(px(10.0))
        .bg(pal.glass)
        .border_1()
        .border_color(pal.border_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    let tools: [(DrawTool, IconKind); 11] = [
        (DrawTool::Select, IconKind::MousePointer),
        (DrawTool::Rect, IconKind::Square),
        (DrawTool::Ellipse, IconKind::Circle),
        (DrawTool::Arrow, IconKind::ArrowUpRight),
        (DrawTool::Line, IconKind::MinusLine),
        (DrawTool::Pen, IconKind::Pen),
        (DrawTool::Highlighter, IconKind::Highlighter),
        (DrawTool::Text, IconKind::TypeText),
        (DrawTool::SpeechBubble, IconKind::MessageBubble),
        (DrawTool::StepNumber, IconKind::HashBadge),
        (DrawTool::Blur, IconKind::BlurGrid),
    ];
    let mut main_row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .h(px(32.0));
    for (idx, (tool, icon_kind)) in tools.iter().enumerate() {
        main_row = main_row.child(tool_button(
            view.clone(),
            idx,
            *tool,
            *icon_kind,
            state.tool == *tool,
            pal,
            lang,
        ));
    }
    main_row = main_row.child(vert_sep(pal));
    main_row = main_row.child(small_icon_button(
        view.clone(),
        "editor-undo",
        IconKind::Undo,
        t(lang, "Hoàn tác (Ctrl+Z)", "Undo (Ctrl+Z)"),
        state.can_undo(),
        pal,
        SmallAction::Undo,
    ));
    main_row = main_row.child(small_icon_button(
        view.clone(),
        "editor-redo",
        IconKind::Redo,
        t(lang, "Làm lại (Ctrl+Y)", "Redo (Ctrl+Y)"),
        state.can_redo(),
        pal,
        SmallAction::Redo,
    ));
    main_row = main_row.child(small_icon_button(
        view.clone(),
        "editor-clear",
        IconKind::Trash,
        t(lang, "Xoá hết nét vẽ", "Clear all annotations"),
        !state.annotations.is_empty(),
        pal,
        SmallAction::Clear,
    ));

    // Hàng 3: hành động kết thúc tách riêng ở đáy dock, trái/phải cân đối.
    let att_label = t(lang, "Đính kèm", "Attach").to_string();
    let send_label = t(lang, "Gửi ngay", "Send").to_string();
    let mut left_group = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0();
    left_group = left_group.child(action_button(
        view.clone(),
        "editor-save",
        IconKind::Download,
        t(lang, "Lưu", "Save").to_string(),
        t(lang, "Lưu thành ảnh PNG (Ctrl+S)", "Save as PNG (Ctrl+S)"),
        false,
        pal,
        FinishActionOrCancel::Finish(FinishAction::Save),
        8.0,
    ));
    left_group = left_group.child(action_button(
        view.clone(),
        "editor-copy",
        IconKind::Copy,
        t(lang, "Chép", "Copy").to_string(),
        t(lang, "Sao chép ảnh vào bộ nhớ tạm (Ctrl+C)", "Copy image to clipboard (Ctrl+C)"),
        false,
        pal,
        FinishActionOrCancel::Finish(FinishAction::Copy),
        8.0,
    ));
    left_group = left_group.child(action_button(
        view.clone(),
        "editor-cancel",
        IconKind::Close,
        t(lang, "Huỷ", "Cancel").to_string(),
        t(lang, "Huỷ chụp (Esc)", "Cancel capture (Esc)"),
        false,
        pal,
        FinishActionOrCancel::Cancel,
        8.0,
    ));
    let mut right_group = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0();
    right_group = right_group.child(action_button(
        view.clone(),
        "editor-attach",
        IconKind::Paperclip,
        att_label,
        t(lang, "Đính kèm vào khung chat", "Attach to chat composer"),
        !screenshot_default_send,
        pal,
        FinishActionOrCancel::Finish(FinishAction::Attach),
        10.0,
    ));
    right_group = right_group.child(action_button(
        view.clone(),
        "editor-send",
        IconKind::Send,
        send_label,
        t(lang, "Gửi ngay vào cuộc trò chuyện", "Send immediately to chat"),
        screenshot_default_send,
        pal,
        FinishActionOrCancel::Finish(FinishAction::Send),
        10.0,
    ));
    let action_row = div()
        .border_t_1()
        .border_color(pal.line_soft)
        .pt(px(5.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(left_group)
        .child(right_group);

    bar = bar.child(main_row);
    if show_attr {
        bar = bar.child(
            div()
                .border_t_1()
                .border_color(pal.line_soft)
                .pt(px(5.0))
                .child(attr_row(&view, state, pal, lang)),
        );
    }
    bar = bar.child(action_row);
    bar.into_any_element()
}

/// Màu chữ tương phản nhanh cho badge (tương đương `contrast_ink_rgb` qua hex).
pub fn ink_on(rgb: u32) -> Hsla {
    hex(crate::app::screenshot_raster::contrast_ink_rgb(rgb))
}
