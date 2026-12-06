//! Startup hardware & driver health advisor for `larp`.
//!
//! Checks (read-only, sub-millisecond, no admin required):
//! 1. Whether an NVIDIA GPU still has the default 512 MiB shader heap (`0x001ABC0F`),
//!    which can cause `0x887A0005` Device Lost crashes.
//! 2. Whether desktop RAM is running below its SMBIOS rated speed (XMP/EXPO off).
//! 3. Whether the main GPU has 8 GiB of video memory or less while the title still renders at
//!    its default 4K output (no `resolution` chosen in `settings.ini` or `LARP_RESOLUTION`).
//!
//! Set `LARP_NO_ADVISOR=1` to silence.

#[cfg(windows)]
pub fn check() {
    if std::env::var("LARP_NO_ADVISOR").is_ok_and(|v| v.trim() == "1") {
        return;
    }

    // 1. NVIDIA shader heap check
    let own = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "larp.exe".to_owned());
    if let Some(heap_mb) = crate::nvprofile::query_heap_mb(&own) {
        if heap_mb.is_none_or(|mb| mb < 1024) {
            eprintln!("{}", larp_core::i18n::text("advisor.nv_heap_warn"));
            eprintln!("{}", larp_core::i18n::text("advisor.nv_heap_fix"));
        }
    }

    // 2. SMBIOS Type 17 RAM speed vs rated speed check (XMP/EXPO off detection)
    if let Some((configured, rated)) = check_ram_below_rated() {
        eprintln!(
            "{}",
            larp_core::i18n::format("advisor.ram_below_rated", &[&configured, &rated])
        );
    }

    // 3. Small video memory + default 4K output.
    if let Some(gb) = low_vram_gb() {
        if !resolution_chosen() {
            eprintln!("{}", larp_core::i18n::format("advisor.low_vram_4k", &[&gb]));
        }
    }
}

/// Video memory of the main hardware adapter, in whole GiB, when it is `LOW_VRAM_GIB` or less.
#[cfg(windows)]
fn low_vram_gb() -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        // Adapter 0 is the one Windows prefers; skip software (WARP) adapters.
        let desc = factory.EnumAdapters1(0).ok()?.GetDesc1().ok()?;
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            return None;
        }
        is_low_vram(desc.DedicatedVideoMemory as u64)
    }
}

/// Cards at or under this much video memory struggle at the title's default 4K output.
const LOW_VRAM_GIB: u64 = 8;

/// `Some(whole GiB, rounded)` when `bytes` is a real but small amount of video memory.
/// Integrated GPUs report a few hundred MiB here, so under 2 GiB is not advised on.
fn is_low_vram(bytes: u64) -> Option<u64> {
    const GIB: u64 = 1 << 30;
    let gib = (bytes + GIB / 2) / GIB;
    (2..=LOW_VRAM_GIB).contains(&gib).then_some(gib)
}

/// True when the user already picked a resolution: `LARP_RESOLUTION`, or a non-default
/// `resolution` in any `data/<title>/settings.ini`.
fn resolution_chosen() -> bool {
    if std::env::var_os("LARP_RESOLUTION").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    let Some(data) = std::env::var_os("LARP_DATA_DIR") else {
        return false;
    };
    let Ok(dirs) = std::fs::read_dir(data) else {
        return false;
    };
    dirs.flatten().any(|d| {
        std::fs::read_to_string(d.path().join("settings.ini"))
            .is_ok_and(|text| ini_resolution_set(&text))
    })
}

/// True when `text` has a `resolution = <value>` line whose value is not `default`.
fn ini_resolution_set(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.split([';', '#']).next().unwrap_or("").trim();
        line.split_once('=').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("resolution")
                && !v.trim().is_empty()
                && !v.trim().eq_ignore_ascii_case("default")
        })
    })
}

#[cfg(not(windows))]
pub fn check() {}

/// Reads SMBIOS Type 17 (Memory Device) tables via `GetSystemFirmwareTable('RSMB', 0)`.
/// Returns `Some((configured_mts, rated_mts))` if any populated DIMM is running
/// meaningfully below its rated speed (e.g., 2133 vs 3200 MT/s).
#[cfg(windows)]
fn check_ram_below_rated() -> Option<(u16, u16)> {
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    unsafe extern "system" {
        fn GetSystemFirmwareTable(provider: u32, id: u32, buf: *mut u8, size: u32) -> u32;
    }
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if !(16..=4 * 1024 * 1024).contains(&size) {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let got = unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr(), size) };
    if got < 16 || got > size {
        return None;
    }
    // RawSMBIOSData header is 8 bytes; table data starts at offset 8.
    parse_smbios_ram_below_rated(&buf[8..got as usize])
}

/// Parses raw SMBIOS table bytes (after the 8-byte `RawSMBIOSData` header)
/// for Type 17 (Memory Device) entries running meaningfully below their rated
/// speed.
fn parse_smbios_ram_below_rated(data: &[u8]) -> Option<(u16, u16)> {
    let mut i = 0usize;
    let mut worst: Option<(u16, u16)> = None;
    while i + 4 <= data.len() {
        let kind = data[i];
        let len = data[i + 1] as usize;
        if len < 4 || i + len > data.len() {
            break;
        }
        // SMBIOS Type 17: Memory Device
        // Offset 0x0C: Size (u16; 0 = empty slot, 0xFFFF = unknown)
        // Offset 0x15: Speed (rated MT/s, u16)
        // Offset 0x20: Configured Memory Speed (MT/s, u16, SMBIOS 2.7+)
        if kind == 17 && len >= 0x22 {
            let mem_size = u16::from_le_bytes([data[i + 0x0C], data[i + 0x0D]]);
            let rated = u16::from_le_bytes([data[i + 0x15], data[i + 0x16]]);
            let configured = u16::from_le_bytes([data[i + 0x20], data[i + 0x21]]);
            if mem_size != 0
                && mem_size != 0xFFFF
                && (2400..20000).contains(&rated)
                && configured >= 1600
                && configured.saturating_add(200) < rated
            {
                worst = Some(match worst {
                    Some((c, r)) if c <= configured => (c, r),
                    _ => (configured, rated),
                });
            }
        }
        // Advance past formatted area + double-NUL string section.
        let mut j = i + len;
        let mut terminated = false;
        while j + 1 < data.len() {
            if data[j] == 0 && data[j + 1] == 0 {
                j += 2;
                terminated = true;
                break;
            }
            j += 1;
        }
        if !terminated {
            break;
        }
        i = j;
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::{ini_resolution_set, is_low_vram, parse_smbios_ram_below_rated};

    fn type17(mem_size: u16, rated: u16, configured: u16, strings: &[u8]) -> Vec<u8> {
        let mut t = vec![0u8; 0x28];
        t[0] = 17;
        t[1] = t.len() as u8;
        t[0x0C..0x0E].copy_from_slice(&mem_size.to_le_bytes());
        t[0x15..0x17].copy_from_slice(&rated.to_le_bytes());
        t[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
        if strings.is_empty() {
            t.extend_from_slice(&[0, 0]);
        } else {
            t.extend_from_slice(strings);
            t.push(0);
        }
        t
    }

    #[test]
    fn detects_xmp_off_and_picks_slowest_populated_dimm() {
        let mut table = Vec::new();
        // Type 0 header with a string section before Type 17 entries.
        table.extend_from_slice(&[0, 8, 0, 0, 0, 0, 0, 0]);
        table.extend_from_slice(b"BIOS\0\0");
        // Populated DIMM at rated speed (3200/3200): no warning.
        table.extend_from_slice(&type17(16384, 3200, 3200, b"DIMM_A1\0"));
        assert_eq!(parse_smbios_ram_below_rated(&table), None);

        // Add two underclocked DIMMs: 2666/3600 and 2133/3200 -> reports slowest (2133, 3200).
        table.extend_from_slice(&type17(16384, 3600, 2666, b"DIMM_A2\0"));
        table.extend_from_slice(&type17(16384, 3200, 2133, b"DIMM_B2\0"));
        assert_eq!(parse_smbios_ram_below_rated(&table), Some((2133, 3200)));
    }

    #[test]
    fn ignores_empty_and_unknown_size_slots() {
        let mut table = Vec::new();
        table.extend_from_slice(&type17(0, 3200, 2133, &[]));
        table.extend_from_slice(&type17(0xFFFF, 3200, 2133, &[]));
        assert_eq!(parse_smbios_ram_below_rated(&table), None);
    }

    #[test]
    fn ignores_out_of_range_configured_speeds_without_overflowing() {
        for configured in [u16::MAX - 100, u16::MAX] {
            let table = type17(16384, 3200, configured, &[]);
            assert_eq!(parse_smbios_ram_below_rated(&table), None);
        }
    }

    #[test]
    fn handles_truncated_and_malformed_tables_without_panicking() {
        assert_eq!(parse_smbios_ram_below_rated(&[]), None);
        assert_eq!(parse_smbios_ram_below_rated(&[17, 2, 0, 0]), None);
        assert_eq!(parse_smbios_ram_below_rated(&[17, 0x28, 0, 0, 0, 0]), None);
        // Valid Type 17 header without double-NUL terminator terminates cleanly.
        let mut unterminated = type17(16384, 3200, 2133, &[]);
        unterminated.pop();
        assert_eq!(
            parse_smbios_ram_below_rated(&unterminated),
            Some((2133, 3200))
        );
    }

    const GIB: u64 = 1 << 30;

    #[test]
    fn low_vram_thresholds() {
        assert_eq!(is_low_vram(6 * GIB), Some(6));
        assert_eq!(is_low_vram(8 * GIB), Some(8));
        assert_eq!(is_low_vram(12 * GIB), None);
        assert_eq!(
            is_low_vram(512 << 20),
            None,
            "integrated GPUs are not advised on"
        );
    }

    #[test]
    fn ini_resolution() {
        assert!(!ini_resolution_set("resolution = default\n"));
        assert!(!ini_resolution_set("; resolution = 1920x1080\n"));
        assert!(!ini_resolution_set("frame_rate = 60\n"));
        assert!(ini_resolution_set(
            "[picture]\nresolution = 1920x1080 ; mine\n"
        ));
        assert!(ini_resolution_set("Resolution=2560x1440"));
    }
}
