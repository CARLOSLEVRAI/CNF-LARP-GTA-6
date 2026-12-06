//! The autopilot's pad (`crate::autopilot`): slot 0's left stick x and
//! triggers set from its command while it is on and has a route; `F6`
//! toggles it.

use super::{KeyState, PadState, Source};

/// `F6`.
const TOGGLE_VK: u8 = 0x75;

struct Autopilot {
    host: Box<dyn Source>,
    toggle_held: bool,
}

impl Source for Autopilot {
    fn pad(&mut self, slot: usize) -> Option<PadState> {
        let host = self.host.pad(slot);
        if slot != 0 {
            return host;
        }
        crate::autopilot::observe();
        let Some(c) = crate::autopilot::command() else {
            return host;
        };
        let pad = host.unwrap_or_default();
        Some(PadState {
            left_x: c.steer,
            right_trigger: c.throttle,
            left_trigger: c.brake,
            ..pad
        })
    }
    fn keys(&mut self) -> Vec<KeyState> {
        let keys = self.host.keys();
        let held = keys.iter().any(|k| k.virtual_key == TOGGLE_VK);
        if held && !self.toggle_held {
            crate::autopilot::toggle();
        }
        self.toggle_held = held;
        keys
    }
    fn rumbler(&self) -> super::Rumbler {
        self.host.rumbler()
    }
}

/// The host's input with the autopilot on top, where the build is known.
pub(super) fn wrap(host: Box<dyn Source>) -> Box<dyn Source> {
    Box::new(Autopilot { host, toggle_held: false })
}
