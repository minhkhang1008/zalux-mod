//! Bộ công cụ đọc tài liệu cục bộ, nén ảnh Vision và truy vấn Web chống SSRF cho trợ lý AI Zalux.
//!
//! Nguyên tắc kỷ luật RAM & bảo mật:
//! - Không bao giờ dùng `fs::read_to_string` hay `resp.bytes().await` không giới hạn.
//! - Mọi luồng đọc tệp văn bản đều đi qua `BufReader` + `.take(MAX_TEXT_FILE_SCAN_BYTES)`.
//! - Mọi mục XML bên trong `.docx` / `.xlsx` đều bọc `.take(MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES)` để chặn zip bomb.
//! - Mọi kết nối HTTP/HTTPS đều đi qua bộ phân giải DNS kiểm duyệt IP công cộng (`is_public_global_ip`),
//!   tự kiểm soát tối đa 3 bước chuyển hướng (redirect) và cắt luồng tải tại `MAX_WEB_BODY_BYTES` (384 KB).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageReader, Limits};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use reqwest::dns::{Addrs, Name as DnsName, Resolve, Resolving};
use zip::ZipArchive;

/// Giới hạn ký tự tối đa trả về từ một lần gọi công cụ AI.
pub const MAX_TOOL_TEXT_CHARS: usize = 16_000;
/// Giới hạn số byte tối đa quét trên một tệp văn bản thô (16 MB).
pub const MAX_TEXT_FILE_SCAN_BYTES: u64 = 16 * 1024 * 1024;
/// Giới hạn số byte sau giải nén tối đa cho mỗi thành phần XML trong `.docx` / `.xlsx` (12 MB, chống zip bomb).
pub const MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES: u64 = 12 * 1024 * 1024;
/// Giới hạn dung lượng phản hồi HTTP tối đa đọc vào bộ nhớ khi lướt web / tìm kiếm (384 KB).
pub const MAX_WEB_BODY_BYTES: usize = 384 * 1024;

const MAX_OFFICE_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
const DOCX_CHARS_PER_PAGE: usize = 14_000;
const XLSX_ROWS_PER_PAGE: usize = 200;
const XLSX_PAGE_MAX_CHARS: usize = 14_000;
const XLSX_MAX_SHARED_STRINGS: usize = 50_000;
const XLSX_MAX_SHARED_STRINGS_BYTES: usize = 4 * 1024 * 1024;
const XLSX_MAX_DENSE_COLS: usize = 64;
const TEXT_LINES_PER_PAGE: usize = 300;
const TEXT_PAGE_MAX_CHARS: usize = 14_000;

const MAX_VISION_IMAGE_FILE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_VISION_DECODE_ALLOC_BYTES: u64 = 96 * 1024 * 1024;
const MAX_VISION_SOURCE_DIM: u32 = 8_192;
const MAX_VISION_TARGET_DIM: u32 = 1_024;
const VISION_JPEG_QUALITY: u8 = 78;

const MAX_HTTP_REDIRECTS: usize = 3;
const WEB_READER_MAX_CHARS: usize = 14_000;
const SAFE_BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";

static SAFE_HTTP_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

// ---------------------------------------------------------------------------
// Cắt chuỗi an toàn trên ranh giới UTF-8
// ---------------------------------------------------------------------------

fn truncate_chars(s: &str, max_chars: usize) -> (&str, bool) {
    if s.len() <= max_chars {
        return (s, false);
    }
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => (&s[..idx], true),
        None => (s, false),
    }
}

fn cap_tool_output(s: String) -> String {
    let (head, truncated) = truncate_chars(&s, MAX_TOOL_TEXT_CHARS);
    if !truncated {
        return s;
    }
    const SUFFIX: &str = "\n...[Đã giới hạn độ dài đầu ra công cụ]";
    let keep = MAX_TOOL_TEXT_CHARS.saturating_sub(SUFFIX.chars().count());
    let (trimmed, _) = truncate_chars(head, keep);
    let mut out = trimmed.to_string();
    out.push_str(SUFFIX);
    out
}

// ---------------------------------------------------------------------------
// 1. Đọc tài liệu cục bộ đa định dạng với ngân sách RAM cố định
// ---------------------------------------------------------------------------

/// Đọc tài liệu cục bộ theo phần mở rộng (`.pdf`, `.docx`, `.xlsx`, ảnh OCR, hoặc tệp văn bản/mã nguồn UTF-8)
/// với cơ chế phân trang (`page_or_offset`) và lọc sheet (`sheet_filter` cho `.xlsx`).
pub fn read_local_document(
    path: &Path,
    page_or_offset: usize,
    sheet_filter: Option<&str>,
) -> Result<String, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Không tìm thấy hoặc không thể truy cập tệp: {e}"))?;
    if !meta.is_file() {
        return Err("Đường dẫn không phải là một tệp tin hợp lệ".into());
    }

    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tai-lieu");
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let result = match ext.as_str() {
        "pdf" => read_pdf_document(path, filename, page_or_offset),
        "docx" => read_docx_document(path, filename, meta.len(), page_or_offset),
        "xlsx" => read_xlsx_document(path, filename, meta.len(), page_or_offset, sheet_filter),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" => read_image_ocr_document(path, filename),
        ext_str if is_known_text_extension(ext_str) => {
            read_text_file_paginated(path, filename, page_or_offset)
        }
        _ => {
            if sniff_is_utf8_text_file(path)? {
                read_text_file_paginated(path, filename, page_or_offset)
            } else {
                Err(format!(
                    "Định dạng tệp '.{}' chưa hỗ trợ đọc văn bản trực tiếp (tệp nhị phân)",
                    if ext.is_empty() { "không rõ" } else { &ext }
                ))
            }
        }
    }?;

    Ok(cap_tool_output(result))
}

fn is_known_text_extension(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "markdown"
            | "csv"
            | "tsv"
            | "json"
            | "jsonl"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "log"
            | "rs"
            | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
            | "c"
            | "cpp"
            | "cc"
            | "h"
            | "hpp"
            | "java"
            | "go"
            | "swift"
            | "kt"
            | "css"
            | "scss"
            | "ini"
            | "cfg"
            | "conf"
    )
}

fn read_pdf_document(path: &Path, filename: &str, page_or_offset: usize) -> Result<String, String> {
    let start_page = page_or_offset.max(1);
    let res = crate::system::ai_ocr::extract_pdf_pages(path, start_page, 8)?;
    let mut out = format!(
        "[PDF: {filename} · Trang {}..{} / Tổng {}]\n",
        res.start_page, res.end_page, res.total_pages
    );
    out.push_str(res.text.trim());
    if res.end_page < res.total_pages {
        out.push_str(&format!(
            "\n[Còn trang sau — truyền page_or_offset={} để đọc tiếp]",
            res.end_page + 1
        ));
    }
    Ok(out)
}

fn read_image_ocr_document(path: &Path, filename: &str) -> Result<String, String> {
    let ocr_text = crate::system::ai_ocr::recognize_image_text(path)?;
    let trimmed = ocr_text.trim();
    if trimmed.is_empty() {
        Ok(format!(
            "[Ảnh: {filename}]\n(Không phát hiện văn bản rõ ràng trong ảnh qua OCR cục bộ)"
        ))
    } else {
        let (capped, _) = truncate_chars(trimmed, 14_500);
        Ok(format!("[Ảnh OCR: {filename}]\n{capped}"))
    }
}

// --- Giải mã thực thể XML cho quick-xml 0.41 (`Event::GeneralRef`) ---

fn resolve_xml_general_ref(r: &BytesRef<'_>, out: &mut String) {
    if let Ok(Some(ch)) = r.resolve_char_ref() {
        if ch != '\0' {
            out.push(ch);
        }
        return;
    }
    if let Ok(name) = r.decode() {
        match name.as_ref() {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "nbsp" => out.push(' '),
            _ => {}
        }
    }
}

fn decode_xml_attr(attr: &quick_xml::events::attributes::Attribute<'_>) -> Option<String> {
    attr.normalized_value(XmlVersion::Implicit1_0)
        .ok()
        .map(|cow| cow.into_owned())
}

// --- DOCX streaming reader (`word/document.xml`) ---

struct PaginatedCharSink {
    start_char: usize,
    end_char: usize,
    total_chars: usize,
    consecutive_newlines: u8,
    slice: String,
}

impl PaginatedCharSink {
    fn new(start_char: usize, end_char: usize) -> Self {
        Self {
            start_char,
            end_char,
            total_chars: 0,
            consecutive_newlines: 0,
            slice: String::with_capacity(4096),
        }
    }

    fn push_char(&mut self, ch: char) {
        if ch == '\r' || ch == '\0' {
            return;
        }
        if ch == '\n' {
            // Bỏ dòng trắng đầu tệp và giới hạn tối đa 2 dấu xuống dòng liên tiếp.
            if self.total_chars == 0 || self.consecutive_newlines >= 2 {
                return;
            }
            self.consecutive_newlines += 1;
        } else {
            self.consecutive_newlines = 0;
        }

        if self.total_chars >= self.start_char && self.total_chars < self.end_char {
            self.slice.push(ch);
        }
        self.total_chars += 1;
    }

    fn push_str(&mut self, s: &str) {
        for ch in s.chars() {
            self.push_char(ch);
        }
    }
}

fn read_docx_document(
    path: &Path,
    filename: &str,
    file_len: u64,
    page_or_offset: usize,
) -> Result<String, String> {
    if file_len == 0 {
        return Err("Tệp DOCX rỗng (0 byte)".into());
    }
    if file_len > MAX_OFFICE_ARCHIVE_BYTES {
        return Err("Tệp DOCX vượt quá giới hạn an toàn 64 MB".into());
    }

    let file = File::open(path).map_err(|e| format!("Không mở được tệp DOCX: {e}"))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| format!("Tệp DOCX không phải gói ZIP hợp lệ: {e}"))?;

    let doc_entry = archive
        .by_name("word/document.xml")
        .map_err(|_| "Không tìm thấy word/document.xml bên trong tệp DOCX".to_string())?;
    if doc_entry.size() > MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES {
        return Err("Nội dung word/document.xml vượt quá giới hạn giải nén 12 MB".into());
    }

    let page = page_or_offset.max(1);
    let start_char = (page - 1).saturating_mul(DOCX_CHARS_PER_PAGE);
    let end_char = start_char.saturating_add(DOCX_CHARS_PER_PAGE);
    let mut sink = PaginatedCharSink::new(start_char, end_char);

    let bounded = BufReader::with_capacity(8192, doc_entry.take(MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES));
    let mut xml = Reader::from_reader(bounded);
    xml.config_mut().check_end_names = false;

    let mut buf = Vec::with_capacity(4096);
    let mut in_wt = false;
    let mut pending_cell_tab = false;

    loop {
        buf.clear();
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"t" => {
                        if pending_cell_tab {
                            sink.push_char('\t');
                            pending_cell_tab = false;
                        }
                        in_wt = true;
                    }
                    b"tab" => sink.push_char('\t'),
                    b"br" | b"cr" => sink.push_char('\n'),
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"tab" => sink.push_char('\t'),
                    b"br" | b"cr" => sink.push_char('\n'),
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"t" => in_wt = false,
                    b"p" => {
                        if !pending_cell_tab {
                            sink.push_char('\n');
                        }
                    }
                    b"tc" => {
                        pending_cell_tab = true;
                    }
                    b"tr" => {
                        pending_cell_tab = false;
                        sink.push_char('\n');
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(e)) if in_wt => {
                if let Ok(decoded) = e.decode() {
                    sink.push_str(&decoded);
                }
            }
            Ok(Event::CData(e)) if in_wt => {
                if let Ok(s) = std::str::from_utf8(&e) {
                    sink.push_str(s);
                }
            }
            Ok(Event::GeneralRef(e)) if in_wt => {
                let mut tmp = String::new();
                resolve_xml_general_ref(&e, &mut tmp);
                sink.push_str(&tmp);
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Lỗi đọc cấu trúc XML của DOCX: {e}")),
            _ => {}
        }
    }

    let total_chars = sink.total_chars;
    let total_pages = if total_chars == 0 {
        1
    } else {
        total_chars.div_ceil(DOCX_CHARS_PER_PAGE)
    };

    if total_chars == 0 {
        return Ok(format!("[DOCX: {filename} · Tài liệu trống]"));
    }
    if start_char >= total_chars {
        return Ok(format!(
            "[DOCX: {filename} · Trang {page}/{total_pages} · Tổng {total_chars} ký tự]\n(Trang {page} vượt quá cuối tài liệu; hãy truyền page_or_offset trong khoảng 1..={total_pages})"
        ));
    }

    let shown_start = start_char + 1;
    let shown_end = end_char.min(total_chars);
    let mut out = format!(
        "[DOCX: {filename} · Trang {page}/{total_pages} · Ký tự {shown_start}..{shown_end} / Tổng {total_chars}]\n"
    );
    out.push_str(sink.slice.trim_end());
    if page < total_pages {
        out.push_str(&format!(
            "\n[Còn nội dung phía sau — truyền page_or_offset={} để đọc tiếp]",
            page + 1
        ));
    }
    Ok(out)
}

// --- XLSX streaming reader (`xl/sharedStrings.xml` + `xl/workbook.xml` + `xl/worksheets/sheet*.xml`) ---

#[derive(Clone, Debug)]
struct XlsxSheetMeta {
    name: String,
    zip_path: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum XlsxCellKind {
    SharedString,
    InlineString,
    Boolean,
    Raw,
}

fn read_xlsx_document(
    path: &Path,
    filename: &str,
    file_len: u64,
    page_or_offset: usize,
    sheet_filter: Option<&str>,
) -> Result<String, String> {
    if file_len == 0 {
        return Err("Tệp XLSX rỗng (0 byte)".into());
    }
    if file_len > MAX_OFFICE_ARCHIVE_BYTES {
        return Err("Tệp XLSX vượt quá giới hạn an toàn 64 MB".into());
    }

    let file = File::open(path).map_err(|e| format!("Không mở được tệp XLSX: {e}"))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| format!("Tệp XLSX không phải gói ZIP hợp lệ: {e}"))?;

    let shared_strings = parse_xlsx_shared_strings(&mut archive)?;
    let all_sheets = discover_xlsx_sheets(&mut archive)?;
    if all_sheets.is_empty() {
        return Err("Không tìm thấy worksheet nào bên trong tệp XLSX".into());
    }

    let all_sheet_names: Vec<&str> = all_sheets.iter().map(|s| s.name.as_str()).collect();
    let filter_trimmed = sheet_filter.map(str::trim).filter(|s| !s.is_empty());

    let selected_sheets: Vec<XlsxSheetMeta> = if let Some(flt) = filter_trimmed {
        let flt_lower = flt.to_lowercase();
        let exact: Vec<XlsxSheetMeta> = all_sheets
            .iter()
            .filter(|s| s.name.to_lowercase() == flt_lower)
            .cloned()
            .collect();
        if !exact.is_empty() {
            exact
        } else {
            all_sheets
                .iter()
                .filter(|s| s.name.to_lowercase().contains(&flt_lower))
                .cloned()
                .collect()
        }
    } else {
        all_sheets.clone()
    };

    if selected_sheets.is_empty() {
        return Err(format!(
            "Không tìm thấy sheet khớp {:?}. Danh sách sheet hiện có: {}",
            filter_trimmed.unwrap_or_default(),
            all_sheet_names.join(", ")
        ));
    }

    let start_row = page_or_offset.max(1);
    let max_end_row = start_row.saturating_add(XLSX_ROWS_PER_PAGE - 1);

    let mut global_row_idx = 0usize;
    let mut shown_first = 0usize;
    let mut shown_last = 0usize;
    let mut body = String::with_capacity(4096);
    let mut body_chars = 0usize;
    let mut budget_full = false;
    let multi_sheet = selected_sheets.len() > 1;

    for sheet in &selected_sheets {
        let mut sheet_header_printed = false;
        stream_xlsx_worksheet(
            &mut archive,
            &sheet.zip_path,
            &shared_strings,
            |excel_row_num, formatted_cells| {
                global_row_idx += 1;
                if budget_full || global_row_idx < start_row || global_row_idx > max_end_row {
                    return;
                }

                let mut line = String::new();
                if !sheet_header_printed {
                    if !body.is_empty() {
                        line.push('\n');
                    }
                    line.push_str(&format!("### Sheet: {}\n", sheet.name));
                }
                if multi_sheet {
                    line.push_str(&format!(
                        "Row {excel_row_num} (#{global_row_idx}): {formatted_cells}\n"
                    ));
                } else {
                    line.push_str(&format!("Row {excel_row_num}: {formatted_cells}\n"));
                }

                let line_chars = line.chars().count();
                if body_chars + line_chars > XLSX_PAGE_MAX_CHARS && shown_last > 0 {
                    budget_full = true;
                    return;
                }

                if shown_first == 0 {
                    shown_first = global_row_idx;
                }
                shown_last = global_row_idx;
                sheet_header_printed = true;
                body_chars += line_chars;
                body.push_str(&line);
            },
        )?;
    }

    let selected_names: Vec<&str> = selected_sheets.iter().map(|s| s.name.as_str()).collect();
    if global_row_idx == 0 {
        return Ok(format!(
            "[XLSX: {filename} · Sheets: {} · Đang đọc: {} · 0 dòng dữ liệu]",
            all_sheet_names.join(", "),
            selected_names.join(", ")
        ));
    }

    if shown_first == 0 {
        return Ok(format!(
            "[XLSX: {filename} · Sheets: {} · Tổng {global_row_idx} dòng]\n(Dòng bắt đầu {start_row} vượt quá tổng số {global_row_idx} dòng có dữ liệu)",
            all_sheet_names.join(", ")
        ));
    }

    let mut out = format!(
        "[XLSX: {filename} · Sheets: {} · Đang đọc: {} · Dòng {shown_first}..{shown_last} / Tổng {global_row_idx} dòng]\n",
        all_sheet_names.join(", "),
        selected_names.join(", ")
    );
    out.push_str(body.trim_end());
    if shown_last < global_row_idx {
        out.push_str(&format!(
            "\n[Còn dòng phía dưới — truyền page_or_offset={} để đọc tiếp]",
            shown_last + 1
        ));
    }
    Ok(out)
}

fn parse_xlsx_shared_strings<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Vec<String>, String> {
    let Ok(entry) = archive.by_name("xl/sharedStrings.xml") else {
        return Ok(Vec::new());
    };
    if entry.size() > MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES {
        return Err("Bảng chuỗi dùng chung xl/sharedStrings.xml vượt quá giới hạn 12 MB".into());
    }

    let bounded = BufReader::with_capacity(8192, entry.take(MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES));
    let mut xml = Reader::from_reader(bounded);
    xml.config_mut().check_end_names = false;

    let mut strings = Vec::new();
    let mut total_bytes = 0usize;
    let mut buf = Vec::with_capacity(2048);
    let mut in_si = false;
    let mut in_t = false;
    let mut in_rph = false;
    let mut current = String::new();

    loop {
        buf.clear();
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"si" => {
                    in_si = true;
                    current.clear();
                }
                b"rPh" => in_rph = true,
                b"t" if in_si && !in_rph => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == b"si" && strings.len() < XLSX_MAX_SHARED_STRINGS {
                    strings.push(String::new());
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"rPh" => in_rph = false,
                b"si" => {
                    in_si = false;
                    in_t = false;
                    if strings.len() < XLSX_MAX_SHARED_STRINGS
                        && total_bytes + current.len() <= XLSX_MAX_SHARED_STRINGS_BYTES
                    {
                        total_bytes += current.len();
                        strings.push(std::mem::take(&mut current));
                    } else {
                        current.clear();
                    }
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_si && in_t && !in_rph => {
                if let Ok(decoded) = e.decode() {
                    if current.len() < 8192 {
                        current.push_str(&decoded);
                    }
                }
            }
            Ok(Event::CData(e)) if in_si && in_t && !in_rph => {
                if let Ok(s) = std::str::from_utf8(&e) {
                    if current.len() < 8192 {
                        current.push_str(s);
                    }
                }
            }
            Ok(Event::GeneralRef(e)) if in_si && in_t && !in_rph => {
                if current.len() < 8192 {
                    resolve_xml_general_ref(&e, &mut current);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Lỗi đọc xl/sharedStrings.xml: {e}")),
            _ => {}
        }
    }

    Ok(strings)
}

fn discover_xlsx_sheets<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Vec<XlsxSheetMeta>, String> {
    let existing_names: Vec<String> = archive.file_names().map(str::to_string).collect();

    // Đọc bảng ánh xạ rId -> đường dẫn tệp worksheet nếu có.
    let mut rel_targets: HashMap<String, String> = HashMap::new();
    if let Ok(rel_entry) = archive.by_name("xl/_rels/workbook.xml.rels") {
        if rel_entry.size() <= MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES {
            let bounded =
                BufReader::with_capacity(4096, rel_entry.take(MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES));
            let mut xml = Reader::from_reader(bounded);
            xml.config_mut().check_end_names = false;
            let mut buf = Vec::with_capacity(1024);
            loop {
                buf.clear();
                match xml.read_event_into(&mut buf) {
                    Ok(Event::Start(e) | Event::Empty(e))
                        if e.local_name().as_ref() == b"Relationship" =>
                    {
                        let mut id = None;
                        let mut target = None;
                        for attr in e.attributes().flatten() {
                            match attr.key.local_name().as_ref() {
                                b"Id" => id = decode_xml_attr(&attr),
                                b"Target" => target = decode_xml_attr(&attr),
                                _ => {}
                            }
                        }
                        if let (Some(id), Some(target)) = (id, target) {
                            let normalized = if let Some(stripped) = target.strip_prefix('/') {
                                stripped.to_string()
                            } else if target.starts_with("xl/") {
                                target
                            } else {
                                format!("xl/{target}")
                            };
                            rel_targets.insert(id, normalized);
                        }
                    }
                    Ok(Event::Eof) => break,
                    Err(_) => break,
                    _ => {}
                }
            }
        }
    }

    let mut sheets = Vec::new();
    if let Ok(wb_entry) = archive.by_name("xl/workbook.xml") {
        if wb_entry.size() <= MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES {
            let bounded =
                BufReader::with_capacity(4096, wb_entry.take(MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES));
            let mut xml = Reader::from_reader(bounded);
            xml.config_mut().check_end_names = false;
            let mut buf = Vec::with_capacity(1024);
            let mut ordinal = 0usize;

            loop {
                buf.clear();
                match xml.read_event_into(&mut buf) {
                    Ok(Event::Start(e) | Event::Empty(e))
                        if e.local_name().as_ref() == b"sheet" =>
                    {
                        ordinal += 1;
                        let mut name = None;
                        let mut rid = None;
                        let mut sheet_id = None;
                        for attr in e.attributes().flatten() {
                            match attr.key.local_name().as_ref() {
                                b"name" => name = decode_xml_attr(&attr),
                                b"id" => rid = decode_xml_attr(&attr),
                                b"sheetId" => sheet_id = decode_xml_attr(&attr),
                                _ => {}
                            }
                        }
                        let sheet_name = name.unwrap_or_else(|| format!("Sheet{ordinal}"));
                        let candidate_from_rel =
                            rid.as_ref().and_then(|r| rel_targets.get(r)).cloned();
                        let fallback_ord = format!("xl/worksheets/sheet{ordinal}.xml");
                        let fallback_sid = sheet_id
                            .as_deref()
                            .map(|sid| format!("xl/worksheets/sheet{sid}.xml"));

                        let resolved = candidate_from_rel
                            .filter(|p| existing_names.iter().any(|n| n == p))
                            .or_else(|| {
                                if existing_names.iter().any(|n| n == &fallback_ord) {
                                    Some(fallback_ord)
                                } else {
                                    fallback_sid
                                        .filter(|p| existing_names.iter().any(|n| n == p))
                                }
                            });

                        if let Some(zip_path) = resolved {
                            sheets.push(XlsxSheetMeta {
                                name: sheet_name,
                                zip_path,
                            });
                        }
                    }
                    Ok(Event::Eof) => break,
                    Err(e) => return Err(format!("Lỗi đọc xl/workbook.xml: {e}")),
                    _ => {}
                }
            }
        }
    }

    // Fallback khi tệp XLSX tối giản không có workbook.xml.
    if sheets.is_empty() {
        let mut raw_sheets: Vec<(usize, String)> = existing_names
            .iter()
            .filter_map(|name| {
                let rest = name.strip_prefix("xl/worksheets/sheet")?;
                let num_str = rest.strip_suffix(".xml")?;
                let num = num_str.parse::<usize>().unwrap_or(usize::MAX);
                Some((num, name.clone()))
            })
            .collect();
        raw_sheets.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (idx, (_, zip_path)) in raw_sheets.into_iter().enumerate() {
            sheets.push(XlsxSheetMeta {
                name: format!("Sheet{}", idx + 1),
                zip_path,
            });
        }
    }

    sheets.truncate(64);
    Ok(sheets)
}

fn parse_excel_cell_ref(cell_ref: &str) -> (Option<usize>, Option<usize>, String) {
    let mut col_letters = String::new();
    let mut col_val: usize = 0;
    let mut has_col = false;
    let mut row_digits = String::new();

    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() && row_digits.is_empty() {
            has_col = true;
            let upper = b.to_ascii_uppercase();
            col_letters.push(upper as char);
            col_val = col_val
                .saturating_mul(26)
                .saturating_add((upper - b'A') as usize + 1);
        } else if b.is_ascii_digit() {
            row_digits.push(b as char);
        }
    }
    let col_idx = if has_col && col_val > 0 {
        Some(col_val - 1)
    } else {
        None
    };
    let row_num = row_digits.parse::<usize>().ok();
    (col_idx, row_num, col_letters)
}

fn parse_xlsx_cell_attrs(e: &BytesStart<'_>) -> (Option<usize>, Option<usize>, String, XlsxCellKind) {
    let mut col_idx = None;
    let mut row_from_cell = None;
    let mut col_letters = String::new();
    let mut kind = XlsxCellKind::Raw;

    for attr in e.attributes().flatten() {
        match attr.key.local_name().as_ref() {
            b"r" => {
                if let Some(r_str) = decode_xml_attr(&attr) {
                    let (c, r, letters) = parse_excel_cell_ref(&r_str);
                    col_idx = c;
                    row_from_cell = r;
                    col_letters = letters;
                }
            }
            b"t" => {
                if let Some(t_str) = decode_xml_attr(&attr) {
                    kind = match t_str.as_str() {
                        "s" => XlsxCellKind::SharedString,
                        "inlineStr" => XlsxCellKind::InlineString,
                        "b" => XlsxCellKind::Boolean,
                        _ => XlsxCellKind::Raw,
                    };
                }
            }
            _ => {}
        }
    }

    (col_idx, row_from_cell, col_letters, kind)
}

fn stream_xlsx_worksheet<R, F>(
    archive: &mut ZipArchive<R>,
    zip_path: &str,
    shared_strings: &[String],
    mut on_row: F,
) -> Result<(), String>
where
    R: Read + std::io::Seek,
    F: FnMut(usize, &str),
{
    let entry = archive
        .by_name(zip_path)
        .map_err(|_| format!("Không tìm thấy worksheet {zip_path} trong XLSX"))?;
    if entry.size() > MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES {
        return Err(format!(
            "Worksheet {zip_path} vượt quá giới hạn giải nén 12 MB"
        ));
    }

    let bounded = BufReader::with_capacity(8192, entry.take(MAX_ZIP_ENTRY_UNCOMPRESSED_BYTES));
    let mut xml = Reader::from_reader(bounded);
    xml.config_mut().check_end_names = false;

    let mut buf = Vec::with_capacity(4096);
    let mut auto_row_num = 0usize;
    let mut current_row_num = 0usize;
    let mut in_row = false;
    let mut in_cell = false;
    let mut in_v = false;
    let mut in_is_t = false;
    let mut in_f = false;

    let mut next_col_idx = 0usize;
    let mut cell_col_idx = 0usize;
    let mut cell_col_letters = String::new();
    let mut cell_kind = XlsxCellKind::Raw;
    let mut cell_val = String::new();
    let mut cell_formula = String::new();

    let mut dense_cols: Vec<String> = Vec::new();
    let mut sparse_extra: Vec<String> = Vec::new();
    let mut row_bytes: usize = 0;
    const MAX_SPARSE_EXTRA_COLS: usize = 128;
    const MAX_ROW_TEXT_BYTES: usize = 32_768;

    loop {
        buf.clear();
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"row" => {
                    auto_row_num += 1;
                    current_row_num = auto_row_num;
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"r" {
                            if let Some(n) =
                                decode_xml_attr(&attr).and_then(|s| s.parse::<usize>().ok())
                            {
                                current_row_num = n;
                                auto_row_num = n;
                            }
                        }
                    }
                    in_row = true;
                    next_col_idx = 0;
                    dense_cols.clear();
                    sparse_extra.clear();
                    row_bytes = 0;
                }
                b"c" if in_row => {
                    in_cell = true;
                    in_v = false;
                    in_is_t = false;
                    in_f = false;
                    cell_val.clear();
                    cell_formula.clear();
                    let (c_opt, r_opt, letters, kind) = parse_xlsx_cell_attrs(&e);
                    if let Some(rn) = r_opt {
                        if current_row_num == 0 {
                            current_row_num = rn;
                        }
                    }
                    cell_col_idx = c_opt.unwrap_or(next_col_idx);
                    next_col_idx = cell_col_idx.saturating_add(1);
                    cell_col_letters = letters;
                    cell_kind = kind;
                }
                b"v" if in_cell => in_v = true,
                b"t" if in_cell && cell_kind == XlsxCellKind::InlineString => in_is_t = true,
                b"f" if in_cell => in_f = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if in_row && e.local_name().as_ref() == b"c" {
                    let (c_opt, _, _, _) = parse_xlsx_cell_attrs(&e);
                    let col = c_opt.unwrap_or(next_col_idx);
                    next_col_idx = col.saturating_add(1);
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"v" => in_v = false,
                b"t" => in_is_t = false,
                b"f" => in_f = false,
                b"c" if in_cell => {
                    in_cell = false;
                    let resolved = resolve_xlsx_cell_display(
                        cell_kind,
                        &cell_val,
                        &cell_formula,
                        shared_strings,
                    );
                    if !resolved.is_empty() && row_bytes < MAX_ROW_TEXT_BYTES {
                        let clean = sanitize_cell_text(&resolved);
                        if cell_col_idx < XLSX_MAX_DENSE_COLS {
                            if dense_cols.len() <= cell_col_idx {
                                dense_cols.resize(cell_col_idx + 1, String::new());
                            }
                            row_bytes = row_bytes.saturating_add(clean.len());
                            dense_cols[cell_col_idx] = clean;
                        } else if sparse_extra.len() < MAX_SPARSE_EXTRA_COLS {
                            let label = if cell_col_letters.is_empty() {
                                format!("C{}", cell_col_idx + 1)
                            } else {
                                cell_col_letters.clone()
                            };
                            let entry = format!("{label}={clean}");
                            row_bytes = row_bytes.saturating_add(entry.len());
                            sparse_extra.push(entry);
                        }
                    }
                }
                b"row" if in_row => {
                    in_row = false;
                    while dense_cols.last().is_some_and(|s| s.is_empty()) {
                        dense_cols.pop();
                    }
                    if !dense_cols.is_empty() || !sparse_extra.is_empty() {
                        let mut line = dense_cols.join(" | ");
                        if !sparse_extra.is_empty() {
                            if !line.is_empty() {
                                line.push_str(" | ");
                            }
                            line.push_str(&sparse_extra.join(" | "));
                        }
                        on_row(current_row_num, &line);
                    }
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_cell && (in_v || in_is_t || in_f) => {
                if let Ok(decoded) = e.decode() {
                    if in_v || in_is_t {
                        if cell_val.len() < 4096 {
                            cell_val.push_str(&decoded);
                        }
                    } else if in_f && cell_formula.len() < 512 {
                        cell_formula.push_str(&decoded);
                    }
                }
            }
            Ok(Event::CData(e)) if in_cell && (in_v || in_is_t) => {
                if let Ok(s) = std::str::from_utf8(&e) {
                    if cell_val.len() < 4096 {
                        cell_val.push_str(s);
                    }
                }
            }
            Ok(Event::GeneralRef(e)) if in_cell && (in_v || in_is_t || in_f) => {
                if in_v || in_is_t {
                    if cell_val.len() < 4096 {
                        resolve_xml_general_ref(&e, &mut cell_val);
                    }
                } else if in_f && cell_formula.len() < 512 {
                    resolve_xml_general_ref(&e, &mut cell_formula);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Lỗi đọc worksheet {zip_path}: {e}")),
            _ => {}
        }
    }

    Ok(())
}

fn resolve_xlsx_cell_display(
    kind: XlsxCellKind,
    raw_val: &str,
    formula: &str,
    shared_strings: &[String],
) -> String {
    match kind {
        XlsxCellKind::SharedString => {
            if let Ok(idx) = raw_val.trim().parse::<usize>() {
                shared_strings
                    .get(idx)
                    .cloned()
                    .unwrap_or_else(|| format!("[chuỗi #{idx}]"))
            } else {
                raw_val.trim().to_string()
            }
        }
        XlsxCellKind::InlineString => raw_val.to_string(),
        XlsxCellKind::Boolean => match raw_val.trim() {
            "1" | "true" | "TRUE" => "TRUE".to_string(),
            "0" | "false" | "FALSE" => "FALSE".to_string(),
            other => other.to_string(),
        },
        XlsxCellKind::Raw => {
            let trimmed = raw_val.trim();
            if trimmed.is_empty() && !formula.trim().is_empty() {
                format!("={}", formula.trim())
            } else {
                trimmed.to_string()
            }
        }
    }
}

fn sanitize_cell_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_ws = false;
    for ch in s.trim().chars() {
        if matches!(ch, '\n' | '\r' | '\t') {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            last_ws = false;
            out.push(ch);
        }
    }
    out
}

// --- Streaming UTF-8 text / code file reader (không cấp phát quá 8 KB buffer khi bỏ qua dòng) ---

fn sniff_is_utf8_text_file(path: &Path) -> Result<bool, String> {
    let file = File::open(path).map_err(|e| format!("Không mở được tệp: {e}"))?;
    let mut sample = Vec::with_capacity(4096);
    file.take(4096)
        .read_to_end(&mut sample)
        .map_err(|e| format!("Lỗi đọc mẫu tệp: {e}"))?;
    if sample.is_empty() {
        return Ok(true);
    }
    if sample.contains(&0u8) {
        return Ok(false);
    }
    match std::str::from_utf8(&sample) {
        Ok(_) => Ok(true),
        Err(err) => {
            // Nếu mẫu 4096 byte cắt ngang một ký tự UTF-8 đa byte ở đúng cuối mẫu (<= 3 byte lẻ), vẫn hợp lệ.
            Ok(err.error_len().is_none() && sample.len().saturating_sub(err.valid_up_to()) <= 3)
        }
    }
}

fn read_text_file_paginated(
    path: &Path,
    filename: &str,
    page_or_offset: usize,
) -> Result<String, String> {
    let file = File::open(path).map_err(|e| format!("Không mở được tệp văn bản: {e}"))?;
    let mut reader = BufReader::with_capacity(8192, file.take(MAX_TEXT_FILE_SCAN_BYTES));

    let start_line = if page_or_offset <= 1 {
        1usize
    } else {
        page_or_offset
    };

    // Bước 1: Bỏ qua các dòng 1..start_line trực tiếp trên slice 8 KB mà KHÔNG cấp phát String.
    let mut current_line = 1usize;
    while current_line < start_line {
        let buf = reader
            .fill_buf()
            .map_err(|e| format!("Lỗi đọc luồng tệp văn bản: {e}"))?;
        if buf.is_empty() {
            return Ok(format!(
                "[Tệp: {filename} · Tổng {} dòng (đã hết tệp trước dòng {start_line})]",
                current_line.saturating_sub(1)
            ));
        }
        if let Some(nl_pos) = buf.iter().position(|&b| b == b'\n') {
            reader.consume(nl_pos + 1);
            current_line += 1;
        } else {
            let len = buf.len();
            reader.consume(len);
        }
    }

    // Bước 2: Đọc tối đa TEXT_LINES_PER_PAGE dòng và TEXT_PAGE_MAX_CHARS ký tự, chống cả tệp JSON 1 dòng 16 MB.
    let mut collected = String::with_capacity(4096);
    let mut collected_chars = 0usize;
    let mut lines_read = 0usize;
    let mut line_bytes: Vec<u8> = Vec::with_capacity(256);
    let mut mid_line_truncated = false;
    let mut has_more = false;

    while lines_read < TEXT_LINES_PER_PAGE && collected_chars < TEXT_PAGE_MAX_CHARS {
        line_bytes.clear();
        let max_line_bytes = (TEXT_PAGE_MAX_CHARS - collected_chars)
            .saturating_mul(4)
            .max(256);
        let mut saw_newline = false;
        let mut saw_any_byte = false;

        loop {
            let buf = reader
                .fill_buf()
                .map_err(|e| format!("Lỗi đọc dòng tệp văn bản: {e}"))?;
            if buf.is_empty() {
                break;
            }
            saw_any_byte = true;
            if let Some(nl_pos) = buf.iter().position(|&b| b == b'\n') {
                let take_n = nl_pos.min(max_line_bytes.saturating_sub(line_bytes.len()));
                line_bytes.extend_from_slice(&buf[..take_n]);
                if take_n < nl_pos {
                    mid_line_truncated = true;
                }
                reader.consume(nl_pos + 1);
                saw_newline = true;
                break;
            } else {
                let avail = buf.len();
                let room = max_line_bytes.saturating_sub(line_bytes.len());
                let take_n = avail.min(room);
                line_bytes.extend_from_slice(&buf[..take_n]);
                reader.consume(take_n);
                if line_bytes.len() >= max_line_bytes {
                    mid_line_truncated = true;
                    has_more = true;
                    break;
                }
            }
        }

        if !saw_any_byte {
            break;
        }

        if line_bytes.last() == Some(&b'\r') {
            line_bytes.pop();
        }
        // Loại bỏ UTF-8 BOM ở đầu dòng 1 nếu có.
        let slice_bytes = if start_line == 1
            && lines_read == 0
            && line_bytes.starts_with(&[0xEF, 0xBB, 0xBF])
        {
            &line_bytes[3..]
        } else {
            &line_bytes[..]
        };

        let decoded = String::from_utf8_lossy(slice_bytes);
        let remaining_chars = TEXT_PAGE_MAX_CHARS.saturating_sub(collected_chars);
        let (piece, char_cut) = truncate_chars(&decoded, remaining_chars);
        if lines_read > 0 {
            collected.push('\n');
            collected_chars += 1;
        }
        collected.push_str(piece);
        collected_chars += piece.chars().count();
        lines_read += 1;

        if char_cut || mid_line_truncated {
            collected.push_str(" ...[dòng dài đã cắt bớt]");
            has_more = true;
            break;
        }
        if !saw_newline {
            break;
        }
    }

    if !has_more {
        let next_buf = reader
            .fill_buf()
            .map_err(|e| format!("Lỗi kiểm tra cuối tệp: {e}"))?;
        if !next_buf.is_empty() {
            has_more = true;
        }
    }

    if lines_read == 0 {
        return Ok(format!("[Tệp: {filename} · Tệp trống]"));
    }

    let end_line = start_line + lines_read - 1;
    if has_more {
        let next_offset = end_line + 1;
        Ok(format!(
            "[Tệp: {filename} · Dòng {start_line}..{end_line} / có thêm dòng sau — truyền offset={next_offset} để đọc tiếp]\n{collected}"
        ))
    } else {
        Ok(format!(
            "[Tệp: {filename} · Dòng {start_line}..{end_line} (hết tệp)]\n{collected}"
        ))
    }
}

// ---------------------------------------------------------------------------
// 2. Nén & thu nhỏ ảnh cho Vision LLM (<= 1024px, JPEG quality 78, data URL)
// ---------------------------------------------------------------------------

/// Đọc ảnh cục bộ (<= 20 MB), thu nhỏ về tối đa `1024x1024` bằng `FilterType::Triangle` nếu lớn hơn,
/// mã hoá JPEG chất lượng `78` và trả về chuỗi `data:image/jpeg;base64,...`.
pub fn encode_image_for_vision(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Không tìm thấy hoặc không đọc được tệp ảnh: {e}"))?;
    if !meta.is_file() {
        return Err("Đường dẫn không phải tệp ảnh hợp lệ".into());
    }
    if meta.len() == 0 {
        return Err("Tệp ảnh rỗng (0 byte)".into());
    }
    if meta.len() > MAX_VISION_IMAGE_FILE_BYTES {
        return Err(format!(
            "Tệp ảnh quá lớn ({:.1} MB > giới hạn 20 MB)",
            meta.len() as f64 / (1024.0 * 1024.0)
        ));
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_VISION_SOURCE_DIM);
    limits.max_image_height = Some(MAX_VISION_SOURCE_DIM);
    limits.max_alloc = Some(MAX_VISION_DECODE_ALLOC_BYTES);

    let mut reader = ImageReader::open(path)
        .map_err(|e| format!("Không mở được tệp ảnh: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("Không nhận diện được định dạng ảnh: {e}"))?;
    reader.limits(limits);

    let decoded = reader
        .decode()
        .map_err(|e| format!("Không thể giải mã tệp ảnh: {e}"))?;

    let processed =
        if decoded.width() > MAX_VISION_TARGET_DIM || decoded.height() > MAX_VISION_TARGET_DIM {
            decoded.resize(
                MAX_VISION_TARGET_DIM,
                MAX_VISION_TARGET_DIM,
                FilterType::Triangle,
            )
        } else {
            decoded
        };

    let rgb = processed.into_rgb8();
    let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, VISION_JPEG_QUALITY);
    encoder
        .encode_image(&rgb)
        .map_err(|e| format!("Mã hoá JPEG cho Vision thất bại: {e}"))?;
    drop(rgb);

    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
    Ok(format!("data:image/jpeg;base64,{b64}"))
}

// ---------------------------------------------------------------------------
// 3. Mạng chống SSRF (IP filter + DNS Resolver kiểm duyệt + Web Reader + DDG Search)
// ---------------------------------------------------------------------------

/// Kiểm tra địa chỉ IP có phải IP định tuyến công cộng toàn cầu (chặn mọi dải nội bộ, loopback,
/// link-local, metadata đám mây, CGNAT, tài liệu, multicast và IPv6 ánh xạ IPv4 nội bộ).
pub fn is_public_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_global_ipv4(v4),
        IpAddr::V6(v6) => is_public_global_ipv6(v6),
    }
}

fn is_public_global_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _d] = v4.octets();

    // 0.0.0.0/8 (Unspecified / "This network")
    if a == 0 {
        return false;
    }
    // 10.0.0.0/8 (RFC 1918 Private)
    if a == 10 {
        return false;
    }
    // 100.64.0.0/10 (RFC 6598 Shared CGNAT: 100.64.0.0 .. 100.127.255.255)
    if a == 100 && (b & 0xC0) == 64 {
        return false;
    }
    // 127.0.0.0/8 (Loopback)
    if a == 127 {
        return false;
    }
    // 169.254.0.0/16 (Link-local & Cloud IMDS 169.254.169.254)
    if a == 169 && b == 254 {
        return false;
    }
    // 172.16.0.0/12 (RFC 1918 Private: 172.16.0.0 .. 172.31.255.255)
    if a == 172 && (16..=31).contains(&b) {
        return false;
    }
    // 192.0.0.0/24 (IETF Protocol Assignments) & 192.0.2.0/24 (TEST-NET-1)
    if a == 192 && b == 0 && (c == 0 || c == 2) {
        return false;
    }
    // 192.88.99.0/24 (6to4 Relay Anycast)
    if a == 192 && b == 88 && c == 99 {
        return false;
    }
    // 192.168.0.0/16 (RFC 1918 Private)
    if a == 192 && b == 168 {
        return false;
    }
    // 198.18.0.0/15 (Benchmarking: 198.18.x.x - 198.19.x.x)
    if a == 198 && (b == 18 || b == 19) {
        return false;
    }
    // 198.51.100.0/24 (TEST-NET-2)
    if a == 198 && b == 51 && c == 100 {
        return false;
    }
    // 203.0.113.0/24 (TEST-NET-3)
    if a == 203 && b == 0 && c == 113 {
        return false;
    }
    // 224.0.0.0/4 (Multicast) + 240.0.0.0/4 (Reserved & Broadcast 255.255.255.255)
    if a >= 224 {
        return false;
    }

    true
}

fn is_public_global_ipv6(v6: Ipv6Addr) -> bool {
    if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
        return false;
    }
    // IPv4-mapped (::ffff:a.b.c.d) và IPv4-compatible (::a.b.c.d)
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_public_global_ipv4(mapped);
    }
    if let Some(compat) = v6.to_ipv4() {
        return is_public_global_ipv4(compat);
    }

    let segs = v6.segments();

    // NAT64 Well-Known Prefix (64:ff9b::/96) & Local-Use NAT64 (64:ff9b:1::/48)
    if segs[0] == 0x0064 && segs[1] == 0xff9b {
        if segs[2] == 1 {
            return false;
        }
        if segs[2..=5] == [0, 0, 0, 0] {
            let embedded = Ipv4Addr::new(
                (segs[6] >> 8) as u8,
                segs[6] as u8,
                (segs[7] >> 8) as u8,
                segs[7] as u8,
            );
            return is_public_global_ipv4(embedded);
        }
    }

    // 6to4 (2002::/16) nhúng IPv4 trong segs[1..=2]
    if segs[0] == 0x2002 {
        let embedded = Ipv4Addr::new(
            (segs[1] >> 8) as u8,
            segs[1] as u8,
            (segs[2] >> 8) as u8,
            segs[2] as u8,
        );
        return is_public_global_ipv4(embedded);
    }

    // Unique Local (fc00::/7)
    if (segs[0] & 0xfe00) == 0xfc00 {
        return false;
    }
    // Link-Local (fe80::/10) và Site-Local cũ (fec0::/10)
    if (segs[0] & 0xffc0) == 0xfe80 || (segs[0] & 0xffc0) == 0xfec0 {
        return false;
    }
    // Documentation (2001:db8::/32) & Teredo tunneling (2001:0000::/32)
    if segs[0] == 0x2001 && (segs[1] == 0x0db8 || segs[1] == 0x0000) {
        return false;
    }
    // Discard-Only (100::/64)
    if segs[0] == 0x0100 && segs[1..=3] == [0, 0, 0] {
        return false;
    }

    // Chỉ chấp nhận không gian Global Unicast IANA 2000::/3
    (segs[0] & 0xe000) == 0x2000
}

/// Bộ phân giải DNS gắn trực tiếp vào `reqwest::Client` để đóng hoàn toàn cửa sổ TOCTOU DNS Rebinding:
/// ngay tại thời điểm mở socket, nếu bất kỳ bản ghi A/AAAA nào trỏ vào IP nội bộ, kết nối bị huỷ tức thì.
struct PublicOnlyDnsResolver;

impl Resolve for PublicOnlyDnsResolver {
    fn resolve(&self, name: DnsName) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?
                .collect();
            if resolved.is_empty() {
                return Err(Box::<dyn std::error::Error + Send + Sync>::from(
                    "Không phân giải được địa chỉ IP cho tên miền",
                ));
            }
            if resolved.iter().any(|addr| !is_public_global_ip(addr.ip())) {
                return Err(Box::<dyn std::error::Error + Send + Sync>::from(
                    "Tên miền trỏ về địa chỉ IP nội bộ/đặc biệt bị chặn (SSRF)",
                ));
            }
            let iter: Addrs = Box::new(resolved.into_iter());
            Ok(iter)
        })
    }
}

fn shared_safe_http_client() -> Result<&'static reqwest::Client, String> {
    SAFE_HTTP_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .dns_resolver(Arc::new(PublicOnlyDnsResolver))
                .pool_max_idle_per_host(2)
                .pool_idle_timeout(Duration::from_secs(15))
                .connect_timeout(Duration::from_secs(6))
                .timeout(Duration::from_secs(12))
                .no_proxy()
                .user_agent(SAFE_BROWSER_USER_AGENT)
                .build()
                .map_err(|e| format!("Không thể khởi tạo HTTP client an toàn: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn is_forbidden_local_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
}

async fn validate_and_resolve_public_url(url: &reqwest::Url) -> Result<(), String> {
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "Chỉ cho phép giao thức http/https (giao thức '{other}' bị từ chối)"
            ));
        }
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err("Không cho phép thông tin xác thực (user:password) trong URL".into());
    }

    let port = url
        .port_or_known_default()
        .ok_or_else(|| "Không xác định được cổng kết nối của URL".to_string())?;
    if port != 80 && port != 443 {
        return Err(format!(
            "Cổng {port} bị chặn (chỉ cho phép cổng chuẩn 80 và 443)"
        ));
    }

    let host_raw = url
        .host_str()
        .ok_or_else(|| "URL thiếu tên miền hoặc địa chỉ máy chủ".to_string())?;
    let bare_host = host_raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host_raw);
    if bare_host.is_empty() || is_forbidden_local_hostname(bare_host) {
        return Err("Tên máy chủ cục bộ bị chặn để bảo vệ an toàn mạng nội bộ (SSRF)".into());
    }

    if let Ok(ip) = bare_host.parse::<IpAddr>() {
        if !is_public_global_ip(ip) {
            return Err(format!(
                "Địa chỉ IP {ip} thuộc dải nội bộ/đặc biệt bị chặn (SSRF)"
            ));
        }
        return Ok(());
    }

    let mut count = 0usize;
    let addrs = tokio::net::lookup_host((bare_host, port))
        .await
        .map_err(|e| format!("Không thể phân giải tên miền '{bare_host}': {e}"))?;
    for addr in addrs {
        count += 1;
        if !is_public_global_ip(addr.ip()) {
            return Err(format!(
                "Tên miền '{bare_host}' phân giải ra IP nội bộ/đặc biệt ({}) bị chặn (SSRF)",
                addr.ip()
            ));
        }
    }
    if count == 0 {
        return Err(format!("Tên miền '{bare_host}' không có địa chỉ IP hợp lệ"));
    }

    Ok(())
}

/// Tải thô tối đa `MAX_WEB_BODY_BYTES` qua `chunk().await`, tự theo dõi tối đa 3 redirect với kiểm duyệt SSRF ở mọi chặng.
async fn fetch_url_safe_raw(
    initial_url: reqwest::Url,
) -> Result<(reqwest::Url, Option<String>, Vec<u8>), String> {
    let client = shared_safe_http_client()?;
    let mut current_url = initial_url;

    for hop in 0..=MAX_HTTP_REDIRECTS {
        validate_and_resolve_public_url(&current_url).await?;

        let mut resp = client
            .get(current_url.clone())
            .header(
                reqwest::header::ACCEPT,
                "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.5",
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9,en-US;q=0.8,en;q=0.7")
            .send()
            .await
            .map_err(|e| format!("Lỗi kết nối tới {}: {e}", current_url.host_str().unwrap_or("URL")))?;

        let status = resp.status();
        if status.is_redirection() {
            if hop >= MAX_HTTP_REDIRECTS {
                return Err("URL chuyển hướng quá số lần cho phép (tối đa 3 lần)".into());
            }
            let loc_header = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .ok_or_else(|| format!("Phản hồi chuyển hướng HTTP {} thiếu header Location", status.as_u16()))?;
            let loc_str = loc_header
                .to_str()
                .map_err(|_| "Header Location chứa ký tự không hợp lệ".to_string())?;
            current_url = current_url
                .join(loc_str)
                .map_err(|e| format!("Đích chuyển hướng không hợp lệ: {e}"))?;
            continue;
        }

        if !status.is_success() {
            return Err(format!("Máy chủ trả về mã lỗi HTTP {}", status.as_u16()));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_ascii_lowercase());

        if let Some(ct) = content_type.as_deref() {
            if ct.starts_with("image/")
                || ct.starts_with("video/")
                || ct.starts_with("audio/")
                || ct.starts_with("application/octet-stream")
                || ct.starts_with("application/zip")
                || ct.starts_with("application/pdf")
            {
                return Err(format!(
                    "URL trả về tệp nhị phân ({ct}), không phải trang văn bản/HTML"
                ));
            }
        }

        let mut body = Vec::with_capacity(32 * 1024);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Lỗi đọc luồng dữ liệu phản hồi Web: {e}"))?
        {
            let room = MAX_WEB_BODY_BYTES.saturating_sub(body.len());
            if room == 0 {
                break;
            }
            let take_n = chunk.len().min(room);
            body.extend_from_slice(&chunk[..take_n]);
            if body.len() >= MAX_WEB_BODY_BYTES {
                break;
            }
        }

        return Ok((current_url, content_type, body));
    }

    Err("Quá số lần chuyển hướng URL tối đa".into())
}

/// Tải tệp đính kèm từ URL công cộng xuống đĩa (`dest`) qua client chống SSRF (`PublicOnlyDnsResolver` +
/// kiểm duyệt tối đa 3 chặng redirect trên cổng 80/443 + giới hạn dung lượng cứng `max_bytes`).
pub async fn download_url_safe_to_path(
    raw_url: &str,
    dest: &Path,
    max_bytes: usize,
) -> Result<(), String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err("Đường dẫn URL tệp không hợp lệ".into());
    }
    let mut current_url =
        reqwest::Url::parse(trimmed).map_err(|_| "URL tệp không hợp lệ".to_string())?;
    let client = shared_safe_http_client()?;

    for hop in 0..=MAX_HTTP_REDIRECTS {
        validate_and_resolve_public_url(&current_url).await?;
        let mut resp = client
            .get(current_url.clone())
            .send()
            .await
            .map_err(|e| format!("Lỗi tải tệp: {e}"))?;

        let status = resp.status();
        if status.is_redirection() {
            if hop >= MAX_HTTP_REDIRECTS {
                return Err("URL tệp chuyển hướng quá 3 lần".into());
            }
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .ok_or_else(|| format!("Redirect HTTP {} thiếu Location", status.as_u16()))?
                .to_str()
                .map_err(|_| "Header Location không hợp lệ".to_string())?;
            current_url = current_url
                .join(loc)
                .map_err(|e| format!("Đích redirect không hợp lệ: {e}"))?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("HTTP {}", status.as_u16()));
        }

        let mut file = tokio::fs::File::create(dest)
            .await
            .map_err(|e| format!("Tạo tệp tạm lỗi: {e}"))?;
        let mut total = 0usize;
        while let Some(ch) = resp.chunk().await.map_err(|e| e.to_string())? {
            total = total.saturating_add(ch.len());
            if total > max_bytes {
                return Err(format!(
                    "Tệp vượt quá giới hạn đọc {} MB",
                    max_bytes / (1024 * 1024)
                ));
            }
            use tokio::io::AsyncWriteExt as _;
            file.write_all(&ch).await.map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    Err("Quá số lần chuyển hướng URL tối đa".into())
}

/// Đọc nội dung văn bản sạch từ một URL công cộng (chống SSRF, tự theo dõi <= 3 redirect,
/// giới hạn tải 384 KB, lọc bỏ `<script>`/`<style>`/`<noscript>` và trả về tối đa 14.000 ký tự).
pub async fn fetch_url_safe_text(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err("Đường dẫn URL không hợp lệ".into());
    }
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|e| format!("Định dạng URL không hợp lệ: {e}"))?;

    let (final_url, content_type, body) = fetch_url_safe_raw(parsed).await?;
    let raw_text = String::from_utf8_lossy(&body);

    let is_plain = content_type
        .as_deref()
        .is_some_and(|ct| ct.starts_with("text/plain") || ct.starts_with("application/json"));

    let cleaned = if is_plain {
        let normalized = collapse_plain_whitespace(&raw_text);
        let (slice, _) = truncate_chars(&normalized, WEB_READER_MAX_CHARS);
        slice.to_string()
    } else {
        html_to_clean_text(&raw_text, WEB_READER_MAX_CHARS)
    };

    if cleaned.is_empty() {
        return Ok(format!(
            "[Web: {final_url}]\n(Trang không có nội dung văn bản tĩnh có thể trích xuất)"
        ));
    }

    Ok(format!("[Web: {final_url}]\n{cleaned}"))
}

/// Tìm kiếm Web qua DuckDuckGo HTML (`https://html.duckduckgo.com/html/?q=...`) qua client chống SSRF,
/// trích xuất `1..=8` kết quả gồm tiêu đề, URL đích đã gỡ bọc `uddg=` và đoạn tóm tắt ngắn gọn.
pub async fn web_search_ddg(query: &str, max_results: usize) -> Result<String, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("Từ khoá tìm kiếm không được để trống".into());
    }
    if q.len() > 512 {
        return Err("Từ khoá tìm kiếm quá dài (tối đa 512 ký tự)".into());
    }
    let limit = max_results.clamp(1, 8);

    let search_url =
        reqwest::Url::parse_with_params("https://html.duckduckgo.com/html/", &[("q", q)])
            .map_err(|e| format!("Không tạo được URL tìm kiếm: {e}"))?;

    let (_final_url, _ct, body) = fetch_url_safe_raw(search_url).await?;
    let html = String::from_utf8_lossy(&body);
    let results = parse_ddg_html_results(&html, limit);

    if results.is_empty() {
        return Ok(format!(
            "Không tìm thấy kết quả Web phù hợp cho từ khoá: \"{q}\""
        ));
    }

    let mut out = format!("[Kết quả tìm kiếm DuckDuckGo cho \"{q}\"]\n");
    for (idx, item) in results.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{}. **{}**\n", idx + 1, item.title));
        out.push_str(&format!("   URL: {}\n", item.url));
        if !item.snippet.is_empty() {
            out.push_str(&format!("   {}\n", item.snippet));
        }
    }
    Ok(cap_tool_output(out.trim_end().to_string()))
}

// ---------------------------------------------------------------------------
// Bộ lọc HTML -> Văn bản sạch & Phân tích kết quả DuckDuckGo HTML
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct DdgSearchResult {
    title: String,
    url: String,
    snippet: String,
}

fn collapse_plain_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(16_384));
    let mut blank_lines = 0u8;
    for line in s.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            if !out.is_empty() && blank_lines < 1 {
                out.push('\n');
                blank_lines += 1;
            }
        } else {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
            blank_lines = 0;
        }
    }
    out
}

/// Loại bỏ `<script>`, `<style>`, `<noscript>`, `<svg>`, comment HTML, thẻ HTML và giải mã HTML entities
/// thành văn bản dễ đọc với giới hạn cứng `max_chars` ký tự.
pub fn html_to_clean_text(html: &str, max_chars: usize) -> String {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut raw_out = String::with_capacity(html.len().min(16_384));
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            // HTML comment <!-- ... -->
            if bytes.get(i..i + 4) == Some(b"<!--") {
                if let Some(end_rel) = find_bytes(&bytes[i + 4..], b"-->") {
                    i += 4 + end_rel + 3;
                    continue;
                } else {
                    break;
                }
            }

            // Tìm dấu đóng '>' của thẻ hiện tại
            let Some(gt_rel) = bytes[i + 1..].iter().position(|&b| b == b'>') else {
                break;
            };
            let tag_inner = &html[i + 1..i + 1 + gt_rel];
            let trimmed_tag = tag_inner.trim();
            let is_closing = trimmed_tag.starts_with('/');
            let is_self_closing = trimmed_tag.ends_with('/');
            let name_slice = trimmed_tag
                .trim_start_matches('/')
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            let tag_lower = name_slice.to_ascii_lowercase();

            i += 1 + gt_rel + 1;

            // Nhảy qua toàn bộ nội dung bên trong các thẻ không hiển thị văn bản.
            if !is_closing
                && !is_self_closing
                && matches!(
                    tag_lower.as_str(),
                    "script" | "style" | "noscript" | "svg" | "template"
                )
            {
                if let Some(after_close) = skip_until_closing_tag(html, i, &tag_lower) {
                    i = after_close;
                } else {
                    break;
                }
                continue;
            }

            match tag_lower.as_str() {
                "br" | "hr" => raw_out.push('\n'),
                "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "aside"
                | "nav" | "blockquote" | "pre" | "tr" | "table" | "ul" | "ol" | "dl" | "dt"
                | "dd" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "title" => {
                    raw_out.push('\n');
                }
                "li" if !is_closing => {
                    raw_out.push_str("\n- ");
                }
                "td" | "th" => {
                    if is_closing {
                        raw_out.push_str(" | ");
                    }
                }
                _ => {}
            }
            continue;
        }

        // Thu thập đoạn văn bản cho đến dấu '<' tiếp theo.
        let next_lt = bytes[i..]
            .iter()
            .position(|&b| b == b'<')
            .map(|rel| i + rel)
            .unwrap_or(len);
        decode_html_entities_into(&html[i..next_lt], &mut raw_out);
        i = next_lt;
    }

    // Chuẩn hoá khoảng trắng ngang và gộp dòng trống dư thừa.
    let mut clean = String::with_capacity(raw_out.len().min(max_chars.saturating_mul(2)));
    let mut clean_chars = 0usize;
    let mut consecutive_blank = 0u8;

    for raw_line in raw_out.lines() {
        let mut line_buf = String::new();
        let mut prev_space = false;
        for ch in raw_line.chars() {
            if ch.is_whitespace() {
                if !line_buf.is_empty() && !prev_space {
                    line_buf.push(' ');
                    prev_space = true;
                }
            } else if !ch.is_control() {
                line_buf.push(ch);
                prev_space = false;
            }
        }
        let line_trimmed = line_buf.trim().trim_end_matches('|').trim();
        if line_trimmed.is_empty() {
            if !clean.is_empty() && consecutive_blank == 0 {
                clean.push('\n');
                clean_chars += 1;
                consecutive_blank = 1;
            }
            continue;
        }
        consecutive_blank = 0;
        if !clean.is_empty() && !clean.ends_with('\n') {
            clean.push('\n');
            clean_chars += 1;
        }
        let remaining = max_chars.saturating_sub(clean_chars);
        if remaining == 0 {
            break;
        }
        let (piece, truncated) = truncate_chars(line_trimmed, remaining);
        clean.push_str(piece);
        clean_chars += piece.chars().count();
        if truncated || clean_chars >= max_chars {
            break;
        }
    }

    clean.trim().to_string()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn skip_until_closing_tag(html: &str, from: usize, tag_lower: &str) -> Option<usize> {
    let bytes = html.as_bytes();
    let tag_bytes = tag_lower.as_bytes();
    let mut pos = from;
    while pos + 2 + tag_bytes.len() < bytes.len() {
        let rel = bytes[pos..].iter().position(|&b| b == b'<')?;
        let lt = pos + rel;
        if bytes.get(lt + 1) == Some(&b'/') {
            let mut p = lt + 2;
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if let Some(candidate) = bytes.get(p..p + tag_bytes.len()) {
                if candidate.eq_ignore_ascii_case(tag_bytes) {
                    let after_name = p + tag_bytes.len();
                    if after_name < bytes.len()
                        && (bytes[after_name] == b'>' || bytes[after_name].is_ascii_whitespace())
                    {
                        if let Some(gt_rel) = bytes[after_name..].iter().position(|&b| b == b'>') {
                            return Some(after_name + gt_rel + 1);
                        }
                    }
                }
            }
        }
        pos = lt + 1;
    }
    None
}

fn decode_html_entities_into(input: &str, out: &mut String) {
    let mut rest = input;
    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let after_amp = &rest[amp_idx + 1..];
        let max_scan = after_amp.len().min(16);
        let semi_pos = after_amp.as_bytes()[..max_scan]
            .iter()
            .position(|&b| b == b';');
        if let Some(semi) = semi_pos {
            if after_amp.as_bytes()[..semi].iter().all(|b| b.is_ascii()) {
                let entity = &after_amp[..semi];
                if let Some(decoded) = decode_single_html_entity(entity) {
                    out.push_str(&decoded);
                    rest = &after_amp[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
}

fn decode_single_html_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        let ch = char::from_u32(code)?;
        return (ch != '\0').then(|| ch.to_string());
    }
    if let Some(dec) = entity.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        let ch = char::from_u32(code)?;
        return (ch != '\0').then(|| ch.to_string());
    }
    let s = match entity {
        "amp" | "AMP" => "&",
        "lt" | "LT" => "<",
        "gt" | "GT" => ">",
        "quot" | "QUOT" => "\"",
        "apos" => "'",
        "nbsp" | "NBSP" => " ",
        "ndash" => "–",
        "mdash" => "—",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "bull" => "•",
        "middot" => "·",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "rarr" => "→",
        "larr" => "←",
        _ => return None,
    };
    Some(s.to_string())
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    decode_html_entities_into(input, &mut out);
    out
}

fn extract_attr_value(tag_open: &str, attr_name: &str) -> Option<String> {
    let lower = tag_open.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(&needle) {
        let pos = search_from + rel;
        let prev_ok = pos == 0
            || lower.as_bytes()[pos - 1].is_ascii_whitespace()
            || lower.as_bytes()[pos - 1] == b'<';
        let val_start = pos + needle.len();
        if !prev_ok || val_start >= tag_open.len() {
            search_from = val_start;
            continue;
        }
        let rest = &tag_open[val_start..];
        let first = rest.as_bytes()[0];
        if first == b'"' || first == b'\'' {
            let quote = first as char;
            let inner = &rest[1..];
            let end = inner.find(quote)?;
            return Some(decode_html_entities(&inner[..end]));
        } else {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '>')
                .unwrap_or(rest.len());
            return Some(decode_html_entities(&rest[..end]));
        }
    }
    None
}

fn unwrap_ddg_redirect_url(raw_href: &str) -> Option<String> {
    let href = raw_href.trim();
    if href.is_empty() || href.starts_with("javascript:") {
        return None;
    }
    let normalized = if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("https://duckduckgo.com{href}")
    } else {
        href.to_string()
    };

    if let Ok(parsed) = reqwest::Url::parse(&normalized) {
        // Bỏ qua liên kết quảng cáo trả phí của DDG (`y.js` / `ad_provider`).
        if parsed.path().contains("/y.js")
            || parsed.query_pairs().any(|(k, _)| k == "ad_provider" || k == "ad_domain")
        {
            return None;
        }
        for (k, v) in parsed.query_pairs() {
            if k == "uddg" && (v.starts_with("http://") || v.starts_with("https://")) {
                return Some(v.into_owned());
            }
        }
        if matches!(parsed.scheme(), "http" | "https") {
            return Some(parsed.into());
        }
    }
    None
}

fn parse_ddg_html_results(html: &str, max_results: usize) -> Vec<DdgSearchResult> {
    let mut out = Vec::new();
    let mut cursor = 0usize;

    while out.len() < max_results && cursor < html.len() {
        let Some(class_rel) = html[cursor..].find("result__a") else {
            break;
        };
        let class_pos = cursor + class_rel;

        // Tìm thẻ mở `<a ...` chứa `result__a`.
        let Some(tag_start) = html[..class_pos].rfind("<a") else {
            cursor = class_pos + 9;
            continue;
        };
        let Some(gt_rel) = html[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + gt_rel;
        if tag_end < class_pos {
            cursor = class_pos + 9;
            continue;
        }
        let open_tag = &html[tag_start..=tag_end];
        let Some(close_a_rel) = html[tag_end + 1..].find("</a>") else {
            break;
        };
        let title_html = &html[tag_end + 1..tag_end + 1 + close_a_rel];
        let after_title = tag_end + 1 + close_a_rel + 4;
        cursor = after_title;

        let Some(raw_href) = extract_attr_value(open_tag, "href") else {
            continue;
        };
        let Some(clean_url) = unwrap_ddg_redirect_url(&raw_href) else {
            continue;
        };
        let title = html_to_clean_text(title_html, 240).replace('\n', " ");
        let title = title.trim();
        if title.is_empty() {
            continue;
        }
        if out.iter().any(|r: &DdgSearchResult| r.url == clean_url) {
            continue;
        }

        // Tìm `result__snippet` nằm trước `result__a` kế tiếp.
        let next_boundary = html[after_title..]
            .find("result__a")
            .map(|rel| after_title + rel)
            .unwrap_or_else(|| (after_title + 4096).min(html.len()));
        let block = &html[after_title..next_boundary];

        let snippet = if let Some(snip_rel) = block.find("result__snippet") {
            if let Some(s_gt) = block[snip_rel..].find('>') {
                let s_body_start = snip_rel + s_gt + 1;
                let s_end = block[s_body_start..]
                    .find("</a>")
                    .or_else(|| block[s_body_start..].find("</div>"))
                    .or_else(|| block[s_body_start..].find("</span>"))
                    .map(|e| s_body_start + e)
                    .unwrap_or(block.len());
                html_to_clean_text(&block[s_body_start..s_end], 360).replace('\n', " ")
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        out.push(DdgSearchResult {
            title: title.to_string(),
            url: clean_url,
            snippet: snippet.trim().to_string(),
        });
    }

    out
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempFileGuard(PathBuf);

    impl TempFileGuard {
        fn create(ext: &str, bytes: &[u8]) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("zalux-ai-tools-test-{pid}-{seq}.{ext}"));
            let mut f = File::create(&path).expect("tạo tệp test tạm");
            f.write_all(bytes).expect("ghi dữ liệu test");
            f.flush().expect("flush dữ liệu test");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn build_zip_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for (name, content) in entries {
                zw.start_file(*name, opts).expect("start_file zip");
                zw.write_all(content.as_bytes()).expect("write zip entry");
            }
            zw.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    #[test]
    fn ssrf_ip_filter_blocks_all_private_special_and_mapped_ranges() {
        let blocked = [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "10.255.255.255",
            "172.16.5.4",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.254",
            "0.0.0.0",
            "0.1.2.3",
            "192.0.0.1",
            "192.0.2.10",
            "198.18.0.1",
            "198.51.100.5",
            "203.0.113.9",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:10.0.0.8",
            "64:ff9b::169.254.169.254",
            "2002:7f00:0001::",
        ];

        for ip_str in blocked {
            let ip: IpAddr = ip_str.parse().unwrap_or_else(|_| panic!("parse IP {ip_str}"));
            assert!(
                !is_public_global_ip(ip),
                "IP nội bộ/đặc biệt {ip_str} lẽ ra phải bị chặn"
            );
        }

        let allowed = [
            "1.1.1.1",
            "8.8.8.8",
            "172.15.255.254",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
        ];

        for ip_str in allowed {
            let ip: IpAddr = ip_str.parse().unwrap_or_else(|_| panic!("parse IP {ip_str}"));
            assert!(
                is_public_global_ip(ip),
                "IP công cộng {ip_str} lẽ ra phải được cho phép"
            );
        }
    }

    #[test]
    fn docx_streaming_reader_extracts_vietnamese_paragraphs_and_tables() {
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:r><w:t>Hợp đồng thuê nhà số 88 - 15.000.000đ</w:t></w:r>
    </w:p>
    <w:p>
      <w:r><w:t>Bên A: Nguyễn Văn Minh</w:t></w:r>
      <w:r><w:tab/></w:r>
      <w:r><w:t>Bên B: Công ty TNHH Zalux &amp; Cộng sự</w:t></w:r>
    </w:p>
  </w:body>
</w:document>"#;

        let zip_bytes = build_zip_bytes(&[("word/document.xml", doc_xml)]);
        let tmp = TempFileGuard::create("docx", &zip_bytes);

        let text = read_local_document(tmp.path(), 1, None).expect("đọc DOCX thành công");
        assert!(
            text.contains("Hợp đồng thuê nhà số 88 - 15.000.000đ"),
            "thiếu nội dung tiếng Việt chính xác: {text}"
        );
        assert!(
            text.contains("Bên A: Nguyễn Văn Minh\tBên B: Công ty TNHH Zalux & Cộng sự"),
            "thiếu giải mã <w:tab/> hoặc entity &amp;: {text}"
        );
    }

    #[test]
    fn xlsx_streaming_reader_extracts_sheets_cells_and_paginates() {
        let workbook_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Bảng Thu Chi" sheetId="1" r:id="rId1"/>
    <sheet name="Kho Hàng" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;

        let shared_strings_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="5" uniqueCount="5">
  <si><t>Hạng mục</t></si>
  <si><t>Số tiền (VNĐ)</t></si>
  <si><t>Tiền thuê văn phòng tháng 12</t></si>
  <si><t>Chi phí máy chủ &amp; băng thông</t></si>
  <si><r><t>Tổng cộng </t></r><r><t>quý IV</t></r></si>
</sst>"#;

        let sheet1_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="s"><v>1</v></c>
    </row>
    <row r="2">
      <c r="A2" t="s"><v>2</v></c>
      <c r="B2"><v>15000000</v></c>
    </row>
    <row r="3">
      <c r="A3" t="s"><v>3</v></c>
      <c r="B3"><v>4250000</v></c>
    </row>
    <row r="4">
      <c r="A4" t="s"><v>4</v></c>
      <c r="B4"><f>SUM(B2:B3)</f><v>19250000</v></c>
    </row>
  </sheetData>
</worksheet>"#;

        let sheet2_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Thiết bị mạng Router Wi-Fi 7</t></is></c>
      <c r="B1"><v>12</v></c>
    </row>
  </sheetData>
</worksheet>"#;

        let zip_bytes = build_zip_bytes(&[
            ("xl/workbook.xml", workbook_xml),
            ("xl/sharedStrings.xml", shared_strings_xml),
            ("xl/worksheets/sheet1.xml", sheet1_xml),
            ("xl/worksheets/sheet2.xml", sheet2_xml),
        ]);
        let tmp = TempFileGuard::create("xlsx", &zip_bytes);

        // Đọc toàn bộ từ dòng 1
        let full = read_local_document(tmp.path(), 1, None).expect("đọc XLSX thành công");
        assert!(full.contains("Bảng Thu Chi"), "thiếu tên sheet 1: {full}");
        assert!(full.contains("Kho Hàng"), "thiếu tên sheet 2: {full}");
        assert!(full.contains("Row 1 (#1): Hạng mục | Số tiền (VNĐ)"));
        assert!(full.contains("Tiền thuê văn phòng tháng 12 | 15000000"));
        assert!(full.contains("Chi phí máy chủ & băng thông | 4250000"));
        assert!(full.contains("Tổng cộng quý IV | 19250000"));
        assert!(full.contains("Thiết bị mạng Router Wi-Fi 7 | 12"));

        // Lọc theo tên sheet + phân trang bắt đầu từ dòng 3 của sheet "Bảng Thu Chi"
        let paged = read_local_document(tmp.path(), 3, Some("Bảng Thu Chi"))
            .expect("đọc XLSX lọc sheet + phân trang thành công");
        assert!(paged.contains("Dòng 3..4 / Tổng 4 dòng"), "sai header phân trang: {paged}");
        assert!(!paged.contains("Tiền thuê văn phòng tháng 12"));
        assert!(paged.contains("Row 3: Chi phí máy chủ & băng thông | 4250000"));
        assert!(paged.contains("Row 4: Tổng cộng quý IV | 19250000"));
        assert!(!paged.contains("Router Wi-Fi 7"));
    }

    #[test]
    fn html_stripping_and_ddg_result_parsing_cleanly_extract_text() {
        let dirty_html = r#"
        <!DOCTYPE html>
        <html>
          <head>
            <title>Báo cáo Kỹ thuật &amp; Bảo mật</title>
            <style>body { color: red; } .hidden { display: none; }</style>
            <script type="text/javascript">
              const secret = " نباید xuất hiện ";
              if (1 < 2 && 3 > 1) { console.log("script noise"); }
            </script>
          </head>
          <body>
            <!-- comment nội bộ cần loại bỏ -->
            <h1>Xin chào &ldquo;Zalux&rdquo; &#x2014; Pure Rust!</h1>
            <noscript>Vui lòng bật JavaScript</noscript>
            <p>Dòng thứ nhất&nbsp;với khoảng trắng chuẩn.</p>
            <ul><li>Mục 1</li><li>Mục 2 &lt;an toàn&gt;</li></ul>
          </body>
        </html>"#;

        let cleaned = html_to_clean_text(dirty_html, 4000);
        assert!(cleaned.contains("Báo cáo Kỹ thuật & Bảo mật"));
        assert!(cleaned.contains("Xin chào “Zalux” — Pure Rust!"));
        assert!(cleaned.contains("Dòng thứ nhất với khoảng trắng chuẩn."));
        assert!(cleaned.contains("- Mục 2 <an toàn>"));
        assert!(!cleaned.contains("script noise"));
        assert!(!cleaned.contains("color: red"));
        assert!(!cleaned.contains("Vui lòng bật JavaScript"));
        assert!(!cleaned.contains("comment nội bộ"));

        let sample_ddg = r#"
        <div class="result results_links results_links_deep web-result">
          <h2 class="result__title">
            <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdoc.rust-lang.org%2Fbook%2F&amp;rut=abc">The Rust Programming Language</a>
          </h2>
          <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdoc.rust-lang.org%2Fbook%2F">Tài liệu chính thức về <b>Rust</b> an toàn bộ nhớ.</a>
        </div>"#;
        let parsed = parse_ddg_html_results(sample_ddg, 5);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "The Rust Programming Language");
        assert_eq!(parsed[0].url, "https://doc.rust-lang.org/book/");
        assert_eq!(
            parsed[0].snippet,
            "Tài liệu chính thức về Rust an toàn bộ nhớ."
        );
    }

    #[test]
    fn vision_downscaler_and_streaming_text_reader_enforce_limits() {
        // Kiểm tra downscale ảnh > 1024px xuống JPEG data URL
        let img = image::RgbImage::from_fn(1400, 900, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 128])
        });
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let png_path = std::env::temp_dir().join(format!(
            "zalux-vision-test-{}-{seq}.png",
            std::process::id()
        ));
        img.save(&png_path).expect("lưu PNG test");
        let data_url = encode_image_for_vision(&png_path).expect("encode_image_for_vision");
        let _ = fs::remove_file(&png_path);
        assert!(data_url.starts_with("data:image/jpeg;base64,"));
        let b64_payload = data_url
            .strip_prefix("data:image/jpeg;base64,")
            .expect("prefix data URL JPEG");
        let raw_jpeg = base64::engine::general_purpose::STANDARD
            .decode(b64_payload)
            .expect("base64 hợp lệ");
        let redecoded = image::load_from_memory(&raw_jpeg).expect("JPEG hợp lệ");
        assert_eq!(redecoded.width(), 1024);
        assert!(redecoded.height() <= 1024);

        // Kiểm tra đọc phân trang tệp văn bản 350 dòng
        let mut lines_txt = String::new();
        for idx in 1..=350 {
            lines_txt.push_str(&format!("Dòng nhật ký số {idx}\n"));
        }
        let txt_tmp = TempFileGuard::create("log", lines_txt.as_bytes());
        let slice1 = read_local_document(txt_tmp.path(), 0, None).expect("đọc trang 1 log");
        assert!(slice1.contains("Dòng 1..300 / có thêm dòng sau — truyền offset=301 để đọc tiếp"));
        assert!(slice1.contains("Dòng nhật ký số 1"));
        assert!(slice1.contains("Dòng nhật ký số 300"));
        assert!(!slice1.contains("Dòng nhật ký số 301"));

        let slice2 = read_local_document(txt_tmp.path(), 301, None).expect("đọc trang 2 log");
        assert!(slice2.contains("Dòng 301..350 (hết tệp)"));
        assert!(slice2.contains("Dòng nhật ký số 350"));
    }
}
