//! Offline NAPAS QR generation. Only public bank artwork is fetched in the background.
use crate::api::{self, SupportedBankItem};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use image::imageops::FilterType;
use image::{ImageBuffer, ImageFormat, Rgba, RgbaImage};
use qrcodegen::{QrCode, QrCodeEcc};

#[derive(Clone, Copy, Debug)]
pub struct StaticBankDef {
    pub bin: &'static str,
    pub short_name: &'static str,
    pub display_name: &'static str,
    pub aliases: &'static [&'static str],
    pub fallback_rgb: u32,
}
const fn bank(
    bin: &'static str,
    short_name: &'static str,
    display_name: &'static str,
    aliases: &'static [&'static str],
    fallback_rgb: u32,
) -> StaticBankDef {
    StaticBankDef {
        bin,
        short_name,
        display_name,
        aliases,
        fallback_rgb,
    }
}
#[rustfmt::skip]
static BANKS: [StaticBankDef; 58] = [
    bank("970436", "VCB", "Vietcombank", &["vcb", "vietcombank"], 0x00854a),
    bank("970407", "TCB", "Techcombank", &["tcb", "techcombank"], 0xe31837),
    bank("970416", "ACB", "Ngân hàng ACB", &["acb"], 0x005baa),
    bank("970422", "MB", "MB Bank", &["mb", "mbbank", "mb bank"], 0x1823ad),
    bank("970418", "BIDV", "BIDV", &["bidv"], 0x006b68),
    bank("970415", "VTB", "VietinBank", &["vtb", "vietinbank", "vietin"], 0x005aab),
    bank("970432", "VPB", "VPBank", &["vpb", "vpbank"], 0x008e49),
    bank("970423", "TPB", "TPBank", &["tpb", "tpbank"], 0x642a94),
    bank("970403", "STB", "Sacombank", &["stb", "sacombank"], 0x005baa),
    bank("970437", "HDB", "HDBank", &["hdb", "hdbank"], 0xc91432),
    bank("970441", "VIB", "VIB", &["vib"], 0x0065ae),
    bank("970443", "SHB", "SHB", &["shb"], 0xea6200),
    bank("970448", "OCB", "OCB", &["ocb"], 0x008b45),
    bank("970426", "MSB", "MSB", &["msb", "maritimebank"], 0xe74920),
    bank("970440", "SEAB", "SeABank", &["seab", "seabank"], 0xc51230),
    bank("970405", "AGR", "Agribank", &["agr", "agribank"], 0xa61943),
    bank("970429", "SCB", "SCB", &["scb"], 0x00569f),
    bank("970431", "EIB", "Eximbank", &["eib", "eximbank"], 0x0069a6),
    bank("970449", "LPB", "LPBank", &["lpb", "lpbank", "lienvietpostbank"], 0xeb6819),
    bank("970428", "NAB", "Nam A Bank", &["nab", "namabank"], 0x005e91),
    bank("970425", "ABB", "ABBank", &["abb", "abbank"], 0x008baa),
    bank("970409", "BAB", "Bac A Bank", &["bab", "bacabank"], 0x936a17),
    bank("970406", "VIKKI", "Vikki Bank", &["vikki","dab","dongabank"], 0xe32655),
    bank("970438", "BVB", "BaoViet Bank", &["bvb", "baovietbank"], 0x0056a2),
    bank("970414", "MBV", "MBV", &["mbv","oceanbank","ojb"], 0x004fa3),
    bank("970419", "NCB", "NCB", &["ncb"], 0xb71936),
    bank("970446", "COOP", "Co-opBank", &["coopbank"], 0x1162ad),
    bank("546034", "CAKE", "CAKE by VPBank", &["cake"], 0xd7207e),
    bank("546035", "UBANK", "Ubank by VPBank", &["ubank"], 0x008c62),
    bank("963388", "TIMO", "Timo Digital Bank", &["timo"], 0x673291),
    bank("970454", "BVBank", "BVBank", &["bvbank","vietcapitalbank","banviet"], 0x124381),
    bank("970400", "SGB", "SaigonBank", &["sgb","saigonbank"], 0x0062a4),
    bank("970412", "PVCB", "PVcomBank", &["pvcb","pvcombank"], 0x005caa),
    bank("970424", "SHBVN", "Shinhan Bank", &["shbvn","shinhan bank","shinhan","shinhanbank"], 0x0046aa),
    bank("970427", "VAB", "VietABank", &["vab","vietabank"], 0x004982),
    bank("970430", "PGB", "PGBank", &["pgb","pgbank"], 0xeb6d23),
    bank("970433", "VIETBANK", "VietBank", &["vietbank"], 0x005ca8),
    bank("970452", "KLB", "KienlongBank", &["klb","kienlongbank"], 0xe65a21),
    bank("668888", "KBANK", "KBank", &["kbank","kasikornbank"], 0x008b45),
    bank("970466", "HANAHCM", "KEB Hana HCM", &["hanahcm","keb hana hcm","kebhanahcm"], 0x00867f),
    bank("970467", "HANAHN", "KEB Hana Hà Nội", &["hanahn","keb hana hà nội","kebhanahn"], 0x00867f),
    bank("999888", "VBSP", "Ngân hàng Chính sách Xã hội", &["vbsp","ngân hàng chính sách xã hội","nhcsxh"], 0x00884a),
    bank("963326", "TNEX", "TNEX", &["tnex"], 0x0045bc),
    bank("458761", "HSBC", "HSBC", &["hsbc"], 0xdb0011),
    bank("970442", "HLB", "Hong Leong Bank", &["hlb","hong leong bank","hongleong"], 0x003d7c),
    bank("970455", "IBKHN", "IBK Hà Nội", &["ibkhn","ibk hà nội"], 0x0064aa),
    bank("970456", "IBKHCM", "IBK HCM", &["ibkhcm","ibk hcm"], 0x0064aa),
    bank("970434", "IVB", "Indovina Bank", &["ivb","indovina bank","indovina","indovinabank"], 0x00529b),
    bank("801011", "NHB", "NongHyup Bank", &["nhb","nonghyup bank","nonghyup"], 0x0078b9),
    bank("796500", "DBS", "DBS Bank", &["dbs","dbs bank","dbsbank"], 0xd71920),
    bank("970439", "PBVN", "Public Bank Vietnam", &["pbvn","public bank vietnam","publicbank"], 0xd71920),
    bank("970410", "SCVN", "Standard Chartered", &["scvn","standard chartered","standardchartered"], 0x0073b5),
    bank("533948", "CITI", "Citibank", &["citi","citibank"], 0x0056a1),
    bank("422589", "CIMB", "CIMB", &["cimb"], 0xb5121b),
    bank("970458", "UOB", "UOB", &["uob","unitedoverseas"], 0x00377b),
    bank("970408", "GPB", "GPBank", &["gpb","gpbank"], 0x005ba7),
    bank("970421", "VRB", "Vietnam Russia Bank", &["vrb","vietnam russia bank","vrbank"], 0x005599),
    bank("970457", "WOORI", "Woori Bank", &["woori","woori bank","wooribank"], 0x007bc2),
];
pub fn all_static_banks() -> &'static [StaticBankDef] {
    &BANKS
}
pub fn lookup_static_bank(bin: &str) -> Option<&'static StaticBankDef> {
    all_static_banks().iter().find(|bank| bank.bin == bin)
}
#[allow(dead_code)] // Used by the bank picker in the UI slice.
pub fn match_bank_alias_in_line(low_line: &str) -> Option<&'static StaticBankDef> {
    all_static_banks().iter().find(|bank| {
        bank.aliases.iter().any(|alias| {
            low_line.match_indices(alias).any(|(i, _)| {
                !low_line[..i].ends_with(char::is_alphanumeric)
                    && !low_line[i + alias.len()..].starts_with(char::is_alphanumeric)
            })
        })
    })
}
fn tlv(tag: &str, value: &str) -> String {
    format!("{tag}{:02}{value}", value.len())
}

/// CRC-16/CCITT-FALSE (đa thức 0x1021, giá trị khởi đầu 0xFFFF) theo chuẩn EMVCo QR.
pub fn crc16_ccitt_false(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Xây chuỗi payload QR chuyển khoản tĩnh chuẩn NAPAS 247 (`QRIBFTTA` — chuyển nhanh đến tài khoản).
pub fn build_bank_qr_payload(bin: &str, account_no: &str) -> Option<String> {
    let clean_bin = bin.trim();
    let clean_acc = account_no.trim();
    if clean_bin.len() != 6
        || !clean_bin.bytes().all(|b| b.is_ascii_digit())
        || clean_acc.is_empty()
        || clean_acc.len() > 32
        || !clean_acc.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    // Tag 38: Merchant Account Information cho chuyển khoản NAPAS 247 (GUID A000000727).
    let beneficiary = format!("{}{}", tlv("00", clean_bin), tlv("01", clean_acc));
    let merchant_acct = format!(
        "{}{}{}",
        tlv("00", "A000000727"),
        tlv("01", &beneficiary),
        tlv("02", "QRIBFTTA")
    );
    let body = format!(
        "{}{}{}{}{}6304",
        tlv("00", "01"),
        tlv("01", "11"),
        tlv("38", &merchant_acct),
        tlv("53", "704"),
        tlv("58", "VN"),
    );
    let crc = crc16_ccitt_false(body.as_bytes());
    Some(format!("{body}{crc:04X}"))
}

fn in_rounded_rect(dx: f32, dy: f32, half: f32, radius: f32) -> bool {
    let ax = dx.abs();
    let ay = dy.abs();
    if ax > half || ay > half {
        return false;
    }
    let inner = (half - radius).max(0.0);
    if ax <= inner || ay <= inner {
        return true;
    }
    let cx = ax - inner;
    let cy = ay - inner;
    cx * cx + cy * cy <= radius * radius
}

fn alpha_blend(dst: Rgba<u8>, src: Rgba<u8>) -> Rgba<u8> {
    let sa = src[3] as u32;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    Rgba([
        ((src[0] as u32 * sa + dst[0] as u32 * inv + 127) / 255) as u8,
        ((src[1] as u32 * sa + dst[1] as u32 * inv + 127) / 255) as u8,
        ((src[2] as u32 * sa + dst[2] as u32 * inv + 127) / 255) as u8,
        255,
    ])
}

#[allow(dead_code)] // Standalone PNG export entry point.
pub fn render_bank_qr_png_bytes(bin: &str, account_no: &str, module_px: u32) -> Option<Vec<u8>> {
    let (logo, color) = artwork(bin.trim());
    render_bank_qr_png_bytes_with_logo(bin, account_no, module_px, logo.as_deref(), color)
}

pub fn render_bank_qr_png_bytes_with_logo(
    bin: &str,
    account_no: &str,
    module_px: u32,
    bank_logo: Option<&RgbaImage>,
    brand_rgb: u32,
) -> Option<Vec<u8>> {
    let payload = build_bank_qr_payload(bin, account_no)?;
    let qr = QrCode::encode_text(&payload, QrCodeEcc::High).ok()?;
    let size = qr.size();
    let border: i32 = 3;
    let total_modules = (size + border * 2) as u32;
    let scale = module_px.max(2);
    let img_px = total_modules.checked_mul(scale).filter(|&n| n <= 8192)?;

    let [_, r, g, b] = brand_rgb.to_be_bytes();
    let dark = alpha_blend(Rgba([12, 18, 30, 255]), Rgba([r, g, b, 51]));
    let white = Rgba([255u8, 255u8, 255u8, 255u8]);
    let mut img: RgbaImage = ImageBuffer::from_fn(img_px, img_px, |x, y| {
        let mx = (x / scale) as i32 - border;
        let my = (y / scale) as i32 - border;
        if mx >= 0 && my >= 0 && mx < size && my < size && qr.get_module(mx, my) {
            dark
        } else {
            white
        }
    });

    {
        let qr_inner_px = (size as u32) * scale;
        let logo_px = ((qr_inner_px as f32) * 0.19).round() as u32;
        let pad = (scale / 2).clamp(3, 8);
        let badge_px = logo_px + pad * 2;
        let center = (img_px as f32) * 0.5;
        let half = (badge_px as f32) * 0.5;
        let radius = (badge_px as f32) * 0.22;

        let bx0 = (center - half).floor().max(0.0) as u32;
        let by0 = (center - half).floor().max(0.0) as u32;
        let bx1 = (center + half).ceil().min(img_px as f32) as u32;
        let by1 = (center + half).ceil().min(img_px as f32) as u32;
        for y in by0..by1 {
            for x in bx0..bx1 {
                if in_rounded_rect(
                    x as f32 + 0.5 - center,
                    y as f32 + 0.5 - center,
                    half,
                    radius,
                ) {
                    img.put_pixel(x, y, white);
                }
            }
        }

        let logo = if let Some(src) = bank_logo {
            fit_logo_to_square_rgba(src, logo_px)
        } else {
            let half = logo_px as f32 / 2.;
            ImageBuffer::from_fn(logo_px, logo_px, |x, y| {
                let dx = x as f32 + 0.5 - half;
                let dy = y as f32 + 0.5 - half;
                if !in_rounded_rect(dx, dy, half, half * 0.4) {
                    Rgba([0, 0, 0, 0])
                } else if in_rounded_rect(dx, dy, half * 0.6, half * 0.16)
                    && !in_rounded_rect(dx, dy, half * 0.43, half * 0.1)
                {
                    white
                } else {
                    Rgba([r, g, b, 255])
                }
            })
        };
        let start = (img_px - logo_px) / 2;
        for (x, y, &src) in logo.enumerate_pixels() {
            let dst = img.get_pixel_mut(start + x, start + y);
            *dst = alpha_blend(*dst, src);
        }
    }
    encode_png(&img)
}
fn encode_png(img: &RgbaImage) -> Option<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).ok()?;
    Some(buf.into_inner())
}

type QrCache = Mutex<HashMap<(String, String, u64), String>>;
fn qr_cache() -> &'static QrCache {
    static CACHE: OnceLock<QrCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Sinh và đệm trong RAM chuỗi `data:image/png;base64,...` của mã QR chuyển khoản offline.
/// Trả chuỗi rỗng nếu `bin` hoặc `account_no` không hợp lệ.
pub fn bank_qr_png_data_uri(bin: &str, account_no: &str) -> String {
    let (logo, color) = artwork(bin.trim());
    let generation = u64::from(logo.is_some());
    let key = (
        bin.trim().to_string(),
        account_no.trim().to_string(),
        generation,
    );
    if key.0.is_empty() || key.1.is_empty() {
        return String::new();
    }
    if let Ok(cache) = qr_cache().lock() {
        if let Some(hit) = cache.get(&key) {
            return hit.clone();
        }
    }
    let Some(png) = render_bank_qr_png_bytes_with_logo(&key.0, &key.1, 8, logo.as_deref(), color)
    else {
        return String::new();
    };
    let uri = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&png)
    );
    if let Ok(mut cache) = qr_cache().lock() {
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, uri.clone());
    }
    uri
}

pub fn fit_logo_to_square_rgba(src: &RgbaImage, side: u32) -> RgbaImage {
    let mut canvas = RgbaImage::new(side, side);
    let (w, h) = src.dimensions();
    if side == 0 || w == 0 || h == 0 {
        return canvas;
    }
    let scale = side as f64 / w.max(h) as f64;
    let fit = |n: u32| (n as f64 * scale).round().max(1.) as u32;
    let (w, h) = (fit(w), fit(h));
    let resized = image::imageops::resize(src, w, h, FilterType::Lanczos3);
    image::imageops::replace(
        &mut canvas,
        &resized,
        ((side - w) / 2).into(),
        ((side - h) / 2).into(),
    );
    canvas
}

// Hue in degrees, maximum channel and chroma on the unit interval.
fn hue_value_chroma([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = [r, g, b].map(|v| v as f32 / 255.);
    let v = r.max(g).max(b);
    let d = v - r.min(g).min(b);
    let sector = if d == 0. {
        0.
    } else if v == r {
        (g - b) / d
    } else if v == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    ((sector * 60.).rem_euclid(360.), v, d)
}
fn pack(channels: [u8; 3]) -> u32 {
    let [r, g, b] = channels;
    u32::from_be_bytes([0, r, g, b])
}
pub fn clamp_brand_color_for_ui(rgb: u32) -> u32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    let (h, v, d) = hue_value_chroma([r, g, b]);
    let l = v - d / 2.;
    let s = if d == 0. {
        0.
    } else {
        d / (1. - (2. * l - 1.).abs())
    };
    let l = l.clamp(0.26, 0.46);
    let c = (1. - (2. * l - 1.).abs()) * s.clamp(0.35, 1.);
    let x = c * (1. - ((h / 60.) % 2. - 1.).abs());
    let rgb = match (h / 60.) as usize {
        0 => [c, x, 0.],
        1 => [x, c, 0.],
        2 => [0., c, x],
        3 => [0., x, c],
        4 => [x, 0., c],
        _ => [c, 0., x],
    };
    pack(rgb.map(|channel| ((channel + l - c / 2.) * 255.).round() as u8))
}

pub fn extract_dominant_brand_color(img: &RgbaImage) -> Option<u32> {
    let samples = || {
        img.pixels().filter_map(|&p| {
            if p[3] < 96 {
                return None;
            }
            let Rgba([r, g, b, _]) = alpha_blend(Rgba([255; 4]), p);
            let (h, v, d) = hue_value_chroma([r, g, b]);
            if v < 0.12 || (r > 232 && g > 232 && b > 232) {
                return None;
            }
            let s = d / v;
            // The saturation cut also excludes near-white pixels with V > 0.90.
            if s < 0.18 {
                return None;
            }
            Some((h, p[3] as f32 / 255. * (0.35 + 0.65 * s), [r, g, b]))
        })
    };
    let mut bins = [0f32; 24];
    for (h, w, _) in samples() {
        bins[(h / 15.) as usize % 24] += w;
    }
    let score = |i: usize| bins[i] + 0.5 * (bins[(i + 23) % 24] + bins[(i + 1) % 24]);
    let peak = (0..24).max_by(|&a, &b| score(a).total_cmp(&score(b)))? as f32 * 15. + 7.5;
    let mut total = 0.;
    let mut sum = [0.; 3];
    for (h, w, rgb) in samples() {
        let delta = (h - peak).abs();
        if delta.min(360. - delta) <= 22.5 {
            total += w;
            for (acc, c) in sum.iter_mut().zip(rgb) {
                *acc += w * c as f32;
            }
        }
    }
    (total > 0.).then(|| clamp_brand_color_for_ui(pack(sum.map(|v| (v / total).round() as u8))))
}

struct Artwork {
    image: Arc<RgbaImage>,
    uri: String,
    color: u32,
}
#[derive(Default)]
struct BankRegistry {
    catalog: HashMap<String, SupportedBankItem>,
    logos: HashMap<String, Artwork>,
    inflight: std::collections::HashSet<String>,
    failures: HashMap<String, Instant>,
    catalog_fetched: bool,
    catalog_failed_at: Option<Instant>,
    epoch: u64,
}

fn registry() -> std::sync::MutexGuard<'static, BankRegistry> {
    static REGISTRY: OnceLock<Mutex<BankRegistry>> = OnceLock::new();
    REGISTRY
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
fn valid_bin(bin: &str) -> bool {
    bin.len() == 6 && bin.bytes().all(|b| b.is_ascii_digit())
}
fn fallback(bin: &str) -> u32 {
    lookup_static_bank(bin).map_or(0x385574, |bank| bank.fallback_rgb)
}
// Artwork is immutable once published. Generation zero is the offline badge.
fn artwork(bin: &str) -> (Option<Arc<RgbaImage>>, u32) {
    registry().logos.get(bin).map_or_else(
        || (None, fallback(bin)),
        |a| (Some(a.image.clone()), a.color),
    )
}
#[derive(Clone, Debug)]
pub struct BankBrandSnapshot {
    pub brand_rgb: u32,
    pub logo_data_uri: Option<String>,
    pub short_name: String,
    pub display_name: String,
    pub has_logo: bool,
}
#[allow(dead_code)] // UI entry point
pub fn bank_brand_snapshot(bin: &str) -> BankBrandSnapshot {
    let reg = registry();
    let item = reg.catalog.get(bin);
    let def = lookup_static_bank(bin);
    let logo = reg.logos.get(bin);
    BankBrandSnapshot {
        brand_rgb: logo.map_or_else(|| fallback(bin), |a| a.color),
        logo_data_uri: logo.map(|a| a.uri.clone()),
        short_name: item
            .map(|b| b.short_name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| def.map_or("", |b| b.short_name).into()),
        display_name: item
            .map(|b| b.name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| def.map_or("", |b| b.display_name).into()),
        has_logo: logo.is_some(),
    }
}

impl BankRegistry {
    fn register(&mut self, items: &[SupportedBankItem]) {
        if items.is_empty() {
            if !self.catalog_fetched {
                self.catalog_failed_at = Some(Instant::now());
            }
            return;
        }
        for item in items {
            let bin = item.bin.to_string();
            if valid_bin(&bin) {
                self.catalog.insert(bin, item.clone());
            }
        }
        self.catalog_fetched = true;
        self.catalog_failed_at = None;
    }
    fn catalog_logo_url(&self, bin: &str) -> Option<String> {
        self.catalog
            .get(bin)
            .map(|item| item.logo.clone())
            .filter(|url| url.starts_with("https://"))
    }
    fn catalog_backoff(&self) -> bool {
        self.catalog_failed_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
    }
    fn ready(&self, bin: &str) -> bool {
        valid_bin(bin)
            && !self.catalog_backoff()
            && !self.logos.contains_key(bin)
            && !self.inflight.contains(bin)
            && self
                .failures
                .get(bin)
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
    }
}
#[allow(dead_code)]
pub fn register_supported_banks(items: &[SupportedBankItem]) {
    registry().register(items);
}
#[allow(dead_code)]
pub fn merged_supported_banks() -> Vec<SupportedBankItem> {
    let mut merged = registry().catalog.clone();
    for bank in all_static_banks() {
        let item = merged
            .entry(bank.bin.into())
            .or_insert_with(|| SupportedBankItem {
                bin: bank.bin.parse().expect("static BIN"),
                ..Default::default()
            });
        if item.name.is_empty() {
            item.name = bank.display_name.into();
        }
        if item.short_name.is_empty() {
            item.short_name = bank.short_name.into();
        }
        if item.search_keywords.is_empty() {
            item.search_keywords = bank.aliases.join(" ");
        }
    }
    let mut items: Vec<_> = merged.into_values().collect();
    items.sort_by_key(|b| (b.short_name.to_lowercase(), b.bin));
    items
}
pub fn reset_session_flags() {
    let mut reg = registry();
    reg.epoch = reg.epoch.wrapping_add(1);
    reg.catalog_fetched = false;
    reg.catalog_failed_at = None;
    reg.catalog.clear();
    reg.failures.clear();
    reg.inflight.clear();
    drop(reg);
    qr_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[allow(dead_code)]
pub fn should_spawn_logo_load(bin: &str) -> bool {
    registry().ready(bin)
}

// Reserve atomically inside the future. Dropping a cancelled task releases the slot.
struct LogoLoad {
    bin: String,
    epoch: u64,
}
impl LogoLoad {
    fn begin(bin: String) -> Option<Self> {
        let mut reg = registry();
        if !reg.ready(&bin) {
            return None;
        }
        reg.inflight.insert(bin.clone());
        Some(Self {
            bin,
            epoch: reg.epoch,
        })
    }
    async fn url(&self) -> Option<String> {
        static FETCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _lock = FETCH.lock().await;
        {
            let reg = registry();
            if self.epoch != reg.epoch || reg.catalog_backoff() {
                return None;
            }
            if reg.catalog_fetched {
                return reg.catalog_logo_url(&self.bin);
            }
        }
        let items = api::list_supported_banks().await.unwrap_or_default();
        let mut reg = registry();
        if self.epoch != reg.epoch {
            return None;
        }
        // A foreground refresh may have populated the catalog while we awaited HTTP.
        if !reg.catalog_fetched {
            reg.register(&items);
        }
        reg.catalog_logo_url(&self.bin)
    }
    async fn load(&self) -> Option<Artwork> {
        if !valid_bin(&self.bin) {
            return None;
        }
        // Ignore legacy files that could have come from message-supplied URLs.
        let dir = api::rich_cache_dir().join("bank_logos").join("catalog-v1");
        let path = dir.join(format!("{}.png", self.bin));
        if let Ok(bytes) = tokio::fs::read(&path).await {
            if let Some((art, _)) = decode_logo(bytes, fallback(&self.bin)).await {
                return Some(art);
            }
        }
        let url = self.url().await?;
        let bytes = api::photo_thumb_bytes(&url, 128).await?;
        let (art, png) = decode_logo(bytes, fallback(&self.bin)).await?;
        if tokio::fs::create_dir_all(&dir).await.is_ok() {
            let temp = dir.join(format!(
                "{}.{}.{}.tmp",
                self.bin,
                std::process::id(),
                self.epoch
            ));
            if tokio::fs::write(&temp, &png).await.is_err()
                || tokio::fs::rename(&temp, &path).await.is_err()
            {
                let _ = tokio::fs::remove_file(temp).await;
            }
        }
        Some(art)
    }
}
impl Drop for LogoLoad {
    fn drop(&mut self) {
        let mut reg = registry();
        if reg.epoch == self.epoch {
            reg.inflight.remove(&self.bin);
            if !reg.catalog_backoff() && !reg.logos.contains_key(&self.bin) {
                reg.failures.insert(self.bin.clone(), Instant::now());
            }
        }
    }
}

async fn decode_logo(bytes: Vec<u8>, fallback: u32) -> Option<(Artwork, Vec<u8>)> {
    tokio::task::spawn_blocking(move || {
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        reader.limits(limits);
        let src = reader.decode().ok()?.into_rgba8();
        let image = Arc::new(fit_logo_to_square_rgba(&src, 96));
        let color = extract_dominant_brand_color(&image).unwrap_or(fallback);
        let png = encode_png(&image)?;
        let uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png)
        );
        Some((Artwork { image, color, uri }, png))
    })
    .await
    .ok()
    .flatten()
}

#[allow(dead_code)] // Called by background UI tasks in the next slice.
pub async fn ensure_bank_logo_loaded_bg(bin: String) -> bool {
    let Some(load) = LogoLoad::begin(bin) else {
        return false;
    };
    let Some(art) = load.load().await else {
        return false;
    };
    let mut reg = registry();
    if reg.epoch != load.epoch {
        return false;
    }

    reg.failures.remove(&load.bin);
    reg.logos.insert(load.bin.clone(), art);
    true
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc16_matches_standard_emvco_check_value() {
        // Vector kiểm chuẩn quốc tế của CRC-16/CCITT-FALSE cho "123456789" = 0x29B1.
        assert_eq!(crc16_ccitt_false(b"123456789"), 0x29B1);
    }

    #[test]
    fn build_bank_qr_payload_produces_valid_napas_tlv_and_crc() {
        let payload = build_bank_qr_payload("970436", "0123456789").expect("valid payload");
        assert!(payload.starts_with("00020101021138"));
        assert!(payload.contains("A000000727"));
        assert!(payload.contains("0006970436"));
        assert!(payload.contains("01100123456789"));
        assert!(payload.contains("0208QRIBFTTA"));
        assert!(payload.contains("53037045802VN6304"));
        let (body, crc_hex) = payload.split_at(payload.len() - 4);
        assert_eq!(
            format!("{:04X}", crc16_ccitt_false(body.as_bytes())),
            crc_hex
        );
    }

    #[test]
    fn offline_badges_have_bank_colors() {
        for (bin, dominant) in [("970436", 1), ("970407", 0)] {
            let uri = bank_qr_png_data_uri(bin, "0123456789");
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(uri.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap();
            let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
            let mid = img.width() / 2;
            assert_eq!(img.width(), img.height());
            assert_eq!(
                bytes,
                render_bank_qr_png_bytes(bin, "0123456789", 8).unwrap()
            );
            assert_eq!(*img.get_pixel(0, 0), Rgba([255; 4]));
            let p = img.get_pixel(mid, mid);
            assert!(p[dominant] > p[1 - dominant] + 25);
            assert_eq!(pack([p[0], p[1], p[2]]), fallback(bin));
        }
    }

    #[test]
    fn wide_logo_is_contained_and_blended() {
        let logo = RgbaImage::from_pixel(80, 20, Rgba([255, 0, 0, 128]));
        let square = fit_logo_to_square_rgba(&logo, 96);
        assert_eq!(square.dimensions(), (96, 96));
        assert_eq!(square.get_pixel(48, 35)[3], 0);
        assert_eq!(square.get_pixel(48, 36)[3], 128);
        let bytes =
            render_bank_qr_png_bytes_with_logo("970436", "0123456789", 8, Some(&logo), 0x008040)
                .unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let mid = img.width() / 2;
        assert_eq!(*img.get_pixel(mid, mid), Rgba([255, 127, 127, 255]));
        assert_eq!(*img.get_pixel(mid, mid - 18), Rgba([255; 4]));
        assert_eq!(*img.get_pixel(24, 24), Rgba([10, 40, 37, 255]));
    }
    #[test]
    fn dominant_color_ignores_background_and_prefers_vietinbank_blue() {
        let mut img = RgbaImage::from_fn(100, 10, |x, _| match x {
            0..70 => Rgba([0, 90, 180, 255]),
            70..95 => Rgba([239, 0, 20, 255]),
            _ => Rgba([255; 4]),
        });
        let [_, r, g, b] = extract_dominant_brand_color(&img).unwrap().to_be_bytes();
        assert!(b > g && g > r);
        for p in [
            [255; 4],
            [0, 0, 0, 255],
            [140, 140, 140, 255],
            [255, 0, 0, 95],
        ] {
            img.pixels_mut().for_each(|px| *px = Rgba(p));
            assert_eq!(extract_dominant_brand_color(&img), None);
        }
    }
    #[test]
    fn reds_wrap_around_hue_zero() {
        let img = RgbaImage::from_fn(10, 1, |x, _| match x {
            0..3 => Rgba([240, 0, 32, 255]),
            3..6 => Rgba([240, 32, 0, 255]),
            _ => Rgba([0, 0, 220, 255]),
        });
        let [_, r, g, b] = extract_dominant_brand_color(&img).unwrap().to_be_bytes();
        assert!(r > 200 && g < 50 && b < 50);
    }
    #[test]
    fn catalog_retries_and_uses_only_registered_logos() {
        let mut reg = BankRegistry::default();
        reg.register(&[]);
        assert!(!reg.catalog_fetched);
        assert!(!reg.ready("970436"));
        reg.catalog_failed_at = Some(Instant::now() - Duration::from_secs(60));
        assert!(reg.ready("970436"));
        let logo = "https://cdn.vietqr.io/logo.png";
        reg.register(&[SupportedBankItem {
            bin: 970436,
            logo: logo.into(),
            ..Default::default()
        }]);
        assert!(reg.catalog_fetched && reg.catalog_failed_at.is_none());
        assert_eq!(reg.catalog_logo_url("970436").as_deref(), Some(logo));
        assert!(reg.catalog_logo_url("970437").is_none());
        reg.register(&[]);
        assert!(!reg.catalog_backoff());
    }

    #[test]
    fn reject_invalid_qr_accounts() {
        for bad in ["12-3", "0 1", "A/B", "1\n2"] {
            assert!(build_bank_qr_payload("970436", bad).is_none());
        }
        assert!(build_bank_qr_payload("970436", "00Ab9").is_some());
    }

    #[test]
    fn catalog_and_load_boundaries() {
        let bins: std::collections::HashSet<_> =
            all_static_banks().iter().map(|bank| bank.bin).collect();
        assert_eq!(bins.len(), 58);
        let brand = bank_brand_snapshot("970436");
        assert_eq!(brand.short_name, "VCB");
        assert_eq!(brand.display_name, "Vietcombank");
        assert!(merged_supported_banks().iter().any(|b| b.bin == 970436));
        assert!(bins.iter().all(|bin| valid_bin(bin)));
        assert!(match_bank_alias_in_line("number").is_none());
        assert_eq!(
            match_bank_alias_in_line("mb bank 0123").unwrap().bin,
            "970422"
        );
        for bin in ["12345", "1234567", "../123", " 12345", "１２３４５６"] {
            assert!(!should_spawn_logo_load(bin));
            assert!(LogoLoad::begin(bin.into()).is_none());
        }
        let mut reg = BankRegistry::default();
        let bin = "123456";
        assert!(reg.ready(bin));
        reg.inflight.insert(bin.into());
        assert!(!reg.ready(bin));
        reg.inflight.clear();
        reg.failures.insert(bin.into(), Instant::now());
        assert!(!reg.ready(bin));
        reg.failures
            .insert(bin.into(), Instant::now() - Duration::from_secs(61));
        assert!(reg.ready(bin));
    }
    #[tokio::test]
    async fn logo_generation_upgrades_cached_qr() {
        let bin = "998877";
        let before = bank_qr_png_data_uri(bin, "001");
        let png = encode_png(&RgbaImage::from_pixel(20, 10, Rgba([0, 128, 0, 255]))).unwrap();
        let dir = api::rich_cache_dir().join("bank_logos").join("catalog-v1");
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let path = dir.join("998877.png");
        tokio::fs::write(&path, &png).await.unwrap();
        let load = LogoLoad::begin(bin.into()).unwrap();
        let art = load.load().await.expect("disk hit without network");
        assert_eq!(art.image.dimensions(), (96, 96));
        tokio::fs::remove_file(path).await.unwrap();
        registry().logos.insert(bin.into(), art);
        drop(load);
        assert!(!should_spawn_logo_load(bin));
        let after = bank_qr_png_data_uri(bin, "001");
        assert_ne!(before, after);
        assert_eq!(bank_qr_png_data_uri(bin, "001"), after);
        let snapshot = bank_brand_snapshot(bin);
        assert!(snapshot.has_logo && snapshot.logo_data_uri.is_some());
        assert_eq!(snapshot.brand_rgb, 0x008500);
        registry().logos.remove(bin);
    }
}
