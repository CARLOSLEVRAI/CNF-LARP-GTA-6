//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary. The card's memory
//! keeps no spare where the card is short of it ([`card_short`]: a budget of
//! 8 GiB or less, or a use past the layer's target), and its heaps are
//! smaller on such a budget ([`heap_size`]): there an empty heap holds
//! memory the title is short of, at the price of a heap made again for the
//! next buffers. So memory the reserved buffers give back is the card's
//! again, but for at most one heap. The tiles of the card's memory (`crate::sparse`, ray tracing) have
//! heaps of their own ([`Kind::CardTiles`]): they are held for long, and
//! among the pieces of a frame's buffers they would keep those heaps from
//! emptying. A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// Where a buffer's memory is and how it is reached. Its number is the
/// index of its pool (`POOLS`, [`Kind::ALL`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
    /// The card's memory, for [`Tiles`] only ([`tiles`] takes them of
    /// [`Kind::Card`] from here): pieces held for long, with heaps of their
    /// own (module comment, "Heaps go back").
    CardTiles = 4,
}

impl Kind {
    /// Every kind, by its number.
    const ALL: [Kind; 5] = [Kind::Card, Kind::Upload, Kind::ReadBack, Kind::Shared, Kind::CardTiles];

    /// Whether its heaps lie in the card's memory.
    fn on_card(self) -> bool {
        matches!(self, Kind::Card | Kind::CardTiles)
    }

    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self.on_card() { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }
}

/// The kinds, and the pools.
const KINDS: usize = Kind::ALL.len();
const _: () = assert!(Kind::CardTiles as usize == KINDS - 1, "a kind is missing from Kind::ALL");

/// The size of a heap of the card's memory on a budget of 8 GiB or less.
const TIGHT_HEAP: u64 = 64 << 20;

/// The size of a heap of `kind` made now: [`HEAP`], but [`TIGHT_HEAP`] for
/// the card's memory where its budget is 8 GiB or less (`tight`,
/// `crate::cardmem::tight_vram`). A heap keeps its size while it lives
/// (`Heap::size`), whatever the budget does later.
fn heap_size(kind: Kind, tight: bool) -> u64 {
    if tight && kind.on_card() { TIGHT_HEAP } else { HEAP }
}

#[cfg(test)]
thread_local! {
    /// The card's state for a test's thread, said by the test instead of
    /// `crate::cardmem` (which would make the host's device to ask it): on
    /// a budget of 8 GiB or less, and short of memory.
    static CARD_SAID: std::cell::Cell<Option<(bool, bool)>> = const { std::cell::Cell::new(None) };
}

/// Whether the card's budget is 8 GiB or less (`crate::cardmem::tight_vram`).
fn tight_vram() -> bool {
    #[cfg(test)]
    if let Some((tight, _)) = CARD_SAID.get() {
        return tight;
    }
    crate::cardmem::tight_vram()
}

/// Whether the card is too short of memory to keep an empty heap of its
/// own as a spare ([`releases_empty`]): its budget is 8 GiB or less, or its
/// use is past the layer's target.
fn card_short() -> bool {
    #[cfg(test)]
    if let Some((_, short)) = CARD_SAID.get() {
        return short;
    }
    short_of_card(crate::cardmem::tight_vram(), crate::cardmem::figures())
}

fn short_of_card(tight: bool, figures: Option<crate::cardmem::Figures>) -> bool {
    tight || figures.is_some_and(|f| f.used > f.target())
}

/// Whether a heap of `kind` a piece's return leaves empty is released: when
/// another heap of its kind is empty too (that one stays, the spare), and
/// for the card's memory also when the card is short of memory
/// ([`card_short`], asked only then: a lock and, once a frame, a call of
/// the system's).
fn releases_empty(kind: Kind, other_empty: bool, card_short: impl FnOnce() -> bool) -> bool {
    other_empty || (kind.on_card() && card_short())
}

struct Heap {
    heap: ID3D12Heap,
    size: u64,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    /// Their bytes.
    free_bytes: u64,
}

impl Heap {
    fn empty(&self) -> bool {
        self.free_bytes == self.size
    }
}

#[derive(Default)]
struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    /// Said once: no more heaps of this kind can be made.
    refused: bool,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

static POOLS: Mutex<[Pool; KINDS]> =
    Mutex::new([const { Pool { heaps: Vec::new(), refused: false } }; KINDS]);

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; KINDS]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// offset. Taken from the fullest heap with a free piece that long (module
/// comment, "Heaps go back"), first fit within it; a heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. Two takes short of room at once make a heap each; one
/// that empties goes by the rule for empty heaps, as any other.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    {
        let mut pools = pools();
        let pool = &mut pools[kind as usize];
        let fullest = pool
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                let (&at, &n) = h.free.iter().find(|&(_, &n)| n >= len)?;
                Some((h.free_bytes, i, at, n))
            })
            .min_by_key(|&(free, ..)| free);
        if let Some((_, i, at, n)) = fullest
            && let Some(h) = pool.heaps[i].as_mut()
        {
            h.free.remove(&at);
            if n > len {
                h.free.insert(at + len, n - len);
            }
            h.free_bytes -= len;
            return Some((h.heap.clone(), i, at));
        }
        if pool.refused {
            return None;
        }
    }
    let heap_bytes = heap_size(kind, tight_vram());
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: heap_bytes,
        Properties: match kind {
            Kind::Card | Kind::CardTiles => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.ok().and(heap) else {
        let mut pools = pools();
        let pool = &mut pools[kind as usize];
        if !pool.refused {
            pool.refused = true;
            tracing::warn!(kind = kind as usize, "no heap for placed buffers: buffers of this kind are committed from now on");
        }
        return None;
    };
    crate::made::at("heap of placed buffers", heap_bytes);
    crate::hostmem::heap_of_pieces(kind.place(), heap_bytes);
    crate::host::name(&heap, || "a heap of placed buffers".into());
    let mut free = BTreeMap::new();
    if heap_bytes > len {
        free.insert(len, heap_bytes - len);
    }
    let made = Heap { heap: heap.clone(), size: heap_bytes, free, free_bytes: heap_bytes - len };
    let mut pools = pools();
    let pool = &mut pools[kind as usize];
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    Some((heap, number, 0))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: Kind, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its kind's spare (module comment,
/// "Heaps go back"; [`releases_empty`]).
fn put_back(kind: Kind, heap: usize, mut at: u64, mut len: u64) {
    let released = {
        let mut pools = pools();
        let pool = &mut pools[kind as usize];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        h.free_bytes += len;
        if let Some((&before, &n)) = h.free.range(..at).next_back()
            && before + n == at
        {
            h.free.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = h.free.get(&(at + len)) {
            h.free.remove(&(at + len));
            len += n;
        }
        h.free.insert(at, len);
        let other_empty = || pool.heaps.iter().enumerate().any(|(i, h)| i != heap && h.as_ref().is_some_and(Heap::empty));
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty) && releases_empty(kind, other_empty(), card_short) {
            pool.heaps[heap].take()
        } else {
            None
        }
    };
    // Dropped outside the lock: the host's release of the heap.
    if let Some(h) = released {
        crate::hostmem::heap_of_pieces_gone(kind.place(), h.size);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = size.max(1).next_multiple_of(STEP);
    if len > MOST {
        return None;
    }
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.kind, self.number, self.at, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool` ([`tiles_kind`]), with no buffer in it; `None` where it is
/// larger or no heap has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let kind = tiles_kind(kind);
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// The kind of heap a [`Tiles`] of `kind` is cut from: the card's tiles from
/// heaps of their own ([`Kind::CardTiles`]).
fn tiles_kind(kind: Kind) -> Kind {
    if kind == Kind::Card { Kind::CardTiles } else { kind }
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools().iter().map(|p| p.heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_its_pool_by_its_number() {
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, i, "{kind:?}");
        }
        assert_eq!(pools().len(), KINDS);
    }

    /// The card's tiles: heaps of their own, in the card's memory, of the
    /// size of the card's heaps; the other kinds' tiles stay in their kind.
    #[test]
    fn card_tiles_are_heaps_of_their_own_in_the_cards_memory() {
        assert_eq!(tiles_kind(Kind::Card), Kind::CardTiles);
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared, Kind::CardTiles] {
            assert_eq!(tiles_kind(kind), kind);
        }
        for kind in Kind::ALL {
            let card = matches!(kind, Kind::Card | Kind::CardTiles);
            assert_eq!(kind.on_card(), card, "{kind:?}");
            let place = if card { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc };
            assert_eq!(kind.place(), place, "{kind:?}");
        }
        for tight in [false, true] {
            assert_eq!(heap_size(Kind::CardTiles, tight), heap_size(Kind::Card, tight));
        }
    }

    /// 128 MiB heaps, but 64 MiB ones for the card's memory on a budget of
    /// 8 GiB or less; every size whole 64 KiB steps with room for the
    /// largest piece.
    #[test]
    fn heap_sizes_by_kind_and_budget() {
        for kind in Kind::ALL {
            assert_eq!(heap_size(kind, false), HEAP, "{kind:?}");
            assert_eq!(heap_size(kind, true), if kind.on_card() { TIGHT_HEAP } else { HEAP }, "{kind:?}");
            for tight in [false, true] {
                let size = heap_size(kind, tight);
                assert!(size.is_multiple_of(STEP) && size >= MOST, "{kind:?} {size}");
            }
        }
    }

    /// A heap left empty is released when another of its kind is empty (the
    /// card's shortage is then not asked); else, for the card's memory, when
    /// the card is short of memory (no spare kept), never for the PC's.
    #[test]
    fn an_empty_heap_goes_by_the_spare_and_the_cards_shortage() {
        for kind in Kind::ALL {
            assert!(releases_empty(kind, true, || panic!("asked with another heap empty")));
            assert!(!releases_empty(kind, false, || false), "{kind:?}: the spare is kept");
            assert_eq!(releases_empty(kind, false, || true), kind.on_card(), "{kind:?} short of memory");
        }
    }

    /// The card is short on a budget of 8 GiB or less, or past the target.
    #[test]
    fn the_card_is_short_on_a_tight_budget_or_past_its_target() {
        let budget = 12u64 << 30;
        let at = |used| Some(crate::cardmem::Figures { budget, system: budget, used });
        let target = at(0).unwrap().target();
        assert!(!short_of_card(false, None));
        assert!(short_of_card(true, None));
        assert!(!short_of_card(false, at(target)));
        assert!(short_of_card(false, at(target + 1)));
        assert!(short_of_card(true, at(0)));
    }

    /// [`Tiles`] of the card's memory, their whole life on a device (WARP:
    /// no card is used; the card's state is said by the test, so no host is
    /// made). Cut from a heap of [`Kind::CardTiles`], none of [`Kind::Card`]
    /// made for them; a second from the same heap, the fullest with room;
    /// both given back, joined into one free piece, the heap kept as its
    /// kind's spare. With the card short of memory, a piece cut from the
    /// spare and given back leaves it empty and it is released; on a budget
    /// of 8 GiB or less, a heap made is of 64 MiB, and released as empty by
    /// its own size.
    #[test]
    #[ignore = "requires D3D12 (the WARP adapter is enough)"]
    fn card_tiles_lifecycle_on_warp() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain creation.
        let device: ID3D12Device = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let warp: IDXGIAdapter = factory.EnumWarpAdapter().expect("the WARP adapter");
            let mut device = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a WARP device");
            device.expect("a WARP device")
        };
        let held = |kind: Kind| pools()[kind as usize].heaps.iter().flatten().count();
        let alive = |number: usize| pools()[Kind::CardTiles as usize].heaps[number].is_some();
        let card_heaps = held(Kind::Card);
        let pool = crate::hostmem::Pool::RayTracing;

        // Room on the card: the spare stays.
        CARD_SAID.set(Some((false, false)));
        let first = tiles(&device, Kind::Card, pool, STEP).expect("a piece");
        let second = tiles(&device, Kind::Card, pool, 2 * STEP).expect("a second piece");
        assert_eq!((first.kind, second.kind), (Kind::CardTiles, Kind::CardTiles));
        assert_eq!(first.number, second.number, "the fullest heap with room");
        assert_ne!(first.at, second.at);
        assert_eq!(held(Kind::Card), card_heaps, "no heap of the card's buffers made");
        let number = first.number;
        {
            let pools = pools();
            let h = pools[Kind::CardTiles as usize].heaps[number].as_ref().expect("the heap");
            assert_eq!(h.size, HEAP);
            assert_eq!(h.free_bytes, h.size - 3 * STEP);
        }
        drop(first);
        drop(second);
        {
            let pools = pools();
            let h = pools[Kind::CardTiles as usize].heaps[number].as_ref().expect("kept as the spare");
            assert!(h.empty());
            assert_eq!(h.free.len(), 1, "the free pieces joined again");
        }

        // Short of memory: the spare goes once it is empty again.
        CARD_SAID.set(Some((false, true)));
        let released = COUNT[3].load(Ordering::Relaxed);
        let third = tiles(&device, Kind::Card, pool, STEP).expect("a piece of the spare");
        assert_eq!(third.number, number, "cut from the spare");
        drop(third);
        assert!(!alive(number), "no spare kept short of memory");
        assert_eq!(COUNT[3].load(Ordering::Relaxed), released + 1);

        // A budget of 8 GiB or less: a heap of 64 MiB, released by its size.
        CARD_SAID.set(Some((true, true)));
        let fourth = tiles(&device, Kind::Card, pool, STEP).expect("a piece of a new heap");
        let number = fourth.number;
        assert_eq!(pools()[Kind::CardTiles as usize].heaps[number].as_ref().expect("the heap").size, TIGHT_HEAP);
        drop(fourth);
        assert!(!alive(number), "an empty heap of 64 MiB is empty");
        CARD_SAID.set(None);
    }
}
