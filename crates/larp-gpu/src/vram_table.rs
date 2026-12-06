//! VRAM-resident (`D3D12_HEAP_TYPE_DEFAULT`) GPU metadata tables with
//! lock-free 4 KiB dirty-page tracking for non-ReBAR GPUs (`LARP_VRAM_TABLES=0`
//! disables and falls back to PC-memory upload/shared buffers).
//!
//! When the host supports CPU-mapped VRAM (`card_mapped_buffer` / `GPU_UPLOAD`),
//! tables are mapped directly with zero staging copies. Otherwise, instead of
//! leaving hot per-draw/per-access tables (`Memory::directory`, `SLOT_STRIDES`,
//! `SLOT_SHIFTS`, `SLOT_SHIFTS_PACKED`) in PC system RAM over PCIe, each table
//! lives in a `DEFAULT`-heap VRAM buffer backed by a normal cached CPU-RAM
//! shadow. Before each submission executes, dirty 4 KiB pages are copied into
//! fresh disjoint slices of a retired-behind-fence ring `UPLOAD` arena and
//! flushed inline on the graphics queue (behind any in-flight compute flights,
//! followed by explicit `COPY_DEST -> COMMON` barriers and `sends_signal`) so
//! there is zero cross-queue read/write race, zero staging tearing, and proper
//! GPU L2 cache coherence.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::{CopyClass, CopyRef, Host};
use crate::hostmem::Pool;

/// Dirty tracking granularity (4 KiB = 1024 dwords).
pub(crate) const PAGE_SHIFT: usize = 12;
pub(crate) const PAGE_BYTES: u64 = 1 << PAGE_SHIFT;

/// Default size of each reusable upload chunk in the shared staging ring.
const STAGING_CHUNK_BYTES: u64 = 2 << 20;
const STAGING_ALIGN: u64 = 16;
const MAX_IDLE_CHUNKS: usize = 4;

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

/// One pending `CopyBufferRegion` from a fresh ring-upload slice into a
/// VRAM-resident metadata table.
pub(crate) struct StagedCopy {
    pub(crate) to: ID3D12Resource,
    pub(crate) at: u64,
    pub(crate) from: ID3D12Resource,
    pub(crate) offset: u64,
    pub(crate) len: u64,
}

struct StagingChunk {
    buffer: ID3D12Resource,
    ptr: *mut u8,
    size: u64,
    used: u64,
    /// Last submission number that recorded a copy from this chunk.
    last_number: u64,
}

// SAFETY: `ptr` is the persistent CPU mapping of `buffer`, accessed only while
// holding `STAGING_POOL` and strictly inside disjoint freshly carved slices
// until `host::finished() >= last_number`.
unsafe impl Send for StagingChunk {}

#[derive(Default)]
struct StagingPool {
    active: Option<StagingChunk>,
    retired: Vec<StagingChunk>,
}

static STAGING_POOL: Mutex<StagingPool> = Mutex::new(StagingPool {
    active: None,
    retired: Vec::new(),
});

/// Carves a fresh disjoint `(upload_buffer, byte_offset, cpu_ptr)` slice of
/// `len` bytes for submission `number`. Chunks are never reused until
/// `crate::host::finished() >= chunk.last_number`, so CPU writes never race
/// with in-flight GPU DMA reads.
pub(crate) fn stage_slice(host: &Host, number: u64, len: u64) -> Option<(ID3D12Resource, u64, *mut u8)> {
    if len == 0 {
        return None;
    }
    let aligned = len.next_multiple_of(STAGING_ALIGN);
    let finished = crate::host::finished();
    let mut pool = STAGING_POOL.lock().unwrap_or_else(|e| e.into_inner());

    if let Some(chunk) = pool.active.as_mut()
        && chunk.used.saturating_add(aligned) <= chunk.size
    {
        let offset = chunk.used;
        chunk.used += aligned;
        chunk.last_number = chunk.last_number.max(number);
        // SAFETY: `offset + len <= chunk.size`.
        let ptr = unsafe { chunk.ptr.add(offset as usize) };
        return Some((chunk.buffer.clone(), offset, ptr));
    }

    if let Some(old) = pool.active.take() {
        pool.retired.push(old);
    }

    // Try to recycle a retired chunk whose last GPU submission has finished.
    let reusable = pool
        .retired
        .iter()
        .position(|c| c.last_number <= finished && c.size >= aligned);
    let mut chunk = if let Some(idx) = reusable {
        let mut c = pool.retired.swap_remove(idx);
        c.used = 0;
        c
    } else {
        drop(pool);
        let alloc_size = aligned.max(STAGING_CHUNK_BYTES);
        let (buffer, ptr) = host.upload_buffer(Pool::Bind, alloc_size)?;
        crate::host::name(&buffer, || "vram table staging ring".into());
        pool = STAGING_POOL.lock().unwrap_or_else(|e| e.into_inner());
        StagingChunk {
            buffer,
            ptr,
            size: alloc_size,
            used: 0,
            last_number: 0,
        }
    };

    // Trim excess idle retired chunks so memory stays bounded after spikes.
    let mut idle_kept = 0usize;
    let mut dropped = Vec::new();
    let mut i = 0;
    while i < pool.retired.len() {
        if pool.retired[i].last_number <= finished {
            if idle_kept < MAX_IDLE_CHUNKS {
                idle_kept += 1;
                i += 1;
            } else {
                dropped.push(pool.retired.swap_remove(i).buffer);
            }
        } else {
            i += 1;
        }
    }

    let offset = 0u64;
    chunk.used = aligned;
    chunk.last_number = number;
    let res = (chunk.buffer.clone(), offset, chunk.ptr);
    pool.active = Some(chunk);
    drop(pool);
    drop(dropped);
    Some(res)
}

/// A shader-read `u32` table backed by VRAM (either directly CPU-mapped on
/// ReBAR/`GPU_UPLOAD` systems, or `D3D12_HEAP_TYPE_DEFAULT` + cached CPU-RAM
/// shadow with 4 KiB dirty-page ring-staged flushes on non-ReBAR GPUs).
pub(crate) struct VramTable {
    card: ID3D12Resource,
    gpu: u64,
    /// Persistent CPU mapping in direct-mapped mode (`null` in staged mode).
    mapped: *mut u32,
    /// Cached CPU-RAM shadow in staged VRAM mode (empty in direct-mapped mode).
    shadow: Box<[AtomicU32]>,
    bytes: u64,
    /// One bit per 4 KiB page (empty in direct-mapped mode).
    dirty: Box<[AtomicU64]>,
    any_dirty: AtomicBool,
}

// SAFETY: `mapped` points to the persistent CPU mapping of `card` in direct
// mode (never dereferenced when null in staged mode); `shadow` and `dirty` are
// atomic slices safe for concurrent lock-free writers and flushes.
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
                mapped: data.cast::<u32>(),
                shadow: Box::new([]),
                bytes,
                dirty: Box::new([]),
                any_dirty: AtomicBool::new(false),
            }));
        }
        if enabled()
            && let Some(card) = host.uav_buffer(Pool::Bind, bytes)
        {
            // SAFETY: `card` is a newly created committed `DEFAULT` resource
            // (zero-initialized by D3D12).
            let gpu = unsafe { card.GetGPUVirtualAddress() };
            crate::host::name(&card, || format!("{name} (VRAM)"));
            let dwords = (bytes as usize).div_ceil(4);
            let pages = (bytes as usize).div_ceil(PAGE_BYTES as usize);
            let words = pages.div_ceil(64);
            let table = Arc::new(Self {
                card,
                gpu,
                mapped: std::ptr::null_mut(),
                shadow: (0..dwords).map(|_| AtomicU32::new(0)).collect(),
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
                "vram table: placed in VRAM (DEFAULT heap) with ring-staged inline barrier flushes (LARP_VRAM_TABLES=1)"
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
            mapped: data.cast::<u32>(),
            shadow: Box::new([]),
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
    /// running in staged VRAM mode. No-op writes that leave the value
    /// unchanged skip marking the page dirty (avoiding needless GPU flushes).
    #[inline]
    pub(crate) fn write_u32(&self, index: u32, value: u32) {
        let byte_off = u64::from(index) * 4;
        if byte_off + 4 > self.bytes {
            return;
        }
        if !self.shadow.is_empty() {
            let slot = &self.shadow[index as usize];
            if slot.load(Ordering::Relaxed) == value {
                return;
            }
            if slot.swap(value, Ordering::AcqRel) == value {
                return;
            }
            let page = (byte_off as usize) >> PAGE_SHIFT;
            self.dirty[page >> 6].fetch_or(1u64 << (page & 63), Ordering::Release);
            self.any_dirty.store(true, Ordering::SeqCst);
            ANY_TABLE_DIRTY.store(true, Ordering::SeqCst);
            return;
        }
        // SAFETY: bounds checked above against the persistent direct mapping.
        unsafe { self.mapped.add(index as usize).write_volatile(value) };
    }

    /// Re-marks `runs` dirty if staging allocation failed so the next
    /// submission retries them.
    fn remark_dirty(&self, runs: &[(u64, u64)]) {
        for &(offset, len) in runs {
            let first = (offset as usize) >> PAGE_SHIFT;
            let last = ((offset + len.saturating_sub(1)) as usize) >> PAGE_SHIFT;
            for page in first..=last {
                self.dirty[page >> 6].fetch_or(1u64 << (page & 63), Ordering::Release);
            }
        }
        self.any_dirty.store(true, Ordering::SeqCst);
        ANY_TABLE_DIRTY.store(true, Ordering::SeqCst);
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

/// Copies `len` bytes starting at `offset` from an `AtomicU32` CPU-RAM shadow
/// into write-combined `UPLOAD` memory (`dst_ptr`) in 4 KiB L1-cached bounce
/// chunks, so writes to WC memory issue as contiguous streaming `memcpy` bursts
/// instead of per-dword scalar stores while remaining 100% atomic-load sound.
fn copy_shadow_to_wc(shadow: &[AtomicU32], offset: u64, len: u64, dst_ptr: *mut u8) {
    const BOUNCE_DWORDS: usize = (PAGE_BYTES as usize) / 4;
    thread_local! {
        static PAGE_BOUNCE: std::cell::RefCell<[u32; BOUNCE_DWORDS]> =
            const { std::cell::RefCell::new([0u32; BOUNCE_DWORDS]) };
    }
    let mut start_dw = (offset as usize) / 4;
    let mut rem_dw = (len as usize) / 4;
    let mut dst_off = 0usize;
    PAGE_BOUNCE.with(|cell| {
        let mut bounce = cell.borrow_mut();
        while rem_dw > 0 {
            let chunk = rem_dw.min(BOUNCE_DWORDS);
            for i in 0..chunk {
                bounce[i] = shadow[start_dw + i].load(Ordering::Relaxed);
            }
            // SAFETY: `dst_off + chunk * 4 <= len`; `bounce` and `dst_ptr` do not overlap.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bounce.as_ptr().cast::<u8>(),
                    dst_ptr.add(dst_off),
                    chunk * 4,
                );
            }
            start_dw += chunk;
            rem_dw -= chunk;
            dst_off += chunk * 4;
        }
    });
    let rem_bytes = (len as usize) & 3;
    if rem_bytes != 0 {
        let tail_val = shadow[start_dw].load(Ordering::Relaxed).to_le_bytes();
        // SAFETY: `dst_off + rem_bytes == len`.
        unsafe {
            std::ptr::copy_nonoverlapping(tail_val.as_ptr(), dst_ptr.add(dst_off), rem_bytes);
        }
    }
}

/// Flushes all dirty 4 KiB pages of `Memory::directory` and staged `VramTable`s
/// into fresh disjoint ring-upload slices and submits them inline on `host`'s
/// graphics queue ahead of submission `number` (ordered after prior graphics
/// and compute flights, with explicit `COPY_DEST -> COMMON` barriers).
pub(crate) fn flush_all(host: &Host, number: u64) {
    let mut staged: Vec<StagedCopy> = Vec::new();
    let mut kept_tables: Vec<Arc<VramTable>> = Vec::new();

    crate::memory::collect_dirty_directory(host, number, &mut staged);

    if ANY_TABLE_DIRTY.swap(false, Ordering::SeqCst) {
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
        for table in live {
            if table.shadow.is_empty() || !table.any_dirty.swap(false, Ordering::SeqCst) {
                continue;
            }
            let runs = take_dirty_runs(&table.dirty, table.bytes);
            if runs.is_empty() {
                continue;
            }
            let total_bytes: u64 = runs.iter().map(|&(_, len)| len).sum();
            let Some((upload, base_off, dst_ptr)) = stage_slice(host, number, total_bytes) else {
                table.remark_dirty(&runs);
                continue;
            };
            // Single Acquire fence pairs with all prior `shadow.swap(..., AcqRel)`
            // / `dirty.fetch_or(..., Release)` writers before Relaxed bulk copy.
            std::sync::atomic::fence(Ordering::Acquire);
            let mut cursor = 0u64;
            for &(offset, len) in &runs {
                // SAFETY: `cursor + len <= total_bytes`.
                let slice_dst = unsafe { dst_ptr.add(cursor as usize) };
                copy_shadow_to_wc(&table.shadow, offset, len, slice_dst);
                staged.push(StagedCopy {
                    to: table.card.clone(),
                    at: offset,
                    from: upload.clone(),
                    offset: base_off + cursor,
                    len,
                });
                cursor += len;
            }
            kept_tables.push(table);
        }
    }

    if staged.is_empty() {
        return;
    }

    let copies: Vec<CopyRef<'_>> = staged
        .iter()
        .map(|s| CopyRef {
            class: CopyClass::Heap,
            to: &s.to,
            from: &s.from,
            offset: s.offset,
            at: s.at,
            len: s.len,
        })
        .collect();
    host.vram_table_send(number, &copies);
    drop(copies);
    // Keep all referenced destination and staging buffers alive until
    // submission `number` completes on the GPU.
    crate::host::retire_release(0, (kept_tables, staged));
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

    #[test]
    fn shadow_store_and_dirty_run_roundtrip() {
        let bytes = 8 * PAGE_BYTES;
        let dwords = (bytes / 4) as usize;
        let shadow: Box<[AtomicU32]> = (0..dwords).map(|_| AtomicU32::new(0)).collect();
        let dirty: Box<[AtomicU64]> = vec![AtomicU64::new(0)].into_boxed_slice();

        // Simulate writes to page 1 (dword 1024) and page 5 (dword 5123).
        for &(idx, val) in &[(1024usize, 0xDEAD_BEEFu32), (5123, 0x1234_5678)] {
            shadow[idx].store(val, Ordering::Release);
            let page = (idx * 4) >> PAGE_SHIFT;
            dirty[page >> 6].fetch_or(1u64 << (page & 63), Ordering::Release);
        }
        let runs = take_dirty_runs(&dirty, bytes);
        assert_eq!(runs, vec![(PAGE_BYTES, PAGE_BYTES), (5 * PAGE_BYTES, PAGE_BYTES)]);
        assert_eq!(shadow[1024].load(Ordering::Acquire), 0xDEAD_BEEF);
        assert_eq!(shadow[5123].load(Ordering::Acquire), 0x1234_5678);

        // Verify bulk copy_shadow_to_wc copies exact bytes across multi-page runs.
        let mut out = vec![0u8; (2 * PAGE_BYTES) as usize];
        copy_shadow_to_wc(&shadow, PAGE_BYTES, 2 * PAGE_BYTES, out.as_mut_ptr());
        assert_eq!(u32::from_le_bytes(out[0..4].try_into().unwrap()), 0xDEAD_BEEF);
        assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()), 0);
    }
}
