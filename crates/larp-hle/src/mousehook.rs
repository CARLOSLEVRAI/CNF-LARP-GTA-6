//! Native 1:1 mouse camera: raw mouse counts added straight into the
//! title's look angles, in place of a mouse-driven right stick.
//!
//! Ported (reduced) from Darner's `crates/darner-hle/src/mousehook.rs`
//! (GPL; credit to the Darner authors for the reverse engineering of every
//! address and structure used here: `look_pull`, the `LookInputBlock`
//! layout, the pause / frontend / HUD globals, the map input handler).
//! Kept: the look hook, the menu / pause / map detection that releases the
//! mouse, the radial wheel (driven by a mouse stick as Darner does).
//! Also kept: the vehicle camera auto-center bypass (F8, default on as in
//! Darner; `LARP_VEHICLE_AUTO_CENTER=1` starts with the title's auto-center).
//! Dropped: the map drag / zoom and menu cursor, the sensitivity hotkeys,
//! diagnostics.
//!
//! The title (Series X build 1.0.2.1 only, checked by its hash and by the
//! bytes of every function hooked) calls `look_pull` (title+0xe4e3d0) to
//! fill a `LookInputBlock` (`rcx`): `+0x00` heading and `+0x04` pitch
//! deltas in radians, `+0x30` / `+0x34` its zoom (FOV) scales. When it has
//! returned, the mouse counts gathered since the last call (Raw Input,
//! `WM_INPUT`, on the title's window) are scaled and added there, and the
//! block is marked as freshly driven (`+0x8c`, `+0x90`, `+0x94`).
//!
//! The mouse is captured (cursor hidden and confined to the window) while
//! the title is in play: released on its menus, pause, map and while it
//! has no local player, on the layer's menu, without focus, and with F7
//! (which toggles it; a left click in the window takes it back).
//!
//! `LARP_NATIVE_MOUSE=0` turns all of this off (the mouse then drives the
//! right stick, `gameinput`). `LARP_MOUSE_SENS` (radians per count,
//! 0.0015), `LARP_MOUSE_INVERT_Y=1`.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

/// First 16 hex digits of the BLAKE3 of the Series X 1.0.2.1 executable:
/// every address below is that build's (RVAs from its image base).
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// `look_pull` (`0x140e4e3d0`): push r15, r14, rsi, rdi, rbp, rbx.
const LOOK_PULL: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// The title's millisecond clock (u32), as `look_pull` reads it.
const ENGINE_TIME_MS: usize = 0x0abb_ef40;
/// Frontend / pause / modal / player / HUD globals (`.data`).
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const EXTRA_PAUSE: usize = 0x0745_3ed0;
const UI_MODAL_MGR: usize = 0x09e2_4df8;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const UI_HUD_MGR: usize = 0x0999_abd8;
const HUD_STD_STATE_VFN: usize = 0x04df_8430;
/// RAGE `joaat` hashes of HUD components.
const HUD_QUICK_SELECT: u32 = 0x2c79_0e9c; // the weapon / equipment / radio wheel
const HUD_PAUSE_MENU: u32 = 0x01c4_6ad2;
const HUD_SHOP_MENU: u32 = 0x4ce0_2008;

/// The map's input handler: its vtable and the functions whose returns
/// tell it is live or gone.
const MAP_INPUT_HANDLER_VTABLE: usize = 0x061b_ae50;
const MAP_UPDATE_ENTRY: usize = 0x0232_2ea0;
const MAP_UPDATE_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
const MAP_BIND_INPUT: usize = 0x0232_3df0;
const MAP_BIND_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40];
const MAP_UNBIND_INPUT: usize = 0x0232_2a20;
const MAP_UNBIND_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x20];
/// The unbind's first ten bytes (its prologue and `cmp qword [rcx+48h], 0`).
const MAP_UNBIND_CHECK: [u8; 10] = [0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x83, 0x79, 0x48, 0x00];
const MAP_DTOR_ENTRY: usize = 0x0232_2dc0;
const MAP_DTOR_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
/// The map counts as open this long after its handler's last update.
const MAP_UPDATE_STALE_US: u64 = 250_000;

/// The map camera's helpers (Darner's addresses, build 1.0.2.1), each
/// called only once its first bytes match (`MAP_*_OK`, checked at install).
const MAP_MGR: usize = 0x074f_c260;
const MAP_ADD_TARGET_DELTA: usize = 0x022d_aac0;
const MAP_ADD_TARGET_DELTA_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x60];
const MAP_ZOOM_STEP_PIVOT: usize = 0x022d_af20;
const MAP_ZOOM_STEP_PIVOT_PROLOGUE: [u8; 12] = [0x48, 0x83, 0xec, 0x28, 0x48, 0x83, 0xb9, 0xc0, 0x01, 0x00, 0x00, 0x00];
const MAP_SCREEN_NORM_TO_WORLD: usize = 0x022d_a8c0;
const MAP_SCREEN_NORM_TO_WORLD_PROLOGUE: [u8; 8] = [0x56, 0x48, 0x83, 0xec, 0x30, 0x48, 0x89, 0xce];
const MAP_SET_INTERIOR_MODE: usize = 0x022d_a980;
const MAP_SET_INTERIOR_MODE_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48];
const MAP_ON_DRAG_POST: usize = 0x022c_9be0;
const MAP_ON_DRAG_POST_PROLOGUE: [u8; 8] = [0x56, 0x48, 0x83, 0xec, 0x40, 0xc4, 0xe2, 0x79];
const MAP_SET_CURSOR_NORM: usize = 0x0232_46d0;
const MAP_SET_CURSOR_NORM_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x50, 0xc5];
const MAP_INIT_CURSOR: usize = 0x0232_4060;
const MAP_INIT_CURSOR_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x48, 0x48, 0x89];
const MAP_SET_CURSOR_ACTIVE: usize = 0x0232_40c0;
const MAP_SET_CURSOR_ACTIVE_PROLOGUE: [u8; 8] = [0x48, 0x81, 0xc1, 0x59, 0x01, 0x00, 0x00, 0x45];
const MAP_MARK_PANNED: usize = 0x0232_4120;
const MAP_MARK_PANNED_PROLOGUE: [u8; 8] = [0x38, 0x91, 0x5b, 0x01, 0x00, 0x00, 0x75, 0x01];
const MAP_MGR_RESET_IDLE: usize = 0x022d_dfc0;
const MAP_MGR_RESET_IDLE_PROLOGUE: [u8; 8] = [0xc7, 0x81, 0xb8, 0x04, 0x00, 0x00, 0x00, 0x00];
/// Darner's default map drag sensitivity (1:1 with the raycast).
const DEFAULT_MAP_DRAG_SENS: f32 = 2.5;

/// Which map function returned (the hook's cookie).
const MAP_UPDATE: usize = 0;
const MAP_BIND: usize = 1;
const MAP_GONE: usize = 2;

const DEFAULT_SENS: f32 = 0.0015;
/// The radial wheel's mouse stick (Darner's): stick per count, the dead
/// zone, and the least deflection out of it.
const WHEEL_SENS: f32 = 0.008;
const WHEEL_DEADZONE: f32 = 0.28;
const WHEEL_MIN_DEFLECTION: f32 = 0.90;

const VK_F7: i32 = 0x76;
const VK_F8: i32 = 0x77;

/// `camFollowAutoCenter::Update` call site (`0x1407c5ee1 -> 0x140b69900`),
/// from Darner: `call rel32` to `AUTO_CENTER_TARGET`.
const AUTO_CENTER_CALL_SITE: usize = 0x007c_5ee1;
const AUTO_CENTER_TARGET: usize = 0x00b6_9900;
/// `E8` and the displacement `AUTO_CENTER_TARGET - (site + 5)`.
const AUTO_CENTER_CALL: [u8; 5] = {
    let d = (AUTO_CENTER_TARGET as i64 - (AUTO_CENTER_CALL_SITE as i64 + 5)) as i32;
    let b = d.to_le_bytes();
    [0xE8, b[0], b[1], b[2], b[3]]
};

/// Vehicle camera auto-center bypassed (default; `LARP_VEHICLE_AUTO_CENTER=1`
/// keeps the title's auto-center at start). F8 toggles.
static AUTO_CENTER_DISABLED: LazyLock<AtomicBool> =
    LazyLock::new(|| AtomicBool::new(std::env::var_os("LARP_VEHICLE_AUTO_CENTER").is_none_or(|v| v != "1")));
static F8_HELD: AtomicBool = AtomicBool::new(false);
/// The auto-center hook is placed.
static AUTO_CENTER_HOOKED: AtomicBool = AtomicBool::new(false);
/// `call_after`'s stub for the auto-center call (our pre-thunk jumps there).
static LARP_AC_AFTER_STUB: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Per `camFollowAutoCenter::Update` call under way on this thread:
    /// `Some((auto_center, heading, pitch))` when it is bypassed.
    static AUTO_CENTER_CALLS: std::cell::RefCell<Vec<Option<(u64, f32, f32)>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The image base, once the look hook is placed (0: inactive).
static BASE: AtomicUsize = AtomicUsize::new(0);
static LIVE_MAP_HANDLER: AtomicUsize = AtomicUsize::new(0);
static LAST_MAP_UPDATE_US: AtomicU64 = AtomicU64::new(0);
/// Map helpers whose bytes matched at install: drag, zoom, raycast, cursor.
static MAP_DRAG_OK: AtomicBool = AtomicBool::new(false);
static MAP_ZOOM_OK: AtomicBool = AtomicBool::new(false);
static MAP_RAYCAST_OK: AtomicBool = AtomicBool::new(false);
static MAP_HELPERS_OK: AtomicBool = AtomicBool::new(false);
/// Wheel units (120 a notch) received while the map is open.
static MAP_WHEEL: AtomicI32 = AtomicI32::new(0);
/// The left-button drag on the map: the last cursor (client px, norm).
static MAP_DRAG_PREV: Mutex<Option<((i32, i32), [f32; 2])>> = Mutex::new(None);
static LOGGED_MAP_DRAG: AtomicBool = AtomicBool::new(false);
static LOGGED_MAP_ZOOM: AtomicBool = AtomicBool::new(false);
static MAP_DRAG_SENS: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("LARP_MAP_DRAG_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or(DEFAULT_MAP_DRAG_SENS, |v| v.clamp(0.1, 20.0))
});
static MAP_DRAG_INVERT: LazyLock<bool> = LazyLock::new(|| std::env::var_os("LARP_MAP_DRAG_INVERT").is_some_and(|v| v == "1"));

/// Raw mouse counts not yet given to the title.
static RAW_DX: AtomicI32 = AtomicI32::new(0);
static RAW_DY: AtomicI32 = AtomicI32::new(0);
/// The mouse is captured now.
static CAPTURED: AtomicBool = AtomicBool::new(false);
/// The user wants it captured (F7 off, a click on).
static USER_WANT: AtomicBool = AtomicBool::new(true);
static F7_HELD: AtomicBool = AtomicBool::new(false);
/// The title's window lost the keyboard focus (and has not had it back).
static FOCUS_LOST: AtomicBool = AtomicBool::new(false);
/// The click that took the capture is not the title's: the left button
/// counts as up until it is released.
static SWALLOW_LMB: AtomicBool = AtomicBool::new(false);
/// The layer's own menu takes the input.
static LAYER_MENU: AtomicBool = AtomicBool::new(false);
/// The title's top-level window (raw input target, the capture's area).
static GAME_HWND: AtomicUsize = AtomicUsize::new(0);
/// The screen rectangle the cursor is confined to.
static CLIPPED: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);
/// The block and time of the last delta taken, and the delta: a second
/// camera blending in reads the same frame's motion (Darner's latch).
static BLEND_LATCH: Mutex<(usize, u64, i32, i32)> = Mutex::new((0, 0, 0, 0));
/// The radial wheel was open at the last `look_pull`.
static WHEEL_WAS_OPEN: AtomicBool = AtomicBool::new(false);
/// The radial wheel's mouse stick: started, and where it points.
static WHEEL: Mutex<Option<(f32, f32)>> = Mutex::new(None);

static ENABLED: LazyLock<bool> = LazyLock::new(|| std::env::var_os("LARP_NATIVE_MOUSE").is_none_or(|v| v != "0"));
static SENS: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("LARP_MOUSE_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or_else(
            || {
                crate::bindings::FILE_SENS.map_or(DEFAULT_SENS, |f| {
                    (f * DEFAULT_SENS / crate::bindings::DEFAULT_FILE_SENS).clamp(0.000_05, 0.05)
                })
            },
            |v| v.clamp(0.000_05, 0.05),
        )
});
static INVERT_Y: LazyLock<bool> = LazyLock::new(|| std::env::var_os("LARP_MOUSE_INVERT_Y").is_some_and(|v| v == "1"));
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now_us() -> u64 {
    START.elapsed().as_micros() as u64
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The native mouse is on and its hook placed: the mouse does not drive
/// the right stick.
pub fn active() -> bool {
    BASE.load(Ordering::Acquire) != 0
}

/// The mouse is captured (its buttons are the title's triggers).
pub fn captured() -> bool {
    CAPTURED.load(Ordering::Relaxed)
}

/// The left button is down for the click that took the capture only.
pub fn lmb_swallowed() -> bool {
    SWALLOW_LMB.load(Ordering::Relaxed)
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// Places the look hook and the map hooks in the image at `base`, if it is
/// build 1.0.2.1 and the native mouse is on. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !*ENABLED {
        tracing::info!("native mouse: off (LARP_NATIVE_MOUSE=0), the mouse drives the right stick");
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::warn!("native mouse: not for this build, the mouse drives the right stick");
        return;
    }
    // SAFETY: the title's image, mapped at `base`, build 1.0.2.1 (its
    // hash); `function_after` compares the prologue (whole instructions,
    // no relative operand) before writing; no title code runs yet;
    // `look_pull` returns to its caller.
    match unsafe { larp_loader::function_after(base + LOOK_PULL, &LOOK_PULL_PROLOGUE, look_returned, 0) } {
        Ok(()) => BASE.store(base, Ordering::Release),
        Err(e) => {
            tracing::warn!("native mouse: look_pull at title+{LOOK_PULL:#x} not hooked ({e}): the mouse drives the right stick");
            return;
        }
    }
    // The map: its handler's update and bind say it is live, its unbind
    // and destructor that it is gone. All four or none.
    let map: [(usize, &[u8], usize); 4] = [
        (MAP_UPDATE_ENTRY, &MAP_UPDATE_PROLOGUE, MAP_UPDATE),
        (MAP_BIND_INPUT, &MAP_BIND_PROLOGUE, MAP_BIND),
        (MAP_UNBIND_INPUT, &MAP_UNBIND_PROLOGUE, MAP_GONE),
        (MAP_DTOR_ENTRY, &MAP_DTOR_PROLOGUE, MAP_GONE),
    ];
    // SAFETY: inside the mapped image (build 1.0.2.1); reads only.
    let matches = |rva: usize, bytes: &[u8]| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } == bytes;
    if matches(MAP_UNBIND_INPUT, &MAP_UNBIND_CHECK) && map.iter().all(|&(rva, entry, _)| matches(rva, entry)) {
        for (rva, entry, which) in map {
            // SAFETY: as for `look_pull`: the prologue is compared again
            // before anything is written; each function returns to its caller.
            if let Err(e) = unsafe { larp_loader::function_after(base + rva, entry, map_returned, which) } {
                tracing::warn!("native mouse: map function at title+{rva:#x} not hooked ({e}): the map keeps the mouse captured");
            }
        }
    } else {
        tracing::warn!("native mouse: the map's functions are not the expected code: the map keeps the mouse captured");
    }
    install_auto_center(base);
    tracing::info!(
        sensitivity = *SENS,
        invert_y = *INVERT_Y,
        "native mouse: look hook placed (F7 releases / takes the mouse)"
    );
}

/// The vehicle camera auto-center bypass (Darner's): the call to
/// `camFollowAutoCenter::Update` goes through our pre-thunk (state taken
/// before, the bypass decided) and `call_after` (the hold applied after).
fn install_auto_center(base: usize) {
    let site = base + AUTO_CENTER_CALL_SITE;
    // SAFETY: inside the mapped image (build 1.0.2.1); reads only.
    let found: [u8; 5] = unsafe { std::ptr::read_unaligned(site as *const [u8; 5]) };
    if found != AUTO_CENTER_CALL {
        tracing::warn!(found = ?found, "native mouse: auto-center call at title+{AUTO_CENTER_CALL_SITE:#x} is not the expected code: not hooked");
        return;
    }
    // SAFETY: `site` is `call camFollowAutoCenter::Update` (bytes checked),
    // which returns to its caller; no title code runs yet.
    if let Err(e) = unsafe { larp_loader::call_after(site, &AUTO_CENTER_CALL, auto_center_after, 0) } {
        tracing::warn!("native mouse: auto-center call not hooked ({e})");
        return;
    }
    // The call now names `call_after`'s stub: aim it at our pre-thunk,
    // which jumps on to that stub with every register as the title set it.
    // SAFETY: as above; the 5 bytes are the ones `call_after` just wrote.
    let now: [u8; 5] = unsafe { std::ptr::read_unaligned(site as *const [u8; 5]) };
    let stub = (site + 5).wrapping_add_signed(i32::from_le_bytes([now[1], now[2], now[3], now[4]]) as isize);
    LARP_AC_AFTER_STUB.store(stub, Ordering::SeqCst);
    // SAFETY: `site` is a direct call (`now`), the thunk lives as long as the process.
    match unsafe { larp_loader::call_site(site, &now, larp_ac_pre_thunk as *const () as usize) } {
        Ok(()) => {
            AUTO_CENTER_HOOKED.store(true, Ordering::Release);
            tracing::info!(
                disabled = AUTO_CENTER_DISABLED.load(Ordering::Relaxed),
                "native mouse: vehicle camera auto-center hook placed (F8 toggles)"
            );
        }
        Err(e) => tracing::warn!("native mouse: auto-center pre-thunk not placed ({e}); call_after alone stays (no bypass)"),
    }
}

unsafe extern "C" {
    fn larp_ac_pre_thunk();
}

// Entered by the title's `call` (return address at [rsp]); keeps the
// argument registers, calls `auto_center_before(rcx, rdx)` and jumps to
// `call_after`'s stub with rsp as it came (that stub reads [rsp]).
std::arch::global_asm!(
    "
    .globl larp_ac_pre_thunk
    .def larp_ac_pre_thunk; .scl 2; .type 32; .endef
larp_ac_pre_thunk:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x68
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    mov [rsp + 0x60], r10
    call {before}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    mov r10, [rsp + 0x60]
    add rsp, 0x68
    pop r9
    pop r8
    pop rdx
    pop rcx
    jmp qword ptr [rip + {stub}]
    ",
    before = sym auto_center_before,
    stub = sym LARP_AC_AFTER_STUB,
);

/// Before `camFollowAutoCenter::Update(ac = rcx, flag = rdx)`: the current
/// heading / pitch it follows, when the bypass applies (on, flag 0, in a
/// vehicle). Always pushes one entry ([`auto_center_after`] pops it).
extern "C" fn auto_center_before(rcx: u64, rdx: u64) {
    let entry = std::panic::catch_unwind(|| auto_center_state(rcx, rdx)).ok().flatten();
    AUTO_CENTER_CALLS.with_borrow_mut(|c| c.push(entry));
}

fn auto_center_state(ac: u64, flag: u64) -> Option<(u64, f32, f32)> {
    if !AUTO_CENTER_DISABLED.load(Ordering::Relaxed) || (flag & 0xff) != 0 || !ptr_ok(ac) {
        return None;
    }
    if vehicle_seat() == VehicleSeat::None {
        return None;
    }
    // SAFETY: `ac + 0xd8` / `ac + 0xe0` hold pointers to the current heading
    // and pitch floats (Darner's layout of `camFollowAutoCenter`, 1.0.2.1).
    let (h, p) = unsafe {
        let h_ptr = ((ac + 0xd8) as *const u64).read_unaligned();
        let p_ptr = ((ac + 0xe0) as *const u64).read_unaligned();
        if !ptr_ok(h_ptr) || !ptr_ok(p_ptr) {
            return None;
        }
        ((h_ptr as *const f32).read_unaligned(), (p_ptr as *const f32).read_unaligned())
    };
    (h.is_finite() && p.is_finite()).then_some((ac, h, p))
}

/// After `camFollowAutoCenter::Update`: when bypassed, its outputs held at
/// the heading / pitch it had and its springs at rest.
fn auto_center_after(_rcx: usize, _: usize) {
    let Some(Some((ac, h, p))) = AUTO_CENTER_CALLS.with_borrow_mut(|c| c.pop()) else {
        return;
    };
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: `ac` was checked in `auto_center_before` for this call.
        unsafe { apply_auto_center_hold(ac, h, p) };
    });
}

unsafe fn reset_spring(spring: *mut u8, val: f32) {
    // `camDampedSpring::Reset`: `+0x00 = val`, `+0x04 = 0` (velocity),
    // `+0x10 = val`, `+0x18 = 1.0`.
    // SAFETY: the caller's: a 0x1c-byte damped spring.
    unsafe {
        spring.cast::<f32>().write_unaligned(val);
        spring.add(0x04).cast::<f32>().write_unaligned(0.0);
        spring.add(0x10).cast::<f32>().write_unaligned(val);
        spring.add(0x18).cast::<f32>().write_unaligned(1.0);
    }
}

unsafe fn apply_auto_center_hold(ac: u64, cur_h: f32, cur_p: f32) {
    if !ptr_ok(ac) {
        return;
    }
    let out = [cur_h, cur_p, 0.0f32, 0.0f32];
    // SAFETY: `ac` is a live `camFollowAutoCenter` (layout of `Update`
    // 0x140b69900 and `Reset` 0x140b6a610, per Darner).
    unsafe {
        let out_ptr = ((ac + 0xe8) as *const u64).read_unaligned();
        if ptr_ok(out_ptr) {
            (out_ptr as *mut [f32; 4]).write_unaligned(out);
        }
        let a = ac as *mut u8;
        a.add(0xf0).cast::<[f32; 4]>().write_unaligned(out);
        reset_spring(a.add(0x48), 0.0);
        reset_spring(a.add(0x64), 0.0);
        reset_spring(a.add(0x80), cur_h);
        reset_spring(a.add(0x9c), cur_p);
        a.add(0x178).cast::<f32>().write_unaligned(0.0);
    }
}

/// Vehicle camera auto-center bypassed now.
pub fn vehicle_auto_center_disabled() -> bool {
    AUTO_CENTER_DISABLED.load(Ordering::Relaxed)
}

/// F8: flips the bypass; returns the new `disabled` state.
pub fn toggle_vehicle_auto_center() -> bool {
    let disabled = !AUTO_CENTER_DISABLED.fetch_xor(true, Ordering::SeqCst);
    tracing::info!(auto_center_disabled = disabled, "native mouse: vehicle camera auto-center toggled (F8)");
    disabled
}

/// After `look_pull(block)`: the mouse's counts into the block's angles.
fn look_returned(block: usize, _: usize) {
    let base = BASE.load(Ordering::Relaxed);
    if base == 0 || !ptr_ok(block as u64) {
        return;
    }
    if is_radial_wheel_active() {
        WHEEL_WAS_OPEN.store(true, Ordering::Relaxed);
        return;
    }
    // The wheel just closed: the counts gathered while it was open (all of
    // them when no `wheel_stick` drained them, a host pad in use) are the
    // wheel's, not the camera's (Darner's `take_mouse_delta_at` resets too).
    if WHEEL_WAS_OPEN.swap(false, Ordering::Relaxed) {
        RAW_DX.store(0, Ordering::Relaxed);
        RAW_DY.store(0, Ordering::Relaxed);
        *lock(&BLEND_LATCH) = (0, 0, 0, 0);
        return;
    }
    let (dx, dy) = take_delta(block);
    if dx == 0 && dy == 0 {
        return;
    }
    let sens = *SENS;
    // SAFETY: `block` is the live `LookInputBlock` the function just
    // filled (`+0x00..+0x98`); `ENGINE_TIME_MS` lies in the image's `.data`.
    unsafe {
        let b = block as *mut u8;
        let scale = |v: f32| if v.is_finite() && (0.02..=2.0).contains(&v) { v } else { 1.0 };
        let sx = scale(b.add(0x30).cast::<f32>().read_unaligned());
        let sy = scale(b.add(0x34).cast::<f32>().read_unaligned());
        // Z up: the mouse to the right turns clockwise (heading down), the
        // mouse up (dy < 0) raises the pitch.
        let dh = -(dx as f32) * sens * sx;
        let dp = if *INVERT_Y { dy as f32 } else { -(dy as f32) } * sens * sy;
        let heading = b.cast::<f32>();
        let pitch = b.add(0x04).cast::<f32>();
        let h = heading.read_unaligned();
        let p = pitch.read_unaligned();
        heading.write_unaligned(if h.is_finite() { h + dh } else { dh });
        pitch.write_unaligned(if p.is_finite() { p + dp } else { dp });
        let now_ms = ((base + ENGINE_TIME_MS) as *const u32).read_unaligned();
        b.add(0x8c).cast::<f32>().write_unaligned(1.0);
        b.add(0x90).cast::<u32>().write_unaligned(now_ms);
        b.add(0x94).write(1);
    }
}

/// The counts since the last take; a second block read within 1.5 ms of
/// another gets the same counts (two cameras blending, one frame).
fn take_delta(block: usize) -> (i32, i32) {
    if !captured() {
        RAW_DX.store(0, Ordering::Relaxed);
        RAW_DY.store(0, Ordering::Relaxed);
        return (0, 0);
    }
    let now = now_us();
    let mut latch = lock(&BLEND_LATCH);
    let (last_block, last_us, last_dx, last_dy) = *latch;
    if last_block != 0 && block != last_block && now.saturating_sub(last_us) < 1_500 {
        return (last_dx, last_dy);
    }
    let dx = RAW_DX.swap(0, Ordering::AcqRel);
    let dy = RAW_DY.swap(0, Ordering::AcqRel);
    *latch = (block, now, dx, dy);
    (dx, dy)
}

/// After a map handler function (`which`) returned, its handler `rcx`.
fn map_returned(handler: usize, which: usize) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || handler == 0 {
        return;
    }
    if which == MAP_GONE {
        if LIVE_MAP_HANDLER.load(Ordering::Acquire) == handler {
            LIVE_MAP_HANDLER.store(0, Ordering::Release);
            LAST_MAP_UPDATE_US.store(0, Ordering::Release);
        }
        return;
    }
    // SAFETY: the handler the function just ran on, alive after an update
    // or a bind; its fields are read after its pointer and vtable checks.
    if unsafe { is_map_handler_bound(base, handler as u64) } {
        LIVE_MAP_HANDLER.store(handler, Ordering::Release);
        LAST_MAP_UPDATE_US.store(now_us(), Ordering::Release);
        if which == MAP_UPDATE {
            map_mouse(base, handler as u64);
        }
    } else if which == MAP_UPDATE && LIVE_MAP_HANDLER.load(Ordering::Relaxed) == handler {
        LIVE_MAP_HANDLER.store(0, Ordering::Release);
        LAST_MAP_UPDATE_US.store(0, Ordering::Release);
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image; `handler` may be any value.
unsafe fn is_map_handler_bound(base: usize, handler: u64) -> bool {
    if !ptr_ok(handler) {
        return false;
    }
    // SAFETY: a pointer-shaped handler: its vtable, its active byte
    // (`+0x3c`) and its input binding (`+0x48`).
    unsafe {
        (handler as *const u64).read_unaligned() == (base + MAP_INPUT_HANDLER_VTABLE) as u64
            && ((handler + 0x3c) as *const u8).read() != 0
            && ptr_ok(((handler + 0x48) as *const u64).read_unaligned())
    }
}

/// # Safety
/// `holder` may be any value.
unsafe fn widget_from_holder(holder: u64) -> Option<u64> {
    if !ptr_ok(holder) {
        return None;
    }
    // SAFETY: a pointer-shaped widget holder; the widget at `+0x10`.
    let w = unsafe { ((holder + 0x10) as *const u64).read_unaligned() };
    ptr_ok(w).then_some(w)
}

/// # Safety
/// `w` may be any value.
unsafe fn is_widget_visible(w: u64) -> bool {
    if !ptr_ok(w) {
        return false;
    }
    // SAFETY: a pointer-shaped `fwuiWidget`: vtable, flags, visibility bytes.
    unsafe {
        ptr_ok((w as *const u64).read_unaligned())
            && ((w + 0x148) as *const u32).read_unaligned() & 0x400 == 0
            && ((w + 0x153) as *const u8).read() == 1
            && ((w + 0x155) as *const u8).read() == 1
    }
}

/// The title's world map is open and updating.
pub fn is_map_active() -> bool {
    let base = BASE.load(Ordering::Acquire);
    let handler = LIVE_MAP_HANDLER.load(Ordering::Acquire) as u64;
    let last = LAST_MAP_UPDATE_US.load(Ordering::Acquire);
    if base == 0 || handler == 0 || last == 0 || now_us().saturating_sub(last) > MAP_UPDATE_STALE_US {
        return false;
    }
    // SAFETY: the 1.0.2.1 image; the handler is checked before its map
    // camera widget (`+0x30`) is, and that before its viewport (`+0x1c0`).
    unsafe {
        if !is_map_handler_bound(base, handler) {
            return false;
        }
        let Some(cam) = widget_from_holder(((handler + 0x30) as *const u64).read_unaligned()) else {
            return false;
        };
        is_widget_visible(cam) && ptr_ok(((cam + 0x1c0) as *const u64).read_unaligned())
    }
}

/// Whether the HUD component `hash` is shown, in the HUD manager's sorted
/// table (`entries`, `count` entries of 16 bytes).
///
/// # Safety
/// `base` is the 1.0.2.1 image; `entries` points to such a table.
unsafe fn hud_comp_visible(base: usize, entries: u64, count: usize, hash: u32) -> bool {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + (mid * 16) as u64;
        // SAFETY: inside the table, by contract; the component is checked
        // pointer-shaped and of the standard state vtable before its fields.
        unsafe {
            let entry_hash = (entry as *const u32).read_unaligned();
            match entry_hash.cmp(&hash) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let comp = ((entry + 8) as *const u64).read_unaligned();
                    if !ptr_ok(comp) {
                        return false;
                    }
                    let vtbl = (comp as *const u64).read_unaligned();
                    if !ptr_ok(vtbl) || ((vtbl + 0x28) as *const u64).read_unaligned() != (base + HUD_STD_STATE_VFN) as u64 {
                        return false;
                    }
                    if ((comp + 0x3a) as *const u8).read() != 2 || ((comp + 0x38) as *const u16).read_unaligned() != 0 {
                        return false;
                    }
                    let vis = ((comp + 0x34) as *const u32).read_unaligned();
                    return (vis & 2) != 0 || (vis & 1) == 0;
                }
            }
        }
    }
    false
}

/// The HUD manager's component table, if it looks sound.
///
/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn hud_table(base: usize) -> Option<(u64, usize)> {
    // SAFETY: a `.data` global of the image, then the manager it names.
    unsafe {
        let mgr = ((base + UI_HUD_MGR) as *const u64).read_unaligned();
        if !ptr_ok(mgr) {
            return None;
        }
        let entries = ((mgr + 0x20) as *const u64).read_unaligned();
        let count = ((mgr + 0x28) as *const u16).read_unaligned() as usize;
        ((1..=4096).contains(&count) && ptr_ok(entries)).then_some((entries, count))
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn flag(base: usize, rva: usize) -> bool {
    // SAFETY: a byte of the image's `.data`.
    unsafe { ((base + rva) as *const u8).read() != 0 }
}

/// The title shows its weapon / equipment / radio wheel (and no menu).
pub fn is_radial_wheel_active() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || is_map_active() {
        return false;
    }
    // SAFETY: the 1.0.2.1 image's `.data` globals and the HUD table.
    unsafe {
        if flag(base, UI_FRONTEND_ACTIVE)
            || flag(base, USER_PAUSE)
            || flag(base, MENU_PAUSE)
            || flag(base, SYS_PAUSE)
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
        {
            return false;
        }
        let Some((entries, count)) = hud_table(base) else {
            return false;
        };
        !hud_comp_visible(base, entries, count, HUD_PAUSE_MENU)
            && !hud_comp_visible(base, entries, count, HUD_SHOP_MENU)
            && hud_comp_visible(base, entries, count, HUD_QUICK_SELECT)
    }
}

/// The title is on a menu, paused, on its map, or has no local player
/// yet (its start, its loading): the mouse is not the camera's.
pub fn is_menu_or_paused() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return false;
    }
    if is_map_active() {
        return true;
    }
    // SAFETY: the 1.0.2.1 image's `.data` globals, the HUD table and the
    // modal manager (pointer-checked).
    unsafe {
        if flag(base, UI_FRONTEND_ACTIVE)
            || flag(base, USER_PAUSE)
            || flag(base, MENU_PAUSE)
            || flag(base, SYS_PAUSE)
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
        {
            return true;
        }
        if let Some((entries, count)) = hud_table(base) {
            if hud_comp_visible(base, entries, count, HUD_PAUSE_MENU) || hud_comp_visible(base, entries, count, HUD_SHOP_MENU) {
                return true;
            }
            if hud_comp_visible(base, entries, count, HUD_QUICK_SELECT) {
                return false;
            }
        }
        if ((base + EXTRA_PAUSE) as *const u32).read_unaligned() != 0 {
            return true;
        }
        let modal = ((base + UI_MODAL_MGR) as *const u64).read_unaligned();
        ptr_ok(modal) && ((modal + 0x14) as *const u32).read_unaligned() != 0
    }
}

/// Whether the mouse is to be the game's: not on a menu of the title's or
/// the layer's, nor while the layer holds the input (pipelines).
fn in_menu() -> bool {
    LAYER_MENU.load(Ordering::Relaxed) || larp_gpu::pipeline::holding_input() || is_menu_or_paused()
}

/// The layer's menu takes (or no longer takes) the input.
pub fn set_layer_menu(open: bool) {
    LAYER_MENU.store(open, Ordering::Relaxed);
}

/// The poll's share (every 8 ms, `gameinput`): F7, and the capture as the
/// title's state wants it. `focused`: one of our windows has the keyboard.
pub fn poll(focused: bool) {
    if !active() {
        return;
    }
    // SAFETY: plain query.
    let f7 = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(VK_F7) } < 0;
    if f7 && focused && !F7_HELD.swap(true, Ordering::Relaxed) {
        let want = !USER_WANT.fetch_xor(true, Ordering::SeqCst);
        tracing::info!(capture = want, "native mouse: F7");
    } else if !f7 {
        F7_HELD.store(false, Ordering::Relaxed);
    }
    if AUTO_CENTER_HOOKED.load(Ordering::Relaxed) {
        // SAFETY: plain query.
        let f8 = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(VK_F8) } < 0;
        if f8 && focused && !F8_HELD.swap(true, Ordering::Relaxed) {
            toggle_vehicle_auto_center();
        } else if !f8 {
            F8_HELD.store(false, Ordering::Relaxed);
        }
    }
    // SAFETY: plain query. A release the window did not see ends the swallow too.
    if unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) } >= 0 {
        SWALLOW_LMB.store(false, Ordering::Relaxed);
    }
    let want = USER_WANT.load(Ordering::Relaxed) && focused && !FOCUS_LOST.load(Ordering::Relaxed) && !in_menu();
    set_capture(want);
}

/// The right stick from the mouse while the title's radial wheel is open
/// (Darner's wheel stick: the mouse moves a point held in the unit disc;
/// past a dead zone it points the stick nearly all the way); at rest else.
pub fn wheel_stick() -> (f32, f32) {
    let mut wheel = lock(&WHEEL);
    if !captured() || !is_radial_wheel_active() {
        *wheel = None;
        return (0.0, 0.0);
    }
    let dx = RAW_DX.swap(0, Ordering::AcqRel);
    let dy = RAW_DY.swap(0, Ordering::AcqRel);
    let Some((mut cx, mut cy)) = *wheel else {
        *wheel = Some((0.0, 0.0));
        return (0.0, 0.0);
    };
    cx += dx as f32 * WHEEL_SENS;
    cy -= dy as f32 * WHEEL_SENS;
    let r = cx.hypot(cy);
    if r > 1.0 {
        cx /= r;
        cy /= r;
    }
    *wheel = Some((cx, cy));
    let r = cx.hypot(cy);
    if r < WHEEL_DEADZONE {
        return (0.0, 0.0);
    }
    let out = r.clamp(WHEEL_MIN_DEFLECTION, 1.0);
    (cx / r * out, cy / r * out)
}

/// Captures or releases the mouse (from any thread).
fn set_capture(capture: bool) {
    let hwnd = GAME_HWND.load(Ordering::Relaxed) as HWND;
    let capture = capture && !hwnd.is_null();
    if CAPTURED.swap(capture, Ordering::SeqCst) != capture {
        RAW_DX.store(0, Ordering::Relaxed);
        RAW_DY.store(0, Ordering::Relaxed);
        if !capture {
            SWALLOW_LMB.store(false, Ordering::Relaxed);
            *lock(&CLIPPED) = None;
            // SAFETY: lifts the cursor's confinement.
            unsafe { wm::ClipCursor(std::ptr::null()) };
        }
        tracing::info!(capture, "native mouse: capture");
        if !hwnd.is_null() {
            // SAFETY: asks the window's thread to set the cursor again
            // (hidden while captured, the arrow else).
            unsafe {
                wm::PostMessageW(hwnd, wm::WM_SETCURSOR, hwnd as usize, (wm::HTCLIENT as isize) | ((wm::WM_MOUSEMOVE as isize) << 16));
            }
        }
    }
    if capture {
        clip(hwnd);
    }
}

/// Confines the cursor to the window's client area (inset a pixel), again
/// only when that area moved.
fn clip(hwnd: HWND) {
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    let mut rect = RECT::default();
    // SAFETY: plain queries on our window and out-parameters of ours.
    let area = unsafe {
        if wm::GetClientRect(hwnd, &mut rect) == 0 {
            return;
        }
        let mut tl = POINT { x: rect.left, y: rect.top };
        let mut br = POINT { x: rect.right, y: rect.bottom };
        if ClientToScreen(hwnd, &mut tl) == 0 || ClientToScreen(hwnd, &mut br) == 0 {
            return;
        }
        if br.x - tl.x > 4 && br.y - tl.y > 4 {
            (tl.x + 1, tl.y + 1, br.x - 1, br.y - 1)
        } else {
            (tl.x, tl.y, br.x, br.y)
        }
    };
    let mut clipped = lock(&CLIPPED);
    if *clipped == Some(area) {
        return;
    }
    let r = RECT { left: area.0, top: area.1, right: area.2, bottom: area.3 };
    // SAFETY: a screen rectangle of ours.
    if unsafe { wm::ClipCursor(&r) } != 0 {
        *clipped = Some(area);
    }
}

/// A top-level title window was made (`lifecycle`): the raw mouse is
/// sent to it, the capture confines the cursor to it.
pub fn window_created(hwnd: HWND) {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_INPUTSINK, RegisterRawInputDevices};
    // SAFETY: plain query.
    if !active() || hwnd.is_null() || !unsafe { wm::GetParent(hwnd) }.is_null() || GAME_HWND.load(Ordering::Relaxed) != 0 {
        return;
    }
    GAME_HWND.store(hwnd as usize, Ordering::Relaxed);
    // The mouse (generic desktop page, usage 2), also when Wine does not
    // see the window as the foreground one: counts are kept only while captured.
    let device = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
    // SAFETY: one device, sized; a window this thread just made.
    if unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
        tracing::warn!(error = %std::io::Error::last_os_error(), "native mouse: raw input not registered");
    }
}

/// The window procedure's share (`lifecycle`): `Some` to answer the
/// message ourselves, `None` to pass it on to the title.
pub fn window_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if !active() || hwnd as usize != GAME_HWND.load(Ordering::Relaxed) {
        return None;
    }
    match message {
        wm::WM_MOUSEWHEEL => {
            crate::bindings::wheel_notch((wparam >> 16) as u16 as i16);
            None
        }
        wm::WM_INPUT => {
            if captured() {
                raw_input(lparam);
            }
            None
        }
        wm::WM_SETCURSOR if (lparam & 0xffff) as u32 == wm::HTCLIENT => {
            // SAFETY: the window's thread; a system cursor.
            unsafe {
                if captured() {
                    wm::SetCursor(std::ptr::null_mut());
                } else {
                    wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW));
                }
            }
            Some(1)
        }
        wm::WM_LBUTTONDOWN => {
            FOCUS_LOST.store(false, Ordering::Relaxed);
            USER_WANT.store(true, Ordering::SeqCst);
            if !captured() && !in_menu() {
                // The click takes the mouse; the title does not see it.
                SWALLOW_LMB.store(true, Ordering::Relaxed);
                set_capture(true);
                return Some(0);
            }
            None
        }
        wm::WM_MOUSEWHEEL if !captured() && is_map_active() && map_wheel_enabled() => {
            let delta = ((wparam >> 16) & 0xffff) as u16 as i16 as i32;
            MAP_WHEEL.fetch_add(delta, Ordering::Relaxed);
            Some(0)
        }
        wm::WM_LBUTTONUP => {
            SWALLOW_LMB.store(false, Ordering::Relaxed);
            None
        }
        wm::WM_SETFOCUS => {
            FOCUS_LOST.store(false, Ordering::Relaxed);
            None
        }
        wm::WM_KILLFOCUS => {
            FOCUS_LOST.store(true, Ordering::Relaxed);
            set_capture(false);
            None
        }
        wm::WM_NCDESTROY => {
            set_capture(false);
            GAME_HWND.store(0, Ordering::Relaxed);
            None
        }
        _ => {
            let _ = wparam;
            None
        }
    }
}

/// Adds a `WM_INPUT`'s mouse motion to the counts.
fn raw_input(lparam: LPARAM) {
    use windows_sys::Win32::UI::Input::{GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE};
    // Room for a mouse's `RAWINPUT` (48 bytes), 8-byte aligned.
    let mut buf = [0u64; 8];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: the message's handle, and room of ours of `size` bytes.
    let read = unsafe {
        GetRawInputData(lparam as HRAWINPUT, RID_INPUT, buf.as_mut_ptr().cast(), &mut size, size_of::<RAWINPUTHEADER>() as u32)
    };
    if read == u32::MAX || (read as usize) < size_of::<RAWINPUTHEADER>() + 24 {
        return;
    }
    // SAFETY: aligned, filled with a header and (checked below) a mouse.
    let raw = unsafe { &*(buf.as_ptr() as *const RAWINPUT) };
    if raw.header.dwType != RIM_TYPEMOUSE {
        return;
    }
    // SAFETY: a mouse's input, by its type.
    let mouse = unsafe { raw.data.mouse };
    // Absolute pointers (tablets, some remote sessions) give no counts.
    if mouse.usFlags & MOUSE_MOVE_ABSOLUTE == 0 {
        RAW_DX.fetch_add(mouse.lLastX, Ordering::Relaxed);
        RAW_DY.fetch_add(mouse.lLastY, Ordering::Relaxed);
    }
}

// The local player's seat, read from the title's entity / ECS state
// (Darner's `vehicle_seat`, every address of build 1.0.2.1).

const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
/// `CVehicleModelInfo` (`[veh + 0x20]`): `(u8 [+0x99] & 7) == 5` is a
/// vehicle's; `u32 [+0x1dc]` its type (1 plane, 5 heli, 6 blimp: aircraft).
const MODEL_TYPE_MASK: u8 = 0x07;
const MODEL_TYPE_VEHICLE: u8 = 5;
const VEH_MODEL_TYPE_OFF: u64 = 0x1dc;
const VEH_TYPE_AIRCRAFT_MASK: u32 = 0x62;
/// The peds' ECS component table: stride (u32), map (*u16), pools.
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
/// `CPed::ms_pPool`, and the entity pools' ped entry.
const PED_POOL: usize = 0x0abb_6918;
const ENTITY_POOL_PED: usize = 0x0abb_e7d8;
/// The per-entity-type ECS registry; `+0x77` the seat component's slot.
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;
const VEH_SEAT_COMP_SLOT_OFF: usize = 0x77;

/// The local player's seat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VehicleSeat {
    #[default]
    None,
    Driver,
    AircraftPilot,
    Passenger,
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// # Safety
/// `map` and `pools` may be any values.
unsafe fn ecs_slot_ptr(ent_idx: usize, stride: usize, map: u64, pools: u64, comp_id: usize) -> Option<u64> {
    if ent_idx == INVALID_HANDLE_IDX as usize || !(1..=512).contains(&stride) || comp_id >= stride || !ptr_ok_u16(map) || !ptr_ok(pools) {
        return None;
    }
    // SAFETY: pointer-shaped tables, the component below the stride.
    unsafe {
        let slot = (map as *const u16).add(ent_idx * stride + comp_id).read_unaligned();
        if slot == 0xffff {
            return None;
        }
        let pool_base = ((pools + (comp_id * 16) as u64) as *const u64).read_unaligned();
        let elem_size = ((pools + (comp_id * 16 + 8) as u64) as *const u64).read_unaligned();
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some(comp)
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn ped_ecs_comp(base: usize, ped_handle: u32, comp_id: usize) -> Option<u64> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    // SAFETY: `.data` globals of the image.
    unsafe {
        let stride = ((base + PED_COMP_STRIDE) as *const u32).read_unaligned() as usize;
        let map = ((base + PED_COMP_MAP) as *const u64).read_unaligned();
        let pools = ((base + PED_COMP_POOLS) as *const u64).read_unaligned();
        ecs_slot_ptr((ped_handle & INVALID_HANDLE_IDX) as usize, stride, map, pools, comp_id)
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn ped_from_pool_ref(base: usize, ped_ref: u32) -> Option<u64> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    // SAFETY: the ped pool (a `.data` global), its fields pointer-checked.
    unsafe {
        let mut pool = ((base + PED_POOL) as *const u64).read_unaligned();
        if !ptr_ok(pool) {
            pool = ((base + ENTITY_POOL_PED) as *const u64).read_unaligned();
        }
        if !ptr_ok(pool) {
            return None;
        }
        let storage = (pool as *const u64).read_unaligned();
        let elem_size = u64::from(((pool + 0x08) as *const u32).read_unaligned());
        let flags_ptr = ((pool + 0x28) as *const u64).read_unaligned();
        let occ_mask = ((pool + 0x30) as *const u32).read_unaligned();
        if !ptr_ok(storage) || !ptr_ok(flags_ptr) || occ_mask == 0 || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let flag = ((flags_ptr + u64::from(idx) * 4) as *const u32).read_unaligned();
        if (flag & occ_mask) != occ_mask || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
            return None;
        }
        let ped = storage.checked_add(u64::from(idx).checked_mul(elem_size)?)?;
        (ptr_ok(ped) && ((ped + 0x30) as *const u8).read() == ENTITY_TYPE_PED).then_some(ped)
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image; `local_player` may be any value.
unsafe fn vehicle_ped_is_in(base: usize, local_player: u64, ped_handle: u32) -> Option<u64> {
    if !ptr_ok(local_player) {
        return None;
    }
    // SAFETY: the player checked a ped, then its vehicle components.
    unsafe {
        if ((local_player + 0x30) as *const u8).read() != ENTITY_TYPE_PED {
            return None;
        }
        if let Some(comp) = ped_ecs_comp(base, ped_handle, PED_COMP_VEHICLE) {
            let flags = ((comp + 0x10) as *const u32).read_unaligned();
            let veh = ((comp + 0x898) as *const u64).read_unaligned();
            if flags & PED_IN_VEHICLE_BIT != 0 && ptr_ok(veh) && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE {
                return Some(veh);
            }
        }
        if let Some(comp) = ped_ecs_comp(base, ped_handle, PED_COMP_VEH_ALT)
            && ((comp + 0xdb2) as *const u8).read() & 1 != 0
        {
            let veh = ((comp + 0xda0) as *const u64).read_unaligned();
            if ptr_ok(veh) && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE {
                return Some(veh);
            }
        }
        None
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn veh_seat_comp(base: usize, veh_handle: u32) -> Option<u64> {
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return None;
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    if ent_idx == INVALID_HANDLE_IDX as usize {
        return None;
    }
    let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
    // SAFETY: the registry, in the image's `.data` (32 entries).
    unsafe {
        let reg = base + GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE;
        let stride = ((reg + 0x14) as *const u32).read_unaligned() as usize;
        let comp_slot = ((reg + VEH_SEAT_COMP_SLOT_OFF) as *const u8).read() as usize;
        if comp_slot == 0xff {
            return None;
        }
        let map = ((reg + 0x20) as *const u64).read_unaligned();
        let pools = ((reg + 0x30) as *const u64).read_unaligned();
        ecs_slot_ptr(ent_idx, stride, map, pools, comp_slot)
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image; `veh` a checked vehicle.
unsafe fn is_ped_driver_of_vehicle(base: usize, veh: u64, local_player: u64) -> bool {
    // SAFETY: the vehicle's seat manager (`seat_comp + 0x40`) and its driver's ped.
    unsafe {
        let veh_handle = ((veh + 0x9c) as *const u32).read_unaligned();
        let Some(seat_comp) = veh_seat_comp(base, veh_handle) else {
            return false;
        };
        let seat_mgr = seat_comp + 0x40;
        let driver_seat = (seat_mgr as *const u8).read() as usize;
        if driver_seat > 0x0f {
            return false;
        }
        let ped_ref = ((seat_mgr + 0x44 + (driver_seat * 4) as u64) as *const u32).read_unaligned();
        ped_from_pool_ref(base, ped_ref) == Some(local_player)
    }
}

/// # Safety
/// `veh` may be any value.
unsafe fn is_aircraft_vehicle(veh: u64) -> bool {
    let veh = veh & !0x0f;
    if !ptr_ok(veh) {
        return false;
    }
    // SAFETY: the vehicle's model info, pointer-checked.
    unsafe {
        let model_info = ((veh + 0x20) as *const u64).read_unaligned();
        if !ptr_ok(model_info) || ((model_info + 0x99) as *const u8).read() & MODEL_TYPE_MASK != MODEL_TYPE_VEHICLE {
            return false;
        }
        let veh_type = ((model_info + VEH_MODEL_TYPE_OFF) as *const u32).read_unaligned();
        veh_type <= 6 && (VEH_TYPE_AIRCRAFT_MASK >> veh_type) & 1 != 0
    }
}

/// The local player's seat: none on foot, on a menu or without the hook.
pub fn vehicle_seat() -> VehicleSeat {
    static LAST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let base = BASE.load(Ordering::Acquire);
    let seat = if base == 0 || is_menu_or_paused() {
        VehicleSeat::None
    } else {
        // SAFETY: the 1.0.2.1 image's local player, then its entity state.
        unsafe {
            let player = ((base + LOCAL_PLAYER) as *const u64).read_unaligned();
            if !ptr_ok(player) {
                VehicleSeat::None
            } else {
                let handle = ((player + 0x9c) as *const u32).read_unaligned();
                match vehicle_ped_is_in(base, player, handle) {
                    None => VehicleSeat::None,
                    Some(veh) if is_ped_driver_of_vehicle(base, veh, player) => {
                        if is_aircraft_vehicle(veh) { VehicleSeat::AircraftPilot } else { VehicleSeat::Driver }
                    }
                    Some(_) => VehicleSeat::Passenger,
                }
            }
        }
    };
    let code = seat as u8;
    if LAST.swap(code, Ordering::Relaxed) != code {
        tracing::info!(?seat, "native mouse: seat changed");
    }
    seat
}

// The map's mouse (Darner's `map_cam_returned`, reduced): after each
// update of the live map handler, the Windows cursor drives the map's
// cursor, a left-button drag pans the map, the wheel zooms about the cursor.

fn map_wheel_enabled() -> bool {
    MAP_ZOOM_OK.load(Ordering::Relaxed)
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct AlignedVec4([f32; 4]);

/// The cursor in the title window's client area: pixels and normalized
/// (0..1), or `None` outside it.
fn cursor_in_client() -> Option<((i32, i32), [f32; 2])> {
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    let hwnd = GAME_HWND.load(Ordering::Relaxed) as HWND;
    if hwnd.is_null() {
        return None;
    }
    let mut pt = POINT::default();
    let mut rect = RECT::default();
    // SAFETY: plain queries on our window and out-parameters of ours.
    unsafe {
        if wm::GetCursorPos(&mut pt) == 0 || ScreenToClient(hwnd, &mut pt) == 0 || wm::GetClientRect(hwnd, &mut rect) == 0 {
            return None;
        }
    }
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 || pt.x < 0 || pt.y < 0 || pt.x >= w || pt.y >= h {
        return None;
    }
    Some(((pt.x, pt.y), [pt.x as f32 / w as f32, pt.y as f32 / h as f32]))
}

/// Client-pixel drag into a world XY delta, rotated by `heading_deg` and
/// scaled inversely by the zoom (Darner's fallback without the raycast).
fn map_drag_world_delta(dx_px: i32, dy_px: i32, heading_deg: f32, zoom: f32, sens: f32, invert: bool) -> [f32; 2] {
    if dx_px == 0 && dy_px == 0 {
        return [0.0, 0.0];
    }
    let sign = if invert { -1.0 } else { 1.0 };
    let u = -(dx_px as f32) * sign;
    let v = (dy_px as f32) * sign;
    let zoom = if zoom.is_finite() && zoom > 0.05 { zoom } else { 1.0 };
    let scale = sens / zoom;
    let rad = if heading_deg.is_finite() { heading_deg.to_radians() } else { 0.0 };
    let (sin_h, cos_h) = rad.sin_cos();
    [(u * cos_h + v * sin_h) * scale, (v * cos_h - u * sin_h) * scale]
}

fn clamp_drag_ray_pair(prev: [f32; 2], cur: [f32; 2]) -> ([f32; 2], [f32; 2]) {
    let safe = |p: [f32; 2]| (0.02..=0.98).contains(&p[0]) && (0.12..=0.98).contains(&p[1]);
    if safe(prev) && safe(cur) {
        return (prev, cur);
    }
    let dnx = (cur[0] - prev[0]).clamp(-0.8, 0.8);
    let dny = (cur[1] - prev[1]).clamp(-0.7, 0.7);
    ([0.5 - 0.5 * dnx, 0.5 - 0.5 * dny], [0.5 + 0.5 * dnx, 0.5 + 0.5 * dny])
}

/// # Safety
/// `base` the 1.0.2.1 image; `map_cam` a live, checked `MapCam`.
unsafe fn raycast_drag(base: usize, map_cam: u64, prev: [f32; 2], cur: [f32; 2], sens: f32, invert: bool) -> Option<[f32; 2]> {
    if !MAP_RAYCAST_OK.load(Ordering::Relaxed) || prev == cur {
        return None;
    }
    // SAFETY: by contract; `MAP_SCREEN_NORM_TO_WORLD`'s bytes matched at install.
    unsafe {
        let vp = ((map_cam + 0x1c0) as *const u64).read_unaligned();
        if !ptr_ok(vp) {
            return None;
        }
        let z = ((map_cam + 0x308) as *const f32).read_unaligned();
        if !z.is_finite() {
            return None;
        }
        type NormToWorld = unsafe extern "C" fn(u64, *const [f32; 4], f32, *mut [f32; 4]) -> u8;
        let to_world: NormToWorld = std::mem::transmute(base + MAP_SCREEN_NORM_TO_WORLD);
        let (p, c) = clamp_drag_ray_pair(prev, cur);
        let a = AlignedVec4([p[0], p[1], 0.0, 0.0]);
        let b = AlignedVec4([c[0], c[1], 0.0, 0.0]);
        let mut wa = AlignedVec4([f32::NAN; 4]);
        let mut wb = AlignedVec4([f32::NAN; 4]);
        if to_world(vp, &a.0, z, &mut wa.0) == 0 || to_world(vp, &b.0, z, &mut wb.0) == 0 {
            return None;
        }
        let mul = (sens / 2.5) * if invert { -1.0 } else { 1.0 };
        let dx = (wa.0[0] - wb.0[0]) * mul;
        let dy = (wa.0[1] - wb.0[1]) * mul;
        (dx.is_finite() && dy.is_finite() && (dx != 0.0 || dy != 0.0) && dx.hypot(dy) <= 8_000.0).then_some([dx, dy])
    }
}

/// # Safety
/// `base` the 1.0.2.1 image with `MAP_HELPERS_OK`; `handler` live, checked.
unsafe fn ensure_map_cursor_ready(base: usize, handler: u64) {
    // SAFETY: by contract; initializes the cursor only when inactive (`+0x159`).
    unsafe {
        if ((handler + 0x159) as *const u8).read() == 0 {
            let init: unsafe extern "C" fn(u64) = std::mem::transmute(base + MAP_INIT_CURSOR);
            let set_active: unsafe extern "C" fn(u64, u8) = std::mem::transmute(base + MAP_SET_CURSOR_ACTIVE);
            init(handler);
            set_active(handler, 1);
        }
    }
}

/// # Safety
/// As [`ensure_map_cursor_ready`]; `map_cam` live, checked.
unsafe fn after_pan_or_zoom(base: usize, handler: u64, map_cam: u64) {
    // SAFETY: by contract; `MAP_MGR` is pointer-checked before use.
    unsafe {
        ((map_cam + 0x48b) as *mut u8).write(2);
        let on_drag_post: unsafe extern "C" fn(u64) = std::mem::transmute(base + MAP_ON_DRAG_POST);
        on_drag_post(map_cam);
        let mgr = ((base + MAP_MGR) as *const u64).read_unaligned();
        if ptr_ok(mgr) {
            let reset_idle: unsafe extern "C" fn(u64) = std::mem::transmute(base + MAP_MGR_RESET_IDLE);
            reset_idle(mgr);
        }
        let mark_panned: unsafe extern "C" fn(u64, u8) = std::mem::transmute(base + MAP_MARK_PANNED);
        mark_panned(handler, 1);
    }
}

/// # Safety
/// `map_cam` live, checked.
unsafe fn cancel_map_pan_lerp(map_cam: u64) {
    // SAFETY: by contract.
    unsafe {
        if ((map_cam + 0x350) as *const u32).read_unaligned() != 0 {
            ((map_cam + 0x350) as *mut u32).write_unaligned(0);
            ((map_cam + 0x478) as *mut u32).write_unaligned(0);
        }
    }
}

/// After an update of the bound map `handler` (title thread).
fn map_mouse(base: usize, handler: u64) {
    let helpers = MAP_HELPERS_OK.load(Ordering::Relaxed);
    if captured() || !helpers || !is_map_active() {
        *lock(&MAP_DRAG_PREV) = None;
        MAP_WHEEL.store(0, Ordering::Relaxed);
        return;
    }
    // SAFETY: the handler was checked bound; its camera widget is
    // pointer-checked and 16-aligned as Darner requires.
    let Some(cam) = (unsafe { widget_from_holder(((handler + 0x30) as *const u64).read_unaligned()) }) else {
        return;
    };
    if cam & 0x0f != 0 {
        return;
    }
    // The opening transition: hold the inputs.
    // SAFETY: a live `MapCam`.
    if unsafe { ((cam + 0x450) as *const u32).read_unaligned() } != 0 {
        return;
    }
    let cursor = cursor_in_client();
    // SAFETY: plain query.
    let lmb = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) } < 0;
    let drag = {
        let mut prev = lock(&MAP_DRAG_PREV);
        let step = match (lmb, cursor, *prev) {
            (true, Some((px, norm)), Some((ppx, pnorm))) if px != ppx => Some((px.0 - ppx.0, px.1 - ppx.1, pnorm, norm)),
            _ => None,
        };
        *prev = if lmb { cursor } else { None };
        step
    };
    let wheel = MAP_WHEEL.swap(0, Ordering::Relaxed);
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: handler and cam checked this frame; every helper's bytes
        // matched at install (`MAP_*_OK`).
        unsafe {
            if let Some((_, norm)) = cursor {
                ensure_map_cursor_ready(base, handler);
                // Keeps the camera from snapping to a hovered blip (Darner).
                ((cam + 0x48b) as *mut u8).write(2);
                let set_norm: unsafe extern "C" fn(u64, *const [f32; 2]) = std::mem::transmute(base + MAP_SET_CURSOR_NORM);
                let set_active: unsafe extern "C" fn(u64, u8) = std::mem::transmute(base + MAP_SET_CURSOR_ACTIVE);
                set_norm(handler, &norm);
                set_active(handler, 1);
            }
            if let Some((dx, dy, pnorm, norm)) = drag
                && MAP_DRAG_OK.load(Ordering::Relaxed)
            {
                cancel_map_pan_lerp(cam);
                let (sens, invert) = (*MAP_DRAG_SENS, *MAP_DRAG_INVERT);
                let delta = raycast_drag(base, cam, pnorm, norm, sens, invert).unwrap_or_else(|| {
                    let heading = ((cam + 0x238) as *const f32).read_unaligned();
                    let zoom = ((cam + 0x314) as *const f32).read_unaligned();
                    map_drag_world_delta(dx, dy, heading, zoom, sens, invert)
                });
                if delta[0].is_finite() && delta[1].is_finite() && (delta[0] != 0.0 || delta[1] != 0.0) {
                    let d = AlignedVec4([delta[0], delta[1], 0.0, 0.0]);
                    let add: unsafe extern "C" fn(u64, *const [f32; 4]) -> u8 = std::mem::transmute(base + MAP_ADD_TARGET_DELTA);
                    let _ = add(cam, &d.0);
                    after_pan_or_zoom(base, handler, cam);
                    if !LOGGED_MAP_DRAG.swap(true, Ordering::Relaxed) {
                        tracing::info!(dx, dy, wx = delta[0], wy = delta[1], "native mouse: map drag applied");
                    }
                }
            }
            if wheel != 0 && MAP_ZOOM_OK.load(Ordering::Relaxed) {
                cancel_map_pan_lerp(cam);
                if ((cam + 0x3cc) as *const u8).read() != 0 {
                    // Interior view: wheel back leaves it, unless locked.
                    let mgr = ((base + MAP_MGR) as *const u64).read_unaligned();
                    let locked = ptr_ok(mgr) && ((mgr + 0x486) as *const u8).read() != 0;
                    if wheel < 0 && !locked {
                        let set_interior: unsafe extern "C" fn(u64, u8, u8) = std::mem::transmute(base + MAP_SET_INTERIOR_MODE);
                        let set_active: unsafe extern "C" fn(u64, u8) = std::mem::transmute(base + MAP_SET_CURSOR_ACTIVE);
                        set_interior(cam, 0, 1);
                        set_active(handler, 1);
                        after_pan_or_zoom(base, handler, cam);
                    }
                } else {
                    let steps = (wheel as f32 / 120.0).clamp(-12.0, 12.0);
                    let factor = 1.24_f32.powf(steps);
                    let [nx, ny] = cursor.map_or([0.5, 0.5], |c| c.1);
                    let pivot = AlignedVec4([nx, ny, 0.0, 0.0]);
                    let zoom_step: unsafe extern "C" fn(u64, f32, *const [f32; 4]) -> u8 = std::mem::transmute(base + MAP_ZOOM_STEP_PIVOT);
                    let _ = zoom_step(cam, factor, &pivot.0);
                    after_pan_or_zoom(base, handler, cam);
                    if !LOGGED_MAP_ZOOM.swap(true, Ordering::Relaxed) {
                        tracing::info!(wheel, factor, nx, ny, "native mouse: map wheel zoom applied");
                    }
                }
            }
        }
    });
}
