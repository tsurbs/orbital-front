use crate::math::Vec2;
use crate::platform::gamepad::{GamepadButton, GamepadSnapshot, GamepadState};

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    W = 0,
    A = 1,
    S = 2,
    D = 3,
    Q = 4,
    E = 5,
    R = 6,
    V = 7,
    C = 8,
    G = 9,
    Space = 10,
    Shift = 11,
    Ctrl = 12,
    Tab = 13,
    Enter = 14,
    Escape = 15,
    F3 = 16,
    Num1 = 17,
    Num2 = 18,
    Num3 = 19,
    Num4 = 20,
    Left = 21,
    Right = 22,
    Up = 23,
    Down = 24,
    F = 25,
    I = 26,
    J = 27,
    K = 28,
    L = 29,
    Z = 30,
    Alt = 31,
    BracketLeft = 32,
    BracketRight = 33,
    T = 34,
    P = 35,
    N = 36,
    B = 37,
    M = 38,
    Num5 = 39,
    Num6 = 40,
    H = 41,
    X = 42,
}

impl Key {
    pub const COUNT: usize = 43;

    pub const ALL: [Self; Self::COUNT] = [
        Self::W,
        Self::A,
        Self::S,
        Self::D,
        Self::Q,
        Self::E,
        Self::R,
        Self::V,
        Self::C,
        Self::G,
        Self::Space,
        Self::Shift,
        Self::Ctrl,
        Self::Tab,
        Self::Enter,
        Self::Escape,
        Self::F3,
        Self::Num1,
        Self::Num2,
        Self::Num3,
        Self::Num4,
        Self::Left,
        Self::Right,
        Self::Up,
        Self::Down,
        Self::F,
        Self::I,
        Self::J,
        Self::K,
        Self::L,
        Self::Z,
        Self::Alt,
        Self::BracketLeft,
        Self::BracketRight,
        Self::T,
        Self::P,
        Self::N,
        Self::B,
        Self::M,
        Self::Num5,
        Self::Num6,
        Self::H,
        Self::X,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone)]
pub struct InputState {
    pub keys_down: [bool; Key::COUNT],
    pub keys_pressed: [bool; Key::COUNT],
    pub mouse_delta: Vec2,
    pub mouse_pos: Vec2,
    pub mouse_left_down: bool,
    pub mouse_left_pressed: bool,
    pub mouse_right_down: bool,
    pub mouse_right_pressed: bool,
    pub mouse_middle_down: bool,
    pub mouse_middle_pressed: bool,
    pub scroll_delta: f32,
    #[allow(dead_code)]
    pub scroll_delta_x: f32,
    #[allow(dead_code)]
    pub has_precise_scroll: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub cursor_locked: bool,
    pub gamepad: GamepadState,
    pub gamepad_connected: bool,
    pub using_gamepad: bool,
    /// True when the active input mode is mobile touch (Web PWA touch or Native Android touch).
    pub using_touch: bool,
    /// True on desktop/macOS or when a physical hardware keyboard is connected/used on mobile (PRD 064).
    pub has_hardware_keyboard: bool,
    /// Smooth analog touch-joystick movement (`x = strafe`, `y = forward`) in unit disk (PRD 057).
    pub touch_move: Vec2,
    // Fixed-size zero-alloc ASCII text input for Online Lobby room-code typing (PRD 048)
    pub typed_chars: [u8; 8],
    pub typed_len: u8,
    pub backspace_pressed: bool,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            keys_down: [false; Key::COUNT],
            keys_pressed: [false; Key::COUNT],
            mouse_delta: Vec2::ZERO,
            mouse_pos: Vec2::ZERO,
            mouse_left_down: false,
            mouse_left_pressed: false,
            mouse_right_down: false,
            mouse_right_pressed: false,
            mouse_middle_down: false,
            mouse_middle_pressed: false,
            scroll_delta: 0.0,
            scroll_delta_x: 0.0,
            has_precise_scroll: false,
            window_width: 1280,
            window_height: 720,
            cursor_locked: false,
            gamepad: GamepadState::default(),
            gamepad_connected: false,
            using_gamepad: false,
            using_touch: false,
            has_hardware_keyboard: !cfg!(target_os = "android"),
            touch_move: Vec2::ZERO,
            typed_chars: [0; 8],
            typed_len: 0,
            backspace_pressed: false,
        }
    }
}

#[inline]
fn set_button_edge(down_slot: &mut bool, pressed_slot: &mut bool, using_gp: &mut bool, down: bool) {
    if down {
        if !*down_slot {
            *pressed_slot = true;
        }
        *using_gp = false;
    }
    *down_slot = down;
}

impl InputState {
    /// Clears one-frame transient flags (`pressed`, `mouse_delta`, `scroll_delta`, `scroll_delta_x`).
    /// Note: `has_precise_scroll` stays latched once precise trackpad scrolling is observed.
    pub fn begin_frame(&mut self) {
        self.keys_pressed = [false; Key::COUNT];
        self.mouse_delta = Vec2::ZERO;
        self.mouse_left_pressed = false;
        self.mouse_right_pressed = false;
        self.mouse_middle_pressed = false;
        self.scroll_delta = 0.0;
        self.scroll_delta_x = 0.0;
        self.gamepad.clear_edges();
        self.typed_len = 0;
        self.backspace_pressed = false;
    }

    /// Appends a sanitized uppercase ASCII room/callsign character (`A-Z`, `0-9`, `-`, `_`).
    #[inline]
    pub fn push_typed_ascii(&mut self, b: u8) {
        let clean = match b {
            b'a'..=b'z' => b - 32,
            b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => b,
            _ => return,
        };
        let idx = self.typed_len as usize;
        if idx < self.typed_chars.len() {
            self.typed_chars[idx] = clean;
            self.typed_len += 1;
        }
    }

    #[inline]
    pub fn typed_slice(&self) -> &[u8] {
        &self.typed_chars[..(self.typed_len as usize).min(self.typed_chars.len())]
    }

    /// Clears all held keys, mouse buttons, and per-frame deltas (e.g. when the window loses focus).
    #[allow(dead_code)]
    pub fn clear_held_inputs(&mut self) {
        self.begin_frame();
        self.keys_down = [false; Key::COUNT];
        self.mouse_left_down = false;
        self.mouse_right_down = false;
        self.mouse_middle_down = false;
        self.gamepad.clear_held();
        self.touch_move = Vec2::ZERO;
    }

    /// Returns `true` when aim assist is permitted (Controller or Mobile Touch; never Mouse/KB).
    #[inline]
    pub fn aim_assist_eligible(&self) -> bool {
        self.using_gamepad || self.using_touch
    }

    /// Updates physical hardware keyboard presence/activity (PRD 064).
    /// When `connected` is `true`, clears `using_touch` so keyboard prompts & Controls tab appear.
    /// When `connected` is `false`, clears `has_hardware_keyboard` and restores touch mode if no gamepad is active.
    #[allow(dead_code)]
    #[inline]
    pub fn set_hardware_keyboard(&mut self, connected: bool) {
        self.has_hardware_keyboard = connected;
        if connected {
            self.using_touch = false;
            self.using_gamepad = false;
        } else if !self.using_gamepad {
            self.using_touch = true;
        }
    }

    /// Updates touch input-mode flag (`true` enters touch mode and clears `using_gamepad`;
    /// `false` clears `using_touch` for genuine desktop mouse/keyboard input).
    #[inline]
    pub fn set_touch_mode(&mut self, active: bool) {
        self.using_touch = active;
        if active {
            self.using_gamepad = false;
        }
    }

    /// Sets smooth analog mobile touch-joystick movement (`strafe` right +, `forward` up +)
    /// without tripping `using_gamepad` so HUD prompts never flicker to Xbox glyphs.
    #[allow(dead_code)]
    #[inline]
    pub fn set_touch_move(&mut self, active: bool, strafe: f32, forward: f32) {
        if !active {
            self.touch_move = Vec2::ZERO;
            return;
        }
        self.using_touch = true;
        self.using_gamepad = false;
        let clamp_finite = |v: f32| {
            if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        };
        let mut v = Vec2::new(clamp_finite(strafe), clamp_finite(forward));
        let len_sq = v.length_squared();
        if len_sq > 1.0 {
            v /= len_sq.sqrt();
        }
        self.touch_move = v;
    }

    /// Applies a polled (or virtual test) Xbox controller snapshot and updates input-mode flags.
    #[inline(never)]
    pub fn apply_gamepad_snapshot(&mut self, snap: &GamepadSnapshot) {
        let active = self.gamepad.update(snap);
        self.gamepad_connected = self.gamepad.connected;
        if !self.gamepad_connected {
            self.using_gamepad = false;
        } else if active {
            self.using_gamepad = true;
            self.using_touch = false;
        }
    }

    #[inline]
    pub fn set_key(&mut self, key: Key, down: bool) {
        let idx = key.index();
        set_button_edge(
            &mut self.keys_down[idx],
            &mut self.keys_pressed[idx],
            &mut self.using_gamepad,
            down,
        );
    }

    #[inline]
    pub fn set_mouse_left(&mut self, down: bool) {
        set_button_edge(
            &mut self.mouse_left_down,
            &mut self.mouse_left_pressed,
            &mut self.using_gamepad,
            down,
        );
    }

    #[inline]
    pub fn set_mouse_right(&mut self, down: bool) {
        set_button_edge(
            &mut self.mouse_right_down,
            &mut self.mouse_right_pressed,
            &mut self.using_gamepad,
            down,
        );
    }

    #[inline]
    pub fn set_mouse_middle(&mut self, down: bool) {
        set_button_edge(
            &mut self.mouse_middle_down,
            &mut self.mouse_middle_pressed,
            &mut self.using_gamepad,
            down,
        );
    }

    #[inline]
    pub fn is_down(&self, key: Key) -> bool {
        self.keys_down[key.index()]
    }

    #[inline]
    pub fn just_pressed(&self, key: Key) -> bool {
        self.keys_pressed[key.index()]
    }

    #[allow(dead_code)]
    #[inline]
    pub fn primary_fire_down(&self) -> bool {
        self.mouse_left_down || self.is_down(Key::F) || self.gamepad.down(GamepadButton::Rt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn primary_fire_pressed(&self) -> bool {
        self.mouse_left_pressed
            || self.just_pressed(Key::F)
            || self.gamepad.pressed(GamepadButton::Rt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_aim_down(&self) -> bool {
        self.mouse_right_down
            || self.is_down(Key::Z)
            || self.is_down(Key::Alt)
            || self.gamepad.down(GamepadButton::Lt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_aim_pressed(&self) -> bool {
        self.mouse_right_pressed
            || self.just_pressed(Key::Z)
            || self.just_pressed(Key::Alt)
            || self.gamepad.pressed(GamepadButton::Lt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_missile_pressed(&self) -> bool {
        self.mouse_right_pressed
            || self.just_pressed(Key::Q)
            || self.just_pressed(Key::G)
            || self.gamepad.pressed(GamepadButton::Rb)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn interact_pressed(&self) -> bool {
        self.just_pressed(Key::E) || self.gamepad.pressed(GamepadButton::X)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn target_lock_pressed(&self) -> bool {
        self.just_pressed(Key::X) || self.gamepad.pressed(GamepadButton::Y)
    }

    /// Returns `(yaw_right, pitch_up)` in `[-1.0, 1.0]` combining Arrow keys and `I/J/K/L`.
    #[allow(dead_code)]
    #[inline]
    pub fn look_keyboard_axis(&self) -> Vec2 {
        let axis = |pos: bool, neg: bool| f32::from(pos) - f32::from(neg);
        Vec2::new(
            axis(
                self.is_down(Key::Right) || self.is_down(Key::L),
                self.is_down(Key::Left) || self.is_down(Key::J),
            ),
            axis(
                self.is_down(Key::Up) || self.is_down(Key::I),
                self.is_down(Key::Down) || self.is_down(Key::K),
            ),
        )
    }
}
