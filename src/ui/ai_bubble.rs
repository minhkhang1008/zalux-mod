//! Thẻ hội thoại riêng tư `@AI` ("Chỉ mình bạn thấy") hiển thị trực tiếp trong luồng chat GPUI:
//! - Tách biệt thị giác rõ ràng với bong bóng tin nhắn Zalo thật (thẻ căn giữa `max_w(640px)`,
//!   nền đặc `pal.surface` kèm viền sắc độ `accent` và bóng đổ nhẹ để luôn sắc nét trên mọi hình nền).
//! - Hỗ trợ đầy đủ cả 2 bảng màu **Obsidian Dark** và **Clean Light** qua `Palette`.
//! - Hiển thị câu hỏi gốc + ngữ cảnh trả lời/tệp đính kèm, tiến trình gọi công cụ (`steps`),
//!   nội dung Markdown (`TextView::markdown`: chữ đậm, danh sách, bảng, code block bôi đen copy được),
//!   chip trích dẫn tin nhắn gốc bấm nhảy thẳng tới vị trí trong lịch sử (kể cả khác hội thoại),
//!   và hàng nút thao tác: **Dừng**, **Mở cài đặt @AI**, **Sao chép**, **Chèn vào ô chat**.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, BoxShadow, ClipboardItem, ElementId, Entity, FontWeight,
    HighlightStyle, Overflow, SharedString, StyleRefinement, Window, div, point, px, rems,
};
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::tooltip::Tooltip;

use crate::app::types::{AiCitation, AiTurn, AppEvent, MsgPreviewModalState};
use crate::app::{AppStore, ai_agent, chat_actions, copy_to_clipboard, open_external};
use crate::i18n::{Lang, t};
use crate::ui::icons::{IconKind, icon};
use crate::ui::rich::extract_first_url;
use crate::ui::theme::{Palette, hexa, msg_font_px};

/// Gom khoảng trắng/xuống dòng về 1 dòng gọn và cắt an toàn theo ranh giới ký tự UTF-8.
fn compact_single_line(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_chars == 0 {
        return String::new();
    }
    let mut iter = collapsed.chars();
    let head: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Rút trích 1 dòng tóm tắt văn bản thuần dễ đọc từ Markdown để hiển thị khi thẻ `@AI` đang thu gọn.
fn plain_markdown_preview(md: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(md.len().min(512));
    let mut in_fence = false;
    for line in md.lines() {
        let tr = line.trim();
        if tr.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if tr.is_empty() {
            continue;
        }
        let stripped = if in_fence {
            tr
        } else {
            tr.trim_start_matches('#')
                .trim_start_matches('>')
                .trim_start_matches(['-', '*', '+'])
                .trim()
        };
        if stripped.is_empty() {
            continue;
        }
        if !cleaned.is_empty() {
            cleaned.push(' ');
        }
        // Gỡ ký hiệu trang trí Markdown cơ bản (`**`, `` ` ``, `[nhãn](url)`).
        let mut chars = stripped.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '*' | '`' | '~' => {}
                '[' => {
                    let mut label = String::new();
                    let mut closed_bracket = false;
                    for c in chars.by_ref() {
                        if c == ']' {
                            closed_bracket = true;
                            break;
                        }
                        label.push(c);
                    }
                    cleaned.push_str(&label);
                    if closed_bracket && chars.peek() == Some(&'(') {
                        let _ = chars.next();
                        for c in chars.by_ref() {
                            if c == ')' {
                                break;
                            }
                        }
                    }
                }
                _ => cleaned.push(ch),
            }
        }
        if cleaned.chars().count() >= max_chars.saturating_add(16) {
            break;
        }
    }
    compact_single_line(&cleaned, max_chars)
}

fn render_safe_delete_btn(
    store: &Entity<AppStore>,
    turn_id: i64,
    turn_key: &str,
    confirming_delete: bool,
    is_unconfigured: bool,
    lang: Lang,
    pal: Palette,
) -> AnyElement {
    let st_del = store.clone();
    if confirming_delete {
        let confirm_tip = t(
            lang,
            "Bấm lần nữa để xoá vĩnh viễn phản hồi @AI này",
            "Click again to permanently delete this @AI response",
        );
        let danger_bg = hexa(0xf05d67, if pal.is_dark { 0.20 } else { 0.13 });
        let danger_hover = hexa(0xf05d67, if pal.is_dark { 0.30 } else { 0.20 });
        let danger_border = hexa(0xf05d67, if pal.is_dark { 0.45 } else { 0.34 });
        div()
            .id(ElementId::Name(SharedString::from(format!(
                "ai-del-confirm-{turn_key}"
            ))))
            .h(px(25.0))
            .px(px(8.0))
            .rounded(px(7.0))
            .bg(danger_bg)
            .border_1()
            .border_color(danger_border)
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::BOLD)
            .text_color(pal.danger)
            .whitespace_nowrap()
            .flex_shrink_0()
            .cursor_pointer()
            .hover(move |s| s.bg(danger_hover))
            .tooltip(move |window, cx| Tooltip::new(confirm_tip).build(window, cx))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                ai_agent::request_or_confirm_delete_ai_turn(st_del.clone(), turn_id, cx);
            })
            .child(icon(IconKind::Trash, 12.0, pal.danger))
            .child(t(lang, "Xoá?", "Delete?"))
            .into_any_element()
    } else {
        let del_tip = if is_unconfigured {
            t(lang, "Xoá thẻ nhắc cấu hình này", "Dismiss this setup card")
        } else {
            t(
                lang,
                "Xoá phản hồi @AI (bấm 2 lần để tránh xoá nhầm)",
                "Delete @AI response (click twice to prevent accidental deletion)",
            )
        };
        let danger_hover_bg = hexa(0xf05d67, if pal.is_dark { 0.16 } else { 0.10 });
        let danger_fg = pal.danger;
        div()
            .id(ElementId::Name(SharedString::from(format!(
                "ai-del-{turn_key}"
            ))))
            .size(px(25.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .cursor_pointer()
            .hover(move |s| s.bg(danger_hover_bg))
            .tooltip(move |window, cx| Tooltip::new(del_tip).build(window, cx))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                ai_agent::request_or_confirm_delete_ai_turn(st_del.clone(), turn_id, cx);
            })
            .child(icon(IconKind::Trash, 12.5, if is_unconfigured { pal.muted } else { danger_fg.opacity(0.78) }))
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AiBtnVariant {
    Neutral,
    Accent,
    Danger,
}

#[allow(clippy::too_many_arguments)]
fn render_ai_action_btn(
    id: String,
    kind: IconKind,
    label: &'static str,
    tooltip: &'static str,
    variant: AiBtnVariant,
    pal: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let (bg, hover_bg, border, fg) = match variant {
        AiBtnVariant::Neutral => (
            pal.surface2,
            pal.surface3,
            pal.border,
            pal.text2,
        ),
        AiBtnVariant::Accent => (
            pal.accent_soft,
            hexa(pal.accent_rgb, if pal.is_dark { 0.26 } else { 0.18 }),
            pal.accent_border,
            pal.accent_fg,
        ),
        AiBtnVariant::Danger => (
            hexa(0xf05d67, if pal.is_dark { 0.15 } else { 0.10 }),
            hexa(0xf05d67, if pal.is_dark { 0.24 } else { 0.16 }),
            hexa(0xf05d67, if pal.is_dark { 0.36 } else { 0.28 }),
            pal.danger,
        ),
    };

    div()
        .id(ElementId::Name(SharedString::from(id)))
        .h(px(27.0))
        .px(px(9.5))
        .rounded(px(7.5))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(icon(kind, 12.5, fg))
        .child(label)
        .into_any_element()
}

fn build_markdown_view(
    md_id: ElementId,
    markdown_src: &str,
    body_fsz: f32,
    pal: Palette,
) -> AnyElement {
    let mut code_block_style = StyleRefinement::default()
        .bg(pal.surface2)
        .border_1()
        .border_color(pal.border)
        .rounded(px(9.0))
        .p(px(10.0))
        .max_h(px(320.0));
    code_block_style.overflow.y = Some(Overflow::Scroll);
    code_block_style.overflow.x = Some(Overflow::Scroll);

    let mut table_style = StyleRefinement::default()
        .border_1()
        .border_color(pal.border)
        .rounded(px(8.0));
    table_style.overflow.x = Some(Overflow::Scroll);

    let table_head_style = StyleRefinement::default()
        .bg(pal.surface2)
        .text_color(pal.text);

    let mut tv_style = TextViewStyle::default()
        .paragraph_gap(rems(0.5))
        .code_block(code_block_style)
        .table(table_style)
        .table_head(table_head_style)
        .inline_code(HighlightStyle {
            color: Some(pal.accent_fg),
            background_color: Some(pal.surface2),
            ..Default::default()
        });
    tv_style.is_dark = pal.is_dark;

    div()
        .w_full()
        .min_w(px(0.0))
        .child(
            TextView::markdown(md_id, SharedString::from(markdown_src.to_string()))
                .style(tv_style)
                .inline_code_style(
                    StyleRefinement::default()
                        .bg(pal.surface2)
                        .text_color(pal.accent_fg)
                        .px(px(4.5))
                        .py(px(1.0))
                        .rounded(px(5.0)),
                )
                .blockquote_style(
                    StyleRefinement::default()
                        .border_color(pal.accent_border)
                        .text_color(pal.text2),
                )
                .list_style(StyleRefinement::default().text_color(pal.accent_fg))
                .selectable(true)
                .scrollable(false)
                .text_size(px(body_fsz))
                .line_height(px((body_fsz * 1.48).round()))
                .text_color(pal.text)
                .on_link_click(|href, _ev, _win, _cx| {
                    let target = href.as_ref();
                    if target.starts_with("http://") || target.starts_with("https://") {
                        open_external(target);
                    }
                }),
        )
        .into_any_element()
}

fn render_citation_chip(
    store: &Entity<AppStore>,
    turn_thread_id: &str,
    chip_id: String,
    cit: &AiCitation,
    lang: Lang,
    pal: Palette,
) -> AnyElement {
    let is_cross_thread = !cit.thread_id.trim().is_empty() && cit.thread_id != turn_thread_id;
    let sender_label = if !cit.sender.trim().is_empty() {
        compact_single_line(&cit.sender, 28)
    } else {
        t(lang, "Tin nhắn", "Message").to_string()
    };
    let ts_label = ai_agent::fmt_ts_readable(cit.ts);
    let meta_prefix = if is_cross_thread && !cit.thread_name.trim().is_empty() {
        let th_short = compact_single_line(&cit.thread_name, 26);
        if ts_label.is_empty() {
            format!("[{th_short} · {sender_label}]:")
        } else {
            format!("[{th_short} · {sender_label} · {ts_label}]:")
        }
    } else if ts_label.is_empty() {
        format!("[{sender_label}]:")
    } else {
        format!("[{sender_label} · {ts_label}]:")
    };

    let snippet_short = if cit.snippet.trim().is_empty() {
        t(lang, "Xem tin nhắn gốc", "Jump to original message").to_string()
    } else {
        compact_single_line(&cit.snippet, 96)
    };

    let tip_text = if is_cross_thread {
        t(
            lang,
            "Chuyển tới hội thoại gốc và nhảy đến tin nhắn này",
            "Switch to source conversation and jump to this message",
        )
    } else {
        t(
            lang,
            "Nhảy tới tin nhắn gốc trong lịch sử chat",
            "Jump to original message in chat history",
        )
    };

    let st_cit = store.clone();
    let cit_tid = cit.thread_id.trim().to_string();
    let cit_tname = cit.thread_name.trim().to_string();
    let cit_mid = cit.msg_id.clone();
    let cit_cid = cit.cli_id.clone();
    let cit_ts = cit.ts;
    let cit_sender_full = cit.sender.trim().to_string();
    let cit_body_full = cit.snippet.clone();
    let turn_tid_owned = turn_thread_id.to_string();

    div()
        .id(ElementId::Name(SharedString::from(chip_id)))
        .w_full()
        .px(px(9.5))
        .py(px(5.5))
        .rounded(px(8.5))
        .bg(pal.surface2)
        .border_1()
        .border_color(pal.border)
        .flex()
        .items_center()
        .gap(px(6.5))
        .cursor_pointer()
        .hover(move |s| s.bg(pal.accent_soft).border_color(pal.accent_border))
        .tooltip(move |window, cx| Tooltip::new(tip_text).build(window, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let active_now = st_cit.read(cx).active.clone().unwrap_or_default();
            let target_tid = if cit_tid.is_empty() {
                turn_tid_owned.clone()
            } else {
                cit_tid.clone()
            };
            let fb = MsgPreviewModalState {
                title: if !cit_tname.is_empty() {
                    cit_tname.clone()
                } else {
                    t(lang, "Tin nhắn trích dẫn", "Cited message").to_string()
                },
                sender: if !cit_sender_full.is_empty() {
                    cit_sender_full.clone()
                } else {
                    t(lang, "Tin nhắn", "Message").to_string()
                },
                body: cit_body_full.clone(),
                url: extract_first_url(&cit_body_full).unwrap_or_default(),
                ts: cit_ts,
                hint: t(
                    lang,
                    "Tin nhắn trích dẫn nằm ngoài cửa sổ lịch sử đã tải",
                    "Cited message is outside the loaded history window",
                )
                .to_string(),
                restore_item: None,
            };

            if target_tid.is_empty() || target_tid == active_now {
                chat_actions::jump_to_with_preview(
                    st_cit.clone(),
                    cit_mid.clone(),
                    cit_cid.clone(),
                    cit_ts,
                    Some(fb),
                    cx,
                );
            } else {
                st_cit.update(cx, |s, cx| {
                    s.rail_tab = 0;
                    s.compact_sidebar_open = false;
                    s.collapsed_drawer_open = false;
                    cx.notify();
                });
                chat_actions::select_thread_for_jump(st_cit.clone(), target_tid, cx);
                let st_jump = st_cit.clone();
                let mid = cit_mid.clone();
                let cid = cit_cli_id_or_empty(&cit_cid);
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(140))
                        .await;
                    cx.update(|cx| {
                        chat_actions::jump_to_with_preview(
                            st_jump,
                            mid,
                            cid,
                            cit_ts,
                            Some(fb),
                            cx,
                        );
                    });
                })
                .detach();
            }
        })
        .child(
            div()
                .flex_shrink_0()
                .child(icon(
                    if is_cross_thread {
                        IconKind::ExternalLink
                    } else {
                        IconKind::Chat
                    },
                    12.0,
                    pal.accent_fg,
                )),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pal.accent_fg)
                        .child(meta_prefix),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(pal.text2)
                        .truncate()
                        .child(snippet_short),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .child(icon(IconKind::ChevronRight, 12.0, pal.muted)),
        )
        .into_any_element()
}

#[inline]
fn cit_cli_id_or_empty(cli_id: &str) -> String {
    cli_id.to_string()
}

/// Dựng một hàng thẻ trợ lý riêng tư `@AI` bên trong danh sách ảo hoá của khung hội thoại.
pub fn render_ai_turn_row(
    store: &Entity<AppStore>,
    turn: &AiTurn,
    pal: Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let _ = window;
    let (lang, body_fsz, confirming_delete) = {
        let s = store.read(cx);
        (
            s.lang(),
            msg_font_px(&s.shell_settings.font_size).clamp(13.0, 15.5),
            s.ai_confirm_del_id == Some(turn.id),
        )
    };

    let is_streaming = turn.status == "streaming";
    let is_error = turn.status == "error";
    let is_unconfigured = turn.status == "unconfigured";
    let turn_id = turn.id;
    let turn_key = format!("{}-{}", turn.id, turn.created_at);

    let card_border = if is_error {
        hexa(0xf05d67, if pal.is_dark { 0.40 } else { 0.30 })
    } else if is_streaming {
        hexa(pal.accent_rgb, if pal.is_dark { 0.48 } else { 0.36 })
    } else {
        hexa(pal.accent_rgb, if pal.is_dark { 0.34 } else { 0.26 })
    };

    let header_bg = if is_error {
        hexa(0xf05d67, if pal.is_dark { 0.09 } else { 0.05 })
    } else {
        hexa(pal.accent_rgb, if pal.is_dark { 0.10 } else { 0.06 })
    };

    // -----------------------------------------------------------------------
    // 0. Trạng thái THU GỌN (`turn.collapsed == true`): thanh 1 dòng gọn gàng, bấm để mở lại ngay
    // -----------------------------------------------------------------------
    if turn.collapsed {
        let prompt_short = if !turn.prompt.trim().is_empty() {
            compact_single_line(&turn.prompt, 52)
        } else if !turn.attachments_summary.trim().is_empty() {
            compact_single_line(&turn.attachments_summary, 44)
        } else {
            t(lang, "Phản hồi @AI", "@AI response").to_string()
        };

        let answer_preview = if is_streaming {
            t(lang, "Đang trả lời…", "Generating…").to_string()
        } else {
            plain_markdown_preview(&turn.response_md, 64)
        };

        let mut summary_row = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(6.5))
            .child(
                div()
                    .size(px(21.0))
                    .rounded(px(6.0))
                    .bg(pal.accent_soft)
                    .border_1()
                    .border_color(pal.accent_border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(icon(IconKind::Sparkles, 12.0, pal.accent_fg)),
            )
            .child(
                div()
                    .px(px(5.5))
                    .py(px(1.0))
                    .rounded(px(4.5))
                    .bg(pal.accent_soft)
                    .border_1()
                    .border_color(pal.accent_border)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(pal.accent_fg)
                    .flex_shrink_0()
                    .child("@AI"),
            );

        if is_streaming {
            summary_row = summary_row.child(
                div()
                    .size(px(6.5))
                    .rounded_full()
                    .bg(pal.accent)
                    .flex_shrink_0(),
            );
        } else if is_error {
            summary_row = summary_row.child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded_full()
                    .bg(hexa(0xf05d67, if pal.is_dark { 0.16 } else { 0.10 }))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pal.danger)
                    .flex_shrink_0()
                    .child(t(lang, "Lỗi", "Error")),
            );
        }

        let combined_line = if answer_preview.is_empty() {
            prompt_short
        } else {
            format!("{prompt_short}  —  {answer_preview}")
        };

        summary_row = summary_row.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(pal.text2)
                .truncate()
                .child(combined_line),
        );

        if !turn.citations.is_empty() {
            let cit_cnt = turn.citations.len();
            let cit_badge = if lang.is_en() {
                format!("{cit_cnt} refs")
            } else {
                format!("{cit_cnt} nguồn")
            };
            summary_row = summary_row.child(
                div()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(pal.surface2)
                    .border_1()
                    .border_color(pal.border)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pal.muted)
                    .flex_shrink_0()
                    .child(cit_badge),
            );
        }

        let st_expand_btn = store.clone();
        let expand_tip = t(
            lang,
            "Mở rộng lại toàn bộ câu trả lời của @AI",
            "Expand full @AI response",
        );
        let expand_btn = div()
            .id(ElementId::Name(SharedString::from(format!(
                "ai-expand-{turn_key}"
            ))))
            .h(px(25.0))
            .px(px(8.5))
            .rounded(px(7.0))
            .bg(pal.surface2)
            .border_1()
            .border_color(pal.border)
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(pal.accent_fg)
            .whitespace_nowrap()
            .flex_shrink_0()
            .cursor_pointer()
            .hover(move |s| s.bg(pal.accent_soft).border_color(pal.accent_border))
            .tooltip(move |window, cx| Tooltip::new(expand_tip).build(window, cx))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                ai_agent::toggle_ai_turn_collapsed_now(st_expand_btn.clone(), turn_id, cx);
            })
            .child(icon(IconKind::ChevronDown, 12.0, pal.accent_fg))
            .child(t(lang, "Mở rộng", "Expand"));

        let del_btn = render_safe_delete_btn(
            store,
            turn_id,
            &turn_key,
            confirming_delete,
            is_unconfigured,
            lang,
            pal,
        );

        let st_expand_bar = store.clone();
        let collapsed_hover_bg = hexa(pal.accent_rgb, if pal.is_dark { 0.11 } else { 0.06 });
        let collapsed_card = div()
            .id(ElementId::Name(SharedString::from(format!(
                "ai-card-collapsed-{turn_key}"
            ))))
            .w_full()
            .max_w(px(640.0))
            .px(px(11.5))
            .py(px(7.0))
            .rounded(px(11.5))
            .bg(pal.surface)
            .border_1()
            .border_color(card_border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(collapsed_hover_bg))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                ai_agent::toggle_ai_turn_collapsed_now(st_expand_bar.clone(), turn_id, cx);
            })
            .child(summary_row)
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(expand_btn)
                    .child(del_btn),
            );

        return div()
            .w_full()
            .px(px(16.0))
            .py(px(4.0))
            .flex()
            .justify_center()
            .child(collapsed_card)
            .into_any_element();
    }

    // -----------------------------------------------------------------------
    // 1. Header bar: Sparkles + "Trợ lý @AI" + "Chỉ mình bạn thấy" + Thời gian + [×]
    // -----------------------------------------------------------------------
    let ts_text = ai_agent::fmt_ts_readable(turn.created_at);
    let mut header_left = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(7.0))
        .child(
            div()
                .size(px(22.0))
                .rounded(px(6.5))
                .bg(pal.accent_soft)
                .border_1()
                .border_color(pal.accent_border)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(icon(IconKind::Sparkles, 13.0, pal.accent_fg)),
        )
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::BOLD)
                .text_color(pal.text)
                .child(t(lang, "Trợ lý @AI", "@AI Assistant")),
        )
        .child(
            div()
                .px(px(7.5))
                .py(px(2.0))
                .rounded_full()
                .bg(pal.surface2)
                .border_1()
                .border_color(pal.border)
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon(IconKind::EyeOff, 11.0, pal.muted))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(pal.muted)
                        .child(t(lang, "Chỉ mình bạn thấy", "Only visible to you")),
                ),
        );

    if is_error {
        header_left = header_left.child(
            div()
                .px(px(7.0))
                .py(px(1.5))
                .rounded_full()
                .bg(hexa(0xf05d67, if pal.is_dark { 0.16 } else { 0.10 }))
                .border_1()
                .border_color(hexa(0xf05d67, 0.34))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pal.danger)
                .child(t(lang, "Lỗi", "Error")),
        );
    }

    if !ts_text.is_empty() {
        header_left = header_left.child(
            div()
                .text_size(px(11.0))
                .text_color(pal.faint)
                .child(ts_text),
        );
    }

    let st_collapse_hdr = store.clone();
    let hdr_collapse_tip = t(
        lang,
        "Bấm để thu gọn phản hồi @AI (giữ nguyên nội dung)",
        "Click to collapse @AI response (keeps content intact)",
    );
    let header_left_clickable = div()
        .id(ElementId::Name(SharedString::from(format!(
            "ai-hdr-left-{turn_key}"
        ))))
        .flex_1()
        .min_w(px(0.0))
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(hdr_collapse_tip).build(window, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            ai_agent::toggle_ai_turn_collapsed_now(st_collapse_hdr.clone(), turn_id, cx);
        })
        .child(header_left);

    let st_collapse_btn = store.clone();
    let collapse_tip = t(
        lang,
        "Thu gọn thẻ @AI thành 1 dòng gọn (không xoá nội dung)",
        "Collapse @AI card into a single compact row (does not delete content)",
    );
    let collapse_btn = div()
        .id(ElementId::Name(SharedString::from(format!(
            "ai-collapse-{turn_key}"
        ))))
        .h(px(25.0))
        .px(px(8.5))
        .rounded(px(7.0))
        .bg(pal.surface2)
        .border_1()
        .border_color(pal.border)
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(pal.text2)
        .whitespace_nowrap()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| {
            s.bg(pal.accent_soft)
                .border_color(pal.accent_border)
                .text_color(pal.accent_fg)
        })
        .tooltip(move |window, cx| Tooltip::new(collapse_tip).build(window, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            ai_agent::toggle_ai_turn_collapsed_now(st_collapse_btn.clone(), turn_id, cx);
        })
        .child(icon(IconKind::ChevronUp, 12.0, pal.muted))
        .child(t(lang, "Thu gọn", "Collapse"));

    let del_btn = render_safe_delete_btn(
        store,
        turn_id,
        &turn_key,
        confirming_delete,
        is_unconfigured,
        lang,
        pal,
    );

    let header_bar = div()
        .w_full()
        .px(px(13.0))
        .py(px(8.5))
        .bg(header_bg)
        .border_b_1()
        .border_color(pal.line_soft)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(header_left_clickable)
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(collapse_btn)
                .child(del_btn),
        );

    // -----------------------------------------------------------------------
    // 2. User query block (+ reply_preview / attachments_summary chips)
    // -----------------------------------------------------------------------
    let mut body_col = div()
        .w_full()
        .px(px(13.0))
        .py(px(11.0))
        .flex()
        .flex_col()
        .gap(px(9.5));

    if !turn.prompt.trim().is_empty()
        || !turn.reply_preview.trim().is_empty()
        || !turn.attachments_summary.trim().is_empty()
    {
        let mut query_box = div()
            .w_full()
            .px(px(10.5))
            .py(px(7.5))
            .rounded(px(9.5))
            .bg(pal.surface2)
            .border_l_2()
            .border_color(pal.accent)
            .flex()
            .flex_col()
            .gap(px(5.0));

        if !turn.prompt.trim().is_empty() {
            query_box = query_box.child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(6.5))
                    .child(
                        div()
                            .mt(px(1.0))
                            .px(px(5.5))
                            .py(px(1.0))
                            .rounded(px(4.5))
                            .bg(pal.accent_soft)
                            .border_1()
                            .border_color(pal.accent_border)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(pal.accent_fg)
                            .flex_shrink_0()
                            .child("@AI"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(pal.text)
                            .whitespace_normal()
                            .child(turn.prompt.clone()),
                    ),
            );
        }

        let has_reply_ctx = !turn.reply_preview.trim().is_empty();
        let has_att_ctx = !turn.attachments_summary.trim().is_empty();
        if has_reply_ctx || has_att_ctx {
            let mut ctx_chips = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));

            if has_reply_ctx {
                let reply_short = compact_single_line(&turn.reply_preview, 84);
                ctx_chips = ctx_chips.child(
                    div()
                        .max_w_full()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(pal.surface)
                        .border_1()
                        .border_color(pal.border)
                        .flex()
                        .items_center()
                        .gap(px(4.5))
                        .child(icon(IconKind::Reply, 11.0, pal.accent_fg))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .text_size(px(11.0))
                                .text_color(pal.muted)
                                .truncate()
                                .child(reply_short),
                        ),
                );
            }

            if has_att_ctx {
                let att_short = compact_single_line(&turn.attachments_summary, 72);
                ctx_chips = ctx_chips.child(
                    div()
                        .max_w_full()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(pal.surface)
                        .border_1()
                        .border_color(pal.border)
                        .flex()
                        .items_center()
                        .gap(px(4.5))
                        .child(icon(IconKind::Paperclip, 11.0, pal.accent_fg))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .text_size(px(11.0))
                                .text_color(pal.muted)
                                .truncate()
                                .child(att_short),
                        ),
                );
            }

            query_box = query_box.child(ctx_chips);
        }

        body_col = body_col.child(query_box);
    }

    // -----------------------------------------------------------------------
    // 3. Tool execution progress steps (`!turn.steps.is_empty()`)
    // -----------------------------------------------------------------------
    if !turn.steps.is_empty() {
        let step_total = turn.steps.len();
        let mut steps_wrap = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.0));

        for (idx, step_label) in turn.steps.iter().enumerate() {
            let is_active_step = is_streaming && idx + 1 == step_total;
            let chip_bg = if is_active_step {
                pal.accent_soft
            } else {
                pal.surface2
            };
            let chip_border = if is_active_step {
                pal.accent_border
            } else {
                pal.border
            };
            let chip_fg = if is_active_step {
                pal.accent_fg
            } else {
                pal.muted
            };
            let indicator: AnyElement = if is_active_step {
                div()
                    .size(px(6.5))
                    .rounded_full()
                    .bg(pal.accent)
                    .flex_shrink_0()
                    .into_any_element()
            } else {
                div()
                    .flex_shrink_0()
                    .child(icon(IconKind::Check, 11.0, pal.green))
                    .into_any_element()
            };

            steps_wrap = steps_wrap.child(
                div()
                    .max_w_full()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded_full()
                    .bg(chip_bg)
                    .border_1()
                    .border_color(chip_border)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(indicator)
                    .child(
                        div()
                            .min_w(px(0.0))
                            .text_size(px(11.0))
                            .font_weight(if is_active_step {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(chip_fg)
                            .truncate()
                            .child(compact_single_line(step_label, 88)),
                    ),
            );
        }

        body_col = body_col.child(steps_wrap);
    }

    // -----------------------------------------------------------------------
    // 4. Response body (Markdown hoặc trạng thái đang suy nghĩ & tra cứu)
    // -----------------------------------------------------------------------
    if is_streaming && turn.response_md.trim().is_empty() {
        let status_label = if turn.steps.is_empty() {
            t(lang, "Đang suy nghĩ & tra cứu…", "Thinking & searching…")
        } else {
            t(lang, "Đang tổng hợp câu trả lời…", "Synthesizing answer…")
        };
        body_col = body_col.child(
            div()
                .w_full()
                .py(px(3.0))
                .flex()
                .items_center()
                .gap(px(7.5))
                .child(
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(pal.accent)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(pal.muted)
                        .child(status_label),
                ),
        );
    } else if !turn.response_md.trim().is_empty() {
        let md_id = ElementId::Name(SharedString::from(format!("ai-md-{turn_key}")));
        body_col = body_col.child(build_markdown_view(md_id, &turn.response_md, body_fsz, pal));
    }

    // -----------------------------------------------------------------------
    // 5. Clickable Citation Chips (`!turn.citations.is_empty()`)
    // -----------------------------------------------------------------------
    if !turn.citations.is_empty() {
        let mut cit_list = div().w_full().flex().flex_col().gap(px(4.5));
        for (c_idx, cit) in turn.citations.iter().enumerate() {
            let chip_id = format!("ai-cit-{turn_key}-{c_idx}");
            cit_list = cit_list.child(render_citation_chip(
                store,
                &turn.thread_id,
                chip_id,
                cit,
                lang,
                pal,
            ));
        }

        body_col = body_col.child(
            div()
                .w_full()
                .pt(px(7.0))
                .border_t_1()
                .border_color(pal.line_soft)
                .flex()
                .flex_col()
                .gap(px(5.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(icon(IconKind::Link, 11.5, pal.muted))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pal.muted)
                                .child(t(
                                    lang,
                                    "Nguồn tin nhắn tìm thấy",
                                    "Matched messages",
                                )),
                        ),
                )
                .child(cit_list),
        );
    }

    // -----------------------------------------------------------------------
    // 6. Action footer: Dừng / Mở cài đặt @AI / Sao chép / Chèn vào ô chat
    // -----------------------------------------------------------------------
    let has_usable_md = !turn.response_md.trim().is_empty() && !is_unconfigured;
    let show_open_settings = is_unconfigured || is_error;
    if is_streaming || show_open_settings || has_usable_md {
        let mut left_btns = div().flex().flex_wrap().items_center().gap(px(6.0));
        let mut right_btns = div().flex().flex_wrap().items_center().gap(px(6.0));

        if is_streaming {
            let st_stop = store.clone();
            left_btns = left_btns.child(render_ai_action_btn(
                format!("ai-stop-{turn_key}"),
                IconKind::Close,
                t(lang, "Dừng", "Stop"),
                t(lang, "Dừng phản hồi @AI đang chạy", "Stop active @AI response"),
                AiBtnVariant::Danger,
                pal,
                move |_window, cx| {
                    ai_agent::stop_active_ai_turn(&st_stop, cx);
                },
            ));
        }

        if show_open_settings {
            let st_cfg = store.clone();
            left_btns = left_btns.child(render_ai_action_btn(
                format!("ai-cfg-{turn_key}"),
                IconKind::Settings,
                t(lang, "Mở cài đặt @AI", "Open @AI Settings"),
                t(
                    lang,
                    "Mở Thiết lập → Hệ thống → Trợ lý @AI",
                    "Open Settings → System → @AI Assistant",
                ),
                AiBtnVariant::Accent,
                pal,
                move |_window, cx| {
                    st_cfg.update(cx, |s, cx| {
                        s.close_popovers();
                        s.settings_open = true;
                        s.settings_target_tab = Some(4);
                        s.open_ai_settings_subview = true;
                        cx.notify();
                    });
                },
            ));
        }

        if has_usable_md {
            let st_copy = store.clone();
            let md_for_copy = turn.response_md.clone();
            right_btns = right_btns.child(render_ai_action_btn(
                format!("ai-copy-{turn_key}"),
                IconKind::Copy,
                t(lang, "Sao chép", "Copy"),
                t(
                    lang,
                    "Sao chép nội dung trả lời vào clipboard",
                    "Copy response to clipboard",
                ),
                AiBtnVariant::Neutral,
                pal,
                move |_window, cx| {
                    let ok = copy_to_clipboard(&md_for_copy);
                    if !ok {
                        cx.write_to_clipboard(ClipboardItem::new_string(md_for_copy.clone()));
                    }
                    st_copy.update(cx, |s, cx| {
                        let msg = t(
                            s.lang(),
                            "Đã sao chép phản hồi @AI",
                            "Copied @AI response",
                        );
                        s.show_toast(msg, false, cx);
                    });
                },
            ));

            let st_ins = store.clone();
            let md_for_insert = turn.response_md.trim().to_string();
            right_btns = right_btns.child(render_ai_action_btn(
                format!("ai-ins-{turn_key}"),
                IconKind::Reply,
                t(lang, "Chèn vào ô chat", "Insert into chat"),
                t(
                    lang,
                    "Đưa nội dung vào ô soạn tin để bạn kiểm tra trước khi gửi",
                    "Insert into the message composer to review before sending",
                ),
                AiBtnVariant::Accent,
                pal,
                move |_window, cx| {
                    st_ins.update(cx, |s, cx| {
                        if s.is_active_group_send_locked() {
                            let msg = t(
                                s.lang(),
                                "Nhóm này đang khoá quyền gửi tin nhắn",
                                "Sending messages is locked in this group",
                            );
                            s.show_toast(msg, true, cx);
                            return;
                        }
                        cx.emit(AppEvent::ComposerInsertText(md_for_insert.clone()));
                        let msg = t(
                            s.lang(),
                            "Đã chèn vào ô chat — kiểm tra trước khi gửi",
                            "Inserted into chat box — review before sending",
                        );
                        s.show_toast(msg, false, cx);
                    });
                },
            ));
        }

        body_col = body_col.child(
            div()
                .w_full()
                .pt(px(8.0))
                .border_t_1()
                .border_color(pal.line_soft)
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(left_btns)
                .child(right_btns),
        );
    }

    let card = div()
        .id(ElementId::Name(SharedString::from(format!(
            "ai-card-{turn_key}"
        ))))
        .w_full()
        .max_w(px(640.0))
        .rounded(px(14.0))
        .bg(pal.surface)
        .border_1()
        .border_color(card_border)
        .shadow(vec![BoxShadow {
            color: hexa(0x000000, if pal.is_dark { 0.30 } else { 0.09 }),
            offset: point(px(0.0), px(4.0)),
            blur_radius: px(16.0),
            spread_radius: px(0.0),
            inset: false,
        }])
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(header_bar)
        .child(body_col);

    div()
        .w_full()
        .px(px(16.0))
        .py(px(6.0))
        .flex()
        .justify_center()
        .child(card)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{compact_single_line, plain_markdown_preview};

    #[test]
    fn compact_single_line_collapses_whitespace_and_truncates_utf8_safely() {
        assert_eq!(
            compact_single_line("  Số tài khoản\n  Vietcombank:\t0071001234567  ", 60),
            "Số tài khoản Vietcombank: 0071001234567"
        );
        assert_eq!(
            compact_single_line("Nguyễn Văn Ánh gửi chứng từ thanh toán đợt 2", 14),
            "Nguyễn Văn Ánh…"
        );
        assert_eq!(compact_single_line("ngắn", 0), "");
    }

    #[test]
    fn plain_markdown_preview_strips_formatting_for_collapsed_summary() {
        let md = "### Kết quả tra cứu\n- Số tài khoản **Vietcombank**: `0071001234567`\n- Xem [biên lai](https://example.com/rcpt)";
        let preview = plain_markdown_preview(md, 100);
        assert_eq!(
            preview,
            "Kết quả tra cứu Số tài khoản Vietcombank: 0071001234567 Xem biên lai"
        );
    }
}
