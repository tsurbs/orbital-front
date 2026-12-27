//! Native zero-dependency Xbox controller support via macOS `GameController.framework`
//! (`GCController` / `GCExtendedGamepad`) plus pure-Rust radial deadzone, precision aim
//! response curve, trigger hysteresis, and high-refresh edge tracking (PRD 034).

use crate::math::{Vec2, clamp, lerp};
use crate::types::InputState;

pub const STICK_DEADZONE: f32 = 0.14;
pub const AIM_CURVE_EXPONENT: f32 = 2.15;
pub const AIM_BOOST_START: f32 = 0.92;
pub const AIM_BOOST_GAIN: f32 = 0.35;
pub const ADS_SENSITIVITY_SCALE: f32 = 0.55;
pub const TRIGGER_PRESS_THRESHOLD: f32 = 0.25;
pub const TRIGGER_RELEASE_THRESHOLD: f32 = 0.15;
const STICK_NAV_PRESS: f32 = 0.55;
const STICK_NAV_RELEASE: f32 = 0.25;

#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GamepadButton {
    A = 1 << 0,
    B = 1 << 1,
    X = 1 << 2,
    Y = 1 << 3,
    Lb = 1 << 4,
    Rb = 1 << 5,
    L3 = 1 << 6,
    R3 = 1 << 7,
    DpadUp = 1 << 8,
    DpadDown = 1 << 9,
    DpadLeft = 1 << 10,
    DpadRight = 1 << 11,
    Menu = 1 << 12,
    View = 1 << 13,
    Lt = 1 << 14,
    Rt = 1 << 15,
}

/// Raw hardware (or virtual test) Xbox controller snapshot polled once per frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GamepadSnapshot {
    pub connected: bool,
    pub lx: f32,
    pub ly: f32,
    pub rx: f32,
    pub ry: f32,
    pub lt: f32,
    pub rt: f32,
    pub a: bool,
    pub b: bool,
    pub x: bool,
    pub y: bool,
    pub lb: bool,
    pub rb: bool,
    pub l3: bool,
    pub r3: bool,
    pub dpad_up: bool,
    pub dpad_down: bool,
    pub dpad_left: bool,
    pub dpad_right: bool,
    pub menu: bool,
    pub view: bool,
}

#[inline]
fn sanitize_axis(v: f32) -> f32 {
    if v.is_finite() {
        clamp(v, -1.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_trigger(v: f32) -> f32 {
    if v.is_finite() {
        clamp(v, 0.0, 1.0)
    } else {
        0.0
    }
}

/// Applies a circular radial deadzone with smooth `[deadzone..1.0] -> [0.0..1.0]` rescaling
/// and diagonal normalization (`|v| <= 1.0`).
#[inline(never)]
pub fn apply_radial_deadzone(x: f32, y: f32, deadzone: f32) -> Vec2 {
    let sx = sanitize_axis(x);
    let sy = sanitize_axis(y);
    let r = (sx * sx + sy * sy).sqrt();
    let dz = clamp(deadzone, 0.0, 0.95);
    if r <= dz || r <= 1e-6 {
        return Vec2::ZERO;
    }
    let r_clamped = r.min(1.0);
    let r_scaled = (r_clamped - dz) / (1.0 - dz);
    let scale = r_scaled / r;
    Vec2::new(sx * scale, sy * scale)
}

/// Applies radial deadzone (`0.14`) followed by a monotonic non-linear precision aim curve
/// (`r_scaled.powf(2.15)`) with a smooth C1 outer-rim boost (`r_scaled > 0.92`) for snappy turns.
#[inline(never)]
pub fn apply_aim_response_curve(x: f32, y: f32) -> Vec2 {
    let dz = apply_radial_deadzone(x, y, STICK_DEADZONE);
    let r = dz.length();
    if r <= 1e-6 {
        return Vec2::ZERO;
    }
    let mut r_out = r.powf(AIM_CURVE_EXPONENT);
    if r > AIM_BOOST_START {
        let boost_t = clamp((r - AIM_BOOST_START) / (1.0 - AIM_BOOST_START), 0.0, 1.0);
        r_out *= 1.0 + AIM_BOOST_GAIN * boost_t * boost_t;
    }
    dz * (r_out / r)
}

/// Returns the smooth gamepad ADS sensitivity multiplier (`1.0` hip-fire -> `0.55` full ADS).
#[inline]
pub fn ads_sensitivity_scale(ads_factor: f32) -> f32 {
    lerp(1.0, ADS_SENSITIVITY_SCALE, clamp(ads_factor, 0.0, 1.0))
}

/// Evaluates trigger digital-action hysteresis (`press > 0.25`, `release < 0.15`).
#[inline]
pub fn update_trigger_hysteresis(value: f32, was_held: bool) -> bool {
    if !value.is_finite() {
        return false;
    }
    if was_held {
        value >= TRIGGER_RELEASE_THRESHOLD
    } else {
        value > TRIGGER_PRESS_THRESHOLD
    }
}

/// Processed controller state stored inside `InputState` with zero heap allocations.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GamepadState {
    pub connected: bool,
    pub move_stick: Vec2,
    pub look_stick: Vec2,
    pub lt: f32,
    pub rt: f32,
    down_mask: u16,
    pressed_mask: u16,
    stick_nav_dir: i8,
    stick_nav_pressed: i8,
}

impl GamepadState {
    /// Updates processed sticks, triggers, and rising-edge button latches from a raw snapshot.
    /// Returns `true` if any active controller input was detected.
    /// When `!snap.connected`, immediately zeroes all axes and buttons to prevent stuck inputs.
    #[inline(never)]
    pub fn update(&mut self, snap: &GamepadSnapshot) -> bool {
        if !snap.connected {
            *self = Self::default();
            return false;
        }
        self.connected = true;
        self.move_stick = apply_radial_deadzone(snap.lx, snap.ly, STICK_DEADZONE);
        self.look_stick = apply_aim_response_curve(snap.rx, snap.ry);
        self.lt = sanitize_trigger(snap.lt);
        self.rt = sanitize_trigger(snap.rt);

        let lt_held = update_trigger_hysteresis(self.lt, self.down(GamepadButton::Lt));
        let rt_held = update_trigger_hysteresis(self.rt, self.down(GamepadButton::Rt));

        let mut cur: u16 = 0;
        let bits: [(bool, GamepadButton); 16] = [
            (snap.a, GamepadButton::A),
            (snap.b, GamepadButton::B),
            (snap.x, GamepadButton::X),
            (snap.y, GamepadButton::Y),
            (snap.lb, GamepadButton::Lb),
            (snap.rb, GamepadButton::Rb),
            (snap.l3, GamepadButton::L3),
            (snap.r3, GamepadButton::R3),
            (snap.dpad_up, GamepadButton::DpadUp),
            (snap.dpad_down, GamepadButton::DpadDown),
            (snap.dpad_left, GamepadButton::DpadLeft),
            (snap.dpad_right, GamepadButton::DpadRight),
            (snap.menu, GamepadButton::Menu),
            (snap.view, GamepadButton::View),
            (lt_held, GamepadButton::Lt),
            (rt_held, GamepadButton::Rt),
        ];
        for (pressed, btn) in bits {
            if pressed {
                cur |= btn as u16;
            }
        }

        // Latch rising edges via bitwise OR so 120Hz+ polling never drops presses between 60Hz ticks.
        self.pressed_mask |= cur & !self.down_mask;
        self.down_mask = cur;

        // Hysteresis-debounced Left Stick horizontal nudge for Redeployment CP cycling.
        let next_nav = if self.stick_nav_dir == 0 {
            if self.move_stick.x > STICK_NAV_PRESS {
                1
            } else if self.move_stick.x < -STICK_NAV_PRESS {
                -1
            } else {
                0
            }
        } else if self.stick_nav_dir > 0 && self.move_stick.x >= STICK_NAV_RELEASE {
            1
        } else if self.stick_nav_dir < 0 && self.move_stick.x <= -STICK_NAV_RELEASE {
            -1
        } else {
            0
        };
        if next_nav != 0 && next_nav != self.stick_nav_dir {
            self.stick_nav_pressed = next_nav;
        }
        self.stick_nav_dir = next_nav;

        cur != 0
            || self.move_stick.length_sq() > 1e-6
            || self.look_stick.length_sq() > 1e-6
            || self.lt > 0.10
            || self.rt > 0.10
    }

    #[inline]
    pub fn clear_edges(&mut self) {
        self.pressed_mask = 0;
        self.stick_nav_pressed = 0;
    }

    #[inline]
    pub fn clear_held(&mut self) {
        let was_connected = self.connected;
        *self = Self::default();
        self.connected = was_connected;
    }

    #[inline]
    pub fn down(&self, btn: GamepadButton) -> bool {
        (self.down_mask & (btn as u16)) != 0
    }

    #[inline]
    pub fn pressed(&self, btn: GamepadButton) -> bool {
        (self.pressed_mask & (btn as u16)) != 0
    }

    #[inline]
    pub fn stick_nav_left_pressed(&self) -> bool {
        self.stick_nav_pressed < 0
    }

    #[inline]
    pub fn stick_nav_right_pressed(&self) -> bool {
        self.stick_nav_pressed > 0
    }
}

#[cfg(target_os = "macos")]
mod macos_gc {
    use core::mem::transmute;

    use crate::platform::objc::{
        AutoreleasePool, Class, Id, Sel, cls, msg_id, msg_id_usize, msg_u8, msg_usize,
        objc_msgSend, sel,
    };

    use super::{GamepadSnapshot, InputState};

    #[link(name = "GameController", kind = "framework")]
    unsafe extern "C" {}

    #[inline]
    unsafe fn msg_f32(obj: Id, s: Sel) -> f32 {
        let f: unsafe extern "C" fn(Id, Sel) -> f32 =
            unsafe { transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) }
    }

    #[inline]
    unsafe fn responds_to(obj: Id, sel_responds: Sel, target: Sel) -> bool {
        if obj.is_null() {
            return false;
        }
        let f: unsafe extern "C" fn(Id, Sel, Sel) -> u8 =
            unsafe { transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel_responds, target) != 0 }
    }

    /// Zero-allocation native macOS `GameController.framework` poller with cached ObjC selectors.
    pub struct GamepadPoller {
        cls_gc_controller: Class,
        sel_controllers: Sel,
        sel_count: Sel,
        sel_object_at_index: Sel,
        sel_extended_gamepad: Sel,
        sel_responds: Sel,
        sel_left_thumbstick: Sel,
        sel_right_thumbstick: Sel,
        sel_dpad: Sel,
        sel_x_axis: Sel,
        sel_y_axis: Sel,
        sel_value: Sel,
        sel_is_pressed: Sel,
        sel_left_trigger: Sel,
        sel_right_trigger: Sel,
        sel_left_shoulder: Sel,
        sel_right_shoulder: Sel,
        sel_button_a: Sel,
        sel_button_b: Sel,
        sel_button_x: Sel,
        sel_button_y: Sel,
        sel_up: Sel,
        sel_down: Sel,
        sel_left: Sel,
        sel_right: Sel,
        sel_button_menu: Sel,
        sel_button_options: Sel,
        sel_left_thumbstick_btn: Sel,
        sel_right_thumbstick_btn: Sel,
    }

    impl GamepadPoller {
        pub fn new() -> Self {
            Self {
                cls_gc_controller: cls(c"GCController"),
                sel_controllers: sel(c"controllers"),
                sel_count: sel(c"count"),
                sel_object_at_index: sel(c"objectAtIndex:"),
                sel_extended_gamepad: sel(c"extendedGamepad"),
                sel_responds: sel(c"respondsToSelector:"),
                sel_left_thumbstick: sel(c"leftThumbstick"),
                sel_right_thumbstick: sel(c"rightThumbstick"),
                sel_dpad: sel(c"dpad"),
                sel_x_axis: sel(c"xAxis"),
                sel_y_axis: sel(c"yAxis"),
                sel_value: sel(c"value"),
                sel_is_pressed: sel(c"isPressed"),
                sel_left_trigger: sel(c"leftTrigger"),
                sel_right_trigger: sel(c"rightTrigger"),
                sel_left_shoulder: sel(c"leftShoulder"),
                sel_right_shoulder: sel(c"rightShoulder"),
                sel_button_a: sel(c"buttonA"),
                sel_button_b: sel(c"buttonB"),
                sel_button_x: sel(c"buttonX"),
                sel_button_y: sel(c"buttonY"),
                sel_up: sel(c"up"),
                sel_down: sel(c"down"),
                sel_left: sel(c"left"),
                sel_right: sel(c"right"),
                sel_button_menu: sel(c"buttonMenu"),
                sel_button_options: sel(c"buttonOptions"),
                sel_left_thumbstick_btn: sel(c"leftThumbstickButton"),
                sel_right_thumbstick_btn: sel(c"rightThumbstickButton"),
            }
        }

        #[inline]
        unsafe fn read_btn(&self, parent: Id, getter: Sel) -> bool {
            if parent.is_null() {
                return false;
            }
            let btn = unsafe { msg_id(parent, getter) };
            !btn.is_null() && unsafe { msg_u8(btn, self.sel_is_pressed) != 0 }
        }

        #[inline]
        unsafe fn read_opt_btn(&self, parent: Id, getter: Sel) -> bool {
            if !unsafe { responds_to(parent, self.sel_responds, getter) } {
                return false;
            }
            unsafe { self.read_btn(parent, getter) }
        }

        #[inline]
        unsafe fn read_val(&self, parent: Id, getter: Sel) -> f32 {
            if parent.is_null() {
                return 0.0;
            }
            let elem = unsafe { msg_id(parent, getter) };
            if elem.is_null() {
                0.0
            } else {
                unsafe { msg_f32(elem, self.sel_value) }
            }
        }

        #[inline]
        unsafe fn read_stick(&self, eg: Id, getter: Sel) -> (f32, f32) {
            let stick = unsafe { msg_id(eg, getter) };
            if stick.is_null() {
                return (0.0, 0.0);
            }
            (unsafe { self.read_val(stick, self.sel_x_axis) }, unsafe {
                self.read_val(stick, self.sel_y_axis)
            })
        }

        /// Queries `[GCController controllers]` and reads the first connected `extendedGamepad`.
        #[inline(never)]
        pub fn poll_snapshot(&self) -> GamepadSnapshot {
            if self.cls_gc_controller.is_null() {
                return GamepadSnapshot::default();
            }
            let _pool = AutoreleasePool::new();
            unsafe {
                let list = msg_id(self.cls_gc_controller, self.sel_controllers);
                if list.is_null() {
                    return GamepadSnapshot::default();
                }
                let count = msg_usize(list, self.sel_count);
                let mut eg = crate::platform::objc::NIL;
                for i in 0..count {
                    let ctrl = msg_id_usize(list, self.sel_object_at_index, i);
                    if ctrl.is_null() {
                        continue;
                    }
                    let cand = msg_id(ctrl, self.sel_extended_gamepad);
                    if !cand.is_null() {
                        eg = cand;
                        break;
                    }
                }
                if eg.is_null() {
                    return GamepadSnapshot::default();
                }

                let (lx, ly) = self.read_stick(eg, self.sel_left_thumbstick);
                let (rx, ry) = self.read_stick(eg, self.sel_right_thumbstick);
                let dpad = msg_id(eg, self.sel_dpad);

                GamepadSnapshot {
                    connected: true,
                    lx,
                    ly,
                    rx,
                    ry,
                    lt: self.read_val(eg, self.sel_left_trigger),
                    rt: self.read_val(eg, self.sel_right_trigger),
                    a: self.read_btn(eg, self.sel_button_a),
                    b: self.read_btn(eg, self.sel_button_b),
                    x: self.read_btn(eg, self.sel_button_x),
                    y: self.read_btn(eg, self.sel_button_y),
                    lb: self.read_btn(eg, self.sel_left_shoulder),
                    rb: self.read_btn(eg, self.sel_right_shoulder),
                    l3: self.read_opt_btn(eg, self.sel_left_thumbstick_btn),
                    r3: self.read_opt_btn(eg, self.sel_right_thumbstick_btn),
                    dpad_up: self.read_btn(dpad, self.sel_up),
                    dpad_down: self.read_btn(dpad, self.sel_down),
                    dpad_left: self.read_btn(dpad, self.sel_left),
                    dpad_right: self.read_btn(dpad, self.sel_right),
                    menu: self.read_opt_btn(eg, self.sel_button_menu),
                    view: self.read_opt_btn(eg, self.sel_button_options),
                }
            }
        }

        #[inline]
        pub fn poll(&self, input: &mut InputState) {
            let snap = self.poll_snapshot();
            input.apply_gamepad_snapshot(&snap);
        }
    }

    impl Default for GamepadPoller {
        fn default() -> Self {
            Self::new()
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod fallback_gc {
    use super::{GamepadSnapshot, InputState};

    #[derive(Default)]
    pub struct GamepadPoller;

    impl GamepadPoller {
        pub fn new() -> Self {
            Self
        }

        pub fn poll_snapshot(&self) -> GamepadSnapshot {
            GamepadSnapshot::default()
        }

        pub fn poll(&self, input: &mut InputState) {
            input.apply_gamepad_snapshot(&GamepadSnapshot::default());
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos_gc::GamepadPoller;

#[cfg(not(target_os = "macos"))]
pub use fallback_gc::GamepadPoller;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radial_deadzone_filters_rescales_and_normalizes_diagonals() {
        assert_eq!(apply_radial_deadzone(0.0, 0.0, STICK_DEADZONE), Vec2::ZERO);
        assert_eq!(apply_radial_deadzone(0.13, 0.0, STICK_DEADZONE), Vec2::ZERO);
        assert_eq!(
            apply_radial_deadzone(0.0, -0.13, STICK_DEADZONE),
            Vec2::ZERO
        );
        // Diagonal inside circle (0.09^2 + 0.09^2 = 0.0162 < 0.14^2 = 0.0196)
        assert_eq!(
            apply_radial_deadzone(0.09, -0.09, STICK_DEADZONE),
            Vec2::ZERO
        );

        // Smooth midpoint rescaling: (0.57 - 0.14) / (1.0 - 0.14) == 0.50
        let mid = apply_radial_deadzone(0.57, 0.0, STICK_DEADZONE);
        assert!((mid.x - 0.50).abs() < 1e-5 && mid.y.abs() < 1e-6);

        // Full cardinal deflection reaches exact 1.0
        let full = apply_radial_deadzone(0.0, -1.0, STICK_DEADZONE);
        assert!(full.x.abs() < 1e-6 && (full.y + 1.0).abs() < 1e-5);

        // Square-gate diagonal (1.0, 1.0) normalizes so |v| <= 1.0
        let diag = apply_radial_deadzone(1.0, 1.0, STICK_DEADZONE);
        assert!(
            diag.length() <= 1.0 + 1e-5 && diag.length() >= 0.999,
            "diagonal length was {}",
            diag.length()
        );
        assert!((diag.x - diag.y).abs() < 1e-5);

        // Non-finite inputs sanitize safely to zero
        assert_eq!(
            apply_radial_deadzone(f32::NAN, f32::INFINITY, STICK_DEADZONE),
            Vec2::ZERO
        );
    }

    #[test]
    fn aim_response_curve_is_monotonic_sign_preserving_and_ads_scaled() {
        assert_eq!(apply_aim_response_curve(0.10, -0.08), Vec2::ZERO);

        let mut prev = 0.0f32;
        for step in 15..=100 {
            let raw = (step as f32) * 0.01;
            let pos = apply_aim_response_curve(raw, 0.0);
            let neg = apply_aim_response_curve(-raw, 0.0);
            assert!(pos.x > prev, "curve must be strictly monotonic at {raw}");
            assert!(
                (pos.x + neg.x).abs() < 1e-6,
                "curve must be symmetric/sign-preserving at {raw}"
            );
            prev = pos.x;
        }

        // Precision near center (small deflection < linear) + snappy boost at full deflection (> 1.0)
        let fine = apply_aim_response_curve(0.57, 0.0);
        assert!(
            fine.x > 0.15 && fine.x < 0.30,
            "expected fine precision curve at midpoint (0.5^2.15 ~ 0.225), got {}",
            fine.x
        );
        let max_turn = apply_aim_response_curve(1.0, 0.0);
        assert!(
            max_turn.x > 1.30 && max_turn.x <= 1.36,
            "expected snappy boost at full deflection, got {}",
            max_turn.x
        );

        // ADS sensitivity scaling: 1.0 hip-fire -> 0.55 full ADS
        assert!((ads_sensitivity_scale(0.0) - 1.0).abs() < 1e-6);
        assert!((ads_sensitivity_scale(1.0) - 0.55).abs() < 1e-6);
        assert!((ads_sensitivity_scale(0.5) - 0.775).abs() < 1e-6);
    }

    #[test]
    fn trigger_hysteresis_prevents_chatter_and_hot_plug_zeroes_state() {
        assert!(!update_trigger_hysteresis(0.20, false));
        assert!(update_trigger_hysteresis(0.30, false));
        assert!(update_trigger_hysteresis(0.18, true));
        assert!(!update_trigger_hysteresis(0.10, true));
        assert!(!update_trigger_hysteresis(f32::NAN, true));

        let mut gs = GamepadState::default();
        let active = gs.update(&GamepadSnapshot {
            connected: true,
            lx: 0.8,
            ly: -0.6,
            rx: 0.7,
            ry: 0.4,
            lt: 0.30,
            rt: 0.85,
            a: true,
            rb: true,
            ..GamepadSnapshot::default()
        });
        assert!(active);
        assert!(gs.connected);
        assert!(gs.down(GamepadButton::A));
        assert!(gs.pressed(GamepadButton::A));
        assert!(gs.down(GamepadButton::Lt));
        assert!(gs.down(GamepadButton::Rt));
        assert!(gs.move_stick.length() > 0.5);

        // Holding across a second poll before clear_edges keeps pressed latch intact (120Hz safety)
        gs.update(&GamepadSnapshot {
            connected: true,
            lt: 0.18,
            rt: 0.85,
            a: true,
            ..GamepadSnapshot::default()
        });
        assert!(gs.pressed(GamepadButton::A));
        assert!(gs.down(GamepadButton::Lt));
        gs.clear_edges();
        assert!(!gs.pressed(GamepadButton::A));
        assert!(gs.down(GamepadButton::A));

        // Hot-plug disconnect immediately zeroes every axis and button so nothing can stick!
        let active_after = gs.update(&GamepadSnapshot::default());
        assert!(!active_after);
        assert!(!gs.connected);
        assert_eq!(gs.move_stick, Vec2::ZERO);
        assert_eq!(gs.look_stick, Vec2::ZERO);
        assert_eq!(gs.lt, 0.0);
        assert_eq!(gs.rt, 0.0);
        assert!(!gs.down(GamepadButton::A));
        assert!(!gs.down(GamepadButton::Rt));
        assert!(!gs.down(GamepadButton::Lt));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_gamecontroller_poller_smoke_test_runs_safely_without_hardware() {
        let poller = GamepadPoller::new();
        let snap = poller.poll_snapshot();
        assert!(snap.lx.is_finite() && snap.ly.is_finite());
        assert!(snap.rx.is_finite() && snap.ry.is_finite());
        assert!(snap.lt.is_finite() && snap.rt.is_finite());
    }
}
