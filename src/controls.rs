//! Zero-allocation mappable control bindings, input tuning, conflict-swapping rebind
//! helpers, and compact pure-ASCII persistence (PRD 055).

use crate::math::{Vec2, clamp};
use crate::platform::gamepad::{
    GamepadButton, STICK_DEADZONE, apply_aim_response_curve_with_deadzone, apply_radial_deadzone,
};
use crate::types::{InputState, Key};

pub const SENS_MIN: f32 = 0.40;
pub const SENS_MAX: f32 = 2.50;
pub const SENS_DEFAULT: f32 = 1.00;
pub const DEADZONE_MIN: f32 = 0.05;
pub const DEADZONE_MAX: f32 = 0.35;
pub const DEADZONE_DEFAULT: f32 = STICK_DEADZONE;

/// Configurable aim-assist strength for Controller and Mobile Touch players (PRD 060).
/// Mouse & Keyboard is always 100% pure regardless of this setting.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AimAssistLevel {
    Off = 0,
    Light = 1,
    #[default]
    Standard = 2,
    Strong = 3,
}

impl AimAssistLevel {
    pub const DEFAULT: Self = Self::Standard;

    pub const ALL: [Self; 4] = [Self::Off, Self::Light, Self::Standard, Self::Strong];

    /// Overall aim-assist strength multiplier (`0.0`, `0.55`, `1.0`, `1.35`).
    #[inline]
    pub const fn strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Light => 0.55,
            Self::Standard => 1.0,
            Self::Strong => 1.35,
        }
    }

    /// Minimum crosshair speed multiplier directly on an infantry target.
    #[inline]
    pub const fn min_slowdown(self) -> f32 {
        match self {
            Self::Off => 1.0,
            Self::Light => 0.72,
            Self::Standard => 0.52,
            Self::Strong => 0.42,
        }
    }

    /// Relative multiplier for ADS initial snap angular coverage.
    #[inline]
    pub const fn snap_scale(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Light => 0.55,
            Self::Standard => 1.0,
            Self::Strong => 1.25,
        }
    }

    /// Relative multiplier for subtle bullet-magnetism cone half-angle.
    #[inline]
    pub const fn magnetism_scale(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Light => 0.60,
            Self::Standard => 1.0,
            Self::Strong => 1.30,
        }
    }

    /// Pure uppercase ASCII (`32..=95`) display label.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Light => "LIGHT",
            Self::Standard => "STANDARD",
            Self::Strong => "STRONG",
        }
    }

    #[inline]
    pub const fn config_token(self) -> &'static str {
        self.label()
    }

    #[inline(never)]
    pub fn from_config_token(tok: &str) -> Option<Self> {
        match tok {
            "OFF" => Some(Self::Off),
            "LIGHT" => Some(Self::Light),
            "STANDARD" => Some(Self::Standard),
            "STRONG" => Some(Self::Strong),
            _ => None,
        }
    }

    /// Steps cleanly through `[Off, Light, Standard, Strong]` wrapping around modulo 4.
    #[inline]
    pub const fn step(self, delta: i8) -> Self {
        let cur = self as i8;
        let next = (cur + delta).rem_euclid(4) as usize;
        Self::ALL[next]
    }
}

/// Core gameplay actions remappable across both Controller and Keyboard/Mouse.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameAction {
    Fire = 0,
    ZoomAds = 1,
    Secondary = 2,
    JumpJet = 3,
    DodgeRoll = 4,
    Interact = 5,
    TargetLock = 6,
    Sprint = 7,
    SwapWeapon = 8,
    MapToggle = 9,
}

impl GameAction {
    pub const COUNT: usize = 10;

    pub const ALL: [Self; Self::COUNT] = [
        Self::Fire,
        Self::ZoomAds,
        Self::Secondary,
        Self::JumpJet,
        Self::DodgeRoll,
        Self::Interact,
        Self::TargetLock,
        Self::Sprint,
        Self::SwapWeapon,
        Self::MapToggle,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Option<Self> {
        if idx < Self::COUNT {
            Some(Self::ALL[idx])
        } else {
            None
        }
    }

    /// Pure uppercase ASCII (`32..=95`) display name shown in the Controls overlay.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fire => "PRIMARY FIRE",
            Self::ZoomAds => "ZOOM / ADS",
            Self::Secondary => "SECONDARY / ORDNANCE",
            Self::JumpJet => "JUMP / JETPACK",
            Self::DodgeRoll => "DODGE / ROLL",
            Self::Interact => "BOARD / INTERACT",
            Self::TargetLock => "TARGET LOCK",
            Self::Sprint => "SPRINT / BOOST",
            Self::SwapWeapon => "SWAP WEAPON",
            Self::MapToggle => "TACTICAL MAP",
        }
    }

    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Fire => "FIRE",
            Self::ZoomAds => "ZOOM",
            Self::Secondary => "SECONDARY",
            Self::JumpJet => "JUMP",
            Self::DodgeRoll => "DODGE",
            Self::Interact => "INTERACT",
            Self::TargetLock => "LOCK",
            Self::Sprint => "SPRINT",
            Self::SwapWeapon => "SWAP",
            Self::MapToggle => "MAP",
        }
    }

    #[inline(never)]
    pub fn from_config_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|&action| action.config_key() == key)
    }
}

/// Keyboard key or mouse button binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyOrMouse {
    Key(Key),
    MouseLeft,
    MouseRight,
    MouseMiddle,
}

impl KeyOrMouse {
    /// Pure uppercase ASCII (`32..=95`) badge label for HUD rendering.
    #[inline(never)]
    pub const fn label(self) -> &'static str {
        match self {
            Self::MouseLeft => "LMB",
            Self::MouseRight => "RMB",
            Self::MouseMiddle => "MMB",
            Self::Key(k) => key_label(k),
        }
    }

    #[inline(never)]
    pub const fn config_token(self) -> &'static str {
        match self {
            Self::MouseLeft => "LMB",
            Self::MouseRight => "RMB",
            Self::MouseMiddle => "MMB",
            Self::Key(Key::BracketLeft) => "LBRACKET",
            Self::Key(Key::BracketRight) => "RBRACKET",
            Self::Key(k) => key_label(k),
        }
    }

    #[inline(never)]
    pub fn from_config_token(tok: &str) -> Option<Self> {
        match tok {
            "LMB" => Some(Self::MouseLeft),
            "RMB" => Some(Self::MouseRight),
            "MMB" => Some(Self::MouseMiddle),
            "LBRACKET" => Some(Self::Key(Key::BracketLeft)),
            "RBRACKET" => Some(Self::Key(Key::BracketRight)),
            _ => {
                for &k in &Key::ALL {
                    if k != Key::Escape && k != Key::F3 && key_label(k) == tok {
                        return Some(Self::Key(k));
                    }
                }
                None
            }
        }
    }

    #[inline]
    pub fn is_down(self, input: &InputState) -> bool {
        match self {
            Self::Key(k) => input.is_down(k),
            Self::MouseLeft => input.mouse_left_down,
            Self::MouseRight => input.mouse_right_down,
            Self::MouseMiddle => input.mouse_middle_down,
        }
    }

    #[inline]
    pub fn is_pressed(self, input: &InputState) -> bool {
        match self {
            Self::Key(k) => input.just_pressed(k),
            Self::MouseLeft => input.mouse_left_pressed,
            Self::MouseRight => input.mouse_right_pressed,
            Self::MouseMiddle => input.mouse_middle_pressed,
        }
    }
}

/// Pure uppercase ASCII (`32..=95`) label for every supported `Key`.
pub const fn key_label(key: Key) -> &'static str {
    match key {
        Key::W => "W",
        Key::A => "A",
        Key::S => "S",
        Key::D => "D",
        Key::Q => "Q",
        Key::E => "E",
        Key::R => "R",
        Key::V => "V",
        Key::C => "C",
        Key::G => "G",
        Key::Space => "SPACE",
        Key::Shift => "SHIFT",
        Key::Ctrl => "CTRL",
        Key::Tab => "TAB",
        Key::Enter => "ENTER",
        Key::Escape => "ESC",
        Key::F3 => "F3",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Left => "LEFT",
        Key::Right => "RIGHT",
        Key::Up => "UP",
        Key::Down => "DOWN",
        Key::F => "F",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::Z => "Z",
        Key::Alt => "ALT",
        Key::BracketLeft => "[",
        Key::BracketRight => "]",
        Key::T => "T",
        Key::P => "P",
        Key::N => "N",
        Key::B => "B",
        Key::M => "M",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::H => "H",
        Key::X => "X",
    }
}

pub const fn gamepad_config_token(btn: GamepadButton) -> &'static str {
    match btn {
        GamepadButton::A => "A",
        GamepadButton::B => "B",
        GamepadButton::X => "X",
        GamepadButton::Y => "Y",
        GamepadButton::Lb => "LB",
        GamepadButton::Rb => "RB",
        GamepadButton::L3 => "L3",
        GamepadButton::R3 => "R3",
        GamepadButton::DpadUp => "DPAD_UP",
        GamepadButton::DpadDown => "DPAD_DOWN",
        GamepadButton::DpadLeft => "DPAD_LEFT",
        GamepadButton::DpadRight => "DPAD_RIGHT",
        GamepadButton::Menu => "MENU",
        GamepadButton::View => "VIEW",
        GamepadButton::Lt => "LT",
        GamepadButton::Rt => "RT",
    }
}

#[inline(never)]
pub fn gamepad_from_config_token(tok: &str) -> Option<GamepadButton> {
    GamepadButton::ALL_BINDABLE
        .iter()
        .copied()
        .find(|&btn| gamepad_config_token(btn) == tok)
}

/// Fixed-size, `Copy`, zero-allocation player control bindings and input tuning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlBindings {
    pub gamepad: [GamepadButton; GameAction::COUNT],
    pub kbm: [KeyOrMouse; GameAction::COUNT],
    pub look_sensitivity: f32,
    pub deadzone: f32,
    pub invert_y: bool,
    pub aim_assist: AimAssistLevel,
}

impl Default for ControlBindings {
    fn default() -> Self {
        Self::defaults()
    }
}

impl ControlBindings {
    pub const fn defaults() -> Self {
        Self {
            gamepad: [
                GamepadButton::Rt,   // Fire
                GamepadButton::Lt,   // ZoomAds
                GamepadButton::Rb,   // Secondary
                GamepadButton::A,    // JumpJet
                GamepadButton::B,    // DodgeRoll
                GamepadButton::X,    // Interact
                GamepadButton::R3,   // TargetLock
                GamepadButton::L3,   // Sprint
                GamepadButton::Y,    // SwapWeapon
                GamepadButton::View, // MapToggle
            ],
            kbm: [
                KeyOrMouse::MouseLeft,       // Fire
                KeyOrMouse::MouseRight,      // ZoomAds
                KeyOrMouse::Key(Key::Q),     // Secondary
                KeyOrMouse::Key(Key::Space), // JumpJet
                KeyOrMouse::Key(Key::C),     // DodgeRoll
                KeyOrMouse::Key(Key::E),     // Interact
                KeyOrMouse::Key(Key::X),     // TargetLock
                KeyOrMouse::Key(Key::Shift), // Sprint
                KeyOrMouse::Key(Key::R),     // SwapWeapon
                KeyOrMouse::Key(Key::M),     // MapToggle
            ],
            look_sensitivity: SENS_DEFAULT,
            deadzone: DEADZONE_DEFAULT,
            invert_y: false,
            aim_assist: AimAssistLevel::DEFAULT,
        }
    }

    #[inline]
    pub fn reset_defaults(&mut self) {
        *self = Self::defaults();
    }

    #[inline]
    pub const fn gamepad_binding(&self, action: GameAction) -> GamepadButton {
        self.gamepad[action.index()]
    }

    #[inline]
    pub const fn kbm_binding(&self, action: GameAction) -> KeyOrMouse {
        self.kbm[action.index()]
    }

    #[inline]
    pub fn gamepad_label(&self, action: GameAction) -> &'static str {
        self.gamepad[action.index()].label()
    }

    #[inline]
    pub fn kbm_label(&self, action: GameAction) -> &'static str {
        self.kbm[action.index()].label()
    }

    /// Subtle fallback hint shown on KBM rows when default Mac trackpad fallbacks remain active.
    pub fn kbm_fallback_hint(&self, action: GameAction) -> &'static str {
        match action {
            GameAction::Fire
                if self.kbm[GameAction::Fire.index()] == KeyOrMouse::MouseLeft
                    && !self.kbm_uses(KeyOrMouse::Key(Key::F)) =>
            {
                "ALT: F"
            }
            GameAction::ZoomAds
                if self.kbm[GameAction::ZoomAds.index()] == KeyOrMouse::MouseRight
                    && !self.kbm_uses(KeyOrMouse::Key(Key::Z)) =>
            {
                "ALT: Z / ALT"
            }
            GameAction::Secondary
                if self.kbm[GameAction::Secondary.index()] == KeyOrMouse::Key(Key::Q)
                    && !self.kbm_uses(KeyOrMouse::Key(Key::G)) =>
            {
                "ALT: G"
            }
            GameAction::MapToggle
                if self.kbm[GameAction::MapToggle.index()] == KeyOrMouse::Key(Key::M)
                    && !self.kbm_uses(KeyOrMouse::Key(Key::Tab)) =>
            {
                "ALT: TAB"
            }
            _ => "",
        }
    }

    #[inline]
    pub fn gamepad_uses(&self, btn: GamepadButton) -> bool {
        let mut i = 0;
        while i < GameAction::COUNT {
            if self.gamepad[i] == btn {
                return true;
            }
            i += 1;
        }
        false
    }

    #[inline]
    pub fn kbm_uses(&self, km: KeyOrMouse) -> bool {
        let mut i = 0;
        while i < GameAction::COUNT {
            if self.kbm[i] == km {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Rebinds `action`'s controller input to `btn`, automatically swapping if another action
    /// already owns `btn` so no action is ever orphaned. Returns `true` if a swap occurred.
    #[inline(never)]
    pub fn rebind_gamepad(&mut self, action: GameAction, btn: GamepadButton) -> bool {
        if btn == GamepadButton::Menu {
            return false;
        }
        let idx = action.index();
        let prev = self.gamepad[idx];
        if prev == btn {
            return false;
        }
        let mut swapped = false;
        for (i, slot) in self.gamepad.iter_mut().enumerate() {
            if i != idx && *slot == btn {
                *slot = prev;
                swapped = true;
                break;
            }
        }
        self.gamepad[idx] = btn;
        swapped
    }

    /// Rebinds `action`'s keyboard/mouse input to `km`, automatically swapping if another action
    /// already owns `km` so no action is ever orphaned. Returns `true` if a swap occurred.
    #[inline(never)]
    pub fn rebind_kbm(&mut self, action: GameAction, km: KeyOrMouse) -> bool {
        if matches!(km, KeyOrMouse::Key(Key::Escape | Key::F3)) {
            return false;
        }
        let idx = action.index();
        let prev = self.kbm[idx];
        if prev == km {
            return false;
        }
        let mut swapped = false;
        for (i, slot) in self.kbm.iter_mut().enumerate() {
            if i != idx && *slot == km {
                *slot = prev;
                swapped = true;
                break;
            }
        }
        self.kbm[idx] = km;
        swapped
    }

    #[inline]
    pub fn set_look_sensitivity(&mut self, v: f32) {
        if v.is_finite() {
            let rounded = (clamp(v, SENS_MIN, SENS_MAX) * 100.0).round() * 0.01;
            self.look_sensitivity = clamp(rounded, SENS_MIN, SENS_MAX);
        }
    }

    #[inline]
    pub fn adjust_sensitivity(&mut self, delta: f32) {
        self.set_look_sensitivity(self.look_sensitivity + delta);
    }

    #[inline]
    pub fn set_deadzone(&mut self, v: f32) {
        if v.is_finite() {
            let rounded = (clamp(v, DEADZONE_MIN, DEADZONE_MAX) * 100.0).round() * 0.01;
            self.deadzone = clamp(rounded, DEADZONE_MIN, DEADZONE_MAX);
        }
    }

    #[inline]
    pub fn adjust_deadzone(&mut self, delta: f32) {
        self.set_deadzone(self.deadzone + delta);
    }

    #[inline]
    pub fn toggle_invert_y(&mut self) {
        self.invert_y = !self.invert_y;
    }

    #[inline]
    pub fn step_aim_assist(&mut self, delta: i8) {
        self.aim_assist = self.aim_assist.step(delta);
    }

    #[inline]
    pub fn gamepad_down(&self, action: GameAction, input: &InputState) -> bool {
        let primary = input.gamepad.down(self.gamepad[action.index()]);
        if primary {
            return true;
        }
        // Safe non-conflicting controller fallbacks when default bindings are active.
        match action {
            GameAction::DodgeRoll => {
                self.gamepad[GameAction::DodgeRoll.index()] == GamepadButton::B
                    && !self.gamepad_uses(GamepadButton::Lb)
                    && input.gamepad.down(GamepadButton::Lb)
            }
            GameAction::MapToggle => {
                self.gamepad[GameAction::MapToggle.index()] == GamepadButton::View
                    && !self.gamepad_uses(GamepadButton::DpadUp)
                    && input.gamepad.down(GamepadButton::DpadUp)
            }
            _ => false,
        }
    }

    #[inline]
    pub fn gamepad_pressed(&self, action: GameAction, input: &InputState) -> bool {
        let primary = input.gamepad.pressed(self.gamepad[action.index()]);
        if primary {
            return true;
        }
        match action {
            GameAction::DodgeRoll => {
                self.gamepad[GameAction::DodgeRoll.index()] == GamepadButton::B
                    && !self.gamepad_uses(GamepadButton::Lb)
                    && input.gamepad.pressed(GamepadButton::Lb)
            }
            GameAction::MapToggle => {
                self.gamepad[GameAction::MapToggle.index()] == GamepadButton::View
                    && !self.gamepad_uses(GamepadButton::DpadUp)
                    && input.gamepad.pressed(GamepadButton::DpadUp)
            }
            _ => false,
        }
    }

    #[inline]
    pub fn kbm_down(&self, action: GameAction, input: &InputState) -> bool {
        let bound = self.kbm[action.index()];
        if bound.is_down(input) {
            return true;
        }
        // Preserve clickless Mac trackpad ergonomics when default MouseLeft / MouseRight / Q / M are active
        // and the fallback key hasn't been rebound to another action.
        match action {
            GameAction::Fire => {
                bound == KeyOrMouse::MouseLeft
                    && !self.kbm_uses(KeyOrMouse::Key(Key::F))
                    && input.is_down(Key::F)
            }
            GameAction::ZoomAds => {
                bound == KeyOrMouse::MouseRight
                    && ((!self.kbm_uses(KeyOrMouse::Key(Key::Z)) && input.is_down(Key::Z))
                        || (!self.kbm_uses(KeyOrMouse::Key(Key::Alt)) && input.is_down(Key::Alt)))
            }
            GameAction::Secondary => {
                bound == KeyOrMouse::Key(Key::Q)
                    && !self.kbm_uses(KeyOrMouse::Key(Key::G))
                    && input.is_down(Key::G)
            }
            GameAction::MapToggle => {
                bound == KeyOrMouse::Key(Key::M)
                    && !self.kbm_uses(KeyOrMouse::Key(Key::Tab))
                    && input.is_down(Key::Tab)
            }
            _ => false,
        }
    }

    #[inline]
    pub fn kbm_pressed(&self, action: GameAction, input: &InputState) -> bool {
        let bound = self.kbm[action.index()];
        if bound.is_pressed(input) {
            return true;
        }
        match action {
            GameAction::Fire => {
                bound == KeyOrMouse::MouseLeft
                    && !self.kbm_uses(KeyOrMouse::Key(Key::F))
                    && input.just_pressed(Key::F)
            }
            GameAction::ZoomAds => {
                bound == KeyOrMouse::MouseRight
                    && ((!self.kbm_uses(KeyOrMouse::Key(Key::Z)) && input.just_pressed(Key::Z))
                        || (!self.kbm_uses(KeyOrMouse::Key(Key::Alt))
                            && input.just_pressed(Key::Alt)))
            }
            GameAction::Secondary => {
                bound == KeyOrMouse::Key(Key::Q)
                    && !self.kbm_uses(KeyOrMouse::Key(Key::G))
                    && input.just_pressed(Key::G)
            }
            GameAction::MapToggle => {
                bound == KeyOrMouse::Key(Key::M)
                    && !self.kbm_uses(KeyOrMouse::Key(Key::Tab))
                    && input.just_pressed(Key::Tab)
            }
            _ => false,
        }
    }

    /// Returns `true` if `action` is currently held via either Controller or Keyboard/Mouse.
    #[inline]
    pub fn action_down(&self, action: GameAction, input: &InputState) -> bool {
        self.kbm_down(action, input) || self.gamepad_down(action, input)
    }

    /// Returns `true` if `action` was pressed on this tick via either Controller or Keyboard/Mouse.
    #[inline]
    pub fn action_pressed(&self, action: GameAction, input: &InputState) -> bool {
        self.kbm_pressed(action, input) || self.gamepad_pressed(action, input)
    }

    /// Returns processed Left Stick + mobile touch-joystick vector respecting custom `deadzone`.
    #[inline]
    pub fn move_stick(&self, input: &InputState) -> Vec2 {
        let gp = if !input.gamepad.connected {
            Vec2::ZERO
        } else if (self.deadzone - STICK_DEADZONE).abs() < 1e-4 {
            input.gamepad.move_stick
        } else {
            let raw = input.gamepad.raw_move_stick;
            apply_radial_deadzone(raw.x, raw.y, self.deadzone)
        };
        let combined = gp + input.touch_move;
        let len_sq = combined.length_squared();
        if len_sq > 1.0 {
            combined / len_sq.sqrt()
        } else {
            combined
        }
    }

    /// Returns processed Right Stick aim vector respecting custom `deadzone`.
    #[inline]
    pub fn look_stick(&self, input: &InputState) -> Vec2 {
        if !input.gamepad.connected {
            return Vec2::ZERO;
        }
        if (self.deadzone - STICK_DEADZONE).abs() < 1e-4 {
            input.gamepad.look_stick
        } else {
            let raw = input.gamepad.raw_look_stick;
            apply_aim_response_curve_with_deadzone(raw.x, raw.y, self.deadzone)
        }
    }
}

/// Scans `input` for the first newly-pressed bindable `GamepadButton` (including `RT`/`LT`).
#[inline(never)]
pub fn first_pressed_gamepad_bindable(input: &InputState) -> Option<GamepadButton> {
    GamepadButton::ALL_BINDABLE
        .iter()
        .copied()
        .find(|&btn| input.gamepad.pressed(btn))
}

/// Scans `input` for the first newly-pressed bindable keyboard key or mouse button.
#[inline(never)]
pub fn first_pressed_kbm_bindable(input: &InputState) -> Option<KeyOrMouse> {
    if input.mouse_left_pressed {
        return Some(KeyOrMouse::MouseLeft);
    }
    if input.mouse_right_pressed {
        return Some(KeyOrMouse::MouseRight);
    }
    if input.mouse_middle_pressed {
        return Some(KeyOrMouse::MouseMiddle);
    }
    for &k in &Key::ALL {
        if k != Key::Escape && k != Key::F3 && input.just_pressed(k) {
            return Some(KeyOrMouse::Key(k));
        }
    }
    None
}

// ============================================================================
// Pure-ASCII Zero-Dependency Fixed-Format Persistence (Zero `core::num::flt2dec`)
// ============================================================================

#[inline(never)]
pub(crate) fn push_u32_ascii(out: &mut [u8], pos: &mut usize, mut val: u32) {
    let mut digits = [0u8; 10];
    let mut n = 0usize;
    if val == 0 {
        digits[0] = b'0';
        n = 1;
    } else {
        while val > 0 && n < digits.len() {
            digits[n] = b'0' + (val % 10) as u8;
            val /= 10;
            n += 1;
        }
    }
    while n > 0 {
        n -= 1;
        if *pos < out.len() {
            out[*pos] = digits[n];
            *pos += 1;
        }
    }
}

#[inline(never)]
pub(crate) fn push_bytes(out: &mut [u8], pos: &mut usize, src: &[u8]) {
    for &b in src {
        if *pos >= out.len() {
            break;
        }
        out[*pos] = b;
        *pos += 1;
    }
}

/// Serializes `bindings` into a fixed pure-ASCII buffer without heap allocation or `flt2dec`.
#[inline(never)]
pub fn serialize_bindings_into(bindings: &ControlBindings, out: &mut [u8]) -> usize {
    let mut pos = 0usize;
    push_bytes(out, &mut pos, b"V1\n");
    for action in GameAction::ALL {
        push_bytes(out, &mut pos, b"GP.");
        push_bytes(out, &mut pos, action.config_key().as_bytes());
        push_bytes(out, &mut pos, b"=");
        push_bytes(
            out,
            &mut pos,
            gamepad_config_token(bindings.gamepad[action.index()]).as_bytes(),
        );
        push_bytes(out, &mut pos, b"\n");
    }
    for action in GameAction::ALL {
        push_bytes(out, &mut pos, b"KB.");
        push_bytes(out, &mut pos, action.config_key().as_bytes());
        push_bytes(out, &mut pos, b"=");
        push_bytes(
            out,
            &mut pos,
            bindings.kbm[action.index()].config_token().as_bytes(),
        );
        push_bytes(out, &mut pos, b"\n");
    }
    let sens_int = (clamp(bindings.look_sensitivity, SENS_MIN, SENS_MAX) * 100.0).round() as u32;
    let dz_int = (clamp(bindings.deadzone, DEADZONE_MIN, DEADZONE_MAX) * 100.0).round() as u32;
    push_bytes(out, &mut pos, b"SENS=");
    push_u32_ascii(out, &mut pos, sens_int);
    push_bytes(out, &mut pos, b"\nDEADZONE=");
    push_u32_ascii(out, &mut pos, dz_int);
    push_bytes(out, &mut pos, b"\nINVERT_Y=");
    push_bytes(
        out,
        &mut pos,
        if bindings.invert_y { b"1\n" } else { b"0\n" },
    );
    push_bytes(out, &mut pos, b"AIM_ASSIST=");
    push_bytes(out, &mut pos, bindings.aim_assist.config_token().as_bytes());
    push_bytes(out, &mut pos, b"\n");
    pos
}

/// Serializes `bindings` into a compact ASCII config string (zero `serde`, zero `flt2dec`).
#[inline(never)]
pub fn serialize_bindings(bindings: &ControlBindings) -> String {
    let mut buf = [0u8; 512];
    let len = serialize_bindings_into(bindings, &mut buf);
    core::str::from_utf8(&buf[..len]).unwrap_or("").to_string()
}

#[inline(never)]
pub(crate) fn parse_u32_ascii(s: &str) -> Option<u32> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 6 {
        return None;
    }
    let mut acc = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + (b - b'0') as u32;
    }
    Some(acc)
}

/// Parses a serialized ASCII config string back into `ControlBindings`, falling back cleanly
/// to defaults for any missing, unknown, out-of-range, or malformed entries.
#[inline(never)]
pub fn parse_bindings(text: &str) -> ControlBindings {
    let mut out = ControlBindings::defaults();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line == "V1" {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        if let Some(act_key) = key.strip_prefix("GP.") {
            if let (Some(action), Some(btn)) = (
                GameAction::from_config_key(act_key),
                gamepad_from_config_token(val),
            ) {
                let _ = out.rebind_gamepad(action, btn);
            }
        } else if let Some(act_key) = key.strip_prefix("KB.") {
            if let (Some(action), Some(km)) = (
                GameAction::from_config_key(act_key),
                KeyOrMouse::from_config_token(val),
            ) {
                let _ = out.rebind_kbm(action, km);
            }
        } else if key == "SENS" {
            if let Some(n) = parse_u32_ascii(val) {
                out.set_look_sensitivity((n as f32) * 0.01);
            }
        } else if key == "DEADZONE" {
            if let Some(n) = parse_u32_ascii(val) {
                out.set_deadzone((n as f32) * 0.01);
            }
        } else if key == "INVERT_Y" {
            if val == "1" || val == "TRUE" {
                out.invert_y = true;
            } else if val == "0" || val == "FALSE" {
                out.invert_y = false;
            }
        } else if key == "AIM_ASSIST"
            && let Some(level) = AimAssistLevel::from_config_token(val)
        {
            out.aim_assist = level;
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn native_config_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    let mut path = std::path::PathBuf::from(home);
    path.push(".config");
    path.push("orbital-front");
    path.push("controls.cfg");
    Some(path)
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn load_native_bindings() -> Option<ControlBindings> {
    let path = native_config_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_bindings(&text))
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn save_native_bindings(bindings: &ControlBindings) {
    let Some(path) = native_config_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut buf = [0u8; 512];
    let len = serialize_bindings_into(bindings, &mut buf);
    let _ = std::fs::write(path, &buf[..len]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::gamepad::GamepadSnapshot;

    #[test]
    fn default_mapping_labels_are_unique_and_pure_uppercase_ascii() {
        let c = ControlBindings::defaults();
        assert_eq!(c.gamepad_binding(GameAction::Fire), GamepadButton::Rt);
        assert_eq!(c.gamepad_binding(GameAction::ZoomAds), GamepadButton::Lt);
        assert_eq!(c.gamepad_binding(GameAction::Secondary), GamepadButton::Rb);
        assert_eq!(c.gamepad_binding(GameAction::JumpJet), GamepadButton::A);
        assert_eq!(c.gamepad_binding(GameAction::DodgeRoll), GamepadButton::B);
        assert_eq!(c.gamepad_binding(GameAction::Interact), GamepadButton::X);
        assert_eq!(c.gamepad_binding(GameAction::TargetLock), GamepadButton::R3);
        assert_eq!(c.gamepad_binding(GameAction::Sprint), GamepadButton::L3);
        assert_eq!(c.gamepad_binding(GameAction::SwapWeapon), GamepadButton::Y);
        assert_eq!(
            c.gamepad_binding(GameAction::MapToggle),
            GamepadButton::View
        );

        assert_eq!(c.kbm_binding(GameAction::Fire), KeyOrMouse::MouseLeft);
        assert_eq!(c.kbm_binding(GameAction::ZoomAds), KeyOrMouse::MouseRight);
        assert_eq!(
            c.kbm_binding(GameAction::Secondary),
            KeyOrMouse::Key(Key::Q)
        );
        assert_eq!(
            c.kbm_binding(GameAction::JumpJet),
            KeyOrMouse::Key(Key::Space)
        );
        assert_eq!(
            c.kbm_binding(GameAction::DodgeRoll),
            KeyOrMouse::Key(Key::C)
        );
        assert_eq!(c.kbm_binding(GameAction::Interact), KeyOrMouse::Key(Key::E));
        assert_eq!(
            c.kbm_binding(GameAction::TargetLock),
            KeyOrMouse::Key(Key::X)
        );
        assert_eq!(
            c.kbm_binding(GameAction::Sprint),
            KeyOrMouse::Key(Key::Shift)
        );
        assert_eq!(
            c.kbm_binding(GameAction::SwapWeapon),
            KeyOrMouse::Key(Key::R)
        );
        assert_eq!(
            c.kbm_binding(GameAction::MapToggle),
            KeyOrMouse::Key(Key::M)
        );

        // All defaults are distinct (no duplicate bindings)
        for i in 0..GameAction::COUNT {
            let act = GameAction::ALL[i];
            assert!(act.label().bytes().all(|b| (32..=95).contains(&b)));
            assert!(c.gamepad_label(act).bytes().all(|b| (32..=95).contains(&b)));
            assert!(c.kbm_label(act).bytes().all(|b| (32..=95).contains(&b)));
            assert!(
                c.kbm_fallback_hint(act)
                    .bytes()
                    .all(|b| (32..=95).contains(&b))
            );
            for j in (i + 1)..GameAction::COUNT {
                assert_ne!(c.gamepad[i], c.gamepad[j], "duplicate default gamepad bind");
                assert_ne!(c.kbm[i], c.kbm[j], "duplicate default kbm bind");
            }
        }
        // Every Key label & GamepadButton label is pure uppercase ASCII 32..=95
        for &k in &Key::ALL {
            assert!(key_label(k).bytes().all(|b| (32..=95).contains(&b)));
        }
        for &btn in &GamepadButton::ALL {
            assert!(btn.label().bytes().all(|b| (32..=95).contains(&b)));
        }
    }

    #[test]
    fn rt_fires_and_dpad_never_fires_and_trackpad_fallbacks_work() {
        let c = ControlBindings::defaults();
        let mut input = InputState::default();

        for dpad in [
            GamepadSnapshot {
                connected: true,
                dpad_up: true,
                ..GamepadSnapshot::default()
            },
            GamepadSnapshot {
                connected: true,
                dpad_down: true,
                ..GamepadSnapshot::default()
            },
            GamepadSnapshot {
                connected: true,
                dpad_left: true,
                ..GamepadSnapshot::default()
            },
            GamepadSnapshot {
                connected: true,
                dpad_right: true,
                ..GamepadSnapshot::default()
            },
        ] {
            input.apply_gamepad_snapshot(&dpad);
            assert!(!c.action_down(GameAction::Fire, &input));
            assert!(!c.action_pressed(GameAction::Fire, &input));
        }

        input.apply_gamepad_snapshot(&GamepadSnapshot {
            connected: true,
            rt: 0.85,
            ..GamepadSnapshot::default()
        });
        assert!(c.action_down(GameAction::Fire, &input));
        assert!(c.action_pressed(GameAction::Fire, &input));

        // Clickless Mac trackpad fallbacks [F] and [Z]/[Alt] work when MouseLeft/MouseRight are default
        let mut kb = InputState::default();
        kb.set_key(Key::F, true);
        kb.set_key(Key::Z, true);
        assert!(c.action_down(GameAction::Fire, &kb));
        assert!(c.action_pressed(GameAction::Fire, &kb));
        assert!(c.action_down(GameAction::ZoomAds, &kb));
        assert!(c.action_pressed(GameAction::ZoomAds, &kb));

        // If user rebinds Interact to F, pressing F must NOT also trigger Fire!
        let mut rebound = c;
        rebound.rebind_kbm(GameAction::Interact, KeyOrMouse::Key(Key::F));
        assert!(rebound.action_down(GameAction::Interact, &kb));
        assert!(!rebound.action_down(GameAction::Fire, &kb));
    }

    #[test]
    fn rebinding_conflict_swaps_without_orphaning_any_action() {
        let mut c = ControlBindings::defaults();

        // Rebind Fire (RT) to RB (which is Secondary) -> Secondary receives RT
        let swapped = c.rebind_gamepad(GameAction::Fire, GamepadButton::Rb);
        assert!(swapped);
        assert_eq!(c.gamepad_binding(GameAction::Fire), GamepadButton::Rb);
        assert_eq!(c.gamepad_binding(GameAction::Secondary), GamepadButton::Rt);

        // Menu cannot be bound
        assert!(!c.rebind_gamepad(GameAction::Fire, GamepadButton::Menu));
        assert_eq!(c.gamepad_binding(GameAction::Fire), GamepadButton::Rb);

        // KBM rebind Fire (LMB) to Space (JumpJet) -> JumpJet receives LMB
        let kb_swapped = c.rebind_kbm(GameAction::Fire, KeyOrMouse::Key(Key::Space));
        assert!(kb_swapped);
        assert_eq!(c.kbm_binding(GameAction::Fire), KeyOrMouse::Key(Key::Space));
        assert_eq!(c.kbm_binding(GameAction::JumpJet), KeyOrMouse::MouseLeft);

        // Middle mouse button binding works
        let mmb_swapped = c.rebind_kbm(GameAction::Secondary, KeyOrMouse::MouseMiddle);
        assert!(!mmb_swapped);
        assert_eq!(
            c.kbm_binding(GameAction::Secondary),
            KeyOrMouse::MouseMiddle
        );
        let mut inp = InputState::default();
        inp.set_mouse_middle(true);
        assert!(c.action_down(GameAction::Secondary, &inp));
        assert!(c.action_pressed(GameAction::Secondary, &inp));

        // Escape & F3 cannot be bound
        assert!(!c.rebind_kbm(GameAction::Fire, KeyOrMouse::Key(Key::Escape)));
        assert!(!c.rebind_kbm(GameAction::Fire, KeyOrMouse::Key(Key::F3)));

        // Still 100% unique across every action
        for i in 0..GameAction::COUNT {
            for j in (i + 1)..GameAction::COUNT {
                assert_ne!(c.gamepad[i], c.gamepad[j]);
                assert_ne!(c.kbm[i], c.kbm[j]);
            }
        }

        // Reset restores defaults cleanly
        c.reset_defaults();
        assert_eq!(c, ControlBindings::defaults());
    }

    #[test]
    fn serialize_and_parse_roundtrip_and_malformed_fallback() {
        let mut custom = ControlBindings::defaults();
        custom.rebind_gamepad(GameAction::Fire, GamepadButton::Rb);
        custom.rebind_gamepad(GameAction::JumpJet, GamepadButton::Lb);
        custom.rebind_gamepad(GameAction::MapToggle, GamepadButton::DpadUp);
        custom.rebind_kbm(GameAction::Fire, KeyOrMouse::MouseMiddle);
        custom.rebind_kbm(GameAction::Interact, KeyOrMouse::Key(Key::F));
        custom.rebind_kbm(GameAction::DodgeRoll, KeyOrMouse::Key(Key::BracketLeft));
        custom.set_look_sensitivity(1.75);
        custom.set_deadzone(0.24);
        custom.invert_y = true;
        custom.aim_assist = AimAssistLevel::Strong;

        let text = serialize_bindings(&custom);
        assert!(text.bytes().all(|b| b == b'\n' || (32..=95).contains(&b)));
        assert!(text.contains("AIM_ASSIST=STRONG"));
        let parsed = parse_bindings(&text);
        assert_eq!(parsed, custom);

        // Backwards-compatibility: legacy configs without AIM_ASSIST default to Standard
        let legacy = "V1\nSENS=120\nDEADZONE=18\nINVERT_Y=1\n";
        let leg_parsed = parse_bindings(legacy);
        assert_eq!(leg_parsed.aim_assist, AimAssistLevel::Standard);
        assert!((leg_parsed.look_sensitivity - 1.20).abs() < 1e-4);

        // Malformed / corrupt / out-of-range input falls back safely without panicking
        let garbage = "\n# comment\nINVALID LINE\nGP.FIRE=NOT_A_BTN\nGP.JUMP=MENU\nKB.FIRE=ESC\nKB.MAP=BOGUS\nSENS=99999\nDEADZONE=1\nINVERT_Y=MAYBE\nAIM_ASSIST=AIMBOT\n";
        let safe = parse_bindings(garbage);
        assert_eq!(safe.aim_assist, AimAssistLevel::Standard);
        assert_eq!(safe.gamepad_binding(GameAction::Fire), GamepadButton::Rt);
        assert_eq!(safe.gamepad_binding(GameAction::JumpJet), GamepadButton::A);
        assert_eq!(safe.kbm_binding(GameAction::Fire), KeyOrMouse::MouseLeft);
        assert_eq!(
            safe.kbm_binding(GameAction::MapToggle),
            KeyOrMouse::Key(Key::M)
        );
        assert!((safe.look_sensitivity - SENS_MAX).abs() < 1e-4);
        assert!((safe.deadzone - DEADZONE_MIN).abs() < 1e-4);
        assert!(!safe.invert_y);

        // Partial override preserves other defaults and custom deadzone filters raw sticks
        let partial = "V1\nDEADZONE=30\nINVERT_Y=1\n";
        let p = parse_bindings(partial);
        assert!((p.deadzone - 0.30).abs() < 1e-4);
        assert!(p.invert_y);
        let mut inp = InputState::default();
        inp.apply_gamepad_snapshot(&GamepadSnapshot {
            connected: true,
            lx: 0.25,
            rx: 0.25,
            ..GamepadSnapshot::default()
        });
        // Default 0.14 deadzone passes 0.25, custom 0.30 deadzone zeroes it!
        assert!(ControlBindings::defaults().move_stick(&inp).length() > 0.05);
        assert_eq!(p.move_stick(&inp), Vec2::ZERO);
        assert_eq!(p.look_stick(&inp), Vec2::ZERO);
    }

    #[test]
    fn touch_move_feeds_smooth_analog_stick_without_tripping_gamepad() {
        let c = ControlBindings::defaults();
        let mut inp = InputState::default();
        inp.set_touch_move(true, 0.35, -0.50);
        let mv = c.move_stick(&inp);
        assert!((mv.x - 0.35).abs() < 1e-4);
        assert!((mv.y - (-0.50)).abs() < 1e-4);
        assert!(!inp.using_gamepad);

        // Diagonal / non-finite values clamp safely inside the unit disk
        inp.set_touch_move(true, 1.0, 1.0);
        let diag = c.move_stick(&inp);
        assert!((diag.length() - 1.0).abs() < 1e-4);
        inp.set_touch_move(true, f32::NAN, f32::INFINITY);
        assert_eq!(c.move_stick(&inp), Vec2::ZERO);

        // Clear on release & clear_held_inputs
        inp.set_touch_move(true, 0.8, 0.2);
        assert!(inp.using_touch);
        assert!(inp.aim_assist_eligible());
        inp.clear_held_inputs();
        assert_eq!(c.move_stick(&inp), Vec2::ZERO);
    }

    #[test]
    fn aim_assist_level_cycling_strengths_and_ascii_labels() {
        assert_eq!(AimAssistLevel::DEFAULT, AimAssistLevel::Standard);
        assert_eq!(AimAssistLevel::Off.strength(), 0.0);
        assert!((AimAssistLevel::Light.strength() - 0.55).abs() < 1e-4);
        assert!((AimAssistLevel::Standard.strength() - 1.0).abs() < 1e-4);
        assert!((AimAssistLevel::Strong.strength() - 1.35).abs() < 1e-4);

        assert_eq!(AimAssistLevel::Off.step(1), AimAssistLevel::Light);
        assert_eq!(AimAssistLevel::Light.step(1), AimAssistLevel::Standard);
        assert_eq!(AimAssistLevel::Standard.step(1), AimAssistLevel::Strong);
        assert_eq!(AimAssistLevel::Strong.step(1), AimAssistLevel::Off);
        assert_eq!(AimAssistLevel::Off.step(-1), AimAssistLevel::Strong);
        assert_eq!(AimAssistLevel::Standard.step(-1), AimAssistLevel::Light);

        for lvl in AimAssistLevel::ALL {
            assert!(lvl.label().bytes().all(|b| (32..=95).contains(&b)));
            assert_eq!(
                AimAssistLevel::from_config_token(lvl.config_token()),
                Some(lvl)
            );
        }
    }
}
