//! Regression tests for selection-wheel actions during keyboard driving.
use super::*;

fn ks(vk: u8) -> KeyState {
    KeyState { virtual_key: vk, ..Default::default() }
}

fn default_bindings() -> Bindings {
    build_bindings(&HashMap::new())
}

#[test]
fn driving_radial_wheel_restores_normal_shift_ctrl_space_actions() {
    let cfg = default_bindings();
    for (vk, expected) in [(0x10, A), (0xA0, A), (0xA1, A), (0x11, LEFT_STICK), (0x20, X)] {
        assert_eq!(eval_buttons_with_radial(&cfg, &[ks(vk)], 0, true, false, true, true), expected);
    }
}

#[test]
fn driving_radial_wheel_preserves_dedicated_vehicle_shortcuts() {
    let mut cfg = default_bindings();
    cfg.horn_vks = vec![b'G'];
    cfg.radio_vks = vec![b'Q'];
    cfg.headlights_vks = vec![b'H'];
    for (vk, expected) in [(b'G', LEFT_STICK), (b'Q', LEFT), (b'H', B)] {
        let keys = [ks(vk), ks(0x10)];
        assert_eq!(eval_buttons_with_radial(&cfg, &keys, 0, true, false, true, true), expected | A);
    }
    // A mouse-bound radio key keeps holding its wheel, rather than falling back to R3.
    cfg.radio_vks = vec![0x04];
    assert_eq!(eval_buttons_with_radial(&cfg, &[], MB_MIDDLE, true, false, true, true), LEFT);
}

#[test]
fn driving_radial_wheel_restores_classic_profile_without_vehicle_lean() {
    let preset = Profile::Classic.preset().iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect();
    let cfg = build_bindings(&preset);
    for (vk, expected) in [(0x10, LEFT_STICK), (0xA0, LEFT_STICK), (0x20, A), (0x11, B)] {
        let keys = [ks(vk)];
        let mut buttons = eval_buttons_with_radial(&cfg, &keys, 0, true, false, true, true);
        assert_eq!(buttons, expected);
        let (mut lt, mut rt, mut ly) = (0.0, 0.0, 1.0);
        apply_driving_overrides(
            &cfg, &keys, 0, true, false, &mut buttons, &mut lt, &mut rt, &mut ly,
        );
        assert_eq!((buttons, ly), (expected, 0.0));
    }
}

#[test]
fn driving_radial_wheel_honors_custom_binding_and_handbrake() {
    let mut cfg = build_bindings(&parse_ini_text("sprint = RSHIFT\njump = SPACE\n"));
    cfg.handbrake_vk = 0xA1;
    assert_eq!(eval_buttons_with_radial(&cfg, &[ks(0xA1)], 0, true, false, true, true), A);
    cfg.handbrake_vk = 0x05;
    assert_eq!(eval_buttons_with_radial(&cfg, &[], MB_X1, true, false, true, false), A);
    assert_eq!(eval_buttons_with_radial(&cfg, &[], MB_X1, true, false, true, true), LEFT_SHOULDER);
}

#[test]
fn driving_radial_wheel_keeps_gas_brake_without_shift_ctrl_lean() {
    let cfg = default_bindings();
    for cinematic in [false, true] {
        for (movement, modifier, expected_lt, expected_rt) in [
            (b'W', 0xA0, 0.0, 1.0),
            (b'S', 0xA2, 1.0, 0.0),
        ] {
            let keys = [ks(movement), ks(modifier)];
            let mut buttons = eval_buttons_with_radial(&cfg, &keys, 0, true, cinematic, true, true);
            let (mut lt, mut rt, mut ly) = (0.0, 0.0, 1.0);
            apply_driving_overrides(&cfg, &keys, 0, true, cinematic, &mut buttons, &mut lt, &mut rt, &mut ly);
            assert_eq!((lt, rt, ly), (expected_lt, expected_rt, 0.0));
        }
    }
}

#[test]
fn radial_state_preserves_on_foot_and_cinematic_controls() {
    let cfg = default_bindings();
    for vk in [0xA0, 0xA2, 0x20, b'W', b'S'] {
        let keys = [ks(vk)];
        assert_eq!(
            eval_buttons_with_radial(&cfg, &keys, 0, false, false, true, true),
            eval_buttons_with_radial(&cfg, &keys, 0, false, false, true, false)
        );
    }
    assert_eq!(eval_buttons_with_radial(&cfg, &[ks(0x20)], 0, true, true, true, false), X);
    assert_eq!(eval_buttons_with_radial(&cfg, &[ks(0x20)], 0, true, false, true, false), A);
}
