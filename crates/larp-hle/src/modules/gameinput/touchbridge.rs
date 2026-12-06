//! Touchpads from the Linux side. Under Wine, `SDL3.dll` does not see the
//! Steam Controller's touchpads: winebus hands the pad on as an XInput pad
//! and keeps the interfaces that carry them from Windows. `linux/touchpads.py`,
//! run on the Linux side, reads them with the system's SDL3 and sends them
//! here over UDP on 127.0.0.1 (`LARP_TOUCHPADS_PORT`, [`DEFAULT_PORT`]).
//!
//! This end says hello every [`HELLO_EVERY`] from a port of its own; the
//! helper opens the pads while hellos come, sends their touchpads to the
//! port the hellos came from whenever they change, and lets the pads go a
//! few seconds after the last hello. The helper's pads, in the order its
//! SDL lists them, are taken as host slots 0, 1, ... (one Steam Controller:
//! slot 0). On by default under Wine only; `LARP_TOUCHPADS=0` turns it off.
//!
//! A packet from the helper: `LTP1`, a count of pads, then per pad its
//! number of touchpads, its presses (bit 0 the left touchpad's, bit 1 the
//! right's) and two touchpads, each a byte (a finger on it) and x and y
//! (0 to 1, from the left and the top) as little-endian `f32`.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::touchpad::{Touch, Touchpads};
use super::{PADS, lock};

pub(super) const DEFAULT_PORT: u16 = 27420;
const HELLO: &[u8] = b"LTPH";
const MAGIC: &[u8] = b"LTP1";
const HELLO_EVERY: Duration = Duration::from_secs(1);
/// Touchpads older than this are taken as gone (the helper stopped).
const STALE: Duration = Duration::from_secs(1);
const PAD_BYTES: usize = 2 + 2 * 9;

/// The helper's last packet: when it came and its pads.
static LATEST: Mutex<Option<(Instant, Vec<Option<Touchpads>>)>> = Mutex::new(None);

/// Starts the bridge when it is on: under Wine unless `LARP_TOUCHPADS=0`,
/// anywhere with `LARP_TOUCHPADS=1`.
pub(super) fn start() {
    let wanted = std::env::var("LARP_TOUCHPADS").ok();
    let on = match wanted.as_deref().map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => crate::on_wine(),
    };
    if !on {
        return;
    }
    let port = std::env::var("LARP_TOUCHPADS_PORT")
        .ok()
        .and_then(|p| p.trim().parse::<u16>().ok())
        .filter(|&p| p != 0)
        .unwrap_or(DEFAULT_PORT);
    std::thread::spawn(move || {
        larp_tracy::thread_name("gameinput: touchpads from Linux");
        if let Err(e) = run(port) {
            tracing::warn!("touchpads: no bridge to the Linux helper: {e}");
        }
    });
}

/// The touchpads of host slot `slot`, as the helper last sent them.
pub(super) fn touchpads(slot: usize) -> Option<Touchpads> {
    let latest = lock(&LATEST);
    let (at, pads) = latest.as_ref()?;
    if at.elapsed() > STALE {
        return None;
    }
    pads.get(slot).copied().flatten()
}

fn run(port: u16) -> std::io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    let helper = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    tracing::info!("touchpads: asking the Linux helper (linux/touchpads.py) on 127.0.0.1:{port}");
    let mut said: Option<Instant> = None;
    // What the helper's pads were last said to be (pads, those with two
    // touchpads): a pad switched on or off while the game runs is logged.
    let mut told: Option<(usize, usize)> = None;
    let mut buffer = [0u8; 512];
    loop {
        if said.is_none_or(|t| t.elapsed() >= HELLO_EVERY) {
            // Nobody there is no error to us: the helper may start later.
            let _ = socket.send_to(HELLO, helper);
            said = Some(Instant::now());
        }
        match socket.recv_from(&mut buffer) {
            Ok((n, from)) if from == helper => {
                let Some(pads) = parse(&buffer[..n]) else {
                    continue;
                };
                let now = (pads.len(), pads.iter().filter(|p| p.is_some()).count());
                if told != Some(now) {
                    let first = told.is_none();
                    told = Some(now);
                    tracing::info!(
                        pads = now.0,
                        with_two_touchpads = now.1,
                        "touchpads: {}",
                        if first {
                            "the Linux helper answered"
                        } else {
                            "the Linux helper's pads changed"
                        }
                    );
                }
                *lock(&LATEST) = Some((Instant::now(), pads));
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            // Windows' answer to a hello nobody took (the port was closed),
            // or worse: wait a little, try again.
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// A helper's packet: per pad, its two touchpads (`None` for a pad that
/// has not two).
fn parse(packet: &[u8]) -> Option<Vec<Option<Touchpads>>> {
    let rest = packet.strip_prefix(MAGIC)?;
    let (&count, rest) = rest.split_first()?;
    let count = usize::from(count);
    if rest.len() < count * PAD_BYTES {
        return None;
    }
    let pads = rest
        .chunks_exact(PAD_BYTES)
        .take(count.min(PADS))
        .map(|pad| {
            let (touchpads, presses) = (pad[0], pad[1]);
            let touch = |at: usize, press: u8| {
                let f = |at: usize| {
                    let v = f32::from_le_bytes(pad[at..at + 4].try_into().unwrap());
                    if v.is_finite() {
                        v.clamp(0.0, 1.0)
                    } else {
                        0.5
                    }
                };
                Touch {
                    down: pad[at] != 0,
                    x: f(at + 1),
                    y: f(at + 5),
                    click: presses & press != 0,
                }
            };
            (touchpads == 2).then(|| [touch(2, 1), touch(11, 2)])
        })
        .collect();
    Some(pads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(touchpads: u8, presses: u8, left: (u8, f32, f32), right: (u8, f32, f32)) -> Vec<u8> {
        let mut out = vec![touchpads, presses];
        for (down, x, y) in [left, right] {
            out.push(down);
            out.extend(x.to_le_bytes());
            out.extend(y.to_le_bytes());
        }
        out
    }

    #[test]
    fn a_packet_gives_each_pad_its_touchpads_in_order() {
        let mut packet = b"LTP1\x02".to_vec();
        packet.extend(pad(1, 0, (1, 0.5, 0.5), (0, 0.0, 0.0)));
        packet.extend(pad(2, 1, (1, 0.25, 0.75), (1, 2.0, f32::NAN)));
        let pads = parse(&packet).unwrap();
        assert_eq!(pads.len(), 2);
        assert_eq!(pads[0], None, "one touchpad: left alone");
        let [left, right] = pads[1].unwrap();
        assert_eq!(
            left,
            Touch {
                down: true,
                x: 0.25,
                y: 0.75,
                click: true
            }
        );
        assert_eq!(
            right,
            Touch {
                down: true,
                x: 1.0,
                y: 0.5,
                click: false
            }
        );
    }

    #[test]
    #[ignore = "needs linux/touchpads.py running and a pad: cargo test -p larp-hle a_running_helper_answers -- --ignored --nocapture"]
    fn a_running_helper_answers() {
        std::thread::spawn(|| run(DEFAULT_PORT));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Some((_, pads)) = lock(&LATEST).as_ref() {
                println!("the helper's pads: {pads:?}");
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("no answer from the helper on 127.0.0.1:{DEFAULT_PORT}");
    }

    #[test]
    fn a_short_or_foreign_packet_is_dropped() {
        assert_eq!(parse(b"LTPH"), None);
        assert_eq!(parse(b"LTP1"), None);
        let mut packet = b"LTP1\x01".to_vec();
        packet.extend(&pad(2, 0, (0, 0.0, 0.0), (0, 0.0, 0.0))[..PAD_BYTES - 1]);
        assert_eq!(parse(&packet), None);
        assert_eq!(parse(b"LTP1\x00"), Some(vec![]));
    }
}
