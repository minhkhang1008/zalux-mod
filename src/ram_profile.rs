//! Opt-in aggregate diagnostics for release builds with `--features ram-profile`.
//! Counts requested Rust heap bytes, independent of allocator slack and OS accounting.

use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use gpui::{App, AsyncApp, Entity};
use mimalloc::MiMalloc;

use crate::app::{media_cache, AppStore};

#[global_allocator]
static GLOBAL: ProfiledHeap = ProfiledHeap;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct ProfiledHeap;

fn account_growth(bytes: usize) {
    let current = LIVE.fetch_add(bytes, Relaxed).wrapping_add(bytes);
    PEAK.fetch_max(current, Relaxed);
}

// SAFETY: Forward the original pointers and layouts unchanged to the same allocator.
// Accounting uses only non-allocating atomic operations and never unwinds.
unsafe impl GlobalAlloc for ProfiledHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { MiMalloc.alloc(layout) };
        if !ptr.is_null() {
            account_growth(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { MiMalloc.alloc_zeroed(layout) };
        if !ptr.is_null() {
            account_growth(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { MiMalloc.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let new_ptr = unsafe { MiMalloc.realloc(ptr, layout, size) };
        if !new_ptr.is_null() {
            if size > layout.size() {
                account_growth(size - layout.size());
            } else {
                LIVE.fetch_sub(layout.size() - size, Relaxed);
            }
        }
        new_ptr
    }
}

pub fn start(store: Entity<AppStore>, cx: &mut App) {
    let store = store.downgrade();
    cx.spawn(async move |cx: &mut AsyncApp| loop {
        cx.background_executor().timer(Duration::from_secs(5)).await;
        let Some((windows, hibernated, threads, messages, attachments)) = cx.update(|cx| {
            let store = store.upgrade()?;
            let s = store.read(cx);
            Some((
                cx.windows().len(),
                s.background_hibernated,
                s.threads.len(),
                s.messages.len(),
                s.pending_attachments.len(),
            ))
        }) else {
            break;
        };
        let _ = crate::app::spawn_bg(async move {
            let (decoded, inflight, pending, pending_bytes) = media_cache::memory_stats();
            let (hits, misses, evictions, decodes) = media_cache::activity_stats();
            tracing::info!(
                live_bytes = LIVE.load(Relaxed),
                peak_bytes = PEAK.load(Relaxed),
                windows,
                hibernated,
                threads,
                messages,
                attachments,
                decoded_bytes = decoded,
                inflight,
                pending,
                pending_bytes,
                hits,
                misses,
                evictions,
                decodes,
                "[ram-profile]"
            );
        })
        .await;
    })
    .detach();
}
