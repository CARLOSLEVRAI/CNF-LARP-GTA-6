//! DLSS Frame Generation through NVIDIA Streamline (`LARP_DLSSG_STREAMLINE=1`),
//! off by default.
//!
//! [`crate::dlssfg`] runs DLSS frame generation by calling NGX's
//! `nvngx_dlssg.dll` directly and presenting the generated frames itself.
//! Mods that work on DLSS frame generation, MFG Unlocker first of all (it
//! runs DLSS-G on RTX 20 and 30 cards, and 3x to 6x on RTX 40), look for
//! the game's Streamline integration instead: they hook `sl.interposer.dll`
//! (`slInit`, `slSetD3DDevice`, `slUpgradeInterface`, `slSetTagForFrame`,
//! `slGetFeatureFunction`) and the `slDLSSGSetOptions` / `slDLSSGGetState`
//! of `sl.dlss_g.dll`. Without them MFG Unlocker's menu stays at "Waiting
//! for an active DLSS-G wrapper" (issue #33).
//!
//! With the switch on, DLSS frame generation goes the way a game's
//! Streamline integration does, and the layer's own generation stays out of
//! it:
//!
//! - [`init`], before the host device: `sl.interposer.dll` is loaded from
//!   `LARP_STREAMLINE_DIR` (default: `streamline\` beside `larp.exe`, with
//!   the plugins and NGX's `nvngx_dlssg.dll` of NVIDIA's public Streamline
//!   SDK, 2.14) and `slInit` asks for DLSS-G, Reflex and PCL, with manual
//!   hooking: nothing of D3D12 or DXGI is hooked globally.
//! - [`device_made`]: `slSetD3DDevice`; the host's direct queue is made
//!   through Streamline's proxy of the device (the queue the swap chain
//!   presents on) and the native queue behind it is used as before.
//! - [`swap_chain_factory`]: the swap chain is made through Streamline's
//!   proxy of the DXGI factory, so its presents go through `sl.dlss_g`,
//!   which inserts the generated frames.
//! - [`present_begins`] / [`present_ends`], around the host's present of a
//!   title frame: a frame token, the PCL markers, the camera constants
//!   (`slSetConstants`), the frame's depth and motion vectors (the layer's
//!   copies of them, `crate::dlssfg::dispatched`) and the colour without
//!   the interface where there is one (`slSetTagForFrame`), and
//!   `slDLSSGSetOptions` whenever the count asked for in the layer's menu
//!   changes.
//!
//! Anything missing (the folder, an export, the device or factory
//! hand-over) leaves frame generation as it was without the switch, with a
//! warning in the log.

pub(crate) mod abi;

use std::ffi::{CStr, c_char, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, ID3D12CommandQueue, ID3D12Device,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::IDXGIFactory2;
use windows::core::Interface;

const INTERPOSER: &str = "sl.interposer.dll";
/// The project id NGX is given (engine "custom", no NVIDIA application id).
const PROJECT_ID: &CStr = c"c29572aa-5c6e-4a90-ae73-7fa03356115c";
const ENGINE_VERSION: &CStr = c"larp";
/// Frame generation's viewport.
const VIEWPORT: u32 = 0;
/// Swap chain buffers while Streamline presents: generated frames need more
/// in flight than the host's two.
pub(crate) const BUFFERS: u32 = 4;

/// `LARP_DLSSG_STREAMLINE=1`.
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var("LARP_DLSSG_STREAMLINE").is_ok_and(|v| v.trim() == "1"))
}

/// The folder of `sl.interposer.dll`, its plugins and `nvngx_dlssg.dll`.
fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LARP_STREAMLINE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|bin| bin.join("streamline")))
        .unwrap_or_else(|| PathBuf::from("streamline"))
}

struct Sl {
    init: abi::SlInit,
    is_feature_supported: abi::SlIsFeatureSupported,
    set_tag_for_frame: abi::SlSetTagForFrame,
    get_feature_version: abi::SlGetFeatureVersion,
    upgrade_interface: abi::SlUpgradeInterface,
    set_constants: abi::SlSetConstants,
    get_native_interface: abi::SlGetNativeInterface,
    get_feature_function: abi::SlGetFeatureFunction,
    get_new_frame_token: abi::SlGetNewFrameToken,
    set_d3d_device: abi::SlSetD3DDevice,
}

struct Functions {
    set_options: abi::SlDlssgSetOptions,
    get_state: abi::SlDlssgGetState,
    reflex_set_options: abi::SlReflexSetOptions,
    pcl_set_marker: abi::SlPclSetMarker,
}

/// Streamline's proxies, kept for the run: the device the direct queue was
/// made through, and that queue, which the swap chain is made with.
struct Proxies {
    _device: ID3D12Device,
    queue: ID3D12CommandQueue,
}

// SAFETY: function pointers and COM objects that D3D12 lets any thread use.
unsafe impl Send for Proxies {}
unsafe impl Sync for Proxies {}

static SL: OnceLock<Sl> = OnceLock::new();
static FUNCTIONS: OnceLock<Functions> = OnceLock::new();
static PROXIES: OnceLock<Proxies> = OnceLock::new();
/// The device was handed over and every function is there.
static READY: AtomicBool = AtomicBool::new(false);
/// The swap chain is Streamline's proxy.
static PROXIED: AtomicBool = AtomicBool::new(false);

/// Frame generation through Streamline can run: the device was handed over
/// (the swap chain may not be made yet).
pub fn ready() -> bool {
    READY.load(Acquire)
}

/// Frame generation goes through Streamline: ready, and the swap chain is
/// its proxy.
pub fn on() -> bool {
    READY.load(Acquire) && PROXIED.load(Acquire)
}

/// The host's swap chain buffer count, `host` without the switch.
pub(crate) fn buffers(host: u32) -> u32 {
    if READY.load(Acquire) {
        host.max(BUFFERS)
    } else {
        host
    }
}

unsafe extern "C" fn log_message(kind: u32, message: *const c_char) {
    if message.is_null() {
        return;
    }
    // SAFETY: a NUL-terminated message from Streamline.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let text = text.trim_end();
    match kind {
        abi::LOG_ERROR => tracing::warn!("Streamline: {text}"),
        abi::LOG_WARN => tracing::info!("Streamline: {text}"),
        _ => tracing::debug!("Streamline: {text}"),
    }
}

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain(Some(0)).collect()
}

fn load(path: &std::path::Path) -> Result<Sl, String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    };
    let file = wide(path.as_os_str());
    // Its own folder and System32 only. Never freed: Streamline keeps
    // hooks and threads of its own for the run.
    // SAFETY: a NUL-terminated full path.
    let module = unsafe {
        LoadLibraryExW(
            file.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Err(format!(
            "{INTERPOSER} did not load ({})",
            std::io::Error::last_os_error()
        ));
    }
    let find = |name: &CStr| {
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{INTERPOSER} has no {}", name.to_string_lossy()))
    };
    macro_rules! get {
        ($name:literal, $t:ty) => {
            // SAFETY: the export of that name has the header's signature.
            unsafe { std::mem::transmute::<*const c_void, $t>(find($name)?) }
        };
    }
    Ok(Sl {
        init: get!(c"slInit", abi::SlInit),
        is_feature_supported: get!(c"slIsFeatureSupported", abi::SlIsFeatureSupported),
        set_tag_for_frame: get!(c"slSetTagForFrame", abi::SlSetTagForFrame),
        get_feature_version: get!(c"slGetFeatureVersion", abi::SlGetFeatureVersion),
        upgrade_interface: get!(c"slUpgradeInterface", abi::SlUpgradeInterface),
        set_constants: get!(c"slSetConstants", abi::SlSetConstants),
        get_native_interface: get!(c"slGetNativeInterface", abi::SlGetNativeInterface),
        get_feature_function: get!(c"slGetFeatureFunction", abi::SlGetFeatureFunction),
        get_new_frame_token: get!(c"slGetNewFrameToken", abi::SlGetNewFrameToken),
        set_d3d_device: get!(c"slSetD3DDevice", abi::SlSetD3DDevice),
    })
}

/// Loads Streamline and asks for DLSS-G, before the host device is made.
/// Nothing without the switch.
pub(crate) fn init() {
    if !asked() || SL.get().is_some() {
        return;
    }
    match load_and_init() {
        Ok(()) => {}
        Err(why) => {
            tracing::warn!(
                "DLSS frame generation through Streamline (LARP_DLSSG_STREAMLINE=1) is off: {why}"
            );
            eprintln!("DLSS-G via Streamline off: {why}");
        }
    }
}

fn load_and_init() -> Result<(), String> {
    let dir = dir();
    let path = std::path::absolute(dir.join(INTERPOSER)).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err(format!(
            "no {INTERPOSER} in {} (LARP_STREAMLINE_DIR; the bin\\x64 folder of NVIDIA's Streamline SDK 2.14)",
            dir.display()
        ));
    }
    let loaded = load(&path)?;
    let sl = SL.get_or_init(|| loaded);
    let dir_wide = wide(dir.as_os_str());
    let paths = [dir_wide.as_ptr()];
    let features = [abi::FEATURE_DLSS_G, abi::FEATURE_REFLEX, abi::FEATURE_PCL];
    let log_dir = std::env::var_os("LARP_STREAMLINE_LOG").filter(|v| !v.is_empty() && v != "0");
    let log_wide = log_dir.as_deref().map(wide);
    let preferences = abi::Preferences {
        base: abi::BaseStructure::new(abi::PREFERENCES, 1),
        show_console: false,
        log_level: if log_dir.is_some() {
            abi::LOG_VERBOSE
        } else {
            abi::LOG_DEFAULT
        },
        paths_to_plugins: paths.as_ptr(),
        num_paths_to_plugins: 1,
        path_to_logs_and_data: log_wide.as_ref().map_or(std::ptr::null(), |w| w.as_ptr()),
        allocate_callback: std::ptr::null(),
        release_callback: std::ptr::null(),
        log_message_callback: Some(log_message),
        // No downloads (OTA): only what is in the folder runs.
        flags: abi::DISABLE_CL_STATE_TRACKING
            | abi::DISABLE_DEBUG_TEXT
            | abi::USE_MANUAL_HOOKING
            | abi::USE_DXGI_FACTORY_PROXY
            | abi::USE_FRAME_BASED_RESOURCE_TAGGING,
        features_to_load: features.as_ptr(),
        num_features_to_load: features.len() as u32,
        application_id: 0,
        engine: abi::ENGINE_CUSTOM,
        engine_version: ENGINE_VERSION.as_ptr(),
        project_id: PROJECT_ID.as_ptr(),
        render_api: abi::RENDER_API_D3D12,
    };
    // SAFETY: a filled preferences structure; the library copies what it keeps.
    let code = unsafe { (sl.init)(&preferences, abi::SDK_VERSION) };
    if code != abi::RESULT_OK {
        return Err(format!(
            "slInit failed: {} ({code})",
            abi::result_name(code)
        ));
    }
    tracing::info!(library = %path.display(), "Streamline loaded for DLSS frame generation (manual hooking, no downloads)");
    Ok(())
}

/// The host device was made: it is handed to Streamline, and the direct
/// queue is made through Streamline's proxy of it. The native queue behind
/// that proxy, for the host to use; `None` to make it as before.
pub(crate) fn device_made(device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    let sl = SL.get()?;
    // SAFETY: the native device.
    let code = unsafe { (sl.set_d3d_device)(device.as_raw()) };
    if code != abi::RESULT_OK {
        tracing::warn!(
            "Streamline: slSetD3DDevice failed: {} ({code}); DLSS frame generation through it stays off",
            abi::result_name(code)
        );
        return None;
    }
    // What the card says for DLSS-G (an RTX 20 or 30 says no; MFG Unlocker
    // makes it run anyway, so the answer is only logged).
    // SAFETY: a live device.
    let luid = unsafe { device.GetAdapterLuid() };
    let supported = |feature: u32| {
        let info = abi::AdapterInfo {
            base: abi::BaseStructure::new(abi::ADAPTER_INFO, 1),
            device_luid: std::ptr::from_ref(&luid).cast(),
            device_luid_size: size_of_val(&luid) as u32,
            vk_physical_device: std::ptr::null_mut(),
        };
        // SAFETY: an adapter description that lives through the call.
        unsafe { (sl.is_feature_supported)(feature, &info) }
    };
    let (dlssg, reflex) = (
        supported(abi::FEATURE_DLSS_G),
        supported(abi::FEATURE_REFLEX),
    );
    tracing::info!(
        dlss_g = abi::result_name(dlssg),
        reflex = abi::result_name(reflex),
        "Streamline: what the card says (on RTX 20/30 DLSS-G runs only with MFG Unlocker loaded)"
    );
    let function = |feature: u32, name: &CStr| -> Option<*mut c_void> {
        let mut f = std::ptr::null_mut();
        // SAFETY: a NUL-terminated name and an out pointer.
        let code = unsafe { (sl.get_feature_function)(feature, name.as_ptr(), &mut f) };
        if code != abi::RESULT_OK || f.is_null() {
            tracing::warn!(
                "Streamline: no {} ({}, {code})",
                name.to_string_lossy(),
                abi::result_name(code)
            );
            return None;
        }
        Some(f)
    };
    macro_rules! f {
        ($feature:expr, $name:literal, $t:ty) => {
            // SAFETY: the function of that name has the header's signature.
            function($feature, $name).map(|f| unsafe { std::mem::transmute::<*mut c_void, $t>(f) })
        };
    }
    let functions = Functions {
        set_options: f!(
            abi::FEATURE_DLSS_G,
            c"slDLSSGSetOptions",
            abi::SlDlssgSetOptions
        )?,
        get_state: f!(
            abi::FEATURE_DLSS_G,
            c"slDLSSGGetState",
            abi::SlDlssgGetState
        )?,
        reflex_set_options: f!(
            abi::FEATURE_REFLEX,
            c"slReflexSetOptions",
            abi::SlReflexSetOptions
        )?,
        pcl_set_marker: f!(abi::FEATURE_PCL, c"slPCLSetMarker", abi::SlPclSetMarker)?,
    };
    for (feature, name) in [
        (abi::FEATURE_DLSS_G, "DLSS-G"),
        (abi::FEATURE_REFLEX, "Reflex"),
    ] {
        let mut version = abi::FeatureVersion {
            base: abi::BaseStructure::new(abi::FEATURE_VERSION, 1),
            version_sl: abi::Version::default(),
            version_ngx: abi::Version::default(),
        };
        // SAFETY: a structure to fill.
        let code = unsafe { (sl.get_feature_version)(feature, &mut version) };
        tracing::info!(streamline = %version.version_sl, ngx = %version.version_ngx, code, "Streamline: {name} loaded");
    }
    let native = proxied_queue(sl, device)?;
    let _ = FUNCTIONS.set(functions);
    READY.store(true, Release);
    Some(native)
}

/// The direct queue, made through Streamline's proxy of `device`; the
/// native queue behind it is returned and the proxy kept for the swap chain.
fn proxied_queue(sl: &Sl, device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    let mut raw = device.as_raw();
    // SAFETY: an owned reference of ours; on success `raw` is a new proxy
    // that holds its own reference to the device.
    let code = unsafe { (sl.upgrade_interface)(&mut raw) };
    if code != abi::RESULT_OK || raw.is_null() || raw == device.as_raw() {
        tracing::warn!(
            "Streamline: the device was not upgraded: {} ({code})",
            abi::result_name(code)
        );
        return None;
    }
    // SAFETY: the proxy's one reference, now ours.
    let proxy_device = unsafe { ID3D12Device::from_raw(raw) };
    let desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    // SAFETY: plain queue creation through the proxy.
    let proxy_queue: ID3D12CommandQueue = match unsafe { proxy_device.CreateCommandQueue(&desc) } {
        Ok(q) => q,
        Err(e) => {
            tracing::warn!(error = %e, "Streamline: no queue from the device proxy");
            return None;
        }
    };
    let mut native = std::ptr::null_mut();
    // SAFETY: a proxy queue; the native one comes back with a reference.
    let code = unsafe { (sl.get_native_interface)(proxy_queue.as_raw(), &mut native) };
    if code != abi::RESULT_OK || native.is_null() {
        tracing::warn!(
            "Streamline: no native queue behind the proxy: {} ({code})",
            abi::result_name(code)
        );
        return None;
    }
    // SAFETY: the reference slGetNativeInterface added.
    let native = unsafe { ID3D12CommandQueue::from_raw(native) };
    let _ = PROXIES.set(Proxies {
        _device: proxy_device,
        queue: proxy_queue,
    });
    tracing::info!("Streamline: the host's direct queue was made through the device proxy");
    Some(native)
}

/// Streamline's proxy of `factory` and the queue proxy to make the swap
/// chain with; `None` to make it as before.
pub(crate) fn swap_chain_factory(
    factory: &IDXGIFactory2,
) -> Option<(IDXGIFactory2, ID3D12CommandQueue)> {
    if !READY.load(Acquire) {
        return None;
    }
    let sl = SL.get()?;
    let queue = PROXIES.get()?.queue.clone();
    let mut raw = factory.as_raw();
    // SAFETY: as for the device: a new proxy with its own reference.
    let code = unsafe { (sl.upgrade_interface)(&mut raw) };
    if code != abi::RESULT_OK || raw.is_null() || raw == factory.as_raw() {
        tracing::warn!(
            "Streamline: the DXGI factory was not upgraded: {} ({code})",
            abi::result_name(code)
        );
        READY.store(false, Release);
        return None;
    }
    // SAFETY: the proxy's reference, now ours.
    Some((unsafe { IDXGIFactory2::from_raw(raw) }, queue))
}

/// The swap chain was made through the proxy, or not after all: then frame
/// generation through Streamline stays off.
pub(crate) fn swap_chain_made(proxied: bool) {
    PROXIED.store(proxied, Release);
    if proxied {
        tracing::info!(
            "Streamline: the swap chain is Streamline's proxy; DLSS frame generation runs on its presents"
        );
        eprintln!(
            "DLSS-G via Streamline: ready (MFG Unlocker's Backspace menu should find the DLSS-G wrapper)"
        );
    } else if READY.swap(false, AcqRel) {
        tracing::warn!(
            "Streamline: the swap chain was not made through the proxy; frame generation through it is off"
        );
    }
}

/// A title frame's inputs for frame generation, at its present.
pub(crate) struct Frame<'a> {
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The state both are in at the present.
    pub inputs_state: u32,
    pub render: [u32; 2],
    pub vectors_size: [u32; 2],
    /// The colour without the interface (in `COPY_DEST`), where there is one.
    pub hudless: Option<&'a ID3D12Resource>,
    pub constants: abi::Constants,
}

/// What the present markers need between [`present_begins`] and
/// [`present_ends`]: the frame's token.
static TOKEN: Mutex<usize> = Mutex::new(0);
static FRAME: AtomicU32 = AtomicU32::new(0);
/// What `slDLSSGSetOptions` was last given: frames generated to each, and
/// the back buffer's size (0: off).
static SET: Mutex<(u32, [u32; 2])> = Mutex::new((u32::MAX, [0, 0]));
static REFLEX_ON: AtomicBool = AtomicBool::new(false);
static TAGGED: AtomicU64 = AtomicU64::new(0);
static UNTAGGED: AtomicU64 = AtomicU64::new(0);

fn set_reflex(functions: &Functions, on: bool) {
    let options = abi::ReflexOptions {
        base: abi::BaseStructure::new(abi::REFLEX_OPTIONS, 1),
        mode: if on {
            abi::REFLEX_LOW_LATENCY
        } else {
            abi::REFLEX_OFF
        },
        frame_limit_us: 0,
        use_markers_to_optimize: false,
        virtual_key: 0,
        id_thread: 0,
    };
    // SAFETY: filled options.
    let code = unsafe { (functions.reflex_set_options)(&options) };
    tracing::info!(
        on,
        code,
        result = abi::result_name(code),
        "Streamline: Reflex low latency (frame generation needs it, only while it is on)"
    );
}

unsafe extern "C" fn present_error(error: *const i32) {
    let code = if error.is_null() {
        0
    } else {
        unsafe { *error }
    };
    tracing::warn!(
        hresult = format_args!("{code:#x}"),
        "Streamline: DLSS frame generation's present failed"
    );
}

/// Before the host presents a title frame on the proxy swap chain of
/// `back` buffer size: the frame's token and markers, its inputs (`None`:
/// none for this frame, a menu or a load) and whether `count` frames are to
/// be generated to it (0: off).
pub(crate) fn present_begins(count: u32, back: [u32; 2], frame: Option<Frame>) {
    let (Some(sl), Some(functions)) = (SL.get(), FUNCTIONS.get()) else {
        return;
    };
    let index = FRAME.fetch_add(1, Relaxed);
    let mut token = std::ptr::null_mut();
    // SAFETY: an out pointer and an index.
    let code = unsafe { (sl.get_new_frame_token)(&mut token, &index) };
    if code != abi::RESULT_OK || token.is_null() {
        *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        return;
    }
    let mark = |m: u32| {
        // SAFETY: a marker for a token of ours.
        unsafe { (functions.pcl_set_marker)(m, token) };
    };
    mark(abi::SIMULATION_START);
    mark(abi::SIMULATION_END);
    mark(abi::RENDER_SUBMIT_START);
    mark(abi::RENDER_SUBMIT_END);
    let viewport = abi::ViewportHandle::new(VIEWPORT);
    let tagged = if let Some(f) = &frame {
        // SAFETY: constants for this frame and viewport.
        let code = unsafe { (sl.set_constants)(&f.constants, token, &viewport) };
        if code != abi::RESULT_OK {
            once(&SAID_CONSTANTS, || {
                tracing::warn!(
                    "Streamline: slSetConstants: {} ({code})",
                    abi::result_name(code)
                )
            });
        }
        let mut resources = vec![
            (
                abi::Resource::texture(f.depth.as_raw(), f.inputs_state),
                abi::BUFFER_DEPTH,
                f.render,
            ),
            (
                abi::Resource::texture(f.vectors.as_raw(), f.inputs_state),
                abi::BUFFER_MOTION_VECTORS,
                f.vectors_size,
            ),
        ];
        if let Some(hudless) = f.hudless {
            const COPY_DEST: u32 = 0x400;
            resources.push((
                abi::Resource::texture(hudless.as_raw(), COPY_DEST),
                abi::BUFFER_HUDLESS_COLOR,
                back,
            ));
        }
        let tags: Vec<abi::ResourceTag> = resources
            .iter_mut()
            .map(|(r, kind, size)| {
                abi::ResourceTag::new(
                    r,
                    *kind,
                    abi::VALID_UNTIL_PRESENT,
                    abi::Extent::sized(*size),
                )
            })
            .collect();
        // SAFETY: tags of live textures in the states they are in at the
        // present, which is sent after the submissions that wrote them.
        let code = unsafe {
            (sl.set_tag_for_frame)(
                token,
                &viewport,
                tags.as_ptr(),
                tags.len() as u32,
                std::ptr::null_mut(),
            )
        };
        if code != abi::RESULT_OK {
            once(&SAID_TAGS, || {
                tracing::warn!(
                    "Streamline: slSetTagForFrame: {} ({code})",
                    abi::result_name(code)
                )
            });
        }
        once(&SAID_FIRST, || {
            tracing::info!(
                render = ?f.render,
                motion_vectors = ?f.vectors_size,
                back_buffer = ?back,
                hudless = f.hudless.is_some(),
                near = f.constants.camera_near,
                far = f.constants.camera_far,
                fov = f.constants.camera_fov,
                depth_inverted = f.constants.depth_inverted,
                jitter = ?f.constants.jitter_offset,
                mvec_scale = ?f.constants.mvec_scale,
                "Streamline: first frame with depth and motion vectors tagged"
            )
        });
        code == abi::RESULT_OK
    } else {
        // What was tagged before may no longer hold what it did.
        let tags = [
            abi::BUFFER_DEPTH,
            abi::BUFFER_MOTION_VECTORS,
            abi::BUFFER_HUDLESS_COLOR,
        ]
        .map(|kind| {
            abi::ResourceTag::new(
                std::ptr::null_mut(),
                kind,
                abi::VALID_UNTIL_PRESENT,
                abi::Extent::sized(back),
            )
        });
        // SAFETY: null tags.
        unsafe {
            (sl.set_tag_for_frame)(
                token,
                &viewport,
                tags.as_ptr(),
                tags.len() as u32,
                std::ptr::null_mut(),
            )
        };
        false
    };
    if tagged {
        TAGGED.fetch_add(1, Relaxed)
    } else {
        UNTAGGED.fetch_add(1, Relaxed)
    };
    // Generated only to frames with inputs.
    let wanted = if tagged { count.min(5) } else { 0 };
    if (count != 0) != REFLEX_ON.load(Relaxed) {
        set_reflex(functions, count != 0);
        REFLEX_ON.store(count != 0, Relaxed);
    }
    let mut set = SET.lock().unwrap_or_else(|e| e.into_inner());
    let key = (wanted, if wanted == 0 { [0, 0] } else { back });
    if *set != key {
        let mut options = abi::DlssgOptions::new(if wanted != 0 {
            abi::DLSSG_ON
        } else {
            abi::DLSSG_OFF
        });
        options.num_frames_to_generate = wanted.max(1);
        options.flags = abi::DLSSG_RETAIN_RESOURCES_WHEN_OFF;
        options.num_back_buffers = BUFFERS;
        options.color_width = back[0];
        options.color_height = back[1];
        options.on_error_callback = Some(present_error);
        if wanted != 0 {
            let mut state = abi::DlssgState::default();
            // SAFETY: a structure to fill and the options to be set.
            let code = unsafe { (functions.get_state)(&viewport, &mut state, &options) };
            tracing::info!(
                code,
                result = abi::result_name(code),
                status = state.status,
                most = state.num_frames_to_generate_max,
                vram_mb = state.estimated_vram_usage_in_bytes >> 20,
                "Streamline: DLSS-G state"
            );
        }
        // SAFETY: filled options for our viewport, on the presenting thread.
        let code = unsafe { (functions.set_options)(&viewport, &options) };
        tracing::info!(
            generated_each = wanted,
            times = wanted + 1,
            code,
            result = abi::result_name(code),
            "Streamline: DLSS frame generation {}",
            if wanted != 0 { "on" } else { "off" }
        );
        if code == abi::RESULT_OK || code == abi::RESULT_WARN_OUT_OF_VRAM {
            *set = key;
        }
    }
    drop(set);
    mark(abi::PRESENT_START);
    *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = token as usize;
}

/// After the host's present of the frame [`present_begins`] began.
pub(crate) fn present_ends() {
    let Some(functions) = FUNCTIONS.get() else {
        return;
    };
    let token = std::mem::take(&mut *TOKEN.lock().unwrap_or_else(|e| e.into_inner()));
    if token != 0 {
        // SAFETY: the token of the frame just presented.
        unsafe { (functions.pcl_set_marker)(abi::PRESENT_END, token as *const c_void) };
    }
}

/// Frames presented with and without inputs tagged, since the last call.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn counts() -> (u64, u64) {
    (TAGGED.swap(0, Relaxed), UNTAGGED.swap(0, Relaxed))
}

static SAID_CONSTANTS: AtomicBool = AtomicBool::new(false);
static SAID_TAGS: AtomicBool = AtomicBool::new(false);
static SAID_FIRST: AtomicBool = AtomicBool::new(false);

fn once(said: &AtomicBool, say: impl FnOnce()) {
    if !said.swap(true, Relaxed) {
        say();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_without_the_switch() {
        // The switch is read once; the tests run without it.
        if std::env::var_os("LARP_DLSSG_STREAMLINE").is_none() {
            assert!(!asked());
            init();
            assert!(!ready() && !on());
            assert_eq!(buffers(2), 2);
        }
    }

    #[test]
    fn the_project_id_is_a_guid() {
        let id = PROJECT_ID.to_str().unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(id.matches('-').count(), 4);
    }
}
