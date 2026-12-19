//! Tự động nhận diện và hiển thị Markdown + công thức toán LaTeX (`$...$`, `$$...$$`,
//! `\(...\)`, `\[...\]`) trong bong bóng tin nhắn thuần GPUI (`TextView::markdown`),
//! giữ nguyên hoàn toàn dữ liệu `api::Message` gốc, kèm nút chuyển qua lại với văn bản thuần
//! (`Plain text` ↔ `Markdown`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock, RwLock};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ElementId, Entity, FontWeight, HighlightStyle, Hsla, MouseButton, Overflow,
    SharedString, StyleRefinement, div, rems,
};
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::tooltip::Tooltip;

use crate::api;
use crate::app::{AppStore, copy_to_clipboard, social_actions};
use crate::i18n::{Lang, t};
use crate::message_code;
use crate::ui::common::{MentionSegment, TextLinkPart, split_mentions, split_urls};
use crate::ui::icons::{IconKind, icon};
use crate::ui::theme::{Palette, hexa};
use crate::ui::zoom::px;

// ---------------------------------------------------------------------------
// Trạng thái chuyển Plain text theo từng tin nhắn & bộ đệm 120Hz có giới hạn
// ---------------------------------------------------------------------------

const MAX_PREPARED_CACHE: usize = 512;

fn plain_overrides() -> &'static RwLock<HashSet<String>> {
    static SET: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| RwLock::new(HashSet::new()))
}

#[derive(Clone, Debug)]
struct PreparedMarkdown {
    markdown: SharedString,
    fit_em_units: f32,
    force_wide: bool,
}

impl PreparedMarkdown {
    fn natural_width_px(&self, font_px: f32, max_inner_w: f32) -> f32 {
        let cap = max_inner_w.max(120.0);
        if self.force_wide {
            return cap;
        }
        (self.fit_em_units * font_px + 28.0).clamp(120.0, cap)
    }
}

struct PreparedCache {
    map: HashMap<(u64, usize), Arc<PreparedMarkdown>>,
    order: VecDeque<(u64, usize)>,
}

impl PreparedCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, key: (u64, usize)) -> Option<Arc<PreparedMarkdown>> {
        self.map.get(&key).cloned()
    }

    fn insert(&mut self, key: (u64, usize), value: Arc<PreparedMarkdown>) {
        if !self.map.contains_key(&key) {
            while self.map.len() >= MAX_PREPARED_CACHE {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                } else {
                    self.map.clear();
                    break;
                }
            }
            self.order.push_back(key);
        }
        self.map.insert(key, value);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

fn prepared_cache() -> &'static RwLock<PreparedCache> {
    static CACHE: OnceLock<RwLock<PreparedCache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(PreparedCache::new()))
}

pub(super) fn clear_caches() {
    if let Ok(mut g) = plain_overrides().write() {
        g.clear();
    }
    if let Ok(mut g) = prepared_cache().write() {
        g.clear();
    }
}

/// Khoá ổn định cho trạng thái bật/tắt Plain text của từng tin nhắn
/// (ưu tiên `cli_id` để không mất trạng thái khi tin optimistic nhận ACK từ máy chủ).
pub(super) fn stable_msg_key(msg: &api::Message) -> String {
    let cid = msg.cli_id.trim();
    if !cid.is_empty() && cid != "0" {
        return format!("c:{cid}");
    }
    let mid = msg.id.trim();
    if !mid.is_empty() && mid != "0" {
        return format!("i:{mid}");
    }
    format!("t:{}:{:x}", msg.ts, super::hash_u64(&msg.text))
}

pub(super) fn is_plain_override(key: &str) -> bool {
    plain_overrides()
        .read()
        .map(|s| s.contains(key))
        .unwrap_or(false)
}

pub(super) fn toggle_plain_override(key: &str) -> bool {
    let Ok(mut set) = plain_overrides().write() else {
        return false;
    };
    if set.remove(key) {
        false
    } else {
        set.insert(key.to_string());
        true
    }
}

fn cached_prepare_markdown(text: &str) -> Arc<PreparedMarkdown> {
    let key = (super::hash_u64(text), text.len());
    if let Ok(g) = prepared_cache().read() {
        if let Some(hit) = g.get(key) {
            return hit;
        }
    }
    let built = Arc::new(prepare_markdown(text));
    if let Ok(mut g) = prepared_cache().write() {
        g.insert(key, built.clone());
    }
    built
}

// ---------------------------------------------------------------------------
// Bộ nhận diện Markdown & LaTeX Math (tránh false-positive cho tin chat thường)
// ---------------------------------------------------------------------------

/// Trả về `true` nếu tin nhắn có định dạng Markdown/LaTeX hoặc khối mã fenced (để hiện nút
/// chuyển về `Plain text` trên bong bóng).
pub(super) fn is_formattable_message(text: &str) -> bool {
    looks_like_markdown(text) || message_code::spans(text).iter().any(|s| s.block)
}

/// Nhận diện tin nhắn có cú pháp Markdown hoặc công thức toán LaTeX thực sự.
pub(super) fn looks_like_markdown(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    if !text.bytes().any(|b| {
        matches!(
            b,
            b'*' | b'_' | b'~' | b'#' | b'>' | b'|' | b'$' | b'\\' | b'[' | b'-' | b'+' | b'1'..=b'9'
        )
    }) {
        return false;
    }

    // Che khối mã & inline code bằng khoảng trắng cùng độ dài byte để không nhận nhầm.
    let prose_cow = message_code::prose(text);
    let prose = prose_cow.as_ref();

    // 1. Công thức toán LaTeX ($$...$$, \[...\], \(...\), $...$)
    if contains_latex_math(prose) {
        return true;
    }

    // 2. Đường link Markdown `[label](https://...)`
    if contains_markdown_link(prose) {
        return true;
    }

    // 3. Cấu trúc theo dòng: Heading, List, Task list, Blockquote, GFM Table
    let lines: Vec<&str> = prose.split('\n').collect();
    let mut dash_list_count = 0usize;
    let mut ordered_list_count = 0usize;
    for (idx, &line) in lines.iter().enumerate() {
        let lead = line.bytes().take_while(|&b| b == b' ').count();
        let trimmed = &line[lead..];
        if trimmed.is_empty() {
            continue;
        }
        // ATX Heading: `#{1,6} text`
        if lead <= 3 {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes)
                && trimmed.as_bytes().get(hashes) == Some(&b' ')
                && !trimmed[hashes + 1..].trim().is_empty()
            {
                return true;
            }
        }
        // Blockquote: `> text` (có dấu cách sau `>`, tránh emoticon `>_<`)
        if lead <= 3
            && trimmed.starts_with("> ")
            && !trimmed[2..].trim().is_empty()
        {
            return true;
        }
        // Task list: `- [ ] ...` / `* [x] ...`
        if lead <= 6 && is_task_list_line(trimmed) {
            return true;
        }
        // Unordered `* ` hoặc `+ ` bullet list
        if lead <= 6
            && (trimmed.starts_with("* ") || trimmed.starts_with("+ "))
            && !trimmed[2..].trim().is_empty()
        {
            return true;
        }
        // Unordered `- ` bullet list (cần ≥ 2 dòng để tránh câu đơn `- Mai họp 9h`)
        if lead <= 6 && trimmed.starts_with("- ") && !trimmed[2..].trim().is_empty() {
            dash_list_count += 1;
            if dash_list_count >= 2 {
                return true;
            }
        }
        // Ordered list `1. ...` (cần ≥ 2 dòng và số hợp lý ≤ 99 để tránh `2026. Năm mới`)
        if lead <= 6 && is_ordered_list_line(trimmed, true) {
            ordered_list_count += 1;
            if ordered_list_count >= 2 {
                return true;
            }
        }
        // GFM Table: dòng hiện tại có `|` và dòng kế tiếp là delimiter `| --- |`
        if line.contains('|')
            && lines
                .get(idx + 1)
                .is_some_and(|next| is_gfm_table_delimiter(next))
        {
            return true;
        }
    }

    // 4. Định dạng inline trên phần văn bản ngoài URL (`**bold**`, `__bold__`, `~~strike~~`, `*italic*`, `_italic_`)
    for part in split_urls(prose) {
        if let TextLinkPart::Plain(seg) = part {
            if contains_inline_markdown(seg) {
                return true;
            }
        }
    }

    false
}

fn is_task_list_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    else {
        return false;
    };
    (rest.starts_with("[ ] ") || rest.starts_with("[x] ") || rest.starts_with("[X] "))
        && !rest[4..].trim().is_empty()
}

fn is_ordered_list_line(trimmed: &str, max_two_digits: bool) -> bool {
    let bytes = trimmed.as_bytes();
    let mut d = 0usize;
    while d < bytes.len() && bytes[d].is_ascii_digit() {
        d += 1;
    }
    if d == 0 || (max_two_digits && d > 2) || d + 1 >= bytes.len() {
        return false;
    }
    bytes[d] == b'.' && bytes[d + 1] == b' ' && !trimmed[d + 2..].trim().is_empty()
}

fn is_gfm_table_delimiter(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('-') || !t.contains('|') {
        return false;
    }
    let cells: Vec<&str> = t.trim_matches('|').split('|').collect();
    if cells.is_empty() {
        return false;
    }
    cells.iter().all(|cell| {
        let c = cell.trim();
        if c.is_empty() {
            return false;
        }
        let inner = c.strip_prefix(':').unwrap_or(c);
        let inner = inner.strip_suffix(':').unwrap_or(inner);
        inner.len() >= 3 && inner.bytes().all(|b| b == b'-')
    })
}

fn contains_markdown_link(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while let Some(rel) = text[i..].find('[') {
        let open = i + rel;
        let Some(close_rel) = text[open + 1..].find("](") else {
            break;
        };
        let label = &text[open + 1..open + 1 + close_rel];
        let url_start = open + 1 + close_rel + 2;
        if !label.trim().is_empty() && !label.contains('\n') && !label.contains('[') {
            if let Some(end_rel) = text[url_start..].find(')') {
                let url = text[url_start..url_start + end_rel].trim();
                if (url.starts_with("https://")
                    || url.starts_with("http://")
                    || url.starts_with("mailto:"))
                    && !url.contains(char::is_whitespace)
                {
                    return true;
                }
            }
        }
        i = open + 1;
        if i >= bytes.len() {
            break;
        }
    }
    false
}

fn is_escaped(text: &str, idx: usize) -> bool {
    let bytes = text.as_bytes();
    let mut backslashes = 0usize;
    let mut i = idx;
    while i > 0 && bytes[i - 1] == b'\\' {
        backslashes += 1;
        i -= 1;
    }
    backslashes % 2 == 1
}

fn has_latex_math_signal(inner: &str) -> bool {
    if inner.contains('^')
        || inner.contains('_')
        || inner.contains('{')
        || inner.contains('}')
        || inner.contains('=')
        || inner.contains('<')
        || inner.contains('>')
        || inner.contains('±')
        || inner.contains('×')
        || inner.contains('÷')
        || inner.contains('≤')
        || inner.contains('≥')
        || inner.contains('≠')
        || inner.contains('≈')
        || inner.contains('∞')
        || inner.contains('√')
    {
        return true;
    }
    let bytes = inner.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'\\' {
            if let Some(&next) = bytes.get(i + 1) {
                if next.is_ascii_alphabetic() || matches!(next, b' ' | b',' | b';' | b':' | b'!') {
                    return true;
                }
            }
        }
    }
    false
}

/// Kiểm tra có khớp `$...$` hợp lệ tại `start` (chỉ số byte của dấu `$` mở).
/// Trả về `Some((inner_start, inner_end, close_end))` nếu là công thức toán inline hợp lệ.
fn match_inline_dollar_math(text: &str, start: usize) -> Option<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'$') || is_escaped(text, start) {
        return None;
    }
    // Không phải `$$`
    if bytes.get(start + 1) == Some(&b'$') {
        return None;
    }
    // Không đứng ngay sau chữ số (`10$`)
    if start > 0 && bytes[start - 1].is_ascii_digit() {
        return None;
    }
    let inner_start = start + 1;
    let first_ch = text[inner_start..].chars().next()?;
    if first_ch.is_whitespace() {
        return None;
    }
    let mut i = inner_start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            return None;
        }
        if b == b'$' && !is_escaped(text, i) {
            if bytes.get(i + 1) == Some(&b'$') {
                return None;
            }
            let inner = &text[inner_start..i];
            if inner.is_empty() {
                return None;
            }
            if inner.chars().next_back().is_some_and(char::is_whitespace) {
                return None;
            }
            // Không theo sau bởi chữ số (`$5-$10`)
            if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                return None;
            }
            if has_latex_math_signal(inner) {
                return Some((inner_start, i, i + 1));
            }
            return None;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn contains_latex_math(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' && !is_escaped(text, i) {
            if bytes.get(i + 1) == Some(&b'$') {
                if let Some(rel) = find_unescaped(&text[i + 2..], "$$") {
                    if !text[i + 2..i + 2 + rel].trim().is_empty() {
                        return true;
                    }
                    i += 2 + rel + 2;
                    continue;
                }
            } else if let Some((_, _, end)) = match_inline_dollar_math(text, i) {
                let _ = end;
                return true;
            }
        } else if bytes[i] == b'\\' && !is_escaped(text, i) {
            if bytes.get(i + 1) == Some(&b'[') {
                if let Some(rel) = find_unescaped(&text[i + 2..], "\\]") {
                    if !text[i + 2..i + 2 + rel].trim().is_empty() {
                        return true;
                    }
                }
            } else if bytes.get(i + 1) == Some(&b'(') {
                if let Some(rel) = find_unescaped(&text[i + 2..], "\\)") {
                    if !text[i + 2..i + 2 + rel].trim().is_empty() {
                        return true;
                    }
                }
            }
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn find_unescaped(hay: &str, needle: &str) -> Option<usize> {
    let mut off = 0usize;
    while let Some(rel) = hay[off..].find(needle) {
        let pos = off + rel;
        if !is_escaped(hay, pos) {
            return Some(pos);
        }
        off = pos + needle.len();
    }
    None
}

fn prev_char(s: &str, byte_idx: usize) -> Option<char> {
    s[..byte_idx].chars().next_back()
}

fn next_char(s: &str, byte_idx: usize) -> Option<char> {
    s[byte_idx..].chars().next()
}

fn contains_inline_markdown(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &seg[i..];
        if (rest.starts_with("**") || rest.starts_with("__") || rest.starts_with("~~"))
            && !is_escaped(seg, i)
        {
            let delim = &rest[..2];
            let outer_ok = if delim == "__" {
                !prev_char(seg, i).is_some_and(char::is_alphanumeric)
            } else {
                true
            };
            if outer_ok {
                if let Some(rel) = rest[2..].find(delim) {
                    let inner = &rest[2..2 + rel];
                    let after_close = i + 2 + rel + 2;
                    let close_outer_ok = if delim == "__" {
                        !next_char(seg, after_close).is_some_and(char::is_alphanumeric)
                    } else {
                        true
                    };
                    if close_outer_ok
                        && !inner.is_empty()
                        && !inner.contains('\n')
                        && !inner.starts_with(char::is_whitespace)
                        && !inner.ends_with(char::is_whitespace)
                        && inner.chars().any(char::is_alphanumeric)
                    {
                        return true;
                    }
                }
            }
            i += 2;
            continue;
        }
        if (bytes[i] == b'*' || bytes[i] == b'_') && !is_escaped(seg, i) {
            let ch = bytes[i] as char;
            let prev = prev_char(seg, i);
            let open_ok = match prev {
                None => true,
                Some(c) if c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'') => true,
                _ => false,
            };
            // Tránh emoticon `:*`, `:-*`, `^_^`, `~_~`
            if open_ok && next_char(seg, i + 1).is_some_and(|c| !c.is_whitespace() && c != ch) {
                if let Some(rel) = seg[i + 1..].find(ch) {
                    let close = i + 1 + rel;
                    if !is_escaped(seg, close) && next_char(seg, close + 1) != Some(ch) {
                        let inner = &seg[i + 1..close];
                        let next_after = next_char(seg, close + 1);
                        let close_ok = match next_after {
                            None => true,
                            Some(c)
                                if c.is_whitespace()
                                    || matches!(
                                        c,
                                        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '"' | '\''
                                    ) =>
                            {
                                true
                            }
                            _ => false,
                        };
                        if close_ok
                            && !inner.contains('\n')
                            && !inner.ends_with(char::is_whitespace)
                            && inner.chars().count() >= 2
                            && inner.chars().any(char::is_alphabetic)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    false
}

// ---------------------------------------------------------------------------
// Bộ chuyển đổi công thức LaTeX Math sang Unicode + HTML inline (`<sup>`/`<sub>`)
// ---------------------------------------------------------------------------

const MAX_MATH_DEPTH: u8 = 16;

fn push_math_escaped_char(out: &mut String, ch: char) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '*' => out.push_str("&#42;"),
        '_' => out.push_str("&#95;"),
        '`' => out.push_str("&#96;"),
        '[' => out.push_str("&#91;"),
        ']' => out.push_str("&#93;"),
        '|' => out.push_str("&#124;"),
        '\\' => out.push_str("&#92;"),
        '~' => out.push(' '),
        _ => out.push(ch),
    }
}

fn push_math_escaped_str(out: &mut String, s: &str) {
    for ch in s.chars() {
        push_math_escaped_char(out, ch);
    }
}

fn to_unicode_superscript(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' | '−' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'n' => 'ⁿ',
            'i' => 'ⁱ',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

fn to_unicode_subscript(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '₀',
            '1' => '₁',
            '2' => '₂',
            '3' => '₃',
            '4' => '₄',
            '5' => '₅',
            '6' => '₆',
            '7' => '₇',
            '8' => '₈',
            '9' => '₉',
            '+' => '₊',
            '-' | '−' => '₋',
            '=' => '₌',
            '(' => '₍',
            ')' => '₎',
            'a' => 'ₐ',
            'e' => 'ₑ',
            'h' => 'ₕ',
            'i' => 'ᵢ',
            'j' => 'ⱼ',
            'k' => 'ₖ',
            'l' => 'ₗ',
            'm' => 'ₘ',
            'n' => 'ₙ',
            'o' => 'ₒ',
            'p' => 'ₚ',
            'r' => 'ᵣ',
            's' => 'ₛ',
            't' => 'ₜ',
            'u' => 'ᵤ',
            'v' => 'ᵥ',
            'x' => 'ₓ',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

fn lookup_latex_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        // Greek lowercase
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ϵ",
        "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "vartheta" => "ϑ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "varpi" => "ϖ",
        "rho" => "ρ",
        "varrho" => "ϱ",
        "sigma" => "σ",
        "varsigma" => "ς",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "ϕ",
        "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        // Greek uppercase
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        // Operators & relations
        "cdot" | "centerdot" => "·",
        "bullet" => "•",
        "times" => "×",
        "div" => "÷",
        "ast" => "∗",
        "star" => "⋆",
        "pm" => "±",
        "mp" => "∓",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "le" | "leq" | "leqslant" => "≤",
        "ge" | "geq" | "geqslant" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "cong" => "≅",
        "sim" => "∼",
        "simeq" => "≃",
        "propto" => "∝",
        "ll" => "≪",
        "gg" => "≫",
        "prec" => "≺",
        "succ" => "≻",
        // Arrows
        "to" | "rightarrow" => "→",
        "gets" | "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" | "impliedby" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "mapsto" => "↦",
        "longrightarrow" => "⟶",
        "Longrightarrow" => "⟹",
        "longleftrightarrow" => "⟷",
        "Longleftrightarrow" => "⟺",
        "rightleftharpoons" => "⇌",
        // Calculus / Set / Logic / Geometry
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "neg" | "lnot" => "¬",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "setminus" => "∖",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "angle" => "∠",
        "perp" => "⊥",
        "parallel" => "∥",
        "triangle" => "△",
        "hbar" => "ℏ",
        "ell" => "ℓ",
        "aleph" => "ℵ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "AA" => "Å",
        "degree" => "°",
        "circ" => "∘",
        "prime" => "′",
        "dots" | "ldots" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        // Delimiters
        "lvert" | "rvert" | "mid" => "∣",
        "lVert" | "rVert" => "‖",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        // Spacing
        "quad" => "  ",
        "qquad" => "   ",
        _ => return None,
    })
}

fn is_upright_math_func(cmd: &str) -> bool {
    matches!(
        cmd,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "ln"
            | "log"
            | "lg"
            | "exp"
            | "lim"
            | "sup"
            | "inf"
            | "min"
            | "max"
            | "det"
            | "dim"
            | "gcd"
            | "lcm"
            | "mod"
            | "bmod"
    )
}

struct MathParser<'a> {
    src: &'a str,
    pos: usize,
    display_mode: bool,
    script_depth: u8,
    brace_depth: u8,
}

impl<'a> MathParser<'a> {
    fn new(src: &'a str, display_mode: bool) -> Self {
        Self {
            src,
            pos: 0,
            display_mode,
            script_depth: 0,
            brace_depth: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn parse_until(&mut self, stop_brace: bool) -> String {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if stop_brace && ch == '}' {
                self.bump();
                break;
            }
            match ch {
                '{' => {
                    self.bump();
                    if self.brace_depth < MAX_MATH_DEPTH {
                        self.brace_depth += 1;
                        let inner = self.parse_until(true);
                        self.brace_depth -= 1;
                        out.push_str(&inner);
                    }
                }
                '}' => {
                    self.bump();
                }
                '\\' => {
                    self.parse_command(&mut out);
                }
                '^' => {
                    self.bump();
                    self.parse_script(&mut out, true);
                }
                '_' => {
                    self.bump();
                    self.parse_script(&mut out, false);
                }
                '&' => {
                    // Ký tự căn cột trong môi trường align/cases/matrix
                    self.bump();
                    if !out.ends_with(' ') {
                        out.push(' ');
                    }
                    out.push(' ');
                }
                '~' => {
                    self.bump();
                    out.push(' ');
                }
                c if c.is_whitespace() => {
                    self.bump();
                    if !out.is_empty() && !out.ends_with(' ') && !out.ends_with("<br>") {
                        out.push(' ');
                    }
                }
                _ => {
                    self.bump();
                    push_math_escaped_char(&mut out, ch);
                }
            }
        }
        out
    }

    /// Đọc một nhóm `{...}` dạng văn bản thuần (giữ nguyên khoảng trắng bên trong như `\text{ m}`).
    fn parse_raw_braced_text(&mut self) -> String {
        self.skip_ws();
        if self.peek() != Some('{') {
            return self.bump().map(|c| c.to_string()).unwrap_or_default();
        }
        self.bump();
        let mut out = String::new();
        let mut depth = 1usize;
        while let Some(ch) = self.bump() {
            match ch {
                '{' => {
                    depth += 1;
                    out.push('{');
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push('}');
                }
                '\\' => {
                    if let Some(next) = self.bump() {
                        match next {
                            '{' | '}' | '%' | '$' | '&' | '#' | '_' | ' ' => out.push(next),
                            _ => out.push(next),
                        }
                    }
                }
                _ => out.push(ch),
            }
        }
        out
    }

    /// Đọc 1 đối số toán học (`{...}` hoặc 1 lệnh/ký tự đơn).
    fn parse_arg(&mut self, script_depth: u8) -> String {
        self.skip_ws();
        let prev_script = self.script_depth;
        self.script_depth = script_depth;
        let result = match self.peek() {
            Some('{') => {
                self.bump();
                if self.brace_depth < MAX_MATH_DEPTH {
                    self.brace_depth += 1;
                    let inner = self.parse_until(true);
                    self.brace_depth -= 1;
                    inner
                } else {
                    String::new()
                }
            }
            Some('\\') => {
                let mut tmp = String::new();
                self.parse_command(&mut tmp);
                tmp
            }
            Some(ch) => {
                self.bump();
                let mut tmp = String::new();
                push_math_escaped_char(&mut tmp, ch);
                tmp
            }
            None => String::new(),
        };
        self.script_depth = prev_script;
        result
    }

    /// Đọc đối số tuỳ chọn `[...]` (vd `\sqrt[3]{x}`).
    fn parse_optional_bracket_arg(&mut self) -> Option<String> {
        self.skip_ws();
        if self.peek() != Some('[') {
            return None;
        }
        self.bump();
        let start = self.pos;
        let mut depth = 1usize;
        while let Some(ch) = self.peek() {
            self.bump();
            if ch == '[' {
                depth += 1;
            } else if ch == ']' {
                depth -= 1;
                if depth == 0 {
                    let slice = &self.src[start..self.pos - 1];
                    let mut sub = MathParser::new(slice, false);
                    sub.script_depth = self.script_depth.saturating_add(1);
                    sub.brace_depth = self.brace_depth.saturating_add(1);
                    return Some(sub.parse_until(false).trim().to_string());
                }
            }
        }
        None
    }

    fn parse_script(&mut self, out: &mut String, is_sup: bool) {
        // Trường hợp đặc biệt hay gặp: `^\circ` -> `°`, `^\prime` -> `′`
        if is_sup {
            let saved = self.pos;
            self.skip_ws();
            let rest = &self.src[self.pos..];
            if let Some(after) = rest
                .strip_prefix("\\circ")
                .filter(|r| !r.starts_with(|c: char| c.is_ascii_alphabetic()))
            {
                self.pos = self.src.len() - after.len();
                out.push('°');
                return;
            }
            if let Some(after) = rest.strip_prefix("{\\circ}") {
                self.pos = self.src.len() - after.len();
                out.push('°');
                return;
            }
            if let Some(after) = rest
                .strip_prefix("\\prime")
                .filter(|r| !r.starts_with(|c: char| c.is_ascii_alphabetic()))
            {
                self.pos = self.src.len() - after.len();
                out.push('′');
                return;
            }
            if let Some(after) = rest.strip_prefix("{\\prime\\prime}") {
                self.pos = self.src.len() - after.len();
                out.push('″');
                return;
            }
            self.pos = saved;
        }

        let inner = self.parse_arg(self.script_depth.saturating_add(1));
        let trimmed = inner.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.script_depth == 0 {
            if is_sup {
                out.push_str("<sup>");
                out.push_str(trimmed);
                out.push_str("</sup>");
            } else {
                out.push_str("<sub>");
                out.push_str(trimmed);
                out.push_str("</sub>");
            }
        } else {
            let plain = strip_simple_tags(trimmed);
            if is_sup {
                if let Some(u) = to_unicode_superscript(&plain) {
                    out.push_str(&u);
                } else {
                    out.push('^');
                    if plain.chars().count() > 1 {
                        out.push('(');
                        out.push_str(&plain);
                        out.push(')');
                    } else {
                        out.push_str(&plain);
                    }
                }
            } else if let Some(u) = to_unicode_subscript(&plain) {
                out.push_str(&u);
            } else {
                out.push_str("&#95;");
                if plain.chars().count() > 1 {
                    out.push('(');
                    out.push_str(&plain);
                    out.push(')');
                } else {
                    out.push_str(&plain);
                }
            }
        }
    }

    fn parse_command(&mut self, out: &mut String) {
        self.bump(); // consume '\'
        let Some(first) = self.peek() else {
            return;
        };
        if !first.is_ascii_alphabetic() {
            self.bump();
            match first {
                ' ' | '\t' | '\n' => out.push(' '),
                ',' | ';' | ':' => out.push(' '),
                '!' => {}
                '\\' => {
                    if self.display_mode {
                        out.push_str("<br>");
                    } else {
                        out.push_str("; ");
                    }
                }
                '%' | '$' | '#' | '{' | '}' => out.push(first),
                '&' => out.push_str("&amp;"),
                '_' => out.push_str("&#95;"),
                '|' => out.push('‖'),
                _ => push_math_escaped_char(out, first),
            }
            return;
        }

        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.bump();
        }
        let cmd = &self.src[start..self.pos];

        match cmd {
            "text" | "textrm" | "textup" | "mathrm" | "operatorname" | "mbox" => {
                let raw = self.parse_raw_braced_text();
                push_math_escaped_str(out, &raw);
            }
            "mathbf" | "textbf" | "boldsymbol" | "bm" => {
                let inner = self.parse_arg(self.script_depth);
                if !inner.is_empty() {
                    out.push_str("<b>");
                    out.push_str(&inner);
                    out.push_str("</b>");
                }
            }
            "mathit" | "textit" | "emph" | "mathcal" | "mathscr" => {
                let inner = self.parse_arg(self.script_depth);
                if !inner.is_empty() {
                    out.push_str("<i>");
                    out.push_str(&inner);
                    out.push_str("</i>");
                }
            }
            "underline" => {
                let inner = self.parse_arg(self.script_depth);
                if !inner.is_empty() {
                    out.push_str("<u>");
                    out.push_str(&inner);
                    out.push_str("</u>");
                }
            }
            "mathtt" | "texttt" => {
                let raw = self.parse_raw_braced_text();
                if !raw.is_empty() {
                    out.push_str("<code>");
                    push_math_escaped_str(out, &raw);
                    out.push_str("</code>");
                }
            }
            "mathbb" => {
                let raw = self.parse_raw_braced_text();
                let mapped = match raw.trim() {
                    "R" => Some("ℝ"),
                    "N" => Some("ℕ"),
                    "Z" => Some("ℤ"),
                    "Q" => Some("ℚ"),
                    "C" => Some("ℂ"),
                    "P" => Some("ℙ"),
                    "F" => Some("𝔽"),
                    "H" => Some("ℍ"),
                    _ => None,
                };
                if let Some(sym) = mapped {
                    out.push_str(sym);
                } else {
                    out.push_str("<b>");
                    push_math_escaped_str(out, &raw);
                    out.push_str("</b>");
                }
            }
            "vec" | "overrightarrow" | "hat" | "bar" | "overline" | "tilde" | "dot" | "ddot" => {
                let inner = self.parse_arg(self.script_depth);
                let comb = match cmd {
                    "vec" | "overrightarrow" => '\u{20D7}',
                    "hat" => '\u{0302}',
                    "bar" | "overline" => '\u{0304}',
                    "tilde" => '\u{0303}',
                    "dot" => '\u{0307}',
                    "ddot" => '\u{0308}',
                    _ => '\u{0304}',
                };
                if (inner.chars().count() == 1 && !inner.contains('<'))
                    || (matches!(cmd, "vec" | "overrightarrow") && !inner.is_empty())
                {
                    out.push_str(&inner);
                    out.push(comb);
                } else {
                    out.push_str(&inner);
                }
            }
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let num = self.parse_arg(self.script_depth).trim().to_string();
                let den = self.parse_arg(self.script_depth).trim().to_string();
                let compact_atom = |s: &str| {
                    !s.is_empty()
                        && !s.contains('<')
                        && !s.contains(' ')
                        && !s.contains('&')
                        && s.chars().count() <= 3
                };
                if self.script_depth == 0 && compact_atom(&num) && compact_atom(&den) {
                    out.push_str("<sup>");
                    out.push_str(&num);
                    out.push_str("</sup>⁄<sub>");
                    out.push_str(&den);
                    out.push_str("</sub>");
                } else {
                    let num_needs_paren = needs_fraction_parens(&num);
                    let den_needs_paren = needs_fraction_parens(&den)
                        || den.contains('·')
                        || den.contains('×');
                    if num_needs_paren {
                        out.push('(');
                        out.push_str(&num);
                        out.push(')');
                    } else {
                        out.push_str(&num);
                    }
                    out.push('/');
                    if den_needs_paren {
                        out.push('(');
                        out.push_str(&den);
                        out.push(')');
                    } else {
                        out.push_str(&den);
                    }
                }
            }
            "sqrt" => {
                let deg = self.parse_optional_bracket_arg();
                let rad = self.parse_arg(self.script_depth).trim().to_string();
                if let Some(d) = deg.filter(|s| !s.is_empty()) {
                    if self.script_depth == 0 {
                        out.push_str("<sup>");
                        out.push_str(&d);
                        out.push_str("</sup>");
                    } else if let Some(u) = to_unicode_superscript(&d) {
                        out.push_str(&u);
                    } else {
                        out.push_str(&d);
                    }
                }
                out.push('√');
                let simple_rad = !rad.contains(' ')
                    && !rad.contains('+')
                    && !rad.contains('-')
                    && !rad.contains('/')
                    && !rad.contains('(');
                if simple_rad {
                    out.push_str(&rad);
                } else {
                    out.push('(');
                    out.push_str(&rad);
                    out.push(')');
                }
            }
            "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "middle" => {
                self.skip_ws();
                if self.peek() == Some('.') {
                    self.bump();
                }
            }
            "begin" => {
                let env = self.parse_raw_braced_text();
                match env.trim() {
                    "cases" => out.push_str("{ "),
                    "pmatrix" => out.push('('),
                    "bmatrix" => out.push('['),
                    _ => {}
                }
            }
            "end" => {
                let env = self.parse_raw_braced_text();
                match env.trim() {
                    "pmatrix" => out.push(')'),
                    "bmatrix" => out.push(']'),
                    _ => {}
                }
            }
            "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits" | "notag" => {}
            _ if is_upright_math_func(cmd) => {
                out.push_str(cmd);
                self.skip_ws();
                if self.peek().is_some_and(|c| c.is_alphanumeric() || c == '\\') {
                    out.push(' ');
                }
            }
            _ => {
                if let Some(sym) = lookup_latex_symbol(cmd) {
                    out.push_str(sym);
                } else {
                    // Fallback an toàn cho lệnh lạ: giữ tên lệnh dễ đọc
                    push_math_escaped_str(out, cmd);
                }
            }
        }
    }
}

fn needs_fraction_parens(s: &str) -> bool {
    let mut depth = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '+' | '-' | ' ' if depth == 0 && idx > 0 => return true,
            _ => {}
        }
    }
    false
}

fn strip_simple_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' && in_tag {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    out
}

pub(super) fn format_latex_math(expr: &str, display_mode: bool) -> String {
    let mut parser = MathParser::new(expr.trim(), display_mode);
    parser.parse_until(false).trim().to_string()
}

// ---------------------------------------------------------------------------
// Tiền xử lý Markdown cho bong bóng chat (`prepare_markdown`)
// ---------------------------------------------------------------------------

fn starts_with_list_marker(trimmed: &str) -> bool {
    trimmed.starts_with("* ")
        || trimmed.starts_with("- ")
        || trimmed.starts_with("+ ")
        || is_ordered_list_line(trimmed, false)
}

/// Gỡ thụt lề thừa do copy-paste từ danh sách con của LLM (dòng đầu có 0 space và bắt đầu
/// bằng `* `/`1. ` không kết thúc bằng `:`, còn mọi dòng khác đều thụt ≥ 2 space).
fn dedent_hanging_copy_paste(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() < 2 {
        return text.to_string();
    }
    let Some(first_idx) = lines.iter().position(|l| !l.trim().is_empty()) else {
        return text.to_string();
    };
    let first_line = lines[first_idx];
    let first_indent = first_line.bytes().take_while(|&b| b == b' ').count();
    let first_trimmed = first_line.trim();
    if first_indent != 0
        || !starts_with_list_marker(first_trimmed)
        || first_trimmed.ends_with(':')
        || first_trimmed.ends_with('：')
    {
        return text.to_string();
    }

    let mut min_indent = usize::MAX;
    let mut has_later_list_or_emph = false;
    let mut in_fence = false;
    for &line in &lines[first_idx + 1..] {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || t.is_empty() {
            continue;
        }
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        min_indent = min_indent.min(indent);
        if starts_with_list_marker(t) || t.starts_with("*(") || t.starts_with("_(") {
            has_later_list_or_emph = true;
        }
    }

    if min_indent == usize::MAX || min_indent < 2 {
        return text.to_string();
    }
    if min_indent >= 4 && !has_later_list_or_emph {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    for (idx, &line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if idx > first_idx {
            let lead = line.bytes().take_while(|&b| b == b' ').count();
            let strip = lead.min(min_indent);
            out.push_str(&line[strip..]);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Kiểm tra đoạn bắt đầu bằng `<` có phải autolink `<https://...>` hoặc `<http://...>` không.
fn match_http_autolink(s: &str) -> Option<usize> {
    if !(s.starts_with("<https://") || s.starts_with("<http://")) {
        return None;
    }
    let end = s.find('>')?;
    let inner = &s[1..end];
    if inner.contains(char::is_whitespace) || inner.contains('<') {
        return None;
    }
    Some(end + 1)
}

/// Đổi ảnh Markdown ngoài `![alt](url)` hoặc `![alt][ref]` sang link bấm được `[🖼 alt](url)`
/// để tránh tự động gửi request tải ảnh theo dõi từ tin nhắn lạ.
fn rewrite_markdown_image_at(s: &str) -> Option<(usize, String)> {
    if !s.starts_with("![") {
        return None;
    }
    let close_alt = s[2..].find(']')?;
    let alt = &s[2..2 + close_alt];
    if alt.contains('\n') || alt.contains('[') {
        return None;
    }
    let after_alt = 2 + close_alt + 1;
    let rest = &s[after_alt..];
    if let Some(after_open) = rest.strip_prefix('(') {
        let close_paren = after_open.find(')')?;
        let dest = &after_open[..close_paren];
        if dest.contains('\n') {
            return None;
        }
        let label = if alt.trim().is_empty() {
            "🖼".to_string()
        } else {
            format!("🖼 {}", alt.trim())
        };
        let total = after_alt + 1 + close_paren + 1;
        return Some((total, format!("[{label}]({dest})")));
    }
    if let Some(after_open) = rest.strip_prefix('[') {
        let close_ref = after_open.find(']')?;
        let ref_id = &after_open[..close_ref];
        if ref_id.contains('\n') {
            return None;
        }
        let label = if alt.trim().is_empty() {
            "🖼".to_string()
        } else {
            format!("🖼 {}", alt.trim())
        };
        let total = after_alt + 1 + close_ref + 1;
        return Some((total, format!("[{label}][{ref_id}]")));
    }
    None
}

/// Biến đổi một đoạn prose (ngoài code span/code block):
/// - Viết lại `![alt](url)` -> `[🖼 alt](url)`.
/// - Chuyển LaTeX math `$$...$$`, `\[...\]`, `\(...\)`, `$...$` sang Unicode + `<sup>`/`<sub>`.
/// - Escape `<` thô (trừ autolink `<https://...>`) thành `&lt;` để không nuốt `Vec<String>`.
fn transform_prose_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len() + 32);
    let bytes = seg.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &seg[i..];

        // 1. Ảnh Markdown `![alt](url)` -> link an toàn
        if bytes[i] == b'!' && !is_escaped(seg, i) {
            if let Some((consumed, replacement)) = rewrite_markdown_image_at(rest) {
                out.push_str(&replacement);
                i += consumed;
                continue;
            }
        }

        // 2. Display math `$$...$$`
        if rest.starts_with("$$") && !is_escaped(seg, i) {
            if let Some(rel) = find_unescaped(&rest[2..], "$$") {
                let inner = &rest[2..2 + rel];
                if !inner.trim().is_empty() {
                    let formatted = format_latex_math(inner, true);
                    if inner.contains('\n') {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str("> ");
                        out.push_str(&formatted);
                    } else {
                        out.push_str(&formatted);
                    }
                    i += 2 + rel + 2;
                    continue;
                }
            }
        }

        // 3. Display math `\[...\]`
        if rest.starts_with("\\[") && !is_escaped(seg, i) {
            if let Some(rel) = find_unescaped(&rest[2..], "\\]") {
                let inner = &rest[2..2 + rel];
                if !inner.trim().is_empty() {
                    let formatted = format_latex_math(inner, true);
                    if inner.contains('\n') {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str("> ");
                        out.push_str(&formatted);
                    } else {
                        out.push_str(&formatted);
                    }
                    i += 2 + rel + 2;
                    continue;
                }
            }
        }

        // 4. Inline math `\(...\)`
        if rest.starts_with("\\(") && !is_escaped(seg, i) {
            if let Some(rel) = find_unescaped(&rest[2..], "\\)") {
                let inner = &rest[2..2 + rel];
                if !inner.trim().is_empty() {
                    out.push_str(&format_latex_math(inner, false));
                    i += 2 + rel + 2;
                    continue;
                }
            }
        }

        // 5. Inline math `$...$`
        if bytes[i] == b'$' && !is_escaped(seg, i) {
            if let Some((inner_start, inner_end, close_end)) = match_inline_dollar_math(seg, i) {
                let inner = &seg[inner_start..inner_end];
                out.push_str(&format_latex_math(inner, false));
                i = close_end;
                continue;
            }
        }

        // 6. Escape `<` thô trong prose người dùng (trừ autolink `<https://...>`)
        if bytes[i] == b'<' {
            if let Some(consumed) = match_http_autolink(rest) {
                out.push_str(&rest[..consumed]);
                i += consumed;
                continue;
            }
            out.push_str("&lt;");
            i += 1;
            continue;
        }

        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_block_start_line(line: &str) -> bool {
    let t = line.trim_start();
    if t.is_empty() {
        return true;
    }
    let hashes = t.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && t.as_bytes().get(hashes) == Some(&b' ') {
        return true;
    }
    starts_with_list_marker(t)
        || t.starts_with("> ")
        || t == ">"
        || t.starts_with("```")
        || t.starts_with("~~~")
        || t.starts_with('|')
        || is_horizontal_rule(t)
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.bytes().all(|b| b == b'-')
            || compact.bytes().all(|b| b == b'*')
            || compact.bytes().all(|b| b == b'_'))
}

fn is_heading_or_table_or_rule(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return true;
    }
    let hashes = t.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && t.as_bytes().get(hashes) == Some(&b' ') {
        return true;
    }
    t.contains('|') || is_horizontal_rule(t)
}

/// Giữ nguyên xuống dòng đơn (`\n`) giữa 2 dòng văn bản thường trong chat bằng hard-break
/// CommonMark (`  \n`), không đụng code block, bảng GFM, tiêu đề, danh sách hay trích dẫn.
fn preserve_chat_line_breaks(md: &str) -> String {
    let lines: Vec<&str> = md.split('\n').collect();
    let mut out = String::with_capacity(md.len() + lines.len() * 2);
    let mut in_fence = false;
    let mut fence_char = b'`';

    for (idx, &line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let t = line.trim_start();
        if !in_fence && (t.starts_with("```") || t.starts_with("~~~")) {
            in_fence = true;
            fence_char = t.as_bytes()[0];
            out.push_str(line);
            continue;
        }
        if in_fence {
            if t.bytes().take_while(|&b| b == fence_char).count() >= 3
                && t.trim_matches(fence_char as char).trim().is_empty()
            {
                in_fence = false;
            }
            out.push_str(line);
            continue;
        }

        out.push_str(line);
        if let Some(&next) = lines.get(idx + 1) {
            if !line.trim().is_empty()
                && !line.ends_with("  ")
                && !is_heading_or_table_or_rule(line)
                && !is_block_start_line(next)
            {
                out.push_str("  ");
            }
        }
    }
    out
}

fn estimate_markdown_layout(md: &str) -> (f32, bool) {
    let mut max_em = 0.0f32;
    let mut force_wide = false;
    let mut in_fence = false;
    let lines: Vec<&str> = md.split('\n').collect();

    for (idx, &line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            force_wide = true;
            continue;
        }
        if in_fence {
            continue;
        }
        if line.contains('|')
            && lines
                .get(idx + 1)
                .is_some_and(|next| is_gfm_table_delimiter(next))
        {
            force_wide = true;
        }
        if t.is_empty() {
            continue;
        }
        let extra = if starts_with_list_marker(t) || t.starts_with("> ") {
            2.4
        } else {
            0.0
        };
        let stripped = strip_simple_tags(t)
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&")
            .replace("&#42;", "*")
            .replace("&#95;", "_")
            .replace("&#124;", "|")
            .replace("**", "")
            .replace("__", "")
            .replace("~~", "");
        let em = super::estimate_text_em_units(&stripped) + extra;
        if em > max_em {
            max_em = em;
        }
    }

    (max_em, force_wide)
}

fn prepare_markdown(raw: &str) -> PreparedMarkdown {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let dedented = dedent_hanging_copy_paste(&normalized);

    // Biến đổi phần văn bản ngoài code spans/fenced blocks.
    let spans = message_code::spans(&dedented);
    let transformed = if spans.is_empty() {
        transform_prose_segment(&dedented)
    } else {
        let mut out = String::with_capacity(dedented.len() + 32);
        let mut at = 0usize;
        for span in spans {
            out.push_str(&transform_prose_segment(&dedented[at..span.source.start]));
            out.push_str(&dedented[span.source.clone()]);
            at = span.source.end;
        }
        out.push_str(&transform_prose_segment(&dedented[at..]));
        out
    };

    let final_md = preserve_chat_line_breaks(&transformed);
    let (fit_em_units, force_wide) = estimate_markdown_layout(&final_md);
    PreparedMarkdown {
        markdown: SharedString::from(final_md),
        fit_em_units,
        force_wide,
    }
}

/// Dựng Markdown có chèn liên kết `@mention` khi tin nhắn nhóm có nhắc tên thành viên.
fn prepare_markdown_with_mentions(
    store: &AppStore,
    raw: &str,
    mentions: &[api::MentionSpan],
    member_index: &api::GroupMemberIndex,
) -> (Arc<PreparedMarkdown>, HashMap<String, api::GroupMember>) {
    let mut segs = if !mentions.is_empty() || !raw.contains('@') {
        split_mentions(raw, mentions, &[])
    } else {
        split_mentions(raw, mentions, &store.group_info.members)
    };
    let has_mention = segs
        .iter()
        .any(|s| matches!(s, MentionSegment::Mention { .. }));
    if !has_mention {
        return (cached_prepare_markdown(raw), HashMap::new());
    }

    super::apply_aliases_to_mention_segments(store, &mut segs, member_index);
    let mut mention_targets = HashMap::new();
    let mut placeholders: Vec<(String, String)> = Vec::new();
    let mut raw_with_tokens = String::with_capacity(raw.len() + 64);

    for (idx, seg) in segs.into_iter().enumerate() {
        match seg {
            MentionSegment::Text(t) => raw_with_tokens.push_str(&t),
            MentionSegment::Mention {
                text: label,
                uid,
                is_all,
            } => {
                let token = format!("ZALUXMENTIONTOKEN{idx}X");
                let clickable = !is_all && !uid.is_empty() && uid != "-1";
                let html_link = if clickable {
                    let href = format!("zalux-mention://{uid}");
                    let member = member_index
                        .resolve(&uid, label.trim_start_matches('@'))
                        .cloned()
                        .unwrap_or_else(|| api::GroupMember {
                            uid: uid.clone(),
                            name: label.trim_start_matches('@').to_string(),
                            ..Default::default()
                        });
                    mention_targets.insert(href.clone(), member);
                    format!(
                        "<a href=\"{}\"><b>{}</b></a>",
                        super::escape_html_attr(&href),
                        super::escape_html_plain(&label)
                    )
                } else {
                    format!("<b>{}</b>", super::escape_html_plain(&label))
                };
                raw_with_tokens.push_str(&token);
                placeholders.push((token, html_link));
            }
        }
    }

    let mut prepared = prepare_markdown(&raw_with_tokens);
    let mut md_str = prepared.markdown.to_string();
    for (token, html_link) in placeholders {
        md_str = md_str.replace(&token, &html_link);
    }
    prepared.markdown = SharedString::from(md_str);
    (Arc::new(prepared), mention_targets)
}

// ---------------------------------------------------------------------------
// Các hàm dựng giao diện GPUI cho bong bóng Markdown, Plain text & Nút chuyển
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(super) fn render_markdown_body(
    store: &Entity<AppStore>,
    msg: &api::Message,
    text: &str,
    mentions: &[api::MentionSpan],
    member_index: &api::GroupMemberIndex,
    font_px: f32,
    max_inner_w: f32,
    mine: bool,
    pal: Palette,
    cx: &App,
) -> AnyElement {
    let (prepared, mention_targets) =
        prepare_markdown_with_mentions(store.read(cx), text, mentions, member_index);
    let stable_key = stable_msg_key(msg);
    let md_id = ElementId::Name(SharedString::from(format!(
        "bub-md-{:x}",
        super::hash_u64(&stable_key)
    )));
    let lang = store.read(cx).lang();
    let select_mode = store.read(cx).select_mode;

    let well_bg = if pal.is_dark {
        hexa(0x000000, 0.24)
    } else {
        hexa(0x0f172a, 0.065)
    };
    let well_border = if mine { pal.mine_border } else { pal.border };

    let mut code_block_style = StyleRefinement::default()
        .bg(well_bg)
        .border_1()
        .border_color(well_border)
        .rounded(px(9.0))
        .p(px(10.0))
        .max_h(px(320.0));
    code_block_style.overflow.x = Some(Overflow::Scroll);
    code_block_style.overflow.y = Some(Overflow::Scroll);

    let mut table_style = StyleRefinement::default()
        .border_1()
        .border_color(well_border)
        .rounded(px(8.0));
    table_style.overflow.x = Some(Overflow::Scroll);

    let table_head_style = StyleRefinement::default()
        .bg(well_bg)
        .text_color(pal.text);

    let mut tv_style = TextViewStyle::default()
        .paragraph_gap(rems(0.38))
        .heading_font_size(|level, base| match level {
            1 => base * 1.28,
            2 => base * 1.18,
            3 => base * 1.10,
            _ => base * 1.04,
        })
        .code_block(code_block_style)
        .table(table_style)
        .table_head(table_head_style)
        .inline_code(HighlightStyle {
            color: Some(pal.accent_fg),
            background_color: Some(well_bg),
            ..Default::default()
        });
    tv_style.heading_base_font_size = px(font_px);
    tv_style.is_dark = pal.is_dark;

    let st_link = store.clone();
    let st_copy = store.clone();
    let fit_w = prepared.natural_width_px(font_px, max_inner_w);

    let mut view = TextView::markdown(md_id, prepared.markdown.clone())
        .style(tv_style)
        .inline_code_style(
            StyleRefinement::default()
                .bg(well_bg)
                .text_color(pal.accent_fg)
                .px(px(4.0))
                .py(px(1.0))
                .rounded(px(4.5)),
        )
        .blockquote_style(
            StyleRefinement::default()
                .border_color(pal.accent_border)
                .text_color(pal.text2),
        )
        .list_style(StyleRefinement::default().text_color(pal.accent_fg))
        .selectable(true)
        .scrollable(false)
        .text_size(px(font_px))
        .line_height(px((font_px * 1.44).round()))
        .text_color(pal.text)
        .link_tooltip(move |url, window, cx| {
            let tip = if url.starts_with("zalux-mention://") {
                t(lang, "Xem thông tin", "View profile")
            } else {
                url.as_ref()
            };
            Tooltip::new(tip.to_owned()).build(window, cx)
        })
        .on_link_click(move |href, event, _window, cx| {
            if st_link.read(cx).select_mode
                || !matches!(event, gpui::ClickEvent::Mouse(click)
                    if click.up.button == MouseButton::Left && click.up.click_count == 1)
            {
                return;
            }
            let target = href.as_ref();
            if let Some(member) = mention_targets.get(target) {
                social_actions::open_person_card(st_link.clone(), member.clone(), cx);
            } else if target.starts_with("http://") || target.starts_with("https://") {
                crate::app::open_external(target);
            }
        });

    if !select_mode {
        view = view.code_block_actions(move |block, _window, _cx| {
            let code_owned = block.code().to_string();
            let code_hash = super::hash_u64(&code_owned);
            let st_btn = st_copy.clone();
            let copy_tip = t(lang, "Sao chép khối mã", "Copy code block");
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "md-cb-copy-{code_hash:x}"
                ))))
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(px(6.5))
                .py(px(3.0))
                .rounded(px(5.5))
                .bg(pal.surface2)
                .border_1()
                .border_color(pal.border)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(pal.text2)
                .cursor_pointer()
                .hover(move |s| s.bg(pal.surface3).text_color(pal.text))
                .tooltip(move |window, cx| Tooltip::new(copy_tip).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let ok = copy_to_clipboard(&code_owned);
                    st_btn.update(cx, |s, cx| {
                        let l = s.lang();
                        if ok {
                            s.show_toast(t(l, "Đã sao chép", "Copied"), false, cx);
                        } else {
                            s.show_toast(t(l, "Không thể sao chép", "Could not copy"), true, cx);
                        }
                    });
                })
                .child(icon(IconKind::Copy, 11.5, pal.text2))
                .child(t(lang, "Sao chép", "Copy"))
        });
    }

    div()
        .w(px(fit_w))
        .max_w(px(max_inner_w))
        .min_w(px(0.0))
        .child(view)
        .into_any_element()
}

/// Dựng văn bản thuần nguyên bản (khi người dùng bấm nút `Plain text`):
/// - Không tách/ẩn backtick, không format Markdown hay LaTeX.
/// - Giữ thụt lề đầu dòng trực quan bằng `.pl(px(...))` mà không chèn `\u{00A0}` vào clipboard.
/// - Vẫn hỗ trợ bôi đen chọn copy (`selectable(true)`) và bấm URL `http://`/`https://`.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_plain_text_body(
    store: &Entity<AppStore>,
    text: &str,
    font_px: f32,
    max_inner_w: f32,
    color: Hsla,
    msg_idx: usize,
    cx: &App,
) -> AnyElement {
    let seed = super::hash_u64(text) ^ (msg_idx as u64 * 97);
    let line_h = px((font_px * 1.38).round());
    let mut col = div()
        .max_w(px(max_inner_w))
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(0.0))
        .text_size(px(font_px))
        .line_height(line_h)
        .text_color(color);

    for (line_idx, raw_line) in text.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            col = col.child(div().h(px((font_px * 0.48).round())));
            continue;
        }
        let mut lead_bytes = 0usize;
        let mut indent_cols = 0usize;
        for ch in line.chars() {
            match ch {
                ' ' => {
                    lead_bytes += 1;
                    indent_cols += 1;
                }
                '\t' => {
                    lead_bytes += 1;
                    indent_cols += 4;
                }
                _ => break,
            }
        }
        let body = &line[lead_bytes..];
        if body.is_empty() {
            col = col.child(div().h(px((font_px * 0.48).round())));
            continue;
        }

        let indent_px = (indent_cols as f32 * font_px * 0.36).min(max_inner_w * 0.35);
        let avail_w = (max_inner_w - indent_px).max(80.0);
        let fit_w = super::estimate_plain_line_px(body, font_px, avail_w);

        let mut html = String::with_capacity(body.len() + 16);
        let mut has_url = false;
        for piece in split_urls(body) {
            match piece {
                TextLinkPart::Plain(p) => super::append_escaped_html(&mut html, p),
                TextLinkPart::Url(u) => {
                    has_url = true;
                    html.push_str("<a href=\"");
                    html.push_str(&super::escape_html_attr(u));
                    html.push_str("\">");
                    super::append_escaped_html(&mut html, u);
                    html.push_str("</a>");
                }
            }
        }

        let line_id = ElementId::Name(SharedString::from(format!(
            "bub-raw-{seed:x}-{line_idx}"
        )));
        let mut view = TextView::html(line_id, html)
            .selectable(true)
            .text_size(px(font_px))
            .line_height(line_h)
            .text_color(color);

        if has_url {
            let st_link = store.clone();
            view = view.on_link_click(move |href, event, _, cx| {
                if st_link.read(cx).select_mode
                    || !matches!(event, gpui::ClickEvent::Mouse(click)
                        if click.up.button == MouseButton::Left && click.up.click_count == 1)
                {
                    return;
                }
                let u = href.as_ref();
                if u.starts_with("http://") || u.starts_with("https://") {
                    crate::app::open_external(u);
                }
            });
        }

        col = col.child(
            div()
                .when(indent_px > 0.0, |el| el.pl(px(indent_px)))
                .w(px(fit_w + indent_px))
                .max_w(px(max_inner_w))
                .min_w(px(0.0))
                .child(view),
        );
    }

    let _ = cx;
    col.into_any_element()
}

/// Nút pill gọn ở chân bong bóng để chuyển qua lại giữa `Plain text` và `Markdown`.
pub(super) fn render_toggle_pill(
    store: &Entity<AppStore>,
    toggle_key: String,
    is_plain: bool,
    mine: bool,
    lang: Lang,
    pal: Palette,
) -> AnyElement {
    let seed = super::hash_u64(&toggle_key);
    let st = store.clone();
    let key_click = toggle_key;

    let (ico, label, tip, bg, hover_bg, fg, hover_fg) = if is_plain {
        (
            IconKind::Sparkles,
            "Markdown",
            t(
                lang,
                "Format lại Markdown & công thức",
                "Format Markdown & math",
            ),
            pal.accent_soft,
            hexa(pal.accent_rgb, if pal.is_dark { 0.28 } else { 0.20 }),
            pal.accent_fg,
            pal.accent_fg,
        )
    } else {
        let neutral_fg = if mine && !pal.is_dark {
            hexa(0x1e3a5f, 0.74)
        } else if pal.is_dark {
            hexa(0xbccce4, 0.72)
        } else {
            pal.muted
        };
        let neutral_hover_bg = if pal.is_dark {
            hexa(0xffffff, 0.08)
        } else {
            hexa(0x0f172a, 0.065)
        };
        (
            IconKind::FormatAa,
            "Plain text",
            t(
                lang,
                "Xem văn bản thuần chưa format",
                "View unformatted plain text",
            ),
            gpui::transparent_black(),
            neutral_hover_bg,
            neutral_fg,
            pal.text2,
        )
    };

    div()
        .id(ElementId::Name(SharedString::from(format!(
            "md-tog-{seed:x}"
        ))))
        .h(px(17.0))
        .px(px(5.5))
        .rounded(px(5.0))
        .bg(bg)
        .flex()
        .items_center()
        .gap(px(3.5))
        .flex_shrink_0()
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            toggle_plain_override(&key_click);
            st.update(cx, |_, cx| cx.notify());
        })
        .child(icon(ico, 10.5, fg))
        .child(label)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Kiểm thử đơn vị
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const USER_SPECTRUM_EXAMPLE: &str = "\
* **Tia gamma:** $< 10^{-11}\\text{ m}$
  * **Tia X:** $10^{-11}\\text{ m} - 10^{-8}\\text{ m}$
  * **Tia tử ngoại:** $10^{-8}\\text{ m} - 3,8 \\cdot 10^{-7}\\text{ m}$
  * **Ánh sáng khả kiến:** $3,8 \\cdot 10^{-7}\\text{ m} - 7,6 \\cdot 10^{-7}\\text{ m}$
  * **Tia hồng ngoại:** $7,6 \\cdot 10^{-7}\\text{ m}$ đến $< 10^{-3}\\text{ m}$
  * **Sóng vô tuyến:** $> 10^{-3}\\text{ m}$

  *(Quy đổi: $1\\text{ nm} = 10^{-9}\\text{ m}$; $1\\ \\mu\\text{m} = 10^{-6}\\text{ m}$; $1\\text{ mm} = 10^{-3}\\text{ m}$)*";

    #[test]
    fn user_electromagnetic_spectrum_example_detects_and_formats_cleanly() {
        assert!(looks_like_markdown(USER_SPECTRUM_EXAMPLE));
        let prep = prepare_markdown(USER_SPECTRUM_EXAMPLE);
        let md = prep.markdown.as_ref();

        // Tất cả 6 mục đều đã được dedent về cấp gốc `* **...`
        let lines: Vec<&str> = md.lines().collect();
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[0], "* **Tia gamma:** &lt; 10<sup>-11</sup> m");
        assert_eq!(
            lines[1],
            "* **Tia X:** 10<sup>-11</sup> m - 10<sup>-8</sup> m"
        );
        assert_eq!(
            lines[2],
            "* **Tia tử ngoại:** 10<sup>-8</sup> m - 3,8 · 10<sup>-7</sup> m"
        );
        assert_eq!(
            lines[3],
            "* **Ánh sáng khả kiến:** 3,8 · 10<sup>-7</sup> m - 7,6 · 10<sup>-7</sup> m"
        );
        assert_eq!(
            lines[4],
            "* **Tia hồng ngoại:** 7,6 · 10<sup>-7</sup> m đến &lt; 10<sup>-3</sup> m"
        );
        assert_eq!(lines[5], "* **Sóng vô tuyến:** &gt; 10<sup>-3</sup> m");
        assert_eq!(lines[6], "");
        assert_eq!(
            lines[7],
            "*(Quy đổi: 1 nm = 10<sup>-9</sup> m; 1 μm = 10<sup>-6</sup> m; 1 mm = 10<sup>-3</sup> m)*"
        );
    }

    #[test]
    fn rejects_ordinary_chat_messages_without_false_positives() {
        for plain in [
            "Xin chào mọi người!",
            "Giá $5 và $10 nhé",
            "Khoảng $5-$10 một cái",
            "Tốn 10$ rồi",
            "2 * 3 * 4 = 24",
            "file_name_1 và file_name_2",
            "#123 lỗi đăng nhập",
            "- Mai họp lúc 9h nhé",
            "2026. Chúc mừng năm mới",
            ":-* :* ^_^ >_< *_* ~_~",
            "Xem thêm https://en.wikipedia.org/wiki/A_B_C nhé",
            "Mã `x_1 * y_2` chỉ là code",
        ] {
            assert!(
                !looks_like_markdown(plain),
                "Không được nhận nhầm thành Markdown: {plain:?}"
            );
        }
    }

    #[test]
    fn escapes_raw_html_and_rewrites_tracking_images_safely() {
        let generic = "* **Kiểu:** Result<Vec<String>, Error>";
        assert!(looks_like_markdown(generic));
        let prep = prepare_markdown(generic);
        assert!(prep.markdown.contains("Result&lt;Vec&lt;String>, Error>"));

        let tracker = "Xem ảnh ![pixel](https://tracker.example/p.png) và **ghi chú**";
        let prep_img = prepare_markdown(tracker);
        assert!(!prep_img.markdown.contains("!["));
        assert!(
            prep_img
                .markdown
                .contains("[🖼 pixel](https://tracker.example/p.png)")
        );
    }

    #[test]
    fn preserves_intentional_nested_lists_and_chat_line_breaks() {
        let nested = "* Các loại sóng:\n  * Tia gamma\n  * Tia X";
        let prep = prepare_markdown(nested);
        assert!(prep.markdown.contains("\n  * Tia gamma\n  * Tia X"));

        let multi_line = "**Lịch học:**\nThứ 2: Toán\nThứ 4: Lý";
        let prep_lines = prepare_markdown(multi_line);
        assert_eq!(
            prep_lines.markdown.as_ref(),
            "**Lịch học:**  \nThứ 2: Toán  \nThứ 4: Lý"
        );
    }

    #[test]
    fn formats_common_latex_constructs_and_handles_malformed_input_safely() {
        assert_eq!(format_latex_math(r"\frac{1}{2}", false), "<sup>1</sup>⁄<sub>2</sub>");
        assert_eq!(
            format_latex_math(r"\frac{x^2 + 1}{2x}", false),
            "(x<sup>2</sup> + 1)/2x"
        );
        assert_eq!(format_latex_math(r"\sqrt{2}", false), "√2");
        assert_eq!(
            format_latex_math(r"\sqrt[3]{x + 1}", false),
            "<sup>3</sup>√(x + 1)"
        );
        assert_eq!(format_latex_math(r"90^\circ", false), "90°");
        assert_eq!(format_latex_math(r"x_{i+1}", false), "x<sub>i+1</sub>");
        assert_eq!(format_latex_math(r"2^{n_0}", false), "2<sup>n₀</sup>");
        assert_eq!(format_latex_math(r"\alpha \le \beta", false), "α ≤ β");
        assert_eq!(format_latex_math(r"|x|", false), "&#124;x&#124;");

        // Malformed / deeply nested input must never panic
        let deep = format!("$10^{{{}1}}$", "{".repeat(40));
        let _ = prepare_markdown(&deep);
        let _ = prepare_markdown("$\\unknowncmd{abc}$ và $chưa đóng");
    }

    #[test]
    fn toggle_plain_override_roundtrips_and_clears() {
        let key = "test-md-toggle-key";
        assert!(!is_plain_override(key));
        assert!(toggle_plain_override(key));
        assert!(is_plain_override(key));
        assert!(!toggle_plain_override(key));
        assert!(!is_plain_override(key));

        assert!(toggle_plain_override(key));
        clear_caches();
        assert!(!is_plain_override(key));
    }
}
