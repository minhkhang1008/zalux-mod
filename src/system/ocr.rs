//! Façade OCR cục bộ 100% offline (Slice S8, Trụ cột C1, issue #17).
//!
//! - macOS: Apple Vision native (`VNRecognizeTextRequest`, `vi-VN`/`en-US`,
//!   sửa lỗi ngôn ngữ bật) — sẵn sàng ngay, 0 MB tải thêm.
//! - Linux/Windows: 100% Pure Rust ONNX inference bằng `tract-onnx` chạy bộ
//!   mô hình PP-OCRv5 Mobile tiếng Việt, tải theo yêu cầu qua HTTPS với
//!   xác thực SHA-256 bắt buộc trước khi atomic rename vào
//!   `<shell_data_dir>/models/ocr/ppocrv5/`.
//!
//! Mọi hàm nặng (Vision/ONNX) đều chạy trên `tokio::task::spawn_blocking`
//! để không bao giờ chặn luồng UI GPUI.

#[cfg(not(target_os = "macos"))]
use std::io::Write as _;
use std::time::Instant;

use sha2::{Digest, Sha256};

/// Một dòng chữ OCR: toạ độ chuẩn hoá `[0.0..=1.0]` gốc TRÊN-TRÁI `(x, y, w, h)`.
#[derive(Clone, Debug, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub bbox_norm: (f32, f32, f32, f32),
    pub confidence: f32,
}

/// Kết quả nhận diện đầy đủ của một ảnh (dùng chung cho S8 + S9).
#[derive(Clone, Debug, PartialEq)]
pub struct OcrResult {
    pub lines: Vec<OcrLine>,
    pub full_text: String,
    pub engine_name: &'static str,
    pub elapsed_ms: u32,
    /// Gợi ý tải thêm gói ngôn ngữ khi độ tin cậy thấp và còn gói chưa cài.
    pub low_confidence_hint: bool,
}

/// Gói ngôn ngữ PP-OCRv5 Mobile (mỗi gói = 1 rec ONNX + 1 dict, dùng chung
/// detector). macOS không dùng gói này (Apple Vision tự đa ngôn ngữ).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OcrLangPack {
    #[default]
    ViLatin,
    CjkJa,
    Korean,
    Cyrillic,
    Thai,
}

impl OcrLangPack {
    pub const ALL: [OcrLangPack; 5] = [
        OcrLangPack::ViLatin,
        OcrLangPack::CjkJa,
        OcrLangPack::Korean,
        OcrLangPack::Cyrillic,
        OcrLangPack::Thai,
    ];

    pub fn code(self) -> &'static str {
        match self {
            OcrLangPack::ViLatin => "vi",
            OcrLangPack::CjkJa => "cjk",
            OcrLangPack::Korean => "ko",
            OcrLangPack::Cyrillic => "cyr",
            OcrLangPack::Thai => "th",
        }
    }

    pub fn short_label(self, en: bool) -> &'static str {
        match (self, en) {
            (OcrLangPack::ViLatin, false) => "Việt·Anh",
            (OcrLangPack::ViLatin, true) => "Vi·En",
            (OcrLangPack::CjkJa, false) => "Trung·Nhật",
            (OcrLangPack::CjkJa, true) => "CJK·JP",
            (OcrLangPack::Korean, false) => "Hàn",
            (OcrLangPack::Korean, true) => "KR",
            (OcrLangPack::Cyrillic, false) => "Nga",
            (OcrLangPack::Cyrillic, true) => "Cyrillic",
            (OcrLangPack::Thai, false) => "Thái",
            (OcrLangPack::Thai, true) => "Thai",
        }
    }

    pub fn full_label(self, en: bool) -> &'static str {
        match (self, en) {
            (OcrLangPack::ViLatin, false) => "Tiếng Việt · Anh · Latin",
            (OcrLangPack::ViLatin, true) => "Vietnamese · English · Latin",
            (OcrLangPack::CjkJa, false) => "Tiếng Trung · Nhật · Anh",
            (OcrLangPack::CjkJa, true) => "Chinese · Japanese · English",
            (OcrLangPack::Korean, false) => "Tiếng Hàn · Anh",
            (OcrLangPack::Korean, true) => "Korean · English",
            (OcrLangPack::Cyrillic, false) => "Tiếng Nga · Cyrillic",
            (OcrLangPack::Cyrillic, true) => "Russian · Cyrillic",
            (OcrLangPack::Thai, false) => "Tiếng Thái · Anh",
            (OcrLangPack::Thai, true) => "Thai · English",
        }
    }

    pub fn engine_name(self) -> &'static str {
        match self {
            OcrLangPack::ViLatin => "PP-OCRv5 Vi",
            OcrLangPack::CjkJa => "PP-OCRv5 CJK",
            OcrLangPack::Korean => "PP-OCRv5 KR",
            OcrLangPack::Cyrillic => "PP-OCRv5 Cyr",
            OcrLangPack::Thai => "PP-OCRv5 TH",
        }
    }

    /// Dung lượng rec+dict của gói (khi detector dùng chung đã có), MB xấp xỉ.
    pub fn extra_size_mb(self) -> u16 {
        match self {
            OcrLangPack::ViLatin => 8,
            OcrLangPack::CjkJa => 17,
            OcrLangPack::Korean => 14,
            OcrLangPack::Cyrillic => 8,
            OcrLangPack::Thai => 8,
        }
    }

    /// Dung lượng cần tải thêm để cài gói: cộng ~5 MB detector nếu chưa có.
    pub fn download_size_mb(self) -> u16 {
        #[cfg(target_os = "macos")]
        let det_present = false;
        #[cfg(not(target_os = "macos"))]
        let det_present = cached_install_mask() & (1 << 5) != 0;
        self.extra_size_mb() + if det_present { 0 } else { 5 }
    }

    /// Tổng byte detector+rec+dict của gói (tiến độ tải ban đầu ở tầng app).
    pub fn download_total_bytes(self) -> u64 {
        det_model_file().size_bytes + rec_model_file(self).size_bytes + dict_model_file(self).size_bytes
    }
}

/// Lựa chọn ngôn ngữ khi nhận diện: tự động chọn gói tốt nhất đã cài, hoặc
/// ép một gói cụ thể.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OcrLangChoice {
    #[default]
    Auto,
    Pack(OcrLangPack),
}

/// Khả năng OCR hiện tại của hệ thống.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OcrCapability {
    Ready {
        engine_name: &'static str,
        model_size_mb: u16,
    },
    NeedsModelDownload {
        size_mb: u16,
    },
    Unsupported(String),
}

/// Tiến độ tải một tệp mô hình (phát qua callback, throttle ở tầng tải).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrDownloadProgress {
    pub file_index: u8,
    pub file_total: u8,
    pub file_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub failed: Option<String>,
    /// Gói ngôn ngữ đang tải (`None` cho các luồng cũ/khởi tạo mặc định).
    pub pack: Option<OcrLangPack>,
}

pub const DET_FILE: &str = "ppocrv5_det.onnx";
pub const REC_FILE: &str = "ppocrv5_vi_rec.onnx";
pub const DICT_FILE: &str = "vi_dict.txt";

/// Manifest mô hình PP-OCRv5 Mobile tiếng Việt (Apache-2.0) với SHA-256 đã
/// kiểm chứng thực tế. Chỉ URL `https://` và SHA-256 hex 64 ký tự mới hợp lệ.
#[allow(dead_code)]
struct ModelFile {
    name: &'static str,
    size_bytes: u64,
    sha256: &'static str,
    urls: &'static [&'static str],
}

const DET_HF_OFFICIAL: &str =
    "https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/main/inference.onnx";
const DET_HF_MIRROR: &str = "https://huggingface.co/dekthedev/PP-OCRv5-mobile-rec-vi-synth-RK3588/resolve/main/ppocrv5_det.onnx";
const REC_HF_MIRROR: &str = "https://huggingface.co/dekthedev/PP-OCRv5-mobile-rec-vi-synth-RK3588/resolve/main/ppocrv5_vi_rec.onnx";
const DICT_HF_MIRROR: &str = "https://huggingface.co/dekthedev/PP-OCRv5-mobile-rec-vi-synth-RK3588/resolve/main/vi_dict.txt";

#[allow(dead_code)]
const MODEL_FILES: [ModelFile; 3] = [
    ModelFile {
        name: DET_FILE,
        size_bytes: 4_826_518,
        sha256: "a431985659dc921974177a95adcfbb90fd9e51989a5e04d70d0b75f597b6e61d",
        urls: &[DET_HF_OFFICIAL, DET_HF_MIRROR],
    },
    ModelFile {
        name: REC_FILE,
        size_bytes: 8_068_048,
        sha256: "7b024adc9b764447ed81704bf845c84ceb493bdf69b2f0053af2d29c184b84a3",
        urls: &[REC_HF_MIRROR],
    },
    ModelFile {
        name: DICT_FILE,
        size_bytes: 2_976,
        sha256: "0081e7f08724242c40ca7be750260c158c2431a120db5f7e1bdff8a5afaba76d",
        urls: &[DICT_HF_MIRROR],
    },
];

pub const CJK_REC_FILE: &str = "ppocrv5_cjk_rec.onnx";
pub const CJK_DICT_FILE: &str = "cjk_inference.yml";
pub const KO_REC_FILE: &str = "ppocrv5_ko_rec.onnx";
pub const KO_DICT_FILE: &str = "ko_inference.yml";
pub const CYR_REC_FILE: &str = "ppocrv5_cyr_rec.onnx";
pub const CYR_DICT_FILE: &str = "cyr_inference.yml";
pub const TH_REC_FILE: &str = "ppocrv5_th_rec.onnx";
pub const TH_DICT_FILE: &str = "th_inference.yml";

#[allow(dead_code)]
const CJK_REC_HF: &str =
    "https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec_onnx/resolve/main/inference.onnx";
#[allow(dead_code)]
const CJK_DICT_HF: &str =
    "https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec_onnx/resolve/main/inference.yml";
#[allow(dead_code)]
const KO_REC_HF: &str = "https://huggingface.co/PaddlePaddle/korean_PP-OCRv5_mobile_rec_onnx/resolve/main/inference.onnx";
#[allow(dead_code)]
const KO_DICT_HF: &str =
    "https://huggingface.co/PaddlePaddle/korean_PP-OCRv5_mobile_rec_onnx/resolve/main/inference.yml";
#[allow(dead_code)]
const CYR_REC_HF: &str = "https://huggingface.co/PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx/resolve/main/inference.onnx";
#[allow(dead_code)]
const CYR_DICT_HF: &str =
    "https://huggingface.co/PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx/resolve/main/inference.yml";
#[allow(dead_code)]
const TH_REC_HF: &str =
    "https://huggingface.co/PaddlePaddle/th_PP-OCRv5_mobile_rec_onnx/resolve/main/inference.onnx";
#[allow(dead_code)]
const TH_DICT_HF: &str =
    "https://huggingface.co/PaddlePaddle/th_PP-OCRv5_mobile_rec_onnx/resolve/main/inference.yml";

#[allow(dead_code)]
const CJK_REC: ModelFile = ModelFile {
    name: CJK_REC_FILE,
    size_bytes: 16_534_782,
    sha256: "da72dc72ca4dc220df0dfde68c1dedc31c58d3e76a25871122e5056227d50092",
    urls: &[CJK_REC_HF],
};
#[allow(dead_code)]
const CJK_DICT: ModelFile = ModelFile {
    name: CJK_DICT_FILE,
    size_bytes: 148_345,
    sha256: "5dfeb2777f6d0db8177d8128a8acfcf6e6276dc4ac73ea3bf0dc06d6a5e85d8e",
    urls: &[CJK_DICT_HF],
};
#[allow(dead_code)]
const KO_REC: ModelFile = ModelFile {
    name: KO_REC_FILE,
    size_bytes: 13_418_787,
    sha256: "92f0b7785e64fc9090106a241cf4c1eb97472824558272751b88a2a4476d3a08",
    urls: &[KO_REC_HF],
};
#[allow(dead_code)]
const KO_DICT: ModelFile = ModelFile {
    name: KO_DICT_FILE,
    size_bytes: 96_039,
    sha256: "f757fa1c40e99edcf27e9cce879b93eb2a51fa46f5ef39095689b8c37dd75998",
    urls: &[KO_DICT_HF],
};
#[allow(dead_code)]
const CYR_REC: ModelFile = ModelFile {
    name: CYR_REC_FILE,
    size_bytes: 8_048_799,
    sha256: "5371ee1ddaa7983cc62d0818d99e982b6804638c85e4f960d59a574094e172e5",
    urls: &[CYR_REC_HF],
};
#[allow(dead_code)]
const CYR_DICT: ModelFile = ModelFile {
    name: CYR_DICT_FILE,
    size_bytes: 6_991,
    sha256: "5c76cc91fa98410178a09f498db10050d0ec1634a660053d3005ab7be581f501",
    urls: &[CYR_DICT_HF],
};
#[allow(dead_code)]
const TH_REC: ModelFile = ModelFile {
    name: TH_REC_FILE,
    size_bytes: 7_891_015,
    sha256: "27618be66018f8598ac0a526a593f9f1cebf794e7eded93428e8fb016e537f5f",
    urls: &[TH_REC_HF],
};
#[allow(dead_code)]
const TH_DICT: ModelFile = ModelFile {
    name: TH_DICT_FILE,
    size_bytes: 4_667,
    sha256: "f6ba7fefc38ca1ff398ddafa75d67d16e0b3757c4e6c833adffee98a981766c9",
    urls: &[TH_DICT_HF],
};

#[allow(dead_code)]
fn det_model_file() -> &'static ModelFile {
    &MODEL_FILES[0]
}

#[allow(dead_code)]
fn rec_model_file(pack: OcrLangPack) -> &'static ModelFile {
    match pack {
        OcrLangPack::ViLatin => &MODEL_FILES[1],
        OcrLangPack::CjkJa => &CJK_REC,
        OcrLangPack::Korean => &KO_REC,
        OcrLangPack::Cyrillic => &CYR_REC,
        OcrLangPack::Thai => &TH_REC,
    }
}

#[allow(dead_code)]
fn dict_model_file(pack: OcrLangPack) -> &'static ModelFile {
    match pack {
        OcrLangPack::ViLatin => &MODEL_FILES[2],
        OcrLangPack::CjkJa => &CJK_DICT,
        OcrLangPack::Korean => &KO_DICT,
        OcrLangPack::Cyrillic => &CYR_DICT,
        OcrLangPack::Thai => &TH_DICT,
    }
}

#[allow(dead_code)]
fn all_model_files() -> Vec<&'static ModelFile> {
    let mut out = vec![det_model_file()];
    for p in OcrLangPack::ALL {
        out.push(rec_model_file(p));
        out.push(dict_model_file(p));
    }
    out
}

/// Thư mục chứa mô hình OCR: `<shell_data_dir>/models/ocr/ppocrv5`.
pub fn model_dir() -> std::path::PathBuf {
    crate::system::window_state::shell_data_dir()
        .join("models")
        .join("ocr")
        .join("ppocrv5")
}

fn is_valid_sha256_hex(s: &str) -> bool {
    let s = s.trim();
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Xác thực SHA-256 (hex lowercase) của `bytes` so với mã kỳ vọng.
pub fn verify_sha256_bytes(bytes: &[u8], expected_hex: &str) -> bool {
    if !is_valid_sha256_hex(expected_hex) {
        return false;
    }
    sha256_hex(bytes).eq_ignore_ascii_case(expected_hex.trim())
}

#[cfg(not(target_os = "macos"))]
fn file_has_expected_sha256(path: &std::path::Path, expected_hex: &str) -> bool {
    std::fs::read(path).is_ok_and(|bytes| verify_sha256_bytes(&bytes, expected_hex))
}

#[cfg(not(target_os = "macos"))]
static INSTALL_CACHE: std::sync::OnceLock<
    std::sync::Mutex<Option<(std::path::PathBuf, u8)>>,
> = std::sync::OnceLock::new();

#[cfg(not(target_os = "macos"))]
fn install_cache() -> &'static std::sync::Mutex<Option<(std::path::PathBuf, u8)>> {
    INSTALL_CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(not(target_os = "macos"))]
fn file_present_with_size(dir: &std::path::Path, f: &ModelFile) -> bool {
    dir.join(f.name)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == f.size_bytes)
}

/// Quét đĩa một lần: bit `0..=4` = gói theo [`OcrLangPack::ALL`] cài đủ
/// det+rec+dict đúng `size_bytes`; bit `5` = detector có mặt đúng kích thước.
#[cfg(not(target_os = "macos"))]
fn scan_install_mask(dir: &std::path::Path) -> u8 {
    let mut mask: u8 = 0;
    let det = det_model_file();
    let det_ok = file_present_with_size(dir, det);
    if det_ok {
        mask |= 1 << 5;
    }
    for (i, pack) in OcrLangPack::ALL.iter().enumerate() {
        let ok = det_ok
            && file_present_with_size(dir, rec_model_file(*pack))
            && file_present_with_size(dir, dict_model_file(*pack));
        if ok {
            mask |= 1 << i;
        }
    }
    mask
}

/// Bitmask trạng thái cài đặt từ RAM (0 syscall khi cache khớp `model_dir()`);
/// chỉ quét đĩa khi cache rỗng hoặc thư mục mô hình đổi.
#[cfg(not(target_os = "macos"))]
fn cached_install_mask() -> u8 {
    let dir = model_dir();
    let mut guard = install_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match &*guard {
        Some((cached_dir, mask)) if *cached_dir == dir => *mask,
        _ => {
            let mask = scan_install_mask(&dir);
            *guard = Some((dir, mask));
            mask
        }
    }
}

/// Làm mới cache trạng thái cài đặt (gọi sau tải/xoá mô hình). macOS no-op.
pub fn invalidate_install_cache() {
    #[cfg(not(target_os = "macos"))]
    {
        let mut guard = install_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = None;
    }
}

/// Kiểm tra một gói ngôn ngữ đã cài đủ detector+rec+dict đúng kích thước
/// kỳ vọng chưa. macOS luôn coi như đã cài (Apple Vision đa ngôn ngữ có sẵn).
pub fn is_pack_installed(pack: OcrLangPack) -> bool {
    #[cfg(target_os = "macos")]
    {
        let _ = pack;
        true
    }
    #[cfg(not(target_os = "macos"))]
    {
        let idx = OcrLangPack::ALL
            .iter()
            .position(|p| *p == pack)
            .unwrap_or(usize::MAX);
        idx != usize::MAX && cached_install_mask() & (1u8 << idx) != 0
    }
}

/// Mọi gói ngôn ngữ đã cài (thứ tự [`OcrLangPack::ALL`], ViLatin đứng đầu).
pub fn installed_packs() -> Vec<OcrLangPack> {
    OcrLangPack::ALL
        .into_iter()
        .filter(|p| is_pack_installed(*p))
        .collect()
}

/// Khả năng OCR hiện tại: macOS luôn sẵn sàng (Apple Vision 0 MB); các hệ
/// điều hành khác sẵn sàng khi bất kỳ gói ngôn ngữ nào đã cài (ưu tiên
/// ViLatin nếu có, không thì gói đầu tiên trong danh sách đã cài).
pub fn capability() -> OcrCapability {
    #[cfg(target_os = "macos")]
    {
        OcrCapability::Ready {
            engine_name: "Apple Vision",
            model_size_mb: 0,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let installed = installed_packs();
        if let Some(pack) = installed
            .iter()
            .find(|p| **p == OcrLangPack::ViLatin)
            .or_else(|| installed.first())
        {
            OcrCapability::Ready {
                engine_name: pack.engine_name(),
                // Tổng dung lượng tại máy gồm detector dùng chung (~5 MB).
                model_size_mb: pack.extra_size_mb() + 5,
            }
        } else {
            OcrCapability::NeedsModelDownload {
                size_mb: OcrLangPack::ViLatin.download_size_mb(),
            }
        }
    }
}

/// Giải phóng mọi session ONNX đã nạp trong RAM (gọi sau khi tải/xoá mô hình
/// để lần OCR tiếp theo nạp lại mô hình mới).
pub fn clear_runtime_cache() {
    invalidate_install_cache();
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(mut g) = runtime_cache().lock() {
            *g = OcrRuntimeCache::default();
        }
    }
}

/// Tải bộ mô hình PP-OCRv5 tuần tự qua HTTPS, streaming + SHA-256,
/// atomic rename. Trên macOS trả `Ok(())` ngay (không cần tải gì).
/// API cũ: tương đương tải gói Tiếng Việt (ViLatin).
pub async fn download_models<F>(on_progress: F) -> Result<(), String>
where
    F: Fn(OcrDownloadProgress) + Send + Sync + 'static,
{
    download_pack(OcrLangPack::ViLatin, on_progress).await
}

/// Tải một gói ngôn ngữ: detector dùng chung + rec + dict của gói (bỏ qua
/// ngay tệp đã khớp SHA-256), gắn `pack: Some(pack)` vào tiến độ, xong gọi
/// [`clear_runtime_cache`]. Trên macOS trả `Ok(())` ngay.
pub async fn download_pack<F>(pack: OcrLangPack, on_progress: F) -> Result<(), String>
where
    F: Fn(OcrDownloadProgress) + Send + Sync + 'static,
{
    #[cfg(target_os = "macos")]
    {
        let _ = pack;
        let _ = &on_progress;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        download_pack_onnx(pack, on_progress).await
    }
}

#[cfg(not(target_os = "macos"))]
async fn download_pack_onnx<F>(pack: OcrLangPack, on_progress: F) -> Result<(), String>
where
    F: Fn(OcrDownloadProgress) + Send + Sync + 'static,
{
    use std::time::Duration;

    let dir = model_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Không tạo được thư mục mô hình: {e}"))?;

    let client = reqwest::Client::builder()
        .user_agent("zalux-r/ocr-models")
        .timeout(Duration::from_secs(300))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Không khởi tạo được HTTP client: {e}"))?;

    let files: [&ModelFile; 3] = [det_model_file(), rec_model_file(pack), dict_model_file(pack)];
    let total_files = files.len() as u8;
    let grand_total: u64 = files.iter().map(|f| f.size_bytes).sum();
    let mut completed_before: u64 = 0;
    for (idx, file) in files.iter().enumerate() {
        let file_index = (idx + 1) as u8;
        let dest = dir.join(file.name);
        let base = completed_before;
        let emit = |downloaded: u64, _file_total: u64| {
            let overall = base.saturating_add(downloaded.min(file.size_bytes));
            on_progress(OcrDownloadProgress {
                file_index,
                file_total: total_files,
                file_name: file.name.to_string(),
                downloaded_bytes: overall.min(grand_total),
                total_bytes: grand_total,
                failed: None,
                pack: Some(pack),
            });
        };

        // Đã có sẵn và khớp SHA-256 -> bỏ qua nhanh.
        if dest.is_file() && file_has_expected_sha256(&dest, file.sha256) {
            emit(file.size_bytes, file.size_bytes);
            completed_before = completed_before.saturating_add(file.size_bytes);
            continue;
        }

        let tmp = dir.join(format!("{}.tmp", file.name));
        let mut last_error: Option<String> = None;
        let mut done = false;
        for url in file.urls {
            if !url.starts_with("https://") {
                last_error = Some(format!("URL không hợp lệ (chỉ cho phép https): {url}"));
                continue;
            }
            match download_one(&client, url, &tmp, file, &emit).await {
                Ok(()) => {
                    // Atomic rename (Windows: gỡ đích cũ trước nếu rename lỗi).
                    let renamed = std::fs::rename(&tmp, &dest).or_else(|_| {
                        let _ = std::fs::remove_file(&dest);
                        std::fs::rename(&tmp, &dest)
                    });
                    match renamed {
                        Ok(()) => {
                            done = true;
                            break;
                        }
                        Err(e) => {
                            let _ = std::fs::remove_file(&tmp);
                            last_error = Some(format!("Không lưu được mô hình {}: {e}", file.name));
                        }
                    }
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    last_error = Some(e);
                }
            }
        }
        if !done {
            return Err(last_error.unwrap_or_else(|| {
                format!("Không tải được tệp mô hình {}", file.name)
            }));
        }
        emit(file.size_bytes, file.size_bytes);
        completed_before = completed_before.saturating_add(file.size_bytes);
    }

    clear_runtime_cache();
    invalidate_install_cache();
    Ok(())
}

#[cfg(not(target_os = "macos"))]
async fn download_one<F>(
    client: &reqwest::Client,
    url: &str,
    tmp: &std::path::Path,
    file: &ModelFile,
    emit: &F,
) -> Result<(), String>
where
    F: Fn(u64, u64),
{
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Tải {} thất bại: {e}", file.name))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Tải {} thất bại (HTTP {})",
            file.name,
            resp.status().as_u16()
        ));
    }
    let total = resp.content_length().unwrap_or(file.size_bytes);
    let mut out =
        std::fs::File::create(tmp).map_err(|e| format!("Không tạo được tệp tạm: {e}"))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit: u64 = 0;
    emit(0, total);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Lỗi trong khi tải {}: {e}", file.name))?
    {
        out.write_all(&chunk)
            .map_err(|e| format!("Lỗi ghi tệp mô hình: {e}"))?;
        hasher.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        // Throttle ~64KB để không spam UI.
        if downloaded.saturating_sub(last_emit) >= 65_536 {
            emit(downloaded, total);
            last_emit = downloaded;
        }
    }
    out.flush()
        .map_err(|e| format!("Lỗi hoàn tất ghi tệp mô hình: {e}"))?;
    drop(out);
    emit(downloaded, total.max(downloaded));

    let digest = hasher.finalize();
    let mut actual_hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut actual_hex, "{b:02x}");
    }
    if !actual_hex.eq_ignore_ascii_case(file.sha256.trim()) {
        return Err(format!(
            "Tệp {} không khớp mã xác thực SHA-256 — đã huỷ bản tải này",
            file.name
        ));
    }
    Ok(())
}

/// Xoá riêng rec+dict của một gói (và tệp `.tmp` còn sót); nếu không còn
/// gói nào đã cài thì xoá luôn detector dùng chung. Giải phóng cache RAM.
pub fn delete_pack(pack: OcrLangPack) -> Result<(), String> {
    clear_runtime_cache();
    let dir = model_dir();
    for file in [rec_model_file(pack), dict_model_file(pack)] {
        let _ = std::fs::remove_file(dir.join(file.name));
        let _ = std::fs::remove_file(dir.join(format!("{}.tmp", file.name)));
    }
    invalidate_install_cache();
    if installed_packs().is_empty() {
        let det = det_model_file();
        let _ = std::fs::remove_file(dir.join(det.name));
        let _ = std::fs::remove_file(dir.join(format!("{}.tmp", det.name)));
        invalidate_install_cache();
    }
    Ok(())
}

/// Xoá toàn bộ mô hình mọi gói + detector (API cũ), giải phóng cache RAM.
pub fn delete_models() -> Result<(), String> {
    clear_runtime_cache();
    let dir = model_dir();
    for file in all_model_files() {
        let _ = std::fs::remove_file(dir.join(file.name));
        let _ = std::fs::remove_file(dir.join(format!("{}.tmp", file.name)));
    }
    invalidate_install_cache();
    Ok(())
}

/// Phát hiện nhanh ảnh có chữ hay không. Chạy trên `spawn_blocking`
/// (không chặn UI); Linux/Windows chưa có mô hình trả `Ok(false)`
/// (không tự tải ngầm).
pub async fn detect_has_text(rgba: image::RgbaImage) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || -> Result<bool, String> {
        #[cfg(target_os = "macos")]
        {
            let lines = recognize_macos(&rgba, false)?;
            Ok(lines
                .iter()
                .any(|l| !l.text.trim().is_empty() && l.confidence >= 0.35))
        }
        #[cfg(not(target_os = "macos"))]
        {
            if !matches!(capability(), OcrCapability::Ready { .. }) {
                return Ok(false);
            }
            let boxes = det_run(&rgba, 640, 0.55)?;
            Ok(!boxes.is_empty())
        }
    })
    .await
    .map_err(|e| format!("Tác vụ phát hiện chữ bị gián đoạn: {e}"))?
}

/// Nhận diện đầy đủ một ảnh RGBA. Chạy hoàn toàn trên `spawn_blocking`.
/// API cũ: tương đương [`recognize_rgba_with_lang`] với [`OcrLangChoice::Auto`].
pub async fn recognize_rgba(rgba: image::RgbaImage) -> Result<OcrResult, String> {
    recognize_rgba_with_lang(rgba, OcrLangChoice::Auto).await
}

/// Nhận diện đầy đủ một ảnh RGBA theo lựa chọn ngôn ngữ. Chạy hoàn toàn
/// trên `spawn_blocking` để không chặn luồng UI.
pub async fn recognize_rgba_with_lang(
    rgba: image::RgbaImage,
    choice: OcrLangChoice,
) -> Result<OcrResult, String> {
    tokio::task::spawn_blocking(move || -> Result<OcrResult, String> {
        let started = Instant::now();
        #[cfg(target_os = "macos")]
        {
            let mut lines = recognize_macos_with_lang(&rgba, true, choice)?;
            let full_text = sort_and_join_ocr_lines(&mut lines);
            Ok(OcrResult {
                lines,
                full_text,
                engine_name: "Apple Vision",
                elapsed_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
                low_confidence_hint: false,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            recognize_onnx_with_lang(&rgba, started, choice)
        }
    })
    .await
    .map_err(|e| format!("Tác vụ nhận diện chữ bị gián đoạn: {e}"))?
}

// ---------------------------------------------------------------------------
// Hàm thuần dùng chung (unit-testable trên MỌI OS)
// ---------------------------------------------------------------------------

/// Quy ước dictionary PP-OCR: `["<blank>"] + lines + [" "]`.
pub fn parse_vi_dict(content: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(content.lines().count() + 2);
    out.push("<blank>".to_string());
    out.extend(content.lines().map(ToString::to_string));
    out.push(" ".to_string());
    out
}

/// Đọc `character_dict:` từ `inference.yml` của Paddle bằng parser thuần
/// Rust (không thêm crate YAML): mọi dòng tiếp theo bắt đầu bằng `"  - "`
/// (dừng ngay khi gặp dòng không bắt đầu như vậy); entry bọc nháy đơn thì
/// bỏ nháy và gấp `''` thành `'`. Bọc `"<blank>"` đầu và `" "` cuối giống
/// [`parse_vi_dict`] để khớp output dimension `C` của ONNX.
pub fn parse_paddle_yml_dict(content: &str) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    let mut lines = content.lines();
    let mut in_dict = false;
    for line in lines.by_ref() {
        if line.trim().contains("character_dict:") {
            in_dict = true;
            break;
        }
    }
    if in_dict {
        for line in lines {
            if !line.starts_with("  - ") {
                break;
            }
            let v = &line[4..];
            if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
                entries.push(v[1..v.len() - 1].replace("''", "'"));
            } else {
                entries.push(v.to_string());
            }
        }
    }
    let mut out = Vec::with_capacity(entries.len() + 2);
    out.push("<blank>".to_string());
    out.extend(entries);
    out.push(" ".to_string());
    out
}

/// Giải mã CTC tham lam: argmax từng bước, bỏ lặp liên tiếp và `<blank>` (0).
/// Trả về `(text, confidence)` với confidence là trung bình của các ký tự đã giữ.
pub fn ctc_greedy_decode(
    probs: &[f32],
    steps: usize,
    classes: usize,
    chars: &[String],
) -> (String, f32) {
    if steps == 0 || classes == 0 {
        return (String::new(), 0.0);
    }
    let max_steps = (probs.len() / classes).min(steps);
    let mut text = String::new();
    let mut conf_sum: f32 = 0.0;
    let mut conf_count: u32 = 0;
    let mut prev: Option<usize> = None;
    for t in 0..max_steps {
        let row = &probs[t * classes..(t + 1) * classes];
        let mut best_idx = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        for (i, &v) in row.iter().enumerate() {
            if v > best_val {
                best_val = v;
                best_idx = i;
            }
        }
        if best_idx != 0 && Some(best_idx) != prev {
            if let Some(ch) = chars.get(best_idx) {
                text.push_str(ch);
                conf_sum += best_val.clamp(0.0, 1.0);
                conf_count += 1;
            }
        }
        prev = Some(best_idx);
    }
    let confidence = if conf_count > 0 {
        conf_sum / conf_count as f32
    } else {
        0.0
    };
    (text, confidence)
}

/// Hậu xử lý DB thuần Rust: nhị phân hoá `prob > thresh` trên vùng hợp lệ
/// `[0..valid_h, 0..valid_w]` (bản đồ có stride `stride_w`), tìm thành phần
/// liên thông 8-láng giềng, lọc bằng điểm trung bình `box_thresh`, rồi mở
/// rộng biên (unclip) và chia `scale` để quy về pixel ảnh gốc.
/// Trả về các hộp `(x0, y0, x1, y1)` theo pixel ảnh gốc, đã sắp xếp.
pub fn db_extract_boxes(
    prob: &[f32],
    stride_w: usize,
    valid_w: usize,
    valid_h: usize,
    scale: f32,
    thresh: f32,
    box_thresh: f32,
) -> Vec<(f32, f32, f32, f32)> {
    let stride_w = stride_w.max(valid_w).max(1);
    let valid_w = valid_w.min(stride_w);
    if valid_w == 0 || valid_h == 0 || prob.is_empty() {
        return Vec::new();
    }
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let idx = |x: usize, y: usize| y * stride_w + x;
    let mut visited = vec![false; valid_h * stride_w];
    let mut boxes: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();

    for y in 0..valid_h {
        for x in 0..valid_w {
            let start = idx(x, y);
            if visited[start] || prob.get(start).copied().unwrap_or(0.0) <= thresh {
                continue;
            }
            // BFS/DFS thành phần liên thông 8-láng giềng.
            stack.clear();
            stack.push((x, y));
            visited[start] = true;
            let (mut min_x, mut min_y) = (x, y);
            let (mut max_x, mut max_y) = (x, y);
            while let Some((cx, cy)) = stack.pop() {
                min_x = min_x.min(cx);
                min_y = min_y.min(cy);
                max_x = max_x.max(cx);
                max_y = max_y.max(cy);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as i32 + dx;
                        let ny = cy as i32 + dy;
                        if nx < 0 || ny < 0 {
                            continue;
                        }
                        let (nx, ny) = (nx as usize, ny as usize);
                        if nx >= valid_w || ny >= valid_h {
                            continue;
                        }
                        let ni = idx(nx, ny);
                        if !visited[ni] && prob.get(ni).copied().unwrap_or(0.0) > thresh {
                            visited[ni] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            let w = (max_x - min_x + 1) as f32;
            let h = (max_y - min_y + 1) as f32;
            if w < 3.0 || h < 3.0 {
                continue;
            }
            // Điểm trung bình trên toàn vùng hộp.
            let (mut sum, mut count) = (0f32, 0u32);
            for yy in min_y..=max_y {
                for xx in min_x..=max_x {
                    if let Some(&p) = prob.get(idx(xx, yy)) {
                        sum += p;
                        count += 1;
                    }
                }
            }
            let mean = if count > 0 { sum / count as f32 } else { 0.0 };
            if mean < box_thresh {
                continue;
            }
            // Mở rộng biên DB: d = (w*h*1.5) / (2*(w+h)), kẹp [1, 24].
            let d = ((w * h * 1.5) / (2.0 * (w + h))).clamp(1.0, 24.0);
            let x0 = (min_x as f32 - d).clamp(0.0, valid_w as f32) / scale;
            let y0 = (min_y as f32 - d).clamp(0.0, valid_h as f32) / scale;
            let x1 = (max_x as f32 + 1.0 + d).clamp(0.0, valid_w as f32) / scale;
            let y1 = (max_y as f32 + 1.0 + d).clamp(0.0, valid_h as f32) / scale;
            if x1 > x0 && y1 > y0 {
                boxes.push((x0, y0, x1, y1));
            }
        }
    }
    boxes.sort_by(|a, b| {
        a.1.partial_cmp(&b.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
    });
    boxes
}

fn same_row(a: &OcrLine, b: &OcrLine) -> bool {
    let (_, ay, _, ah) = a.bbox_norm;
    let (_, by, _, bh) = b.bbox_norm;
    let overlap_top = ay.max(by);
    let overlap_bot = (ay + ah).min(by + bh);
    let overlap = (overlap_bot - overlap_top).max(0.0);
    let min_h = ah.min(bh);
    // Giao nhau dọc > 50% chiều cao nhỏ hơn, hoặc tâm lệch < 50% chiều cao trung bình.
    if min_h > 0.0 && overlap > 0.5 * min_h {
        return true;
    }
    let ca = ay + ah / 2.0;
    let cb = by + bh / 2.0;
    (ca - cb).abs() < 0.5 * ((ah + bh) / 2.0).max(0.001)
}

/// Sắp xếp dòng trên→dưới, trái→phải trong cùng hàng; ghép `full_text`
/// (cùng hàng bằng `" "`, khác hàng bằng `"\n"`). Trả về `full_text`.
pub fn sort_and_join_ocr_lines(lines: &mut Vec<OcrLine>) -> String {
    lines.sort_by(|a, b| {
        a.bbox_norm
            .1
            .partial_cmp(&b.bbox_norm.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.bbox_norm.0.partial_cmp(&b.bbox_norm.0).unwrap_or(std::cmp::Ordering::Equal))
    });
    // Gom hàng ngang theo dòng đại diện đầu tiên của hàng.
    let mut rows: Vec<Vec<OcrLine>> = Vec::new();
    let sorted = std::mem::take(lines);
    for line in sorted {
        if let Some(row) = rows.iter_mut().find(|r| r.first().is_some_and(|f| same_row(f, &line))) {
            row.push(line);
        } else {
            rows.push(vec![line]);
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| {
            a.bbox_norm.0.partial_cmp(&b.bbox_norm.0).unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    rows.sort_by(|a, b| {
        let ya = a.first().map(|l| l.bbox_norm.1).unwrap_or(0.0);
        let yb = b.first().map(|l| l.bbox_norm.1).unwrap_or(0.0);
        ya.partial_cmp(&yb).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut full = String::new();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            full.push('\n');
        }
        full.push_str(
            &row.iter()
                .map(|l| l.text.trim())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        );
        lines.extend(row.iter().cloned());
    }
    full
}

/// Chuyển rect Vision (gốc dưới-trái) sang gốc trên-trái + kẹp `[0, 1]`.
#[allow(dead_code)]
pub fn vision_rect_to_top_left(x: f64, y: f64, w: f64, h: f64) -> (f32, f32, f32, f32) {
    let x = x.clamp(0.0, 1.0) as f32;
    let y_top = (1.0 - (y + h)).clamp(0.0, 1.0) as f32;
    let w = w.clamp(0.0, 1.0) as f32;
    let h = h.clamp(0.0, 1.0) as f32;
    (x, y_top, w, h)
}

// ---------------------------------------------------------------------------
// macOS: Apple Vision
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn recognize_macos(rgba: &image::RgbaImage, accurate: bool) -> Result<Vec<OcrLine>, String> {
    recognize_macos_with_lang(rgba, accurate, OcrLangChoice::Auto)
}

#[cfg(target_os = "macos")]
fn recognize_macos_with_lang(
    rgba: &image::RgbaImage,
    accurate: bool,
    choice: OcrLangChoice,
) -> Result<Vec<OcrLine>, String> {
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, NSObjectProtocol as _};
    use objc2::AnyThread as _;
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
    use objc2_vision::{
        VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
        VNRequestTextRecognitionLevel,
    };

    autoreleasepool(|_| {
        let mut png: Vec<u8> = Vec::new();
        rgba.write_to(
            &mut std::io::Cursor::new(&mut png),
            image::ImageFormat::Png,
        )
        .map_err(|e| format!("Không mã hoá được ảnh cho Vision: {e}"))?;
        let data = NSData::with_bytes(&png);
        let options = NSDictionary::<VNImageOption, AnyObject>::new();
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &options,
        );

        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(if accurate {
            VNRequestTextRecognitionLevel::Accurate
        } else {
            VNRequestTextRecognitionLevel::Fast
        });
        if accurate {
            request.setUsesLanguageCorrection(true);
            // Chỉ dùng các method đã kiểm chứng sẵn trong file này:
            // setUsesLanguageCorrection / setRecognitionLanguages /
            // NSArray::from_retained_slice / NSString::from_str.
            let codes: &[&str] = match choice {
                OcrLangChoice::Auto => &[
                    "vi-VN", "en-US", "zh-Hans", "zh-Hant", "ja-JP", "ko-KR", "ru-RU",
                    "th-TH", "fr-FR", "de-DE", "es-ES",
                ],
                OcrLangChoice::Pack(OcrLangPack::ViLatin) => &["vi-VN", "en-US"],
                OcrLangChoice::Pack(OcrLangPack::CjkJa) => {
                    &["zh-Hans", "zh-Hant", "ja-JP", "en-US"]
                }
                OcrLangChoice::Pack(OcrLangPack::Korean) => &["ko-KR", "en-US"],
                OcrLangChoice::Pack(OcrLangPack::Cyrillic) => &["ru-RU", "uk-UA", "en-US"],
                OcrLangChoice::Pack(OcrLangPack::Thai) => &["th-TH", "en-US"],
            };
            let lang_strs: Vec<_> = codes.iter().map(|c| NSString::from_str(c)).collect();
            let langs = NSArray::from_retained_slice(&lang_strs);
            request.setRecognitionLanguages(&langs);
            if choice == OcrLangChoice::Auto
                && request.respondsToSelector(objc2::sel!(setAutomaticallyDetectsLanguage:))
            {
                request.setAutomaticallyDetectsLanguage(true);
            }
        }

        let req_super: Retained<VNRequest> =
            Retained::into_super(Retained::into_super(request.clone()));
        let requests = NSArray::from_retained_slice(&[req_super]);
        handler
            .performRequests_error(&requests)
            .map_err(|e| format!("Apple Vision thất bại: {e}"))?;

        let mut lines = Vec::new();
        if let Some(results) = request.results() {
            for idx in 0..results.count() {
                let obs = results.objectAtIndex(idx);
                let Some(candidate) = obs.topCandidates(1).firstObject() else {
                    continue;
                };
                let text = candidate.string().to_string();
                if text.trim().is_empty() {
                    continue;
                }
                // SAFETY: Vision trả boundingBox hợp lệ cho observation đã hoàn tất.
                let rect = unsafe { obs.boundingBox() };
                let bbox = vision_rect_to_top_left(
                    rect.origin.x,
                    rect.origin.y,
                    rect.size.width,
                    rect.size.height,
                );
                let confidence = candidate.confidence();
                lines.push(OcrLine {
                    text,
                    bbox_norm: bbox,
                    confidence,
                });
            }
        }
        Ok(lines)
    })
}

// ---------------------------------------------------------------------------
// Linux/Windows: PP-OCRv5 Mobile bằng tract-onnx
// ---------------------------------------------------------------------------

#[cfg(not(target_os = "macos"))]
fn load_static_onnx(
    path: &std::path::Path,
    shape: &[usize],
) -> Result<std::sync::Arc<tract_onnx::prelude::TypedRunnableModel>, String> {
    use tract_onnx::prelude::*;
    let onnx = tract_onnx::onnx();
    let mut proto = onnx
        .proto_model_for_path(path)
        .map_err(|e| format!("đọc ONNX {}: {e}", path.display()))?;
    // BẮT BUỘC xoá value_info symbolic do PaddlePaddle xuất ra để
    // tract suy luận concrete shape sạch qua node Resize/Conv.
    if let Some(g) = proto.graph.as_mut() {
        g.value_info.clear();
    }
    onnx.with_ignore_output_shapes(true)
        .model_for_proto_model(&proto)
        .map_err(|e| format!("parse ONNX {}: {e}", path.display()))?
        .with_input_fact(0, f32::fact(shape).into())
        .map_err(|e| format!("input fact {}: {e}", path.display()))?
        .into_optimized()
        .map_err(|e| format!("tối ưu ONNX {}: {e}", path.display()))?
        .into_runnable()
        .map_err(|e| format!("biên dịch ONNX {}: {e}", path.display()))
}

#[cfg(not(target_os = "macos"))]
const OCR_REC_CACHE_CAP: usize = 3;
#[cfg(not(target_os = "macos"))]
const OCR_IDLE_UNLOAD_SECS: u64 = 45;

#[cfg(not(target_os = "macos"))]
static OCR_USE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(not(target_os = "macos"))]
static OCR_LAST_USE_SECS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(not(target_os = "macos"))]
static OCR_REAPER_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(not(target_os = "macos"))]
fn ocr_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Đánh dấu vừa dùng OCR và dựng tối đa 1 reaper task ngủ tới mốc
/// `last_use + OCR_IDLE_UNLOAD_SECS`; quá hạn mà không có lần dùng mới thì
/// xả `clear_runtime_cache()` + purge allocator ở nền rồi thoát hoàn toàn
/// (không thread/task thường trực khi rảnh).
#[cfg(not(target_os = "macos"))]
fn note_ocr_used() {
    use std::sync::atomic::Ordering;
    OCR_USE_GEN.fetch_add(1, Ordering::AcqRel);
    OCR_LAST_USE_SECS.store(ocr_now_secs(), Ordering::Release);
    if OCR_REAPER_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    crate::app::spawn_bg(ocr_reaper_run());
}

#[cfg(not(target_os = "macos"))]
async fn ocr_reaper_run() {
    use std::sync::atomic::Ordering;
    'round: loop {
        loop {
            let gen = OCR_USE_GEN.load(Ordering::Acquire);
            let last = OCR_LAST_USE_SECS.load(Ordering::Acquire);
            let now = ocr_now_secs();
            let deadline = last.saturating_add(OCR_IDLE_UNLOAD_SECS);
            if now < deadline {
                tokio::time::sleep(std::time::Duration::from_secs(deadline - now)).await;
                if OCR_USE_GEN.load(Ordering::Acquire) != gen {
                    continue;
                }
            }
            break;
        }
        let _ = tokio::task::spawn_blocking(|| {
            clear_runtime_cache();
            crate::app::media_cache::purge_allocator_memory();
        })
        .await;
        OCR_REAPER_RUNNING.store(false, Ordering::Release);
        // Đánh thức lỡ ngay sau khi hạ cờ: vẫn còn hạn dùng thì dựng lại reaper.
        let fresh = ocr_now_secs()
            < OCR_LAST_USE_SECS
                .load(Ordering::Acquire)
                .saturating_add(OCR_IDLE_UNLOAD_SECS);
        if fresh
            && OCR_REAPER_RUNNING
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            continue 'round;
        }
        break;
    }
}

/// Đẩy khóa rec thành mục dùng gần nhất; trả khóa bị đuổi khi vượt trần.
#[cfg(not(target_os = "macos"))]
fn rec_lru_push(
    order: &mut Vec<(OcrLangPack, usize)>,
    key: (OcrLangPack, usize),
    cap: usize,
) -> Option<(OcrLangPack, usize)> {
    if let Some(pos) = order.iter().position(|k| *k == key) {
        order.remove(pos);
    }
    order.push(key);
    if order.len() > cap {
        Some(order.remove(0))
    } else {
        None
    }
}

/// Khi dùng detector `size`, detector kích thước còn lại phải bị giải phóng
/// (chỉ giữ 1 detector gần nhất): trả `(clear_640, clear_960)`.
#[cfg(not(target_os = "macos"))]
fn det_evict_other(size: usize) -> (bool, bool) {
    if size <= 640 {
        (false, true)
    } else {
        (true, false)
    }
}

#[cfg(not(target_os = "macos"))]
#[derive(Default)]
struct OcrRuntimeCache {
    det_640: Option<std::sync::Arc<tract_onnx::prelude::TypedRunnableModel>>,
    det_960: Option<std::sync::Arc<tract_onnx::prelude::TypedRunnableModel>>,
    /// Rec model theo (gói, bề ngang bucket) — tối đa vài gói trong RAM.
    rec_models: std::collections::HashMap<
        (OcrLangPack, usize),
        std::sync::Arc<tract_onnx::prelude::TypedRunnableModel>,
    >,
    /// Thứ tự dùng gần nhất của `rec_models` (cuối = mới nhất), trần `OCR_REC_CACHE_CAP`.
    rec_lru_order: Vec<(OcrLangPack, usize)>,
    /// Character dict đã parse theo gói.
    chars_by_pack: std::collections::HashMap<OcrLangPack, Vec<String>>,
}

#[cfg(not(target_os = "macos"))]
fn runtime_cache() -> &'static std::sync::Mutex<OcrRuntimeCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<OcrRuntimeCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(OcrRuntimeCache::default()))
}

#[cfg(not(target_os = "macos"))]
fn det_model(size: usize) -> Result<std::sync::Arc<tract_onnx::prelude::TypedRunnableModel>, String> {
    note_ocr_used();
    let mut g = runtime_cache()
        .lock()
        .map_err(|e| format!("Khoá cache OCR bị lỗi: {e}"))?;
    // Chỉ giữ 1 detector gần nhất: nạp/dùng 960 thì thả 640 và ngược lại.
    let (clear_640, clear_960) = det_evict_other(size);
    if clear_640 {
        g.det_640 = None;
    }
    if clear_960 {
        g.det_960 = None;
    }
    let slot = if size <= 640 {
        &mut g.det_640
    } else {
        &mut g.det_960
    };
    if let Some(m) = slot.as_ref() {
        return Ok(std::sync::Arc::clone(m));
    }
    let path = model_dir().join(DET_FILE);
    let model = load_static_onnx(&path, &[1, 3, size, size])?;
    *slot = Some(std::sync::Arc::clone(&model));
    Ok(model)
}

#[cfg(not(target_os = "macos"))]
fn rec_model(
    pack: OcrLangPack,
    bucket_w: usize,
) -> Result<std::sync::Arc<tract_onnx::prelude::TypedRunnableModel>, String> {
    note_ocr_used();
    let mut g = runtime_cache()
        .lock()
        .map_err(|e| format!("Khoá cache OCR bị lỗi: {e}"))?;
    let key = (pack, bucket_w);
    if let Some(m) = g.rec_models.get(&key) {
        let m = std::sync::Arc::clone(m);
        if let Some(evicted) = rec_lru_push(&mut g.rec_lru_order, key, OCR_REC_CACHE_CAP) {
            g.rec_models.remove(&evicted);
        }
        return Ok(m);
    }
    let path = model_dir().join(rec_model_file(pack).name);
    let model = load_static_onnx(&path, &[1, 3, 48, bucket_w])?;
    g.rec_models
        .insert(key, std::sync::Arc::clone(&model));
    if let Some(evicted) = rec_lru_push(&mut g.rec_lru_order, key, OCR_REC_CACHE_CAP) {
        g.rec_models.remove(&evicted);
    }
    Ok(model)
}

#[cfg(not(target_os = "macos"))]
fn ocr_chars(pack: OcrLangPack) -> Result<Vec<String>, String> {
    let mut g = runtime_cache()
        .lock()
        .map_err(|e| format!("Khoá cache OCR bị lỗi: {e}"))?;
    if let Some(chars) = g.chars_by_pack.get(&pack) {
        return Ok(chars.clone());
    }
    let path = model_dir().join(dict_model_file(pack).name);
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("Không đọc được {}: {e}", path.display()))?;
    let chars = if pack == OcrLangPack::ViLatin {
        parse_vi_dict(&content)
    } else {
        parse_paddle_yml_dict(&content)
    };
    g.chars_by_pack.insert(pack, chars.clone());
    Ok(chars)
}

/// Tiền xử lý Detector: letterbox cạnh dài về `size`, BGR + chuẩn hoá
/// ImageNet, vùng pad phải/dưới = 0.0. Trả về `(data, valid_w, valid_h, scale)`.
#[cfg(not(target_os = "macos"))]
fn det_preprocess(
    rgba: &image::RgbaImage,
    size: usize,
) -> (Vec<f32>, usize, usize, f32) {
    let (w, h) = (rgba.width().max(1) as f32, rgba.height().max(1) as f32);
    let scale = size as f32 / w.max(h);
    let nw = ((w * scale).round() as usize).clamp(1, size);
    let nh = ((h * scale).round() as usize).clamp(1, size);
    let resized = image::imageops::resize(rgba, nw as u32, nh as u32, image::imageops::FilterType::Triangle);
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406]; // R, G, B
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    let plane = size * size;
    let mut data = vec![0.0f32; 3 * plane];
    for y in 0..nh {
        for x in 0..nw {
            let [r, gch, b, _] = resized.get_pixel(x as u32, y as u32).0;
            let rgb = [r, gch, b];
            // Kênh BGR: c0=B(mean .485/.229), c1=G(.456/.224), c2=R(.406/.225)
            let vals = [
                (rgb[2] as f32 / 255.0 - MEAN[0]) / STD[0],
                (rgb[1] as f32 / 255.0 - MEAN[1]) / STD[1],
                (rgb[0] as f32 / 255.0 - MEAN[2]) / STD[2],
            ];
            for (c, v) in vals.iter().enumerate() {
                data[c * plane + y * size + x] = *v;
            }
        }
    }
    (data, nw, nh, scale)
}

/// Chạy pass Detector, trả hộp pixel gốc `(x0, y0, x1, y1)`.
#[cfg(not(target_os = "macos"))]
fn det_run(
    rgba: &image::RgbaImage,
    size: usize,
    box_thresh: f32,
) -> Result<Vec<(f32, f32, f32, f32)>, String> {
    use tract_onnx::prelude::*;
    let model = det_model(size)?;
    let (data, valid_w, valid_h, scale) = det_preprocess(rgba, size);
    let input = tract_onnx::prelude::Tensor::from_shape(&[1, 3, size, size], &data)
        .map_err(|e| format!("Đóng gói tensor detector: {e}"))?;
    let outputs = model
        .run(tvec![input.into_tvalue()])
        .map_err(|e| format!("Chạy detector OCR: {e}"))?;
    let out = outputs
        .first()
        .ok_or_else(|| "Detector OCR không trả kết quả".to_string())?;
    let view = out
        .try_as_plain_ram()
        .map_err(|e| format!("Đọc kết quả detector: {e}"))?;
    let shape = view.shape().to_vec();
    let probs: &[f32] = view
        .as_slice::<f32>()
        .map_err(|e| format!("Đọc kết quả detector: {e}"))?;
    let (stride_w, map_h) = if shape.len() >= 4 {
        (shape[3], shape[2])
    } else {
        (size, size)
    };
    Ok(db_extract_boxes(
        probs,
        stride_w,
        valid_w.min(stride_w),
        valid_h.min(map_h),
        scale,
        0.30,
        box_thresh,
    ))
}

/// Sắp xếp hộp pixel trên→dưới, trái→phải trong cùng hàng (giao dọc > 50%).
#[cfg(not(target_os = "macos"))]
fn sort_pixel_boxes(boxes: &mut Vec<(f32, f32, f32, f32)>) {
    boxes.sort_by(|a, b| {
        a.1.partial_cmp(&b.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
    });
    let sorted = std::mem::take(boxes);
    let mut rows: Vec<Vec<(f32, f32, f32, f32)>> = Vec::new();
    for b in sorted {
        let same = rows.iter_mut().find(|r: &&mut Vec<(f32, f32, f32, f32)>| {
            let Some(f) = r.first() else { return false };
            let overlap = (f.3.min(b.3) - f.1.max(b.1)).max(0.0);
            let min_h = (f.3 - f.1).min(b.3 - b.1);
            (min_h > 0.0 && overlap > 0.5 * min_h) || (f.1 - b.1).abs() < 12.0
        });
        match same {
            Some(row) => row.push(b),
            None => rows.push(vec![b]),
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    }
    rows.sort_by(|a, b| {
        let ya = a.first().map(|x| x.1).unwrap_or(0.0);
        let yb = b.first().map(|x| x.1).unwrap_or(0.0);
        ya.partial_cmp(&yb).unwrap_or(std::cmp::Ordering::Equal)
    });
    for row in rows {
        boxes.extend(row);
    }
}

/// Nhận dạng một hộp văn bản bằng rec model + CTC. `None` nếu hộp rỗng/lỗi.
#[cfg(not(target_os = "macos"))]
fn recognize_box(
    rgba: &image::RgbaImage,
    bbox: (f32, f32, f32, f32),
    chars: &[String],
    pack: OcrLangPack,
) -> Option<(String, f32)> {
    use tract_onnx::prelude::*;
    let (img_w, img_h) = (rgba.width() as i32, rgba.height() as i32);
    let x0 = (bbox.0.round() as i32).clamp(0, img_w.saturating_sub(1));
    let y0 = (bbox.1.round() as i32).clamp(0, img_h.saturating_sub(1));
    let x1 = (bbox.2.round() as i32).clamp(x0 + 1, img_w);
    let y1 = (bbox.3.round() as i32).clamp(y0 + 1, img_h);
    let (bw, bh) = ((x1 - x0) as u32, (y1 - y0) as u32);
    if bw == 0 || bh == 0 {
        return None;
    }
    let crop = image::imageops::crop_imm(rgba, x0 as u32, y0 as u32, bw, bh).to_image();
    // Hộp dọc cao: xoay 90° ngược chiều kim đồng hồ (rotate270 trong image crate).
    let crop = if bh as f32 / bw.max(1) as f32 >= 1.5 {
        image::imageops::rotate270(&crop)
    } else {
        crop
    };
    let (cw, ch) = (crop.width().max(1), crop.height().max(1));
    let rw_raw = ((48.0 * cw as f32 / ch as f32).ceil() as u32).clamp(1, 1280);
    let bucket_w: usize = [320usize, 640, 1280]
        .into_iter()
        .find(|&b| rw_raw as usize <= b)
        .unwrap_or(1280);
    let resized =
        image::imageops::resize(&crop, rw_raw, 48, image::imageops::FilterType::Triangle);
    let plane = 48 * bucket_w;
    let mut data = vec![0.0f32; 3 * plane];
    for y in 0..48usize {
        for x in 0..rw_raw as usize {
            let px = resized.get_pixel(x as u32, y as u32).0;
            // Kênh BGR, (ch/255 - 0.5) / 0.5; pad phải = 0.0.
            let vals = [
                (px[2] as f32 / 255.0 - 0.5) / 0.5,
                (px[1] as f32 / 255.0 - 0.5) / 0.5,
                (px[0] as f32 / 255.0 - 0.5) / 0.5,
            ];
            for (c, v) in vals.iter().enumerate() {
                data[c * plane + y * bucket_w + x] = *v;
            }
        }
    }
    let model = rec_model(pack, bucket_w).ok()?;
    let input = tract_onnx::prelude::Tensor::from_shape(&[1, 3, 48, bucket_w], &data).ok()?;
    let outputs = model.run(tvec![input.into_tvalue()]).ok()?;
    let out = outputs.first()?;
    let view = out.try_as_plain_ram().ok()?;
    let shape = view.shape().to_vec();
    let probs: &[f32] = view.as_slice::<f32>().ok()?;
    let (steps, classes) = if shape.len() >= 3 {
        (shape[1], shape[2])
    } else {
        return None;
    };
    Some(ctc_greedy_decode(probs, steps, classes, chars))
}

#[cfg(not(target_os = "macos"))]
fn recognize_boxes_with_pack(
    rgba: &image::RgbaImage,
    boxes: &[(f32, f32, f32, f32)],
    pack: OcrLangPack,
) -> Result<Vec<OcrLine>, String> {
    let chars = ocr_chars(pack)?;
    let (img_w, img_h) = (rgba.width().max(1) as f32, rgba.height().max(1) as f32);
    let mut lines: Vec<OcrLine> = Vec::new();
    for &bbox in boxes {
        let Some((text, confidence)) = recognize_box(rgba, bbox, &chars, pack) else {
            continue;
        };
        if text.trim().is_empty() || confidence < 0.45 {
            continue;
        }
        let (x0, y0, x1, y1) = bbox;
        lines.push(OcrLine {
            text: text.trim().to_string(),
            bbox_norm: (
                (x0 / img_w).clamp(0.0, 1.0),
                (y0 / img_h).clamp(0.0, 1.0),
                ((x1 - x0) / img_w).clamp(0.0, 1.0),
                ((y1 - y0) / img_h).clamp(0.0, 1.0),
            ),
            confidence,
        });
    }
    Ok(lines)
}

#[cfg(not(target_os = "macos"))]
fn ocr_lines_score(lines: &[OcrLine]) -> (f32, f32) {
    let score: f32 = lines.iter().map(|l| l.confidence).sum();
    let avg = if lines.is_empty() {
        0.0
    } else {
        score / lines.len() as f32
    };
    (score, avg)
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
fn recognize_onnx(rgba: &image::RgbaImage, started: Instant) -> Result<OcrResult, String> {
    recognize_onnx_with_lang(rgba, started, OcrLangChoice::Auto)
}

#[cfg(not(target_os = "macos"))]
fn recognize_onnx_with_lang(
    rgba: &image::RgbaImage,
    started: Instant,
    choice: OcrLangChoice,
) -> Result<OcrResult, String> {
    if !matches!(capability(), OcrCapability::Ready { .. }) {
        return Err("Chưa tải mô hình OCR — hãy tải trong Cài đặt > Chụp & OCR".to_string());
    }
    // Detector chạy ĐÚNG 1 LẦN cho mọi chế độ ngôn ngữ.
    let mut boxes = det_run(rgba, 960, 0.50)?;
    sort_pixel_boxes(&mut boxes);
    let box_count = boxes.len();
    let installed = installed_packs();

    let (pack, mut lines) = match choice {
        OcrLangChoice::Pack(p) => {
            if !is_pack_installed(p) {
                return Err(format!(
                    "Chưa tải gói ngôn ngữ {} — hãy tải trong Cài đặt > Chụp & OCR",
                    p.full_label(false)
                ));
            }
            (p, recognize_boxes_with_pack(rgba, &boxes, p)?)
        }
        OcrLangChoice::Auto => {
            let Some(first) = installed.first().copied() else {
                return Err(
                    "Chưa tải mô hình OCR — hãy tải trong Cài đặt > Chụp & OCR".to_string(),
                );
            };
            let mut best_pack = first;
            let mut best_lines = recognize_boxes_with_pack(rgba, &boxes, first)?;
            let (mut best_score, avg_conf) = ocr_lines_score(&best_lines);
            if installed.len() > 1
                && (best_lines.len() * 4 < box_count * 3 || avg_conf < 0.78)
            {
                for &other in installed.iter().skip(1) {
                    let other_lines = recognize_boxes_with_pack(rgba, &boxes, other)?;
                    let (score, _) = ocr_lines_score(&other_lines);
                    if score > best_score {
                        best_score = score;
                        best_pack = other;
                        best_lines = other_lines;
                    }
                }
            }
            (best_pack, best_lines)
        }
    };

    let (_, avg_conf) = ocr_lines_score(&lines);
    let low_confidence_hint = !boxes.is_empty()
        && (lines.is_empty() || avg_conf < 0.72 || lines.len() * 2 < box_count)
        && installed.len() < OcrLangPack::ALL.len();
    let full_text = sort_and_join_ocr_lines(&mut lines);
    Ok(OcrResult {
        lines,
        full_text,
        engine_name: pack.engine_name(),
        elapsed_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
        low_confidence_hint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_vi_dict_adds_blank_and_trailing_space() {
        let chars = parse_vi_dict("a\nă\nâ\n");
        assert_eq!(chars, vec!["<blank>", "a", "ă", "â", " "]);
        let empty = parse_vi_dict("");
        assert_eq!(empty, vec!["<blank>", " "]);
    }

    #[test]
    fn parse_paddle_yml_dict_unquotes_entries_and_stops_at_block_end() {
        // Header PostProcess:, entry thường, '!' bọc nháy đơn, '''' -> một
        // nháy đơn, '"' là ký tự nháy kép trong nháy đơn; dừng đúng khi
        // hết block "  - " (dòng use_space_char không còn tiền tố đó).
        let yml = "PostProcess:\n  character_dict:\n  - a\n  - '!'\n  - ''''\n  - '\"'\n  - b\n  use_space_char: true\n  - không-đọc\n";
        let chars = parse_paddle_yml_dict(yml);
        assert_eq!(chars, vec!["<blank>", "a", "!", "'", "\"", "b", " "]);
        // Không có character_dict -> chỉ <blank> + " ".
        assert_eq!(
            parse_paddle_yml_dict("Global:\n  use_space_char: true\n"),
            vec!["<blank>", " "]
        );
        assert_eq!(parse_paddle_yml_dict(""), vec!["<blank>", " "]);
    }

    #[test]
    fn all_lang_packs_manifest_has_https_valid_sha256_and_unique_names() {
        assert_eq!(OcrLangPack::ALL.len(), 5);
        let mut names: Vec<&str> = Vec::new();
        for f in all_model_files() {
            assert!(f.size_bytes > 0, "dung lượng 0 cho {}", f.name);
            assert!(is_valid_sha256_hex(f.sha256), "SHA-256 sai cho {}", f.name);
            assert!(!f.urls.is_empty());
            for url in f.urls {
                assert!(url.starts_with("https://"), "URL không https: {url}");
                assert!(
                    !url.contains("ocr-models-v1"),
                    "URL manifest không được chứa tag ocr-models-v1: {url}"
                );
            }
            names.push(f.name);
        }
        // Detector dùng chung + 5 gói x (rec + dict) = 11 tệp, tên không trùng.
        assert_eq!(names.len(), 11);
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "tên tệp trùng: {names:?}");
        // Kích thước exact đã kiểm chứng thực tế theo brief P3.
        assert_eq!(det_model_file().size_bytes, 4_826_518);
        assert_eq!(rec_model_file(OcrLangPack::CjkJa).size_bytes, 16_534_782);
        assert_eq!(dict_model_file(OcrLangPack::CjkJa).size_bytes, 148_345);
        assert_eq!(rec_model_file(OcrLangPack::Korean).size_bytes, 13_418_787);
        assert_eq!(dict_model_file(OcrLangPack::Korean).size_bytes, 96_039);
        assert_eq!(rec_model_file(OcrLangPack::Cyrillic).size_bytes, 8_048_799);
        assert_eq!(dict_model_file(OcrLangPack::Cyrillic).size_bytes, 6_991);
        assert_eq!(rec_model_file(OcrLangPack::Thai).size_bytes, 7_891_015);
        assert_eq!(dict_model_file(OcrLangPack::Thai).size_bytes, 4_667);
        // Nhãn gói theo đúng brief (vi/en).
        assert_eq!(OcrLangPack::ViLatin.short_label(false), "Việt·Anh");
        assert_eq!(OcrLangPack::CjkJa.short_label(true), "CJK·JP");
        assert_eq!(OcrLangPack::Korean.full_label(false), "Tiếng Hàn · Anh");
        assert_eq!(OcrLangPack::Thai.engine_name(), "PP-OCRv5 TH");
        assert_eq!(OcrLangPack::Cyrillic.code(), "cyr");
        assert_eq!(OcrLangPack::CjkJa.extra_size_mb(), 17);
    }

    #[test]
    fn ctc_greedy_decode_dedupes_repeats_drops_blank_and_preserves_vietnamese() {
        // classes: 0=<blank>, 1='x', 2='ế', 3=' '
        let chars: Vec<String> = vec![
            "<blank>".into(),
            "x".into(),
            "ế".into(),
            " ".into(),
        ];
        // steps: blank, x, x(lặp), ế, blank, ế(lặp sau blank -> giữ? lặp không liên tiếp sau blank được giữ)
        let row = |v: [f32; 4]| v;
        let probs: Vec<f32> = [
            row([0.9, 0.05, 0.03, 0.02]),
            row([0.1, 0.8, 0.05, 0.05]),
            row([0.1, 0.85, 0.03, 0.02]),
            row([0.05, 0.1, 0.8, 0.05]),
            row([0.9, 0.03, 0.04, 0.03]),
            row([0.05, 0.1, 0.75, 0.1]),
        ]
        .into_iter()
        .flatten()
        .collect();
        let (text, conf) = ctc_greedy_decode(&probs, 6, 4, &chars);
        assert_eq!(text, "xếế");
        assert!((0.7..=1.0).contains(&conf), "confidence={conf}");
        let (empty, c0) = ctc_greedy_decode(&probs, 0, 4, &chars);
        assert!(empty.is_empty() && c0 == 0.0);
    }

    #[test]
    fn db_extract_boxes_finds_connected_regions_and_filters_low_score() {
        // Bản đồ 12x12, stride 12, valid 12x12, scale 1.
        let (w, h) = (12usize, 12usize);
        let mut prob = vec![0.0f32; w * h];
        // Vùng mạnh 6x6 tại (1..7, 1..7) -> giữ.
        for y in 1..7 {
            for x in 1..7 {
                prob[y * w + x] = 0.9;
            }
        }
        // Vùng yếu 4x4 tại (8..12, 8..12) điểm 0.4 -> bị lọc bởi box_thresh 0.5.
        for y in 8..12 {
            for x in 8..12 {
                prob[y * w + x] = 0.4;
            }
        }
        // Nhiễu 1 điểm -> bị lọc bởi w/h < 3.
        prob[0] = 0.95;
        let boxes = db_extract_boxes(&prob, w, w, h, 1.0, 0.30, 0.50);
        assert_eq!(boxes.len(), 1, "boxes={boxes:?}");
        let (x0, y0, x1, y1) = boxes[0];
        assert!(x0 <= 1.0 && y0 <= 1.0 && x1 >= 6.0 && y1 >= 6.0, "boxes={boxes:?}");
        // scale=0.5 -> toạ độ gấp đôi.
        let scaled = db_extract_boxes(&prob, w, w, h, 0.5, 0.30, 0.50);
        assert_eq!(scaled.len(), 1);
        assert!(scaled[0].2 > x1);
    }

    #[test]
    fn sort_and_join_ocr_lines_orders_top_to_bottom_and_merges_same_row() {
        let line = |text: &str, x: f32, y: f32| OcrLine {
            text: text.to_string(),
            bbox_norm: (x, y, 0.2, 0.1),
            confidence: 0.9,
        };
        let mut lines = vec![
            line("dưới", 0.1, 0.6),
            line("phải", 0.5, 0.1),
            line("trái", 0.05, 0.12),
        ];
        let full = sort_and_join_ocr_lines(&mut lines);
        assert_eq!(full, "trái phải\ndưới");
        assert_eq!(lines[0].text, "trái");
        assert_eq!(lines[1].text, "phải");
        assert_eq!(lines[2].text, "dưới");
    }

    #[test]
    fn verify_sha256_bytes_accepts_match_and_rejects_tampered() {
        let data = b"zalux-ocr-model";
        let hex = sha256_hex(data);
        assert!(verify_sha256_bytes(data, &hex));
        assert!(verify_sha256_bytes(data, &hex.to_uppercase()));
        assert!(!verify_sha256_bytes(b"tampered", &hex));
        assert!(!verify_sha256_bytes(data, "xyz"));
        assert!(!verify_sha256_bytes(data, &"0".repeat(64)));
    }

    #[test]
    fn vision_rect_to_top_left_flips_y_and_clamps() {
        let (x, y, w, h) = vision_rect_to_top_left(0.1, 0.2, 0.3, 0.4);
        assert!((x - 0.1).abs() < 1e-6);
        assert!((y - 0.4).abs() < 1e-6); // 1 - (0.2+0.4)
        assert!((w - 0.3).abs() < 1e-6 && (h - 0.4).abs() < 1e-6);
        let (x2, y2, w2, h2) = vision_rect_to_top_left(-1.0, -1.0, 2.0, 2.0);
        assert_eq!((x2, y2, w2, h2), (0.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn model_manifest_enforces_https_and_valid_sha256_hex() {
        assert_eq!(MODEL_FILES.len(), 3);
        let mut names = Vec::new();
        for f in MODEL_FILES.iter() {
            assert!(f.size_bytes > 0);
            assert!(is_valid_sha256_hex(f.sha256), "sha sai cho {}", f.name);
            assert!(!f.urls.is_empty());
            for url in f.urls {
                assert!(url.starts_with("https://"), "URL không https: {url}");
                assert!(
                    !url.contains("ocr-models-v1"),
                    "URL manifest không được chứa tag ocr-models-v1: {url}"
                );
            }
            names.push(f.name);
        }
        names.sort_unstable();
        assert_eq!(names, vec![DET_FILE, REC_FILE, DICT_FILE]);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn invalidate_install_cache_refreshes_cached_mask() {
        let dir = model_dir();
        invalidate_install_cache();
        let expected = scan_install_mask(&dir);
        assert_eq!(cached_install_mask(), expected);
        // Nhuộm cache bằng bitmask sai (đảo mọi bit hợp lệ): đọc từ RAM phải
        // trả đúng sentinel cho tới khi invalidate.
        let sentinel = expected ^ 0x3f;
        {
            let mut guard = install_cache()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some((dir.clone(), sentinel));
        }
        assert_eq!(cached_install_mask(), sentinel);
        invalidate_install_cache();
        assert_eq!(cached_install_mask(), expected);
        // is_pack_installed nhất quán với bitmask đã làm mới.
        for (i, pack) in OcrLangPack::ALL.iter().enumerate() {
            assert_eq!(
                is_pack_installed(*pack),
                expected & (1u8 << i) != 0,
                "gói {pack:?}"
            );
        }
        invalidate_install_cache();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn rec_lru_caps_at_three_and_evicts_oldest() {
        let mut order: Vec<(OcrLangPack, usize)> = Vec::new();
        let keys = [
            (OcrLangPack::ViLatin, 100usize),
            (OcrLangPack::CjkJa, 100),
            (OcrLangPack::Korean, 100),
            (OcrLangPack::Cyrillic, 100),
            (OcrLangPack::Thai, 100),
        ];
        let mut evicted = Vec::new();
        for key in keys {
            if let Some(old) = rec_lru_push(&mut order, key, OCR_REC_CACHE_CAP) {
                evicted.push(old);
            }
        }
        assert_eq!(OCR_REC_CACHE_CAP, 3);
        assert_eq!(order.len(), OCR_REC_CACHE_CAP);
        assert_eq!(evicted, vec![keys[0], keys[1]]);
        // Chạm lại mục còn cũ nhất: thành mới nhất, không vượt trần, không đuổi thêm.
        assert_eq!(rec_lru_push(&mut order, keys[2], OCR_REC_CACHE_CAP), None);
        assert_eq!(order.len(), OCR_REC_CACHE_CAP);
        assert_eq!(order.last(), Some(&keys[2]));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn det_evicts_other_detector_when_switching_size() {
        assert_eq!(det_evict_other(640), (false, true));
        assert_eq!(det_evict_other(320), (false, true));
        assert_eq!(det_evict_other(960), (true, false));
    }
}
