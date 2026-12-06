//! VRAM-resident (`D3D12_HEAP_TYPE_DEFAULT`) GPU metadata tables with
//! lock-free 4 KiB dirty-page tracking for non-ReBAR GPUs (`LARP_VRAM_TABLES=0`
//! disables and falls back to PC-memory upload/shared buffers).
//!
//! When the host supports CPU-mapped VRAM (`card_mapped_buffer` / `GPU_UPLOAD`),
//! tables are mapped directly with zero staging copies. Otherwise, instead of
//! leaving hot per-draw/per-access tables (`Memory::directory`, `SLOT_STRIDES`,
//! `SLOT_SHIFTS`, `SLOT_SHIFTS_PACKED`) in PC system RAM over PCIe, each table
//! lives in a `DEFAULT`-heap VRAM buffer fed by coalesced 4 KiB `CopyBufferRegion`
//! transfers on the copy queue ahead of each submission.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::{CopyClass, CopyRef, Host};
use crate::hostmem::Pool;

/// Dirty tracking granularity (4 KiB = 1024 dwords).
pub(crate) const PAGE_SHIFT: usize = 12;
pub(crate) const PAGE_BYTES: u64 = 1 << PAGE_SHIFT;

/// Whether non-ReBAR metadata tables are placed in VRAM `DEFAULT` heaps
/// (`LARP_VRAM_TABLES=0` disables for A/B comparison).
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| parse_enabled(std::env::var("LARP_VRAM_TABLES").ok().as_deref()))
}

fn parse_enabled(value: Option<&str>) -> bool {
    !matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "off" | "false" | "no")
    )
}

/// Global fast-path flag: avoids locking `TABLES` on submissions where no
/// `VramTable` was written.
static ANY_TABLE_DIRTY: AtomicBool = AtomicBool::new(false);

static TABLES: Mutex<Vec<Weak<VramTable>>> = Mutex::new(Vec::new());

/// A shader-read `u32` table backed by VRAM (either directly CPU-mapped on
/// ReBAR/`GPU_UPLOAD` systems, or `D3D12_HEAP_TYPE_DEFAULT` + `UPLOAD` staging
/// with 4 KiB dirty-page coalescing on non-ReBAR GPUs).
pub(crate) struct VramTable {
    card: ID3D12Resource,
    gpu: u64,
    /// Present only in staged VRAM mode; `None` when directly CPU-mapped.
    staging: Option<ID3D12Resource>,
    mapped: *mut u32,
    bytes: u64,
    /// One bit per 4 KiB page (empty in direct-mapped mode).
    dirty: Box<[AtomicU64]>,
    any_dirty: AtomicBool,
}

// SAFETY: `mapped` points to the persistent CPU mapping of either `card` or
// `staging`, which stays alive for the lifetime of `VramTable`; writers only
// perform aligned atomic/volatile 32-bit stores.
unsafe impl Send for VramTable {}
// SAFETY: as above.
unsafe impl Sync for VramTable {}

impl VramTable {
    /// Allocates a zero-initialized `bytes`-byte `u32` table in VRAM when
    /// possible, falling back to a CPU upload buffer if VRAM allocation fails
    /// or `LARP_VRAM_TABLES=0`.
    pub(crate) fn new(host: &Host, bytes: u64, name: &'static str) -> Option<Arc<Self>> {
        if let Some((card, data)) = host.card_mapped_buffer(Pool::Bind, bytes) {
            // SAFETY: fresh mapping of `bytes` bytes; live resource.
            let gpu = unsafe {
                std::ptr::write_bytes(data, 0, bytes as usize);
                card.GetGPUVirtualAddress()
            };
            crate::host::name(&card, || name.to_owned());
            return Some(Arc::new(Self {
                card,
                gpu,
                staging: None,
                mapped: data.cast::<u32>(),
                bytes,
                dirty: Box::new([]),
                any_dirty: AtomicBool::new(false),
            }));
        }
        if enabled()
            && let Some(card) = host.uav_buffer(Pool::Bind, bytes)
            && let Some((staging, data)) = host.upload_buffer(Pool::Bind, bytes)
        {
            // SAFETY: fresh staging mapping of `bytes` bytes; `card` is a
            // newly created committed `DEFAULT` resource (zero-initialized by D3D12).
            let gpu = unsafe {
                std::ptr::write_bytes(data, 0, bytes as usize);
                card.GetGPUVirtualAddress()
            };
            crate::host::name(&card, || format!("{name} (VRAM)"));
            crate::host::name(&staging, || format!("{name} (staging)"));
            let pages = (bytes as usize).div_ceil(PAGE_BYTES as usize);
            let words = pages.div_ceil(64);
            let table = Arc::new(Self {
                card,
                gpu,
                staging: Some(staging),
                mapped: data.cast::<u32>(),
                bytes,
                dirty: (0..words).map(|_| AtomicU64::new(0)).collect(),
                any_dirty: AtomicBool::new(false),
            });
            TABLES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Arc::downgrade(&table));
            tracing::info!(
                name,
                kb = bytes >> 10,
                "vram table: placed in VRAM (DEFAULT heap) with 4 KiB copy-queue staging (LARP_VRAM_TABLES=1)"
            );
            return Some(table);
        }
        let (card, data) = host.upload_buffer(Pool::Bind, bytes)?;
        // SAFETY: fresh mapping of `bytes` bytes; live resource.
        let gpu = unsafe {
            std::ptr::write_bytes(data, 0, bytes as usize);
            card.GetGPUVirtualAddress()
        };
        crate::host::name(&card, || name.to_owned());
        Some(Arc::new(Self {
            card,
            gpu,
            staging: None,
            mapped: data.cast::<u32>(),
            bytes,
            dirty: Box::new([]),
            any_dirty: AtomicBool::new(false),
        }))
    }

    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.card
    }

    pub(crate) fn gpu(&self) -> u64 {
        self.gpu
    }

    /// Writes `value` at dword `index`, marking its 4 KiB page dirty when
    /// running in staged VRAM mode.
    #[inline]
    pub(crate) fn write_u32(&self, index: u32, value: u32) {
        let byte_off = u64::from(index) * 4;
        if byte_off + 4 > self.bytes {
            return;
        }
        // SAFETY: bounds checked above against the persistent mapping.
        unsafe { self.mapped.add(index as usize).write_volatile(value) };
        if !self.dirty.is_empty() {
            let page = (byte_off as usize) >> PAGE_SHIFT;
            self.dirty[page >> 6].fetch_or(1u64 << (page & 63), Ordering::Release);
            self.any_dirty.store(true, Ordering::SeqCst);
            ANY_TABLE_DIRTY.store(true, Ordering::SeqCst);
        }
    }
}

/// Drains a 4 KiB dirty-page bitset into coalesced `(byte_offset, byte_len)`
/// runs clamped to `total_bytes`.
pub(crate) fn take_dirty_runs(dirty: &[AtomicU64], total_bytes: u64) -> Vec<(u64, u64)> {
    let mut runs = Vec::new();
    let mut run_start: Option<u64> = None;
    let mut run_end: u64 = 0;

    for (word_idx, word) in dirty.iter().enumerate() {
        let mut bits = word.swap(0, Ordering::AcqRel);
        if bits == 0 {
            if let Some(start) = run_start.take() {
                runs.push((start, run_end - start));
            }
            continue;
        }
        let base_page = (word_idx as u64) * 64;
        while bits != 0 {
            let tz = bits.trailing_zeros() as u64;
            // Find the longest contiguous run of 1-bits starting at `tz`.
            let shifted = bits >> tz;
            let ones = shifted.trailing_ones() as u64;
            let start_byte = (base_page + tz) << PAGE_SHIFT;
            let end_byte = ((base_page + tz + ones) << PAGE_SHIFT).min(total_bytes);
            if start_byte < end_byte {
                if let Some(cur_start) = run_start {
                    if start_byte == run_end {
                        run_end = end_byte;
                    } else {
                        runs.push((cur_start, run_end - cur_start));
                        run_start = Some(start_byte);
                        run_end = end_byte;
                    }
                } else {
                    run_start = Some(start_byte);
                    run_end = end_byte;
                }
            }
            if tz + ones >= 64 {
                bits = 0;
            } else {
                let clear_mask = ((1u64 << ones) - 1) << tz;
                bits &= !clear_mask;
            }
        }
    }
    if let Some(start) = run_start {
        runs.push((start, run_end - start));
    }
    runs
}

/// Flushes all dirty 4 KiB pages of staged `VramTable`s onto `host`'s copy
/// queue ahead of submission `number`.
pub(crate) fn flush_all(host: &Host, number: u64) {
    if !ANY_TABLE_DIRTY.swap(false, Ordering::SeqCst) {
        return;
    }
    let live: Vec<Arc<VramTable>> = {
        let mut guard = TABLES.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::with_capacity(guard.len());
        guard.retain(|w| match w.upgrade() {
            Some(t) => {
                out.push(t);
                true
            }
            None => false,
        });
        out
    };
    let mut batches: Vec<(Arc<VramTable>, Vec<(u64, u64)>)> = Vec::new();
    let mut total_copies = 0usize;
    for table in live {
        if table.staging.is_none() || !table.any_dirty.swap(false, Ordering::SeqCst) {
            continue;
        }
        let runs = take_dirty_runs(&table.dirty, table.bytes);
        if !runs.is_empty() {
            total_copies += runs.len();
            batches.push((table, runs));
        }
    }
    if total_copies == 0 {
        return;
    }
    let mut copies: Vec<CopyRef<'_>> = Vec::with_capacity(total_copies);
    for (table, runs) in &batches {
        let Some(staging) = table.staging.as_ref() else {
            continue;
        };
        for &(offset, len) in runs {
            copies.push(CopyRef {
                class: CopyClass::Heap,
                to: &table.card,
                from: staging,
                offset,
                at: offset,
                len,
            });
        }
    }
    host.copy_send_refs(number, &copies);
    drop(copies);
    // Keep referenced `VramTable`s (both card and staging buffers) alive until
    // submission `number` completes on the GPU.
    let kept: Vec<Arc<VramTable>> = batches.into_iter().map(|(t, _)| t).collect();
    crate::host::retire_release(0, kept);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_vram_tables_flag() {
        assert!(parse_enabled(None));
        assert!(parse_enabled(Some("1")));
        assert!(parse_enabled(Some("on")));
        assert!(!parse_enabled(Some("0")));
        assert!(!parse_enabled(Some("off")));
        assert!(!parse_enabled(Some("false")));
    }

    #[test]
    fn dirty_runs_coalesce_within_and_across_words() {
        let dirty: Vec<AtomicU64> = (0..4).map(|_| AtomicU64::new(0)).collect();
        // Pages 0, 1, 2 (contiguous), gap at 3, pages 62..=65 (crossing word 0 -> word 1),
        // and final partial page at word 3 bit 0.
        dirty[0].store(0b111 | (0b11u64 << 62), Ordering::Relaxed);
        dirty[1].store(0b11, Ordering::Relaxed);
        dirty[3].store(1, Ordering::Relaxed);

        let total = 192 * PAGE_BYTES + 1024; // page 192 is partial (1024 bytes)
        let runs = take_dirty_runs(&dirty, total);
        assert_eq!(
            runs,
            vec![
                (0, 3 * PAGE_BYTES),
                (62 * PAGE_BYTES, 4 * PAGE_BYTES),
                (192 * PAGE_BYTES, 1024),
            ]
        );
        // Second call sees all bits cleared.
        assert!(take_dirty_runs(&dirty, total).is_empty());
    }

    #[test]
    fn dirty_runs_handles_full_64_bit_word() {
        let dirty: Vec<AtomicU64> = (0..2).map(|_| AtomicU64::new(u64::MAX)).collect();
        let total = 128 * PAGE_BYTES;
        let runs = take_dirty_runs(&dirty, total);
        assert_eq!(runs, vec![(0, 128 * PAGE_BYTES)]);
        assert!(take_dirty_runs(&dirty, total).is_empty());
    }
}
