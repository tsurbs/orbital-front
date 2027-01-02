//! Phase menu & overlay state machines and click/keyboard/gamepad handlers:
//! Title, Lobby, Solo & Online Pause, Controls Remapping, Intermission, Endgame, and Respawn.

use crate::controls::{GameAction, first_pressed_gamepad_bindable, first_pressed_kbm_bindable};
use crate::math::{Vec2, clamp};
use crate::platform::HapticCue;
use crate::platform::gamepad::GamepadButton;
use crate::terrain_math::{BuildingDensity, MAX_CPS, MapOverrides};
use crate::types::{
    AudioCue, EngineAudioState, GamePhase, InputState, Key, SoundEvent, menu_layout, respawn_layout,
};

use super::{Simulation, multiplayer, shields};

#[inline]
fn lcg_next_seed(seed: u64) -> u64 {
    seed.wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407)
        % 99_999
        + 1
}

impl Simulation {
    #[inline(never)]
    pub(super) fn ui_feedback(&mut self, sounds: &mut Vec<AudioCue>) {
        AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
        self.push_haptic(HapticCue::UiSelect);
    }

    #[inline(never)]
    fn toggle_haptics(&mut self) {
        let next = !self.haptics_enabled;
        self.set_haptics_enabled(next);
        if next {
            self.push_haptic(HapticCue::UiSelect);
        }
    }

    #[inline(never)]
    fn resume_playing(&mut self, input: &InputState) {
        self.game_phase = GamePhase::Playing;
        self.hovered_menu_btn = None;
        self.suppress_lmb_until_release = input.mouse_left_down;
        self.apply_resume_fire_guard(0.15);
    }

    #[inline(never)]
    fn host_lobby_room(&mut self) {
        self.mp.lobby.code_focused = false;
        self.mp.host_room(crate::net::RoomCreateParams {
            seed: (self.world.seed as u32).max(1),
            biome: self.world.map.biome as u8,
            archetype: self.world.map.archetype as u8,
            density: self.world.map.building_density as u8,
            map_size: self.world.map.map_size as u8,
            weather: self.world.map.weather as u8,
        });
    }

    /// Pure single-player map config field cycler shared by Title keyboard/gamepad shortcuts
    /// and interactive `MapConfigGrid` tile clicks/taps (PRD 063).
    #[inline(never)]
    fn cycle_sp_map_config_field(
        &self,
        field: menu_layout::MapConfigField,
    ) -> Option<(u64, MapOverrides)> {
        let seed = self.world.seed;
        let mut ovr = self.map_overrides;
        match field {
            menu_layout::MapConfigField::Mode => {
                ovr.building_density = Some(self.world.map.building_density.next());
                Some((seed, ovr))
            }
            menu_layout::MapConfigField::Size => {
                ovr.map_size = Some(self.world.map.map_size.next());
                Some((seed, ovr))
            }
            menu_layout::MapConfigField::Terrain => {
                if self.world.map.is_indoor() {
                    ovr.indoor_layout = Some(self.world.map.indoor_layout.next());
                    ovr.building_density = Some(BuildingDensity::Indoor);
                } else {
                    ovr.archetype = Some(self.world.map.archetype.next());
                }
                Some((seed, ovr))
            }
            menu_layout::MapConfigField::Biome => {
                ovr.biome = Some(self.world.map.biome.next());
                Some((seed, ovr))
            }
            menu_layout::MapConfigField::Weather => {
                if self.world.map.is_indoor() {
                    None
                } else {
                    ovr.weather = Some(self.world.map.weather.next());
                    Some((seed, ovr))
                }
            }
            menu_layout::MapConfigField::Seed => {
                let base_ovr = MapOverrides {
                    symmetry: ovr.symmetry,
                    building_density: ovr.building_density,
                    map_size: ovr.map_size,
                    player_faction: ovr.player_faction,
                    ..MapOverrides::default()
                };
                Some((lcg_next_seed(seed), base_ovr))
            }
        }
    }

    #[inline(never)]
    pub(super) fn open_controls_overlay(&mut self) {
        self.controls_open = true;
        self.controls_listening = None;
        self.controls_hovered = None;
        self.controls_selected_row = 0;
        self.controls_tab = if self.using_gamepad {
            0
        } else if self.show_keyboard_ui() {
            1
        } else {
            2
        };
        self.controls_notice = "";
        self.controls_notice_timer = 0.0;
        self.hovered_menu_btn = None;
        self.controls.set_look_sensitivity(self.look_sensitivity);
        self.controls.invert_y = self.invert_flight_pitch;
    }

    #[inline(never)]
    fn apply_controls_tuning_row(&mut self, row: u8, dir: i8) {
        self.controls_selected_row = row;
        match row {
            0 => self.controls.adjust_sensitivity(0.10 * (dir as f32)),
            1 => self.controls.adjust_deadzone(0.02 * (dir as f32)),
            2 => self.controls.toggle_invert_y(),
            _ => self.controls.step_aim_assist(dir),
        }
    }

    #[inline(never)]
    pub(super) fn step_controls_overlay(
        &mut self,
        dt: f32,
        input: &InputState,
        sounds: &mut Vec<AudioCue>,
    ) {
        self.controls_notice_timer = (self.controls_notice_timer - dt).max(0.0);
        let show_kbm = self.show_keyboard_ui();
        if !show_kbm && self.controls_tab == 1 {
            self.controls_tab = 2;
            self.controls_listening = None;
            self.controls_selected_row = 0;
        }
        let layout = menu_layout::ControlsLayout::from_screen_for(
            input.window_width as f32,
            input.window_height as f32,
            show_kbm,
        );
        let hovered = layout.hit_test(layout.to_logical(input.mouse_pos), self.controls_tab);
        self.controls_hovered = hovered.map(menu_layout::ControlsHit::as_u8);
        let gp = &input.gamepad;

        // Live listen-to-rebind mode: capture next physical button/key or cancel on ESC/MENU.
        if let Some(action) = self.controls_listening {
            if input.just_pressed(Key::Escape) || gp.pressed(GamepadButton::Menu) {
                self.controls_listening = None;
                self.controls_notice = "REBIND CANCELLED";
                self.controls_notice_timer = 1.6;
                return;
            }
            let rebound = if self.controls_tab == 0 {
                first_pressed_gamepad_bindable(input)
                    .map(|btn| (self.controls.rebind_gamepad(action, btn), false))
            } else if self.controls_tab == 1 {
                first_pressed_kbm_bindable(input)
                    .map(|km| (self.controls.rebind_kbm(action, km), input.mouse_left_down))
            } else {
                None
            };
            if let Some((swapped, suppress_lmb)) = rebound {
                self.controls_listening = None;
                self.controls_notice = if swapped {
                    "CONFLICT SWAPPED"
                } else {
                    "BINDING UPDATED"
                };
                self.controls_notice_timer = 2.0;
                self.mark_controls_modified();
                if suppress_lmb {
                    self.suppress_lmb_until_release = true;
                }
                self.ui_feedback(sounds);
            }
            return;
        }

        // Close Controls overlay
        if input.just_pressed(Key::Escape)
            || input.just_pressed(Key::K)
            || gp.pressed(GamepadButton::B)
            || gp.pressed(GamepadButton::View)
            || (input.mouse_left_pressed && hovered == Some(menu_layout::ControlsHit::Back))
        {
            self.controls_open = false;
            self.controls_listening = None;
            self.controls_hovered = None;
            self.hovered_menu_btn = None;
            self.suppress_lmb_until_release = input.mouse_left_down;
            return;
        }

        // Tab selection ([1]/[2]/[3], LB/RB, or mouse/touch click)
        let mut next_tab = self.controls_tab;
        if input.just_pressed(Key::Num1) {
            next_tab = 0;
        } else if input.just_pressed(Key::Num2) {
            next_tab = if show_kbm { 1 } else { 2 };
        } else if input.just_pressed(Key::Num3) {
            next_tab = 2;
        } else if gp.pressed(GamepadButton::Lb) || gp.pressed(GamepadButton::Rb) {
            let step = if gp.pressed(GamepadButton::Lb) { 2 } else { 1 };
            next_tab = if show_kbm {
                (self.controls_tab + step) % 3
            } else if self.controls_tab == 0 {
                2
            } else {
                0
            };
        } else if input.mouse_left_pressed
            && let Some(menu_layout::ControlsHit::Tab(t)) = hovered
            && (show_kbm || t != 1)
        {
            next_tab = t;
        }
        if next_tab != self.controls_tab {
            self.controls_tab = next_tab;
            self.controls_selected_row = 0;
            self.ui_feedback(sounds);
            return;
        }

        // Reset defaults ([R], controller [Y], or button click)
        if input.just_pressed(Key::R)
            || gp.pressed(GamepadButton::Y)
            || (input.mouse_left_pressed
                && hovered == Some(menu_layout::ControlsHit::ResetDefaults))
        {
            self.controls.reset_defaults();
            self.sync_tuning_from_controls();
            self.controls_notice = "RESET TO DEFAULTS";
            self.controls_notice_timer = 2.0;
            self.mark_controls_modified();
            self.ui_feedback(sounds);
            return;
        }

        let row_count: u8 = if self.controls_tab == 2 {
            4
        } else {
            GameAction::COUNT as u8
        };
        if input.just_pressed(Key::Up)
            || input.just_pressed(Key::W)
            || gp.pressed(GamepadButton::DpadUp)
        {
            self.controls_selected_row = (self.controls_selected_row + row_count - 1) % row_count;
        } else if input.just_pressed(Key::Down)
            || input.just_pressed(Key::S)
            || gp.pressed(GamepadButton::DpadDown)
        {
            self.controls_selected_row = (self.controls_selected_row + 1) % row_count;
        }

        if self.controls_tab == 2 {
            let step_dir: i8 = if input.just_pressed(Key::Left)
                || input.just_pressed(Key::A)
                || gp.pressed(GamepadButton::DpadLeft)
            {
                -1
            } else if input.just_pressed(Key::Right)
                || input.just_pressed(Key::D)
                || gp.pressed(GamepadButton::DpadRight)
            {
                1
            } else {
                0
            };

            let tuning_op: Option<(u8, i8)> = if input.mouse_left_pressed {
                match hovered {
                    Some(menu_layout::ControlsHit::SensMinus) => Some((0, -1)),
                    Some(menu_layout::ControlsHit::SensPlus) => Some((0, 1)),
                    Some(menu_layout::ControlsHit::DeadzoneMinus) => Some((1, -1)),
                    Some(menu_layout::ControlsHit::DeadzonePlus) => Some((1, 1)),
                    Some(menu_layout::ControlsHit::InvertYToggle) => Some((2, 1)),
                    Some(menu_layout::ControlsHit::AimAssistMinus) => Some((3, -1)),
                    Some(menu_layout::ControlsHit::AimAssistPlus)
                    | Some(menu_layout::ControlsHit::AimAssistCycle) => Some((3, 1)),
                    _ => None,
                }
            } else if step_dir != 0 {
                Some((self.controls_selected_row, step_dir))
            } else if (input.just_pressed(Key::Enter) || gp.pressed(GamepadButton::A))
                && matches!(self.controls_selected_row, 2 | 3)
            {
                Some((self.controls_selected_row, 1))
            } else {
                None
            };

            if let Some((row, dir)) = tuning_op {
                self.apply_controls_tuning_row(row, dir);
                self.sync_tuning_from_controls();
                self.controls_notice = "TUNING SAVED";
                self.controls_notice_timer = 1.6;
                self.mark_controls_modified();
                self.ui_feedback(sounds);
            }
        } else if input.mouse_left_pressed
            && let Some(menu_layout::ControlsHit::Row(r)) = hovered
        {
            self.controls_selected_row = r;
            self.controls_listening = GameAction::from_index(r as usize);
            self.controls_notice = "";
            self.controls_notice_timer = 0.0;
        } else if input.just_pressed(Key::Enter) || gp.pressed(GamepadButton::A) {
            self.controls_listening = GameAction::from_index(self.controls_selected_row as usize);
            self.controls_notice = "";
            self.controls_notice_timer = 0.0;
        }
    }

    #[inline(never)]
    pub(super) fn step_pause_menu(
        &mut self,
        dt: f32,
        input: &InputState,
        pause_key: bool,
    ) -> (Vec<AudioCue>, EngineAudioState) {
        let gp = &input.gamepad;
        let mut out_sounds = Vec::new();
        if self.game_phase == GamePhase::Playing {
            self.game_phase = GamePhase::Paused;
            self.map_expanded = false;
            self.interact_prompt = None;
            self.hovered_menu_btn = None;
        } else if self.mp.is_online_match() {
            // Keep online socket alive while paused!
            let safe_dt = clamp(dt, 0.0001, 0.05);
            self.step_multiplayer_network(safe_dt, &mut out_sounds);
            self.mp
                .step_outbound(safe_dt, &self.world, GamePhase::Paused);
            if self.game_phase == GamePhase::Paused {
                let layout = menu_layout::OnlinePauseLayout::from_screen(
                    input.window_width as f32,
                    input.window_height as f32,
                );
                let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
                self.hovered_menu_btn = hovered.map(|b| b as u8);
                let clicked = |b| input.mouse_left_pressed && hovered == Some(b);
                if input.just_pressed(Key::K)
                    || gp.pressed(GamepadButton::View)
                    || clicked(menu_layout::OnlinePauseButton::Controls)
                {
                    self.open_controls_overlay();
                    self.ui_feedback(&mut out_sounds);
                } else if input.just_pressed(Key::F)
                    || gp.pressed(GamepadButton::X)
                    || clicked(menu_layout::OnlinePauseButton::SwitchSide)
                {
                    let target = self.world.player().faction.enemy();
                    self.mp.request_switch_side(target);
                    self.ui_feedback(&mut out_sounds);
                } else if input.just_pressed(Key::H)
                    || gp.pressed(GamepadButton::Lb)
                    || clicked(menu_layout::OnlinePauseButton::Haptics)
                {
                    self.toggle_haptics();
                } else if input.just_pressed(Key::L)
                    || gp.pressed(GamepadButton::Y)
                    || clicked(menu_layout::OnlinePauseButton::LeaveMatch)
                {
                    self.mp.disconnect();
                    self.return_to_title();
                } else if pause_key
                    || input.just_pressed(Key::Enter)
                    || gp.pressed(GamepadButton::A)
                    || gp.pressed(GamepadButton::B)
                    || clicked(menu_layout::OnlinePauseButton::Resume)
                {
                    self.resume_playing(input);
                }
            }
        } else {
            let layout = menu_layout::PauseMenuLayout::from_screen(
                input.window_width as f32,
                input.window_height as f32,
            );
            let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
            self.hovered_menu_btn = hovered.map(|b| b as u8);
            let clicked = |b| input.mouse_left_pressed && hovered == Some(b);
            if input.just_pressed(Key::K)
                || gp.pressed(GamepadButton::View)
                || clicked(menu_layout::PauseButton::Controls)
            {
                self.open_controls_overlay();
                self.push_haptic(HapticCue::UiSelect);
            } else if input.just_pressed(Key::H)
                || gp.pressed(GamepadButton::Lb)
                || clicked(menu_layout::PauseButton::Haptics)
            {
                self.toggle_haptics();
            } else if input.just_pressed(Key::M)
                || gp.pressed(GamepadButton::Y)
                || clicked(menu_layout::PauseButton::MainMenu)
            {
                if self.campaign.active {
                    self.save_campaign_and_return_to_title();
                } else {
                    self.return_to_title();
                }
            } else if input.just_pressed(Key::R)
                || gp.pressed(GamepadButton::X)
                || clicked(menu_layout::PauseButton::Restart)
            {
                if self.campaign.active {
                    if self.campaign_patrol {
                        self.return_from_campaign_patrol_to_orbit();
                    } else {
                        self.retreat_campaign_battle_to_orbit();
                    }
                } else {
                    let was_click = input.mouse_left_pressed;
                    self.reset_match();
                    if was_click {
                        self.suppress_lmb_until_release = input.mouse_left_down;
                        self.apply_resume_fire_guard(0.15);
                    }
                }
            } else if pause_key
                || input.just_pressed(Key::Enter)
                || gp.pressed(GamepadButton::A)
                || gp.pressed(GamepadButton::B)
                || clicked(menu_layout::PauseButton::Resume)
            {
                self.resume_playing(input);
            }
        }
        self.smooth_mouse_delta = Vec2::ZERO;
        self.kb_look_ramp = 0.0;
        (out_sounds, self.build_engine_audio_state())
    }

    /// Returns `Some(early_return)` when the Title handler triggered a phase transition or reroll.
    #[inline(never)]
    pub(super) fn step_title_menu(
        &mut self,
        input: &InputState,
        esc_key: bool,
        sounds: &mut Vec<AudioCue>,
    ) -> Option<(Vec<AudioCue>, EngineAudioState)> {
        let gp = &input.gamepad;
        let mut reroll: Option<(u64, MapOverrides, GamePhase, bool)> = None;
        let mut ui_feedback = false;
        let mut ovr = self.map_overrides;
        let seed = self.world.seed;
        let layout = menu_layout::TitleLayout::from_screen(
            input.window_width as f32,
            input.window_height as f32,
        );
        let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
        self.hovered_menu_btn = hovered.map(menu_layout::TitleButton::as_u8);
        let clicked =
            |btn: menu_layout::TitleButton| input.mouse_left_pressed && hovered == Some(btn);

        if (input.just_pressed(Key::P) && !esc_key) || clicked(menu_layout::TitleButton::Online) {
            self.game_phase = GamePhase::Lobby;
            self.hovered_menu_btn = None;
            self.mp.enter_lobby();
            return Some((Vec::new(), self.build_engine_audio_state()));
        } else if input.just_pressed(Key::G)
            || gp.pressed(GamepadButton::Menu)
            || clicked(menu_layout::TitleButton::Campaign)
        {
            self.enter_campaign_from_title();
            self.ui_feedback(sounds);
            return Some((core::mem::take(sounds), self.build_engine_audio_state()));
        } else if input.just_pressed(Key::K)
            || gp.pressed(GamepadButton::View)
            || clicked(menu_layout::TitleButton::Controls)
        {
            self.open_controls_overlay();
            self.push_haptic(HapticCue::UiSelect);
            return Some((Vec::new(), self.build_engine_audio_state()));
        } else if input.just_pressed(Key::F)
            || gp.pressed(GamepadButton::Lb)
            || clicked(menu_layout::TitleButton::SwitchSide)
        {
            ovr.player_faction = Some(crate::world::toggle_playable(self.world.map.player_faction));
            reroll = Some((seed, ovr, GamePhase::Title, false));
            ui_feedback = true;
        } else if input.just_pressed(Key::M) || gp.pressed(GamepadButton::DpadUp) {
            ovr.archetype = Some(self.world.map.archetype.next());
            if self.world.map.is_indoor() {
                ovr.building_density = Some(BuildingDensity::Mixed);
            }
            reroll = Some((seed, ovr, GamePhase::Title, false));
            ui_feedback = true;
        } else if input.just_pressed(Key::L) || gp.pressed(GamepadButton::DpadDown) {
            if self.world.map.is_indoor() {
                ovr.indoor_layout = Some(self.world.map.indoor_layout.next());
            }
            ovr.building_density = Some(BuildingDensity::Indoor);
            reroll = Some((seed, ovr, GamePhase::Title, false));
            ui_feedback = true;
        } else if input.just_pressed(Key::Enter)
            || input.just_pressed(Key::Space)
            || gp.pressed(GamepadButton::A)
            || clicked(menu_layout::TitleButton::Deploy)
        {
            reroll = Some((seed, ovr, GamePhase::Playing, true));
        } else {
            let field = if input.mouse_left_pressed
                && let Some(menu_layout::TitleButton::MapField(f)) = hovered
            {
                Some(f)
            } else if input.just_pressed(Key::N) || gp.pressed(GamepadButton::X) {
                Some(menu_layout::MapConfigField::Seed)
            } else if input.just_pressed(Key::B) || gp.pressed(GamepadButton::Y) {
                Some(menu_layout::MapConfigField::Biome)
            } else if input.just_pressed(Key::W) || gp.pressed(GamepadButton::Rb) {
                Some(menu_layout::MapConfigField::Weather)
            } else if input.just_pressed(Key::D) || gp.pressed(GamepadButton::DpadRight) {
                Some(menu_layout::MapConfigField::Mode)
            } else if input.just_pressed(Key::S) || gp.pressed(GamepadButton::DpadLeft) {
                Some(menu_layout::MapConfigField::Size)
            } else {
                None
            };
            if let Some(f) = field
                && let Some((next_seed, next_ovr)) = self.cycle_sp_map_config_field(f)
            {
                reroll = Some((next_seed, next_ovr, GamePhase::Title, false));
                ui_feedback = true;
            }
        }

        if let Some((next_seed, next_ovr, next_phase, starting)) = reroll {
            self.rebuild_map(next_seed, next_ovr, next_phase);
            if ui_feedback {
                self.ui_feedback(sounds);
            }
            if starting {
                if input.mouse_left_pressed {
                    self.suppress_lmb_until_release = input.mouse_left_down;
                }
                self.apply_resume_fire_guard(0.15);
                return Some((Vec::new(), self.build_engine_audio_state()));
            }
            return Some((core::mem::take(sounds), self.build_engine_audio_state()));
        }
        None
    }

    #[inline(never)]
    pub(super) fn step_lobby_menu(
        &mut self,
        input: &InputState,
        esc_key: bool,
    ) -> Option<(Vec<AudioCue>, EngineAudioState)> {
        let gp = &input.gamepad;
        let layout = menu_layout::LobbyLayout::from_screen(
            input.window_width as f32,
            input.window_height as f32,
        );
        let mp_log = layout.to_logical(input.mouse_pos);
        let hov_btn = layout.hit_test_button(mp_log);
        let hov_room = layout.hit_test_room(mp_log, self.mp.lobby.rooms.len());
        self.mp.lobby.hovered_btn = hov_btn.map(|b| b as u8);
        self.mp.lobby.hovered_room = hov_room;
        let cls_wire = multiplayer::class_to_wire(self.selected_class);

        if esc_key || gp.pressed(GamepadButton::B) {
            if self.mp.lobby.code_focused {
                self.mp.lobby.code_focused = false;
            } else {
                self.mp.disconnect();
                self.game_phase = GamePhase::Title;
                return Some((Vec::new(), self.build_engine_audio_state()));
            }
        } else if input.mouse_left_pressed {
            if let Some(btn) = hov_btn {
                match btn {
                    menu_layout::LobbyButton::QuickPlay => {
                        self.mp.lobby.code_focused = false;
                        self.mp.connect_room("QUICK", cls_wire);
                    }
                    menu_layout::LobbyButton::HostRoom => self.host_lobby_room(),
                    menu_layout::LobbyButton::CodeInput => {
                        self.mp.lobby.code_focused = true;
                    }
                    menu_layout::LobbyButton::JoinCode => {
                        let code = self.mp.code_input_str();
                        if code.len() >= 2 {
                            self.mp.lobby.code_focused = false;
                            self.mp.connect_room(&code, cls_wire);
                        } else {
                            self.mp.lobby.code_focused = true;
                        }
                    }
                    menu_layout::LobbyButton::Faction => self.mp.cycle_faction_pref(),
                    menu_layout::LobbyButton::Refresh => self.mp.refresh_lobby(),
                    menu_layout::LobbyButton::Back => {
                        self.mp.disconnect();
                        self.game_phase = GamePhase::Title;
                        return Some((Vec::new(), self.build_engine_audio_state()));
                    }
                }
            } else if let Some(ri) = hov_room
                && let Some(row) = self.mp.lobby.rooms.get(ri).copied()
            {
                let code = crate::net::protocol::decode_ascii_str(&row.code);
                self.mp.lobby.code_focused = false;
                self.mp.connect_room(&code, cls_wire);
            } else {
                self.mp.lobby.code_focused = false;
            }
        } else if self.mp.lobby.code_focused {
            if input.backspace_pressed {
                self.mp.pop_code_char();
            }
            for &ch in input.typed_slice() {
                self.mp.push_code_char(ch);
            }
            if input.just_pressed(Key::Enter) {
                let code = self.mp.code_input_str();
                if code.len() >= 2 {
                    self.mp.lobby.code_focused = false;
                    self.mp.connect_room(&code, cls_wire);
                }
            }
        } else if input.just_pressed(Key::Num1) || gp.pressed(GamepadButton::A) {
            self.mp.connect_room("QUICK", cls_wire);
        } else if input.just_pressed(Key::Num2) || gp.pressed(GamepadButton::Y) {
            self.host_lobby_room();
        } else if input.just_pressed(Key::Num3) {
            self.mp.lobby.code_focused = true;
        } else if input.just_pressed(Key::F) || gp.pressed(GamepadButton::Lb) {
            self.mp.cycle_faction_pref();
        } else if input.just_pressed(Key::R) || gp.pressed(GamepadButton::X) {
            self.mp.refresh_lobby();
        } else if input.just_pressed(Key::Enter) {
            let code = self.mp.code_input_str();
            if code.len() >= 2 {
                self.mp.connect_room(&code, cls_wire);
            } else {
                self.mp.connect_room("QUICK", cls_wire);
            }
        }
        None
    }

    #[inline(never)]
    pub(super) fn step_endgame_menu(
        &mut self,
        input: &InputState,
        esc_key: bool,
        sounds: &mut Vec<AudioCue>,
    ) -> Option<(Vec<AudioCue>, EngineAudioState)> {
        let gp = &input.gamepad;
        if self.mp.is_online_match() {
            let layout = menu_layout::IntermissionLayout::from_screen(
                input.window_width as f32,
                input.window_height as f32,
            );
            let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
            self.hovered_menu_btn = hovered.map(|b| b as u8);
            let mut next_cfg = self.mp.room_config;
            let clicked = |btn: menu_layout::IntermissionButton| {
                input.mouse_left_pressed && hovered == Some(btn)
            };

            if input.just_pressed(Key::L)
                || esc_key
                || gp.pressed(GamepadButton::B)
                || clicked(menu_layout::IntermissionButton::LeaveMatch)
            {
                self.mp.disconnect();
                self.return_to_title();
                return Some((Vec::new(), self.build_engine_audio_state()));
            } else if input.just_pressed(Key::F)
                || gp.pressed(GamepadButton::Lb)
                || clicked(menu_layout::IntermissionButton::SwitchSide)
            {
                let target = self.world.player().faction.enemy();
                self.mp.request_switch_side(target);
                self.ui_feedback(sounds);
            } else if input.just_pressed(Key::Enter)
                || gp.pressed(GamepadButton::A)
                || clicked(menu_layout::IntermissionButton::Ready)
            {
                self.mp.toggle_intermission_ready();
                self.ui_feedback(sounds);
            } else {
                let mut cfg_changed = true;
                if input.just_pressed(Key::D)
                    || gp.pressed(GamepadButton::DpadRight)
                    || clicked(menu_layout::IntermissionButton::Mode)
                {
                    next_cfg.density = (next_cfg.density + 1) % 3;
                    next_cfg.archetype =
                        next_cfg
                            .archetype
                            .min(if next_cfg.density == 2 { 5 } else { 4 });
                } else if input.just_pressed(Key::S)
                    || gp.pressed(GamepadButton::DpadLeft)
                    || clicked(menu_layout::IntermissionButton::Size)
                {
                    next_cfg.map_size = (next_cfg.map_size + 1) % 3;
                } else if input.just_pressed(Key::M)
                    || gp.pressed(GamepadButton::DpadUp)
                    || clicked(menu_layout::IntermissionButton::Terrain)
                {
                    let arch_mod = if next_cfg.density == 2 { 6 } else { 5 };
                    next_cfg.archetype = (next_cfg.archetype + 1) % arch_mod;
                } else if input.just_pressed(Key::B)
                    || gp.pressed(GamepadButton::Y)
                    || clicked(menu_layout::IntermissionButton::Biome)
                {
                    next_cfg.biome = (next_cfg.biome + 1) % 5;
                } else if input.just_pressed(Key::W)
                    || gp.pressed(GamepadButton::Rb)
                    || clicked(menu_layout::IntermissionButton::Weather)
                {
                    next_cfg.weather = (next_cfg.weather + 1) % 5;
                } else if input.just_pressed(Key::N)
                    || gp.pressed(GamepadButton::X)
                    || clicked(menu_layout::IntermissionButton::Seed)
                {
                    next_cfg.seed = lcg_next_seed(next_cfg.seed as u64) as u32;
                } else {
                    cfg_changed = false;
                }
                if cfg_changed {
                    self.mp.send_room_config_req(
                        next_cfg.seed,
                        next_cfg.biome,
                        next_cfg.archetype,
                        next_cfg.density,
                        next_cfg.map_size,
                        next_cfg.weather,
                    );
                    self.ui_feedback(sounds);
                }
            }
            return None;
        }

        if self.campaign.active {
            let layout = menu_layout::CampaignDebriefLayout::from_screen(
                input.window_width as f32,
                input.window_height as f32,
            );
            let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
            self.hovered_menu_btn = hovered.map(|b| b as u8);
            if input.just_pressed(Key::M)
                || esc_key
                || gp.pressed(GamepadButton::B)
                || gp.pressed(GamepadButton::Y)
                || (input.mouse_left_pressed
                    && hovered == Some(menu_layout::EndgameButton::MainMenu))
            {
                self.save_campaign_and_return_to_title();
                return Some((Vec::new(), self.build_engine_audio_state()));
            } else if input.just_pressed(Key::Enter)
                || input.just_pressed(Key::R)
                || gp.pressed(GamepadButton::A)
                || (input.mouse_left_pressed
                    && hovered == Some(menu_layout::EndgameButton::Rematch))
            {
                self.return_to_campaign_orbit_from_debrief();
                self.ui_feedback(sounds);
                return Some((core::mem::take(sounds), self.build_engine_audio_state()));
            }
            return None;
        }

        let layout = menu_layout::EndgameLayout::from_screen(
            input.window_width as f32,
            input.window_height as f32,
        );
        let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
        self.hovered_menu_btn = hovered.map(|b| b as u8);
        if input.just_pressed(Key::M)
            || esc_key
            || gp.pressed(GamepadButton::B)
            || gp.pressed(GamepadButton::Y)
            || (input.mouse_left_pressed && hovered == Some(menu_layout::EndgameButton::MainMenu))
        {
            if self.mp.active {
                self.mp.disconnect();
            }
            self.return_to_title();
            return Some((Vec::new(), self.build_engine_audio_state()));
        } else if input.just_pressed(Key::R)
            || input.just_pressed(Key::Enter)
            || gp.pressed(GamepadButton::A)
            || (input.mouse_left_pressed && hovered == Some(menu_layout::EndgameButton::Rematch))
        {
            let clicked = input.mouse_left_pressed;
            self.reset_match();
            if clicked {
                self.suppress_lmb_until_release = input.mouse_left_down;
                self.apply_resume_fire_guard(0.15);
            }
            return Some((Vec::new(), self.build_engine_audio_state()));
        }
        None
    }

    #[inline(never)]
    pub(super) fn step_respawn_menu(
        &mut self,
        dt: f32,
        input: &InputState,
        sounds: &mut Vec<AudioCue>,
    ) {
        let gp = &input.gamepad;
        self.interact_prompt = None;
        self.ensure_valid_spawn_cp();
        let timer = {
            let p = self.world.player_mut();
            p.respawn_timer = (p.respawn_timer - dt).max(0.0);
            p.respawn_timer
        };
        let layout = respawn_layout::RespawnLayout::from_screen_for(
            input.window_width as f32,
            input.window_height as f32,
            self.death_info.active,
        );
        let cp_pos = self.compute_respawn_cp_map_pos();
        let cp_count = self.world.command_posts.len().min(MAX_CPS);
        let orbital_ok = self.orbital_spawn_available();
        let mp = layout.to_logical(input.mouse_pos);
        let online_respawn = self.mp.is_online_match();
        let hover_switch = online_respawn && layout.hit_test_switch_side(mp);
        self.hovered_menu_btn = if hover_switch { Some(1) } else { None };
        self.hovered_spawn_id = layout
            .hit_test_spawn(mp, &cp_pos[..cp_count], orbital_ok)
            .filter(|&id| self.is_valid_spawn_id(id));

        // Online Redeployment mid-match side switching via [F] or header pill (PRD 053)
        let switched_side = online_respawn
            && (input.just_pressed(Key::F) || (input.mouse_left_pressed && hover_switch));
        if switched_side {
            let target = self.world.player().faction.enemy();
            self.mp.request_switch_side(target);
            self.ui_feedback(sounds);
        }

        // Direct A..I Command Post hotkeys (when friendly) + Left/Right/Tab/D-Pad/Stick cycling
        const CP_KEYS: [Key; MAX_CPS] = [
            Key::A,
            Key::B,
            Key::C,
            Key::D,
            Key::E,
            Key::F,
            Key::G,
            Key::H,
            Key::I,
        ];
        let mut picked_hotkey = switched_side;
        if !picked_hotkey {
            for (ci, &k) in CP_KEYS.iter().take(cp_count).enumerate() {
                if online_respawn && k == Key::F {
                    continue;
                }
                if input.just_pressed(k) && self.is_valid_spawn_id(ci) {
                    self.selected_spawn_cp = ci;
                    picked_hotkey = true;
                    break;
                }
            }
        }
        if !picked_hotkey {
            if input.just_pressed(Key::Tab)
                || input.just_pressed(Key::Right)
                || gp.pressed(GamepadButton::DpadRight)
                || gp.stick_nav_right_pressed()
            {
                self.cycle_spawn_cp(1);
            } else if input.just_pressed(Key::Left)
                || gp.pressed(GamepadButton::DpadLeft)
                || gp.stick_nav_left_pressed()
            {
                self.cycle_spawn_cp(-1);
            }
        }
        if gp.pressed(GamepadButton::Rb) {
            self.cycle_unlocked_class(1, false);
        } else if gp.pressed(GamepadButton::Lb) {
            self.cycle_unlocked_class(-1, false);
        }

        // Toggle Primary A / Primary B for currently highlighted class via [R] or Xbox [Y]
        if input.just_pressed(Key::R) || gp.pressed(GamepadButton::Y) {
            self.toggle_class_weapon(self.selected_class);
            self.ui_feedback(sounds);
        }

        let mut trigger_deploy = timer <= 0.0
            && (input.just_pressed(Key::Enter)
                || input.just_pressed(Key::Space)
                || gp.pressed(GamepadButton::A));
        if input.mouse_left_pressed && !switched_side {
            if let Some(id) = self.hovered_spawn_id {
                if self.selected_spawn_cp == id && timer <= 0.0 {
                    trigger_deploy = true;
                } else {
                    self.selected_spawn_cp = id;
                }
            } else if let Some(var) = layout.hit_test_weapon(mp) {
                self.set_class_weapon(self.selected_class, var);
                self.ui_feedback(sounds);
            } else if let Some(cls_idx) = layout.hit_test_class(mp) {
                if cls_idx < 6 {
                    let cls = shields::class_for_slot(self.world.player().faction, cls_idx);
                    self.try_select_class(cls, false);
                }
            } else if layout.hit_test_deploy(mp) && timer <= 0.0 {
                trigger_deploy = true;
            }
        }

        if trigger_deploy {
            self.hovered_spawn_id = None;
            self.respawn_player();
            if input.mouse_left_pressed {
                self.suppress_lmb_until_release = input.mouse_left_down;
                self.apply_resume_fire_guard(0.15);
            }
        }
    }
}
