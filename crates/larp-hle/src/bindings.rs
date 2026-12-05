//! Darner's `bindings.ini` for the keyboard's stand-in pad: `Sensitivity`,
//! a line per pad control (`A = Shift, Enter`), keys as letters, digits,
//! names (Mouse1..5, WheelUp/Down, Shift, Ctrl, Alt, Esc, Space, Enter,
//! Tab, Backspace, arrows) or `0xNN` virtual keys. Read once from
//! `LARP_BINDINGS`, else `bindings.ini` beside larp.exe; absent, the
//! built-in table (`gameinput::FALLBACK_BUTTONS`) stays as it was.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// The mouse wheel as two pseudo keys (Darner's: no keyboard has 0x0E/0x0F).
pub const WHEEL_UP: u8 = 0x0E;
pub const WHEEL_DOWN: u8 = 0x0F;
/// How long a wheel notch holds its pseudo key down.
const WHEEL_HOLD_US: u64 = 60_000;

/// Darner's shipped `Sensitivity` (maps to larp's default 0.0015 rad/count).
pub const DEFAULT_FILE_SENS: f32 = 0.135;

pub const AXES: [&str; 10] =
    ["LT", "RT", "MoveLeft", "MoveRight", "MoveDown", "MoveUp", "LookLeft", "LookRight", "LookDown", "LookUp"];
pub const LT: usize = 0;
pub const RT: usize = 1;
pub const MOVE_LEFT: usize = 2;
pub const MOVE_RIGHT: usize = 3;
pub const MOVE_DOWN: usize = 4;
pub const MOVE_UP: usize = 5;
pub const LOOK_LEFT: usize = 6;
pub const LOOK_RIGHT: usize = 7;
pub const LOOK_DOWN: usize = 8;
pub const LOOK_UP: usize = 9;

pub struct Bindings {
    pub buttons: Vec<(u8, u32)>,
    pub axes: [Vec<u8>; 10],
    pub sensitivity: Option<f32>,
}

/// Pad button bits by name, as `gameinput`'s.
pub fn parse(file: &str, names: &[(&str, u32)]) -> Result<Bindings, String> {
    let mut b = Bindings { buttons: Vec::new(), axes: Default::default(), sensitivity: None };
    for (i, line) in file.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let err = || format!("bad binding on line {}: {line}", i + 1);
        let (out, input) = line.split_once('=').ok_or_else(err)?;
        let out = out.trim();
        if out.eq_ignore_ascii_case("Sensitivity") {
            let s = input.trim().parse::<f32>().ok().filter(|s| s.is_finite() && *s > 0.0).ok_or_else(err)?;
            b.sensitivity = Some(s);
            continue;
        }
        let keys = input.split(',').map(|k| key(k).ok_or_else(err)).collect::<Result<Vec<_>, _>>()?;
        if let Some(&(_, bit)) = names.iter().find(|(n, _)| n.eq_ignore_ascii_case(out)) {
            b.buttons.extend(keys.into_iter().map(|k| (k, bit)));
        } else {
            let at = AXES.iter().position(|s| s.eq_ignore_ascii_case(out)).ok_or_else(err)?;
            b.axes[at].extend(keys);
        }
    }
    Ok(b)
}

pub fn key(name: &str) -> Option<u8> {
    let name = name.trim().to_ascii_uppercase();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(name.as_bytes()[0]);
    }
    if let Some(hex) = name.strip_prefix("0X") {
        return u8::from_str_radix(hex, 16).ok().filter(|v| *v > 0 && *v < 255);
    }
    Some(match name.as_str() {
        "MOUSE1" => 1,
        "MOUSE2" => 2,
        "MOUSE3" => 4,
        "MOUSE4" => 5,
        "MOUSE5" => 6,
        "WHEELUP" => WHEEL_UP,
        "WHEELDOWN" => WHEEL_DOWN,
        "BACKSPACE" => 8,
        "TAB" => 9,
        "ENTER" => 13,
        "SHIFT" => 16,
        "CTRL" => 17,
        "ALT" => 18,
        "ESC" => 27,
        "SPACE" => 32,
        "LEFT" => 37,
        "UP" => 38,
        "RIGHT" => 39,
        "DOWN" => 40,
        _ => return None,
    })
}

/// Whether a held key (as `gameinput::pad_key` reads it) is the bound `vk`:
/// the generic Shift/Ctrl/Alt match either side.
pub fn matches(bound: u8, held: u8) -> bool {
    bound == held
        || match bound {
            16 => held == 0xA0 || held == 0xA1,
            17 => held == 0xA2 || held == 0xA3,
            18 => held == 0xA4 || held == 0xA5,
            _ => false,
        }
}

fn path() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("LARP_BINDINGS") {
        return Some(p.into());
    }
    let p = std::env::current_exe().ok()?.with_file_name("bindings.ini");
    p.is_file().then_some(p)
}

/// The file's bindings, `None` when there is none or it does not read
/// (then the built-in table).
pub fn get(names: &'static [(&'static str, u32)]) -> Option<&'static Bindings> {
    static B: std::sync::OnceLock<Option<Bindings>> = std::sync::OnceLock::new();
    B.get_or_init(|| {
        let p = path()?;
        match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| parse(&s, names)) {
            Ok(b) => {
                tracing::info!(path = %p.display(), buttons = b.buttons.len(), sensitivity = ?b.sensitivity, "bindings: loaded");
                Some(b)
            }
            Err(e) => {
                tracing::warn!(path = %p.display(), "bindings: not used ({e}), built-in keys");
                None
            }
        }
    })
    .as_ref()
}

/// `Sensitivity` from the file, read without the pad's names (for `mousehook`).
pub static FILE_SENS: LazyLock<Option<f32>> = LazyLock::new(|| {
    let s = std::fs::read_to_string(path()?).ok()?;
    s.lines().find_map(|l| {
        let l = l.split('#').next()?.trim();
        let (k, v) = l.split_once('=')?;
        k.trim().eq_ignore_ascii_case("Sensitivity").then(|| v.trim().parse::<f32>().ok()).flatten()
    }).filter(|s| s.is_finite() && *s > 0.0)
});

static WHEEL_UP_AT: AtomicU64 = AtomicU64::new(0);
static WHEEL_DOWN_AT: AtomicU64 = AtomicU64::new(0);
static START: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);

fn now_us() -> u64 {
    START.elapsed().as_micros() as u64 + 1
}

/// A `WM_MOUSEWHEEL` notch (`delta` > 0 up).
pub fn wheel_notch(delta: i16) {
    if delta > 0 {
        WHEEL_UP_AT.store(now_us(), Ordering::Relaxed);
    } else if delta < 0 {
        WHEEL_DOWN_AT.store(now_us(), Ordering::Relaxed);
    }
}

/// Whether the wheel's pseudo key is held (a notch less than 60 ms ago).
pub fn wheel_held(vk: u8) -> bool {
    let at = match vk {
        WHEEL_UP => WHEEL_UP_AT.load(Ordering::Relaxed),
        WHEEL_DOWN => WHEEL_DOWN_AT.load(Ordering::Relaxed),
        _ => return false,
    };
    at != 0 && now_us().saturating_sub(at) < WHEEL_HOLD_US
}

#[cfg(test)]
mod tests {
    #[test]
    fn darner_default() {
        let names: &[(&str, u32)] = &[("A", 1), ("RS", 2), ("Menu", 4)];
        let b = super::parse("Sensitivity = 0.135\nA = Shift, Enter\nRS = Mouse3\nMenu = Esc\nRT = Mouse1\nMoveUp = W", names).unwrap();
        assert_eq!(b.sensitivity, Some(0.135));
        assert_eq!(b.buttons, vec![(16, 1), (13, 1), (4, 2), (27, 4)]);
        assert_eq!(b.axes[super::RT], vec![1]);
        assert_eq!(b.axes[super::MOVE_UP], vec![b'W']);
    }
}
