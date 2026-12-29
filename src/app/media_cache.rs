//! Bộ nhớ đệm ảnh GPU bất đồng bộ (`Arc<gpui::RenderImage>`) thay thế hoàn toàn
//! cơ chế nạp ảnh tuần tự, cấp phát trực tiếp texture lên GPU cho GPUI.
//!
//! Các kho avatar, ảnh chat, ảnh HD, emoji và sticker có giới hạn byte riêng.
//! Chỉ giữ một GIF đang phát khi rê chuột trong bộ chọn.
//! Có khử trùng inflight (waiter fan-out) và backoff lỗi hợp lý, không chặn luồng UI GPUI.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use tokio::io::AsyncReadExt as _;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use base64::Engine as _;
use gpui::RenderImage;
use image::{Delay, Frame, RgbaImage};
use smallvec::SmallVec;

use crate::api;

const MAX_AVATAR_ENTRIES: usize = 512;
const MAX_AVATAR_BYTES: usize = 24 * 1024 * 1024; // 24 MB (Wave A: hạ trần đỉnh RAM/VRAM, LRU nóng vẫn mở tức thì)
const MAX_MEDIA_ENTRIES: usize = 64;
const MAX_MEDIA_BYTES: usize = 24 * 1024 * 1024; // 24 MB (ảnh chat + lưới GIF thumb)
const MAX_LIGHTBOX_ENTRIES: usize = 2;
const MAX_LIGHTBOX_BYTES: usize = 32 * 1024 * 1024; // 32 MB (ảnh hiện tại + ảnh kề)
const MAX_EMOJI_ENTRIES: usize = 1600;
const MAX_EMOJI_BYTES: usize = 12 * 1024 * 1024; // 12 MB (byte-cap là chốt chính; entries giữ trần phụ)
const MAX_CONCURRENT_EMOJI_DECODES: usize = 6;
const MAX_CONCURRENT_MEDIA_JOBS: usize = 2;
const MAX_COMPRESSED_MEDIA_BYTES: usize = 64 * 1024 * 1024;
const MAX_DECODE_ALLOCATION: u64 = 256 * 1024 * 1024;
const MAX_GIF_CANVAS_PIXELS: usize = 16 * 1024 * 1024;
const MAX_GIF_FRAMES: usize = 36;
const MAX_STICKER_ENTRIES: usize = 24;
const MAX_STICKER_BYTES: usize = 12 * 1024 * 1024; // 12 MB sticker động/tĩnh
const FAIL_BACKOFF_SECS: u64 = 10;

/// Dữ liệu khung hình giải mã sẵn cho sticker (tĩnh = 1 khung, động sprite/GIF = N khung)
/// để UI tự điều khiển phát mượt đúng 3 lượt khi rê chuột (không phụ thuộc vòng lặp vô hạn).
pub struct StickerFrames {
    pub frames: Vec<Arc<RenderImage>>,
    pub delay_ms: u32,
}

type ReadyCb = Box<dyn FnOnce(String) + Send + 'static>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Shared,
    Lightbox,
    Hover,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RequestId {
    tick: u64,
    session_gen: u64,
    cache_gen: u64,
}

struct InflightRequest {
    id: RequestId,
    kind: RequestKind,
    waiters: Vec<ReadyCb>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    Avatar,
    Media,
    LightboxHd,
}

fn render_image_bytes(img: &RenderImage) -> usize {
    let mut total = 0usize;
    let mut i = 0usize;
    while let Some(b) = img.as_bytes(i) {
        total = total.saturating_add(b.len());
        i += 1;
    }
    total.max(4096)
}

fn sticker_frames_bytes(sf: &StickerFrames) -> usize {
    sf.frames.iter().map(|f| render_image_bytes(f)).sum::<usize>().max(4096)
}

struct LruPool {
    cap: usize,
    max_bytes: usize,
    cur_bytes: usize,
    entries: HashMap<String, (Arc<RenderImage>, usize, u64)>,
}

impl LruPool {
    fn new(cap: usize, max_bytes: usize) -> Self {
        Self {
            cap,
            max_bytes,
            cur_bytes: 0,
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, key: &str, tick: u64) -> Option<Arc<RenderImage>> {
        if let Some((img, _, last)) = self.entries.get_mut(key) {
            *last = tick;
            CACHE_HITS.fetch_add(1, Ordering::Relaxed);
            return Some(img.clone());
        }
        None
    }

    fn insert(
        &mut self,
        key: String,
        img: Arc<RenderImage>,
        tick: u64,
        dropped: &mut Vec<Arc<RenderImage>>,
    ) {
        let bytes = render_image_bytes(&img);
        if let Some((old_img, old_b, _)) = self.entries.insert(key, (img, bytes, tick)) {
            self.cur_bytes = self.cur_bytes.saturating_sub(old_b);
            dropped.push(old_img);
        }
        self.cur_bytes = self.cur_bytes.saturating_add(bytes);
        self.evict_over_limit(self.cap, self.max_bytes, dropped);
    }

    fn evict_over_limit(
        &mut self,
        max_entries: usize,
        max_bytes: usize,
        dropped: &mut Vec<Arc<RenderImage>>,
    ) {
        if self.entries.len() <= max_entries && self.cur_bytes <= max_bytes {
            return;
        }
        let mut ages: Vec<(u64, String)> = self
            .entries
            .iter()
            .map(|(k, (_, _, t))| (*t, k.clone()))
            .collect();
        ages.sort_unstable_by_key(|(t, _)| *t);
        for (_, old_k) in ages {
            if (self.entries.len() <= max_entries && self.cur_bytes <= max_bytes)
                || self.entries.len() <= 1
            {
                break;
            }
            if let Some((old_img, old_b, _)) = self.entries.remove(&old_k) {
                self.cur_bytes = self.cur_bytes.saturating_sub(old_b);
                CACHE_EVICTIONS.fetch_add(1, Ordering::Relaxed);
                dropped.push(old_img);
            }
        }
    }

    fn clear(&mut self, dropped: &mut Vec<Arc<RenderImage>>) {
        for (_, (img, _, _)) in self.entries.drain() {
            dropped.push(img);
        }
        self.cur_bytes = 0;
    }
}

struct CacheInner {
    avatars: LruPool,
    media: LruPool,
    lightbox_hd: LruPool,
    emojis: LruPool,
    stickers: HashMap<String, (Arc<StickerFrames>, usize, u64)>,
    stickers_bytes: usize,
    /// Đúng 1 GIF động đang hover trong Picker (không bao giờ nạp 30 GIF động cùng lúc làm tràn Polychrome GPU atlas).
    hover_gif: Option<(String, Arc<StickerFrames>)>,
    inflight: HashMap<String, InflightRequest>,
    generation: u64,
    failed: HashMap<String, (std::time::Instant, u8)>,
}

impl CacheInner {
    fn new() -> Self {
        Self {
            avatars: LruPool::new(MAX_AVATAR_ENTRIES, MAX_AVATAR_BYTES),
            media: LruPool::new(MAX_MEDIA_ENTRIES, MAX_MEDIA_BYTES),
            lightbox_hd: LruPool::new(MAX_LIGHTBOX_ENTRIES, MAX_LIGHTBOX_BYTES),
            emojis: LruPool::new(MAX_EMOJI_ENTRIES, MAX_EMOJI_BYTES),
            stickers: HashMap::new(),
            stickers_bytes: 0,
            hover_gif: None,
            inflight: HashMap::new(),
            generation: 0,
            failed: HashMap::new(),
        }
    }

    fn start_request(
        &mut self,
        key: &str,
        kind: RequestKind,
        waiter_cap: usize,
        session_gen: u64,
        on_ready: ReadyCb,
    ) -> Option<RequestId> {
        if let Some(request) = self.inflight.get_mut(key) {
            if request.id.session_gen == session_gen {
                if request.waiters.len() < waiter_cap {
                    request.waiters.push(on_ready);
                }
                return None;
            }
        }
        if kind == RequestKind::Hover {
            self.invalidate(RequestKind::Hover);
        }
        let id = RequestId {
            tick: next_tick(),
            session_gen,
            cache_gen: self.generation,
        };
        self.inflight.insert(
            key.to_owned(),
            InflightRequest {
                id,
                kind,
                waiters: vec![on_ready],
            },
        );
        CACHE_MISSES.fetch_add(1, Ordering::Relaxed);
        Some(id)
    }

    fn finish_request(
        &mut self,
        key: &str,
        id: RequestId,
        session_gen: u64,
    ) -> Option<Vec<ReadyCb>> {
        if self.inflight.get(key)?.id != id {
            return None;
        }
        let request = self.inflight.remove(key)?;
        (id.session_gen == session_gen).then_some(request.waiters)
    }

    fn invalidate(&mut self, kind: RequestKind) {
        self.inflight.retain(|_, request| request.kind != kind);
    }

    fn invalidate_all(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.inflight.clear();
    }

    fn insert_sticker(
        &mut self,
        key: String,
        val: Arc<StickerFrames>,
        tick: u64,
        dropped: &mut Vec<Arc<RenderImage>>,
    ) {
        let bytes = sticker_frames_bytes(&val);
        if let Some((old_sf, old_b, _)) = self.stickers.insert(key, (val, bytes, tick)) {
            self.stickers_bytes = self.stickers_bytes.saturating_sub(old_b);
            dropped.extend(old_sf.frames.iter().cloned());
        }
        self.stickers_bytes = self.stickers_bytes.saturating_add(bytes);
        self.evict_stickers(MAX_STICKER_ENTRIES, MAX_STICKER_BYTES, dropped);
    }

    fn evict_stickers(
        &mut self,
        max_entries: usize,
        max_bytes: usize,
        dropped: &mut Vec<Arc<RenderImage>>,
    ) {
        if self.stickers.len() <= max_entries && self.stickers_bytes <= max_bytes {
            return;
        }
        let mut ages: Vec<(u64, String)> = self
            .stickers
            .iter()
            .map(|(k, (_, _, t))| (*t, k.clone()))
            .collect();
        ages.sort_unstable_by_key(|(t, _)| *t);
        for (_, old_k) in ages {
            if self.stickers.len() <= max_entries && self.stickers_bytes <= max_bytes {
                break;
            }
            if let Some((old_sf, old_b, _)) = self.stickers.remove(&old_k) {
                self.stickers_bytes = self.stickers_bytes.saturating_sub(old_b);
                CACHE_EVICTIONS.fetch_add(1, Ordering::Relaxed);
                dropped.extend(old_sf.frames.iter().cloned());
            }
        }
    }

    fn pool_mut(&mut self, pool: Pool) -> &mut LruPool {
        match pool {
            Pool::Avatar => &mut self.avatars,
            Pool::Media => &mut self.media,
            Pool::LightboxHd => &mut self.lightbox_hd,
        }
    }
}

static CACHE: OnceLock<Mutex<CacheInner>> = OnceLock::new();
static AVATAR_ACCENTS: OnceLock<Mutex<HashMap<String, (usize, u32)>>> = OnceLock::new();
#[derive(Default)]
struct PendingDrops {
    images: Vec<Arc<RenderImage>>,
    bytes: usize,
}

static PENDING_DROPS: OnceLock<Mutex<PendingDrops>> = OnceLock::new();
static LOGO_IMG: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
static TICK: AtomicU64 = AtomicU64::new(1);
static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static CACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static CACHE_EVICTIONS: AtomicU64 = AtomicU64::new(0);
static MEDIA_DECODES: AtomicU64 = AtomicU64::new(0);
static DROPPED_BYTES_SINCE_PURGE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static BG_PURGE_INFLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Giới hạn tổng dung lượng BGRA cho 1 ảnh GIF động (tránh 1 GIF 36 frame phình 60–100 MB VRAM/RAM).
const MAX_ANIM_GIF_BYTES: usize = 16 * 1024 * 1024;

#[inline]
fn next_tick() -> u64 {
    TICK.fetch_add(1, Ordering::Relaxed)
}

fn cache() -> &'static Mutex<CacheInner> {
    CACHE.get_or_init(|| Mutex::new(CacheInner::new()))
}

pub fn memory_stats() -> (usize, usize, usize, usize) {
    let (decoded_bytes, inflight) = CACHE
        .get()
        .and_then(|cache| {
            let g = cache.lock().ok()?;
            let hover_bytes = g
                .hover_gif
                .as_ref()
                .map_or(0, |(_, sf)| sticker_frames_bytes(sf));
            let bytes = g.avatars.cur_bytes
                + g.media.cur_bytes
                + g.lightbox_hd.cur_bytes
                + g.emojis.cur_bytes
                + g.stickers_bytes
                + hover_bytes;
            Some((bytes, g.inflight.len()))
        })
        .unwrap_or_default();
    let (pending, pending_bytes) = PENDING_DROPS
        .get()
        .and_then(|q| q.lock().ok().map(|g| (g.images.len(), g.bytes)))
        .unwrap_or_default();
    (decoded_bytes, inflight, pending, pending_bytes)
}

/// Returns cache hits, admitted misses, LRU evictions, and heavy decode attempts.
pub fn activity_stats() -> (u64, u64, u64, u64) {
    (
        CACHE_HITS.load(Ordering::Relaxed),
        CACHE_MISSES.load(Ordering::Relaxed),
        CACHE_EVICTIONS.load(Ordering::Relaxed),
        MEDIA_DECODES.load(Ordering::Relaxed),
    )
}

fn enqueue_drops(imgs: Vec<Arc<RenderImage>>) {
    if imgs.is_empty() {
        return;
    }
    let q = PENDING_DROPS.get_or_init(|| Mutex::new(PendingDrops::default()));
    if let Ok(mut g) = q.lock() {
        let bytes = imgs
            .iter()
            .map(|img| render_image_bytes(img))
            .sum::<usize>();
        g.bytes = g.bytes.saturating_add(bytes);
        g.images.extend(imgs);
    }
}

/// Đưa một `RenderImage` ngoài cache (ví dụ khung hình video cũ) vào hàng đợi giải phóng GPU Texture Atlas.
pub fn queue_drop_image(img: Arc<RenderImage>) {
    let q = PENDING_DROPS.get_or_init(|| Mutex::new(PendingDrops::default()));
    if let Ok(mut g) = q.lock() {
        g.bytes = g.bytes.saturating_add(render_image_bytes(&img));
        g.images.push(img);
    }
}

/// `true` khi còn ảnh/khung hình đang chờ `flush_dropped_images` xả khỏi GPU
/// Texture Atlas (để app-level drain biết khi cửa sổ không còn render).
pub fn has_pending_drops() -> bool {
    PENDING_DROPS
        .get()
        .and_then(|q| q.lock().ok().map(|g| !g.images.is_empty()))
        .unwrap_or(false)
}

#[cfg(test)]
pub(crate) fn pending_drop_count() -> usize {
    PENDING_DROPS
        .get()
        .and_then(|q| q.lock().ok().map(|g| g.images.len()))
        .unwrap_or(0)
}

fn flush_dropped_images_inner(window: Option<&mut gpui::Window>, cx: &mut gpui::App) -> usize {
    let Some(q) = PENDING_DROPS.get() else {
        return 0;
    };
    let PendingDrops {
        images,
        bytes: dropped_bytes,
    } = match q.lock() {
        Ok(mut g) if !g.images.is_empty() => std::mem::take(&mut *g),
        _ => return 0,
    };
    let n = images.len();
    let mut win_opt = window;
    for img in images {
        if let Some(w) = win_opt.as_deref_mut() {
            cx.drop_image(img, Some(w));
        } else {
            cx.drop_image(img, None);
        }
    }
    let total_dropped = DROPPED_BYTES_SINCE_PURGE
        .fetch_add(dropped_bytes, Ordering::Relaxed)
        .saturating_add(dropped_bytes);
    if n >= 4 || total_dropped >= 32 * 1024 * 1024 {
        static LAST_PURGE: OnceLock<Mutex<std::time::Instant>> = OnceLock::new();
        let lp = LAST_PURGE.get_or_init(|| {
            Mutex::new(
                std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(30))
                    .unwrap_or_else(std::time::Instant::now),
            )
        });
        if let Ok(mut g) = lp.lock() {
            if g.elapsed().as_secs() >= 15 {
                *g = std::time::Instant::now();
                DROPPED_BYTES_SINCE_PURGE.store(0, Ordering::Relaxed);
                drop(g);
                // Thu gom nhanh heap của luồng UI (không force chặn khung hình 30/120Hz)
                // và đẩy việc trả trang RAM sâu (`mi_collect(true)` + `malloc_trim`) sang nền.
                collect_ui_thread_soft();
                schedule_background_purge();
            }
        }
    }
    n
}

/// Giải phóng toàn bộ GPU Texture Atlas (`cx.drop_image`) cho các ảnh/khung hình đã bị đuổi khỏi LRU,
/// thay frame video hoặc đóng Lightbox.
pub fn flush_dropped_images(cx: &mut gpui::App) -> usize {
    flush_dropped_images_inner(None, cx)
}

/// Biến thể gọi ngay trong `Render::render` để giải phóng tức thì trên cửa sổ đang vẽ.
pub fn flush_dropped_images_in_window(window: &mut gpui::Window, cx: &mut gpui::App) -> usize {
    flush_dropped_images_inner(Some(window), cx)
}

/// Cấu hình mimalloc đúng 1 lần, gọi ngay đầu `main()` trước khi khởi tạo
/// runtime/thread: `mi_option_purge_delay = 50` ms và `mi_option_allow_thp = 0`.
/// Số enum đã kiểm chứng theo header mimalloc v3 của `libmimalloc-sys` 0.1.49
/// trong `Cargo.lock` (`mi_option_show_errors = 0` … `mi_option_purge_delay = 15`,
/// `mi_option_allow_thp = 43`, `_mi_option_last = 47` — khớp hằng số đã xuất bản
/// trong `libmimalloc-sys/extended.rs`); feature biên dịch `no_thp` là chốt THP
/// chính, `mi_option_set` ở đây chỉ là chốt dự phòng runtime + purge_delay.
pub fn configure_allocator_options() {
    static CONFIGURED: AtomicBool = AtomicBool::new(false);
    if CONFIGURED.swap(true, Ordering::AcqRel) {
        return;
    }
    const MI_OPTION_PURGE_DELAY: std::ffi::c_int = 15;
    const MI_OPTION_ALLOW_THP: std::ffi::c_int = 43;
    unsafe {
        extern "C" {
            fn mi_option_set(option: std::ffi::c_int, value: std::ffi::c_long);
        }
        mi_option_set(MI_OPTION_PURGE_DELAY, 50);
        mi_option_set(MI_OPTION_ALLOW_THP, 0);
        #[cfg(target_os = "macos")]
        if std::env::var_os("MIMALLOC_ARENA_MAX_OBJECT_SIZE").is_none() {
            // mi_option_arena_max_object_size is specified in KiB.
            const MI_OPTION_ARENA_MAX_OBJECT_SIZE: std::ffi::c_int = 45;
            mi_option_set(MI_OPTION_ARENA_MAX_OBJECT_SIZE, 1024);
        }
    }
}

/// Buộc thu gom heap của luồng hiện tại (luồng UI chính khi đóng Lightbox / ẩn Tray).
pub fn collect_current_thread_force() {
    unsafe {
        extern "C" {
            fn mi_collect(force: bool);
        }
        mi_collect(true);
    }
}

/// Thu gom bộ nhớ nền qua mimalloc và allocator của hệ điều hành.
pub async fn purge_allocator_async() {
    let _ = crate::app::tokio_rt()
        .spawn_blocking(purge_allocator_memory)
        .await;
}

pub(crate) fn collect_ui_thread_soft() {
    unsafe {
        extern "C" {
            fn mi_collect(force: bool);
        }
        mi_collect(false);
    }
}

fn schedule_background_purge() {
    if BG_PURGE_INFLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    super::spawn_bg(async move {
        purge_allocator_async().await;
        BG_PURGE_INFLIGHT.store(false, Ordering::Release);
    });
}

/// Yêu cầu bộ cấp phát `mimalloc` (Rust) & `glibc` (SQLite/Mesa) trả ngay các trang RAM rảnh về OS.
pub fn purge_allocator_memory() {
    unsafe {
        extern "C" {
            fn mi_collect(force: bool);
        }
        mi_collect(true);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        let _ = malloc_trim(0);
    }
}

/// Xả ảnh HD Lightbox, vô hiệu hóa các tác vụ tải HD và xếp hàng giải phóng texture GPU.
pub fn clear_lightbox_hd() {
    let mut dropped = Vec::new();
    if let Ok(mut g) = cache().lock() {
        g.invalidate(RequestKind::Lightbox);
        g.lightbox_hd.clear(&mut dropped);
    }
    enqueue_drops(dropped);
}

/// Xả sạch ảnh HD Lightbox và hạ mềm phần cache media/filmstrip tích tụ sau khi đóng Lightbox:
/// - Vô hiệu hoá tác vụ tải HD đang chạy để ảnh không quay lại cache sau khi đóng.
/// - Giữ lại tối đa media `32 / 14 MB`, avatars `256 / 14 MB` gần nhất để quay về cửa sổ chat không chớp.
pub fn release_after_lightbox() {
    let mut dropped = Vec::new();
    if let Ok(mut g) = cache().lock() {
        g.invalidate(RequestKind::Lightbox);
        g.lightbox_hd.clear(&mut dropped);
        g.media.evict_over_limit(32, 14 * 1024 * 1024, &mut dropped);
        g.avatars.evict_over_limit(256, 14 * 1024 * 1024, &mut dropped);
    }
    enqueue_drops(dropped);
}

/// Thu gọn RAM có chọn lọc khi app ẩn xuống khay hệ thống:
/// - Xả sạch `lightbox_hd`/`hover_gif`, hạ media `10 / 4 MB`, avatars `120 / 6 MB`,
///   stickers `6 / 2 MB`, emojis `160 / 2 MB`; phần nóng nhất đủ để mở lại không chớp.
pub fn trim_for_tray() {
    let mut dropped = Vec::new();
    if let Ok(mut g) = cache().lock() {
        // Older queued previews must not undo this trim. Restore requests
        // the visible tiles again on the next paint.
        g.invalidate_all();
        g.lightbox_hd.clear(&mut dropped);
        g.media.evict_over_limit(10, 4 * 1024 * 1024, &mut dropped);
        g.evict_stickers(6, 2 * 1024 * 1024, &mut dropped);
        g.avatars.evict_over_limit(120, 6 * 1024 * 1024, &mut dropped);
        g.emojis.evict_over_limit(160, 2 * 1024 * 1024, &mut dropped);
        if let Some((_, sf)) = g.hover_gif.take() {
            dropped.extend(sf.frames.iter().cloned());
        }
    }
    enqueue_drops(dropped);
}

pub fn clear_cache() {
    clear_pools(false);
}

pub fn purge_for_background() {
    clear_pools(true);
}

fn clear_pools(include_emojis: bool) {
    if let Some(accents) = AVATAR_ACCENTS.get() {
        if let Ok(mut g) = accents.lock() {
            g.clear();
        }
    }
    let mut dropped = Vec::new();
    if let Ok(mut g) = cache().lock() {
        g.avatars.clear(&mut dropped);
        g.media.clear(&mut dropped);
        g.lightbox_hd.clear(&mut dropped);
        for (_, (sf, _, _)) in g.stickers.drain() {
            dropped.extend(sf.frames.iter().cloned());
        }
        g.stickers_bytes = 0;
        if let Some((_, sf)) = g.hover_gif.take() {
            dropped.extend(sf.frames.iter().cloned());
        }
        if include_emojis {
            g.emojis.clear(&mut dropped);
        }
        g.invalidate_all();
        g.failed.clear();
    }
    enqueue_drops(dropped);
}

/// Chuyển RGBA8 thành BGRA8 (định dạng nội bộ của `gpui::RenderImage`).
#[inline]
pub fn rgba_to_bgra_in_place(buf: &mut [u8]) {
    for px in buf.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
}

/// Tạo `Arc<RenderImage>` từ buffer RGBA8 (tự đảo sang BGRA).
pub fn render_image_from_rgba(
    width: u32,
    height: u32,
    mut rgba: Vec<u8>,
) -> Option<Arc<RenderImage>> {
    if width == 0 || height == 0 || rgba.len() < (width as usize * height as usize * 4) {
        return None;
    }
    rgba_to_bgra_in_place(&mut rgba);
    let img = RgbaImage::from_raw(width, height, rgba)?;
    let mut frames = SmallVec::<[Frame; 1]>::new();
    frames.push(Frame::new(img));
    Some(Arc::new(RenderImage::new(frames)))
}

/// Tạo `Arc<RenderImage>` từ khung RGB24 (từ `LiveVideoDecoder` của cuộc gọi 1-1 / nhóm).
pub fn render_image_from_rgb24(width: u32, height: u32, rgb: &[u8]) -> Option<Arc<RenderImage>> {
    let pixels = width as usize * height as usize;
    if pixels == 0 || rgb.len() < pixels * 3 {
        return None;
    }
    let mut bgra = Vec::with_capacity(pixels * 4);
    for px in rgb[..pixels * 3].chunks_exact(3) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }
    let img = RgbaImage::from_raw(width, height, bgra)?;
    let mut frames = SmallVec::<[Frame; 1]>::new();
    frames.push(Frame::new(img));
    Some(Arc::new(RenderImage::new(frames)))
}

/// Ngưỡng an toàn kết cấu GPU (Vulkan maxImageDimension2D tối thiểu 4096) và trần tổng số pixel
/// (~12 triệu pixel ≈ tối đa 48 MB BGRA, giữ 100% nguyên nét cho ảnh chụp màn hình/tài liệu dài
/// và ảnh 2K/4K, chỉ scale nhẹ ảnh camera siêu nặng 16–48MP).
const MAX_ORIG_GPU_DIM: u32 = 4096;
const MAX_ORIG_PIXELS: u64 = 12_000_000;

/// Giải mã PNG/JPEG/WebP/GIF bytes thành `Arc<RenderImage>` (không downscale, giữ nguyên pixel).
pub fn decode_bytes_to_render_image(bytes: &[u8], rotate_deg: u32) -> Option<Arc<RenderImage>> {
    decode_bytes_to_render_image_sized(bytes, 0, rotate_deg)
}

/// Giải mã PNG/JPEG/WebP/GIF bytes thành `Arc<RenderImage>` trong 1 lượt duy nhất (single-pass):
/// - `target_w == 0` (Lightbox): giữ NGUYÊN 100% độ phân giải gốc (chỉ giới hạn `MAX_ORIG_GPU_DIM`
///   4096px để tránh lỗi upload texture GPU).
/// - `target_w > 0`: downscale ngay trong RAM khi ảnh gốc rộng hơn `target_w` (không bao giờ upscale),
///   dùng `Triangle` cho avatar/thumb nhỏ (`≤ 256px`, nhanh gấp ~8× Lanczos3) và `CatmullRom` cho
///   preview chat (`> 256px`, chữ sắc nét và nhanh gấp ~4× Lanczos3).
pub fn decode_bytes_to_render_image_sized(
    bytes: &[u8],
    target_w: u32,
    rotate_deg: u32,
) -> Option<Arc<RenderImage>> {
    decode_bytes_to_render_image_sized_inner(bytes, target_w, rotate_deg, false)
}

/// Giải mã ảnh đại diện thành hình vuông 1:1 (cắt giữa nếu ảnh gốc không vuông) trước khi thu nhỏ
/// về `target_w × target_w`. Trong GPUI, `overflow_hidden` chỉ cắt hình chữ nhật còn `ObjectFit::Cover`
/// căn góc trên-trái nên ảnh không vuông với `rounded_full()` sẽ bị mất bo góc dưới/phải và lệch khung.
pub fn decode_avatar_bytes_to_render_image_sized(
    bytes: &[u8],
    target_w: u32,
) -> Option<Arc<RenderImage>> {
    decode_bytes_to_render_image_sized_inner(bytes, target_w, 0, true)
}

fn center_crop_rgba_to_square(rgba: RgbaImage) -> RgbaImage {
    let (w, h) = rgba.dimensions();
    if w == h || w == 0 || h == 0 {
        return rgba;
    }
    let side = w.min(h);
    let x = (w - side) / 2;
    let y = (h - side) / 2;
    image::imageops::crop_imm(&rgba, x, y, side, side).to_image()
}

fn decode_bytes_to_render_image_sized_inner(
    bytes: &[u8],
    target_w: u32,
    rotate_deg: u32,
    square_crop: bool,
) -> Option<Arc<RenderImage>> {
    if rotate_deg % 360 == 0 && is_gif(bytes) {
        return decode_gif(bytes, target_w, square_crop);
    }
    let dyn_img = load_image_with_limits(bytes)?;
    let dyn_img = match rotate_deg % 360 {
        90 => dyn_img.rotate90(),
        180 => dyn_img.rotate180(),
        270 => dyn_img.rotate270(),
        _ => dyn_img,
    };
    let dyn_img = if square_crop {
        let (iw, ih) = (dyn_img.width(), dyn_img.height());
        if iw != ih && iw > 0 && ih > 0 {
            let side = iw.min(ih);
            let x = (iw - side) / 2;
            let y = (ih - side) / 2;
            dyn_img.crop_imm(x, y, side, side)
        } else {
            dyn_img
        }
    } else {
        dyn_img
    };
    let (iw, ih) = (dyn_img.width(), dyn_img.height());
    let dyn_img = if target_w == 0 {
        let pixels = (iw as u64).saturating_mul(ih as u64);
        if pixels > MAX_ORIG_PIXELS || iw > MAX_ORIG_GPU_DIM || ih > MAX_ORIG_GPU_DIM {
            let scale_px = if pixels > MAX_ORIG_PIXELS {
                (MAX_ORIG_PIXELS as f64 / pixels as f64).sqrt()
            } else {
                1.0
            };
            let scale_dim = (MAX_ORIG_GPU_DIM as f64 / (iw.max(ih).max(1) as f64)).min(1.0);
            let scale = scale_px.min(scale_dim);
            let nw = ((iw as f64) * scale).round().max(1.0) as u32;
            let nh = ((ih as f64) * scale).round().max(1.0) as u32;
            dyn_img.resize(nw, nh, image::imageops::FilterType::CatmullRom)
        } else {
            dyn_img
        }
    } else {
        // Preview chat / thumbnail: giới hạn cả chiều ngang lẫn chiều cao (tránh ảnh chụp màn hình
        // siêu dài vd 800x12000 vượt giới hạn texture GPU 4096px hoặc chiếm 30+ MB RAM cho 1 preview).
        let target_w = target_w.min(MAX_ORIG_GPU_DIM);
        let max_h = target_w.saturating_mul(3).min(MAX_ORIG_GPU_DIM);
        if iw > target_w || ih > max_h {
            let filter = if target_w <= 256 {
                image::imageops::FilterType::Triangle
            } else {
                image::imageops::FilterType::CatmullRom
            };
            dyn_img.resize(target_w, max_h, filter)
        } else {
            dyn_img
        }
    };
    let rgba = dyn_img.into_rgba8();
    let (w, h) = rgba.dimensions();
    render_image_from_rgba(w, h, rgba.into_raw())
}

fn load_image_with_limits(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOCATION);
    reader.limits(limits);
    reader.decode().ok()
}

fn is_gif(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a")
}

fn gif_decoder(bytes: &[u8]) -> Option<image::codecs::gif::GifDecoder<std::io::Cursor<&[u8]>>> {
    use image::ImageDecoder as _;
    let mut decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    let pixels = (width as usize).checked_mul(height as usize)?;
    if pixels == 0 || pixels > MAX_GIF_CANVAS_PIXELS {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some((MAX_GIF_CANVAS_PIXELS * 4 * 3) as u64);
    decoder.set_limits(limits).ok()?;
    Some(decoder)
}

// Count image blocks without decompressing pixels. A known count lets short GIFs use the
// same frame dimensions and hover sampling as before while retaining one raw frame at a time.
fn gif_frame_count(bytes: &[u8]) -> Option<usize> {
    fn color_table_len(flags: u8) -> usize {
        if flags & 0x80 == 0 {
            0
        } else {
            3 * (2 << (flags & 7))
        }
    }

    fn skip_sub_blocks(mut bytes: &[u8]) -> Option<&[u8]> {
        loop {
            let (&len, rest) = bytes.split_first()?;
            if len == 0 {
                return Some(rest);
            }
            bytes = rest.get(usize::from(len)..)?;
        }
    }

    let flags = *bytes.get(10)?;
    let mut blocks = bytes.get((13 + color_table_len(flags))..)?;
    let mut frames = 0;
    loop {
        let (&tag, rest) = blocks.split_first()?;
        blocks = match tag {
            0x21 => skip_sub_blocks(rest.get(1..)?)?,
            0x2c => {
                frames += 1;
                if frames == MAX_GIF_FRAMES {
                    return Some(frames);
                }
                // Image descriptor, optional local palette, then LZW minimum code size.
                let flags = *rest.get(8)?;
                skip_sub_blocks(rest.get((10 + color_table_len(flags))..)?)?
            }
            0x3b => return Some(frames),
            _ => return None,
        };
    }
}

fn resize_gif_frame(
    rgba: RgbaImage,
    max_width: u32,
    max_height: u32,
    max_bytes: usize,
) -> RgbaImage {
    let (width, height) = rgba.dimensions();
    let width = f64::from(width);
    let height = f64::from(height);
    let scale = 1.0f64
        .min(f64::from(max_width) / width)
        .min(f64::from(max_height) / height)
        .min(((max_bytes / 4) as f64 / (width * height)).sqrt());
    if scale >= 1.0 {
        return rgba;
    }
    image::imageops::resize(
        &rgba,
        (width * scale).floor().max(1.0) as u32,
        (height * scale).floor().max(1.0) as u32,
        image::imageops::FilterType::Triangle,
    )
}

fn decode_gif(bytes: &[u8], target_w: u32, square_crop: bool) -> Option<Arc<RenderImage>> {
    use image::AnimationDecoder as _;
    let source = gif_decoder(bytes)?.into_frames();
    let is_thumb = target_w > 0 && target_w <= 256;
    let (frame_count, max_width, max_height) = if is_thumb {
        (1, target_w, target_w * 3)
    } else {
        let count = gif_frame_count(bytes).unwrap_or(MAX_GIF_FRAMES).max(1);
        let max_side = if target_w > 0 { target_w.min(480) } else { 540 };
        (count, max_side, max_side)
    };
    let mut frames = SmallVec::<[Frame; 1]>::new();
    for frame in source.take(frame_count).map_while(Result::ok) {
        let delay = if is_thumb {
            Delay::from_numer_denom_ms(0, 1)
        } else {
            frame.delay()
        };
        let mut rgba = frame.into_buffer();
        if square_crop {
            rgba = center_crop_rgba_to_square(rgba);
        }
        let mut rgba = resize_gif_frame(
            rgba,
            max_width,
            max_height,
            MAX_ANIM_GIF_BYTES / frame_count,
        );
        rgba_to_bgra_in_place(rgba.as_mut());
        frames.push(Frame::from_parts(rgba, 0, 0, delay));
    }
    (!frames.is_empty()).then(|| Arc::new(RenderImage::new(frames)))
}

fn decode_gif_hover(bytes: &[u8], target_w: u32) -> Option<Arc<StickerFrames>> {
    use image::AnimationDecoder as _;
    let source = gif_decoder(bytes)?.into_frames();
    let frame_count = gif_frame_count(bytes).unwrap_or(MAX_GIF_FRAMES);
    let step = if frame_count > 16 {
        (frame_count / 16).max(2)
    } else {
        1
    };
    let sampled_count = frame_count.div_ceil(step);
    if sampled_count <= 1 {
        return None;
    }
    // Advancing this iterator through skipped frames preserves GIF compositing and disposal.
    let mut frames = Vec::with_capacity(sampled_count);
    let mut delay_ms = 80;
    let max_width = if target_w == 0 {
        MAX_ORIG_GPU_DIM
    } else {
        target_w.min(MAX_ORIG_GPU_DIM)
    };
    for frame in source.take(frame_count).map_while(Result::ok).step_by(step) {
        if frames.is_empty() {
            let (num, den) = frame.delay().numer_denom_ms();
            let delay = num / den.max(1);
            delay_ms = (delay.max(40).saturating_mul(step as u32)).clamp(50, 220);
        }
        let max_bytes = MAX_ANIM_GIF_BYTES / sampled_count;
        let mut rgba =
            resize_gif_frame(frame.into_buffer(), max_width, MAX_ORIG_GPU_DIM, max_bytes);
        rgba_to_bgra_in_place(rgba.as_mut());
        let mut result = SmallVec::<[Frame; 1]>::new();
        result.push(Frame::new(rgba));
        frames.push(Arc::new(RenderImage::new(result)));
    }
    (frames.len() > 1).then(|| Arc::new(StickerFrames { frames, delay_ms }))
}

/// Viền đệm trong suốt (px) bọc quanh mỗi khung hình sticker để triệt tiêu lỗi tràn
/// texture atlas (bilinear bleed tạo vạch dọc/ngang 1px) trên shader `gpui-pre-wgpu`.
const STICKER_ATLAS_PAD: u32 = 2;

fn pad_bgra_transparent(src: &RgbaImage, pad: u32) -> RgbaImage {
    if pad == 0 {
        return src.clone();
    }
    let (w, h) = src.dimensions();
    let nw = w + pad * 2;
    let nh = h + pad * 2;
    let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
    let src_raw = src.as_raw();
    let row_bytes = (w as usize) * 4;
    let dst_stride = (nw as usize) * 4;
    let x_off = (pad as usize) * 4;
    for y in 0..(h as usize) {
        let s0 = y * row_bytes;
        let d0 = (y + pad as usize) * dst_stride + x_off;
        out[d0..d0 + row_bytes].copy_from_slice(&src_raw[s0..s0 + row_bytes]);
    }
    RgbaImage::from_raw(nw, nh, out).unwrap_or_else(|| src.clone())
}

// Include transparent atlas padding and the minimum charge per frame. An
// oversized animation would otherwise evict itself and start loading again.
fn sticker_frames_fit(width: u32, height: u32, count: usize) -> bool {
    let pad = 2 * STICKER_ATLAS_PAD;
    let padded = u64::from(width.saturating_add(pad))
        .saturating_mul(u64::from(height.saturating_add(pad)))
        .saturating_mul(4);
    padded.max(4096).saturating_mul(count as u64) <= MAX_STICKER_BYTES as u64
}

/// Cắt sprite sheet sticker ngang thành nhiều `Frame` để GPUI tự chạy animation.
pub fn decode_sprite_sticker(
    bytes: &[u8],
    total_frames: usize,
    duration_ms: u32,
) -> Option<Arc<RenderImage>> {
    if total_frames <= 1 {
        return decode_bytes_to_render_image(bytes, 0);
    }
    let dyn_img = load_image_with_limits(bytes)?;
    let rgba = dyn_img.into_rgba8();
    let (full_w, full_h) = rgba.dimensions();
    let frame_w = full_w / (total_frames as u32).max(1);
    if frame_w == 0 || full_h == 0 || !sticker_frames_fit(frame_w, full_h, total_frames) {
        return None;
    }
    let per_frame_ms = (duration_ms / total_frames as u32).clamp(40, 250);
    let delay = Delay::from_numer_denom_ms(per_frame_ms, 1);
    let mut frames = SmallVec::<[Frame; 1]>::with_capacity(total_frames);
    for idx in 0..total_frames {
        let x0 = idx as u32 * frame_w;
        let sub = image::imageops::crop_imm(&rgba, x0, 0, frame_w, full_h).to_image();
        let mut raw = sub.into_raw();
        rgba_to_bgra_in_place(&mut raw);
        if let Some(bgra_img) = RgbaImage::from_raw(frame_w, full_h, raw) {
            let padded = pad_bgra_transparent(&bgra_img, STICKER_ATLAS_PAD);
            frames.push(Frame::from_parts(padded, 0, 0, delay));
        }
    }
    if frames.is_empty() {
        None
    } else {
        Some(Arc::new(RenderImage::new(frames)))
    }
}

/// Logo Zalux nhúng sẵn dạng `Arc<RenderImage>`.
pub fn zalux_logo() -> Option<Arc<RenderImage>> {
    LOGO_IMG
        .get_or_init(|| decode_bytes_to_render_image(include_bytes!("../../assets/zalux.png"), 0))
        .clone()
}

const MAX_FAILED_ENTRIES: usize = 512;

fn record_failed(failed: &mut HashMap<String, (std::time::Instant, u8)>, key: String) {
    if failed.len() >= MAX_FAILED_ENTRIES && !failed.contains_key(&key) {
        failed.retain(|_, (ts, _)| ts.elapsed().as_secs() < FAIL_BACKOFF_SECS);
        if failed.len() >= MAX_FAILED_ENTRIES {
            let mut entries: Vec<(String, std::time::Instant)> =
                failed.iter().map(|(k, (ts, _))| (k.clone(), *ts)).collect();
            entries.sort_by_key(|(_, ts)| *ts);
            let drop_n = entries.len() / 2;
            for (k, _) in entries.into_iter().take(drop_n) {
                failed.remove(&k);
            }
        }
    }
    let retries = failed.get(&key).map(|(_, n)| *n).unwrap_or(0);
    failed.insert(key, (std::time::Instant::now(), retries.saturating_add(1)));
}

fn pool_for(width: u32, square_crop: bool) -> Pool {
    if width == 0 {
        Pool::LightboxHd
    } else if square_crop || width <= 160 {
        Pool::Avatar
    } else {
        Pool::Media
    }
}

/// Tra nhanh ảnh đã có sẵn trong RAM cache theo key `(src, width, rotate_deg)`.
pub fn get_cached(src: &str, width: u32, rotate_deg: u32) -> Option<Arc<RenderImage>> {
    get_cached_inner(src, width, rotate_deg, false, false)
}

/// Tra nhanh ảnh đại diện (đã cắt vuông 1:1) trong RAM cache.
pub fn get_cached_avatar(src: &str, width: u32) -> Option<Arc<RenderImage>> {
    get_cached_inner(src, width, 0, true, false)
}

/// Màu nhấn mặc định (titanium-slate) khi ảnh đại diện thuần đen trắng / đơn sắc.
pub const MONOCHROME_AVATAR_ACCENT_RGB: u32 = 0x7c93b6;

/// Trích màu chủ đạo rực rỡ nhất (0x00RRGGBB) từ buffer BGRA8 của ảnh đại diện.
/// Dùng histogram 24 cung màu (15°/cung) có trọng số độ bão hoà & độ sáng để bỏ qua
/// nền đen/trắng, sau đó hiệu chỉnh HSV trong dải sang trọng dễ đọc cho HUD thông báo.
pub fn extract_vibrant_rgb_from_bgra(bgra: &[u8]) -> u32 {
    let total_px = bgra.len() / 4;
    if total_px == 0 {
        return MONOCHROME_AVATAR_ACCENT_RGB;
    }
    let step = (total_px / 320).max(1);
    #[derive(Clone, Copy, Default)]
    struct Bin {
        w: f32,
        r: f32,
        g: f32,
        b: f32,
    }
    let mut bins = [Bin::default(); 24];
    let mut chromatic_w = 0.0f32;
    let mut valid_count = 0u32;

    let mut idx = 0usize;
    while idx < total_px {
        let off = idx * 4;
        let b = bgra[off];
        let g = bgra[off + 1];
        let r = bgra[off + 2];
        let a = bgra[off + 3];
        idx += step;
        if a < 128 {
            continue;
        }
        valid_count += 1;
        let rgb = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
        let (h, s, v) = crate::ui::theme::rgb_to_hsv(rgb);
        if v < 0.14 || (v > 0.96 && s < 0.10) {
            continue;
        }
        if s < 0.10 {
            continue;
        }
        let bin = ((h / 15.0) as usize).min(23);
        let v_weight = (1.0 - (v - 0.62).abs() * 0.65).max(0.25);
        let w = s.powf(1.2) * v_weight;
        bins[bin].w += w;
        bins[bin].r += (r as f32) * w;
        bins[bin].g += (g as f32) * w;
        bins[bin].b += (b as f32) * w;
        chromatic_w += w;
    }

    if valid_count == 0 || chromatic_w < (valid_count as f32) * 0.035 {
        return MONOCHROME_AVATAR_ACCENT_RGB;
    }

    let mut best = 0usize;
    let mut best_score = -1.0f32;
    for i in 0..24 {
        let prev = bins[(i + 23) % 24].w;
        let next = bins[(i + 1) % 24].w;
        let score = bins[i].w + 0.25 * (prev + next);
        if score > best_score {
            best_score = score;
            best = i;
        }
    }

    let prev_i = (best + 23) % 24;
    let next_i = (best + 1) % 24;
    let total_w = bins[best].w + 0.35 * (bins[prev_i].w + bins[next_i].w);
    if total_w <= 1e-6 {
        return MONOCHROME_AVATAR_ACCENT_RGB;
    }
    let avg_r = ((bins[best].r + 0.35 * (bins[prev_i].r + bins[next_i].r)) / total_w)
        .round()
        .clamp(0.0, 255.0) as u32;
    let avg_g = ((bins[best].g + 0.35 * (bins[prev_i].g + bins[next_i].g)) / total_w)
        .round()
        .clamp(0.0, 255.0) as u32;
    let avg_b = ((bins[best].b + 0.35 * (bins[prev_i].b + bins[next_i].b)) / total_w)
        .round()
        .clamp(0.0, 255.0) as u32;
    let (h, s, v) = crate::ui::theme::rgb_to_hsv((avg_r << 16) | (avg_g << 8) | avg_b);
    crate::ui::theme::hsv_to_rgb(h, s.clamp(0.46, 0.86), v.clamp(0.72, 0.94))
}

/// Tra màu chủ đạo đã trích xuất (gắn chặt vòng đời với `Arc<RenderImage>` trong avatar LRU).
pub fn avatar_dominant_rgb(src: &str, width_hint: u32) -> Option<u32> {
    let clean = src.trim();
    if clean.is_empty() || clean.ends_with("/default") {
        return None;
    }
    let img = get_cached_avatar(clean, width_hint)?;
    let img_ptr = Arc::as_ptr(&img) as usize;
    if clean.starts_with("data:image/") {
        return img.as_bytes(0).map(extract_vibrant_rgb_from_bgra);
    }
    let key = make_key(clean, width_hint, 0, true);
    let accent_map = AVATAR_ACCENTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(g) = accent_map.lock() {
        if let Some(&(cached_ptr, rgb)) = g.get(&key) {
            if cached_ptr == img_ptr {
                return Some(rgb);
            }
        }
    }
    let bytes = img.as_bytes(0)?;
    let rgb = extract_vibrant_rgb_from_bgra(bytes);
    if let Ok(mut g) = accent_map.lock() {
        if g.len() >= MAX_AVATAR_ENTRIES {
            g.clear();
        }
        g.insert(key, (img_ptr, rgb));
    }
    Some(rgb)
}

fn decode_base64_lenient(raw: &str) -> Option<Vec<u8>> {
    let trimmed = raw.trim();
    if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
        return Some(b);
    }
    let clean: String = trimmed.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&clean)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&clean))
        .ok()
}

fn get_cached_inner(
    src: &str,
    width: u32,
    rotate_deg: u32,
    square_crop: bool,
    chat_preview: bool,
) -> Option<Arc<RenderImage>> {
    if src.is_empty() {
        return None;
    }
    let (key, pool) = image_cache_slot(src, width, rotate_deg, square_crop, chat_preview);
    cache().lock().ok()?.pool_mut(pool).get(&key, next_tick())
}

pub fn get_cached_chat_preview(src: &str, width: u32, rotate_deg: u32) -> Option<Arc<RenderImage>> {
    get_cached_inner(src, width, rotate_deg, false, true)
}

/// Kiểm tra nhanh xem khoá ảnh đang nằm trong khoảng thời gian backoff lỗi hay không.
pub fn is_in_fail_backoff(src: &str, width: u32, rotate_deg: u32, square_crop: bool) -> bool {
    src.is_empty() || key_in_fail_backoff(&make_key(src, width, rotate_deg, square_crop))
}

pub fn is_chat_preview_in_fail_backoff(src: &str, width: u32, rotate_deg: u32) -> bool {
    src.is_empty() || key_in_fail_backoff(&image_cache_slot(src, width, rotate_deg, false, true).0)
}

fn key_in_fail_backoff(key: &str) -> bool {
    cache()
        .lock()
        .ok()
        .and_then(|g| {
            g.failed
                .get(key)
                .map(|(ts, _)| ts.elapsed().as_secs() < FAIL_BACKOFF_SECS)
        })
        .unwrap_or(false)
}

/// Kiểm tra nhanh xem khoá ô emoji đang nằm trong khoảng thời gian backoff lỗi hay không.
pub fn is_emoji_in_fail_backoff(pos: &str) -> bool {
    if pos.trim().is_empty() {
        return true;
    }
    let key = format!("emoji:{pos}");
    cache()
        .lock()
        .ok()
        .and_then(|g| g.failed.get(&key).map(|(ts, _)| ts.elapsed().as_secs() < FAIL_BACKOFF_SECS))
        .unwrap_or(false)
}

/// Đảm bảo ảnh được tải bất đồng bộ trên Tokio pool; trả `Some` nếu đã nằm trong RAM,
/// hoặc đăng ký `on_ready` (gọi khi xong; nếu key đang inflight vẫn không tải trùng).
pub fn request_image(
    src: String,
    width: u32,
    rotate_deg: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    request_image_inner(src, width, rotate_deg, false, false, on_ready)
}

/// Đảm bảo ảnh đại diện được tải & cắt vuông 1:1 bất đồng bộ trên Tokio pool.
pub fn request_avatar_image(
    src: String,
    width: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    request_image_inner(src, width, 0, true, false, on_ready)
}

pub fn request_chat_preview(
    src: String,
    width: u32,
    rotate_deg: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    request_image_inner(src, width, rotate_deg, false, true, on_ready)
}

fn request_is_current(key: &str, id: RequestId) -> bool {
    let Ok(mut g) = cache().lock() else {
        return false;
    };
    let current = g.inflight.get(key).is_some_and(|request| request.id == id);
    if current && id.session_gen != api::current_session_gen() {
        g.inflight.remove(key);
        return false;
    }
    current
}

struct MediaPermit {
    _permit: OwnedSemaphorePermit,
    _avatar: Option<OwnedSemaphorePermit>,
}

async fn acquire_media_permit(key: &str, id: RequestId, pool: Pool) -> Option<Arc<MediaPermit>> {
    static MEDIA_SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    static AVATAR_SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    if !request_is_current(key, id) {
        return None;
    }
    // Reserve room for chat photos and HD media when a list queues many slow avatars.
    let avatar = if pool == Pool::Avatar {
        let sem = AVATAR_SEM.get_or_init(|| Arc::new(Semaphore::new(1)));
        let permit = Arc::clone(sem).acquire_owned().await.ok()?;
        if !request_is_current(key, id) {
            return None;
        }
        Some(permit)
    } else {
        None
    };
    let sem = MEDIA_SEM.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_MEDIA_JOBS)));
    let permit = Arc::clone(sem).acquire_owned().await.ok()?;
    request_is_current(key, id).then(|| {
        Arc::new(MediaPermit {
            _permit: permit,
            _avatar: avatar,
        })
    })
}

async fn decode_on_worker<T: Send + 'static>(
    permit: &Arc<MediaPermit>,
    decode: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    // A cancelled async caller drops its handle, while a running blocking task keeps its permit.
    let permit = Arc::clone(permit);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        MEDIA_DECODES.fetch_add(1, Ordering::Relaxed);
        decode()
    })
    .await
    .ok()
    .flatten()
}

fn request_image_inner(
    src: String,
    width: u32,
    rotate_deg: u32,
    square_crop: bool,
    chat_preview: bool,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    if src.is_empty() {
        return None;
    }
    let (key, pool) = image_cache_slot(&src, width, rotate_deg, square_crop, chat_preview);
    let id = {
        let mut g = cache().lock().ok()?;
        if let Some(hit) = g.pool_mut(pool).get(&key, next_tick()) {
            return Some(hit);
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        let kind = if pool == Pool::LightboxHd {
            RequestKind::Lightbox
        } else {
            RequestKind::Shared
        };
        g.start_request(
            &key,
            kind,
            2,
            api::current_session_gen(),
            Box::new(on_ready),
        )?
    };

    super::spawn_bg(async move {
        let Some(permit) = acquire_media_permit(&key, id, pool).await else {
            return;
        };
        let bytes = fetch_raw_bytes(&src, width).await;
        if !request_is_current(&key, id) {
            return;
        }
        let decoded = match bytes {
            Some(b) => {
                decode_on_worker(&permit, move || {
                    decode_bytes_to_render_image_sized_inner(&b, width, rotate_deg, square_crop)
                })
                .await
            }
            None => None,
        };
        let mut dropped = Vec::new();
        let waiters = if let Ok(mut g) = cache().lock() {
            let Some(ws) = g.finish_request(&key, id, api::current_session_gen()) else {
                return;
            };
            if let Some(img) = decoded {
                g.failed.remove(&key);
                g.pool_mut(pool)
                    .insert(key.clone(), img, next_tick(), &mut dropped);
                ws
            } else {
                record_failed(&mut g.failed, key.clone());
                Vec::new()
            }
        } else {
            Vec::new()
        };
        enqueue_drops(dropped);
        for cb in waiters {
            cb(key.clone());
        }
    });
    None
}

/// Tra nhanh ô emoji đã có trong RAM cache (không chạm đĩa / không giải mã trên luồng UI).
pub fn get_cached_emoji_cell(pos: &str) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    let key = format!("emoji:{pos}");
    let t = next_tick();
    cache().lock().ok()?.emojis.get(&key, t)
}

/// Yêu cầu giải mã ô emoji Zalo bất đồng bộ (không chặn luồng UI GPUI khi mở picker 1000+ emoji).
pub fn request_emoji_cell(
    pos: String,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    if let Some(hit) = get_cached_emoji_cell(&pos) {
        return Some(hit);
    }
    let key = format!("emoji:{pos}");
    let id = {
        let mut g = cache().lock().ok()?;
        if let Some(hit) = g.emojis.get(&key, next_tick()) {
            return Some(hit);
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        g.start_request(
            &key,
            RequestKind::Shared,
            2,
            api::current_session_gen(),
            Box::new(on_ready),
        )?
    };
    let key_bg = key.clone();
    super::spawn_bg(async move {
        static EMOJI_SEM: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
        let sem =
            EMOJI_SEM.get_or_init(|| tokio::sync::Semaphore::new(MAX_CONCURRENT_EMOJI_DECODES));
        let Ok(permit) = sem.acquire().await else {
            return;
        };
        if !request_is_current(&key_bg, id) {
            return;
        }
        let decoded = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let png = api::emoji_cell_png_for_pos(&pos)?;
            decode_bytes_to_render_image_sized(&png, 64, 0)
        })
        .await
        .ok()
        .flatten();
        let mut dropped = Vec::new();
        let waiters = if let Ok(mut g) = cache().lock() {
            let Some(ws) = g.finish_request(&key_bg, id, api::current_session_gen()) else {
                return;
            };
            if let Some(img) = decoded {
                g.failed.remove(&key_bg);
                g.emojis
                    .insert(key_bg.clone(), img, next_tick(), &mut dropped);
                ws
            } else {
                record_failed(&mut g.failed, key_bg.clone());
                Vec::new()
            }
        } else {
            Vec::new()
        };
        enqueue_drops(dropped);
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

/// Giảm bão hoà màu (~86%) nhưng giữ nguyên 100% chi tiết, khối 3D, nét mắt/miệng và độ mượt
/// gốc của emoji Zalo cho nút thả cảm xúc nhanh:
/// - Giữ lại 14% sắc màu gốc để icon tự nhiên, không bị xám chết hay méo nét.
/// - Chế độ Tối: nâng nhẹ gamma (`0.84`) giúp các emoji tông đậm (tim đỏ, like xanh) vẫn rõ nét
///   trên nút tròn tối mà không làm mờ chi tiết mắt/miệng.
/// - Chế độ Sáng: giữ nguyên dải sáng gốc (`gamma = 1.0`), chỉ giảm bão hoà để phân biệt tức thì
///   với cảm xúc đã thả có màu rực rỡ.
pub(crate) fn desaturate_emoji_rgba_in_place(rgba: &mut [u8], is_dark: bool) {
    const KEEP_SAT: f32 = 0.14;
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            continue;
        }
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let gray = 0.299 * r + 0.587 * g + 0.114 * b;
        let mut nr = gray + (r - gray) * KEEP_SAT;
        let mut ng = gray + (g - gray) * KEEP_SAT;
        let mut nb = gray + (b - gray) * KEEP_SAT;
        if is_dark {
            nr = nr.clamp(0.0, 1.0).powf(0.84);
            ng = ng.clamp(0.0, 1.0).powf(0.84);
            nb = nb.clamp(0.0, 1.0).powf(0.84);
        }
        px[0] = (nr.clamp(0.0, 1.0) * 255.0).round() as u8;
        px[1] = (ng.clamp(0.0, 1.0) * 255.0).round() as u8;
        px[2] = (nb.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

fn decode_monochrome_emoji_png(png: &[u8], target_max: u32, is_dark: bool) -> Option<Arc<RenderImage>> {
    let img = image::load_from_memory(png).ok()?;
    let scaled = if target_max > 0 && (img.width() > target_max || img.height() > target_max) {
        img.resize(target_max, target_max, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let rgba = scaled.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut raw = rgba.into_raw();
    desaturate_emoji_rgba_in_place(&mut raw, is_dark);
    render_image_from_rgba(w, h, raw)
}

fn monochrome_emoji_key(pos: &str, is_dark: bool) -> String {
    format!("emoji-desat:{}:{pos}", if is_dark { "d" } else { "l" })
}

/// Tra nhanh bản đơn sắc (Tối/Sáng) của ô emoji đã có trong RAM cache.
pub fn get_cached_monochrome_emoji_cell(pos: &str, is_dark: bool) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    let key = monochrome_emoji_key(pos, is_dark);
    let t = next_tick();
    cache().lock().ok()?.emojis.get(&key, t)
}

/// Yêu cầu giải mã bản đơn sắc (trắng bạc trên nền tối / xám đá trên nền sáng) của ô emoji Zalo
/// bất đồng bộ để nút thả cảm xúc nhanh hiển thị đúng biểu tượng mặc định mà không gây nhầm đã thả.
pub fn request_monochrome_emoji_cell(
    pos: String,
    is_dark: bool,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    if let Some(hit) = get_cached_monochrome_emoji_cell(&pos, is_dark) {
        return Some(hit);
    }
    let key = monochrome_emoji_key(&pos, is_dark);
    let id = {
        let mut g = cache().lock().ok()?;
        if let Some(hit) = g.emojis.get(&key, next_tick()) {
            return Some(hit);
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        g.start_request(
            &key,
            RequestKind::Shared,
            2,
            api::current_session_gen(),
            Box::new(on_ready),
        )?
    };
    let key_bg = key.clone();
    super::spawn_bg(async move {
        static MONO_EMOJI_SEM: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
        let sem = MONO_EMOJI_SEM
            .get_or_init(|| tokio::sync::Semaphore::new(MAX_CONCURRENT_EMOJI_DECODES));
        let Ok(permit) = sem.acquire().await else {
            return;
        };
        if !request_is_current(&key_bg, id) {
            return;
        }
        let decoded = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let png = api::emoji_cell_png_for_pos(&pos)?;
            decode_monochrome_emoji_png(&png, 64, is_dark)
        })
        .await
        .ok()
        .flatten();
        let mut dropped = Vec::new();
        let waiters = if let Ok(mut g) = cache().lock() {
            let Some(ws) = g.finish_request(&key_bg, id, api::current_session_gen()) else {
                return;
            };
            if let Some(img) = decoded {
                g.failed.remove(&key_bg);
                g.emojis
                    .insert(key_bg.clone(), img, next_tick(), &mut dropped);
                ws
            } else {
                record_failed(&mut g.failed, key_bg.clone());
                Vec::new()
            }
        } else {
            Vec::new()
        };
        enqueue_drops(dropped);
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

/// Lấy ảnh ô emoji Zalo theo chuỗi `pos` dạng CSS phần trăm (vd `"12.00% 45.00%"`),
/// dùng `api::emoji_cell_png_for_pos` theo đúng bảng lưới `EMOJI_SPRITE_META`.
pub fn emoji_cell_image(pos: &str) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    let key = format!("emoji:{pos}");
    let t = next_tick();
    if let Ok(mut g) = cache().lock() {
        if let Some(img) = g.emojis.get(&key, t) {
            return Some(img);
        }
    }
    let png = api::emoji_cell_png_for_pos(pos)?;
    let img = decode_bytes_to_render_image_sized(&png, 48, 0)?;
    let mut dropped = Vec::new();
    if let Ok(mut g) = cache().lock() {
        g.emojis.insert(key, img.clone(), t, &mut dropped);
    }
    enqueue_drops(dropped);
    Some(img)
}

/// Giải mã các khung hình riêng lẻ của ĐÚNG 1 GIF đang rê chuột (single-frame-at-a-time)
/// để phát mượt khi hover mà không bao giờ làm tràn GPUI Polychrome GPU texture atlas.
pub fn request_gif_hover_frames(
    src: String,
    target_w: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<StickerFrames>> {
    if src.trim().is_empty() {
        return None;
    }
    let key = format!("gifhover:{target_w}:{src}");
    let id = {
        let mut g = cache().lock().ok()?;
        if let Some((ref k, ref sf)) = g.hover_gif {
            if k == &key {
                CACHE_HITS.fetch_add(1, Ordering::Relaxed);
                return Some(sf.clone());
            }
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        g.start_request(
            &key,
            RequestKind::Hover,
            2,
            api::current_session_gen(),
            Box::new(on_ready),
        )?
    };
    let key_bg = key.clone();
    super::spawn_bg(async move {
        let Some(permit) = acquire_media_permit(&key_bg, id, Pool::Media).await else {
            return;
        };
        let bytes = fetch_raw_bytes(&src, target_w).await;
        if !request_is_current(&key_bg, id) {
            return;
        }
        let decoded = match bytes {
            Some(bytes) => {
                decode_on_worker(&permit, move || decode_gif_hover(&bytes, target_w)).await
            }
            None => None,
        };
        let mut dropped = Vec::new();
        let waiters = if let Ok(mut g) = cache().lock() {
            let Some(ws) = g.finish_request(&key_bg, id, api::current_session_gen()) else {
                return;
            };
            if let Some(sf) = decoded {
                g.failed.remove(&key_bg);
                if let Some((_, old_sf)) = g.hover_gif.replace((key_bg.clone(), sf)) {
                    dropped.extend(old_sf.frames.iter().cloned());
                }
            } else {
                record_failed(&mut g.failed, key_bg.clone());
            }
            ws
        } else {
            Vec::new()
        };
        enqueue_drops(dropped);
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

/// Xoá GIF hover khỏi slot khi rời chuột hoặc đóng Picker để trả VRAM ngay.
pub fn clear_gif_hover_frames() {
    let mut dropped = Vec::new();
    if let Ok(mut g) = cache().lock() {
        g.invalidate(RequestKind::Hover);
        if let Some((_, sf)) = g.hover_gif.take() {
            dropped.extend(sf.frames.iter().cloned());
        }
    }
    enqueue_drops(dropped);
}

/// Giải mã sprite sheet ngang hoặc ảnh GIF/WebP/PNG thành danh sách từng khung hình độc lập `StickerFrames`.
fn decode_sticker_frames_from_sprite(bytes: &[u8], total_frames: usize) -> Option<Arc<StickerFrames>> {
    let dyn_img = load_image_with_limits(bytes)?;
    let rgba = dyn_img.into_rgba8();
    let (full_w, full_h) = rgba.dimensions();
    let count = total_frames.max(1);
    let frame_w = full_w / (count as u32).max(1);
    if frame_w == 0 || full_h == 0 || !sticker_frames_fit(frame_w, full_h, count) {
        return None;
    }
    let mut frames = Vec::with_capacity(count);
    for idx in 0..count {
        let x0 = idx as u32 * frame_w;
        let sub = image::imageops::crop_imm(&rgba, x0, 0, frame_w, full_h).to_image();
        let mut raw = sub.into_raw();
        rgba_to_bgra_in_place(&mut raw);
        if let Some(bgra_img) = RgbaImage::from_raw(frame_w, full_h, raw) {
            let padded = pad_bgra_transparent(&bgra_img, STICKER_ATLAS_PAD);
            let mut sv = SmallVec::<[Frame; 1]>::new();
            sv.push(Frame::new(padded));
            frames.push(Arc::new(RenderImage::new(sv)));
        }
    }
    if frames.is_empty() {
        return None;
    }
    let delay_ms = (1000 / (count as u32).clamp(6, 15)).clamp(65, 120);
    Some(Arc::new(StickerFrames { frames, delay_ms }))
}

fn decode_sticker_frames_from_bytes(bytes: &[u8]) -> Option<Arc<StickerFrames>> {
    if is_gif(bytes) {
        use image::AnimationDecoder as _;
        if let Some(dec) = gif_decoder(bytes) {
            let mut frames = Vec::new();
            let mut delay_ms = 85u32;
            for mut f in dec.into_frames().take(48).map_while(Result::ok) {
                let (num, den) = f.delay().numer_denom_ms();
                if num > 0 && den > 0 {
                    delay_ms = (num / den).clamp(45, 220);
                }
                let buf = f.buffer_mut();
                if !sticker_frames_fit(buf.width(), buf.height(), frames.len() + 1) {
                    // Fall back to a poster rather than retaining a partial animation.
                    frames.truncate(1);
                    break;
                }
                rgba_to_bgra_in_place(buf.as_mut());
                let padded = pad_bgra_transparent(buf, STICKER_ATLAS_PAD);
                let mut sv = SmallVec::<[Frame; 1]>::new();
                sv.push(Frame::new(padded));
                frames.push(Arc::new(RenderImage::new(sv)));
            }
            if !frames.is_empty() {
                return Some(Arc::new(StickerFrames { frames, delay_ms }));
            }
        }
    }
    let dyn_img = load_image_with_limits(bytes)?;
    let rgba = dyn_img.into_rgba8();
    let (w, h) = rgba.dimensions();
    if !sticker_frames_fit(w, h, 1) {
        return None;
    }
    let mut raw = rgba.into_raw();
    rgba_to_bgra_in_place(&mut raw);
    let bgra_img = RgbaImage::from_raw(w, h, raw)?;
    let padded = pad_bgra_transparent(&bgra_img, STICKER_ATLAS_PAD);
    let mut sv = SmallVec::<[Frame; 1]>::new();
    sv.push(Frame::new(padded));
    let single = Arc::new(RenderImage::new(sv));
    Some(Arc::new(StickerFrames {
        frames: vec![single],
        delay_ms: 90,
    }))
}

/// Tra nhanh bộ khung hình sticker đã có sẵn trong RAM.
pub fn get_cached_sticker_frames(sticker_id: i64, size: u32) -> Option<Arc<StickerFrames>> {
    if sticker_id <= 0 {
        return None;
    }
    let key = format!("sticker-frames:{sticker_id}:{size}");
    let t = next_tick();
    let mut g = cache().lock().ok()?;
    if let Some((sf, _, last)) = g.stickers.get_mut(&key) {
        *last = t;
        CACHE_HITS.fetch_add(1, Ordering::Relaxed);
        return Some(sf.clone());
    }
    None
}

/// Yêu cầu tải sticker dạng từng khung hình (`StickerFrames`) bất đồng bộ:
/// - Ưu tiên sprite sheet động trực tiếp (`api::sticker_sprite_raw_bytes`, không qua base64)
/// - Fallback sticker WebP/PNG/GIF cỡ chuẩn `130`
/// - Tự động thử lại tối đa 2 lần sau 2.2s nếu lỗi mạng thoáng qua (không bao giờ kẹt chờ hover!).
pub fn request_sticker_frames(
    sticker_id: i64,
    size: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<StickerFrames>> {
    if sticker_id <= 0 {
        return None;
    }
    let key = format!("sticker-frames:{sticker_id}:{size}");
    let t = next_tick();
    let id = {
        let mut g = cache().lock().ok()?;
        if let Some((hit, _, last)) = g.stickers.get_mut(&key) {
            *last = t;
            CACHE_HITS.fetch_add(1, Ordering::Relaxed);
            return Some(hit.clone());
        }
        if let Some((ts, retries)) = g.failed.get(&key) {
            let wait_secs = if *retries >= 2 { FAIL_BACKOFF_SECS } else { 2 };
            if ts.elapsed().as_secs() < wait_secs {
                return None;
            }
        }
        g.start_request(
            &key,
            RequestKind::Shared,
            4,
            api::current_session_gen(),
            Box::new(on_ready),
        )?
    };
    let key_bg = key.clone();
    super::spawn_bg(async move {
        let Some(permit) = acquire_media_permit(&key_bg, id, Pool::Media).await else {
            return;
        };
        let mut decoded = None;
        let sprite = api::sticker_sprite_raw_bytes(sticker_id).await;
        if !request_is_current(&key_bg, id) {
            return;
        }
        if let Some((bytes, frames)) = sprite {
            if frames > 1 && bytes.len() <= MAX_COMPRESSED_MEDIA_BYTES {
                decoded = decode_on_worker(&permit, move || {
                    decode_sticker_frames_from_sprite(&bytes, frames as usize)
                })
                .await;
            }
        }
        if decoded.is_none() && request_is_current(&key_bg, id) {
            let cdn_size = if matches!(size, 100 | 130 | 240) { size } else { 130 };
            let url = api::sticker_url(sticker_id, cdn_size);
            if let Some(bytes) = fetch_raw_bytes(&url, cdn_size).await {
                if request_is_current(&key_bg, id) {
                    decoded =
                        decode_on_worker(&permit, move || decode_sticker_frames_from_bytes(&bytes))
                            .await;
                }
            }
        }
        let mut dropped = Vec::new();
        let (waiters, retry_needed) = if let Ok(mut g) = cache().lock() {
            let Some(ws) = g.finish_request(&key_bg, id, api::current_session_gen()) else {
                return;
            };
            if let Some(sf) = decoded {
                g.failed.remove(&key_bg);
                g.insert_sticker(key_bg.clone(), sf, next_tick(), &mut dropped);
                (ws, false)
            } else {
                let retries = g.failed.get(&key_bg).map(|(_, n)| *n).unwrap_or(0);
                let next_r = retries.saturating_add(1);
                g.failed
                    .insert(key_bg.clone(), (std::time::Instant::now(), next_r));
                (ws, next_r <= 2)
            }
        } else {
            (Vec::new(), false)
        };
        enqueue_drops(dropped);
        drop(permit);
        if retry_needed {
            // Đợi 2.2s rồi đánh thức UI tự retry tải lại sticker mà không cần người dùng rê chuột!
            tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
            if !cache().lock().is_ok_and(|g| g.generation == id.cache_gen)
                || api::current_session_gen() != id.session_gen
            {
                return;
            }
        }
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

/// Yêu cầu tải sticker (tự nhận diện sticker động qua `api::sticker_sprite_meta`).
pub fn request_sticker(
    sticker_id: i64,
    size: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    if sticker_id <= 0 {
        return None;
    }
    let key = format!("sticker:{sticker_id}:{size}");
    let t = next_tick();
    let id = {
        let mut g = cache().lock().ok()?;
        if let Some(hit) = g.media.get(&key, t) {
            return Some(hit);
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        g.start_request(
            &key,
            RequestKind::Shared,
            2,
            api::current_session_gen(),
            Box::new(on_ready),
        )?
    };
    let key_bg = key.clone();
    super::spawn_bg(async move {
        let Some(permit) = acquire_media_permit(&key_bg, id, Pool::Media).await else {
            return;
        };
        let mut decoded = None;
        let meta = api::sticker_sprite_meta(sticker_id).await;
        if !request_is_current(&key_bg, id) {
            return;
        }
        if let Some(meta) = meta {
            if meta.frames > 1 && !meta.uri.is_empty() {
                if let Some(bytes) = fetch_raw_bytes(&meta.uri, 0).await {
                    if request_is_current(&key_bg, id) {
                        let frames = meta.frames as usize;
                        let duration_ms = (meta.frames * 90).clamp(400, 2400);
                        decoded = decode_on_worker(&permit, move || {
                            decode_sprite_sticker(&bytes, frames, duration_ms)
                        })
                        .await;
                    }
                }
            }
        }
        if decoded.is_none() && request_is_current(&key_bg, id) {
            // Chuẩn hoá về size hỗ trợ bởi CDN Zalo để tránh nhận phản hồi 5 byte rỗng.
            let cdn_size = if matches!(size, 100 | 130 | 240) { size } else { 130 };
            let url = api::sticker_url(sticker_id, cdn_size);
            if let Some(bytes) = fetch_raw_bytes(&url, cdn_size).await {
                if request_is_current(&key_bg, id) {
                    decoded =
                        decode_on_worker(&permit, move || decode_bytes_to_render_image(&bytes, 0))
                            .await;
                }
            }
        }
        let mut dropped = Vec::new();
        let waiters = if let Ok(mut g) = cache().lock() {
            let Some(ws) = g.finish_request(&key_bg, id, api::current_session_gen()) else {
                return;
            };
            if let Some(img) = decoded {
                g.failed.remove(&key_bg);
                g.media
                    .insert(key_bg.clone(), img, next_tick(), &mut dropped);
                ws
            } else {
                record_failed(&mut g.failed, key_bg.clone());
                Vec::new()
            }
        } else {
            Vec::new()
        };
        enqueue_drops(dropped);
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

fn image_cache_slot(
    src: &str,
    width: u32,
    rotate_deg: u32,
    square_crop: bool,
    chat_preview: bool,
) -> (String, Pool) {
    let key = make_key(src, width, rotate_deg, square_crop);
    if chat_preview {
        (format!("chat-preview:{width}:{key}"), Pool::Media)
    } else {
        (key, pool_for(width, square_crop))
    }
}

async fn fetch_raw_bytes(src: &str, width: u32) -> Option<Vec<u8>> {
    if let Some(rest) = src.strip_prefix("data:image/") {
        if let Some((_, b64)) = rest.split_once(";base64,") {
            if b64.len() > MAX_COMPRESSED_MEDIA_BYTES.div_ceil(3) * 4 {
                return None;
            }
            return decode_base64_lenient(b64)
                .filter(|bytes| bytes.len() <= MAX_COMPRESSED_MEDIA_BYTES);
        }
    }
    if src.starts_with("http://")
        || src.starts_with("https://")
        || src.starts_with("zasset://")
        || src.starts_with("/zasset/")
    {
        return api::photo_thumb_bytes(src, width)
            .await
            .filter(|bytes| bytes.len() <= MAX_COMPRESSED_MEDIA_BYTES);
    }
    let path = src.strip_prefix("file://").unwrap_or(src);
    let file = tokio::fs::File::open(path).await.ok()?;
    if file.metadata().await.ok()?.len() > MAX_COMPRESSED_MEDIA_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_COMPRESSED_MEDIA_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    (bytes.len() <= MAX_COMPRESSED_MEDIA_BYTES).then_some(bytes)
}

fn make_key(src: &str, width: u32, rotate_deg: u32, square_crop: bool) -> String {
    // Dùng `api::img_cache_key` để bỏ tham số chữ ký tạm (`?t=`, `?key=`, `?sig=`),
    // đồng thời tách rõ avatar 128px (`sq128:`) với avatar HD 256px (`sq256:`) và `#orig`.
    let norm = if src.starts_with("http://") || src.starts_with("https://") {
        api::img_cache_key(src, width)
    } else {
        let bucket = api::img_bucket(width);
        format!("{bucket}:{src}")
    };
    if square_crop {
        let sq_tier = if width <= 160 { 128 } else { 256 };
        format!("sq{sq_tier}:{}:{norm}", rotate_deg % 360)
    } else {
        format!("{}:{norm}", rotate_deg % 360)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "isolated memory replay, uses process-wide cache and allocator"]
    fn replay_chat_photos_then_hibernate() {
        configure_allocator_options();
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        RgbaImage::from_pixel(4000, 3000, image::Rgba([21, 42, 84, 255]))
            .save(&original)
            .unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut paths = Vec::new();
        for index in 0..10 {
            let path = dir.path().join(format!("{index}.png"));
            std::fs::copy(&original, &path).unwrap();
            let src = path.to_str().unwrap().to_owned();
            let ready = sender.clone();
            assert!(request_chat_preview(src.clone(), 768, 0, move |_| {
                ready.send(()).unwrap();
            }).is_none());
            paths.push(src);
        }
        drop(sender);
        for _ in &paths {
            receiver.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
        }
        let mut weak = Vec::new();
        for _ in 0..5 {
            for src in &paths {
                let image = get_cached_chat_preview(src, 768, 0).unwrap();
                weak.push(Arc::downgrade(&image));
            }
        }
        eprintln!("warm cache {:?}, activity {:?}", memory_stats(), activity_stats());
        assert_eq!(activity_stats().3, paths.len() as u64);
        assert_eq!(memory_stats(), (10 * 768 * 576 * 4, 0, 0, 0));
        purge_for_background();
        assert_eq!(memory_stats(), (0, 0, paths.len(), 10 * 768 * 576 * 4));
        // These images never reached a GPUI window or texture atlas.
        drop(std::mem::take(&mut *PENDING_DROPS.get().unwrap().lock().unwrap()));
        assert_eq!(memory_stats(), (0, 0, 0, 0));
        assert!(weak.iter().all(|image| image.upgrade().is_none()));
    }

    #[tokio::test]
    async fn cancelling_waiter_keeps_heavy_permit_until_decode_exits() {
        let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_MEDIA_JOBS));
        let first = Arc::clone(&sem).try_acquire_owned().unwrap();
        let second = Arc::new(MediaPermit {
            _permit: Arc::clone(&sem).try_acquire_owned().unwrap(),
            _avatar: None,
        });
        let (entered, running) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let task = tokio::spawn(async move {
            decode_on_worker(&second, move || {
                entered.send(()).unwrap();
                released.recv().ok()?;
                // A failed decode must free the permit as well.
                None::<()>
            })
            .await
        });
        running.await.unwrap();
        assert!(sem.try_acquire().is_err());
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(sem.try_acquire().is_err());
        release.send(()).unwrap();
        let next = tokio::time::timeout(std::time::Duration::from_secs(5), sem.acquire())
            .await
            .unwrap()
            .unwrap();
        assert!(sem.try_acquire().is_err());
        drop((first, next));
        assert_eq!(sem.available_permits(), MAX_CONCURRENT_MEDIA_JOBS);
    }

    #[test]
    fn stale_lightbox_completion_leaves_same_key_retry_and_waiter_intact() {
        let mut local = CacheInner::new();
        let key = "lightbox-test";
        let session = 1;
        let stale = local
            .start_request(key, RequestKind::Lightbox, 2, session, Box::new(|_| {}))
            .unwrap();
        local.invalidate(RequestKind::Lightbox);
        let (send, receive) = std::sync::mpsc::channel();
        let current = local
            .start_request(
                key,
                RequestKind::Lightbox,
                2,
                session,
                Box::new(move |key| {
                    send.send(key).unwrap();
                }),
            )
            .unwrap();
        assert!(local.finish_request(key, stale, session).is_none());
        let waiters = local.finish_request(key, current, session).unwrap();
        assert_eq!(waiters.len(), 1);
        for callback in waiters {
            callback(key.to_owned());
        }
        assert_eq!(receive.try_recv().unwrap(), key);
    }

    #[test]
    fn replacing_hover_cancels_the_previous_key_and_old_session_completion() {
        let mut local = CacheInner::new();
        let old = local
            .start_request("hover:a", RequestKind::Hover, 2, 1, Box::new(|_| {}))
            .unwrap();
        let current = local
            .start_request("hover:b", RequestKind::Hover, 2, 1, Box::new(|_| {}))
            .unwrap();
        assert!(local.finish_request("hover:a", old, 1).is_none());
        assert!(local.finish_request("hover:b", current, 2).is_none());
        assert!(local.inflight.is_empty());
    }

    #[test]
    fn chat_preview_keys_include_width_and_preserve_raw_url_normalization() {
        let src = "https://photo.example.test/test.jpg?sig=a";
        let (small, small_pool) = image_cache_slot(src, 128, 0, false, true);
        let (wide, wide_pool) = image_cache_slot(src, 192, 0, false, true);
        assert_eq!(small_pool, Pool::Media);
        assert_eq!(wide_pool, Pool::Media);
        assert_ne!(small, wide);
        assert_eq!(
            small,
            image_cache_slot(
                "https://photo.example.test/test.jpg?sig=b",
                128,
                0,
                false,
                true
            )
            .0
        );
    }

    #[test]
    fn stable_chat_preview_width_keeps_ten_images_hot_in_the_media_pool() {
        fn misses(width: u32, height: u32) -> Vec<usize> {
            let mut pool = LruPool::new(MAX_MEDIA_ENTRIES, MAX_MEDIA_BYTES);
            let mut dropped = Vec::new();
            let mut tick = 0;
            (0..5)
                .map(|_| {
                    let missing: Vec<_> = (0..10)
                        .map(|index| index.to_string())
                        .filter(|key| {
                            tick += 1;
                            pool.get(key, tick).is_none()
                        })
                        .collect();
                    let count = missing.len();
                    for key in missing {
                        let img = render_image_from_rgba(
                            width,
                            height,
                            vec![255; (width * height * 4) as usize],
                        )
                        .unwrap();
                        tick += 1;
                        pool.insert(key, img, tick, &mut dropped);
                    }
                    dropped.clear();
                    count
                })
                .collect()
        }

        assert_eq!(misses(960, 720), vec![10, 1, 1, 1, 1]);
        assert_eq!(misses(768, 576), vec![10, 0, 0, 0, 0]);
    }

    #[test]
    fn sticker_budget_includes_padding_and_avoids_overflow() {
        assert!(sticker_frames_fit(240, 240, 48));
        assert!(!sticker_frames_fit(256, 256, 48));
        assert!(!sticker_frames_fit(u32::MAX, u32::MAX, usize::MAX));
    }

    #[test]
    fn gif_hover_samples_composited_frames_and_keeps_sampled_delay() {
        let mut gif_bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif_bytes);
            for index in 0..18u8 {
                // Frame 2 is transparent, so the sampled result must use frame 1's pixels.
                let alpha = if index == 2 { 0 } else { 255 };
                let rgba = RgbaImage::from_pixel(8, 8, image::Rgba([index * 10, 40, 60, alpha]));
                encoder
                    .encode_frame(Frame::from_parts(
                        rgba,
                        0,
                        0,
                        Delay::from_numer_denom_ms(60, 1),
                    ))
                    .unwrap();
            }
        }

        let second_control_block = gif_bytes
            .windows(3)
            .enumerate()
            .filter(|(_, header)| *header == [0x21, 0xf9, 4])
            .nth(1)
            .unwrap()
            .0;
        // Change the encoder's default Background disposal to Keep on the skipped frame.
        let flags = &mut gif_bytes[second_control_block + 3];
        *flags = (*flags & !0b1_1100) | 0b0100;

        assert_eq!(gif_frame_count(&gif_bytes), Some(18));
        let animated = decode_gif(&gif_bytes, 0, false).unwrap();
        assert_eq!(animated.frame_count(), 18);
        assert_eq!(animated.delay(2).numer_denom_ms(), (60, 1));
        assert_eq!(&animated.as_bytes(2).unwrap()[..4], &[60, 40, 10, 255]);
        let hover = decode_gif_hover(&gif_bytes, 4).unwrap();
        assert_eq!(hover.delay_ms, 120);
        assert_eq!(hover.frames.len(), 9);
        for (idx, frame) in hover.frames.iter().enumerate() {
            assert_eq!(frame.as_bytes(0).unwrap().len(), 4 * 4 * 4);
            let red = if idx == 1 { 10 } else { idx as u8 * 20 };
            assert_eq!(&frame.as_bytes(0).unwrap()[..4], &[60, 40, red, 255]);
        }
    }

    #[test]
    fn decode_sized_caps_very_tall_screenshot_height() {
        // Ảnh dọc siêu dài (400x6000) khi preview ở width=960 phải bị giới hạn chiều cao ≤ 2880px
        // thay vì giữ nguyên 6000px vượt giới hạn GPU texture 4096px.
        let img = RgbaImage::from_pixel(400, 6000, image::Rgba([20, 40, 60, 255]));
        let mut png = Vec::new();
        {
            use image::ImageEncoder as _;
            let enc = image::codecs::png::PngEncoder::new_with_quality(
                &mut png,
                image::codecs::png::CompressionType::Fast,
                image::codecs::png::FilterType::NoFilter,
            );
            enc.write_image(&img, 400, 6000, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        let rendered = decode_bytes_to_render_image_sized(&png, 960, 0).expect("decode tall png");
        let sz = rendered.size(0);
        assert!(sz.width.0 as u32 <= 960);
        assert!(sz.height.0 as u32 <= 2880);
    }

    #[test]
    fn info_archive_thumb_width_160_routes_to_avatar_pool() {
        assert!(matches!(pool_for(160, false), Pool::Avatar));
        assert!(matches!(pool_for(0, false), Pool::LightboxHd));
        assert!(matches!(pool_for(480, false), Pool::Media));
    }

    #[test]
    fn background_purge_releases_emoji_and_pending_requests() {
        {
            let mut g = cache().lock().unwrap();
            let img = render_image_from_rgba(1, 1, vec![255; 4]).unwrap();
            g.emojis.insert("test".into(), img, next_tick(), &mut Vec::new());
            g.start_request("test", RequestKind::Shared, 2, 0, Box::new(|_| {}));
            record_failed(&mut g.failed, "test".into());
        }
        purge_for_background();
        let g = cache().lock().unwrap();
        for pool in [&g.avatars, &g.media, &g.lightbox_hd, &g.emojis] {
            assert!(pool.entries.is_empty());
            assert_eq!(pool.cur_bytes, 0);
        }
        assert!(g.stickers.is_empty() && g.hover_gif.is_none());
        assert_eq!(g.stickers_bytes, 0);
        assert!(g.inflight.is_empty() && g.failed.is_empty());
    }

    #[test]
    fn extract_vibrant_rgb_picks_dominant_hue_over_dark_and_white_background() {
        // 60% nền trắng/đen + 40% vùng xanh ngọc lục bảo (#10b981 -> BGRA: [0x81, 0xb9, 0x10, 0xff])
        let mut bgra = Vec::with_capacity(400 * 4);
        for i in 0..400 {
            if i % 5 < 2 {
                bgra.extend_from_slice(&[0x81, 0xb9, 0x10, 0xff]);
            } else if i % 2 == 0 {
                bgra.extend_from_slice(&[0x08, 0x08, 0x08, 0xff]);
            } else {
                bgra.extend_from_slice(&[0xfc, 0xfc, 0xfc, 0xff]);
            }
        }
        let rgb = extract_vibrant_rgb_from_bgra(&bgra);
        let (h, s, v) = crate::ui::theme::rgb_to_hsv(rgb);
        // Emerald hue nằm quanh ~160°
        assert!((140.0..=180.0).contains(&h), "unexpected hue {h}");
        assert!((0.45..=0.87).contains(&s), "unexpected sat {s}");
        assert!((0.71..=0.95).contains(&v), "unexpected val {v}");
    }

    #[test]
    fn extract_vibrant_rgb_handles_monochrome_avatar_gracefully() {
        let mut bgra = Vec::with_capacity(200 * 4);
        for i in 0..200u8 {
            bgra.extend_from_slice(&[i, i, i, 255]);
        }
        assert_eq!(extract_vibrant_rgb_from_bgra(&bgra), MONOCHROME_AVATAR_ACCENT_RGB);
    }

    #[test]
    fn release_after_lightbox_caps_pools() {
        release_after_lightbox();
        let g = cache().lock().unwrap();
        assert_eq!(g.lightbox_hd.entries.len(), 0);
        assert!(g.media.entries.len() <= 32);
        assert!(g.media.cur_bytes <= 14 * 1024 * 1024 || g.media.entries.len() <= 1);
        assert!(g.avatars.entries.len() <= 256);
        assert!(g.avatars.cur_bytes <= 14 * 1024 * 1024 || g.avatars.entries.len() <= 1);
    }

    #[test]
    fn trim_for_tray_caps_pools_and_clears_lightbox_and_hover() {
        trim_for_tray();
        let g = cache().lock().unwrap();
        assert_eq!(g.lightbox_hd.entries.len(), 0);
        assert!(g.hover_gif.is_none());
        assert!(g.media.entries.len() <= 10);
        assert!(g.media.cur_bytes <= 4 * 1024 * 1024 || g.media.entries.len() <= 1);
        assert!(g.avatars.entries.len() <= 120);
        assert!(g.avatars.cur_bytes <= 6 * 1024 * 1024 || g.avatars.entries.len() <= 1);
        assert!(g.stickers.len() <= 6);
        assert!(g.stickers_bytes <= 2 * 1024 * 1024 || g.stickers.len() <= 1);
        assert!(g.emojis.entries.len() <= 160);
        assert!(g.emojis.cur_bytes <= 2 * 1024 * 1024 || g.emojis.entries.len() <= 1);
    }

    #[test]
    fn has_pending_drops_reflects_queue() {
        let before = pending_drop_count();
        let img = render_image_from_rgba(2, 2, vec![0u8; 16]).expect("tiny image");
        queue_drop_image(img);
        assert!(has_pending_drops());
        assert!(pending_drop_count() >= before + 1);
    }

    #[test]
    fn animated_gif_total_bytes_stays_within_budget() {
        let mut gif_bytes = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif_bytes);
            for i in 0..36u8 {
                let rgba = RgbaImage::from_pixel(
                    480,
                    480,
                    image::Rgba([i.wrapping_mul(10), 80, 160, 255]),
                );
                let frame = Frame::from_parts(rgba, 0, 0, Delay::from_numer_denom_ms(60, 1));
                enc.encode_frame(frame).unwrap();
            }
        }
        let rendered = decode_bytes_to_render_image_sized(&gif_bytes, 0, 0).expect("decode gif");
        let total = render_image_bytes(&rendered);
        assert_eq!(rendered.frame_count(), 36);
        assert!(
            total <= MAX_ANIM_GIF_BYTES,
            "animated GIF bytes ({total}) exceeded budget ({MAX_ANIM_GIF_BYTES})"
        );
    }

    #[test]
    fn decode_avatar_center_crops_portrait_and_landscape_to_square() {
        use image::ImageEncoder as _;

        // Portrait 200x400: top 100px black, middle 200px red, bottom 100px blue.
        let mut portrait = RgbaImage::new(200, 400);
        for y in 0..400u32 {
            let px = if y < 100 {
                image::Rgba([0, 0, 0, 255])
            } else if y < 300 {
                image::Rgba([220, 40, 30, 255])
            } else {
                image::Rgba([20, 60, 220, 255])
            };
            for x in 0..200u32 {
                portrait.put_pixel(x, y, px);
            }
        }
        let mut png_p = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut png_p,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(&portrait, 200, 400, image::ExtendedColorType::Rgba8)
        .unwrap();

        let av_p = decode_avatar_bytes_to_render_image_sized(&png_p, 128).expect("decode portrait avatar");
        let sz_p = av_p.size(0);
        assert_eq!(sz_p.width.0 as u32, 128);
        assert_eq!(sz_p.height.0 as u32, 128);
        // Center pixel in BGRA must be the middle red band (R=220 -> byte[2], B=30 -> byte[0]).
        let bytes = av_p.as_bytes(0).expect("bgra bytes");
        let center_off = ((64 * 128) + 64) * 4;
        assert!(bytes[center_off + 2] > 180, "expected red channel from center crop");
        assert!(bytes[center_off] < 80, "expected low blue channel from center crop");

        // Landscape 400x200 must also become 128x128 square.
        let landscape = RgbaImage::from_pixel(400, 200, image::Rgba([40, 180, 90, 255]));
        let mut png_l = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut png_l,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(&landscape, 400, 200, image::ExtendedColorType::Rgba8)
        .unwrap();

        let av_l = decode_avatar_bytes_to_render_image_sized(&png_l, 128).expect("decode landscape avatar");
        let sz_l = av_l.size(0);
        assert_eq!(sz_l.width.0 as u32, 128);
        assert_eq!(sz_l.height.0 as u32, 128);
    }

    #[test]
    fn avatar_256_routes_to_avatar_pool_and_distinct_key_from_128() {
        assert_eq!(pool_for(128, true), Pool::Avatar);
        assert_eq!(pool_for(256, true), Pool::Avatar);
        assert_eq!(pool_for(256, false), Pool::Media);
        assert_eq!(pool_for(0, false), Pool::LightboxHd);

        let url = "https://s240-ava-talk.zadn.vn/a/b/c.jpg?t=123";
        let k128 = make_key(url, 128, 0, true);
        let k256 = make_key(url, 256, 0, true);
        assert_ne!(k128, k256);
    }

    #[test]
    fn desaturated_emoji_preserves_original_details_and_reduces_chroma() {
        // 4 pixel: trong suốt, mắt nâu đậm, tim đỏ, mặt cười vàng.
        let sample = vec![
            255, 0, 0, 0,
            60, 30, 15, 255,
            232, 42, 56, 255,
            255, 215, 65, 255,
        ];

        let mut dark = sample.clone();
        desaturate_emoji_rgba_in_place(&mut dark, true);
        assert_eq!(&dark[0..4], &[0, 0, 0, 0], "pixel trong suốt giữ nguyên");
        // Giảm bão hoà mạnh: chênh lệch kênh R-B của mặt vàng từ 190 xuống <= 35.
        let face_chroma = dark[12].abs_diff(dark[14]);
        assert!(face_chroma <= 35, "bão hoà mặt vàng phải giảm mạnh, got {face_chroma}");
        // Giữ trọn tương phản tự nhiên: mắt tối < tim đỏ < mặt vàng.
        assert!(dark[4] < dark[8] && dark[8] < dark[12]);
        assert!(dark[12].saturating_sub(dark[4]) >= 140, "giữ rõ chi tiết mắt/mặt");

        let mut light = sample;
        desaturate_emoji_rgba_in_place(&mut light, false);
        assert_eq!(&light[0..4], &[0, 0, 0, 0]);
        assert!(light[4] < light[8] && light[8] < light[12]);
        // Chế độ tối nâng nhẹ gamma cho tim đỏ so với chế độ sáng.
        assert!(dark[8] > light[8]);
    }
}
