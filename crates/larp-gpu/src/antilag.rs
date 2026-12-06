// The calls to AMD's driver below are a port of `ffx_antilag2_dx12.h`, the
// Anti-Lag 2.0 SDK (GPUOpen-LibrariesAndSDKs/AntiLag2-SDK), whose notice
// goes with them:
//
// This file is part of the Anti-Lag 2.0 SDK.
//
// Copyright (c) 2024 Advanced Micro Devices, Inc. All rights reserved.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

//! AMD Anti-Lag 2 (`LARP_ANTILAG=1`; without it nothing here talks to the
//! driver): AMD's driver holds the title's update thread at the start of a
//! game tick until the card can take the frame that tick makes, so the
//! frame's input is read as late as it can be. It is what Reflex
//! ([`crate::reflex`]) is on NVIDIA's cards, with no markers: the SDK is one
//! header that talks to the AMD driver's own D3D12 extension
//! (`amdxc64.dll`, which the driver loads into every D3D12 process on a
//! Radeon), so there is no library to ship.
//!
//! The SDK's calls, and where the layer makes them:
//!
//! - **Update** ([`tick_begin`]): "just before the input to the game is
//!   polled", once a frame. That is where Reflex sleeps: the start of the
//!   title's in-game tick (`larp_game::hooks::Hooks::ingame_tick`), on its
//!   update thread, whose job graph reads the pads. The submit thread's
//!   origin event ([`crate::frame`]) comes after the tick that read them, so
//!   a delay there would hold a frame already made. The loading screen does
//!   not come through the tick, and is not held.
//! - **End of rendering** ([`end_of_frame`]): with frame generation, once
//!   the frame's work is executed and before its present. At the title's
//!   present the submit thread has executed the frame's lists; the mark
//!   stands in [`crate::dlssfg::present`] where the title's frame is handed
//!   over, after what still waited of the frame before was shown.
//! - **Real or generated** ([`frame_type`]): with frame generation, right
//!   before each `Present`: the pictures [`crate::dlssfg`] shows (generated
//!   ones, and the title's own kept for after them), and the title's frames
//!   the host presents the plain way while frame generation is on (one with
//!   no inputs, or read back at once).
//!
//! It is not made (said once in the log, and the title runs as without it)
//! under Wine, where vkd3d-proton stands in for the driver and there is no
//! `amdxc64.dll`, and where the driver has no such interface (another
//! vendor's card, a Radeon older than the RX 5000 series or a driver older
//! than Adrenalin 24.7.1). While Reflex has the driver's low latency mode on
//! (two delays of one frame would hold it twice; Streamline's frame
//! generation keeps Reflex on), ticks go without the delay, and the
//! interface is not made yet: it is made at the first tick with Reflex off,
//! so Reflex on at the start and turned off later (from the layer's menu)
//! still gets Anti-Lag 2. Reflex coming on later has its ticks go without
//! the delay while it is on.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::core::{GUID, Interface};

/// `IAmdExtAntiLagApi`.
const IID_ANTILAG_API: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);

const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const E_POINTER: i32 = 0x8000_4003_u32 as i32;

/// `APIData_v1`: the state (mode 1 on, 2 off; a frame-rate limit, 0 none).
#[repr(C)]
struct ApiV1 {
    size: u32,
    version: u32,
    mode: u32,
    control: *const u8,
    control_len: u32,
    max_fps: u32,
}

/// `APIData_v2`: frame generation's signals.
#[repr(C)]
struct ApiV2 {
    size: u32,
    version: u32,
    flags: u32,
    frame_index: u64,
    reserved: [u64; 19],
}

const _: () = assert!(size_of::<ApiV1>() == 32 && size_of::<ApiV2>() == 176);

/// `APIData_v2::Flags`, MSVC's bit fields from the lowest bit: two unused,
/// `signalFgFrameType`, `isInterpolatedFrame`, `signalGetUserInputIdx`,
/// `signalEndOfFrameIdx`.
const SIGNAL_FG_FRAME_TYPE: u32 = 1 << 2;
const IS_INTERPOLATED_FRAME: u32 = 1 << 3;
const SIGNAL_END_OF_FRAME: u32 = 1 << 5;

/// `MarkEndOfFrameRendering`'s flags.
const fn end_of_frame_flags() -> u32 {
    SIGNAL_END_OF_FRAME
}

/// `SetFrameGenFrameType`'s flags.
const fn frame_type_flags(interpolated: bool) -> u32 {
    SIGNAL_FG_FRAME_TYPE | if interpolated { IS_INTERPOLATED_FRAME } else { 0 }
}

/// `IAmdExtAntiLagApi`'s table: `IUnknown`'s, then `UpdateAntiLagState`.
#[repr(C)]
struct VTable {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    update: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
}

/// Why the driver gave no Anti-Lag 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unsupported {
    /// `amdxc64.dll` is not loaded: the card's driver is not AMD's.
    NoDriverExtension,
    /// It has no `AmdExtD3DCreateInterface`.
    NoEntryPoint,
    /// The driver gave no Anti-Lag interface, with this result.
    NoInterface(i32),
    /// The interface refused a state, with this result.
    Refused(i32),
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unsupported::NoDriverExtension => write!(f, "amdxc64.dll is not loaded: the card's driver is not AMD's"),
            Unsupported::NoEntryPoint => write!(f, "amdxc64.dll has no AmdExtD3DCreateInterface"),
            Unsupported::NoInterface(hr) => write!(
                f,
                "the driver has no Anti-Lag 2 interface ({hr:#x}; it needs a Radeon RX 5000 or newer and Adrenalin 24.7.1 or newer)"
            ),
            Unsupported::Refused(hr) => write!(f, "the driver refused Anti-Lag 2's state ({hr:#x})"),
        }
    }
}

/// The driver's Anti-Lag 2 interface (`IAmdExtAntiLagApi`), the SDK's
/// `Context`.
struct Driver {
    api: *mut c_void,
}

// SAFETY: the SDK itself calls the interface from the game's threads and
// FidelityFX's presenter thread; each call is one structure passed by value.
unsafe impl Send for Driver {}
// SAFETY: as above.
unsafe impl Sync for Driver {}

impl Driver {
    /// `Initialize`: the interface for `device`, its state set to off.
    fn new(device: &ID3D12Device) -> Result<Driver, Unsupported> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        type Create = unsafe extern "C" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
        // SAFETY: lookups of a loaded module (not loaded by us: the driver
        // loads it) and of its export by a terminated name.
        let create = unsafe {
            let module = GetModuleHandleA(c"amdxc64.dll".as_ptr().cast());
            if module.is_null() {
                return Err(Unsupported::NoDriverExtension);
            }
            let Some(f) = GetProcAddress(module, c"AmdExtD3DCreateInterface".as_ptr().cast()) else {
                return Err(Unsupported::NoEntryPoint);
            };
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(f)
        };
        let mut api: *mut c_void = std::ptr::null_mut();
        // SAFETY: the export's signature (the SDK's
        // `PFNAmdExtD3DCreateInterface`), a live device and an out pointer.
        let hr = unsafe { create(device.as_raw(), &IID_ANTILAG_API, &mut api) };
        if hr != S_OK || api.is_null() {
            return Err(Unsupported::NoInterface(if hr == S_OK { E_POINTER } else { hr }));
        }
        let driver = Driver { api };
        match driver.set_state(false, 0) {
            S_OK => Ok(driver),
            hr => Err(Unsupported::Refused(hr)),
        }
    }

    /// `UpdateAntiLagState(data)`.
    ///
    /// # Safety
    /// `data` is null, an [`ApiV1`] or an [`ApiV2`].
    unsafe fn update(&self, data: *mut c_void) -> i32 {
        // SAFETY: a live COM interface, whose first word is its table.
        unsafe {
            let vtable = *self.api.cast::<*const VTable>();
            ((*vtable).update)(self.api, data)
        }
    }

    /// The state: on or off, and a frame-rate limit (0: none). The SDK sets
    /// it only when it changes, never each frame.
    fn set_state(&self, enabled: bool, max_fps: u32) -> i32 {
        let mut data = ApiV1 {
            size: size_of::<ApiV1>() as u32,
            version: 1,
            mode: if enabled { 1 } else { 2 },
            control: std::ptr::null(),
            control_len: 0,
            max_fps,
        };
        // SAFETY: an `ApiV1`.
        unsafe { self.update((&raw mut data).cast()) }
    }

    /// `Update` once its state is set: null asks for the driver's delay.
    fn delay(&self) -> i32 {
        // SAFETY: null.
        delay_result(unsafe { self.update(std::ptr::null_mut()) })
    }

    /// `SetFrameGenParamsInternal`.
    fn signal(&self, flags: u32) -> i32 {
        let mut data =
            ApiV2 { size: size_of::<ApiV2>() as u32, version: 2, flags, frame_index: 0, reserved: [0; 19] };
        // SAFETY: an `ApiV2`.
        unsafe { self.update((&raw mut data).cast()) }
    }
}

impl Drop for Driver {
    /// `DeInitialize`.
    fn drop(&mut self) {
        // SAFETY: our reference to a live interface.
        unsafe {
            let vtable = *self.api.cast::<*const VTable>();
            ((*vtable).release)(self.api);
        }
    }
}

/// The delay's result as the SDK's `Update` gives it: S_FALSE is success.
fn delay_result(hr: i32) -> i32 {
    if hr == S_FALSE { S_OK } else { hr }
}

/// `LARP_ANTILAG` as given: on only for `1`.
fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// `LARP_ANTILAG=1`.
fn wanted() -> bool {
    static WANTED: OnceLock<bool> = OnceLock::new();
    *WANTED.get_or_init(|| asked(std::env::var("LARP_ANTILAG").ok().as_deref()))
}

/// Why Anti-Lag 2 is not even looked for, before the driver is asked. For
/// good: Reflex being on is not a reason here, but only puts the making off
/// ([`tick_begin`]).
fn refused_before(wine: bool) -> Option<&'static str> {
    if wine {
        Some("under Wine there is no AMD driver extension (vkd3d-proton stands in for the driver)")
    } else {
        None
    }
}

/// What a tick that asks for Anti-Lag 2 does.
#[derive(Debug, PartialEq, Eq)]
enum Tick {
    /// Reflex is on: no delay, and the interface is not made yet.
    Reflex,
    /// The interface is made if it is not yet, then the driver's delay.
    Delay,
}

fn at_tick(reflex: bool) -> Tick {
    if reflex { Tick::Reflex } else { Tick::Delay }
}

/// The driver's interface, switched on; `None` where it is not (said once).
/// Made at the first tick that asks with Reflex off, on the update thread.
static DRIVER: OnceLock<Option<Driver>> = OnceLock::new();

fn make() -> Option<Driver> {
    if let Some(why) = refused_before(crate::host::on_wine()) {
        tracing::info!("AMD Anti-Lag 2 (LARP_ANTILAG=1): not used: {why}");
        return None;
    }
    let made = crate::host::host().ok_or(None).and_then(|host| {
        Driver::new(&host.device).map_err(Some).and_then(|d| match d.set_state(true, 0) {
            S_OK => Ok(d),
            hr => Err(Some(Unsupported::Refused(hr))),
        })
    });
    match made {
        Ok(driver) => {
            tracing::info!(
                "AMD Anti-Lag 2 (LARP_ANTILAG=1): on; the update thread is held before each game tick for as long as the driver says, and frame generation's presents are marked real or generated"
            );
            Some(driver)
        }
        Err(None) => {
            tracing::info!("AMD Anti-Lag 2 (LARP_ANTILAG=1): not used: no host device");
            None
        }
        Err(Some(why)) => {
            tracing::info!("AMD Anti-Lag 2 (LARP_ANTILAG=1): not used: {why}; the title runs without it");
            None
        }
    }
}

/// The interface once it is made and on (never makes it).
fn made() -> Option<&'static Driver> {
    DRIVER.get()?.as_ref()
}

/// Since the last line: delays, their microseconds and the longest; ticks
/// that went without one while Reflex was on; frames marked rendered;
/// presents marked the title's and generated; calls the driver refused.
static DELAYS: AtomicU64 = AtomicU64::new(0);
static HELD_US: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);
static REFLEX_TICKS: AtomicU64 = AtomicU64::new(0);
static ENDS: AtomicU64 = AtomicU64::new(0);
static REAL: AtomicU64 = AtomicU64::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

fn counted(hr: i32) {
    if hr != S_OK {
        REFUSED.fetch_add(1, Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(hr = format_args!("{hr:#x}"), "AMD Anti-Lag 2: the driver refused a call (said once; counted)");
        }
    }
}

/// The title's update thread is about to run a game tick (after Reflex's
/// [`crate::reflex::tick_begin`]): the driver's delay (the SDK's `Update`).
pub fn tick_begin() {
    if !wanted() {
        return;
    }
    if at_tick(crate::reflex::active()) == Tick::Reflex {
        // Before the interface is made, too: a `None` made now would be
        // kept for the run, and Reflex may go off later.
        REFLEX_TICKS.fetch_add(1, Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if DRIVER.get().is_none() && !SAID.swap(true, Relaxed) {
            tracing::info!(
                "AMD Anti-Lag 2 (LARP_ANTILAG=1): waits while Reflex has the driver's low latency mode on (one delay a frame is enough); it starts at the first tick with Reflex off"
            );
        }
        return;
    }
    let Some(driver) = DRIVER.get_or_init(make).as_ref() else { return };
    let _zone = larp_tracy::zone!("Anti-Lag 2: the driver's delay before the game tick");
    let before = Instant::now();
    counted(driver.delay());
    let held = before.elapsed().as_micros() as u64;
    DELAYS.fetch_add(1, Relaxed);
    HELD_US.fetch_add(held, Relaxed);
    LONGEST_US.fetch_max(held, Relaxed);
}

/// With frame generation, the title's frame is handed over at its present,
/// its work executed: `MarkEndOfFrameRendering`.
pub(crate) fn end_of_frame() {
    if let Some(driver) = made() {
        counted(driver.signal(end_of_frame_flags()));
        ENDS.fetch_add(1, Relaxed);
    }
}

/// With frame generation, right before a `Present` of the title's picture
/// or of a generated one: `SetFrameGenFrameType`.
pub(crate) fn frame_type(generated: bool) {
    if let Some(driver) = made() {
        counted(driver.signal(frame_type_flags(generated)));
        if generated { &GENERATED } else { &REAL }.fetch_add(1, Relaxed);
    }
}

/// The log's line of what was counted since the last, while it is on.
pub(crate) fn line() {
    if made().is_none() {
        return;
    }
    let delays = DELAYS.swap(0, Relaxed);
    tracing::debug!(
        "AMD Anti-Lag 2 since the last line: {} delays before a game tick, {:.1} ms on average, the longest {:.1} ms; ticks without one while Reflex was on {}; frames marked rendered {}; presents marked the title's {} and generated {}; calls refused {}",
        delays,
        HELD_US.swap(0, Relaxed) as f64 / 1e3 / delays.max(1) as f64,
        LONGEST_US.swap(0, Relaxed) as f64 / 1e3,
        REFLEX_TICKS.swap(0, Relaxed),
        ENDS.swap(0, Relaxed),
        REAL.swap(0, Relaxed),
        GENERATED.swap(0, Relaxed),
        REFUSED.swap(0, Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_asks_for_it() {
        assert!(asked(Some("1")));
        assert!(asked(Some(" 1\n")));
        for no in [None, Some(""), Some("0"), Some("on"), Some("true"), Some("11")] {
            assert!(!asked(no), "{no:?}");
        }
    }

    #[test]
    fn only_wine_refuses_for_good() {
        assert_eq!(refused_before(false), None);
        assert!(refused_before(true).is_some_and(|w| w.contains("Wine")));
    }

    #[test]
    fn reflex_puts_the_making_off_instead_of_refusing() {
        // A tick with Reflex on neither delays nor makes the interface, so
        // the first tick with Reflex off still makes it.
        assert_eq!(at_tick(true), Tick::Reflex);
        assert_eq!(at_tick(false), Tick::Delay);
    }

    #[test]
    fn signals_are_the_sdks_bit_fields() {
        // signalEndOfFrameIdx is the sixth field; signalFgFrameType the
        // third and isInterpolatedFrame the fourth.
        assert_eq!(end_of_frame_flags(), 0b10_0000);
        assert_eq!(frame_type_flags(false), 0b0100);
        assert_eq!(frame_type_flags(true), 0b1100);
    }

    #[test]
    fn the_delay_takes_s_false_as_success() {
        assert_eq!(delay_result(S_OK), S_OK);
        assert_eq!(delay_result(S_FALSE), S_OK);
        assert_eq!(delay_result(E_POINTER), E_POINTER);
    }

    #[test]
    fn the_structures_have_the_sdks_layout() {
        assert_eq!(std::mem::offset_of!(ApiV1, control), 16);
        assert_eq!(std::mem::offset_of!(ApiV1, max_fps), 28);
        assert_eq!(std::mem::offset_of!(ApiV2, flags), 8);
        assert_eq!(std::mem::offset_of!(ApiV2, frame_index), 16);
    }

    /// On this PC's card, without the title: the interface made for a
    /// device (state off), switched on, the delay, frame generation's two
    /// signals, switched off. Without AMD's driver extension it says so and
    /// passes.
    #[test]
    #[ignore = "needs a D3D12 card; on an AMD one (Adrenalin 24.7.1 or newer) it exercises the driver"]
    fn anti_lag_2_runs_on_this_card() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::D3D12CreateDevice;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: device creation on the default adapter.
        if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            eprintln!("skipped: no D3D12 device");
            return;
        }
        let device = device.unwrap();
        let driver = match Driver::new(&device) {
            Ok(d) => d,
            Err(Unsupported::NoDriverExtension) => {
                eprintln!("skipped: {}", Unsupported::NoDriverExtension);
                return;
            }
            Err(why) => panic!("AMD's driver extension is loaded but gives no Anti-Lag 2: {why}"),
        };
        assert_eq!(driver.set_state(true, 0), S_OK, "switched on");
        let mut held = Vec::new();
        for _ in 0..5 {
            let before = Instant::now();
            assert_eq!(driver.delay(), S_OK, "the delay");
            held.push(before.elapsed());
            assert_eq!(driver.signal(end_of_frame_flags()), S_OK, "end of rendering");
            let generated = driver.signal(frame_type_flags(true));
            let real = driver.signal(frame_type_flags(false));
            eprintln!("frame-type signals: generated {generated:#x}, real {real:#x}");
            assert!(generated >= 0 && real >= 0);
        }
        eprintln!("delays (nothing presented, so nothing to hold back): {held:?}");
        assert_eq!(driver.set_state(false, 0), S_OK, "switched off");
    }
}
