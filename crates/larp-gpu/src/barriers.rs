//! The title's barrier groups and the layer's own waits on host lists.
//!
//! The title records its orderings as barrier groups only (`BarrierX`,
//! `crate::list` `barrier_groups`): PC `D3D12_BARRIER_GROUP`s of buffer and
//! texture barriers, the values PC sync, access and layout constants.
//! Each call goes to the host as one `Barrier` call: its buffer
//! entries as global barriers, one per entry with its four values
//! unchanged (those that order nothing on the host, SyncBefore or
//! SyncAfter NONE, are dropped), and its texture entries as texture
//! barriers on the host textures ([`Read::texture`]). A buffer barrier's
//! resource has no host counterpart: a title buffer's bytes are served by
//! whichever host buffer holds their address (its host copy,
//! `crate::shadow`; the graphics heap's one buffer, `crate::heapfeed`; a
//! piece's buffer, `crate::pieces`), so no one host
//! resource stands for it. The layer's own waits become global barriers
//! that name what follows them ([`Wait`]).
//!
//! # Textures
//!
//! A title texture's host texture is in the layout the title's records
//! state, subresource by subresource, at every point of the order in which
//! the lists are submitted. The title makes that true by itself: it creates
//! the texture with its initial layout (the host texture is made in it,
//! `crate::resource` `hosted`, at its first use or at the first barrier
//! that names it, so that none is recorded without it), records a barrier
//! wherever a use needs another layout, and states a list's first use of a
//! texture in a list of its own that it submits ahead.
//! The layer changes no title texture's
//! layout for a use that mirrors a title command (a draw's targets, a
//! table's views, a copy, a clear, a resolve): the title recorded the
//! layout each needs. A host texture named by enhanced barriers is named by
//! no legacy `ResourceBarrier` (the specification allows the two on one
//! texture only through the common state): a legacy transition of the
//! title's is recorded as the texture barrier it stands for
//! ([`title_transition`]), its other legacy barriers of a texture name no
//! resource (`crate::list` `host_barrier`). The layer's own textures (a
//! depth texture's twins, an object at a loaded handle,
//! `crate::resource::HostTexture::rest`) keep legacy states, and an entry
//! of the title's that names one is not passed.
//!
//! An entry is translated by itself, so the layout before one entry is the
//! layout after the entry before it without the layer keeping any
//! ([`side`]):
//! - SHADER_RESOURCE becomes GENERIC_READ, and an access SHADER_RESOURCE
//!   in a read layout also has COPY_SOURCE, its sync COPY: a texture the
//!   title's shaders read is one the layer's copies read too (frame
//!   generation's copies of the upscaler's inputs, a cast view's copy),
//!   with no barrier of the layer's. A list cannot bracket such a read: it
//!   does not know the layout a texture has at its start.
//! - Layout 31, the back buffer handed to the display (state 22), becomes
//!   the common layout with any access: the layer reads the frame from it
//!   there (`crate::host` `present`).
//! - UNORDERED_ACCESS on a depth texture becomes the common layout with
//!   any access. The host gives a depth texture no unordered access: the
//!   shaders write its colour twin (`crate::resource::Twin`), and the
//!   common layout holds the reads and writes of the copies between the
//!   two, which stand at these entries: behind one that enters the layout
//!   the depth texture is copied to the twin, ahead of one that leaves it
//!   the twin to the depth texture ([`Read::twins`]). The entry's sync
//!   and access are also passed as a global barrier, which orders the
//!   twin's writes and reads: the texture barrier does not name the twin.
//! - Everything else, the subresource range and the flags, is the title's.
//!
//! What the layer records of its own on a title texture outside these: at
//! a submission, ahead of or behind its lists (uploads, the copy back of
//! written textures, the capture, the present), bracketed from and to the
//! layout each subresource has there ([`bracket`]), which each list's
//! entries are applied to when the list is submitted
//! (`crate::host::HostList::layouts_submitted`).
//!
//! An indirect record is ordered before its fetch by the title's barriers
//! alone, passed through, wherever they stand on the one host queue, and by
//! its waits for memory values, which need no barrier: the write a queue
//! waits for ends its `ExecuteCommandLists` call
//! (`crate::host::Host::send_groups`), the waiter's list is sent after it,
//! and D3D12 finishes and flushes a call's work at its completion
//! (DirectX-Specs `D3D12EnhancedBarriers.md`). The layer orders only what it
//! writes itself, the clamp's scratch ([`Wait::ClampAfter`]).
//!
//! With diagnostics each call and each wait of the layer's own is a line of
//! the frame dump's ops file, and the diagnostics report counts them.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_TYPE_GLOBAL, D3D12_BARRIER_TYPE_TEXTURE,
    D3D12_GLOBAL_BARRIER, D3D12_TEXTURE_BARRIER, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource,
};
use windows::core::Interface;

use crate::host::HostList;

// D3D12_BARRIER_SYNC bits.
pub(crate) const SYNC_NONE: u32 = 0;
pub(crate) const SYNC_ALL: u32 = 0x1;
const SYNC_INDEX_INPUT: u32 = 0x4;
const SYNC_VERTEX_SHADING: u32 = 0x8;
const SYNC_PIXEL_SHADING: u32 = 0x10;
const SYNC_DEPTH_STENCIL: u32 = 0x20;
const SYNC_RENDER_TARGET: u32 = 0x40;
const SYNC_COMPUTE_SHADING: u32 = 0x80;
const SYNC_RAYTRACING: u32 = 0x100;
pub(crate) const SYNC_COPY: u32 = 0x200;
const SYNC_RESOLVE: u32 = 0x400;
pub(crate) const SYNC_EXECUTE_INDIRECT: u32 = 0x800;
pub(crate) const SYNC_ALL_SHADING: u32 = 0x1000;
const SYNC_BUILD_RTAS: u32 = 0x80_0000;
const SYNC_COPY_RTAS: u32 = 0x100_0000;
const SYNC_CLEAR_UAV: u32 = 0x8000;
// D3D12_BARRIER_ACCESS bits.
pub(crate) const ACCESS_COMMON: u32 = 0;
const ACCESS_VERTEX_BUFFER: u32 = 0x1;
const ACCESS_CONSTANT_BUFFER: u32 = 0x2;
const ACCESS_INDEX_BUFFER: u32 = 0x4;
const ACCESS_RENDER_TARGET: u32 = 0x8;
pub(crate) const ACCESS_UNORDERED_ACCESS: u32 = 0x10;
const ACCESS_DEPTH_STENCIL_WRITE: u32 = 0x20;
const ACCESS_DEPTH_STENCIL_READ: u32 = 0x40;
pub(crate) const ACCESS_SHADER_RESOURCE: u32 = 0x80;
pub(crate) const ACCESS_INDIRECT_ARGUMENT: u32 = 0x200;
pub(crate) const ACCESS_COPY_DEST: u32 = 0x400;
pub(crate) const ACCESS_COPY_SOURCE: u32 = 0x800;
const ACCESS_RESOLVE_DEST: u32 = 0x1000;
const ACCESS_RESOLVE_SOURCE: u32 = 0x2000;
const ACCESS_RTAS_READ: u32 = 0x4000;
const ACCESS_SHADING_RATE_SOURCE: u32 = 0x10000;
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;
// D3D12_BARRIER_LAYOUT values; 31 is the console's for a back buffer handed
// to the display.
pub(crate) const LAYOUT_UNDEFINED: u32 = u32::MAX;
pub(crate) const LAYOUT_COMMON: u32 = 0;
const LAYOUT_GENERIC_READ: u32 = 1;
const LAYOUT_RENDER_TARGET: u32 = 2;
pub(crate) const LAYOUT_UNORDERED_ACCESS: u32 = 3;
const LAYOUT_DEPTH_STENCIL_WRITE: u32 = 4;
const LAYOUT_DEPTH_STENCIL_READ: u32 = 5;
const LAYOUT_SHADER_RESOURCE: u32 = 6;
pub(crate) const LAYOUT_COPY_SOURCE: u32 = 7;
pub(crate) const LAYOUT_COPY_DEST: u32 = 8;
const LAYOUT_RESOLVE_SOURCE: u32 = 9;
const LAYOUT_RESOLVE_DEST: u32 = 10;
const LAYOUT_SHADING_RATE_SOURCE: u32 = 11;
const LAYOUT_DIRECT_QUEUE_COMMON: u32 = 18;
const LAYOUT_DIRECT_GENERIC_READ: u32 = 19;
const LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS: u32 = 20;
const LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE: u32 = 21;
const LAYOUT_DIRECT_QUEUE_COPY_SOURCE: u32 = 22;
const LAYOUT_DIRECT_QUEUE_COPY_DEST: u32 = 23;
const LAYOUT_DISPLAYED: u32 = 31;

/// Pure read-only `D3D12_BARRIER_ACCESS` bits (never write memory).
/// Note `ACCESS_COMMON` (0) represents any read or write, so read-only checks
/// require a non-zero bitmask strictly within this set.
const ACCESS_READ_ONLY: u32 = ACCESS_VERTEX_BUFFER
    | ACCESS_CONSTANT_BUFFER
    | ACCESS_INDEX_BUFFER
    | ACCESS_DEPTH_STENCIL_READ
    | ACCESS_SHADER_RESOURCE
    | ACCESS_INDIRECT_ARGUMENT
    | ACCESS_COPY_SOURCE
    | ACCESS_RESOLVE_SOURCE
    | ACCESS_RTAS_READ
    | ACCESS_SHADING_RATE_SOURCE;

/// Texture-only `D3D12_BARRIER_ACCESS` bits incompatible with `LAYOUT_COMMON`
/// (`LAYOUTS[0]`) that can never apply to a buffer or a colour UAV twin.
const NON_COMMON_TEX_ACCESS: u32 = ACCESS_RENDER_TARGET
    | ACCESS_DEPTH_STENCIL_WRITE
    | ACCESS_DEPTH_STENCIL_READ
    | ACCESS_RESOLVE_DEST
    | ACCESS_RESOLVE_SOURCE
    | ACCESS_SHADING_RATE_SOURCE;

const _: () = {
    use windows::Win32::Graphics::Direct3D12::*;
    assert!(SYNC_NONE == D3D12_BARRIER_SYNC_NONE.0 as u32);
    assert!(SYNC_ALL == D3D12_BARRIER_SYNC_ALL.0 as u32);
    assert!(SYNC_INDEX_INPUT == D3D12_BARRIER_SYNC_INDEX_INPUT.0 as u32);
    assert!(SYNC_VERTEX_SHADING == D3D12_BARRIER_SYNC_VERTEX_SHADING.0 as u32);
    assert!(SYNC_PIXEL_SHADING == D3D12_BARRIER_SYNC_PIXEL_SHADING.0 as u32);
    assert!(SYNC_DEPTH_STENCIL == D3D12_BARRIER_SYNC_DEPTH_STENCIL.0 as u32);
    assert!(SYNC_RENDER_TARGET == D3D12_BARRIER_SYNC_RENDER_TARGET.0 as u32);
    assert!(SYNC_COMPUTE_SHADING == D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32);
    assert!(SYNC_RAYTRACING == D3D12_BARRIER_SYNC_RAYTRACING.0 as u32);
    assert!(SYNC_COPY == D3D12_BARRIER_SYNC_COPY.0 as u32);
    assert!(SYNC_RESOLVE == D3D12_BARRIER_SYNC_RESOLVE.0 as u32);
    assert!(SYNC_EXECUTE_INDIRECT == D3D12_BARRIER_SYNC_EXECUTE_INDIRECT.0 as u32);
    assert!(SYNC_ALL_SHADING == D3D12_BARRIER_SYNC_ALL_SHADING.0 as u32);
    assert!(SYNC_BUILD_RTAS == D3D12_BARRIER_SYNC_BUILD_RAYTRACING_ACCELERATION_STRUCTURE.0 as u32);
    assert!(SYNC_COPY_RTAS == D3D12_BARRIER_SYNC_COPY_RAYTRACING_ACCELERATION_STRUCTURE.0 as u32);
    assert!(SYNC_CLEAR_UAV == D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0 as u32);
    assert!(ACCESS_COMMON == D3D12_BARRIER_ACCESS_COMMON.0 as u32);
    assert!(ACCESS_VERTEX_BUFFER == D3D12_BARRIER_ACCESS_VERTEX_BUFFER.0 as u32);
    assert!(ACCESS_CONSTANT_BUFFER == D3D12_BARRIER_ACCESS_CONSTANT_BUFFER.0 as u32);
    assert!(ACCESS_INDEX_BUFFER == D3D12_BARRIER_ACCESS_INDEX_BUFFER.0 as u32);
    assert!(ACCESS_RENDER_TARGET == D3D12_BARRIER_ACCESS_RENDER_TARGET.0 as u32);
    assert!(ACCESS_UNORDERED_ACCESS == D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32);
    assert!(ACCESS_DEPTH_STENCIL_WRITE == D3D12_BARRIER_ACCESS_DEPTH_STENCIL_WRITE.0 as u32);
    assert!(ACCESS_DEPTH_STENCIL_READ == D3D12_BARRIER_ACCESS_DEPTH_STENCIL_READ.0 as u32);
    assert!(ACCESS_SHADER_RESOURCE == D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32);
    assert!(ACCESS_INDIRECT_ARGUMENT == D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT.0 as u32);
    assert!(ACCESS_COPY_DEST == D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32);
    assert!(ACCESS_COPY_SOURCE == D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    assert!(ACCESS_RESOLVE_DEST == D3D12_BARRIER_ACCESS_RESOLVE_DEST.0 as u32);
    assert!(ACCESS_RESOLVE_SOURCE == D3D12_BARRIER_ACCESS_RESOLVE_SOURCE.0 as u32);
    assert!(ACCESS_RTAS_READ == D3D12_BARRIER_ACCESS_RAYTRACING_ACCELERATION_STRUCTURE_READ.0 as u32);
    assert!(ACCESS_SHADING_RATE_SOURCE == D3D12_BARRIER_ACCESS_SHADING_RATE_SOURCE.0 as u32);
    assert!(ACCESS_NO_ACCESS == D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32);
    assert!(LAYOUT_DIRECT_QUEUE_COMMON == D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COMMON.0 as u32);
    assert!(LAYOUT_DIRECT_GENERIC_READ == D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ.0 as u32);
    assert!(LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS == D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS.0 as u32);
    assert!(LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE == D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE.0 as u32);
    assert!(LAYOUT_DIRECT_QUEUE_COPY_SOURCE == D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_SOURCE.0 as u32);
    assert!(LAYOUT_DIRECT_QUEUE_COPY_DEST == D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_DEST.0 as u32);
};

fn parse_scoped_barriers(raw: Option<&str>) -> bool {
    raw.map(str::trim).is_some_and(|v| {
        v.eq_ignore_ascii_case("1")
            || v.eq_ignore_ascii_case("on")
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
    })
}

/// Opt-in scoped enhanced barriers (`LARP_SCOPED_BARRIERS`, default off / `0`;
/// `1`/`on`/`true`/`yes` enables): drops redundant same-stage subset buffer
/// RAR barriers, narrows `NO_ACCESS` / colour-twin barriers without
/// `ACCESS_COMMON` inflation, scopes `around()` / `depth_written()` by layout,
/// and batches depth-twin copies.
pub(crate) fn scoped_barriers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_scoped_barriers(std::env::var("LARP_SCOPED_BARRIERS").ok().as_deref());
        if on {
            tracing::info!("barriers: LARP_SCOPED_BARRIERS=1, scoped enhanced barriers enabled");
        }
        on
    })
}

/// Whether `layout` is an unordered-access texture layout (either queue-agnostic
/// `UNORDERED_ACCESS` or `DIRECT_QUEUE_UNORDERED_ACCESS`).
#[inline]
fn is_uav_layout(layout: u32) -> bool {
    matches!(layout, LAYOUT_UNORDERED_ACCESS | LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS)
}

#[inline]
fn is_read_only_access(access: u32) -> bool {
    access != ACCESS_COMMON && access != ACCESS_NO_ACCESS && (access & !ACCESS_READ_ONLY) == 0
}

/// Whether `sync` names exactly one non-aggregate hardware pipeline stage
/// (explicitly excluding multi-bit OR masks such as `COMPUTE | PIXEL` and
/// aggregate constants such as `SYNC_ALL`, `SYNC_DRAW`, `SYNC_ALL_SHADING`,
/// and `SYNC_NON_PIXEL_SHADING`).
#[inline]
fn is_single_atomic_sync(sync: u32) -> bool {
    matches!(
        sync,
        SYNC_INDEX_INPUT
            | SYNC_VERTEX_SHADING
            | SYNC_PIXEL_SHADING
            | SYNC_DEPTH_STENCIL
            | SYNC_RENDER_TARGET
            | SYNC_COMPUTE_SHADING
            | SYNC_RAYTRACING
            | SYNC_COPY
            | SYNC_EXECUTE_INDIRECT
            | SYNC_BUILD_RTAS
            | SYNC_COPY_RTAS
    )
}

/// Whether a global/buffer barrier is a provably redundant read-after-read
/// barrier within a single non-aggregate pipeline stage:
/// - `AccessBefore` and `AccessAfter` are both strictly read-only (never
///   `ACCESS_COMMON` and never `ACCESS_NO_ACCESS`, preserving D3D12 WAR
///   execution barriers such as `Read -> NO_ACCESS`),
/// - `AccessAfter` is a subset of `AccessBefore` (no new read cache domain to
///   invalidate),
/// - `SyncBefore == SyncAfter` and `is_single_atomic_sync(SyncBefore)` (exact
///   single non-aggregate hardware stage, preserving cross-stage chains,
///   transitive subset-stage waits such as `COMPUTE(UAV) -> (COMPUTE->COMPUTE) -> ((COMPUTE|PIXEL)->PIXEL)`,
///   multi-stage masks like `(COMPUTE|PIXEL) -> (COMPUTE|PIXEL)`, and aggregate
///   syncs like `SYNC_ALL_SHADING -> SYNC_ALL_SHADING`),
/// - and it does not order `ExecuteIndirect` (`!g.orders_indirect()`).
#[inline]
fn is_redundant_rar(g: Global) -> bool {
    if g.orders_indirect()
        || !is_read_only_access(g.access[0])
        || !is_read_only_access(g.access[1])
    {
        return false;
    }
    (g.access[1] & !g.access[0]) == 0 && g.sync[0] == g.sync[1] && is_single_atomic_sync(g.sync[0])
}

/// Picks a stage-native, pure read-only access bit to substitute for
/// `ACCESS_NO_ACCESS` in a `D3D12_GLOBAL_BARRIER` (which D3D12 rejects with
/// `NO_ACCESS`), avoiding `ACCESS_COMMON` write flushes and stage widening.
#[inline]
fn no_access_substitute(sync: u32) -> Option<u32> {
    if sync == SYNC_NONE || sync & SYNC_ALL != 0 {
        return None;
    }
    if sync
        & (SYNC_ALL_SHADING
            | SYNC_COMPUTE_SHADING
            | SYNC_VERTEX_SHADING
            | SYNC_PIXEL_SHADING
            | SYNC_RAYTRACING)
        != 0
    {
        Some(ACCESS_SHADER_RESOURCE)
    } else if sync & SYNC_COPY != 0 {
        Some(ACCESS_COPY_SOURCE)
    } else if sync & SYNC_EXECUTE_INDIRECT != 0 {
        Some(ACCESS_INDIRECT_ARGUMENT)
    } else if sync & SYNC_INDEX_INPUT != 0 {
        Some(ACCESS_INDEX_BUFFER)
    } else if sync & (SYNC_BUILD_RTAS | SYNC_COPY_RTAS) != 0 {
        Some(ACCESS_RTAS_READ)
    } else if sync & SYNC_DEPTH_STENCIL != 0 {
        Some(ACCESS_DEPTH_STENCIL_READ)
    } else if sync & SYNC_RESOLVE != 0 {
        Some(ACCESS_RESOLVE_SOURCE)
    } else {
        None
    }
}

/// Narrows a `Global` barrier that failed [`Global::global_takes`] without
/// inflating it to `[ACCESS_COMMON, ACCESS_COMMON]` whenever a strictly legal
/// D3D12 global access pair exists.
fn narrow_global_access(g: Global) -> Option<[u32; 2]> {
    let [mut before, mut after] = g.access;
    if before == ACCESS_NO_ACCESS {
        before = no_access_substitute(g.sync[0])?;
    }
    if after == ACCESS_NO_ACCESS {
        after = no_access_substitute(g.sync[1])?;
    }
    let candidate = Global { sync: g.sync, access: [before, after] };
    if candidate.global_takes() {
        return Some([before, after]);
    }
    if before != ACCESS_COMMON && after != ACCESS_COMMON {
        let b = before & !NON_COMMON_TEX_ACCESS;
        let a = after & !NON_COMMON_TEX_ACCESS;
        if b != 0 && a != 0 {
            let stripped = Global { sync: g.sync, access: [b, a] };
            if stripped.global_takes() {
                return Some([b, a]);
            }
        }
    }
    None
}

/// Computes the optional global barrier for a depth texture's colour UAV twin
/// (`Read::texture`), parameterized by `scoped` (`LARP_SCOPED_BARRIERS`).
fn twin_global_for(layout: [u32; 2], sync: [u32; 2], access: [u32; 2], scoped: bool) -> Option<Global> {
    let raw = Global { sync, access };
    if !scoped || !raw.known() {
        return Some(raw);
    }
    let touches_twin = |l: u32| is_uav_layout(l) || matches!(l, LAYOUT_COMMON | LAYOUT_DIRECT_QUEUE_COMMON);
    if !touches_twin(layout[0]) && !touches_twin(layout[1]) {
        return None;
    }
    let with_copy = |s: u32| if s == SYNC_NONE || s & SYNC_ALL != 0 { s } else { s | SYNC_COPY };
    let mut out_sync = sync;
    let mut out_access = access;
    for i in 0..2 {
        let a = access[i];
        if a == ACCESS_COMMON || a == ACCESS_NO_ACCESS {
            continue;
        }
        let cleaned = a & !NON_COMMON_TEX_ACCESS;
        if cleaned != 0 {
            out_access[i] = cleaned;
        } else {
            out_access[i] = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;
            out_sync[i] = with_copy(out_sync[i]);
        }
    }
    Some(Global { sync: out_sync, access: out_access })
}

/// Direction of a depth texture's colour-twin copy for a layout transition
/// `from -> to`: `Some(true)` = copy depth into twin (`twin_in`),
/// `Some(false)` = copy twin back into depth (`twin_out`), `None` = no copy.
/// When `scoped` is true, recognizes both `LAYOUT_UNORDERED_ACCESS` and
/// `LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS` (`20`) consistently with `side_for`
/// and `twin_global_for`.
#[inline]
fn twin_direction(from: u32, to: u32, scoped: bool) -> Option<bool> {
    let uav = |l: u32| if scoped { is_uav_layout(l) } else { l == LAYOUT_UNORDERED_ACCESS };
    if uav(to) && !uav(from) && from != LAYOUT_UNDEFINED {
        Some(true)
    } else if uav(from) && !uav(to) && to != LAYOUT_UNDEFINED {
        Some(false)
    } else {
        None
    }
}

/// The sync bits the title's sync mapping gives (`gctx_state_code_to_barrier_sync`
/// 0x144E3A780; the title's global barrier ORs pending ones): ALL,
/// INDEX_INPUT, VERTEX_SHADING, PIXEL_SHADING, DEPTH_STENCIL, RENDER_TARGET,
/// COMPUTE_SHADING, COPY, RESOLVE, EXECUTE_INDIRECT, ALL_SHADING.
const SYNC_IMAGE: u32 = 0x1 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000;
/// The access bits its access mapping gives (`gctx_state_code_to_barrier_access`
/// 0x144E3A820); NO_ACCESS only alone.
const ACCESS_IMAGE: u32 =
    0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000 | 0x2000 | 0x10000;

/// The accesses each texture layout allows, for the layouts no other
/// contains (the specification's "Layout Access Compatibility", a direct
/// queue's): COMMON (SHADER_RESOURCE, COPY_DEST, COPY_SOURCE,
/// UNORDERED_ACCESS), GENERIC_READ (SHADER_RESOURCE, COPY_SOURCE,
/// DEPTH_STENCIL_READ, RESOLVE_SOURCE, SHADING_RATE_SOURCE), RENDER_TARGET,
/// DEPTH_STENCIL_WRITE (with DEPTH_STENCIL_READ), RESOLVE_DEST. The other
/// access bits are a buffer's, which has no layout.
const LAYOUTS: [u32; 5] = [0x80 | 0x400 | 0x800 | 0x10, 0x80 | 0x800 | 0x40 | 0x2000 | 0x10000, 0x8, 0x20 | 0x40, 0x1000];

/// The most groups a title call has (its batch holds 256), and records of
/// one kind (1,024).
const MOST_GROUPS: u32 = 256;
const MOST_RECORDS: u32 = 1024;

const GROUP_TEXTURE: u32 = 1;
const GROUP_BUFFER: u32 = 2;

/// `D3D12_BARRIER_GROUP` as the title builds it.
#[repr(C)]
struct Group {
    kind: u32,
    count: u32,
    records: *const u8,
}

/// `D3D12_BUFFER_BARRIER`.
#[repr(C)]
struct BufferRecord {
    sync: [u32; 2],
    access: [u32; 2],
    resource: usize,
    offset: u64,
    size: u64,
}

/// `D3D12_TEXTURE_BARRIER`, with its `D3D12_BARRIER_SUBRESOURCE_RANGE`
/// (first mip, mips, first slice, slices, first plane, planes).
#[repr(C)]
struct TextureRecord {
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
    resource: usize,
    sub: [u32; 6],
    flags: u32,
    _pad: u32,
}
/// A texture barrier's first mip level when it names every subresource.
const ALL_SUBRESOURCES: u32 = u32::MAX;
const _: () = assert!(size_of::<Group>() == 16);
const _: () = assert!(size_of::<BufferRecord>() == 40);
const _: () = assert!(size_of::<TextureRecord>() == 64);
const _: () = assert!(size_of::<Global>() == size_of::<D3D12_GLOBAL_BARRIER>());
const _: () = assert!(size_of::<Texture>() == size_of::<D3D12_TEXTURE_BARRIER>());
const _: () = assert!(size_of::<Texture>() == size_of::<TextureRecord>());

/// A texture barrier on a host texture (`D3D12_TEXTURE_BARRIER`'s layout):
/// sync, access and layout before and after, the texture (borrowed: whoever
/// records the barrier holds it), the subresource range (an index with no
/// mip count, all of them for `u32::MAX`; or first mip, mips, first slice,
/// slices, first plane, planes) and the flags (1: discard).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Texture {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) layout: [u32; 2],
    resource: *mut core::ffi::c_void,
    pub(crate) sub: [u32; 6],
    flags: u32,
}

/// Every subresource of a texture, as a barrier's range.
pub(crate) const WHOLE: [u32; 6] = [ALL_SUBRESOURCES, 0, 0, 0, 0, 0];

/// The title layouts in which the title writes a texture (target,
/// unordered access, depth write, copy and resolve destination, the direct
/// queue's of these): a list whose entry takes a texture to one names it
/// as written for the order between the host queues
/// (`crate::host::HostList::stated`).
fn written_layout(layout: u32) -> bool {
    matches!(layout, 2 | 3 | 4 | 8 | 10 | 20 | 23)
}

/// One side of a title texture entry on the host: the layout, access and
/// sync of the title's `(layout, access, sync)` (the module's notes say why
/// each). `depth_unordered`: the texture is a depth texture the title also
/// asks unordered access for.
/// When `scoped` is true, maps both `LAYOUT_UNORDERED_ACCESS` and
/// `LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS` (`20`) consistently with
/// [`twin_global_for`] and [`twin_direction`].
fn side_for(layout: u32, access: u32, sync: u32, depth_unordered: bool, scoped: bool) -> (u32, u32, u32) {
    // (ALL names every stage: no other bit goes with it. NONE goes with no
    // access.)
    let with_copy = |sync: u32| if sync & SYNC_ALL != 0 || sync == SYNC_NONE { sync } else { sync | SYNC_COPY };
    let depth_uav = depth_unordered && if scoped { is_uav_layout(layout) } else { layout == LAYOUT_UNORDERED_ACCESS };
    if depth_uav {
        return if access == ACCESS_NO_ACCESS {
            (LAYOUT_COMMON, access, sync)
        } else {
            (LAYOUT_COMMON, ACCESS_COMMON, with_copy(sync))
        };
    }
    match layout {
        LAYOUT_DISPLAYED => (LAYOUT_COMMON, ACCESS_COMMON, SYNC_ALL),
        LAYOUT_SHADER_RESOURCE | LAYOUT_GENERIC_READ | LAYOUT_DIRECT_GENERIC_READ => {
            let layout = if layout == LAYOUT_SHADER_RESOURCE { LAYOUT_GENERIC_READ } else { layout };
            if access != ACCESS_NO_ACCESS && access & ACCESS_SHADER_RESOURCE != 0 {
                (layout, access | ACCESS_COPY_SOURCE, with_copy(sync))
            } else {
                (layout, access, sync)
            }
        }
        _ => (layout, access, sync),
    }
}

fn side(layout: u32, access: u32, sync: u32, depth_unordered: bool) -> (u32, u32, u32) {
    side_for(layout, access, sync, depth_unordered, scoped_barriers())
}

/// The layout a title texture's host texture is made in for the layout the
/// title creates it with ([`side`]'s; a texture the title creates in no
/// layout, a member of its alias pool, in the common one: the first
/// barrier that names it leaves UNDEFINED, which any layout may be left
/// as).
pub(crate) fn made_in(layout: u32, depth_unordered: bool) -> u32 {
    match side(layout, ACCESS_COMMON, SYNC_ALL, depth_unordered).0 {
        LAYOUT_UNDEFINED => LAYOUT_COMMON,
        layout => layout,
    }
}

/// A legacy resource state the title creates a texture in, as the layout
/// the enhanced barriers specification gives a texture created in it.
pub(crate) fn state_layout(state: u32) -> u32 {
    match crate::host::texture_state(state) {
        0 => LAYOUT_COMMON,
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        0x20 => LAYOUT_DEPTH_STENCIL_READ,
        0x40 | 0x80 | 0xc0 => LAYOUT_SHADER_RESOURCE,
        0x400 => LAYOUT_COPY_DEST,
        0x800 => LAYOUT_COPY_SOURCE,
        0x1000 => LAYOUT_RESOLVE_DEST,
        0x2000 => LAYOUT_RESOLVE_SOURCE,
        0x100_0000 => LAYOUT_SHADING_RATE_SOURCE,
        // Several read states together: with the depth read, the direct
        // queue's (every host queue is one), which holds it.
        state if state & 0x20 != 0 => LAYOUT_DIRECT_GENERIC_READ,
        _ => LAYOUT_GENERIC_READ,
    }
}

/// Whether a texture in host layout `layout` may be used with `access`
/// (one of COPY_SOURCE, COPY_DEST, SHADER_RESOURCE) with no change of
/// layout, by the specification's table of the accesses each layout is
/// compatible with.
fn holds(layout: u32, access: u32) -> bool {
    match access {
        ACCESS_SHADER_RESOURCE => matches!(layout, 0 | 1 | 6 | 18 | 19 | 21),
        ACCESS_COPY_SOURCE => matches!(layout, 0 | 1 | 7 | 18 | 19 | 22),
        ACCESS_COPY_DEST => matches!(layout, 0 | 8 | 18 | 23),
        _ => false,
    }
}

/// The texture barriers that take host texture `texture` of a title
/// texture, at a submission (ahead of or behind its lists: the layouts it
/// has are those of the lists submitted, `HostTexture::layouts`), to a
/// layout in which a list of the layer's may use it with `access`
/// ([`ACCESS_COPY_SOURCE`], [`ACCESS_COPY_DEST`] or, for a shader of the
/// layer's that reads it, [`ACCESS_SHADER_RESOURCE`]), and those that take
/// it back: none for a subresource whose layout holds the access. One in
/// no layout (the title's last barrier left it UNDEFINED) is taken from
/// and back to UNDEFINED with no access, as the specification asks.
pub(crate) fn bracket(texture: &crate::resource::HostTexture, access: u32) -> (Vec<Texture>, Vec<Texture>) {
    let mut there = Vec::new();
    let mut back = Vec::new();
    for (sub, layout) in texture.layouts() {
        if holds(layout, access) {
            continue;
        }
        let [to, from] = around(&texture.texture, sub, layout, access);
        there.push(to);
        back.push(from);
    }
    #[cfg(feature = "diagnostics")]
    stats::add(stats::BRACKETS, there.len() as u64);
    (there, back)
}

/// Maps a D3D12 enhanced texture layout to the exact `(sync, access)` pair
/// compatible with it (when `LARP_SCOPED_BARRIERS=1`), avoiding
/// `SYNC_ALL / ACCESS_COMMON` full-pipeline drains on known layouts.
fn layout_sync_access(layout: u32) -> (u32, u32) {
    match layout {
        LAYOUT_UNDEFINED => (SYNC_NONE, ACCESS_NO_ACCESS),
        LAYOUT_RENDER_TARGET => (SYNC_RENDER_TARGET, ACCESS_RENDER_TARGET),
        l if is_uav_layout(l) => (SYNC_ALL_SHADING | SYNC_CLEAR_UAV, ACCESS_UNORDERED_ACCESS),
        LAYOUT_DEPTH_STENCIL_WRITE => (SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_WRITE | ACCESS_DEPTH_STENCIL_READ),
        LAYOUT_DEPTH_STENCIL_READ => (SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_READ),
        LAYOUT_SHADER_RESOURCE | LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE => (SYNC_ALL_SHADING, ACCESS_SHADER_RESOURCE),
        LAYOUT_COPY_SOURCE | LAYOUT_DIRECT_QUEUE_COPY_SOURCE => (SYNC_COPY, ACCESS_COPY_SOURCE),
        LAYOUT_COPY_DEST | LAYOUT_DIRECT_QUEUE_COPY_DEST => (SYNC_COPY, ACCESS_COPY_DEST),
        LAYOUT_RESOLVE_SOURCE => (SYNC_RESOLVE, ACCESS_RESOLVE_SOURCE),
        LAYOUT_RESOLVE_DEST => (SYNC_RESOLVE, ACCESS_RESOLVE_DEST),
        LAYOUT_SHADING_RATE_SOURCE => (SYNC_PIXEL_SHADING, ACCESS_SHADING_RATE_SOURCE),
        LAYOUT_GENERIC_READ | LAYOUT_DIRECT_GENERIC_READ => {
            (SYNC_ALL_SHADING | SYNC_DEPTH_STENCIL | SYNC_COPY | SYNC_RESOLVE, ACCESS_COMMON)
        }
        _ => (SYNC_ALL, ACCESS_COMMON),
    }
}

/// Pure helper for [`around`], parameterized by `scoped` (`LARP_SCOPED_BARRIERS`).
fn around_for(resource: *mut core::ffi::c_void, sub: [u32; 6], layout: u32, access: u32, scoped: bool) -> [Texture; 2] {
    let (to, used) = match access {
        ACCESS_COPY_DEST => (LAYOUT_COPY_DEST, SYNC_COPY),
        ACCESS_SHADER_RESOURCE => (LAYOUT_SHADER_RESOURCE, SYNC_ALL_SHADING),
        _ => (LAYOUT_COPY_SOURCE, SYNC_COPY),
    };
    // (UNDEFINED holds no access, and is left and entered with no sync.)
    let (sync, held) = if scoped {
        layout_sync_access(layout)
    } else if layout == LAYOUT_UNDEFINED {
        (SYNC_NONE, ACCESS_NO_ACCESS)
    } else {
        (SYNC_ALL, ACCESS_COMMON)
    };
    [
        Texture { sync: [sync, used], access: [held, access], layout: [layout, to], resource, sub, flags: 0 },
        Texture { sync: [used, sync], access: [access, held], layout: [to, layout], resource, sub, flags: 0 },
    ]
}

/// The two barriers that take the subresources `sub` of `texture` from
/// `layout` to the layout of `access` ([`ACCESS_COPY_SOURCE`],
/// [`ACCESS_COPY_DEST`] or [`ACCESS_SHADER_RESOURCE`]) and back.
pub(crate) fn around(texture: &ID3D12Resource, sub: [u32; 6], layout: u32, access: u32) -> [Texture; 2] {
    use windows::core::Interface;
    around_for(texture.as_raw(), sub, layout, access, scoped_barriers())
}

/// Diagnostics (the pass recorder's and the capture's copies inside a
/// title list): the two barriers around a copy out of the first
/// subresource of title texture `texture` where a command of the title's
/// in the list just used it with legacy state `last`
/// (`crate::host::HostList::last_use`), by the layout that use needs: a
/// target's, an unordered access view's, a written depth plane's. None
/// where the layout holds the copy's read: any use that reads the texture
/// through a shader's view ([`side`]), and unordered access to a depth
/// texture, which is its twin's. (Not told apart: a depth view that
/// writes the stencil plane alone, which has the depth plane in a read
/// layout; a depth view that writes no plane and is not sampled, whose
/// layout, DEPTH_STENCIL_READ, does not hold the copy's read.)
#[cfg(feature = "diagnostics")]
pub(crate) fn read_first(texture: &ID3D12Resource, last: u32, depth: bool) -> Option<[Texture; 2]> {
    let layout = match last {
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 if !depth => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        _ => return None,
    };
    Some(around(texture, [0, 0, 0, 0, 0, 0], layout, ACCESS_COPY_SOURCE))
}

/// One `Barrier` call of the texture barriers `barriers` into `list`, a
/// list of the layer's own (nothing for none).
pub(crate) fn record_textures(list: &ID3D12GraphicsCommandList, barriers: &[Texture]) {
    if barriers.is_empty() {
        return;
    }
    match list.cast::<ID3D12GraphicsCommandList7>() {
        Ok(list7) => record(&list7, &[], barriers),
        Err(e) => crate::host::fail(format_args!("a host list is no ID3D12GraphicsCommandList7 ({e})")),
    }
}

/// Pure helper for [`depth_written`], parameterized by `scoped`
/// (`LARP_SCOPED_BARRIERS`). When `scoped` is true, narrows the entry side from
/// `SYNC_ALL` to `SYNC_COPY | SYNC_DEPTH_STENCIL | SYNC_ALL_SHADING` while
/// keeping the exit side conservatively `SYNC_ALL`.
fn depth_written_for(resource: *mut core::ffi::c_void, scoped: bool) -> [Texture; 2] {
    let (common, write) = (LAYOUT_COMMON, LAYOUT_DEPTH_STENCIL_WRITE);
    let entry_sync = if scoped { SYNC_COPY | SYNC_DEPTH_STENCIL | SYNC_ALL_SHADING } else { SYNC_ALL };
    [
        Texture {
            sync: [entry_sync, SYNC_DEPTH_STENCIL],
            access: [ACCESS_COMMON, ACCESS_DEPTH_STENCIL_WRITE],
            layout: [common, write],
            resource,
            sub: WHOLE,
            flags: 0,
        },
        Texture {
            sync: [SYNC_DEPTH_STENCIL, SYNC_ALL],
            access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON],
            layout: [write, common],
            resource,
            sub: WHOLE,
            flags: 0,
        },
    ]
}

/// The barriers that take the whole of a depth texture from the common
/// layout to DEPTH_STENCIL_WRITE and back: around the pass that draws a
/// depth plane's twin into the plane (`crate::host::HostList::twin_out`),
/// where an entry takes the whole texture out of UNORDERED_ACCESS.
pub(crate) fn depth_written(texture: &crate::resource::HostTexture) -> [Texture; 2] {
    use windows::core::Interface;
    depth_written_for(texture.texture.as_raw(), scoped_barriers())
}

/// A global barrier: sync before and after, access before and after
/// (`D3D12_GLOBAL_BARRIER`'s layout).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Global {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
}

/// What a group of an unknown type or an entry with a value outside the
/// title's mappings becomes: everything before, everything after.
pub(crate) const FULL: Global = Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_COMMON, ACCESS_COMMON] };

impl Global {
    /// Whether what follows it reads indirect arguments behind it: SyncAfter
    /// covers execute-indirect and AccessAfter names indirect arguments or
    /// any access (the test vkd3d-proton makes,
    /// `d3d12_barrier_invalidates_indirect_arguments`).
    pub(crate) fn orders_indirect(&self) -> bool {
        self.sync[1] & (SYNC_ALL | SYNC_EXECUTE_INDIRECT) != 0
            && (self.access[1] == ACCESS_COMMON || self.access[1] & ACCESS_INDIRECT_ARGUMENT != 0)
    }

    /// Whether D3D12 takes its access pair in a global barrier. A global
    /// barrier changes no texture's layout, so it "may not be used in
    /// transitions that otherwise would require a layout change"
    /// (Microsoft's D3D12EnhancedBarriers.md, "Global Barriers"; the debug
    /// layer's id 1331, and the list does not close): the accesses a
    /// texture can be given, before and after together, must be ones a
    /// single layout allows ([`LAYOUTS`]; that this is the runtime's test
    /// is read from its two refusals, DEPTH_STENCIL_WRITE to
    /// SHADER_RESOURCE and the rule for COMMON, not from the
    /// specification). Any access before (COMMON) goes with any after
    /// alone, and NO_ACCESS is no global barrier's.
    fn global_takes(&self) -> bool {
        let [before, after] = self.access;
        if before == ACCESS_COMMON || after == ACCESS_COMMON {
            return after == ACCESS_COMMON && before != ACCESS_NO_ACCESS;
        }
        if before == ACCESS_NO_ACCESS || after == ACCESS_NO_ACCESS {
            return false;
        }
        let textures = (before | after) & LAYOUTS.iter().fold(0, |all, l| all | l);
        LAYOUTS.iter().any(|layout| textures & !layout == 0)
    }

    /// Whether its values are in the image of the title's mappings.
    fn known(&self) -> bool {
        let access = |a: u32| a == ACCESS_NO_ACCESS || a & !ACCESS_IMAGE == 0;
        self.sync.iter().all(|&s| s & !SYNC_IMAGE == 0) && self.access.iter().all(|&a| access(a))
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn text(&self) -> String {
        format!(
            "sync {}>{} access {}>{}",
            sync_name(self.sync[0]),
            sync_name(self.sync[1]),
            access_name(self.access[0]),
            access_name(self.access[1])
        )
    }
}

#[cfg(feature = "diagnostics")]
const SYNC_NAMES: [(u32, &str); 19] = [
    (0x1, "ALL"),
    (0x2, "DRAW"),
    (0x4, "INDEX_INPUT"),
    (0x8, "VERTEX_SHADING"),
    (0x10, "PIXEL_SHADING"),
    (0x20, "DEPTH_STENCIL"),
    (0x40, "RENDER_TARGET"),
    (0x80, "COMPUTE_SHADING"),
    (0x100, "RAYTRACING"),
    (0x200, "COPY"),
    (0x400, "RESOLVE"),
    (0x800, "EXECUTE_INDIRECT"),
    (0x1000, "ALL_SHADING"),
    (0x2000, "NON_PIXEL_SHADING"),
    (0x4000, "EMIT_RTAS_POSTBUILD_INFO"),
    (0x8000, "CLEAR_UAV"),
    (0x80_0000, "BUILD_RTAS"),
    (0x100_0000, "COPY_RTAS"),
    (0x8000_0000, "SPLIT"),
];

#[cfg(feature = "diagnostics")]
const ACCESS_NAMES: [(u32, &str); 18] = [
    (0x1, "VERTEX_BUFFER"),
    (0x2, "CONSTANT_BUFFER"),
    (0x4, "INDEX_BUFFER"),
    (0x8, "RENDER_TARGET"),
    (0x10, "UNORDERED_ACCESS"),
    (0x20, "DEPTH_STENCIL_WRITE"),
    (0x40, "DEPTH_STENCIL_READ"),
    (0x80, "SHADER_RESOURCE"),
    (0x100, "STREAM_OUTPUT"),
    (0x200, "INDIRECT_ARGUMENT"),
    (0x400, "COPY_DEST"),
    (0x800, "COPY_SOURCE"),
    (0x1000, "RESOLVE_DEST"),
    (0x2000, "RESOLVE_SOURCE"),
    (0x4000, "RTAS_READ"),
    (0x8000, "RTAS_WRITE"),
    (0x1_0000, "SHADING_RATE_SOURCE"),
    (0x8000_0000, "NO_ACCESS"),
];

/// The names of the bits of `value`, joined by `|`; bits without a name in
/// hex; `zero` for none.
#[cfg(feature = "diagnostics")]
fn bit_names(value: u32, names: &[(u32, &str)], zero: &str) -> String {
    if value == 0 {
        return zero.to_owned();
    }
    let mut text = String::new();
    let mut left = value;
    for &(bit, name) in names {
        if value & bit != 0 {
            if !text.is_empty() {
                text.push('|');
            }
            text.push_str(name);
            left &= !bit;
        }
    }
    if left != 0 {
        if !text.is_empty() {
            text.push('|');
        }
        text.push_str(&format!("{left:#x}"));
    }
    text
}

#[cfg(feature = "diagnostics")]
fn sync_name(sync: u32) -> String {
    bit_names(sync, &SYNC_NAMES, "NONE")
}

#[cfg(feature = "diagnostics")]
fn access_name(access: u32) -> String {
    bit_names(access, &ACCESS_NAMES, "COMMON")
}

#[cfg(feature = "diagnostics")]
fn layout_name(layout: u32) -> String {
    if layout == u32::MAX { "UNDEFINED".to_owned() } else { layout.to_string() }
}

/// What a title call states, read.
#[derive(Default)]
pub(crate) struct Read {
    /// Entries kept, as global barriers, in the title's order.
    pub(crate) kept: Vec<Global>,
    /// Entries dropped: SyncBefore NONE; SyncAfter NONE (SyncBefore not).
    pub(crate) dropped: [u32; 2],
    /// Whether a kept entry orders execute-indirect after it
    /// ([`Global::orders_indirect`]).
    pub(crate) orders_indirect: bool,
    /// Kept entries given the clamp's read ([`Read::widen`]).
    widened: u32,
    /// Kept entries given any access ([`Read::host_access`]).
    any_access: u32,
    /// The call's texture entries as barriers on the host textures, in the
    /// title's order ([`Read::texture`]), and the host textures they
    /// borrow.
    textures: Vec<Texture>,
    copies: Vec<std::sync::Arc<crate::resource::HostTexture>>,
    /// What each of `textures` says of its texture to the list
    /// (`crate::host::HostList::stated`): its place in `copies`, and
    /// whether the entry goes to a layout the title writes it in.
    says: Vec<(usize, bool)>,
    /// The entries that take a depth texture with a colour twin into
    /// UNORDERED_ACCESS (true) or out of it: the texture's place in
    /// `copies`, its twin and the entry's subresource range. The twin is
    /// given what the depth texture holds behind the first kind, the depth
    /// texture what the twin holds ahead of the second (not where the
    /// other layout is UNDEFINED: nothing is held).
    twins: Vec<(bool, usize, std::sync::Arc<crate::resource::Twin>, [u32; 6])>,
    /// Texture entries whose texture has no host texture (the host refused
    /// it): not passed.
    refused: u32,
    /// Diagnostics: what the call's texture entries that name a whole
    /// texture state of its layout, one entry a texture in the title's
    /// order: the resource and the layout its last entry goes to; and the
    /// textures of the entries that name a range ([`stated`]).
    #[cfg(feature = "diagnostics")]
    told: Vec<(usize, u32)>,
    #[cfg(feature = "diagnostics")]
    ranged_named: Vec<usize>,
}

/// The groups of a title call `(count, groups)`, read into `read` (emptied
/// first). A group of an unknown type or with a record count outside
/// 1..=1024, a call of more than 256 groups, and an entry with a value
/// outside the title's mappings, become [`FULL`] (counted).
pub(crate) fn read(count: u32, groups: *const u8, read: &mut Read) {
    read.kept.clear();
    read.dropped = [0; 2];
    read.orders_indirect = false;
    read.widened = 0;
    read.any_access = 0;
    read.textures.clear();
    read.copies.clear();
    read.says.clear();
    read.twins.clear();
    read.refused = 0;
    #[cfg(feature = "diagnostics")]
    {
        read.told.clear();
        read.ranged_named.clear();
    }
    if groups.is_null() || count > MOST_GROUPS {
        #[cfg(feature = "diagnostics")]
        stats::add(stats::UNKNOWN_GROUPS, 1);
        read.keep(FULL);
    } else {
        // SAFETY: the title passes `count` groups.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        #[cfg(feature = "diagnostics")]
        let mut pairs = stats::PAIRS.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        let pairs = pairs.get_or_insert_with(Default::default);
        #[cfg(feature = "diagnostics")]
        let mut objects = stats::OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        let objects = objects.get_or_insert_with(Default::default);
        for group in groups {
            if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS {
                #[cfg(feature = "diagnostics")]
                stats::add(stats::UNKNOWN_GROUPS, 1);
                read.keep(FULL);
                continue;
            }
            match group.kind {
                GROUP_BUFFER => {
                    // SAFETY: the group holds `count` buffer barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<BufferRecord>(), group.count as usize)
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::BUFFER_ENTRIES, u64::from(group.count));
                    for r in records {
                        let g = Global { sync: r.sync, access: r.access };
                        #[cfg(feature = "diagnostics")]
                        {
                            *pairs.entry(g).or_insert(0) += 1;
                            *objects.entry(r.resource).or_insert(0) += 1;
                        }
                        read.take(g);
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: the group holds `count` texture barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<TextureRecord>(), group.count as usize)
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::TEXTURE_ENTRIES, u64::from(group.count));
                    for r in records {
                        #[cfg(feature = "diagnostics")]
                        {
                            *pairs.entry(Global { sync: r.sync, access: r.access }).or_insert(0) += 1;
                            if r.sub[1] != 0 || r.sub[0] != ALL_SUBRESOURCES {
                                read.ranged_named.push(r.resource);
                            } else if let Some(t) = read.told.iter_mut().find(|t| t.0 == r.resource) {
                                t.1 = r.layout[1];
                            } else {
                                read.told.push((r.resource, r.layout[1]));
                            }
                        }
                        read.texture(r);
                    }
                }
                _ => {
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::UNKNOWN_GROUPS, 1);
                    read.keep(FULL);
                }
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        stats::add(stats::PASSED, read.kept.len() as u64);
        stats::add(stats::DROPPED_BEFORE, u64::from(read.dropped[0]));
        stats::add(stats::DROPPED_AFTER, u64::from(read.dropped[1]));
        stats::add(stats::CALLS, 1);
        stats::add(stats::TEXTURES_PASSED, read.textures.len() as u64);
        stats::add(stats::TEXTURES_REFUSED, u64::from(read.refused));
        if read.kept.is_empty() && read.textures.is_empty() {
            stats::add(stats::EMPTY_CALLS, 1);
        }
        if read.orders_indirect {
            stats::add(stats::CALLS_ORDERING_INDIRECT, 1);
        }
    }
}

impl Read {
    /// The kept entries that order execute-indirect after them also order
    /// the clamp's read of the record, a compute shader's (`crate::indirect`)
    /// that stands between them and the fetch: SyncAfter EXECUTE_INDIRECT gets
    /// COMPUTE_SHADING, AccessAfter INDIRECT_ARGUMENT gets SHADER_RESOURCE.
    /// (vkd3d-proton's mapping of the two has both already; D3D12 does not
    /// promise it.)
    fn widen(&mut self) {
        for g in &mut self.kept {
            let before = *g;
            if g.sync[1] & SYNC_EXECUTE_INDIRECT != 0 {
                g.sync[1] |= SYNC_COMPUTE_SHADING;
            }
            if g.access[1] & ACCESS_INDIRECT_ARGUMENT != 0 {
                g.access[1] |= ACCESS_SHADER_RESOURCE;
            }
            self.widened += u32::from(*g != before);
        }
    }

    /// The kept entries whose access pair D3D12 refuses in a global barrier
    /// ([`Global::global_takes`]: the title states them of one buffer)
    /// keep their syncs, which order, and either narrow cleanly when `scoped`
    /// is enabled ([`narrow_global_access`]) or name any access before and
    /// after.
    fn host_access_for(&mut self, scoped: bool) {
        for g in &mut self.kept {
            if !g.global_takes() {
                if scoped && let Some(narrowed) = narrow_global_access(*g) {
                    g.access = narrowed;
                } else {
                    g.access = [ACCESS_COMMON, ACCESS_COMMON];
                    self.any_access += 1;
                }
            }
        }
        #[cfg(feature = "diagnostics")]
        stats::add(stats::ANY_ACCESS, u64::from(self.any_access));
    }

    fn host_access(&mut self) {
        self.host_access_for(scoped_barriers());
    }

    /// One texture entry of a group, as a barrier on the texture's host
    /// texture (made now if it is not: the module's notes), with what it
    /// says to the list and to the texture's twin.
    fn texture(&mut self, r: &TextureRecord) {
        use windows::core::Interface;
        let resource = r.resource as crate::object::This;
        let Some((copy, twin)) = (!resource.is_null()).then(|| crate::resource::host_side(resource)).flatten() else {
            self.refused += 1;
            return;
        };
        // A texture of the layer's own (an object at a loaded handle,
        // `crate::resource::HostTexture::rest`): its uses move it.
        if copy.rest().is_some() {
            return;
        }
        let scoped = scoped_barriers();
        let depth_unordered = crate::resource::depth_and_unordered(resource);
        let [before, after] = [0, 1].map(|i| side_for(r.layout[i], r.access[i], r.sync[i], depth_unordered, scoped));
        let at = match self.copies.iter().position(|c| std::sync::Arc::ptr_eq(c, &copy)) {
            Some(at) => at,
            None => {
                self.copies.push(copy.clone());
                self.copies.len() - 1
            }
        };
        if let Some(twin) = twin {
            // The shaders' unordered access is the twin's, a texture the
            // entry does not name: its sync and access also as a global
            // barrier, which orders the twin's writes and reads as the
            // entry orders the depth texture's.
            if let Some(g) = twin_global_for(r.layout, r.sync, r.access, scoped) {
                self.take_for(g, scoped);
            }
            let [from, to] = r.layout;
            if let Some(into_twin) = twin_direction(from, to, scoped) {
                self.twins.push((into_twin, at, twin, r.sub));
            }
        }
        self.textures.push(Texture {
            sync: [before.2, after.2],
            access: [before.1, after.1],
            layout: [before.0, after.0],
            resource: copy.texture.as_raw(),
            sub: r.sub,
            flags: r.flags,
        });
        self.says.push((at, written_layout(r.layout[1])));
    }

    fn keep(&mut self, g: Global) {
        self.orders_indirect |= g.orders_indirect();
        self.kept.push(g);
    }

    /// One entry of a group: kept, dropped, or made [`FULL`], parameterized by
    /// `scoped` (`LARP_SCOPED_BARRIERS`).
    fn take_for(&mut self, g: Global, scoped: bool) {
        if !g.known() {
            #[cfg(feature = "diagnostics")]
            stats::add(stats::UNKNOWN_VALUES, 1);
            self.keep(FULL);
        } else if g.sync[0] == SYNC_NONE {
            self.dropped[0] += 1;
        } else if g.sync[1] == SYNC_NONE {
            self.dropped[1] += 1;
        } else if scoped && is_redundant_rar(g) {
            self.dropped[1] += 1;
        } else {
            self.keep(g);
        }
    }

    /// One entry of a group: kept, dropped, or made [`FULL`].
    fn take(&mut self, g: Global) {
        self.take_for(g, scoped_barriers());
    }
}

/// The ops line of a title call `(count, groups)` that [`read`] read into
/// `read`: each entry in the title's order, then what was kept, and what the
/// host was given (`recorded`).
#[cfg(feature = "diagnostics")]
pub(crate) fn describe(count: u32, groups: *const u8, read: &Read, recorded: &str) -> String {
    let mut text = String::from("title barriers:");
    if groups.is_null() || count > MOST_GROUPS {
        text.push_str(&format!(" {count} groups at {groups:?}: not read"));
    } else {
        // SAFETY: as in `read`.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        let mut first = true;
        for group in groups {
            let mut entry = |s: String| {
                text.push_str(if first { " " } else { "; " });
                text.push_str(&s);
                first = false;
            };
            match group.kind {
                _ if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS => {
                    entry(format!("group of type {} with {} records: not read", group.kind, group.count))
                }
                GROUP_BUFFER => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<BufferRecord>(), group.count as usize)
                    };
                    for r in records {
                        let range = if (r.offset, r.size) == (0, u64::MAX) {
                            String::new()
                        } else {
                            format!(" range {:#x}+{:#x}", r.offset, r.size)
                        };
                        entry(format!(
                            "buffer {:#x}{range} {}",
                            r.resource,
                            Global { sync: r.sync, access: r.access }.text()
                        ));
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<TextureRecord>(), group.count as usize)
                    };
                    for r in records {
                        let s = r.sub;
                        entry(format!(
                            "texture {:#x} sub {}+{} {}+{} plane {}+{} {} layout {}>{} flags {:#x}",
                            r.resource,
                            s[0],
                            s[1],
                            s[2],
                            s[3],
                            s[4],
                            s[5],
                            Global { sync: r.sync, access: r.access }.text(),
                            layout_name(r.layout[0]),
                            layout_name(r.layout[1]),
                            r.flags
                        ));
                    }
                }
                kind => entry(format!("group of unknown type {kind} with {} records", group.count)),
            }
        }
    }
    let widened = if read.widened > 0 {
        format!(" ({} given COMPUTE_SHADING / SHADER_RESOURCE for the clamp's read)", read.widened)
    } else {
        String::new()
    };
    let widened = if read.any_access > 0 {
        format!("{widened} ({} given any access: pairs no global barrier takes)", read.any_access)
    } else {
        widened
    };
    text.push_str(&format!(
        " -> {} global{widened}, {} dropped (SyncBefore NONE {}, SyncAfter NONE {}){}; {recorded}",
        read.kept.len(),
        read.dropped[0] + read.dropped[1],
        read.dropped[0],
        read.dropped[1],
        if read.orders_indirect { ", orders execute-indirect" } else { "" },
    ));
    text
}

/// A wait of the layer's own: what follows it, and why.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    /// After the clamp's dispatch, before the executions read its scratch
    /// (`crate::indirect`).
    ClampAfter,
    /// Before a copy on the card (`crate::list` `copy_owned`, the texture
    /// and buffer copies of memory the GPU owns).
    CopyBefore,
    /// Between the two copies through a list buffer of `copy_owned`.
    CopyBetween,
    /// After a copy on the card.
    CopyAfter,
    /// Before the byte dump's copies (`LARP_DUMP_DRAW_BYTES`).
    #[cfg(feature = "diagnostics")]
    Dump,
}

impl Wait {
    /// The global barrier it is: from the accesses that may have written
    /// what follows reads, to the access that follows.
    /// - After the clamp: its compute writes before; the fetch after.
    /// - Before a copy: earlier accesses, including copies and uploads
    ///   recorded outside this helper; the copy after, named by its sync.
    /// - Between the two copies through a list buffer: the first copy's
    ///   read of a range the second writes.
    /// - After a copy: its reads and writes before; anything after.
    /// - Before the dump's copies: anything before; the copies after.
    ///
    /// A global barrier whose access before is any (COMMON) has any after:
    /// D3D12 refuses another (the list does not close; vkd3d-proton takes
    /// it), so such a wait names what follows by its sync.
    fn global(self) -> Global {
        match self {
            Wait::ClampAfter => Global {
                sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
            },
            Wait::CopyBefore => Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] },
            Wait::CopyBetween => Global { sync: [SYNC_COPY, SYNC_COPY], access: [ACCESS_COPY_SOURCE, ACCESS_COPY_DEST] },
            Wait::CopyAfter => Global { sync: [SYNC_COPY, SYNC_ALL], access: [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_COMMON] },
            #[cfg(feature = "diagnostics")]
            Wait::Dump => Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] },
        }
    }

    #[cfg(feature = "diagnostics")]
    fn name(self) -> &'static str {
        match self {
            Wait::ClampAfter => "after a clamp",
            Wait::CopyBefore => "before a copy on the card",
            Wait::CopyBetween => "between the copies through a list buffer",
            Wait::CopyAfter => "after a copy on the card",
            Wait::Dump => "before the dump's copies of the draw above",
        }
    }

    #[cfg(feature = "diagnostics")]
    fn site(self) -> usize {
        match self {
            Wait::ClampAfter => stats::SITE_CLAMP_AFTER,
            Wait::CopyBefore => stats::SITE_COPY_BEFORE,
            Wait::CopyBetween => stats::SITE_COPY_BETWEEN,
            Wait::CopyAfter => stats::SITE_COPY_AFTER,
            Wait::Dump => stats::SITE_DUMP,
        }
    }
}

/// Records the wait `wait` of the layer's own into `list`: its global
/// barrier ([`Wait::global`]).
pub(crate) fn wait(list: &HostList, wait: Wait) {
    #[cfg(feature = "diagnostics")]
    {
        let line = || format!("wait (ours, {}): global {}", wait.name(), wait.global().text());
        if wait == Wait::Dump {
            // (Not the dump's draw's number for what follows.)
            crate::capture::keep_last_op(|| list.note_op(line));
        } else {
            list.note_op(line);
        }
        recorded(list, wait.site());
    }
    #[cfg(feature = "diagnostics")]
    crate::passes::by(wait.site());
    record(&list.list7, &[wait.global()], &[]);
}

/// One `Barrier` call of the global barriers `globals` and the texture
/// barriers `textures` (not both empty), a group of each kind there is.
fn record(list7: &ID3D12GraphicsCommandList7, globals: &[Global], textures: &[Texture]) {
    let mut groups = [D3D12_BARRIER_GROUP::default(), D3D12_BARRIER_GROUP::default()];
    let mut count = 0;
    if !globals.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: globals.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: globals.as_ptr().cast() },
        };
        count += 1;
    }
    if !textures.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: textures.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: textures.as_ptr().cast() },
        };
        count += 1;
    }
    // SAFETY: an open list; `Global` has `D3D12_GLOBAL_BARRIER`'s layout
    // and `Texture` `D3D12_TEXTURE_BARRIER`'s, the barriers outlive the
    // call, and the textures they borrow are held by the caller.
    unsafe { list7.Barrier(&groups[..count]) };
}

/// A title call `(count, groups)` on `list`: read, and recorded as one
/// `Barrier` call of its buffer entries as global barriers (those
/// ordering execute-indirect widened for the clamp's read,
/// [`Read::widen`]) and its texture entries as texture barriers (nothing
/// when no entry is left), with the copies of depth textures' twins ahead
/// of and behind it ([`Read::twins`]). The list is told what the entries
/// say of each texture (`HostList::stated`). Whether an entry orders
/// execute-indirect after it.
pub(crate) fn title_groups(list: &HostList, count: u32, groups: *const u8) -> bool {
    thread_local! {
        static READ: std::cell::RefCell<Read> = Default::default();
    }
    READ.with_borrow_mut(|read| {
        self::read(count, groups, read);
        read.widen();
        read.host_access();
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            let recorded = if read.kept.is_empty() && read.textures.is_empty() {
                "nothing recorded".to_owned()
            } else {
                format!(
                    "one Barrier call of {} global and {} texture barriers ({} twins given their depth textures, {} depth textures their twins)",
                    read.kept.len(),
                    read.textures.len(),
                    read.twins.iter().filter(|t| t.0).count(),
                    read.twins.iter().filter(|t| !t.0).count(),
                )
            };
            describe(count, groups, read, &recorded)
        });
        #[cfg(feature = "diagnostics")]
        stated(list, read);
        for (texture, &(at, says)) in read.textures.iter().zip(&read.says) {
            list.stated(&read.copies[at], texture.sub, texture.layout[1], says);
        }
        let scoped = scoped_barriers();
        if !read.twins.is_empty() {
            if scoped {
                let twins_out: Vec<_> = read
                    .twins
                    .iter()
                    .filter(|t| !t.0)
                    .map(|(_, at, twin, sub)| (&read.copies[*at], twin, *sub))
                    .collect();
                if !twins_out.is_empty() {
                    list.twins_out(&twins_out);
                }
            } else {
                for (_, at, twin, sub) in read.twins.iter().filter(|t| !t.0) {
                    list.twin_out(&read.copies[*at], twin, *sub);
                }
            }
        }
        if !(read.kept.is_empty() && read.textures.is_empty()) {
            #[cfg(feature = "diagnostics")]
            crate::passes::by(stats::SITE_TITLE);
            record(&list.list7, &read.kept, &read.textures);
            #[cfg(feature = "diagnostics")]
            recorded(list, stats::SITE_TITLE);
        }
        if !read.twins.is_empty() {
            if scoped {
                let twins_in: Vec<_> = read
                    .twins
                    .iter()
                    .filter(|t| t.0)
                    .map(|(_, at, twin, sub)| (&read.copies[*at], twin, *sub))
                    .collect();
                if !twins_in.is_empty() {
                    list.twins_in(&twins_in);
                }
            } else {
                for (_, at, twin, sub) in read.twins.iter().filter(|t| t.0) {
                    list.twin_in(&read.copies[*at], twin, *sub);
                }
            }
        }
        // (The list holds the textures from here: `HostList::stated`.)
        read.textures.clear();
        read.copies.clear();
        read.twins.clear();
        read.orders_indirect
    })
}

/// A legacy transition of the title's (`ResourceBarrier`) of title texture
/// `resource` from state `before` to `after`, of one subresource or all
/// (`u32::MAX`): the texture barrier between the layouts the specification
/// gives the two states, with every access either holds, recorded as a
/// title entry is ([`title_groups`]). A title texture is driven by
/// enhanced barriers alone.
pub(crate) fn title_transition(list: &HostList, resource: usize, subresource: u32, before: u32, after: u32) {
    let record = TextureRecord {
        sync: [SYNC_ALL, SYNC_ALL],
        access: [ACCESS_COMMON, ACCESS_COMMON],
        layout: [state_layout(before), state_layout(after)],
        resource,
        sub: [subresource, 0, 0, 0, 0, 0],
        flags: 0,
        _pad: 0,
    };
    let group = Group { kind: GROUP_TEXTURE, count: 1, records: std::ptr::from_ref(&record).cast() };
    title_groups(list, 1, std::ptr::from_ref(&group).cast());
}

/// The title's wait for earlier work (pipeline sync 0x420) on `list`: a
/// global barrier ALL / COMMON to ALL / COMMON.
pub(crate) fn sync_wait(list: &HostList) {
    #[cfg(feature = "diagnostics")]
    crate::passes::by(stats::SITE_SYNC);
    record(&list.list7, &[FULL], &[]);
    #[cfg(feature = "diagnostics")]
    recorded(list, stats::SITE_SYNC);
}

/// The title's wait for earlier work as [`sync_wait`] records it, into
/// `list`, a list of ours; the error of its cast to
/// `ID3D12GraphicsCommandList7` if that fails (the host device's lists
/// have the interface, `crate::host` `enhanced_barriers`).
pub(crate) fn sync_on(list: &ID3D12GraphicsCommandList) -> windows::core::Result<()> {
    record(&list.cast()?, &[FULL], &[]);
    Ok(())
}

/// What `crate::barriers` keeps of a host list's draws and barrier calls
/// (`crate::host::HostList::barrier_marks`), for the list numbered `id`
/// ([`HostList::id`]): taken anew when the number is not the list's now.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
pub(crate) struct Marks {
    id: u64,
    /// A key of the target set of the list's last draw, and the barrier
    /// calls recorded since ([`drawn`]).
    targets: u64,
    since_draw: u32,
    /// Barrier calls of any kind recorded into the list ([`recorded`],
    /// [`other_barrier`]).
    calls: u64,
    /// The title's barrier calls ordering execute-indirect after them, and
    /// its syncs 0x420 ([`title_ordered_indirect`]).
    ordering: u64,
    /// The layout the title's barriers in this list last stated of each
    /// texture they named ([`stated`]): of the whole texture, or none where
    /// its last entry named a range of subresources.
    stated: std::collections::HashMap<usize, Option<u32>>,
    /// The uses in this list of textures no barrier of the list had named,
    /// each its texture, the host state the use needs and the use's place
    /// in the code: counted when the list is submitted ([`submitted`]).
    pending: Vec<(usize, u32, (&'static str, u32))>,
}

#[cfg(feature = "diagnostics")]
fn marks(list: &HostList) -> std::sync::MutexGuard<'_, Marks> {
    let mut marks = list.barrier_marks();
    let id = list.id();
    if marks.id != id {
        *marks = Marks { id, ..Default::default() };
    }
    marks
}

/// Diagnostics: the layouts a title call states of its textures are kept
/// for the list ([`Marks::stated`]), for [`used`] and
/// [`submitted`]. (A texture a call names both whole and by a range counts
/// as named by the range: the call's order between the two is not kept.)
#[cfg(feature = "diagnostics")]
fn stated(list: &HostList, read: &Read) {
    if read.told.is_empty() && read.ranged_named.is_empty() {
        return;
    }
    let mut marks = marks(list);
    for &(resource, after) in &read.told {
        marks.stated.insert(resource, Some(after));
    }
    for &resource in &read.ranged_named {
        marks.stated.insert(resource, None);
    }
}

/// The host states a texture in layout `layout` (a `D3D12_BARRIER_LAYOUT`)
/// may be used in, by the enhanced barriers specification's table of the
/// accesses each layout is compatible with: shader reads 0x40 | 0x80, depth
/// read 0x20 and write 0x10, render target 0x4, unordered access 0x8, copy
/// destination 0x400 and source 0x800, resolve destination 0x1000 and
/// source 0x2000; as the host has the title's layout ([`side`]). A layout
/// not in the table holds none.
#[cfg(feature = "diagnostics")]
fn layout_holds(layout: u32) -> u32 {
    const SHADER: u32 = 0x40 | 0x80;
    match layout {
        // COMMON; GENERIC_READ.
        0 => SHADER | 0x400 | 0x800,
        1 => SHADER | 0x800,
        // RENDER_TARGET, UNORDERED_ACCESS, DEPTH_STENCIL_WRITE and _READ,
        // SHADER_RESOURCE, COPY_SOURCE, COPY_DEST, RESOLVE_SOURCE and _DEST.
        2 => 0x4,
        3 => 0x8,
        4 => 0x10 | 0x20,
        5 => 0x20,
        // (GENERIC_READ on the host, [`side`].)
        6 => SHADER | 0x800,
        7 => 0x800,
        8 => 0x400,
        9 => 0x2000,
        10 => 0x1000,
        // The back buffer handed to the display: the common layout on the
        // host ([`side`]).
        31 => SHADER | 0x400 | 0x800,
        // The direct queue's COMMON, GENERIC_READ, UNORDERED_ACCESS,
        // SHADER_RESOURCE, COPY_SOURCE, COPY_DEST.
        18 => SHADER | 0x400 | 0x800 | 0x8,
        19 => SHADER | 0x800 | 0x20 | 0x2000,
        20 => 0x8,
        21 => SHADER,
        22 => 0x800,
        23 => 0x400,
        _ => 0,
    }
}

/// Diagnostics: a command of the title's in `list` uses title texture
/// `resource` in a way that needs host state `wanted` (the legacy state of
/// the use: a target, a depth target read or written, a shader's read or
/// unordered access, a copy's or resolve's side), at `at` in the code.
/// Counted by what the title's own barriers said of the texture
/// ([`stats::Moved`]): the layer records no layout change for the use, so
/// the layout the title states must hold it. With a barrier of the texture
/// in the list already, by that; else when the list is submitted
/// ([`submitted`]), by the barriers of the lists submitted before it: the
/// title states a list's first use of a texture in a list of its own,
/// recorded when the lists are submitted and submitted ahead of them
/// (`gctx_barrier_record_transition`'s first uses).
#[cfg(feature = "diagnostics")]
pub(crate) fn used(list: &HostList, resource: usize, wanted: u32, at: &'static std::panic::Location<'static>) {
    use stats::Moved;
    let site = (at.file(), at.line());
    let said = {
        let mut marks = marks(list);
        let Some(&said) = marks.stated.get(&resource) else {
            marks.pending.push((resource, wanted, site));
            return;
        };
        said
    };
    count_move(said, wanted, site, [Moved::Stated, Moved::Other, Moved::Ranged]);
}

/// Diagnostics: `list` is submitted, in the title's order. Its uses of
/// textures no barrier of its own had named ([`used`]) are counted
/// by what the lists submitted before it said, and what its own barriers
/// say is kept for the lists after it ([`stats::NAMED`]).
#[cfg(feature = "diagnostics")]
pub(crate) fn submitted(list: &HostList) {
    use stats::Moved;
    let (pending, stated) = {
        let mut marks = marks(list);
        let stated: Vec<(usize, Option<u32>)> = marks.stated.iter().map(|(&r, &s)| (r, s)).collect();
        (std::mem::take(&mut marks.pending), stated)
    };
    if pending.is_empty() && stated.is_empty() {
        return;
    }
    let said: Vec<Option<Option<u32>>> = {
        let mut named = stats::NAMED.lock().unwrap_or_else(|e| e.into_inner());
        let named = named.get_or_insert_with(Default::default);
        let said = pending.iter().map(|p| named.get(&p.0).copied()).collect();
        named.extend(stated);
        said
    };
    for (&(_, wanted, site), said) in pending.iter().zip(said) {
        match said {
            Some(said) => count_move(said, wanted, site, [Moved::EarlierStated, Moved::EarlierOther, Moved::EarlierRanged]),
            None => count_move(None, wanted, site, [Moved::Never; 3]),
        }
    }
}

/// One use counted ([`stats::MOVED`]): `said`, the layout
/// the title's last barrier left the whole texture in (none: it named a
/// range), holds host state `wanted`, does not, or is none, as `classes`.
#[cfg(feature = "diagnostics")]
fn count_move(said: Option<u32>, wanted: u32, site: (&'static str, u32), classes: [stats::Moved; 3]) {
    // (The common state, no bit: held by the common layouts alone.)
    let holds = |layout: u32| {
        if wanted == 0 { matches!(layout, 0 | 18) } else { layout_holds(layout) & wanted == wanted }
    };
    let class = match said {
        Some(layout) if holds(layout) => classes[0],
        Some(layout) => {
            let mut other = stats::MOVED_OTHER.lock().unwrap_or_else(|e| e.into_inner());
            *other.get_or_insert_with(Default::default).entry((layout, wanted)).or_insert(0) += 1;
            classes[1]
        }
        None => classes[2],
    };
    let mut moved = stats::MOVED.lock().unwrap_or_else(|e| e.into_inner());
    moved.get_or_insert_with(Default::default).entry(site).or_insert([0; 7])[class as usize] += 1;
}

/// A host barrier call of site `site` was recorded into `list`.
#[cfg(feature = "diagnostics")]
pub(crate) fn recorded(list: &HostList, site: usize) {
    stats::add(site, 1);
    let mut marks = marks(list);
    marks.since_draw += 1;
    marks.calls += 1;
}

/// A barrier call of no site above was recorded into `list` (the title's
/// legacy barriers): for [`epochs`] only.
#[cfg(feature = "diagnostics")]
pub(crate) fn other_barrier(list: &HostList) {
    marks(list).calls += 1;
}

/// A title barrier call with an entry ordering execute-indirect after it,
/// or a sync 0x420, was recorded into `list`: for [`epochs`].
#[cfg(feature = "diagnostics")]
pub(crate) fn title_ordered_indirect(list: &HostList) {
    marks(list).ordering += 1;
}

/// The barrier calls of any kind recorded into `list` so far, and the
/// title's calls ordering execute-indirect ([`Marks`]): what
/// `crate::draw::State`'s count of unordered views compares.
#[cfg(feature = "diagnostics")]
pub(crate) fn epochs(list: &HostList) -> (u64, u64) {
    let marks = marks(list);
    (marks.calls, marks.ordering)
}

/// A draw into the target set `targets` (a key of its handles) is
/// recorded into `list`: the barrier calls recorded since the list's last
/// draw into the same set are counted (each may end a render pass that
/// the draws could have shared).
#[cfg(feature = "diagnostics")]
pub(crate) fn drawn(list: &HostList, targets: u64) {
    let mut marks = marks(list);
    if marks.targets == targets {
        stats::add(stats::BETWEEN_DRAWS, u64::from(marks.since_draw));
    }
    marks.targets = targets;
    marks.since_draw = 0;
}

/// What orders the record of an indirect execution of the title's own
/// record on the host (counted).
#[cfg(feature = "diagnostics")]
pub(crate) enum Execution {
    /// Unclamped, the record in an unordered access range bound earlier in
    /// its host list; whether a title barrier ordering execute-indirect
    /// stands after the last such bind.
    Bound(bool),
    /// Unclamped, the record bound as a UAV nowhere earlier in its host
    /// list (written in another list, or not by a shader).
    Elsewhere,
    /// Clamped (the clamp reads the record in a shader).
    Clamped,
}

/// An indirect execution of the title's record, `first` of its host list.
#[cfg(feature = "diagnostics")]
pub(crate) fn execution(e: Execution, first: bool) {
    stats::add(
        match e {
            Execution::Bound(true) => stats::INDIRECT_BOUND_ORDERED,
            Execution::Bound(false) => stats::INDIRECT_BOUND_OPEN,
            Execution::Elsewhere => stats::INDIRECT_ELSEWHERE,
            Execution::Clamped => stats::INDIRECT_CLAMPED,
        },
        1,
    );
    if first {
        stats::add(stats::INDIRECT_FIRST, 1);
    }
}

/// A command binding an unordered access view that a command which may
/// store bound earlier in its host list, with no barrier call between
/// (`indirect`: an indirect execution), counted.
#[cfg(feature = "diagnostics")]
pub(crate) fn unordered(indirect: bool) {
    stats::add(if indirect { stats::UNORDERED_INDIRECT } else { stats::UNORDERED_OTHER }, 1);
}

/// A pipeline sync of the title's: vt+0x418 (`cache`, a cache write-back
/// or invalidate) or vt+0x420 (a wait for earlier work), counted and noted.
#[cfg(feature = "diagnostics")]
pub(crate) fn sync_seen(list: &HostList, cache: bool, flags: u32, control: u32, recorded: &str) {
    stats::add(if cache { stats::SYNC_418 } else { stats::SYNC_420 }, 1);
    list.note_op(|| {
        format!(
            "pipeline sync {} flags {flags:#x} control {control:#x}: {recorded}",
            if cache { "0x418 (caches)" } else { "0x420 (wait for earlier work)" }
        )
    });
}

#[cfg(feature = "diagnostics")]
pub(crate) mod stats {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use super::Global;

    pub(crate) const CALLS: usize = 0;
    pub(crate) const BUFFER_ENTRIES: usize = 1;
    pub(crate) const TEXTURE_ENTRIES: usize = 2;
    pub(crate) const PASSED: usize = 3;
    pub(crate) const DROPPED_BEFORE: usize = 4;
    pub(crate) const DROPPED_AFTER: usize = 5;
    pub(crate) const EMPTY_CALLS: usize = 6;
    pub(crate) const UNKNOWN_GROUPS: usize = 7;
    pub(crate) const UNKNOWN_VALUES: usize = 8;
    pub(crate) const CALLS_ORDERING_INDIRECT: usize = 9;
    pub(crate) const INDIRECT_FIRST: usize = 10;
    pub(crate) const INDIRECT_BOUND_ORDERED: usize = 11;
    pub(crate) const INDIRECT_BOUND_OPEN: usize = 12;
    pub(crate) const INDIRECT_ELSEWHERE: usize = 13;
    pub(crate) const INDIRECT_CLAMPED: usize = 14;
    pub(crate) const SITE_TITLE: usize = 15;
    pub(crate) const SITE_COPY_BEFORE: usize = 16;
    pub(crate) const SITE_COPY_BETWEEN: usize = 17;
    pub(crate) const SITE_COPY_AFTER: usize = 18;
    pub(crate) const SITE_DUMP: usize = 19;
    pub(crate) const SITE_SYNC: usize = 20;
    pub(crate) const BETWEEN_DRAWS: usize = 21;
    pub(crate) const SYNC_418: usize = 22;
    pub(crate) const SYNC_420: usize = 23;
    pub(crate) const SITE_CLAMP_AFTER: usize = 24;
    pub(crate) const UNORDERED_INDIRECT: usize = 25;
    pub(crate) const UNORDERED_OTHER: usize = 26;
    pub(crate) const ANY_ACCESS: usize = 27;
    pub(crate) const TEXTURES_PASSED: usize = 28;
    pub(crate) const TEXTURES_REFUSED: usize = 29;
    pub(crate) const BRACKETS: usize = 30;
    pub(crate) const TWINS_IN: usize = 31;
    pub(crate) const TWINS_OUT: usize = 32;
    pub(crate) const TWINS_NOT: usize = 33;
    const COUNTERS: usize = 34;

    static COUNT: [AtomicU64; COUNTERS] = [const { AtomicU64::new(0) }; COUNTERS];
    /// Entries by their four values (all read, kept or not).
    pub(crate) static PAIRS: Mutex<Option<HashMap<Global, u64>>> = Mutex::new(None);
    /// Buffer entries by the object they name.
    pub(crate) static OBJECTS: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);

    pub(crate) fn add(c: usize, n: u64) {
        COUNT[c].fetch_add(n, Relaxed);
    }

    /// What the title's barriers said of a texture a command of the
    /// title's uses (`super::used`). The last one in the same list: left the
    /// whole texture in a layout that holds the use; in one that does not;
    /// named a range of its subresources. With none in the list yet, the
    /// last one of the lists submitted before it (`super::submitted`), the
    /// same three. Or no barrier of the title's in a list submitted before
    /// named the texture.
    #[derive(Clone, Copy)]
    pub(crate) enum Moved {
        Stated = 0,
        Other = 1,
        Ranged = 2,
        EarlierStated = 3,
        EarlierOther = 4,
        EarlierRanged = 5,
        Never = 6,
    }
    /// The uses by their place in the code and [`Moved`].
    pub(crate) static MOVED: Mutex<Option<HashMap<(&'static str, u32), [u64; 7]>>> = Mutex::new(None);
    /// Those of [`Moved::Other`] and [`Moved::EarlierOther`] by the
    /// title's layout and the host state the use needs.
    pub(crate) static MOVED_OTHER: Mutex<Option<HashMap<(u32, u32), u64>>> = Mutex::new(None);
    /// The textures a title barrier named in a list submitted so far, each
    /// with the layout the last one left the whole of it in (none: it named
    /// a range), in the order of submission. By the resource object's
    /// address: one made again at an address has what was said of the one
    /// before.
    pub(crate) static NAMED: Mutex<Option<HashMap<usize, Option<u32>>>> = Mutex::new(None);

    /// The barrier lines of the diagnostics report, per frame.
    pub(crate) fn report(frames: f64) {
        let c: Vec<f64> = COUNT.iter().map(|a| a.swap(0, Relaxed) as f64 / frames).collect();
        let pairs = PAIRS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let objects = OBJECTS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let mut objects: Vec<(usize, u64)> = objects.into_iter().collect();
        objects.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let most = objects.first().map_or_else(
            || "none".to_owned(),
            |&(object, n)| {
                let size = crate::resource::buffer_bytes(object as crate::object::This)
                    .map_or_else(|| "not a title buffer now".to_owned(), |(_, size)| format!("{size:#x} bytes"));
                format!("{:.1} name the most-named object {object:#x} ({size})", n as f64 / frames)
            },
        );
        let others: u64 = objects.iter().skip(1).map(|&(_, n)| n).sum();
        tracing::debug!(
            "  title barriers per frame: {:.1} calls ({:.1} with nothing passed to the host, {:.1} with an entry \
             ordering execute-indirect after it); entries {:.1} buffer, {:.1} texture; of the buffer entries {:.1} \
             kept as global barriers ({:.1} of them given any access, their pair being none a global barrier takes), \
             dropped {:.1} with SyncBefore NONE and {:.1} with SyncAfter NONE; of the texture entries {:.1} passed as \
             texture barriers on their host textures and {:.1} not (the host refused the texture; must be 0); {:.1} \
             groups of an unknown type or count and {:.1} entries with a value outside the title's mappings, each \
             made a full barrier; of the buffer entries {most}, {:.1} name {} other objects",
            c[CALLS],
            c[EMPTY_CALLS],
            c[CALLS_ORDERING_INDIRECT],
            c[BUFFER_ENTRIES],
            c[TEXTURE_ENTRIES],
            c[PASSED],
            c[ANY_ACCESS],
            c[DROPPED_BEFORE],
            c[DROPPED_AFTER],
            c[TEXTURES_PASSED],
            c[TEXTURES_REFUSED],
            c[UNKNOWN_GROUPS],
            c[UNKNOWN_VALUES],
            others as f64 / frames,
            objects.len().saturating_sub(1),
        );
        tracing::debug!(
            "  the layer's own on title textures per frame: {:.1} subresource ranges taken to a copy layout and back at \
             a submission (uploads, the copy back, the capture, the present); at the title's barriers of depth \
             textures with a colour twin, {:.1} twins given what the depth texture holds (entering UNORDERED_ACCESS) \
             and {:.1} depth textures what the twin holds (leaving it), {:.1} not given (a range of a depth texture \
             with a stencil plane; must be 0)",
            c[BRACKETS],
            c[TWINS_IN],
            c[TWINS_OUT],
            c[TWINS_NOT],
        );
        {
            let moved = MOVED.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
            let other = MOVED_OTHER.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
            let mut sites: Vec<((&'static str, u32), [u64; 7])> = moved.into_iter().collect();
            sites.sort_by_key(|(_, n)| std::cmp::Reverse(n.iter().sum::<u64>()));
            let mut all = [0u64; 7];
            for (_, n) in &sites {
                for (a, n) in all.iter_mut().zip(n) {
                    *a += n;
                }
            }
            let per = |n: u64| n as f64 / frames;
            let row = |n: &[u64; 7]| {
                let n: Vec<String> = n.iter().map(|&n| format!("{:.1}", per(n))).collect();
                n.join(" / ")
            };
            let by_site: Vec<String> = sites
                .iter()
                .take(16)
                .map(|((file, line), n)| format!("{}:{line} {}", file.rsplit(['/', '\\']).next().unwrap_or(file), row(n)))
                .collect();
            let mut other: Vec<((u32, u32), u64)> = other.into_iter().collect();
            other.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
            let other: Vec<String> = other
                .iter()
                .take(8)
                .map(|((layout, wanted), n)| {
                    format!("layout {} for state {wanted:#x} {:.1}", super::layout_name(*layout), per(*n))
                })
                .collect();
            tracing::debug!(
                "  uses of title textures by the title's commands per frame (once a list and texture and kind of use), by \
                 what the title's barriers said of the texture (its last one in the same list left the whole texture \
                 in a layout that holds the use / in one that does not / named a range of it / none in the list yet, \
                 and the last one of the lists submitted before it left it in a layout that holds the use / in one \
                 that does not / named a range of it / no title barrier submitted before named it: a texture the \
                 title does not track, in the common layout): {} in all; by the use's place in the code: {}; those \
                 in a layout that does not hold the use (must be none): {}",
                row(&all),
                by_site.join("; "),
                if other.is_empty() { "none".to_owned() } else { other.join(", ") },
            );
        }
        let mut pairs: Vec<(Global, u64)> = pairs.into_iter().collect();
        pairs.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let all = pairs.len();
        let top: Vec<String> =
            pairs.iter().take(10).map(|(g, n)| format!("{} {:.1}", g.text(), *n as f64 / frames)).collect();
        tracing::debug!(
            "  title barrier entries per frame by their values, the ten most frequent of {all}: {}",
            top.join(", ")
        );
        tracing::debug!(
            "  indirect executions of the title's own record per frame, by what orders the record: {:.1} unclamped \
             with the record in a UAV range bound earlier in its host list, {:.1} of them with a title barrier \
             ordering execute-indirect after the last such bind and {:.1} with none; {:.1} unclamped with the record \
             bound as a UAV nowhere earlier in its host list (written in another list or not by a shader: the dump's \
             scan places them); {:.1} clamped; {:.1} the first of their host list",
            c[INDIRECT_BOUND_ORDERED] + c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_BOUND_ORDERED],
            c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_ELSEWHERE],
            c[INDIRECT_CLAMPED],
            c[INDIRECT_FIRST],
        );
        tracing::debug!(
            "  commands per frame binding an unordered access view that a command which may store bound earlier in \
             the same host list, with no barrier call between: {:.1} indirect executions, {:.1} draws and dispatches \
             (views: textures by resource, buffers by title range, root views by address and set size, a table \
             entry's first view; views a program picks from the heap by index are not seen)",
            c[UNORDERED_INDIRECT],
            c[UNORDERED_OTHER],
        );
        tracing::debug!(
            "  host barrier calls per frame by site: {:.1} for the title's groups, {:.1} before, {:.1} between and \
             {:.1} after copies on the card, {:.1} before the dump's copies, {:.1} for pipeline syncs, {:.1} after a \
             clamp; {:.1} of these between \
             two draws of one target set in a host list (an upper bound on the render passes they end); pipeline \
             syncs seen: {:.1} 0x420, {:.1} 0x418",
            c[SITE_TITLE],
            c[SITE_COPY_BEFORE],
            c[SITE_COPY_BETWEEN],
            c[SITE_COPY_AFTER],
            c[SITE_DUMP],
            c[SITE_SYNC],
            c[SITE_CLAMP_AFTER],
            c[BETWEEN_DRAWS],
            c[SYNC_420],
            c[SYNC_418],
        );
    }
}

#[cfg(test)]
mod scoped_barrier_tests {
    use super::*;

    #[test]
    fn scoped_barriers_defaults_off_and_honors_enable_values() {
        assert!(!parse_scoped_barriers(None));
        assert!(!parse_scoped_barriers(Some("")));
        assert!(!parse_scoped_barriers(Some("0")));
        assert!(!parse_scoped_barriers(Some("off")));
        assert!(!parse_scoped_barriers(Some("FALSE")));
        assert!(!parse_scoped_barriers(Some(" no ")));
        assert!(!parse_scoped_barriers(Some("invalid")));

        assert!(parse_scoped_barriers(Some("1")));
        assert!(parse_scoped_barriers(Some("on")));
        assert!(parse_scoped_barriers(Some("TRUE")));
        assert!(parse_scoped_barriers(Some(" yes ")));
    }

    #[test]
    fn drops_same_stage_subset_rar_while_preserving_cross_stage_transitive_war_writes_and_indirect() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_BARRIER_SYNC_DRAW, D3D12_BARRIER_SYNC_NON_PIXEL_SHADING,
        };

        assert!(!is_single_atomic_sync(SYNC_ALL));
        assert!(!is_single_atomic_sync(SYNC_ALL_SHADING));
        assert!(!is_single_atomic_sync(D3D12_BARRIER_SYNC_DRAW.0 as u32));
        assert!(!is_single_atomic_sync(D3D12_BARRIER_SYNC_NON_PIXEL_SHADING.0 as u32));
        assert!(!is_single_atomic_sync(SYNC_COMPUTE_SHADING | SYNC_PIXEL_SHADING));
        assert!(is_single_atomic_sync(SYNC_COMPUTE_SHADING));
        assert!(is_single_atomic_sync(SYNC_VERTEX_SHADING));

        let same_stage_srv = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE],
        };
        let same_stage_subset_read = Global {
            sync: [SYNC_VERTEX_SHADING, SYNC_VERTEX_SHADING],
            access: [ACCESS_SHADER_RESOURCE | ACCESS_VERTEX_BUFFER, ACCESS_VERTEX_BUFFER],
        };
        // Multi-bit same-sync mask orders COMPUTE -> PIXEL across distinct stages: must stay.
        let multi_bit_same_sync_rar = Global {
            sync: [SYNC_COMPUTE_SHADING | SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING | SYNC_PIXEL_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE],
        };
        // Aggregate sync constant spans multiple shader stages: must stay.
        let aggregate_all_shading_rar = Global {
            sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE],
        };
        // Transitive wait chain: COMPUTE(UAV) -> (COMPUTE->COMPUTE) -> ((COMPUTE|PIXEL)->PIXEL, SRV->SRV).
        // Even though PIXEL is a subset of (COMPUTE|PIXEL), sync[0] != sync[1], so this barrier
        // must be kept to preserve Pixel's transitive wait on the earlier Compute UAV write.
        let transitive_subset_stage_rar = Global {
            sync: [SYNC_COMPUTE_SHADING | SYNC_PIXEL_SHADING, SYNC_PIXEL_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE],
        };
        let cross_stage_srv = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE],
        };
        let war_read_to_no_access = Global {
            sync: [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_NO_ACCESS],
        };
        let srv_to_cbv = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_CONSTANT_BUFFER],
        };
        let srv_to_indirect = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_INDIRECT_ARGUMENT],
        };
        let indirect_to_indirect = Global {
            sync: [SYNC_EXECUTE_INDIRECT, SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_INDIRECT_ARGUMENT, ACCESS_INDIRECT_ARGUMENT],
        };
        let uav_to_srv = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let common_to_srv = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING],
            access: [ACCESS_COMMON, ACCESS_SHADER_RESOURCE],
        };

        let all = [
            same_stage_srv,
            same_stage_subset_read,
            multi_bit_same_sync_rar,
            aggregate_all_shading_rar,
            transitive_subset_stage_rar,
            cross_stage_srv,
            war_read_to_no_access,
            srv_to_cbv,
            srv_to_indirect,
            indirect_to_indirect,
            uav_to_srv,
            common_to_srv,
        ];

        let mut r = Read::default();
        for g in all {
            r.take_for(g, true);
        }
        assert_eq!(r.dropped, [0, 2]);
        assert_eq!(
            r.kept,
            vec![
                multi_bit_same_sync_rar,
                aggregate_all_shading_rar,
                transitive_subset_stage_rar,
                cross_stage_srv,
                war_read_to_no_access,
                srv_to_cbv,
                srv_to_indirect,
                indirect_to_indirect,
                uav_to_srv,
                common_to_srv,
            ]
        );
        assert!(r.orders_indirect);

        // scoped=false keeps all 12 entries identically to main.
        let mut legacy = Read::default();
        for g in all {
            legacy.take_for(g, false);
        }
        assert_eq!(legacy.dropped, [0, 0]);
        assert_eq!(legacy.kept.len(), 12);
    }

    #[test]
    fn narrows_no_access_and_buffer_generic_read_without_access_common_inflation() {
        let war_exec = Global {
            sync: [SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let copy_exec = Global {
            sync: [SYNC_COPY, SYNC_COMPUTE_SHADING],
            access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let uav_to_generic = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING | SYNC_COPY | SYNC_DEPTH_STENCIL],
            access: [
                ACCESS_UNORDERED_ACCESS,
                ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE | ACCESS_DEPTH_STENCIL_READ | ACCESS_SHADING_RATE_SOURCE,
            ],
        };
        let common_to_uav = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_COMMON, ACCESS_UNORDERED_ACCESS],
        };

        let mut r = Read::default();
        r.kept = vec![war_exec, copy_exec, uav_to_generic, common_to_uav];
        r.host_access_for(true);

        assert_eq!(r.kept[0].access, [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS]);
        assert_eq!(r.kept[1].access, [ACCESS_COPY_SOURCE, ACCESS_UNORDERED_ACCESS]);
        assert_eq!(r.kept[2].sync, [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING | SYNC_COPY | SYNC_DEPTH_STENCIL]);
        assert_eq!(r.kept[2].access, [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE]);
        assert_eq!(r.kept[2].access[1] & NON_COMMON_TEX_ACCESS, 0, "texture-only access bits stripped");
        assert_ne!(r.kept[2].sync[1] & SYNC_ALL_SHADING, 0, "SYNC_ALL_SHADING covers ACCESS_SHADER_RESOURCE");
        assert_ne!(r.kept[2].sync[1] & SYNC_COPY, 0, "SYNC_COPY covers ACCESS_COPY_SOURCE");
        assert_eq!(r.kept[3].access, [ACCESS_COMMON, ACCESS_COMMON]);
        assert_eq!(r.any_access, 1);
        for g in &r.kept {
            assert!(g.known(), "narrowed global barrier must use known D3D12 sync/access bits: {g:?}");
            assert!(g.global_takes(), "narrowed global barrier must satisfy D3D12 global_takes: {g:?}");
        }

        let mut legacy = Read::default();
        legacy.kept = vec![war_exec, copy_exec, uav_to_generic, common_to_uav];
        legacy.host_access_for(false);
        assert_eq!(legacy.any_access, 4);
        assert!(legacy.kept.iter().all(|g| g.access == [ACCESS_COMMON, ACCESS_COMMON]));
    }

    #[test]
    fn direct_queue_uav_layout_20_is_unified_across_side_twin_global_and_twin_direction() {
        // Both LAYOUT_UNORDERED_ACCESS (3) and LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS (20)
        // must be handled identically across side_for, twin_global_for, and twin_direction.
        for uav_layout in [LAYOUT_UNORDERED_ACCESS, LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS] {
            // 1. side_for maps depth-unordered UAV layout to LAYOUT_COMMON.
            assert_eq!(
                side_for(uav_layout, ACCESS_UNORDERED_ACCESS, SYNC_COMPUTE_SHADING, true, true),
                (LAYOUT_COMMON, ACCESS_COMMON, SYNC_COMPUTE_SHADING | SYNC_COPY)
            );
            assert_eq!(
                side_for(uav_layout, ACCESS_NO_ACCESS, SYNC_COMPUTE_SHADING, true, true),
                (LAYOUT_COMMON, ACCESS_NO_ACCESS, SYNC_COMPUTE_SHADING)
            );
            // Non-depth texture keeps its original UAV layout.
            assert_eq!(
                side_for(uav_layout, ACCESS_UNORDERED_ACCESS, SYNC_COMPUTE_SHADING, false, true),
                (uav_layout, ACCESS_UNORDERED_ACCESS, SYNC_COMPUTE_SHADING)
            );

            // 2. twin_direction triggers twin_in on entering UAV and twin_out on leaving UAV.
            assert_eq!(twin_direction(LAYOUT_DEPTH_STENCIL_WRITE, uav_layout, true), Some(true));
            assert_eq!(twin_direction(uav_layout, LAYOUT_DEPTH_STENCIL_READ, true), Some(false));
            assert_eq!(twin_direction(LAYOUT_UNDEFINED, uav_layout, true), None);
            assert_eq!(twin_direction(uav_layout, LAYOUT_UNDEFINED, true), None);

            // 3. twin_global_for emits a sanitized global barrier satisfying global_takes.
            let enter = twin_global_for(
                [LAYOUT_DEPTH_STENCIL_WRITE, uav_layout],
                [SYNC_DEPTH_STENCIL, SYNC_COMPUTE_SHADING],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_UNORDERED_ACCESS],
                true,
            )
            .expect("entering UAV must emit twin global barrier");
            assert_eq!(enter.sync, [SYNC_DEPTH_STENCIL | SYNC_COPY, SYNC_COMPUTE_SHADING]);
            assert_eq!(enter.access, [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_UNORDERED_ACCESS]);
            assert!(enter.global_takes());
        }

        // Transitions between layout 3 and layout 20 stay in UAV -> no twin copy.
        assert_eq!(
            twin_direction(LAYOUT_UNORDERED_ACCESS, LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS, true),
            None
        );
        assert_eq!(
            twin_direction(LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS, LAYOUT_UNORDERED_ACCESS, true),
            None
        );

        // Non-UAV depth transition skips twin global when scoped=true, keeps it when scoped=false.
        assert_eq!(
            twin_global_for(
                [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_SHADER_RESOURCE],
                [SYNC_DEPTH_STENCIL, SYNC_PIXEL_SHADING],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_SHADER_RESOURCE],
                true,
            ),
            None
        );
        assert!(
            twin_global_for(
                [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_SHADER_RESOURCE],
                [SYNC_DEPTH_STENCIL, SYNC_PIXEL_SHADING],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_SHADER_RESOURCE],
                false,
            )
            .is_some()
        );
        // Unknown sync/access passes through untouched so Read::take promotes to FULL.
        let unknown = twin_global_for(
            [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_SHADER_RESOURCE],
            [0x4000_0000, SYNC_PIXEL_SHADING],
            [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_SHADER_RESOURCE],
            true,
        )
        .expect("unknown bits must not be silently dropped");
        assert!(!unknown.known());
    }

    #[test]
    fn around_and_depth_written_scope_known_layouts_and_keep_generic_read_depth_sync() {
        let null = std::ptr::null_mut();

        let [rt_to, rt_back] = around_for(null, WHOLE, LAYOUT_RENDER_TARGET, ACCESS_COPY_SOURCE, true);
        assert_eq!(rt_to.sync, [SYNC_RENDER_TARGET, SYNC_COPY]);
        assert_eq!(rt_to.access, [ACCESS_RENDER_TARGET, ACCESS_COPY_SOURCE]);
        assert_eq!(rt_back.sync, [SYNC_COPY, SYNC_RENDER_TARGET]);

        for uav_layout in [LAYOUT_UNORDERED_ACCESS, LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS] {
            let [uav_to, uav_back] = around_for(null, WHOLE, uav_layout, ACCESS_COPY_SOURCE, true);
            assert_eq!(uav_to.sync, [SYNC_ALL_SHADING | SYNC_CLEAR_UAV, SYNC_COPY]);
            assert_eq!(uav_to.access, [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE]);
            assert_eq!(uav_back.sync, [SYNC_COPY, SYNC_ALL_SHADING | SYNC_CLEAR_UAV]);
        }

        // Both GENERIC_READ and DIRECT_GENERIC_READ include SYNC_DEPTH_STENCIL.
        for gr_layout in [LAYOUT_GENERIC_READ, LAYOUT_DIRECT_GENERIC_READ] {
            let [gr_to, gr_back] = around_for(null, WHOLE, gr_layout, ACCESS_COPY_DEST, true);
            assert_eq!(
                gr_to.sync,
                [SYNC_ALL_SHADING | SYNC_DEPTH_STENCIL | SYNC_COPY | SYNC_RESOLVE, SYNC_COPY]
            );
            assert_eq!(gr_to.access, [ACCESS_COMMON, ACCESS_COPY_DEST]);
            assert_eq!(
                gr_back.sync,
                [SYNC_COPY, SYNC_ALL_SHADING | SYNC_DEPTH_STENCIL | SYNC_COPY | SYNC_RESOLVE]
            );
        }

        // COMMON / DIRECT_QUEUE_COMMON / DISPLAYED / unknown conservatively retain SYNC_ALL.
        for common_layout in [LAYOUT_COMMON, LAYOUT_DIRECT_QUEUE_COMMON, LAYOUT_DISPLAYED, 999] {
            let [to, back] = around_for(null, WHOLE, common_layout, ACCESS_COPY_SOURCE, true);
            assert_eq!(to.sync, [SYNC_ALL, SYNC_COPY]);
            assert_eq!(back.sync, [SYNC_COPY, SYNC_ALL]);
        }

        // scoped=false restores exact legacy SYNC_ALL / ACCESS_COMMON.
        let [leg_to, leg_back] = around_for(null, WHOLE, LAYOUT_RENDER_TARGET, ACCESS_COPY_SOURCE, false);
        assert_eq!(leg_to.sync, [SYNC_ALL, SYNC_COPY]);
        assert_eq!(leg_back.sync, [SYNC_COPY, SYNC_ALL]);

        // depth_written narrows entry side and keeps exit side conservative.
        let [enter, exit] = depth_written_for(null, true);
        assert_eq!(enter.sync, [SYNC_COPY | SYNC_DEPTH_STENCIL | SYNC_ALL_SHADING, SYNC_DEPTH_STENCIL]);
        assert_eq!(enter.sync[0] & (SYNC_ALL | SYNC_RENDER_TARGET | SYNC_BUILD_RTAS), 0);
        assert_eq!(exit.sync, [SYNC_DEPTH_STENCIL, SYNC_ALL]);

        let [leg_enter, leg_exit] = depth_written_for(null, false);
        assert_eq!(leg_enter.sync, [SYNC_ALL, SYNC_DEPTH_STENCIL]);
        assert_eq!(leg_exit.sync, [SYNC_DEPTH_STENCIL, SYNC_ALL]);
    }

    /// Checks D3D12 Enhanced Barrier sync/access compatibility for a single
    /// barrier half `(sync, access)` across all stages/accesses used by
    /// `LARP_SCOPED_BARRIERS`.
    fn assert_d3d12_sync_access_compatible(sync: u32, access: u32, context: &str) {
        if sync == SYNC_NONE {
            assert_eq!(access, ACCESS_NO_ACCESS, "{context}: SYNC_NONE requires ACCESS_NO_ACCESS");
            return;
        }
        if access == ACCESS_COMMON || access == ACCESS_NO_ACCESS || (sync & SYNC_ALL) != 0 {
            return;
        }
        let mut allowed = 0u32;
        if (sync & SYNC_INDEX_INPUT) != 0 {
            allowed |= ACCESS_INDEX_BUFFER;
        }
        if (sync & SYNC_VERTEX_SHADING) != 0 {
            allowed |=
                ACCESS_VERTEX_BUFFER | ACCESS_CONSTANT_BUFFER | ACCESS_SHADER_RESOURCE | ACCESS_UNORDERED_ACCESS;
        }
        if (sync & SYNC_PIXEL_SHADING) != 0 {
            allowed |= ACCESS_CONSTANT_BUFFER
                | ACCESS_SHADER_RESOURCE
                | ACCESS_UNORDERED_ACCESS
                | ACCESS_SHADING_RATE_SOURCE;
        }
        if (sync & SYNC_DEPTH_STENCIL) != 0 {
            allowed |= ACCESS_DEPTH_STENCIL_READ | ACCESS_DEPTH_STENCIL_WRITE;
        }
        if (sync & SYNC_RENDER_TARGET) != 0 {
            allowed |= ACCESS_RENDER_TARGET;
        }
        if (sync & SYNC_COMPUTE_SHADING) != 0 {
            allowed |= ACCESS_CONSTANT_BUFFER | ACCESS_SHADER_RESOURCE | ACCESS_UNORDERED_ACCESS;
        }
        if (sync & SYNC_RAYTRACING) != 0 {
            allowed |=
                ACCESS_CONSTANT_BUFFER | ACCESS_SHADER_RESOURCE | ACCESS_UNORDERED_ACCESS | ACCESS_RTAS_READ;
        }
        if (sync & SYNC_COPY) != 0 {
            allowed |= ACCESS_COPY_DEST | ACCESS_COPY_SOURCE;
        }
        if (sync & SYNC_RESOLVE) != 0 {
            allowed |= ACCESS_RESOLVE_DEST | ACCESS_RESOLVE_SOURCE;
        }
        if (sync & SYNC_EXECUTE_INDIRECT) != 0 {
            allowed |= ACCESS_INDIRECT_ARGUMENT;
        }
        if (sync & SYNC_ALL_SHADING) != 0 {
            allowed |= ACCESS_VERTEX_BUFFER
                | ACCESS_CONSTANT_BUFFER
                | ACCESS_SHADER_RESOURCE
                | ACCESS_UNORDERED_ACCESS
                | ACCESS_SHADING_RATE_SOURCE
                | ACCESS_RTAS_READ;
        }
        if (sync & SYNC_CLEAR_UAV) != 0 {
            allowed |= ACCESS_UNORDERED_ACCESS;
        }
        if (sync & SYNC_BUILD_RTAS) != 0 {
            allowed |= ACCESS_SHADER_RESOURCE | ACCESS_UNORDERED_ACCESS | ACCESS_RTAS_READ;
        }
        if (sync & SYNC_COPY_RTAS) != 0 {
            allowed |= ACCESS_RTAS_READ;
        }
        assert_eq!(
            access & !allowed,
            0,
            "{context}: access {access:#x} incompatible with sync {sync:#x} (allowed {allowed:#x})"
        );
    }

    #[test]
    fn table_driven_layout_around_and_depth_written_sites() {
        let null = std::ptr::null_mut();

        // Every known D3D12 layout plus fallback cases for around() / bracket() callers
        // (hudless.rs, capture.rs, copyback.rs, dlssfg.rs, host.rs).
        let layout_table: &[(&str, u32, u32, u32)] = &[
            ("UNDEFINED", LAYOUT_UNDEFINED, SYNC_NONE, ACCESS_NO_ACCESS),
            ("RENDER_TARGET", LAYOUT_RENDER_TARGET, SYNC_RENDER_TARGET, ACCESS_RENDER_TARGET),
            ("UNORDERED_ACCESS", LAYOUT_UNORDERED_ACCESS, SYNC_ALL_SHADING | SYNC_CLEAR_UAV, ACCESS_UNORDERED_ACCESS),
            (
                "DIRECT_QUEUE_UNORDERED_ACCESS",
                LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS,
                SYNC_ALL_SHADING | SYNC_CLEAR_UAV,
                ACCESS_UNORDERED_ACCESS,
            ),
            (
                "DEPTH_STENCIL_WRITE",
                LAYOUT_DEPTH_STENCIL_WRITE,
                SYNC_DEPTH_STENCIL,
                ACCESS_DEPTH_STENCIL_WRITE | ACCESS_DEPTH_STENCIL_READ,
            ),
            ("DEPTH_STENCIL_READ", LAYOUT_DEPTH_STENCIL_READ, SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_READ),
            ("SHADER_RESOURCE", LAYOUT_SHADER_RESOURCE, SYNC_ALL_SHADING, ACCESS_SHADER_RESOURCE),
            (
                "DIRECT_QUEUE_SHADER_RESOURCE",
                LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE,
                SYNC_ALL_SHADING,
                ACCESS_SHADER_RESOURCE,
            ),
            ("COPY_SOURCE", LAYOUT_COPY_SOURCE, SYNC_COPY, ACCESS_COPY_SOURCE),
            ("DIRECT_QUEUE_COPY_SOURCE", LAYOUT_DIRECT_QUEUE_COPY_SOURCE, SYNC_COPY, ACCESS_COPY_SOURCE),
            ("COPY_DEST", LAYOUT_COPY_DEST, SYNC_COPY, ACCESS_COPY_DEST),
            ("DIRECT_QUEUE_COPY_DEST", LAYOUT_DIRECT_QUEUE_COPY_DEST, SYNC_COPY, ACCESS_COPY_DEST),
            ("RESOLVE_SOURCE", LAYOUT_RESOLVE_SOURCE, SYNC_RESOLVE, ACCESS_RESOLVE_SOURCE),
            ("RESOLVE_DEST", LAYOUT_RESOLVE_DEST, SYNC_RESOLVE, ACCESS_RESOLVE_DEST),
            ("SHADING_RATE_SOURCE", LAYOUT_SHADING_RATE_SOURCE, SYNC_PIXEL_SHADING, ACCESS_SHADING_RATE_SOURCE),
            (
                "GENERIC_READ",
                LAYOUT_GENERIC_READ,
                SYNC_ALL_SHADING | SYNC_DEPTH_STENCIL | SYNC_COPY | SYNC_RESOLVE,
                ACCESS_COMMON,
            ),
            (
                "DIRECT_GENERIC_READ",
                LAYOUT_DIRECT_GENERIC_READ,
                SYNC_ALL_SHADING | SYNC_DEPTH_STENCIL | SYNC_COPY | SYNC_RESOLVE,
                ACCESS_COMMON,
            ),
            ("COMMON", LAYOUT_COMMON, SYNC_ALL, ACCESS_COMMON),
            ("DIRECT_QUEUE_COMMON", LAYOUT_DIRECT_QUEUE_COMMON, SYNC_ALL, ACCESS_COMMON),
            ("DISPLAYED", LAYOUT_DISPLAYED, SYNC_ALL, ACCESS_COMMON),
            ("UNKNOWN_FALLBACK", 999, SYNC_ALL, ACCESS_COMMON),
        ];

        let target_modes: &[(&str, u32, u32, u32)] = &[
            ("COPY_SOURCE", ACCESS_COPY_SOURCE, LAYOUT_COPY_SOURCE, SYNC_COPY),
            ("COPY_DEST", ACCESS_COPY_DEST, LAYOUT_COPY_DEST, SYNC_COPY),
            ("SHADER_RESOURCE", ACCESS_SHADER_RESOURCE, LAYOUT_SHADER_RESOURCE, SYNC_ALL_SHADING),
        ];

        for &(lname, layout, exp_sync, exp_access) in layout_table {
            assert_eq!(layout_sync_access(layout), (exp_sync, exp_access), "layout_sync_access({lname})");
            assert_d3d12_sync_access_compatible(exp_sync, exp_access, lname);

            for &(tname, target_access, target_layout, target_sync) in target_modes {
                let ctx = format!("around({lname} -> {tname})");
                let [to, back] = around_for(null, WHOLE, layout, target_access, true);
                assert_eq!(to.layout, [layout, target_layout], "{ctx} to.layout");
                assert_eq!(to.sync, [exp_sync, target_sync], "{ctx} to.sync");
                assert_eq!(to.access, [exp_access, target_access], "{ctx} to.access");
                assert_eq!(back.layout, [target_layout, layout], "{ctx} back.layout");
                assert_eq!(back.sync, [target_sync, exp_sync], "{ctx} back.sync");
                assert_eq!(back.access, [target_access, exp_access], "{ctx} back.access");
                assert_d3d12_sync_access_compatible(to.sync[0], to.access[0], &ctx);
                assert_d3d12_sync_access_compatible(to.sync[1], to.access[1], &ctx);
                assert_d3d12_sync_access_compatible(back.sync[0], back.access[0], &ctx);
                assert_d3d12_sync_access_compatible(back.sync[1], back.access[1], &ctx);

                // Off path preserves exact legacy SYNC_ALL / ACCESS_COMMON behavior.
                let [leg_to, leg_back] = around_for(null, WHOLE, layout, target_access, false);
                let (leg_sync, leg_access) =
                    if layout == LAYOUT_UNDEFINED { (SYNC_NONE, ACCESS_NO_ACCESS) } else { (SYNC_ALL, ACCESS_COMMON) };
                assert_eq!(leg_to.sync, [leg_sync, target_sync], "{ctx} legacy to.sync");
                assert_eq!(leg_to.access, [leg_access, target_access], "{ctx} legacy to.access");
                assert_eq!(leg_back.sync, [target_sync, leg_sync], "{ctx} legacy back.sync");
                assert_eq!(leg_back.access, [target_access, leg_access], "{ctx} legacy back.access");
            }
        }

        // depth_written() site (host.rs twin_out / twins_out).
        for (scoped, exp_entry_sync) in [
            (true, SYNC_COPY | SYNC_DEPTH_STENCIL | SYNC_ALL_SHADING),
            (false, SYNC_ALL),
        ] {
            let [enter, exit] = depth_written_for(null, scoped);
            let ctx = format!("depth_written(scoped={scoped})");
            assert_eq!(enter.sync, [exp_entry_sync, SYNC_DEPTH_STENCIL], "{ctx} enter.sync");
            assert_eq!(enter.access, [ACCESS_COMMON, ACCESS_DEPTH_STENCIL_WRITE], "{ctx} enter.access");
            assert_eq!(enter.layout, [LAYOUT_COMMON, LAYOUT_DEPTH_STENCIL_WRITE], "{ctx} enter.layout");
            assert_eq!(exit.sync, [SYNC_DEPTH_STENCIL, SYNC_ALL], "{ctx} exit.sync");
            assert_eq!(exit.access, [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON], "{ctx} exit.access");
            assert_eq!(exit.layout, [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_COMMON], "{ctx} exit.layout");
            assert_d3d12_sync_access_compatible(enter.sync[0], enter.access[0], &ctx);
            assert_d3d12_sync_access_compatible(enter.sync[1], enter.access[1], &ctx);
            assert_d3d12_sync_access_compatible(exit.sync[0], exit.access[0], &ctx);
            assert_d3d12_sync_access_compatible(exit.sync[1], exit.access[1], &ctx);
        }
    }

    #[test]
    fn table_driven_no_access_substitute_and_narrow_global_sites() {
        // Every sync stage mapping in no_access_substitute, including explicit
        // negative cases (SYNC_CLEAR_UAV alone must NOT map to SHADER_RESOURCE).
        let sub_table: &[(&str, u32, Option<u32>)] = &[
            ("ALL_SHADING", SYNC_ALL_SHADING, Some(ACCESS_SHADER_RESOURCE)),
            ("COMPUTE_SHADING", SYNC_COMPUTE_SHADING, Some(ACCESS_SHADER_RESOURCE)),
            ("VERTEX_SHADING", SYNC_VERTEX_SHADING, Some(ACCESS_SHADER_RESOURCE)),
            ("PIXEL_SHADING", SYNC_PIXEL_SHADING, Some(ACCESS_SHADER_RESOURCE)),
            ("RAYTRACING", SYNC_RAYTRACING, Some(ACCESS_SHADER_RESOURCE)),
            ("COPY", SYNC_COPY, Some(ACCESS_COPY_SOURCE)),
            ("EXECUTE_INDIRECT", SYNC_EXECUTE_INDIRECT, Some(ACCESS_INDIRECT_ARGUMENT)),
            ("INDEX_INPUT", SYNC_INDEX_INPUT, Some(ACCESS_INDEX_BUFFER)),
            ("BUILD_RTAS", SYNC_BUILD_RTAS, Some(ACCESS_RTAS_READ)),
            ("COPY_RTAS", SYNC_COPY_RTAS, Some(ACCESS_RTAS_READ)),
            ("DEPTH_STENCIL", SYNC_DEPTH_STENCIL, Some(ACCESS_DEPTH_STENCIL_READ)),
            ("RESOLVE", SYNC_RESOLVE, Some(ACCESS_RESOLVE_SOURCE)),
            ("CLEAR_UAV_ALONE_REJECTED", SYNC_CLEAR_UAV, None),
            ("RENDER_TARGET_ALONE_REJECTED", SYNC_RENDER_TARGET, None),
            ("SYNC_NONE_REJECTED", SYNC_NONE, None),
            ("SYNC_ALL_REJECTED", SYNC_ALL, None),
        ];

        for &(name, sync, expected) in sub_table {
            let got = no_access_substitute(sync);
            assert_eq!(got, expected, "no_access_substitute({name})");
            if let Some(access) = got {
                assert_d3d12_sync_access_compatible(sync, access, name);
                assert!(is_read_only_access(access), "{name}: substitute must be strictly read-only");
            }
        }

        // End-to-end narrow_global_access table across NO_ACCESS and texture-bit stripping sites.
        let narrow_table: &[(&str, Global, Option<[u32; 2]>)] = &[
            (
                "shading_no_access_to_uav",
                Global { sync: [SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS] },
                Some([ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS]),
            ),
            (
                "copy_no_access_to_uav",
                Global { sync: [SYNC_COPY, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS] },
                Some([ACCESS_COPY_SOURCE, ACCESS_UNORDERED_ACCESS]),
            ),
            (
                "indirect_no_access_to_uav",
                Global { sync: [SYNC_EXECUTE_INDIRECT, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS] },
                Some([ACCESS_INDIRECT_ARGUMENT, ACCESS_UNORDERED_ACCESS]),
            ),
            (
                "index_no_access_to_copy_dest",
                Global { sync: [SYNC_INDEX_INPUT, SYNC_COPY], access: [ACCESS_NO_ACCESS, ACCESS_COPY_DEST] },
                Some([ACCESS_INDEX_BUFFER, ACCESS_COPY_DEST]),
            ),
            (
                "uav_to_buffer_generic_read_strips_tex_bits",
                Global {
                    sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING | SYNC_COPY | SYNC_DEPTH_STENCIL],
                    access: [
                        ACCESS_UNORDERED_ACCESS,
                        ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE | ACCESS_DEPTH_STENCIL_READ | ACCESS_SHADING_RATE_SOURCE,
                    ],
                },
                Some([ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE]),
            ),
            (
                "clear_uav_no_access_falls_back_to_common",
                Global { sync: [SYNC_CLEAR_UAV, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS] },
                None,
            ),
            (
                "depth_no_access_to_uav_incompatible_layout_falls_back",
                Global { sync: [SYNC_DEPTH_STENCIL, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS] },
                None,
            ),
            (
                "common_to_uav_preserved_as_fallback",
                Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_COMMON, ACCESS_UNORDERED_ACCESS] },
                None,
            ),
        ];

        for &(name, input, expected) in narrow_table {
            let got = narrow_global_access(input);
            assert_eq!(got, expected, "narrow_global_access({name})");
            if let Some(access) = got {
                let narrowed = Global { sync: input.sync, access };
                assert!(narrowed.global_takes(), "{name}: narrowed barrier must satisfy global_takes()");
                assert_d3d12_sync_access_compatible(narrowed.sync[0], narrowed.access[0], name);
                assert_d3d12_sync_access_compatible(narrowed.sync[1], narrowed.access[1], name);
            }
        }
    }

    #[test]
    fn table_driven_twin_transition_and_rar_stage_sites() {
        // Depth-twin transition table covering both UAV layouts (3 and 20), COMMON,
        // DIRECT_QUEUE_COMMON, UNDEFINED, and non-UAV depth transitions.
        let twin_table: &[(&str, [u32; 2], [u32; 2], [u32; 2], Option<bool>, Option<Global>)] = &[
            (
                "depth_write_to_uav3",
                [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_UNORDERED_ACCESS],
                [SYNC_DEPTH_STENCIL, SYNC_COMPUTE_SHADING],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_UNORDERED_ACCESS],
                Some(true),
                Some(Global {
                    sync: [SYNC_DEPTH_STENCIL | SYNC_COPY, SYNC_COMPUTE_SHADING],
                    access: [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_UNORDERED_ACCESS],
                }),
            ),
            (
                "depth_write_to_direct_uav20",
                [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS],
                [SYNC_DEPTH_STENCIL, SYNC_COMPUTE_SHADING],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_UNORDERED_ACCESS],
                Some(true),
                Some(Global {
                    sync: [SYNC_DEPTH_STENCIL | SYNC_COPY, SYNC_COMPUTE_SHADING],
                    access: [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_UNORDERED_ACCESS],
                }),
            ),
            (
                "uav3_to_depth_read",
                [LAYOUT_UNORDERED_ACCESS, LAYOUT_DEPTH_STENCIL_READ],
                [SYNC_COMPUTE_SHADING, SYNC_DEPTH_STENCIL],
                [ACCESS_UNORDERED_ACCESS, ACCESS_DEPTH_STENCIL_READ],
                Some(false),
                Some(Global {
                    sync: [SYNC_COMPUTE_SHADING, SYNC_DEPTH_STENCIL | SYNC_COPY],
                    access: [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE | ACCESS_COPY_DEST],
                }),
            ),
            (
                "direct_uav20_to_shader_resource",
                [LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS, LAYOUT_SHADER_RESOURCE],
                [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING],
                [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
                Some(false),
                Some(Global {
                    sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING],
                    access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
                }),
            ),
            (
                "uav3_to_direct_uav20_stays_in_uav",
                [LAYOUT_UNORDERED_ACCESS, LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS],
                [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
                [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
                None,
                Some(Global {
                    sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
                    access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
                }),
            ),
            (
                "depth_write_to_shader_resource_skips_twin",
                [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_SHADER_RESOURCE],
                [SYNC_DEPTH_STENCIL, SYNC_PIXEL_SHADING],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_SHADER_RESOURCE],
                None,
                None,
            ),
            (
                "depth_write_to_depth_read_skips_twin",
                [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_DEPTH_STENCIL_READ],
                [SYNC_DEPTH_STENCIL, SYNC_DEPTH_STENCIL],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_DEPTH_STENCIL_READ],
                None,
                None,
            ),
        ];

        for &(name, layouts, sync, access, exp_dir, exp_global) in twin_table {
            assert_eq!(twin_direction(layouts[0], layouts[1], true), exp_dir, "{name}: twin_direction");
            let got = twin_global_for(layouts, sync, access, true);
            assert_eq!(got, exp_global, "{name}: twin_global_for");
            if let Some(g) = got {
                assert!(g.known(), "{name}: twin global must use known bits");
                assert!(g.global_takes(), "{name}: twin global must satisfy global_takes()");
                assert_d3d12_sync_access_compatible(g.sync[0], g.access[0], name);
                assert_d3d12_sync_access_compatible(g.sync[1], g.access[1], name);
            }
        }

        // Exhaustive RAR single-stage vs multi-stage / aggregate stage table.
        let atomic_stages: &[(&str, u32, u32)] = &[
            ("INDEX_INPUT", SYNC_INDEX_INPUT, ACCESS_INDEX_BUFFER),
            ("VERTEX_SHADING", SYNC_VERTEX_SHADING, ACCESS_SHADER_RESOURCE),
            ("PIXEL_SHADING", SYNC_PIXEL_SHADING, ACCESS_SHADER_RESOURCE),
            ("DEPTH_STENCIL", SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_READ),
            ("COMPUTE_SHADING", SYNC_COMPUTE_SHADING, ACCESS_SHADER_RESOURCE),
            ("RAYTRACING", SYNC_RAYTRACING, ACCESS_SHADER_RESOURCE),
            ("COPY", SYNC_COPY, ACCESS_COPY_SOURCE),
            ("BUILD_RTAS", SYNC_BUILD_RTAS, ACCESS_RTAS_READ),
            ("COPY_RTAS", SYNC_COPY_RTAS, ACCESS_RTAS_READ),
        ];
        for &(name, stage, ro_access) in atomic_stages {
            assert!(is_single_atomic_sync(stage), "{name} must be single atomic sync");
            assert_d3d12_sync_access_compatible(stage, ro_access, name);
            let rar = Global { sync: [stage, stage], access: [ro_access, ro_access] };
            assert!(is_redundant_rar(rar), "{name}: same-stage read-only RAR must be droppable");
            let war = Global { sync: [stage, stage], access: [ro_access, ACCESS_NO_ACCESS] };
            assert!(!is_redundant_rar(war), "{name}: Read -> NO_ACCESS WAR must be preserved");
            let common = Global { sync: [stage, stage], access: [ACCESS_COMMON, ro_access] };
            assert!(!is_redundant_rar(common), "{name}: ACCESS_COMMON must be preserved");
        }
        // EXECUTE_INDIRECT always orders indirect arguments -> never dropped by RAR.
        assert!(is_single_atomic_sync(SYNC_EXECUTE_INDIRECT));
        assert!(!is_redundant_rar(Global {
            sync: [SYNC_EXECUTE_INDIRECT, SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_INDIRECT_ARGUMENT, ACCESS_INDIRECT_ARGUMENT],
        }));

        // Multi-bit OR masks and aggregate stages must never be treated as single atomic stages.
        const SYNC_DRAW: u32 = 0x2;
        const SYNC_NON_PIXEL_SHADING: u32 = 0x2000;
        for (name, sync) in [
            ("SYNC_NONE", SYNC_NONE),
            ("SYNC_ALL", SYNC_ALL),
            ("SYNC_DRAW", SYNC_DRAW),
            ("SYNC_ALL_SHADING", SYNC_ALL_SHADING),
            ("SYNC_NON_PIXEL_SHADING", SYNC_NON_PIXEL_SHADING),
            ("COMPUTE_OR_PIXEL", SYNC_COMPUTE_SHADING | SYNC_PIXEL_SHADING),
            ("VERTEX_OR_PIXEL", SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING),
        ] {
            assert!(!is_single_atomic_sync(sync), "{name} must not be treated as a single atomic sync");
            let g = Global { sync: [sync, sync], access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
            assert!(!is_redundant_rar(g), "{name}: aggregate/multi-bit sync must be preserved");
        }
    }
}
