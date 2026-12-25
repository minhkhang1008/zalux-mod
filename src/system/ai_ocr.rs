//! Facade OCR ảnh và trích xuất văn bản PDF cục bộ đa nền tảng với mức chiếm dụng RAM gần bằng 0 khi nghỉ:
//! - **macOS:** Liên kết trực tiếp `Vision.framework` (`VNRecognizeTextRequest` mức `Accurate`, hỗ trợ
//!   `vi-VN` + `en-US`) và `PDFKit.framework` (`PDFDocument` / `PDFPage`), bọc toàn bộ trong
//!   `objc2::rc::autoreleasepool` (kèm pool con theo từng trang PDF) để giải phóng 100% bộ nhớ Objective-C
//!   ngay khi hàm trả về.
//! - **Linux / Windows:** `recognize_image_text` trả thông báo hướng dẫn dùng model hỗ trợ Vision;
//!   `extract_pdf_pages` dùng bộ phân tích PDF thuần Rust (`std`, có giải nén `FlateDecode` RFC 1951 an toàn,
//!   giới hạn bộ đệm nghiêm ngặt, hỗ trợ chuỗi PDF literal/hex và UTF-16BE tiếng Việt) mà không cần thêm crate ngoài.

use std::fs;
use std::path::Path;

/// Giới hạn kích thước tệp ảnh đầu vào cho OCR cục bộ (20 MB) để ngăn cấp phát bitmap khổng lồ.
pub const MAX_OCR_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// Giới hạn số ký tự tối đa trả về từ OCR một ảnh.
pub const MAX_OCR_TEXT_CHARS: usize = 32_000;
/// Giới hạn kích thước tệp PDF đầu vào (32 MB).
pub const MAX_PDF_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Giới hạn số ký tự tối đa trả về cho mỗi lần trích xuất trang PDF.
pub const MAX_PDF_TEXT_CHARS: usize = 24_000;
/// Giới hạn số trang PDF đọc tối đa trong một lần gọi.
pub const MAX_PDF_PAGES_PER_CALL: usize = 15;

const PDF_TRUNCATION_NOTICE: &str =
    "\n...[Đã cắt bớt, gọi tiếp start_page tiếp theo để đọc thêm]";

/// Kết quả trích xuất văn bản phân trang từ tệp PDF.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfExtractResult {
    pub total_pages: usize,
    pub start_page: usize, // 1-based
    pub end_page: usize,   // 1-based inclusive (0 nếu PDF không có trang nào)
    pub text: String,
}

#[cfg(target_os = "macos")]
#[link(name = "Vision", kind = "framework")]
extern "C" {}

#[cfg(target_os = "macos")]
#[link(name = "PDFKit", kind = "framework")]
extern "C" {}

/// Kiểm tra tệp tồn tại, là tệp thường, không rỗng và không vượt quá ngưỡng dung lượng `max_bytes`.
fn validate_input_file(path: &Path, max_bytes: u64, kind_label: &str) -> Result<u64, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Không tìm thấy hoặc không mở được {kind_label}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("Đường dẫn không phải tệp hợp lệ ({kind_label})"));
    }
    let len = meta.len();
    if len == 0 {
        return Err(format!("Tệp {kind_label} rỗng (0 byte)"));
    }
    if len > max_bytes {
        return Err(format!(
            "Tệp {kind_label} vượt quá giới hạn an toàn RAM ({:.1} MB > {:.0} MB)",
            len as f64 / (1024.0 * 1024.0),
            max_bytes as f64 / (1024.0 * 1024.0)
        ));
    }
    Ok(len)
}

/// Cắt chuỗi an toàn trên ranh giới ký tự UTF-8 tối đa `max_chars` ký tự.
fn truncate_char_boundary(s: &str, max_chars: usize) -> (&str, bool) {
    if s.len() <= max_chars {
        return (s, false);
    }
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => (&s[..byte_idx], true),
        None => (s, false),
    }
}

/// Nhận diện văn bản tiếng Việt + tiếng Anh từ tệp ảnh cục bộ.
pub fn recognize_image_text(path: &Path) -> Result<String, String> {
    validate_input_file(path, MAX_OCR_IMAGE_BYTES, "ảnh OCR")?;

    #[cfg(target_os = "macos")]
    {
        mac::recognize_image_text_macos(path)
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err(
            "OCR cục bộ hiện chỉ tích hợp sẵn qua Apple Vision trên macOS; hãy dùng model hỗ trợ Vision để đọc ảnh"
                .into(),
        )
    }
}

/// Trích xuất văn bản từ tệp PDF theo lát trang (`start_page` 1-based, tối đa `max_pages` trong `[1, 15]`).
pub fn extract_pdf_pages(
    path: &Path,
    start_page: usize,
    max_pages: usize,
) -> Result<PdfExtractResult, String> {
    validate_input_file(path, MAX_PDF_FILE_BYTES, "tệp PDF")?;
    let start_page = start_page.max(1);
    let max_pages = max_pages.clamp(1, MAX_PDF_PAGES_PER_CALL);

    #[cfg(target_os = "macos")]
    {
        mac::extract_pdf_pages_macos(path, start_page, max_pages)
    }

    #[cfg(not(target_os = "macos"))]
    {
        fallback_pdf::extract_pdf_pages_pure_rust(path, start_page, max_pages)
    }
}

// ---------------------------------------------------------------------------
// macOS: Apple Vision + PDFKit bọc hoàn toàn trong autoreleasepool
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod mac {
    use std::path::Path;

    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSArray, NSDictionary, NSError, NSString};

    use super::{
        truncate_char_boundary, PdfExtractResult, MAX_OCR_TEXT_CHARS, MAX_PDF_TEXT_CHARS,
        PDF_TRUNCATION_NOTICE,
    };

    fn make_file_nsurl(path: &Path) -> Result<Retained<AnyObject>, String> {
        let path_str = path
            .to_str()
            .ok_or_else(|| "Đường dẫn tệp không phải chuỗi UTF-8 hợp lệ".to_string())?;
        let url_cls = AnyClass::get(c"NSURL")
            .ok_or_else(|| "Không nạp được lớp hệ thống NSURL".to_string())?;
        let ns_path = NSString::from_str(path_str);
        let url: Option<Retained<AnyObject>> =
            unsafe { msg_send![url_cls, fileURLWithPath: &*ns_path] };
        url.ok_or_else(|| "Không khởi tạo được NSURL cho tệp cục bộ".to_string())
    }

    pub(super) fn recognize_image_text_macos(path: &Path) -> Result<String, String> {
        autoreleasepool(|_| {
            let file_url = make_file_nsurl(path)?;

            let req_cls = AnyClass::get(c"VNRecognizeTextRequest").ok_or_else(|| {
                "Phiên bản macOS hiện tại không hỗ trợ VNRecognizeTextRequest".to_string()
            })?;
            let req_alloc: Allocated<AnyObject> = unsafe { msg_send![req_cls, alloc] };
            let req: Option<Retained<AnyObject>> = unsafe { msg_send![req_alloc, init] };
            let req = req.ok_or_else(|| {
                "Không thể khởi tạo yêu cầu nhận diện văn bản Apple Vision".to_string()
            })?;

            // VNRequestTextRecognitionLevelAccurate = 0 (NSInteger).
            let (): () = unsafe { msg_send![&req, setRecognitionLevel: 0isize] };
            let (): () = unsafe { msg_send![&req, setUsesLanguageCorrection: true] };
            let langs = NSArray::from_retained_slice(&[
                NSString::from_str("vi-VN"),
                NSString::from_str("en-US"),
            ]);
            let (): () = unsafe { msg_send![&req, setRecognitionLanguages: &*langs] };

            let empty_opts: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
            let handler_cls = AnyClass::get(c"VNImageRequestHandler")
                .ok_or_else(|| "Không nạp được lớp VNImageRequestHandler".to_string())?;
            let handler_alloc: Allocated<AnyObject> = unsafe { msg_send![handler_cls, alloc] };
            let handler: Option<Retained<AnyObject>> = unsafe {
                msg_send![handler_alloc, initWithURL: &*file_url, options: &*empty_opts]
            };
            let handler = handler.ok_or_else(|| {
                "Không khởi tạo được trình đọc ảnh Apple Vision cho tệp này".to_string()
            })?;

            let requests = NSArray::from_retained_slice(&[req.clone()]);
            let perform_res: Result<(), Retained<NSError>> =
                unsafe { msg_send![&handler, performRequests: &*requests, error: _] };
            if let Err(err) = perform_res {
                return Err(format!("Apple Vision OCR thất bại: {err}"));
            }

            let results: Option<Retained<AnyObject>> = unsafe { msg_send![&req, results] };
            let Some(results) = results else {
                return Ok(String::new());
            };

            let obs_count: usize = unsafe { msg_send![&results, count] };
            let mut out = String::new();
            let mut total_chars = 0usize;

            for idx in 0..obs_count {
                let obs: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&results, objectAtIndex: idx] };
                let Some(obs) = obs else {
                    continue;
                };
                let candidates: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&obs, topCandidates: 1usize] };
                let Some(candidates) = candidates else {
                    continue;
                };
                let cand_count: usize = unsafe { msg_send![&candidates, count] };
                if cand_count == 0 {
                    continue;
                }
                let best: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&candidates, objectAtIndex: 0usize] };
                let Some(best) = best else {
                    continue;
                };
                let ns_line: Option<Retained<NSString>> = unsafe { msg_send![&best, string] };
                let Some(ns_line) = ns_line else {
                    continue;
                };
                let line_owned = ns_line.to_string();
                let clean = line_owned.trim();
                if clean.is_empty() {
                    continue;
                }

                if !out.is_empty() {
                    out.push('\n');
                    total_chars += 1;
                }
                let remaining = MAX_OCR_TEXT_CHARS.saturating_sub(total_chars);
                if remaining == 0 {
                    break;
                }
                let (slice, truncated) = truncate_char_boundary(clean, remaining);
                out.push_str(slice);
                total_chars += slice.chars().count();
                if truncated || total_chars >= MAX_OCR_TEXT_CHARS {
                    break;
                }
            }

            Ok(out)
        })
    }

    pub(super) fn extract_pdf_pages_macos(
        path: &Path,
        start_page: usize,
        max_pages: usize,
    ) -> Result<PdfExtractResult, String> {
        autoreleasepool(|_| {
            let file_url = make_file_nsurl(path)?;
            let doc_cls = AnyClass::get(c"PDFDocument")
                .ok_or_else(|| "Không nạp được lớp PDFDocument của Apple PDFKit".to_string())?;
            let doc_alloc: Allocated<AnyObject> = unsafe { msg_send![doc_cls, alloc] };
            let doc: Option<Retained<AnyObject>> =
                unsafe { msg_send![doc_alloc, initWithURL: &*file_url] };
            let doc = doc.ok_or_else(|| {
                "Không đọc được cấu trúc tệp PDF (tệp bị hỏng hoặc được bảo vệ bằng mật khẩu)"
                    .to_string()
            })?;

            let total_pages: usize = unsafe { msg_send![&doc, pageCount] };
            if total_pages == 0 {
                return Ok(PdfExtractResult {
                    total_pages: 0,
                    start_page: 1,
                    end_page: 0,
                    text: String::new(),
                });
            }
            if start_page > total_pages {
                return Ok(PdfExtractResult {
                    total_pages,
                    start_page,
                    end_page: total_pages,
                    text: format!(
                        "(Trang yêu cầu {start_page} vượt quá tổng số {total_pages} trang của PDF)"
                    ),
                });
            }

            let target_end = start_page.saturating_add(max_pages - 1).min(total_pages);
            let mut actual_end = start_page;
            let mut out = String::new();
            let mut total_chars = 0usize;
            let mut was_truncated = false;

            for page_num in start_page..=target_end {
                // Pool con theo từng trang để giải phóng cache PDFPage ngay sau mỗi vòng lặp.
                let page_text = autoreleasepool(|_| -> String {
                    let page: Option<Retained<AnyObject>> =
                        unsafe { msg_send![&doc, pageAtIndex: page_num - 1] };
                    let Some(page) = page else {
                        return String::new();
                    };
                    let ns_str: Option<Retained<NSString>> = unsafe { msg_send![&page, string] };
                    ns_str.map(|s| s.to_string()).unwrap_or_default()
                });

                actual_end = page_num;
                let header = format!("--- Trang {page_num}/{total_pages} ---\n");
                let body = page_text.trim();

                let mut chunk = String::with_capacity(header.len() + body.len() + 2);
                if !out.is_empty() {
                    chunk.push('\n');
                }
                chunk.push_str(&header);
                chunk.push_str(body);
                chunk.push('\n');

                let remaining = MAX_PDF_TEXT_CHARS.saturating_sub(total_chars);
                if remaining == 0 {
                    was_truncated = true;
                    break;
                }
                let (slice, truncated) = truncate_char_boundary(&chunk, remaining);
                out.push_str(slice);
                total_chars += slice.chars().count();
                if truncated {
                    was_truncated = true;
                    break;
                }
            }

            if was_truncated {
                // Đảm bảo tổng độ dài sau khi gắn thông báo cắt bớt không vượt ngưỡng MAX_PDF_TEXT_CHARS.
                let notice_chars = PDF_TRUNCATION_NOTICE.chars().count();
                let keep_chars = MAX_PDF_TEXT_CHARS.saturating_sub(notice_chars);
                let (trimmed, _) = truncate_char_boundary(&out, keep_chars);
                let mut capped = trimmed.to_string();
                capped.push_str(PDF_TRUNCATION_NOTICE);
                out = capped;
            }

            Ok(PdfExtractResult {
                total_pages,
                start_page,
                end_page: actual_end,
                text: out,
            })
        })
    }
}

// ---------------------------------------------------------------------------
// Pure Rust PDF fallback cho Linux / Windows (và bật khi chạy unit test)
// ---------------------------------------------------------------------------

#[cfg(any(not(target_os = "macos"), test))]
mod fallback_pdf {
    use std::collections::HashMap;
    use std::fs::File;
    use std::io::Read;
    use std::path::Path;

    use super::{
        truncate_char_boundary, PdfExtractResult, MAX_PDF_FILE_BYTES, MAX_PDF_TEXT_CHARS,
        PDF_TRUNCATION_NOTICE,
    };

    /// Giới hạn bộ đệm giải nén mỗi content stream PDF (2 MB) chống decompression bomb.
    const MAX_DECOMPRESSED_STREAM_BYTES: usize = 2 * 1024 * 1024;

    struct RawPdfObject<'a> {
        body: &'a [u8],
        stream: Option<(&'a [u8], bool)>, // (stream_bytes, is_flate)
    }

    pub(super) fn extract_pdf_pages_pure_rust(
        path: &Path,
        start_page: usize,
        max_pages: usize,
    ) -> Result<PdfExtractResult, String> {
        let file = File::open(path).map_err(|e| format!("Không mở được tệp PDF: {e}"))?;
        let mut raw = Vec::new();
        file.take(MAX_PDF_FILE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|e| format!("Lỗi đọc tệp PDF: {e}"))?;
        if raw.len() as u64 > MAX_PDF_FILE_BYTES {
            return Err("Tệp PDF vượt quá giới hạn 32 MB".into());
        }
        extract_pdf_bytes_pure_rust(&raw, start_page, max_pages)
    }

    pub(super) fn extract_pdf_bytes_pure_rust(
        raw: &[u8],
        start_page: usize,
        max_pages: usize,
    ) -> Result<PdfExtractResult, String> {
        if !raw.windows(5).take(1024).any(|w| w == b"%PDF-") {
            return Err("Tệp không có chữ ký tiêu đề %PDF- hợp lệ".into());
        }

        let objects = index_pdf_objects(raw);
        let mut page_content_refs: Vec<Vec<u32>> = Vec::new();
        let mut ordered_ids: Vec<u32> = objects.keys().copied().collect();
        ordered_ids.sort_unstable();

        for &obj_id in &ordered_ids {
            let Some(obj) = objects.get(&obj_id) else {
                continue;
            };
            let dict_slice = dict_head_before_stream(obj.body);
            if is_pdf_page_dict(dict_slice) {
                let mut refs = parse_contents_refs(dict_slice);
                if refs.is_empty() && obj.stream.is_some() {
                    refs.push(obj_id);
                }
                page_content_refs.push(refs);
            }
        }

        // Fallback cho PDF tuyến tính / nén bảng đối tượng: quét các stream có toán tử văn bản BT..ET.
        if page_content_refs.is_empty() {
            for &obj_id in &ordered_ids {
                if let Some(obj) = objects.get(&obj_id) {
                    if obj.stream.is_some() && !contains_token(dict_head_before_stream(obj.body), b"/Subtype") {
                        page_content_refs.push(vec![obj_id]);
                    }
                }
            }
        }

        let total_pages = page_content_refs.len();
        if total_pages == 0 {
            return Ok(PdfExtractResult {
                total_pages: 0,
                start_page: 1,
                end_page: 0,
                text: String::new(),
            });
        }
        if start_page > total_pages {
            return Ok(PdfExtractResult {
                total_pages,
                start_page,
                end_page: total_pages,
                text: format!(
                    "(Trang yêu cầu {start_page} vượt quá tổng số {total_pages} trang của PDF)"
                ),
            });
        }

        let target_end = start_page.saturating_add(max_pages - 1).min(total_pages);
        let mut actual_end = start_page;
        let mut out = String::new();
        let mut total_chars = 0usize;
        let mut was_truncated = false;

        for page_num in start_page..=target_end {
            actual_end = page_num;
            let mut page_text = String::new();
            for &cid in &page_content_refs[page_num - 1] {
                if page_text.len() >= MAX_PDF_TEXT_CHARS.saturating_mul(4) {
                    break;
                }
                if let Some(cobj) = objects.get(&cid) {
                    if let Some((stream_bytes, is_flate)) = cobj.stream {
                        let decoded_cow: Option<Vec<u8>> = if is_flate {
                            inflate_zlib_or_deflate(stream_bytes, MAX_DECOMPRESSED_STREAM_BYTES)
                        } else {
                            None
                        };
                        let content = match (&decoded_cow, is_flate) {
                            (Some(buf), true) => buf.as_slice(),
                            (None, true) => continue,
                            (_, false) => stream_bytes,
                        };
                        let piece = extract_text_operators(content);
                        if !piece.trim().is_empty() {
                            if !page_text.is_empty() && !page_text.ends_with('\n') {
                                page_text.push('\n');
                            }
                            page_text.push_str(piece.trim());
                        }
                    }
                }
            }

            let header = format!("--- Trang {page_num}/{total_pages} ---\n");
            let mut chunk = String::with_capacity(header.len() + page_text.len() + 2);
            if !out.is_empty() {
                chunk.push('\n');
            }
            chunk.push_str(&header);
            chunk.push_str(page_text.trim());
            chunk.push('\n');

            let remaining = MAX_PDF_TEXT_CHARS.saturating_sub(total_chars);
            if remaining == 0 {
                was_truncated = true;
                break;
            }
            let (slice, truncated) = truncate_char_boundary(&chunk, remaining);
            out.push_str(slice);
            total_chars += slice.chars().count();
            if truncated {
                was_truncated = true;
                break;
            }
        }

        if was_truncated {
            let notice_chars = PDF_TRUNCATION_NOTICE.chars().count();
            let keep_chars = MAX_PDF_TEXT_CHARS.saturating_sub(notice_chars);
            let (trimmed, _) = truncate_char_boundary(&out, keep_chars);
            let mut capped = trimmed.to_string();
            capped.push_str(PDF_TRUNCATION_NOTICE);
            out = capped;
        }

        Ok(PdfExtractResult {
            total_pages,
            start_page,
            end_page: actual_end,
            text: out,
        })
    }

    fn is_pdf_delim(b: u8) -> bool {
        b.is_ascii_whitespace() || matches!(b, b'/' | b'<' | b'>' | b'[' | b']' | b'(' | b')' | b'%')
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        if needle.is_empty() || haystack.len() < needle.len() {
            return None;
        }
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    fn contains_token(haystack: &[u8], token: &[u8]) -> bool {
        let mut offset = 0usize;
        while let Some(rel) = find_subslice(&haystack[offset..], token) {
            let pos = offset + rel;
            let after = pos + token.len();
            if after == haystack.len() || is_pdf_delim(haystack[after]) {
                return true;
            }
            offset = pos + 1;
        }
        false
    }

    fn dict_head_before_stream(body: &[u8]) -> &[u8] {
        if let Some(pos) = find_subslice(body, b"stream") {
            &body[..pos]
        } else {
            body
        }
    }

    /// Phân biệt `/Type /Page` (trang đơn) với `/Type /Pages` (nút cây trang).
    fn is_pdf_page_dict(dict: &[u8]) -> bool {
        let mut i = 0usize;
        while let Some(rel) = find_subslice(&dict[i..], b"/Type") {
            let mut p = i + rel + 5;
            while p < dict.len() && dict[p].is_ascii_whitespace() {
                p += 1;
            }
            if dict.get(p..p + 5) == Some(b"/Page") {
                let next = p + 5;
                if next == dict.len() || is_pdf_delim(dict[next]) {
                    return true;
                }
            }
            i += rel + 5;
        }
        false
    }

    /// Đọc `/Contents 4 0 R` hoặc `/Contents [ 4 0 R 5 0 R ]`.
    fn parse_contents_refs(dict: &[u8]) -> Vec<u32> {
        let mut refs = Vec::new();
        let Some(pos) = find_subslice(dict, b"/Contents") else {
            return refs;
        };
        let mut p = pos + 9;
        while p < dict.len() && dict[p].is_ascii_whitespace() {
            p += 1;
        }
        if p >= dict.len() {
            return refs;
        }
        let slice = if dict[p] == b'[' {
            let start = p + 1;
            let end = dict[start..]
                .iter()
                .position(|&b| b == b']')
                .map(|e| start + e)
                .unwrap_or(dict.len());
            &dict[start..end]
        } else {
            &dict[p..]
        };

        // Thu thập bộ ba `<obj> <gen> R`.
        let mut tokens = slice
            .split(|b: &u8| b.is_ascii_whitespace() || matches!(*b, b'<' | b'>' | b'/'))
            .filter(|t| !t.is_empty());

        if dict[p] == b'[' {
            let all: Vec<&[u8]> = tokens.collect();
            let mut idx = 0usize;
            while idx + 2 < all.len() {
                if all[idx + 2] == b"R" {
                    if let (Some(obj_id), Some(_gen)) =
                        (parse_ascii_u32(all[idx]), parse_ascii_u32(all[idx + 1]))
                    {
                        refs.push(obj_id);
                        if refs.len() >= 32 {
                            break;
                        }
                        idx += 3;
                        continue;
                    }
                }
                idx += 1;
            }
        } else if let (Some(t1), Some(t2), Some(t3)) = (tokens.next(), tokens.next(), tokens.next())
        {
            if t3 == b"R" {
                if let (Some(obj_id), Some(_)) = (parse_ascii_u32(t1), parse_ascii_u32(t2)) {
                    refs.push(obj_id);
                }
            }
        }
        refs
    }

    fn parse_ascii_u32(bytes: &[u8]) -> Option<u32> {
        if bytes.is_empty() || bytes.len() > 10 || !bytes.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(bytes).ok()?.parse::<u32>().ok()
    }

    /// Lập chỉ mục các đối tượng `N G obj ... endobj` mà không sao chép dữ liệu stream.
    fn index_pdf_objects(raw: &[u8]) -> HashMap<u32, RawPdfObject<'_>> {
        let mut map = HashMap::new();
        let mut i = 0usize;
        let len = raw.len();

        while i < len {
            while i < len && !raw[i].is_ascii_digit() {
                // Bỏ qua dòng comment `%...`
                if raw[i] == b'%' {
                    while i < len && raw[i] != b'\n' && raw[i] != b'\r' {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            if i >= len {
                break;
            }
            let prev_ok = i == 0 || is_pdf_delim(raw[i - 1]);
            let num_start = i;
            while i < len && raw[i].is_ascii_digit() {
                i += 1;
            }
            if !prev_ok {
                continue;
            }
            let Some(obj_id) = parse_ascii_u32(&raw[num_start..i]) else {
                continue;
            };

            let ws1 = i;
            while i < len && (raw[i] == b' ' || raw[i] == b'\t' || raw[i] == b'\r' || raw[i] == b'\n') {
                i += 1;
            }
            if i == ws1 || i >= len || !raw[i].is_ascii_digit() {
                continue;
            }
            let gen_start = i;
            while i < len && raw[i].is_ascii_digit() {
                i += 1;
            }
            if parse_ascii_u32(&raw[gen_start..i]).is_none() {
                continue;
            }
            let ws2 = i;
            while i < len && (raw[i] == b' ' || raw[i] == b'\t' || raw[i] == b'\r' || raw[i] == b'\n') {
                i += 1;
            }
            if i == ws2 || raw.get(i..i + 3) != Some(b"obj") {
                continue;
            }
            let after_obj = i + 3;
            if after_obj < len && !is_pdf_delim(raw[after_obj]) {
                continue;
            }

            let body_start = after_obj;
            let Some(end_rel) = find_subslice(&raw[body_start..], b"endobj") else {
                break;
            };
            let body = &raw[body_start..body_start + end_rel];
            let stream = extract_stream_slice(body);
            map.insert(obj_id, RawPdfObject { body, stream });
            i = body_start + end_rel + 6;
        }
        map
    }

    fn extract_stream_slice(body: &[u8]) -> Option<(&[u8], bool)> {
        let mut search_from = 0usize;
        while let Some(rel) = find_subslice(&body[search_from..], b"stream") {
            let pos = search_from + rel;
            if pos >= 3 && &body[pos - 3..pos] == b"end" {
                search_from = pos + 6;
                continue;
            }
            let mut data_start = pos + 6;
            if body.get(data_start) == Some(&b'\r') && body.get(data_start + 1) == Some(&b'\n') {
                data_start += 2;
            } else if matches!(body.get(data_start), Some(b'\n' | b'\r')) {
                data_start += 1;
            } else {
                search_from = pos + 6;
                continue;
            }

            let end_rel = find_subslice(&body[data_start..], b"endstream")?;
            let mut data_end = data_start + end_rel;
            if data_end >= data_start + 2 && &body[data_end - 2..data_end] == b"\r\n" {
                data_end -= 2;
            } else if data_end > data_start && matches!(body[data_end - 1], b'\n' | b'\r') {
                data_end -= 1;
            }
            let dict = &body[..pos];
            let is_flate = contains_token(dict, b"/FlateDecode") || contains_token(dict, b"/Fl");
            return Some((&body[data_start..data_end], is_flate));
        }
        None
    }

    // --- Trích xuất toán tử văn bản PDF (`Tj`, `TJ`, `'`, `"`, `Td`, `TD`, `T*`) ---

    #[derive(Clone)]
    enum PdfOperand {
        Str(Vec<u8>),
        Num(f32),
        Array(Vec<PdfOperand>),
    }

    fn extract_text_operators(stream: &[u8]) -> String {
        let mut out = String::new();
        let mut operands: Vec<PdfOperand> = Vec::with_capacity(8);
        let mut i = 0usize;
        let len = stream.len();

        while i < len {
            let b = stream[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            match b {
                b'%' => {
                    while i < len && stream[i] != b'\n' && stream[i] != b'\r' {
                        i += 1;
                    }
                }
                b'(' => {
                    let (bytes, next_i) = parse_pdf_literal_string(stream, i);
                    operands.push(PdfOperand::Str(bytes));
                    i = next_i;
                }
                b'<' => {
                    if stream.get(i + 1) == Some(&b'<') {
                        i += 2;
                    } else {
                        let (bytes, next_i) = parse_pdf_hex_string(stream, i);
                        operands.push(PdfOperand::Str(bytes));
                        i = next_i;
                    }
                }
                b'>' => {
                    if stream.get(i + 1) == Some(&b'>') {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                b'[' => {
                    let (arr, next_i) = parse_pdf_array(stream, i);
                    operands.push(PdfOperand::Array(arr));
                    i = next_i;
                }
                b'/' => {
                    i += 1;
                    while i < len && !is_pdf_delim(stream[i]) {
                        i += 1;
                    }
                }
                _ => {
                    let start = i;
                    while i < len && !is_pdf_delim(stream[i]) {
                        i += 1;
                    }
                    let tok = &stream[start..i];
                    if let Ok(s) = std::str::from_utf8(tok) {
                        if let Ok(num) = s.parse::<f32>() {
                            operands.push(PdfOperand::Num(num));
                            continue;
                        }
                        match s {
                            "BT" => {
                                operands.clear();
                            }
                            "ET" => {
                                if !out.is_empty() && !out.ends_with('\n') {
                                    out.push('\n');
                                }
                                operands.clear();
                            }
                            "Tj" => {
                                if let Some(PdfOperand::Str(bytes)) = operands.pop() {
                                    append_pdf_decoded_bytes(&mut out, &bytes);
                                }
                                operands.clear();
                            }
                            "'" => {
                                if !out.is_empty() && !out.ends_with('\n') {
                                    out.push('\n');
                                }
                                if let Some(PdfOperand::Str(bytes)) = operands.pop() {
                                    append_pdf_decoded_bytes(&mut out, &bytes);
                                }
                                operands.clear();
                            }
                            "\"" => {
                                if !out.is_empty() && !out.ends_with('\n') {
                                    out.push('\n');
                                }
                                if let Some(PdfOperand::Str(bytes)) = operands.pop() {
                                    append_pdf_decoded_bytes(&mut out, &bytes);
                                }
                                operands.clear();
                            }
                            "TJ" => {
                                if let Some(PdfOperand::Array(items)) = operands.pop() {
                                    for item in items {
                                        match item {
                                            PdfOperand::Str(bytes) => {
                                                append_pdf_decoded_bytes(&mut out, &bytes);
                                            }
                                            PdfOperand::Num(kern) if kern < -120.0 => {
                                                if !out.ends_with(' ') && !out.ends_with('\n') {
                                                    out.push(' ');
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                operands.clear();
                            }
                            "T*" => {
                                if !out.is_empty() && !out.ends_with('\n') {
                                    out.push('\n');
                                }
                                operands.clear();
                            }
                            "Td" | "TD" => {
                                if operands.len() >= 2 {
                                    if let Some(PdfOperand::Num(ty)) = operands.pop() {
                                        if ty.abs() > 0.5 && !out.is_empty() && !out.ends_with('\n')
                                        {
                                            out.push('\n');
                                        } else if !out.is_empty()
                                            && !out.ends_with(' ')
                                            && !out.ends_with('\n')
                                        {
                                            out.push(' ');
                                        }
                                    }
                                }
                                operands.clear();
                            }
                            _ => {
                                operands.clear();
                            }
                        }
                    } else {
                        operands.clear();
                    }
                }
            }
        }

        out
    }

    fn parse_pdf_array(stream: &[u8], start_bracket: usize) -> (Vec<PdfOperand>, usize) {
        let mut items = Vec::new();
        let mut i = start_bracket + 1;
        let len = stream.len();
        while i < len {
            let b = stream[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            match b {
                b']' => return (items, i + 1),
                b'(' => {
                    let (bytes, next_i) = parse_pdf_literal_string(stream, i);
                    items.push(PdfOperand::Str(bytes));
                    i = next_i;
                }
                b'<' if stream.get(i + 1) != Some(&b'<') => {
                    let (bytes, next_i) = parse_pdf_hex_string(stream, i);
                    items.push(PdfOperand::Str(bytes));
                    i = next_i;
                }
                _ => {
                    let s0 = i;
                    while i < len && !is_pdf_delim(stream[i]) {
                        i += 1;
                    }
                    if i == s0 {
                        i += 1;
                    } else if let Ok(tok) = std::str::from_utf8(&stream[s0..i]) {
                        if let Ok(num) = tok.parse::<f32>() {
                            items.push(PdfOperand::Num(num));
                        }
                    }
                }
            }
        }
        (items, len)
    }

    fn parse_pdf_literal_string(stream: &[u8], open_paren: usize) -> (Vec<u8>, usize) {
        let mut out = Vec::new();
        let mut depth = 1usize;
        let mut i = open_paren + 1;
        let len = stream.len();

        while i < len && depth > 0 {
            let b = stream[i];
            match b {
                b'\\' => {
                    i += 1;
                    if i >= len {
                        break;
                    }
                    let esc = stream[i];
                    match esc {
                        b'n' => {
                            out.push(b'\n');
                            i += 1;
                        }
                        b'r' => {
                            out.push(b'\r');
                            i += 1;
                        }
                        b't' => {
                            out.push(b'\t');
                            i += 1;
                        }
                        b'b' => {
                            out.push(0x08);
                            i += 1;
                        }
                        b'f' => {
                            out.push(0x0C);
                            i += 1;
                        }
                        b'\r' => {
                            i += 1;
                            if stream.get(i) == Some(&b'\n') {
                                i += 1;
                            }
                        }
                        b'\n' => {
                            i += 1;
                        }
                        b'0'..=b'7' => {
                            let mut val: u8 = esc - b'0';
                            i += 1;
                            for _ in 0..2 {
                                if let Some(&d @ b'0'..=b'7') = stream.get(i) {
                                    val = val.wrapping_mul(8).wrapping_add(d - b'0');
                                    i += 1;
                                } else {
                                    break;
                                }
                            }
                            out.push(val);
                        }
                        other => {
                            out.push(other);
                            i += 1;
                        }
                    }
                }
                b'(' => {
                    depth += 1;
                    out.push(b'(');
                    i += 1;
                }
                b')' => {
                    depth -= 1;
                    if depth > 0 {
                        out.push(b')');
                    }
                    i += 1;
                }
                other => {
                    out.push(other);
                    i += 1;
                }
            }
        }
        (out, i)
    }

    fn parse_pdf_hex_string(stream: &[u8], open_angle: usize) -> (Vec<u8>, usize) {
        let mut out = Vec::new();
        let mut high: Option<u8> = None;
        let mut i = open_angle + 1;
        let len = stream.len();

        while i < len {
            let b = stream[i];
            i += 1;
            if b == b'>' {
                break;
            }
            if b.is_ascii_whitespace() {
                continue;
            }
            let nibble = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => continue,
            };
            if let Some(h) = high.take() {
                out.push((h << 4) | nibble);
            } else {
                high = Some(nibble);
            }
        }
        if let Some(h) = high {
            out.push(h << 4);
        }
        (out, i)
    }

    fn append_pdf_decoded_bytes(out: &mut String, bytes: &[u8]) {
        if bytes.starts_with(&[0xFE, 0xFF]) {
            let u16_iter = bytes[2..]
                .chunks_exact(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
            for ch in char::decode_utf16(u16_iter) {
                if let Ok(c) = ch {
                    if c != '\0' {
                        out.push(c);
                    }
                }
            }
            return;
        }
        if let Ok(utf8) = std::str::from_utf8(bytes) {
            out.push_str(utf8);
        } else {
            for &b in bytes {
                if b >= 0x20 || matches!(b, b'\n' | b'\t') {
                    out.push(b as char);
                }
            }
        }
    }

    // --- Bộ giải nén RFC 1950 (zlib) + RFC 1951 (DEFLATE) thuần safe Rust có giới hạn bộ nhớ ---

    struct BitReader<'a> {
        data: &'a [u8],
        byte_pos: usize,
        bit_buf: u32,
        bit_cnt: u8,
    }

    impl<'a> BitReader<'a> {
        fn new(data: &'a [u8]) -> Self {
            Self {
                data,
                byte_pos: 0,
                bit_buf: 0,
                bit_cnt: 0,
            }
        }

        fn ensure_bits(&mut self, n: u8) -> bool {
            while self.bit_cnt < n {
                let Some(&b) = self.data.get(self.byte_pos) else {
                    return false;
                };
                self.byte_pos += 1;
                self.bit_buf |= (b as u32) << self.bit_cnt;
                self.bit_cnt += 8;
            }
            true
        }

        fn read_bits(&mut self, n: u8) -> Option<u32> {
            if n == 0 {
                return Some(0);
            }
            if !self.ensure_bits(n) {
                return None;
            }
            let mask = (1u32 << n) - 1;
            let val = self.bit_buf & mask;
            self.bit_buf >>= n;
            self.bit_cnt -= n;
            Some(val)
        }

        fn align_byte(&mut self) {
            self.bit_buf = 0;
            self.bit_cnt = 0;
        }

        fn read_u16_le(&mut self) -> Option<u16> {
            self.align_byte();
            let lo = *self.data.get(self.byte_pos)? as u16;
            let hi = *self.data.get(self.byte_pos + 1)? as u16;
            self.byte_pos += 2;
            Some(lo | (hi << 8))
        }
    }

    struct HuffTree {
        counts: [u16; 16],
        symbols: Vec<u16>,
    }

    impl HuffTree {
        fn build(lengths: &[u8]) -> Option<Self> {
            let mut counts = [0u16; 16];
            for &l in lengths {
                if l as usize >= 16 {
                    return None;
                }
                if l > 0 {
                    counts[l as usize] = counts[l as usize].checked_add(1)?;
                }
            }
            let mut offsets = [0u16; 16];
            let mut total = 0u16;
            for bits in 1..16 {
                offsets[bits] = total;
                total = total.checked_add(counts[bits])?;
            }
            let mut symbols = vec![0u16; total as usize];
            for (sym, &l) in lengths.iter().enumerate() {
                if l > 0 {
                    let idx = offsets[l as usize] as usize;
                    symbols[idx] = sym as u16;
                    offsets[l as usize] += 1;
                }
            }
            Some(Self { counts, symbols })
        }

        fn decode(&self, br: &mut BitReader<'_>) -> Option<u16> {
            let mut code = 0i32;
            let mut first = 0i32;
            let mut index = 0i32;
            for bits in 1..16 {
                let next_bit = br.read_bits(1)? as i32;
                code |= next_bit;
                let count = self.counts[bits] as i32;
                if code - count < first {
                    let sym_idx = (index + (code - first)) as usize;
                    return self.symbols.get(sym_idx).copied();
                }
                index += count;
                first = (first + count) << 1;
                code <<= 1;
            }
            None
        }
    }

    pub(super) fn inflate_zlib_or_deflate(input: &[u8], max_out: usize) -> Option<Vec<u8>> {
        if input.len() < 2 {
            return None;
        }
        // Tự phát hiện header zlib RFC 1950 (CMF/FLG chia hết cho 31, CM=8).
        let start = if (input[0] & 0x0F) == 8
            && ((input[0] >> 4) <= 7)
            && (((input[0] as u16) << 8 | input[1] as u16) % 31 == 0)
        {
            if (input[1] & 0x20) != 0 {
                6 // FDICT 4 byte
            } else {
                2
            }
        } else {
            0
        };
        if start >= input.len() {
            return None;
        }
        inflate_raw_deflate(&input[start..], max_out)
    }

    fn inflate_raw_deflate(deflate: &[u8], max_out: usize) -> Option<Vec<u8>> {
        const LEN_BASE: [u16; 29] = [
            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99,
            115, 131, 163, 195, 227, 258,
        ];
        const LEN_EXTRA: [u8; 29] = [
            0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
        ];
        const DIST_BASE: [u16; 30] = [
            1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025,
            1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
        ];
        const DIST_EXTRA: [u8; 30] = [
            0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12,
            12, 13, 13,
        ];
        const CL_ORDER: [usize; 19] = [
            16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
        ];

        let mut br = BitReader::new(deflate);
        let mut out = Vec::with_capacity(deflate.len().saturating_mul(2).min(64 * 1024));

        loop {
            let bfinal = br.read_bits(1)?;
            let btype = br.read_bits(2)?;

            match btype {
                0 => {
                    let len = br.read_u16_le()? as usize;
                    let nlen = br.read_u16_le()?;
                    if (len as u16) != !nlen {
                        return None;
                    }
                    if out.len().saturating_add(len) > max_out {
                        return None;
                    }
                    let end = br.byte_pos.checked_add(len)?;
                    let slice = deflate.get(br.byte_pos..end)?;
                    out.extend_from_slice(slice);
                    br.byte_pos = end;
                }
                1 | 2 => {
                    let (lit_tree, dist_tree) = if btype == 1 {
                        let mut lit_lens = [0u8; 288];
                        lit_lens[0..144].fill(8);
                        lit_lens[144..256].fill(9);
                        lit_lens[256..280].fill(7);
                        lit_lens[280..288].fill(8);
                        let dist_lens = [5u8; 32];
                        (HuffTree::build(&lit_lens)?, HuffTree::build(&dist_lens)?)
                    } else {
                        let hlit = br.read_bits(5)? as usize + 257;
                        let hdist = br.read_bits(5)? as usize + 1;
                        let hclen = br.read_bits(4)? as usize + 4;
                        if hlit > 286 || hdist > 30 {
                            return None;
                        }
                        let mut cl_lens = [0u8; 19];
                        for &ord in CL_ORDER.iter().take(hclen) {
                            cl_lens[ord] = br.read_bits(3)? as u8;
                        }
                        let cl_tree = HuffTree::build(&cl_lens)?;
                        let total_codes = hlit + hdist;
                        let mut lengths = Vec::with_capacity(total_codes);
                        while lengths.len() < total_codes {
                            let sym = cl_tree.decode(&mut br)?;
                            match sym {
                                0..=15 => lengths.push(sym as u8),
                                16 => {
                                    let prev = *lengths.last()?;
                                    let rep = br.read_bits(2)? as usize + 3;
                                    if lengths.len() + rep > total_codes {
                                        return None;
                                    }
                                    lengths.resize(lengths.len() + rep, prev);
                                }
                                17 => {
                                    let rep = br.read_bits(3)? as usize + 3;
                                    if lengths.len() + rep > total_codes {
                                        return None;
                                    }
                                    lengths.resize(lengths.len() + rep, 0);
                                }
                                18 => {
                                    let rep = br.read_bits(7)? as usize + 11;
                                    if lengths.len() + rep > total_codes {
                                        return None;
                                    }
                                    lengths.resize(lengths.len() + rep, 0);
                                }
                                _ => return None,
                            }
                        }
                        (
                            HuffTree::build(&lengths[..hlit])?,
                            HuffTree::build(&lengths[hlit..])?,
                        )
                    };

                    loop {
                        let sym = lit_tree.decode(&mut br)?;
                        if sym < 256 {
                            if out.len() >= max_out {
                                return None;
                            }
                            out.push(sym as u8);
                        } else if sym == 256 {
                            break;
                        } else {
                            let len_idx = (sym - 257) as usize;
                            if len_idx >= LEN_BASE.len() {
                                return None;
                            }
                            let copy_len = LEN_BASE[len_idx] as usize
                                + br.read_bits(LEN_EXTRA[len_idx])? as usize;
                            let dist_sym = dist_tree.decode(&mut br)? as usize;
                            if dist_sym >= DIST_BASE.len() {
                                return None;
                            }
                            let dist = DIST_BASE[dist_sym] as usize
                                + br.read_bits(DIST_EXTRA[dist_sym])? as usize;
                            if dist == 0 || dist > out.len() {
                                return None;
                            }
                            if out.len().saturating_add(copy_len) > max_out {
                                return None;
                            }
                            for _ in 0..copy_len {
                                let b = out[out.len() - dist];
                                out.push(b);
                            }
                        }
                    }
                }
                _ => return None,
            }

            if bfinal == 1 {
                break;
            }
        }

        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempTestFile(PathBuf);

    impl TempTestFile {
        fn new(ext: &str, bytes: &[u8]) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("zalux-ocr-test-{pid}-{seq}.{ext}"));
            let mut f = File::create(&path).expect("tạo tệp test tạm thời");
            f.write_all(bytes).expect("ghi tệp test tạm thời");
            f.flush().expect("flush tệp test");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTestFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    /// Dựng tệp PDF-1.4 tối giản chuẩn đặc tả (có bảng xref chính xác đến từng byte)
    /// để cả Apple PDFKit lẫn bộ đọc PDF thuần Rust đều đọc khớp 100%.
    fn build_minimal_valid_pdf(page_texts: &[&str]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"%PDF-1.4\n");

        // Object ids:
        // 1 = Catalog, 2 = Pages, 3 = Font Helvetica
        // Với mỗi trang i (0..n): page_obj = 4 + i*2, content_obj = 5 + i*2
        let total_objs = 3 + page_texts.len() * 2;
        let mut offsets = vec![0usize; total_objs + 1];

        offsets[1] = buf.len();
        buf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

        let kids: String = (0..page_texts.len())
            .map(|i| format!("{} 0 R", 4 + i * 2))
            .collect::<Vec<_>>()
            .join(" ");
        offsets[2] = buf.len();
        buf.extend_from_slice(
            format!(
                "2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {} >>\nendobj\n",
                page_texts.len()
            )
            .as_bytes(),
        );

        offsets[3] = buf.len();
        buf.extend_from_slice(
            b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
        );

        for (i, text) in page_texts.iter().enumerate() {
            let page_id = 4 + i * 2;
            let content_id = 5 + i * 2;
            let escaped = text
                .replace('\\', "\\\\")
                .replace('(', "\\(")
                .replace(')', "\\)");
            let stream = format!("BT /F1 18 Tf 72 720 Td ({escaped}) Tj ET");

            offsets[page_id] = buf.len();
            buf.extend_from_slice(
                format!(
                    "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
                )
                .as_bytes(),
            );

            offsets[content_id] = buf.len();
            buf.extend_from_slice(
                format!(
                    "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
                    stream.len()
                )
                .as_bytes(),
            );
        }

        let xref_offset = buf.len();
        buf.extend_from_slice(format!("xref\n0 {}\n", total_objs + 1).as_bytes());
        // Mỗi dòng xref chuẩn PDF phải đúng 20 byte.
        buf.extend_from_slice(b"0000000000 65535 f \n");
        for &off in offsets.iter().skip(1) {
            buf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        buf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                total_objs + 1
            )
            .as_bytes(),
        );
        buf
    }

    #[test]
    fn extract_pdf_pages_reads_single_page_minimal_pdf() {
        let pdf_bytes = build_minimal_valid_pdf(&["Hello Zalux PDF 12345"]);
        let tmp = TempTestFile::new("pdf", &pdf_bytes);

        let res = extract_pdf_pages(tmp.path(), 1, 5).expect("đọc PDF 1 trang thành công");
        assert_eq!(res.total_pages, 1);
        assert_eq!(res.start_page, 1);
        assert_eq!(res.end_page, 1);
        assert!(
            res.text.contains("Hello Zalux PDF 12345"),
            "văn bản trích xuất không khớp: {:?}",
            res.text
        );
        assert!(res.text.contains("--- Trang 1/1 ---"));

        // Kiểm tra luôn nhánh fallback thuần Rust trên mọi nền tảng để đảm bảo Linux/Windows đồng nhất.
        let fallback_res = fallback_pdf::extract_pdf_pages_pure_rust(tmp.path(), 1, 5)
            .expect("fallback thuần Rust đọc PDF 1 trang thành công");
        assert_eq!(fallback_res.total_pages, 1);
        assert!(fallback_res.text.contains("Hello Zalux PDF 12345"));
    }

    #[test]
    fn extract_pdf_pages_supports_multi_page_pagination() {
        let pdf_bytes = build_minimal_valid_pdf(&["Page One Alpha", "Page Two Beta", "Page Three Gamma"]);
        let tmp = TempTestFile::new("pdf", &pdf_bytes);

        let res = extract_pdf_pages(tmp.path(), 2, 1).expect("phân trang PDF thành công");
        assert_eq!(res.total_pages, 3);
        assert_eq!(res.start_page, 2);
        assert_eq!(res.end_page, 2);
        assert!(res.text.contains("Page Two Beta"));
        assert!(!res.text.contains("Page One Alpha"));
        assert!(!res.text.contains("Page Three Gamma"));
    }

    #[test]
    fn missing_and_oversized_files_return_clean_errors() {
        let missing = std::env::temp_dir().join("zalux-non-existent-file-999999.pdf");
        assert!(extract_pdf_pages(&missing, 1, 5).is_err());
        assert!(recognize_image_text(&missing).is_err());

        let empty_pdf = TempTestFile::new("pdf", b"");
        assert!(extract_pdf_pages(empty_pdf.path(), 1, 5).is_err());

        // Kiểm tra giới hạn kích thước qua set_len sparse file (không tốn RAM để tạo tệp > 32 MB).
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let huge_pdf = std::env::temp_dir().join(format!(
            "zalux-huge-sparse-{}-{seq}.pdf",
            std::process::id()
        ));
        {
            let f = File::create(&huge_pdf).expect("tạo tệp sparse PDF");
            f.set_len(MAX_PDF_FILE_BYTES + 1024)
                .expect("set_len sparse PDF");
        }
        let pdf_err = extract_pdf_pages(&huge_pdf, 1, 5).unwrap_err();
        let _ = fs::remove_file(&huge_pdf);
        assert!(
            pdf_err.contains("giới hạn"),
            "thông báo lỗi quá tải PDF không rõ ràng: {pdf_err}"
        );

        let huge_img = std::env::temp_dir().join(format!(
            "zalux-huge-sparse-{}-{seq}.png",
            std::process::id()
        ));
        {
            let f = File::create(&huge_img).expect("tạo tệp sparse PNG");
            f.set_len(MAX_OCR_IMAGE_BYTES + 1024)
                .expect("set_len sparse PNG");
        }
        let img_err = recognize_image_text(&huge_img).unwrap_err();
        let _ = fs::remove_file(&huge_img);
        assert!(
            img_err.contains("giới hạn"),
            "thông báo lỗi quá tải ảnh không rõ ràng: {img_err}"
        );
    }
}
