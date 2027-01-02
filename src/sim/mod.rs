pub mod aim_assist;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub mod capture;
pub mod combat;
pub mod cruiser_ops;
pub mod flight;
pub mod multiplayer;
pub mod shields;
pub mod tank;
pub mod vehicle_specs;
pub mod weapons;

use crate::ai::AiController;
use crate::controls::{
    ControlBindings, GameAction, KeyOrMouse, first_pressed_gamepad_bindable,
    first_pressed_kbm_bindable,
};
use crate::math::{
    FRAC_PI_2, Mat4, Mat4Ext, PI, Quat, QuatExt, Rng, TAU, Vec2, Vec3, Vec3Swizzles, clamp,
    deg_to_rad, lerp, smoothstep, world_to_screen,
};
use crate::platform::gamepad::{GamepadButton, ads_sensitivity_scale};
use crate::platform::{HapticCue, PendingHaptics};
use crate::terrain_math::{MAX_CORRIDORS, MAX_CPS, MapOverrides, MapSpec};
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use crate::types::CaptureShot;
use crate::types::{
    ActiveCaptureHud, AlertSeverity, AltitudeRegime, AudioCue, AwardTier, BlastDoorHud,
    CapitalShipHud, CombatAlert, CommandPostHud, DamageIndicator, DeathAttribution,
    EngineAudioState, Faction, FloorplanRect, GamePhase, IffMarker, InfantryClass, InputState, Key,
    KillFeedEntry, MeshId, MinimapBox, ORBITAL_SPAWN_ID, OffscreenMarker, OffscreenMarkerKind,
    PointLight, RadarBlip, RadarBlipKind, RenderInstance, RespawnMapDot, SceneSnapshot, ScorePopup,
    SoundEvent, SubsystemHud, TargetInfoHud, TelemetrySnapshot, WeaponVariant, menu_layout,
    respawn_layout,
};
use crate::world::{
    BlastDoorState, BoardingKind, EXTERIOR_TURRET_COUNT, ExteriorTurretKind, HoverTank, LockTarget,
    MAX_SECONDARY_AMMO, PLANET_CENTER, PLANET_RADIUS, PilotKind, Projectile, ProjectileKind,
    ProjectileSource, Trooper, World, push_explosion,
};

use aim_assist::{
    AimAssistRemotes, AimAssistState, AssistDomain, InfantryAssistParams, apply_bullet_magnetism,
    step_infantry_aim_assist,
};
use combat::{
    MatchState, step_conquest, step_cruiser_exterior_turrets, step_projectiles_and_explosions,
    trooper_ground_pos,
};
pub use combat::{hit_confirm_pitch, spatialize_cue};
use cruiser_ops::step_capital_ship_dynamics;
use flight::{
    FlightControlParams, LockMode, TargetLockState, build_target_info,
    compute_locked_target_info_for, compute_target_screen_pips_for, damp, damp_vec3,
    handle_destroyed_player_starfighter, locked_target_pos, step_manual_target_lock,
    step_player_starfighter, try_board_starfighter,
};
use tank::{handle_destroyed_player_tank, step_player_hover_tank, try_board_hover_tank};

pub const INITIAL_TICKETS: i32 = 150;
pub const DAMAGE_INDICATOR_DURATION: f32 = 1.4;
pub const SCORE_POPUP_DURATION: f32 = 2.4;
const CAPTURE_ZONE_RADIUS: f32 = 28.0;

const SENS_LABELS: [&str; 10] = [
    "SENS 40%",
    "SENS 60%",
    "SENS 80%",
    "SENS 100%",
    "SENS 120%",
    "SENS 140%",
    "SENS 160%",
    "SENS 180%",
    "SENS 200%",
    "SENS 220%",
];

/// Spring-damped stateful camera rig for silky infantry & starfighter feel (PRD 008).
#[derive(Debug, Clone, Copy)]
struct CameraRig {
    initialized: bool,
    eye: Vec3,
    target: Vec3,
    up: Vec3,
    fov_deg: f32,
    chase_bank: f32,
    landing_dip: f32,
    recoil_pitch: f32,
    cam_mode: u8,
    was_first_person: bool,
    last_anchor_pos: Vec3,
    last_anchor_yaw: f32,
    last_anchor_pitch: f32,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            initialized: false,
            eye: Vec3::ZERO,
            target: Vec3::NEG_Z,
            up: Vec3::Y,
            fov_deg: 65.0,
            chase_bank: 0.0,
            landing_dip: 0.0,
            recoil_pitch: 0.0,
            cam_mode: 0,
            was_first_person: false,
            last_anchor_pos: Vec3::ZERO,
            last_anchor_yaw: 0.0,
            last_anchor_pitch: 0.0,
        }
    }
}

/// Stored world-space directional damage source so HUD arcs dynamically track camera rotation.
#[derive(Debug, Clone, Copy)]
pub struct DamageSource {
    /// Unit horizontal world direction `(x, z)` pointing FROM player TOWARD attacker.
    pub world_dir_xz: Vec2,
    pub remaining_sec: f32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CameraOverride {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_deg: f32,
    pub reentry_intensity: f32,
    pub speed_factor: f32,
    pub damage_flash: f32,
}

/// Fixed-timestep Battlefront continuous space-to-ground simulation orchestrator.
pub struct Simulation {
    pub world: World,
    pub ai: AiController,
    pub map_overrides: MapOverrides,
    pub map_generation_rev: u32,
    pub time: f32,
    pub show_telemetry: bool,
    pub game_phase: GamePhase,
    pub vanguard_tickets: i32,
    pub dominion_tickets: i32,
    pub starting_tickets: i32,
    pub selected_class: InfantryClass,
    pub selected_weapon_variant: [WeaponVariant; 6],
    pub class_mastery: [u32; 6],
    pub selected_spawn_cp: usize,
    pub hovered_spawn_id: Option<usize>,
    pub hovered_menu_btn: Option<u8>,
    pub first_person: bool,
    pub map_expanded: bool,
    pub interact_prompt: Option<String>,
    pub hit_marker: f32,
    pub kill_marker: f32,
    pub damage_flash: f32,
    pub player_kills: u32,
    pub player_captures: u32,
    pub player_subsystems_destroyed: u32,
    pub player_score: u32,
    pub unlocked_jet: bool,
    pub unlocked_infiltrator: bool,
    pub kill_feed: Vec<KillFeedEntry>,
    pub damage_sources: Vec<DamageSource>,
    pub score_popups: Vec<ScorePopup>,
    pub fire_bloom: f32,
    pub stamina: f32,
    pub ads_factor: f32,
    recon_overcharge_timer: f32,
    pub cursor_locked: bool,
    pub gamepad_connected: bool,
    pub using_gamepad: bool,
    pub using_touch: bool,
    pub has_hardware_keyboard: bool,
    pub aim_assist_state: AimAssistState,
    gamepad_sprint_latched: bool,
    pub look_sensitivity: f32,
    pub invert_flight_pitch: bool,
    pub haptics_enabled: bool,
    pending_haptic: PendingHaptics,
    pub cam_zoom_offset: f32,
    pub ground_lock: TargetLockState,
    sens_step: i8,
    control_alert_text: &'static str,
    control_alert_timer: f32,
    upgrade_alert_text: &'static str,
    upgrade_alert_timer: f32,
    spool_audio_timer: f32,
    smooth_mouse_delta: Vec2,
    kb_look_ramp: f32,
    scroll_class_accum: f32,
    cam_rig: CameraRig,
    orbit_achieved_timer: f32,
    prev_altitude_regime: AltitudeRegime,
    boarded_enemy_cruiser_alerted: bool,
    ticket_bleed_accum: f32,
    reentry_sound_cooldown: f32,
    match_end_sound_played: bool,
    suppress_lmb_until_release: bool,
    turret_rng: Rng,
    pub death_info: DeathAttribution,
    pub mp: multiplayer::MultiplayerSession,
    // Mappable controls, live remapping overlay, and persistence state (PRD 055)
    pub controls: ControlBindings,
    pub controls_open: bool,
    pub controls_tab: u8,
    pub controls_selected_row: u8,
    pub controls_listening: Option<GameAction>,
    pub controls_hovered: Option<u8>,
    controls_notice: &'static str,
    controls_notice_timer: f32,
    controls_persist_enabled: bool,
    controls_dirty: bool,
}

impl Simulation {
    pub fn new(seed: u64) -> Self {
        Self::new_with_overrides(seed, MapOverrides::default())
    }

    pub fn new_with_overrides(seed: u64, map_overrides: MapOverrides) -> Self {
        let map = MapSpec::generate(seed, map_overrides);
        let starting_tickets =
            crate::world::roster_for_size(map.map_size, map.is_indoor()).starting_tickets;
        Self {
            world: World::from_map(map),
            ai: AiController::new(seed),
            map_overrides,
            map_generation_rev: 1,
            time: 0.0,
            show_telemetry: false,
            game_phase: GamePhase::Title,
            vanguard_tickets: starting_tickets,
            dominion_tickets: starting_tickets,
            starting_tickets,
            selected_class: InfantryClass::Trooper,
            selected_weapon_variant: [WeaponVariant::PrimaryA; 6],
            class_mastery: [0; 6],
            selected_spawn_cp: 0,
            hovered_spawn_id: None,
            hovered_menu_btn: None,
            first_person: false,
            map_expanded: false,
            interact_prompt: None,
            hit_marker: 0.0,
            kill_marker: 0.0,
            damage_flash: 0.0,
            player_kills: 0,
            player_captures: 0,
            player_subsystems_destroyed: 0,
            player_score: 0,
            unlocked_jet: false,
            unlocked_infiltrator: false,
            kill_feed: Vec::new(),
            damage_sources: Vec::new(),
            score_popups: Vec::new(),
            fire_bloom: 0.0,
            stamina: 1.0,
            ads_factor: 0.0,
            recon_overcharge_timer: 0.0,
            cursor_locked: false,
            gamepad_connected: false,
            using_gamepad: false,
            using_touch: false,
            has_hardware_keyboard: !cfg!(target_os = "android"),
            aim_assist_state: AimAssistState::default(),
            gamepad_sprint_latched: false,
            look_sensitivity: 1.0,
            invert_flight_pitch: false,
            haptics_enabled: true,
            pending_haptic: PendingHaptics::new(),
            cam_zoom_offset: 0.0,
            ground_lock: TargetLockState::default(),
            sens_step: 3,
            control_alert_text: "",
            control_alert_timer: 0.0,
            upgrade_alert_text: "",
            upgrade_alert_timer: 0.0,
            spool_audio_timer: 0.0,
            smooth_mouse_delta: Vec2::ZERO,
            kb_look_ramp: 0.0,
            scroll_class_accum: 0.0,
            cam_rig: CameraRig::default(),
            orbit_achieved_timer: 0.0,
            prev_altitude_regime: AltitudeRegime::Ground,
            boarded_enemy_cruiser_alerted: false,
            ticket_bleed_accum: 0.0,
            reentry_sound_cooldown: 0.0,
            match_end_sound_played: false,
            suppress_lmb_until_release: false,
            turret_rng: Rng::from_seed(seed ^ 0x5455_5252_4554_5331),
            death_info: DeathAttribution::default(),
            mp: multiplayer::MultiplayerSession::default(),
            controls: ControlBindings::defaults(),
            controls_open: false,
            controls_tab: 0,
            controls_selected_row: 0,
            controls_listening: None,
            controls_hovered: None,
            controls_notice: "",
            controls_notice_timer: 0.0,
            controls_persist_enabled: false,
            controls_dirty: false,
        }
    }

    #[inline(never)]
    fn sync_tuning_from_controls(&mut self) {
        self.look_sensitivity = self.controls.look_sensitivity;
        self.sens_step = (((self.look_sensitivity - 0.4) / 0.2).round() as i8).clamp(0, 9);
        self.invert_flight_pitch = self.controls.invert_y;
    }

    #[inline(never)]
    fn mark_controls_modified(&mut self) {
        self.controls_dirty = true;
        #[cfg(not(target_arch = "wasm32"))]
        if self.controls_persist_enabled {
            crate::controls::save_native_bindings(&self.controls);
        }
    }

    /// Applies an externally loaded `ControlBindings` snapshot (e.g. WASM `localStorage`).
    #[inline(never)]
    pub fn set_controls(&mut self, bindings: ControlBindings) {
        self.controls = bindings;
        self.sync_tuning_from_controls();
        self.controls_dirty = false;
    }

    /// Returns `true` once after any control binding or tuning change so WASM can persist it.
    #[inline]
    pub fn take_controls_dirty(&mut self) -> bool {
        let was = self.controls_dirty;
        self.controls_dirty = false;
        was
    }

    /// Enables ~/.config/orbital-front/controls.cfg load & save for interactive desktop runs.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    pub fn enable_native_controls_persistence(&mut self) {
        if let Some(loaded) = crate::controls::load_native_bindings() {
            self.controls = loaded;
            self.sync_tuning_from_controls();
        }
        self.controls_persist_enabled = true;
    }

    #[inline]
    pub const fn show_keyboard_ui(&self) -> bool {
        !self.using_touch || self.has_hardware_keyboard
    }

    #[inline(never)]
    fn open_controls_overlay(&mut self) {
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
    fn step_controls_overlay(&mut self, dt: f32, input: &InputState, sounds: &mut Vec<AudioCue>) {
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
            if self.controls_tab == 0 {
                if let Some(btn) = first_pressed_gamepad_bindable(input) {
                    let swapped = self.controls.rebind_gamepad(action, btn);
                    self.controls_listening = None;
                    self.controls_notice = if swapped {
                        "CONFLICT SWAPPED"
                    } else {
                        "BINDING UPDATED"
                    };
                    self.controls_notice_timer = 2.0;
                    self.mark_controls_modified();
                    AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
                    self.push_haptic(HapticCue::UiSelect);
                }
            } else if self.controls_tab == 1
                && let Some(km) = first_pressed_kbm_bindable(input)
            {
                let swapped = self.controls.rebind_kbm(action, km);
                self.controls_listening = None;
                self.controls_notice = if swapped {
                    "CONFLICT SWAPPED"
                } else {
                    "BINDING UPDATED"
                };
                self.controls_notice_timer = 2.0;
                self.mark_controls_modified();
                self.suppress_lmb_until_release = input.mouse_left_down;
                AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
                self.push_haptic(HapticCue::UiSelect);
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
        } else if gp.pressed(GamepadButton::Lb) {
            next_tab = if show_kbm {
                (self.controls_tab + 2) % 3
            } else if self.controls_tab == 0 {
                2
            } else {
                0
            };
        } else if gp.pressed(GamepadButton::Rb) {
            next_tab = if show_kbm {
                (self.controls_tab + 1) % 3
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
            AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
            self.push_haptic(HapticCue::UiSelect);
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
            AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
            self.push_haptic(HapticCue::UiSelect);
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
            let mut changed = false;
            let mut step_dir: i8 = 0;
            if input.just_pressed(Key::Left)
                || input.just_pressed(Key::A)
                || gp.pressed(GamepadButton::DpadLeft)
            {
                step_dir = -1;
            } else if input.just_pressed(Key::Right)
                || input.just_pressed(Key::D)
                || gp.pressed(GamepadButton::DpadRight)
            {
                step_dir = 1;
            }

            if input.mouse_left_pressed {
                match hovered {
                    Some(menu_layout::ControlsHit::SensMinus) => {
                        self.controls_selected_row = 0;
                        self.controls.adjust_sensitivity(-0.10);
                        changed = true;
                    }
                    Some(menu_layout::ControlsHit::SensPlus) => {
                        self.controls_selected_row = 0;
                        self.controls.adjust_sensitivity(0.10);
                        changed = true;
                    }
                    Some(menu_layout::ControlsHit::DeadzoneMinus) => {
                        self.controls_selected_row = 1;
                        self.controls.adjust_deadzone(-0.02);
                        changed = true;
                    }
                    Some(menu_layout::ControlsHit::DeadzonePlus) => {
                        self.controls_selected_row = 1;
                        self.controls.adjust_deadzone(0.02);
                        changed = true;
                    }
                    Some(menu_layout::ControlsHit::InvertYToggle) => {
                        self.controls_selected_row = 2;
                        self.controls.toggle_invert_y();
                        changed = true;
                    }
                    Some(menu_layout::ControlsHit::AimAssistMinus) => {
                        self.controls_selected_row = 3;
                        self.controls.step_aim_assist(-1);
                        changed = true;
                    }
                    Some(menu_layout::ControlsHit::AimAssistPlus)
                    | Some(menu_layout::ControlsHit::AimAssistCycle) => {
                        self.controls_selected_row = 3;
                        self.controls.step_aim_assist(1);
                        changed = true;
                    }
                    _ => {}
                }
            } else if step_dir != 0 {
                match self.controls_selected_row {
                    0 => {
                        self.controls.adjust_sensitivity(0.10 * (step_dir as f32));
                        changed = true;
                    }
                    1 => {
                        self.controls.adjust_deadzone(0.02 * (step_dir as f32));
                        changed = true;
                    }
                    2 => {
                        self.controls.toggle_invert_y();
                        changed = true;
                    }
                    _ => {
                        self.controls.step_aim_assist(step_dir);
                        changed = true;
                    }
                }
            } else if input.just_pressed(Key::Enter) || gp.pressed(GamepadButton::A) {
                if self.controls_selected_row == 2 {
                    self.controls.toggle_invert_y();
                    changed = true;
                } else if self.controls_selected_row == 3 {
                    self.controls.step_aim_assist(1);
                    changed = true;
                }
            }

            if changed {
                self.sync_tuning_from_controls();
                self.controls_notice = "TUNING SAVED";
                self.controls_notice_timer = 1.6;
                self.mark_controls_modified();
                AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
                self.push_haptic(HapticCue::UiSelect);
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

    /// Starts connecting to a multiplayer room and enters `GamePhase::Lobby` until `Welcome` arrives.
    #[inline(never)]
    pub fn start_multiplayer_room(&mut self, room_code: &str) {
        self.game_phase = GamePhase::Lobby;
        self.mp.enter_lobby();
        self.mp
            .connect_room(room_code, multiplayer::class_to_wire(self.selected_class));
    }

    /// Suppresses local AI infantry & AI-piloted vehicles for pure human PvP (`--mp-no-bots`).
    #[inline(never)]
    fn suppress_local_ai_bots(&mut self) {
        if self.world.troopers.len() > 1 {
            self.world.troopers.truncate(1);
        }
        for f in &mut self.world.starfighters {
            if f.pilot == PilotKind::Ai {
                f.alive = false;
            }
        }
        for k in &mut self.world.hover_tanks {
            if k.pilot == PilotKind::Ai {
                k.alive = false;
            }
        }
    }

    #[inline(never)]
    fn step_multiplayer_network(&mut self, dt: f32, sounds: &mut Vec<AudioCue>) {
        if self.game_phase == GamePhase::Lobby || self.mp.active {
            self.mp.poll_lobby(
                dt,
                multiplayer::class_to_wire(self.selected_class),
                self.game_phase == GamePhase::Lobby,
            );
        }
        if !self.mp.active {
            return;
        }
        let (listener_pos, listener_right) = self.listener_frame();
        let mut mp_haptic = PendingHaptics::new();
        {
            let mut hooks = multiplayer::MpSimHooks {
                world: &mut self.world,
                game_phase: &mut self.game_phase,
                vanguard_tickets: &mut self.vanguard_tickets,
                dominion_tickets: &mut self.dominion_tickets,
                player_kills: &mut self.player_kills,
                player_score: &mut self.player_score,
                hit_marker: &mut self.hit_marker,
                kill_marker: &mut self.kill_marker,
                damage_flash: &mut self.damage_flash,
                kill_feed: &mut self.kill_feed,
                damage_sources: &mut self.damage_sources,
                score_popups: &mut self.score_popups,
                listener_pos,
                listener_right,
                sounds,
                pending_haptic: &mut mp_haptic,
                death_info: &mut self.death_info,
            };
            self.mp.step_inbound(dt, &mut hooks);
        }
        self.merge_haptics(mp_haptic);

        if let Some(w) = self.mp.pending_welcome.take() {
            let ovr = multiplayer::wire_map_overrides(
                w.biome,
                w.archetype,
                w.density,
                w.map_size,
                w.weather,
                w.assigned_faction,
            );
            self.rebuild_map(w.seed, ovr, GamePhase::Playing);
            if self.mp.mp_no_bots {
                self.suppress_local_ai_bots();
            }
            self.apply_resume_fire_guard(0.15);
        } else if let Some(mr) = self.mp.pending_match_reset.take() {
            let ovr = multiplayer::wire_map_overrides(
                mr.biome,
                mr.archetype,
                mr.density,
                mr.map_size,
                mr.weather,
                self.mp.assigned_faction,
            );
            self.rebuild_map(mr.new_seed as u64, ovr, GamePhase::Playing);
            if self.mp.mp_no_bots {
                self.suppress_local_ai_bots();
            }
            self.apply_resume_fire_guard(0.15);
        } else if let Some(new_faction) = self.mp.pending_side_change.take() {
            self.apply_local_side_change(new_faction);
        }
    }

    /// Applies an authoritative `ServerMsg::SideChanged` for the local player cleanly across
    /// active combat, Online Pause, Redeployment, and Intermission (PRD 053).
    #[inline(never)]
    fn apply_local_side_change(&mut self, new_faction: Faction) {
        self.map_overrides.player_faction = Some(new_faction);
        self.world.map.player_faction = new_faction;

        // Remap or clear faction-exclusive slot-5 elite class (Aegis <-> Infiltrator)
        if new_faction == Faction::Vanguard && self.selected_class == InfantryClass::Infiltrator {
            self.selected_class = if self.is_class_unlocked(InfantryClass::Aegis) {
                InfantryClass::Aegis
            } else {
                InfantryClass::Trooper
            };
        } else if new_faction == Faction::Dominion && self.selected_class == InfantryClass::Aegis {
            self.selected_class = if self.is_class_unlocked(InfantryClass::Infiltrator) {
                InfantryClass::Infiltrator
            } else {
                InfantryClass::Trooper
            };
        }

        let (ship_id, tank_id) = {
            let p = self.world.player_mut();
            p.faction = new_faction;
            if matches!(self.game_phase, GamePhase::Playing | GamePhase::Paused) {
                (p.in_ship_id.take(), p.in_tank_id.take())
            } else {
                (None, None)
            }
        };

        if let Some(sid) = ship_id
            && let Some(s) = self.world.fighter_by_id_mut(sid)
        {
            s.pilot = if s.home_pad.is_some()
                || s.home_cruiser.is_some()
                || s.home_indoor_bay.is_some()
            {
                PilotKind::Parked
            } else {
                PilotKind::Ai
            };
        }
        if let Some(tid) = tank_id
            && let Some(t) = self.world.tank_by_id_mut(tid)
        {
            t.pilot = if t.home_cp.is_some() {
                PilotKind::Parked
            } else {
                PilotKind::Ai
            };
        }

        match self.game_phase {
            GamePhase::Playing | GamePhase::Paused => {
                let p = self.world.player_mut();
                p.alive = false;
                p.health = 0.0;
                p.shield = 0.0;
                p.on_cruiser_hangar = None;
                p.respawn_timer = 0.0;
                self.death_info.clear();
                self.ground_lock.clear();
                self.damage_sources.clear();
                self.interact_prompt = None;
                self.map_expanded = false;
                self.hovered_menu_btn = None;
                self.selected_spawn_cp = self.closest_friendly_cp_to_center();
                self.ensure_valid_spawn_cp();
                self.game_phase = GamePhase::Respawn;
            }
            GamePhase::Respawn => {
                let cls = self.selected_class;
                let p = self.world.player_mut();
                let was_alive = p.alive;
                let prev_timer = p.respawn_timer;
                p.apply_class(cls);
                p.alive = was_alive;
                p.respawn_timer = prev_timer;
                self.selected_spawn_cp = self.closest_friendly_cp_to_center();
                self.ensure_valid_spawn_cp();
            }
            GamePhase::Victory | GamePhase::Defeat | GamePhase::Title | GamePhase::Lobby => {}
        }
    }

    /// Queues a player-only haptic cue for this tick using priority preemption (zero heap alloc).
    #[inline(never)]
    pub fn push_haptic(&mut self, cue: HapticCue) {
        if self.haptics_enabled {
            self.pending_haptic.push(cue);
        }
    }

    /// Queues a player-only rich rumble cue without touching the Force Touch trackpad channel.
    #[inline(never)]
    pub fn push_rumble_haptic(&mut self, cue: HapticCue) {
        if self.haptics_enabled {
            self.pending_haptic.push_rumble_only(cue);
        }
    }

    /// Queues a climax rumble-only cue (replacing equal-priority rumble cues) without touching trackpad.
    #[inline(never)]
    pub fn push_rumble_override_haptic(&mut self, cue: HapticCue) {
        if self.haptics_enabled {
            self.pending_haptic.push_rumble_override(cue);
        }
    }

    /// Queues a PRD 046 trackpad cue alongside a distinct PRD 062 rich rumble cue.
    #[inline(never)]
    pub fn push_dual_haptic(&mut self, trackpad_cue: HapticCue, rumble_cue: HapticCue) {
        if self.haptics_enabled {
            self.pending_haptic.push_dual(trackpad_cue, rumble_cue);
        }
    }

    /// Merges a dual-channel `PendingHaptics` snapshot into this tick's pending cues.
    #[inline(never)]
    pub fn merge_haptics(&mut self, pending: PendingHaptics) {
        if self.haptics_enabled {
            self.pending_haptic.merge_from(pending);
        }
    }

    /// Drains the highest-priority pending **trackpad** haptic cue queued by the simulation
    /// (100% PRD 046 semantics; never returns rumble-only PRD 062 cues).
    #[inline(never)]
    pub fn take_haptic(&mut self) -> Option<HapticCue> {
        if self.haptics_enabled {
            self.pending_haptic.trackpad.take()
        } else {
            self.pending_haptic.clear();
            None
        }
    }

    /// Drains the highest-priority pending **rich rumble** cue queued by the simulation.
    #[inline(never)]
    pub fn take_rumble_haptic(&mut self) -> Option<HapticCue> {
        if self.haptics_enabled {
            self.pending_haptic.rumble.take()
        } else {
            self.pending_haptic.clear();
            None
        }
    }

    /// Drains both independent haptic channels (trackpad + rich rumble) atomically.
    #[inline(never)]
    pub fn take_haptics(&mut self) -> PendingHaptics {
        let out = self.pending_haptic;
        self.pending_haptic.clear();
        if self.haptics_enabled {
            out
        } else {
            PendingHaptics::new()
        }
    }

    /// Enables or disables haptics, immediately clearing any queued cue when turned OFF.
    #[inline(never)]
    pub fn set_haptics_enabled(&mut self, enabled: bool) {
        self.haptics_enabled = enabled;
        if !enabled {
            self.pending_haptic.clear();
        }
    }

    /// Returns the player's currently designated manual lock target across Starfighter, Hover Tank, or Infantry.
    pub fn active_locked_target(&self) -> Option<LockTarget> {
        if let Some(ship_id) = self.world.player().in_ship_id {
            self.world
                .fighter_by_id(ship_id)
                .and_then(|s| s.locked_target)
        } else {
            self.ground_lock.target
        }
    }

    /// Returns the player's current manual target lock progression (`0.0..=1.0`).
    pub fn active_lock_progress(&self) -> f32 {
        if let Some(ship_id) = self.world.player().in_ship_id {
            self.world
                .fighter_by_id(ship_id)
                .map_or(0.0, |s| s.missile_lock)
        } else {
            self.ground_lock.progress
        }
    }

    /// Rebuilds the world with a new seed/overrides and bumps `map_generation_rev` so the renderer
    /// hot-swaps `Terrain` and `PlanetSphere` GPU meshes cleanly.
    #[inline(never)]
    pub fn rebuild_map(&mut self, seed: u64, overrides: MapOverrides, phase: GamePhase) {
        let rev = self.map_generation_rev.wrapping_add(1);
        let show_tel = self.show_telemetry;
        let sens_step = self.sens_step;
        let look_sens = self.look_sensitivity;
        let invert_pitch = self.invert_flight_pitch;
        let haptics_enabled = self.haptics_enabled;
        let gp_conn = self.gamepad_connected;
        let using_gp = self.using_gamepad;
        let using_touch = self.using_touch;
        let has_hw_kb = self.has_hardware_keyboard;
        let mut controls = self.controls;
        controls.set_look_sensitivity(look_sens);
        controls.invert_y = invert_pitch;
        let controls_persist = self.controls_persist_enabled;
        let controls_dirty = self.controls_dirty;
        let mp = core::mem::take(&mut self.mp);
        *self = Self::new_with_overrides(seed, overrides);
        self.mp = mp;
        self.map_generation_rev = rev;
        self.show_telemetry = show_tel;
        self.sens_step = sens_step;
        self.look_sensitivity = look_sens;
        self.invert_flight_pitch = invert_pitch;
        self.haptics_enabled = haptics_enabled;
        self.gamepad_connected = gp_conn;
        self.using_gamepad = using_gp;
        self.using_touch = using_touch;
        self.has_hardware_keyboard = has_hw_kb;
        self.controls = controls;
        self.controls_persist_enabled = controls_persist;
        self.controls_dirty = controls_dirty;
        self.game_phase = phase;
    }

    pub fn reset_match(&mut self) {
        let seed = self.world.seed.wrapping_add(1);
        let ovr = MapOverrides {
            symmetry: self.map_overrides.symmetry,
            building_density: self.map_overrides.building_density,
            map_size: self.map_overrides.map_size,
            player_faction: self.map_overrides.player_faction,
            ..MapOverrides::default()
        };
        self.rebuild_map(seed, ovr, GamePhase::Playing);
    }

    /// Returns cleanly to `GamePhase::Title` while preserving the active seed, map overrides
    /// (mode/size/biome/terrain/layout/weather), look sensitivity, pitch invert, and telemetry
    /// preference, clearing match overlays, unlocking the cursor, and muting audio (PRD 030).
    #[inline(never)]
    pub fn return_to_title(&mut self) {
        let seed = self.world.seed;
        let ovr = self.map_overrides;
        self.rebuild_map(seed, ovr, GamePhase::Title);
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
                    ovr.building_density = Some(crate::terrain_math::BuildingDensity::Indoor);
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
                let next_seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407)
                    % 99_999
                    + 1;
                let base_ovr = MapOverrides {
                    symmetry: ovr.symmetry,
                    building_density: ovr.building_density,
                    map_size: ovr.map_size,
                    player_faction: ovr.player_faction,
                    ..MapOverrides::default()
                };
                Some((next_seed, base_ovr))
            }
        }
    }

    #[inline]
    pub fn is_class_unlocked(&self, class: InfantryClass) -> bool {
        match class {
            InfantryClass::Jet => {
                self.unlocked_jet || self.player_score >= class.unlock_threshold()
            }
            InfantryClass::Infiltrator | InfantryClass::Aegis => {
                self.unlocked_infiltrator || self.player_score >= class.unlock_threshold()
            }
            _ => true,
        }
    }

    #[inline(never)]
    fn check_bonus_unlocks(&mut self, sounds: &mut Vec<AudioCue>) {
        let p_fac = self.world.player().faction;
        if !self.unlocked_jet && self.player_score >= InfantryClass::Jet.unlock_threshold() {
            self.unlocked_jet = true;
            self.control_alert_text = if p_fac == Faction::Dominion {
                "SIEGE JET UNLOCKED [5]"
            } else {
                "JET COMMANDO UNLOCKED [5]"
            };
            self.control_alert_timer = 3.2;
            AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.18);
            self.push_rumble_haptic(HapticCue::CpCapture);
        }
        if !self.unlocked_infiltrator
            && self.player_score >= InfantryClass::Infiltrator.unlock_threshold()
        {
            self.unlocked_infiltrator = true;
            self.control_alert_text = if p_fac == Faction::Dominion {
                "SHADOW INFILTRATOR UNLOCKED [6]"
            } else {
                "AEGIS WARDEN UNLOCKED [6]"
            };
            self.control_alert_timer = 3.2;
            AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.32);
            self.push_rumble_haptic(HapticCue::CpCapture);
        }
    }

    #[inline]
    pub fn active_weapon_variant(&self, class: InfantryClass) -> WeaponVariant {
        self.selected_weapon_variant[class.slot_index()]
    }

    #[inline]
    pub fn active_weapon_tier(&self, class: InfantryClass) -> AwardTier {
        AwardTier::from_mastery(self.class_mastery[class.slot_index()])
    }

    #[inline(never)]
    pub fn set_class_weapon(&mut self, class: InfantryClass, variant: WeaponVariant) {
        let ci = class.slot_index();
        self.selected_weapon_variant[ci] = variant;
        let p = self.world.player_mut();
        if p.class == class {
            p.weapon_variant = variant;
            p.spool_frac = 0.0;
            p.charge_frac = 0.0;
            p.burst_shots_left = 0;
            p.burst_shot_timer = 0.0;
        }
    }

    #[inline(never)]
    pub fn toggle_class_weapon(&mut self, class: InfantryClass) {
        let next = self.selected_weapon_variant[class.slot_index()].toggle();
        self.set_class_weapon(class, next);
    }

    #[inline(never)]
    fn sync_class_mastery(&mut self, prev_score: u32, sounds: &mut Vec<AudioCue>) {
        if self.player_score <= prev_score {
            return;
        }
        let delta = self.player_score - prev_score;
        let ci = self.selected_class.slot_index();
        let prev_tier = AwardTier::from_mastery(self.class_mastery[ci]);
        self.class_mastery[ci] = self.class_mastery[ci].saturating_add(delta);
        let new_tier = AwardTier::from_mastery(self.class_mastery[ci]);
        if new_tier > prev_tier {
            let spec = weapons::weapon_spec(self.selected_class, self.selected_weapon_variant[ci]);
            self.upgrade_alert_text = weapons::upgrade_alert_for(spec, new_tier);
            self.upgrade_alert_timer = 3.8;
            AudioCue::push_ui_pitched(
                sounds,
                SoundEvent::CaptureComplete,
                if new_tier == AwardTier::Mk3 {
                    1.40
                } else {
                    1.24
                },
            );
        }
    }

    #[inline(never)]
    fn try_select_class(&mut self, new_class: InfantryClass, apply_live: bool) {
        if !self.is_class_unlocked(new_class) {
            self.control_alert_text = match new_class {
                InfantryClass::Jet => {
                    if self.world.player().faction == Faction::Dominion {
                        "SIEGE JET LOCKED // 400 PTS"
                    } else {
                        "JET COMMANDO LOCKED // 400 PTS"
                    }
                }
                InfantryClass::Aegis => "AEGIS WARDEN LOCKED // 750 PTS",
                InfantryClass::Infiltrator => "SHADOW INFILTRATOR LOCKED // 750 PTS",
                _ => "",
            };
            self.control_alert_timer = 2.0;
            return;
        }
        let prev_class = self.selected_class;
        self.selected_class = new_class;
        if apply_live && self.world.player().alive && !self.world.player().in_vehicle() {
            let var = self.selected_weapon_variant[new_class.slot_index()];
            let p = self.world.player_mut();
            p.apply_class(new_class);
            p.weapon_variant = var;
        }
        if new_class != prev_class {
            self.recon_overcharge_timer = 0.0;
            self.push_haptic(HapticCue::UiSelect);
        }
    }

    #[inline(never)]
    fn cycle_unlocked_class(&mut self, step_dir: i32, apply_live: bool) {
        let faction = self.world.player().faction;
        let prev_class = self.selected_class;
        let idx = self.selected_class.slot_index() as i32;
        let n = 6i32;
        for k in 1..=n {
            let slot = (idx + step_dir * k).rem_euclid(n) as usize;
            let cand = shields::class_for_slot(faction, slot);
            if self.is_class_unlocked(cand) {
                self.selected_class = cand;
                if apply_live && self.world.player().alive && !self.world.player().in_vehicle() {
                    let var = self.selected_weapon_variant[cand.slot_index()];
                    let p = self.world.player_mut();
                    p.apply_class(cand);
                    p.weapon_variant = var;
                }
                if cand != prev_class {
                    self.push_haptic(HapticCue::UiSelect);
                }
                break;
            }
        }
    }

    #[inline(never)]
    fn apply_resume_fire_guard(&mut self, min_cd: f32) {
        let (ship_id, tank_id) = {
            let p = self.world.player_mut();
            p.fire_cooldown = p.fire_cooldown.max(min_cd);
            (p.in_ship_id, p.in_tank_id)
        };
        if let Some(id) = ship_id
            && let Some(ship) = self.world.fighter_by_id_mut(id)
        {
            ship.fire_cooldown = ship.fire_cooldown.max(min_cd);
        }
        if let Some(id) = tank_id
            && let Some(tank) = self.world.tank_by_id_mut(id)
        {
            tank.fire_cooldown = tank.fire_cooldown.max(min_cd);
            tank.coax_cooldown = tank.coax_cooldown.max(min_cd);
        }
    }

    /// Computes the active audio listener frame `(position, right_axis)` from the piloted
    /// starfighter, hover tank, or infantry player heading.
    pub fn listener_frame(&self) -> (Vec3, Vec3) {
        let p = self.world.player();
        if let Some(ship_id) = p.in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            return (ship.position, ship.rotation.right().normalize_or_zero());
        }
        if let Some(tank_id) = p.in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            let (s, c) = tank.turret_yaw.sin_cos();
            return (
                tank.position + Vec3::new(0.0, 2.4, 0.0),
                Vec3::new(c, 0.0, -s),
            );
        }
        (p.eye_pos(), p.right_horizontal())
    }

    pub fn step(&mut self, dt: f32, input: &InputState) -> (Vec<AudioCue>, EngineAudioState) {
        self.cursor_locked = input.cursor_locked;
        self.gamepad_connected = input.gamepad_connected;
        self.using_gamepad = input.using_gamepad;
        self.using_touch = input.using_touch;
        self.has_hardware_keyboard = input.has_hardware_keyboard;
        let gp = &input.gamepad;

        if input.just_pressed(Key::F3) {
            self.show_telemetry = !self.show_telemetry;
        }

        // Modal Controls Remapping Overlay (active over Title or Pause, Solo or Online)
        if self.controls_open && matches!(self.game_phase, GamePhase::Title | GamePhase::Paused) {
            let mut ui_sounds = Vec::new();
            let safe_dt = clamp(dt, 0.0001, 0.05);
            if self.game_phase == GamePhase::Paused && self.mp.is_online_match() {
                self.step_multiplayer_network(safe_dt, &mut ui_sounds);
                self.mp
                    .step_outbound(safe_dt, &self.world, GamePhase::Paused);
            }
            if matches!(self.game_phase, GamePhase::Title | GamePhase::Paused) {
                self.step_controls_overlay(safe_dt, input, &mut ui_sounds);
            } else {
                self.controls_open = false;
                self.controls_listening = None;
            }
            self.smooth_mouse_delta = Vec2::ZERO;
            self.kb_look_ramp = 0.0;
            return (ui_sounds, self.build_engine_audio_state());
        } else if self.controls_open {
            self.controls_open = false;
            self.controls_listening = None;
        }

        let sens_dir = i8::from(input.just_pressed(Key::BracketRight))
            - i8::from(input.just_pressed(Key::BracketLeft));
        if sens_dir != 0 {
            self.sens_step = (self.sens_step + sens_dir).clamp(0, 9);
            self.look_sensitivity = 0.4 + (self.sens_step as f32) * 0.2;
            self.controls.set_look_sensitivity(self.look_sensitivity);
            self.mark_controls_modified();
            self.control_alert_text = SENS_LABELS[self.sens_step as usize];
            self.control_alert_timer = 1.6;
        }
        if input.just_pressed(Key::T) && !self.controls.kbm_uses(KeyOrMouse::Key(Key::T)) {
            self.invert_flight_pitch = !self.invert_flight_pitch;
            self.controls.invert_y = self.invert_flight_pitch;
            self.mark_controls_modified();
            self.control_alert_text = if self.invert_flight_pitch {
                "FLIGHT PITCH INVERT ON"
            } else {
                "FLIGHT PITCH NORMAL"
            };
            self.control_alert_timer = 1.8;
        }

        let esc_key = input.just_pressed(Key::Escape);
        let pause_key = esc_key || input.just_pressed(Key::P) || gp.pressed(GamepadButton::Menu);
        if self.game_phase == GamePhase::Playing && self.map_expanded && esc_key {
            self.map_expanded = false;
        } else if self.game_phase == GamePhase::Paused
            || (self.game_phase == GamePhase::Playing && pause_key)
        {
            if self.game_phase == GamePhase::Playing {
                self.game_phase = GamePhase::Paused;
                self.map_expanded = false;
                self.interact_prompt = None;
                self.hovered_menu_btn = None;
            } else if self.mp.is_online_match() {
                // Keep online socket alive while paused!
                let mut pause_sounds = Vec::new();
                let safe_dt = clamp(dt, 0.0001, 0.05);
                self.step_multiplayer_network(safe_dt, &mut pause_sounds);
                self.mp
                    .step_outbound(safe_dt, &self.world, GamePhase::Paused);
                if self.game_phase == GamePhase::Paused {
                    let layout = menu_layout::OnlinePauseLayout::from_screen(
                        input.window_width as f32,
                        input.window_height as f32,
                    );
                    let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
                    self.hovered_menu_btn = hovered.map(|b| b as u8);
                    if input.just_pressed(Key::K)
                        || gp.pressed(GamepadButton::View)
                        || (input.mouse_left_pressed
                            && hovered == Some(menu_layout::OnlinePauseButton::Controls))
                    {
                        self.open_controls_overlay();
                        AudioCue::push_ui(&mut pause_sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::F)
                        || gp.pressed(GamepadButton::X)
                        || (input.mouse_left_pressed
                            && hovered == Some(menu_layout::OnlinePauseButton::SwitchSide))
                    {
                        let target = self.world.player().faction.enemy();
                        self.mp.request_switch_side(target);
                        AudioCue::push_ui(&mut pause_sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::H)
                        || gp.pressed(GamepadButton::Lb)
                        || (input.mouse_left_pressed
                            && hovered == Some(menu_layout::OnlinePauseButton::Haptics))
                    {
                        let next = !self.haptics_enabled;
                        self.set_haptics_enabled(next);
                        if next {
                            self.push_haptic(HapticCue::UiSelect);
                        }
                    } else if input.just_pressed(Key::L)
                        || gp.pressed(GamepadButton::Y)
                        || (input.mouse_left_pressed
                            && hovered == Some(menu_layout::OnlinePauseButton::LeaveMatch))
                    {
                        self.mp.disconnect();
                        self.return_to_title();
                    } else if pause_key
                        || input.just_pressed(Key::Enter)
                        || gp.pressed(GamepadButton::A)
                        || gp.pressed(GamepadButton::B)
                        || (input.mouse_left_pressed
                            && hovered == Some(menu_layout::OnlinePauseButton::Resume))
                    {
                        self.game_phase = GamePhase::Playing;
                        self.hovered_menu_btn = None;
                        self.suppress_lmb_until_release = input.mouse_left_down;
                        self.apply_resume_fire_guard(0.15);
                    }
                }
                self.smooth_mouse_delta = Vec2::ZERO;
                self.kb_look_ramp = 0.0;
                return (pause_sounds, self.build_engine_audio_state());
            } else {
                let layout = menu_layout::PauseMenuLayout::from_screen(
                    input.window_width as f32,
                    input.window_height as f32,
                );
                let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
                self.hovered_menu_btn = hovered.map(|b| b as u8);
                if input.just_pressed(Key::K)
                    || gp.pressed(GamepadButton::View)
                    || (input.mouse_left_pressed
                        && hovered == Some(menu_layout::PauseButton::Controls))
                {
                    self.open_controls_overlay();
                    self.push_haptic(HapticCue::UiSelect);
                } else if input.just_pressed(Key::H)
                    || gp.pressed(GamepadButton::Lb)
                    || (input.mouse_left_pressed
                        && hovered == Some(menu_layout::PauseButton::Haptics))
                {
                    let next = !self.haptics_enabled;
                    self.set_haptics_enabled(next);
                    if next {
                        self.push_haptic(HapticCue::UiSelect);
                    }
                } else if input.just_pressed(Key::M)
                    || gp.pressed(GamepadButton::Y)
                    || (input.mouse_left_pressed
                        && hovered == Some(menu_layout::PauseButton::MainMenu))
                {
                    self.return_to_title();
                } else if input.just_pressed(Key::R)
                    || gp.pressed(GamepadButton::X)
                    || (input.mouse_left_pressed
                        && hovered == Some(menu_layout::PauseButton::Restart))
                {
                    let clicked = input.mouse_left_pressed;
                    self.reset_match();
                    if clicked {
                        self.suppress_lmb_until_release = input.mouse_left_down;
                        self.apply_resume_fire_guard(0.15);
                    }
                } else if pause_key
                    || input.just_pressed(Key::Enter)
                    || gp.pressed(GamepadButton::A)
                    || gp.pressed(GamepadButton::B)
                    || (input.mouse_left_pressed
                        && hovered == Some(menu_layout::PauseButton::Resume))
                {
                    self.game_phase = GamePhase::Playing;
                    self.hovered_menu_btn = None;
                    self.suppress_lmb_until_release = input.mouse_left_down;
                    self.apply_resume_fire_guard(0.15);
                }
            }
            self.smooth_mouse_delta = Vec2::ZERO;
            self.kb_look_ramp = 0.0;
            return (Vec::new(), self.build_engine_audio_state());
        }

        let dt = clamp(dt, 0.0001, 0.05);
        self.time += dt;
        let prev_score = self.player_score;

        let mut sounds: Vec<AudioCue> = Vec::with_capacity(8);
        self.step_multiplayer_network(dt, &mut sounds);

        let kb_cam_toggle =
            !self.controls.kbm_uses(KeyOrMouse::Key(Key::V)) && input.just_pressed(Key::V);
        let gp_cam_toggle = self.game_phase == GamePhase::Playing
            && ((!self.controls.gamepad_uses(GamepadButton::DpadDown)
                && gp.pressed(GamepadButton::DpadDown))
                || (!self.controls.gamepad_uses(GamepadButton::R3)
                    && gp.pressed(GamepadButton::R3)));
        if kb_cam_toggle || gp_cam_toggle {
            self.first_person = !self.first_person;
        }
        if self.suppress_lmb_until_release {
            if !input.mouse_left_down {
                self.suppress_lmb_until_release = false;
            } else {
                self.apply_resume_fire_guard(0.08);
            }
        }

        // Gentle trackpad look smoothing + ramped keyboard look axis (Arrows / I,J,K,L)
        let md_alpha = if input.has_precise_scroll { 0.72 } else { 0.86 };
        self.smooth_mouse_delta = self.smooth_mouse_delta.lerp(input.mouse_delta, md_alpha);
        if input.mouse_delta.length_squared() < 1e-6
            && self.smooth_mouse_delta.length_squared() < 1e-4
        {
            self.smooth_mouse_delta = Vec2::ZERO;
        }
        let raw_kb = input.look_keyboard_axis();
        if raw_kb.length_squared() > 1e-4 {
            self.kb_look_ramp = (self.kb_look_ramp + dt / 0.14).min(1.0);
        } else {
            self.kb_look_ramp = 0.0;
        }
        let kb_axis = raw_kb * lerp(0.38, 1.0, self.kb_look_ramp);

        // Decay transient UI & feedback timers
        self.hit_marker = (self.hit_marker - dt).max(0.0);
        self.kill_marker = (self.kill_marker - dt).max(0.0);
        self.damage_flash = (self.damage_flash - dt).max(0.0);
        self.fire_bloom = (self.fire_bloom - dt * 2.4).max(0.0);
        self.control_alert_timer = (self.control_alert_timer - dt).max(0.0);
        self.upgrade_alert_timer = (self.upgrade_alert_timer - dt).max(0.0);
        self.orbit_achieved_timer = (self.orbit_achieved_timer - dt).max(0.0);
        self.reentry_sound_cooldown = (self.reentry_sound_cooldown - dt).max(0.0);
        for entry in &mut self.kill_feed {
            entry.age_sec += dt;
        }
        self.kill_feed.retain(|e| e.age_sec < 12.0);
        for ds in &mut self.damage_sources {
            ds.remaining_sec -= dt;
        }
        self.damage_sources.retain(|ds| ds.remaining_sec > 0.0);
        for sp in &mut self.score_popups {
            sp.age_sec += dt;
        }
        self.score_popups
            .retain(|sp| sp.age_sec < SCORE_POPUP_DURATION);

        // Step dynamic weather squalls, lightning strikes & thunder cues; drift clouds & asteroids
        let (listener_pos, listener_right) = self.listener_frame();
        if let Some(thunder_pos) = self.world.weather.step(dt, self.time, listener_pos)
            && self.game_phase == GamePhase::Playing
            && let Some(cue) = spatialize_cue(
                SoundEvent::Thunder,
                thunder_pos,
                listener_pos,
                listener_right,
                220.0,
                1600.0,
            )
        {
            sounds.push(cue);
        }
        let (_, cloud_drift_mul) = self.world.weather.cloud_tint_and_drift();
        for cloud in &mut self.world.clouds {
            cloud.position += cloud.drift_vel * (dt * cloud_drift_mul);
            if cloud.position.x > 3400.0 {
                cloud.position.x -= 6800.0;
            }
        }
        for rock in &mut self.world.asteroids {
            let delta = Quat::from_axis_angle(rock.spin_axis, rock.spin_speed * dt);
            rock.rotation = (delta * rock.rotation).normalize();
        }

        // Check score-driven unlocks and handle class selection keys 1..6 (not in Online Lobby)
        self.sync_class_mastery(prev_score, &mut sounds);
        self.check_bonus_unlocks(&mut sounds);
        if self.game_phase != GamePhase::Lobby
            && let Some(new_class) = read_class_hotkey(input, self.world.player().faction)
        {
            self.try_select_class(new_class, true);
        }

        // Phase state machine
        match self.game_phase {
            GamePhase::Title => {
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
                let clicked = |btn: menu_layout::TitleButton| {
                    input.mouse_left_pressed && hovered == Some(btn)
                };
                let clicked_field = if input.mouse_left_pressed {
                    match hovered {
                        Some(menu_layout::TitleButton::MapField(field)) => Some(field),
                        _ => None,
                    }
                } else {
                    None
                };
                if (input.just_pressed(Key::P) && !esc_key)
                    || clicked(menu_layout::TitleButton::Online)
                {
                    self.game_phase = GamePhase::Lobby;
                    self.hovered_menu_btn = None;
                    self.mp.enter_lobby();
                    return (Vec::new(), self.build_engine_audio_state());
                } else if input.just_pressed(Key::K)
                    || gp.pressed(GamepadButton::View)
                    || clicked(menu_layout::TitleButton::Controls)
                {
                    self.open_controls_overlay();
                    self.push_haptic(HapticCue::UiSelect);
                    return (Vec::new(), self.build_engine_audio_state());
                } else if input.just_pressed(Key::F)
                    || gp.pressed(GamepadButton::Lb)
                    || clicked(menu_layout::TitleButton::SwitchSide)
                {
                    ovr.player_faction =
                        Some(crate::world::toggle_playable(self.world.map.player_faction));
                    reroll = Some((seed, ovr, GamePhase::Title, false));
                    ui_feedback = true;
                } else if let Some(field) = clicked_field {
                    if let Some((next_seed, next_ovr)) = self.cycle_sp_map_config_field(field) {
                        reroll = Some((next_seed, next_ovr, GamePhase::Title, false));
                        ui_feedback = true;
                    }
                } else if input.just_pressed(Key::N) || gp.pressed(GamepadButton::X) {
                    if let Some((next_seed, next_ovr)) =
                        self.cycle_sp_map_config_field(menu_layout::MapConfigField::Seed)
                    {
                        reroll = Some((next_seed, next_ovr, GamePhase::Title, false));
                        ui_feedback = true;
                    }
                } else if input.just_pressed(Key::B) || gp.pressed(GamepadButton::Y) {
                    if let Some((next_seed, next_ovr)) =
                        self.cycle_sp_map_config_field(menu_layout::MapConfigField::Biome)
                    {
                        reroll = Some((next_seed, next_ovr, GamePhase::Title, false));
                        ui_feedback = true;
                    }
                } else if input.just_pressed(Key::M) || gp.pressed(GamepadButton::DpadUp) {
                    ovr.archetype = Some(self.world.map.archetype.next());
                    if self.world.map.is_indoor() {
                        ovr.building_density = Some(crate::terrain_math::BuildingDensity::Mixed);
                    }
                    reroll = Some((seed, ovr, GamePhase::Title, false));
                    ui_feedback = true;
                } else if input.just_pressed(Key::W) || gp.pressed(GamepadButton::Rb) {
                    if let Some((next_seed, next_ovr)) =
                        self.cycle_sp_map_config_field(menu_layout::MapConfigField::Weather)
                    {
                        reroll = Some((next_seed, next_ovr, GamePhase::Title, false));
                        ui_feedback = true;
                    }
                } else if input.just_pressed(Key::D) || gp.pressed(GamepadButton::DpadRight) {
                    if let Some((next_seed, next_ovr)) =
                        self.cycle_sp_map_config_field(menu_layout::MapConfigField::Mode)
                    {
                        reroll = Some((next_seed, next_ovr, GamePhase::Title, false));
                        ui_feedback = true;
                    }
                } else if input.just_pressed(Key::S) || gp.pressed(GamepadButton::DpadLeft) {
                    if let Some((next_seed, next_ovr)) =
                        self.cycle_sp_map_config_field(menu_layout::MapConfigField::Size)
                    {
                        reroll = Some((next_seed, next_ovr, GamePhase::Title, false));
                        ui_feedback = true;
                    }
                } else if input.just_pressed(Key::L) || gp.pressed(GamepadButton::DpadDown) {
                    if self.world.map.is_indoor() {
                        ovr.indoor_layout = Some(self.world.map.indoor_layout.next());
                    }
                    ovr.building_density = Some(crate::terrain_math::BuildingDensity::Indoor);
                    reroll = Some((seed, ovr, GamePhase::Title, false));
                    ui_feedback = true;
                } else if input.just_pressed(Key::Enter)
                    || input.just_pressed(Key::Space)
                    || gp.pressed(GamepadButton::A)
                    || clicked(menu_layout::TitleButton::Deploy)
                {
                    reroll = Some((seed, ovr, GamePhase::Playing, true));
                }
                if let Some((next_seed, next_ovr, next_phase, starting)) = reroll {
                    self.rebuild_map(next_seed, next_ovr, next_phase);
                    if ui_feedback {
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    }
                    if starting {
                        if input.mouse_left_pressed {
                            self.suppress_lmb_until_release = input.mouse_left_down;
                        }
                        self.apply_resume_fire_guard(0.15);
                        return (Vec::new(), self.build_engine_audio_state());
                    }
                    return (sounds, self.build_engine_audio_state());
                }
            }
            GamePhase::Lobby => {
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
                        return (Vec::new(), self.build_engine_audio_state());
                    }
                } else if input.mouse_left_pressed {
                    if let Some(btn) = hov_btn {
                        match btn {
                            menu_layout::LobbyButton::QuickPlay => {
                                self.mp.lobby.code_focused = false;
                                self.mp.connect_room("QUICK", cls_wire);
                            }
                            menu_layout::LobbyButton::HostRoom => {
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
                            menu_layout::LobbyButton::Faction => {
                                self.mp.cycle_faction_pref();
                            }
                            menu_layout::LobbyButton::Refresh => {
                                self.mp.refresh_lobby();
                            }
                            menu_layout::LobbyButton::Back => {
                                self.mp.disconnect();
                                self.game_phase = GamePhase::Title;
                                return (Vec::new(), self.build_engine_audio_state());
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
                    self.mp.host_room(crate::net::RoomCreateParams {
                        seed: (self.world.seed as u32).max(1),
                        biome: self.world.map.biome as u8,
                        archetype: self.world.map.archetype as u8,
                        density: self.world.map.building_density as u8,
                        map_size: self.world.map.map_size as u8,
                        weather: self.world.map.weather as u8,
                    });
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
            }
            GamePhase::Paused => {}
            GamePhase::Victory | GamePhase::Defeat => {
                if self.mp.is_online_match() {
                    let layout = menu_layout::IntermissionLayout::from_screen(
                        input.window_width as f32,
                        input.window_height as f32,
                    );
                    let hovered = layout.hit_test(layout.to_logical(input.mouse_pos));
                    self.hovered_menu_btn = hovered.map(|b| b as u8);
                    let cfg = self.mp.room_config;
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
                        return (Vec::new(), self.build_engine_audio_state());
                    } else if input.just_pressed(Key::D)
                        || gp.pressed(GamepadButton::DpadRight)
                        || clicked(menu_layout::IntermissionButton::Mode)
                    {
                        let next_density = (cfg.density + 1) % 3;
                        let next_arch = if next_density == 2 {
                            cfg.archetype.min(5)
                        } else {
                            cfg.archetype.min(4)
                        };
                        self.mp.send_room_config_req(
                            cfg.seed,
                            cfg.biome,
                            next_arch,
                            next_density,
                            cfg.map_size,
                            cfg.weather,
                        );
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::S)
                        || gp.pressed(GamepadButton::DpadLeft)
                        || clicked(menu_layout::IntermissionButton::Size)
                    {
                        let next_size = (cfg.map_size + 1) % 3;
                        self.mp.send_room_config_req(
                            cfg.seed,
                            cfg.biome,
                            cfg.archetype,
                            cfg.density,
                            next_size,
                            cfg.weather,
                        );
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::M)
                        || gp.pressed(GamepadButton::DpadUp)
                        || clicked(menu_layout::IntermissionButton::Terrain)
                    {
                        let arch_mod = if cfg.density == 2 { 6 } else { 5 };
                        let next_arch = (cfg.archetype + 1) % arch_mod;
                        self.mp.send_room_config_req(
                            cfg.seed,
                            cfg.biome,
                            next_arch,
                            cfg.density,
                            cfg.map_size,
                            cfg.weather,
                        );
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::B)
                        || gp.pressed(GamepadButton::Y)
                        || clicked(menu_layout::IntermissionButton::Biome)
                    {
                        let next_biome = (cfg.biome + 1) % 5;
                        self.mp.send_room_config_req(
                            cfg.seed,
                            next_biome,
                            cfg.archetype,
                            cfg.density,
                            cfg.map_size,
                            cfg.weather,
                        );
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::W)
                        || gp.pressed(GamepadButton::Rb)
                        || clicked(menu_layout::IntermissionButton::Weather)
                    {
                        let next_weather = (cfg.weather + 1) % 5;
                        self.mp.send_room_config_req(
                            cfg.seed,
                            cfg.biome,
                            cfg.archetype,
                            cfg.density,
                            cfg.map_size,
                            next_weather,
                        );
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::N)
                        || gp.pressed(GamepadButton::X)
                        || clicked(menu_layout::IntermissionButton::Seed)
                    {
                        let next_seed = ((cfg.seed as u64)
                            .wrapping_mul(6_364_136_223_846_793_005)
                            .wrapping_add(1_442_695_040_888_963_407)
                            % 99_999
                            + 1) as u32;
                        self.mp.send_room_config_req(
                            next_seed,
                            cfg.biome,
                            cfg.archetype,
                            cfg.density,
                            cfg.map_size,
                            cfg.weather,
                        );
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::F)
                        || gp.pressed(GamepadButton::Lb)
                        || clicked(menu_layout::IntermissionButton::SwitchSide)
                    {
                        let target = self.world.player().faction.enemy();
                        self.mp.request_switch_side(target);
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    } else if input.just_pressed(Key::Enter)
                        || gp.pressed(GamepadButton::A)
                        || clicked(menu_layout::IntermissionButton::Ready)
                    {
                        self.mp.toggle_intermission_ready();
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
                    }
                } else {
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
                        || (input.mouse_left_pressed
                            && hovered == Some(menu_layout::EndgameButton::MainMenu))
                    {
                        if self.mp.active {
                            self.mp.disconnect();
                        }
                        self.return_to_title();
                        return (Vec::new(), self.build_engine_audio_state());
                    } else if input.just_pressed(Key::R)
                        || input.just_pressed(Key::Enter)
                        || gp.pressed(GamepadButton::A)
                        || (input.mouse_left_pressed
                            && hovered == Some(menu_layout::EndgameButton::Rematch))
                    {
                        let clicked = input.mouse_left_pressed;
                        self.reset_match();
                        if clicked {
                            self.suppress_lmb_until_release = input.mouse_left_down;
                            self.apply_resume_fire_guard(0.15);
                        }
                        return (Vec::new(), self.build_engine_audio_state());
                    }
                }
            }
            GamePhase::Respawn => {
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
                    AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                    self.push_haptic(HapticCue::UiSelect);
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
                    AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                    self.push_haptic(HapticCue::UiSelect);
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
                        AudioCue::push_ui(&mut sounds, SoundEvent::CaptureTick);
                        self.push_haptic(HapticCue::UiSelect);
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
            GamePhase::Playing => {
                if self.controls.action_pressed(GameAction::MapToggle, input) {
                    self.map_expanded = !self.map_expanded;
                }
                if self.mp.is_online_match() && input.just_pressed(Key::B) {
                    let callout = self.mp.send_next_chat_ping();
                    self.control_alert_text = callout;
                    self.control_alert_timer = 2.0;
                    AudioCue::push_ui_pitched(&mut sounds, SoundEvent::CaptureTick, 1.24);
                }
                let prev_proj_len = self.world.projectiles.len();
                let invert_y = self.invert_flight_pitch || self.controls.invert_y;
                if let Some(ship_id) = self.world.player().in_ship_id {
                    self.ads_factor = lerp(self.ads_factor, 0.0, clamp(dt * 12.0, 0.0, 1.0));
                    self.recon_overcharge_timer = (self.recon_overcharge_timer - dt).max(0.0);
                    self.stamina = (self.stamina + 0.34 * dt).min(1.0);
                    self.aim_assist_state.reset();
                    let ctrl = FlightControlParams {
                        mouse_delta: self.smooth_mouse_delta,
                        kb_axis,
                        look_sensitivity: self.look_sensitivity,
                        invert_pitch: invert_y,
                        has_precise_scroll: input.has_precise_scroll,
                        engineer_pilot: self.selected_class == InfantryClass::Engineer,
                        controls: self.controls,
                    };
                    let mut ship_haptic = PendingHaptics::new();
                    let aa_remotes = AimAssistRemotes {
                        remotes: &self.mp.remotes,
                        mp_time: self.mp.mp_time,
                    };
                    self.interact_prompt = step_player_starfighter(
                        dt,
                        &mut self.world,
                        ship_id,
                        input,
                        ctrl,
                        aa_remotes,
                        &mut sounds,
                        &mut self.reentry_sound_cooldown,
                        &mut self.fire_bloom,
                        &mut ship_haptic,
                        &mut self.death_info,
                    );
                    self.merge_haptics(ship_haptic);
                } else if let Some(tank_id) = self.world.player().in_tank_id {
                    self.ads_factor = lerp(self.ads_factor, 0.0, clamp(dt * 12.0, 0.0, 1.0));
                    self.recon_overcharge_timer = (self.recon_overcharge_timer - dt).max(0.0);
                    self.stamina = (self.stamina + 0.34 * dt).min(1.0);
                    self.aim_assist_state.reset();
                    self.interact_prompt = None;
                    let ctrl = FlightControlParams {
                        mouse_delta: self.smooth_mouse_delta,
                        kb_axis,
                        look_sensitivity: self.look_sensitivity,
                        invert_pitch: invert_y,
                        has_precise_scroll: input.has_precise_scroll,
                        engineer_pilot: self.selected_class == InfantryClass::Engineer,
                        controls: self.controls,
                    };
                    let mut tank_haptic = PendingHaptics::new();
                    let aa_remotes = AimAssistRemotes {
                        remotes: &self.mp.remotes,
                        mp_time: self.mp.mp_time,
                    };
                    step_player_hover_tank(
                        dt,
                        &mut self.world,
                        tank_id,
                        input,
                        ctrl,
                        aa_remotes,
                        &mut self.ground_lock,
                        &mut sounds,
                        &mut self.fire_bloom,
                        &mut self.cam_rig.recoil_pitch,
                        &mut tank_haptic,
                        &mut self.death_info,
                    );
                    self.merge_haptics(tank_haptic);
                } else if self.world.player().alive {
                    self.step_player_infantry(dt, input, kb_axis, &mut sounds);
                }
                if self.mp.is_online_match() && self.world.projectiles.len() > prev_proj_len {
                    self.mp
                        .emit_local_fire_events(&self.world.projectiles[prev_proj_len..]);
                }

                // Trigger transient "ORBIT ACHIEVED" banner when crossing upward into Low Orbit (>=3000m)
                let cur_regime = AltitudeRegime::from_altitude(self.world.player().position.y);
                if self.world.player().in_ship_id.is_some()
                    && cur_regime != self.prev_altitude_regime
                {
                    self.push_rumble_haptic(HapticCue::AfterburnerPulse);
                }
                if cur_regime == AltitudeRegime::LowOrbit
                    && self.prev_altitude_regime != AltitudeRegime::LowOrbit
                {
                    self.orbit_achieved_timer = 3.2;
                }
                self.prev_altitude_regime = cur_regime;

                // Transition to Respawn if player died this tick (default cursor to frontline CP!)
                if !self.world.player().alive {
                    self.push_rumble_override_haptic(HapticCue::PlayerEliminated);
                    self.ground_lock.clear();
                    self.aim_assist_state.reset();
                    if !self.mp.is_online_match() {
                        self.deduct_player_ticket();
                    }
                    self.game_phase = GamePhase::Respawn;
                    self.map_expanded = false;
                    self.interact_prompt = None;
                    self.selected_spawn_cp = self.closest_friendly_cp_to_center();
                }
            }
        }

        // Step timed motorized Blast Doors (zero per-frame heap allocation) + spatial pneumatic cues
        if !self.world.arch.blast_doors.is_empty() {
            let mut t_pos = [Vec3::ZERO; 72];
            let mut t_n = 0usize;
            for t in &self.world.troopers {
                if t.alive && !t.in_vehicle() && t_n < t_pos.len() {
                    t_pos[t_n] = t.position;
                    t_n += 1;
                }
            }
            let mut door_ev = [(Vec3::ZERO, false); 8];
            let ev_n = self
                .world
                .arch
                .step_blast_doors(dt, &t_pos[..t_n], &mut door_ev);
            if self.game_phase == GamePhase::Playing && ev_n > 0 {
                let (lpos, lright) = self.listener_frame();
                for &(dpos, opening) in &door_ev[..ev_n] {
                    if let Some(mut cue) =
                        spatialize_cue(SoundEvent::BlastDoor, dpos, lpos, lright, 10.0, 68.0)
                    {
                        cue.pitch_mul = if opening { 1.05 } else { 0.88 };
                        sounds.push(cue);
                    }
                }
            }
        }

        // Step autonomous combined-arms AI (runs even during Title for living background battle;
        // optionally suppressed in online PvP when `--mp-no-bots` is set).
        let online_match = self.mp.is_online_match();
        let run_local_ai = !(online_match && self.mp.mp_no_bots);
        if run_local_ai {
            let ai_outcome = self.ai.tick(
                dt,
                &mut self.world,
                self.vanguard_tickets,
                self.dominion_tickets,
                self.unlocked_jet || self.unlocked_infiltrator,
            );
            if !online_match
                && (self.game_phase == GamePhase::Playing || self.game_phase == GamePhase::Respawn)
            {
                self.vanguard_tickets = (self.vanguard_tickets - ai_outcome.vanguard_spawns).max(0);
                self.dominion_tickets = (self.dominion_tickets - ai_outcome.dominion_spawns).max(0);
            }
            sounds.extend(ai_outcome.sounds);

            // Step interior Cruiser Marine Defenders (patrol doorways/chambers, engage boarders)
            let (ml_pos, ml_right) = self.listener_frame();
            step_cruiser_marines(
                dt,
                self.time,
                &mut self.world,
                ml_pos,
                ml_right,
                &mut sounds,
            );

            // Step Capital Cruiser 10-turret exterior auto-turret defense network (PRD 037)
            step_cruiser_exterior_turrets(
                dt,
                &mut self.world,
                &mut self.turret_rng,
                ml_pos,
                ml_right,
                &mut sounds,
            );
        }

        // Sync procedural animation timers & facing for AI troopers, AI starfighters, and hover tanks
        self.sync_ai_animations(dt);

        // Spawn periodic burning fireballs on destroyed Capital Cruiser subsystems
        const BURN_COL: [f32; 4] = [1.0, 0.45, 0.12, 1.0];
        for ship in &mut self.world.capital_ships {
            for si in 0..ship.subsystems.len() {
                if ship.subsystems[si].destroyed && ship.subsystems[si].smoke_timer <= 0.0 {
                    ship.subsystems[si].smoke_timer = 1.15;
                    let bpos = ship.subsystem_world_pos(si);
                    push_explosion(&mut self.world.explosions, &bpos, 16.0, &BURN_COL, 0.95);
                }
            }
        }

        // Respawn destroyed parked pad starfighters after cooldown
        self.tick_parked_ship_respawns(dt);
        shields::tick_dome_shields(&mut self.world, dt);

        // Check local player projectiles against remote enemy human hitboxes before stepping
        if online_match {
            self.mp
                .check_local_projectiles_against_remotes(dt, &mut self.world);
        }

        // Step projectiles, collisions, explosions, subsystem destruction, cruiser dynamics,
        // and Conquest capture/bleed (server owns CP/tickets during online matches).
        let apply_match_shock = matches!(self.game_phase, GamePhase::Playing | GamePhase::Respawn);
        let mut match_haptic = PendingHaptics::new();
        let cruiser_alert = {
            let (listener_pos, listener_right) = self.listener_frame();
            let mut match_state = MatchState {
                vanguard_tickets: &mut self.vanguard_tickets,
                dominion_tickets: &mut self.dominion_tickets,
                player_kills: &mut self.player_kills,
                player_captures: &mut self.player_captures,
                player_subsystems_destroyed: &mut self.player_subsystems_destroyed,
                player_score: &mut self.player_score,
                hit_marker: &mut self.hit_marker,
                kill_marker: &mut self.kill_marker,
                damage_flash: &mut self.damage_flash,
                kill_feed: &mut self.kill_feed,
                damage_sources: &mut self.damage_sources,
                score_popups: &mut self.score_popups,
                listener_pos,
                listener_right,
                sounds: &mut sounds,
                pending_haptic: &mut match_haptic,
                death_info: &mut self.death_info,
            };
            step_projectiles_and_explosions(dt, &mut self.world, &mut match_state);
            let c_alert = step_capital_ship_dynamics(
                dt,
                self.time,
                apply_match_shock && !online_match,
                &mut self.world,
                &mut self.turret_rng,
                &mut match_state,
            );
            if apply_match_shock && !online_match {
                step_conquest(
                    dt,
                    &mut self.world,
                    &mut self.ticket_bleed_accum,
                    &mut match_state,
                );
            }
            c_alert
        };
        if self.game_phase == GamePhase::Playing {
            self.merge_haptics(match_haptic);
        }
        self.sync_class_mastery(prev_score, &mut sounds);
        self.check_bonus_unlocks(&mut sounds);
        if let Some(ca) = cruiser_alert {
            self.control_alert_text = ca.text;
            self.control_alert_timer = ca.duration;
        }

        // If enemy fire destroyed the player (on foot, in Hover Tank, or in Starfighter) this tick,
        // enter Respawn immediately with exact killer attribution!
        let player_died_this_tick = self.game_phase == GamePhase::Playing
            && (handle_destroyed_player_tank(&mut self.world, &mut self.death_info)
                || handle_destroyed_player_starfighter(&mut self.world, &mut self.death_info)
                || !self.world.player().alive);
        if player_died_this_tick {
            self.push_rumble_override_haptic(HapticCue::PlayerEliminated);
            self.ground_lock.clear();
            if !online_match {
                self.deduct_player_ticket();
            }
            self.game_phase = GamePhase::Respawn;
            self.map_expanded = false;
            self.interact_prompt = None;
            self.selected_spawn_cp = self.closest_friendly_cp_to_center();
        }

        // Check Victory / Defeat transitions relative to player's chosen faction
        if matches!(self.game_phase, GamePhase::Playing | GamePhase::Respawn) {
            let (my_tickets, enemy_tickets) = if self.world.player().faction == Faction::Dominion {
                (self.dominion_tickets, self.vanguard_tickets)
            } else {
                (self.vanguard_tickets, self.dominion_tickets)
            };
            if enemy_tickets <= 0 {
                self.game_phase = GamePhase::Victory;
                self.map_expanded = false;
                if !self.match_end_sound_played {
                    self.match_end_sound_played = true;
                    AudioCue::push_ui(&mut sounds, SoundEvent::Victory);
                }
            } else if my_tickets <= 0 {
                self.game_phase = GamePhase::Defeat;
                self.map_expanded = false;
                if !self.match_end_sound_played {
                    self.match_end_sound_played = true;
                    AudioCue::push_ui(&mut sounds, SoundEvent::Defeat);
                }
            }
        }

        // Send outbound 20 Hz PlayerState & CpAction packets while online
        if online_match {
            self.mp.step_outbound(dt, &self.world, self.game_phase);
        }

        // Update spring-damped camera state after movement & flight integration
        self.update_camera_spring(dt);

        (sounds, self.build_engine_audio_state())
    }

    #[inline(never)]
    fn step_player_infantry(
        &mut self,
        dt: f32,
        input: &InputState,
        kb_axis: Vec2,
        sounds: &mut Vec<AudioCue>,
    ) {
        // Check seamless boarding for both Starfighters & Hover Tanks (pick whichever is closer!)
        let (ship_cand, tank_cand, pick_tank) = {
            let p = self.world.player();
            let sc = self
                .world
                .find_boarding_candidate(p.position, p.aim_dir(), p.faction);
            let tc = self
                .world
                .find_tank_boarding_candidate(p.position, p.faction);
            let use_tank = match (tc, sc) {
                (Some(t), Some(s)) => {
                    let td = self.world.hover_tanks[t.tank_idx]
                        .position
                        .distance(p.position);
                    let sd = if s.kind == BoardingKind::TransferAlliedAi {
                        f32::MAX
                    } else {
                        self.world.starfighters[s.ship_idx]
                            .position
                            .distance(p.position)
                    };
                    td < sd
                }
                (Some(_), None) => true,
                _ => false,
            };
            (sc, tc, use_tank)
        };
        self.interact_prompt = if pick_tank {
            tank_cand.map(|c| c.kind.tank_prompt().to_string())
        } else if let Some(c) = ship_cand {
            let fclass = self.world.starfighters[c.ship_idx].class;
            Some(c.kind.fighter_prompt(fclass).to_string())
        } else if !self.world.arch.blast_doors.is_empty()
            && self
                .world
                .arch
                .nearest_triggerable_door(self.world.player().position, 10.5)
                .is_some()
        {
            Some("[E] CYCLE BLAST DOOR".to_string())
        } else {
            None
        };
        if self.controls.action_pressed(GameAction::Interact, input) {
            if pick_tank
                && let Some(cand) = tank_cand
                && try_board_hover_tank(&mut self.world, cand, sounds)
            {
                self.ground_lock.clear();
                if cand.kind == BoardingKind::HijackEnemy {
                    let p_fac = self.world.player().faction;
                    let chassis_fac = self.world.hover_tanks[cand.tank_idx].chassis_faction;
                    self.record_vehicle_hijack(p_fac, chassis_fac, true);
                }
                self.gamepad_sprint_latched = false;
                self.interact_prompt = None;
                self.push_haptic(HapticCue::VehicleBoard);
                return;
            } else if !pick_tank
                && let Some(cand) = ship_cand
                && try_board_starfighter(&mut self.world, cand, sounds)
            {
                self.ground_lock.clear();
                if cand.kind == BoardingKind::HijackEnemy {
                    let p_fac = self.world.player().faction;
                    let chassis_fac = self.world.starfighters[cand.ship_idx].chassis_faction;
                    self.record_vehicle_hijack(p_fac, chassis_fac, false);
                }
                self.gamepad_sprint_latched = false;
                self.interact_prompt = None;
                self.push_haptic(HapticCue::VehicleBoard);
                return;
            } else if let Some(d_idx) = self
                .world
                .arch
                .nearest_triggerable_door(self.world.player().position, 10.5)
                && self.world.arch.blast_doors[d_idx].trigger_open()
            {
                AudioCue::push_ui_pitched(sounds, SoundEvent::BlastDoor, 1.05);
            }
        }

        // Two-finger trackpad scroll or Xbox D-Pad L/R on foot: cycle unlocked class at friendly CP/hangar
        let can_switch_here = self.player_can_switch_class();
        if can_switch_here {
            let dpad_dir = i32::from(input.gamepad.pressed(GamepadButton::DpadRight))
                - i32::from(input.gamepad.pressed(GamepadButton::DpadLeft));
            if dpad_dir != 0 {
                self.cycle_unlocked_class(dpad_dir, true);
            }
        }
        if input.scroll_delta.abs() > 1e-4 {
            if can_switch_here {
                self.scroll_class_accum += input.scroll_delta;
                if self.scroll_class_accum.abs() >= 1.0 {
                    let step_dir = if self.scroll_class_accum > 0.0 { 1 } else { -1 };
                    self.scroll_class_accum = 0.0;
                    self.cycle_unlocked_class(step_dir, true);
                }
            } else if !self.first_person {
                self.cam_zoom_offset =
                    clamp(self.cam_zoom_offset - input.scroll_delta * 0.28, -1.2, 2.4);
            }
        }

        // Standard 4-pillar aim assist for Controller & Touch (strictly zeroed for Mouse & KB, PRD 060)
        let gp_move = self.controls.move_stick(input);
        let gp_look = self.controls.look_stick(input);

        let mdx = if input.has_precise_scroll && self.smooth_mouse_delta.x.abs() < 0.12 {
            0.0
        } else {
            self.smooth_mouse_delta.x
        };
        let mdy = if input.has_precise_scroll && self.smooth_mouse_delta.y.abs() < 0.12 {
            0.0
        } else {
            self.smooth_mouse_delta.y
        };
        self.recon_overcharge_timer = (self.recon_overcharge_timer - dt).max(0.0);
        let is_marksman = self.world.player().class == InfantryClass::Marksman;
        let (ads_scale, gp_ads_scale) = if is_marksman {
            let s = lerp(1.0, 0.34, self.ads_factor);
            (s, s)
        } else {
            (
                lerp(1.0, 0.58, self.ads_factor),
                ads_sensitivity_scale(self.ads_factor),
            )
        };
        let sens = self.look_sensitivity * ads_scale;
        let gp_sens = self.look_sensitivity * gp_ads_scale;
        let pitch_sign = if self.invert_flight_pitch || self.controls.invert_y {
            -1.0
        } else {
            1.0
        };

        let kb_fwd = (if input.is_down(Key::W) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::S) { 1.0 } else { 0.0 });
        let kb_right = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::A) { 1.0 } else { 0.0 });
        let fwd_in = clamp(kb_fwd + gp_move.y, -1.0, 1.0);
        let right_in = clamp(kb_right + gp_move.x, -1.0, 1.0);
        let wants_aim = self.controls.action_down(GameAction::ZoomAds, input);
        let wants_fire = self.controls.action_down(GameAction::Fire, input);

        let raw_user_yaw = -mdx * 0.0026 * sens - gp_look.x * 2.45 * gp_sens * dt;
        let raw_user_pitch = (-mdy * 0.0026 * sens + gp_look.y * 1.85 * gp_sens * dt) * pitch_sign;
        let move_mag = Vec2::new(right_in, fwd_in).length();
        let look_mag = gp_look.length().max(Vec2::new(mdx, mdy).length() / 12.0);
        let assist = {
            let p = self.world.player();
            let aa_remotes = AimAssistRemotes {
                remotes: &self.mp.remotes,
                mp_time: self.mp.mp_time,
            };
            step_infantry_aim_assist(
                &self.world,
                aa_remotes,
                &mut self.aim_assist_state,
                InfantryAssistParams {
                    dt,
                    eligible: input.aim_assist_eligible(),
                    level: self.controls.aim_assist,
                    origin: p.eye_pos(),
                    aim_dir: p.aim_dir(),
                    cur_yaw: p.yaw,
                    cur_pitch: p.pitch,
                    faction: p.faction,
                    cruiser_idx: p.on_cruiser_hangar,
                    is_marksman,
                    ads_factor: self.ads_factor,
                    wants_aim,
                    is_firing: wants_fire,
                    move_mag,
                    look_mag,
                    user_yaw_delta: raw_user_yaw,
                    user_pitch_delta: raw_user_pitch,
                },
            )
        };

        let yaw_delta = -mdx * 0.0026 * sens * assist.slowdown
            - kb_axis.x * 2.0 * sens * dt
            - gp_look.x * 2.45 * gp_sens * assist.slowdown * dt
            + assist.yaw_delta;
        let pitch_delta = (-mdy * 0.0026 * sens * assist.slowdown
            + kb_axis.y * 1.6 * sens * dt
            + gp_look.y * 1.85 * gp_sens * assist.slowdown * dt)
            * pitch_sign
            + assist.pitch_delta;

        let mut fire_primary = false;
        let mut fire_charge = 0.0f32;
        let mut ambush_shot = false;
        let mut fire_secondary = false;
        let mut just_overheated = false;
        let mut did_dodge = false;
        let mut did_jet_dash = false;
        let mut jetpack_thrusting = false;
        let mut landing_impact = 0.0f32;
        let is_sprinting_now;
        let is_dodging_now;
        let is_aiming_now;
        let pressed_fire = self.controls.action_pressed(GameAction::Fire, input);
        let jump_pressed = self.controls.action_pressed(GameAction::JumpJet, input);
        let jump_down = self.controls.action_down(GameAction::JumpJet, input);
        let dodge_pressed = self.controls.action_pressed(GameAction::DodgeRoll, input);
        let secondary_pressed = self.controls.action_pressed(GameAction::Secondary, input);

        if self.controls.gamepad_pressed(GameAction::Sprint, input) {
            self.gamepad_sprint_latched = !self.gamepad_sprint_latched;
        }
        if fwd_in <= 0.1 || wants_aim || self.stamina <= 0.02 {
            self.gamepad_sprint_latched = false;
        }
        let wants_sprint =
            self.controls.action_down(GameAction::Sprint, input) || self.gamepad_sprint_latched;

        // Live Primary A/B weapon swap via mapped SwapWeapon ([R] / [Y]) at friendly CP / Hangar when cool
        if self.controls.action_pressed(GameAction::SwapWeapon, input)
            && self.player_can_switch_class()
        {
            let can_swap = {
                let p = self.world.player();
                !p.overheated && p.weapon_heat <= 0.25
            };
            if can_swap {
                let cls = self.world.player().class;
                self.toggle_class_weapon(cls);
                let next_var = self.active_weapon_variant(cls);
                self.control_alert_text = weapons::weapon_spec(cls, next_var).name;
                self.control_alert_timer = 1.8;
                AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
                self.push_haptic(HapticCue::UiSelect);
            }
        }

        let active_class = self.world.player().class;
        let active_variant = self.active_weapon_variant(active_class);
        let active_tier = self.active_weapon_tier(active_class);
        let active_spec = weapons::weapon_spec(active_class, active_variant);

        let (pre_hangar, prev_grounded, pre_land_vy) = {
            let p = self.world.player();
            let (_, h) = self.world.support_surface_y(p.position);
            (h, p.grounded, p.velocity.y)
        };

        let (liq_kind, liq_level) = (self.world.map.liquid_kind, self.world.map.liquid_level);
        {
            let p = self.world.player_mut();
            p.weapon_variant = active_variant;
            p.fire_cooldown = (p.fire_cooldown - dt).max(0.0);
            p.secondary_cooldown = (p.secondary_cooldown - dt).max(0.0);
            p.hit_flash = (p.hit_flash - dt).max(0.0);
            p.spawn_invuln_timer = (p.spawn_invuln_timer - dt).max(0.0);
            p.cloak_timer = (p.cloak_timer - dt).max(0.0);
            shields::tick_riot_shield(p, dt);
            p.recoil_timer = (p.recoil_timer - dt).max(0.0);
            p.muzzle_flash_timer = (p.muzzle_flash_timer - dt).max(0.0);
            p.landing_squash = (p.landing_squash - dt * 4.5).max(0.0);
            p.last_loud_fire_timer = (p.last_loud_fire_timer - dt).max(0.0);

            let p_prof = crate::world::FactionProfile::for_faction(p.faction);
            if p.shield_regen_delay > 0.0 {
                p.shield_regen_delay -= dt;
            } else if p.shield < p.max_shield {
                p.shield = (p.shield + p_prof.shield_regen_rate * dt).min(p.max_shield);
            }

            let cool_rate = if p.overheated { 0.34 } else { 0.45 }
                * weapons::tier_cool_mul(active_tier)
                * p_prof.heat_cool_mul;
            p.weapon_heat = (p.weapon_heat - cool_rate * dt).max(0.0);
            if p.overheated && p.weapon_heat <= 0.12 {
                p.overheated = false;
            }

            p.yaw += yaw_delta;
            p.pitch = clamp(p.pitch + pitch_delta, -1.28, 1.28);
            p.aiming = wants_aim;
            p.sprinting = wants_sprint && fwd_in > 0.1 && !p.aiming && self.stamina > 0.02;
            is_aiming_now = p.aiming;
            is_sprinting_now = p.sprinting;

            let fwd = p.forward_horizontal();
            let right = p.right_horizontal();
            let raw_wish = fwd * fwd_in + right * right_in;
            let wish_len = raw_wish.length();
            let move_wish = if wish_len > 1.0 {
                raw_wish / wish_len
            } else {
                raw_wish
            };
            let is_jet = p.class == InfantryClass::Jet;

            // Grounded combat dodge roll OR airborne Jet-Dash on C / LB / B
            if dodge_pressed && p.dodge_timer <= 0.0 {
                if p.grounded {
                    p.dodge_timer = 0.42;
                    did_dodge = true;
                    p.dodge_dir = if move_wish.length_squared() > 1e-4 {
                        move_wish.normalize_or_zero()
                    } else {
                        fwd
                    };
                } else if is_jet && p.jet_fuel >= 0.22 && self.stamina >= 0.22 {
                    p.dodge_timer = 0.30;
                    p.jet_fuel = (p.jet_fuel - 0.22).max(0.0);
                    p.velocity.y = p.velocity.y.max(1.8);
                    did_jet_dash = true;
                    p.dodge_dir = if move_wish.length_squared() > 1e-4 {
                        move_wish.normalize_or_zero()
                    } else {
                        fwd
                    };
                }
            }
            let air_jet_dashing = p.dodge_timer > 0.0 && !p.grounded && is_jet;
            is_dodging_now = p.dodge_timer > 0.0;

            let (dash_base, dash_peak, _) = shields::jet_dash_params(p.faction);
            let (horiz_vel, accel_rate) = if air_jet_dashing {
                p.dodge_timer = (p.dodge_timer - dt).max(0.0);
                let u = clamp(1.0 - p.dodge_timer / 0.30, 0.0, 1.0);
                let burst = dash_base + dash_peak * (u * PI).sin();
                (p.dodge_dir * burst, 28.0)
            } else if p.dodge_timer > 0.0 {
                p.dodge_timer = (p.dodge_timer - dt).max(0.0);
                let u = clamp(1.0 - p.dodge_timer / 0.42, 0.0, 1.0);
                let burst = 11.0 + 13.5 * (u * PI).sin();
                (p.dodge_dir * burst, 22.0)
            } else {
                let rate = if p.grounded {
                    if move_wish.length_squared() > 1e-4 {
                        18.0
                    } else {
                        14.5
                    }
                } else if is_jet {
                    10.5
                } else {
                    4.8
                };
                let wading = matches!(
                    liq_kind,
                    crate::terrain_math::LiquidKind::Water
                        | crate::terrain_math::LiquidKind::IceWater
                ) && liq_level.is_some_and(|ly| p.position.y < ly - 0.12);
                let speed_mul = if wading { 0.78 } else { 1.0 };
                (move_wish * (p.move_speed() * speed_mul), rate)
            };

            let h_blend = clamp(dt * accel_rate, 0.0, 1.0);
            p.velocity.x = lerp(p.velocity.x, horiz_vel.x, h_blend);
            p.velocity.z = lerp(p.velocity.z, horiz_vel.z, h_blend);

            // Coyote time (0.12s) + Jump buffer (0.12s) + Jet-hop / Jet Specialist flight (`Space` / `A`)
            if p.grounded {
                p.coyote_timer = 0.12;
                p.air_time = 0.0;
            } else {
                p.coyote_timer = (p.coyote_timer - dt).max(0.0);
                p.air_time += dt;
            }
            if jump_pressed {
                p.jump_buffer = 0.12;
            } else {
                p.jump_buffer = (p.jump_buffer - dt).max(0.0);
            }

            let (fuel_floor, climb_acc, climb_cap, burn_rate, recharge_rate) = if is_jet {
                (0.02, 42.0, 16.0, 0.30, 0.95)
            } else {
                (0.05, 34.0, 12.5, 0.85, 0.55)
            };
            p.jet_active = air_jet_dashing;
            if p.jump_buffer > 0.0 && p.coyote_timer > 0.0 {
                p.velocity.y = if is_jet { 11.8 } else { 10.5 };
                p.grounded = false;
                p.coyote_timer = 0.0;
                p.jump_buffer = 0.0;
                p.air_time = 0.0;
            } else if jump_down
                && !p.grounded
                && (p.velocity.y < 6.0 || p.air_time > 0.14 || is_jet)
                && p.jet_fuel > fuel_floor
            {
                p.velocity.y = (p.velocity.y + climb_acc * dt).min(climb_cap);
                p.jet_fuel = (p.jet_fuel - burn_rate * dt).max(0.0);
                p.jet_active = true;
                jetpack_thrusting = true;
            } else if p.grounded {
                p.jet_fuel = (p.jet_fuel + recharge_rate * dt).min(1.0);
            }

            // Gravity (reduced briefly during horizontal mid-air Jet-Dash; CCD resolved via physics)
            p.velocity.y -= if air_jet_dashing { 8.0 } else { 24.0 } * dt;

            if let Some(ci) = pre_hangar {
                p.on_cruiser_hangar = Some(ci);
            } else {
                p.on_cruiser_hangar = None;
            }

            let (_, _, sec_cd) = class_fire_params(p.class);
            // Primary weapon trigger state machine (spool, ADS charge, bursts, semi-auto, auto; LMB/F/RT)
            let trig = weapons::step_player_trigger(
                dt,
                active_spec,
                active_tier,
                wants_fire,
                pressed_fire,
                p.aiming,
                p.overheated,
                &mut p.fire_cooldown,
                &mut p.spool_frac,
                &mut p.charge_frac,
                &mut p.burst_shots_left,
                &mut p.burst_shot_timer,
                &mut self.spool_audio_timer,
            );
            if trig.emit_spool_cue {
                AudioCue::push_ui_pitched(sounds, SoundEvent::WeaponSpool, trig.spool_pitch);
            }
            if trig.fire_now {
                fire_primary = true;
                fire_charge = trig.charge_used;
                if p.burst_shots_left == 0 {
                    p.fire_cooldown *= p_prof.rof_cd_mul;
                }
                if p.cloak_timer > 0.0 {
                    ambush_shot = true;
                    p.cloak_timer = 0.0;
                }
                if !active_spec.suppressed {
                    p.last_loud_fire_timer = 3.0;
                }
                if active_spec.behavior == weapons::FireBehavior::TwinAlternating {
                    p.gun_side = -p.gun_side;
                }
                p.spawn_invuln_timer = 0.0;
                p.recoil_timer = 0.12;
                p.muzzle_flash_timer = 0.055;
                p.weapon_heat = (p.weapon_heat + active_spec.heat).min(1.0);
                if !p.overheated && p.weapon_heat >= 0.99 {
                    p.overheated = true;
                    just_overheated = true;
                }
            }

            // Secondary ability (Q, G, or Xbox RB)
            if secondary_pressed && p.secondary_cooldown <= 0.0 && p.ammo > 0 {
                fire_secondary = true;
                p.spawn_invuln_timer = 0.0;
                p.secondary_cooldown = sec_cd;
                p.ammo = (p.ammo - 1).max(0);
            }
        }

        // Unified CCD + steep-slope contour slide + 4-pass solid world/vehicle/hangar solver
        let (pre_pos, pre_vel) = {
            let p = self.world.player();
            (p.position, p.velocity)
        };
        let mv = crate::physics::move_and_slide_infantry(
            &self.world,
            pre_pos,
            pre_vel,
            dt,
            0.65,
            1.85,
            prev_grounded,
            1150.0,
        );
        if just_overheated {
            self.push_haptic(HapticCue::WeaponOverheat);
        }
        let mut hard_landing = false;
        let mut fall_dmg = 0.0f32;
        {
            let p = self.world.player_mut();
            p.position = mv.position;
            p.velocity = mv.velocity;
            p.on_cruiser_hangar = mv.on_cruiser_hangar;
            if mv.grounded {
                if !prev_grounded && pre_land_vy < -3.5 {
                    landing_impact = clamp((-pre_land_vy - 3.5) / 14.0, 0.15, 1.0);
                    p.landing_squash = p.landing_squash.max(landing_impact);
                    if pre_land_vy <= -11.0 {
                        hard_landing = true;
                    }
                    if pre_land_vy < -24.0 {
                        fall_dmg = (-pre_land_vy - 24.0) * 6.0;
                    }
                }
                p.grounded = true;
                p.air_time = 0.0;
            } else {
                p.grounded = false;
            }

            let horiz_speed = Vec2::new(p.velocity.x, p.velocity.z).length();
            if p.grounded {
                p.walk_phase += horiz_speed * dt * 1.15;
            }
            update_trooper_legs_yaw(p, dt);
        }
        if fall_dmg > 0.0 {
            let prev_shield = self.world.player().shield;
            let (shield_hit, killed) = self.world.player_mut().take_damage(fall_dmg);
            let shield_broke = prev_shield > 0.0 && self.world.player().shield <= 0.0;
            self.damage_flash = self.damage_flash.max(0.42);
            if shield_hit {
                AudioCue::push_ui(sounds, SoundEvent::ShieldHit);
            }
            if shield_broke {
                self.push_haptic(HapticCue::ShieldBreak);
            } else if fall_dmg >= 24.0 {
                self.push_haptic(HapticCue::HeavyDamage);
            } else {
                self.push_rumble_haptic(HapticCue::LightDamage);
            }
            if killed {
                self.world.player_mut().respawn_timer = 3.5;
                self.death_info =
                    DeathAttribution::new("HAZARD", "FALL IMPACT", Faction::Neutral, false, false);
            }
        } else if hard_landing {
            self.push_haptic(HapticCue::HardLanding);
        }

        // One-shot CombatAlert upon boarding the enemy Capital Cruiser (PRD 024)
        if let Some(ci) = mv.on_cruiser_hangar {
            let p_fac = self.world.player().faction;
            if !self.boarded_enemy_cruiser_alerted
                && self
                    .world
                    .capital_ships
                    .get(ci)
                    .is_some_and(|c| c.faction != p_fac)
            {
                self.boarded_enemy_cruiser_alerted = true;
                self.control_alert_text = if p_fac == Faction::Dominion {
                    "BOARDED VCS RESOLUTE // SABOTAGE CORES"
                } else {
                    "BOARDED IDS SOVEREIGN // SABOTAGE CORES"
                };
                self.control_alert_timer = 4.0;
                AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.12);
            }
        } else {
            self.boarded_enemy_cruiser_alerted = false;
        }

        // Molten Lava environmental hazard for infantry on foot (`28 HP/s`; Hover Tanks & Jetpacks clear!)
        if self.world.map.liquid_kind == crate::terrain_math::LiquidKind::Lava
            && let Some(liq_y) = self.world.map.liquid_level
        {
            let in_lava = {
                let p = self.world.player();
                p.alive && !p.in_vehicle() && p.position.y < liq_y + 0.35
            };
            if in_lava {
                let prev_shield = self.world.player().shield;
                let (shield_hit, killed) = self.world.player_mut().take_damage(28.0 * dt);
                let shield_broke = prev_shield > 0.0 && self.world.player().shield <= 0.0;
                self.damage_flash = self.damage_flash.max(0.28);
                if shield_hit {
                    AudioCue::push_ui(sounds, SoundEvent::ShieldHit);
                }
                if shield_broke {
                    self.push_haptic(HapticCue::ShieldBreak);
                } else {
                    self.push_rumble_haptic(HapticCue::LightDamage);
                }
                if killed {
                    self.world.player_mut().respawn_timer = 3.5;
                    self.death_info = DeathAttribution::new(
                        "HAZARD",
                        "LAVA POOL",
                        Faction::Neutral,
                        false,
                        false,
                    );
                }
            }
        }

        if landing_impact > 0.0 {
            self.cam_rig.landing_dip = self.cam_rig.landing_dip.max(landing_impact * 0.18);
        }

        // Friendly Command Post / Cruiser Hangar field-heal (+10 HP/s) & ordnance resupply (+1 / 6s)
        if self.player_in_friendly_supply_zone() {
            let p = self.world.player_mut();
            p.health = (p.health + 10.0 * dt).min(p.max_health);
            if p.ammo < MAX_SECONDARY_AMMO {
                p.resupply_timer += dt;
                if p.resupply_timer >= 6.0 {
                    p.resupply_timer -= 6.0;
                    p.ammo = (p.ammo + 1).min(MAX_SECONDARY_AMMO);
                }
            } else {
                p.resupply_timer = 0.0;
            }
        } else {
            self.world.player_mut().resupply_timer = 0.0;
        }

        // Update infantry stamina and ADS transition smoothly outside mutable player borrow
        if did_dodge {
            self.stamina = (self.stamina - 0.32).max(0.0);
            self.push_rumble_haptic(HapticCue::DashBurst);
        } else if did_jet_dash {
            self.stamina = (self.stamina - 0.25).max(0.0);
            AudioCue::push_ui_pitched(sounds, SoundEvent::MissileLaunch, 1.45);
            self.push_rumble_haptic(HapticCue::DashBurst);
        } else if jetpack_thrusting {
            self.push_rumble_haptic(HapticCue::JetpackPulse);
        }
        if is_sprinting_now {
            self.stamina = (self.stamina - 0.26 * dt).max(0.0);
        } else if !is_dodging_now {
            self.stamina = (self.stamina + 0.34 * dt).min(1.0);
        }
        let target_ads = if is_aiming_now { 1.0 } else { 0.0 };
        self.ads_factor = damp(self.ads_factor, target_ads, 12.0, dt);

        // Explicit manual [X] target lock & calibrated lock-on progression for Infantry (PRD 032)
        {
            let (eye, aim_dir, fac, cruiser_idx) = {
                let p = self.world.player();
                (p.eye_pos(), p.aim_dir(), p.faction, p.on_cruiser_hangar)
            };
            if step_manual_target_lock(
                dt,
                &self.world,
                eye,
                aim_dir,
                fac,
                LockMode::Infantry { cruiser_idx },
                self.controls.action_pressed(GameAction::TargetLock, input),
                &mut self.ground_lock,
                sounds,
            ) {
                self.push_haptic(HapticCue::TargetLock);
            }
        }

        if fire_primary {
            let (faction, eye_pos, base_aim, right_h, muzzle, airborne, cruiser_idx) = {
                let p = self.world.player();
                let scoped_marksman = p.class == InfantryClass::Marksman && self.ads_factor > 0.65;
                let aim = if scoped_marksman {
                    let aim_pitch = clamp(p.pitch + self.cam_rig.recoil_pitch, -1.32, 1.32);
                    Quat::from_euler_yxz(p.yaw, aim_pitch, 0.0).forward()
                } else {
                    p.aim_dir()
                };
                let right_h = p.right_horizontal();
                let eye = p.eye_pos();
                let muzzle = if scoped_marksman {
                    eye + aim * 0.7
                } else {
                    let side_off = if active_spec.behavior == weapons::FireBehavior::TwinAlternating
                    {
                        0.28 * p.gun_side
                    } else {
                        0.24
                    };
                    eye + right_h * side_off + aim * 0.7
                };
                (
                    p.faction,
                    eye,
                    aim,
                    right_h,
                    muzzle,
                    !p.grounded,
                    p.on_cruiser_hangar,
                )
            };
            // Pillar 4: Subtle bullet magnetism for direct-fire primary weapons on controller/touch ONLY
            let aim = if active_spec.gravity == 0.0 {
                let aa_remotes = AimAssistRemotes {
                    remotes: &self.mp.remotes,
                    mp_time: self.mp.mp_time,
                };
                apply_bullet_magnetism(
                    &self.world,
                    aa_remotes,
                    input.aim_assist_eligible(),
                    self.controls.aim_assist,
                    eye_pos,
                    muzzle,
                    base_aim,
                    faction,
                    AssistDomain::Infantry { cruiser_idx },
                    is_marksman,
                    self.ads_factor,
                )
            } else {
                base_aim
            };
            self.fire_bloom = (self.fire_bloom + active_spec.recoil_bloom).min(1.0);
            self.cam_rig.recoil_pitch =
                (self.cam_rig.recoil_pitch + active_spec.recoil_pitch).min(0.085);

            let seed_bits = self.time.to_bits().wrapping_mul(0x9E37_79B9)
                ^ (self.world.projectiles.len() as u32).wrapping_mul(0x85EB_CA6B);
            let cue = weapons::spawn_weapon_shots(
                &mut self.world,
                active_spec,
                active_tier,
                faction,
                true,
                muzzle,
                aim,
                right_h,
                self.ads_factor,
                self.fire_bloom,
                airborne,
                ambush_shot,
                fire_charge,
                seed_bits,
            );
            sounds.push(cue);
            if active_spec.is_heavy_shot() {
                self.push_haptic(HapticCue::HeavyShot);
            } else {
                self.push_rumble_haptic(HapticCue::PrimaryShot);
            }
        }

        if fire_secondary {
            let (class, faction, aim, pos, muzzle) = {
                let p = self.world.player();
                let aim = p.aim_dir();
                (p.class, p.faction, aim, p.position, p.eye_pos() + aim * 0.8)
            };
            if class == InfantryClass::Engineer {
                for ship in &mut self.world.starfighters {
                    if ship.alive && ship.faction == faction && ship.position.distance(pos) < 32.0 {
                        ship.repair(130.0);
                    }
                }
                for tank in &mut self.world.hover_tanks {
                    if tank.alive && tank.faction == faction && tank.position.distance(pos) < 32.0 {
                        tank.repair(130.0);
                    }
                }
                for t in &mut self.world.troopers {
                    if t.alive && t.faction == faction && t.position.distance(pos) < 20.0 {
                        t.health = (t.health + 55.0).min(t.max_health);
                        t.shield = t.max_shield;
                    }
                }
                // Friendly Engineer interior subsystem core repair (PRD 024)
                let mut repaired_core: Option<Vec3> = None;
                if let Some(ci) = self.world.player().on_cruiser_hangar
                    && let Some(cruiser) = self.world.capital_ships.get_mut(ci)
                    && cruiser.faction == faction
                {
                    for si in 0..cruiser.subsystems.len() {
                        let cpos = cruiser.internal_subsystem_world_pos_idx(si);
                        if cpos.distance(pos) <= 13.5 {
                            let sub = &mut cruiser.subsystems[si];
                            if !sub.destroyed && sub.health < sub.max_health {
                                sub.health = (sub.health + 220.0).min(sub.max_health);
                                cruiser.hull = (cruiser.hull + 120.0).min(cruiser.max_hull);
                                if si == 0 {
                                    cruiser.shield =
                                        (cruiser.shield + 120.0).min(cruiser.max_shield);
                                }
                                repaired_core = Some(cpos);
                            } else if sub.destroyed && !cruiser.destroyed_notified {
                                sub.destroyed = false;
                                sub.health = sub.max_health * 0.35;
                                cruiser.hull = (cruiser.hull + 200.0).min(cruiser.max_hull);
                                repaired_core = Some(cpos);
                            }
                        }
                    }
                }
                if let Some(cpos) = repaired_core {
                    self.push_player_score_popup("CORE REPAIRED", 50, faction);
                    self.world
                        .spawn_explosion(cpos, 5.5, [0.22, 1.0, 0.78, 1.0], 0.55);
                    AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.26);
                }
                self.world.spawn_explosion(
                    pos + Vec3::new(0.0, 1.2, 0.0),
                    6.0,
                    [0.25, 1.0, 0.72, 1.0],
                    0.45,
                );
                AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
                self.push_rumble_haptic(HapticCue::OrdnanceLaunch);
            } else if class == InfantryClass::Aegis {
                let owner_id = self.world.player().id;
                shields::deploy_dome_shield(&mut self.world, owner_id, faction, pos, true);
                let tint = if faction == Faction::Dominion {
                    [1.0, 0.28, 0.28, 0.85]
                } else {
                    [0.24, 0.88, 1.0, 0.85]
                };
                self.world
                    .spawn_explosion(pos + Vec3::new(0.0, 1.0, 0.0), 4.6, tint, 0.42);
                AudioCue::push_ui_pitched(sounds, SoundEvent::ShieldHit, 0.82);
                self.push_rumble_haptic(HapticCue::OrdnanceLaunch);
            } else if class == InfantryClass::Infiltrator {
                self.world.player_mut().cloak_timer = crate::world::MAX_CLOAK_DURATION;
                self.world.spawn_explosion(
                    pos + Vec3::new(0.0, 1.1, 0.0),
                    2.2,
                    [0.35, 0.85, 1.0, 0.7],
                    0.28,
                );
                AudioCue::push_ui_pitched(sounds, SoundEvent::ShieldHit, 1.38);
                self.push_rumble_haptic(HapticCue::OrdnanceLaunch);
            } else if let Some(spec) = player_secondary_weapon(class) {
                if class == InfantryClass::Marksman {
                    let pm = self.world.player_mut();
                    pm.shield = pm.max_shield;
                    pm.weapon_heat = 0.0;
                    pm.overheated = false;
                    self.recon_overcharge_timer = 4.5;
                }
                let vel = aim * spec.speed
                    + if class == InfantryClass::Trooper {
                        Vec3::Y * 9.5
                    } else {
                        Vec3::ZERO
                    };
                let homing = if matches!(class, InfantryClass::Heavy | InfantryClass::Jet)
                    && self.ground_lock.is_locked()
                {
                    self.ground_lock.target
                } else {
                    None
                };
                let splash_mul = if class == InfantryClass::Jet {
                    shields::jet_dash_params(faction).2
                } else {
                    1.0
                };
                spawn_weapon_proj_splash(
                    &mut self.world,
                    muzzle,
                    vel,
                    faction,
                    spec,
                    1.0,
                    splash_mul,
                    homing,
                );
                AudioCue::push_ui(sounds, spec.sound);
                self.push_dual_haptic(HapticCue::HeavyShot, HapticCue::OrdnanceLaunch);
            }
        }
    }

    #[inline(never)]
    fn push_player_score_popup(&mut self, text: &'static str, points: i32, faction: Faction) {
        self.player_score = self.player_score.saturating_add(points as u32);
        self.score_popups.push(ScorePopup {
            text,
            points,
            age_sec: 0.0,
            faction,
        });
        while self.score_popups.len() > 5 {
            self.score_popups.remove(0);
        }
    }

    #[inline(never)]
    fn record_vehicle_hijack(
        &mut self,
        player_faction: Faction,
        chassis_faction: Faction,
        is_tank: bool,
    ) {
        self.push_player_score_popup(
            if is_tank {
                "TANK HIJACKED"
            } else {
                "SHIP HIJACKED"
            },
            75,
            player_faction,
        );
        let mut text = String::with_capacity(42);
        text.push_str("PLAYER HIJACKED ");
        text.push_str(chassis_faction.name());
        text.push_str(if is_tank {
            " HOVER TANK"
        } else {
            " STARFIGHTER"
        });
        self.kill_feed.push(KillFeedEntry {
            text,
            faction: player_faction,
            age_sec: 0.0,
        });
        while self.kill_feed.len() > 4 {
            self.kill_feed.remove(0);
        }
    }

    #[inline(never)]
    fn player_in_friendly_zone(&self, cp_radius: f32) -> bool {
        let player = self.world.player();
        if !player.alive {
            return false;
        }
        let near_cp = self.world.command_posts.iter().any(|cp| {
            cp.owner == player.faction && {
                let dx = player.position.x - cp.position.x;
                let dz = player.position.z - cp.position.z;
                let dy = (player.position.y - cp.position.y).abs();
                dx * dx + dz * dz <= cp_radius * cp_radius && dy < 14.0
            }
        });
        let in_hangar = player
            .on_cruiser_hangar
            .and_then(|ci| self.world.capital_ships.get(ci))
            .is_some_and(|c| c.faction == player.faction);
        near_cp || in_hangar
    }

    fn player_can_switch_class(&self) -> bool {
        self.player_in_friendly_zone(34.0)
    }

    fn player_in_friendly_supply_zone(&self) -> bool {
        self.player_in_friendly_zone(CAPTURE_ZONE_RADIUS)
    }

    fn sync_ai_animations(&mut self, dt: f32) {
        for t in self.world.troopers.iter_mut().skip(1) {
            if !t.alive || t.in_vehicle() {
                t.recoil_timer = 0.0;
                t.muzzle_flash_timer = 0.0;
                t.jet_active = false;
                continue;
            }
            t.recoil_timer = (t.recoil_timer - dt).max(0.0);
            t.muzzle_flash_timer = (t.muzzle_flash_timer - dt).max(0.0);
            t.landing_squash = (t.landing_squash - dt * 4.5).max(0.0);
            if t.fire_cooldown > t.last_fire_cd + 0.02 {
                t.recoil_timer = 0.12;
                t.muzzle_flash_timer = 0.055;
            }
            t.last_fire_cd = t.fire_cooldown;
            update_trooper_legs_yaw(t, dt);
        }
        for s in &mut self.world.starfighters {
            if s.pilot != PilotKind::Ai {
                continue;
            }
            s.muzzle_flash_timer = (s.muzzle_flash_timer - dt).max(0.0);
            if s.fire_cooldown > s.last_fire_cd + 0.02 {
                s.muzzle_flash_timer = 0.055;
            }
            s.last_fire_cd = s.fire_cooldown;
        }
        for tank in &mut self.world.hover_tanks {
            if !tank.alive || tank.pilot == PilotKind::Player {
                continue;
            }
            if tank.pilot == PilotKind::Parked {
                tank.hit_flash = (tank.hit_flash - dt).max(0.0);
                tank.recoil_timer = (tank.recoil_timer - dt).max(0.0);
                tank.muzzle_flash_timer = (tank.muzzle_flash_timer - dt).max(0.0);
                tank.weapon_heat = (tank.weapon_heat - 0.35 * dt).max(0.0);
                if tank.weapon_heat <= 0.14 {
                    tank.overheated = false;
                }
                if tank.shield_regen_delay > 0.0 {
                    tank.shield_regen_delay -= dt;
                } else if tank.shield < tank.max_shield {
                    tank.shield = (tank.shield + 10.0 * dt).min(tank.max_shield);
                }
            }
            let yaw_rate = wrap_angle_rad(tank.yaw - tank.prev_yaw) / dt;
            let target_bank = clamp(-yaw_rate * 0.22, -0.14, 0.14);
            tank.visual_bank = damp(tank.visual_bank, target_bank, 6.0, dt);
            tank.prev_yaw = tank.yaw;
        }
    }

    fn tick_parked_ship_respawns(&mut self, dt: f32) {
        for idx in 0..self.world.starfighters.len() {
            if self.world.starfighters[idx].pilot != PilotKind::Parked
                || self.world.starfighters[idx].alive
            {
                continue;
            }
            self.world.starfighters[idx].respawn_timer -= dt;
            if self.world.starfighters[idx].respawn_timer <= 0.0 {
                let home_pad = self.world.starfighters[idx].home_pad;
                let home_cruiser = self.world.starfighters[idx].home_cruiser;
                let home_indoor_bay = self.world.starfighters[idx].home_indoor_bay;
                if let Some(pad_idx) = home_pad {
                    let pad = &self.world.landing_pads[pad_idx];
                    let owner = self.world.command_posts[pad.spec.owner_cp].owner;
                    let to_center =
                        Vec3::new(-pad.position.x, 0.0, -pad.position.z).normalize_or_zero();
                    let s = &mut self.world.starfighters[idx];
                    s.alive = true;
                    s.faction = owner;
                    s.chassis_faction = owner;
                    vehicle_specs::refresh_parked_ship_stats(s);
                    s.position = pad.position + Vec3::new(0.0, 2.4, 0.0);
                    s.rotation = Quat::looking_to(to_center, Vec3::Y);
                } else if let Some(bay_idx) = home_indoor_bay
                    && let Some(bay) = self.world.arch.hangar_bays.get(bay_idx).copied().flatten()
                {
                    let rot = Quat::looking_to(bay.launch_dir, Vec3::Y);
                    let s = &mut self.world.starfighters[idx];
                    s.alive = true;
                    s.faction = bay.faction;
                    s.chassis_faction = bay.faction;
                    vehicle_specs::refresh_parked_ship_stats(s);
                    s.position = bay.ship_spawn;
                    s.rotation = rot;
                    let fwd = rot.forward();
                    s.yaw = (-fwd.x).atan2(-fwd.z);
                    s.pitch = 0.0;
                    s.roll = 0.0;
                } else if let Some(ci) = home_cruiser {
                    let pos = self.world.capital_ships[ci].hangar_center_world();
                    let exit_dir = self.world.capital_ships[ci].rotation.right();
                    let rot = Quat::looking_to(exit_dir, Vec3::Y);
                    let cfac = self.world.capital_ships[ci].faction;
                    let s = &mut self.world.starfighters[idx];
                    s.alive = true;
                    s.faction = cfac;
                    s.chassis_faction = cfac;
                    vehicle_specs::refresh_parked_ship_stats(s);
                    s.position = pos;
                    s.rotation = rot;
                    let fwd = rot.forward();
                    s.yaw = (-fwd.x).atan2(-fwd.z);
                    s.pitch = 0.0;
                    s.roll = 0.0;
                } else {
                    // Former AI starfighter destroyed after disembarking -> return to AI orbital pool
                    self.world.starfighters[idx].pilot = PilotKind::Ai;
                }
            }
        }

        // Respawn destroyed parked Hover Tanks (home-base parked vs disembarked former-AI)
        for idx in 0..self.world.hover_tanks.len() {
            if self.world.hover_tanks[idx].pilot != PilotKind::Parked
                || self.world.hover_tanks[idx].alive
            {
                continue;
            }
            self.world.hover_tanks[idx].respawn_timer -= dt;
            if self.world.hover_tanks[idx].respawn_timer <= 0.0 {
                let home_cp = self.world.hover_tanks[idx].home_cp;
                if let Some(cp_idx) = home_cp {
                    let (pos, yaw) = self.world.parked_tank_spawn(cp_idx);
                    let t = &mut self.world.hover_tanks[idx];
                    t.alive = true;
                    t.pilot = PilotKind::Parked;
                    t.faction = t.chassis_faction;
                    t.health = t.max_health;
                    t.shield = t.max_shield;
                    t.position = pos;
                    t.velocity = Vec3::ZERO;
                    t.yaw = yaw;
                    t.prev_yaw = yaw;
                    t.turret_yaw = yaw;
                    t.turret_pitch = 0.0;
                    t.visual_bank = 0.0;
                    t.slope_pitch = 0.0;
                    t.slope_roll = 0.0;
                    t.weapon_heat = 0.0;
                    t.overheated = false;
                    t.boost = 1.0;
                    t.boosting = false;
                    t.fire_cooldown = 0.0;
                    t.coax_cooldown = 0.0;
                } else {
                    // Former-AI tank destroyed after disembarking -> return cleanly to AI patrol lane
                    let t = &mut self.world.hover_tanks[idx];
                    t.pilot = PilotKind::Ai;
                    t.faction = t.chassis_faction;
                }
            }
        }
    }

    /// Deterministic world-to-map half-extent derived from all active Command Posts (`>= 420.0 m`).
    #[inline(never)]
    pub fn respawn_map_extent(&self) -> f32 {
        if self.world.arch.is_indoor_base {
            let (_, gh) = self.world.map.map_size.indoor_dims();
            return (gh as f32) * crate::world::floorplan::CELL_SIZE * 0.5 + 20.0;
        }
        let mut max_abs = 0.0f32;
        for cp in self.world.map.cps() {
            max_abs = max_abs.max(cp.x.abs()).max(cp.z.abs());
        }
        (max_abs * 1.35).max(175.0 * self.world.map.map_size.outdoor_scale())
    }

    #[inline]
    fn project_world_to_map(x: f32, z: f32, extent: f32) -> Vec2 {
        let inv = 0.5 / extent.max(1.0);
        Vec2::new(
            clamp(0.5 + x * inv, 0.04, 0.96),
            clamp(0.5 + z * inv, 0.04, 0.96),
        )
    }

    /// Projects all active Command Posts (`3..=9`) into normalized `[0..1] x [0..1]` map coords
    /// (North `-Z` = up `y = 0`, East `+X` = right `x = 1`, matching the HUD compass).
    #[inline(never)]
    pub fn compute_respawn_cp_map_pos(&self) -> [Vec2; MAX_CPS] {
        let ext = self.respawn_map_extent();
        let mut out = [Vec2::new(0.5, 0.5); MAX_CPS];
        for (slot, cp) in out.iter_mut().zip(self.world.map.cps().iter()) {
            *slot = Self::project_world_to_map(cp.x, cp.z, ext);
        }
        out
    }

    #[inline]
    fn deduct_player_ticket(&mut self) {
        if self.world.player().faction == Faction::Dominion {
            self.dominion_tickets = (self.dominion_tickets - 1).max(0);
        } else {
            self.vanguard_tickets = (self.vanguard_tickets - 1).max(0);
        }
    }

    #[inline]
    pub fn orbital_spawn_available(&self) -> bool {
        let fi = crate::world::flagship_index(self.world.player().faction);
        self.world
            .capital_ships
            .get(fi)
            .is_some_and(|c| c.hull > 0.0)
    }

    #[inline]
    fn is_valid_spawn_id(&self, id: usize) -> bool {
        if id == ORBITAL_SPAWN_ID {
            self.orbital_spawn_available()
        } else {
            let pf = self.world.player().faction;
            self.world
                .command_posts
                .get(id)
                .is_some_and(|cp| cp.owner == pf)
        }
    }

    #[inline(never)]
    fn closest_friendly_cp_to_center(&self) -> usize {
        let pf = self.world.player().faction;
        let hero = self.world.map.hero_focus_xz;
        let center = Vec3::new(hero.x, 0.0, hero.y);
        let mut best: Option<(usize, f32)> = None;
        for (i, cp) in self.world.command_posts.iter().enumerate() {
            if cp.owner != pf {
                continue;
            }
            let dx = cp.position.x - center.x;
            let dz = cp.position.z - center.z;
            let d = dx * dx + dz * dz;
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i).unwrap_or_else(|| {
            if self.orbital_spawn_available() {
                ORBITAL_SPAWN_ID
            } else {
                0
            }
        })
    }

    fn ensure_valid_spawn_cp(&mut self) {
        if self.is_valid_spawn_id(self.selected_spawn_cp) {
            return;
        }
        self.selected_spawn_cp = self.closest_friendly_cp_to_center();
    }

    fn cycle_spawn_cp(&mut self, dir: i32) {
        let pf = self.world.player().faction;
        let mut owned = [0usize; MAX_CPS + 1];
        let mut count = 0usize;
        for (i, cp) in self.world.command_posts.iter().enumerate() {
            if cp.owner == pf && count < MAX_CPS {
                owned[count] = i;
                count += 1;
            }
        }
        if self.orbital_spawn_available() && count < owned.len() {
            owned[count] = ORBITAL_SPAWN_ID;
            count += 1;
        }
        if count == 0 {
            self.selected_spawn_cp = 0;
            return;
        }
        let pos = owned[..count]
            .iter()
            .position(|&i| i == self.selected_spawn_cp)
            .unwrap_or(0);
        let next = (pos as i32 + dir).rem_euclid(count as i32) as usize;
        self.selected_spawn_cp = owned[next];
    }

    fn respawn_player(&mut self) {
        self.ensure_valid_spawn_cp();
        let pf = self.world.player().faction;
        let fi = crate::world::flagship_index(pf);
        let (spawn, spawn_yaw, on_hangar) = if self.selected_spawn_cp == ORBITAL_SPAWN_ID
            && let Some(ship) = self.world.capital_ships.get(fi)
            && ship.hull > 0.0
        {
            let pos = ship.local_to_world(Vec3::new(-10.5, ship.hangar_deck_local_y, 26.0));
            let fighter_pos = ship.hangar_center_world();
            let to_ship =
                Vec3::new(fighter_pos.x - pos.x, 0.0, fighter_pos.z - pos.z).normalize_or_zero();
            let yaw = if to_ship.length_squared() > 1e-4 {
                (-to_ship.x).atan2(-to_ship.z)
            } else {
                0.0
            };
            (pos, yaw, Some(fi))
        } else {
            let (pos, to_c) =
                self.world
                    .frontline_spawn_for_cp(self.selected_spawn_cp, pf, self.time);
            let yaw = if to_c.length_squared() > 1e-4 {
                (-to_c.x).atan2(-to_c.z)
            } else if pf == Faction::Dominion {
                0.0
            } else {
                PI
            };
            (pos, yaw, None)
        };
        let class = self.selected_class;
        let var = self.selected_weapon_variant[class.slot_index()];
        let p = self.world.player_mut();
        p.alive = true;
        p.in_ship_id = None;
        p.in_tank_id = None;
        p.on_cruiser_hangar = on_hangar;
        p.position = spawn;
        p.velocity = Vec3::ZERO;
        p.yaw = spawn_yaw;
        p.legs_yaw = spawn_yaw;
        p.pitch = 0.0;
        p.grounded = true;
        p.recoil_timer = 0.0;
        p.muzzle_flash_timer = 0.0;
        p.landing_squash = 0.0;
        p.jet_active = false;
        p.air_time = 0.0;
        p.coyote_timer = 0.12;
        p.jump_buffer = 0.0;
        p.weapon_heat = 0.0;
        p.overheated = false;
        p.apply_class(class);
        p.weapon_variant = var;
        p.spawn_invuln_timer = 1.5;
        p.resupply_timer = 0.0;
        self.stamina = 1.0;
        self.ads_factor = 0.0;
        self.recon_overcharge_timer = 0.0;
        self.fire_bloom = 0.0;
        self.gamepad_sprint_latched = false;
        self.ground_lock.clear();
        self.cam_rig = CameraRig::default();
        self.damage_sources.clear();
        self.orbit_achieved_timer = 0.0;
        self.prev_altitude_regime = AltitudeRegime::from_altitude(spawn.y);
        self.death_info.clear();
        self.game_phase = GamePhase::Playing;
        self.push_haptic(HapticCue::UiSelect);
        if self.mp.is_online_match() {
            let pf = self.world.player().faction;
            self.mp
                .send_respawn_req(self.selected_spawn_cp, self.selected_class, pf);
        }
    }

    fn build_engine_audio_state(&self) -> EngineAudioState {
        let muted = matches!(
            self.game_phase,
            GamePhase::Title | GamePhase::Lobby | GamePhase::Paused
        );
        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            let (weather_wind, rain_level) = self.world.weather.audio_levels(ship.position.y);
            return EngineAudioState {
                in_ship: true,
                throttle: ship.throttle,
                speed: ship.speed,
                boosting: ship.boosting,
                altitude: ship.position.y,
                reentry_intensity: ship.reentry_intensity,
                weather_wind: weather_wind * 0.65,
                rain_level: rain_level * 0.55,
                sheltered: false,
                muted,
            };
        }
        if let Some(tank_id) = self.world.player().in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            let spd = tank.velocity.xz().length();
            let (weather_wind, rain_level) = self.world.weather.audio_levels(tank.position.y);
            return EngineAudioState {
                in_ship: true,
                throttle: clamp(spd / 42.0, 0.14, 0.55),
                speed: spd * 1.4,
                boosting: tank.boosting,
                altitude: tank.position.y,
                reentry_intensity: 0.0,
                weather_wind: weather_wind * 0.7,
                rain_level: rain_level * 0.7,
                sheltered: self.world.arch.is_indoors(tank.position),
                muted,
            };
        }
        let p = self.world.player();
        let (weather_wind, rain_level) = self.world.weather.audio_levels(p.position.y);
        EngineAudioState {
            in_ship: false,
            throttle: 0.0,
            speed: p.velocity.length(),
            boosting: false,
            altitude: p.position.y,
            reentry_intensity: 0.0,
            weather_wind,
            rain_level,
            sheltered: self.world.arch.is_indoors(p.position),
            muted,
        }
    }

    fn collect_grass_pushers(&self, cam_eye: Vec3) -> [[f32; 4]; 4] {
        let mut out = [[0.0f32; 4]; 4];
        if self.world.arch.is_indoor_base || cam_eye.y > crate::render::grass::GRASS_MAX_ALTITUDE {
            return out;
        }
        let mut count = 0usize;
        let player = self.world.player();
        if player.alive {
            if let Some(tid) = player.in_tank_id {
                if let Some(tank) = self.world.tank_by_id(tid) {
                    out[count] = [tank.position.x, tank.position.y, tank.position.z, 3.6];
                    count += 1;
                }
            } else if player.in_ship_id.is_none() {
                out[count] = [
                    player.position.x,
                    player.position.y,
                    player.position.z,
                    1.65,
                ];
                count += 1;
            }
        }
        // Up to 3 closest alive hover tanks within 90 m of the camera
        let mut best_d2 = [90.0f32 * 90.0; 4];
        for tank in &self.world.hover_tanks {
            if !tank.alive {
                continue;
            }
            if player.in_tank_id == Some(tank.id) {
                continue;
            }
            let d2 = tank.position.distance_squared(cam_eye);
            if d2 >= 90.0 * 90.0 {
                continue;
            }
            if count < 4 {
                out[count] = [tank.position.x, tank.position.y, tank.position.z, 3.6];
                best_d2[count] = d2;
                count += 1;
            } else {
                let mut worst_i = 1usize;
                for i in 2..4 {
                    if best_d2[i] > best_d2[worst_i] {
                        worst_i = i;
                    }
                }
                if d2 < best_d2[worst_i] {
                    out[worst_i] = [tank.position.x, tank.position.y, tank.position.z, 3.6];
                    best_d2[worst_i] = d2;
                }
            }
        }
        out
    }

    pub fn build_snapshot(&self, telemetry: &TelemetrySnapshot, aspect: f32) -> SceneSnapshot {
        self.build_snapshot_with_override(telemetry, aspect, None)
    }

    pub(crate) fn build_snapshot_with_override(
        &self,
        telemetry: &TelemetrySnapshot,
        aspect: f32,
        cam_override: Option<&CameraOverride>,
    ) -> SceneSnapshot {
        let aspect = aspect.max(0.1);
        let cam = cam_override
            .copied()
            .unwrap_or_else(|| self.compute_active_camera());
        let eye = cam.eye;

        let mut snap = SceneSnapshot {
            camera_eye: cam.eye,
            camera_target: cam.target,
            camera_up: cam.up,
            camera_fov_deg: cam.fov_deg,
            camera_altitude: cam.eye.y,
            sun_dir: self.world.map.sun_dir,
            sun_color: self.world.map.sun_color,
            biome_uniforms: self.world.map.biome_uniforms(),
            weather_params: if self.world.arch.is_indoors(cam.eye) {
                [0.0; 4]
            } else {
                self.world.weather.shader_params(cam.eye.y)
            },
            wind_params: [
                self.world.weather.wind_dir.x,
                self.world.weather.wind_dir.y,
                self.world.weather.wind_speed,
                crate::render::grass::GRASS_FADE_END,
            ],
            grass_pushers: self.collect_grass_pushers(cam.eye),
            opaque: Vec::with_capacity(
                760 + self.world.arch.visuals.len()
                    + self.world.natural_visuals.len().min(960)
                    + self.world.dressing.visuals.len().min(480),
            ),
            additive: Vec::with_capacity(240),
            lights: Vec::with_capacity(32),
            time: self.time,
            reentry_intensity: cam.reentry_intensity,
            damage_flash: cam.damage_flash,
            speed_factor: cam.speed_factor,
            ..SceneSnapshot::default()
        };

        const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
        const ONE3: [f32; 3] = [1.0, 1.0, 1.0];
        const MAT_TERRAIN: [f32; 4] = [0.04, 0.90, 0.0, 1.0];
        const MAT_PLANET: [f32; 4] = [0.05, 0.86, 0.0, 6.0];
        const MAT_CP: [f32; 4] = [0.48, 0.40, 0.0, 2.0];
        const MAT_PAD: [f32; 4] = [0.42, 0.48, 0.0, 2.0];
        const MAT_CLOUD: [f32; 4] = [0.0, 0.95, 0.12, 5.0];
        const MAT_CRUISER: [f32; 4] = [0.65, 0.36, 0.0, 4.0];
        const MAT_ROCK: [f32; 4] = [0.08, 0.88, 0.0, 13.0];
        const MAT_SHIP: [f32; 4] = [0.66, 0.26, 0.0, 15.0];
        const PAD_TINTS: [[f32; 4]; 3] = [
            [0.76, 0.84, 0.94, 1.0],
            [0.72, 0.64, 0.66, 1.0],
            [0.80, 0.78, 0.74, 1.0],
        ];
        const CRUISER_TINTS: [[f32; 4]; 3] = [
            [0.88, 0.92, 0.98, 1.0],
            [0.64, 0.58, 0.62, 1.0],
            [0.80, 0.80, 0.82, 1.0],
        ];
        const SHIP_TINTS: [[f32; 4]; 3] = [
            [0.84, 0.92, 1.0, 1.0],
            [0.66, 0.54, 0.56, 1.0],
            [0.84, 0.84, 0.86, 1.0],
        ];

        // 1. Sculpted Ground Battlefield Terrain (`detail_id = 1.0`, neutral white tint)
        push_inst(
            &mut snap.opaque,
            MeshId::Terrain,
            &Vec3::ZERO,
            &Quat::IDENTITY,
            &ONE3,
            &WHITE,
            &MAT_TERRAIN,
            true,
        );

        // 1b. Outdoor Liquid Plane (shimmering Water / IceWater / pulsing glowing Lava at `liquid_level`)
        let mut light_scores = [0.0f32; 32];
        if !self.world.arch.is_indoor_base
            && let Some(liq_y) = self.world.map.liquid_level
        {
            let shimmer = 0.5 + 0.5 * (self.time * 2.2).sin();
            let (col, mat) = match self.world.map.liquid_kind {
                crate::terrain_math::LiquidKind::Water => (
                    [0.09, 0.38 + shimmer * 0.02, 0.54 + shimmer * 0.02, 1.0],
                    [0.08, 0.08, 0.0, 8.0],
                ),
                crate::terrain_math::LiquidKind::IceWater => (
                    [0.44, 0.70 + shimmer * 0.02, 0.86, 1.0],
                    [0.10, 0.14, 0.0, 9.0],
                ),
                crate::terrain_math::LiquidKind::Lava => (
                    [1.0, 0.30 + shimmer * 0.05, 0.04, 1.0],
                    [0.08, 0.42, 0.0, 10.0],
                ),
                crate::terrain_math::LiquidKind::None => ([0.0; 4], [0.0; 4]),
            };
            if self.world.map.liquid_kind != crate::terrain_math::LiquidKind::None {
                let lp_pos = Vec3::new(0.0, liq_y - 0.15, 0.0);
                let lp_sc = [2280.0, 0.30, 2280.0];
                push_inst(
                    &mut snap.opaque,
                    MeshId::Cube,
                    &lp_pos,
                    &Quat::IDENTITY,
                    &lp_sc,
                    &col,
                    &mat,
                    false,
                );
                if self.world.map.liquid_kind == crate::terrain_math::LiquidKind::Lava {
                    let glow_p = Vec3::new(cam.target.x, liq_y + 12.0, cam.target.z);
                    push_light(
                        &mut snap.lights,
                        &mut light_scores,
                        &eye,
                        &glow_p,
                        160.0,
                        &[1.0, 0.34, 0.06, 1.0],
                        3.0 + shimmer * 0.8,
                        1.2,
                    );
                }
            }
        }

        // 2. Giant Curved Planetary Sphere Backdrop (`detail_id = 6.0`)
        let pr = [PLANET_RADIUS; 3];
        push_inst(
            &mut snap.opaque,
            MeshId::PlanetSphere,
            &PLANET_CENTER,
            &Quat::IDENTITY,
            &pr,
            &WHITE,
            &MAT_PLANET,
            false,
        );

        // 3. Command Posts + Tall Pulsing Skybeams
        for cp in &self.world.command_posts {
            let color = cp.owner.color();
            push_inst(
                &mut snap.opaque,
                MeshId::CommandPostBase,
                &cp.position,
                &Quat::IDENTITY,
                &ONE3,
                &color,
                &MAT_CP,
                true,
            );

            let pulse = if cp.contested {
                0.75 + 0.35 * (self.time * 8.0).sin()
            } else {
                0.92 + 0.08 * (self.time * 2.5 + cp.spec.id as f32).sin()
            };
            let bc = [color[0], color[1], color[2], 0.64 * pulse];
            let bm = [0.0, 1.0, 2.15 * pulse, 3.0];
            let beacon_scale = if self.world.arch.is_indoor_base {
                [0.42, 0.14, 0.42]
            } else {
                [0.58, 1.45, 0.58]
            };
            push_inst(
                &mut snap.additive,
                MeshId::CommandPostBeacon,
                &cp.position,
                &Quat::IDENTITY,
                &beacon_scale,
                &bc,
                &bm,
                false,
            );

            let lp = cp.position + Vec3::new(0.0, 14.0, 0.0);
            push_light(
                &mut snap.lights,
                &mut light_scores,
                &eye,
                &lp,
                65.0,
                &color,
                2.2 * pulse,
                1.0,
            );
        }

        // 4. Starfighter Landing Pads
        for pad in &self.world.landing_pads {
            let owner = self.world.command_posts[pad.spec.owner_cp].owner;
            let rot = Quat::from_rotation_y(pad.yaw);
            push_inst(
                &mut snap.opaque,
                MeshId::LandingPad,
                &pad.position,
                &rot,
                &ONE3,
                &PAD_TINTS[owner as usize],
                &MAT_PAD,
                true,
            );
        }

        // 5. Tactical Fortifications (Bunkers, Towers, Cover Barricades)
        for prop in &self.world.structures {
            let sc = prop.scale.to_array();
            push_inst(
                &mut snap.opaque,
                prop.mesh,
                &prop.position,
                &prop.rotation,
                &sc,
                &prop.color,
                &prop.material,
                true,
            );
        }

        // 5b. Procedural Walk-In Architecture, Distance-Culled Foliage/Rocks/Dressing, Blast Doors & Lights
        snap.opaque.extend_from_slice(&self.world.arch.visuals);
        if eye.y <= 1400.0 {
            let elevated = eye.y > 90.0;
            for (inst, meta) in self
                .world
                .natural_visuals
                .iter()
                .zip(self.world.natural_visual_meta.iter())
            {
                let d2 = (meta.center - eye).length_squared();
                let max_d2 = if elevated {
                    meta.overview_cull_sq
                } else {
                    meta.cull_dist_sq
                };
                if d2 > max_d2 {
                    continue;
                }
                let mut out = *inst;
                out.cast_shadow = out.cast_shadow && d2 <= meta.shadow_dist_sq;
                snap.opaque.push(out);
            }
            for (inst, meta) in self
                .world
                .dressing
                .visuals
                .iter()
                .zip(self.world.dressing.visual_meta.iter())
            {
                let d2 = (meta.center - eye).length_squared();
                let max_d2 = if elevated {
                    meta.overview_cull_sq
                } else {
                    meta.cull_dist_sq
                };
                if d2 > max_d2 {
                    continue;
                }
                let mut out = *inst;
                out.cast_shadow = out.cast_shadow && d2 <= meta.shadow_dist_sq;
                snap.opaque.push(out);
            }
            for (inst, meta) in self
                .world
                .dressing
                .additive_visuals
                .iter()
                .zip(self.world.dressing.additive_meta.iter())
            {
                let d2 = (meta.center - eye).length_squared();
                let max_d2 = if elevated {
                    meta.overview_cull_sq
                } else {
                    meta.cull_dist_sq
                };
                if d2 <= max_d2 {
                    snap.additive.push(*inst);
                }
            }
            for light in &self.world.dressing.lights {
                let lp = Vec3::new(
                    light.pos_radius[0],
                    light.pos_radius[1],
                    light.pos_radius[2],
                );
                if (lp - eye).length_squared() > 260.0 * 260.0 {
                    continue;
                }
                push_light(
                    &mut snap.lights,
                    &mut light_scores,
                    &eye,
                    &lp,
                    light.pos_radius[3],
                    &light.color_intensity,
                    light.color_intensity[3],
                    0.95,
                );
            }
        }
        emit_blast_door_and_hangar_visuals(
            &self.world.arch,
            self.time,
            &mut snap.opaque,
            &mut snap.additive,
        );
        for light in &self.world.arch.lights {
            let lp = Vec3::new(
                light.pos_radius[0],
                light.pos_radius[1],
                light.pos_radius[2],
            );
            push_light(
                &mut snap.lights,
                &mut light_scores,
                &eye,
                &lp,
                light.pos_radius[3],
                &light.color_intensity,
                light.color_intensity[3],
                1.15,
            );
        }

        // 6. Volumetric Cloud Deck (`detail_id = 5.0` in `snapshot.additive` for alpha blending)
        let (ctint, _) = self.world.weather.cloud_tint_and_drift();
        for cloud in &self.world.clouds {
            let sc = cloud.scale.to_array();
            let col = [
                cloud.color[0] * ctint[0],
                cloud.color[1] * ctint[1],
                cloud.color[2] * ctint[2],
                cloud.color[3],
            ];
            push_inst(
                &mut snap.additive,
                MeshId::CloudPuff,
                &cloud.position,
                &cloud.rotation,
                &sc,
                &col,
                &MAT_CLOUD,
                false,
            );
        }

        // 6b. Indoor-Aware Camera-Relative Weather Particles (`detail_id = 7.0`) & Sky Lightning
        let cam_fwd = (cam.target - eye).normalize_or_zero();
        let mut lightning_bolts: Vec<RenderInstance> = Vec::new();
        if let Some(llight) = self.world.weather.emit_particles(
            &self.world.arch,
            eye,
            cam_fwd,
            self.time,
            &mut snap.additive,
            &mut lightning_bolts,
        ) {
            let lp = Vec3::new(
                llight.pos_radius[0],
                llight.pos_radius[1],
                llight.pos_radius[2],
            );
            push_light(
                &mut snap.lights,
                &mut light_scores,
                &eye,
                &lp,
                llight.pos_radius[3],
                &llight.color_intensity,
                llight.color_intensity[3],
                2.5,
            );
        }
        snap.additive.extend_from_slice(&lightning_bolts);

        // 7. Orbital Capital Cruisers, Destructible Subsystems, and Translucent Shield Domes
        for ship in &self.world.capital_ships {
            push_inst(
                &mut snap.opaque,
                MeshId::CapitalCruiserHull,
                &ship.position,
                &ship.rotation,
                &ONE3,
                &CRUISER_TINTS[ship.faction as usize],
                &MAT_CRUISER,
                false,
            );

            // Glowing hangar guidance light inside open bay
            let fc = ship.faction.color();
            let hpos = ship.hangar_center_world();
            push_light(
                &mut snap.lights,
                &mut light_scores,
                &eye,
                &hpos,
                160.0,
                &fc,
                5.5,
                1.0,
            );

            for (si, sub) in ship.subsystems.iter().enumerate() {
                let spos = ship.subsystem_world_pos(si);
                let (color, emissive) = if sub.destroyed {
                    ([0.18, 0.16, 0.16, 1.0], 0.0)
                } else {
                    let pulse = 1.0 + 0.25 * (self.time * 4.0 + si as f32).sin();
                    let hf = sub.hit_flash * 2.5;
                    (
                        [
                            lerp(fc[0], 1.0, hf),
                            lerp(fc[1], 1.0, hf),
                            lerp(fc[2], 1.0, hf),
                            1.0,
                        ],
                        1.4 * pulse + sub.hit_flash * 4.0,
                    )
                };
                let sc = sub.scale.to_array();
                let sm = [0.55, 0.34, emissive, 2.0];
                push_inst(
                    &mut snap.opaque,
                    MeshId::CapitalSubsystem,
                    &spos,
                    &ship.rotation,
                    &sc,
                    &color,
                    &sm,
                    false,
                );
                if !sub.destroyed {
                    push_light(
                        &mut snap.lights,
                        &mut light_scores,
                        &eye,
                        &spos,
                        120.0,
                        &fc,
                        4.0,
                        1.0,
                    );
                }
            }

            if ship.shield_generator_alive() && ship.shield > 0.0 {
                let alpha = 0.10 + ship.shield_flash * 0.24;
                let emissive = 1.15 + ship.shield_flash * 2.4;
                let sc = [fc[0], fc[1], fc[2], alpha];
                let sm = [0.0, 0.2, emissive, 3.0];
                push_inst(
                    &mut snap.additive,
                    MeshId::ShieldDome,
                    &ship.position,
                    &ship.rotation,
                    &[115.0, 70.0, 235.0],
                    &sc,
                    &sm,
                    false,
                );
            }

            // Distance-gated procedural interior corridors, cover, doorway beacons & subsystem cores
            emit_cruiser_interior_instances(
                ship,
                self.time,
                &eye,
                &mut snap.opaque,
                &mut snap.additive,
                &mut snap.lights,
                &mut light_scores,
            );

            // Distance-gated 10-turret hull-mounted exterior auto-turret defense network (PRD 037)
            emit_cruiser_turret_instances(
                ship,
                self.time,
                &eye,
                &mut snap.opaque,
                &mut snap.additive,
                &mut snap.lights,
                &mut light_scores,
            );

            // Dynamic aft engine ion plumes & damaged shutter caps when Engines destroyed (PRD 041)
            emit_cruiser_engine_plumes(
                ship,
                self.time,
                &eye,
                &mut snap.opaque,
                &mut snap.additive,
                &mut snap.lights,
                &mut light_scores,
            );
        }

        // 8. Orbiting Asteroids
        for rock in &self.world.asteroids {
            let sc = rock.scale.to_array();
            push_inst(
                &mut snap.opaque,
                MeshId::Asteroid,
                &rock.position,
                &rock.rotation,
                &sc,
                &rock.color,
                &MAT_ROCK,
                false,
            );
        }

        // 9. Hover Tanks (chassis_faction tint + articulated turret yaw/pitch + recoil + muzzle flash + repulsor glow)
        for tank in &self.world.hover_tanks {
            if !tank.alive {
                continue;
            }
            if tank.pilot == PilotKind::Player && self.first_person && cam_override.is_none() {
                continue;
            }
            emit_hover_tank_instances(
                tank,
                self.time,
                &eye,
                &mut snap.opaque,
                &mut snap.additive,
                &mut snap.lights,
                &mut light_scores,
            );
        }

        // 10. Starfighters + Shimmering Throttle/Boost Exhausts + VTOL Hover Bob + Wingtip Flashes
        for ship in &self.world.starfighters {
            if !ship.alive {
                continue;
            }
            if ship.pilot == PilotKind::Player && self.first_person && cam_override.is_none() {
                continue;
            }
            let hover_bob = if ship.pilot != PilotKind::Parked
                && ship.speed < 35.0
                && (ship.position.y < 320.0 || ship.position.y > 3200.0)
            {
                (self.time * 3.0 + ship.id as f32).sin() * 0.18
            } else {
                0.0
            };
            let render_pos = ship.position + Vec3::new(0.0, hover_bob, 0.0);
            let fspec = vehicle_specs::fighter_class_spec(ship.class);
            let col = apply_hit_flash(SHIP_TINTS[ship.chassis_faction as usize], ship.hit_flash);
            push_inst(
                &mut snap.opaque,
                ship.mesh_id(),
                &render_pos,
                &ship.rotation,
                &fspec.hull_scale,
                &col,
                &MAT_SHIP,
                ship.position.y < 850.0,
            );
            if eye.distance_squared(render_pos) < 420.0 * 420.0 {
                vehicle_specs::emit_fighter_class_attachments(
                    ship,
                    render_pos,
                    self.time,
                    &mut snap.opaque,
                    &mut snap.additive,
                );
            }

            // Shimmering throttle/boost engine plumes & wingtip muzzle flashes
            if ship.pilot != PilotKind::Parked {
                let fwd = ship.rotation.forward();
                let right = ship.rotation.right();
                let up = ship.rotation.up();
                let (plume_w, plume_len, emissive) =
                    vehicle_specs::fighter_plume_params(ship, self.time);
                let glow_color = if ship.faction == Faction::Vanguard {
                    [0.24, 0.84, 1.0, 0.88]
                } else {
                    [1.0, 0.34, 0.16, 0.88]
                };
                let emat = [0.0, 1.0, emissive, 3.0];
                let escale = [plume_w, plume_w, plume_len];
                for &side in &[-1.42f32 * fspec.hull_scale[0], 1.42 * fspec.hull_scale[0]] {
                    let epos = render_pos - fwd * (6.9 * fspec.hull_scale[2] + plume_len * 2.8)
                        + right * side
                        - up * 0.12;
                    push_inst(
                        &mut snap.additive,
                        MeshId::BlasterBolt,
                        &epos,
                        &ship.rotation,
                        &escale,
                        &glow_color,
                        &emat,
                        false,
                    );
                }
                if ship.muzzle_flash_timer > 0.0 {
                    let ff = clamp(ship.muzzle_flash_timer / 0.055, 0.0, 1.0);
                    let fs = 0.65 + 0.35 * ff;
                    let fscale = [0.34 * fs, 0.34 * fs, 0.92 * fs];
                    let fmat = [0.0, 1.0, 4.4 * ff, 3.0];
                    let (wx, wy, wz) = if ship.chassis_faction == Faction::Vanguard {
                        (
                            5.46f32 * fspec.hull_scale[0],
                            1.48f32 * fspec.hull_scale[1],
                            2.42f32 * fspec.hull_scale[2],
                        )
                    } else {
                        (
                            3.72 * fspec.hull_scale[0],
                            2.24 * fspec.hull_scale[1],
                            6.10 * fspec.hull_scale[2],
                        )
                    };
                    for &sx in &[-wx, wx] {
                        for &sy in &[-wy, wy] {
                            let fpos = render_pos + right * sx + up * sy + fwd * wz;
                            push_inst(
                                &mut snap.additive,
                                MeshId::ExplosionSphere,
                                &fpos,
                                &ship.rotation,
                                &fscale,
                                &glow_color,
                                &fmat,
                                false,
                            );
                        }
                    }
                }
                if ship.pilot == PilotKind::Player {
                    let lp = render_pos - fwd * 12.0;
                    push_light(
                        &mut snap.lights,
                        &mut light_scores,
                        &eye,
                        &lp,
                        18.0,
                        &glow_color,
                        if ship.boosting { 1.8 } else { 1.0 },
                        1.0,
                    );
                }
            }
        }

        // 11. Articulated Infantry Troopers (full procedural rig + muzzle flashes + jetpack plumes)
        for t in &self.world.troopers {
            if !t.alive || t.in_vehicle() {
                continue;
            }
            let scoped_hide_self = t.class == InfantryClass::Marksman && self.ads_factor > 0.55;
            if t.is_player && (self.first_person || scoped_hide_self) && cam_override.is_none() {
                continue;
            }
            emit_trooper_instances(t, self.time, &mut snap.opaque, &mut snap.additive);
        }

        // 11b. Remote Human Multiplayer Troopers, Starfighters & Hover Tanks (PRD 048)
        self.mp.emit_remote_instances(
            self.time,
            &eye,
            &mut snap.opaque,
            &mut snap.additive,
            &mut snap.lights,
            &mut light_scores,
        );

        // 12. Active Glowing Blaster Bolts, Turbolasers, Plasma Mortars, Torpedoes & Missiles
        for proj in &self.world.projectiles {
            let rot = Quat::looking_to(proj.velocity.normalize_or_zero(), Vec3::Y);
            let is_mortar = proj.is_arc_mortar();
            let is_torp = proj.kind == ProjectileKind::ProtonTorpedo;
            let (emissive, radius) = match proj.kind {
                ProjectileKind::Turbolaser => (5.0, 85.0),
                ProjectileKind::ProtonTorpedo => (4.4, 42.0),
                ProjectileKind::FighterLaser => (4.6, 18.0),
                ProjectileKind::Missile | ProjectileKind::TankShell => (4.6, 32.0),
                ProjectileKind::WeaponShot { tier, .. } if is_mortar || tier >= 2 => (5.2, 24.0),
                _ => (4.2, 18.0),
            };
            let mesh = if is_mortar {
                MeshId::ExplosionSphere
            } else {
                MeshId::BlasterBolt
            };
            let sc = proj.scale.to_array();
            let pm = [0.0, 1.0, emissive, 3.0];
            push_inst(
                &mut snap.additive,
                mesh,
                &proj.position,
                &rot,
                &sc,
                &proj.color,
                &pm,
                false,
            );
            if is_torp {
                // Crisp cyan arming halo around glowing amber Proton Torpedo core
                let hmat = [0.0, 1.0, 2.8, 3.0];
                push_inst(
                    &mut snap.additive,
                    MeshId::ExplosionSphere,
                    &proj.position,
                    &rot,
                    &[1.25, 1.25, 1.25],
                    &[0.24, 0.88, 1.0, 0.48],
                    &hmat,
                    false,
                );
            }
            push_light(
                &mut snap.lights,
                &mut light_scores,
                &eye,
                &proj.position,
                radius,
                &proj.color,
                3.2,
                1.0,
            );
        }

        // 13. Expanding HDR Explosions
        for exp in &self.world.explosions {
            let t = clamp(exp.age / exp.duration.max(0.01), 0.0, 1.0);
            let scale = exp.max_radius * (0.28 + 0.72 * t.sqrt());
            let fade = (1.0 - t) * (1.0 - t);
            let sc = [scale; 3];
            let ec = [exp.color[0], exp.color[1], exp.color[2], fade];
            let em = [0.0, 1.0, 4.8 * fade, 3.0];
            push_inst(
                &mut snap.additive,
                MeshId::ExplosionSphere,
                &exp.position,
                &Quat::IDENTITY,
                &sc,
                &ec,
                &em,
                false,
            );
            push_light(
                &mut snap.lights,
                &mut light_scores,
                &eye,
                &exp.position,
                exp.max_radius * 4.5,
                &exp.color,
                exp.light_intensity * fade,
                0.25,
            );
        }

        // 13b. Deployable Team Dome Shields (PRD 039, zero new shaders)
        shields::emit_dome_shield_instances(
            &self.world.dome_shields,
            self.time,
            &mut snap.opaque,
            &mut snap.additive,
        );

        // 14. Build Full HudState with normalized [0..1] world-to-screen projections & heading-rotated radar
        let view = Mat4::look_at_rh(snap.camera_eye, snap.camera_target, snap.camera_up);
        let proj = Mat4::perspective_rev_z(deg_to_rad(snap.camera_fov_deg), aspect, 0.25, 45_000.0);
        let view_proj = proj * view;

        self.populate_hud(&mut snap, &view_proj, telemetry);
        snap
    }

    fn player_camera_mode(&self) -> u8 {
        if self.game_phase == GamePhase::Respawn {
            return 3;
        }
        let p = self.world.player();
        if p.in_ship_id.is_some() {
            1
        } else if p.in_tank_id.is_some() {
            2
        } else {
            0
        }
    }

    fn player_camera_anchor(&self) -> (Vec3, f32, f32) {
        let p = self.world.player();
        if let Some(ship_id) = p.in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            (ship.position, ship.yaw, ship.pitch)
        } else if let Some(tank_id) = p.in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            (tank.position, tank.turret_yaw, tank.turret_pitch)
        } else {
            (p.position, p.yaw, p.pitch)
        }
    }

    #[inline(never)]
    fn update_camera_spring(&mut self, dt: f32) {
        self.cam_rig.landing_dip = damp(self.cam_rig.landing_dip, 0.0, 11.0, dt);
        self.cam_rig.recoil_pitch = damp(self.cam_rig.recoil_pitch, 0.0, 12.0, dt);

        if matches!(self.game_phase, GamePhase::Title | GamePhase::Lobby) {
            self.cam_rig.initialized = false;
            return;
        }

        let cam_mode = self.player_camera_mode();
        let mode_changed = !self.cam_rig.initialized
            || self.cam_rig.cam_mode != cam_mode
            || self.cam_rig.was_first_person != self.first_person;

        let (anchor_pos, anchor_yaw, anchor_pitch) = self.player_camera_anchor();

        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            let want_bank = ship.visual_bank * 0.22;
            self.cam_rig.chase_bank = if mode_changed {
                want_bank
            } else {
                damp(self.cam_rig.chase_bank, want_bank, 9.0, dt)
            };
        }

        let want = self.compute_instant_camera();
        if mode_changed
            || (cam_mode == 3 && self.cam_rig.eye.distance_squared(want.eye) > 810_000.0)
        {
            self.cam_rig.eye = want.eye;
            self.cam_rig.target = want.target;
            self.cam_rig.up = want.up;
            self.cam_rig.fov_deg = want.fov_deg;
        } else if cam_mode == 3 {
            self.cam_rig.eye = damp_vec3(self.cam_rig.eye, want.eye, 5.5, dt);
            if want.eye.y < 1000.0 {
                let min_y = self
                    .world
                    .map
                    .terrain_height(self.cam_rig.eye.x, self.cam_rig.eye.z)
                    + 28.0;
                if self.cam_rig.eye.y < min_y {
                    self.cam_rig.eye.y = min_y;
                }
            }
            self.cam_rig.target = damp_vec3(self.cam_rig.target, want.target, 6.5, dt);
            self.cam_rig.up = Vec3::Y;
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, 8.0, dt);
        } else if cam_mode == 1 {
            let eye_rate = if self.first_person { 40.0 } else { 14.0 };
            self.cam_rig.eye = damp_vec3(self.cam_rig.eye, want.eye, eye_rate, dt);
            if !self.first_person
                && let Some(ship_id) = self.world.player().in_ship_id
                && let Some(ship) = self.world.fighter_by_id(ship_id)
            {
                let pivot = ship.position + Vec3::Y * 1.5;
                let frac = self.world.raycast_camera_fraction(pivot, self.cam_rig.eye);
                if frac < 0.999 {
                    self.cam_rig.eye = pivot.lerp(self.cam_rig.eye, frac);
                }
                if self.cam_rig.eye.y < 1400.0 {
                    let min_y = self.world.terrain.height(
                        &self.world.map,
                        self.cam_rig.eye.x,
                        self.cam_rig.eye.z,
                    ) + 2.2;
                    if self.cam_rig.eye.y < min_y {
                        self.cam_rig.eye.y = min_y;
                    }
                }
            }
            self.cam_rig.target = damp_vec3(self.cam_rig.target, want.target, 20.0, dt);
            self.cam_rig.up = damp_vec3(self.cam_rig.up, want.up, 10.0, dt).normalize_or_zero();
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, 8.0, dt);
        } else if cam_mode == 2 {
            let eye_rate = if self.first_person { 42.0 } else { 16.0 };
            self.cam_rig.eye = damp_vec3(self.cam_rig.eye, want.eye, eye_rate, dt);
            if !self.first_person
                && let Some(tank_id) = self.world.player().in_tank_id
                && let Some(tank) = self.world.tank_by_id(tank_id)
            {
                let pivot = tank.position + Vec3::new(0.0, 2.85, 0.0);
                let frac = self.world.raycast_camera_fraction(pivot, self.cam_rig.eye);
                if frac < 0.999 {
                    self.cam_rig.eye = pivot.lerp(self.cam_rig.eye, frac);
                }
            }
            let min_y =
                self.world
                    .terrain
                    .height(&self.world.map, self.cam_rig.eye.x, self.cam_rig.eye.z)
                    + 1.25;
            if self.cam_rig.eye.y < min_y {
                self.cam_rig.eye.y = min_y;
            }
            self.cam_rig.target = want.target;
            self.cam_rig.up = Vec3::Y;
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, 9.0, dt);
        } else {
            let p = self.world.player();
            let scoped_eye = p.class == InfantryClass::Marksman && self.ads_factor > 0.45;
            let pivot = p.eye_pos() + p.right_horizontal() * 0.22;
            let pulling_in = !self.first_person
                && !scoped_eye
                && want.eye.distance_squared(pivot) < self.cam_rig.eye.distance_squared(pivot);
            let (xz_r, y_r) = if self.first_person || scoped_eye {
                (45.0, 36.0)
            } else if pulling_in {
                (42.0, 32.0)
            } else {
                (16.0, 12.0)
            };
            self.cam_rig.eye.x = damp(self.cam_rig.eye.x, want.eye.x, xz_r, dt);
            self.cam_rig.eye.z = damp(self.cam_rig.eye.z, want.eye.z, xz_r, dt);
            self.cam_rig.eye.y = damp(self.cam_rig.eye.y, want.eye.y, y_r, dt);
            if !self.first_person && !scoped_eye {
                let frac = self.world.raycast_camera_fraction(pivot, self.cam_rig.eye);
                if frac < 0.999 {
                    self.cam_rig.eye = pivot.lerp(self.cam_rig.eye, frac);
                }
            }
            if p.on_cruiser_hangar.is_none() {
                let min_y = self.world.terrain.height(
                    &self.world.map,
                    self.cam_rig.eye.x,
                    self.cam_rig.eye.z,
                ) + 0.65;
                if self.cam_rig.eye.y < min_y {
                    self.cam_rig.eye.y = min_y;
                }
            }
            self.cam_rig.target = want.target;
            self.cam_rig.up = Vec3::Y;
            let fov_rate = if p.class == InfantryClass::Marksman {
                12.0
            } else {
                10.0
            };
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, fov_rate, dt);
        }

        self.cam_rig.initialized = true;
        self.cam_rig.cam_mode = cam_mode;
        self.cam_rig.was_first_person = self.first_person;
        self.cam_rig.last_anchor_pos = anchor_pos;
        self.cam_rig.last_anchor_yaw = anchor_yaw;
        self.cam_rig.last_anchor_pitch = anchor_pitch;
    }

    #[inline(never)]
    fn compute_instant_camera(&self) -> CameraOverride {
        if matches!(self.game_phase, GamePhase::Title | GamePhase::Lobby) {
            let hero = self.world.map.hero_focus_xz;
            if self.world.arch.is_indoor_base {
                // Orbit smoothly inside the generated layout's largest non-hangar hero chamber
                // (never blindly `(0, 0)` since RingComplex has a solid void at the center!).
                let floor_y = self
                    .world
                    .arch
                    .ground_floor_y(hero.x, hero.y)
                    .unwrap_or(crate::world::floorplan::BASE_FLOOR_Y);
                let target = Vec3::new(hero.x, floor_y + 2.4, hero.y);
                let a = self.time * 0.24 - 0.6;
                let desired = Vec3::new(
                    hero.x + a.cos() * 8.4,
                    floor_y + 5.4 + (self.time * 0.45).sin() * 0.8,
                    hero.y + a.sin() * 8.4,
                );
                let frac = self.world.raycast_camera_fraction(target, desired);
                let eye = target.lerp(desired, frac);
                return CameraOverride {
                    eye,
                    target,
                    up: Vec3::Y,
                    fov_deg: 72.0,
                    reentry_intensity: 0.0,
                    speed_factor: 0.0,
                    damage_flash: 0.0,
                };
            }
            let focus_y = self.world.map.terrain_height(hero.x, hero.y);
            let a = self.time * 0.14 - 2.25 + self.world.map.axis_yaw;
            let orbit_r = 185.0 * self.world.map.map_size.outdoor_scale().clamp(0.75, 1.35);
            let ex = hero.x + a.cos() * orbit_r;
            let ez = hero.y + a.sin() * orbit_r;
            let ground_clear = self.world.map.terrain_height(ex, ez) + 46.0;
            let ey = (focus_y + 72.0 + (self.time * 0.3).sin() * 10.0).max(ground_clear);
            return CameraOverride {
                eye: Vec3::new(ex, ey, ez),
                target: Vec3::new(hero.x, focus_y + 28.0, hero.y),
                up: Vec3::Y,
                fov_deg: 68.0,
                reentry_intensity: 0.0,
                speed_factor: 0.0,
                damage_flash: 0.0,
            };
        }

        // Cinematic Live Respawn Preview Camera orbiting the selected spawn CP or friendly Flagship
        if self.game_phase == GamePhase::Respawn {
            let a = self.time * 0.22;
            let fi = crate::world::flagship_index(self.world.player().faction);
            if self.selected_spawn_cp == ORBITAL_SPAWN_ID
                && let Some(ship) = self.world.capital_ships.get(fi)
            {
                let c = ship.position;
                return CameraOverride {
                    eye: Vec3::new(
                        c.x + a.cos() * 230.0,
                        c.y + 72.0 + (self.time * 0.35).sin() * 14.0,
                        c.z + a.sin() * 230.0,
                    ),
                    target: c + Vec3::new(0.0, 6.0, 0.0),
                    up: Vec3::Y,
                    fov_deg: 64.0,
                    reentry_intensity: 0.0,
                    speed_factor: 0.0,
                    damage_flash: 0.0,
                };
            }
            let cp = self
                .world
                .command_posts
                .get(self.selected_spawn_cp)
                .or_else(|| self.world.command_posts.first())
                .map_or(Vec3::ZERO, |c| c.position);
            if self.world.arch.is_indoor_base {
                let ex = cp.x + a.cos() * 7.2;
                let ez = cp.z + a.sin() * 7.2;
                let ey = cp.y + 4.8 + (self.time * 0.35).sin() * 0.6;
                return CameraOverride {
                    eye: Vec3::new(ex, ey, ez),
                    target: cp + Vec3::new(0.0, 1.8, 0.0),
                    up: Vec3::Y,
                    fov_deg: 68.0,
                    reentry_intensity: 0.0,
                    speed_factor: 0.0,
                    damage_flash: 0.0,
                };
            }
            let ex = cp.x + a.cos() * 135.0;
            let ez = cp.z + a.sin() * 135.0;
            let clear_y = self.world.map.terrain_height(ex, ez) + 38.0;
            let ey = (cp.y + 68.0 + (self.time * 0.35).sin() * 8.0).max(clear_y);
            return CameraOverride {
                eye: Vec3::new(ex, ey, ez),
                target: cp + Vec3::new(0.0, 14.0, 0.0),
                up: Vec3::Y,
                fov_deg: 64.0,
                reentry_intensity: 0.0,
                speed_factor: 0.0,
                damage_flash: 0.0,
            };
        }

        // Piloting a starfighter
        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            let fwd = ship.rotation.forward();
            let speed_factor = clamp((ship.speed - 140.0) / 240.0, 0.0, 1.0);
            let (eye, target, up) = if self.first_person {
                let e = ship.position + fwd * 2.2 + ship.rotation.up() * 1.15;
                (e, e + fwd * 200.0, ship.rotation.up())
            } else {
                let bank_follow = if self.cam_rig.initialized {
                    self.cam_rig.chase_bank
                } else {
                    ship.visual_bank * 0.22
                };
                let pivot = ship.position + Vec3::Y * 1.5;
                let mut e = ship.position - fwd * (20.5 + speed_factor * 6.0) + Vec3::Y * 5.6
                    - ship.rotation.right() * (ship.visual_bank * 2.2);
                let frac = self.world.raycast_camera_fraction(pivot, e);
                if frac < 0.999 {
                    e = pivot.lerp(e, frac);
                }
                if e.y < 1400.0 {
                    e.y =
                        e.y.max(self.world.terrain.height(&self.world.map, e.x, e.z) + 2.4);
                }
                (
                    e,
                    ship.position + fwd * 120.0,
                    Quat::from_euler_yxz(ship.yaw, ship.pitch * 0.4, bank_follow).up(),
                )
            };
            return CameraOverride {
                eye,
                target,
                up,
                fov_deg: 66.0 + speed_factor * 12.0,
                reentry_intensity: ship.reentry_intensity,
                speed_factor,
                damage_flash: self.damage_flash,
            };
        }

        // Driving a Hover Tank (3P over-turret chase camera or V -> 1P gunner sight)
        if let Some(tank_id) = self.world.player().in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            let aim_pitch = clamp(tank.turret_pitch + self.cam_rig.recoil_pitch, -0.24, 0.50);
            let trot = Quat::from_euler_yxz(tank.turret_yaw, aim_pitch, 0.0);
            let aim = trot.forward();
            let right = trot.right();
            let spd = tank.velocity.xz().length();
            let speed_factor = clamp((spd - 16.0) / 26.0, 0.0, 1.0);
            let recoil_back = clamp(tank.recoil_timer / 0.24, 0.0, 1.0) * 0.65;
            let (eye, target, fov_deg) = if self.first_person {
                let e =
                    tank.position + Vec3::new(0.0, 2.85, 0.0) + aim * (2.2 - recoil_back * 0.35);
                (e, e + aim * 160.0, 58.0 + speed_factor * 4.0)
            } else {
                let pivot = tank.position + Vec3::new(0.0, 2.85, 0.0);
                let mut e = tank.position + Vec3::new(0.0, 5.55, 0.0)
                    - aim * (12.2 + speed_factor * 1.8 + recoil_back)
                    + right * 0.70;
                let frac = self.world.raycast_camera_fraction(pivot, e);
                if frac < 0.999 {
                    e = pivot.lerp(e, frac);
                }
                e.y =
                    e.y.max(self.world.terrain.height(&self.world.map, e.x, e.z) + 1.45);
                (
                    e,
                    tank.position + Vec3::new(0.0, 2.75, 0.0) + aim * 140.0,
                    66.0 + speed_factor * 6.5 + if tank.boosting { 3.5 } else { 0.0 },
                )
            };
            return CameraOverride {
                eye,
                target,
                up: Vec3::Y,
                fov_deg,
                reentry_intensity: 0.0,
                speed_factor: speed_factor * 0.45,
                damage_flash: self.damage_flash,
            };
        }

        // On foot (infantry 1st/3rd person + Marksman optical eye-height transition)
        let p = self.world.player();
        let aim_pitch = clamp(p.pitch + self.cam_rig.recoil_pitch, -1.32, 1.32);
        let aim = Quat::from_euler_yxz(p.yaw, aim_pitch, 0.0).forward();
        let right = p.right_horizontal();
        let is_marksman = p.class == InfantryClass::Marksman;
        let ads_fov = if is_marksman { 24.0 } else { 48.0 };
        let move_fov = if p.sprinting {
            70.5
        } else if p.dodge_timer > 0.0 {
            69.0
        } else {
            65.0
        };
        let scope_cam_t = if is_marksman {
            smoothstep(0.42, 0.78, self.ads_factor)
        } else {
            0.0
        };
        let horiz_speed = Vec2::new(p.velocity.x, p.velocity.z).length();
        let (bob_x, bob_y) = if p.grounded && horiz_speed > 0.5 && p.dodge_timer <= 0.0 {
            let bob_damp = if is_marksman { 0.95 } else { 0.85 };
            let amp = clamp(horiz_speed / 12.0, 0.0, 1.35) * (1.0 - self.ads_factor * bob_damp);
            (
                p.walk_phase.cos() * 0.02 * amp,
                (p.walk_phase * 2.0).sin().abs() * 0.035 * amp,
            )
        } else {
            (0.0, 0.0)
        };
        let dip = self.cam_rig.landing_dip;
        let eye_1p =
            p.eye_pos() + right * (bob_x * (1.0 - scope_cam_t)) + Vec3::new(0.0, bob_y - dip, 0.0);
        let target_1p = eye_1p + aim * 240.0;
        let (eye, target) = if self.first_person {
            (eye_1p, target_1p)
        } else {
            let pivot = p.eye_pos() + right * 0.22;
            let mut e = p.position + Vec3::new(0.0, 2.05 + bob_y - dip, 0.0)
                - aim * lerp(4.2 + self.cam_zoom_offset, 2.7, self.ads_factor)
                + right * (lerp(1.15, 0.85, self.ads_factor) + bob_x);
            let frac = self.world.raycast_camera_fraction(pivot, e);
            if frac < 0.999 {
                e = pivot.lerp(e, frac);
            }
            if p.on_cruiser_hangar.is_none() {
                e.y =
                    e.y.max(self.world.terrain.height(&self.world.map, e.x, e.z) + 0.65);
            }
            let target_3p = p.eye_pos() + aim * 90.0;
            if scope_cam_t > 0.001 {
                (
                    e.lerp(eye_1p, scope_cam_t),
                    target_3p.lerp(target_1p, scope_cam_t),
                )
            } else {
                (e, target_3p)
            }
        };
        CameraOverride {
            eye,
            target,
            up: Vec3::Y,
            fov_deg: lerp(move_fov, ads_fov, self.ads_factor),
            reentry_intensity: 0.0,
            speed_factor: 0.0,
            damage_flash: self.damage_flash,
        }
    }

    fn compute_active_camera(&self) -> CameraOverride {
        let mut inst = self.compute_instant_camera();
        if matches!(self.game_phase, GamePhase::Title | GamePhase::Lobby)
            || !self.cam_rig.initialized
        {
            return inst;
        }
        let cam_mode = self.player_camera_mode();
        if self.cam_rig.cam_mode != cam_mode {
            return inst;
        }
        if cam_mode == 3 {
            if self.cam_rig.eye.distance_squared(inst.eye) < 810_000.0 {
                inst.eye = self.cam_rig.eye;
                inst.target = self.cam_rig.target;
                inst.up = self.cam_rig.up;
                inst.fov_deg = self.cam_rig.fov_deg;
            }
            return inst;
        }
        if self.cam_rig.was_first_person != self.first_person {
            return inst;
        }
        let (anchor_pos, anchor_yaw, anchor_pitch) = self.player_camera_anchor();
        if anchor_pos.distance_squared(self.cam_rig.last_anchor_pos) < 1e-4
            && (anchor_yaw - self.cam_rig.last_anchor_yaw).abs() < 1e-4
            && (anchor_pitch - self.cam_rig.last_anchor_pitch).abs() < 1e-4
        {
            inst.eye = self.cam_rig.eye;
            inst.target = self.cam_rig.target;
            inst.up = self.cam_rig.up;
            inst.fov_deg = self.cam_rig.fov_deg;
        }
        inst
    }

    fn populate_hud(
        &self,
        snap: &mut SceneSnapshot,
        view_proj: &Mat4,
        telemetry: &TelemetrySnapshot,
    ) {
        let cam_eye = snap.camera_eye;
        let cam_target = snap.camera_target;
        let cam_up_hint = snap.camera_up;
        let reentry_intensity = snap.reentry_intensity;

        let cam_fwd = (cam_target - cam_eye).normalize_or_zero();
        let mut cam_right = cam_fwd.cross(cam_up_hint);
        if cam_right.length_squared() < 1e-6 {
            let alt_up = if cam_fwd.y.abs() > 0.9 {
                Vec3::X
            } else {
                Vec3::Y
            };
            cam_right = cam_fwd.cross(alt_up);
        }
        cam_right = cam_right.normalize_or_zero();

        let mut fwd_xz = Vec3::new(cam_fwd.x, 0.0, cam_fwd.z).normalize_or_zero();
        if fwd_xz.length_squared() < 1e-4 {
            fwd_xz = Vec3::NEG_Z;
        }
        // Right-handed: fwd x UP = (-fwd.z, 0, fwd.x)
        let right_xz = Vec3::new(-fwd_xz.z, 0.0, fwd_xz.x);

        let hud = &mut snap.hud;
        hud.vanguard_tickets = self.vanguard_tickets;
        hud.dominion_tickets = self.dominion_tickets;
        hud.max_tickets = self.starting_tickets;
        hud.player_faction = self.world.player().faction;
        hud.game_phase = self.game_phase;
        hud.first_person = self.first_person;
        hud.hit_marker = self.hit_marker;
        hud.kill_marker = self.kill_marker;
        hud.kill_feed = self.kill_feed.clone();
        hud.selected_spawn_cp = self.selected_spawn_cp;
        hud.player_kills = self.player_kills;
        hud.player_captures = self.player_captures;
        hud.player_subsystems_destroyed = self.player_subsystems_destroyed;
        hud.player_score = self.player_score;
        hud.unlocked_jet = self.unlocked_jet;
        hud.unlocked_infiltrator = self.unlocked_infiltrator;
        hud.interact_prompt = self.interact_prompt.clone();
        hud.show_telemetry = self.show_telemetry;
        hud.haptics_enabled = self.haptics_enabled;
        hud.death_info = self.death_info;
        hud.telemetry_snapshot = *telemetry;
        hud.camera_yaw_rad = fwd_xz.x.atan2(-fwd_xz.z);
        hud.fire_bloom = self.fire_bloom;
        hud.cursor_locked = self.cursor_locked;
        hud.gamepad_connected = self.gamepad_connected;
        hud.using_gamepad = self.using_gamepad;
        hud.using_touch = self.using_touch;
        hud.has_hardware_keyboard = self.has_hardware_keyboard;
        hud.score_popups = self.score_popups.clone();
        hud.map_seed = self.world.map.seed;
        hud.sector_code = self.world.map.sector_code;
        hud.sector_num = self.world.map.sector_num;
        hud.biome_label = self.world.map.biome.label();
        hud.archetype_label = if self.world.arch.is_indoor_base {
            "INDOOR BASE"
        } else {
            self.world.map.archetype.label()
        };
        hud.layout_label = if self.world.arch.is_indoor_base {
            self.world.map.indoor_layout.label()
        } else {
            ""
        };
        hud.weather_label = self.world.weather.kind.label();
        hud.density_label = self.world.map.building_density.label();
        hud.map_size_label = self.world.map.map_size.label();

        // Interactive Tactical Map state (populated during Respawn OR live Playing expanded map)
        let expanded_live = self.game_phase == GamePhase::Playing && self.map_expanded;
        hud.map_expanded = expanded_live;
        let ext = self.respawn_map_extent();
        hud.map_extent = ext;
        hud.respawn_dots.clear();
        hud.respawn_floorplan.clear();
        hud.map_buildings.clear();
        hud.hangar_mouths = [None, None];
        hud.is_indoor_base = self.world.arch.is_indoor_base;
        hud.hovered_spawn_id = None;
        hud.hovered_menu_btn = if matches!(
            self.game_phase,
            GamePhase::Title
                | GamePhase::Paused
                | GamePhase::Respawn
                | GamePhase::Victory
                | GamePhase::Defeat
        ) {
            self.hovered_menu_btn
        } else {
            None
        };
        hud.controls = self.controls;
        hud.controls.set_look_sensitivity(self.look_sensitivity);
        hud.controls.invert_y = self.invert_flight_pitch || self.controls.invert_y;
        hud.controls_open =
            self.controls_open && matches!(self.game_phase, GamePhase::Title | GamePhase::Paused);
        hud.controls_tab = self.controls_tab;
        hud.controls_selected_row = self.controls_selected_row;
        hud.controls_listening = self.controls_listening.map(|a| a as u8);
        hud.controls_hovered = self.controls_hovered;
        hud.controls_notice = if self.controls_notice_timer > 0.0 {
            self.controls_notice
        } else {
            ""
        };
        hud.orbital_spawn_available = false;
        hud.respawn_cp_count = self.world.command_posts.len().min(MAX_CPS);
        hud.respawn_corridor_count = self.world.map.corridor_count.min(MAX_CORRIDORS);
        if self.game_phase == GamePhase::Respawn || expanded_live {
            hud.respawn_cp_map_pos = self.compute_respawn_cp_map_pos();
            if !self.world.arch.floorplan_rects.is_empty() {
                for r in &self.world.arch.floorplan_rects {
                    let p0 = Self::project_world_to_map(r.min_x, r.min_z, ext);
                    let p1 = Self::project_world_to_map(r.max_x, r.max_z, ext);
                    hud.respawn_floorplan.push(FloorplanRect {
                        min_x: p0.x,
                        min_z: p0.y,
                        max_x: p1.x,
                        max_z: p1.y,
                        kind: r.kind,
                    });
                }
            }
            if self.world.arch.is_indoor_base {
                for (slot, bay_opt) in hud
                    .hangar_mouths
                    .iter_mut()
                    .zip(self.world.arch.hangar_bays.iter())
                {
                    if let Some(bay) = bay_opt {
                        let mc = bay.mouth_center;
                        let hw = bay.mouth_half_w;
                        *slot = Some((
                            Self::project_world_to_map(mc.x - hw, mc.z, ext),
                            Self::project_world_to_map(mc.x + hw, mc.z, ext),
                            bay.faction,
                        ));
                    }
                }
            } else {
                for b in &self.world.arch.buildings {
                    if b.is_compound {
                        continue;
                    }
                    let p0 =
                        Self::project_world_to_map(b.world_aabb.min.x, b.world_aabb.min.z, ext);
                    let p1 =
                        Self::project_world_to_map(b.world_aabb.max.x, b.world_aabb.max.z, ext);
                    hud.map_buildings.push(FloorplanRect {
                        min_x: p0.x,
                        min_z: p0.y,
                        max_x: p1.x,
                        max_z: p1.y,
                        kind: 5,
                    });
                }
            }
            for (slot, corr) in hud
                .respawn_corridors
                .iter_mut()
                .zip(self.world.map.corridors().iter())
            {
                *slot = (
                    Self::project_world_to_map(corr.a.x, corr.a.y, ext),
                    Self::project_world_to_map(corr.b.x, corr.b.y, ext),
                );
            }
            for pad in &self.world.landing_pads {
                let owner = self
                    .world
                    .command_posts
                    .get(pad.spec.owner_cp)
                    .map_or(Faction::Neutral, |cp| cp.owner);
                hud.respawn_dots.push(RespawnMapDot {
                    map_pos: Self::project_world_to_map(pad.position.x, pad.position.z, ext),
                    faction: owner,
                    kind: RadarBlipKind::Starfighter,
                });
            }
            for t in &self.world.troopers {
                if t.alive
                    && !t.in_vehicle()
                    && !(expanded_live && t.is_player)
                    && t.position.y < 1200.0
                    && (t.faction == self.world.player().faction || !t.is_cloaked())
                {
                    hud.respawn_dots.push(RespawnMapDot {
                        map_pos: Self::project_world_to_map(t.position.x, t.position.z, ext),
                        faction: t.faction,
                        kind: RadarBlipKind::Infantry,
                    });
                }
            }
            for tank in &self.world.hover_tanks {
                if tank.alive {
                    hud.respawn_dots.push(RespawnMapDot {
                        map_pos: Self::project_world_to_map(tank.position.x, tank.position.z, ext),
                        faction: tank.faction,
                        kind: RadarBlipKind::HoverTank,
                    });
                }
            }
            if expanded_live {
                let sf_lim = ext * 1.1;
                for f in &self.world.starfighters {
                    if f.alive
                        && f.pilot != PilotKind::Player
                        && f.position.y < 1400.0
                        && (!self.world.arch.is_indoor_base
                            || (f.position.x.abs() <= sf_lim && f.position.z.abs() <= sf_lim))
                    {
                        hud.respawn_dots.push(RespawnMapDot {
                            map_pos: Self::project_world_to_map(f.position.x, f.position.z, ext),
                            faction: f.faction,
                            kind: RadarBlipKind::Starfighter,
                        });
                    }
                }
            } else {
                hud.hovered_spawn_id = self.hovered_spawn_id;
                hud.orbital_spawn_available = self.orbital_spawn_available();
            }
        }

        // Command Post markers (normalized [0..1] top-left screen coords) & ticket bleed flags
        hud.command_posts.clear();
        let mut van_posts = 0usize;
        let mut dom_posts = 0usize;
        for cp in &self.world.command_posts {
            match cp.owner {
                Faction::Vanguard => van_posts += 1,
                Faction::Dominion => dom_posts += 1,
                Faction::Neutral => {}
            }
            let screen_pos =
                world_to_screen(view_proj, cp.position + Vec3::new(0.0, 16.0, 0.0), 1.0, 1.0);
            hud.command_posts.push(CommandPostHud {
                id: cp.spec.id,
                name: cp.spec.name,
                world_pos: cp.position,
                screen_pos,
                owner: cp.owner,
                capture_progress: cp.capture_progress,
                contested: cp.contested,
            });
        }
        let van_bridge_down = self
            .world
            .capital_ships
            .first()
            .is_some_and(|c| !c.bridge_alive());
        let dom_bridge_down = self
            .world
            .capital_ships
            .get(1)
            .is_some_and(|c| !c.bridge_alive());
        let majority = (self.world.command_posts.len() / 2 + 1).max(2);
        let van_maj = van_posts >= majority && van_posts > dom_posts;
        let dom_maj = dom_posts >= majority && dom_posts > van_posts;
        hud.dominion_ticket_bleed = van_maj || (!dom_maj && dom_bridge_down && !van_bridge_down);
        hud.vanguard_ticket_bleed = dom_maj || (!van_maj && van_bridge_down && !dom_bridge_down);

        // Capital Cruiser HUD & projected subsystem markers (switch to internal cores when boarded on foot)
        let boarded_ci = if self.world.player().in_ship_id.is_none() {
            self.world.player().on_cruiser_hangar
        } else {
            None
        };
        if let Some(van) = self.world.capital_ships.first() {
            hud.vanguard_cruiser = build_capital_ship_hud(van, view_proj, boarded_ci == Some(0));
        }
        if let Some(dom) = self.world.capital_ships.get(1) {
            hud.dominion_cruiser = build_capital_ship_hud(dom, view_proj, boarded_ci == Some(1));
        }

        // Player / Ship HUD vitals & flight telemetry
        let player = self.world.player();
        hud.player_faction = player.faction;
        hud.player_class = self.selected_class;
        hud.class_weapon_variants = self.selected_weapon_variant;
        hud.class_mastery = self.class_mastery;
        let w_var = self.active_weapon_variant(self.selected_class);
        let w_spec = weapons::weapon_spec(self.selected_class, w_var);
        hud.weapon_variant = w_var;
        hud.weapon_name = w_spec.name;
        hud.weapon_tier = self.active_weapon_tier(self.selected_class);
        hud.weapon_mastery_pts = self.class_mastery[self.selected_class.slot_index()];
        hud.riot_shield_hp = player.riot_shield_hp;
        hud.riot_shield_max_hp = player.riot_shield_max_hp;
        hud.riot_shield_active = shields::is_riot_shield_active(player);
        if let Some(dome) = shields::active_player_dome(&self.world.dome_shields) {
            hud.dome_shield_hp = dome.health;
            hud.dome_shield_max_hp = dome.max_health;
            hud.dome_shield_ttl = dome.ttl;
            hud.dome_shield_max_ttl = dome.max_ttl;
        } else {
            hud.dome_shield_hp = 0.0;
            hud.dome_shield_max_hp = 0.0;
            hud.dome_shield_ttl = 0.0;
            hud.dome_shield_max_ttl = 0.0;
        }
        hud.weapon_charge_is_spool = w_spec.behavior == weapons::FireBehavior::SpoolRotary;
        hud.weapon_charge = if hud.weapon_charge_is_spool {
            player.spool_frac
        } else if w_spec.behavior == weapons::FireBehavior::ChargeRail {
            player.charge_frac
        } else {
            0.0
        };
        hud.respawn_timer = player.respawn_timer;
        hud.jet_fuel = player.jet_fuel;
        hud.cloak_frac = clamp(
            player.cloak_timer / crate::world::MAX_CLOAK_DURATION,
            0.0,
            1.0,
        );
        let mut nearest_pad_world: Option<(Vec3, f32)> = None;
        let mut piloted_ship = None;
        let mut piloted_tank = None;

        if let Some(ship_id) = player.in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            piloted_ship = Some(ship);
            hud.in_ship = true;
            hud.player_health = ship.health;
            hud.player_max_health = ship.max_health;
            hud.player_shield = ship.shield;
            hud.player_max_shield = ship.max_shield;
            hud.weapon_heat = ship.weapon_heat;
            hud.weapon_overheated = ship.overheated;
            let fspec = vehicle_specs::fighter_class_spec(ship.class);
            hud.ammo = if ship.missile_cooldown <= 0.0 {
                i32::from(fspec.ordnance_salvo)
            } else {
                0
            };
            hud.secondary_cooldown = ship.missile_cooldown;
            hud.speed = ship.speed;
            hud.altitude = ship.position.y;
            hud.boost = ship.boost;
            hud.missile_lock = ship.missile_lock;
            hud.has_manual_lock = ship.locked_target.is_some();
            hud.camera_pitch_rad = ship.pitch;
            hud.ship_roll_rad = ship.roll;
            hud.vertical_speed = ship.velocity.y;
            hud.throttle = ship.throttle;
            hud.is_boosting = ship.boosting;
            hud.in_hangar = self
                .world
                .cruiser_hangar_containing(ship.position)
                .is_some();
            hud.stamina = ship.boost;
            hud.weapon_name = vehicle_specs::fighter_display_name(ship.class, ship.chassis_faction);
            hud.secondary_name = fspec.ordnance_name;
            if ship.velocity.length_squared() > 25.0 {
                let vel_dir = ship.velocity.normalize_or_zero();
                hud.velocity_screen_pos =
                    world_to_screen(view_proj, cam_eye + vel_dir * 120.0, 1.0, 1.0)
                        .map(|v| Vec2::new(v.x, v.y));
            }
            let (t_sp, lead_sp) = compute_target_screen_pips_for(
                &self.world,
                ship.position,
                ship.velocity,
                ship.locked_target,
                640.0,
                view_proj,
            );
            hud.target_screen_pos = t_sp;
            hud.lead_pip_screen_pos = lead_sp;
            hud.target_info = compute_locked_target_info_for(
                &self.world,
                ship.position,
                ship.velocity,
                ship.locked_target,
            );
        } else if let Some(tank_id) = player.in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            piloted_tank = Some(tank);
            hud.in_tank = true;
            hud.player_health = tank.health;
            hud.player_max_health = tank.max_health;
            hud.player_shield = tank.shield;
            hud.player_max_shield = tank.max_shield;
            hud.weapon_heat = tank.weapon_heat;
            hud.weapon_overheated = tank.overheated;
            hud.ammo = i32::from(tank.fire_cooldown <= 0.05);
            hud.secondary_cooldown = tank.fire_cooldown;
            hud.speed = Vec2::new(tank.velocity.x, tank.velocity.z).length();
            hud.altitude = tank.position.y;
            hud.boost = tank.boost;
            hud.missile_lock = self.ground_lock.progress;
            hud.has_manual_lock = self.ground_lock.target.is_some();
            hud.is_boosting = tank.boosting;
            hud.camera_pitch_rad = tank.turret_pitch;
            hud.vertical_speed = tank.velocity.y;
            let tspec = vehicle_specs::tank_spec(tank.chassis_faction);
            hud.stamina = tank.boost;
            hud.weapon_name = tspec.name;
            hud.secondary_name = if self.ground_lock.is_locked() && tank.missile_cooldown <= 0.0 {
                "GUIDED"
            } else {
                tspec.cannon_short
            };
            if self.game_phase == GamePhase::Playing && player.alive {
                if self.ground_lock.target.is_some() {
                    let (t_sp, lead_sp) = compute_target_screen_pips_for(
                        &self.world,
                        tank.position + Vec3::new(0.0, 2.52, 0.0),
                        tank.velocity,
                        self.ground_lock.target,
                        285.0,
                        view_proj,
                    );
                    hud.target_screen_pos = t_sp;
                    hud.lead_pip_screen_pos = lead_sp;
                    hud.target_info = compute_locked_target_info_for(
                        &self.world,
                        tank.position,
                        tank.velocity,
                        self.ground_lock.target,
                    );
                } else {
                    hud.target_info =
                        compute_infantry_target_info(&self.world, cam_eye, cam_fwd, player);
                }
            }
        } else {
            hud.player_health = player.health;
            hud.player_max_health = player.max_health;
            hud.player_shield = player.shield;
            hud.player_max_shield = player.max_shield;
            hud.weapon_heat = player.weapon_heat;
            hud.weapon_overheated = player.overheated;
            hud.ammo = player.ammo;
            hud.secondary_cooldown = player.secondary_cooldown;
            hud.speed = Vec2::new(player.velocity.x, player.velocity.z).length();
            hud.altitude = player.position.y;
            hud.boost = player.jet_fuel;
            hud.missile_lock = self.ground_lock.progress;
            hud.has_manual_lock = self.ground_lock.target.is_some();
            hud.camera_pitch_rad = clamp(cam_fwd.y, -1.0, 1.0).asin();
            hud.vertical_speed = player.velocity.y;
            hud.in_hangar = player.on_cruiser_hangar.is_some();
            hud.stamina = self.stamina;
            hud.ads_factor = self.ads_factor;
            hud.secondary_name = self.selected_class.secondary_name();
            hud.can_switch_class = self.player_can_switch_class();
            let marksman_scoped = self.game_phase == GamePhase::Playing
                && player.alive
                && player.class == InfantryClass::Marksman
                && self.ads_factor > 0.35;
            hud.recon_overcharge_active =
                player.class == InfantryClass::Marksman && self.recon_overcharge_timer > 0.0;
            hud.scope_range_m = if marksman_scoped {
                compute_scope_range_m(&self.world, cam_eye, cam_fwd, player)
            } else {
                0.0
            };

            if self.game_phase == GamePhase::Playing && player.alive {
                if self.ground_lock.target.is_some() {
                    let (t_sp, lead_sp) = compute_target_screen_pips_for(
                        &self.world,
                        player.eye_pos(),
                        player.velocity,
                        self.ground_lock.target,
                        220.0,
                        view_proj,
                    );
                    hud.target_screen_pos = t_sp;
                    hud.lead_pip_screen_pos = lead_sp;
                    hud.target_info = compute_locked_target_info_for(
                        &self.world,
                        player.position,
                        player.velocity,
                        self.ground_lock.target,
                    );
                } else {
                    hud.target_info = compute_infantry_target_info_ex(
                        &self.world,
                        cam_eye,
                        cam_fwd,
                        player,
                        marksman_scoped,
                    );
                }
            }

            if !hud.in_hangar && player.alive {
                nearest_pad_world =
                    find_nearest_friendly_pad(&self.world, player.position, player.faction);
            }
            if let Some((pad_pos, dist)) = nearest_pad_world {
                let d_xz = Vec2::new(pad_pos.x - player.position.x, pad_pos.z - player.position.z);
                hud.nearest_pad_dist = Some(dist);
                hud.nearest_pad_angle_rad = relative_bearing_xz(d_xz, fwd_xz, right_xz);
            }
        }
        hud.regime = AltitudeRegime::from_altitude(hud.altitude);

        // In-world Friend-or-Foe overhead IFF markers (up to 12 closest units in forward cone)
        hud.iff_markers.clear();
        if self.game_phase == GamePhase::Playing && player.alive {
            let ref_pos = piloted_ship
                .map(|s| s.position)
                .or_else(|| piloted_tank.map(|t| t.position))
                .unwrap_or(player.position);
            populate_iff_markers(
                &self.world,
                view_proj,
                cam_eye,
                cam_fwd,
                ref_pos,
                player,
                hud.in_ship,
                hud.target_info,
                &mut hud.iff_markers,
            );
        }

        // Active Command Post Capture Ring/Banner (when standing inside a capture zone on foot)
        hud.active_capture = if !hud.in_ship && player.alive && !hud.in_hangar {
            compute_active_capture(&self.world, player)
        } else {
            None
        };

        // Live Directional Damage Indicators (rotated dynamically into current camera heading)
        hud.damage_indicators.clear();
        for ds in &self.damage_sources {
            hud.damage_indicators.push(DamageIndicator {
                rel_angle_rad: relative_bearing_xz(ds.world_dir_xz, fwd_xz, right_xz),
                intensity: clamp(ds.remaining_sec / DAMAGE_INDICATOR_DURATION, 0.0, 1.0),
            });
        }

        // Off-screen Directional Edge Chevrons (Playing phase)
        hud.offscreen_markers.clear();
        if self.game_phase == GamePhase::Playing {
            let axes = [cam_eye, cam_right, cam_fwd];
            let mut locked_offscreen_emitted = false;
            let active_lock_target = piloted_ship
                .and_then(|s| s.locked_target)
                .or(self.ground_lock.target);
            let active_ref_pos = piloted_ship
                .map(|s| s.position)
                .or_else(|| piloted_tank.map(|t| t.position))
                .unwrap_or(player.position);
            if let Some(t_pos) = locked_target_pos(&self.world, active_lock_target) {
                let faction = hud
                    .target_info
                    .map(|ti| ti.faction)
                    .unwrap_or(player.faction.enemy());
                locked_offscreen_emitted = push_offscreen(
                    &mut hud.offscreen_markers,
                    view_proj,
                    &axes,
                    &t_pos,
                    faction,
                    OffscreenMarkerKind::LockedTarget,
                    "TARGET",
                    active_ref_pos.distance(t_pos),
                );
            }

            if hud.in_ship && hud.altitude > 1700.0 && !locked_offscreen_emitted {
                let mut best_hostile: Option<(Vec3, f32, Faction)> = None;
                for f in &self.world.starfighters {
                    if !f.alive
                        || f.faction == player.faction
                        || f.faction == Faction::Neutral
                        || f.position.y <= 1600.0
                    {
                        continue;
                    }
                    let dist = f.position.distance(player.position);
                    if dist <= 1500.0
                        && offscreen_angle(view_proj, cam_eye, cam_right, cam_fwd, f.position)
                            .is_some()
                        && best_hostile.is_none_or(|(_, bd, _)| dist < bd)
                    {
                        best_hostile = Some((f.position, dist, f.faction));
                    }
                }
                if let Some((fpos, dist, faction)) = best_hostile {
                    push_offscreen(
                        &mut hud.offscreen_markers,
                        view_proj,
                        &axes,
                        &fpos,
                        faction,
                        OffscreenMarkerKind::LockedTarget,
                        "HOSTILE FIGHTER",
                        dist,
                    );
                }
            }

            if hud.altitude > 1700.0 {
                for cruiser in &self.world.capital_ships {
                    if cruiser.faction != player.faction {
                        push_offscreen(
                            &mut hud.offscreen_markers,
                            view_proj,
                            &axes,
                            &cruiser.position,
                            cruiser.faction,
                            OffscreenMarkerKind::CapitalCruiser,
                            cruiser.name,
                            cruiser.position.distance(player.position),
                        );
                    }
                }
            } else {
                let mut contested_added = 0usize;
                for cp in &self.world.command_posts {
                    if !cp.contested || contested_added >= 2 {
                        continue;
                    }
                    let cp_anchor = cp.position + Vec3::new(0.0, 14.0, 0.0);
                    if push_offscreen(
                        &mut hud.offscreen_markers,
                        view_proj,
                        &axes,
                        &cp_anchor,
                        cp.owner,
                        OffscreenMarkerKind::ContestedCp,
                        cp_short_label(cp.spec.id),
                        cp.position.distance(player.position),
                    ) {
                        contested_added += 1;
                    }
                }
            }

            if let Some((pad_pos, dist)) = nearest_pad_world
                && dist <= 950.0
            {
                let anchor = pad_pos + Vec3::new(0.0, 3.0, 0.0);
                push_offscreen(
                    &mut hud.offscreen_markers,
                    view_proj,
                    &axes,
                    &anchor,
                    player.faction,
                    OffscreenMarkerKind::NearestPad,
                    "STARFIGHTER PAD",
                    dist,
                );
            }
        }

        // Contextual Dynamic Alerts (Critical -> Warning -> Info priority, max 3)
        hud.combat_alerts.clear();
        if self.game_phase == GamePhase::Playing {
            let alerts = &mut hud.combat_alerts;
            if let Some(ship) = piloted_ship
                && !hud.in_hangar
                && ship.position.y < 600.0
                && ship.velocity.y < -35.0
            {
                let agl = (ship.position.y
                    - self
                        .world
                        .ground_support_y(ship.position.x, ship.position.z))
                .max(0.0);
                if agl < 140.0 {
                    push_alert(
                        alerts,
                        "PULL UP",
                        AlertSeverity::Critical,
                        clamp((-ship.velocity.y - 35.0) / 80.0, 0.35, 1.0),
                    );
                }
            }
            if player.alive
                && !player.in_vehicle()
                && self.world.map.liquid_kind == crate::terrain_math::LiquidKind::Lava
                && self
                    .world
                    .map
                    .liquid_level
                    .is_some_and(|ly| player.position.y < ly + 0.35)
            {
                push_alert(alerts, "LAVA HAZARD", AlertSeverity::Critical, 1.0);
            }
            if player.alive && (hud.player_health / hud.player_max_health.max(1.0)) < 0.25 {
                let hp_frac = hud.player_health / hud.player_max_health.max(1.0);
                push_alert(
                    alerts,
                    "CRITICAL HEALTH",
                    AlertSeverity::Critical,
                    clamp(1.0 - hp_frac * 3.0, 0.5, 1.0),
                );
            }
            if hud.weapon_overheated {
                push_alert(alerts, "WEAPON OVERHEAT", AlertSeverity::Critical, 1.0);
            }
            if hud.in_ship && reentry_intensity > 0.25 {
                push_alert(
                    alerts,
                    "ATMOSPHERIC RE-ENTRY",
                    AlertSeverity::Warning,
                    clamp(reentry_intensity, 0.25, 1.0),
                );
            }
            let shield_frac = hud.player_shield / hud.player_max_shield.max(1.0);
            let recently_damaged = hud.player_health < hud.player_max_health
                || self.damage_flash > 0.01
                || !self.damage_sources.is_empty();
            if hud.player_max_shield > 0.0 && shield_frac < 0.15 && recently_damaged {
                push_alert(alerts, "SHIELD LOW", AlertSeverity::Warning, 0.85);
            }
            let my_bleed = if player.faction == Faction::Dominion {
                hud.dominion_ticket_bleed
            } else {
                hud.vanguard_ticket_bleed
            };
            if my_bleed {
                push_alert(alerts, "TICKET BLEED", AlertSeverity::Warning, 0.70);
            }
            if let Some(ship) = piloted_ship
                && ship.position.y > 2800.0
            {
                let near_hangar = hud.in_hangar
                    || self
                        .world
                        .capital_ships
                        .iter()
                        .any(|c| c.hangar_center_world().distance(ship.position) < 160.0);
                if near_hangar {
                    push_alert(
                        alerts,
                        "HANGAR APPROACH - [E] LAND",
                        AlertSeverity::Info,
                        if hud.in_hangar { 0.90 } else { 0.55 },
                    );
                }
            }
            if self.orbit_achieved_timer > 0.0 && hud.regime == AltitudeRegime::LowOrbit {
                push_alert(
                    alerts,
                    "ORBIT ACHIEVED",
                    AlertSeverity::Info,
                    clamp(self.orbit_achieved_timer / 3.2, 0.20, 1.0),
                );
            }
            if self.upgrade_alert_timer > 0.0 && !self.upgrade_alert_text.is_empty() {
                push_alert(
                    alerts,
                    self.upgrade_alert_text,
                    AlertSeverity::Award,
                    clamp(self.upgrade_alert_timer / 3.8, 0.35, 1.0),
                );
            }
            if self.control_alert_timer > 0.0 && !self.control_alert_text.is_empty() {
                push_alert(
                    alerts,
                    self.control_alert_text,
                    AlertSeverity::Info,
                    clamp(self.control_alert_timer / 1.8, 0.25, 1.0),
                );
            }
        }

        // Dynamic auto-scaling Tactical Radar (`110m` indoor base, `140m` cruiser interior, `360m` ground, `2200m` orbit)
        let ref_pos =
            if !hud.in_ship && matches!(self.game_phase, GamePhase::Title | GamePhase::Lobby) {
                cam_eye
            } else {
                player.position
            };
        let interior_ci = if !hud.in_ship {
            player.on_cruiser_hangar
        } else {
            None
        };
        let orbital_mode = interior_ci.is_none() && ref_pos.y > 1800.0;
        let radar_range = if interior_ci.is_some() {
            140.0
        } else if orbital_mode {
            2200.0
        } else if self.world.arch.is_indoor_base {
            110.0
        } else {
            360.0
        };
        hud.radar_range = radar_range;
        hud.radar_player_pos = Vec2::new(ref_pos.x, ref_pos.z);
        hud.player_map_pos = Self::project_world_to_map(ref_pos.x, ref_pos.z, hud.map_extent);
        let radar_ctx = RadarCtx {
            ref_pos,
            fwd_xz,
            right_xz,
            max_sq: (radar_range * 1.15).powi(2),
        };

        hud.floorplan_rects.clear();
        hud.blast_doors.clear();
        hud.minimap_boxes.clear();
        for d in &self.world.arch.blast_doors {
            let status = match d.state {
                BlastDoorState::Closed => 0,
                BlastDoorState::Opening | BlastDoorState::Closing => 1,
                BlastDoorState::Open => 2,
            };
            hud.blast_doors.push(BlastDoorHud {
                x: d.center.x,
                z: d.center.z,
                half_w: d.opening_width * 0.5,
                axis_x: d.axis_x,
                status,
                open_frac: d.open_frac,
            });
        }

        hud.radar_blips.clear();
        if let Some(ci) = interior_ci
            && let Some(ship) = self.world.capital_ships.get(ci)
        {
            // Capital Cruiser walkable deck schematic rotated into player-heading radar space
            const CRUISER_ROOMS: [(f32, f32, f32, f32, u8); 7] = [
                (0.0, 22.0, 24.0, 44.0, 2),    // Hangar Bay
                (0.0, -51.0, 10.5, 29.5, 0),   // Fore Spine Corridor
                (-21.0, -55.0, 11.5, 17.5, 3), // Port Shield Chamber
                (21.0, -55.0, 11.5, 17.5, 3),  // Starboard Turret Chamber
                (0.0, -96.0, 18.5, 16.5, 1),   // Fore Bridge Core
                (0.0, 76.0, 10.5, 10.5, 0),    // Aft Corridor
                (0.0, 109.0, 24.5, 23.5, 1),   // Aft Engine Reactor Room
            ];
            let lx_w = ship.rotation.mul_vec3(Vec3::X);
            let mut ux = lx_w.x * right_xz.x + lx_w.z * right_xz.z;
            let mut uy = -(lx_w.x * fwd_xz.x + lx_w.z * fwd_xz.z);
            let ul = (ux * ux + uy * uy).sqrt().max(1e-4);
            ux /= ul;
            uy /= ul;
            for &(lcx, lcz, hx, hz, kind) in &CRUISER_ROOMS {
                let wp = ship.local_to_world(Vec3::new(lcx, -12.0, lcz));
                let d = wp - ref_pos;
                hud.minimap_boxes.push(MinimapBox {
                    rel_x: d.x * right_xz.x + d.z * right_xz.z,
                    rel_z: -(d.x * fwd_xz.x + d.z * fwd_xz.z),
                    half_x: hx,
                    half_z: hz,
                    ux,
                    uy,
                    kind,
                });
            }
            for (si, sub) in ship.subsystems.iter().enumerate() {
                if !sub.destroyed {
                    let cpos = ship.internal_subsystem_world_pos_idx(si);
                    push_radar_blip(
                        &mut hud.radar_blips,
                        &radar_ctx,
                        &cpos,
                        ship.faction,
                        RadarBlipKind::Subsystem,
                    );
                }
            }
            for t in &self.world.troopers {
                if t.alive
                    && !t.is_player
                    && !t.in_vehicle()
                    && t.on_cruiser_hangar == Some(ci)
                    && (t.faction == player.faction
                        || !t.is_hidden_from_at(t.position.distance(ref_pos)))
                {
                    push_radar_blip(
                        &mut hud.radar_blips,
                        &radar_ctx,
                        &t.position,
                        t.faction,
                        RadarBlipKind::Infantry,
                    );
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && ship.is_in_hangar(f.position) {
                    push_radar_blip(
                        &mut hud.radar_blips,
                        &radar_ctx,
                        &f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        } else if orbital_mode {
            for ship in &self.world.capital_ships {
                push_radar_blip(
                    &mut hud.radar_blips,
                    &radar_ctx,
                    &ship.position,
                    ship.faction,
                    RadarBlipKind::CapitalShip,
                );
                for (si, sub) in ship.subsystems.iter().enumerate() {
                    if !sub.destroyed {
                        let spos = ship.subsystem_world_pos(si);
                        push_radar_blip(
                            &mut hud.radar_blips,
                            &radar_ctx,
                            &spos,
                            ship.faction,
                            RadarBlipKind::Subsystem,
                        );
                    }
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && f.position.y > 1600.0 {
                    push_radar_blip(
                        &mut hud.radar_blips,
                        &radar_ctx,
                        &f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        } else {
            if !self.world.arch.floorplan_rects.is_empty() {
                hud.floorplan_rects
                    .extend_from_slice(&self.world.arch.floorplan_rects);
            }
            if !self.world.arch.is_indoor_base {
                let b_max_sq = (radar_range + 42.0).powi(2);
                for b in &self.world.arch.buildings {
                    if b.is_compound {
                        continue;
                    }
                    let dx0 = b.origin.x - ref_pos.x;
                    let dz0 = b.origin.z - ref_pos.z;
                    if dx0 * dx0 + dz0 * dz0 > b_max_sq {
                        continue;
                    }
                    let start = b.box_start as usize;
                    let end = (start + b.box_len as usize).min(self.world.arch.boxes.len());
                    if start >= end {
                        continue;
                    }
                    let (mut lx0, mut lx1) = (f32::INFINITY, f32::NEG_INFINITY);
                    let (mut lz0, mut lz1) = (f32::INFINITY, f32::NEG_INFINITY);
                    for bx in &self.world.arch.boxes[start..end] {
                        lx0 = lx0.min(bx.min.x);
                        lx1 = lx1.max(bx.max.x);
                        lz0 = lz0.min(bx.min.z);
                        lz1 = lz1.max(bx.max.z);
                    }
                    let hx = (lx1 - lx0) * 0.5;
                    let hz = (lz1 - lz0) * 0.5;
                    if hx < 1.0 || hz < 1.0 {
                        continue;
                    }
                    let wc = b.origin
                        + b.rot
                            .mul_vec3(Vec3::new((lx0 + lx1) * 0.5, 0.0, (lz0 + lz1) * 0.5));
                    let d = wc - ref_pos;
                    let lx_w = b.rot.mul_vec3(Vec3::X);
                    let mut ux = lx_w.x * right_xz.x + lx_w.z * right_xz.z;
                    let mut uy = -(lx_w.x * fwd_xz.x + lx_w.z * fwd_xz.z);
                    let ul = (ux * ux + uy * uy).sqrt().max(1e-4);
                    ux /= ul;
                    uy /= ul;
                    hud.minimap_boxes.push(MinimapBox {
                        rel_x: d.x * right_xz.x + d.z * right_xz.z,
                        rel_z: -(d.x * fwd_xz.x + d.z * fwd_xz.z),
                        half_x: hx,
                        half_z: hz,
                        ux,
                        uy,
                        kind: 5,
                    });
                }
                for pad in &self.world.landing_pads {
                    let d = pad.position - ref_pos;
                    if d.x * d.x + d.z * d.z <= radar_ctx.max_sq {
                        hud.minimap_boxes.push(MinimapBox {
                            rel_x: d.x * right_xz.x + d.z * right_xz.z,
                            rel_z: -(d.x * fwd_xz.x + d.z * fwd_xz.z),
                            half_x: 10.0,
                            half_z: 10.0,
                            ux: 1.0,
                            uy: 0.0,
                            kind: 6,
                        });
                    }
                }
            }
            for cp in &self.world.command_posts {
                push_radar_blip(
                    &mut hud.radar_blips,
                    &radar_ctx,
                    &cp.position,
                    cp.owner,
                    RadarBlipKind::CommandPost,
                );
            }
            for t in &self.world.troopers {
                if t.alive
                    && !t.is_player
                    && !t.in_vehicle()
                    && (t.faction == player.faction
                        || !t.is_hidden_from_at(t.position.distance(ref_pos)))
                {
                    push_radar_blip(
                        &mut hud.radar_blips,
                        &radar_ctx,
                        &t.position,
                        t.faction,
                        RadarBlipKind::Infantry,
                    );
                }
            }
            for tank in &self.world.hover_tanks {
                if tank.alive && tank.pilot != PilotKind::Player {
                    push_radar_blip(
                        &mut hud.radar_blips,
                        &radar_ctx,
                        &tank.position,
                        tank.faction,
                        RadarBlipKind::HoverTank,
                    );
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && f.position.y < 1400.0 {
                    push_radar_blip(
                        &mut hud.radar_blips,
                        &radar_ctx,
                        &f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        }

        // Populate Google Cloud Multiplayer HUD state, nametags, scoreboard & remote radar blips
        self.mp.populate_hud(
            hud,
            view_proj,
            cam_eye,
            cam_fwd,
            ref_pos,
            fwd_xz,
            right_xz,
            player.faction,
        );

        // Subtle pulsing low-health crimson heartbeat edge glow via damage_flash floor
        let hp_frac = snap.hud.player_health / snap.hud.player_max_health.max(1.0);
        if self.game_phase == GamePhase::Playing && player.alive && hp_frac < 0.28 {
            let hb = 0.35 + 0.65 * (0.5 + 0.5 * (self.time * 6.5).sin());
            snap.damage_flash = snap.damage_flash.max(0.22 * hb);
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pub fn build_capture_tour(&mut self, aspect: f32) -> Vec<CaptureShot> {
        capture::build_capture_tour(self, aspect)
    }
}

fn build_capital_ship_hud(
    ship: &crate::world::CapitalShip,
    view_proj: &Mat4,
    internal_cores: bool,
) -> CapitalShipHud {
    let mut subsystems = Vec::with_capacity(ship.subsystems.len());
    for (si, sub) in ship.subsystems.iter().enumerate() {
        let world_pos = if internal_cores {
            ship.internal_subsystem_world_pos_idx(si)
        } else {
            ship.subsystem_world_pos(si)
        };
        subsystems.push(SubsystemHud {
            kind: sub.kind,
            faction: sub.faction,
            world_pos,
            screen_pos: world_to_screen(view_proj, world_pos, 1.0, 1.0),
            health: sub.health,
            max_health: sub.max_health,
            destroyed: sub.destroyed,
        });
    }

    CapitalShipHud {
        name: ship.name,
        faction: ship.faction,
        hull: ship.hull,
        max_hull: ship.max_hull,
        shield: ship.shield,
        max_shield: ship.max_shield,
        subsystems,
    }
}

/// Steps shipboard Cruiser Marine Defenders inside `VCS RESOLUTE` and `IDS SOVEREIGN` (PRD 024).
/// Marines patrol hangar doorways and Fore/Aft corridors, engage boarding intruders with interior
/// wall LOS checks (respecting Infiltrator Optical Camo > 8m), and respawn while cruiser lives.
#[inline(never)]
fn step_cruiser_marines(
    dt: f32,
    time: f32,
    world: &mut World,
    listener_pos: Vec3,
    listener_right: Vec3,
    sounds: &mut Vec<AudioCue>,
) {
    let patrol_pairs = &crate::world::MARINE_PATROL_PAIRS;
    let count = world.troopers.len();
    for idx in 1..count {
        let Some(ci) = world.troopers[idx].cruiser_home else {
            continue;
        };
        let slot = world.troopers[idx].target_cp % patrol_pairs.len();
        let ship_alive = world.capital_ships.get(ci).is_some_and(|c| c.hull > 0.0);

        if !world.troopers[idx].alive {
            world.troopers[idx].respawn_timer -= dt;
            if world.troopers[idx].respawn_timer <= 0.0 && ship_alive {
                let spawn_pos =
                    world.capital_ships[ci].local_to_world(Vec3::from_array(patrol_pairs[slot].0));
                let cls = world.troopers[idx].class;
                let t = &mut world.troopers[idx];
                t.apply_class(cls);
                t.alive = true;
                t.position = spawn_pos;
                t.velocity = Vec3::ZERO;
                t.grounded = true;
                t.on_cruiser_hangar = Some(ci);
                t.spawn_invuln_timer = 1.0;
            }
            continue;
        }

        let (faction, class, pos, cur_yaw, fire_cd, strafe_sign) = {
            let t = &mut world.troopers[idx];
            t.fire_cooldown = (t.fire_cooldown - dt).max(0.0);
            t.hit_flash = (t.hit_flash - dt).max(0.0);
            t.spawn_invuln_timer = (t.spawn_invuln_timer - dt).max(0.0);
            let m_regen =
                crate::world::FactionProfile::for_faction(t.faction).shield_regen_rate * 0.65;
            shields::tick_riot_shield(t, dt);
            if t.shield_regen_delay > 0.0 {
                t.shield_regen_delay -= dt;
            } else if t.shield < t.max_shield {
                t.shield = (t.shield + m_regen * dt).min(t.max_shield);
            }
            (
                t.faction,
                t.class,
                t.position,
                t.yaw,
                t.fire_cooldown,
                t.strafe_sign,
            )
        };
        let eye = pos + Vec3::new(0.0, 1.58, 0.0);

        // Scan for visible enemy boarders inside the same cruiser (respects Optical Camo > 8m!)
        let mut target: Option<(Vec3, f32, bool)> = None;
        for (oi, other) in world.troopers.iter().enumerate() {
            if oi == idx
                || !other.alive
                || other.in_vehicle()
                || other.faction == faction
                || other.on_cruiser_hangar != Some(ci)
            {
                continue;
            }
            let d = pos.distance(other.position);
            if d > 110.0 || other.is_hidden_from_at(d) {
                continue;
            }
            let enemy_eye = other.position + Vec3::new(0.0, 1.35, 0.0);
            let los = world.has_line_of_sight(eye, enemy_eye);
            if target.is_none_or(|(_, bd, blos)| (los && !blos) || (los == blos && d < bd)) {
                target = Some((enemy_eye, d, los));
            }
        }

        let (p_a, p_b) = patrol_pairs[slot];
        let phase = 0.5 + 0.5 * (time * 0.42 + (idx as f32) * 1.7).sin();
        let patrol_local = Vec3::from_array(p_a).lerp(Vec3::from_array(p_b), phase);
        let patrol_world = world.capital_ships[ci].local_to_world(patrol_local);

        let (move_dir, look_dir, want_fire) = if let Some((tgt_pos, dist, los)) = target {
            let to_t = (tgt_pos - eye).normalize_or_zero();
            let flat = Vec3::new(to_t.x, 0.0, to_t.z).normalize_or_zero();
            let right = Vec3::new(-flat.z, 0.0, flat.x);
            let md = if !los || dist > 26.0 {
                flat
            } else if dist < 10.0 {
                (-flat * 0.5 + right * strafe_sign).normalize_or_zero()
            } else {
                right * strafe_sign
            };
            (md, to_t, los && dist <= 85.0)
        } else {
            let to_p = patrol_world - pos;
            let flat = Vec3::new(to_p.x, 0.0, to_p.z);
            if flat.length_squared() > 2.25 {
                let d = flat.normalize_or_zero();
                (d, d, false)
            } else {
                (Vec3::ZERO, Vec3::ZERO, false)
            }
        };

        let speed = if target.is_some() { 7.5 } else { 5.2 };
        let desired_vel = Vec3::new(
            move_dir.x * speed,
            world.troopers[idx].velocity.y - 24.0 * dt,
            move_dir.z * speed,
        );
        let mv = crate::physics::move_and_slide_infantry(
            world,
            pos,
            desired_vel,
            dt,
            0.62,
            1.85,
            true,
            1150.0,
        );
        let next_yaw = if look_dir.length_squared() > 0.01 {
            let ty = (-look_dir.x).atan2(-look_dir.z);
            wrap_angle_rad(cur_yaw + wrap_angle_rad(ty - cur_yaw) * clamp(dt * 9.0, 0.0, 1.0))
        } else {
            cur_yaw
        };
        let next_pitch = if look_dir.length_squared() > 0.01 {
            clamp(look_dir.y, -0.65, 0.65).asin()
        } else {
            0.0
        };

        {
            let t = &mut world.troopers[idx];
            t.position = mv.position;
            t.velocity = mv.velocity;
            t.grounded = mv.grounded;
            t.on_cruiser_hangar = mv.on_cruiser_hangar.or(Some(ci));
            t.ai_state = if target.is_some() {
                crate::world::InfantryAiState::EngageTarget
            } else {
                crate::world::InfantryAiState::CapturePost
            };
            t.yaw = next_yaw;
            t.pitch = next_pitch;
            t.walk_phase += Vec2::new(mv.velocity.x, mv.velocity.z).length() * dt * 1.15;
        }

        if want_fire && fire_cd <= 0.0 {
            let m_prof = crate::world::FactionProfile::for_faction(faction);
            let (base_cd, base_dmg, kind, col) = if class == InfantryClass::Heavy {
                (
                    0.22,
                    11.0,
                    ProjectileKind::HeavyBolt,
                    if faction == Faction::Vanguard {
                        [0.24, 0.86, 1.0, 1.0]
                    } else {
                        [1.0, 0.30, 0.22, 1.0]
                    },
                )
            } else {
                (
                    0.34,
                    14.0,
                    ProjectileKind::InfantryBlaster,
                    if faction == Faction::Vanguard {
                        [0.26, 0.90, 1.0, 1.0]
                    } else {
                        [1.0, 0.34, 0.24, 1.0]
                    },
                )
            };
            let cd = base_cd * m_prof.rof_cd_mul;
            let dmg = base_dmg * m_prof.damage_mul;
            world.troopers[idx].fire_cooldown = cd;
            let muzzle = mv.position + Vec3::new(0.0, 1.52, 0.0) + look_dir * 0.75;
            world.spawn_projectile(Projectile {
                position: muzzle,
                origin: muzzle,
                velocity: look_dir * 220.0,
                faction,
                kind,
                owner_is_player: false,
                source: ProjectileSource::CruiserMarine,
                damage: dmg,
                splash_radius: 0.0,
                ttl: 1.2,
                max_ttl: 1.2,
                scale: Vec3::new(0.68, 0.68, 1.45),
                color: col,
                homing_target: None,
            });
            if let Some(cue) = spatialize_cue(
                SoundEvent::BlasterFire,
                muzzle,
                listener_pos,
                listener_right,
                16.0,
                130.0,
            ) {
                sounds.push(cue);
            }
        }
    }
}

/// Emits procedural Capital Cruiser interior corridors, cover barriers, doorway frame beacons,
/// Emits distance-gated (`< 1800 m`) procedural 3D hull-mounted exterior auto-turrets for a
/// Capital Cruiser (PRD 037): armored pedestal, rotating twin-barrel turret housing oriented
/// along live `aim_dir`, glowing barrel tips, muzzle flash flares, offline droop, and charred wreckage.
#[inline(never)]
fn emit_cruiser_turret_instances(
    ship: &crate::world::CapitalShip,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    if ship.position.distance_squared(*eye) > 1800.0 * 1800.0 {
        return;
    }
    const MAT_ARMOR: [f32; 4] = [0.68, 0.36, 0.0, 2.0];
    const MAT_BARREL: [f32; 4] = [0.82, 0.28, 0.0, 2.0];
    const MAT_CHARRED: [f32; 4] = [0.22, 0.85, 0.0, 0.0];
    const CHARRED_COL: [f32; 4] = [0.14, 0.13, 0.14, 1.0];
    const BARREL_COL: [f32; 4] = [0.24, 0.27, 0.32, 1.0];
    const OFFLINE_COL: [f32; 4] = [0.20, 0.22, 0.26, 1.0];

    let powered = ship.turrets_powered();
    let fc = ship.faction.color();
    let ped_tint = if ship.faction == Faction::Vanguard {
        [0.24, 0.28, 0.34, 1.0]
    } else {
        [0.20, 0.21, 0.25, 1.0]
    };
    let hull_tint = if ship.faction == Faction::Vanguard {
        [0.58, 0.66, 0.76, 1.0]
    } else {
        [0.48, 0.44, 0.48, 1.0]
    };
    let cyl_align = Quat::from_rotation_x(-FRAC_PI_2);

    for ti in 0..EXTERIOR_TURRET_COUNT {
        let t = &ship.turrets[ti];
        let base_pos = ship.turret_world_pos(ti);
        let normal = ship.turret_world_normal(ti);
        let base_rot = Quat::from_rotation_arc(Vec3::Y, normal);
        let is_heavy = t.kind == ExteriorTurretKind::HeavyTurbolaser;

        let (ped_d, ped_h, piv_h, body_sz, bar_d, bar_len, bar_sep, tip_d, flash_r) = if is_heavy {
            (
                10.2f32,
                3.2f32,
                3.3f32,
                [6.6f32, 3.6, 7.8],
                1.28f32,
                9.2f32,
                1.75f32,
                1.52f32,
                3.2f32,
            )
        } else {
            (6.8, 2.4, 2.35, [4.5, 2.5, 5.2], 0.82, 6.2, 1.02, 1.02, 2.0)
        };

        let ped_pos = base_pos + normal * (ped_h * 0.28);
        let ped_col = if t.destroyed { CHARRED_COL } else { ped_tint };
        let ped_mat = if t.destroyed { MAT_CHARRED } else { MAT_ARMOR };
        push_inst(
            opaque,
            MeshId::Cylinder,
            &ped_pos,
            &base_rot,
            &[ped_d, ped_h, ped_d],
            &ped_col,
            &ped_mat,
            false,
        );

        if t.destroyed {
            let stump_p = base_pos + normal * (piv_h * 0.65);
            push_inst(
                opaque,
                MeshId::Cube,
                &stump_p,
                &base_rot,
                &[body_sz[0] * 0.72, body_sz[1] * 0.55, body_sz[2] * 0.68],
                &CHARRED_COL,
                &MAT_CHARRED,
                false,
            );
            if (time * 5.2 + ti as f32 * 1.3).sin() > 0.15 {
                let ember = [1.0, 0.34, 0.10, 0.85];
                let em = [0.0, 1.0, 2.6, 3.0];
                let ep = base_pos + normal * (piv_h * 0.95);
                let er = if is_heavy { 1.4 } else { 1.0 };
                push_inst(
                    additive,
                    MeshId::ExplosionSphere,
                    &ep,
                    &base_rot,
                    &[er, er, er],
                    &ember,
                    &em,
                    false,
                );
            }
            continue;
        }

        let aim = t.aim_dir.normalize_or_zero();
        let aim_rot = Quat::looking_to(aim, normal);
        let barrel_rot = aim_rot * cyl_align;
        let right = aim_rot.right();
        let pivot = base_pos + normal * piv_h;

        let hf = clamp(t.hit_flash * 3.0, 0.0, 1.0);
        let body_col = if !powered {
            OFFLINE_COL
        } else {
            [
                lerp(hull_tint[0], 1.0, hf),
                lerp(hull_tint[1], 1.0, hf),
                lerp(hull_tint[2], 1.0, hf),
                1.0,
            ]
        };
        let body_mat = [0.68, 0.34, hf * 2.5, 2.0];
        push_inst(
            opaque,
            MeshId::Cube,
            &pivot,
            &aim_rot,
            &body_sz,
            &body_col,
            &body_mat,
            false,
        );

        let bar_fwd = body_sz[2] * 0.25 + bar_len * 0.5;
        let tip_fwd = bar_fwd + bar_len * 0.48;
        let tip_col = if powered {
            [fc[0], fc[1], fc[2], 1.0]
        } else {
            OFFLINE_COL
        };
        let tip_mat = if powered {
            let em = 1.65 + t.muzzle_flash * 8.0;
            [0.35, 0.25, em, 3.0]
        } else {
            MAT_BARREL
        };

        for &side in &[-bar_sep, bar_sep] {
            let b_center = pivot + right * side + aim * bar_fwd;
            push_inst(
                opaque,
                MeshId::Cylinder,
                &b_center,
                &barrel_rot,
                &[bar_d, bar_len, bar_d],
                &BARREL_COL,
                &MAT_BARREL,
                false,
            );
            let tip_pos = pivot + right * side + aim * tip_fwd;
            push_inst(
                opaque,
                MeshId::Cylinder,
                &tip_pos,
                &barrel_rot,
                &[tip_d, 0.95, tip_d],
                &tip_col,
                &tip_mat,
                false,
            );
        }

        if powered && t.muzzle_flash > 0.0 {
            let flash_p = pivot + aim * (tip_fwd + 1.1);
            let f_scale = flash_r * clamp(t.muzzle_flash * 6.5, 0.45, 1.25);
            let f_col = [
                lerp(fc[0], 1.0, 0.55),
                lerp(fc[1], 1.0, 0.55),
                lerp(fc[2], 1.0, 0.55),
                0.92,
            ];
            let f_mat = [0.0, 1.0, 4.2, 3.0];
            push_inst(
                additive,
                MeshId::ExplosionSphere,
                &flash_p,
                &aim_rot,
                &[f_scale, f_scale, f_scale],
                &f_col,
                &f_mat,
                false,
            );
            push_light(
                lights,
                light_scores,
                eye,
                &flash_p,
                if is_heavy { 52.0 } else { 34.0 },
                &f_col,
                if is_heavy { 3.6 } else { 2.2 },
                1.2,
            );
        }
    }
}

/// Emits distance-gated dynamic aft engine plumes (live glowing cones) or dark charred
/// dimming caps + sputtering ember sparks when `Engines` are destroyed (PRD 041).
#[inline(never)]
fn emit_cruiser_engine_plumes(
    ship: &crate::world::CapitalShip,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    if ship.position.distance_squared(*eye) > 2400.0 * 2400.0 {
        return;
    }
    const BELLS: [([f32; 3], f32); 5] = [
        ([0.0, 0.0, 207.5], 13.5),
        ([-30.0, 0.0, 207.0], 12.2),
        ([30.0, 0.0, 207.0], 12.2),
        ([-53.0, 6.0, 203.8], 9.2),
        ([53.0, 6.0, 203.8], 9.2),
    ];
    const MAT_SHUTTER: [f32; 4] = [0.18, 0.88, 0.0, 0.0];
    const SHUTTER_COL: [f32; 4] = [0.06, 0.06, 0.07, 1.0];

    let cyl_rot = ship.rotation * Quat::from_rotation_x(-FRAC_PI_2);
    let plume_int = cruiser_ops::engine_plume_intensity(ship, time);
    let fc = ship.faction.color();

    for (bi, &(lp, rad)) in BELLS.iter().enumerate() {
        let wp = ship.local_to_world(Vec3::from_array(lp));
        if plume_int > 0.01 {
            let flick = plume_int * (0.92 + 0.10 * (time * 18.0 + bi as f32 * 1.7).sin());
            let cone_len = rad * 2.1 * flick;
            let cone_p = ship.local_to_world(Vec3::new(lp[0], lp[1], lp[2] + cone_len * 0.42));
            let col = [
                lerp(fc[0], 0.92, 0.42),
                lerp(fc[1], 0.96, 0.42),
                lerp(fc[2], 1.0, 0.42),
                0.38,
            ];
            let mat = [0.0, 1.0, 2.6 * flick, 3.0];
            push_inst(
                additive,
                MeshId::Cylinder,
                &cone_p,
                &cyl_rot,
                &[rad * 1.05, cone_len, rad * 1.05],
                &col,
                &mat,
                false,
            );
            if bi == 0 {
                push_light(lights, light_scores, eye, &cone_p, 175.0, &col, 3.8, 0.85);
            }
        } else {
            // Dim/extinguish baked stern engine bells with dark charred shutter caps + weak flicker
            let d = rad * 2.05;
            push_inst(
                opaque,
                MeshId::Cylinder,
                &wp,
                &cyl_rot,
                &[d, 4.2, d],
                &SHUTTER_COL,
                &MAT_SHUTTER,
                false,
            );
            if (time * 9.5 + bi as f32 * 2.3).sin() > 0.62 {
                let ember = [1.0, 0.34, 0.10, 0.55];
                let em = [0.0, 1.0, 1.8, 3.0];
                let er = rad * 0.45;
                let ep = ship.local_to_world(Vec3::new(lp[0], lp[1], lp[2] + 3.0));
                push_inst(
                    additive,
                    MeshId::ExplosionSphere,
                    &ep,
                    &ship.rotation,
                    &[er, er, er],
                    &ember,
                    &em,
                    false,
                );
            }
        }
    }
}

/// overhead lighting, and 4 distinct pulsing Internal Subsystem Cores when near the ship (`< 320m`).
/// Uses zero new Metal shaders/pipelines and zero heap allocations!
#[inline(never)]
fn emit_cruiser_interior_instances(
    ship: &crate::world::CapitalShip,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    if eye.distance_squared(ship.position) > 320.0 * 320.0 {
        return;
    }
    const MAT_FLOOR: [f32; 4] = [0.62, 0.28, 0.0, 14.0];
    const MAT_WALL: [f32; 4] = [0.48, 0.42, 0.0, 2.0];
    const MAT_COVER: [f32; 4] = [0.58, 0.34, 0.0, 15.0];
    const FLOOR_COL: [f32; 4] = [0.16, 0.19, 0.24, 1.0];
    const CEIL_COL: [f32; 4] = [0.13, 0.16, 0.20, 1.0];
    const WALL_COL: [f32; 4] = [0.24, 0.28, 0.34, 1.0];
    const COVER_COL: [f32; 4] = [0.30, 0.34, 0.40, 1.0];
    const CHARRED_COL: [f32; 4] = [0.14, 0.13, 0.13, 1.0];

    let fc = ship.faction.color();
    let rot = ship.rotation;
    let (alert_col, alert_mul, red_alert) = cruiser_ops::interior_light_state(ship, time);

    // 1. Interior floor plates, ceiling slabs, and corridor/chamber walls (skipping hangar bulkheads 0..6)
    for &(mn, mx) in &crate::physics::CRUISER_INTERIOR_WALLS[6..] {
        let (y0, y1, col, mat) = if mx[1] <= -15.4 {
            (-16.7f32, -15.5f32, FLOOR_COL, MAT_FLOOR)
        } else if mn[1] >= -7.6 {
            (-7.5f32, -6.5f32, CEIL_COL, MAT_WALL)
        } else {
            (mn[1], mx[1], WALL_COL, MAT_WALL)
        };
        let center = Vec3::new(
            (mn[0] + mx[0]) * 0.5,
            (y0 + y1) * 0.5,
            (mn[2] + mx[2]) * 0.5,
        );
        let size = [mx[0] - mn[0], y1 - y0, mx[2] - mn[2]];
        let wpos = ship.local_to_world(center);
        push_inst(opaque, MeshId::Cube, &wpos, &rot, &size, &col, &mat, false);
    }

    // 2. Waist-high tactical cover barriers + glowing faction (or red alert) trim strip
    let trim_mat = [0.0, 1.0, if red_alert { 2.4 * alert_mul } else { 1.8 }, 3.0];
    let trim_col = if red_alert {
        [alert_col[0], alert_col[1], alert_col[2], 0.90]
    } else {
        [fc[0], fc[1], fc[2], 0.85]
    };
    for &(mn, mx) in &crate::physics::CRUISER_INTERIOR_COVER {
        let center = Vec3::new(
            (mn[0] + mx[0]) * 0.5,
            (mn[1] + mx[1]) * 0.5,
            (mn[2] + mx[2]) * 0.5,
        );
        let size = [mx[0] - mn[0], mx[1] - mn[1], mx[2] - mn[2]];
        let wpos = ship.local_to_world(center);
        push_inst(
            opaque,
            MeshId::Cube,
            &wpos,
            &rot,
            &size,
            &COVER_COL,
            &MAT_COVER,
            false,
        );
        let tpos = ship.local_to_world(Vec3::new(center.x, mx[1] + 0.06, center.z));
        push_inst(
            additive,
            MeshId::Cube,
            &tpos,
            &rot,
            &[size[0] * 0.88, 0.12, 0.16],
            &trim_col,
            &trim_mat,
            false,
        );
    }

    // 3. Illuminated Doorway Frame Beacons + Overhead Corridor Strip Lights
    const DOOR_BEACONS: [([f32; 3], [f32; 3]); 8] = [
        ([-5.0, -12.0, -22.0], [0.35, 7.0, 0.45]),
        ([5.0, -12.0, -22.0], [0.35, 7.0, 0.45]),
        ([0.0, -8.5, -22.0], [10.4, 0.35, 0.45]),
        ([-5.0, -12.0, 66.0], [0.35, 7.0, 0.45]),
        ([5.0, -12.0, 66.0], [0.35, 7.0, 0.45]),
        ([0.0, -8.5, 66.0], [10.4, 0.35, 0.45]),
        ([-10.0, -8.5, -55.0], [0.45, 0.35, 10.2]),
        ([10.0, -8.5, -55.0], [0.45, 0.35, 10.2]),
    ];
    let door_mat = [0.0, 1.0, 2.4, 3.0];
    for &(lp, ls) in &DOOR_BEACONS {
        let wp = ship.local_to_world(Vec3::from_array(lp));
        push_inst(
            additive,
            MeshId::Cube,
            &wp,
            &rot,
            &ls,
            &trim_col,
            &door_mat,
            false,
        );
    }

    // 3b. Shipboard Interior Props (Crates, Fuel Barrels, Tactical Consoles, Floor Cable Runs)
    // Tucked flush along Hangar Bay, Fore Corridor & Bridge/Engine chamber side bulkheads.
    type CruiserProp = (MeshId, [f32; 3], [f32; 3], f32, u8);
    const CRUISER_PROPS: [CruiserProp; 14] = [
        // Hangar deck side cargo & drums
        (
            MeshId::SupplyCrate,
            [-15.2, -15.5, 18.0],
            [1.6, 1.15, 1.2],
            0.1,
            0,
        ),
        (
            MeshId::SupplyCrate,
            [-15.2, -15.5, 20.0],
            [1.4, 1.0, 1.1],
            -0.12,
            0,
        ),
        (
            MeshId::FuelBarrel,
            [15.4, -15.5, 16.0],
            [1.05, 1.15, 1.05],
            0.0,
            1,
        ),
        (
            MeshId::FuelBarrel,
            [15.4, -15.5, 17.1],
            [1.05, 1.15, 1.05],
            0.4,
            1,
        ),
        (
            MeshId::TechConsole,
            [-15.0, -15.5, -6.0],
            [1.0, 1.0, 1.0],
            -core::f32::consts::FRAC_PI_2,
            2,
        ),
        (
            MeshId::TechConsole,
            [15.0, -15.5, -6.0],
            [1.0, 1.0, 1.0],
            core::f32::consts::FRAC_PI_2,
            2,
        ),
        // Fore corridor & Bridge chamber alcoves
        (
            MeshId::TechConsole,
            [-8.3, -15.5, -42.0],
            [1.0, 1.0, 1.0],
            -core::f32::consts::FRAC_PI_2,
            2,
        ),
        (
            MeshId::SupplyCrate,
            [8.2, -15.5, -42.0],
            [1.45, 1.05, 1.15],
            0.0,
            0,
        ),
        (
            MeshId::TechConsole,
            [-13.2, -15.5, -96.0],
            [1.0, 1.0, 1.0],
            -core::f32::consts::FRAC_PI_2,
            2,
        ),
        (
            MeshId::TechConsole,
            [13.2, -15.5, -96.0],
            [1.0, 1.0, 1.0],
            core::f32::consts::FRAC_PI_2,
            2,
        ),
        // Aft Engine bay supplies & cables
        (
            MeshId::FuelBarrel,
            [-13.4, -15.5, 92.0],
            [1.05, 1.15, 1.05],
            0.2,
            1,
        ),
        (
            MeshId::SupplyCrate,
            [13.2, -15.5, 92.0],
            [1.5, 1.1, 1.2],
            0.15,
            0,
        ),
        (
            MeshId::Cube,
            [-7.6, -15.46, -48.0],
            [0.22, 0.07, 14.0],
            0.0,
            3,
        ),
        (
            MeshId::Cube,
            [7.6, -15.46, 82.0],
            [0.22, 0.07, 12.0],
            0.0,
            3,
        ),
    ];
    let prop_tint = [
        fc[0] * 0.65 + 0.30,
        fc[1] * 0.65 + 0.30,
        fc[2] * 0.65 + 0.30,
        1.0,
    ];
    let cable_col = [0.14, 0.16, 0.20, 1.0];
    for &(mesh, lp, ls, yaw, style) in &CRUISER_PROPS {
        let wp = ship.local_to_world(Vec3::from_array(lp));
        let prot = rot * Quat::from_rotation_y(yaw);
        let (col, mat) = match style {
            0 => (prop_tint, MAT_WALL),
            1 => ([0.78, 0.48, 0.22, 1.0], MAT_COVER),
            2 => (prop_tint, MAT_COVER),
            _ => (cable_col, MAT_WALL),
        };
        push_inst(opaque, mesh, &wp, &prot, &ls, &col, &mat, false);
    }

    // 4. Overhead Corridor Strip Lights & Ambient Interior Point Lights
    const STRIP_LOCALS: [([f32; 3], [f32; 3]); 6] = [
        ([0.0, -7.7, -36.0], [1.4, 0.18, 12.0]),
        ([0.0, -7.7, -64.0], [1.4, 0.18, 12.0]),
        ([0.0, -7.7, -92.0], [8.0, 0.18, 1.4]),
        ([-22.0, -7.7, -55.0], [1.4, 0.18, 12.0]),
        ([22.0, -7.7, -55.0], [1.4, 0.18, 12.0]),
        ([0.0, -7.7, 82.0], [1.4, 0.18, 14.0]),
    ];
    let strip_col = alert_col;
    let strip_mat = [0.0, 1.0, if red_alert { 3.2 * alert_mul } else { 2.1 }, 3.0];
    let light_radius = if red_alert { 46.0 } else { 34.0 };
    let light_intensity = if red_alert { 4.2 * alert_mul } else { 2.6 };
    for &(lp, ls) in &STRIP_LOCALS {
        let wp = ship.local_to_world(Vec3::from_array(lp));
        push_inst(
            additive,
            MeshId::Cube,
            &wp,
            &rot,
            &ls,
            &strip_col,
            &strip_mat,
            false,
        );
        push_light(
            lights,
            light_scores,
            eye,
            &wp,
            light_radius,
            &strip_col,
            light_intensity,
            0.7,
        );
    }

    // 5. Four Distinct Pulsing Internal Subsystem Cores (charred + red emergency blink when destroyed)
    for (si, sub) in ship.subsystems.iter().enumerate() {
        let c_loc = crate::world::CapitalShip::internal_subsystem_local_pos(sub.kind);
        let base_p = ship.local_to_world(Vec3::new(c_loc.x, -14.85, c_loc.z));
        let cap_p = ship.local_to_world(Vec3::new(c_loc.x, -8.15, c_loc.z));
        let mid_p = ship.local_to_world(c_loc);
        let plinth_w = if sub.kind == crate::types::SubsystemKind::Engines {
            7.6
        } else {
            5.0
        };
        let house_col = if sub.destroyed {
            CHARRED_COL
        } else {
            COVER_COL
        };
        push_inst(
            opaque,
            MeshId::Cube,
            &base_p,
            &rot,
            &[plinth_w, 1.3, 5.4],
            &house_col,
            &MAT_COVER,
            false,
        );
        push_inst(
            opaque,
            MeshId::Cube,
            &cap_p,
            &rot,
            &[plinth_w, 1.3, 5.4],
            &house_col,
            &MAT_COVER,
            false,
        );

        if sub.destroyed {
            push_inst(
                opaque,
                MeshId::Cylinder,
                &mid_p,
                &rot,
                &[2.2, 5.4, 2.2],
                &CHARRED_COL,
                &MAT_WALL,
                false,
            );
            if (time * 7.0 + si as f32).sin() > 0.0 {
                let red = [1.0, 0.16, 0.12, 0.92];
                let em = [0.0, 1.0, 3.6, 3.0];
                let warn_p = ship.local_to_world(Vec3::new(c_loc.x, -9.2, c_loc.z));
                push_inst(
                    additive,
                    MeshId::ExplosionSphere,
                    &warn_p,
                    &rot,
                    &[0.8, 0.8, 0.8],
                    &red,
                    &em,
                    false,
                );
                push_light(lights, light_scores, eye, &mid_p, 26.0, &red, 3.2, 0.5);
            }
            continue;
        }

        let pulse = 1.0 + 0.28 * (time * 4.2 + si as f32).sin();
        let hf = clamp(sub.hit_flash * 3.0, 0.0, 1.0);
        let core_rgb = match sub.kind {
            crate::types::SubsystemKind::ShieldGenerator => [0.18, 0.86, 1.0],
            crate::types::SubsystemKind::Turrets => [1.0, 0.68, 0.16],
            crate::types::SubsystemKind::Bridge => [0.24, 0.96, 0.90],
            crate::types::SubsystemKind::Engines => [1.0, 0.46, 0.14],
        };
        let glow = [
            lerp(core_rgb[0], 1.0, hf),
            lerp(core_rgb[1], 1.0, hf),
            lerp(core_rgb[2], 1.0, hf),
            0.92,
        ];
        let em = [0.0, 1.0, 2.8 * pulse + hf * 3.5, 3.0];
        let body_mat = [0.55, 0.30, 1.3 * pulse + hf * 2.5, 2.0];

        match sub.kind {
            crate::types::SubsystemKind::ShieldGenerator => {
                push_inst(
                    opaque,
                    MeshId::Cylinder,
                    &mid_p,
                    &rot,
                    &[2.2, 5.6, 2.2],
                    &glow,
                    &body_mat,
                    false,
                );
                push_inst(
                    additive,
                    MeshId::Cylinder,
                    &mid_p,
                    &rot,
                    &[2.7, 5.2, 2.7],
                    &glow,
                    &em,
                    false,
                );
            }
            crate::types::SubsystemKind::Turrets => {
                for dy in [-1.6f32, 0.0, 1.6] {
                    let bp = ship.local_to_world(Vec3::new(c_loc.x, c_loc.y + dy, c_loc.z));
                    push_inst(
                        opaque,
                        MeshId::Cube,
                        &bp,
                        &rot,
                        &[3.8, 1.05, 3.8],
                        &glow,
                        &body_mat,
                        false,
                    );
                }
                push_inst(
                    additive,
                    MeshId::Cube,
                    &mid_p,
                    &rot,
                    &[4.2, 4.6, 1.4],
                    &glow,
                    &em,
                    false,
                );
            }
            crate::types::SubsystemKind::Bridge => {
                let s = 2.4 + 0.18 * (time * 3.5).sin();
                push_inst(
                    opaque,
                    MeshId::Cylinder,
                    &mid_p,
                    &rot,
                    &[1.2, 5.5, 1.2],
                    &COVER_COL,
                    &MAT_COVER,
                    false,
                );
                push_inst(
                    additive,
                    MeshId::ExplosionSphere,
                    &mid_p,
                    &rot,
                    &[s, s, s],
                    &glow,
                    &em,
                    false,
                );
            }
            crate::types::SubsystemKind::Engines => {
                let blue_core = [0.26, 0.84, 1.0, 0.90];
                for &ox in &[-2.1f32, 2.1f32] {
                    let col_p = ship.local_to_world(Vec3::new(c_loc.x + ox, c_loc.y, c_loc.z));
                    push_inst(
                        opaque,
                        MeshId::Cylinder,
                        &col_p,
                        &rot,
                        &[1.9, 5.6, 1.9],
                        &glow,
                        &body_mat,
                        false,
                    );
                    push_inst(
                        additive,
                        MeshId::Cylinder,
                        &col_p,
                        &rot,
                        &[2.3, 5.1, 2.3],
                        &glow,
                        &em,
                        false,
                    );
                }
                push_inst(
                    additive,
                    MeshId::Cube,
                    &mid_p,
                    &rot,
                    &[5.2, 1.2, 1.2],
                    &blue_core,
                    &em,
                    false,
                );
            }
        }
        push_light(lights, light_scores, eye, &mid_p, 42.0, &glow, 5.2, 0.35);
    }
}

#[inline(never)]
fn class_fire_params(class: InfantryClass) -> (f32, f32, f32) {
    const TABLE: [(f32, f32, f32); 7] = [
        (0.14, 0.072, 4.5),
        (0.095, 0.042, 5.5),
        (0.44, 0.20, 5.0),
        (0.36, 0.13, 3.5),
        (0.115, 0.055, 4.0),
        (0.082, 0.036, 8.0),
        (0.115, 0.056, shields::DOME_SHIELD_COOLDOWN),
    ];
    TABLE[class as usize]
}

struct WeaponSpec {
    kind: ProjectileKind,
    speed: f32,
    dmg: f32,
    splash: f32,
    ttl: f32,
    scale: [f32; 3],
    color: [f32; 4],
    sound: SoundEvent,
}

const SECONDARY_WEAPONS: [WeaponSpec; 4] = [
    WeaponSpec {
        kind: ProjectileKind::Grenade,
        speed: 36.0,
        dmg: 120.0,
        splash: 10.5,
        ttl: 1.8,
        scale: [0.6, 0.6, 0.6],
        color: [1.0, 0.62, 0.16, 1.0],
        sound: SoundEvent::MissileLaunch,
    },
    WeaponSpec {
        kind: ProjectileKind::Rocket,
        speed: 195.0,
        dmg: 165.0,
        splash: 11.0,
        ttl: 3.2,
        scale: [0.95, 0.95, 2.2],
        color: [1.0, 0.56, 0.15, 1.0],
        sound: SoundEvent::MissileLaunch,
    },
    WeaponSpec {
        kind: ProjectileKind::SniperBolt,
        speed: 540.0,
        dmg: 140.0,
        splash: 0.0,
        ttl: 2.4,
        scale: [0.9, 0.9, 3.6],
        color: [0.45, 1.0, 0.92, 1.0],
        sound: SoundEvent::SniperFire,
    },
    WeaponSpec {
        kind: ProjectileKind::EmpRocket,
        speed: 235.0,
        dmg: 125.0,
        splash: 8.5,
        ttl: 3.0,
        scale: [0.88, 0.88, 2.0],
        color: [0.24, 0.92, 1.0, 1.0],
        sound: SoundEvent::MissileLaunch,
    },
];

const fn player_secondary_weapon(class: InfantryClass) -> Option<&'static WeaponSpec> {
    match class {
        InfantryClass::Trooper => Some(&SECONDARY_WEAPONS[0]),
        InfantryClass::Heavy => Some(&SECONDARY_WEAPONS[1]),
        InfantryClass::Marksman => Some(&SECONDARY_WEAPONS[2]),
        InfantryClass::Jet => Some(&SECONDARY_WEAPONS[3]),
        InfantryClass::Engineer | InfantryClass::Infiltrator | InfantryClass::Aegis => None,
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn spawn_weapon_proj_splash(
    world: &mut World,
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    s: &WeaponSpec,
    dmg_mul: f32,
    splash_mul: f32,
    homing_target: Option<LockTarget>,
) {
    world.spawn_projectile(Projectile {
        position,
        origin: position,
        velocity,
        faction,
        kind: s.kind,
        owner_is_player: true,
        source: ProjectileSource::SelfPlayer,
        damage: s.dmg * dmg_mul,
        splash_radius: s.splash * splash_mul,
        ttl: s.ttl,
        max_ttl: s.ttl,
        scale: Vec3::from_array(s.scale),
        color: s.color,
        homing_target,
    });
}

#[inline(never)]
fn emit_blast_door_and_hangar_visuals(
    arch: &crate::world::ArchitectureWorld,
    time: f32,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    const LEAF_COL: [f32; 4] = [0.32, 0.35, 0.40, 1.0];
    const LEAF_MAT: [f32; 4] = [0.68, 0.34, 0.0, 2.0];
    const GLOW_MAT: [f32; 4] = [0.0, 0.9, 2.6, 3.0];

    for door in &arch.blast_doors {
        let hw = door.opening_width * 0.5;
        let clear_half = hw * smoothstep(0.0, 1.0, door.open_frac);
        let leaf_w = (hw - clear_half).max(0.0);
        let y_mid = door.center.y + door.door_height * 0.5;
        let pulse = 0.65 + 0.35 * (time * 12.0).sin();
        let status_col = match door.state {
            crate::world::BlastDoorState::Closed => [1.0, 0.18, 0.14, 1.0],
            crate::world::BlastDoorState::Open => [0.20, 0.96, 0.78, 1.0],
            _ => [pulse, 0.72 * pulse, 0.12 * pulse, 1.0],
        };
        let bars: [(f32, f32, f32, f32, f32, bool); 5] = [
            (
                0.0,
                door.opening_width - 0.35,
                door.center.y + door.door_height - 0.10,
                0.22,
                door.thickness + 0.32,
                false,
            ),
            (
                -(clear_half + leaf_w * 0.5),
                leaf_w,
                y_mid,
                door.door_height - 0.08,
                door.thickness,
                true,
            ),
            (
                clear_half + leaf_w * 0.5,
                leaf_w,
                y_mid,
                door.door_height - 0.08,
                door.thickness,
                true,
            ),
            (
                -(clear_half + 0.09),
                0.14,
                y_mid,
                door.door_height - 0.35,
                door.thickness + 0.12,
                false,
            ),
            (
                clear_half + 0.09,
                0.14,
                y_mid,
                door.door_height - 0.35,
                door.thickness + 0.12,
                false,
            ),
        ];
        let count = if leaf_w > 0.06 { 5 } else { 1 };
        for &(s_off, s_w, yc, h, t, is_leaf) in &bars[..count] {
            let (pos, sc) = if door.axis_x {
                (
                    Vec3::new(door.center.x + s_off, yc, door.center.z),
                    [s_w, h, t],
                )
            } else {
                (
                    Vec3::new(door.center.x, yc, door.center.z + s_off),
                    [t, h, s_w],
                )
            };
            push_inst(
                opaque,
                MeshId::Cube,
                &pos,
                &Quat::IDENTITY,
                &sc,
                if is_leaf { &LEAF_COL } else { &status_col },
                if is_leaf { &LEAF_MAT } else { &GLOW_MAT },
                is_leaf,
            );
        }
    }

    for bay in arch.hangar_bays.iter().flatten() {
        let fc = bay.faction.color();
        push_inst(
            additive,
            MeshId::Cube,
            &bay.mouth_center,
            &Quat::IDENTITY,
            &[bay.mouth_half_w * 2.0, bay.mouth_half_h * 2.0, 0.20],
            &[fc[0], fc[1], fc[2], 0.11],
            &[0.0, 0.2, 1.15, 3.0],
            false,
        );
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_inst(
    dst: &mut Vec<RenderInstance>,
    mesh: MeshId,
    pos: &Vec3,
    rot: &Quat,
    scale: &[f32; 3],
    color: &[f32; 4],
    mat: &[f32; 4],
    shadow: bool,
) {
    dst.push(RenderInstance::new(
        mesh,
        Mat4::from_scale_rotation_translation(Vec3::from_array(*scale), *rot, *pos),
        *color,
        *mat,
        shadow,
    ));
}

/// Maintains up to 32 highest-priority (lowest weighted distance^2) point lights in-place
/// without instantiating `slice::sort_by` (~3.6 KiB code-size savings + zero scratch allocation).
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_light(
    dst: &mut Vec<PointLight>,
    scores: &mut [f32; 32],
    eye: &Vec3,
    pos: &Vec3,
    radius: f32,
    col: &[f32; 4],
    intensity: f32,
    weight: f32,
) {
    let score = pos.distance_squared(*eye) * weight;
    let light = PointLight::new(*pos, radius, [col[0], col[1], col[2]], intensity);
    let len = dst.len();
    if len < 32 {
        scores[len] = score;
        dst.push(light);
    } else {
        let mut worst = 0usize;
        for (i, &s) in scores.iter().enumerate().skip(1) {
            if s > scores[worst] {
                worst = i;
            }
        }
        if score < scores[worst] {
            scores[worst] = score;
            dst[worst] = light;
        }
    }
}

/// Emits a Hover Tank's hull (`chassis_faction` tint), independent rotating/pitching plasma
/// turret, recoiling heavy cannon barrel, twin coaxial pods, muzzle flash flare & repulsor glow.
#[inline(never)]
fn emit_hover_tank_instances(
    tank: &HoverTank,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    const MAT_TANK: [f32; 4] = [0.58, 0.34, 0.0, 15.0];
    const MAT_METAL: [f32; 4] = [0.68, 0.28, 0.0, 15.0];
    const TANK_TINTS: [[f32; 4]; 3] = [
        [0.70, 0.84, 0.98, 1.0],
        [0.58, 0.44, 0.46, 1.0],
        [0.76, 0.76, 0.76, 1.0],
    ];
    const DARK_METAL: [f32; 4] = [0.24, 0.26, 0.30, 1.0];
    const GUN_METAL: [f32; 4] = [0.38, 0.41, 0.46, 1.0];

    let tspec = vehicle_specs::tank_spec(tank.chassis_faction);
    let bob = (time * 2.6 + tank.id as f32).sin() * 0.14;
    let ripple = (time * 1.9 + tank.id as f32).sin() * 0.022;
    let hull_col = apply_hit_flash(TANK_TINTS[tank.chassis_faction as usize], tank.hit_flash);
    let accent_col = apply_hit_flash(
        [
            hull_col[0] * 0.82,
            hull_col[1] * 0.82,
            hull_col[2] * 0.85,
            1.0,
        ],
        tank.hit_flash,
    );
    let tpos = tank.position + Vec3::new(0.0, bob, 0.0);
    let hull_rot = Quat::from_euler_yxz(
        tank.yaw,
        clamp(tank.slope_pitch + ripple, -0.36, 0.36),
        clamp(tank.slope_roll + tank.visual_bank, -0.34, 0.34),
    );

    // 1. Sloped Armored Repulsor Hull (`chassis_faction` tint & asymmetric scale)
    push_inst(
        opaque,
        MeshId::HoverTank,
        &tpos,
        &hull_rot,
        &tspec.hull_scale,
        &hull_col,
        &MAT_TANK,
        true,
    );

    // 2. Articulated Turret Housing (tracks `turret_yaw` independently on hull's turret ring)
    let turret_base = tpos + hull_rot.mul_vec3(Vec3::new(0.0, 2.48, 0.22));
    let rel_tyaw = wrap_angle_rad(tank.turret_yaw - tank.yaw);
    let turret_rot = hull_rot * Quat::from_rotation_y(rel_tyaw);
    let cannon_rot = Quat::from_euler_yxz(tank.turret_yaw, tank.turret_pitch, 0.0);
    let cyl_to_neg_z = Quat::from_rotation_x(-PI * 0.5);
    let recoil_frac = clamp(tank.recoil_timer / 0.24, 0.0, 1.0);
    let recoil_kick = recoil_frac * 0.68;

    // Main turret body + rear bustle + commander cupola + twin coax cheek pods
    let turret_center = turret_base + turret_rot.mul_vec3(Vec3::new(0.0, 0.0, 0.12));
    push_inst(
        opaque,
        MeshId::Cube,
        &turret_center,
        &turret_rot,
        &[2.55, 0.82, 3.35],
        &hull_col,
        &MAT_TANK,
        true,
    );
    let bustle_pos = turret_base + turret_rot.mul_vec3(Vec3::new(0.0, 0.14, 1.48));
    push_inst(
        opaque,
        MeshId::Cube,
        &bustle_pos,
        &turret_rot,
        &[2.10, 0.62, 1.15],
        &accent_col,
        &MAT_TANK,
        true,
    );
    let cupola_pos = turret_base + turret_rot.mul_vec3(Vec3::new(0.0, 0.58, 0.52));
    push_inst(
        opaque,
        MeshId::Cylinder,
        &cupola_pos,
        &turret_rot,
        &[1.06, 0.36, 1.06],
        &GUN_METAL,
        &MAT_METAL,
        true,
    );
    for &side in &[-1.54f32, 1.54] {
        let pod_pos = turret_base + turret_rot.mul_vec3(Vec3::new(side, -0.02, -0.15));
        push_inst(
            opaque,
            MeshId::Cube,
            &pod_pos,
            &turret_rot,
            &[0.54, 0.56, 1.78],
            &GUN_METAL,
            &MAT_METAL,
            true,
        );
        let coax_pos = turret_base + cannon_rot.mul_vec3(Vec3::new(side, 0.0, -1.65));
        let coax_rot = cannon_rot * cyl_to_neg_z;
        push_inst(
            opaque,
            MeshId::Cylinder,
            &coax_pos,
            &coax_rot,
            &[0.18, 1.25, 0.18],
            &DARK_METAL,
            &MAT_METAL,
            true,
        );
    }

    // 3. Gyro-Stabilized Pitching Heavy Plasma Cannon + Recoil + Muzzle Brake
    let mantlet_pos = turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -1.72));
    push_inst(
        opaque,
        MeshId::Cube,
        &mantlet_pos,
        &cannon_rot,
        &[0.98, 0.66, 0.96],
        &DARK_METAL,
        &MAT_METAL,
        true,
    );
    let barrel_rot = cannon_rot * cyl_to_neg_z;
    let barrel_pos = turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -3.72 + recoil_kick));
    push_inst(
        opaque,
        MeshId::Cylinder,
        &barrel_pos,
        &barrel_rot,
        &[0.48, 3.85, 0.48],
        &GUN_METAL,
        &MAT_METAL,
        true,
    );
    let brake_pos = turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -5.62 + recoil_kick));
    push_inst(
        opaque,
        MeshId::Cylinder,
        &brake_pos,
        &barrel_rot,
        &[0.64, 0.55, 0.64],
        &DARK_METAL,
        &MAT_METAL,
        true,
    );

    // 4. Active Faction Repulsor Hover Glow, Boost Thrusters & Glowing Plasma Cannon Rails
    let glow_col = if tank.faction == Faction::Vanguard {
        [0.24, 0.88, 1.0, 0.86]
    } else {
        [1.0, 0.32, 0.18, 0.86]
    };
    let active_mul = if tank.pilot == PilotKind::Parked {
        0.45
    } else if tank.boosting {
        1.55
    } else {
        1.0
    };
    let rep_mat = [0.0, 1.0, 2.4 * active_mul, 3.0];
    if eye.distance_squared(tpos) < 320.0 * 320.0 {
        vehicle_specs::emit_tank_class_attachments(
            tank,
            tpos,
            hull_rot,
            turret_rot,
            cannon_rot,
            recoil_kick,
            time,
            hull_col,
            active_mul,
            opaque,
            additive,
        );
    }
    let rail_pos = turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -3.75 + recoil_kick));
    push_inst(
        additive,
        MeshId::Cube,
        &rail_pos,
        &cannon_rot,
        &[0.62, 0.12, 2.65],
        &glow_col,
        &rep_mat,
        false,
    );
    for &side in &[-2.65f32, 2.65] {
        let cushion = tpos + hull_rot.mul_vec3(Vec3::new(side, 0.24, 0.10));
        push_inst(
            additive,
            MeshId::Cube,
            &cushion,
            &hull_rot,
            &[0.72, 0.14, 5.4],
            &glow_col,
            &rep_mat,
            false,
        );
    }
    if tank.pilot != PilotKind::Parked {
        let spd_f = clamp(tank.velocity.xz().length() / 28.0, 0.15, 1.5);
        let plume = (0.14 + 0.16 * spd_f)
            * if tank.boosting { 1.45 } else { 1.0 }
            * (1.0 + 0.10 * (time * 34.0 + tank.id as f32).sin());
        let tmat = [0.0, 1.0, if tank.boosting { 3.8 } else { 2.2 }, 3.0];
        for &side in &[-0.92f32, 0.92] {
            let epos = tpos + hull_rot.mul_vec3(Vec3::new(side, 1.38, 4.78 + plume * 2.4));
            push_inst(
                additive,
                MeshId::BlasterBolt,
                &epos,
                &hull_rot,
                &[0.36, 0.26, plume],
                &glow_col,
                &tmat,
                false,
            );
        }
    }

    // 5. Heavy Plasma Cannon Muzzle Flash Flare + Dynamic Light
    if tank.muzzle_flash_timer > 0.0 {
        let ff = clamp(tank.muzzle_flash_timer / 0.095, 0.0, 1.0);
        let fs = 0.65 + 0.45 * ff;
        let muzzle_pos =
            turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -6.05 + recoil_kick));
        let fmat = [0.0, 1.0, 4.8 * ff, 3.0];
        push_inst(
            additive,
            MeshId::ExplosionSphere,
            &muzzle_pos,
            &cannon_rot,
            &[0.56 * fs, 0.56 * fs, 1.15 * fs],
            &glow_col,
            &fmat,
            false,
        );
        push_light(
            lights,
            light_scores,
            eye,
            &muzzle_pos,
            34.0,
            &glow_col,
            7.5 * ff,
            0.6,
        );
    }
    if tank.pilot == PilotKind::Player {
        let under = tpos + Vec3::new(0.0, -0.4, 0.0);
        push_light(
            lights,
            light_scores,
            eye,
            &under,
            16.0,
            &glow_col,
            if tank.boosting { 2.4 } else { 1.2 },
            1.0,
        );
    }
}

#[inline(never)]
fn trooper_armor_color(faction: Faction, class: InfantryClass) -> [f32; 4] {
    const COLORS: [[f32; 4]; 14] = [
        [0.84, 0.92, 1.0, 1.0],
        [0.68, 0.84, 1.0, 1.0],
        [0.78, 0.90, 0.96, 1.0],
        [0.88, 0.86, 0.72, 1.0],
        [0.36, 0.88, 1.0, 1.0],
        [0.24, 0.30, 0.42, 1.0],
        [0.44, 0.76, 0.98, 1.0],
        [0.70, 0.42, 0.44, 1.0],
        [0.62, 0.34, 0.36, 1.0],
        [0.54, 0.44, 0.48, 1.0],
        [0.64, 0.52, 0.42, 1.0],
        [0.94, 0.44, 0.24, 1.0],
        [0.28, 0.20, 0.26, 1.0],
        [0.48, 0.22, 0.26, 1.0],
    ];
    match faction {
        Faction::Vanguard => COLORS[class as usize],
        Faction::Dominion => COLORS[7 + class as usize],
        Faction::Neutral => [0.82, 0.80, 0.74, 1.0],
    }
}

/// Emits a hierarchically anchored procedural trooper rig (upper/lower yaw split, breathing,
/// stride bounce, sprint lean, strafe tilt, landing squash, hit flinch, 360-deg combat roll,
/// airborne tuck + glowing cyan jetpack plumes, rifle recoil kick + additive muzzle flash,
/// plus zero-shader shimmering holographic additive cloak rendering for Infiltrators).
#[inline(never)]
fn emit_trooper_instances(
    t: &Trooper,
    time: f32,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    const MAT_ARMOR: [f32; 4] = [0.26, 0.40, 0.0, 15.0];
    const MAT_RIFLE: [f32; 4] = [0.62, 0.30, 0.0, 15.0];
    const RIFLE_COL: [f32; 4] = [0.42, 0.45, 0.50, 1.0];
    const PACK_COL: [f32; 4] = [0.78, 0.84, 0.92, 1.0];
    const JET_COL: [f32; 4] = [0.22, 0.92, 1.0, 0.90];
    const JET_CORE_COL: [f32; 4] = [0.80, 0.98, 1.0, 0.96];
    const JET_MAT: [f32; 4] = [0.0, 1.0, 4.2, 3.0];
    const JET_CORE_MAT: [f32; 4] = [0.0, 1.0, 5.4, 3.0];
    const ONE3: [f32; 3] = [1.0, 1.0, 1.0];
    const LEG_SC: [f32; 3] = [1.0, 2.05, 1.0];
    const ARM_SC: [f32; 3] = [0.84, 1.42, 0.84];

    let cloaked = t.is_cloaked();
    let shimmer = 0.5 + 0.5 * (time * 14.0 + t.id as f32).sin();
    let cloak_alpha = lerp(0.14, 0.22, shimmer);
    let cloak_col = if t.faction == Faction::Dominion {
        [0.95, 0.42, 0.52, cloak_alpha]
    } else {
        [0.38, 0.84, 1.0, cloak_alpha]
    };
    let cloak_mat = [0.0, 0.2, 1.15 + 0.35 * shimmer, 3.0];

    let base_color = trooper_armor_color(t.faction, t.class);
    let armor_color = if cloaked {
        cloak_col
    } else {
        apply_hit_flash(base_color, t.hit_flash)
    };
    let limb_color = if cloaked {
        cloak_col
    } else {
        apply_hit_flash(
            [
                base_color[0] * 0.86,
                base_color[1] * 0.86,
                base_color[2] * 0.88,
                1.0,
            ],
            t.hit_flash,
        )
    };
    let rifle_color = if cloaked { cloak_col } else { RIFLE_COL };
    let body_mat = if cloaked { cloak_mat } else { MAT_ARMOR };
    let rifle_mat = if cloaked { cloak_mat } else { MAT_RIFLE };
    let cast_shadow = !cloaked;
    let is_jet = t.class == InfantryClass::Jet;
    let scale_w = match t.class {
        InfantryClass::Heavy => 1.12,
        InfantryClass::Aegis => 1.16,
        InfantryClass::Infiltrator => 0.93,
        _ => 1.0,
    };

    let horiz_speed = Vec2::new(t.velocity.x, t.velocity.z).length();
    let speed_frac = clamp(horiz_speed / 12.0, 0.0, 1.35);
    let is_moving = horiz_speed > 0.35;
    let air_dashing = t.dodge_timer > 0.0 && !t.grounded && is_jet;
    let rolling = t.dodge_timer > 0.0 && !air_dashing;

    let stride_bob = if t.grounded && is_moving && !rolling {
        t.walk_phase.sin().abs() * 0.062 * speed_frac.min(1.0)
    } else {
        0.0
    };
    let breath = if t.grounded && !is_moving && !rolling {
        (time * 2.4 + t.id as f32).sin() * 0.018
    } else {
        0.0
    };
    let pelvis_y = 0.94 + stride_bob + breath - clamp(t.landing_squash, 0.0, 1.0) * 0.14;

    let fwd_vel = t.velocity.dot(t.forward_horizontal());
    let strafe_vel = t.velocity.dot(t.right_horizontal());
    let sprint_lean = if air_dashing {
        -0.36
    } else if t.jet_active && !rolling {
        lerp(-0.10, -0.28, clamp(fwd_vel / 12.0, 0.0, 1.0))
    } else if t.sprinting {
        -0.24
    } else if is_moving && t.grounded {
        -0.07 * speed_frac.min(1.0)
    } else if !t.grounded {
        -0.10
    } else {
        0.0
    };
    let roll_max = if t.jet_active && !rolling { 0.18 } else { 0.11 };
    let strafe_roll = clamp(-strafe_vel * (roll_max / 12.0), -roll_max, roll_max);
    let flinch_pitch = clamp(t.hit_flash * 4.5, 0.0, 1.0) * 0.16;

    let mut legs_rot = if t.jet_active && !rolling {
        Quat::from_euler_yxz(t.legs_yaw, sprint_lean * 0.45, strafe_roll * 0.55)
    } else {
        Quat::from_rotation_y(t.legs_yaw)
    };
    let mut torso_rot = Quat::from_euler_yxz(t.yaw, sprint_lean + flinch_pitch, strafe_roll);
    let mut aim_rot = Quat::from_euler_yxz(t.yaw, t.pitch, strafe_roll * 0.35);
    let mut torso_pos = t.position + Vec3::new(0.0, pelvis_y, 0.0);
    let mut pelvis_anchor = t.position + Vec3::new(0.0, pelvis_y - 0.02, 0.0);

    // Rigid-body 360-deg combat dodge roll: transform parent frames once so every child stays 100% attached!
    if rolling {
        let u = clamp(1.0 - t.dodge_timer / 0.42, 0.0, 1.0);
        let dir = if t.dodge_dir.length_squared() > 1e-4 {
            t.dodge_dir.normalize_or_zero()
        } else {
            t.forward_horizontal()
        };
        let roll_axis = Vec3::Y.cross(dir).normalize_or_zero();
        let rq = if roll_axis.length_squared() > 1e-6 {
            Quat::from_axis_angle(roll_axis, smoothstep(0.0, 1.0, u) * TAU)
        } else {
            Quat::IDENTITY
        };
        let pivot = t.position + Vec3::new(0.0, 0.72 - 0.16 * (u * PI).sin(), 0.0);
        torso_pos = pivot + rq.mul_vec3(torso_pos - pivot);
        pelvis_anchor = pivot + rq.mul_vec3(pelvis_anchor - pivot);
        torso_rot = rq * torso_rot;
        aim_rot = rq * aim_rot;
        legs_rot = rq * legs_rot;
    }

    let body_dst: &mut Vec<RenderInstance> = if cloaked { additive } else { opaque };

    // 1. Torso & 2. Helmet (anchored to torso collar)
    push_inst(
        body_dst,
        MeshId::TrooperBody,
        &torso_pos,
        &torso_rot,
        &[scale_w, 1.0, scale_w],
        &armor_color,
        &body_mat,
        cast_shadow,
    );
    let head_pos = torso_pos + torso_rot.mul_vec3(Vec3::new(0.0, 0.66, 0.0));
    push_inst(
        body_dst,
        MeshId::TrooperHead,
        &head_pos,
        &aim_rot,
        &ONE3,
        &armor_color,
        &body_mat,
        cast_shadow,
    );

    // 2b. Jet Specialist twin boosted dorsal thruster pack pods
    if is_jet && !cloaked {
        for side in [-0.15f32, 0.15] {
            let pod_pos = torso_pos + torso_rot.mul_vec3(Vec3::new(side, 0.30, 0.31));
            let pod_rot = torso_rot * Quat::from_rotation_z(side.signum() * 0.12);
            push_inst(
                body_dst,
                MeshId::Cylinder,
                &pod_pos,
                &pod_rot,
                &[0.14, 0.44, 0.14],
                &PACK_COL,
                &MAT_RIFLE,
                true,
            );
        }
    }

    // 3. Legs & 4. Arms (4 articulated limbs through one unified loop)
    let (left_leg, right_leg) = if rolling {
        (0.85, 0.62)
    } else if t.jet_active {
        let osc = 0.06 * (time * 9.0 + t.id as f32).sin();
        (-0.22 + osc, -0.34 - osc)
    } else if !t.grounded {
        (0.40, -0.24)
    } else if is_moving {
        let s = t.walk_phase.sin() * clamp(speed_frac, 0.28, 1.15) * 0.58;
        (s, -s)
    } else {
        (0.17, -0.14)
    };
    let recoil_frac = clamp(t.recoil_timer / 0.12, 0.0, 1.0);
    let arm_sway = if t.grounded && is_moving && !rolling {
        t.walk_phase.sin() * 0.08 * speed_frac.min(1.0)
    } else {
        0.0
    };
    let limbs: [(bool, f32, f32, f32, f32, f32); 4] = [
        (false, -0.17, 0.0, 0.0, left_leg, 0.034),
        (false, 0.17, 0.0, 0.0, right_leg, -0.034),
        (
            true,
            -0.30 * scale_w,
            0.46,
            0.22,
            0.94 + t.pitch * 0.65 + recoil_frac * 0.10 + arm_sway,
            0.0,
        ),
        (
            true,
            0.30 * scale_w,
            0.46,
            -0.08,
            1.14 + t.pitch * 0.80 + recoil_frac * 0.12 - arm_sway,
            0.0,
        ),
    ];
    for &(is_arm, sx, sy, lyaw, lpitch, lroll) in &limbs {
        let (base_p, base_r, sc) = if is_arm {
            (torso_pos, torso_rot, &ARM_SC)
        } else {
            (pelvis_anchor, legs_rot, &LEG_SC)
        };
        let pos = base_p + base_r.mul_vec3(Vec3::new(sx, sy, 0.0));
        let rot = base_r * Quat::from_euler_yxz(lyaw, lpitch, lroll);
        push_inst(
            body_dst,
            MeshId::TrooperLimb,
            &pos,
            &rot,
            sc,
            &limb_color,
            &body_mat,
            cast_shadow,
        );
    }

    // 5. Blaster Rifle (anchored to torso with recoil kickback & muzzle pitch rise)
    const RIFLE_SCALES: [[f32; 3]; 7] = [
        ONE3,
        [1.22, 1.18, 1.15],
        [0.95, 0.95, 1.38],
        ONE3,
        [0.96, 0.96, 0.94],
        [0.88, 0.88, 0.86],
        [1.04, 1.02, 1.06],
    ];
    let rifle_scale = RIFLE_SCALES[t.class as usize];
    let rifle_pos = torso_pos
        + torso_rot.mul_vec3(Vec3::new(0.24 * scale_w, 0.28, -0.34 + recoil_frac * 0.085));
    let rifle_rot = aim_rot * Quat::from_rotation_x(recoil_frac * 0.095);
    push_inst(
        body_dst,
        MeshId::TrooperRifle,
        &rifle_pos,
        &rifle_rot,
        &rifle_scale,
        &rifle_color,
        &rifle_mat,
        cast_shadow,
    );

    // 5b. Directional Forearm Riot Shield (PRD 039: Heavy, Cruiser Marines, Aegis Warden)
    shields::emit_riot_shield_instance(
        t, torso_pos, torso_rot, aim_rot, scale_w, rolling, cloaked, opaque, additive,
    );

    // 6. Crisp Additive Muzzle Flash Flare at barrel tip (`z = -0.76 * rifle_scale[2]`)
    if t.muzzle_flash_timer > 0.0 && !rolling {
        let ff = clamp(t.muzzle_flash_timer / 0.055, 0.0, 1.0);
        let flash_pos = rifle_pos
            + rifle_rot.mul_vec3(Vec3::new(
                0.0,
                0.022 * rifle_scale[1],
                -0.76 * rifle_scale[2],
            ));
        let flash_col = if t.faction == Faction::Vanguard {
            [0.32, 0.94, 1.0, 0.92]
        } else {
            [1.0, 0.36, 0.20, 0.92]
        };
        let flash_mat = [0.0, 1.0, 4.6 * ff, 3.0];
        let fs = 0.65 + 0.35 * ff;
        push_inst(
            additive,
            MeshId::ExplosionSphere,
            &flash_pos,
            &rifle_rot,
            &[0.17 * fs, 0.17 * fs, 0.34 * fs],
            &flash_col,
            &flash_mat,
            false,
        );
    }

    // 7. Twin Inverted-Cone Cyan Jetpack Exhaust Plumes + Nozzle Core Glows
    if t.jet_active && !rolling {
        let (plume_r, base_len, amp, core_r) = if is_jet {
            (0.24f32, 0.96f32, 0.14f32, 0.11f32)
        } else {
            (0.18, 0.73, 0.10, 0.08)
        };
        let plume_len = base_len + amp * (time * 42.0 + t.id as f32).sin();
        for side in [-0.125f32, 0.125] {
            let splay = side.signum() * 0.10;
            let local_rot = Quat::from_rotation_z(splay) * Quat::from_rotation_x(2.74);
            let exhaust_local = local_rot.mul_vec3(Vec3::Y);
            let base_local = Vec3::new(side * scale_w, 0.08, 0.34);
            let center_world =
                torso_pos + torso_rot.mul_vec3(base_local + exhaust_local * (plume_len * 0.5));
            let plume_rot = torso_rot * local_rot;
            push_inst(
                additive,
                MeshId::Cone,
                &center_world,
                &plume_rot,
                &[plume_r, plume_len, plume_r],
                &JET_COL,
                &JET_MAT,
                false,
            );
            let core_world = torso_pos + torso_rot.mul_vec3(Vec3::new(side * scale_w, 0.125, 0.33));
            push_inst(
                additive,
                MeshId::ExplosionSphere,
                &core_world,
                &torso_rot,
                &[core_r, core_r, core_r],
                &JET_CORE_COL,
                &JET_CORE_MAT,
                false,
            );
        }
    }
}

#[inline]
fn wrap_angle_rad(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

/// Smoothly aligns a trooper's lower-body `legs_yaw` toward horizontal movement direction
/// (clamped within `+-0.95 rad` of upper-body `yaw`) and returns to `yaw` when stationary.
#[inline(never)]
fn update_trooper_legs_yaw(t: &mut Trooper, dt: f32) {
    let horiz = Vec2::new(t.velocity.x, t.velocity.z);
    let desired = if horiz.length_squared() > 0.25 {
        let move_yaw = (-horiz.x).atan2(-horiz.y);
        let rel = wrap_angle_rad(move_yaw - t.yaw);
        // If backpedaling (> 115 deg off aim), keep hips facing forward-mirrored rather than twisting 180
        let clamped_rel = if rel.abs() > 2.0 {
            clamp(wrap_angle_rad(rel + PI), -0.85, 0.85)
        } else {
            clamp(rel, -0.95, 0.95)
        };
        t.yaw + clamped_rel
    } else {
        t.yaw
    };
    let diff = wrap_angle_rad(desired - t.legs_yaw);
    t.legs_yaw = wrap_angle_rad(t.legs_yaw + diff * clamp(dt * 11.0, 0.0, 1.0));
}

#[inline(never)]
fn apply_hit_flash(base: [f32; 4], flash: f32) -> [f32; 4] {
    if flash <= 0.001 {
        return base;
    }
    let t = clamp(flash * 3.0, 0.0, 0.85);
    [
        lerp(base[0], 1.0, t),
        lerp(base[1], 0.92, t),
        lerp(base[2], 0.82, t),
        base[3],
    ]
}

fn read_class_hotkey(input: &InputState, faction: Faction) -> Option<InfantryClass> {
    let slot = if input.just_pressed(Key::Num1) {
        0
    } else if input.just_pressed(Key::Num2) {
        1
    } else if input.just_pressed(Key::Num3) {
        2
    } else if input.just_pressed(Key::Num4) {
        3
    } else if input.just_pressed(Key::Num5) {
        4
    } else if input.just_pressed(Key::Num6) {
        5
    } else {
        return None;
    };
    Some(shields::class_for_slot(faction, slot))
}

/// Computes signed clockwise bearing in radians (`0` = ahead, `+PI/2` = right, `+-PI` = behind, `-PI/2` = left).
#[inline]
pub(crate) fn relative_bearing_xz(world_dir_xz: Vec2, fwd_xz: Vec3, right_xz: Vec3) -> f32 {
    let fwd_comp = world_dir_xz.x * fwd_xz.x + world_dir_xz.y * fwd_xz.z;
    let right_comp = world_dir_xz.x * right_xz.x + world_dir_xz.y * right_xz.z;
    right_comp.atan2(fwd_comp)
}

struct RadarCtx {
    ref_pos: Vec3,
    fwd_xz: Vec3,
    right_xz: Vec3,
    max_sq: f32,
}

#[inline(never)]
fn push_radar_blip(
    blips: &mut Vec<RadarBlip>,
    ctx: &RadarCtx,
    world_pos: &Vec3,
    faction: Faction,
    kind: RadarBlipKind,
) {
    let d = *world_pos - ctx.ref_pos;
    if d.x * d.x + d.z * d.z > ctx.max_sq {
        return;
    }
    blips.push(RadarBlip {
        rel_x: d.x * ctx.right_xz.x + d.z * ctx.right_xz.z,
        rel_z: -(d.x * ctx.fwd_xz.x + d.z * ctx.fwd_xz.z),
        rel_y: d.y,
        faction,
        kind,
    });
}

#[inline(never)]
fn push_alert(dst: &mut Vec<CombatAlert>, text: &'static str, severity: AlertSeverity, pulse: f32) {
    if dst.len() < 3 {
        dst.push(CombatAlert {
            text,
            severity,
            pulse,
        });
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_offscreen(
    dst: &mut Vec<OffscreenMarker>,
    view_proj: &Mat4,
    axes: &[Vec3; 3],
    world_pos: &Vec3,
    faction: Faction,
    kind: OffscreenMarkerKind,
    label: &'static str,
    distance_m: f32,
) -> bool {
    let Some(angle_rad) = offscreen_angle(view_proj, axes[0], axes[1], axes[2], *world_pos) else {
        return false;
    };
    if dst.len() < 4 {
        dst.push(OffscreenMarker {
            angle_rad,
            faction,
            kind,
            label,
            distance_m,
        });
    }
    true
}

/// Returns `Some(angle_rad)` (clockwise from top) if `world_pos` lies outside the central screen
/// margin (`[0.06..0.94] x [0.10..0.90]`) or behind the camera; returns `None` when on-screen.
pub(crate) fn offscreen_angle(
    view_proj: &Mat4,
    cam_eye: Vec3,
    cam_right: Vec3,
    cam_fwd: Vec3,
    world_pos: Vec3,
) -> Option<f32> {
    if let Some(sp) = world_to_screen(view_proj, world_pos, 1.0, 1.0) {
        if (0.06..=0.94).contains(&sp.x) && (0.10..=0.90).contains(&sp.y) {
            return None;
        }
        let dx = sp.x - 0.5;
        let dy = sp.y - 0.5;
        return Some(dx.atan2(-dy));
    }
    let rel = world_pos - cam_eye;
    let rx = rel.dot(cam_right);
    let rz = rel.dot(cam_fwd).min(-1e-4);
    Some(rx.atan2(rz))
}

const fn cp_short_label(cp_id: usize) -> &'static str {
    const LABELS: [&str; 9] = [
        "CP A", "CP B", "CP C", "CP D", "CP E", "CP F", "CP G", "CP H", "CP I",
    ];
    LABELS[if cp_id < 9 { cp_id } else { 8 }]
}

pub(crate) fn trooper_target_name(faction: Faction, class: InfantryClass) -> &'static str {
    if class == InfantryClass::Aegis {
        return match faction {
            Faction::Dominion => "DOMINION AEGIS WARDEN",
            Faction::Vanguard => "VANGUARD AEGIS WARDEN",
            Faction::Neutral => class.name(),
        };
    }
    const PACKED: &str = "DOMINION TROOPERDOMINION HEAVYDOMINION MARKSMANDOMINION ENGINEERDOMINION JETDOMINION INFILTRATORVANGUARD TROOPERVANGUARD HEAVYVANGUARD MARKSMANVANGUARD ENGINEERVANGUARD JETVANGUARD INFILTRATOR";
    const SPAN: [(u8, u8); 12] = [
        (0, 16),
        (16, 30),
        (30, 47),
        (47, 64),
        (64, 76),
        (76, 96),
        (96, 112),
        (112, 126),
        (126, 143),
        (143, 160),
        (160, 172),
        (172, 192),
    ];
    let idx = match faction {
        Faction::Dominion => class as usize,
        Faction::Vanguard => 6 + class as usize,
        Faction::Neutral => return class.name(),
    };
    let (a, b) = SPAN[idx];
    &PACKED[a as usize..b as usize]
}

fn compute_active_capture(world: &World, player: &Trooper) -> Option<ActiveCaptureHud> {
    let p_pos = trooper_ground_pos(world, player)?;
    let r_sq = CAPTURE_ZONE_RADIUS * CAPTURE_ZONE_RADIUS;
    for cp in &world.command_posts {
        let dx = p_pos.x - cp.position.x;
        let dz = p_pos.z - cp.position.z;
        let dy = (p_pos.y - cp.position.y).abs();
        if dx * dx + dz * dz <= r_sq && dy < 14.0 {
            let mut friendly = 0u8;
            let mut enemy = 0u8;
            for t in &world.troopers {
                let Some(pos) = trooper_ground_pos(world, t) else {
                    continue;
                };
                let tx = pos.x - cp.position.x;
                let tz = pos.z - cp.position.z;
                let ty = (pos.y - cp.position.y).abs();
                if tx * tx + tz * tz <= r_sq && ty < 14.0 {
                    if t.faction == player.faction {
                        friendly = friendly.saturating_add(1);
                    } else if t.faction != Faction::Neutral {
                        enemy = enemy.saturating_add(1);
                    }
                }
            }
            return Some(ActiveCaptureHud {
                cp_id: cp.spec.id,
                name: cp.spec.name,
                owner: cp.owner,
                progress: cp.capture_progress,
                contested: cp.contested || (friendly > 0 && enemy > 0),
                friendly_count: friendly,
                enemy_count: enemy,
            });
        }
    }
    None
}

fn find_nearest_friendly_pad(world: &World, pos: Vec3, faction: Faction) -> Option<(Vec3, f32)> {
    let mut best: Option<(Vec3, f32)> = None;
    for ship in &world.starfighters {
        if !ship.alive || ship.pilot != PilotKind::Parked || ship.position.y >= 1400.0 {
            continue;
        }
        if ship.faction != faction && ship.faction != Faction::Neutral {
            continue;
        }
        let d = Vec2::new(ship.position.x - pos.x, ship.position.z - pos.z).length();
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((ship.position, d));
        }
    }
    if best.is_some() {
        return best;
    }
    for pad in &world.landing_pads {
        let owner = world.command_posts[pad.spec.owner_cp].owner;
        if owner != faction && owner != Faction::Neutral {
            continue;
        }
        let d = Vec2::new(pad.position.x - pos.x, pad.position.z - pos.z).length();
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((pad.position, d));
        }
    }
    best
}

#[inline]
fn ray_sphere_dist(origin: Vec3, dir: Vec3, center: Vec3, radius: f32, max_t: f32) -> Option<f32> {
    let oc = center - origin;
    let proj = oc.dot(dir);
    if proj < 0.0 || proj > max_t + radius {
        return None;
    }
    let d2 = oc.length_squared() - proj * proj;
    let r2 = radius * radius;
    if d2 > r2 {
        return None;
    }
    let t = (proj - (r2 - d2).sqrt()).max(0.0);
    (t > 0.5 && t <= max_t).then_some(t)
}

/// Zero-allocation optical rangefinder raycast (`0.0` = no target/surface within `600 m`).
/// Checks enemy targets along the exact optical aim ray first, then solid world/terrain/cruiser
/// geometry up to `best_t` so ridges and walls properly occlude distant targets.
#[inline(never)]
fn compute_scope_range_m(world: &World, origin: Vec3, dir: Vec3, player: &Trooper) -> f32 {
    const MAX_RANGE: f32 = 600.0;
    let mut best_t = MAX_RANGE;
    let mut hit = false;

    for t in &world.troopers {
        if !t.alive || t.is_player || t.in_vehicle() || t.faction == Faction::Neutral {
            continue;
        }
        if t.faction != player.faction && t.is_hidden_from_at(t.position.distance(player.position))
        {
            continue;
        }
        if let Some(d) = ray_sphere_dist(origin, dir, t.position + Vec3::Y * 0.95, 0.58, best_t) {
            best_t = d;
            hit = true;
        }
        if let Some(d) = ray_sphere_dist(origin, dir, t.position + Vec3::Y * 1.58, 0.36, best_t) {
            best_t = d;
            hit = true;
        }
    }
    for tank in &world.hover_tanks {
        if tank.alive
            && tank.faction != Faction::Neutral
            && Some(tank.id) != player.in_tank_id
            && let Some(d) =
                ray_sphere_dist(origin, dir, tank.position + Vec3::Y * 1.4, 3.2, best_t)
        {
            best_t = d;
            hit = true;
        }
    }
    for ship in &world.starfighters {
        if ship.alive
            && ship.faction != Faction::Neutral
            && Some(ship.id) != player.in_ship_id
            && let Some(d) = ray_sphere_dist(origin, dir, ship.position, 4.5, best_t)
        {
            best_t = d;
            hit = true;
        }
    }
    if let Some(ci) = player.on_cruiser_hangar
        && let Some(cruiser) = world.capital_ships.get(ci)
    {
        for (si, sub) in cruiser.subsystems.iter().enumerate() {
            if !sub.destroyed
                && let Some(d) = ray_sphere_dist(
                    origin,
                    dir,
                    cruiser.internal_subsystem_world_pos_idx(si),
                    2.2,
                    best_t,
                )
            {
                best_t = d;
                hit = true;
            }
        }
        if let Some((d, _)) =
            crate::physics::raycast_cruiser_interior(cruiser, origin, dir, best_t, 0.0, true)
            && d > 0.5
            && d <= best_t
        {
            best_t = d;
            hit = true;
        }
    } else {
        if let Some((hp, _)) = world.raycast_solid_hit(origin, origin + dir * best_t) {
            let d = (hp - origin).length();
            if d > 0.5 && d <= best_t {
                best_t = d;
                hit = true;
            }
        }
        if let Some((d, _)) = world.terrain.raycast(&world.map, origin, dir, best_t, 0.0)
            && d > 0.5
            && d <= best_t
        {
            best_t = d;
            hit = true;
        }
        for cruiser in &world.capital_ships {
            if let Some((d, _)) =
                crate::physics::raycast_cruiser_hull(cruiser, origin, dir, best_t, 0.0)
                && d > 0.5
                && d <= best_t
            {
                best_t = d;
                hit = true;
            }
        }
    }

    if hit { best_t } else { 0.0 }
}

fn compute_infantry_target_info(
    world: &World,
    cam_eye: Vec3,
    cam_fwd: Vec3,
    player: &Trooper,
) -> Option<TargetInfoHud> {
    compute_infantry_target_info_ex(world, cam_eye, cam_fwd, player, false)
}

#[inline(never)]
fn compute_infantry_target_info_ex(
    world: &World,
    cam_eye: Vec3,
    cam_fwd: Vec3,
    player: &Trooper,
    scoped: bool,
) -> Option<TargetInfoHud> {
    let mut best: Option<(f32, TargetInfoHud)> = None;
    let mut consider = |pos: Vec3,
                        vel: &Vec3,
                        name: &'static str,
                        faction: Faction,
                        hp_sh: &[f32; 4],
                        max_dist: f32,
                        min_align: f32| {
        let delta = pos - cam_eye;
        let dist = delta.length();
        if dist < 1.0 || dist > max_dist {
            return;
        }
        let align = (delta / dist).dot(cam_fwd);
        if align <= min_align {
            return;
        }
        if scoped {
            let dir = delta / dist;
            if !world.has_line_of_sight(cam_eye, pos)
                || (cam_eye.y < 1400.0
                    && pos.y < 1400.0
                    && world
                        .terrain
                        .raycast(&world.map, cam_eye, dir, (dist - 0.1).max(0.0), 0.0)
                        .is_some())
            {
                return;
            }
        }
        let enemy_bias = if faction != player.faction {
            0.045
        } else {
            0.0
        };
        let score = align * 3.0 - dist * 0.0018 + enemy_bias;
        if best.is_none_or(|(bs, _)| score > bs) {
            best = Some((
                score,
                build_target_info(
                    &player.position,
                    &player.velocity,
                    &pos,
                    vel,
                    name,
                    faction,
                    hp_sh,
                    false,
                ),
            ));
        }
    };

    let (trooper_dist, trooper_align) = if scoped {
        (600.0, 0.996)
    } else {
        (220.0, 0.965)
    };
    let (tank_dist, tank_align) = if scoped {
        (600.0, 0.993)
    } else {
        (300.0, 0.955)
    };
    let (ship_dist, ship_align) = if scoped {
        (600.0, 0.993)
    } else {
        (380.0, 0.96)
    };

    for t in &world.troopers {
        if t.alive
            && !t.is_player
            && !t.in_vehicle()
            && t.faction != Faction::Neutral
            && (t.faction == player.faction
                || !t.is_hidden_from_at(t.position.distance(player.position)))
        {
            consider(
                t.position + Vec3::new(0.0, 1.1, 0.0),
                &t.velocity,
                trooper_target_name(t.faction, t.class),
                t.faction,
                &[t.health, t.max_health, t.shield, t.max_shield],
                trooper_dist,
                trooper_align,
            );
        }
    }
    for tank in &world.hover_tanks {
        if tank.alive && tank.faction != Faction::Neutral && Some(tank.id) != player.in_tank_id {
            consider(
                tank.position + Vec3::new(0.0, 1.5, 0.0),
                &tank.velocity,
                vehicle_specs::tank_display_name(tank.chassis_faction),
                tank.faction,
                &[tank.health, tank.max_health, tank.shield, tank.max_shield],
                tank_dist,
                tank_align,
            );
        }
    }
    for ship in &world.starfighters {
        if ship.alive
            && ship.faction != Faction::Neutral
            && Some(ship.id) != player.in_ship_id
            && ship.position.y <= 900.0
        {
            consider(
                ship.position,
                &ship.velocity,
                vehicle_specs::fighter_display_name(ship.class, ship.chassis_faction),
                ship.faction,
                &[ship.health, ship.max_health, ship.shield, ship.max_shield],
                ship_dist,
                ship_align,
            );
        }
    }
    if let Some(ci) = player.on_cruiser_hangar
        && let Some(cruiser) = world.capital_ships.get(ci)
    {
        for (si, sub) in cruiser.subsystems.iter().enumerate() {
            if sub.destroyed {
                continue;
            }
            let cpos = cruiser.internal_subsystem_world_pos_idx(si);
            let delta = cpos - cam_eye;
            let dist = delta.length();
            if dist > 1.0 && dist <= 110.0 {
                let align = (delta / dist).dot(cam_fwd);
                if align > 0.94 {
                    let score = align * 3.0 - dist * 0.0018
                        + if cruiser.faction != player.faction {
                            0.05
                        } else {
                            0.0
                        };
                    if best.is_none_or(|(bs, _)| score > bs) {
                        best = Some((
                            score,
                            build_target_info(
                                &player.position,
                                &player.velocity,
                                &cpos,
                                &Vec3::ZERO,
                                sub.kind.core_label(),
                                cruiser.faction,
                                &[sub.health, sub.max_health, 0.0, 0.0],
                                true,
                            ),
                        ));
                    }
                }
            }
        }
    }
    best.map(|(_, info)| info)
}

#[inline(never)]
fn push_iff_marker(out: &mut Vec<IffMarker>, marker: IffMarker) {
    if out.len() < 12 {
        out.push(marker);
        return;
    }
    let mut worst_idx = None;
    let mut worst_dist = -1.0f32;
    for (i, m) in out.iter().enumerate() {
        if !m.is_aimed && m.distance_m > worst_dist {
            worst_dist = m.distance_m;
            worst_idx = Some(i);
        }
    }
    if let Some(wi) = worst_idx
        && (marker.is_aimed || marker.distance_m < worst_dist)
    {
        out[wi] = marker;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn populate_iff_markers(
    world: &World,
    view_proj: &Mat4,
    cam_eye: Vec3,
    cam_fwd: Vec3,
    ref_pos: Vec3,
    player: &Trooper,
    in_ship: bool,
    target_info: Option<TargetInfoHud>,
    out: &mut Vec<IffMarker>,
) {
    let mut consider = |pos: Vec3,
                        head_off_y: f32,
                        los_off_y: f32,
                        faction: Faction,
                        hp: f32,
                        max_hp: f32,
                        is_vehicle: bool,
                        close_dist: f32,
                        max_dist: f32| {
        let dist = pos.distance(ref_pos);
        if dist < 1.5 || dist > max_dist {
            return;
        }
        let anchor = pos + Vec3::new(0.0, head_off_y, 0.0);
        let to_anchor = anchor - cam_eye;
        let alen = to_anchor.length();
        if alen < 1.0 || (to_anchor / alen).dot(cam_fwd) <= 0.35 {
            return;
        }
        let los_pt = pos + Vec3::new(0.0, los_off_y, 0.0);
        let is_enemy = faction != player.faction;
        if is_enemy && dist > close_dist && !world.has_line_of_sight(cam_eye, los_pt) {
            return;
        }
        let Some(sp) = world_to_screen(view_proj, anchor, 1.0, 1.0) else {
            return;
        };
        if !(0.03..=0.97).contains(&sp.x) || !(0.12..=0.92).contains(&sp.y) {
            return;
        }
        let align = (los_pt - cam_eye).normalize_or_zero().dot(cam_fwd);
        let is_aimed = target_info.is_some_and(|ti| {
            ti.faction == faction && (dist - ti.distance_m).abs() < 4.5 && align > 0.955
        });
        push_iff_marker(
            out,
            IffMarker {
                screen_pos: Vec2::new(sp.x, sp.y),
                faction,
                health_frac: clamp(hp / max_hp.max(1.0), 0.0, 1.0),
                distance_m: dist,
                is_vehicle,
                is_aimed,
            },
        );
    };

    for t in &world.troopers {
        if !t.alive || t.is_player || t.in_vehicle() || t.faction == Faction::Neutral {
            continue;
        }
        if t.faction != player.faction && t.is_hidden_from_at(t.position.distance(ref_pos)) {
            continue;
        }
        let (close_d, max_d) = if t.faction != player.faction {
            (85.0, 200.0)
        } else {
            (95.0, 95.0)
        };
        consider(
            t.position,
            2.15,
            1.35,
            t.faction,
            t.health,
            t.max_health,
            false,
            close_d,
            max_d,
        );
    }
    for tank in &world.hover_tanks {
        if !tank.alive || tank.faction == Faction::Neutral || Some(tank.id) == player.in_tank_id {
            continue;
        }
        let (close_d, max_d) = if tank.faction != player.faction {
            (320.0, 460.0)
        } else {
            (280.0, 280.0)
        };
        consider(
            tank.position,
            3.4,
            1.8,
            tank.faction,
            tank.health,
            tank.max_health,
            true,
            close_d,
            max_d,
        );
    }
    for ship in &world.starfighters {
        if !ship.alive
            || ship.pilot == PilotKind::Parked
            || ship.faction == Faction::Neutral
            || Some(ship.id) == player.in_ship_id
        {
            continue;
        }
        let (close_d, max_d) = if ship.faction != player.faction {
            (320.0, if in_ship { 780.0 } else { 420.0 })
        } else {
            (280.0, 280.0)
        };
        consider(
            ship.position,
            6.0,
            0.0,
            ship.faction,
            ship.health,
            ship.max_health,
            true,
            close_d,
            max_d,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SoundEvent;

    #[test]
    fn world_initializes_full_space_to_ground_battlefield() {
        let sim = Simulation::new(42);
        assert!(
            (3..=9).contains(&sim.world.command_posts.len()),
            "dynamic CP count must lie in 3..=9, got {}",
            sim.world.command_posts.len()
        );
        assert_eq!(sim.world.landing_pads.len(), 6);
        assert_eq!(sim.world.capital_ships.len(), 2);
        assert!(sim.world.clouds.len() >= 70, "expected ~75 cloud puffs");
        assert!(
            (25..=40).contains(&sim.world.asteroids.len()),
            "expected 25-35 asteroids, got {}",
            sim.world.asteroids.len()
        );
        // Scaled Medium roster: 1 player + 2*18 ground AI + 2*5 cruiser marines = 47 troopers
        let roster =
            crate::world::roster_for_size(sim.world.map.map_size, sim.world.arch.is_indoor_base);
        assert_eq!(
            sim.world.troopers.len(),
            1 + roster.ground_ai_per_side * 2 + roster.cruiser_marines_per_ship * 2
        );
        assert_eq!(
            sim.world.hover_tanks.len(),
            roster.hover_tanks_per_side() * 2
        );
        // 6 ground pad ships + 2 cruiser hangar ships + 2*8 AI starfighters = 24 starfighters
        assert_eq!(
            sim.world.starfighters.len(),
            6 + 2 + roster.ai_fighters_per_side * 2
        );
        // Verify fortifications grounded accurately
        assert!(sim.world.structures.len() >= 30);
    }

    #[test]
    fn boarding_flight_ascent_reentry_and_disembarking_work_continuously() {
        let mut sim = Simulation::new(7);
        sim.game_phase = GamePhase::Playing;

        // Move player right next to Vanguard Pad Alpha's parked starfighter
        let pad_ship_pos = sim
            .world
            .starfighters
            .iter()
            .find(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .expect("parked Vanguard ship")
            .position;
        sim.world.player_mut().position = pad_ship_pos + Vec3::new(6.0, 0.0, 0.0);

        // Press E -> seamlessly board starfighter
        let mut input = InputState::default();
        input.set_key(Key::E, true);
        let (events, _) = sim.step(1.0 / 60.0, &input);
        assert!(sim.world.player().in_ship_id.is_some());
        assert!(events.iter().any(|c| c.event == SoundEvent::ShipBoard));

        // Pitch steeply up (+75 deg) and hold W + Shift afterburner boost -> climb from ground to Low Orbit!
        let ship_id = sim.world.player().in_ship_id.unwrap();
        sim.world.fighter_by_id_mut(ship_id).unwrap().pitch = 1.28;
        let mut climb_input = InputState::default();
        climb_input.set_key(Key::W, true);
        climb_input.set_key(Key::Shift, true);
        let mut saw_cloud_deck = false;
        for _ in 0..840 {
            // 14 seconds at 60 Hz
            sim.step(1.0 / 60.0, &climb_input);
            let y = sim.world.fighter_by_id(ship_id).unwrap().position.y;
            if AltitudeRegime::from_altitude(y) == AltitudeRegime::CloudDeck {
                saw_cloud_deck = true;
            }
        }
        let peak_y = sim.world.fighter_by_id(ship_id).unwrap().position.y;
        assert!(saw_cloud_deck, "must fly continuously through CloudDeck");
        assert!(
            peak_y > 3000.0,
            "expected continuous boost climb to reach Low Orbit (>3000m) in <=14s, got {peak_y}m"
        );

        // Dive fast straight down through Upper Atmosphere -> triggers reentry_intensity & ReentryWhoosh!
        {
            let s = sim.world.fighter_by_id_mut(ship_id).unwrap();
            s.position = Vec3::new(0.0, 2600.0, 0.0);
            s.pitch = -1.25;
            s.speed = 320.0;
            s.velocity = Vec3::new(0.0, -240.0, 0.0);
        }
        let mut max_reentry = 0.0f32;
        let mut heard_reentry = false;
        for _ in 0..90 {
            let (ev, audio) = sim.step(1.0 / 60.0, &climb_input);
            max_reentry = max_reentry.max(audio.reentry_intensity);
            if ev.iter().any(|c| c.event == SoundEvent::ReentryWhoosh) {
                heard_reentry = true;
            }
        }
        assert!(
            max_reentry > 0.4,
            "expected reentry plasma glow > 0.4, got {max_reentry}"
        );
        assert!(heard_reentry, "expected ReentryWhoosh sound event");

        // Fly into VCS RESOLUTE's open hangar bay slowly and disembark via E!
        let hangar_pos = sim.world.capital_ships[0].hangar_center_world();
        {
            let s = sim.world.fighter_by_id_mut(ship_id).unwrap();
            s.position = hangar_pos;
            s.speed = 12.0;
            s.velocity = Vec3::ZERO;
            s.throttle = 0.0;
        }
        let mut exit_input = InputState::default();
        exit_input.set_key(Key::E, true);
        let (ev, _) = sim.step(1.0 / 60.0, &exit_input);
        assert!(ev.iter().any(|c| c.event == SoundEvent::ShipBoard));
        assert!(sim.world.player().in_ship_id.is_none());
        assert_eq!(sim.world.player().on_cruiser_hangar, Some(0));
    }

    #[test]
    fn command_post_capture_flips_owner_and_bleeds_enemy_tickets() {
        let mut sim = Simulation::new(11);
        sim.game_phase = GamePhase::Playing;

        // Place player + 3 Vanguard troopers on a Neutral CP (holding majority - 1 already) and clear enemies
        let cp_n = sim.world.command_posts.len();
        let majority = cp_n / 2 + 1;
        let target_cp = sim.world.map.center_cp_idx();
        for (i, cp) in sim.world.command_posts.iter_mut().enumerate() {
            if i == target_cp {
                cp.owner = Faction::Neutral;
                cp.capture_progress = 0.0;
            } else if i < majority - 1 || (i == majority - 1 && target_cp < majority - 1) {
                cp.owner = Faction::Vanguard;
                cp.capture_progress = 1.0;
            } else {
                cp.owner = Faction::Dominion;
                cp.capture_progress = -1.0;
            }
        }
        let citadel = sim.world.command_posts[target_cp].position;
        let dom_home = sim.world.command_posts[cp_n - 1].position;
        for t in &mut sim.world.troopers {
            if t.faction == Faction::Dominion {
                t.position = dom_home;
            }
        }
        sim.world.player_mut().position = citadel + Vec3::new(2.0, 0.0, 2.0);
        for t in sim
            .world
            .troopers
            .iter_mut()
            .filter(|t| !t.is_player && t.faction == Faction::Vanguard)
            .take(3)
        {
            t.position = citadel + Vec3::new(-4.0, 0.0, 3.0);
        }

        let start_dom_tickets = sim.dominion_tickets;
        let idle = InputState::default();
        let mut captured_event = false;
        for _ in 0..360 {
            let (ev, _) = sim.step(1.0 / 60.0, &idle);
            if ev.iter().any(|c| c.event == SoundEvent::CaptureComplete) {
                captured_event = true;
            }
        }
        assert_eq!(
            sim.world.command_posts[target_cp].owner,
            Faction::Vanguard,
            "target CP should flip to Vanguard"
        );
        assert!(captured_event, "CaptureComplete sound should trigger");
        assert!(
            sim.dominion_tickets < start_dom_tickets,
            "holding majority Command Posts must bleed enemy tickets"
        );
    }

    #[test]
    fn capital_ship_subsystem_destruction_drops_shields_and_penalizes_tickets() {
        let mut sim = Simulation::new(19);
        sim.game_phase = GamePhase::Playing;

        let start_dom_tickets = sim.dominion_tickets;
        let target_pos = sim.world.capital_ships[1].subsystem_world_pos(0);
        // Position player in Low Orbit within cruiser combat range so the orbital explosion is audible
        sim.world.player_mut().position = target_pos + Vec3::new(180.0, 40.0, -220.0);
        // Fire high-damage player missile directly into IDS SOVEREIGN's Shield Generator
        for _ in 0..4 {
            sim.world.spawn_projectile(Projectile {
                position: target_pos + Vec3::new(0.0, 0.0, -6.0),
                origin: target_pos + Vec3::new(0.0, 0.0, -6.0),
                velocity: Vec3::new(0.0, 0.0, 360.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::Missile,
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: 140.0,
                splash_radius: 10.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.8, 0.2, 1.0],
                homing_target: None,
            });
        }

        let idle = InputState::default();
        let mut exploded = false;
        for _ in 0..15 {
            let (ev, _) = sim.step(1.0 / 60.0, &idle);
            if ev.iter().any(|c| c.event == SoundEvent::Explosion) {
                exploded = true;
            }
        }

        assert!(exploded);
        assert!(sim.world.capital_ships[1].subsystems[0].destroyed);
        assert_eq!(sim.world.capital_ships[1].shield, 0.0);
        assert!(sim.dominion_tickets <= start_dom_tickets - 25);
        assert_eq!(sim.player_subsystems_destroyed, 1);
    }

    #[test]
    fn autonomous_ai_moves_and_fires_across_ground_and_orbit() {
        let mut sim = Simulation::new(23);
        sim.game_phase = GamePhase::Playing;
        let initial_trooper_pos: Vec<Vec3> = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .map(|t| t.position)
            .collect();
        let initial_fighter_pos: Vec<Vec3> = sim
            .world
            .starfighters
            .iter()
            .filter(|s| s.pilot == PilotKind::Ai)
            .map(|s| s.position)
            .collect();

        let idle = InputState::default();
        let mut max_projectiles = 0usize;
        for _ in 0..180 {
            sim.step(1.0 / 60.0, &idle);
            max_projectiles = max_projectiles.max(sim.world.projectiles.len());
        }

        let moved_troopers = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .zip(initial_trooper_pos.iter())
            .filter(|(t, p0)| t.position.distance(**p0) > 1.0)
            .count();
        let moved_fighters = sim
            .world
            .starfighters
            .iter()
            .filter(|s| s.pilot == PilotKind::Ai)
            .zip(initial_fighter_pos.iter())
            .filter(|(s, p0)| s.position.distance(**p0) > 50.0)
            .count();

        assert!(
            moved_troopers >= 20,
            "expected AI troopers moving, got {moved_troopers}"
        );
        assert!(
            moved_fighters >= 10,
            "expected AI starfighters flying, got {moved_fighters}"
        );
        assert!(
            max_projectiles >= 10,
            "expected lively AI gunfire & turbolasers, got max {max_projectiles}"
        );
    }

    #[test]
    fn capture_tour_produces_all_seven_rich_shots() {
        let mut sim = Simulation::new(42);
        let shots = sim.build_capture_tour(1280.0 / 720.0);
        assert_eq!(shots.len(), 7);

        let expected_names = [
            "01_title_overview",
            "02_ground_infantry_combat",
            "03_starfighter_takeoff",
            "04_cloud_deck_ascent",
            "05_orbital_space_battle",
            "06_reentry_dive",
            "07_telemetry_and_hud",
        ];

        for (shot, &expected) in shots.iter().zip(expected_names.iter()) {
            assert_eq!(shot.name, expected);
            assert!(
                shot.snapshot.opaque.len() >= 150,
                "{}: opaque count too low ({})",
                shot.name,
                shot.snapshot.opaque.len()
            );
            assert!(
                shot.snapshot.additive.len() >= 75,
                "{}: additive count too low ({})",
                shot.name,
                shot.snapshot.additive.len()
            );
            assert!(
                !shot.snapshot.lights.is_empty(),
                "{}: expected dynamic lights",
                shot.name
            );
            assert_eq!(
                shot.snapshot.hud.command_posts.len(),
                sim.world.command_posts.len()
            );
            assert_eq!(shot.snapshot.hud.vanguard_cruiser.subsystems.len(), 4);
            assert_eq!(shot.snapshot.hud.dominion_cruiser.subsystems.len(), 4);
        }

        // Verify distinct regimes, phases, and telemetry flags across shots
        assert_eq!(shots[0].snapshot.hud.game_phase, GamePhase::Title);
        assert_eq!(shots[1].snapshot.hud.game_phase, GamePhase::Playing);
        assert!(!shots[1].snapshot.hud.in_ship);
        assert!(shots[2].snapshot.hud.in_ship);
        assert!(shots[2].snapshot.hud.target_screen_pos.is_some());
        assert_eq!(shots[3].snapshot.hud.regime, AltitudeRegime::CloudDeck);
        assert!(shots[3].snapshot.speed_factor >= 0.7);
        assert_eq!(shots[4].snapshot.hud.regime, AltitudeRegime::LowOrbit);
        assert_eq!(
            shots[5].snapshot.hud.regime,
            AltitudeRegime::UpperAtmosphere
        );
        assert!(shots[5].snapshot.reentry_intensity >= 0.7);
        assert!(shots[6].snapshot.hud.show_telemetry);
        assert!(!shots[6].snapshot.hud.radar_blips.is_empty());
        assert!(!shots[6].snapshot.hud.kill_feed.is_empty());

        // Geometric framing verification for Shot 5 (both Capital Cruisers visible in frame!)
        let s5 = &shots[4].snapshot;
        let v5 = Mat4::look_at_rh(s5.camera_eye, s5.camera_target, s5.camera_up);
        let p5 = Mat4::perspective_rev_z(
            deg_to_rad(s5.camera_fov_deg),
            1280.0 / 720.0,
            0.25,
            45_000.0,
        );
        let vp5 = p5 * v5;
        for ship in &sim.world.capital_ships {
            let sp = world_to_screen(&vp5, ship.position, 1.0, 1.0)
                .expect("both cruisers must be in front of orbital camera");
            assert!(
                (0.05..=0.95).contains(&sp.x) && (0.05..=0.90).contains(&sp.y),
                "cruiser {} out of frame at ({:.2}, {:.2})",
                ship.name,
                sp.x,
                sp.y
            );
        }

        // Geometric framing verification for Shot 6 (Central Citadel visible near center in re-entry dive!)
        let s6 = &shots[5].snapshot;
        let citadel_sp = s6.hud.command_posts[2]
            .screen_pos
            .expect("Central Citadel must project on-screen during re-entry dive");
        assert!(
            (0.25..=0.75).contains(&citadel_sp.x) && (0.25..=0.75).contains(&citadel_sp.y),
            "Central Citadel off-center during re-entry dive: {:?}",
            citadel_sp
        );
    }

    #[test]
    fn infantry_classes_abilities_and_phase_transitions_work() {
        let mut sim = Simulation::new(99);
        assert_eq!(sim.game_phase, GamePhase::Title);

        // Enter transitions Title -> Playing
        let mut inp = InputState::default();
        inp.set_key(Key::Enter, true);
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.game_phase, GamePhase::Playing);

        // Switch through all 4 infantry classes and fire primary + secondary
        for (key, expected_class) in [
            (Key::Num1, InfantryClass::Trooper),
            (Key::Num2, InfantryClass::Heavy),
            (Key::Num3, InfantryClass::Marksman),
            (Key::Num4, InfantryClass::Engineer),
        ] {
            sim.world.player_mut().secondary_cooldown = 0.0;
            let mut k = InputState::default();
            k.set_key(key, true);
            k.set_mouse_left(true);
            k.set_key(Key::Q, true);
            let (ev, _) = sim.step(1.0 / 60.0, &k);
            assert_eq!(sim.world.player().class, expected_class);
            assert!(
                ev.len() >= 2,
                "expected primary + secondary sounds for {expected_class:?}, got {ev:?}"
            );
        }

        // Trigger Victory when Dominion tickets hit 0, then restart via R
        sim.dominion_tickets = 0;
        let idle = InputState::default();
        let (ev, _) = sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.game_phase, GamePhase::Victory);
        assert!(ev.iter().any(|c| c.event == SoundEvent::Victory));

        let mut restart = InputState::default();
        restart.set_key(Key::R, true);
        sim.step(1.0 / 60.0, &restart);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert_eq!(sim.dominion_tickets, sim.starting_tickets);
    }

    #[test]
    fn radar_blips_rotate_into_heading_frame_and_scale_with_altitude() {
        let mut sim = Simulation::new(55);
        sim.game_phase = GamePhase::Playing;

        // Place player at origin facing straight North (-Z, yaw = 0)
        let h_origin = sim.world.map.terrain_height(0.0, 0.0);
        let h_ahead = sim.world.map.terrain_height(0.0, -100.0);
        let h_right = sim.world.map.terrain_height(80.0, 0.0);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, h_origin, 0.0);
            p.yaw = 0.0;
            p.pitch = 0.0;
        }
        // Place one enemy trooper 100m straight ahead (-Z) and one 80m to the right (+X)
        sim.world.troopers[1].position = Vec3::new(0.0, h_ahead, -100.0);
        sim.world.troopers[2].position = Vec3::new(80.0, h_right, 0.0);

        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!((snap.hud.radar_range - 360.0).abs() < 1.0);
        // Entity straight ahead (-Z) must have rel_z ~ -100, rel_x ~ 0
        assert!(
            snap.hud
                .radar_blips
                .iter()
                .any(|b| b.kind == RadarBlipKind::Infantry
                    && b.rel_x.abs() < 3.0
                    && (b.rel_z + 100.0).abs() < 3.0)
        );
        // Entity to right (+X) must have rel_x ~ +80, rel_z ~ 0
        assert!(
            snap.hud
                .radar_blips
                .iter()
                .any(|b| b.kind == RadarBlipKind::Infantry
                    && (b.rel_x - 80.0).abs() < 3.0
                    && b.rel_z.abs() < 3.0)
        );

        // Move player into orbit -> radar_range scales up to 2200m and includes Capital Ships!
        sim.world.player_mut().position = Vec3::new(0.0, 3600.0, 0.0);
        let orb_snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!((orb_snap.hud.radar_range - 2200.0).abs() < 1.0);
        assert!(
            orb_snap
                .hud
                .radar_blips
                .iter()
                .any(|b| b.kind == RadarBlipKind::CapitalShip)
        );
    }

    #[test]
    fn bearing_and_offscreen_angle_conventions_match_prd007() {
        // Facing North (-Z): right is East (+X)
        let fwd_n = Vec3::NEG_Z;
        let right_n = Vec3::X;
        assert!(relative_bearing_xz(Vec2::new(0.0, -1.0), fwd_n, right_n).abs() < 1e-4);
        assert!((relative_bearing_xz(Vec2::new(1.0, 0.0), fwd_n, right_n) - PI * 0.5).abs() < 1e-4);
        assert!(
            (relative_bearing_xz(Vec2::new(-1.0, 0.0), fwd_n, right_n) + PI * 0.5).abs() < 1e-4
        );
        assert!((relative_bearing_xz(Vec2::new(0.0, 1.0), fwd_n, right_n).abs() - PI).abs() < 1e-4);

        // Camera compass yaw: N=0, E=+PI/2, W=-PI/2, S=+-PI
        let mut sim = Simulation::new(101);
        sim.game_phase = GamePhase::Playing;
        sim.first_person = true;
        for (yaw, expected_compass) in [
            (0.0f32, 0.0f32),
            (-PI * 0.5, PI * 0.5),
            (PI * 0.5, -PI * 0.5),
            (PI, PI),
        ] {
            sim.world.player_mut().yaw = yaw;
            sim.world.player_mut().pitch = 0.0;
            let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
            let diff = (snap.hud.camera_yaw_rad - expected_compass)
                .sin()
                .atan2((snap.hud.camera_yaw_rad - expected_compass).cos());
            assert!(
                diff.abs() < 1e-3,
                "yaw {yaw}: got {}, expected {expected_compass}",
                snap.hud.camera_yaw_rad
            );
        }

        // Off-screen angle checks: on-screen returns None; right=+PI/2, left=-PI/2, top=0, behind=+-PI
        let eye = Vec3::ZERO;
        let target = Vec3::NEG_Z;
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let proj = Mat4::perspective_rev_z(deg_to_rad(65.0), 16.0 / 9.0, 0.25, 1000.0);
        let vp = proj * view;
        assert!(
            offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(0.0, 0.0, -50.0)).is_none()
        );
        let a_right =
            offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(200.0, 0.0, -20.0)).unwrap();
        assert!((a_right - PI * 0.5).abs() < 0.05, "got {a_right}");
        let a_left = offscreen_angle(
            &vp,
            eye,
            Vec3::X,
            Vec3::NEG_Z,
            Vec3::new(-200.0, 0.0, -20.0),
        )
        .unwrap();
        assert!((a_left + PI * 0.5).abs() < 0.05, "got {a_left}");
        let a_top =
            offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(0.0, 200.0, -20.0)).unwrap();
        assert!(a_top.abs() < 0.05, "got {a_top}");
        let a_behind =
            offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(0.0, 0.0, 100.0)).unwrap();
        assert!((a_behind.abs() - PI).abs() < 0.05, "got {a_behind}");
    }

    #[test]
    fn damage_indicators_track_attacker_bearing_rotate_with_camera_and_fade() {
        let mut sim = Simulation::new(102);
        sim.game_phase = GamePhase::Playing;
        sim.first_person = true;

        // Place player in a quiet corner facing North (-Z) so AI crossfire doesn't re-trigger decay
        let px = -900.0;
        let pz = -900.0;
        let py = sim.world.map.terrain_height(px, pz);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(px, py, pz);
            p.yaw = 0.0;
            p.pitch = 0.0;
        }
        // Spawn Dominion bolt coming from the East (+X) flying West (-X) into player's chest
        sim.world.spawn_projectile(Projectile {
            position: Vec3::new(px + 2.0, py + 1.05, pz),
            origin: Vec3::new(px + 2.0, py + 1.05, pz),
            velocity: Vec3::new(-220.0, 0.0, 0.0),
            faction: Faction::Dominion,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: false,
            source: ProjectileSource::Inferred,
            damage: 15.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [1.0, 0.2, 0.2, 1.0],
            homing_target: None,
        });

        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);

        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert_eq!(snap.hud.damage_indicators.len(), 1);
        assert!(
            (snap.hud.damage_indicators[0].rel_angle_rad - PI * 0.5).abs() < 0.08,
            "East attacker while facing North should be +PI/2 (right), got {}",
            snap.hud.damage_indicators[0].rel_angle_rad
        );
        assert!(snap.hud.damage_indicators[0].intensity > 0.9);

        // Turn player right to face East (yaw = -PI/2) -> indicator dynamically rotates to Front (0 rad)!
        sim.world.player_mut().yaw = -PI * 0.5;
        let snap_turned = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap_turned.hud.damage_indicators[0].rel_angle_rad.abs() < 0.08,
            "turning to face attacker must rotate damage arc to 0, got {}",
            snap_turned.hud.damage_indicators[0].rel_angle_rad
        );

        // Advance past 1.4s duration -> indicator fades out completely
        for _ in 0..95 {
            sim.step(1.0 / 60.0, &idle);
        }
        let snap_faded = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_faded.hud.damage_indicators.is_empty());
    }

    #[test]
    fn score_popups_trigger_on_kills_subsystems_and_expire() {
        let mut sim = Simulation::new(103);
        sim.game_phase = GamePhase::Playing;

        // Spawn a lethal player shot into a Dominion trooper
        let enemy_pos = sim
            .world
            .troopers
            .iter()
            .find(|t| t.alive && t.faction == Faction::Dominion)
            .expect("living Dominion trooper")
            .position;
        sim.world.spawn_projectile(Projectile {
            position: enemy_pos + Vec3::new(0.0, 1.05, -2.0),
            origin: enemy_pos + Vec3::new(0.0, 1.05, -2.0),
            velocity: Vec3::new(0.0, 0.0, 300.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::SniperBolt,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 300.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });

        // Also hit IDS SOVEREIGN Bridge subsystem with a non-lethal shot then lethal shots
        let bridge_pos = sim.world.capital_ships[1].subsystem_world_pos(1);
        sim.world.spawn_projectile(Projectile {
            position: bridge_pos + Vec3::new(0.0, 0.0, -4.0),
            origin: bridge_pos + Vec3::new(0.0, 0.0, -4.0),
            velocity: Vec3::new(0.0, 0.0, 400.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::FighterLaser,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 60.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        sim.world.spawn_projectile(Projectile {
            position: bridge_pos + Vec3::new(0.0, 0.0, -8.0),
            origin: bridge_pos + Vec3::new(0.0, 0.0, -8.0),
            velocity: Vec3::new(0.0, 0.0, 400.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::Missile,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 680.0,
            splash_radius: 5.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [1.0, 0.8, 0.2, 1.0],
            homing_target: None,
        });

        let idle = InputState::default();
        for _ in 0..4 {
            sim.step(1.0 / 60.0, &idle);
        }

        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap.hud
                .score_popups
                .iter()
                .any(|p| p.text == "ELIMINATION" && p.points == 100),
            "expected +100 ELIMINATION popup, got {:?}",
            snap.hud.score_popups
        );
        assert!(
            snap.hud
                .score_popups
                .iter()
                .any(|p| p.text == "SUBSYSTEM HIT" && p.points == 25),
            "expected +25 SUBSYSTEM HIT popup, got {:?}",
            snap.hud.score_popups
        );
        assert!(
            snap.hud
                .score_popups
                .iter()
                .any(|p| p.text == "SUBSYSTEM DESTROYED" && p.points == 250),
            "expected +250 SUBSYSTEM DESTROYED popup, got {:?}",
            snap.hud.score_popups
        );

        // Expire after > 2.4s
        for _ in 0..160 {
            sim.step(1.0 / 60.0, &idle);
        }
        let snap_after = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_after.hud.score_popups.is_empty());
    }

    #[test]
    fn infantry_stamina_ads_bloom_active_capture_and_nearest_pad_work() {
        let mut sim = Simulation::new(104);
        sim.game_phase = GamePhase::Playing;

        // Place player on Central Citadel with 1 friendly and 1 enemy inside 28m
        let citadel = sim.world.command_posts[2].position;
        sim.world.command_posts[2].owner = Faction::Neutral;
        sim.world.command_posts[2].capture_progress = 0.55;
        sim.world.player_mut().position = citadel + Vec3::new(4.0, 0.0, 4.0);
        if let Some(enemy) = sim
            .world
            .troopers
            .iter_mut()
            .find(|t| t.faction == Faction::Dominion)
        {
            enemy.alive = true;
            enemy.position = citadel + Vec3::new(-5.0, 0.0, 3.0);
        }

        // Fire primary -> fire_bloom spikes, ADS (RMB) -> ads_factor rises
        let mut fire_ads = InputState::default();
        fire_ads.set_mouse_left(true);
        fire_ads.set_mouse_right(true);
        fire_ads.cursor_locked = true;
        for _ in 0..12 {
            sim.step(1.0 / 60.0, &fire_ads);
        }
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap.hud.fire_bloom > 0.1, "expected fire_bloom spike");
        assert!(snap.hud.ads_factor > 0.5, "expected smooth ADS ramp");
        assert!(snap.hud.cursor_locked);
        assert_eq!(snap.hud.secondary_name, "THERMAL FRAG");
        assert!(
            snap.hud.nearest_pad_dist.is_some(),
            "infantry on ground should see nearest starfighter pad distance"
        );
        let cap = snap
            .hud
            .active_capture
            .expect("player inside Central Citadel must populate active_capture");
        assert_eq!(cap.cp_id, 2);
        assert_eq!(cap.name, sim.world.command_posts[2].spec.name);
        assert!(cap.friendly_count >= 1);
        assert!(cap.enemy_count >= 1);
        assert!(cap.contested);
        assert!(
            !snap.hud.can_switch_class,
            "Neutral CP should not allow switch hint"
        );

        // Sprint + dodge roll drains stamina, then idle regens it (keep player alive from nearby AI fire)
        sim.world.player_mut().spawn_invuln_timer = 4.0;
        let mut sprint = InputState::default();
        sprint.set_key(Key::W, true);
        sprint.set_key(Key::Shift, true);
        sprint.set_key(Key::C, true);
        sim.step(1.0 / 60.0, &sprint);
        sprint.begin_frame();
        for _ in 0..45 {
            sim.step(1.0 / 60.0, &sprint);
        }
        assert!(sim.stamina < 0.65, "sprinting/dodging must drain stamina");
        let low_stamina = sim.stamina;
        let idle = InputState::default();
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(sim.stamina > low_stamina, "resting must regenerate stamina");

        // Stand at friendly Vanguard CP 0 -> can_switch_class becomes true
        let van_cp = sim.world.command_posts[0].position;
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.health = p.max_health;
            p.position = van_cp + Vec3::new(3.0, 0.0, 3.0);
        }
        let snap_friendly = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_friendly.hud.can_switch_class);
    }

    #[test]
    fn combat_alerts_trigger_contextually_for_all_conditions() {
        let mut sim = Simulation::new(105);
        sim.game_phase = GamePhase::Playing;

        // Put player in starfighter
        let ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let ship_id = sim.world.starfighters[ship_idx].id;
        sim.world.starfighters[ship_idx].pilot = PilotKind::Player;
        sim.world.player_mut().in_ship_id = Some(ship_id);

        // 1. PULL UP + WEAPON OVERHEAT + SHIELD LOW
        let gy = sim.world.ground_support_y(0.0, 0.0);
        {
            let s = &mut sim.world.starfighters[ship_idx];
            s.position = Vec3::new(0.0, gy + 70.0, 0.0);
            s.velocity = Vec3::new(0.0, -75.0, -120.0);
            s.overheated = true;
            s.shield = 5.0;
            s.health = 160.0;
        }
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap.hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "PULL UP" && a.severity == AlertSeverity::Critical)
        );
        assert!(
            snap.hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "WEAPON OVERHEAT" && a.severity == AlertSeverity::Critical)
        );
        assert!(
            snap.hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "SHIELD LOW" && a.severity == AlertSeverity::Warning)
        );

        // 2. ATMOSPHERIC RE-ENTRY + TICKET BLEED
        for cp in &mut sim.world.command_posts {
            cp.owner = Faction::Dominion;
        }
        {
            let s = &mut sim.world.starfighters[ship_idx];
            s.position = Vec3::new(0.0, 2100.0, 0.0);
            s.velocity = Vec3::new(0.0, -210.0, -100.0);
            s.reentry_intensity = 0.8;
            s.overheated = false;
            s.shield = s.max_shield;
            s.health = s.max_health;
        }
        let snap_re = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_re.hud.vanguard_ticket_bleed);
        assert!(!snap_re.hud.dominion_ticket_bleed);
        assert!(
            snap_re
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "ATMOSPHERIC RE-ENTRY" && a.severity == AlertSeverity::Warning)
        );
        assert!(
            snap_re
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "TICKET BLEED" && a.severity == AlertSeverity::Warning)
        );

        // 3. ORBIT ACHIEVED + HANGAR APPROACH - [E] LAND
        for cp in &mut sim.world.command_posts {
            cp.owner = Faction::Vanguard;
        }
        let hangar = sim.world.capital_ships[0].hangar_center_world();
        {
            let s = &mut sim.world.starfighters[ship_idx];
            s.position = hangar;
            s.velocity = Vec3::ZERO;
            s.speed = 5.0;
            s.reentry_intensity = 0.0;
        }
        sim.world.player_mut().position = hangar;
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        let snap_orb = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_orb.hud.in_hangar);
        assert!(snap_orb.hud.dominion_ticket_bleed);
        assert!(!snap_orb.hud.vanguard_ticket_bleed);
        assert!(
            snap_orb.hud.combat_alerts.iter().any(
                |a| a.text == "HANGAR APPROACH - [E] LAND" && a.severity == AlertSeverity::Info
            )
        );
        assert!(
            snap_orb
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "ORBIT ACHIEVED" && a.severity == AlertSeverity::Info)
        );
    }

    #[test]
    fn capture_tour_showcases_dynamic_hud_contract_across_all_shots() {
        let mut sim = Simulation::new(42);
        let shots = sim.build_capture_tour(1280.0 / 720.0);
        assert_eq!(shots.len(), 7);

        // Verify all dynamic HUD text strings fit the ASCII 32..=95 bitmap font range
        for shot in &shots {
            let h = &shot.snapshot.hud;
            assert!(h.secondary_name.bytes().all(|b| (32..=95).contains(&b)));
            for a in &h.combat_alerts {
                assert!(
                    a.text.bytes().all(|b| (32..=95).contains(&b)),
                    "non-font char in {}",
                    a.text
                );
            }
            for p in &h.score_popups {
                assert!(
                    p.text.bytes().all(|b| (32..=95).contains(&b)),
                    "non-font char in {}",
                    p.text
                );
            }
            for m in &h.offscreen_markers {
                assert!(
                    m.label.bytes().all(|b| (32..=95).contains(&b)),
                    "non-font char in {}",
                    m.label
                );
            }
            if let Some(ti) = h.target_info {
                assert!(
                    ti.name.bytes().all(|b| (32..=95).contains(&b)),
                    "non-font char in {}",
                    ti.name
                );
            }
        }

        // Shot 2: Infantry combat -> active capture, flank damage indicator, +100 ELIMINATION, pad cue, THERMAL FRAG
        let h2 = &shots[1].snapshot.hud;
        let cap2 = h2
            .active_capture
            .expect("Shot 2 must showcase active capture of Central CP");
        assert_eq!(
            cap2.name,
            sim.world.command_posts[sim.world.map.center_cp_idx()]
                .spec
                .name
        );
        assert!((cap2.progress - 0.64).abs() < 0.05);
        assert!(cap2.contested);
        assert!(cap2.friendly_count >= 1 && cap2.enemy_count >= 1);
        assert!(
            !h2.damage_indicators.is_empty(),
            "Shot 2 needs live damage indicator"
        );
        assert!(
            h2.score_popups
                .iter()
                .any(|p| p.text == "ELIMINATION" && p.points == 100),
            "Shot 2 needs +100 ELIMINATION score popup"
        );
        assert!(
            h2.nearest_pad_dist.is_some(),
            "Shot 2 needs nearest starfighter pad distance"
        );
        assert_eq!(h2.secondary_name, "THERMAL FRAG");
        assert!(h2.cursor_locked);

        // Shot 3: Starfighter takeoff -> ~16 deg bank, ~10 deg pitch, prograde vector, DOMINION INTERCEPTOR, +58 m/s, LOW ATMO
        let h3 = &shots[2].snapshot.hud;
        assert_eq!(h3.regime, AltitudeRegime::LowAtmosphere);
        assert!(
            (0.22..=0.34).contains(&h3.ship_roll_rad.abs()),
            "Shot 3 bank should be ~16 deg, got {} rad",
            h3.ship_roll_rad
        );
        assert!(
            (0.12..=0.24).contains(&h3.camera_pitch_rad),
            "Shot 3 pitch should be ~10 deg, got {} rad",
            h3.camera_pitch_rad
        );
        assert!(
            h3.velocity_screen_pos.is_some(),
            "Shot 3 needs prograde velocity pip"
        );
        let ti3 = h3
            .target_info
            .expect("Shot 3 needs locked D-TIE INTERCEPTOR");
        assert_eq!(ti3.name, "D-TIE INTERCEPTOR");
        assert!(
            (45.0..=70.0).contains(&h3.vertical_speed),
            "Shot 3 vertical speed should be ~+58 m/s, got {}",
            h3.vertical_speed
        );
        assert!(h3.dominion_ticket_bleed);

        // Shot 4: Cloud deck ascent -> ~34 deg climb, ~+225 m/s, boosting, CLOUD DECK
        let h4 = &shots[3].snapshot.hud;
        assert_eq!(h4.regime, AltitudeRegime::CloudDeck);
        assert!(h4.is_boosting);
        assert!(
            (0.52..=0.68).contains(&h4.camera_pitch_rad),
            "Shot 4 climb pitch should be ~34 deg, got {} rad",
            h4.camera_pitch_rad
        );
        assert!(
            (205.0..=245.0).contains(&h4.vertical_speed),
            "Shot 4 vertical speed should be ~+225 m/s, got {}",
            h4.vertical_speed
        );

        // Shot 5: Orbital battle -> IDS SOVEREIGN SHIELD GEN target info, LOW ORBIT, off-screen fighter chevron
        let h5 = &shots[4].snapshot.hud;
        assert_eq!(h5.regime, AltitudeRegime::LowOrbit);
        let ti5 = h5
            .target_info
            .expect("Shot 5 needs IDS SOVEREIGN SHIELD GEN target info");
        assert_eq!(ti5.name, "IDS SOVEREIGN SHIELD GEN");
        assert!(ti5.is_subsystem);
        assert!(ti5.closing_speed > 0.0);
        assert!(
            h5.offscreen_markers
                .iter()
                .any(|m| m.kind == OffscreenMarkerKind::LockedTarget
                    && m.faction == Faction::Dominion),
            "Shot 5 needs off-screen hostile fighter chevron, got {:?}",
            h5.offscreen_markers
        );

        // Shot 6: Re-entry dive -> ~-48 deg pitch, ~-265 m/s, ATMOSPHERIC RE-ENTRY alert
        let h6 = &shots[5].snapshot.hud;
        assert_eq!(h6.regime, AltitudeRegime::UpperAtmosphere);
        assert!(
            (-0.96..=-0.74).contains(&h6.camera_pitch_rad),
            "Shot 6 dive pitch should be ~-48 deg, got {} rad",
            h6.camera_pitch_rad
        );
        assert!(
            (-290.0..=-240.0).contains(&h6.vertical_speed),
            "Shot 6 vertical speed should be ~-265 m/s, got {}",
            h6.vertical_speed
        );
        assert!(
            h6.combat_alerts
                .iter()
                .any(|a| a.text == "ATMOSPHERIC RE-ENTRY" && a.severity == AlertSeverity::Warning),
            "Shot 6 needs ATMOSPHERIC RE-ENTRY warning alert"
        );

        // Shot 7: Telemetry + full strafing HUD
        let h7 = &shots[6].snapshot.hud;
        assert!(h7.show_telemetry);
        assert!(h7.in_ship);
        assert!(h7.velocity_screen_pos.is_some());
        assert_eq!(h7.target_info.map(|t| t.name), Some("D-9 IRONCLAD"));
        assert!(!h7.score_popups.is_empty());
    }

    #[test]
    fn infantry_coyote_time_and_jump_buffer_work() {
        let mut sim = Simulation::new(201);
        sim.game_phase = GamePhase::Playing;
        // Disable AI so nothing interferes with jump kinematics
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
        }
        // 1. Coyote time: just stepped off a ledge (ungrounded, coyote_timer = 0.12)
        let base_y = sim.world.ground_support_y(0.0, 0.0);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, base_y + 2.0, 0.0);
            p.velocity = Vec3::new(0.0, -0.5, 0.0);
            p.grounded = false;
            p.coyote_timer = 0.12;
            p.jump_buffer = 0.0;
        }
        let mut input = InputState::default();
        // Wait 0.06s (< 0.12s coyote window), then press Space
        sim.step(0.06, &input);
        assert!(sim.world.player().coyote_timer > 0.0);
        input.set_key(Key::Space, true);
        sim.step(1.0 / 60.0, &input);
        assert!(
            sim.world.player().velocity.y > 9.0,
            "coyote jump should launch upward, got vy={}",
            sim.world.player().velocity.y
        );

        // 2. Jump buffer: press Space 0.05s before touching down from a fall
        let mut input2 = InputState::default();
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, base_y + 0.5, 0.0);
            p.velocity = Vec3::new(0.0, -10.0, 0.0);
            p.grounded = false;
            p.coyote_timer = 0.0;
            p.jump_buffer = 0.0;
            p.jet_fuel = 0.0; // ensure jump buffer triggers ground jump, not jetpack
        }
        input2.set_key(Key::Space, true);
        sim.step(1.0 / 60.0, &input2);
        input2.begin_frame();
        input2.set_key(Key::Space, false);
        // Step a few ticks to land and execute buffered jump immediately on touchdown
        let mut launched = false;
        for _ in 0..8 {
            sim.step(1.0 / 60.0, &input2);
            if sim.world.player().velocity.y > 8.5 {
                launched = true;
                break;
            }
        }
        assert!(launched, "buffered Space press should jump on touchdown");
    }

    #[test]
    fn infantry_downhill_slope_sticking_prevents_bounce() {
        let mut sim = Simulation::new(202);
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
        }
        // Find a steep dry unobstructed slope point and orient player downhill
        let mut start = (120.0f32, 0.0f32);
        let mut downhill_yaw = 0.0f32;
        let min_y = sim
            .world
            .map
            .liquid_level
            .map_or(f32::NEG_INFINITY, |ly| ly + 8.0);
        'find_slope: for ix in -8..=8 {
            for iz in -8..=8 {
                let x = (ix as f32) * 35.0;
                let z = (iz as f32) * 35.0;
                let h0 = sim.world.map.terrain_height(x, z);
                if h0 < min_y {
                    continue;
                }
                let hx = sim.world.map.terrain_height(x + 4.0, z);
                let hz = sim.world.map.terrain_height(x, z + 4.0);
                let grad = Vec2::new(hx - h0, hz - h0);
                if grad.length() > 0.65 && grad.length() < 2.2 {
                    let down = -grad.normalize_or_zero();
                    let clear = (0..=6).all(|step| {
                        let d = (step as f32) * 2.0;
                        let px = x + down.x * d;
                        let pz = z + down.y * d;
                        let th = sim.world.map.terrain_height(px, pz);
                        let supp = sim.world.ground_support_y(px, pz);
                        th >= min_y
                            && (supp - th).abs() < 0.05
                            && !crate::physics::overlaps_any_solid_capsule(
                                &sim.world,
                                Vec3::new(px, supp, pz),
                                1.85,
                                0.65,
                                None,
                                None,
                            )
                    });
                    if clear {
                        start = (x, z);
                        downhill_yaw = (-down.x).atan2(-down.y);
                        break 'find_slope;
                    }
                }
            }
        }
        let y0 = sim.world.ground_support_y(start.0, start.1);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(start.0, y0, start.1);
            p.velocity = Vec3::ZERO;
            p.yaw = downhill_yaw;
            p.legs_yaw = downhill_yaw;
            p.grounded = true;
        }
        let mut input = InputState::default();
        input.set_key(Key::W, true);
        input.set_key(Key::Shift, true);
        for tick in 0..45 {
            sim.step(1.0 / 60.0, &input);
            let p = sim.world.player();
            let supp = sim.world.ground_support_y(p.position.x, p.position.z);
            assert!(
                p.grounded && (p.position.y - supp).abs() < 0.05,
                "tick {tick}: player bounced off downhill slope (grounded={}, y={}, supp={})",
                p.grounded,
                p.position.y,
                supp
            );
        }
    }

    #[test]
    fn trackpad_clickless_controls_sensitivity_invert_and_scroll_work() {
        let mut sim = Simulation::new(203);
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
        }
        let tel = TelemetrySnapshot::default();

        // 1. Sensitivity hotkeys `[` / `]` clamp cleanly to 0.4..=2.2 and emit CombatAlert
        let mut input = InputState::default();
        for _ in 0..12 {
            input.begin_frame();
            input.set_key(Key::BracketLeft, true);
            sim.step(1.0 / 60.0, &input);
            input.set_key(Key::BracketLeft, false);
        }
        assert!((sim.look_sensitivity - 0.4).abs() < 1e-4);
        let snap_lo = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            snap_lo
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "SENS 40%")
        );

        for _ in 0..14 {
            input.begin_frame();
            input.set_key(Key::BracketRight, true);
            sim.step(1.0 / 60.0, &input);
            input.set_key(Key::BracketRight, false);
        }
        assert!((sim.look_sensitivity - 2.2).abs() < 1e-4);
        let snap_hi = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            snap_hi
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "SENS 220%")
        );

        // 2. Clickless `F` fires infantry blaster, `Z` engages ADS, `I/J/K/L` steers without conflict
        let mut inf_in = InputState::default();
        let yaw_before = sim.world.player().yaw;
        inf_in.set_key(Key::F, true);
        inf_in.set_key(Key::Z, true);
        inf_in.set_key(Key::L, true);
        let p_proj_before = sim
            .world
            .projectiles
            .iter()
            .filter(|p| p.owner_is_player)
            .count();
        sim.step(1.0 / 60.0, &inf_in);
        let p_proj_after = sim
            .world
            .projectiles
            .iter()
            .filter(|p| p.owner_is_player)
            .count();
        assert!(
            p_proj_after > p_proj_before,
            "clickless F should fire infantry blaster"
        );
        assert!(sim.ads_factor > 0.0, "Z should smoothly engage ADS");
        assert!(
            sim.world.player().yaw < yaw_before,
            "L key should smoothly turn yaw right"
        );

        // Two-finger scroll on foot adjusts 3P zoom when away from friendly CP
        let h_center = sim.world.map.terrain_height(0.0, 0.0);
        sim.world.player_mut().position = Vec3::new(0.0, h_center, 0.0);
        let zoom_before = sim.cam_zoom_offset;
        let scroll_in = InputState {
            scroll_delta: 2.0,
            ..Default::default()
        };
        sim.step(1.0 / 60.0, &scroll_in);
        assert!(
            sim.cam_zoom_offset < zoom_before,
            "scroll on foot should adjust 3P camera zoom"
        );

        // 3. In starfighter: `T` inverts pitch, scroll adjusts throttle & horizontal roll, `F` fires lasers, `Q` fires missile
        let pad_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let ship_pos = sim.world.starfighters[pad_idx].position;
        sim.world.player_mut().position = ship_pos + Vec3::new(3.0, 0.0, 0.0);
        let mut board_in = InputState::default();
        board_in.set_key(Key::E, true);
        sim.step(1.0 / 60.0, &board_in);
        assert!(sim.world.player().in_ship_id.is_some());

        // Move ship to open air for flight control checks
        {
            let s = &mut sim.world.starfighters[pad_idx];
            s.position = Vec3::new(0.0, 450.0, 0.0);
            s.throttle = 0.2;
            s.speed = 60.0;
            s.pitch = 0.0;
            s.pitch_rate = 0.0;
        }
        // Scroll throttle up + horizontal scroll strafe/bank + clickless F & Q
        let mut ship_in = InputState {
            scroll_delta: 3.0,
            scroll_delta_x: 2.0,
            ..Default::default()
        };
        ship_in.set_key(Key::F, true);
        ship_in.set_key(Key::Q, true);
        let before_ship_proj = sim.world.projectiles.len();
        sim.step(1.0 / 60.0, &ship_in);
        let s = &sim.world.starfighters[pad_idx];
        assert!(
            s.throttle > 0.35,
            "two-finger scroll_delta should raise ship throttle, got {}",
            s.throttle
        );
        assert!(
            s.visual_bank.abs() > 0.01,
            "two-finger scroll_delta_x should bank/strafe starfighter"
        );
        let spawned = &sim.world.projectiles[before_ship_proj..];
        assert!(
            spawned
                .iter()
                .any(|p| p.kind == ProjectileKind::FighterLaser),
            "clickless F should fire twin fighter lasers"
        );
        assert!(
            spawned.iter().any(|p| p.kind == ProjectileKind::Missile),
            "clickless Q should launch lock-on missile"
        );

        // `T` toggles invert_flight_pitch and reverses pitch input response
        let mut inv_in = InputState::default();
        inv_in.set_key(Key::T, true);
        sim.step(1.0 / 60.0, &inv_in);
        assert!(sim.invert_flight_pitch);
        let snap_inv = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            snap_inv
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "FLIGHT PITCH INVERT ON")
        );
        sim.world.starfighters[pad_idx].pitch = 0.0;
        sim.world.starfighters[pad_idx].pitch_rate = 0.0;
        let mut pitch_in = InputState::default();
        pitch_in.set_key(Key::I, true);
        sim.step(1.0 / 60.0, &pitch_in);
        let pitch_inverted = sim.world.starfighters[pad_idx].pitch;
        assert!(
            pitch_inverted < 0.0,
            "inverted pitch with Key::I should nose down, got {pitch_inverted}"
        );
    }

    #[test]
    fn starfighter_boost_auto_spools_from_zero_and_low_hover_auto_levels() {
        let mut sim = Simulation::new(204);
        sim.game_phase = GamePhase::Playing;
        let pad_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let ship_id = sim.world.starfighters[pad_idx].id;
        let gy = sim.world.ground_support_y(0.0, 0.0);
        sim.world.player_mut().in_ship_id = Some(ship_id);
        {
            let s = &mut sim.world.starfighters[pad_idx];
            s.pilot = PilotKind::Player;
            s.alive = true;
            s.position = Vec3::new(0.0, gy + 12.0, 0.0);
            s.throttle = 0.0;
            s.speed = 0.0;
            s.pitch = 0.45;
            s.velocity = Vec3::new(0.0, -8.0, 0.0);
        }

        // Low-altitude hover with no pitch input gently auto-levels pitch toward 0 and damps vy
        let idle = InputState::default();
        for _ in 0..30 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.starfighters[pad_idx].pitch.abs() < 0.18,
            "low-altitude hover should auto-level pitch, got {}",
            sim.world.starfighters[pad_idx].pitch
        );

        // Holding Shift from throttle == 0.0 immediately spools throttle >= 0.75 & activates boost
        sim.world.starfighters[pad_idx].throttle = 0.0;
        sim.world.starfighters[pad_idx].speed = 0.0;
        let mut boost_in = InputState::default();
        boost_in.set_key(Key::Shift, true);
        sim.step(1.0 / 60.0, &boost_in);
        let s = &sim.world.starfighters[pad_idx];
        assert!(s.boosting, "Shift should engage boost from parked/hover");
        assert!(
            s.throttle >= 0.75,
            "Shift should auto-spool throttle >= 0.75 from 0, got {}",
            s.throttle
        );
    }

    #[test]
    fn procedural_animations_emit_yaw_split_dodge_roll_muzzle_flash_jetpack_and_vehicle_motion() {
        let mut sim = Simulation::new(205);
        sim.game_phase = GamePhase::Playing;
        sim.first_person = false;
        let tel = TelemetrySnapshot::default();

        // 1. Strafing separates legs_yaw smoothly from upper-body aim yaw
        {
            let p = sim.world.player_mut();
            p.yaw = 0.0;
            p.legs_yaw = 0.0;
            p.velocity = Vec3::new(10.0, 0.0, 0.0);
            update_trooper_legs_yaw(p, 0.15);
            assert!(
                (p.legs_yaw - p.yaw).abs() > 0.25,
                "strafing should yaw hips toward travel direction, legs_yaw={}",
                p.legs_yaw
            );
        }

        // 2. Muzzle flash & jetpack plumes emit additive instances
        let mut opaque = Vec::new();
        let mut additive = Vec::new();
        {
            let p = sim.world.player_mut();
            p.dodge_timer = 0.0;
            p.recoil_timer = 0.10;
            p.muzzle_flash_timer = 0.045;
            p.jet_active = true;
            emit_trooper_instances(p, 1.5, &mut opaque, &mut additive);
        }
        assert_eq!(opaque.len(), 7, "trooper rig emits 7 opaque meshes");
        assert!(
            additive.iter().any(|i| i.mesh == MeshId::ExplosionSphere),
            "firing trooper should emit additive muzzle flash"
        );
        let jet_plumes = additive.iter().filter(|i| i.mesh == MeshId::Cone).count();
        assert_eq!(
            jet_plumes, 2,
            "jetpack_active trooper should emit twin additive inverted-cone jet plumes"
        );

        // 3. 360-deg dodge roll rotates all parts cohesively (head stays ~0.66m from torso)
        opaque.clear();
        additive.clear();
        {
            let p = sim.world.player_mut();
            p.dodge_timer = 0.21; // mid-roll (180 deg inverted!)
            p.dodge_dir = Vec3::NEG_Z;
            emit_trooper_instances(p, 1.5, &mut opaque, &mut additive);
        }
        let body = opaque
            .iter()
            .find(|i| i.mesh == MeshId::TrooperBody)
            .unwrap();
        let head = opaque
            .iter()
            .find(|i| i.mesh == MeshId::TrooperHead)
            .unwrap();
        let body_pos = body.model.w_axis.truncate();
        let head_pos = head.model.w_axis.truncate();
        let neck_dist = body_pos.distance(head_pos);
        assert!(
            (neck_dist - 0.66).abs() < 0.02,
            "dodge-roll head must stay rigidly attached to torso collar (dist={neck_dist})"
        );
        assert!(
            head_pos.y < body_pos.y,
            "at mid-roll (180 deg) trooper head should be inverted below torso!"
        );

        // 4. Starfighter wingtip muzzle flash emits additive spheres in snapshot
        let ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.pilot == PilotKind::Ai)
            .unwrap();
        sim.world.starfighters[ship_idx].alive = true;
        sim.world.starfighters[ship_idx].muzzle_flash_timer = 0.04;
        let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            snap.additive
                .iter()
                .any(|i| i.mesh == MeshId::ExplosionSphere),
            "firing starfighter should emit additive wingtip muzzle flashes"
        );
    }

    #[test]
    fn pause_freezes_simulation_mutes_audio_and_allows_utility_hotkeys() {
        let mut sim = Simulation::new(210);
        // Esc / P on Title screen must not enter Paused
        let mut title_pause = InputState::default();
        title_pause.set_key(Key::Escape, true);
        title_pause.set_key(Key::P, true);
        sim.step(1.0 / 60.0, &title_pause);
        assert_eq!(sim.game_phase, GamePhase::Title);

        sim.game_phase = GamePhase::Playing;
        let idle = InputState::default();
        for _ in 0..30 {
            sim.step(1.0 / 60.0, &idle);
        }
        sim.interact_prompt = Some("[E] BOARD STARFIGHTER".to_string());

        // Press P during Playing -> immediate Paused, cleared interact_prompt, muted audio
        let mut pause_in = InputState::default();
        pause_in.set_key(Key::P, true);
        let (ev, eng) = sim.step(1.0 / 60.0, &pause_in);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert!(sim.interact_prompt.is_none());
        assert!(ev.is_empty());
        assert!(eng.muted, "continuous audio must be muted while paused");

        // Snapshot full simulation state
        let frozen_time = sim.time;
        let frozen_player_pos = sim.world.player().position;
        let frozen_cloud_pos = sim.world.clouds[0].position;
        let frozen_asteroid_rot = sim.world.asteroids[0].rotation;
        let frozen_ai_positions: Vec<Vec3> =
            sim.world.troopers.iter().map(|t| t.position).collect();
        let frozen_proj_count = sim.world.projectiles.len();
        let frozen_tickets = (sim.vanguard_tickets, sim.dominion_tickets);

        // Step 60 frames while paused with movement/look inputs -> everything stays completely frozen
        let mut busy = InputState::default();
        busy.set_key(Key::W, true);
        busy.set_key(Key::Space, true);
        busy.set_key(Key::F, true);
        busy.mouse_delta = Vec2::new(24.0, -12.0);
        for _ in 0..60 {
            let (ev, eng) = sim.step(1.0 / 60.0, &busy);
            assert!(ev.is_empty());
            assert!(eng.muted);
            busy.begin_frame();
        }
        assert_eq!(sim.time, frozen_time);
        assert_eq!(sim.world.player().position, frozen_player_pos);
        assert_eq!(sim.world.clouds[0].position, frozen_cloud_pos);
        assert_eq!(sim.world.asteroids[0].rotation, frozen_asteroid_rot);
        let after_ai_positions: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
        assert_eq!(after_ai_positions, frozen_ai_positions);
        assert_eq!(sim.world.projectiles.len(), frozen_proj_count);
        assert_eq!((sim.vanguard_tickets, sim.dominion_tickets), frozen_tickets);

        // Utility hotkeys (F3, [/], T) still work cleanly while paused without advancing time
        let base_sens = sim.look_sensitivity;
        let mut util = InputState::default();
        util.set_key(Key::F3, true);
        util.set_key(Key::BracketRight, true);
        util.set_key(Key::T, true);
        sim.step(1.0 / 60.0, &util);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert_eq!(sim.time, frozen_time);
        assert!(sim.show_telemetry);
        assert!(sim.look_sensitivity > base_sens);
        assert!(sim.invert_flight_pitch);
    }

    #[test]
    fn pause_resume_variants_prevent_stray_fire_and_r_restarts_match() {
        let mut sim = Simulation::new(211);
        sim.game_phase = GamePhase::Playing;

        // Verify Esc pauses and Esc / P / Enter each resume cleanly without firing
        for resume_key in [Key::Escape, Key::P, Key::Enter] {
            let mut esc = InputState::default();
            esc.set_key(Key::Escape, true);
            sim.step(1.0 / 60.0, &esc);
            assert_eq!(sim.game_phase, GamePhase::Paused);

            let proj_before = sim.world.projectiles.len();
            let mut res = InputState::default();
            res.set_key(resume_key, true);
            let (ev, eng) = sim.step(1.0 / 60.0, &res);
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert!(!eng.muted);
            assert!(ev.is_empty());
            assert_eq!(sim.world.projectiles.len(), proj_before);
        }

        // Click-to-resume on the RESUME button (held across multiple frames) must NEVER fire a stray infantry shot
        let mut pause_in = InputState::default();
        pause_in.set_key(Key::P, true);
        sim.step(1.0 / 60.0, &pause_in);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        sim.world.player_mut().fire_cooldown = 0.0;
        let heat_before = sim.world.player().weapon_heat;

        let pause_layout = menu_layout::PauseMenuLayout::from_screen(1280.0, 720.0);
        let mut click = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: pause_layout.button_center_px(menu_layout::PauseButton::Resume),
            ..InputState::default()
        };
        click.set_mouse_left(true);
        let (ev0, eng0) = sim.step(1.0 / 60.0, &click);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(!eng0.muted);
        assert!(ev0.is_empty());
        assert_eq!(sim.world.player().weapon_heat, heat_before);

        // Keep LMB held for 12 more frames -> still zero stray shots
        click.begin_frame();
        for _ in 0..12 {
            sim.step(1.0 / 60.0, &click);
            assert_eq!(
                sim.world.player().weapon_heat,
                heat_before,
                "holding resume click must not fire a stray infantry bolt"
            );
        }

        // Release LMB, let guard finish, then intentional click fires normally
        click.set_mouse_left(false);
        for _ in 0..10 {
            sim.step(1.0 / 60.0, &click);
        }
        click.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click);
        assert!(
            sim.world.player().weapon_heat > heat_before,
            "intentional click after releasing resume click must fire"
        );

        // Also verify click-to-resume guard while piloting a starfighter
        let pad_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let ship_id = sim.world.starfighters[pad_idx].id;
        sim.world.starfighters[pad_idx].pilot = PilotKind::Player;
        sim.world.starfighters[pad_idx].fire_cooldown = 0.0;
        sim.world.starfighters[pad_idx].weapon_heat = 0.0;
        sim.world.player_mut().in_ship_id = Some(ship_id);

        let mut p_ship = InputState::default();
        p_ship.set_key(Key::Escape, true);
        let (_, eng_ship_paused) = sim.step(1.0 / 60.0, &p_ship);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert!(eng_ship_paused.muted);

        let mut ship_click = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: pause_layout.button_center_px(menu_layout::PauseButton::Resume),
            ..InputState::default()
        };
        ship_click.set_mouse_left(true);
        sim.step(1.0 / 60.0, &ship_click);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        ship_click.begin_frame();
        for _ in 0..6 {
            sim.step(1.0 / 60.0, &ship_click);
            assert_eq!(
                sim.world.fighter_by_id(ship_id).unwrap().weapon_heat,
                0.0,
                "holding resume click in starfighter must not fire stray lasers"
            );
        }

        // Press R while Paused -> clean reset_match() preserving user preferences & advancing seed/map rev
        sim.show_telemetry = true;
        sim.invert_flight_pitch = true;
        sim.vanguard_tickets = 77;
        sim.dominion_tickets = 42;
        let pre_restart_seed = sim.world.seed;
        let pre_restart_rev = sim.map_generation_rev;
        sim.game_phase = GamePhase::Paused;
        let mut restart = InputState::default();
        restart.set_key(Key::R, true);
        let (_, eng_restart) = sim.step(1.0 / 60.0, &restart);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(!eng_restart.muted);
        assert_eq!(sim.vanguard_tickets, sim.starting_tickets);
        assert_eq!(sim.dominion_tickets, sim.starting_tickets);
        assert_eq!(sim.time, 0.0);
        assert_eq!(sim.world.seed, pre_restart_seed.wrapping_add(1));
        assert_eq!(sim.map_generation_rev, pre_restart_rev + 1);
        assert!(sim.show_telemetry);
        assert!(sim.invert_flight_pitch);
    }

    #[test]
    fn title_map_controls_and_rematch_regenerate_seed_and_bump_revision() {
        let mut sim = Simulation::new(42);
        assert_eq!(sim.game_phase, GamePhase::Title);
        let rev0 = sim.map_generation_rev;
        let biome0 = sim.world.map.biome;
        let arch0 = sim.world.map.archetype;

        // [B] cycles biome live on Title screen and bumps map_generation_rev
        let mut inp = InputState::default();
        inp.set_key(Key::B, true);
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.biome, biome0.next());
        assert_eq!(sim.map_generation_rev, rev0 + 1);

        // [M] cycles the 5 outdoor terrain archetypes live on Title screen
        inp.begin_frame();
        inp.set_key(Key::B, false);
        inp.set_key(Key::M, true);
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.world.map.archetype, arch0.next());
        assert_eq!(sim.map_generation_rev, rev0 + 2);

        let mut expected_rev = rev0 + 2;

        // [N] rolls a brand-new seed and clears manual outdoor biome/archetype overrides
        let pre_outdoor_seed = sim.world.seed;
        inp.begin_frame();
        inp.set_key(Key::M, false);
        inp.set_key(Key::N, true);
        sim.step(1.0 / 60.0, &inp);
        expected_rev += 1;
        assert_ne!(sim.world.seed, pre_outdoor_seed);
        assert!(sim.map_overrides.biome.is_none());
        assert!(sim.map_overrides.archetype.is_none());
        assert_eq!(sim.map_generation_rev, expected_rev);

        // Rematch via reset_match advances seed & bumps revision for GPU hot-swap
        let pre_seed = sim.world.seed;
        sim.reset_match();
        assert_eq!(sim.world.seed, pre_seed.wrapping_add(1));
        assert_eq!(sim.map_generation_rev, expected_rev + 1);
        assert_eq!(sim.game_phase, GamePhase::Playing);
    }

    #[test]
    fn capture_tour_succeeds_across_diverse_seeds_and_archetypes() {
        for (seed, biome, arch) in [
            (
                101,
                crate::terrain_math::BiomeId::CryoTundra,
                crate::terrain_math::MapArchetype::CalderaBasin,
            ),
            (
                777,
                crate::terrain_math::BiomeId::VolcanicAsh,
                crate::terrain_math::MapArchetype::TwinRidges,
            ),
        ] {
            let mut sim = Simulation::new_with_overrides(
                seed,
                MapOverrides {
                    biome: Some(biome),
                    archetype: Some(arch),
                    ..MapOverrides::default()
                },
            );
            let shots = sim.build_capture_tour(1280.0 / 720.0);
            assert_eq!(shots.len(), 7);
            // Verify both orbital cruisers project cleanly in Shot 5 on every seed
            let s5 = &shots[4].snapshot;
            let v5 = Mat4::look_at_rh(s5.camera_eye, s5.camera_target, s5.camera_up);
            let p5 = Mat4::perspective_rev_z(
                deg_to_rad(s5.camera_fov_deg),
                1280.0 / 720.0,
                0.25,
                45_000.0,
            );
            let vp5 = p5 * v5;
            for ship in &sim.world.capital_ships {
                let sp = world_to_screen(&vp5, ship.position, 1.0, 1.0)
                    .expect("cruiser must be in frame");
                assert!((0.05..=0.95).contains(&sp.x) && (0.05..=0.90).contains(&sp.y));
            }
            // Verify Central CP projects cleanly in Shot 6 re-entry dive
            let cp_sp = shots[5].snapshot.hud.command_posts[2]
                .screen_pos
                .expect("CP2 visible in dive");
            assert!((0.20..=0.80).contains(&cp_sp.x) && (0.20..=0.80).contains(&cp_sp.y));
        }
    }

    #[test]
    fn initial_units_and_safe_spawns_never_overlap_structures_across_ten_seeds() {
        for s in 0..10u64 {
            let world = World::new(300 + s * 37);
            // 1. ZERO initial troopers intersect any blocking StructureProp AABB
            for (ti, t) in world.troopers.iter().enumerate() {
                assert!(
                    !world.overlaps_any_structure(t.position, 0.35, 1.85),
                    "seed {}: initial trooper {ti} overlaps structure at {:?}",
                    world.seed,
                    t.position
                );
            }
            // 2. ZERO initial hover tanks intersect any blocking StructureProp AABB
            for (hi, tank) in world.hover_tanks.iter().enumerate() {
                assert!(
                    !world.overlaps_any_structure(tank.position, 1.5, 2.2),
                    "seed {}: initial tank {hi} overlaps structure at {:?}",
                    world.seed,
                    tank.position
                );
            }
            // 3. safe_spawn_point_for_cp NEVER intersects any StructureProp AABB for any CP/faction
            for cp_idx in 0..world.command_posts.len() {
                let cp_pos = world.command_posts[cp_idx].position;
                let pref = (world.command_posts[2].position - cp_pos).normalize_or_zero();
                for fac in [Faction::Vanguard, Faction::Dominion] {
                    let pt = world.safe_spawn_point_for_cp(cp_idx, pref, fac, (s as f32) * 0.7);
                    assert!(
                        !world.overlaps_any_structure(pt, 0.35, 1.85),
                        "seed {}: safe_spawn_point_for_cp({cp_idx}, {fac:?}) overlaps structure",
                        world.seed
                    );
                }
            }
        }

        // Verify enemy-aware selection picks a candidate away from a close enemy camping the CP
        let mut world = World::new(42);
        for t in &mut world.troopers {
            t.alive = false;
        }
        for tank in &mut world.hover_tanks {
            tank.alive = false;
        }
        let cp0 = world.command_posts[0].position;
        let camper_pos = cp0 + Vec3::new(22.0, 0.0, 0.0);
        world.troopers[15].alive = true;
        world.troopers[15].faction = Faction::Dominion;
        world.troopers[15].position = camper_pos;
        let chosen = world.safe_spawn_point_for_cp(0, Vec3::X, Faction::Vanguard, 0.0);
        assert!(
            chosen.distance(camper_pos) > 28.0,
            "safe spawn must steer away from nearby enemy camper, got dist={}",
            chosen.distance(camper_pos)
        );
    }

    #[test]
    fn line_of_sight_detects_bunkers_and_open_space_and_barricade_aabb_matches_rotation() {
        let world = World::new(42);
        let bunker = world
            .structures
            .iter()
            .find(|p| p.mesh == MeshId::Bunker)
            .expect("map must contain bunkers");
        let c = bunker.aabb.center();
        let half = bunker.aabb.half_extents();
        let a = Vec3::new(c.x - half.x - 6.0, c.y, c.z);
        let b = Vec3::new(c.x + half.x + 6.0, c.y, c.z);
        assert!(
            !world.has_line_of_sight(a, b),
            "ray straight through bunker must be blocked"
        );
        let a_high = Vec3::new(a.x, bunker.aabb.max.y + 8.0, a.z);
        let b_high = Vec3::new(b.x, bunker.aabb.max.y + 8.0, b.z);
        assert!(
            world.has_line_of_sight(a_high, b_high),
            "open air ray above bunker must have clear LOS"
        );

        // Verify chest-high barricades use tight orientation-matched AABBs (not fat 2.2x2.2 boxes)
        let barricade = world
            .structures
            .iter()
            .find(|p| p.mesh == MeshId::Cube)
            .expect("map must contain tactical barricades");
        let bhalf = barricade.aabb.half_extents();
        assert!(
            bhalf.x.min(bhalf.z) < 2.2 || (bhalf.x - bhalf.z).abs() < 0.5,
            "barricade AABB must reflect rotated 5.6x1.25 geometry, got {bhalf:?}"
        );
        assert!((bhalf.y - 0.7).abs() < 0.05);
    }

    #[test]
    fn spawn_protection_blocks_damage_until_expiry_or_firing_and_defaults_to_frontline_cp() {
        let mut sim = Simulation::new(404);
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
        }
        // Vanguard holds home & focal CP -> death should default spawn cursor to focal frontline CP!
        let center_id = sim.world.map.center_cp_idx();
        sim.world.command_posts[0].owner = Faction::Vanguard;
        sim.world.command_posts[center_id].owner = Faction::Vanguard;
        sim.selected_spawn_cp = 0;

        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 0.0;
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(
            sim.selected_spawn_cp, center_id,
            "Respawn cursor should default to friendly CP closest to center ({center_id})"
        );

        // Deploy via Enter -> grants 1.5s spawn_invuln_timer
        let mut deploy = InputState::default();
        deploy.set_key(Key::Enter, true);
        sim.step(1.0 / 60.0, &deploy);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!((sim.world.player().spawn_invuln_timer - 1.5).abs() < 0.05);

        // Damage is blocked while spawn-protected
        let hp0 = sim.world.player().health;
        let sh0 = sim.world.player().shield;
        let (sh_hit, killed) = sim.world.player_mut().take_damage(80.0);
        assert!(!sh_hit && !killed);
        assert_eq!(sim.world.player().health, hp0);
        assert_eq!(sim.world.player().shield, sh0);

        // Firing primary immediately cancels spawn protection!
        let mut fire = InputState::default();
        fire.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &fire);
        assert_eq!(sim.world.player().spawn_invuln_timer, 0.0);
        sim.world.player_mut().take_damage(25.0);
        assert!(
            sim.world.player().shield < sh0 || sim.world.player().health < hp0,
            "player must take damage immediately after cancelling spawn protection by firing"
        );

        // Natural expiry after > 1.5s also restores vulnerability
        sim.world.player_mut().spawn_invuln_timer = 1.5;
        for _ in 0..96 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(sim.world.player().spawn_invuln_timer, 0.0);
        let sh_before = sim.world.player().shield;
        sim.world.player_mut().take_damage(20.0);
        assert!(sim.world.player().shield < sh_before);
    }

    #[test]
    fn friendly_cp_resupply_aura_heals_health_and_restores_ammo() {
        let mut sim = Simulation::new(405);
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for s in &mut sim.world.starfighters {
            if s.pilot == PilotKind::Ai {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        // Stand inside friendly Vanguard CP0 with damaged HP and expended ordnance
        let cp0 = sim.world.command_posts[0].position;
        {
            let p = sim.world.player_mut();
            p.position = cp0 + Vec3::new(4.0, 0.0, 4.0);
            p.health = 50.0;
            p.ammo = 2;
            p.resupply_timer = 0.0;
        }
        let idle = InputState::default();
        for _ in 0..372 {
            // 6.2 seconds at 60 Hz -> +62 HP (capped at 100) and +1 ammo
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            (sim.world.player().health - sim.world.player().max_health).abs() < 0.05,
            "friendly CP aura should heal +10 HP/s up to max_health, got {}",
            sim.world.player().health
        );
        assert_eq!(
            sim.world.player().ammo,
            3,
            "friendly CP aura should restore +1 secondary ammo every 6s"
        );

        // Outside friendly CP (Neutral CP2) -> no heal & no resupply
        let cp2 = sim.world.command_posts[2].position;
        sim.world.command_posts[2].owner = Faction::Neutral;
        {
            let p = sim.world.player_mut();
            p.position = cp2 + Vec3::new(4.0, 0.0, 4.0);
            p.health = 60.0;
            p.ammo = 2;
            p.resupply_timer = 0.0;
        }
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!((sim.world.player().health - 60.0).abs() < 0.01);
        assert_eq!(sim.world.player().ammo, 2);
    }

    #[test]
    fn weapon_ttk_headshots_falloff_anti_armor_and_engineer_perks_work() {
        let mut sim = Simulation::new(501);
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
        }
        for s in &mut sim.world.starfighters {
            if s.pilot == PilotKind::Ai {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }

        // 1. Class agility hierarchy: Infiltrator > Engineer > Jet > Marksman > Trooper > Heavy
        let mut speeds = [0.0f32; 6];
        for (i, cls) in InfantryClass::ALL.into_iter().enumerate() {
            sim.world.player_mut().apply_class(cls);
            sim.world.player_mut().recoil_timer = 0.0;
            speeds[i] = sim.world.player().move_speed();
        }
        assert!(
            speeds[InfantryClass::Infiltrator as usize] > speeds[InfantryClass::Engineer as usize]
                && speeds[InfantryClass::Engineer as usize] > speeds[InfantryClass::Jet as usize]
                && speeds[InfantryClass::Jet as usize] > speeds[InfantryClass::Marksman as usize]
                && speeds[InfantryClass::Marksman as usize]
                    > speeds[InfantryClass::Trooper as usize]
                && speeds[InfantryClass::Trooper as usize] > speeds[InfantryClass::Heavy as usize],
            "expected Infiltrator > Engineer > Jet > Marksman > Trooper > Heavy agility, got {speeds:?}"
        );
        sim.world.player_mut().apply_class(InfantryClass::Heavy);
        let heavy_walk = sim.world.player().move_speed();
        sim.world.player_mut().recoil_timer = 0.10;
        let heavy_firing = sim.world.player().move_speed();
        assert!(
            ((heavy_firing / heavy_walk) - 0.75).abs() < 1e-3,
            "Heavy Rotary Chaingun should move at 0.75x speed while spooled/firing"
        );

        // 2. Engineer 7-pellet Arc Scattergun conical pattern & smooth range falloff (<=26m vs >=56m)
        sim.selected_class = InfantryClass::Engineer;
        sim.world.player_mut().apply_class(InfantryClass::Engineer);
        sim.world.projectiles.clear();
        let mut fire_in = InputState::default();
        fire_in.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &fire_in);
        let pellets: Vec<&Projectile> = sim
            .world
            .projectiles
            .iter()
            .filter(|p| matches!(p.kind, ProjectileKind::WeaponShot { weapon_id: 6, .. }))
            .collect();
        assert_eq!(
            pellets.len(),
            7,
            "Engineer Arc Scattergun must fire 7 pellets"
        );
        let close_dmg = pellets[0].effective_damage(pellets[0].origin + Vec3::new(0.0, 0.0, 12.0));
        let mid_dmg = pellets[0].effective_damage(pellets[0].origin + Vec3::new(0.0, 0.0, 41.0));
        let far_dmg = pellets[0].effective_damage(pellets[0].origin + Vec3::new(0.0, 0.0, 70.0));
        assert!((close_dmg - 16.5).abs() < 1e-3);
        assert!(mid_dmg < close_dmg && mid_dmg > far_dmg);
        assert!(
            (far_dmg - 16.5 * 0.30).abs() < 1e-3,
            "expected 0.30x far falloff, got {far_dmg}"
        );

        // 3. Marksman 1.6x headshot (>= 135 dmg) & +125 HEADSHOT kill popup vs Trooper 1.4x headshot
        let target_base = Vec3::new(0.0, sim.world.map.terrain_height(0.0, 0.0), 0.0);
        let idle = InputState::default();
        let start_ehp = {
            let enemy = &mut sim.world.troopers[15];
            enemy.alive = true;
            enemy.faction = Faction::Dominion;
            enemy.apply_class(InfantryClass::Heavy);
            enemy.riot_shield_hp = 0.0; // lowered to verify raw sniper headshot damage
            enemy.riot_shield_regen_delay = 10.0;
            enemy.spawn_invuln_timer = 0.0;
            enemy.position = target_base;
            enemy.max_health + enemy.max_shield
        };
        sim.world.projectiles.clear();
        let hs_pos = target_base + Vec3::new(0.0, 1.62, -2.0);
        sim.world.spawn_projectile(Projectile {
            position: hs_pos,
            origin: hs_pos,
            velocity: Vec3::new(0.0, 0.0, 520.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::SniperBolt,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 85.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.5, 0.98, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let heavy_rem = sim.world.troopers[15].health + sim.world.troopers[15].shield;
        let sniper_hs_dmg = start_ehp - heavy_rem;
        assert!(
            sniper_hs_dmg >= 135.5 && (sniper_hs_dmg - 136.0).abs() < 0.2,
            "Marksman 1.6x headshot should deal 136 dmg (>=135), got {sniper_hs_dmg}"
        );

        // Fatal Marksman headshot on Dominion Marksman (120 EHP) emits +125 HEADSHOT score popup
        sim.world.troopers[15].alive = false;
        sim.score_popups.clear();
        sim.kill_marker = 0.0;
        let p16 = Vec3::new(
            target_base.x + 6.0,
            sim.world
                .ground_support_y(target_base.x + 6.0, target_base.z),
            target_base.z,
        );
        {
            let enemy = &mut sim.world.troopers[16];
            enemy.alive = true;
            enemy.faction = Faction::Dominion;
            enemy.apply_class(InfantryClass::Marksman); // 85 + 35 = 120 EHP
            enemy.spawn_invuln_timer = 0.0;
            enemy.position = p16;
        }
        let hs_kill_pos = p16 + Vec3::new(0.0, 1.62, -2.0);
        sim.world.spawn_projectile(Projectile {
            position: hs_kill_pos,
            origin: hs_kill_pos,
            velocity: Vec3::new(0.0, 0.0, 520.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::SniperBolt,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 85.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.5, 0.98, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert!(
            !sim.world.troopers[16].alive,
            "136 dmg headshot must one-shot 120 EHP Marksman"
        );
        assert!(
            sim.score_popups
                .iter()
                .any(|p| p.text == "HEADSHOT" && p.points == 125),
            "headshot kill must emit +125 HEADSHOT popup, got {:?}",
            sim.score_popups
        );
        assert!(
            sim.kill_marker >= 0.5,
            "headshot kill must trigger stronger kill marker"
        );

        // Trooper 1.4x direct headshot (28 * 1.4 = 39.2 dmg)
        let p17 = Vec3::new(
            target_base.x - 6.0,
            sim.world
                .ground_support_y(target_base.x - 6.0, target_base.z),
            target_base.z,
        );
        let trooper_start_ehp = {
            let enemy = &mut sim.world.troopers[17];
            enemy.alive = true;
            enemy.faction = Faction::Dominion;
            enemy.apply_class(InfantryClass::Trooper);
            enemy.spawn_invuln_timer = 0.0;
            enemy.position = p17;
            enemy.max_health + enemy.max_shield
        };
        let t_hs = p17 + Vec3::new(0.0, 1.62, -2.0);
        sim.world.spawn_projectile(Projectile {
            position: t_hs,
            origin: t_hs,
            velocity: Vec3::new(0.0, 0.0, 265.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 28.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.24, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let trooper_hs_dmg =
            trooper_start_ehp - (sim.world.troopers[17].health + sim.world.troopers[17].shield);
        assert!(
            (trooper_hs_dmg - 39.2).abs() < 0.2,
            "Trooper 1.4x headshot should deal 39.2 dmg, got {trooper_hs_dmg}"
        );

        // 4. Heavy AT Rocket deals 2.0x anti-armor damage (330 dmg) to Hover Tank & Starfighter
        let dom_tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        let tank_x = target_base.x + 6.0;
        let tank_pos = Vec3::new(
            tank_x,
            sim.world.map.terrain_height(tank_x, target_base.z) + 1.45,
            target_base.z,
        );
        {
            let tank = &mut sim.world.hover_tanks[dom_tank_idx];
            tank.alive = true;
            tank.position = tank_pos;
            tank.health = tank.max_health; // 480
            tank.shield = tank.max_shield; // 180 -> 660 EHP
        }
        let dom_ehp_before = sim.world.hover_tanks[dom_tank_idx].max_health
            + sim.world.hover_tanks[dom_tank_idx].max_shield;
        let r_origin = tank_pos + Vec3::new(0.0, 1.4, -3.0);
        sim.world.spawn_projectile(Projectile {
            position: r_origin,
            origin: r_origin,
            velocity: Vec3::new(0.0, 0.0, 195.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::Rocket,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 165.0,
            splash_radius: 11.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [1.0, 0.56, 0.15, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let tank_after = &sim.world.hover_tanks[dom_tank_idx];
        let tank_dmg_taken = dom_ehp_before - (tank_after.health + tank_after.shield);
        assert!(
            (tank_dmg_taken - 330.0).abs() < 1.0,
            "Heavy AT Rocket must deal 2.0x (330) anti-armor dmg to Hover Tank, got {tank_dmg_taken}"
        );

        let dom_ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Dominion && s.pilot == PilotKind::Parked)
            .unwrap();
        let ship_pos = Vec3::new(0.0, 420.0, 0.0);
        {
            let ds = &mut sim.world.starfighters[dom_ship_idx];
            ds.alive = true;
            ds.position = ship_pos;
            ds.health = 240.0;
            ds.shield = 120.0; // 360 EHP test bed so exact 2.0x (330) delta is observable
        }
        let rs_origin = ship_pos + Vec3::new(0.0, 0.0, -3.0);
        sim.world.spawn_projectile(Projectile {
            position: rs_origin,
            origin: rs_origin,
            velocity: Vec3::new(0.0, 0.0, 195.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::Rocket,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 165.0,
            splash_radius: 11.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [1.0, 0.56, 0.15, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let ds_after = &sim.world.starfighters[dom_ship_idx];
        let ship_dmg_taken = 360.0 - (ds_after.health + ds_after.shield);
        assert!(
            (ship_dmg_taken - 330.0).abs() < 1.0,
            "Heavy AT Rocket must deal 2.0x (330) anti-armor dmg to Starfighter, got {ship_dmg_taken}"
        );

        // 5. Engineer Field Repair Burst heals self/allies (+55 HP, full shield) + Tanks & Ships (+130 HP)
        let van_tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Vanguard)
            .unwrap();
        let van_ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let repair_spot = target_base + Vec3::new(-80.0, 0.0, 0.0);
        {
            let p = sim.world.player_mut();
            p.apply_class(InfantryClass::Engineer);
            p.position = repair_spot;
            p.health = 40.0;
            p.shield = 0.0;
            p.secondary_cooldown = 0.0;
            p.ammo = 4;
        }
        {
            let ally = &mut sim.world.troopers[1];
            ally.alive = true;
            ally.faction = Faction::Vanguard;
            ally.position = repair_spot + Vec3::new(6.0, 0.0, 0.0);
            ally.health = 30.0;
            ally.shield = 0.0;
        }
        {
            let vt = &mut sim.world.hover_tanks[van_tank_idx];
            vt.alive = true;
            vt.position = repair_spot + Vec3::new(12.0, 1.4, 0.0);
            vt.health = 200.0;
            vt.shield = 0.0;
        }
        {
            let vs = &mut sim.world.starfighters[van_ship_idx];
            vs.alive = true;
            vs.position = repair_spot + Vec3::new(-12.0, 2.4, 0.0);
            vs.health = 60.0;
            vs.shield = 0.0;
        }
        let mut q_in = InputState::default();
        q_in.set_key(Key::Q, true);
        sim.step(1.0 / 60.0, &q_in);
        assert!((sim.world.player().health - 95.0).abs() < 0.5);
        assert!((sim.world.troopers[1].health - 85.0).abs() < 0.5);
        assert!((sim.world.troopers[1].shield - sim.world.troopers[1].max_shield).abs() < 0.5);
        assert!((sim.world.hover_tanks[van_tank_idx].health - 330.0).abs() < 0.5);
        assert!((sim.world.starfighters[van_ship_idx].health - 190.0).abs() < 0.5);

        // 6. Battlefront II Engineer Pilot Perk: +10 HP/s passive starfighter hull auto-repair
        let ship_id = sim.world.starfighters[van_ship_idx].id;
        sim.world.player_mut().in_ship_id = Some(ship_id);
        {
            let s = &mut sim.world.starfighters[van_ship_idx];
            s.pilot = PilotKind::Player;
            s.position = Vec3::new(0.0, 600.0, 0.0);
            s.health = 100.0;
            s.shield = 120.0;
            s.throttle = 0.5;
            s.speed = 90.0;
        }
        sim.selected_class = InfantryClass::Trooper;
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            (sim.world.starfighters[van_ship_idx].health - 100.0).abs() < 0.05,
            "Trooper pilot must NOT auto-repair starfighter hull"
        );
        sim.selected_class = InfantryClass::Engineer;
        for _ in 0..120 {
            // 2.0s -> +20 HP hull
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            (sim.world.starfighters[van_ship_idx].health - 120.0).abs() < 0.5,
            "Engineer pilot must passively auto-repair +10 HP/s hull, got {}",
            sim.world.starfighters[van_ship_idx].health
        );
    }

    #[test]
    fn cruiser_subsystems_hp_missile_bonus_and_live_gameplay_impacts_work() {
        let mut sim = Simulation::new(502);
        sim.game_phase = GamePhase::Playing;

        // 1. Asymmetric Flagship Subsystem HP contract (PRD 041)
        let van = &sim.world.capital_ships[0];
        assert_eq!(van.subsystems[0].max_health, 840.0); // ShieldGenerator (Shield Bastion)
        let dom = &sim.world.capital_ships[1];
        assert_eq!(dom.subsystems[0].max_health, 700.0); // ShieldGenerator
        assert_eq!(dom.subsystems[1].max_health, 900.0); // Bridge (fortified Dreadnought)
        assert_eq!(dom.subsystems[2].max_health, 860.0); // Engines (fortified Dreadnought)
        assert_eq!(dom.subsystems[3].max_health, 650.0); // Turrets

        // 2. Concussion Missile 1.35x bonus damage vs Cruiser Subsystems (180 * 1.35 = 243 dmg)
        //    and faster lock-on vs large cruiser subsystems (0.65s) than vs fighters (0.85s)
        let sub_pos = sim.world.capital_ships[1].subsystem_world_pos(0);
        sim.world.spawn_projectile(Projectile {
            position: sub_pos + Vec3::new(0.0, 0.0, -4.0),
            origin: sub_pos + Vec3::new(0.0, 0.0, -4.0),
            velocity: Vec3::new(0.0, 0.0, 320.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::Missile,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 180.0,
            splash_radius: 16.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [1.0, 0.76, 0.22, 1.0],
            homing_target: None,
        });
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        let sub0_dmg = 700.0 - sim.world.capital_ships[1].subsystems[0].health;
        assert!(
            (sub0_dmg - 243.0).abs() < 0.5,
            "Concussion Missile should deal 1.35x (243) dmg to cruiser subsystem, got {sub0_dmg}"
        );
        // Verify NO passive auto-lock without [X], and manual [X] subsystem lock reaches 100% within ~0.80s
        let pad_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let ship_id = sim.world.starfighters[pad_idx].id;
        sim.world.player_mut().in_ship_id = Some(ship_id);
        let to_sub = (sub_pos - (sub_pos + Vec3::new(0.0, 0.0, -420.0))).normalize_or_zero();
        {
            let s = &mut sim.world.starfighters[pad_idx];
            s.pilot = PilotKind::Player;
            s.position = sub_pos + Vec3::new(0.0, 0.0, -420.0);
            s.yaw = (-to_sub.x).atan2(-to_sub.z);
            s.pitch = 0.0;
            s.rotation = Quat::from_euler_yxz(s.yaw, 0.0, 0.0);
            s.locked_target = None;
            s.missile_lock = 0.0;
        }
        for _ in 0..30 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.starfighters[pad_idx].locked_target.is_none()
                && sim.world.starfighters[pad_idx].missile_lock == 0.0,
            "Starfighter must NOT passively auto-lock subsystem without pressing [X]"
        );
        let mut press_x = InputState::default();
        press_x.set_key(Key::X, true);
        sim.step(1.0 / 60.0, &press_x);
        assert!(
            sim.world.starfighters[pad_idx].locked_target.is_some(),
            "Pressing [X] must manually designate cruiser subsystem"
        );
        for _ in 0..48 {
            // 0.80s > 0.74s calibrated acquisition time
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.starfighters[pad_idx].missile_lock >= 0.99,
            "Manual [X] cruiser subsystem lock must reach 100% within 0.80s, got {}",
            sim.world.starfighters[pad_idx].missile_lock
        );
        sim.world.player_mut().in_ship_id = None;
        sim.world.starfighters[pad_idx].pilot = PilotKind::Parked;

        // 3. ShieldGenerator destroyed -> cruiser shields drop to 0 and stay at 0
        sim.world.capital_ships[1].subsystems[0].destroyed = true;
        sim.world.capital_ships[1].shield = 200.0;
        sim.world.capital_ships[1].shield_regen_delay = 0.0;
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(sim.world.capital_ships[1].shield, 0.0);

        // 4. Turrets destroyed -> broadside & flak cooldown multiplied by 4.0x (-75% fire rate)
        let mut sim_t_alive = Simulation::new(503);
        let mut sim_t_dead = Simulation::new(503);
        sim_t_alive.game_phase = GamePhase::Playing;
        sim_t_dead.game_phase = GamePhase::Playing;
        sim_t_dead.world.capital_ships[1].subsystems[3].destroyed = true;
        // Place a Vanguard fighter within flak range of IDS Sovereign in both sims
        let dom_pos = sim_t_alive.world.capital_ships[1].position;
        for s in [&mut sim_t_alive, &mut sim_t_dead] {
            let vf = s
                .world
                .starfighters
                .iter_mut()
                .find(|f| f.faction == Faction::Vanguard && f.pilot == PilotKind::Ai)
                .unwrap();
            vf.position = dom_pos + Vec3::new(0.0, 40.0, 260.0);
            s.world.capital_ships[1].broadside_cooldown = 0.0;
            s.world.capital_ships[1].flak_cooldown = 0.0;
            s.world.projectiles.clear();
        }
        sim_t_alive.step(1.0 / 60.0, &idle);
        sim_t_dead.step(1.0 / 60.0, &idle);
        assert!(
            sim_t_dead.world.capital_ships[1].broadside_cooldown
                > sim_t_alive.world.capital_ships[1].broadside_cooldown * 3.5,
            "destroyed Turrets must multiply broadside cooldown by ~4.0x ({} vs {})",
            sim_t_dead.world.capital_ships[1].broadside_cooldown,
            sim_t_alive.world.capital_ships[1].broadside_cooldown
        );
        assert!(
            sim_t_dead.world.capital_ships[1].flak_cooldown
                > sim_t_alive.world.capital_ships[1].flak_cooldown * 3.5,
            "destroyed Turrets must multiply flak cooldown by ~4.0x ({} vs {})",
            sim_t_dead.world.capital_ships[1].flak_cooldown,
            sim_t_alive.world.capital_ships[1].flak_cooldown
        );

        // 5. Engines destroyed -> opposing faction's AI Starfighter respawn timer is 1.5x slower!
        let mut sim_e_alive = Simulation::new(504);
        let mut sim_e_dead = Simulation::new(504);
        sim_e_alive.game_phase = GamePhase::Playing;
        sim_e_dead.game_phase = GamePhase::Playing;
        sim_e_dead.world.capital_ships[1].subsystems[2].destroyed = true;
        let dom_ai_idx = sim_e_alive
            .world
            .starfighters
            .iter()
            .position(|f| f.faction == Faction::Dominion && f.pilot == PilotKind::Ai)
            .unwrap();
        for s in [&mut sim_e_alive, &mut sim_e_dead] {
            s.world.capital_ships[1].scramble_cooldown = 999.0;
            s.world.starfighters[dom_ai_idx].alive = false;
            s.world.starfighters[dom_ai_idx].respawn_timer = 8.0;
        }
        // Step 9.0 seconds: intact-Engines fighter respawns at 8.0s; destroyed-Engines fighter waits until 12.0s
        for _ in 0..540 {
            sim_e_alive.step(1.0 / 60.0, &idle);
            sim_e_dead.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim_e_alive.world.starfighters[dom_ai_idx].alive,
            "intact Engines fighter must respawn within 9s"
        );
        assert!(
            !sim_e_dead.world.starfighters[dom_ai_idx].alive,
            "destroyed Engines fighter must still be respawning at 9s (needs 12s)"
        );
        for _ in 0..210 {
            // +3.5s -> 12.5s total
            sim_e_dead.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim_e_dead.world.starfighters[dom_ai_idx].alive,
            "destroyed Engines fighter should complete 1.5x (12s) respawn by 12.5s"
        );

        // 6. Bridge destroyed -> accelerates enemy ticket bleed (+25% faster Conquest bleed + pressure)
        let mut sim_b_alive = Simulation::new(505);
        let mut sim_b_dead = Simulation::new(505);
        for s in [&mut sim_b_alive, &mut sim_b_dead] {
            s.game_phase = GamePhase::Playing;
            for t in &mut s.world.troopers {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            for f in &mut s.world.starfighters {
                f.alive = false;
                f.respawn_timer = 999.0;
            }
            // Vanguard holds 3 CPs (0,1,2), Dominion holds 2 CPs (3,4)
            s.world.command_posts[0].owner = Faction::Vanguard;
            s.world.command_posts[1].owner = Faction::Vanguard;
            s.world.command_posts[2].owner = Faction::Vanguard;
            s.world.command_posts[3].owner = Faction::Dominion;
            s.world.command_posts[4].owner = Faction::Dominion;
            s.vanguard_tickets = 150;
            s.dominion_tickets = 150;
        }
        sim_b_dead.world.capital_ships[1].subsystems[1].destroyed = true;
        for _ in 0..1080 {
            // 18 seconds -> base bleed = 6 tickets; +25% Bridge bonus = 7 tickets (7.5)
            sim_b_alive.step(1.0 / 60.0, &idle);
            sim_b_dead.step(1.0 / 60.0, &idle);
        }
        let loss_alive = 150 - sim_b_alive.dominion_tickets;
        let loss_dead = 150 - sim_b_dead.dominion_tickets;
        assert!(
            loss_dead > loss_alive,
            "destroyed Dominion Bridge must accelerate enemy ticket bleed (dead={loss_dead} vs alive={loss_alive})"
        );
    }

    #[test]
    fn ai_infantry_withholds_fire_and_flanks_when_bunker_blocks_los() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;

        // Clear all units except two opposing AI troopers placed on opposite sides of a Bunker
        for t in &mut sim.world.troopers {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        for s in &mut sim.world.starfighters {
            s.alive = false;
            s.respawn_timer = 999.0;
        }
        // Keep cruisers quiet so projectile counts reflect infantry only
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
        }

        let bunker = sim
            .world
            .structures
            .iter()
            .find(|p| p.mesh == MeshId::Bunker)
            .expect("map must have bunkers")
            .clone();
        let center = bunker.aabb.center();
        let half = bunker.aabb.half_extents();
        let pos_v = Vec3::new(
            center.x - half.x - 4.0,
            sim.world
                .ground_support_y(center.x - half.x - 4.0, center.z),
            center.z,
        );
        let pos_d = Vec3::new(
            center.x + half.x + 4.0,
            sim.world
                .ground_support_y(center.x + half.x + 4.0, center.z),
            center.z,
        );
        assert!(
            !sim.world.has_line_of_sight(
                pos_v + Vec3::new(0.0, 1.55, 0.0),
                pos_d + Vec3::new(0.0, 1.25, 0.0)
            ),
            "bunker must block LOS between the two test troopers"
        );

        let v_idx = 1usize;
        let d_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        {
            let tv = &mut sim.world.troopers[v_idx];
            tv.alive = true;
            tv.faction = Faction::Vanguard;
            tv.apply_class(InfantryClass::Trooper);
            tv.position = pos_v;
            tv.yaw = (-1.0f32).atan2(0.0); // facing +X toward enemy
            tv.decision_timer = 10.0;
            tv.strafe_sign = 1.0;
            tv.fire_cooldown = 0.0;
            tv.burst_pause = 0.0;
        }
        {
            let td = &mut sim.world.troopers[d_idx];
            td.alive = true;
            td.faction = Faction::Dominion;
            td.apply_class(InfantryClass::Trooper);
            td.position = pos_d;
            td.yaw = (1.0f32).atan2(0.0); // facing -X toward enemy
            td.decision_timer = 10.0;
            td.strafe_sign = -1.0; // flank toward the same +Z bunker corner so LOS opens naturally
            td.fire_cooldown = 0.0;
            td.burst_pause = 0.0;
        }

        let idle = InputState::default();
        // Step while LOS is obstructed: AI must NOT fire into the bunker and must flank laterally!
        let mut blocked_ticks = 0u32;
        for _ in 0..24 {
            let still_blocked = !sim.world.has_line_of_sight(
                sim.world.troopers[v_idx].position + Vec3::new(0.0, 1.55, 0.0),
                sim.world.troopers[d_idx].position + Vec3::new(0.0, 1.25, 0.0),
            );
            sim.step(1.0 / 60.0, &idle);
            if still_blocked {
                blocked_ticks += 1;
                assert!(
                    sim.world.projectiles.is_empty(),
                    "AI fired blindly into bunker wall while LOS was blocked (tick {blocked_ticks})"
                );
                assert_eq!(
                    sim.world.troopers[v_idx].ai_state,
                    crate::world::InfantryAiState::TakeCoverStrafe,
                    "blocked AI must enter flanking strafe"
                );
            }
        }
        assert!(
            blocked_ticks >= 10,
            "expected at least 10 ticks behind bunker before clearing corner"
        );
        let lat_shift = (sim.world.troopers[v_idx].position.z - pos_v.z).abs();
        assert!(
            lat_shift > 1.0,
            "blocked AI should actively flank laterally around bunker, z shift={lat_shift}"
        );

        // Continue flanking until LOS opens -> firefights resume naturally!
        let mut fired_after_flank = false;
        for _ in 0..240 {
            sim.step(1.0 / 60.0, &idle);
            if !sim.world.projectiles.is_empty() {
                fired_after_flank = true;
                break;
            }
        }
        assert!(
            fired_after_flank,
            "AI should open fire cleanly once flanking establishes clear LOS"
        );
    }

    #[test]
    fn multi_seed_fairness_and_combat_vitality_audit() {
        let idle = InputState::default();
        for seed in [42u64, 101, 777] {
            let mut sim = Simulation::new_with_overrides(
                seed,
                MapOverrides {
                    cp_count: Some(5),
                    ..MapOverrides::default()
                },
            );
            sim.game_phase = GamePhase::Playing;

            let mut van_proj_seen = 0u32;
            let mut dom_proj_seen = 0u32;
            let mut total_damage_events = 0u32;
            let mut cp_activity = false;
            let mut prev_hp: Vec<f32> = sim
                .world
                .troopers
                .iter()
                .map(|t| t.health + t.shield)
                .collect();

            // Step 45 seconds of autonomous combined-arms warfare (2700 ticks at 60 Hz)
            // so CP-anchored starting squads have realistic march time across up to 400+ m gaps
            // from their owned starting Command Posts to mid-field neutral CPs.
            for _ in 0..2700 {
                // Keep idle test player out of ticket skew during autonomous AI audit
                sim.world.player_mut().spawn_invuln_timer = 1.0;
                sim.step(1.0 / 60.0, &idle);

                for p in &sim.world.projectiles {
                    assert!(p.position.x.is_finite() && p.position.y.is_finite());
                    match p.faction {
                        Faction::Vanguard => van_proj_seen += 1,
                        Faction::Dominion => dom_proj_seen += 1,
                        Faction::Neutral => {}
                    }
                }
                for (i, t) in sim.world.troopers.iter().enumerate() {
                    assert!(
                        t.position.x.is_finite()
                            && t.position.y.is_finite()
                            && t.position.z.is_finite()
                            && t.health.is_finite()
                            && t.shield.is_finite(),
                        "seed {seed}: non-finite trooper state"
                    );
                    let cur = if t.alive { t.health + t.shield } else { 0.0 };
                    if cur + 1.0 < prev_hp[i] {
                        total_damage_events += 1;
                    }
                    prev_hp[i] = cur;
                }
                if sim.world.command_posts.iter().any(|cp| {
                    cp.contested
                        || cp.owner != cp.spec.initial_faction
                        || (cp.spec.initial_faction == Faction::Neutral
                            && cp.capture_progress.abs() > 0.05)
                }) {
                    cp_activity = true;
                }
            }

            for tank in &sim.world.hover_tanks {
                assert!(tank.position.x.is_finite() && tank.health.is_finite());
            }
            for ship in &sim.world.starfighters {
                assert!(ship.position.x.is_finite() && ship.health.is_finite());
            }
            for cruiser in &sim.world.capital_ships {
                assert!(cruiser.hull.is_finite() && cruiser.shield.is_finite());
            }

            assert!(
                van_proj_seen >= 200 && dom_proj_seen >= 200,
                "seed {seed}: both factions must actively fire (van={van_proj_seen}, dom={dom_proj_seen})"
            );
            assert!(
                total_damage_events >= 10,
                "seed {seed}: both sides must land real combat damage (events={total_damage_events})"
            );
            assert!(
                cp_activity,
                "seed {seed}: Central Citadel CP2 must be actively contested/captured within 20s"
            );
            assert!(
                sim.vanguard_tickets > 60 && sim.dominion_tickets > 60,
                "seed {seed}: neither faction should suffer an instant wipeout (van={}, dom={})",
                sim.vanguard_tickets,
                sim.dominion_tickets
            );
            assert!(
                (sim.vanguard_tickets - sim.dominion_tickets).abs() < 65,
                "seed {seed}: match pacing should stay balanced without asymmetric stomp (van={}, dom={})",
                sim.vanguard_tickets,
                sim.dominion_tickets
            );
        }
    }

    #[test]
    fn boarding_covers_parked_friendly_enemy_hijack_allied_ai_transfer_and_rejects_enemy_ai() {
        let idle = InputState::default();
        let mut press_e = InputState::default();
        press_e.set_key(Key::E, true);
        let tel = TelemetrySnapshot::default();

        // Helper: quiet sim with no interference from AI ground combat
        let make_quiet_sim = |seed: u64| {
            let mut sim = Simulation::new(seed);
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            for tank in &mut sim.world.hover_tanks {
                tank.alive = false;
                tank.respawn_timer = 999.0;
            }
            sim.world.player_mut().spawn_invuln_timer = 10.0;
            sim
        };

        // 1. Parked friendly ship within 22 m -> "[E] BOARD STARFIGHTER", Vanguard chassis
        {
            let mut sim = make_quiet_sim(601);
            let van_pad_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| {
                    s.faction == Faction::Vanguard
                        && s.pilot == PilotKind::Parked
                        && s.home_pad.is_some()
                })
                .unwrap();
            let ship_id = sim.world.starfighters[van_pad_idx].id;
            let ship_pos = sim.world.starfighters[van_pad_idx].position;
            sim.world.player_mut().position = ship_pos + Vec3::new(19.5, 0.0, 0.0);
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(
                sim.interact_prompt.as_deref(),
                Some("[E] BOARD STRIKER"),
                "parked friendly within 22m must show board prompt"
            );
            sim.step(1.0 / 60.0, &press_e);
            assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
            assert_eq!(
                sim.world.starfighters[van_pad_idx].mesh_id(),
                MeshId::VanguardFighter
            );
        }

        // 2a. Hijack empty enemy ship on Dominion ground pad -> preserves DominionFighter chassis, flips faction, awards +75 SHIP HIJACKED & kill feed
        {
            let mut sim = make_quiet_sim(602);
            let dom_pad_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| {
                    s.faction == Faction::Dominion
                        && s.pilot == PilotKind::Parked
                        && s.home_pad.is_some()
                })
                .unwrap();
            let ship_id = sim.world.starfighters[dom_pad_idx].id;
            let ship_pos = sim.world.starfighters[dom_pad_idx].position;
            sim.world.player_mut().position = ship_pos + Vec3::new(10.0, 0.0, 0.0);
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(
                sim.interact_prompt.as_deref(),
                Some("[E] HIJACK ENEMY STRIKER")
            );
            sim.step(1.0 / 60.0, &press_e);
            assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
            let ship = &sim.world.starfighters[dom_pad_idx];
            assert_eq!(ship.pilot, PilotKind::Player);
            assert_eq!(
                ship.faction,
                Faction::Vanguard,
                "hijacked ship allegiance must flip to player faction"
            );
            assert_eq!(
                ship.chassis_faction,
                Faction::Dominion,
                "hijacked ship must keep Dominion chassis_faction"
            );
            assert_eq!(ship.mesh_id(), MeshId::DominionFighter);
            assert!(
                sim.score_popups
                    .iter()
                    .any(|p| p.text == "SHIP HIJACKED" && p.points == 75),
                "hijacking enemy ship must emit +75 SHIP HIJACKED popup"
            );
            assert!(
                sim.kill_feed
                    .iter()
                    .any(|e| e.text.contains("HIJACKED") && e.text.contains("DOMINION")),
                "hijacking enemy ship must log kill feed entry, got {:?}",
                sim.kill_feed
            );
            // Verify snapshot actually renders the hijacked ship with MeshId::DominionFighter!
            sim.first_person = false;
            let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
            assert!(
                snap.opaque
                    .iter()
                    .any(|inst| inst.mesh == MeshId::DominionFighter),
                "hijacked Dominion ship must render using MeshId::DominionFighter"
            );
        }

        // 2b. Hijack empty enemy ship parked inside IDS SOVEREIGN's open orbital hangar bay (Dominion Interceptor!)
        {
            let mut sim = make_quiet_sim(603);
            let dom_hangar_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| {
                    s.faction == Faction::Dominion
                        && s.pilot == PilotKind::Parked
                        && s.home_cruiser == Some(1)
                })
                .unwrap();
            let ship_id = sim.world.starfighters[dom_hangar_idx].id;
            let deck_pos = sim.world.starfighters[dom_hangar_idx].position;
            sim.world.player_mut().position = deck_pos + Vec3::new(6.0, -2.0, 0.0);
            sim.world.player_mut().on_cruiser_hangar = Some(1);
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(
                sim.interact_prompt.as_deref(),
                Some("[E] HIJACK ENEMY INTERCEPTOR")
            );
            sim.step(1.0 / 60.0, &press_e);
            assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
            assert_eq!(
                sim.world.starfighters[dom_hangar_idx].faction,
                Faction::Vanguard
            );
            assert_eq!(
                sim.world.starfighters[dom_hangar_idx].mesh_id(),
                MeshId::DominionFighter
            );
        }

        // 3. Take command of nearby allied AI-piloted ship (<= 35 m AND aimed <= 75 m) preserving live momentum!
        for (dist, aim_at_ship) in [(28.0f32, false), (62.0f32, true)] {
            let mut sim = make_quiet_sim(604);
            // Move parked ships far away so Priority 1 doesn't trigger
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Parked {
                    s.alive = false;
                    s.respawn_timer = 999.0;
                }
            }
            let ally_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Ai)
                .unwrap();
            let ship_id = sim.world.starfighters[ally_idx].id;
            let base = Vec3::new(0.0, sim.world.map.terrain_height(0.0, 0.0), 0.0);
            {
                let p = sim.world.player_mut();
                p.position = base;
                p.yaw = 0.0; // facing -Z
                p.pitch = 0.0;
            }
            let ally_pos = if aim_at_ship {
                base + Vec3::new(0.0, 1.62, -dist)
            } else {
                base + Vec3::new(dist, 4.0, 0.0) // off-axis but within 35m proximity!
            };
            {
                let s = &mut sim.world.starfighters[ally_idx];
                s.position = ally_pos;
                s.speed = 140.0;
                s.rotation = Quat::from_rotation_y(0.4);
                s.velocity = s.rotation.forward() * 140.0;
                s.visual_bank = 0.32;
            }
            let expected_cmd = BoardingKind::CommandAlliedAi
                .fighter_prompt(sim.world.starfighters[ally_idx].class);
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(
                sim.interact_prompt.as_deref(),
                Some(expected_cmd),
                "allied AI ship at dist={dist} (aim={aim_at_ship}) must offer command takeover"
            );
            // Keep ship in range for the E press tick
            {
                let s = &mut sim.world.starfighters[ally_idx];
                s.position = ally_pos;
                s.speed = 140.0;
                s.velocity = s.rotation.forward() * 140.0;
            }
            sim.step(1.0 / 60.0, &press_e);
            assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
            let s = &sim.world.starfighters[ally_idx];
            assert_eq!(s.pilot, PilotKind::Player);
            assert!(
                s.speed >= 120.0 && s.velocity.length() >= 120.0,
                "taking command of allied AI ship must preserve live flight speed/velocity, got speed={}",
                s.speed
            );
            assert!(
                s.throttle >= 0.80,
                "taking command of flying ally must preserve non-zero throttle, got {}",
                s.throttle
            );
        }

        // 4. Empty friendly Landing Pad AND empty friendly Cruiser Hangar -> remote transfer to nearest allied AI ship!
        for in_hangar in [false, true] {
            let mut sim = make_quiet_sim(605);
            // Remove all parked ships so the friendly pad / friendly hangar is empty
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Parked {
                    s.alive = false;
                    s.respawn_timer = 999.0;
                }
            }
            // Place player either on Vanguard's Landing Pad 0 or inside VCS RESOLUTE's hangar bay
            if in_hangar {
                let h_pos = sim.world.capital_ships[0].hangar_center_world();
                sim.world.player_mut().position = h_pos;
                sim.world.player_mut().on_cruiser_hangar = Some(0);
            } else {
                let pad_pos = sim.world.landing_pads[0].position;
                sim.world.player_mut().position = pad_pos + Vec3::new(4.0, 0.8, 0.0);
            }
            // Ensure allied AI ships are airborne far away (> 200 m) so Priority 3 triggers
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Ai && s.faction == Faction::Vanguard {
                    s.position = Vec3::new(400.0, 1800.0, 400.0);
                    s.speed = 150.0;
                    s.velocity = s.rotation.forward() * 150.0;
                }
            }
            sim.step(1.0 / 60.0, &idle);
            assert!(
                sim.interact_prompt
                    .as_deref()
                    .is_some_and(|p| p.starts_with("[E] TRANSFER TO ")),
                "empty friendly {} must offer remote transfer to allied AI fighter, got {:?}",
                if in_hangar { "hangar" } else { "pad" },
                sim.interact_prompt
            );
            sim.step(1.0 / 60.0, &press_e);
            let boarded_id = sim.world.player().in_ship_id.expect(
                "pressing E on empty friendly pad/hangar must transfer into allied AI ship",
            );
            let s = sim.world.fighter_by_id(boarded_id).unwrap();
            assert_eq!(s.pilot, PilotKind::Player);
            assert_eq!(s.faction, Faction::Vanguard);
            assert!(
                s.speed >= 120.0 && s.throttle >= 0.8,
                "transferred allied AI ship must preserve live momentum (speed={}, throttle={})",
                s.speed,
                s.throttle
            );

            // Lifecycle check: destroying a taken-over allied AI ship returns it to PilotKind::Ai for respawn!
            let ship_idx = sim
                .world
                .starfighters
                .iter()
                .position(|f| f.id == boarded_id)
                .unwrap();
            if in_hangar {
                // Case A: destroyed while piloted by player -> immediately returns to PilotKind::Ai
                sim.world.starfighters[ship_idx].alive = false;
                sim.world.starfighters[ship_idx].respawn_timer = 0.0;
                sim.step(1.0 / 60.0, &idle);
                assert_eq!(
                    sim.world.starfighters[ship_idx].pilot,
                    PilotKind::Ai,
                    "destroyed taken-over AI ship must return to PilotKind::Ai"
                );
                assert!(
                    sim.world.starfighters[ship_idx].alive,
                    "returned AI ship should respawn cleanly via AI squadron controller"
                );
            } else {
                // Case B: disembarked (Parked) then destroyed -> tick_parked_ship_respawns returns it to PilotKind::Ai
                sim.world.player_mut().in_ship_id = None;
                sim.world.starfighters[ship_idx].pilot = PilotKind::Parked;
                sim.world.starfighters[ship_idx].alive = false;
                sim.world.starfighters[ship_idx].respawn_timer = 0.0;
                sim.step(1.0 / 60.0, &idle);
                assert_eq!(
                    sim.world.starfighters[ship_idx].pilot,
                    PilotKind::Ai,
                    "destroyed disembarked former-AI ship must return to PilotKind::Ai"
                );
            }
        }

        // 5. Hard safety rule: NEVER board an occupied enemy AI starfighter, even at 5 m directly in front!
        {
            let mut sim = make_quiet_sim(606);
            // Disable all parked ships and allied AI ships so only the occupied enemy AI ship is nearby
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Parked || s.faction == Faction::Vanguard {
                    s.alive = false;
                    s.respawn_timer = 999.0;
                }
            }
            let dom_ai_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.faction == Faction::Dominion && s.pilot == PilotKind::Ai)
                .unwrap();
            let base = Vec3::new(0.0, sim.world.map.terrain_height(0.0, 0.0), 0.0);
            {
                let p = sim.world.player_mut();
                p.position = base;
                p.yaw = 0.0; // facing -Z directly at enemy AI fighter
                p.pitch = 0.0;
            }
            sim.world.starfighters[dom_ai_idx].position = base + Vec3::new(0.0, 1.62, -5.0);
            assert!(
                sim.world
                    .find_boarding_candidate(
                        sim.world.player().position,
                        sim.world.player().aim_dir(),
                        Faction::Vanguard
                    )
                    .is_none(),
                "occupied enemy AI starfighter at 5 m must NEVER be a boarding candidate"
            );
            sim.step(1.0 / 60.0, &press_e);
            assert!(
                sim.interact_prompt.is_none(),
                "occupied enemy AI ship must produce no interact prompt"
            );
            assert!(
                sim.world.player().in_ship_id.is_none(),
                "pressing E next to occupied enemy AI ship must NEVER board it"
            );
            assert_eq!(sim.world.starfighters[dom_ai_idx].pilot, PilotKind::Ai);
            assert_eq!(
                sim.world.starfighters[dom_ai_idx].faction,
                Faction::Dominion
            );
        }
    }

    #[test]
    fn spatialize_cue_attenuates_by_distance_and_pans_stereo() {
        let listener_pos = Vec3::new(0.0, 30.0, 0.0);
        let listener_right = Vec3::X; // Facing North (-Z)

        // Tank shell 400 m away -> silent cull (None)
        assert!(
            spatialize_cue(
                SoundEvent::Explosion,
                Vec3::new(0.0, 30.0, -400.0),
                listener_pos,
                listener_right,
                24.0,
                190.0,
            )
            .is_none(),
            "tank shell 400 m away must return None"
        );

        // Tank shell from Low Orbit (3600 m up) -> silent cull (None)
        assert!(
            spatialize_cue(
                SoundEvent::Explosion,
                Vec3::new(0.0, 30.0, 0.0),
                Vec3::new(0.0, 3600.0, 0.0),
                listener_right,
                24.0,
                190.0,
            )
            .is_none(),
            "ground tank shell heard from Low Orbit (3600 m) must return None"
        );

        // Explosion 140 m away -> subtle attenuated distant rumble (< 0.25)
        let mid = spatialize_cue(
            SoundEvent::Explosion,
            Vec3::new(0.0, 30.0, -140.0),
            listener_pos,
            listener_right,
            24.0,
            190.0,
        )
        .expect("explosion at 140 m must be audible as subtle distant rumble");
        assert!(
            mid.gain > 0.015 && mid.gain < 0.25,
            "explosion at 140 m should have subtle attenuated gain (< 0.25), got {}",
            mid.gain
        );
        assert!(
            mid.pan.abs() < 1e-4,
            "straight-ahead cue should be centered"
        );

        // Explosion 20 m to the right -> full gain (1.0) and strong right pan (> 0.7)
        let right = spatialize_cue(
            SoundEvent::Explosion,
            Vec3::new(20.0, 30.0, 0.0),
            listener_pos,
            listener_right,
            24.0,
            190.0,
        )
        .expect("explosion 20 m to the right must be audible");
        assert_eq!(right.gain, 1.0);
        assert!(
            right.pan > 0.7,
            "explosion 20 m right must pan right (> 0.7), got {}",
            right.pan
        );

        // Explosion 20 m to the left -> full gain (1.0) and strong left pan (< -0.7)
        let left = spatialize_cue(
            SoundEvent::Explosion,
            Vec3::new(-20.0, 30.0, 0.0),
            listener_pos,
            listener_right,
            24.0,
            190.0,
        )
        .expect("explosion 20 m to the left must be audible");
        assert_eq!(left.gain, 1.0);
        assert!(
            left.pan < -0.7,
            "explosion 20 m left must pan left (< -0.7), got {}",
            left.pan
        );

        // Capital cruiser subsystem explosion: audible across orbit, completely silent from ground
        let orbital_sub = spatialize_cue(
            SoundEvent::Explosion,
            Vec3::new(300.0, 3600.0, -400.0),
            Vec3::new(0.0, 3600.0, 0.0),
            listener_right,
            260.0,
            1500.0,
        )
        .expect("cruiser subsystem explosion 500 m away in orbit must be audible");
        assert!(orbital_sub.gain > 0.5 && orbital_sub.pan > 0.4);
        assert!(
            spatialize_cue(
                SoundEvent::Explosion,
                Vec3::new(0.0, 3600.0, 0.0),
                listener_pos,
                listener_right,
                260.0,
                1500.0,
            )
            .is_none(),
            "cruiser subsystem explosion in orbit must be silent from ground"
        );
    }

    #[test]
    fn distant_tank_firing_emits_zero_full_volume_explosions_and_nearby_shells_spatialize() {
        let make_isolated_sim = |seed: u64| -> Simulation {
            let mut sim = Simulation::new(seed);
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            for s in &mut sim.world.starfighters {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
            sim.world.projectiles.clear();
            sim.world.explosions.clear();
            sim
        };

        let idle = InputState::default();

        // 1. Live AI Hover Tank firing ~450 m away from player emits ZERO explosion cues!
        {
            let mut sim = make_isolated_sim(701);
            let p_y = sim.world.map.terrain_height(0.0, -450.0);
            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(0.0, p_y, -450.0);
                p.yaw = 0.0;
                p.pitch = 0.0;
            }
            // Place both Hover Tanks in clear open view of each other ~450 m away from the player
            let t0_y = sim.world.map.terrain_height(-30.0, 0.0) + 1.45;
            let t1_y = sim.world.map.terrain_height(30.0, 0.0) + 1.45;
            sim.world.hover_tanks[0].position = Vec3::new(-30.0, t0_y, 0.0);
            sim.world.hover_tanks[0].fire_cooldown = 0.0;
            sim.world.hover_tanks[1].position = Vec3::new(30.0, t1_y, 0.0);
            sim.world.hover_tanks[1].fire_cooldown = 0.0;
            // Also seed a direct ground-impacting AI TankShell 450 m away
            let g0 = sim.world.map.terrain_height(0.0, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: Vec3::new(0.0, g0 + 2.0, 0.0),
                origin: Vec3::new(0.0, g0 + 10.0, 0.0),
                velocity: Vec3::new(0.0, -260.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::TankShell,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 65.0,
                splash_radius: 6.5,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::ONE,
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });

            let mut tank_fired = false;
            let mut saw_visual_explosion = false;
            let mut full_vol_explosions = 0usize;
            let mut any_explosions = 0usize;
            for _ in 0..120 {
                let (cues, _) = sim.step(1.0 / 60.0, &idle);
                if sim
                    .world
                    .projectiles
                    .iter()
                    .any(|p| p.kind == ProjectileKind::TankShell)
                {
                    tank_fired = true;
                }
                if !sim.world.explosions.is_empty() {
                    saw_visual_explosion = true;
                }
                for c in cues {
                    if c.event == SoundEvent::Explosion {
                        any_explosions += 1;
                        if c.gain >= 0.5 {
                            full_vol_explosions += 1;
                        }
                    }
                }
            }
            assert!(
                tank_fired && saw_visual_explosion,
                "expected distant Hover Tanks to fire shells and detonate visually"
            );
            assert_eq!(
                full_vol_explosions, 0,
                "distant Hover Tank fire 450 m away must emit ZERO full-volume explosions"
            );
            assert_eq!(
                any_explosions, 0,
                "distant Hover Tank fire 450 m away must be completely silent"
            );
        }

        // 2. Ground TankShell impact while player is in Low Orbit (3600 m) is completely silent!
        {
            let mut sim = make_isolated_sim(702);
            for t in &mut sim.world.hover_tanks {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            sim.world.player_mut().position = Vec3::new(0.0, 3600.0, 0.0);
            let g0 = sim.world.map.terrain_height(0.0, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: Vec3::new(0.0, g0 + 2.0, 0.0),
                origin: Vec3::new(0.0, g0 + 10.0, 0.0),
                velocity: Vec3::new(0.0, -260.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::TankShell,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 65.0,
                splash_radius: 6.5,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::ONE,
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });
            let (cues, _) = sim.step(1.0 / 60.0, &idle);
            assert!(
                !cues.iter().any(|c| c.event == SoundEvent::Explosion),
                "ground tank shell impact must be silent from Low Orbit"
            );
        }

        // 3. Nearby & mid-range TankShell impacts attenuate & stereo-pan accurately!
        {
            let mut sim = make_isolated_sim(703);
            for t in &mut sim.world.hover_tanks {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            let p_y = sim.world.map.terrain_height(0.0, 0.0);
            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(0.0, p_y, 0.0);
                p.yaw = 0.0; // Facing North (-Z), right is +X
                p.pitch = 0.0;
            }

            // Mid-range 120 m right -> subtle attenuated right-panned cue
            let r_y = sim.world.map.terrain_height(120.0, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: Vec3::new(120.0, r_y + 1.5, 0.0),
                origin: Vec3::new(120.0, r_y + 10.0, 0.0),
                velocity: Vec3::new(0.0, -260.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::TankShell,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 65.0,
                splash_radius: 6.5,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::ONE,
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });
            let (cues_mid, _) = sim.step(1.0 / 60.0, &idle);
            let mid_exp = cues_mid
                .iter()
                .find(|c| c.event == SoundEvent::Explosion)
                .expect("120 m tank shell must produce attenuated rumble");
            assert!(
                mid_exp.gain > 0.015 && mid_exp.gain < 0.25,
                "120 m shell gain expected in (0.015, 0.25), got {}",
                mid_exp.gain
            );
            assert!(
                mid_exp.pan > 0.7,
                "120 m right shell expected pan > 0.7, got {}",
                mid_exp.pan
            );

            // Close 20 m left -> full gain (1.0) and strong left pan (< -0.7)
            let l_y = sim.world.map.terrain_height(-20.0, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: Vec3::new(-20.0, l_y + 1.5, 0.0),
                origin: Vec3::new(-20.0, l_y + 10.0, 0.0),
                velocity: Vec3::new(0.0, -260.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::TankShell,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 65.0,
                splash_radius: 6.5,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::ONE,
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });
            let (cues_near, _) = sim.step(1.0 / 60.0, &idle);
            let near_exp = cues_near
                .iter()
                .find(|c| c.event == SoundEvent::Explosion)
                .expect("20 m tank shell must produce full-gain left-panned explosion");
            assert_eq!(near_exp.gain, 1.0);
            assert!(
                near_exp.pan < -0.7,
                "20 m left shell expected pan < -0.7, got {}",
                near_exp.pan
            );
        }
    }

    #[test]
    fn infantry_target_info_detects_both_friendly_allies_and_hostile_enemies() {
        let mut sim = Simulation::new(150);
        sim.game_phase = GamePhase::Playing;
        let base = sim.world.command_posts[2].position;
        let gy = sim.world.ground_support_y(base.x, base.z);
        let ppos = Vec3::new(base.x, gy, base.z);
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
        }
        for ship in &mut sim.world.starfighters {
            ship.alive = false;
        }
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.position = ppos;
            p.yaw = 0.0;
            p.pitch = 0.0;
        }

        let cam_eye = ppos + Vec3::new(0.0, 1.55, 0.0);
        let cam_fwd = Vec3::NEG_Z;

        // 1. Aiming at a friendly Vanguard trooper -> returns friendly target info
        let ally_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| !t.is_player && t.faction == Faction::Vanguard)
            .expect("ally trooper");
        sim.world.troopers[ally_idx].alive = true;
        sim.world.troopers[ally_idx].class = InfantryClass::Trooper;
        sim.world.troopers[ally_idx].position = ppos + Vec3::new(0.0, 0.0, -24.0);
        sim.world.troopers[ally_idx].health = 72.0;

        let ally_info =
            compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
                .expect("aiming at ally trooper must populate target_info");
        assert_eq!(ally_info.faction, Faction::Vanguard);
        assert_eq!(ally_info.name, "VANGUARD TROOPER");

        // 2. Aiming at a hostile Dominion trooper -> returns hostile target info
        let foe_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .expect("enemy trooper");
        sim.world.troopers[ally_idx].alive = false;
        sim.world.troopers[foe_idx].alive = true;
        sim.world.troopers[foe_idx].class = InfantryClass::Heavy;
        sim.world.troopers[foe_idx].position = ppos + Vec3::new(0.0, 0.0, -26.0);

        let foe_info =
            compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
                .expect("aiming at enemy trooper must populate target_info");
        assert_eq!(foe_info.faction, Faction::Dominion);
        assert_eq!(foe_info.name, "DOMINION HEAVY");

        // 3. When both overlap tightly along the aim ray, prefers enemy slightly
        sim.world.troopers[ally_idx].alive = true;
        let overlap_info =
            compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
                .expect("overlapping targets must return target_info");
        assert_eq!(
            overlap_info.faction,
            Faction::Dominion,
            "overlapping ally & foe should prioritize hostile threat"
        );

        // 4. Aiming at a friendly Vanguard hover tank -> returns VANGUARD HOVER TANK
        sim.world.troopers[ally_idx].alive = false;
        sim.world.troopers[foe_idx].alive = false;
        let van_tank = sim
            .world
            .hover_tanks
            .iter_mut()
            .find(|t| t.faction == Faction::Vanguard)
            .expect("Vanguard hover tank");
        van_tank.alive = true;
        van_tank.position = ppos + Vec3::new(0.0, 0.0, -42.0);
        let tank_info =
            compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
                .expect("aiming at friendly tank must populate target_info");
        assert_eq!(tank_info.faction, Faction::Vanguard);
        assert_eq!(tank_info.name, "M-4 VALKYRIE");
    }

    #[test]
    fn iff_markers_populate_visible_allies_and_enemies_within_cap() {
        let mut sim = Simulation::new(151);
        sim.game_phase = GamePhase::Playing;
        let base = sim.world.command_posts[2].position;
        let ppos = Vec3::new(base.x, sim.world.ground_support_y(base.x, base.z), base.z);
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.position = ppos;
            p.yaw = 0.0;
            p.pitch = 0.0;
        }
        // Stage 2 nearby Vanguard allies and 3 Dominion enemies directly in forward view cone
        let mut van_n = 0usize;
        let mut dom_n = 0usize;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.in_ship_id = None;
            if t.faction == Faction::Vanguard && van_n < 2 {
                let x = ppos.x - 6.0 - (van_n as f32) * 4.0;
                let z = ppos.z - 22.0 - (van_n as f32) * 5.0;
                t.alive = true;
                t.position = Vec3::new(x, ppos.y, z);
                t.health = 60.0;
                van_n += 1;
            } else if t.faction == Faction::Dominion && dom_n < 3 {
                let x = ppos.x + (dom_n as f32 - 1.0) * 6.0;
                let z = ppos.z - 28.0 - (dom_n as f32) * 4.0;
                t.alive = true;
                t.position = Vec3::new(x, ppos.y, z);
                t.health = 50.0;
                dom_n += 1;
            } else {
                t.alive = false;
            }
        }
        let tel = TelemetrySnapshot::default();
        let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        let markers = &snap.hud.iff_markers;
        assert!(
            markers.len() <= 12,
            "iff_markers must cap at 12, got {}",
            markers.len()
        );
        let allies = markers
            .iter()
            .filter(|m| m.faction == Faction::Vanguard)
            .count();
        let enemies = markers
            .iter()
            .filter(|m| m.faction == Faction::Dominion)
            .count();
        assert!(
            allies >= 2,
            "expected >= 2 visible ally markers, got {allies}"
        );
        assert!(
            enemies >= 3,
            "expected >= 3 visible enemy markers, got {enemies}"
        );
        for m in markers {
            assert!((0.0..=1.0).contains(&m.screen_pos.x));
            assert!((0.0..=1.0).contains(&m.screen_pos.y));
            assert!(m.health_frac > 0.0 && m.health_frac <= 1.0);
        }
    }

    #[test]
    fn low_health_triggers_critical_alert_and_heartbeat_damage_flash() {
        let mut sim = Simulation::new(152);
        sim.game_phase = GamePhase::Playing;
        sim.damage_flash = 0.0;
        sim.time = 0.24; // sin(0.24 * 6.5) ~ 1.0 -> near peak heartbeat
        let tel = TelemetrySnapshot::default();

        // Healthy player (85% HP): no CRITICAL HEALTH alert, no heartbeat flash
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.health = 85.0;
            p.max_health = 100.0;
        }
        let snap_ok = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            !snap_ok
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "CRITICAL HEALTH")
        );
        assert_eq!(snap_ok.damage_flash, 0.0);

        // Critical player (18% HP): CRITICAL HEALTH critical alert + pulsing heartbeat flash floor
        sim.world.player_mut().health = 18.0;
        let snap_low = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            snap_low
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "CRITICAL HEALTH" && a.severity == AlertSeverity::Critical),
            "expected CRITICAL HEALTH alert, got {:?}",
            snap_low.hud.combat_alerts
        );
        assert!(
            snap_low.damage_flash >= 0.07 && snap_low.damage_flash <= 0.23,
            "expected pulsing low-HP damage_flash floor in [0.07, 0.23], got {}",
            snap_low.damage_flash
        );
    }

    #[test]
    fn jetpack_exhaust_cones_stay_strictly_below_and_behind_torso_without_clipping() {
        let mut sim = Simulation::new(153);
        for &(vel, label) in &[
            (Vec3::new(0.0, 6.0, 0.0), "vertical hover"),
            (Vec3::new(0.0, 4.0, -14.0), "full forward thrust"),
            (Vec3::new(10.0, 3.0, -9.0), "forward-right strafe"),
        ] {
            let mut opaque = Vec::new();
            let mut additive = Vec::new();
            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(0.0, 40.0, 0.0);
                p.velocity = vel;
                p.yaw = 0.0;
                p.legs_yaw = 0.0;
                p.pitch = 0.0;
                p.grounded = false;
                p.dodge_timer = 0.0;
                p.muzzle_flash_timer = 0.0;
                p.jet_active = true;
                emit_trooper_instances(p, 1.25, &mut opaque, &mut additive);
            }

            let body = opaque
                .iter()
                .find(|i| i.mesh == MeshId::TrooperBody)
                .expect("TrooperBody");
            let torso_pos = body.model.w_axis.truncate();
            let torso_fwd = (-body.model.z_axis.truncate()).normalize_or_zero();
            let torso_up = body.model.y_axis.truncate().normalize_or_zero();

            let cones: Vec<_> = additive.iter().filter(|i| i.mesh == MeshId::Cone).collect();
            assert_eq!(cones.len(), 2, "{label}: expected 2 exhaust cones");
            assert_eq!(
                additive
                    .iter()
                    .filter(|i| i.mesh == MeshId::ExplosionSphere)
                    .count(),
                2,
                "{label}: expected 2 nozzle core glows"
            );
            assert!(
                !additive.iter().any(|i| i.mesh == MeshId::BlasterBolt),
                "{label}: jetpack must never emit BlasterBolt spears"
            );

            for cone in cones {
                let c_center = cone.model.w_axis.truncate();
                // Cone center strictly below torso origin
                assert!(
                    c_center.y < torso_pos.y,
                    "{label}: cone center y={} must be < torso_y={}",
                    c_center.y,
                    torso_pos.y
                );
                // Transform key cone sample points (wide base ring & sharp apex) into torso frame
                // and verify ZERO geometry pierces torso (z in [-0.19..0.16]) or backpack (y >= 0.24, z <= 0.30)
                let sample_pts = [
                    Vec3::new(0.0, 0.5, 0.0),   // sharp apex tip
                    Vec3::new(0.0, 0.0, 0.0),   // center
                    Vec3::new(0.0, -0.5, 0.0),  // base center
                    Vec3::new(0.5, -0.5, 0.0),  // base +X rim
                    Vec3::new(-0.5, -0.5, 0.0), // base -X rim
                    Vec3::new(0.0, -0.5, 0.5),  // base +Z rim
                    Vec3::new(0.0, -0.5, -0.5), // base -Z rim
                ];
                let mut tip_y = 0.0f32;
                let mut base_y = 0.0f32;
                for (si, &lp) in sample_pts.iter().enumerate() {
                    let wp = cone.model.transform_point3(lp);
                    if si == 0 {
                        tip_y = wp.y;
                    } else if si == 2 {
                        base_y = wp.y;
                    }
                    let rel = wp - torso_pos;
                    let local_z = -rel.dot(torso_fwd); // +Z is behind trooper
                    let local_y = rel.dot(torso_up);
                    assert!(
                        local_z > 0.20,
                        "{label}: cone point (local_z={local_z}, local_y={local_y}) pierced torso/chest"
                    );
                    assert!(
                        !(local_y > 0.22 && local_z < 0.31),
                        "{label}: cone point (local_z={local_z}, local_y={local_y}) pierced backpack/shoulders"
                    );
                }
                assert!(
                    tip_y < base_y - 0.45,
                    "{label}: inverted cone apex (y={tip_y}) must taper strictly downward below base (y={base_y})"
                );
            }
        }
    }

    #[test]
    fn hover_tank_staging_boarding_hijack_allied_ai_and_enemy_ai_rejection() {
        let idle = InputState::default();
        let mut press_e = InputState::default();
        press_e.set_key(Key::E, true);

        // 1. World stages MapSize-scaled Hover Tanks clear of structures & pads across seeds
        for seed in [42u64, 101, 202, 303, 404, 505] {
            let world = World::new(seed);
            let roster =
                crate::world::roster_for_size(world.map.map_size, world.arch.is_indoor_base);
            assert_eq!(
                world.hover_tanks.len(),
                roster.hover_tanks_per_side() * 2,
                "seed {seed}: expected scaled tank count"
            );
            let parked: Vec<_> = world
                .hover_tanks
                .iter()
                .filter(|t| t.pilot == PilotKind::Parked)
                .collect();
            let ai: Vec<_> = world
                .hover_tanks
                .iter()
                .filter(|t| t.pilot == PilotKind::Ai)
                .collect();
            assert_eq!(
                parked.len(),
                roster.parked_tanks_per_side * 2,
                "seed {seed}: expected scaled parked tanks"
            );
            assert_eq!(
                ai.len(),
                roster.ai_tanks_per_side * 2,
                "seed {seed}: expected scaled AI tanks"
            );
            for t in parked {
                let g = Vec3::new(
                    t.position.x,
                    world.ground_support_y(t.position.x, t.position.z),
                    t.position.z,
                );
                assert!(
                    !world.overlaps_any_structure(g, 3.6, 3.2),
                    "seed {seed}: parked tank at {:?} overlaps structure",
                    t.position
                );
                for pad in &world.landing_pads {
                    let d = Vec2::new(t.position.x - pad.position.x, t.position.z - pad.position.z)
                        .length();
                    assert!(
                        d >= pad.spec.radius + 5.0,
                        "seed {seed}: parked tank too close to landing pad (d={d})"
                    );
                }
            }
        }

        let make_quiet_sim = |seed: u64| {
            let mut sim = Simulation::new(seed);
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            sim.world.player_mut().spawn_invuln_timer = 10.0;
            sim
        };

        // 2. Board parked friendly Hover Tank (<= 14 m) -> "[E] BOARD HOVER TANK"
        {
            let mut sim = make_quiet_sim(801);
            let parked_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
                .unwrap();
            let tank_id = sim.world.hover_tanks[parked_idx].id;
            let tpos = sim.world.hover_tanks[parked_idx].position;
            sim.world.player_mut().position = tpos + Vec3::new(11.5, 0.0, 0.0);
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.interact_prompt.as_deref(), Some("[E] BOARD HOVER TANK"));

            let (ev, _) = sim.step(1.0 / 60.0, &press_e);
            assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
            assert!(sim.world.player().in_ship_id.is_none());
            assert_eq!(sim.world.hover_tanks[parked_idx].pilot, PilotKind::Player);
            assert!(ev.iter().any(|c| c.event == SoundEvent::ShipBoard));
        }

        // 3. Hijack empty Dominion Hover Tank (<= 14 m) -> flips faction, preserves Dominion chassis_faction, +75 popup & kill feed!
        {
            let mut sim = make_quiet_sim(802);
            let dom_parked_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Dominion && t.pilot == PilotKind::Parked)
                .unwrap();
            let tank_id = sim.world.hover_tanks[dom_parked_idx].id;
            let tpos = sim.world.hover_tanks[dom_parked_idx].position;
            sim.world.player_mut().position = tpos + Vec3::new(10.0, 0.0, 0.0);
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(
                sim.interact_prompt.as_deref(),
                Some("[E] HIJACK ENEMY HOVER TANK")
            );

            sim.step(1.0 / 60.0, &press_e);
            assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
            let tank = &sim.world.hover_tanks[dom_parked_idx];
            assert_eq!(tank.pilot, PilotKind::Player);
            assert_eq!(tank.faction, Faction::Vanguard);
            assert_eq!(
                tank.chassis_faction,
                Faction::Dominion,
                "hijacked Dominion tank must preserve Dominion chassis_faction"
            );
            assert!(
                sim.score_popups
                    .iter()
                    .any(|p| p.text == "TANK HIJACKED" && p.points == 75),
                "expected +75 TANK HIJACKED popup"
            );
            assert!(
                sim.kill_feed
                    .iter()
                    .any(|k| k.text.contains("HIJACKED DOMINION HOVER TANK")),
                "expected kill feed entry for hijacked Dominion Hover Tank"
            );
        }

        // 4. Take command of allied AI Hover Tank (<= 18 m)
        {
            let mut sim = make_quiet_sim(803);
            let ally_ai_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Ai)
                .unwrap();
            let tank_id = sim.world.hover_tanks[ally_ai_idx].id;
            let tpos = sim.world.hover_tanks[ally_ai_idx].position;
            sim.world.player_mut().position = tpos + Vec3::new(15.5, 0.0, 0.0);
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(
                sim.interact_prompt.as_deref(),
                Some("[E] TAKE COMMAND OF HOVER TANK")
            );
            sim.step(1.0 / 60.0, &press_e);
            assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
            assert_eq!(sim.world.hover_tanks[ally_ai_idx].pilot, PilotKind::Player);
        }

        // 5. Strictly REJECT occupied enemy AI Hover Tank even at 5 m!
        {
            let mut sim = make_quiet_sim(804);
            let enemy_ai_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Dominion && t.pilot == PilotKind::Ai)
                .unwrap();
            let tpos = sim.world.hover_tanks[enemy_ai_idx].position;
            sim.world.player_mut().position = tpos + Vec3::new(5.0, 0.0, 0.0);
            // Move all parked starfighters/tanks away so only occupied enemy AI tank is nearby
            for s in &mut sim.world.starfighters {
                s.position += Vec3::new(0.0, 900.0, 0.0);
            }
            sim.step(1.0 / 60.0, &idle);
            assert!(
                sim.interact_prompt.is_none(),
                "occupied enemy AI tank must NEVER produce a board prompt"
            );
            sim.step(1.0 / 60.0, &press_e);
            assert!(
                sim.world.player().in_tank_id.is_none(),
                "pressing E next to occupied enemy AI tank must keep player on foot"
            );
            assert_eq!(sim.world.hover_tanks[enemy_ai_idx].pilot, PilotKind::Ai);
        }

        // 6. Closest-vehicle arbitration: closer Hover Tank beats Starfighter and vice versa
        {
            let mut sim = make_quiet_sim(805);
            let ship_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
                .unwrap();
            let tank_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
                .unwrap();
            let anchor = Vec3::new(0.0, sim.world.ground_support_y(0.0, 0.0), 0.0);
            sim.world.starfighters[ship_idx].position = anchor + Vec3::new(12.0, 2.4, 0.0);
            sim.world.hover_tanks[tank_idx].position = anchor + Vec3::new(-7.0, 1.45, 0.0);
            sim.world.player_mut().position = anchor;
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.interact_prompt.as_deref(), Some("[E] BOARD HOVER TANK"));

            sim.world.player_mut().position = anchor + Vec3::new(9.0, 0.0, 0.0);
            sim.step(1.0 / 60.0, &idle);
            let exp_prompt =
                BoardingKind::BoardParked.fighter_prompt(sim.world.starfighters[ship_idx].class);
            assert_eq!(sim.interact_prompt.as_deref(), Some(exp_prompt));
        }
    }

    #[test]
    fn hover_tank_driving_weapons_engineer_repair_capture_disembark_and_respawn_lifecycle() {
        let idle = InputState::default();
        let mut press_e = InputState::default();
        press_e.set_key(Key::E, true);
        let tel = TelemetrySnapshot::default();

        let mut sim = Simulation::new_with_overrides(
            812,
            MapOverrides {
                biome: Some(crate::terrain_math::BiomeId::RedCanyon),
                archetype: Some(crate::terrain_math::MapArchetype::CanyonCitadel),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        // Keep AI tanks far/inactive unless explicitly tested
        for t in &mut sim.world.hover_tanks {
            t.fire_cooldown = 99.0;
        }

        // Board Vanguard parked tank and place on open central area
        let tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
            .unwrap();
        let tank_id = sim.world.hover_tanks[tank_idx].id;
        let open_pos = sim.world.command_posts[2].position + Vec3::new(0.0, 1.45, 0.0);
        sim.world.hover_tanks[tank_idx].position = open_pos;
        sim.world.hover_tanks[tank_idx].yaw = 0.0;
        sim.world.hover_tanks[tank_idx].turret_yaw = 0.0;
        sim.world.hover_tanks[tank_idx].turret_pitch = 0.0;
        sim.world.player_mut().position = open_pos + Vec3::new(4.0, 0.0, 0.0);
        sim.step(1.0 / 60.0, &press_e);
        assert_eq!(sim.world.player().in_tank_id, Some(tank_id));

        // 1. WASD + Shift hover drive & independent turret yaw/pitch + terrain height tracking
        let start_pos = sim.world.hover_tanks[tank_idx].position;
        let mut drive_in = InputState::default();
        drive_in.set_key(Key::W, true);
        drive_in.set_key(Key::Shift, true);
        drive_in.mouse_delta = Vec2::new(6.0, -3.0);
        for _ in 0..30 {
            sim.step(1.0 / 60.0, &drive_in);
        }
        let tank = &sim.world.hover_tanks[tank_idx];
        assert!(
            tank.position.distance(start_pos) > 8.0,
            "WASD + Shift must glide Hover Tank smoothly across terrain"
        );
        assert!(
            tank.boost < 0.95,
            "Shift repulsor boost must drain boost gauge"
        );
        assert!(
            tank.turret_pitch >= -0.22
                && tank.turret_pitch <= 0.48
                && tank.turret_pitch.abs() > 0.01,
            "turret pitch must respond and stay clamped in [-0.22..0.48]"
        );
        let expected_y = sim.world.ground_support_y(tank.position.x, tank.position.z) + 1.45;
        assert!(
            (tank.position.y - expected_y).abs() < 0.7,
            "hover tank must hug terrain height + 1.45 m"
        );

        // 2. Structure collision sliding: drive straight into a solid bunker -> never penetrates AABB!
        let bunker_idx = sim
            .world
            .structures
            .iter()
            .position(|s| s.mesh == MeshId::Bunker && s.blocks_movement)
            .expect("bunker structure");
        let b_aabb = sim.world.structures[bunker_idx].aabb;
        let b_center = (b_aabb.min + b_aabb.max) * 0.5;
        let approach = Vec3::new(
            b_center.x,
            sim.world.ground_support_y(b_center.x, b_aabb.max.z + 4.5) + 1.45,
            b_aabb.max.z + 4.5,
        );
        {
            let t = &mut sim.world.hover_tanks[tank_idx];
            t.position = approach;
            t.velocity = Vec3::ZERO;
            t.yaw = 0.0;
            t.turret_yaw = 0.0;
            t.turret_pitch = 0.0;
        }
        let mut fwd_in = InputState::default();
        fwd_in.set_key(Key::W, true);
        for _ in 0..40 {
            sim.step(1.0 / 60.0, &fwd_in);
        }
        let after_pos = sim.world.hover_tanks[tank_idx].position;
        let bunker_obb = crate::physics::structure_obb(&sim.world.structures[bunker_idx]);
        assert!(
            bunker_obb
                .sphere_contact(after_pos + Vec3::new(0.0, 1.35, 0.0), 2.95)
                .is_none()
                && after_pos.z > b_center.z + 4.0,
            "hover tank must slide cleanly outside rotated bunker OBB (pos={after_pos:?}, center={b_center:?})"
        );

        // 3. Dual weapons: Primary Heavy Plasma Cannon (1.5x vs enemy Hover Tank) + Twin Coax Blasters
        let dom_tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion && t.pilot == PilotKind::Parked)
            .unwrap();
        let duel_base = sim.world.command_posts[2].position;
        let p_pos = Vec3::new(
            duel_base.x,
            sim.world.ground_support_y(duel_base.x, duel_base.z) + 1.45,
            duel_base.z,
        );
        let e_pos = Vec3::new(
            duel_base.x,
            sim.world.ground_support_y(duel_base.x, duel_base.z - 26.0) + 1.45,
            duel_base.z - 26.0,
        );
        {
            let t = &mut sim.world.hover_tanks[tank_idx];
            t.position = p_pos;
            t.velocity = Vec3::ZERO;
            t.yaw = 0.0;
            t.turret_yaw = 0.0;
            t.turret_pitch = 0.0;
            t.fire_cooldown = 0.0;
            t.coax_cooldown = 0.0;
            t.weapon_heat = 0.0;
            t.overheated = false;
        }
        {
            let dtank = &mut sim.world.hover_tanks[dom_tank_idx];
            dtank.alive = true;
            dtank.position = e_pos;
            dtank.health = dtank.max_health;
            dtank.shield = dtank.max_shield;
        }
        sim.world.projectiles.clear();
        let mut fire_cannon_in = InputState::default();
        fire_cannon_in.set_key(Key::F, true);
        let (ev_c, _) = sim.step(1.0 / 60.0, &fire_cannon_in);
        assert!(ev_c.iter().any(|c| c.event == SoundEvent::HeavyFire));
        assert!(sim.world.hover_tanks[tank_idx].fire_cooldown > 0.95);
        assert!(sim.world.hover_tanks[tank_idx].muzzle_flash_timer > 0.0);
        assert!(sim.world.hover_tanks[tank_idx].recoil_timer > 0.0);
        assert!(
            sim.world
                .projectiles
                .iter()
                .any(|p| p.kind == ProjectileKind::TankShell && p.owner_is_player),
            "Precision Cannon must spawn player TankShell"
        );
        let dom_ehp_before = sim.world.hover_tanks[dom_tank_idx].max_health
            + sim.world.hover_tanks[dom_tank_idx].max_shield;
        // Advance until TankShell strikes enemy D-9 IRONCLAD -> deals 85 * 1.5 = 127.5 dmg!
        for _ in 0..15 {
            sim.step(1.0 / 60.0, &idle);
        }
        let dom_ehp_after =
            sim.world.hover_tanks[dom_tank_idx].health + sim.world.hover_tanks[dom_tank_idx].shield;
        let dmg_dealt = dom_ehp_before - dom_ehp_after;
        assert!(
            (dmg_dealt - 127.5).abs() < 4.0,
            "M-4 Valkyrie Precision Cannon must apply 1.5x anti-armor dmg (127.5), got {dmg_dealt}"
        );

        // Fire Twin Rapid Coaxial Blasters via Q -> 2 bolts per burst + weapon_heat rises + BlasterFire!
        sim.world.projectiles.clear();
        let mut coax_in = InputState::default();
        coax_in.set_key(Key::Q, true);
        let (ev_q, _) = sim.step(1.0 / 60.0, &coax_in);
        assert!(ev_q.iter().any(|c| c.event == SoundEvent::BlasterFire));
        let coax_bolts = sim
            .world
            .projectiles
            .iter()
            .filter(|p| p.kind == ProjectileKind::InfantryBlaster && p.owner_is_player)
            .count();
        assert_eq!(coax_bolts, 2, "Twin Coaxial Blasters must fire 2 bolts");
        assert!(sim.world.hover_tanks[tank_idx].weapon_heat > 0.05);

        // 4. Engineer passive +12 HP/s auto-repair while driving Hover Tank (vs Trooper: 0)
        sim.world.hover_tanks[tank_idx].health = 240.0;
        sim.selected_class = InfantryClass::Trooper;
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            (sim.world.hover_tanks[tank_idx].health - 240.0).abs() < 0.05,
            "Trooper must NOT passively repair Hover Tank hull"
        );
        sim.selected_class = InfantryClass::Engineer;
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            (sim.world.hover_tanks[tank_idx].health - 252.0).abs() < 0.25,
            "Engineer must passively repair +12 HP/s while driving Hover Tank, got {}",
            sim.world.hover_tanks[tank_idx].health
        );

        // 5. Command Post capture from inside Hover Tank + HUD snapshot verifies in_tank & active_capture!
        let cp2_pos = sim.world.command_posts[2].position;
        sim.world.command_posts[2].owner = Faction::Neutral;
        sim.world.command_posts[2].capture_progress = 0.0;
        sim.world.hover_tanks[tank_idx].position = cp2_pos + Vec3::new(3.0, 1.45, 0.0);
        sim.world.hover_tanks[tank_idx].velocity = Vec3::ZERO;
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.command_posts[2].capture_progress > 0.1,
            "driving Hover Tank inside CP radius must advance capture_progress"
        );
        let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap.hud.in_tank);
        assert!(!snap.hud.in_ship);
        assert!(snap.hud.active_capture.is_some());

        // 6. Player Tank damage feedback (damage_flash + directional indicator)
        sim.damage_flash = 0.0;
        sim.damage_sources.clear();
        let tp = sim.world.hover_tanks[tank_idx].position;
        sim.world.spawn_projectile(Projectile {
            position: tp + Vec3::new(0.0, 1.4, -3.0),
            origin: tp + Vec3::new(0.0, 1.4, -20.0),
            velocity: Vec3::new(0.0, 0.0, 220.0),
            faction: Faction::Dominion,
            kind: ProjectileKind::TankShell,
            owner_is_player: false,
            source: ProjectileSource::Inferred,
            damage: 40.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [1.0, 0.3, 0.2, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert!(
            sim.damage_flash > 0.2,
            "hit on player tank must trigger damage_flash"
        );
        assert!(
            !sim.damage_sources.is_empty(),
            "hit on player tank must push directional indicator"
        );

        // 7. Disembark anytime with E -> safe beside tank, parks tank cleanly
        let pre_exit_pos = sim.world.hover_tanks[tank_idx].position;
        sim.step(1.0 / 60.0, &press_e);
        assert!(sim.world.player().in_tank_id.is_none());
        assert_eq!(sim.world.hover_tanks[tank_idx].pilot, PilotKind::Parked);
        let exit_dist = (sim.world.player().position.xz() - pre_exit_pos.xz()).length();
        assert!(
            (3.4..=8.0).contains(&exit_dist),
            "disembark must place player safely beside tank (dist={exit_dist})"
        );

        // 8. Respawn lifecycle: destroyed former-AI tank returns to PilotKind::Ai; destroyed home-parked tank respawns parked restoring faction!
        let ai_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.home_cp.is_none() && t.faction == Faction::Vanguard)
            .unwrap();
        // Simulate player taking command, disembarking (so pilot == Parked, home_cp == None), then tank destroyed!
        sim.world.hover_tanks[ai_idx].pilot = PilotKind::Parked;
        sim.world.hover_tanks[ai_idx].alive = false;
        sim.world.hover_tanks[ai_idx].respawn_timer = 0.05;
        for _ in 0..10 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(
            sim.world.hover_tanks[ai_idx].pilot,
            PilotKind::Ai,
            "destroyed former-AI tank must return to PilotKind::Ai"
        );
        assert!(
            sim.world.hover_tanks[ai_idx].alive,
            "former-AI tank must respawn alive on its patrol lane"
        );

        // Home-parked hijacked Dominion tank destroyed -> respawns parked at CP4 with faction == Dominion!
        sim.world.hover_tanks[dom_tank_idx].faction = Faction::Vanguard;
        sim.world.hover_tanks[dom_tank_idx].pilot = PilotKind::Parked;
        sim.world.hover_tanks[dom_tank_idx].alive = false;
        sim.world.hover_tanks[dom_tank_idx].respawn_timer = 0.05;
        for _ in 0..10 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(sim.world.hover_tanks[dom_tank_idx].alive);
        assert_eq!(sim.world.hover_tanks[dom_tank_idx].pilot, PilotKind::Parked);
        assert_eq!(
            sim.world.hover_tanks[dom_tank_idx].faction,
            Faction::Dominion
        );
        assert_eq!(
            sim.world.hover_tanks[dom_tank_idx].chassis_faction,
            Faction::Dominion
        );

        // 9. Tank destroyed while player inside -> kills player cleanly into GamePhase::Respawn!
        let tpos_kill = sim.world.hover_tanks[tank_idx].position;
        sim.world.player_mut().position = tpos_kill + Vec3::new(3.0, 0.0, 0.0);
        sim.step(1.0 / 60.0, &press_e);
        assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
        sim.world.hover_tanks[tank_idx].health = 10.0;
        sim.world.hover_tanks[tank_idx].shield = 0.0;
        let kill_pos = sim.world.hover_tanks[tank_idx].position;
        sim.world.spawn_projectile(Projectile {
            position: kill_pos + Vec3::new(0.0, 1.4, -2.5),
            origin: kill_pos + Vec3::new(0.0, 1.4, -15.0),
            velocity: Vec3::new(0.0, 0.0, 260.0),
            faction: Faction::Dominion,
            kind: ProjectileKind::TankShell,
            owner_is_player: false,
            source: ProjectileSource::Inferred,
            damage: 95.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [1.0, 0.3, 0.2, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(
            sim.game_phase,
            GamePhase::Respawn,
            "destroying player-driven Hover Tank must transition cleanly to GamePhase::Respawn"
        );
        assert!(!sim.world.player().alive);
        assert!(sim.world.player().in_tank_id.is_none());
    }

    #[test]
    fn respawn_map_projection_keeps_all_cps_inside_bounds_across_all_five_archetypes() {
        use crate::terrain_math::{MapArchetype, MapOverrides, SymmetryMode};

        let tel = TelemetrySnapshot::default();
        for (ai, &arch) in MapArchetype::ALL.iter().enumerate() {
            for &sym in &[
                SymmetryMode::Rotational180,
                SymmetryMode::MirrorAxis,
                SymmetryMode::Asymmetric,
            ] {
                let ovr = MapOverrides {
                    archetype: Some(arch),
                    symmetry: Some(sym),
                    ..MapOverrides::default()
                };
                let mut sim = Simulation::new_with_overrides(700 + ai as u64 * 17, ovr);
                let cp_pos = sim.compute_respawn_cp_map_pos();
                let cp_n = sim.world.command_posts.len();
                for (i, p) in cp_pos[..cp_n].iter().enumerate() {
                    assert!(
                        (0.10..=0.90).contains(&p.x) && (0.10..=0.90).contains(&p.y),
                        "archetype {arch:?} sym {sym:?} CP{i} projected out of [0.10..0.90]: {p:?}"
                    );
                }

                // North (-Z) maps toward top (y < 0.5) and East (+X) maps toward right (x > 0.5)
                let ext = sim.respawn_map_extent();
                let north = Simulation::project_world_to_map(0.0, -300.0, ext);
                let east = Simulation::project_world_to_map(300.0, 0.0, ext);
                assert!(north.y < 0.4 && (north.x - 0.5).abs() < 1e-4);
                assert!(east.x > 0.6 && (east.y - 0.5).abs() < 1e-4);

                // Populated strictly during GamePhase::Respawn (empty in Playing)
                sim.game_phase = GamePhase::Playing;
                let snap_play = sim.build_snapshot(&tel, 16.0 / 9.0);
                assert!(snap_play.hud.respawn_dots.is_empty());

                sim.game_phase = GamePhase::Respawn;
                let snap_resp = sim.build_snapshot(&tel, 16.0 / 9.0);
                assert_eq!(snap_resp.hud.respawn_cp_map_pos, cp_pos);
                assert_eq!(snap_resp.hud.respawn_cp_count, cp_n);
                assert!(snap_resp.hud.orbital_spawn_available);
                assert!(snap_resp.hud.respawn_corridor_count >= cp_n - 1);
                assert!(
                    snap_resp.hud.respawn_corridors[..snap_resp.hud.respawn_corridor_count]
                        .iter()
                        .all(|(a, b)| (*b - *a).length_squared() > 1e-4),
                    "all active outdoor corridors must project as non-degenerate segments"
                );
                assert!(
                    snap_resp
                        .hud
                        .respawn_dots
                        .iter()
                        .any(|d| d.kind == RadarBlipKind::Infantry)
                        && snap_resp
                            .hud
                            .respawn_dots
                            .iter()
                            .any(|d| d.kind == RadarBlipKind::HoverTank)
                        && snap_resp
                            .hud
                            .respawn_dots
                            .iter()
                            .any(|d| d.kind == RadarBlipKind::Starfighter),
                    "respawn map dots must include infantry, hover tanks, and landing pads"
                );
            }
        }
    }

    #[test]
    fn respawn_map_mouse_hover_click_select_double_click_class_and_cycle_work() {
        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                cp_count: Some(5),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 1.2;
        sim.world.command_posts[0].owner = Faction::Vanguard;
        sim.world.command_posts[0].capture_progress = 1.0;
        sim.world.command_posts[1].owner = Faction::Vanguard;
        sim.world.command_posts[1].capture_progress = 1.0;
        sim.world.command_posts[2].owner = Faction::Vanguard;
        sim.world.command_posts[2].capture_progress = 1.0;
        sim.world.command_posts[3].owner = Faction::Neutral;
        sim.world.command_posts[3].capture_progress = 0.0;
        sim.world.command_posts[4].owner = Faction::Dominion;
        sim.world.command_posts[4].capture_progress = -1.0;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
        }
        sim.selected_spawn_cp = 0;
        sim.selected_class = InfantryClass::Trooper;

        let layout = respawn_layout::RespawnLayout::from_screen(1280.0, 720.0);
        let cp_pos = sim.compute_respawn_cp_map_pos();

        // 1. Hovering friendly CP1 sets hovered_spawn_id; clicking selects CP1 without premature deploy
        let mut click_cp1 = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: layout.cp_center_px(cp_pos[1]),
            ..InputState::default()
        };
        sim.step(1.0 / 60.0, &click_cp1);
        assert_eq!(sim.hovered_spawn_id, Some(1));
        assert_eq!(sim.selected_spawn_cp, 0);

        click_cp1.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_cp1);
        assert_eq!(sim.selected_spawn_cp, 1);
        assert_eq!(
            sim.game_phase,
            GamePhase::Respawn,
            "clicking friendly CP must select without deploying while timer > 0"
        );

        // 2. Even with respawn_timer == 0: clicking a DIFFERENT friendly CP selects it without deploying!
        sim.world.player_mut().respawn_timer = 0.0;
        let mut click_cp2 = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: layout.cp_center_px(cp_pos[2]),
            ..InputState::default()
        };
        click_cp2.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_cp2);
        assert_eq!(sim.selected_spawn_cp, 2);
        assert_eq!(
            sim.game_phase,
            GamePhase::Respawn,
            "first click on a new friendly CP must select it, not deploy immediately"
        );

        // 3. Clicking enemy (CP4) or neutral (CP3) or blank canvas is safely ignored (no accidental deploy!)
        for &bad_pos in &[
            layout.cp_center_px(cp_pos[3]),
            layout.cp_center_px(cp_pos[4]),
            Vec2::new(20.0, 20.0),
        ] {
            let mut bad_click = InputState {
                window_width: 1280,
                window_height: 720,
                mouse_pos: bad_pos,
                ..InputState::default()
            };
            bad_click.set_mouse_left(true);
            sim.step(1.0 / 60.0, &bad_click);
            assert_eq!(sim.hovered_spawn_id, None);
            assert_eq!(sim.selected_spawn_cp, 2);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
        }

        // 4. Clicking class cards switches selected_class without deploying
        let mut click_heavy = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: layout.class_cards[1].center() * layout.scale,
            ..InputState::default()
        };
        click_heavy.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_heavy);
        assert_eq!(sim.selected_class, InfantryClass::Heavy);
        assert_eq!(sim.game_phase, GamePhase::Respawn);

        // 5. Quick double-click (clicking ALREADY selected CP2 when timer == 0) deploys immediately!
        sim.step(1.0 / 60.0, &click_cp2);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(sim.world.player().alive);
        assert_eq!(sim.world.player().class, InfantryClass::Heavy);

        // 6. Clicking [DEPLOY] button deploys when timer == 0 (and does nothing while timer > 0)
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 1.0;
        let mut click_deploy = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: layout.deploy_btn.center() * layout.scale,
            ..InputState::default()
        };
        click_deploy.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_deploy);
        assert_eq!(sim.game_phase, GamePhase::Respawn);

        sim.world.player_mut().respawn_timer = 0.0;
        sim.step(1.0 / 60.0, &click_deploy);
        assert_eq!(sim.game_phase, GamePhase::Playing);

        // 7. Keyboard Left/Right/Tab cycles across owned friendly CPs (0, 1, 2) + ORBITAL_SPAWN_ID (5)
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 0.5;
        sim.selected_spawn_cp = 0;

        let mut press_right = InputState::default();
        press_right.set_key(Key::Right, true);
        let mut press_tab = InputState::default();
        press_tab.set_key(Key::Tab, true);
        let mut press_left = InputState::default();
        press_left.set_key(Key::Left, true);

        sim.step(1.0 / 60.0, &press_right);
        assert_eq!(sim.selected_spawn_cp, 1);
        sim.step(1.0 / 60.0, &press_tab);
        assert_eq!(sim.selected_spawn_cp, 2);
        sim.step(1.0 / 60.0, &press_right);
        assert_eq!(sim.selected_spawn_cp, ORBITAL_SPAWN_ID);
        sim.step(1.0 / 60.0, &press_right);
        assert_eq!(sim.selected_spawn_cp, 0);
        sim.step(1.0 / 60.0, &press_left);
        assert_eq!(sim.selected_spawn_cp, ORBITAL_SPAWN_ID);

        // Destroying VCS RESOLUTE removes orbital spawn and auto-shifts selection back to friendly CP
        sim.world.capital_ships[0].hull = 0.0;
        sim.step(1.0 / 60.0, &InputState::default());
        assert_ne!(sim.selected_spawn_cp, ORBITAL_SPAWN_ID);
        assert!(!sim.orbital_spawn_available());
    }

    #[test]
    fn respawn_orbital_hangar_deploy_and_live_preview_camera_work() {
        let mut sim = Simulation::new(88);
        let tel = TelemetrySnapshot::default();
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 0.0;
        sim.selected_spawn_cp = 1;

        // 1. Live preview camera orbits elevated above selected ground CP1
        let cp1_pos = sim.world.command_posts[1].position;
        let snap_ground = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            snap_ground.camera_target.distance(cp1_pos) < 25.0,
            "respawn preview camera must target selected CP1"
        );
        assert!(
            snap_ground.camera_eye.y > cp1_pos.y + 30.0 && snap_ground.camera_eye.y < 500.0,
            "ground preview camera must orbit at elevated tactical altitude"
        );

        // 2. Click VCS RESOLUTE orbital badge -> selects ORBITAL_SPAWN_ID & camera snaps to orbit cruiser
        let layout = respawn_layout::RespawnLayout::from_screen(1280.0, 720.0);
        let mut click_orb = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: layout.orbital_center_px(),
            ..InputState::default()
        };
        click_orb.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_orb);
        assert_eq!(sim.selected_spawn_cp, ORBITAL_SPAWN_ID);
        assert_eq!(sim.game_phase, GamePhase::Respawn);

        let cruiser_pos = sim.world.capital_ships[0].position;
        let snap_orb = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            snap_orb.camera_target.distance(cruiser_pos) < 30.0 && snap_orb.camera_eye.y > 3200.0,
            "orbital preview camera must orbit VCS RESOLUTE (eye={:?}, cruiser={:?})",
            snap_orb.camera_eye,
            cruiser_pos
        );

        // 3. Deploy to Orbital Hangar -> spawns safely inside VCS RESOLUTE hangar deck beside Starfighter!
        let mut deploy_key = InputState::default();
        deploy_key.set_key(Key::Enter, true);
        sim.step(1.0 / 60.0, &deploy_key);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        let p = sim.world.player();
        assert!(p.alive);
        assert_eq!(p.on_cruiser_hangar, Some(0));
        assert!((p.spawn_invuln_timer - 1.5).abs() < 0.05);
        assert!(
            sim.world.capital_ships[0].is_in_hangar(p.position),
            "orbital respawn must place player strictly inside VCS RESOLUTE hangar"
        );
        let fighter_pos = sim.world.capital_ships[0].hangar_center_world();
        let dist_to_fighter = p.position.distance(fighter_pos);
        assert!(
            (4.0..=20.0).contains(&dist_to_fighter),
            "player must spawn right beside parked hangar Starfighter (dist={dist_to_fighter})"
        );
        let cand = sim
            .world
            .find_boarding_candidate(p.position, p.aim_dir(), p.faction);
        assert!(
            cand.is_some(),
            "player spawning in orbital hangar must immediately be able to board the Starfighter"
        );
    }

    #[test]
    fn swept_projectiles_prevent_wall_tunneling_block_air_strikes_and_bank_grenades() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for s in &mut sim.world.starfighters {
            s.alive = false;
            s.respawn_timer = 999.0;
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        sim.world.projectiles.clear();

        // Pick a roofed building (CornerBastion / WalkInBunker) with solid walls and ceiling
        let b = sim
            .world
            .arch
            .buildings
            .iter()
            .find(|b| {
                b.is_roofed
                    && sim
                        .world
                        .arch
                        .ceiling_limit_y(b.origin + Vec3::new(0.0, 0.2, 0.0), 0.5)
                        .is_some()
            })
            .expect("map must contain roofed walk-in buildings")
            .clone();
        let floor_y = sim.world.ground_support_y(b.origin.x, b.origin.z);
        let inside = Vec3::new(b.origin.x, floor_y, b.origin.z);
        let ceil_y = sim
            .world
            .ceiling_limit_y(inside, 0.5)
            .expect("building center must be under roof");

        // 1. Place a Dominion trooper inside beneath the roof & fire a high-explosive aerial rocket onto the roof!
        let victim_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        {
            let v = &mut sim.world.troopers[victim_idx];
            v.alive = true;
            v.position = inside;
            v.health = 100.0;
            v.shield = 50.0;
            v.spawn_invuln_timer = 0.0;
        }
        sim.world.spawn_projectile(Projectile {
            position: Vec3::new(inside.x, ceil_y + 2.0, inside.z),
            origin: Vec3::new(inside.x, ceil_y + 40.0, inside.z),
            velocity: Vec3::new(0.0, -240.0, 0.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::Rocket,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 120.0,
            splash_radius: 9.0,
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::ONE,
            color: [1.0, 0.6, 0.2, 1.0],
            homing_target: None,
        });
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        assert!(
            sim.world.projectiles.is_empty(),
            "overhead rocket must detonate against the roof slab"
        );
        assert_eq!(
            sim.world.troopers[victim_idx].health, 100.0,
            "roofed interior must shelter trooper from aerial rocket direct hit and blast splash"
        );
        assert_eq!(sim.world.troopers[victim_idx].shield, 50.0);

        // 2. Find an exterior SolidWall box of the building and test fast-bolt non-tunneling + grenade bounce
        let start = b.box_start as usize;
        let end = start + b.box_len as usize;
        let wall_box = sim.world.arch.boxes[start..end]
            .iter()
            .find(|bx| {
                bx.kind == crate::world::ArchBoxKind::SolidWall
                    && bx.min.y <= 0.1
                    && bx.max.y >= 3.5
                    && (bx.max.x - bx.min.x).min(bx.max.z - bx.min.z) <= 1.2
            })
            .expect("building must have a thin solid wall");
        let w_center_local = (wall_box.min + wall_box.max) * 0.5;
        let normal_local = if (wall_box.max.x - wall_box.min.x) < (wall_box.max.z - wall_box.min.z)
        {
            Vec3::X
        } else {
            Vec3::Z
        };
        let w_center = b.origin
            + b.rot
                .mul_vec3(Vec3::new(w_center_local.x, 1.4, w_center_local.z));
        let n_world = b.rot.mul_vec3(normal_local).normalize_or_zero();

        // Fast 240 m/s blaster bolt crossing the wall toward a trooper standing just behind it
        let behind_pt = w_center - n_world * 1.4;
        let behind_y = sim.world.ground_support_y(behind_pt.x, behind_pt.z);
        {
            let v = &mut sim.world.troopers[victim_idx];
            v.position = Vec3::new(behind_pt.x, behind_y, behind_pt.z);
            v.health = 100.0;
            v.shield = 50.0;
        }
        sim.world.spawn_projectile(Projectile {
            position: w_center + n_world * 1.8,
            origin: w_center + n_world * 10.0,
            velocity: -n_world * 240.0,
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 40.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.3, 0.85, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(
            sim.world.troopers[victim_idx].shield, 50.0,
            "fast blaster bolt must not tunnel through a thin interior wall"
        );

        // 3. Thermal grenade thrown obliquely into the wall must bank/reflect instead of vanishing!
        let tangent = Vec3::new(-n_world.z, 0.0, n_world.x);
        let init_vel = -n_world * 24.0 + tangent * 12.0 + Vec3::new(0.0, 2.0, 0.0);
        sim.world.spawn_projectile(Projectile {
            position: w_center + n_world * 0.8,
            origin: w_center + n_world * 4.0,
            velocity: init_vel,
            faction: Faction::Vanguard,
            kind: ProjectileKind::Grenade,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 90.0,
            splash_radius: 8.0,
            ttl: 1.4,
            max_ttl: 1.4,
            scale: Vec3::ONE,
            color: [1.0, 0.5, 0.1, 1.0],
            homing_target: None,
        });
        for _ in 0..3 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(
            sim.world.projectiles.len(),
            1,
            "thermal grenade must survive wall impact by banking off the corner"
        );
        assert!(
            sim.world.projectiles[0].velocity.dot(n_world) > 0.0,
            "bounced grenade velocity must reflect outward along the wall normal"
        );
    }

    #[test]
    fn indoor_ceiling_clamps_jump_and_3p_camera_spring_arm_pulls_inside_room() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.first_person = false;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }

        // Put player inside a roofed building with low 4.5m ceiling
        let b = sim
            .world
            .arch
            .buildings
            .iter()
            .find(|b| {
                b.is_roofed
                    && sim
                        .world
                        .arch
                        .ceiling_limit_y(b.origin + Vec3::new(0.0, 0.2, 0.0), 0.65)
                        .is_some_and(|cy| cy - b.origin.y < 5.0)
            })
            .expect("roofed room")
            .clone();
        let floor_y = sim.world.ground_support_y(b.origin.x, b.origin.z);
        let inside = Vec3::new(b.origin.x, floor_y, b.origin.z);
        let ceil_y = sim.world.ceiling_limit_y(inside, 0.65).unwrap();
        {
            let p = sim.world.player_mut();
            p.position = inside;
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.pitch = -0.35; // look slightly downward so 3P chase arm wants to rise toward ceiling
        }

        // Hold Space (jump + jetpack) indoors -> head height must never clip through ceiling!
        let mut jump_in = InputState::default();
        jump_in.set_key(Key::Space, true);
        for _ in 0..40 {
            sim.step(1.0 / 60.0, &jump_in);
            let py = sim.world.player().position.y;
            assert!(
                py + 1.80 <= ceil_y + 0.05,
                "player head (y+1.8={}) must stay clamped beneath indoor ceiling ({ceil_y})",
                py + 1.80
            );
        }

        // Verify 3P camera spring-arm pulls cleanly inside the room without crossing solid walls/roofs
        let p = sim.world.player();
        let pivot = p.eye_pos() + p.right_horizontal() * 0.22;
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        let frac = sim.world.raycast_camera_fraction(pivot, snap.camera_eye);
        assert!(
            frac > 0.92,
            "3P spring-arm camera inside room must remain unobstructed from pivot (frac={frac})"
        );
        assert!(
            snap.camera_eye.y <= ceil_y + 0.05,
            "3P camera eye (y={}) must not clip above indoor ceiling ({ceil_y})",
            snap.camera_eye.y
        );
    }

    #[test]
    fn ai_infantry_navigates_indoor_doorways_and_corners() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        // Silence enemies so AI trooper focuses purely on advancing via NavGraph toward CP 2
        for t in sim.world.troopers.iter_mut() {
            if t.faction != Faction::Vanguard || t.is_player {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        for s in &mut sim.world.starfighters {
            s.alive = false;
            s.respawn_timer = 999.0;
        }

        // Place Vanguard trooper #1 inside a roofed building near CP 0 or mid-lane and target CP 2
        let cp2 = sim.world.command_posts[2].position;
        let b = sim
            .world
            .arch
            .buildings
            .iter()
            .find(|b| b.is_roofed && b.origin.distance(cp2) > 90.0)
            .expect("non-CP2 roofed building")
            .clone();
        let start = Vec3::new(
            b.origin.x,
            sim.world.ground_support_y(b.origin.x, b.origin.z),
            b.origin.z,
        );
        {
            let ai = &mut sim.world.troopers[1];
            ai.alive = true;
            ai.position = start;
            ai.target_cp = 2;
            ai.decision_timer = 10.0;
            ai.patrol_offset = Vec3::ZERO;
        }
        let idle = InputState::default();
        for _ in 0..180 {
            sim.step(1.0 / 60.0, &idle);
        }
        let end = sim.world.troopers[1].position;
        let moved = (end.xz() - start.xz()).length();
        assert!(
            moved >= 10.0,
            "AI trooper starting inside a building must navigate out through doorways (moved={moved:.2}m)"
        );
    }

    #[test]
    fn weather_cli_title_cycling_particles_indoor_shelter_and_orbit_cutoff_work() {
        use crate::terrain_math::WeatherKind;

        // 1. CLI parsing covers all 5 weather regimes
        assert_eq!(WeatherKind::from_cli("clear"), Some(WeatherKind::Clear));
        assert_eq!(WeatherKind::from_cli("rain"), Some(WeatherKind::Rainstorm));
        assert_eq!(WeatherKind::from_cli("snow"), Some(WeatherKind::Blizzard));
        assert_eq!(WeatherKind::from_cli("sand"), Some(WeatherKind::Sandstorm));
        assert_eq!(WeatherKind::from_cli("ash"), Some(WeatherKind::Ashfall));

        // 2. Title screen [W] live-cycles all 5 weather regimes cleanly
        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                weather: Some(WeatherKind::Clear),
                ..MapOverrides::default()
            },
        );
        assert_eq!(sim.world.weather.kind, WeatherKind::Clear);
        let mut press_w = InputState::default();
        press_w.set_key(Key::W, true);
        let expected_seq = [
            WeatherKind::Rainstorm,
            WeatherKind::Blizzard,
            WeatherKind::Sandstorm,
            WeatherKind::Ashfall,
            WeatherKind::Clear,
        ];
        for expected in expected_seq {
            sim.step(1.0 / 60.0, &press_w);
            assert_eq!(sim.world.weather.kind, expected);
            let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
            assert_eq!(snap.hud.weather_label, expected.label());
        }

        // 3. Monsoon Storm emits rain streaks (`detail_id == 7.0`), wetness sheen, and shelters indoors
        let mut rain_sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                weather: Some(WeatherKind::Rainstorm),
                ..MapOverrides::default()
            },
        );
        rain_sim.game_phase = GamePhase::Playing;
        let gnd_snap = rain_sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        let rain_count = gnd_snap
            .additive
            .iter()
            .filter(|i| (i.material[3] - 7.0).abs() < 0.25)
            .count();
        assert!(
            rain_count >= 40,
            "Rainstorm on ground must emit dense rain streaks, got {rain_count}"
        );
        assert!(gnd_snap.weather_params[1] > 0.5 && gnd_snap.weather_params[3] > 0.5);

        // Inside a roofed building -> EngineAudioState marks sheltered = true!
        let roofed = rain_sim
            .world
            .arch
            .buildings
            .iter()
            .find(|b| {
                b.is_roofed
                    && rain_sim
                        .world
                        .arch
                        .is_indoors(b.origin + Vec3::new(0.0, 0.2, 0.0))
            })
            .expect("roofed building")
            .clone();
        rain_sim.world.player_mut().position = Vec3::new(
            roofed.origin.x,
            rain_sim
                .world
                .ground_support_y(roofed.origin.x, roofed.origin.z),
            roofed.origin.z,
        );
        let (_, audio_in) = rain_sim.step(1.0 / 60.0, &InputState::default());
        assert!(
            audio_in.sheltered,
            "roofed interior must report sheltered=true"
        );
        assert!(audio_in.rain_level > 0.4);

        // 4. Low Orbit altitude fades all weather parameters & particles cleanly to zero!
        let orb_cam = CameraOverride {
            eye: Vec3::new(0.0, 3600.0, 0.0),
            target: Vec3::new(0.0, 3600.0, -100.0),
            up: Vec3::Y,
            fov_deg: 65.0,
            reentry_intensity: 0.0,
            speed_factor: 0.0,
            damage_flash: 0.0,
        };
        let orb_snap = rain_sim.build_snapshot_with_override(
            &TelemetrySnapshot::default(),
            16.0 / 9.0,
            Some(&orb_cam),
        );
        assert_eq!(orb_snap.weather_params[1], 0.0);
        assert_eq!(orb_snap.weather_params[3], 0.0);
        assert_eq!(
            orb_snap
                .additive
                .iter()
                .filter(|i| (i.material[3] - 7.0).abs() < 0.25)
                .count(),
            0,
            "Low Orbit must emit zero precipitation particles"
        );

        // 5. Stepping Rainstorm long enough triggers both lightning flash and delayed SoundEvent::Thunder
        let mut saw_lightning = false;
        let mut saw_thunder = false;
        let idle = InputState::default();
        for _ in 0..720 {
            let (cues, _) = rain_sim.step(1.0 / 60.0, &idle);
            if rain_sim.world.weather.lightning_flash > 0.5 {
                saw_lightning = true;
            }
            if cues.iter().any(|c| c.event == SoundEvent::Thunder) {
                saw_thunder = true;
            }
            if saw_lightning && saw_thunder {
                break;
            }
        }
        assert!(
            saw_lightning,
            "Rainstorm must produce periodic lightning flashes"
        );
        assert!(
            saw_thunder,
            "Lightning strike must trigger delayed SoundEvent::Thunder"
        );
    }

    #[test]
    fn bonus_class_score_economy_unlock_boundaries_gating_and_rematch_reset() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        // Isolate AI so background combat does not interfere with exact score checks
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for s in &mut sim.world.starfighters {
            if s.pilot == PilotKind::Ai {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
        }
        for k in &mut sim.world.hover_tanks {
            k.alive = false;
            k.respawn_timer = 999.0;
        }
        assert_eq!(sim.player_score, 0);
        assert!(!sim.unlocked_jet && !sim.unlocked_infiltrator);
        assert!(!sim.is_class_unlocked(InfantryClass::Jet));
        assert!(!sim.is_class_unlocked(InfantryClass::Infiltrator));

        // 1. Pressing [5] and [6] while locked rejects switch & fires brief lock CombatAlert
        let mut key5 = InputState::default();
        key5.set_key(Key::Num5, true);
        sim.step(1.0 / 60.0, &key5);
        assert_eq!(sim.selected_class, InfantryClass::Trooper);
        assert_eq!(sim.world.player().class, InfantryClass::Trooper);
        let snap_l5 = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap_l5
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "JET COMMANDO LOCKED // 400 PTS"),
            "expected JET COMMANDO LOCKED alert, got {:?}",
            snap_l5.hud.combat_alerts
        );

        let mut key6 = InputState::default();
        key6.set_key(Key::Num6, true);
        sim.step(1.0 / 60.0, &key6);
        assert_eq!(sim.selected_class, InfantryClass::Trooper);
        let snap_l6 = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap_l6
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "AEGIS WARDEN LOCKED // 750 PTS"),
            "expected AEGIS WARDEN LOCKED alert, got {:?}",
            snap_l6.hud.combat_alerts
        );

        // 2. Two-finger scroll-cycling at friendly CP skips locked Jet & Infiltrator
        let cp0 = sim.world.command_posts[0].position;
        sim.world.player_mut().position = cp0 + Vec3::new(3.0, 0.0, 0.0);
        let mut seen = Vec::new();
        for _ in 0..6 {
            let scroll = InputState {
                scroll_delta: 1.5,
                ..InputState::default()
            };
            sim.step(1.0 / 60.0, &scroll);
            seen.push(sim.selected_class);
        }
        assert!(
            !seen.contains(&InfantryClass::Jet) && !seen.contains(&InfantryClass::Infiltrator),
            "locked bonus classes must be skipped when scroll-cycling: {seen:?}"
        );

        // 3. Score accumulates from kills (+100), headshots (+125), hijacks (+75), CP capture (+150),
        //    and subsystem destruction (+250)
        // Kill (+100) + Headshot (+125)
        let target_base = cp0 + Vec3::new(0.0, 0.0, -20.0);
        let gy = sim.world.ground_support_y(target_base.x, target_base.z);
        let tpos = Vec3::new(target_base.x, gy, target_base.z);
        let idle = InputState::default();
        {
            let e = &mut sim.world.troopers[15];
            e.alive = true;
            e.faction = Faction::Dominion;
            e.position = tpos;
            e.spawn_invuln_timer = 0.0;
            e.shield = 0.0;
            e.health = 20.0;
        }
        sim.world.projectiles.clear();
        sim.world.spawn_projectile(Projectile {
            position: tpos + Vec3::new(0.0, 1.05, 1.0),
            origin: tpos + Vec3::new(0.0, 1.05, 1.0),
            velocity: Vec3::new(0.0, 0.0, -260.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 50.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.player_score, 100);

        {
            let e = &mut sim.world.troopers[16];
            e.alive = true;
            e.faction = Faction::Dominion;
            e.position = tpos;
            e.spawn_invuln_timer = 0.0;
            e.shield = 0.0;
            e.health = 20.0;
        }
        sim.world.spawn_projectile(Projectile {
            position: tpos + Vec3::new(0.0, 1.62, 1.0),
            origin: tpos + Vec3::new(0.0, 1.62, 1.0),
            velocity: Vec3::new(0.0, 0.0, -260.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::SniperBolt,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 100.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.player_score, 225);

        // Hijack (+75 -> 300)
        sim.record_vehicle_hijack(Faction::Vanguard, Faction::Dominion, false);
        assert_eq!(sim.player_score, 300);

        // 4. Exact boundary transition 399 -> 400 fires one-shot JET UNLOCKED [5] + audio cue
        sim.player_score = 399;
        let (cues_399, _) = sim.step(1.0 / 60.0, &idle);
        assert!(!sim.unlocked_jet);
        assert!(
            !cues_399
                .iter()
                .any(|c| c.event == SoundEvent::CaptureComplete)
        );

        sim.player_score = 400;
        let (cues_400, _) = sim.step(1.0 / 60.0, &idle);
        assert!(sim.unlocked_jet);
        assert!(!sim.unlocked_infiltrator);
        assert!(
            cues_400
                .iter()
                .any(|c| c.event == SoundEvent::CaptureComplete)
        );
        let snap_u5 = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap_u5
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "JET COMMANDO UNLOCKED [5]")
        );
        // Must be strictly one-shot (no repeat audio on next tick)
        let (cues_401, _) = sim.step(1.0 / 60.0, &idle);
        assert!(
            !cues_401
                .iter()
                .any(|c| c.event == SoundEvent::CaptureComplete)
        );

        // Pressing [5] now succeeds!
        sim.step(1.0 / 60.0, &key5);
        assert_eq!(sim.selected_class, InfantryClass::Jet);
        assert_eq!(sim.world.player().class, InfantryClass::Jet);

        // 5. Exact boundary transition 749 -> 750 fires one-shot AEGIS WARDEN UNLOCKED [6]
        sim.player_score = 749;
        sim.step(1.0 / 60.0, &idle);
        assert!(!sim.unlocked_infiltrator);

        sim.player_score = 750;
        let (cues_750, _) = sim.step(1.0 / 60.0, &idle);
        assert!(sim.unlocked_infiltrator);
        assert!(
            cues_750
                .iter()
                .any(|c| c.event == SoundEvent::CaptureComplete)
        );
        let snap_u6 = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap_u6
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "AEGIS WARDEN UNLOCKED [6]")
        );
        sim.step(1.0 / 60.0, &key6);
        assert_eq!(sim.selected_class, InfantryClass::Aegis);
        assert_eq!(sim.world.player().class, InfantryClass::Aegis);

        // 6. Respawn click gating: locked card rejected, unlocked card selected
        sim.reset_match();
        assert_eq!(sim.player_score, 0);
        assert!(!sim.unlocked_jet && !sim.unlocked_infiltrator);
        assert_eq!(sim.selected_class, InfantryClass::Trooper);

        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        let layout = respawn_layout::RespawnLayout::from_screen(1280.0, 720.0);
        let mut click_jet = InputState {
            window_width: 1280,
            window_height: 720,
            mouse_pos: layout.class_cards[4].center() * layout.scale,
            ..InputState::default()
        };
        click_jet.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_jet);
        assert_eq!(
            sim.selected_class,
            InfantryClass::Trooper,
            "clicking locked Jet card in Respawn must be rejected"
        );

        sim.player_score = 400;
        sim.step(1.0 / 60.0, &click_jet);
        assert_eq!(
            sim.selected_class,
            InfantryClass::Jet,
            "clicking unlocked Jet card in Respawn must select Jet"
        );
    }

    #[test]
    fn jet_specialist_extended_flight_midair_dash_physics_and_emp_rocket_bonus() {
        let measure_flight_secs = |class: InfantryClass| -> f32 {
            let mut sim = Simulation::new(42);
            sim.game_phase = GamePhase::Playing;
            sim.player_score = 800;
            sim.unlocked_jet = true;
            sim.selected_class = class;
            sim.world.player_mut().apply_class(class);
            let p0 = sim.world.command_posts[0].position + Vec3::new(0.0, 0.0, 0.0);
            let gy = sim.world.ground_support_y(p0.x, p0.z);
            sim.world.player_mut().position = Vec3::new(p0.x, gy, p0.z);
            sim.world.player_mut().grounded = true;
            sim.world.player_mut().jet_fuel = 1.0;

            let mut hold_space = InputState::default();
            hold_space.set_key(Key::Space, true);
            sim.step(1.0 / 60.0, &hold_space);
            hold_space.begin_frame(); // keep Space held down

            let mut active_ticks = 0u32;
            for _ in 0..300 {
                sim.step(1.0 / 60.0, &hold_space);
                if sim.world.player().jet_active {
                    active_ticks += 1;
                } else if active_ticks > 0 && sim.world.player().jet_fuel <= 0.06 {
                    break;
                }
            }
            active_ticks as f32 / 60.0
        };

        // 1. Jet Specialist delivers >= 2.5x sustained flight time over base Trooper
        let base_secs = measure_flight_secs(InfantryClass::Trooper);
        let jet_secs = measure_flight_secs(InfantryClass::Jet);
        assert!(
            jet_secs >= base_secs * 2.5,
            "Jet flight time ({jet_secs:.2}s) must be >= 2.5x base Trooper ({base_secs:.2}s)"
        );

        // 2. Mid-Air Jet-Dash (C) bursts cleanly & respects thin architectural walls via CCD!
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.player_score = 800;
        sim.unlocked_jet = true;
        sim.selected_class = InfantryClass::Jet;
        sim.world.player_mut().apply_class(InfantryClass::Jet);
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        // Open-air dash along facing forward
        let cp0 = sim.world.command_posts[0].position;
        let gy = sim.world.ground_support_y(cp0.x, cp0.z);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(cp0.x, gy + 6.0, cp0.z);
            p.grounded = false;
            p.yaw = 0.0;
            p.velocity = Vec3::ZERO;
            p.jet_fuel = 1.0;
        }
        let fuel_before = sim.world.player().jet_fuel;
        let z_before = sim.world.player().position.z;
        let mut dash_in = InputState::default();
        dash_in.set_key(Key::C, true);
        let (cues, _) = sim.step(1.0 / 60.0, &dash_in);
        assert!(cues.iter().any(|c| c.event == SoundEvent::MissileLaunch));
        assert!(sim.world.player().jet_fuel < fuel_before - 0.15);
        assert!(sim.world.player().jet_active);
        // Verify Jet visuals emit dorsal pods + wider exhaust cones while flying/dashing
        let jet_snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            jet_snap
                .opaque
                .iter()
                .filter(|i| i.mesh == MeshId::Cylinder)
                .count()
                >= 2,
            "Jet must emit dorsal thruster cylinder pods"
        );
        assert!(
            jet_snap
                .additive
                .iter()
                .filter(|i| i.mesh == MeshId::Cone)
                .count()
                >= 2,
            "Jet must emit twin inverted Cone exhaust plumes"
        );
        let idle = InputState::default();
        for _ in 0..16 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            z_before - sim.world.player().position.z > 4.0,
            "mid-air Jet-Dash must propel forward cleanly"
        );

        // Physics wall test: dash straight into a thin ArchBox SolidWall -> must NOT tunnel through!
        let (b, wall) = sim
            .world
            .arch
            .buildings
            .iter()
            .find_map(|b| {
                let s = b.box_start as usize;
                let e = s + b.box_len as usize;
                sim.world.arch.boxes[s..e]
                    .iter()
                    .find(|bx| {
                        bx.kind == crate::world::ArchBoxKind::SolidWall
                            && bx.min.y <= 0.1
                            && bx.max.y >= 4.0
                            && (bx.max.x - bx.min.x) <= 1.2
                            && (bx.max.z - bx.min.z) >= 2.0
                    })
                    .map(|w| (b.clone(), *w))
            })
            .expect("expected thin architectural wall");
        let mid_z = 0.5 * (wall.min.z + wall.max.z);
        let wall_mid_x = 0.5 * (wall.min.x + wall.max.x);
        let start_side = if wall_mid_x > 0.0 { 1.0f32 } else { -1.0 };
        let start_lx = if start_side > 0.0 {
            wall.max.x + 1.35
        } else {
            wall.min.x - 1.35
        };
        let start_pos = b.origin + b.rot.mul_vec3(Vec3::new(start_lx, 1.4, mid_z));
        let into_wall = b
            .rot
            .mul_vec3(Vec3::new(-start_side, 0.0, 0.0))
            .normalize_or_zero();
        let dash_yaw = (-into_wall.x).atan2(-into_wall.z);
        {
            let p = sim.world.player_mut();
            p.position = start_pos;
            p.grounded = false;
            p.dodge_timer = 0.0;
            p.velocity = Vec3::ZERO;
            p.yaw = dash_yaw;
            p.jet_fuel = 1.0;
        }
        sim.stamina = 1.0;
        let mut wall_dash = InputState::default();
        wall_dash.set_key(Key::C, true);
        sim.step(1.0 / 60.0, &wall_dash);
        for _ in 0..18 {
            sim.step(1.0 / 60.0, &idle);
        }
        let local_after = b.inv_rot.mul_vec3(sim.world.player().position - b.origin);
        let stayed_outside = if start_side > 0.0 {
            local_after.x >= wall.max.x + 0.45
        } else {
            local_after.x <= wall.min.x - 0.45
        };
        assert!(
            stayed_outside,
            "mid-air Jet-Dash must NEVER tunnel through a solid wall (local.x={:.2}, wall=[{:.2}..{:.2}])",
            local_after.x, wall.min.x, wall.max.x
        );

        // 3. EMP Micro-Rocket 1.5x bonus vs shields, Hover Tanks, and Starfighters
        let emp = Projectile {
            position: Vec3::ZERO,
            origin: Vec3::ZERO,
            velocity: Vec3::new(0.0, 0.0, -235.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::EmpRocket,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 125.0,
            splash_radius: 8.5,
            ttl: 3.0,
            max_ttl: 3.0,
            scale: Vec3::ONE,
            color: [0.24, 0.92, 1.0, 1.0],
            homing_target: None,
        };
        assert!((emp.shield_multiplier() - 1.5).abs() < 1e-5);
        assert!((emp.armor_multiplier_tank() - 1.5).abs() < 1e-5);
        assert!((emp.armor_multiplier_ship() - 1.5).abs() < 1e-5);

        // Shielded infantry takes 1.5x damage against shields (100 dmg * 1.5 = 150 shield drained)
        let mut shielded = Trooper::new(
            99,
            false,
            Faction::Dominion,
            InfantryClass::Heavy,
            Vec3::ZERO,
        );
        shielded.shield = 200.0;
        shielded.max_shield = 200.0;
        shielded.health = 100.0;
        shielded.take_damage_with_shield_mul(100.0, emp.shield_multiplier());
        assert!(
            (shielded.shield - 50.0).abs() < 1e-3 && (shielded.health - 100.0).abs() < 1e-3,
            "EMP 1.5x shield bonus must drain 150 shield from 100 base dmg, got sh={} hp={}",
            shielded.shield,
            shielded.health
        );
    }

    #[test]
    fn infiltrator_cloak_evasion_ambush_saboteur_and_additive_shimmer_rendering() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.player_score = 800;
        sim.unlocked_jet = true;
        sim.unlocked_infiltrator = true;
        sim.selected_class = InfantryClass::Infiltrator;
        sim.world
            .player_mut()
            .apply_class(InfantryClass::Infiltrator);

        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for s in &mut sim.world.starfighters {
            if s.pilot == PilotKind::Ai {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
        }
        for k in &mut sim.world.hover_tanks {
            k.alive = false;
            k.respawn_timer = 999.0;
        }

        let base = sim.world.command_posts[0].position;
        let gy = sim.world.ground_support_y(base.x, base.z);
        sim.world.player_mut().position = Vec3::new(base.x, gy, base.z);
        sim.world.player_mut().yaw = 0.0;
        sim.world.player_mut().pitch = 0.0;

        // 1. Activate Optical Camo via Q -> cloak_timer == 6.0 & shimmering additive render (no shadow)
        let mut cloak_in = InputState::default();
        cloak_in.set_key(Key::Q, true);
        sim.step(1.0 / 60.0, &cloak_in);
        assert!(
            sim.world.player().cloak_timer > 5.8,
            "expected ~6.0s cloak timer, got {}",
            sim.world.player().cloak_timer
        );

        let snap_cloaked = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_cloaked.hud.cloak_frac > 0.95);
        let opaque_trooper_parts = snap_cloaked
            .opaque
            .iter()
            .filter(|i| {
                matches!(
                    i.mesh,
                    MeshId::TrooperBody
                        | MeshId::TrooperHead
                        | MeshId::TrooperLimb
                        | MeshId::TrooperRifle
                )
            })
            .count();
        assert_eq!(
            opaque_trooper_parts, 0,
            "cloaked Infiltrator must NOT emit opaque trooper geometry"
        );
        let additive_trooper_parts: Vec<&RenderInstance> = snap_cloaked
            .additive
            .iter()
            .filter(|i| {
                matches!(
                    i.mesh,
                    MeshId::TrooperBody
                        | MeshId::TrooperHead
                        | MeshId::TrooperLimb
                        | MeshId::TrooperRifle
                )
            })
            .collect();
        assert_eq!(
            additive_trooper_parts.len(),
            7,
            "cloaked Infiltrator must emit body+head+4 limbs+rifle into additive pass"
        );
        for inst in &additive_trooper_parts {
            assert!(
                !inst.cast_shadow,
                "cloaked parts must set cast_shadow=false"
            );
            assert!(
                (0.13..=0.23).contains(&inst.color[3]),
                "cloaked shimmer alpha must be ~0.14..0.22, got {}",
                inst.color[3]
            );
        }

        // 2. AI infantry & Hover Tank ignore cloaked player at > 8m, but reveal at <= 8m
        let foe_idx = 15usize;
        let far_pos = Vec3::new(
            base.x,
            sim.world.ground_support_y(base.x, base.z - 22.0),
            base.z - 22.0,
        );
        {
            let e = &mut sim.world.troopers[foe_idx];
            e.alive = true;
            e.faction = Faction::Dominion;
            e.apply_class(InfantryClass::Trooper);
            e.position = far_pos;
            e.yaw = PI;
            e.fire_cooldown = 0.0;
            e.burst_pause = 0.0;
        }
        let tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|k| k.faction == Faction::Dominion && k.pilot == PilotKind::Ai)
            .expect("AI Dominion tank");
        {
            let k = &mut sim.world.hover_tanks[tank_idx];
            k.alive = true;
            k.position = Vec3::new(base.x + 28.0, gy + 1.45, base.z - 12.0);
            k.fire_cooldown = 0.0;
        }
        sim.world.projectiles.clear();
        let idle = InputState::default();
        for _ in 0..10 {
            sim.world.player_mut().cloak_timer = 5.0;
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.projectiles.is_empty(),
            "enemy AI infantry & tank must ignore cloaked player at > 8m, fired {:?}",
            sim.world.projectiles.len()
        );

        // Cloaked enemy trooper > 8m is omitted from player IFF and radar blips
        sim.world.troopers[foe_idx].cloak_timer = 5.0;
        let snap_hidden_foe = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            !snap_hidden_foe
                .hud
                .radar_blips
                .iter()
                .any(|b| b.kind == RadarBlipKind::Infantry && b.faction == Faction::Dominion),
            "cloaked enemy beyond 8m must be omitted from radar"
        );
        assert!(
            !snap_hidden_foe
                .hud
                .iff_markers
                .iter()
                .any(|m| m.faction == Faction::Dominion && !m.is_vehicle),
            "cloaked enemy beyond 8m must be omitted from IFF"
        );
        sim.world.troopers[foe_idx].cloak_timer = 0.0;

        // Move enemy infantry within <= 8m (5.5m) on a clear LOS radial -> detects and fires at cloaked player!
        let player_eye = Vec3::new(base.x, gy + 1.4, base.z);
        let (close_pos, foe_yaw) = (0..16)
            .find_map(|k| {
                let a = (k as f32) * (TAU / 16.0);
                let cx = base.x + a.sin() * 5.5;
                let cz = base.z + a.cos() * 5.5;
                let cy = sim.world.ground_support_y(cx, cz);
                let cand = Vec3::new(cx, cy, cz);
                let eye = Vec3::new(cx, cy + 1.4, cz);
                if !crate::physics::overlaps_any_solid_capsule(
                    &sim.world, cand, 1.85, 0.6, None, None,
                ) && sim.world.has_line_of_sight(eye, player_eye)
                {
                    let to_player = (Vec3::new(base.x, gy, base.z) - cand).normalize_or_zero();
                    Some((cand, (-to_player.x).atan2(-to_player.z)))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| {
                (
                    Vec3::new(
                        base.x,
                        sim.world.ground_support_y(base.x, base.z - 5.5),
                        base.z - 5.5,
                    ),
                    PI,
                )
            });
        sim.world.troopers[foe_idx].position = close_pos;
        sim.world.troopers[foe_idx].yaw = foe_yaw;
        sim.world.troopers[foe_idx].fire_cooldown = 0.0;
        sim.world.hover_tanks[tank_idx].alive = false;
        let mut detected_shot = false;
        for _ in 0..20 {
            sim.world.player_mut().cloak_timer = 5.0;
            sim.step(1.0 / 60.0, &idle);
            if !sim.world.projectiles.is_empty() {
                detected_shot = true;
                break;
            }
        }
        assert!(
            detected_shot,
            "enemy AI must reveal and fire on cloaked Infiltrator at dist <= 8m"
        );

        // 3. Firing while cloaked breaks cloak & grants 1.35x ambush multiplier on opening shot
        sim.world.troopers[foe_idx].alive = false;
        sim.world.projectiles.clear();
        sim.world.player_mut().cloak_timer = 4.0;
        sim.world.player_mut().fire_cooldown = 0.0;
        let mut fire_in = InputState::default();
        fire_in.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &fire_in);
        assert_eq!(
            sim.world.player().cloak_timer,
            0.0,
            "firing must immediately break Optical Camo"
        );
        let ambush_dmg = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.is_suppressed())
            .expect("expected Suppressed SMG shot")
            .damage;
        assert!(
            (ambush_dmg - 21.0 * 1.35).abs() < 1e-3,
            "opening ambush shot must deal 1.35x (28.35), got {ambush_dmg}"
        );

        // Follow-up uncloaked shot deals normal 21.0 dmg
        sim.world.projectiles.clear();
        sim.world.player_mut().fire_cooldown = 0.0;
        sim.step(1.0 / 60.0, &fire_in);
        let normal_dmg = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.is_suppressed())
            .expect("expected follow-up Suppressed SMG shot")
            .damage;
        assert!((normal_dmg - 21.0).abs() < 1e-3);

        // 4. Taking damage breaks cloak immediately
        sim.world.player_mut().cloak_timer = 4.0;
        sim.world.player_mut().spawn_invuln_timer = 0.0;
        sim.world.player_mut().take_damage(5.0);
        assert_eq!(sim.world.player().cloak_timer, 0.0);

        // 5. Saboteur passive: 1.5x hijack range on parked enemy ship (28m) & tank (18m),
        //    and boarding breaks cloak
        let enemy_ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.pilot == PilotKind::Parked && s.faction == Faction::Dominion)
            .expect("parked enemy ship");
        let ship_pos = sim.world.starfighters[enemy_ship_idx].position;
        let p_pos_28m = ship_pos + Vec3::new(28.0, 0.0, 0.0);
        sim.world.player_mut().class = InfantryClass::Trooper;
        assert!(
            sim.world
                .find_boarding_candidate(p_pos_28m, -Vec3::X, Faction::Vanguard)
                .is_none(),
            "Trooper must NOT hijack parked enemy ship at 28m (> 22m)"
        );
        sim.world.player_mut().class = InfantryClass::Infiltrator;
        let cand_ship = sim
            .world
            .find_boarding_candidate(p_pos_28m, -Vec3::X, Faction::Vanguard)
            .expect("Infiltrator must hijack parked enemy ship at 28m (<= 33m)");
        assert_eq!(cand_ship.kind, BoardingKind::HijackEnemy);

        let enemy_tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|k| k.pilot == PilotKind::Parked && k.faction == Faction::Dominion)
            .expect("parked enemy tank");
        sim.world.hover_tanks[enemy_tank_idx].alive = true;
        let tank_pos = sim.world.hover_tanks[enemy_tank_idx].position;
        let p_pos_18m = tank_pos + Vec3::new(18.0, 0.0, 0.0);
        sim.world.player_mut().class = InfantryClass::Trooper;
        assert!(
            sim.world
                .find_tank_boarding_candidate(p_pos_18m, Faction::Vanguard)
                .is_none(),
            "Trooper must NOT hijack parked enemy tank at 18m (> 14m)"
        );
        sim.world.player_mut().class = InfantryClass::Infiltrator;
        let cand_tank = sim
            .world
            .find_tank_boarding_candidate(p_pos_18m, Faction::Vanguard)
            .expect("Infiltrator must hijack parked enemy tank at 18m (<= 21m)");
        assert_eq!(cand_tank.kind, BoardingKind::HijackEnemy);

        // Boarding breaks cloak immediately
        sim.world.player_mut().cloak_timer = 5.0;
        let mut sfx = Vec::new();
        assert!(try_board_hover_tank(&mut sim.world, cand_tank, &mut sfx));
        assert_eq!(
            sim.world.player().cloak_timer,
            0.0,
            "boarding a vehicle must immediately end Optical Camo"
        );

        // 6. Saboteur passive: +35% weapon damage vs Hover Tanks & Capital Cruiser Subsystems
        let sb = Projectile {
            position: Vec3::ZERO,
            origin: Vec3::ZERO,
            velocity: Vec3::new(0.0, 0.0, -290.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::SuppressedBolt,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 21.0,
            splash_radius: 0.0,
            ttl: 1.5,
            max_ttl: 1.5,
            scale: Vec3::ONE,
            color: [0.54, 0.74, 1.0, 1.0],
            homing_target: None,
        };
        assert!((sb.headshot_multiplier() - 1.5).abs() < 1e-5);
        assert!((sb.armor_multiplier_tank() - 1.35).abs() < 1e-5);
        assert!((sb.subsystem_multiplier() - 1.35).abs() < 1e-5);
    }

    #[test]
    fn ai_symmetric_mid_match_escalation_fields_capped_bonus_classes() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;

        // Initial AI roster uses strictly the 4 base classes
        let initial_bonus = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .filter(|t| matches!(t.class, InfantryClass::Jet | InfantryClass::Infiltrator))
            .count();
        assert_eq!(
            initial_bonus, 0,
            "initial AI roster must contain only the 4 base classes"
        );

        // Drop both sides below 115 tickets and cycle AI respawns -> each side fields 1..=2 bonus units
        // (Vanguard: Jet + Aegis Warden, Dominion: Jet + Shadow Infiltrator).
        sim.vanguard_tickets = 100;
        sim.dominion_tickets = 100;
        let idle = InputState::default();
        for _ in 0..6 {
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 0.0;
            }
            sim.step(1.0 / 60.0, &idle);
        }
        let van_bonus = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .filter(|t| {
                t.faction == Faction::Vanguard
                    && matches!(t.class, InfantryClass::Jet | InfantryClass::Aegis)
            })
            .count();
        let dom_bonus = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .filter(|t| {
                t.faction == Faction::Dominion
                    && matches!(t.class, InfantryClass::Jet | InfantryClass::Infiltrator)
            })
            .count();
        assert!(
            (1..=crate::world::MAX_BONUS_AI_PER_SIDE).contains(&van_bonus)
                && (1..=crate::world::MAX_BONUS_AI_PER_SIDE).contains(&dom_bonus),
            "escalated AI must field 1..={} bonus classes per side, got van={van_bonus} dom={dom_bonus}",
            crate::world::MAX_BONUS_AI_PER_SIDE
        );
    }

    #[test]
    fn cruiser_internal_core_damage_bypasses_shields_honors_multipliers_and_scores() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        // Disable other AI interference for deterministic combat verification
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        sim.world.projectiles.clear();

        let ship = sim.world.capital_ships[1].clone();
        assert!(
            (sim.world.capital_ships[1].shield - sim.world.capital_ships[1].max_shield).abs() < 1.0,
            "enemy cruiser starts at 100% external shield"
        );

        // 1. Place player on foot inside IDS SOVEREIGN hangar -> one-shot boarding alert fires!
        {
            let p = sim.world.player_mut();
            p.position = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, 10.0));
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.on_cruiser_hangar = Some(1);
        }
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(
            sim.control_alert_text, "BOARDED IDS SOVEREIGN // SABOTAGE CORES",
            "boarding enemy cruiser must trigger one-shot sabotage CombatAlert"
        );

        // 2. Fire Trooper blaster inside Port Chamber at Internal Shield Core while external shield == 100%
        let shield_core = ship.internal_subsystem_world_pos_idx(0);
        let from_inside = ship.local_to_world(Vec3::new(-16.0, -12.0, -55.0));
        let dir_to_core = (shield_core - from_inside).normalize_or_zero();
        let hp_before = sim.world.capital_ships[1].subsystems[0].health;
        let shield_before = sim.world.capital_ships[1].shield;
        let score_before = sim.player_score;
        sim.world.projectiles.push(Projectile {
            position: from_inside,
            origin: from_inside,
            velocity: dir_to_core * 265.0,
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 40.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::splat(0.5),
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        let (cues1, _) = sim.step(1.0 / 60.0, &idle);
        let hp_after_blaster = sim.world.capital_ships[1].subsystems[0].health;
        assert!(
            (sim.world.capital_ships[1].shield - shield_before).abs() < 0.01,
            "internal core hit must 100% bypass external cruiser shields!"
        );
        assert!(
            (hp_before - hp_after_blaster - 40.0).abs() < 0.5,
            "internal core must take full 40 dmg directly (before={hp_before}, after={hp_after_blaster})"
        );
        assert_eq!(sim.player_score, score_before + 25);
        assert!(
            cues1.iter().any(|c| c.event == SoundEvent::HitConfirm),
            "internal core hit must emit rising HitConfirm cue"
        );

        // 3. Shot from outside dividing wall (z = -32 -> Shield Core at z = -55) is blocked by bulkhead!
        let behind_wall = ship.local_to_world(Vec3::new(-23.0, -12.0, -35.0));
        let dir_wall = (shield_core - behind_wall).normalize_or_zero();
        sim.world.projectiles.push(Projectile {
            position: behind_wall,
            origin: behind_wall,
            velocity: dir_wall * 180.0,
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 100.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::splat(0.5),
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        for _ in 0..8 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            (sim.world.capital_ships[1].subsystems[0].health - hp_after_blaster).abs() < 0.1,
            "solid cruiser interior bulkheads must block shots through walls!"
        );

        // 4. Infiltrator Saboteur (+35% vs subsystems) applies cleanly on internal cores
        sim.world
            .player_mut()
            .apply_class(InfantryClass::Infiltrator);
        sim.world.projectiles.push(Projectile {
            position: from_inside,
            origin: from_inside,
            velocity: dir_to_core * 290.0,
            faction: Faction::Vanguard,
            kind: ProjectileKind::SuppressedBolt,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 100.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::splat(0.5),
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let hp_after_inf = sim.world.capital_ships[1].subsystems[0].health;
        assert!(
            (hp_after_blaster - hp_after_inf - 135.0).abs() < 0.5,
            "Infiltrator Saboteur must deal 1.35x (135 dmg) to internal core, dealt {}",
            hp_after_blaster - hp_after_inf
        );

        // 5. Jet EMP Micro-Rocket (1.5x vs shields/subsystems) applies cleanly on internal cores
        sim.world.player_mut().apply_class(InfantryClass::Jet);
        sim.world.projectiles.push(Projectile {
            position: from_inside,
            origin: from_inside,
            velocity: dir_to_core * 235.0,
            faction: Faction::Vanguard,
            kind: ProjectileKind::EmpRocket,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 100.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::splat(0.5),
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let hp_after_emp = sim.world.capital_ships[1].subsystems[0].health;
        assert!(
            (hp_after_inf - hp_after_emp - 150.0).abs() < 0.5,
            "EMP Micro-Rocket must deal 1.5x (150 dmg) to internal core, dealt {}",
            hp_after_inf - hp_after_emp
        );

        // 6. Destroy Shield Generator Core from inside -> drops external shield to 0, awards +250 & 1.75x pitch!
        sim.world.capital_ships[1].subsystems[0].health = 30.0;
        let score_pre_kill = sim.player_score;
        sim.world.projectiles.push(Projectile {
            position: from_inside,
            origin: from_inside,
            velocity: dir_to_core * 265.0,
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 50.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::splat(0.5),
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        let (cues_kill, _) = sim.step(1.0 / 60.0, &idle);
        assert!(sim.world.capital_ships[1].subsystems[0].destroyed);
        assert_eq!(sim.world.capital_ships[1].shield, 0.0);
        assert_eq!(sim.player_subsystems_destroyed, 1);
        assert_eq!(sim.player_score, score_pre_kill + 250);
        assert!(
            cues_kill
                .iter()
                .any(|c| c.event == SoundEvent::HitConfirm && (c.pitch_mul - 1.75).abs() < 1e-4),
            "destroying internal core must emit 1.75x finishing HitConfirm pitch: {cues_kill:?}"
        );
    }

    #[test]
    fn engineer_repair_burst_restores_and_revives_friendly_cruiser_cores() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.selected_class = InfantryClass::Engineer;
        sim.world.player_mut().apply_class(InfantryClass::Engineer);

        let ship = sim.world.capital_ships[0].clone();
        // Damage VCS RESOLUTE Shield Core to 300 HP
        sim.world.capital_ships[0].subsystems[0].health = 300.0;
        {
            let p = sim.world.player_mut();
            p.position = ship.local_to_world(Vec3::new(-16.0, ship.hangar_deck_local_y, -55.0));
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.on_cruiser_hangar = Some(0);
            p.secondary_cooldown = 0.0;
            p.ammo = 4;
        }
        let mut repair_in = InputState::default();
        repair_in.keys_pressed[Key::Q as usize] = true;
        let score_before = sim.player_score;
        sim.step(1.0 / 60.0, &repair_in);
        assert!(
            (sim.world.capital_ships[0].subsystems[0].health - 520.0).abs() < 0.5,
            "Engineer Repair Burst must restore +220 HP to damaged friendly core (got {})",
            sim.world.capital_ships[0].subsystems[0].health
        );
        assert_eq!(sim.player_score, score_before + 50);
        assert!(
            sim.score_popups.iter().any(|p| p.text == "CORE REPAIRED"),
            "Engineer core repair must emit CORE REPAIRED popup"
        );

        // Destroy Bridge Core and revive it to 35% max HP via Engineer Repair Burst!
        let max_bridge = sim.world.capital_ships[0].subsystems[1].max_health;
        sim.world.capital_ships[0].subsystems[1].destroyed = true;
        sim.world.capital_ships[0].subsystems[1].health = 0.0;
        {
            let p = sim.world.player_mut();
            p.position = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -92.0));
            p.velocity = Vec3::ZERO;
            p.on_cruiser_hangar = Some(0);
            p.secondary_cooldown = 0.0;
        }
        sim.step(1.0 / 60.0, &repair_in);
        assert!(
            !sim.world.capital_ships[0].subsystems[1].destroyed,
            "Engineer Repair Burst must revive destroyed friendly core"
        );
        assert!(
            (sim.world.capital_ships[0].subsystems[1].health - max_bridge * 0.35).abs() < 0.5,
            "revived core must restore to 35% max HP"
        );
    }

    #[test]
    fn cruiser_marine_defenders_patrol_engage_respect_optical_camo_and_respawn() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;

        let van_marines = sim
            .world
            .troopers
            .iter()
            .filter(|t| t.cruiser_home == Some(0) && t.faction == Faction::Vanguard)
            .count();
        let dom_marines = sim
            .world
            .troopers
            .iter()
            .filter(|t| t.cruiser_home == Some(1) && t.faction == Faction::Dominion)
            .count();
        let exp_marines =
            crate::world::roster_for_size(sim.world.map.map_size, sim.world.arch.is_indoor_base)
                .cruiser_marines_per_ship;
        assert_eq!(
            van_marines, exp_marines,
            "VCS RESOLUTE must spawn {exp_marines} Marine Defenders"
        );
        assert_eq!(
            dom_marines, exp_marines,
            "IDS SOVEREIGN must spawn {exp_marines} Marine Defenders"
        );

        // Isolate the Fore Corridor Dominion Marine Defender on IDS SOVEREIGN
        let marine_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| t.cruiser_home == Some(1) && t.target_cp == 1)
            .expect("Dominion Fore Corridor Marine Defender");
        let ship = sim.world.capital_ships[1].clone();
        let marine_pos = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -55.0));
        {
            let m = &mut sim.world.troopers[marine_idx];
            m.position = marine_pos;
            m.velocity = Vec3::ZERO;
            m.fire_cooldown = 0.0;
            m.on_cruiser_hangar = Some(1);
        }

        // 1. Cloaked Infiltrator at 16m (> 8m detect range) inside Fore Corridor -> Marine holds fire!
        let far_pos = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -39.0));
        {
            let p = sim.world.player_mut();
            p.apply_class(InfantryClass::Infiltrator);
            p.position = far_pos;
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.on_cruiser_hangar = Some(1);
            p.cloak_timer = 6.0;
        }
        sim.world.projectiles.clear();
        let idle = InputState::default();
        let is_marine_bolt = |pr: &Projectile| {
            pr.faction == Faction::Dominion
                && matches!(
                    pr.kind,
                    ProjectileKind::InfantryBlaster | ProjectileKind::HeavyBolt
                )
                && ship.is_in_interior(pr.position)
        };
        let mut fired_cloaked = false;
        for _ in 0..10 {
            sim.step(1.0 / 60.0, &idle);
            fired_cloaked |= sim.world.projectiles.iter().any(is_marine_bolt);
        }
        assert!(
            !fired_cloaked,
            "Marine Defenders must respect Infiltrator Optical Camo at > 8m!"
        );

        // 2. Uncloak player at 16m in clear corridor LOS -> Marine Defender engages and fires!
        sim.world.player_mut().cloak_timer = 0.0;
        sim.world.troopers[marine_idx].position = marine_pos;
        sim.world.troopers[marine_idx].fire_cooldown = 0.0;
        sim.world.projectiles.clear();
        let mut fired_visible = false;
        for _ in 0..8 {
            sim.step(1.0 / 60.0, &idle);
            fired_visible |= sim.world.projectiles.iter().any(is_marine_bolt);
        }
        assert!(
            fired_visible,
            "Marine Defender must fire on visible enemy boarder in corridor!"
        );

        // 3. Cloaked Infiltrator closing to 5.5m (<= 8m) is detected and engaged!
        let close_pos = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -49.5));
        sim.world.troopers[marine_idx].position = marine_pos;
        sim.world.troopers[marine_idx].fire_cooldown = 0.0;
        {
            let p = sim.world.player_mut();
            p.position = close_pos;
            p.cloak_timer = 6.0;
            p.on_cruiser_hangar = Some(1);
        }
        sim.world.projectiles.clear();
        let mut fired_close = false;
        for _ in 0..6 {
            sim.step(1.0 / 60.0, &idle);
            fired_close |= sim.world.projectiles.iter().any(is_marine_bolt);
        }
        assert!(
            fired_close,
            "Marine Defender must detect cloaked intruder at <= 8m!"
        );

        // 4. Eliminated Marine respawns back on IDS SOVEREIGN deck while ship hull > 0
        {
            let m = &mut sim.world.troopers[marine_idx];
            m.alive = false;
            m.respawn_timer = 0.01;
        }
        sim.step(1.0 / 60.0, &idle);
        let m = &sim.world.troopers[marine_idx];
        assert!(m.alive && m.on_cruiser_hangar == Some(1));
        assert!(ship.is_in_interior(m.position));
    }

    #[test]
    fn cruiser_interior_rendering_distance_gating_budget_and_hud_waypoints() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;

        // 1. On ground (> 3000m from cruisers) and in orbit outside 320m: interior instances are gated off
        let tel = TelemetrySnapshot::default();
        let snap_ground = sim.build_snapshot(&tel, 16.0 / 9.0);
        let ship = sim.world.capital_ships[1].clone();
        let near_ship = |snap: &crate::types::SceneSnapshot| -> usize {
            snap.opaque
                .iter()
                .chain(snap.additive.iter())
                .filter(|inst| {
                    inst.model.w_axis.truncate().distance_squared(ship.position) < 160.0 * 160.0
                })
                .count()
        };
        let ground_near_ship = near_ship(&snap_ground);

        // 2. On foot inside IDS SOVEREIGN Fore Corridor looking toward Bridge Core
        {
            let p = sim.world.player_mut();
            p.position = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -52.0));
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.on_cruiser_hangar = Some(1);
            let to_bridge =
                (ship.internal_subsystem_world_pos_idx(1) - p.eye_pos()).normalize_or_zero();
            p.yaw = (-to_bridge.x).atan2(-to_bridge.z);
            p.pitch = 0.0;
        }
        sim.cam_rig = CameraRig::default();
        let snap_inside = sim.build_snapshot(&tel, 16.0 / 9.0);
        let inside_total = snap_inside.opaque.len() + snap_inside.additive.len();
        let inside_near_ship = near_ship(&snap_inside);
        assert!(
            inside_near_ship > ground_near_ship + 40 && inside_total < 1850,
            "interior instances must emit when boarded & stay well within GPU budget (ground_near={ground_near_ship}, inside_near={inside_near_ship}, inside_total={inside_total})"
        );
        // Verify HUD subsystem waypoints anchor to internal cores!
        for (si, sub_hud) in snap_inside
            .hud
            .dominion_cruiser
            .subsystems
            .iter()
            .enumerate()
        {
            let expected = ship.internal_subsystem_world_pos_idx(si);
            assert!(
                sub_hud.world_pos.distance(expected) < 0.01,
                "in-ship HUD subsystem {si} must anchor to internal core pos"
            );
            assert!(
                sub_hud
                    .kind
                    .core_label()
                    .bytes()
                    .all(|b| (32..=95).contains(&b)),
                "core HUD label must be pure uppercase ASCII"
            );
        }
        // Verify HUD builds cleanly at both 1280x720 and 1920x1080
        let mut quads = Vec::new();
        for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
            crate::render::hud::build_hud_quads(
                &snap_inside.hud,
                snap_inside.camera_eye,
                w,
                h,
                sim.time,
                &mut quads,
            );
            assert!(
                !quads.is_empty(),
                "in-ship HUD must emit quads cleanly at {w}x{h}"
            );
        }
    }

    #[test]
    fn unified_density_and_map_size_title_keys_d_s_l_m_cycle_live_and_update_hud_and_caps() {
        use crate::terrain_math::{BuildingDensity, MapSize};

        let mut sim = Simulation::new(42);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.building_density, BuildingDensity::Mixed);
        assert_eq!(sim.world.map.map_size, MapSize::Medium);

        let tel = TelemetrySnapshot::default();
        let snap0 = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap0.hud.density_label, "MIXED");
        assert_eq!(snap0.hud.map_size_label, "MEDIUM");

        // Pressing [D] on Title screen cycles Mixed -> Indoor -> Outdoor -> Mixed live!
        let expected_cycle = [
            BuildingDensity::Indoor,
            BuildingDensity::Outdoor,
            BuildingDensity::Mixed,
        ];
        let mut prev_rev = sim.map_generation_rev;
        for expected in expected_cycle {
            let mut input = InputState::default();
            input.set_key(Key::D, true);
            sim.step(1.0 / 60.0, &input);

            assert_eq!(sim.game_phase, GamePhase::Title);
            assert_eq!(sim.world.map.building_density, expected);
            assert_eq!(sim.world.arch.is_indoor_base, expected.is_indoor());
            assert!(
                sim.map_generation_rev > prev_rev,
                "Title [D] must bump map_generation_rev for {expected:?}"
            );
            prev_rev = sim.map_generation_rev;

            let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
            assert_eq!(snap.hud.density_label, expected.label());
            assert_eq!(snap.hud.is_indoor_base, expected.is_indoor());

            // Render snapshot stays cleanly within Metal instance caps and has zero NaN
            assert!(
                snap.opaque.len() <= 3500,
                "{expected:?} opaque instance count {} too high",
                snap.opaque.len()
            );
            assert!(
                snap.opaque.iter().all(|inst| inst.model.is_finite()),
                "{expected:?} snapshot emitted non-finite matrix"
            );

            // HUD builds cleanly on Title screen across all 3 unified modes
            let mut quads = Vec::new();
            crate::render::hud::build_hud_quads(
                &snap.hud,
                snap.camera_eye,
                1280.0,
                720.0,
                snap.time,
                &mut quads,
            );
            assert!(!quads.is_empty());

            // Player, all AI troopers, and all Hover Tanks spawn clear of architectural walls!
            for (idx, t) in sim.world.troopers.iter().enumerate() {
                assert!(
                    !sim.world.arch.overlaps_solid(t.position, 0.55, 1.8),
                    "{expected:?} trooper {idx} spawned inside architectural wall at {:?}",
                    t.position
                );
            }
            for (idx, tank) in sim.world.hover_tanks.iter().enumerate() {
                let ground = Vec3::new(
                    tank.position.x,
                    sim.world.ground_support_y(tank.position.x, tank.position.z),
                    tank.position.z,
                );
                assert!(
                    !sim.world.arch.overlaps_solid(ground, 3.6, 3.2),
                    "{expected:?} hover tank {idx} spawned inside architectural wall at {:?}",
                    tank.position
                );
            }
        }

        // Pressing [S] on Title screen cycles Medium -> Large -> Small -> Medium live!
        for expected_sz in [MapSize::Large, MapSize::Small, MapSize::Medium] {
            let mut input = InputState::default();
            input.set_key(Key::S, true);
            sim.step(1.0 / 60.0, &input);
            assert_eq!(sim.world.map.map_size, expected_sz);
            let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
            assert_eq!(snap.hud.map_size_label, expected_sz.label());
        }

        // Pressing [L] while in Mixed cleanly enters Indoor mode, and pressing [L] again cycles layout!
        assert!(!sim.world.map.is_indoor());
        let mut press_l = InputState::default();
        press_l.set_key(Key::L, true);
        sim.step(1.0 / 60.0, &press_l);
        assert!(sim.world.map.is_indoor());
        let layout0 = sim.world.map.indoor_layout;
        let mut press_l2 = InputState::default();
        press_l2.set_key(Key::L, true);
        sim.step(1.0 / 60.0, &press_l2);
        assert!(sim.world.map.is_indoor());
        assert_eq!(sim.world.map.indoor_layout, layout0.next());

        // Pressing [M] while in Indoor mode exits cleanly into Mixed outdoor terrain!
        let mut press_m = InputState::default();
        press_m.set_key(Key::M, true);
        sim.step(1.0 / 60.0, &press_m);
        assert_eq!(sim.world.map.building_density, BuildingDensity::Mixed);
        assert!(!sim.world.arch.is_indoor_base);
    }

    #[test]
    fn indoor_base_title_cycling_reroll_and_biome_retheme() {
        use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype};

        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                archetype: Some(MapArchetype::CanyonCitadel),
                building_density: Some(BuildingDensity::Mixed),
                ..MapOverrides::default()
            },
        );
        assert_eq!(sim.game_phase, GamePhase::Title);

        // Press [D] to switch Mixed -> Indoor live!
        let mut inp = InputState::default();
        inp.set_key(Key::D, true);
        sim.step(1.0 / 60.0, &inp);
        inp.begin_frame();
        inp.set_key(Key::D, false);
        assert!(sim.world.map.is_indoor());
        assert!(sim.world.arch.is_indoor_base);

        // Title camera sits inside the generated hero chamber
        let tel = TelemetrySnapshot::default();
        let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap.hud.archetype_label, "INDOOR BASE");
        assert_eq!(snap.hud.density_label, "INDOOR");
        assert!(
            sim.world.arch.is_indoors(snap.camera_eye),
            "IndoorBase Title camera must be inside hero chamber, got {:?}",
            snap.camera_eye
        );

        // [N] live-generates a brand-new seeded procedural indoor base floorplan while staying Indoor
        let prev_seed = sim.world.seed;
        inp.begin_frame();
        inp.set_key(Key::N, true);
        sim.step(1.0 / 60.0, &inp);
        assert_ne!(sim.world.seed, prev_seed);
        assert!(sim.world.map.is_indoor());
        assert!(sim.world.arch.is_indoor_base);

        // [B] live-rethemes across all 5 facility interior palettes while staying in Indoor mode
        let mut seen = [false; 5];
        for _ in 0..BiomeId::ALL.len() {
            seen[sim.world.map.biome as usize] = true;
            inp.begin_frame();
            inp.set_key(Key::N, false);
            inp.set_key(Key::B, true);
            sim.step(1.0 / 60.0, &inp);
            inp.begin_frame();
            inp.set_key(Key::B, false);
            assert!(sim.world.map.is_indoor());
        }
        assert!(
            seen.iter().all(|&v| v),
            "[B] must cycle all 5 biomes in Indoor mode"
        );
    }

    #[test]
    fn indoor_base_timed_blast_doors_timing_physics_ballistics_and_anti_crush() {
        use crate::terrain_math::BuildingDensity;
        use crate::world::BlastDoorState;

        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Playing;
        assert!(
            !sim.world.arch.blast_doors.is_empty(),
            "IndoorBase must contain motorized BlastDoors"
        );

        // Move all AI troopers far away from door 0 so we test door 0 cleanly in isolation
        let door0 = sim.world.arch.blast_doors[0];
        let normal = if door0.axis_x { Vec3::Z } else { Vec3::X };
        let side_a = door0.center - normal * 2.4 + Vec3::new(0.0, 0.12, 0.0);
        let side_b = door0.center + normal * 2.4 + Vec3::new(0.0, 0.12, 0.0);
        let far_pos = door0.center + Vec3::new(0.0, 0.12, 0.0) - normal * 22.0;

        for t in sim.world.troopers.iter_mut() {
            t.position = far_pos;
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        sim.world.arch.blast_doors[0].open_frac = 0.0;
        sim.world.arch.blast_doors[0].state = BlastDoorState::Closed;

        // 1. While Closed: blocks movement, blocks LOS, and blocks blaster projectiles!
        assert_eq!(sim.world.arch.blast_doors[0].state, BlastDoorState::Closed);
        assert!(sim.world.arch.overlaps_solid(
            door0.center + Vec3::new(0.0, 0.12, 0.0),
            0.65,
            1.85
        ));
        assert!(
            !sim.world.has_line_of_sight(
                side_a + Vec3::new(0.0, 1.5, 0.0),
                side_b + Vec3::new(0.0, 1.5, 0.0)
            ),
            "closed BlastDoor must block line of sight"
        );
        assert!(
            sim.world
                .raycast_solid_hit(
                    side_a + Vec3::new(0.0, 1.5, 0.0),
                    side_b + Vec3::new(0.0, 1.5, 0.0)
                )
                .is_some(),
            "closed BlastDoor must block blaster shots & grenades"
        );

        // 2. Trigger opening by bringing player within trigger radius (~4m) -> NOT instant!
        sim.world.player_mut().alive = true;
        sim.world.player_mut().position = door0.center - normal * 4.0 + Vec3::new(0.0, 0.12, 0.0);
        let idle = InputState::default();
        for _ in 0..24 {
            // 0.40 s (< 1.1 s): visibly opening, still < 0.72 so still solid!
            sim.step(1.0 / 60.0, &idle);
        }
        let mid_door = sim.world.arch.blast_doors[0];
        assert_eq!(mid_door.state, BlastDoorState::Opening);
        assert!(
            mid_door.open_frac > 0.25 && mid_door.open_frac < 0.65,
            "BlastDoor must open smoothly over ~1.1s (not instant!), got {}",
            mid_door.open_frac
        );
        assert!(
            !mid_door.is_passable()
                && sim
                    .world
                    .raycast_solid_hit(
                        side_a + Vec3::new(0.0, 1.5, 0.0),
                        side_b + Vec3::new(0.0, 1.5, 0.0)
                    )
                    .is_some(),
            "partially open BlastDoor (<0.72) must still block shots"
        );

        // 3. After another 0.85 s (total 1.25 s > 1.1 s): fully Open -> clear passage & LOS!
        for _ in 0..52 {
            sim.step(1.0 / 60.0, &idle);
        }
        let open_door = sim.world.arch.blast_doors[0];
        assert_eq!(open_door.state, BlastDoorState::Open);
        assert!(open_door.is_passable());
        assert!(
            !sim.world
                .arch
                .overlaps_solid(door0.center + Vec3::new(0.0, 0.12, 0.0), 0.65, 1.85),
            "open BlastDoor must allow unobstructed infantry passage"
        );
        assert!(
            sim.world.has_line_of_sight(
                side_a + Vec3::new(0.0, 1.5, 0.0),
                side_b + Vec3::new(0.0, 1.5, 0.0)
            ),
            "open BlastDoor must allow clear LOS & fire"
        );

        // 4. Move away -> after hold timer (~3.5s) transitions to Closing; re-entering reverses!
        sim.world.player_mut().position = far_pos;
        for _ in 0..240 {
            // 4.0 s -> past 3.5 s hold timer, into Closing
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(
            sim.world.arch.blast_doors[0].state,
            BlastDoorState::Closing,
            "unattended open BlastDoor must begin closing after hold timer"
        );
        // Re-enter doorway threshold while Closing -> anti-crush reverses immediately to Opening!
        sim.world.player_mut().position = door0.center + Vec3::new(0.0, 0.12, 0.0);
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(
            sim.world.arch.blast_doors[0].state,
            BlastDoorState::Opening,
            "trooper entering closing BlastDoor must immediately reverse it to Opening"
        );
    }

    #[test]
    fn indoor_base_hangar_starfighter_launch_land_magcon_and_hull_solidity() {
        use crate::terrain_math::BuildingDensity;

        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Playing;

        let bay = sim.world.arch.hangar_bays[0].expect("Vanguard Launch Hangar Bay");
        let ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.home_indoor_bay == Some(0))
            .expect("parked Starfighter inside Vanguard Hangar Bay");

        // 1. Infantry on foot CANNOT walk out through the glowing Mag-Con Launch Bay Mouth!
        let p_mouth = Vec3::new(
            bay.mouth_center.x,
            bay.min.y + 0.12,
            bay.mouth_center.z + 2.0,
        );
        let mv_foot = crate::physics::move_and_slide_infantry(
            &sim.world,
            p_mouth,
            Vec3::new(0.0, 0.0, -14.0),
            0.5,
            0.65,
            1.85,
            true,
            1150.0,
        );
        assert!(
            mv_foot.position.z >= bay.mouth_center.z,
            "Mag-Con HangarShield must keep infantry on foot inside the hangar (z={})",
            mv_foot.position.z
        );

        // 2. Exterior roof & outer wall of the indoor base are solid against flying Starfighters!
        let roof_probe = Vec3::new(
            bay.mouth_center.x,
            bay.max.y + 1.5,
            (bay.min.z + bay.max.z) * 0.5,
        );
        assert!(
            crate::physics::world_colliders::arch_sphere_deepest_contact(
                &sim.world, roof_probe, 3.8, true,
            )
            .is_some(),
            "exterior base roof must collide solidly with flying Starfighters"
        );

        // 3. Board the parked Starfighter with [E] and launch straight out (W + Shift) with ZERO hits!
        sim.world.player_mut().position = bay.ship_spawn + Vec3::new(-4.5, -2.2, 0.0);
        let mut press_e = InputState::default();
        press_e.set_key(Key::E, true);
        sim.step(1.0 / 60.0, &press_e);
        assert_eq!(
            sim.world.player().in_ship_id,
            Some(sim.world.starfighters[ship_idx].id),
            "player must board parked Starfighter inside Indoor Base Hangar Bay"
        );
        let max_hp = sim.world.starfighters[ship_idx].max_health;
        let max_sh = sim.world.starfighters[ship_idx].max_shield;

        let mut launch = InputState::default();
        launch.set_key(Key::W, true);
        launch.set_key(Key::Shift, true);
        for _ in 0..90 {
            sim.step(1.0 / 60.0, &launch);
        }
        let launched = &sim.world.starfighters[ship_idx];
        assert!(
            launched.position.z < bay.mouth_center.z - 80.0,
            "Starfighter must exit straight out Launch Bay Mouth into open sky, got z={}",
            launched.position.z
        );
        assert!(
            (launched.health - max_hp).abs() < 1e-3 && (launched.shield - max_sh).abs() < 1e-3,
            "clean Hangar Bay launch must suffer ZERO wall/roof collision damage (hp={}, sh={})",
            launched.health,
            launched.shield
        );

        // 4. Flying back into the Hangar Bay at low speed allows [E] landing & disembarking on foot!
        {
            let s = &mut sim.world.starfighters[ship_idx];
            s.position = bay.ship_spawn + Vec3::new(0.0, 1.2, 0.0);
            s.velocity = Vec3::ZERO;
            s.speed = 4.0;
            s.throttle = 0.0;
            s.boosting = false;
        }
        let mut land_e = InputState::default();
        land_e.set_key(Key::E, true);
        sim.step(1.0 / 60.0, &land_e);
        assert!(
            sim.world.player().in_ship_id.is_none(),
            "player must land & disembark cleanly back inside the Indoor Base Hangar Bay"
        );
        assert!(
            bay.contains(sim.world.player().position),
            "disembarked pilot must stand safely inside the Hangar Bay, got {:?}",
            sim.world.player().position
        );
    }

    #[test]
    fn indoor_base_25s_live_battle_stress_test_across_three_seeds() {
        use crate::terrain_math::BuildingDensity;
        use crate::world::floorplan::{BASE_FLOOR_Y, CEIL_HANGAR};

        for &seed in &[42u64, 7, 1337] {
            let mut sim = Simulation::new_with_overrides(
                seed,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    ..MapOverrides::default()
                },
            );
            sim.game_phase = GamePhase::Playing;
            let ground_ai_count = sim
                .world
                .troopers
                .iter()
                .skip(1)
                .filter(|t| t.cruiser_home.is_none())
                .count();
            assert!(
                ground_ai_count >= 32,
                "seed {seed}: IndoorBase must field >= 32 ground AI troopers, got {ground_ai_count}"
            );
            assert!(
                sim.world.hover_tanks.is_empty(),
                "seed {seed}: outdoor hover tanks must be disabled in IndoorBase"
            );

            let idle = InputState::default();
            let n_troopers = sim.world.troopers.len();
            let mut window_anchor: Vec<Vec3> =
                sim.world.troopers.iter().map(|t| t.position).collect();
            let mut window_secs = vec![0.0f32; n_troopers];
            let mut pinned_events = 0usize;
            let mut doors_opened = 0usize;
            let mut cp_contested_or_moved = false;
            let mut any_damage_or_death = false;

            // Step 25.0 full seconds (1500 fixed 60 Hz ticks)
            let dt = 1.0 / 60.0;
            for tick in 0..1500usize {
                sim.step(dt, &idle);

                if tick % 15 == 0 {
                    for door in &sim.world.arch.blast_doors {
                        if door.open_frac > 0.5 {
                            doors_opened += 1;
                        }
                    }
                    for cp in &sim.world.command_posts {
                        if cp.contested
                            || cp.owner != cp.spec.initial_faction
                            || (cp.spec.initial_faction == Faction::Neutral
                                && cp.capture_progress.abs() > 0.05)
                        {
                            cp_contested_or_moved = true;
                        }
                    }
                }

                for (i, t) in sim.world.troopers.iter().enumerate().skip(1) {
                    if t.cruiser_home.is_some() {
                        continue;
                    }
                    assert!(
                        t.position.x.is_finite()
                            && t.position.y.is_finite()
                            && t.position.z.is_finite()
                            && t.velocity.x.is_finite()
                            && t.velocity.y.is_finite()
                            && t.velocity.z.is_finite(),
                        "seed {seed}: trooper {i} became NaN/Inf at tick {tick}"
                    );
                    if !t.alive || t.health < t.max_health || t.shield < t.max_shield {
                        any_damage_or_death = true;
                    }
                    if !t.alive || t.in_vehicle() {
                        window_anchor[i] = t.position;
                        window_secs[i] = 0.0;
                        continue;
                    }
                    // 100% containment strictly inside the enclosed procedural base!
                    assert!(
                        t.position.x.abs() <= 96.0
                            && t.position.z.abs() <= 120.0
                            && t.position.y >= BASE_FLOOR_Y - 1.0
                            && t.position.y <= BASE_FLOOR_Y + CEIL_HANGAR + 1.0,
                        "seed {seed}: trooper {i} escaped indoor base at {:?} (tick {tick})",
                        t.position
                    );
                    // Track prolonged wall-pinning while actively advancing (not guarding CP / waiting on door)
                    if t.ai_state == crate::world::InfantryAiState::AdvanceToObjective {
                        if (t.position.xz() - window_anchor[i].xz()).length() >= 1.5 {
                            window_anchor[i] = t.position;
                            window_secs[i] = 0.0;
                        } else {
                            let near_closed_door = sim.world.arch.blast_doors.iter().any(|d| {
                                !d.is_passable()
                                    && (d.center.xz() - t.position.xz()).length() <= 6.0
                            });
                            if !near_closed_door {
                                window_secs[i] += dt;
                                if window_secs[i] >= 5.0 {
                                    pinned_events += 1;
                                    window_anchor[i] = t.position;
                                    window_secs[i] = 0.0;
                                }
                            }
                        }
                    } else {
                        window_anchor[i] = t.position;
                        window_secs[i] = 0.0;
                    }
                }
            }

            assert!(
                doors_opened > 0,
                "seed {seed}: AI troopers must trigger and traverse BlastDoors during 25s battle"
            );
            assert!(
                any_damage_or_death,
                "seed {seed}: troopers must engage and deal combat damage during 25s battle"
            );
            assert!(
                cp_contested_or_moved,
                "seed {seed}: Command Posts must be contested/captured during 25s battle"
            );
            assert_eq!(
                pinned_events, 0,
                "seed {seed}: detected {pinned_events} prolonged (>=5s) wall-pinning event(s)"
            );
        }
    }

    #[test]
    fn all_six_indoor_topologies_launch_starfighters_cleanly_across_small_medium_large() {
        use crate::terrain_math::{BuildingDensity, IndoorLayoutKind, MapSize};

        for map_size in MapSize::ALL {
            for layout in IndoorLayoutKind::ALL {
                let cp_n = match map_size {
                    MapSize::Small => 5,
                    MapSize::Medium => 7,
                    MapSize::Large => 8,
                };
                let mut sim = Simulation::new_with_overrides(
                    42,
                    MapOverrides {
                        building_density: Some(BuildingDensity::Indoor),
                        map_size: Some(map_size),
                        indoor_layout: Some(layout),
                        cp_count: Some(cp_n),
                        ..MapOverrides::default()
                    },
                );
                // 1. Title preview camera must sit on a valid lit room (NOT in a solid void!)
                sim.game_phase = GamePhase::Title;
                let tel = TelemetrySnapshot::default();
                let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
                assert!(snap.camera_eye.x.is_finite() && snap.camera_eye.y.is_finite());
                assert_eq!(snap.hud.layout_label, layout.label());
                assert_eq!(snap.hud.map_size_label, map_size.label());
                assert!(
                    sim.world
                        .arch
                        .ground_floor_y(
                            sim.world.map.hero_focus_xz.x,
                            sim.world.map.hero_focus_xz.y
                        )
                        .is_some(),
                    "{layout:?}/{map_size:?}: hero_focus_xz must be walkable"
                );
                if layout == IndoorLayoutKind::RingComplex {
                    assert!(
                        sim.world.arch.ground_floor_y(0.0, 0.0).is_none(),
                        "RingComplex ({map_size:?}) center (0,0) must be a sealed solid void"
                    );
                }

                // 2. Clean unobstructed Starfighter launch straight out of BOTH Hangar Bays!
                sim.game_phase = GamePhase::Playing;
                for bay_idx in 0..2usize {
                    let bay = sim.world.arch.hangar_bays[bay_idx]
                        .expect("every topology must have both Vanguard & Dominion Hangar Bays");
                    let ship_idx = sim
                        .world
                        .starfighters
                        .iter()
                        .position(|s| s.home_indoor_bay == Some(bay_idx))
                        .expect("parked Starfighter inside Hangar Bay");
                    let ship_id = sim.world.starfighters[ship_idx].id;
                    let max_hp = sim.world.starfighters[ship_idx].max_health;
                    let max_sh = sim.world.starfighters[ship_idx].max_shield;
                    sim.world.starfighters[ship_idx].pilot = PilotKind::Player;
                    sim.world.player_mut().in_ship_id = Some(ship_id);
                    for t in sim.world.troopers.iter_mut().skip(1) {
                        t.alive = false;
                        t.respawn_timer = 999.0;
                    }
                    sim.world.projectiles.clear();

                    let mut launch = InputState::default();
                    launch.set_key(Key::W, true);
                    launch.set_key(Key::Shift, true);
                    for _ in 0..90 {
                        sim.step(1.0 / 60.0, &launch);
                    }
                    let launched = &sim.world.starfighters[ship_idx];
                    let out_progress = (launched.position - bay.mouth_center).dot(bay.launch_dir);
                    assert!(
                        out_progress > 80.0,
                        "{layout:?}/{map_size:?} bay {bay_idx}: Starfighter failed to exit mouth (progress={out_progress:.1}m)"
                    );
                    assert!(
                        (launched.health - max_hp).abs() < 1e-3
                            && (launched.shield - max_sh).abs() < 1e-3,
                        "{layout:?}/{map_size:?} bay {bay_idx}: Hangar launch suffered collision damage (hp={}, sh={})",
                        launched.health,
                        launched.shield
                    );
                }
            }
        }
    }

    #[test]
    fn respawn_supports_9_cps_and_direct_a_through_i_hotkeys() {
        use crate::terrain_math::{BuildingDensity, IndoorLayoutKind};

        let mut sim = Simulation::new_with_overrides(
            1337,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(IndoorLayoutKind::RingComplex),
                cp_count: Some(9),
                ..MapOverrides::default()
            },
        );
        assert_eq!(sim.world.command_posts.len(), 9);
        for cp in &mut sim.world.command_posts {
            cp.owner = Faction::Vanguard;
            cp.capture_progress = 1.0;
        }
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 1.0;

        for (expected_idx, key) in [
            (0usize, Key::A),
            (3, Key::D),
            (5, Key::F),
            (7, Key::H),
            (8, Key::I),
        ] {
            let mut inp = InputState::default();
            inp.set_key(key, true);
            sim.step(1.0 / 60.0, &inp);
            assert_eq!(
                sim.selected_spawn_cp, expected_idx,
                "hotkey {key:?} must select CP {expected_idx}"
            );
        }

        // Also confirm IndoorBase respawn map emits floorplan rects & indoor infantry dots
        let tel = TelemetrySnapshot::default();
        let snap_resp = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap_resp.hud.is_indoor_base);
        assert!(!snap_resp.hud.respawn_floorplan.is_empty());
        assert!(
            snap_resp
                .hud
                .respawn_dots
                .iter()
                .any(|d| d.kind == RadarBlipKind::Infantry)
        );
    }

    #[test]
    fn multi_front_ai_dispersion_stress_test_on_ring_complex_and_twin_atriums() {
        use crate::terrain_math::{BuildingDensity, IndoorLayoutKind};
        use crate::world::floorplan::{BASE_FLOOR_Y, CEIL_HANGAR};

        for &(layout, cp_n, seed) in &[
            (IndoorLayoutKind::RingComplex, 7usize, 42u64),
            (IndoorLayoutKind::TwinAtriums, 6usize, 42u64),
        ] {
            let mut sim = Simulation::new_with_overrides(
                seed,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    indoor_layout: Some(layout),
                    cp_count: Some(cp_n),
                    ..MapOverrides::default()
                },
            );
            assert_eq!(sim.world.command_posts.len(), cp_n);
            sim.game_phase = GamePhase::Playing;

            let idle = InputState::default();
            let n_troopers = sim.world.troopers.len();
            let mut window_anchor: Vec<Vec3> =
                sim.world.troopers.iter().map(|t| t.position).collect();
            let mut window_secs = vec![0.0f32; n_troopers];
            let mut pinned_events = 0usize;
            let mut active_cp_touched = [false; crate::terrain_math::MAX_CPS];
            let mut max_simultaneous_targeted_cps = 0usize;
            let dt = 1.0 / 60.0;

            for tick in 0..1500usize {
                sim.step(dt, &idle);

                if tick % 30 == 0 {
                    let mut targeted = [false; crate::terrain_math::MAX_CPS];
                    for t in sim.world.troopers.iter().skip(1) {
                        if t.alive && t.cruiser_home.is_none() && t.target_cp < cp_n {
                            targeted[t.target_cp] = true;
                        }
                    }
                    let sim_t = targeted[..cp_n].iter().filter(|&&v| v).count();
                    max_simultaneous_targeted_cps = max_simultaneous_targeted_cps.max(sim_t);

                    for (ci, cp) in sim.world.command_posts.iter().enumerate() {
                        if cp.contested
                            || cp.owner != cp.spec.initial_faction
                            || (cp.spec.initial_faction == Faction::Neutral
                                && cp.capture_progress.abs() > 0.05)
                        {
                            active_cp_touched[ci] = true;
                        }
                    }
                }

                for (i, t) in sim.world.troopers.iter().enumerate().skip(1) {
                    if t.cruiser_home.is_some() {
                        continue;
                    }
                    assert!(
                        t.position.x.is_finite()
                            && t.position.y.is_finite()
                            && t.position.z.is_finite()
                            && t.velocity.x.is_finite()
                            && t.velocity.y.is_finite()
                            && t.velocity.z.is_finite()
                    );
                    if !t.alive || t.in_vehicle() {
                        window_anchor[i] = t.position;
                        window_secs[i] = 0.0;
                        continue;
                    }
                    assert!(
                        t.position.x.abs() <= 96.0
                            && t.position.z.abs() <= 120.0
                            && t.position.y >= BASE_FLOOR_Y - 1.0
                            && t.position.y <= BASE_FLOOR_Y + CEIL_HANGAR + 1.0
                    );
                    if t.ai_state == crate::world::InfantryAiState::AdvanceToObjective {
                        if (t.position.xz() - window_anchor[i].xz()).length() >= 1.5 {
                            window_anchor[i] = t.position;
                            window_secs[i] = 0.0;
                        } else {
                            let near_closed = sim.world.arch.blast_doors.iter().any(|d| {
                                !d.is_passable()
                                    && (d.center.xz() - t.position.xz()).length() <= 6.0
                            });
                            if !near_closed {
                                window_secs[i] += dt;
                                if window_secs[i] >= 5.0 {
                                    pinned_events += 1;
                                    window_anchor[i] = t.position;
                                    window_secs[i] = 0.0;
                                }
                            }
                        }
                    } else {
                        window_anchor[i] = t.position;
                        window_secs[i] = 0.0;
                    }
                }
            }

            let touched_count = active_cp_touched[..cp_n].iter().filter(|&&v| v).count();
            assert!(
                max_simultaneous_targeted_cps >= 3,
                "{layout:?} ({cp_n} CPs): AI must target >= 3 distinct CPs simultaneously, got {max_simultaneous_targeted_cps}"
            );
            assert!(
                touched_count >= 2,
                "{layout:?} ({cp_n} CPs): AI must actively contest/capture >= 2 distinct CPs, got {touched_count}"
            );
            assert_eq!(
                pinned_events, 0,
                "{layout:?} ({cp_n} CPs): detected {pinned_events} prolonged (>=5s) wall-pinning event(s)"
            );
        }
    }

    #[test]
    fn expanded_map_m_tab_esc_p_controls_and_live_gameplay() {
        use crate::terrain_math::{BuildingDensity, IndoorLayoutKind};

        let mut sim = Simulation::new_with_overrides(
            77,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(IndoorLayoutKind::RingComplex),
                ..MapOverrides::default()
            },
        );
        assert!(!sim.map_expanded);

        // On Title screen, [M] cycles outdoor terrain & exits Indoor, never opens expanded map
        let mut inp = InputState::default();
        inp.set_key(Key::M, true);
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(!sim.map_expanded);
        assert!(!sim.world.map.is_indoor());

        // Switch into Playing
        sim.game_phase = GamePhase::Playing;
        let idle = InputState::default();

        // [M] edge-toggles map_expanded on (holding does NOT flicker)
        let mut press_m = InputState::default();
        press_m.set_key(Key::M, true);
        sim.step(1.0 / 60.0, &press_m);
        assert!(sim.map_expanded, "[M] must open expanded map in Playing");
        press_m.begin_frame(); // held, not newly pressed
        sim.step(1.0 / 60.0, &press_m);
        assert!(sim.map_expanded, "holding [M] must not re-toggle");

        // Live gameplay continues advancing while map_expanded is true
        let t_before = sim.time;
        let p_before = sim.world.player().position;
        let mut walk_w = InputState::default();
        walk_w.set_key(Key::W, true);
        for _ in 0..12 {
            sim.step(1.0 / 60.0, &walk_w);
            walk_w.begin_frame();
        }
        assert!(sim.time > t_before + 0.15, "simulation must stay 100% live");
        assert!(
            sim.world.player().position.distance(p_before) > 0.25,
            "player must keep moving while expanded map is open"
        );
        assert!(sim.map_expanded);

        // [Esc] collapses expanded map first WITHOUT pausing!
        let mut press_esc = InputState::default();
        press_esc.set_key(Key::Escape, true);
        sim.step(1.0 / 60.0, &press_esc);
        assert!(!sim.map_expanded, "[Esc] must collapse expanded map first");
        assert_eq!(
            sim.game_phase,
            GamePhase::Playing,
            "[Esc] collapsing map must not trap or immediately pause"
        );

        // Second [Esc] pauses normally
        let mut press_esc2 = InputState::default();
        press_esc2.set_key(Key::Escape, true);
        sim.step(1.0 / 60.0, &press_esc2);
        assert_eq!(sim.game_phase, GamePhase::Paused);

        // Resume and test [Tab] toggle + immediate [P] pause reset
        sim.game_phase = GamePhase::Playing;
        let mut press_tab = InputState::default();
        press_tab.set_key(Key::Tab, true);
        sim.step(1.0 / 60.0, &press_tab);
        assert!(sim.map_expanded, "[Tab] must open expanded map in Playing");
        let mut press_tab2 = InputState::default();
        press_tab2.set_key(Key::Tab, true);
        sim.step(1.0 / 60.0, &press_tab2);
        assert!(!sim.map_expanded, "second [Tab] must collapse expanded map");

        // Re-open with [M], then [P] pauses immediately and resets map_expanded
        let mut press_m2 = InputState::default();
        press_m2.set_key(Key::M, true);
        sim.step(1.0 / 60.0, &press_m2);
        assert!(sim.map_expanded);
        let mut press_p = InputState::default();
        press_p.set_key(Key::P, true);
        sim.step(1.0 / 60.0, &press_p);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert!(!sim.map_expanded, "[P] pause must collapse expanded map");

        // Death -> Respawn resets map_expanded; [Tab] in Respawn cycles spawn CP instead
        sim.game_phase = GamePhase::Playing;
        sim.map_expanded = true;
        sim.world.player_mut().alive = false;
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert!(
            !sim.map_expanded,
            "Respawn transition must reset map_expanded"
        );

        let mut resp_tab = InputState::default();
        resp_tab.set_key(Key::Tab, true);
        sim.step(1.0 / 60.0, &resp_tab);
        assert!(
            !sim.map_expanded,
            "[Tab] in Respawn must not set map_expanded"
        );

        // Rematch resets map_expanded
        sim.game_phase = GamePhase::Playing;
        sim.map_expanded = true;
        sim.reset_match();
        assert!(!sim.map_expanded, "reset_match must reset map_expanded");
    }

    #[test]
    fn minimap_and_expanded_map_populate_floorplan_doors_cruiser_buildings_and_omit_cloaked_enemies()
     {
        use crate::terrain_math::{BuildingDensity, IndoorLayoutKind, MapArchetype};
        let tel = TelemetrySnapshot::default();

        // 1. Indoor Base (7-CP RingComplex & 9-CP ResearchLabyrinth)
        for (layout, expected_cps) in [
            (IndoorLayoutKind::RingComplex, 7usize),
            (IndoorLayoutKind::ResearchLabyrinth, 9usize),
        ] {
            let mut sim = Simulation::new_with_overrides(
                42,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    indoor_layout: Some(layout),
                    cp_count: Some(expected_cps),
                    ..MapOverrides::default()
                },
            );
            sim.game_phase = GamePhase::Playing;
            assert!(
                sim.world.arch.blast_doors.len() >= 3,
                "{layout:?} must have >= 3 blast doors"
            );
            sim.world.arch.blast_doors[0].state = BlastDoorState::Closed;
            sim.world.arch.blast_doors[0].open_frac = 0.0;
            sim.world.arch.blast_doors[1].state = BlastDoorState::Opening;
            sim.world.arch.blast_doors[1].open_frac = 0.45;
            sim.world.arch.blast_doors[2].state = BlastDoorState::Open;
            sim.world.arch.blast_doors[2].open_frac = 1.0;

            // Place a cloaked enemy Infiltrator close to player so stealth filtering is strictly verified
            let p_pos = sim.world.player().position;
            let enemy_idx = sim
                .world
                .troopers
                .iter()
                .position(|t| t.alive && t.faction == Faction::Dominion)
                .unwrap();
            let foe_pos = p_pos + Vec3::new(14.0, 0.0, 0.0);
            sim.world.troopers[enemy_idx].position = foe_pos;
            sim.world.troopers[enemy_idx].class = InfantryClass::Infiltrator;
            sim.world.troopers[enemy_idx].cloak_timer = 5.0;

            // Collapsed Playing snapshot: corner minimap populated, respawn_dots empty
            sim.map_expanded = false;
            let snap_min = sim.build_snapshot(&tel, 16.0 / 9.0);
            assert!(!snap_min.hud.map_expanded);
            assert!(
                (95.0..=120.0).contains(&snap_min.hud.radar_range),
                "indoor radar range must be 95..=120m, got {}",
                snap_min.hud.radar_range
            );
            assert!(!snap_min.hud.floorplan_rects.is_empty());
            assert_eq!(
                snap_min.hud.blast_doors.len(),
                sim.world.arch.blast_doors.len()
            );
            assert_eq!(snap_min.hud.blast_doors[0].status, 0);
            assert_eq!(snap_min.hud.blast_doors[1].status, 1);
            assert!((snap_min.hud.blast_doors[1].open_frac - 0.45).abs() < 1e-3);
            assert_eq!(snap_min.hud.blast_doors[2].status, 2);
            assert!(snap_min.hud.respawn_dots.is_empty());

            // Expanded Playing snapshot: full floorplan, hangar mouths, CPs, and stealth filtering
            sim.map_expanded = true;
            let snap_exp = sim.build_snapshot(&tel, 16.0 / 9.0);
            assert!(snap_exp.hud.map_expanded);
            assert_eq!(snap_exp.hud.respawn_cp_count, expected_cps);
            assert!(!snap_exp.hud.respawn_floorplan.is_empty());
            assert!(
                snap_exp.hud.hangar_mouths[0].is_some() && snap_exp.hud.hangar_mouths[1].is_some()
            );
            let cloaked_map_pos =
                Simulation::project_world_to_map(foe_pos.x, foe_pos.z, snap_exp.hud.map_extent);
            let dom_before_uncloak = snap_exp
                .hud
                .respawn_dots
                .iter()
                .filter(|d| {
                    d.faction == Faction::Dominion
                        && d.kind == RadarBlipKind::Infantry
                        && (d.map_pos - cloaked_map_pos).length() < 0.002
                })
                .count();
            assert_eq!(
                dom_before_uncloak, 0,
                "cloaked enemy Infiltrator must be omitted from expanded tactical map"
            );

            // Uncloak -> now appears on expanded map!
            sim.world.troopers[enemy_idx].cloak_timer = 0.0;
            let snap_vis = sim.build_snapshot(&tel, 16.0 / 9.0);
            let dom_after_uncloak = snap_vis
                .hud
                .respawn_dots
                .iter()
                .filter(|d| {
                    d.faction == Faction::Dominion
                        && d.kind == RadarBlipKind::Infantry
                        && (d.map_pos - cloaked_map_pos).length() < 0.002
                })
                .count();
            assert!(
                dom_after_uncloak >= 1,
                "uncloaked enemy Infiltrator must appear on expanded tactical map"
            );
        }

        // 2. Capital Cruiser interior emits 7 deck rooms into minimap_boxes
        let mut cruiser_sim = Simulation::new(42);
        cruiser_sim.game_phase = GamePhase::Playing;
        let h_pos = cruiser_sim.world.capital_ships[0].hangar_center_world();
        {
            let p = cruiser_sim.world.player_mut();
            p.position = h_pos;
            p.on_cruiser_hangar = Some(0);
        }
        let snap_cruiser = cruiser_sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap_cruiser.hud.minimap_boxes.len(), 7);
        for mb in &snap_cruiser.hud.minimap_boxes {
            assert!(((mb.ux * mb.ux + mb.uy * mb.uy) - 1.0).abs() < 1e-3);
        }

        // 3. Outdoor/Mixed emits building footprints & landing pads on minimap + expanded map
        let mut out_sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                archetype: Some(MapArchetype::CanyonCitadel),
                building_density: Some(BuildingDensity::Mixed),
                ..MapOverrides::default()
            },
        );
        out_sim.game_phase = GamePhase::Playing;
        out_sim.map_expanded = true;
        let snap_out = out_sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            !snap_out.hud.floorplan_rects.is_empty(),
            "mixed corner minimap must show outpost compound floorplan rects"
        );
        assert!(
            !snap_out.hud.respawn_floorplan.is_empty(),
            "mixed expanded map must show outpost compound floorplan rects"
        );
        assert!(
            snap_out.hud.minimap_boxes.iter().any(|b| b.kind == 5),
            "outdoor corner minimap must include nearby building footprints"
        );
        assert!(
            !snap_out.hud.map_buildings.is_empty(),
            "outdoor expanded map must include all building footprints"
        );
        assert!(
            snap_out
                .hud
                .respawn_dots
                .iter()
                .any(|d| d.kind == RadarBlipKind::HoverTank)
                && snap_out
                    .hud
                    .respawn_dots
                    .iter()
                    .any(|d| d.kind == RadarBlipKind::Starfighter)
        );
    }

    #[test]
    fn prd029_visual_verification_scenes_build_and_optionally_render_pngs() {
        use crate::terrain_math::{BuildingDensity, IndoorLayoutKind, MapArchetype};
        let tel = TelemetrySnapshot::default();
        let idle = InputState::default();
        let out_dir = std::env::var("PRD029_CAPTURE_DIR").ok();

        // Scene 1: Indoor Base (RingComplex 7-CP) live gameplay with corner floorplan minimap + blast doors
        let mut sim1 = Simulation::new_with_overrides(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(IndoorLayoutKind::RingComplex),
                ..MapOverrides::default()
            },
        );
        sim1.game_phase = GamePhase::Playing;
        sim1.cursor_locked = true;
        for _ in 0..90 {
            sim1.step(1.0 / 60.0, &idle);
        }
        if sim1.world.arch.blast_doors.len() >= 3 {
            sim1.world.arch.blast_doors[0].state = BlastDoorState::Closed;
            sim1.world.arch.blast_doors[0].open_frac = 0.0;
            sim1.world.arch.blast_doors[1].state = BlastDoorState::Opening;
            sim1.world.arch.blast_doors[1].open_frac = 0.5;
            sim1.world.arch.blast_doors[2].state = BlastDoorState::Open;
            sim1.world.arch.blast_doors[2].open_frac = 1.0;
        }
        // Position player in a room overlooking a corridor & blast door at an oblique yaw (~35 deg)
        let hero = sim1.world.map.hero_focus_xz;
        let hy = sim1
            .world
            .arch
            .ground_floor_y(hero.x, hero.y)
            .unwrap_or(crate::world::floorplan::BASE_FLOOR_Y);
        {
            let p = sim1.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.position = Vec3::new(hero.x, hy, hero.y);
            p.yaw = 0.62;
            p.legs_yaw = 0.62;
            p.pitch = -0.02;
        }
        sim1.map_expanded = false;
        let snap1 = sim1.build_snapshot(&tel, 16.0 / 9.0);
        assert!(!snap1.hud.floorplan_rects.is_empty());
        assert!(!snap1.hud.blast_doors.is_empty());

        // Scene 2: Indoor Base (ResearchLabyrinth 9-CP) with expanded full-field Tactical Map open
        let mut sim2 = Simulation::new_with_overrides(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(IndoorLayoutKind::ResearchLabyrinth),
                cp_count: Some(9),
                ..MapOverrides::default()
            },
        );
        sim2.game_phase = GamePhase::Playing;
        sim2.cursor_locked = true;
        for _ in 0..90 {
            sim2.step(1.0 / 60.0, &idle);
        }
        for (i, d) in sim2.world.arch.blast_doors.iter_mut().enumerate() {
            match i % 3 {
                0 => {
                    d.state = BlastDoorState::Closed;
                    d.open_frac = 0.0;
                }
                1 => {
                    d.state = BlastDoorState::Opening;
                    d.open_frac = 0.5;
                }
                _ => {
                    d.state = BlastDoorState::Open;
                    d.open_frac = 1.0;
                }
            }
        }
        if let Some(mid_cp) = sim2.world.command_posts.get_mut(4) {
            mid_cp.contested = true;
        }
        sim2.map_expanded = true;
        let snap2 = sim2.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap2.hud.map_expanded);
        assert_eq!(snap2.hud.respawn_cp_count, 9);

        // Scene 3: Outdoor/Mixed (CanyonCitadel Mixed) with expanded full-field Tactical Map open
        let mut sim3 = Simulation::new_with_overrides(
            42,
            MapOverrides {
                archetype: Some(MapArchetype::CanyonCitadel),
                building_density: Some(BuildingDensity::Mixed),
                ..MapOverrides::default()
            },
        );
        sim3.game_phase = GamePhase::Playing;
        sim3.cursor_locked = true;
        for _ in 0..90 {
            sim3.step(1.0 / 60.0, &idle);
        }
        if let Some(mid_cp) = sim3.world.command_posts.get_mut(2) {
            mid_cp.contested = true;
        }
        sim3.map_expanded = true;
        let snap3 = sim3.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap3.hud.map_expanded);
        assert!(!snap3.hud.map_buildings.is_empty());

        if let Some(dir) = out_dir {
            let dir_path = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir_path);
            for (name, sim_ref, snap) in [
                ("01_indoor_corner_minimap.png", &sim1, &snap1),
                ("02_indoor_expanded_map.png", &sim2, &snap2),
                ("03_outdoor_expanded_map.png", &sim3, &snap3),
            ] {
                let meshes = crate::procgen::build_all_meshes(&sim_ref.world.map);
                let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
                renderer.upload_meshes(&meshes);
                renderer.render_to_png(snap, &dir_path.join(name)).unwrap();
            }
        }
    }

    #[test]
    fn xbox_gamepad_end_to_end_covers_menus_infantry_tank_starfighter_and_hotplug() {
        use crate::platform::gamepad::GamepadSnapshot;
        let dt = 1.0 / 60.0;

        let step_gp = |sim: &mut Simulation, input: &mut InputState, snap: GamepadSnapshot| {
            input.apply_gamepad_snapshot(&snap);
            sim.step(dt, input);
            input.begin_frame();
        };
        let idle_gp = GamepadSnapshot {
            connected: true,
            ..GamepadSnapshot::default()
        };

        let mut sim = Simulation::new(42);
        let mut input = InputState::default();
        assert_eq!(sim.game_phase, GamePhase::Title);

        // 1. Title screen: [X] seed, [Y] biome, [RB] weather, D-Pad mode/size/terrain, [A] deploy
        let seed0 = sim.world.seed;
        step_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
        assert_ne!(sim.world.seed, seed0, "[X] must reroll seed on Title");
        assert!(sim.gamepad_connected && sim.using_gamepad);

        step_gp(&mut sim, &mut input, idle_gp);
        let biome0 = sim.world.map.biome;
        step_gp(&mut sim, &mut input, GamepadSnapshot { y: true, ..idle_gp });
        assert_ne!(sim.world.map.biome, biome0, "[Y] must cycle biome on Title");

        step_gp(&mut sim, &mut input, idle_gp);
        let weather0 = sim.world.map.weather;
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                rb: true,
                ..idle_gp
            },
        );
        assert_ne!(
            sim.world.map.weather, weather0,
            "[RB] must cycle weather on Title"
        );

        step_gp(&mut sim, &mut input, idle_gp);
        let density0 = sim.world.map.building_density;
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                dpad_right: true,
                ..idle_gp
            },
        );
        assert_ne!(
            sim.world.map.building_density, density0,
            "D-Pad Right must cycle density mode on Title"
        );

        // Ensure outdoor/mixed map for tank & starfighter tests, then deploy with [A]
        sim.rebuild_map(42, MapOverrides::default(), GamePhase::Title);
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
        assert_eq!(
            sim.game_phase,
            GamePhase::Playing,
            "[A] must deploy from Title"
        );
        step_gp(&mut sim, &mut input, idle_gp);

        // 2. Infantry: analog Left Stick move + L3 sprint, Right Stick look, RT fire, LT ADS, RB sec,
        // LB dodge, A jump/jetpack, R3/D-Pad Down camera, View/D-Pad Up map, D-Pad L/R class cycle
        let pos0 = sim.world.player().position;
        let yaw0 = sim.world.player().yaw;
        let pitch0 = sim.world.player().pitch;
        for i in 0..10 {
            step_gp(
                &mut sim,
                &mut input,
                GamepadSnapshot {
                    ly: 0.9,
                    rx: 0.85,
                    ry: 0.65,
                    l3: i == 0,
                    ..idle_gp
                },
            );
        }
        assert!(
            sim.world.player().position.distance(pos0) > 0.3,
            "Left Stick must move infantry"
        );
        assert!(
            (sim.world.player().yaw - yaw0).abs() > 0.05,
            "Right Stick X must rotate infantry yaw"
        );
        assert!(
            (sim.world.player().pitch - pitch0).abs() > 0.02,
            "Right Stick Y must rotate infantry pitch"
        );

        // LT ADS + RT Primary Fire + RB Secondary + LB Dodge + A Jump/Jetpack
        sim.world.player_mut().fire_cooldown = 0.0;
        let proj0 = sim.world.projectiles.len();
        let ammo0 = sim.world.player().ammo;
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                lt: 0.9,
                rt: 0.9,
                rb: true,
                ..idle_gp
            },
        );
        assert!(sim.world.player().aiming, "[LT] must engage ADS");
        assert!(
            sim.world.projectiles.len() > proj0,
            "[RT] must fire primary weapon"
        );
        assert_eq!(
            sim.world.player().ammo,
            ammo0 - 1,
            "[RB] must trigger secondary ability"
        );

        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                lb: true,
                ..idle_gp
            },
        );
        assert!(
            sim.world.player().dodge_timer > 0.0,
            "[LB] must trigger combat dodge roll"
        );

        sim.world.player_mut().dodge_timer = 0.0;
        sim.world.player_mut().grounded = true;
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
        assert!(
            sim.world.player().velocity.y > 5.0,
            "[A] must jump from ground"
        );
        for _ in 0..12 {
            step_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
        }
        assert!(
            sim.world.player().jet_fuel < 0.98,
            "Holding [A] airborne must engage jetpack"
        );

        // Camera toggle (D-Pad Down), Expanded Map (View / D-Pad Up), Class cycle (D-Pad Right)
        step_gp(&mut sim, &mut input, idle_gp);
        let fp0 = sim.first_person;
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                dpad_down: true,
                ..idle_gp
            },
        );
        assert_ne!(
            sim.first_person, fp0,
            "[D-Pad Down] must toggle 1P/3P camera"
        );
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                view: true,
                ..idle_gp
            },
        );
        assert!(sim.map_expanded, "[View] must open expanded tactical map");
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                dpad_up: true,
                ..idle_gp
            },
        );
        assert!(!sim.map_expanded, "[D-Pad Up] must close expanded map");

        // Move player to friendly CP0 so class switching is enabled
        let cp0_pos = sim.world.command_posts[0].position;
        sim.world.player_mut().position = cp0_pos + Vec3::new(2.0, 0.0, 0.0);
        let cls0 = sim.selected_class;
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                dpad_right: true,
                ..idle_gp
            },
        );
        assert_ne!(
            sim.selected_class, cls0,
            "[D-Pad Right] must cycle unlocked class at friendly CP"
        );

        // 3. Hover Tank: board via [X], drive via Left Stick, aim turret via Right Stick, fire [RT]/[RB], exit [X]
        let tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.alive && t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
            .expect("friendly parked hover tank");
        let tank_pos = sim.world.hover_tanks[tank_idx].position;
        sim.world.player_mut().position = tank_pos + Vec3::new(3.0, 0.0, 0.0);
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
        assert!(
            sim.world.player().in_tank_id.is_some(),
            "[X] must board nearby Hover Tank"
        );
        let tyaw0 = sim.world.hover_tanks[tank_idx].turret_yaw;
        sim.world.projectiles.clear();
        step_gp(&mut sim, &mut input, idle_gp);
        let mut fired_tank_shot = false;
        for _ in 0..8 {
            step_gp(
                &mut sim,
                &mut input,
                GamepadSnapshot {
                    ly: 1.0,
                    rx: 0.85,
                    l3: true,
                    rt: 0.9,
                    rb: true,
                    ..idle_gp
                },
            );
            if sim.world.projectiles.iter().any(|p| p.owner_is_player) {
                fired_tank_shot = true;
            }
        }
        assert!(
            (sim.world.hover_tanks[tank_idx].turret_yaw - tyaw0).abs() > 0.05,
            "Right Stick must rotate Hover Tank turret"
        );
        assert!(fired_tank_shot, "[RT]/[RB] must fire Hover Tank weapons");
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
        assert!(
            sim.world.player().in_tank_id.is_none(),
            "[X] must disembark Hover Tank"
        );

        // 4. Starfighter: board via [X], throttle/steer/boost/fire/missile/barrel-roll/disembark
        let ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.alive && s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .expect("friendly parked starfighter");
        let ship_pos = sim.world.starfighters[ship_idx].position;
        sim.world.player_mut().position = ship_pos + Vec3::new(4.0, 0.0, 0.0);
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
        assert!(
            sim.world.player().in_ship_id.is_some(),
            "[X] must board Starfighter"
        );
        let syaw0 = sim.world.starfighters[ship_idx].yaw;
        sim.world.starfighters[ship_idx].fire_cooldown = 0.0;
        sim.world.starfighters[ship_idx].missile_cooldown = 0.0;
        sim.world.starfighters[ship_idx].weapon_heat = 0.0;
        step_gp(&mut sim, &mut input, idle_gp);
        for _ in 0..10 {
            step_gp(
                &mut sim,
                &mut input,
                GamepadSnapshot {
                    ly: 1.0,
                    rx: 0.85,
                    lt: 0.9,
                    rt: 0.9,
                    rb: true,
                    ..idle_gp
                },
            );
        }
        assert!(
            sim.world.starfighters[ship_idx].throttle > 0.5,
            "Left Stick Y + [LT] boost must advance Starfighter throttle"
        );
        assert!(
            (sim.world.starfighters[ship_idx].yaw - syaw0).abs() > 0.05,
            "Right Stick must steer Starfighter"
        );
        assert!(
            sim.world.starfighters[ship_idx].weapon_heat > 0.0
                && sim.world.starfighters[ship_idx].missile_cooldown > 0.0,
            "[RT]/[RB] must fire Starfighter lasers and missile"
        );
        // Trigger barrel roll at cruising speed via [LB]
        sim.world.starfighters[ship_idx].speed = 120.0;
        sim.world.starfighters[ship_idx].position.y = 400.0;
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                lb: true,
                ..idle_gp
            },
        );
        assert!(
            sim.world.starfighters[ship_idx].dodge_roll_timer > 0.0,
            "[LB] must trigger Starfighter barrel roll at cruising speed"
        );

        // 5. Pause Menu: [Menu] pauses, [A] resumes, [Menu] + [Y] returns to Title
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                menu: true,
                ..idle_gp
            },
        );
        assert_eq!(sim.game_phase, GamePhase::Paused, "[Menu] must pause");
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
        assert_eq!(sim.game_phase, GamePhase::Playing, "[A] must resume");

        // 6. Redeployment screen: LB/RB class cycle, D-Pad spawn cycle, [Y] Primary A/B toggle, [A] deploy
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().in_ship_id = None;
        sim.world.player_mut().respawn_timer = 0.0;
        let rcls0 = sim.selected_class;
        let rcp0 = sim.selected_spawn_cp;
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                rb: true,
                dpad_right: true,
                ..idle_gp
            },
        );
        assert_ne!(
            sim.selected_class, rcls0,
            "[RB] must cycle class on Redeploy"
        );
        assert_ne!(
            sim.selected_spawn_cp, rcp0,
            "[D-Pad Right] must cycle friendly spawn on Redeploy"
        );
        let wvar0 = sim.active_weapon_variant(sim.selected_class);
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { y: true, ..idle_gp });
        assert_ne!(
            sim.active_weapon_variant(sim.selected_class),
            wvar0,
            "[Y] on Redeploy must toggle Primary A/B weapon"
        );
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
        assert_eq!(
            sim.game_phase,
            GamePhase::Playing,
            "[A] must deploy from Redeploy"
        );
        assert!(sim.world.player().alive);
        assert_eq!(sim.world.player().weapon_variant, wvar0.toggle());

        // 7. Victory screen: [B] returns to Main Menu, and keyboard flips using_gamepad = false
        sim.game_phase = GamePhase::Victory;
        step_gp(&mut sim, &mut input, idle_gp);
        step_gp(&mut sim, &mut input, GamepadSnapshot { b: true, ..idle_gp });
        assert_eq!(
            sim.game_phase,
            GamePhase::Title,
            "[B] on Victory must return to Title"
        );

        // Automatic mode switch back to keyboard + hot-plug disconnect zeroing
        input.set_key(Key::W, true);
        assert!(
            !input.using_gamepad,
            "Keyboard press must flip using_gamepad to false"
        );
        input.set_key(Key::W, false);
        input.apply_gamepad_snapshot(&GamepadSnapshot {
            connected: true,
            rt: 1.0,
            lx: 1.0,
            ..GamepadSnapshot::default()
        });
        assert!(input.using_gamepad && input.primary_fire_down());
        input.apply_gamepad_snapshot(&GamepadSnapshot::default());
        assert!(!input.gamepad_connected && !input.using_gamepad);
        assert!(
            !input.primary_fire_down(),
            "Disconnect must zero held triggers immediately"
        );
        assert_eq!(input.gamepad.move_stick, Vec2::ZERO);

        if let Ok(dir) = std::env::var("CAPTURE_PRD034_DIR") {
            let mut sim_vis = Simulation::new(42);
            let mut gp_in = InputState::default();
            gp_in.apply_gamepad_snapshot(&GamepadSnapshot {
                connected: true,
                lx: 0.25,
                ..GamepadSnapshot::default()
            });
            sim_vis.step(dt, &gp_in);
            let tel = TelemetrySnapshot::default();
            let snap = sim_vis.build_snapshot(&tel, 16.0 / 9.0);
            assert!(snap.hud.gamepad_connected && snap.hud.using_gamepad);
            let dir_path = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir_path);
            let meshes = crate::procgen::build_all_meshes(&sim_vis.world.map);
            let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
            renderer.upload_meshes(&meshes);
            renderer
                .render_to_png(&snap, &dir_path.join("xbox_hud_prompts.png"))
                .unwrap();
        }
    }

    #[test]
    fn prd033_multi_dimensional_weapons_mechanics_and_mk3_perks_work() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.player_score = 800;
        sim.unlocked_jet = true;
        sim.unlocked_infiltrator = true;
        // Neutralize ambient AI so ballistic assertions are deterministic
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let idle = InputState::default();

        // 1. Heavy Rotary Chaingun: 0.42s spool-up + WeaponSpool cue + 0.75x slow
        sim.try_select_class(InfantryClass::Heavy, true);
        sim.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
        sim.world.projectiles.clear();
        let mut fire_hold = InputState::default();
        fire_hold.set_key(Key::F, true);
        let mut saw_spool_cue = false;
        for _ in 0..18 {
            let (cues, _) = sim.step(1.0 / 60.0, &fire_hold);
            if cues.iter().any(|c| c.event == SoundEvent::WeaponSpool) {
                saw_spool_cue = true;
            }
        }
        assert!(saw_spool_cue, "Rotary Chaingun must emit WeaponSpool cue");
        assert!(
            !sim.world.projectiles.iter().any(|p| p.owner_is_player),
            "Rotary Chaingun must NOT fire before 0.42s spool completes"
        );
        let snap_spool = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_spool.hud.weapon_charge_is_spool && snap_spool.hud.weapon_charge > 0.5);
        for _ in 0..15 {
            sim.step(1.0 / 60.0, &fire_hold);
        }
        assert!(
            sim.world.projectiles.iter().any(|p| p.owner_is_player),
            "Rotary Chaingun must fire rapid stream after spool completes"
        );

        // 2. Heavy Plasma Mortar: gravity arc (16 m/s^2) + single bounce + splash (4.5m -> 5.8m MK III)
        sim.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryB);
        sim.world.player_mut().fire_cooldown = 0.0;
        sim.world.player_mut().weapon_heat = 0.0;
        sim.world.projectiles.clear();
        let mut fire_tap = InputState::default();
        fire_tap.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &fire_tap);
        let mortar = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.is_arc_mortar())
            .expect("Plasma Mortar must spawn arcing mortar shell");
        assert!((mortar.gravity() - 16.0).abs() < 1e-3);
        assert!((mortar.splash_radius - 4.5).abs() < 1e-3);
        // Bounce test off ground
        let ppos = sim.world.player().position;
        let gy = sim.world.map.terrain_height(ppos.x, ppos.z);
        sim.world.projectiles.clear();
        sim.world.spawn_projectile(Projectile {
            position: Vec3::new(ppos.x, gy + 0.4, ppos.z),
            origin: Vec3::new(ppos.x, gy + 0.4, ppos.z),
            velocity: Vec3::new(18.0, -30.0, 0.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::WeaponShot {
                weapon_id: 3,
                tier: 0,
                bounces_left: 1,
                pierce_left: 0,
                flags: 0,
                last_hit_id: u8::MAX,
            },
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 68.0,
            splash_radius: 4.5,
            ttl: 2.0,
            max_ttl: 3.4,
            scale: Vec3::splat(0.95),
            color: [0.28, 0.94, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let bounced = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.is_arc_mortar())
            .expect("Plasma Mortar must survive first ground/wall bounce");
        assert!(
            bounced.velocity.y > 0.0,
            "bounced mortar must rebound upward"
        );
        assert!(matches!(
            bounced.kind,
            ProjectileKind::WeaponShot {
                bounces_left: 0,
                ..
            }
        ));

        // 3. Marksman Charge Rail Rifle: ADS charge 0->1.0s + 3-enemy corridor pierce
        sim.try_select_class(InfantryClass::Marksman, true);
        sim.set_class_weapon(InfantryClass::Marksman, WeaponVariant::PrimaryA);
        let mut ads_in = InputState::default();
        ads_in.set_key(Key::Z, true);
        for _ in 0..64 {
            sim.step(1.0 / 60.0, &ads_in);
        }
        assert!(
            sim.world.player().charge_frac >= 0.99,
            "holding ADS 1.0s must charge Rail Rifle to 100%"
        );
        // Place 3 aligned Dominion troopers in front of a charged Rail Beam
        let base = Vec3::new(ppos.x, gy, ppos.z);
        for k in 0..3usize {
            let t = &mut sim.world.troopers[1 + k];
            t.alive = true;
            t.faction = Faction::Dominion;
            t.apply_class(InfantryClass::Marksman);
            t.spawn_invuln_timer = 0.0;
            t.shield = 0.0;
            t.health = 50.0;
            t.position = base + Vec3::new(0.0, 0.0, -4.0 - (k as f32) * 2.5);
            t.velocity = Vec3::ZERO;
        }
        sim.world.projectiles.clear();
        sim.world.spawn_projectile(Projectile {
            position: base + Vec3::new(0.0, 1.05, -1.0),
            origin: base + Vec3::new(0.0, 1.05, -1.0),
            velocity: Vec3::new(0.0, 0.0, -680.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::WeaponShot {
                weapon_id: 4,
                tier: 2,
                bounces_left: 0,
                pierce_left: 3,
                flags: weapons::FLAG_CHARGED,
                last_hit_id: u8::MAX,
            },
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 110.0,
            splash_radius: 0.0,
            ttl: 2.0,
            max_ttl: 2.4,
            scale: Vec3::new(0.9, 0.9, 4.2),
            color: [0.68, 1.0, 0.86, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert!(
            !sim.world.troopers[1].alive
                && !sim.world.troopers[2].alive
                && !sim.world.troopers[3].alive,
            "Charged Rail Beam must pierce through all 3 aligned enemies in one corridor!"
        );

        // 4. Engineer Arc Scattergun MK III: 7 pellets + ScatterFire cue + Ricochet Flechettes
        sim.class_mastery[InfantryClass::Engineer as usize] = AwardTier::MK3_THRESHOLD;
        sim.try_select_class(InfantryClass::Engineer, true);
        sim.set_class_weapon(InfantryClass::Engineer, WeaponVariant::PrimaryA);
        sim.world.projectiles.clear();
        let (sc_cues, _) = sim.step(1.0 / 60.0, &fire_tap);
        assert!(
            sc_cues.iter().any(|c| c.event == SoundEvent::ScatterFire),
            "Arc Scattergun must emit ScatterFire synth cue"
        );
        let mk3_pellets: Vec<&Projectile> = sim
            .world
            .projectiles
            .iter()
            .filter(|p| {
                matches!(
                    p.kind,
                    ProjectileKind::WeaponShot {
                        weapon_id: 6,
                        tier: 2,
                        bounces_left: 1,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(
            mk3_pellets.len(),
            7,
            "MK III Arc Scattergun must emit 7 ricochet-capable flechettes"
        );

        // 5. Ion Disruptor SMG MK III: +45% shield damage + 2.5s EMP shield-regen stall
        let emp_t = &mut sim.world.troopers[4];
        emp_t.alive = true;
        emp_t.faction = Faction::Dominion;
        emp_t.apply_class(InfantryClass::Heavy);
        emp_t.riot_shield_hp = 0.0; // lowered to verify raw Ion Disruptor shield drain & EMP stall
        emp_t.riot_shield_regen_delay = 10.0;
        emp_t.spawn_invuln_timer = 0.0;
        emp_t.position = base + Vec3::new(0.0, 0.0, -5.0);
        emp_t.shield = 65.0;
        emp_t.shield_regen_delay = 0.0;
        sim.world.projectiles.clear();
        sim.world.spawn_projectile(Projectile {
            position: base + Vec3::new(0.0, 1.05, -2.0),
            origin: base + Vec3::new(0.0, 1.05, -2.0),
            velocity: Vec3::new(0.0, 0.0, -265.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::WeaponShot {
                weapon_id: 7,
                tier: 2,
                bounces_left: 0,
                pierce_left: 0,
                flags: 0,
                last_hit_id: u8::MAX,
            },
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 20.0,
            splash_radius: 0.0,
            ttl: 1.5,
            max_ttl: 1.5,
            scale: Vec3::splat(0.6),
            color: [0.68, 1.0, 0.86, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert!(
            (sim.world.troopers[4].shield - (65.0 - 20.0 * 1.45)).abs() < 1e-2,
            "Ion Disruptor SMG must deal +45% vs shields (sh={})",
            sim.world.troopers[4].shield
        );
        assert!(
            sim.world.troopers[4].shield_regen_delay >= 5.5,
            "MK III Ion Disruptor SMG must stall shield regen by +2.5s (delay={})",
            sim.world.troopers[4].shield_regen_delay
        );
        sim.world.troopers[4].alive = false;
        sim.world.troopers[4].respawn_timer = 999.0;

        // 6. MK III Kill Perks: Breacher Rapid Vent (-35% heat), Jet Aerial Surge (+35% jet_fuel),
        //    Infiltrator Phantom Reset (-50% cloak CD), Disruptor Pistol Ambush HS Shield Bypass
        let spawn_kill_shot = |sim: &mut Simulation, wid: u8, flags: u8, head: bool| {
            let tx = base.x;
            let tz = base.z - 5.0;
            let ty = sim.world.ground_support_y(tx, tz);
            let tpos = Vec3::new(tx, ty, tz);
            {
                let t = &mut sim.world.troopers[5];
                t.alive = true;
                t.faction = Faction::Dominion;
                t.apply_class(InfantryClass::Trooper);
                t.spawn_invuln_timer = 0.0;
                t.position = tpos;
                t.velocity = Vec3::ZERO;
                t.shield = if head { 40.0 } else { 0.0 };
                t.health = if head { 60.0 } else { 15.0 };
            }
            let y_off = if head { 1.62 } else { 1.05 };
            sim.world.projectiles.clear();
            sim.world.spawn_projectile(Projectile {
                position: tpos + Vec3::new(0.0, y_off, 1.5),
                origin: tpos + Vec3::new(0.0, y_off, 1.5),
                velocity: Vec3::new(0.0, 0.0, -340.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::WeaponShot {
                    weapon_id: wid,
                    tier: 2,
                    bounces_left: 0,
                    pierce_left: 0,
                    flags,
                    last_hit_id: u8::MAX,
                },
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: 50.0,
                splash_radius: 0.0,
                ttl: 1.5,
                max_ttl: 1.5,
                scale: Vec3::splat(0.6),
                color: [1.0, 0.8, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &idle);
        };

        // 6a. Breacher Carbine MK III: vents 35% weapon heat on kill
        sim.world.player_mut().weapon_heat = 0.70;
        spawn_kill_shot(&mut sim, 1, weapons::FLAG_MK3_RAPID_VENT, false);
        assert!(
            sim.world.player().weapon_heat <= 0.36,
            "MK III Breacher kill must vent 35% weapon heat (got {})",
            sim.world.player().weapon_heat
        );

        // 6b. Jet Twin Pulse Blasters MK III: restores +35% jet_fuel on kill
        sim.try_select_class(InfantryClass::Jet, true);
        sim.world.player_mut().jet_fuel = 0.25;
        spawn_kill_shot(&mut sim, 8, weapons::FLAG_MK3_AERIAL_SURGE, false);
        assert!(
            sim.world.player().jet_fuel >= 0.59,
            "MK III Jet Twin Pulse kill must restore +35% jet_fuel (got {})",
            sim.world.player().jet_fuel
        );

        // 6c. Infiltrator Suppressed SMG MK III: ambush kill refunds 50% cloak CD & stays stealthy
        sim.try_select_class(InfantryClass::Infiltrator, true);
        sim.world.player_mut().last_loud_fire_timer = 0.0;
        sim.world.player_mut().fire_cooldown = 0.0;
        sim.step(1.0 / 60.0, &fire_tap);
        assert_eq!(
            sim.world.player().last_loud_fire_timer,
            0.0,
            "Suppressed SMG must NOT trigger loud gunfire alert timer"
        );
        sim.world.player_mut().secondary_cooldown = 8.0;
        spawn_kill_shot(
            &mut sim,
            10,
            weapons::FLAG_AMBUSH | weapons::FLAG_MK3_PHANTOM_RESET,
            false,
        );
        assert!(
            sim.world.player().secondary_cooldown <= 4.1,
            "MK III Suppressed SMG ambush kill must refund 50% cloak CD (got {})",
            sim.world.player().secondary_cooldown
        );

        // 6d. Disruptor Pistol MK III: ambush headshot bypasses personal shield directly to HP
        spawn_kill_shot(
            &mut sim,
            11,
            weapons::FLAG_AMBUSH | weapons::FLAG_SHIELD_BYPASS_HS,
            true,
        );
        assert!(
            !sim.world.troopers[5].alive && (sim.world.troopers[5].shield - 40.0).abs() < 1e-3,
            "MK III Disruptor Pistol ambush headshot must bypass shield directly to HP (alive={}, sh={})",
            sim.world.troopers[5].alive,
            sim.world.troopers[5].shield
        );
    }

    #[test]
    fn prd033_mastery_upgrade_progression_redeploy_toggle_and_ai_variety_work() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;

        // AI troopers spawn with a mix of Primary A and Primary B variants
        let has_ai_a = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .any(|t| t.weapon_variant == WeaponVariant::PrimaryA);
        let has_ai_b = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .any(|t| t.weapon_variant == WeaponVariant::PrimaryB);
        assert!(
            has_ai_a && has_ai_b,
            "AI must field both Primary A and Primary B"
        );

        // Mastery progression: 249 -> 250 (MK II) and 599 -> 600 (MK III) emit one-shot golden alerts
        sim.try_select_class(InfantryClass::Heavy, true);
        sim.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
        sim.class_mastery[InfantryClass::Heavy as usize] = 249;
        sim.player_score = 249;
        let mut sounds = Vec::new();
        sim.player_score = 250;
        sim.sync_class_mastery(249, &mut sounds);
        assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk2);
        assert_eq!(
            sim.upgrade_alert_text,
            "WEAPON UPGRADED // MK II ROTARY CHAINGUN"
        );
        assert!(
            sounds
                .iter()
                .any(|c| c.event == SoundEvent::CaptureComplete && c.pitch_mul > 1.2),
            "crossing MK II must emit celebratory chime"
        );

        sounds.clear();
        sim.class_mastery[InfantryClass::Heavy as usize] = 599;
        sim.player_score = 600;
        sim.sync_class_mastery(599, &mut sounds);
        assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk3);
        assert_eq!(
            sim.upgrade_alert_text,
            "ELITE AWARD // MK III ROTARY CHAINGUN"
        );
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap.hud.combat_alerts.iter().any(|a| {
            a.severity == AlertSeverity::Award && a.text == "ELITE AWARD // MK III ROTARY CHAINGUN"
        }));

        // Mastery persists across death & respawn
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 0.0;

        // Redeployment [R] hotkey and click hit-testing toggle Primary A/B cleanly
        let mut press_r = InputState::default();
        press_r.set_key(Key::R, true);
        sim.step(1.0 / 60.0, &press_r);
        assert_eq!(
            sim.active_weapon_variant(InfantryClass::Heavy),
            WeaponVariant::PrimaryB
        );

        let layout = respawn_layout::RespawnLayout::from_screen(1920.0, 1080.0);
        let mut click_a = InputState {
            window_width: 1920,
            window_height: 1080,
            mouse_pos: layout.weapon_btn_a.center() * layout.scale,
            ..InputState::default()
        };
        click_a.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_a);
        assert_eq!(
            sim.active_weapon_variant(InfantryClass::Heavy),
            WeaponVariant::PrimaryA
        );

        sim.respawn_player();
        assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk3);
        assert_eq!(sim.world.player().weapon_variant, WeaponVariant::PrimaryA);

        // Live [R] swap at friendly Command Post when weapon heat is cool
        let cp0 = sim.world.command_posts[0].position;
        sim.world.command_posts[0].owner = Faction::Vanguard;
        sim.world.player_mut().position = cp0;
        sim.world.player_mut().weapon_heat = 0.0;
        sim.step(1.0 / 60.0, &press_r);
        assert_eq!(
            sim.active_weapon_variant(InfantryClass::Heavy),
            WeaponVariant::PrimaryB
        );

        // Rematch resets mastery cleanly to MK I
        sim.reset_match();
        assert_eq!(sim.class_mastery, [0; 6]);
        assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk1);
    }

    #[test]
    fn prd033_visual_verification_scenes_build_and_optionally_render_pngs() {
        let out_dir = std::env::var("CAPTURE_PRD033_DIR").ok();
        let tel = TelemetrySnapshot::default();
        let idle = InputState::default();

        // Scene 1: Redeployment screen showing 2-Primary Weapon Toggle + MK III Heavy badge
        let mut sim1 = Simulation::new(42);
        sim1.game_phase = GamePhase::Playing;
        for _ in 0..90 {
            sim1.step(1.0 / 60.0, &idle);
        }
        sim1.player_score = 820;
        sim1.unlocked_jet = true;
        sim1.unlocked_infiltrator = true;
        sim1.class_mastery = [310, 650, 260, 620, 440, 120];
        sim1.selected_class = InfantryClass::Heavy;
        sim1.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
        sim1.game_phase = GamePhase::Respawn;
        sim1.world.player_mut().alive = false;
        sim1.world.player_mut().respawn_timer = 0.0;
        let snap1 = sim1.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap1.hud.game_phase, GamePhase::Respawn);
        assert_eq!(snap1.hud.weapon_tier, AwardTier::Mk3);

        // Scene 2: Heavy MK III Rotary Chaingun in active firefight with gold tracers,
        //          reticle Spool arc, MK III gold HUD badge, and ELITE AWARD golden alert
        let mut sim2 = Simulation::new(42);
        sim2.game_phase = GamePhase::Playing;
        sim2.cursor_locked = true;
        sim2.player_score = 640;
        sim2.unlocked_jet = true;
        sim2.class_mastery[InfantryClass::Heavy as usize] = 640;
        sim2.try_select_class(InfantryClass::Heavy, true);
        sim2.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
        for _ in 0..60 {
            sim2.step(1.0 / 60.0, &idle);
        }
        let cp_center = sim2.world.command_posts[sim2.world.map.center_cp_idx()].position;
        let ppos = Vec3::new(
            cp_center.x - 14.0,
            sim2.world
                .ground_support_y(cp_center.x - 14.0, cp_center.z - 14.0),
            cp_center.z - 14.0,
        );
        let aim_dir = (Vec3::new(cp_center.x + 16.0, ppos.y + 1.4, cp_center.z + 6.0)
            - (ppos + Vec3::new(0.0, 1.62, 0.0)))
        .normalize_or_zero();
        let yaw = (-aim_dir.x).atan2(-aim_dir.z);
        {
            let p = sim2.world.player_mut();
            p.position = ppos;
            p.yaw = yaw;
            p.legs_yaw = yaw;
            p.pitch = 0.02;
            p.weapon_heat = 0.56;
            p.spool_frac = 0.88;
            p.muzzle_flash_timer = 0.04;
            p.recoil_timer = 0.08;
        }
        sim2.upgrade_alert_text = "ELITE AWARD // MK III ROTARY CHAINGUN";
        sim2.upgrade_alert_timer = 3.2;
        let muzzle = sim2.world.player().eye_pos() + sim2.world.player().right_horizontal() * 0.24;
        for step in 0..4 {
            let off = 4.0 + (step as f32) * 7.5;
            sim2.world.spawn_projectile(Projectile {
                position: muzzle + aim_dir * off,
                origin: muzzle,
                velocity: aim_dir * 245.0,
                faction: Faction::Vanguard,
                kind: ProjectileKind::WeaponShot {
                    weapon_id: 2,
                    tier: 2,
                    bounces_left: 0,
                    pierce_left: 0,
                    flags: 0,
                    last_hit_id: u8::MAX,
                },
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: 19.0,
                splash_radius: 0.0,
                ttl: 1.5,
                max_ttl: 1.8,
                scale: Vec3::new(0.9, 0.9, 1.8),
                color: [1.0, 0.78, 0.20, 1.0],
                homing_target: None,
            });
        }
        let snap2 = sim2.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap2.hud.weapon_tier, AwardTier::Mk3);
        assert!(snap2.hud.weapon_charge_is_spool && snap2.hud.weapon_charge > 0.8);

        if let Some(dir) = out_dir {
            let dir_path = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir_path);
            for (name, sim_ref, snap) in [
                ("redeploy_weapon_toggle.png", &sim1, &snap1),
                ("weapons_mk3_hud.png", &sim2, &snap2),
            ] {
                let meshes = crate::procgen::build_all_meshes(&sim_ref.world.map);
                let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
                renderer.upload_meshes(&meshes);
                renderer.render_to_png(snap, &dir_path.join(name)).unwrap();
            }
        }
    }

    #[test]
    fn prd032_no_passive_auto_lock_and_dumb_fire_across_fighter_tank_and_infantry() {
        let idle = InputState::default();

        // 1. Starfighter: 2 seconds facing enemy fighter directly ahead WITHOUT [X] -> zero passive lock + dumb-fire missile + zero off-axis laser snap
        let mut sim = Simulation::new(3201);
        sim.game_phase = GamePhase::Playing;
        let p_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let e_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Dominion && s.alive)
            .unwrap();
        let ship_id = sim.world.starfighters[p_idx].id;
        sim.world.player_mut().in_ship_id = Some(ship_id);
        let p_pos = Vec3::new(0.0, 900.0, 0.0);
        {
            let s = &mut sim.world.starfighters[p_idx];
            s.pilot = PilotKind::Player;
            s.position = p_pos;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
            s.throttle = 0.0;
            s.yaw = 0.0;
            s.pitch = 0.0;
            s.rotation = Quat::IDENTITY;
            s.locked_target = None;
            s.missile_lock = 0.0;
            s.missile_cooldown = 0.0;
            s.fire_cooldown = 0.0;
        }
        for _ in 0..120 {
            let cur_p = sim.world.starfighters[p_idx].position;
            {
                let e = &mut sim.world.starfighters[e_idx];
                e.alive = true;
                e.position = cur_p + Vec3::new(0.0, 0.0, -320.0);
                e.velocity = Vec3::ZERO;
            }
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(sim.active_locked_target(), None);
        assert_eq!(sim.active_lock_progress(), 0.0);
        assert!(sim.world.starfighters[p_idx].locked_target.is_none());
        assert_eq!(sim.world.starfighters[p_idx].missile_lock, 0.0);

        // Fire [Q] missile without lock -> MUST launch dumb-fire (homing_target == None)
        sim.world.projectiles.clear();
        let mut fire_q = InputState::default();
        fire_q.set_key(Key::Q, true);
        sim.step(1.0 / 60.0, &fire_q);
        let msl = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
            .expect("Starfighter [Q] should fire concussion missile");
        assert_eq!(
            msl.homing_target, None,
            "Unlocked Starfighter missile must fire dumb-fire!"
        );

        // Verify twin lasers fire along boresight ray with zero off-axis snap toward an enemy 10 deg off-axis
        sim.world.projectiles.clear();
        sim.world.starfighters[p_idx].fire_cooldown = 0.0;
        sim.world.starfighters[p_idx].yaw = 0.0;
        sim.world.starfighters[p_idx].pitch = 0.0;
        sim.world.starfighters[p_idx].yaw_rate = 0.0;
        sim.world.starfighters[p_idx].pitch_rate = 0.0;
        sim.world.starfighters[p_idx].rotation = Quat::IDENTITY;
        let off_pos = sim.world.starfighters[p_idx].position + Vec3::new(55.0, 0.0, -300.0);
        sim.world.starfighters[e_idx].position = off_pos;
        let mut fire_f = InputState::default();
        fire_f.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &fire_f);
        let lasers: Vec<&Projectile> = sim
            .world
            .projectiles
            .iter()
            .filter(|p| p.kind == ProjectileKind::FighterLaser && p.owner_is_player)
            .collect();
        assert_eq!(lasers.len(), 2);
        let avg_dir = (lasers[0].velocity.normalize_or_zero()
            + lasers[1].velocity.normalize_or_zero())
        .normalize_or_zero();
        let boresight = sim.world.starfighters[p_idx].rotation.forward();
        assert!(
            avg_dir.dot(boresight) > 0.9995,
            "Starfighter lasers must fire along actual boresight without off-axis snap, dot={}",
            avg_dir.dot(boresight)
        );

        // 2. Hover Tank: 2 seconds facing enemy Hover Tank WITHOUT [X] -> zero passive lock & dumb-fire [Q]
        let mut sim_t = Simulation::new(3202);
        sim_t.game_phase = GamePhase::Playing;
        for t in sim_t.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let vt_idx = sim_t
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
            .unwrap();
        let dt_idx = sim_t
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        let vt_id = sim_t.world.hover_tanks[vt_idx].id;
        let base_xz = sim_t.world.command_posts[2].position;
        let p_y = sim_t.world.ground_support_y(base_xz.x, base_xz.z) + 1.45;
        let e_y = sim_t.world.ground_support_y(base_xz.x, base_xz.z - 55.0) + 1.45;
        sim_t.world.player_mut().in_tank_id = Some(vt_id);
        {
            let vt = &mut sim_t.world.hover_tanks[vt_idx];
            vt.pilot = PilotKind::Player;
            vt.position = Vec3::new(base_xz.x, p_y, base_xz.z);
            vt.yaw = 0.0;
            vt.turret_yaw = 0.0;
            vt.turret_pitch = 0.0;
            vt.fire_cooldown = 0.0;
            vt.coax_cooldown = 0.0;
        }
        {
            let dt = &mut sim_t.world.hover_tanks[dt_idx];
            dt.alive = true;
            dt.pilot = PilotKind::Parked;
            dt.position = Vec3::new(base_xz.x, e_y, base_xz.z - 55.0);
        }
        for _ in 0..120 {
            sim_t.step(1.0 / 60.0, &idle);
        }
        assert_eq!(sim_t.active_locked_target(), None);
        assert_eq!(sim_t.active_lock_progress(), 0.0);
        sim_t.world.projectiles.clear();
        sim_t.step(1.0 / 60.0, &fire_q);
        assert!(
            sim_t
                .world
                .projectiles
                .iter()
                .filter(|p| p.owner_is_player)
                .all(|p| p.homing_target.is_none()),
            "Unlocked Hover Tank secondary must fire dumb-fire with zero homing!"
        );

        // 3. Infantry (Heavy & Jet): 2 seconds facing enemy tank WITHOUT [X] -> zero passive lock & dumb-fire rockets
        for cls in [InfantryClass::Heavy, InfantryClass::Jet] {
            let mut sim_i = Simulation::new(3203);
            sim_i.game_phase = GamePhase::Playing;
            sim_i.unlocked_jet = true;
            sim_i.selected_class = cls;
            for t in sim_i.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            let cp = sim_i.world.command_posts[2].position;
            let py = sim_i.world.ground_support_y(cp.x, cp.z);
            let ey = sim_i.world.ground_support_y(cp.x, cp.z - 42.0) + 1.45;
            {
                let p = sim_i.world.player_mut();
                p.apply_class(cls);
                p.position = Vec3::new(cp.x, py, cp.z);
                p.yaw = 0.0;
                p.pitch = 0.0;
                p.secondary_cooldown = 0.0;
            }
            let dti = sim_i
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Dominion)
                .unwrap();
            sim_i.world.hover_tanks[dti].alive = true;
            sim_i.world.hover_tanks[dti].pilot = PilotKind::Parked;
            sim_i.world.hover_tanks[dti].position = Vec3::new(cp.x, ey, cp.z - 42.0);
            for _ in 0..120 {
                sim_i.step(1.0 / 60.0, &idle);
            }
            assert_eq!(sim_i.active_locked_target(), None);
            assert_eq!(sim_i.active_lock_progress(), 0.0);
            sim_i.world.projectiles.clear();
            sim_i.step(1.0 / 60.0, &fire_q);
            let rocket = sim_i
                .world
                .projectiles
                .iter()
                .find(|p| {
                    p.owner_is_player
                        && matches!(p.kind, ProjectileKind::Rocket | ProjectileKind::EmpRocket)
                })
                .expect("Heavy/Jet [Q] should fire rocket");
            assert_eq!(
                rocket.homing_target, None,
                "Unlocked {cls:?} rocket must fire dumb-fire!"
            );
        }
    }

    #[test]
    fn pause_and_endgame_main_menu_navigation_hotkeys_and_button_clicks_work() {
        use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype, MapSize, WeatherKind};
        let custom_ovr = MapOverrides {
            biome: Some(BiomeId::CryoTundra),
            archetype: Some(MapArchetype::CalderaBasin),
            building_density: Some(BuildingDensity::Outdoor),
            map_size: Some(MapSize::Large),
            weather: Some(WeatherKind::Blizzard),
            ..MapOverrides::default()
        };
        let mut sim = Simulation::new_with_overrides(731, custom_ovr);
        sim.look_sensitivity = 1.6;
        sim.sens_step = 6;
        sim.invert_flight_pitch = true;
        sim.show_telemetry = true;

        // Deploy into Playing, dirty state, pause, then press [M] -> Title
        sim.game_phase = GamePhase::Playing;
        sim.map_expanded = true;
        sim.selected_spawn_cp = 2;
        sim.player_score = 450;
        sim.vanguard_tickets = 92;
        sim.control_alert_text = "TEST ALERT";
        sim.control_alert_timer = 2.0;

        let mut pause = InputState::default();
        pause.set_key(Key::P, true);
        sim.step(1.0 / 60.0, &pause);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert!(!sim.map_expanded);

        // Clicking outside all Pause buttons does NOT accidentally unpause
        let mut stray_click = InputState {
            window_width: 2560,
            window_height: 1440,
            mouse_pos: Vec2::new(20.0, 20.0),
            ..InputState::default()
        };
        stray_click.set_mouse_left(true);
        sim.step(1.0 / 60.0, &stray_click);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert_eq!(sim.hovered_menu_btn, None);

        // [M] hotkey in Paused -> Title preserving seed, overrides & user preferences
        let mut press_m = InputState::default();
        press_m.set_key(Key::M, true);
        let (cues, eng) = sim.step(1.0 / 60.0, &press_m);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(cues.is_empty());
        assert!(eng.muted, "Title phase must mute continuous combat audio");
        assert!(!sim.cursor_locked);
        assert!(!sim.map_expanded);
        assert_eq!(sim.selected_spawn_cp, 0);
        assert_eq!(sim.player_score, 0);
        assert_eq!(sim.vanguard_tickets, sim.starting_tickets);
        assert_eq!(sim.dominion_tickets, sim.starting_tickets);
        assert_eq!(sim.control_alert_timer, 0.0);
        assert_eq!(sim.world.seed, 731);
        assert_eq!(sim.world.map.biome, BiomeId::CryoTundra);
        assert_eq!(sim.world.map.archetype, MapArchetype::CalderaBasin);
        assert_eq!(sim.world.map.building_density, BuildingDensity::Outdoor);
        assert_eq!(sim.world.map.map_size, MapSize::Large);
        assert_eq!(sim.world.map.weather, WeatherKind::Blizzard);
        assert!((sim.look_sensitivity - 1.6).abs() < 1e-4);
        assert!(sim.invert_flight_pitch);
        assert!(sim.show_telemetry);

        // Mouse hover + click on Pause MAIN MENU button at Retina 2560x1440
        sim.game_phase = GamePhase::Paused;
        let pl = menu_layout::PauseMenuLayout::from_screen(2560.0, 1440.0);
        let hover_menu = InputState {
            window_width: 2560,
            window_height: 1440,
            mouse_pos: pl.button_center_px(menu_layout::PauseButton::MainMenu),
            ..InputState::default()
        };
        sim.step(1.0 / 60.0, &hover_menu);
        assert_eq!(
            sim.hovered_menu_btn,
            Some(menu_layout::PauseButton::MainMenu as u8)
        );
        let mut click_menu = hover_menu;
        click_menu.set_mouse_left(true);
        let (_, eng_title) = sim.step(1.0 / 60.0, &click_menu);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(eng_title.muted);
        assert_eq!(sim.world.seed, 731);

        // Mouse click on Pause RESTART MATCH button -> Playing with incremented seed & click fire guard
        sim.game_phase = GamePhase::Paused;
        let pre_seed = sim.world.seed;
        let mut click_restart = InputState {
            window_width: 2560,
            window_height: 1440,
            mouse_pos: pl.button_center_px(menu_layout::PauseButton::Restart),
            ..InputState::default()
        };
        click_restart.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_restart);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert_eq!(sim.world.seed, pre_seed.wrapping_add(1));
        assert!(sim.world.player().fire_cooldown >= 0.14);

        // End-of-Match (Victory AND Defeat): [M], [Esc], click MAIN MENU -> Title; [Enter], [R], click REMATCH -> Playing
        let el = menu_layout::EndgameLayout::from_screen(2560.0, 1440.0);
        for end_phase in [GamePhase::Victory, GamePhase::Defeat] {
            // Clicking outside buttons stays in endgame
            sim.game_phase = end_phase;
            let mut dead_click = InputState {
                window_width: 2560,
                window_height: 1440,
                mouse_pos: Vec2::new(16.0, 16.0),
                ..InputState::default()
            };
            dead_click.set_mouse_left(true);
            sim.step(1.0 / 60.0, &dead_click);
            assert_eq!(sim.game_phase, end_phase);

            // [M] -> Title
            sim.game_phase = end_phase;
            let seed_keep = sim.world.seed;
            let mut k_m = InputState::default();
            k_m.set_key(Key::M, true);
            let (_, eng_m) = sim.step(1.0 / 60.0, &k_m);
            assert_eq!(sim.game_phase, GamePhase::Title);
            assert!(eng_m.muted);
            assert_eq!(sim.world.seed, seed_keep);

            // [Esc] -> Title
            sim.game_phase = end_phase;
            let mut k_esc = InputState::default();
            k_esc.set_key(Key::Escape, true);
            sim.step(1.0 / 60.0, &k_esc);
            assert_eq!(sim.game_phase, GamePhase::Title);

            // Hover & click MAIN MENU button -> Title
            sim.game_phase = end_phase;
            let hov_end_menu = InputState {
                window_width: 2560,
                window_height: 1440,
                mouse_pos: el.button_center_px(menu_layout::EndgameButton::MainMenu),
                ..InputState::default()
            };
            sim.step(1.0 / 60.0, &hov_end_menu);
            assert_eq!(
                sim.hovered_menu_btn,
                Some(menu_layout::EndgameButton::MainMenu as u8)
            );
            let mut clk_end_menu = hov_end_menu;
            clk_end_menu.set_mouse_left(true);
            sim.step(1.0 / 60.0, &clk_end_menu);
            assert_eq!(sim.game_phase, GamePhase::Title);

            // [Enter] -> fresh Rematch
            sim.game_phase = end_phase;
            let s0 = sim.world.seed;
            let mut k_ent = InputState::default();
            k_ent.set_key(Key::Enter, true);
            sim.step(1.0 / 60.0, &k_ent);
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert_eq!(sim.world.seed, s0.wrapping_add(1));

            // [R] -> fresh Rematch
            sim.game_phase = end_phase;
            let s1 = sim.world.seed;
            let mut k_r = InputState::default();
            k_r.set_key(Key::R, true);
            sim.step(1.0 / 60.0, &k_r);
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert_eq!(sim.world.seed, s1.wrapping_add(1));

            // Hover & click REMATCH button -> fresh Rematch with click fire guard
            sim.game_phase = end_phase;
            let s2 = sim.world.seed;
            let hov_rem = InputState {
                window_width: 2560,
                window_height: 1440,
                mouse_pos: el.button_center_px(menu_layout::EndgameButton::Rematch),
                ..InputState::default()
            };
            sim.step(1.0 / 60.0, &hov_rem);
            assert_eq!(
                sim.hovered_menu_btn,
                Some(menu_layout::EndgameButton::Rematch as u8)
            );
            let mut clk_rem = hov_rem;
            clk_rem.set_mouse_left(true);
            sim.step(1.0 / 60.0, &clk_rem);
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert_eq!(sim.world.seed, s2.wrapping_add(1));
            assert!(sim.world.player().fire_cooldown >= 0.14);
        }
    }

    #[test]
    fn title_deploy_resets_match_cleanly_with_fresh_cp_anchored_ai_spawns() {
        use crate::terrain_math::{
            BiomeId, BuildingDensity, IndoorLayoutKind, MapArchetype, MapSize, WeatherKind,
        };
        let configs = [
            (
                42u64,
                MapOverrides {
                    biome: Some(BiomeId::CryoTundra),
                    archetype: Some(MapArchetype::TwinRidges),
                    building_density: Some(BuildingDensity::Mixed),
                    map_size: Some(MapSize::Medium),
                    weather: Some(WeatherKind::Blizzard),
                    ..MapOverrides::default()
                },
                false,
            ),
            (
                909u64,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    indoor_layout: Some(IndoorLayoutKind::RingComplex),
                    map_size: Some(MapSize::Medium),
                    ..MapOverrides::default()
                },
                true,
            ),
        ];

        for (seed, ovr, click_deploy) in configs {
            let mut sim = Simulation::new_with_overrides(seed, ovr);
            assert_eq!(sim.game_phase, GamePhase::Title);
            let preview_biome = sim.world.map.biome;
            let preview_arch = sim.world.map.archetype;
            let preview_dens = sim.world.map.building_density;
            let preview_size = sim.world.map.map_size;
            let preview_weather = sim.world.map.weather;
            let preview_layout = sim.world.map.indoor_layout;

            // Advance live Title screen preview for 12 seconds (720 ticks) so AIs run away & fight
            let idle = InputState::default();
            for _ in 0..720 {
                sim.step(1.0 / 60.0, &idle);
            }
            assert_eq!(sim.game_phase, GamePhase::Title);
            assert!(sim.time >= 11.9);

            // Confirm preview AIs actually marched far away from their owned CPs during Title
            let max_preview_dist = sim
                .world
                .troopers
                .iter()
                .filter(|t| !t.is_player && t.alive && t.cruiser_home.is_none())
                .map(|t| {
                    sim.world
                        .command_posts
                        .iter()
                        .filter(|cp| cp.spec.initial_faction == t.faction)
                        .map(|cp| (t.position - cp.position).xz().length())
                        .fold(f32::INFINITY, f32::min)
                })
                .fold(0.0f32, f32::max);
            assert!(
                max_preview_dist > 25.0,
                "seed {seed}: preview battle on Title must advance AIs away from home CPs (max={max_preview_dist:.1}m)"
            );

            // Deploy from Title -> Playing (Enter or Click on Deploy button)
            let mut deploy = InputState {
                window_width: 1280,
                window_height: 720,
                ..InputState::default()
            };
            if click_deploy {
                let tl = menu_layout::TitleLayout::from_screen(1280.0, 720.0);
                deploy.mouse_pos = tl.button_center_px(menu_layout::TitleButton::Deploy);
                deploy.set_mouse_left(true);
            } else {
                deploy.set_key(Key::Enter, true);
            }
            let (cues, eng) = sim.step(1.0 / 60.0, &deploy);
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert!(cues.is_empty());
            assert!(!eng.muted);

            // Exact previewed seed & map config preserved; match state freshly reset
            assert_eq!(sim.world.seed, seed);
            assert_eq!(sim.world.map.biome, preview_biome);
            assert_eq!(sim.world.map.archetype, preview_arch);
            assert_eq!(sim.world.map.building_density, preview_dens);
            assert_eq!(sim.world.map.map_size, preview_size);
            assert_eq!(sim.world.map.weather, preview_weather);
            assert_eq!(sim.world.map.indoor_layout, preview_layout);
            assert_eq!(sim.vanguard_tickets, sim.starting_tickets);
            assert_eq!(sim.dominion_tickets, sim.starting_tickets);
            assert_eq!(sim.player_score, 0);
            assert_eq!(sim.time, 0.0);

            for cp in &sim.world.command_posts {
                assert_eq!(cp.owner, cp.spec.initial_faction);
            }

            // Every alive ground AI trooper starts freshly within <= 16m of one of its faction's
            // owned starting Command Posts with zero structure overlap!
            let mut ground_ai_count = 0usize;
            let mut marine_count = 0usize;
            let mut cp_spawn_hits = vec![0usize; sim.world.command_posts.len()];
            for (ti, t) in sim.world.troopers.iter().enumerate() {
                if t.is_player {
                    continue;
                }
                if t.cruiser_home.is_some() {
                    marine_count += 1;
                    assert!(t.alive);
                    continue;
                }
                ground_ai_count += 1;
                assert!(
                    t.alive,
                    "seed {seed}: ground AI trooper {ti} must start alive"
                );
                assert!(
                    !sim.world.overlaps_any_structure(t.position, 0.35, 1.85),
                    "seed {seed}: ground AI trooper {ti} overlaps structure at {:?}",
                    t.position
                );
                let mut best_cp = None;
                let mut best_d = f32::INFINITY;
                for (ci, cp) in sim.world.command_posts.iter().enumerate() {
                    if cp.owner == t.faction {
                        let d = (t.position - cp.position).xz().length();
                        if d < best_d {
                            best_d = d;
                            best_cp = Some(ci);
                        }
                    }
                }
                let ci = best_cp.expect("faction must own at least one starting CP");
                cp_spawn_hits[ci] += 1;
                assert!(
                    best_d <= 16.0,
                    "seed {seed}: ground AI trooper {ti} ({:?}) spawned {:.1}m from nearest owned CP (expected <= 16m)",
                    t.faction,
                    best_d
                );
            }
            let exp_roster = crate::world::roster_for_size(
                sim.world.map.map_size,
                sim.world.arch.is_indoor_base,
            );
            assert_eq!(ground_ai_count, exp_roster.ground_ai_per_side * 2);
            assert_eq!(marine_count, exp_roster.cruiser_marines_per_ship * 2);
            // Verify every faction-owned starting CP received troopers (round-robin distribution)
            for (ci, cp) in sim.world.command_posts.iter().enumerate() {
                if cp.owner != Faction::Neutral {
                    assert!(
                        cp_spawn_hits[ci] > 0,
                        "seed {seed}: owned starting CP {ci} ({:?}) must receive initial AI troopers",
                        cp.owner
                    );
                }
            }
        }
    }

    #[test]
    fn prd032_manual_x_designation_cycling_clearing_and_infiltrator_stealth() {
        let mut press_x = InputState::default();
        press_x.set_key(Key::X, true);

        // 1. Starfighter: closest-to-crosshair selection, cycling to second hostile, and clearing on empty sky
        let mut sim = Simulation::new(3204);
        sim.game_phase = GamePhase::Playing;
        let p_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let dom_ships: Vec<usize> = sim
            .world
            .starfighters
            .iter()
            .enumerate()
            .filter(|(_, s)| s.faction == Faction::Dominion)
            .map(|(i, _)| i)
            .collect();
        assert!(dom_ships.len() >= 2);
        let a_idx = dom_ships[0];
        let b_idx = dom_ships[1];
        let a_id = sim.world.starfighters[a_idx].id;
        let b_id = sim.world.starfighters[b_idx].id;

        // Move all other Dominion ships & tanks far away so only A and B are in the 20-deg forward cone
        for (i, s) in sim.world.starfighters.iter_mut().enumerate() {
            if i != p_idx && i != a_idx && i != b_idx {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
        }
        for t in &mut sim.world.hover_tanks {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let ship_id = sim.world.starfighters[p_idx].id;
        sim.world.player_mut().in_ship_id = Some(ship_id);
        let origin = Vec3::new(0.0, 1200.0, 0.0);
        {
            let s = &mut sim.world.starfighters[p_idx];
            s.pilot = PilotKind::Player;
            s.position = origin;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
            s.throttle = 0.0;
            s.yaw = 0.0;
            s.pitch = 0.0;
            s.rotation = Quat::IDENTITY;
        }
        // Place A at ~1.9 deg off-axis, B at ~11.3 deg off-axis (both within 20 deg cone)
        sim.world.starfighters[a_idx].alive = true;
        sim.world.starfighters[a_idx].position = origin + Vec3::new(10.0, 0.0, -300.0);
        sim.world.starfighters[a_idx].velocity = Vec3::ZERO;
        sim.world.starfighters[b_idx].alive = true;
        sim.world.starfighters[b_idx].position = origin + Vec3::new(60.0, 0.0, -300.0);
        sim.world.starfighters[b_idx].velocity = Vec3::ZERO;

        // First [X]: designates closest-to-crosshair hostile A + plays designation ping
        let (ev1, _) = sim.step(1.0 / 60.0, &press_x);
        assert_eq!(
            sim.active_locked_target(),
            Some(LockTarget::Starfighter(a_id))
        );
        assert!(
            ev1.iter()
                .any(|c| c.event == SoundEvent::CaptureTick && (c.pitch_mul - 1.18).abs() < 0.05)
        );

        // Second [X]: cycles to second hostile B in the cone
        sim.world.starfighters[a_idx].position =
            sim.world.starfighters[p_idx].position + Vec3::new(10.0, 0.0, -300.0);
        sim.world.starfighters[b_idx].position =
            sim.world.starfighters[p_idx].position + Vec3::new(60.0, 0.0, -300.0);
        sim.step(1.0 / 60.0, &press_x);
        assert_eq!(
            sim.active_locked_target(),
            Some(LockTarget::Starfighter(b_id))
        );

        // Turn to face empty sky (yaw = PI, facing +Z) and press [X] -> clears lock cleanly!
        {
            let s = &mut sim.world.starfighters[p_idx];
            s.yaw = PI;
            s.rotation = Quat::from_euler_yxz(PI, 0.0, 0.0);
        }
        sim.step(1.0 / 60.0, &press_x);
        assert_eq!(sim.active_locked_target(), None);
        assert_eq!(sim.active_lock_progress(), 0.0);

        // 2. Infantry: cloaked enemy Infiltrator (> 8 m) cannot be locked via [X] and drops lock upon cloaking
        let mut sim_i = Simulation::new(3205);
        sim_i.game_phase = GamePhase::Playing;
        let cp = sim_i.world.command_posts[2].position;
        let py = sim_i.world.ground_support_y(cp.x, cp.z);
        let ey = sim_i.world.ground_support_y(cp.x, cp.z - 28.0);
        {
            let p = sim_i.world.player_mut();
            p.position = Vec3::new(cp.x, py, cp.z);
            p.yaw = 0.0;
            p.pitch = 0.0;
        }
        let enemy_idx = sim_i
            .world
            .troopers
            .iter()
            .position(|t| !t.is_player && t.faction == Faction::Dominion)
            .unwrap();
        let enemy_id = sim_i.world.troopers[enemy_idx].id;
        for (i, t) in sim_i.world.troopers.iter_mut().enumerate() {
            if i != 0 && i != enemy_idx {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
        }
        for tank in &mut sim_i.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        {
            let e = &mut sim_i.world.troopers[enemy_idx];
            e.alive = true;
            e.apply_class(InfantryClass::Infiltrator);
            e.position = Vec3::new(cp.x, ey, cp.z - 28.0);
            e.cloak_timer = 5.0; // Cloaked at 28 m (> 8 m)
        }
        sim_i.step(1.0 / 60.0, &press_x);
        assert_eq!(
            sim_i.active_locked_target(),
            None,
            "Cloaked enemy Infiltrator (> 8 m) must NOT be lockable via [X]"
        );

        // Uncloak -> [X] locks the enemy trooper
        sim_i.world.troopers[enemy_idx].cloak_timer = 0.0;
        sim_i.world.troopers[enemy_idx].position = Vec3::new(cp.x, ey, cp.z - 28.0);
        sim_i.step(1.0 / 60.0, &press_x);
        assert_eq!(
            sim_i.active_locked_target(),
            Some(LockTarget::Trooper(enemy_id))
        );

        // Re-cloak at 28 m -> next tick drops lock immediately!
        sim_i.world.troopers[enemy_idx].cloak_timer = 5.0;
        sim_i.step(1.0 / 60.0, &InputState::default());
        assert_eq!(
            sim_i.active_locked_target(),
            None,
            "Lock must drop immediately when targeted trooper cloaks beyond 8 m"
        );
    }

    #[test]
    fn prd032_gradual_lock_progression_decay_auto_drop_and_calibrated_homing() {
        let idle = InputState::default();
        let mut press_x = InputState::default();
        press_x.set_key(Key::X, true);
        let mut press_q = InputState::default();
        press_q.set_key(Key::Q, true);

        // 1. Starfighter gradual ~0.75s acquisition, dumb-fire at 0.3s, full homing at 0.85s, calibrated turn rate, decay & drops
        let mut sim = Simulation::new(3206);
        sim.game_phase = GamePhase::Playing;
        let p_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let e_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Dominion)
            .unwrap();
        let e_id = sim.world.starfighters[e_idx].id;
        for (i, s) in sim.world.starfighters.iter_mut().enumerate() {
            if i != p_idx && i != e_idx {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
        }
        for t in &mut sim.world.hover_tanks {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let ship_id = sim.world.starfighters[p_idx].id;
        sim.world.player_mut().in_ship_id = Some(ship_id);
        let origin = Vec3::new(0.0, 1200.0, 0.0);
        {
            let s = &mut sim.world.starfighters[p_idx];
            s.pilot = PilotKind::Player;
            s.position = origin;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
            s.throttle = 0.0;
            s.yaw = 0.0;
            s.pitch = 0.0;
            s.rotation = Quat::IDENTITY;
            s.missile_cooldown = 0.0;
        }
        sim.world.starfighters[e_idx].alive = true;
        sim.world.starfighters[e_idx].position = origin + Vec3::new(0.0, 0.0, -340.0);
        sim.world.starfighters[e_idx].velocity = Vec3::ZERO;

        // Designate with [X]
        sim.step(1.0 / 60.0, &press_x);
        assert_eq!(
            sim.active_locked_target(),
            Some(LockTarget::Starfighter(e_id))
        );

        // Advance to 0.30s (17 more frames): progress must be < 1.0 and [Q] fires dumb-fire
        for _ in 0..17 {
            sim.world.starfighters[e_idx].position =
                sim.world.starfighters[p_idx].position + Vec3::new(0.0, 0.0, -340.0);
            sim.step(1.0 / 60.0, &idle);
        }
        let prog_03 = sim.active_lock_progress();
        assert!(
            prog_03 > 0.25 && prog_03 < 0.70,
            "At 0.30s, lock_progress must be partial (<1.0), got {prog_03}"
        );
        sim.world.projectiles.clear();
        sim.world.starfighters[p_idx].missile_cooldown = 0.0;
        sim.step(1.0 / 60.0, &press_q);
        let early_msl = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
            .expect("missile at 0.3s");
        assert_eq!(
            early_msl.homing_target, None,
            "Missile fired before lock_progress reaches 1.0 must be dumb-fire!"
        );

        // Advance to ~0.85s total: reaches 1.0 and plays one-shot lock-ready tone exactly once
        let mut lock_ready_tones = 0usize;
        for _ in 0..34 {
            sim.world.starfighters[e_idx].position =
                sim.world.starfighters[p_idx].position + Vec3::new(0.0, 0.0, -340.0);
            let (ev, _) = sim.step(1.0 / 60.0, &idle);
            lock_ready_tones += ev
                .iter()
                .filter(|c| c.event == SoundEvent::CaptureTick && c.pitch_mul > 1.5)
                .count();
        }
        assert!(
            sim.active_lock_progress() >= 1.0,
            "Lock must reach 1.0 by ~0.85s, got {}",
            sim.active_lock_progress()
        );
        assert_eq!(
            lock_ready_tones, 1,
            "Lock-ready tone must fire exactly once per lock (no spam!)"
        );

        // Fire [Q] at full lock -> attaches homing_target and turns smoothly with clamped rad/s rate
        sim.world.projectiles.clear();
        sim.world.starfighters[p_idx].missile_cooldown = 0.0;
        sim.step(1.0 / 60.0, &press_q);
        let m_idx = sim
            .world
            .projectiles
            .iter()
            .position(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
            .expect("locked missile");
        assert_eq!(
            sim.world.projectiles[m_idx].homing_target,
            Some(LockTarget::Starfighter(e_id))
        );

        // Place target 45 deg off-axis from missile velocity and verify turn angle per tick is calibrated (<= 1.45 * dt)
        let m_pos = sim.world.projectiles[m_idx].position;
        let pre_dir = sim.world.projectiles[m_idx].velocity.normalize_or_zero();
        sim.world.starfighters[e_idx].position = m_pos + Vec3::new(140.0, 0.0, -140.0);
        sim.step(1.0 / 60.0, &idle);
        let post_dir = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
            .unwrap()
            .velocity
            .normalize_or_zero();
        let turn_rad = clamp(pre_dir.dot(post_dir), -1.0, 1.0).acos();
        assert!(
            turn_rad > 0.005 && turn_rad <= 1.45 / 60.0 + 0.002,
            "Missile turn rate must be calibrated (~1.45 rad/s), got {turn_rad} rad in 1/60s"
        );

        // Hard break behind seeker FOV (> 80 deg) -> missile breaks lock!
        let m_pos2 = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
            .unwrap()
            .position;
        sim.world.starfighters[e_idx].position = m_pos2 + Vec3::new(0.0, 0.0, 150.0);
        sim.step(1.0 / 60.0, &idle);
        let m_after = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
            .unwrap();
        assert_eq!(
            m_after.homing_target, None,
            "Missile must break lock when target maneuvers behind seeker gimbal FOV!"
        );

        // Turn away > 25 deg (outside 18 deg acquire cone, within 48 deg drop cone) -> lock_progress decays smoothly
        sim.world.starfighters[p_idx].missile_lock = 1.0;
        sim.world.starfighters[p_idx].locked_target = Some(LockTarget::Starfighter(e_id));
        sim.world.starfighters[p_idx].yaw = 0.0;
        sim.world.starfighters[p_idx].pitch = 0.0;
        sim.world.starfighters[p_idx].rotation = Quat::IDENTITY;
        for _ in 0..30 {
            // 30 deg off-axis (`tan(30 deg) * 300 = 173`)
            sim.world.starfighters[e_idx].position =
                sim.world.starfighters[p_idx].position + Vec3::new(173.0, 0.0, -300.0);
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(
            sim.active_locked_target(),
            Some(LockTarget::Starfighter(e_id))
        );
        assert!(
            sim.active_lock_progress() < 0.65,
            "Turning away > 25 deg must decay lock_progress smoothly, got {}",
            sim.active_lock_progress()
        );

        // Kill locked target -> lock drops immediately!
        sim.world.starfighters[e_idx].alive = false;
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.active_locked_target(), None);
        assert_eq!(sim.active_lock_progress(), 0.0);

        // 2. Hover Tank & Heavy/Jet Infantry full [X] lock -> guided homing missile/rocket!
        let mut sim_gt = Simulation::new(3207);
        sim_gt.game_phase = GamePhase::Playing;
        for t in sim_gt.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let vt_idx = sim_gt
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
            .unwrap();
        let dt_idx = sim_gt
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        let dt_id = sim_gt.world.hover_tanks[dt_idx].id;
        let cp = sim_gt.world.command_posts[2].position;
        let py = sim_gt.world.ground_support_y(cp.x, cp.z) + 1.45;
        let ey = sim_gt.world.ground_support_y(cp.x, cp.z - 50.0) + 1.45;
        sim_gt.world.player_mut().in_tank_id = Some(sim_gt.world.hover_tanks[vt_idx].id);
        {
            let vt = &mut sim_gt.world.hover_tanks[vt_idx];
            vt.pilot = PilotKind::Player;
            vt.position = Vec3::new(cp.x, py, cp.z);
            vt.yaw = 0.0;
            vt.turret_yaw = 0.0;
            vt.turret_pitch = 0.0;
            vt.missile_cooldown = 0.0;
        }
        sim_gt.world.hover_tanks[dt_idx].alive = true;
        sim_gt.world.hover_tanks[dt_idx].pilot = PilotKind::Parked;
        sim_gt.world.hover_tanks[dt_idx].position = Vec3::new(cp.x, ey, cp.z - 50.0);

        sim_gt.step(1.0 / 60.0, &press_x);
        assert_eq!(
            sim_gt.active_locked_target(),
            Some(LockTarget::HoverTank(dt_id))
        );
        for _ in 0..50 {
            sim_gt.step(1.0 / 60.0, &idle);
        }
        assert!(sim_gt.active_lock_progress() >= 1.0);
        sim_gt.world.projectiles.clear();
        let (ev_tm, _) = sim_gt.step(1.0 / 60.0, &press_q);
        assert!(ev_tm.iter().any(|c| c.event == SoundEvent::MissileLaunch));
        let t_msl = sim_gt
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
            .expect("Locked Hover Tank [Q] should fire Guided Missile");
        assert_eq!(t_msl.homing_target, Some(LockTarget::HoverTank(dt_id)));

        // Heavy AV Rocket & Jet EMP Micro-Rocket full [X] lock -> guided homing!
        for (cls, expected_kind) in [
            (InfantryClass::Heavy, ProjectileKind::Rocket),
            (InfantryClass::Jet, ProjectileKind::EmpRocket),
        ] {
            let mut sim_inf = Simulation::new(3208);
            sim_inf.game_phase = GamePhase::Playing;
            sim_inf.unlocked_jet = true;
            sim_inf.selected_class = cls;
            for t in sim_inf.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            let cp = sim_inf.world.command_posts[2].position;
            let py = sim_inf.world.ground_support_y(cp.x, cp.z);
            let p_eye = Vec3::new(cp.x, py + 1.5, cp.z);
            let (tank_pos, aim_yaw, aim_pitch) = (0..24)
                .find_map(|k| {
                    let a = (k as f32) * (TAU / 24.0);
                    let dx = -a.sin();
                    let dz = -a.cos();
                    let tx = cp.x + dx * 42.0;
                    let tz = cp.z + dz * 42.0;
                    let ty = sim_inf.world.ground_support_y(tx, tz) + 1.45;
                    let cand = Vec3::new(tx, ty, tz);
                    if (ty - py).abs() < 8.0
                        && !sim_inf.world.arch.overlaps_solid(cand, 3.8, 3.0)
                        && sim_inf.world.has_line_of_sight(p_eye, cand + Vec3::Y * 1.4)
                    {
                        let pitch = ((cand.y + 1.4 - p_eye.y) / 42.0).atan().clamp(-0.5, 0.5);
                        Some((cand, a, pitch))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| {
                    let ey = sim_inf.world.ground_support_y(cp.x, cp.z - 42.0) + 1.45;
                    (Vec3::new(cp.x, ey, cp.z - 42.0), 0.0, 0.0)
                });
            {
                let p = sim_inf.world.player_mut();
                p.apply_class(cls);
                p.position = Vec3::new(cp.x, py, cp.z);
                p.yaw = aim_yaw;
                p.pitch = aim_pitch;
            }
            let dti = sim_inf
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Dominion)
                .unwrap();
            let d_id = sim_inf.world.hover_tanks[dti].id;
            sim_inf.world.hover_tanks[dti].alive = true;
            sim_inf.world.hover_tanks[dti].pilot = PilotKind::Parked;
            sim_inf.world.hover_tanks[dti].position = tank_pos;
            sim_inf.step(1.0 / 60.0, &press_x);
            assert_eq!(
                sim_inf.active_locked_target(),
                Some(LockTarget::HoverTank(d_id))
            );
            for _ in 0..50 {
                sim_inf.step(1.0 / 60.0, &idle);
            }
            assert!(sim_inf.active_lock_progress() >= 1.0);
            sim_inf.world.projectiles.clear();
            sim_inf.step(1.0 / 60.0, &press_q);
            let rkt = sim_inf
                .world
                .projectiles
                .iter()
                .find(|p| p.kind == expected_kind && p.owner_is_player)
                .expect("Locked Heavy/Jet [Q] should fire guided rocket");
            assert_eq!(rkt.homing_target, Some(LockTarget::HoverTank(d_id)));
        }
    }

    #[test]
    fn prd032_visual_verification_scenes_build_and_optionally_render_pngs() {
        let tel = TelemetrySnapshot::default();
        let idle = InputState::default();
        let out_dir = std::env::var("PRD032_CAPTURE_DIR").ok();

        // Scene 1: Starfighter manual [X] LOCKED on moving Dominion Interceptor (pulsing diamond + lead pip + LOCKED [Q] + [X] LOCK footer)
        let mut sim1 = Simulation::new(42);
        sim1.game_phase = GamePhase::Playing;
        sim1.cursor_locked = true;
        let p_ship = sim1
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .unwrap();
        let e_ship = sim1
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Dominion && s.alive)
            .unwrap();
        let e_ship_id = sim1.world.starfighters[e_ship].id;
        sim1.world.player_mut().in_ship_id = Some(sim1.world.starfighters[p_ship].id);
        let f_pos = Vec3::new(-40.0, 220.0, 140.0);
        {
            let s = &mut sim1.world.starfighters[p_ship];
            s.pilot = PilotKind::Player;
            s.position = f_pos;
            s.yaw = 0.0;
            s.pitch = -0.06;
            s.roll = -0.14;
            s.visual_bank = -0.14;
            s.rotation = Quat::from_euler_yxz(s.yaw, s.pitch, s.roll);
            s.speed = 148.0;
            s.throttle = 0.82;
            s.velocity = s.rotation.forward() * 148.0;
            s.locked_target = Some(LockTarget::Starfighter(e_ship_id));
            s.missile_lock = 1.0;
        }
        {
            let e = &mut sim1.world.starfighters[e_ship];
            e.alive = true;
            e.position = f_pos + Vec3::new(16.0, -8.0, -185.0);
            e.velocity = Vec3::new(72.0, 12.0, -48.0);
            e.rotation = Quat::looking_to(e.velocity.normalize_or_zero(), Vec3::Y);
            e.health = 165.0;
            e.shield = 60.0;
        }
        sim1.cam_rig = CameraRig::default();
        let snap1 = sim1.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap1.hud.has_manual_lock);
        assert!(snap1.hud.missile_lock >= 1.0);
        assert!(snap1.hud.target_screen_pos.is_some());
        assert!(snap1.hud.lead_pip_screen_pos.is_some());

        // Scene 2: Starfighter mid-acquisition (amber tightening diamond + ACQUIRING bar + lead pip)
        sim1.world.starfighters[p_ship].missile_lock = 0.56;
        let snap2 = sim1.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap2.hud.has_manual_lock && (snap2.hud.missile_lock - 0.56).abs() < 0.01);

        // Scene 3: Ground unit (Heavy Infantry) manual [X] LOCKED on enemy Dominion Hover Tank
        let mut sim3 = Simulation::new(42);
        sim3.game_phase = GamePhase::Playing;
        sim3.cursor_locked = true;
        sim3.selected_class = InfantryClass::Heavy;
        for _ in 0..10 {
            sim3.step(1.0 / 60.0, &idle);
        }
        let cp = sim3.world.command_posts[2].position;
        let py = sim3.world.ground_support_y(cp.x, cp.z + 44.0);
        let ey = sim3.world.ground_support_y(cp.x + 5.0, cp.z - 6.0) + 1.45;
        let dti = sim3
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        let dt_id = sim3.world.hover_tanks[dti].id;
        {
            let p = sim3.world.player_mut();
            p.apply_class(InfantryClass::Heavy);
            p.position = Vec3::new(cp.x, py, cp.z + 44.0);
            p.yaw = -0.08;
            p.legs_yaw = -0.08;
            p.pitch = -0.02;
        }
        {
            let dt = &mut sim3.world.hover_tanks[dti];
            dt.alive = true;
            dt.position = Vec3::new(cp.x + 5.0, ey, cp.z - 6.0);
            dt.velocity = Vec3::new(14.0, 0.0, -4.0);
            dt.health = 340.0;
            dt.shield = 90.0;
        }
        sim3.ground_lock = TargetLockState {
            target: Some(LockTarget::HoverTank(dt_id)),
            progress: 1.0,
            lost_timer: 0.0,
            lock_tone_played: true,
        };
        sim3.cam_rig = CameraRig::default();
        let snap3 = sim3.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap3.hud.has_manual_lock);
        assert!(snap3.hud.target_screen_pos.is_some());
        assert!(snap3.hud.lead_pip_screen_pos.is_some());

        // Scene 4: Hover Tank manual [X] ACQUIRING on enemy Dominion Hover Tank
        let mut sim4 = Simulation::new(42);
        sim4.game_phase = GamePhase::Playing;
        sim4.cursor_locked = true;
        let vti = sim4
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
            .unwrap();
        let dti4 = sim4
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        let dt4_id = sim4.world.hover_tanks[dti4].id;
        sim4.world.player_mut().in_tank_id = Some(sim4.world.hover_tanks[vti].id);
        {
            let vt = &mut sim4.world.hover_tanks[vti];
            vt.pilot = PilotKind::Player;
            vt.position = Vec3::new(cp.x, py + 1.45, cp.z + 28.0);
            vt.yaw = -0.06;
            vt.turret_yaw = -0.06;
            vt.turret_pitch = -0.02;
        }
        {
            let dt = &mut sim4.world.hover_tanks[dti4];
            dt.alive = true;
            dt.position = Vec3::new(cp.x + 5.0, ey, cp.z - 26.0);
            dt.velocity = Vec3::new(16.0, 0.0, 0.0);
            dt.health = 390.0;
            dt.shield = 120.0;
        }
        sim4.ground_lock = TargetLockState {
            target: Some(LockTarget::HoverTank(dt4_id)),
            progress: 0.62,
            lost_timer: 0.0,
            lock_tone_played: false,
        };
        sim4.cam_rig = CameraRig::default();
        let snap4 = sim4.build_snapshot(&tel, 16.0 / 9.0);
        assert!(snap4.hud.in_tank && snap4.hud.has_manual_lock);
        assert!(snap4.hud.target_screen_pos.is_some());

        if let Some(dir) = out_dir {
            let dir_path = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir_path);
            for (name, sim_ref, snap) in [
                ("01_starfighter_manual_lock_locked.png", &sim1, &snap1),
                ("02_starfighter_manual_lock_acquiring.png", &sim1, &snap2),
                ("03_infantry_heavy_manual_lock.png", &sim3, &snap3),
                ("04_hover_tank_manual_lock_acquiring.png", &sim4, &snap4),
            ] {
                let meshes = crate::procgen::build_all_meshes(&sim_ref.world.map);
                let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
                renderer.upload_meshes(&meshes);
                renderer.render_to_png(snap, &dir_path.join(name)).unwrap();
            }
        }
    }

    #[test]
    fn prd030_visual_verification_pause_and_endgame_overlays() {
        let tel = TelemetrySnapshot::default();
        let idle = InputState::default();
        let out_dir = std::env::var("PRD030_CAPTURE_DIR").ok();

        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for _ in 0..90 {
            sim.step(1.0 / 60.0, &idle);
        }
        sim.vanguard_tickets = 124;
        sim.dominion_tickets = 98;
        sim.player_kills = 11;
        sim.player_captures = 3;
        sim.player_subsystems_destroyed = 2;

        // 1. Pause Menu with MAIN MENU hovered
        sim.game_phase = GamePhase::Paused;
        sim.hovered_menu_btn = Some(menu_layout::PauseButton::MainMenu as u8);
        let snap_pause = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap_pause.hud.game_phase, GamePhase::Paused);
        assert_eq!(
            snap_pause.hud.hovered_menu_btn,
            Some(menu_layout::PauseButton::MainMenu as u8)
        );

        // 2. Victory End Screen with REMATCH hovered
        sim.game_phase = GamePhase::Victory;
        sim.dominion_tickets = 0;
        sim.hovered_menu_btn = Some(menu_layout::EndgameButton::Rematch as u8);
        let snap_victory = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap_victory.hud.game_phase, GamePhase::Victory);

        // 3. Defeat End Screen with MAIN MENU hovered
        sim.game_phase = GamePhase::Defeat;
        sim.vanguard_tickets = 0;
        sim.dominion_tickets = 47;
        sim.hovered_menu_btn = Some(menu_layout::EndgameButton::MainMenu as u8);
        let snap_defeat = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap_defeat.hud.game_phase, GamePhase::Defeat);

        if let Some(dir) = out_dir {
            let dir_path = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir_path);
            let meshes = crate::procgen::build_all_meshes(&sim.world.map);
            let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
            renderer.upload_meshes(&meshes);
            for (name, snap) in [
                ("01_pause_menu_hover_main_menu.png", &snap_pause),
                ("02_victory_endscreen_hover_rematch.png", &snap_victory),
                ("03_defeat_endscreen_hover_main_menu.png", &snap_defeat),
            ] {
                renderer.render_to_png(snap, &dir_path.join(name)).unwrap();
            }
        }
    }

    #[test]
    fn prd037_exterior_turrets_placement_specs_and_hangar_clearance() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        assert_eq!(sim.world.capital_ships.len(), 2);

        for ship in &sim.world.capital_ships {
            assert_eq!(ship.turrets.len(), EXTERIOR_TURRET_COUNT);
            assert!(ship.turrets_powered());
            assert_eq!(ship.living_turret_count(), EXTERIOR_TURRET_COUNT);

            let mut heavy_n = 0usize;
            let mut pd_n = 0usize;
            for (ti, t) in ship.turrets.iter().enumerate() {
                assert!(t.local_pos.is_finite());
                assert!(t.local_normal.is_finite());
                assert!(
                    (t.local_normal.length() - 1.0).abs() < 1e-4,
                    "turret {ti} local_normal must be unit length"
                );
                assert!(
                    (t.aim_dir.length() - 1.0).abs() < 1e-4,
                    "turret {ti} aim_dir must be unit length"
                );
                assert!(!t.destroyed);
                match t.kind {
                    ExteriorTurretKind::HeavyTurbolaser => {
                        heavy_n += 1;
                        assert_eq!(t.max_health, 240.0);
                        assert_eq!(t.kind.range(), 980.0);
                        assert_eq!(t.kind.bolt_speed(), 440.0);
                    }
                    ExteriorTurretKind::PointDefense => {
                        pd_n += 1;
                        assert_eq!(t.max_health, 180.0);
                        assert_eq!(t.kind.range(), 560.0);
                        assert_eq!(t.kind.bolt_speed(), 560.0);
                    }
                }
                // Strict zero-obstruction of the open Hangar Bay launch corridor
                let lp = t.local_pos;
                let blocks_hangar_corridor = lp.x >= -43.0
                    && lp.x <= 43.0
                    && lp.y >= -15.5
                    && lp.y <= 8.0
                    && lp.z >= -15.0
                    && lp.z <= 59.0;
                assert!(
                    !blocks_hangar_corridor,
                    "{} turret {ti} at {lp:?} obstructs open Hangar Bay launch corridor",
                    ship.name
                );
                let wp = ship.turret_world_pos(ti);
                assert!(
                    !ship.is_in_hangar(wp),
                    "{} turret {ti} must not sit inside hangar bay volume",
                    ship.name
                );
            }
            let (exp_heavy, exp_pd) = if ship.faction == Faction::Vanguard {
                (4, 6)
            } else {
                (7, 3)
            };
            assert_eq!(
                heavy_n, exp_heavy,
                "{} must have {exp_heavy} Heavy Turbolasers",
                ship.name
            );
            assert_eq!(
                pd_n, exp_pd,
                "{} must have {exp_pd} Point-Defense turrets",
                ship.name
            );
        }

        // Verify distance-gated 3D turret rendering (< 1800m emits instances, > 1800m culls)
        let sov = sim.world.capital_ships[1].clone();
        let near_eye = sov.local_to_world(Vec3::new(0.0, 120.0, -40.0));
        let far_eye = sov.position + Vec3::new(0.0, 2200.0, 0.0);
        let (mut opq, mut add, mut lts, mut sc) =
            (Vec::new(), Vec::new(), Vec::new(), [0.0f32; 32]);
        emit_cruiser_turret_instances(&sov, 1.0, &near_eye, &mut opq, &mut add, &mut lts, &mut sc);
        // 10 turrets x (1 pedestal + 1 housing + 2 barrels + 2 barrel tips) = 60 opaque instances
        assert_eq!(
            opq.len(),
            60,
            "expected 60 opaque turret instances near ship"
        );

        opq.clear();
        emit_cruiser_turret_instances(&sov, 1.0, &far_eye, &mut opq, &mut add, &mut lts, &mut sc);
        assert!(opq.is_empty(), "turrets must cull beyond 1800m");
    }

    #[test]
    fn prd037_hovering_starfighter_takes_heavy_damage_from_exterior_turrets() {
        let mut sim = Simulation::new(701);
        sim.game_phase = GamePhase::Playing;

        // Isolate player Starfighter hovering 250m above IDS SOVEREIGN dorsal hull
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
        }
        let ship_idx = 0usize;
        let sov = sim.world.capital_ships[1].clone();
        let hover_pos = sov.local_to_world(Vec3::new(0.0, 250.0, 10.0));
        {
            let s = &mut sim.world.starfighters[ship_idx];
            s.alive = true;
            s.faction = Faction::Vanguard;
            s.pilot = PilotKind::Player;
            s.position = hover_pos;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
            s.throttle = 0.0;
            s.health = s.max_health;
            s.shield = s.max_shield;
            sim.world.player_mut().in_ship_id = Some(s.id);
        }
        sim.world.projectiles.clear();
        for t in &mut sim.world.capital_ships[1].turrets {
            t.cooldown = 0.05;
        }

        let start_vit =
            sim.world.starfighters[ship_idx].health + sim.world.starfighters[ship_idx].shield;
        let idle = InputState::default();
        let mut total_turret_shots = 0usize;
        let mut saw_flash = false;
        let mut saw_turret_audio = false;

        for _ in 0..240 {
            // Keep fighter strictly hovering at 250m dorsal
            if sim.world.starfighters[ship_idx].alive {
                let s = &mut sim.world.starfighters[ship_idx];
                s.position = hover_pos;
                s.velocity = Vec3::ZERO;
                s.speed = 0.0;
                s.throttle = 0.0;
            }
            let prev_p = sim.world.projectiles.len();
            let (cues, _) = sim.step(1.0 / 60.0, &idle);
            if sim.world.projectiles.len() > prev_p {
                total_turret_shots += sim.world.projectiles.len() - prev_p;
            }
            if sim.world.capital_ships[1]
                .turrets
                .iter()
                .any(|t| t.muzzle_flash > 0.0)
            {
                saw_flash = true;
            }
            if cues
                .iter()
                .any(|c| matches!(c.event, SoundEvent::HeavyFire | SoundEvent::BlasterFire))
            {
                saw_turret_audio = true;
            }
        }

        let end_vit = if sim.world.starfighters[ship_idx].alive {
            sim.world.starfighters[ship_idx].health + sim.world.starfighters[ship_idx].shield
        } else {
            0.0
        };
        let damage_taken = start_vit - end_vit;
        assert!(
            total_turret_shots >= 8,
            "expected sustained exterior turret salvos, got {total_turret_shots}"
        );
        assert!(
            saw_flash,
            "firing exterior turrets must trigger muzzle_flash"
        );
        assert!(
            saw_turret_audio,
            "firing exterior turrets must emit spatial audio"
        );
        assert!(
            damage_taken >= 100.0,
            "hovering 250m off IDS SOVEREIGN dorsal hull for 4s must deal heavy damage, got {damage_taken:.1}"
        );

        // Verify Hangar Bay safety: fighter tucked inside hangar is NEVER fired on by exterior turrets
        let mut sim_h = Simulation::new(702);
        sim_h.game_phase = GamePhase::Playing;
        for f in &mut sim_h.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for t in sim_h.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for tank in &mut sim_h.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        for c in &mut sim_h.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
        }
        let h_pos = sim_h.world.capital_ships[1].hangar_center_world();
        {
            let s = &mut sim_h.world.starfighters[0];
            s.alive = true;
            s.faction = Faction::Vanguard;
            s.pilot = PilotKind::Player;
            s.position = h_pos;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
            sim_h.world.player_mut().in_ship_id = Some(s.id);
        }
        for t in &mut sim_h.world.capital_ships[1].turrets {
            t.cooldown = 0.0;
        }
        sim_h.world.projectiles.clear();
        for _ in 0..90 {
            sim_h.world.starfighters[0].position = h_pos;
            sim_h.world.starfighters[0].velocity = Vec3::ZERO;
            sim_h.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim_h.world.projectiles.is_empty(),
            "exterior turrets must NEVER fire at fighters sheltered inside hangar bay"
        );
    }

    #[test]
    fn prd037_evasive_barrel_rolling_starfighter_dodges_turret_salvos() {
        // 1. Analytical spread scaling: hovering << high-speed lateral / boosting / barrel-rolling
        let hover_h = combat::turret_spread_rad(
            ExteriorTurretKind::HeavyTurbolaser,
            40.0,
            0.05,
            false,
            false,
        );
        let boost_h = combat::turret_spread_rad(
            ExteriorTurretKind::HeavyTurbolaser,
            340.0,
            0.60,
            false,
            true,
        );
        let roll_h =
            combat::turret_spread_rad(ExteriorTurretKind::HeavyTurbolaser, 240.0, 0.45, true, true);
        assert!(hover_h <= 0.016, "hover spread must be tight ({hover_h})");
        assert!(
            (0.055..=0.085).contains(&boost_h),
            "boost evade spread must widen ({boost_h})"
        );
        assert!(
            (0.075..=0.090).contains(&roll_h) && roll_h > hover_h * 4.5,
            "barrel-roll spread must be >4.5x hover spread ({roll_h} vs {hover_h})"
        );

        // 2. Paired live simulation: hovering fighter vs fast evasive barrel-rolling fighter
        let run_trial = |evasive: bool| -> f32 {
            let mut sim = Simulation::new(709);
            sim.game_phase = GamePhase::Playing;
            for f in &mut sim.world.starfighters {
                f.alive = false;
                f.respawn_timer = 999.0;
            }
            for c in &mut sim.world.capital_ships {
                c.broadside_cooldown = 999.0;
                c.flak_cooldown = 999.0;
            }
            let sov = sim.world.capital_ships[1].clone();
            {
                let s = &mut sim.world.starfighters[0];
                s.alive = true;
                s.faction = Faction::Vanguard;
                s.pilot = PilotKind::Player;
                s.max_health = 2000.0;
                s.health = 2000.0;
                s.max_shield = 500.0;
                s.shield = 500.0;
                sim.world.player_mut().in_ship_id = Some(s.id);
            }
            for t in &mut sim.world.capital_ships[1].turrets {
                t.cooldown = 0.05;
            }
            sim.world.projectiles.clear();

            let idle = InputState::default();
            let mut total_dmg = 0.0f32;
            for step in 0..240 {
                let t_sec = (step as f32) / 60.0;
                let (pos, vel, spd) = if evasive {
                    // High-speed evasive barrel-rolling corkscrew weave at ~260m dorsal
                    let angle = t_sec * 1.35;
                    let radius = 190.0;
                    let lx = radius * angle.cos();
                    let lz = 10.0 + radius * angle.sin();
                    let ly = 215.0 + 38.0 * (t_sec * 4.8).sin();
                    let vx = -radius * 1.35 * angle.sin();
                    let vz = radius * 1.35 * angle.cos();
                    let vy = 38.0 * 4.8 * (t_sec * 4.8).cos();
                    (
                        sov.local_to_world(Vec3::new(lx, ly, lz)),
                        sov.rotation.mul_vec3(Vec3::new(vx, vy, vz)),
                        310.0,
                    )
                } else {
                    (
                        sov.local_to_world(Vec3::new(0.0, 250.0, 10.0)),
                        Vec3::ZERO,
                        0.0,
                    )
                };
                {
                    let s = &mut sim.world.starfighters[0];
                    s.position = pos;
                    s.velocity = vel;
                    s.speed = spd;
                    s.boosting = evasive;
                    s.dodge_roll_timer = if evasive { 0.45 } else { 0.0 };
                    s.shield_regen_delay = 99.0;
                }
                let vit_before =
                    sim.world.starfighters[0].health + sim.world.starfighters[0].shield;
                sim.step(1.0 / 60.0, &idle);
                let vit_after = sim.world.starfighters[0].health + sim.world.starfighters[0].shield;
                total_dmg += (vit_before - vit_after).max(0.0);
            }
            total_dmg
        };

        let hover_dmg = run_trial(false);
        let evade_dmg = run_trial(true);
        assert!(
            hover_dmg >= 120.0,
            "hovering fighter must suffer heavy damage ({hover_dmg:.1})"
        );
        assert!(
            evade_dmg < hover_dmg * 0.55,
            "fast barrel-rolling fighter ({evade_dmg:.1}) must take much less damage than hovering fighter ({hover_dmg:.1})"
        );
    }

    #[test]
    fn prd037_manual_x_lock_auto_turret_destruction_and_scoring() {
        let mut sim = Simulation::new(715);
        sim.game_phase = GamePhase::Playing;
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
        }
        // Position player fighter directly facing IDS SOVEREIGN Dorsal Fore Battery (turret 0)
        let ti = 0usize;
        let t_pos = sim.world.capital_ships[1].turret_world_pos(ti)
            + sim.world.capital_ships[1].turret_world_normal(ti) * 1.6;
        let ship_pos = t_pos + Vec3::new(0.0, 95.0, -140.0);
        let aim_dir = (t_pos - ship_pos).normalize();
        let yaw = (-aim_dir.x).atan2(-aim_dir.z);
        let pitch = aim_dir.y.asin();
        {
            let s = &mut sim.world.starfighters[0];
            s.alive = true;
            s.faction = Faction::Vanguard;
            s.pilot = PilotKind::Player;
            s.position = ship_pos;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
            s.yaw = yaw;
            s.pitch = pitch;
            s.roll = 0.0;
            s.rotation = Quat::from_euler_yxz(yaw, pitch, 0.0);
            sim.world.player_mut().in_ship_id = Some(s.id);
        }
        // Keep cruiser turrets from firing during lock verification
        for t in &mut sim.world.capital_ships[1].turrets {
            t.cooldown = 99.0;
        }

        // 1. Press [X] -> acquires LockTarget::CruiserTurret(1, 0)
        let mut press_x = InputState::default();
        press_x.set_key(Key::X, true);
        sim.step(1.0 / 60.0, &press_x);
        assert_eq!(
            sim.active_locked_target(),
            Some(LockTarget::CruiserTurret(1, ti)),
            "pressing [X] aimed at dorsal exterior turret must lock CruiserTurret(1, 0)"
        );

        // 2. Hold boresight to build full lock -> HUD telemetry shows AUTO-TURRET & missile homes!
        let idle = InputState::default();
        for _ in 0..60 {
            let s = &mut sim.world.starfighters[0];
            s.position = ship_pos;
            s.velocity = Vec3::ZERO;
            s.yaw = yaw;
            s.pitch = pitch;
            s.rotation = Quat::from_euler_yxz(yaw, pitch, 0.0);
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(sim.active_lock_progress() >= 1.0);
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        let t_info = snap
            .hud
            .target_info
            .expect("locked turret must populate target_info");
        assert_eq!(t_info.name, "AUTO-TURRET");
        assert_eq!(t_info.faction, Faction::Dominion);
        assert!(t_info.is_subsystem);

        // Fire locked missile [Q] -> homing_target must be CruiserTurret(1, 0)!
        let mut fire_q = InputState::default();
        fire_q.set_key(Key::Q, true);
        sim.world.projectiles.clear();
        sim.step(1.0 / 60.0, &fire_q);
        let msl = sim
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Missile)
            .expect("missile should spawn");
        assert_eq!(msl.homing_target, Some(LockTarget::CruiserTurret(1, ti)));

        // 3. Direct damage strips turret even while IDS SOVEREIGN shields are full!
        sim.world.capital_ships[1].shield = sim.world.capital_ships[1].max_shield;
        sim.world.projectiles.clear();
        let score_before = sim.player_score;
        for _ in 0..8 {
            if sim.world.capital_ships[1].turrets[ti].destroyed {
                break;
            }
            sim.world.projectiles.push(Projectile {
                position: t_pos - aim_dir * 4.0,
                origin: ship_pos,
                velocity: aim_dir * 640.0,
                faction: Faction::Vanguard,
                kind: ProjectileKind::FighterLaser,
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: 34.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [0.24, 0.90, 1.0, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.capital_ships[1].turrets[ti].destroyed,
            "sustained player laser hits must destroy exterior turret directly"
        );
        assert_eq!(
            sim.player_score - score_before,
            75,
            "destroying an exterior auto-turret must award +75 score"
        );
        assert!(
            sim.score_popups
                .iter()
                .any(|p| p.text == "AUTO-TURRET DESTROYED" && p.points == 75),
            "must emit +75 AUTO-TURRET DESTROYED popup"
        );

        // 4. Destroyed turret NEVER fires again even with a target hovering directly overhead!
        for (i, t) in sim.world.capital_ships[1].turrets.iter_mut().enumerate() {
            if i != ti {
                t.destroyed = true;
            }
            t.cooldown = 0.0;
        }
        assert!(sim.world.capital_ships[1].turrets[ti].destroyed);
        sim.world.projectiles.clear();
        for _ in 0..90 {
            sim.world.starfighters[0].position = t_pos + Vec3::new(0.0, 180.0, 0.0);
            sim.world.starfighters[0].velocity = Vec3::ZERO;
            sim.step(1.0 / 60.0, &idle);
            assert!(
                !sim.world
                    .projectiles
                    .iter()
                    .any(|p| p.faction == Faction::Dominion && p.position.distance(t_pos) < 120.0),
                "destroyed exterior turret must never fire again"
            );
        }
        assert!(
            !sim.world
                .projectiles
                .iter()
                .any(|p| p.position.y > 2800.0 && p.faction == Faction::Dominion),
            "destroyed exterior turret must never fire again"
        );
    }

    #[test]
    fn prd037_turret_mainframe_sabotage_powers_down_and_engineer_repair_restores() {
        let idle = InputState::default();

        // Part A: Internal TURRET CORE sabotage on IDS SOVEREIGN powers down ALL 10 exterior turrets
        let mut sim = Simulation::new(721);
        sim.game_phase = GamePhase::Playing;
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
        }
        // Drop IDS SOVEREIGN TURRET CORE (subsystems[3]) HP low, then destroy via internal boarding shot
        sim.world.capital_ships[1].subsystems[3].health = 25.0;
        let core_pos = sim.world.capital_ships[1].internal_subsystem_world_pos_idx(3);
        let shooter_pos = sim.world.capital_ships[1].local_to_world(Vec3::new(16.0, -14.2, -55.0));
        {
            let p = sim.world.player_mut();
            p.position = shooter_pos;
            p.on_cruiser_hangar = Some(1);
        }
        let shot_dir = (core_pos - (shooter_pos + Vec3::new(0.0, 1.3, 0.0))).normalize();
        sim.world.projectiles.clear();
        sim.world.projectiles.push(Projectile {
            position: core_pos - shot_dir * 3.0,
            origin: shooter_pos,
            velocity: shot_dir * 180.0,
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::Inferred,
            damage: 40.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::splat(0.3),
            color: [0.3, 0.9, 1.0, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);

        assert!(sim.world.capital_ships[1].subsystems[3].destroyed);
        assert!(!sim.world.capital_ships[1].turrets_powered());
        assert_eq!(sim.control_alert_text, "IDS SOVEREIGN TURRETS OFFLINE");
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap.hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "IDS SOVEREIGN TURRETS OFFLINE"),
            "CombatAlert must display IDS SOVEREIGN TURRETS OFFLINE"
        );

        // Hover enemy Vanguard fighter 220m off IDS SOVEREIGN dorsal hull -> ZERO turret shots!
        let hover_pos = sim.world.capital_ships[1].local_to_world(Vec3::new(0.0, 220.0, 10.0));
        {
            let s = &mut sim.world.starfighters[0];
            s.alive = true;
            s.faction = Faction::Vanguard;
            s.pilot = PilotKind::Ai;
            s.position = hover_pos;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
        }
        for t in &mut sim.world.capital_ships[1].turrets {
            t.cooldown = 0.0;
        }
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        sim.world.projectiles.clear();
        for _ in 0..120 {
            sim.world.starfighters[0].position = hover_pos;
            sim.world.starfighters[0].velocity = Vec3::ZERO;
            sim.world.starfighters[0].fire_cooldown = 99.0;
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.projectiles.is_empty(),
            "destroying TURRET CORE must power down ALL 10 exterior turrets (zero shots fired!)"
        );

        // Part B: Friendly Engineer repair on VCS RESOLUTE TURRET CORE revives surviving turrets!
        let mut sim_r = Simulation::new(722);
        sim_r.game_phase = GamePhase::Playing;
        for f in &mut sim_r.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for t in sim_r.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for c in &mut sim_r.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
        }
        // Knock out VCS RESOLUTE TURRET CORE + individually destroy 2 exterior turrets
        sim_r.world.capital_ships[0].subsystems[3].destroyed = true;
        sim_r.world.capital_ships[0].subsystems[3].health = 0.0;
        sim_r.world.capital_ships[0].turrets[0].destroyed = true;
        sim_r.world.capital_ships[0].turrets[1].destroyed = true;
        assert!(!sim_r.world.capital_ships[0].turrets_powered());

        // Position friendly Engineer next to VCS RESOLUTE TURRET CORE and trigger Repair Burst [Q]
        sim_r.try_select_class(InfantryClass::Engineer, true);
        let res_core_near =
            sim_r.world.capital_ships[0].local_to_world(Vec3::new(19.0, -15.5, -55.0));
        {
            let p = sim_r.world.player_mut();
            p.position = res_core_near;
            p.on_cruiser_hangar = Some(0);
            p.secondary_cooldown = 0.0;
            p.ammo = MAX_SECONDARY_AMMO;
        }
        let mut repair_q = InputState::default();
        repair_q.set_key(Key::Q, true);
        sim_r.step(1.0 / 60.0, &repair_q);

        assert!(
            sim_r.world.capital_ships[0].turrets_powered(),
            "Engineer repair on TURRET CORE must bring VCS RESOLUTE exterior turrets back online"
        );
        assert!(
            sim_r.world.capital_ships[0].turrets[0].destroyed
                && sim_r.world.capital_ships[0].turrets[1].destroyed,
            "individually destroyed turrets stay wrecked while surviving turrets resume defense"
        );

        // Place hostile Dominion fighter 220m off VCS RESOLUTE dorsal hull -> surviving turrets fire!
        let dom_hover = sim_r.world.capital_ships[0].local_to_world(Vec3::new(0.0, 220.0, 40.0));
        let dom_fi = sim_r
            .world
            .starfighters
            .iter()
            .position(|f| f.faction == Faction::Dominion)
            .expect("expected Dominion starfighter");
        {
            let f = &mut sim_r.world.starfighters[dom_fi];
            f.alive = true;
            f.pilot = PilotKind::Ai;
            f.position = dom_hover;
            f.velocity = Vec3::ZERO;
            f.speed = 0.0;
        }
        for t in &mut sim_r.world.capital_ships[0].turrets {
            t.cooldown = 0.05;
        }
        sim_r.world.projectiles.clear();
        let mut resumed_shots = 0usize;
        for _ in 0..90 {
            let f = &mut sim_r.world.starfighters[dom_fi];
            f.position = dom_hover;
            f.velocity = Vec3::ZERO;
            f.fire_cooldown = 99.0;
            let prev = sim_r.world.projectiles.len();
            sim_r.step(1.0 / 60.0, &idle);
            if sim_r.world.projectiles.len() > prev {
                resumed_shots += sim_r.world.projectiles.len() - prev;
            }
        }
        assert!(
            resumed_shots >= 2,
            "surviving exterior turrets must immediately resume firing after TURRET CORE repair, got {resumed_shots}"
        );
    }

    #[test]
    fn prd037_visual_qa_gauntlet_and_turret_lock_capture() {
        let out_dir = std::env::var("PRD037_CAPTURE_DIR").ok();
        let tel = TelemetrySnapshot::default();
        let idle = InputState::default();

        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
        }

        // Stage Shot 1: Vanguard Starfighter banking over IDS SOVEREIGN amidst live exterior turbolaser salvos
        let sov = sim.world.capital_ships[1].clone();
        let ship_pos = sov.local_to_world(Vec3::new(92.0, 96.0, -34.0));
        let target_turret_idx = 1usize; // Dorsal Mid-Aft Heavy Turbolaser
        let target_turret_pos = sov.turret_world_pos(target_turret_idx)
            + sov.turret_world_normal(target_turret_idx) * 1.8;
        let aim = (target_turret_pos - ship_pos).normalize();
        let yaw = (-aim.x).atan2(-aim.z);
        let pitch = aim.y.asin();
        let bank = -0.32;
        {
            let s = &mut sim.world.starfighters[0];
            s.alive = true;
            s.faction = Faction::Vanguard;
            s.chassis_faction = Faction::Vanguard;
            s.pilot = PilotKind::Player;
            s.position = ship_pos;
            s.velocity = aim * 210.0;
            s.speed = 210.0;
            s.throttle = 0.92;
            s.boost = 0.72;
            s.boosting = true;
            s.yaw = yaw;
            s.pitch = pitch;
            s.roll = bank;
            s.visual_bank = bank;
            s.rotation = Quat::from_euler_yxz(yaw, pitch, bank);
            s.locked_target = Some(LockTarget::CruiserTurret(1, target_turret_idx));
            s.missile_lock = 1.0;
            sim.world.player_mut().in_ship_id = Some(s.id);
        }

        // Point dorsal & starboard turrets toward the attacking Starfighter with live muzzle flashes + incoming salvos!
        for ti in [0usize, 1, 3, 6, 7, 9] {
            let tp = sim.world.capital_ships[1].turret_world_pos(ti);
            let tn = sim.world.capital_ships[1].turret_world_normal(ti);
            let dir = (ship_pos - tp).normalize();
            let t = &mut sim.world.capital_ships[1].turrets[ti];
            t.aim_dir = dir;
            t.muzzle_flash = if ti == 1 || ti == 6 || ti == 9 {
                0.16
            } else {
                0.0
            };
            // Spawn visible glowing crimson heavy turbolaser & point-defense flak bolts streaking past!
            let is_heavy = t.kind == ExteriorTurretKind::HeavyTurbolaser;
            let bolt_col = if is_heavy {
                [1.0, 0.28, 0.16, 1.0]
            } else {
                [1.0, 0.45, 0.24, 1.0]
            };
            let bolt_scale = if is_heavy {
                Vec3::new(3.2, 3.2, 9.0)
            } else {
                Vec3::new(1.15, 1.15, 3.2)
            };
            for frac in [0.28f32, 0.62] {
                let bp = tp + tn * 2.5 + (ship_pos - tp) * frac + Vec3::new(6.0, 4.0, -5.0) * frac;
                sim.world.projectiles.push(Projectile {
                    position: bp,
                    origin: tp,
                    velocity: dir * t.kind.bolt_speed(),
                    faction: Faction::Dominion,
                    kind: if is_heavy {
                        ProjectileKind::Turbolaser
                    } else {
                        ProjectileKind::FighterLaser
                    },
                    owner_is_player: false,
                    source: ProjectileSource::Inferred,
                    damage: 28.0,
                    splash_radius: 7.0,
                    ttl: 2.0,
                    max_ttl: 2.0,
                    scale: bolt_scale,
                    color: bolt_col,
                    homing_target: None,
                });
            }
        }
        // Keep asteroids clear of camera sightline
        for rock in &mut sim.world.asteroids {
            if rock.position.distance(ship_pos) < 320.0 {
                rock.position += Vec3::new(0.0, 450.0, 0.0);
            }
        }

        // Sync camera spring smoothly behind fighter
        sim.cam_rig.initialized = false;
        let snap_lock = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(
            snap_lock.hud.target_info.map(|t| t.name),
            Some("AUTO-TURRET")
        );
        assert!(snap_lock.hud.missile_lock >= 1.0);
        let _ = idle;

        if let Some(dir) = out_dir {
            let dir_path = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir_path);
            let meshes = crate::procgen::build_all_meshes(&sim.world.map);
            let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
            renderer.upload_meshes(&meshes);
            // 1. Locked Auto-Turret chase-cam shot showing HOSTILE // AUTO-TURRET + crimson lock diamond + salvos!
            renderer
                .render_to_png(&snap_lock, &dir_path.join("cruiser_turret_lock.png"))
                .unwrap();

            // 2. Dramatic gauntlet shot framing the banking Vanguard Starfighter + live dorsal turrets + flak salvos!
            let eye = sov.local_to_world(Vec3::new(124.0, 108.0, -56.0));
            let focus = sov.local_to_world(Vec3::new(30.0, 56.0, 32.0));
            let cam_ov = CameraOverride {
                eye,
                target: focus,
                up: Vec3::Y,
                fov_deg: 62.0,
                reentry_intensity: 0.0,
                damage_flash: 0.0,
                speed_factor: 0.55,
            };
            let snap_gauntlet = sim.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_ov));
            renderer
                .render_to_png(
                    &snap_gauntlet,
                    &dir_path.join("cruiser_turrets_gauntlet.png"),
                )
                .unwrap();
        }
    }

    #[test]
    fn prd041_asymmetric_flagship_profiles_and_shield_regen() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            c.scramble_cooldown = 999.0;
        }
        let res = &sim.world.capital_ships[0];
        let sov = &sim.world.capital_ships[1];

        // VCS RESOLUTE: Vanguard Shield Bastion
        assert_eq!(res.name, "VCS RESOLUTE");
        assert_eq!(res.max_shield, 1100.0);
        assert_eq!(res.shield_regen_rate, 52.0);
        assert_eq!(res.max_hull, 1850.0);
        assert_eq!(res.subsystems[0].max_health, 840.0);
        assert_eq!(
            res.turrets
                .iter()
                .filter(|t| t.kind == ExteriorTurretKind::PointDefense)
                .count(),
            6
        );
        assert_eq!(
            res.turrets
                .iter()
                .filter(|t| t.kind == ExteriorTurretKind::HeavyTurbolaser)
                .count(),
            4
        );

        // IDS SOVEREIGN: Dominion Broadside Dreadnought
        assert_eq!(sov.name, "IDS SOVEREIGN");
        assert_eq!(sov.max_shield, 650.0);
        assert_eq!(sov.shield_regen_rate, 28.0);
        assert_eq!(sov.max_hull, 2450.0);
        assert_eq!(sov.subsystems[1].max_health, 900.0);
        assert_eq!(sov.subsystems[2].max_health, 860.0);
        assert_eq!(
            sov.turrets
                .iter()
                .filter(|t| t.kind == ExteriorTurretKind::HeavyTurbolaser)
                .count(),
            7
        );
        assert_eq!(
            sov.turrets
                .iter()
                .filter(|t| t.kind == ExteriorTurretKind::PointDefense)
                .count(),
            3
        );

        // Verify live asymmetric shield regeneration rates (52/s vs 28/s)
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for c in &mut sim.world.capital_ships {
            c.shield = 100.0;
            c.shield_regen_delay = 0.0;
        }
        let idle = InputState::default();
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &idle);
        }
        let res_gain = sim.world.capital_ships[0].shield - 100.0;
        let sov_gain = sim.world.capital_ships[1].shield - 100.0;
        assert!(
            (res_gain - 52.0).abs() < 1.5,
            "VCS RESOLUTE must regen ~52 SHD/s, got {res_gain:.2}"
        );
        assert!(
            (sov_gain - 28.0).abs() < 1.5,
            "IDS SOVEREIGN must regen ~28 SHD/s, got {sov_gain:.2}"
        );
    }

    #[test]
    fn prd041_broadside_duels_hit_shields_hull_and_halt_on_cripple() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        sim.world.projectiles.clear();
        // Position player in orbit so attenuated spatial heavy-turbolaser rumble fires
        let mid = (sim.world.capital_ships[0].position + sim.world.capital_ships[1].position) * 0.5;
        sim.world.player_mut().position = mid;
        sim.world.capital_ships[0].broadside_cooldown = 0.0;
        sim.world.capital_ships[1].broadside_cooldown = 0.0;
        sim.world.capital_ships[0].shield = sim.world.capital_ships[0].max_shield;
        sim.world.capital_ships[1].shield = sim.world.capital_ships[1].max_shield;

        let idle = InputState::default();
        let (cues, _) = sim.step(1.0 / 60.0, &idle);
        let van_bolts = sim
            .world
            .projectiles
            .iter()
            .filter(|p| p.kind == ProjectileKind::Turbolaser && p.faction == Faction::Vanguard)
            .count();
        let dom_bolts = sim
            .world
            .projectiles
            .iter()
            .filter(|p| p.kind == ProjectileKind::Turbolaser && p.faction == Faction::Dominion)
            .count();
        assert_eq!(
            van_bolts, 2,
            "VCS RESOLUTE fires 2 heavy broadside turbolasers"
        );
        assert_eq!(
            dom_bolts, 3,
            "IDS SOVEREIGN fires 3 heavy broadside turbolasers"
        );
        assert!(
            (sim.world.capital_ships[0].broadside_cooldown - 4.8).abs() < 0.05,
            "Vanguard broadside cooldown must be 4.8s"
        );
        assert!(
            (sim.world.capital_ships[1].broadside_cooldown - 3.8).abs() < 0.05,
            "Dominion broadside cooldown must be 3.8s"
        );
        assert!(
            cues.iter().any(|c| c.event == SoundEvent::HeavyFire),
            "orbital broadside duel must emit spatial HeavyFire rumble"
        );

        // Verify bolts travel across space and impact shields (ripple flash + damage)
        let van_start_sh = sim.world.capital_ships[0].shield;
        let dom_start_sh = sim.world.capital_ships[1].shield;
        sim.world.capital_ships[0].shield_regen_delay = 10.0;
        sim.world.capital_ships[1].shield_regen_delay = 10.0;
        for _ in 0..180 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.capital_ships[0].shield < van_start_sh
                || sim.world.capital_ships[1].shield < dom_start_sh,
            "cross-space broadside bolts must hit opposing shields"
        );

        // Drop Vanguard ShieldGen & verify Dominion broadsides chip real hull HP
        sim.world.capital_ships[0].subsystems[0].destroyed = true;
        sim.world.capital_ships[0].shield = 0.0;
        sim.world.capital_ships[0].broadside_cooldown = 999.0;
        sim.world.capital_ships[1].broadside_cooldown = 0.0;
        let hull_before = sim.world.capital_ships[0].hull;
        for _ in 0..240 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert!(
            sim.world.capital_ships[0].hull < hull_before,
            "broadsides must chip real hull HP once ShieldGenerator is down"
        );

        // Crippling either cruiser halts broadsides permanently
        sim.world.capital_ships[1].hull = 0.0;
        sim.world.projectiles.clear();
        sim.world.capital_ships[0].broadside_cooldown = 0.0;
        sim.world.capital_ships[1].broadside_cooldown = 0.0;
        sim.step(1.0 / 60.0, &idle);
        assert!(
            sim.world.projectiles.is_empty(),
            "broadside duels must halt permanently when a cruiser is crippled"
        );
    }

    #[test]
    fn prd041_engines_tilt_dim_plumes_and_tilted_interior_stays_airtight() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            c.scramble_cooldown = 999.0;
        }
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        // Alive engines show glowing plumes & 0 list angle
        assert!(cruiser_ops::engine_plume_intensity(&sim.world.capital_ships[1], 1.0) > 0.5);
        assert_eq!(sim.world.capital_ships[1].list_angle, 0.0);

        // Destroy Engines subsystem -> surge alert, dimmed plumes, smooth ~0.105 rad list tilt
        sim.world.capital_ships[1].subsystems[2].destroyed = true;
        let idle = InputState::default();
        for _ in 0..240 {
            sim.step(1.0 / 60.0, &idle);
        }
        let sov = sim.world.capital_ships[1].clone();
        assert!(
            (sov.list_angle - cruiser_ops::DAMAGED_LIST_ANGLE_RAD).abs() < 0.005,
            "destroyed Engines must roll cruiser smoothly to ~0.105 rad, got {}",
            sov.list_angle
        );
        assert_eq!(cruiser_ops::engine_plume_intensity(&sov, 1.0), 0.0);

        // Confirm shutter caps replace blazing plumes when Engines are destroyed
        let rear_eye = sov.local_to_world(Vec3::new(0.0, 20.0, 320.0));
        let (mut opq, mut add, mut lts, mut sc) =
            (Vec::new(), Vec::new(), Vec::new(), [0.0f32; 32]);
        emit_cruiser_engine_plumes(&sov, 1.0, &rear_eye, &mut opq, &mut add, &mut lts, &mut sc);
        assert_eq!(opq.len(), 5, "5 dark engine shutter caps must dim bells");

        // Walk player across the tilted damaged cruiser deck (hangar -> Fore vault -> Aft bay)
        let mut p_pos = sov.local_to_world(Vec3::new(0.0, sov.hangar_deck_local_y, 12.0));
        let mut p_vel = Vec3::ZERO;
        let forward_dir = sov.rotation.mul_vec3(Vec3::NEG_Z);
        let fwd_flat = Vec3::new(forward_dir.x, 0.0, forward_dir.z).normalize_or_zero();
        // Walk forward from z=12 through doorway (z=-22) down Fore corridor to Command Vault (z=-92)
        for _ in 0..480 {
            let mv = crate::physics::move_and_slide_infantry(
                &sim.world,
                p_pos,
                Vec3::new(fwd_flat.x * 16.0, p_vel.y - 24.0 / 60.0, fwd_flat.z * 16.0),
                1.0 / 60.0,
                0.62,
                1.85,
                true,
                1150.0,
            );
            p_pos = mv.position;
            p_vel = mv.velocity;
            let loc = sov.world_to_local(p_pos);
            assert!(
                mv.grounded,
                "walker must remain grounded on tilted deck at {loc:?}"
            );
            assert!(
                (loc.y - sov.hangar_deck_local_y).abs() < 0.35,
                "tilted deck height drifted at {loc:?}"
            );
        }
        let end_loc = sov.world_to_local(p_pos);
        assert!(
            end_loc.z < -70.0,
            "walker must traverse tilted Fore doorway cleanly into Command Vault (z={})",
            end_loc.z
        );
        // Lateral check: deck plane Y at x=+22 (Shield/Turret side chamber) matches exact tilted plane
        let side_pt = sov.local_to_world(Vec3::new(22.0, -12.0, -55.0));
        let expected_y = sov
            .local_to_world(Vec3::new(22.0, sov.hangar_deck_local_y, -55.0))
            .y;
        let actual_y = sov
            .interior_deck_world_y(side_pt)
            .expect("interior_deck_world_y must support side chamber");
        assert!(
            (actual_y - expected_y).abs() < 0.08,
            "tilted side chamber deck Y mismatch: {actual_y} vs {expected_y}"
        );
        let ceil_y = sov
            .interior_ceiling_world_y(side_pt)
            .expect("interior_ceiling_world_y must exist");
        let exp_ceil = sov.local_to_world(Vec3::new(22.0, -7.5, -55.0)).y;
        assert!(
            (ceil_y - exp_ceil).abs() < 0.08,
            "tilted ceiling Y mismatch: {ceil_y} vs {exp_ceil}"
        );
    }

    #[test]
    fn prd041_bridge_destroyed_spread_red_alert_and_shield_collapse() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            c.scramble_cooldown = 999.0;
        }
        let idle = InputState::default();

        // Intact Bridge baseline
        assert_eq!(cruiser_ops::fcs_spread_multiplier(true), 1.0);
        let sp_intact = cruiser_ops::broadside_target_spread(true);
        let (_, _, red_before) =
            cruiser_ops::interior_light_state(&sim.world.capital_ships[1], 1.0);
        assert!(!red_before);

        // Destroy Bridge -> +40% FCS spread, flickering red emergency lighting, uppercase ASCII alert
        sim.world.capital_ships[1].subsystems[1].destroyed = true;
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(
            sim.control_alert_text,
            "IDS SOVEREIGN BRIDGE DESTROYED // FCS DEGRADED"
        );
        assert!(
            sim.control_alert_text
                .bytes()
                .all(|b| (32..=95).contains(&b))
        );
        assert!((cruiser_ops::fcs_spread_multiplier(false) - 1.40).abs() < 1e-5);
        let sp_degraded = cruiser_ops::broadside_target_spread(false);
        assert!(
            ((sp_degraded.x / sp_intact.x) - 1.40).abs() < 1e-4,
            "Bridge destruction must add +40% broadside spread"
        );
        let (col_a, int_a, red_a) =
            cruiser_ops::interior_light_state(&sim.world.capital_ships[1], 0.25);
        let (_, int_b, red_b) = cruiser_ops::interior_light_state(&sim.world.capital_ships[1], 0.8);
        assert!(red_a && red_b, "Bridge down must activate red alert mode");
        assert!(
            col_a[0] > 0.9 && col_a[1] < 0.2 && col_a[2] < 0.2,
            "red alert color must be vivid red, got {col_a:?}"
        );
        assert!(
            (int_a - int_b).abs() > 0.05,
            "red alert lighting must flicker/pulse over time"
        );

        // Confirm interior renderer emits red point lights when Bridge is destroyed
        let sov = &sim.world.capital_ships[1];
        let eye = sov.local_to_world(Vec3::new(0.0, -13.0, -55.0));
        let (mut opq, mut add, mut lts, mut sc) =
            (Vec::new(), Vec::new(), Vec::new(), [0.0f32; 32]);
        emit_cruiser_interior_instances(sov, 0.25, &eye, &mut opq, &mut add, &mut lts, &mut sc);
        assert!(
            lts.iter()
                .any(|l| l.color_intensity[0] > 0.9 && l.color_intensity[1] < 0.2),
            "damaged Bridge interior must emit emergency red PointLights"
        );

        // ShieldGenerator destruction triggers immediate surge collapse flash & zeroed shield
        sim.world.capital_ships[1].subsystems[0].destroyed = true;
        sim.world.capital_ships[1].shield = 500.0;
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.world.capital_ships[1].shield, 0.0);
        assert!(sim.world.capital_ships[1].shield_flash > 0.5);
        assert_eq!(sim.control_alert_text, "IDS SOVEREIGN SHIELDS COLLAPSED");
    }

    #[test]
    fn prd041_hangar_scramble_launches_two_interceptors_out_open_bay() {
        let idle = InputState::default();

        // 1. Starfighter approaching < 520m triggers 2 AI interceptors flying straight out +X bay
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            c.scramble_cooldown = 999.0;
        }
        sim.world.capital_ships[1].scramble_cooldown = 0.0;
        let sov = sim.world.capital_ships[1].clone();
        let dom_before = sim
            .world
            .starfighters
            .iter()
            .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
            .count();
        {
            let p_ship = &mut sim.world.starfighters[0];
            p_ship.alive = true;
            p_ship.faction = Faction::Vanguard;
            p_ship.pilot = PilotKind::Player;
            p_ship.position = sov.position + Vec3::new(0.0, 40.0, -350.0);
            sim.world.player_mut().in_ship_id = Some(p_ship.id);
        }
        let prev_len = sim.world.starfighters.len();
        sim.step(1.0 / 60.0, &idle);
        let dom_after = sim
            .world
            .starfighters
            .iter()
            .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
            .count();
        assert_eq!(
            dom_after,
            dom_before + 2,
            "approaching < 520m must scramble exactly 2 defending AI interceptors"
        );
        assert!(
            sim.world.capital_ships[1].scramble_cooldown > 27.0,
            "scramble must trigger 28s cooldown"
        );
        assert_eq!(sim.control_alert_text, "ENEMY INTERCEPTORS SCRAMBLED");

        let exit_dir = sov.rotation.right().normalize_or_zero();
        for f in &sim.world.starfighters[prev_len..] {
            assert_eq!(f.faction, Faction::Dominion);
            let vdir = f.velocity.normalize_or_zero();
            assert!(
                vdir.dot(exit_dir) > 0.99,
                "scrambled interceptor must fly straight out +X hangar mouth"
            );
            let loc = sov.world_to_local(f.position);
            assert!(
                loc.x > 25.0 && loc.z > -15.0 && loc.z < 59.0,
                "scrambled interceptor must spawn unobstructed in +X bay mouth ({loc:?})"
            );
        }

        // 2. Enemy trooper boarding interior also triggers scramble wave
        let mut sim_b = Simulation::new(43);
        sim_b.game_phase = GamePhase::Playing;
        for c in &mut sim_b.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            c.scramble_cooldown = 0.0;
        }
        let dom_b_before = sim_b
            .world
            .starfighters
            .iter()
            .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
            .count();
        let sov_b = sim_b.world.capital_ships[1].clone();
        {
            let p = sim_b.world.player_mut();
            p.in_ship_id = None;
            p.on_cruiser_hangar = Some(1);
            p.position = sov_b.hangar_center_world();
        }
        sim_b.step(1.0 / 60.0, &idle);
        let dom_b_after = sim_b
            .world
            .starfighters
            .iter()
            .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
            .count();
        assert_eq!(
            dom_b_after,
            dom_b_before + 2,
            "boarding enemy cruiser must scramble 2 defending AI interceptors"
        );
        assert_eq!(sim_b.control_alert_text, "ENEMY INTERCEPTORS SCRAMBLED");
    }

    #[test]
    fn prd041_cripple_triggers_45_ticket_shock_once_breakup_and_halts_ops() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.dominion_tickets = 120;
        sim.player_score = 0;
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            c.scramble_cooldown = 999.0;
        }
        sim.world.capital_ships[1].player_contributed = true;
        sim.world.capital_ships[1].hull = 0.0;
        sim.world.explosions.clear();

        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(
            sim.dominion_tickets, 75,
            "crippling IDS SOVEREIGN must deduct exactly 45 Dominion tickets (120 -> 75)"
        );
        assert!(sim.world.capital_ships[1].destroyed_notified);
        assert!(sim.world.capital_ships[1].hull_breakup_timer > 5.0);
        assert_eq!(
            sim.control_alert_text,
            "IDS SOVEREIGN CRIPPLED // -45 TICKETS"
        );
        assert!(
            sim.player_score >= 500,
            "contributing player must receive +500 score on cruiser cripple"
        );
        assert!(
            !sim.world.capital_ships[1].turrets_powered(),
            "crippled cruiser turrets must stay offline"
        );

        // Verify breakup chain explosions fire and ticket shock NEVER double-triggers
        let exp_init = sim.world.explosions.len();
        sim.world.capital_ships[1].broadside_cooldown = 0.0;
        sim.world.capital_ships[1].scramble_cooldown = 0.0;
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for tank in &mut sim.world.hover_tanks {
            tank.alive = false;
            tank.respawn_timer = 999.0;
        }
        sim.world.projectiles.clear();
        for _ in 0..90 {
            sim.step(1.0 / 60.0, &idle);
        }
        assert_eq!(
            sim.dominion_tickets, 75,
            "ticket shock must fire exactly once"
        );
        assert!(
            sim.world.explosions.len() > exp_init,
            "multi-stage breakup chain explosions must spawn along crippled hull"
        );
        assert!(
            sim.world.projectiles.is_empty(),
            "crippled cruiser must not fire broadsides or turret salvos"
        );
        assert!(
            sim.world
                .starfighters
                .iter()
                .all(|f| !f.alive || f.faction != Faction::Dominion),
            "crippled cruiser must not scramble interceptors"
        );

        // Verify clamping >= 0 tips match cleanly to Victory when < 45 tickets remain
        let mut sim_v = Simulation::new(44);
        sim_v.game_phase = GamePhase::Playing;
        sim_v.dominion_tickets = 30;
        sim_v.world.capital_ships[1].hull = 0.0;
        sim_v.step(1.0 / 60.0, &idle);
        assert_eq!(sim_v.dominion_tickets, 0);
        assert_eq!(sim_v.game_phase, GamePhase::Victory);
    }

    #[test]
    fn prd041_visual_qa_broadside_duel_and_red_alert_capture() {
        let out_dir = std::env::var("PRD041_CAPTURE_DIR").ok();
        let tel = TelemetrySnapshot::default();

        // 1. Orbital Broadside Duel between VCS RESOLUTE and IDS SOVEREIGN
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            c.scramble_cooldown = 999.0;
        }
        let res = sim.world.capital_ships[0].clone();
        let sov = sim.world.capital_ships[1].clone();
        let orb_mid = (res.position + sov.position) * 0.5;
        let axis = (sov.position - res.position).normalize_or_zero();
        let lat = axis.cross(Vec3::Y).normalize_or_zero();
        let eye = orb_mid - lat * 980.0 + Vec3::Y * 220.0;
        let target = orb_mid;

        // Clear asteroids intersecting camera line of sight
        let view = target - eye;
        let vlen2 = view.length_squared().max(1.0);
        for rock in &mut sim.world.asteroids {
            let t = clamp((rock.position - eye).dot(view) / vlen2, 0.0, 1.0);
            let cl = eye + view * t;
            if rock.position.distance(cl) < 260.0 {
                rock.position += Vec3::Y * 520.0;
            }
        }
        // Damage IDS SOVEREIGN slightly so shield flash + heavy salvos pop vividly
        sim.world.capital_ships[0].shield_flash = 0.25;
        sim.world.capital_ships[1].shield_flash = 0.35;
        sim.world.capital_ships[1].list_angle = cruiser_ops::DAMAGED_LIST_ANGLE_RAD;
        sim.world.capital_ships[1].rotation = (sim.world.capital_ships[1].base_rotation
            * Quat::from_rotation_z(cruiser_ops::DAMAGED_LIST_ANGLE_RAD))
        .normalize();

        // Spawn vivid cyan (Vanguard) & crimson (Dominion) broadside turbolaser salvos mid-flight
        sim.world.projectiles.clear();
        for k in 0..10 {
            let frac = 0.14 + (k as f32) * 0.08;
            let is_van = k % 2 == 0;
            let y_off = ((k % 4) as f32 - 1.5) * 26.0 + if is_van { 22.0 } else { -12.0 };
            let l_off = ((k % 3) as f32 - 1.0) * 58.0;
            let pos = res.position.lerp(sov.position, frac) + Vec3::Y * y_off + lat * l_off;
            let dir = if is_van { axis } else { -axis };
            let col = if is_van {
                [0.22, 0.88, 1.0, 1.0]
            } else {
                [1.0, 0.24, 0.16, 1.0]
            };
            sim.world.projectiles.push(Projectile {
                position: pos,
                origin: if is_van { res.position } else { sov.position },
                velocity: dir * 520.0,
                faction: if is_van {
                    Faction::Vanguard
                } else {
                    Faction::Dominion
                },
                kind: ProjectileKind::Turbolaser,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 22.0,
                splash_radius: 12.0,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::new(9.0, 9.0, 26.0),
                color: col,
                homing_target: None,
            });
        }
        // Impact flare bursts on opposing outer shields
        sim.world.explosions.push(crate::world::Explosion {
            position: sov.local_to_world(Vec3::new(-48.0, 18.0, -70.0)),
            age: 0.25,
            duration: 1.4,
            max_radius: 56.0,
            color: [0.22, 0.88, 1.0, 1.0],
            light_intensity: 24.0,
        });
        sim.world.explosions.push(crate::world::Explosion {
            position: res.local_to_world(Vec3::new(50.0, 14.0, -60.0)),
            age: 0.22,
            duration: 1.4,
            max_radius: 52.0,
            color: [1.0, 0.34, 0.14, 1.0],
            light_intensity: 22.0,
        });
        sim.control_alert_text = "IDS SOVEREIGN ENGINES DESTROYED";
        sim.control_alert_timer = 3.5;
        sim.world.player_mut().position = eye;
        let cam_duel = CameraOverride {
            eye,
            target,
            up: Vec3::Y,
            fov_deg: 58.0,
            reentry_intensity: 0.0,
            speed_factor: 0.0,
            damage_flash: 0.0,
        };
        let snap_duel = sim.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_duel));
        assert!(
            snap_duel
                .hud
                .combat_alerts
                .iter()
                .any(|a| !a.text.is_empty())
        );

        // 2. Damaged Cruiser Interior Red Alert (Bridge destroyed + 6 deg hull list)
        let mut sim_int = Simulation::new(42);
        sim_int.game_phase = GamePhase::Playing;
        sim_int.time = 0.25; // bright red emergency pulse phase
        sim_int.world.capital_ships[1].subsystems[1].destroyed = true;
        sim_int.world.capital_ships[1].subsystems[2].destroyed = true;
        sim_int.world.capital_ships[1].list_angle = cruiser_ops::DAMAGED_LIST_ANGLE_RAD;
        sim_int.world.capital_ships[1].rotation = (sim_int.world.capital_ships[1].base_rotation
            * Quat::from_rotation_z(cruiser_ops::DAMAGED_LIST_ANGLE_RAD))
        .normalize();
        sim_int.control_alert_text = "IDS SOVEREIGN BRIDGE DESTROYED // FCS DEGRADED";
        sim_int.control_alert_timer = 4.2;
        let sov_int = sim_int.world.capital_ships[1].clone();
        let int_eye = sov_int.local_to_world(Vec3::new(-4.5, -12.6, -78.0));
        let int_tgt = sov_int.local_to_world(Vec3::new(0.0, -12.0, -100.0));
        {
            let p = sim_int.world.player_mut();
            p.in_ship_id = None;
            p.on_cruiser_hangar = Some(1);
            p.position = sov_int.local_to_world(Vec3::new(0.0, sov_int.hangar_deck_local_y, -84.0));
        }
        let cam_int = CameraOverride {
            eye: int_eye,
            target: int_tgt,
            up: sov_int.rotation.mul_vec3(Vec3::Y),
            fov_deg: 68.0,
            reentry_intensity: 0.0,
            speed_factor: 0.0,
            damage_flash: 0.0,
        };
        let snap_int = sim_int.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_int));
        assert!(
            snap_int
                .lights
                .iter()
                .any(|l| l.color_intensity[0] > 0.9 && l.color_intensity[1] < 0.2),
            "Bridge red alert snapshot must include red PointLights"
        );

        if let Some(dir) = out_dir {
            let dir_path = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir_path);
            let meshes = crate::procgen::build_all_meshes(&sim.world.map);
            let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
            renderer.upload_meshes(&meshes);
            renderer
                .render_to_png(&snap_duel, &dir_path.join("cruiser_broadside_duel.png"))
                .unwrap();
            renderer
                .render_to_png(&snap_int, &dir_path.join("cruiser_bridge_red_alert.png"))
                .unwrap();
        }
    }

    #[test]
    fn prd038_title_f_toggle_dominion_spawns_orbital_hangar_and_ticket_inversion() {
        let mut sim = Simulation::new(42);
        let tel = TelemetrySnapshot::default();
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.player().faction, Faction::Vanguard);
        let seed0 = sim.world.seed;
        let van_spawn = sim.world.player().position;
        let rev0 = sim.map_generation_rev;

        // 1. Live Title [F] toggles Vanguard -> Dominion while staying on Title & preserving seed
        let mut press_f = InputState::default();
        press_f.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &press_f);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.seed, seed0);
        assert_eq!(sim.map_generation_rev, rev0 + 1);
        assert_eq!(sim.world.player().faction, Faction::Dominion);
        assert_eq!(sim.map_overrides.player_faction, Some(Faction::Dominion));
        let dom_home = sim.world.command_posts[sim.world.map.dominion_home_cp()].position;
        let dom_spawn = sim.world.player().position;
        assert!(
            dom_spawn.distance(dom_home) < 42.0,
            "Dominion player must spawn near Dominion Home CP (dist={})",
            dom_spawn.distance(dom_home)
        );
        assert!(dom_spawn.distance(van_spawn) > 60.0);

        // Title HUD reflects Dominion side
        let snap_title = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(snap_title.hud.player_faction, Faction::Dominion);

        // 2. Xbox [LB] on Title toggles Dominion -> Vanguard
        let mut lb_in = InputState::default();
        lb_in
            .gamepad
            .update(&crate::platform::gamepad::GamepadSnapshot {
                connected: true,
                lb: true,
                ..Default::default()
            });
        sim.step(1.0 / 60.0, &lb_in);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.player().faction, Faction::Vanguard);

        // 3. Indoor mode with --faction dominion spawns inside Dominion side near Dominion Home CP
        let dom_ind_ovr = MapOverrides {
            building_density: Some(crate::terrain_math::BuildingDensity::Indoor),
            player_faction: Some(Faction::Dominion),
            ..MapOverrides::default()
        };
        let sim_ind = Simulation::new_with_overrides(77, dom_ind_ovr);
        assert_eq!(sim_ind.world.player().faction, Faction::Dominion);
        let dom_ind_home =
            sim_ind.world.command_posts[sim_ind.world.map.dominion_home_cp()].position;
        assert!(
            sim_ind.world.player().position.distance(dom_ind_home) < 48.0,
            "Dominion indoor spawn must sit near Dominion home hangar bay"
        );

        // 4. Dominion friendly-CP filtering & IDS SOVEREIGN orbital hangar spawn + preview camera
        let dom_ovr = MapOverrides {
            player_faction: Some(Faction::Dominion),
            ..MapOverrides::default()
        };
        let mut dom_sim = Simulation::new_with_overrides(101, dom_ovr);
        dom_sim.game_phase = GamePhase::Respawn;
        for (i, cp) in dom_sim.world.command_posts.iter_mut().enumerate() {
            cp.owner = if i == dom_sim.world.map.dominion_home_cp() {
                Faction::Dominion
            } else {
                Faction::Vanguard
            };
        }
        assert!(!dom_sim.is_valid_spawn_id(dom_sim.world.map.vanguard_home_cp()));
        assert!(dom_sim.is_valid_spawn_id(dom_sim.world.map.dominion_home_cp()));
        assert!(dom_sim.orbital_spawn_available());
        dom_sim.selected_spawn_cp = ORBITAL_SPAWN_ID;
        let cam_orb = dom_sim.compute_instant_camera();
        let sov_pos = dom_sim.world.capital_ships[1].position;
        assert!(
            cam_orb.target.distance(sov_pos) < 12.0,
            "Dominion orbital respawn preview camera must orbit IDS SOVEREIGN"
        );
        dom_sim.respawn_player();
        assert_eq!(dom_sim.world.player().on_cruiser_hangar, Some(1));
        assert!(
            dom_sim.world.capital_ships[1].is_in_hangar(dom_sim.world.player().position),
            "Dominion orbital respawn must land inside IDS SOVEREIGN hangar"
        );

        // 5. Boarding VCS RESOLUTE as Dominion fires enemy flagship boarding alert
        dom_sim.game_phase = GamePhase::Playing;
        let res_hangar = dom_sim.world.capital_ships[0].hangar_center_world();
        {
            let p = dom_sim.world.player_mut();
            p.position = res_hangar;
            p.velocity = Vec3::ZERO;
            p.on_cruiser_hangar = Some(0);
        }
        dom_sim.boarded_enemy_cruiser_alerted = false;
        let idle = InputState::default();
        dom_sim.step(1.0 / 60.0, &idle);
        assert_eq!(
            dom_sim.control_alert_text,
            "BOARDED VCS RESOLUTE // SABOTAGE CORES"
        );

        // 6. Ticket deduction & Victory/Defeat inversion for Dominion
        let mut s_die = Simulation::new_with_overrides(42, dom_ovr);
        s_die.game_phase = GamePhase::Playing;
        let start_d = s_die.dominion_tickets;
        let start_v = s_die.vanguard_tickets;
        s_die.world.player_mut().alive = false;
        s_die.step(1.0 / 60.0, &idle);
        assert_eq!(s_die.dominion_tickets, start_d - 1);
        assert_eq!(s_die.vanguard_tickets, start_v);
        assert_eq!(s_die.game_phase, GamePhase::Respawn);

        let mut s_win = Simulation::new_with_overrides(42, dom_ovr);
        s_win.game_phase = GamePhase::Playing;
        s_win.vanguard_tickets = 0;
        s_win.dominion_tickets = 60;
        s_win.step(1.0 / 60.0, &idle);
        assert_eq!(s_win.game_phase, GamePhase::Victory);

        let mut s_lose = Simulation::new_with_overrides(42, dom_ovr);
        s_lose.game_phase = GamePhase::Playing;
        s_lose.vanguard_tickets = 45;
        s_lose.dominion_tickets = 0;
        s_lose.step(1.0 / 60.0, &idle);
        assert_eq!(s_lose.game_phase, GamePhase::Defeat);

        // 7. Dominion ticket bleed alert triggers ONLY on dominion_ticket_bleed
        let mut s_bleed = Simulation::new_with_overrides(42, dom_ovr);
        s_bleed.game_phase = GamePhase::Playing;
        for cp in &mut s_bleed.world.command_posts {
            cp.owner = Faction::Vanguard;
        }
        let bleed_snap = s_bleed.build_snapshot(&tel, 16.0 / 9.0);
        assert!(bleed_snap.hud.dominion_ticket_bleed);
        assert!(
            bleed_snap
                .hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "TICKET BLEED"),
            "Dominion must see TICKET BLEED when Vanguard holds majority"
        );
    }

    #[test]
    fn prd038_combat_doctrine_modifiers_damage_cooling_rof_and_hs_bonus() {
        let spec = weapons::weapon_spec(InfantryClass::Trooper, WeaponVariant::PrimaryA);
        let mut van_sim = Simulation::new(11);
        let mut dom_sim = Simulation::new_with_overrides(
            11,
            MapOverrides {
                player_faction: Some(Faction::Dominion),
                ..MapOverrides::default()
            },
        );
        van_sim.world.projectiles.clear();
        dom_sim.world.projectiles.clear();
        weapons::spawn_weapon_shots(
            &mut van_sim.world,
            spec,
            AwardTier::Mk1,
            Faction::Vanguard,
            true,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::X,
            1.0,
            0.0,
            false,
            false,
            0.0,
            1,
        );
        weapons::spawn_weapon_shots(
            &mut dom_sim.world,
            spec,
            AwardTier::Mk1,
            Faction::Dominion,
            true,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::X,
            1.0,
            0.0,
            false,
            false,
            0.0,
            1,
        );
        let v_dmg = van_sim.world.projectiles[0].damage;
        let d_dmg = dom_sim.world.projectiles[0].damage;
        assert!(
            (d_dmg - v_dmg * 1.08).abs() < 1e-3,
            "Dominion weapon damage must be 1.08x Vanguard ({d_dmg} vs {v_dmg})"
        );

        // Vanguard WeaponShot gets +0.05 precision headshot bonus; Dominion gets +0.00
        let target_base = Vec3::new(0.0, van_sim.world.map.terrain_height(0.0, 0.0), 0.0);
        for (sim, atk_fac, vic_fac, expected_mul) in [
            (
                &mut van_sim,
                Faction::Vanguard,
                Faction::Dominion,
                1.45 + 0.05,
            ),
            (&mut dom_sim, Faction::Dominion, Faction::Vanguard, 1.45),
        ] {
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            let start_ehp = {
                let v = &mut sim.world.troopers[1];
                v.alive = true;
                v.faction = vic_fac;
                v.apply_class(InfantryClass::Heavy);
                v.spawn_invuln_timer = 0.0;
                v.position = target_base;
                v.max_health + v.max_shield
            };
            let base_d = 40.0;
            sim.world.projectiles.clear();
            sim.world.spawn_projectile(Projectile {
                position: target_base + Vec3::new(0.0, 1.62, -2.0),
                origin: target_base + Vec3::new(0.0, 1.62, -2.0),
                velocity: Vec3::new(0.0, 0.0, 500.0),
                faction: atk_fac,
                kind: ProjectileKind::WeaponShot {
                    weapon_id: spec.id,
                    tier: 0,
                    bounces_left: 0,
                    pierce_left: 0,
                    flags: 0,
                    last_hit_id: u8::MAX,
                },
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: base_d,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 1.0, 1.0, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let rem = sim.world.troopers[1].health + sim.world.troopers[1].shield;
            let dealt = start_ehp - rem;
            assert!(
                (dealt - base_d * expected_mul).abs() < 0.2,
                "{atk_fac:?} HS expected {}, got {dealt}",
                base_d * expected_mul
            );
        }

        // Cooling rate: Vanguard (1.12x) cools faster than Dominion (0.94x)
        van_sim.world.player_mut().weapon_heat = 0.8;
        dom_sim.world.player_mut().weapon_heat = 0.8;
        van_sim.step(0.25, &InputState::default());
        dom_sim.step(0.25, &InputState::default());
        assert!(
            van_sim.world.player().weapon_heat < dom_sim.world.player().weapon_heat,
            "Vanguard heat must cool faster than Dominion"
        );
    }

    #[test]
    fn prd038_capture_faction_title_and_dominion_hud_when_env_set() {
        let Ok(out_dir) = std::env::var("ORBITAL_CAPTURE_FACTION_DIR") else {
            return;
        };
        let dir_path = std::path::Path::new(&out_dir);
        std::fs::create_dir_all(dir_path).unwrap();
        let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
        let tel = TelemetrySnapshot::default();

        // Shot 1: Title screen toggled via [F] to SIDE: DOMINION on Large Mixed
        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                map_size: Some(crate::terrain_math::MapSize::Large),
                building_density: Some(crate::terrain_math::BuildingDensity::Mixed),
                ..MapOverrides::default()
            },
        );
        let meshes = crate::procgen::build_all_meshes(&sim.world.map);
        renderer.upload_meshes(&meshes);
        let mut press_f = InputState::default();
        press_f.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &press_f);
        assert_eq!(sim.world.player().faction, Faction::Dominion);
        let snap_title = sim.build_snapshot(&tel, 16.0 / 9.0);
        renderer
            .render_to_png(&snap_title, &dir_path.join("faction_title_toggle.png"))
            .unwrap();

        // Shot 2: Dominion Playing HUD showing crimson ally/enemy IFF inversion & combat
        let mut enter = InputState::default();
        enter.set_key(Key::Enter, true);
        sim.step(1.0 / 60.0, &enter);
        let idle = InputState::default();
        for _ in 0..90 {
            sim.step(1.0 / 60.0, &idle);
        }
        // Position player facing a Vanguard enemy and Dominion ally in clear view near center CP
        let center_idx = sim.world.map.center_cp_idx();
        let cp = sim.world.command_posts[center_idx].position;
        let dom_home = sim.world.command_posts[sim.world.map.dominion_home_cp()].position;
        let fwd = Vec3::new(cp.x - dom_home.x, 0.0, cp.z - dom_home.z).normalize_or_zero();
        let right = Vec3::new(-fwd.z, 0.0, fwd.x);
        let ppos = cp - fwd * 26.0;
        let py = sim.world.ground_support_y(ppos.x, ppos.z);
        let yaw = (-fwd.x).atan2(-fwd.z);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(ppos.x, py, ppos.z);
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.yaw = yaw;
            p.legs_yaw = yaw;
            p.pitch = 0.04;
            p.health = 104.0;
            p.shield = 26.0;
        }
        let fx = cp.x + fwd.x * 2.0;
        let fz = cp.z + fwd.z * 2.0;
        let fy = sim.world.ground_support_y(fx, fz);
        if let Some(foe) = sim
            .world
            .troopers
            .iter_mut()
            .skip(1)
            .find(|t| t.faction == Faction::Vanguard)
        {
            foe.alive = true;
            foe.position = Vec3::new(fx, fy, fz);
            foe.velocity = Vec3::ZERO;
            foe.grounded = true;
            foe.health = foe.max_health * 0.72;
            foe.shield = 0.0;
        }
        let ax = ppos.x + fwd.x * 11.0 - right.x * 5.0;
        let az = ppos.z + fwd.z * 11.0 - right.z * 5.0;
        let ay = sim.world.ground_support_y(ax, az);
        if let Some(ally) = sim
            .world
            .troopers
            .iter_mut()
            .skip(1)
            .find(|t| t.faction == Faction::Dominion)
        {
            ally.alive = true;
            ally.position = Vec3::new(ax, ay, az);
            ally.velocity = Vec3::ZERO;
            ally.grounded = true;
        }
        sim.cam_rig = CameraRig::default();
        let snap_play = sim.build_snapshot(&tel, 16.0 / 9.0);
        renderer
            .render_to_png(&snap_play, &dir_path.join("dominion_playing_hud.png"))
            .unwrap();
    }

    #[test]
    fn prd039_ai_aegis_deploys_dome_on_contested_cp_and_captures_showcase() {
        use crate::terrain_math::{BuildingDensity, MapOverrides};
        let out_dir = std::env::var("ORBITAL_CAPTURE_DIR").ok();

        // 1. Verify AI Aegis Warden deploys a Dome Shield on a contested Command Post
        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Playing;
        let cp_idx = sim.world.map.center_cp_idx();
        let cp_pos = sim.world.command_posts[cp_idx].position;
        sim.world.command_posts[cp_idx].contested = true;
        sim.world.dome_shields.clear();
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        {
            let ai_t = &mut sim.world.troopers[1];
            ai_t.faction = Faction::Vanguard;
            ai_t.apply_class(InfantryClass::Aegis);
            ai_t.alive = true;
            ai_t.grounded = true;
            ai_t.position = cp_pos + Vec3::new(1.5, 0.0, 0.0);
            ai_t.secondary_cooldown = 0.0;
        }
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        assert!(
            !sim.world.dome_shields.is_empty(),
            "AI Aegis Warden must deploy a Dome Shield when contesting a Command Post"
        );
        assert!(sim.world.troopers[1].secondary_cooldown > 0.0);

        // 2. Verify hotkey [6] maps to Aegis Warden for Vanguard & Infiltrator for Dominion
        sim.player_score = 800;
        sim.unlocked_jet = true;
        sim.unlocked_infiltrator = true;
        let mut k6 = InputState::default();
        k6.set_key(Key::Num6, true);
        sim.step(1.0 / 60.0, &k6);
        assert_eq!(sim.selected_class, InfantryClass::Aegis);
        assert_eq!(sim.world.player().class, InfantryClass::Aegis);
        assert_eq!(
            sim.world.player().riot_shield_max_hp,
            shields::RIOT_SHIELD_HP_AEGIS
        );
        assert_eq!(
            read_class_hotkey(&k6, Faction::Dominion),
            Some(InfantryClass::Infiltrator)
        );
        assert_eq!(
            read_class_hotkey(&k6, Faction::Vanguard),
            Some(InfantryClass::Aegis)
        );

        let Some(dir) = out_dir else {
            return;
        };
        let dir_path = std::path::Path::new(&dir);
        let _ = std::fs::create_dir_all(dir_path);

        // --- Shot 1: riot_shield_breach.png (Indoor corridor breach!) ---
        {
            let mut s1 = Simulation::new_with_overrides(
                42,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    ..MapOverrides::default()
                },
            );
            s1.game_phase = GamePhase::Playing;
            s1.player_score = 820;
            s1.unlocked_jet = true;
            s1.unlocked_infiltrator = true;
            s1.selected_class = InfantryClass::Aegis;
            s1.world.dome_shields.clear();
            for t in s1.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            let c_idx = s1.world.map.center_cp_idx();
            let atrium = s1.world.command_posts[c_idx].position;
            let floor_y = atrium.y;
            // Frame cleanly down an unobstructed side lane beside the central CP beacon
            let lane_x = atrium.x + 8.5;
            let p_pos = Vec3::new(lane_x, floor_y, atrium.z + 5.2);
            {
                let p = s1.world.player_mut();
                p.alive = true;
                p.faction = Faction::Vanguard;
                p.apply_class(InfantryClass::Aegis);
                p.position = p_pos;
                p.yaw = 0.0; // faces -Z toward Dominion Heavy
                p.legs_yaw = 0.0;
                p.pitch = 0.0;
                p.aiming = true;
                p.riot_shield_hp = 192.0;
                p.riot_shield_flash = 0.72;
            }
            let e_pos = Vec3::new(lane_x, floor_y, atrium.z - 2.6);
            {
                let e = &mut s1.world.troopers[1];
                e.alive = true;
                e.faction = Faction::Dominion;
                e.apply_class(InfantryClass::Heavy);
                e.position = e_pos;
                e.yaw = PI; // faces +Z toward player
                e.legs_yaw = PI;
                e.pitch = 0.0;
                e.aiming = true;
                e.riot_shield_hp = 152.0;
                e.riot_shield_flash = 0.45;
            }
            // Incoming red blaster bolts & shield spark impact right in front of the Vanguard shield
            for k in 0..3 {
                let z = atrium.z - 0.6 + (k as f32) * 1.9;
                s1.world.projectiles.push(Projectile {
                    position: Vec3::new(lane_x + (k as f32 - 1.0) * 0.22, floor_y + 1.22, z),
                    origin: e_pos + Vec3::new(0.0, 1.22, 0.0),
                    velocity: Vec3::new(0.0, 0.0, 240.0),
                    faction: Faction::Dominion,
                    kind: ProjectileKind::InfantryBlaster,
                    owner_is_player: false,
                    source: ProjectileSource::Inferred,
                    damage: 20.0,
                    splash_radius: 0.0,
                    ttl: 1.0,
                    max_ttl: 1.0,
                    scale: Vec3::new(0.55, 0.55, 1.65),
                    color: [1.0, 0.22, 0.20, 1.0],
                    homing_target: None,
                });
            }
            s1.world.spawn_explosion(
                p_pos + Vec3::new(-0.14, 1.20, -0.68),
                0.85,
                [0.48, 0.94, 1.0, 1.0],
                0.28,
            );
            let tel = TelemetrySnapshot {
                fps: 120.0,
                frame_ms: 8.3,
                altitude_m: floor_y,
                regime: AltitudeRegime::Ground,
                player_pos: p_pos,
                ..TelemetrySnapshot::default()
            };
            let cam_ov = CameraOverride {
                eye: p_pos + Vec3::new(3.6, 1.95, 1.8),
                target: Vec3::new(lane_x, floor_y + 1.15, atrium.z + 1.1),
                up: Vec3::Y,
                fov_deg: 62.0,
                reentry_intensity: 0.0,
                damage_flash: 0.0,
                speed_factor: 0.0,
            };
            let snap = s1.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_ov));
            let meshes = crate::procgen::build_all_meshes(&s1.world.map);
            let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
            renderer.upload_meshes(&meshes);
            renderer
                .render_to_png(&snap, &dir_path.join("riot_shield_breach.png"))
                .unwrap();
        }

        // --- Shot 2: dome_shield_cp.png (Outdoor Command Post dome firefight!) ---
        {
            let mut s2 = Simulation::new(42);
            s2.game_phase = GamePhase::Playing;
            s2.player_score = 820;
            s2.unlocked_jet = true;
            s2.unlocked_infiltrator = true;
            s2.selected_class = InfantryClass::Aegis;
            let c_idx = s2.world.map.center_cp_idx();
            let cp_pos = s2.world.command_posts[c_idx].position;
            let dome_x = cp_pos.x + 8.5;
            let dome_z = cp_pos.z + 4.5;
            let gy = s2.world.map.terrain_height(dome_x, dome_z);
            let dome_center = Vec3::new(dome_x, gy + 0.05, dome_z);
            s2.world.command_posts[c_idx].contested = true;
            s2.world.dome_shields.clear();
            let pid = s2.world.player().id;
            shields::deploy_dome_shield(&mut s2.world, pid, Faction::Vanguard, dome_center, true);
            if let Some(d) = s2.world.dome_shields.first_mut() {
                d.health = 290.0;
                d.ttl = 8.4;
                d.hit_flash = 0.08;
            }
            for t in s2.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            {
                let p = s2.world.player_mut();
                p.alive = true;
                p.faction = Faction::Vanguard;
                p.apply_class(InfantryClass::Aegis);
                p.position = Vec3::new(dome_x - 1.3, gy, dome_z + 1.2);
                p.yaw = -0.35;
                p.legs_yaw = -0.35;
                p.aiming = true;
                p.riot_shield_hp = 225.0;
            }
            for (idx, off) in [
                (1, Vec3::new(1.4, 0.0, 0.6)),
                (2, Vec3::new(10.5, 0.0, -4.2)),
                (3, Vec3::new(-9.8, 0.0, -4.6)),
            ] {
                let wx = dome_x + off.x;
                let wz = dome_z + off.z;
                let wy = s2.world.map.terrain_height(wx, wz);
                let t = &mut s2.world.troopers[idx];
                t.alive = true;
                if idx == 1 {
                    t.faction = Faction::Vanguard;
                    t.apply_class(InfantryClass::Trooper);
                    t.yaw = 0.25;
                } else {
                    t.faction = Faction::Dominion;
                    t.apply_class(InfantryClass::Heavy);
                    t.yaw = (-(dome_x - wx)).atan2(-(dome_z - wz));
                }
                t.legs_yaw = t.yaw;
                t.position = Vec3::new(wx, wy, wz);
            }
            // Enemy red bolts streaking toward & sparking off the crisp cyan geodesic dome shell!
            for (from_x, from_z, frac) in [
                (10.5f32, -4.2f32, 0.36f32),
                (-9.8, -4.6, 0.42),
                (10.5, -4.2, 0.56),
            ] {
                let src = Vec3::new(dome_x + from_x, gy + 1.3, dome_z + from_z);
                let to_d = (dome_center + Vec3::new(0.0, 1.4, 0.0) - src).normalize_or_zero();
                let bp = src + to_d * (src.distance(dome_center) * frac);
                s2.world.projectiles.push(Projectile {
                    position: bp,
                    origin: src,
                    velocity: to_d * 235.0,
                    faction: Faction::Dominion,
                    kind: ProjectileKind::InfantryBlaster,
                    owner_is_player: false,
                    source: ProjectileSource::Inferred,
                    damage: 28.0,
                    splash_radius: 0.0,
                    ttl: 1.0,
                    max_ttl: 1.0,
                    scale: Vec3::new(0.75, 0.75, 2.0),
                    color: [1.0, 0.24, 0.20, 1.0],
                    homing_target: None,
                });
            }
            s2.world.spawn_explosion(
                dome_center + Vec3::new(4.7, 1.5, -1.9),
                1.4,
                [1.0, 0.56, 0.22, 1.0],
                0.32,
            );
            let tel = TelemetrySnapshot {
                fps: 120.0,
                frame_ms: 8.3,
                altitude_m: gy + 12.0,
                regime: AltitudeRegime::Ground,
                player_pos: s2.world.player().position,
                ..TelemetrySnapshot::default()
            };
            let cam_ov = CameraOverride {
                eye: dome_center + Vec3::new(2.0, 3.8, 12.4),
                target: dome_center + Vec3::new(0.0, 1.6, 0.0),
                up: Vec3::Y,
                fov_deg: 60.0,
                reentry_intensity: 0.0,
                damage_flash: 0.0,
                speed_factor: 0.0,
            };
            let snap = s2.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_ov));
            let meshes = crate::procgen::build_all_meshes(&s2.world.map);
            let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
            renderer.upload_meshes(&meshes);
            renderer
                .render_to_png(&snap, &dir_path.join("dome_shield_cp.png"))
                .unwrap();
        }
    }

    #[test]
    fn prd043_ai_enters_compounds_reaches_cps_and_walks_rooftop_ramp_with_zero_pinning() {
        use crate::terrain_math::{BiomeId, BuildingDensity, MapOverrides, MapSize};
        use crate::world::InfantryAiState;

        let cases = [(42u64, BiomeId::VerdantHigh), (77u64, BiomeId::RedCanyon)];
        let idle = InputState::default();
        let dt = 1.0 / 60.0;

        for (seed, biome) in cases {
            let mut sim = Simulation::new_with_overrides(
                seed,
                MapOverrides {
                    biome: Some(biome),
                    building_density: Some(BuildingDensity::Mixed),
                    map_size: Some(MapSize::Medium),
                    ..MapOverrides::default()
                },
            );
            sim.game_phase = GamePhase::Playing;
            sim.world.player_mut().alive = false;
            sim.world.player_mut().respawn_timer = 999.0;

            // 1. Zero initial ground troopers spawned inside solid walls or cover
            for t in sim.world.troopers.iter().skip(1) {
                if t.alive && t.cruiser_home.is_none() {
                    assert!(
                        !sim.world.overlaps_any_structure(t.position, 0.42, 1.80),
                        "seed {seed} ({biome:?}): initial trooper {} spawned inside solid at {:?}",
                        t.id,
                        t.position
                    );
                }
            }

            // 2. Verify walkable exterior rooftop ramp climbs cleanly onto the compound roof deck
            if let Some(&ramp) = sim.world.arch.outpost_ramps.first() {
                let mut pos =
                    ramp.foot_pos - Vec3::new(ramp.up_dir.x * 1.4, 0.0, ramp.up_dir.y * 1.4);
                pos.y = sim.world.ground_support_y(pos.x, pos.z);
                let mut vel = Vec3::ZERO;
                let mut grounded = true;
                let mut max_y = pos.y;
                for _ in 0..160 {
                    let wish = Vec3::new(ramp.up_dir.x * 6.5, vel.y, ramp.up_dir.y * 6.5);
                    let mv = crate::physics::move_and_slide_infantry(
                        &sim.world, pos, wish, dt, 0.55, 1.85, grounded, 1080.0,
                    );
                    pos = mv.position;
                    vel = mv.velocity;
                    grounded = mv.grounded;
                    max_y = max_y.max(pos.y);
                }
                assert!(
                    max_y >= ramp.foot_pos.y + ramp.rise - 0.65,
                    "seed {seed} ({biome:?}): trooper failed to walk up rooftop ramp (max_y={max_y:.2}, target>={:.2})",
                    ramp.foot_pos.y + ramp.rise - 0.65
                );
            }

            // 3. 25 s live combat sim: verify AI enters compounds, reaches CPs, never respawns in walls,
            //    and never suffers prolonged wall pinning!
            let n = sim.world.troopers.len();
            let mut prev_alive = vec![false; n];
            let mut anchor: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
            let mut stall_ticks = vec![0u32; n];
            let mut max_stall_s = 0.0f32;
            let mut ever_indoor = vec![false; n];
            let mut ever_reached_cp = vec![false; n];
            let mut ever_entered_compound_cp = 0usize;
            for (i, t) in sim.world.troopers.iter().enumerate() {
                prev_alive[i] = t.alive;
            }

            let van_home = sim.world.map.vanguard_home_cp();
            let dom_home = sim.world.map.dominion_home_cp();
            for _step in 0..1500 {
                sim.step(dt, &idle);
                for (i, t) in sim.world.troopers.iter().enumerate().skip(1) {
                    if t.cruiser_home.is_some() || t.in_vehicle() {
                        continue;
                    }
                    if t.alive && !prev_alive[i] {
                        assert!(
                            !sim.world.overlaps_any_structure(t.position, 0.42, 1.80),
                            "seed {seed} ({biome:?}): respawned trooper {} inside wall at {:?}",
                            t.id,
                            t.position
                        );
                        anchor[i] = t.position;
                        stall_ticks[i] = 0;
                    }
                    prev_alive[i] = t.alive;
                    if !t.alive {
                        continue;
                    }
                    if sim.world.arch.is_in_floorplan(t.position) {
                        ever_indoor[i] = true;
                    }
                    let own_home = if t.faction == Faction::Vanguard {
                        van_home
                    } else {
                        dom_home
                    };
                    for cp in &sim.world.command_posts {
                        if cp.spec.id == own_home {
                            continue;
                        }
                        let d_xz =
                            (t.position.x - cp.position.x).hypot(t.position.z - cp.position.z);
                        if d_xz <= 28.0 {
                            ever_reached_cp[i] = true;
                            if sim.world.arch.is_in_floorplan(t.position) {
                                ever_entered_compound_cp += 1;
                            }
                        }
                    }
                    if (t.position - anchor[i]).xz().length() >= 1.2 {
                        anchor[i] = t.position;
                        stall_ticks[i] = 0;
                    } else if t.ai_state == InfantryAiState::AdvanceToObjective {
                        stall_ticks[i] += 1;
                        max_stall_s = max_stall_s.max((stall_ticks[i] as f32) * dt);
                    } else {
                        stall_ticks[i] = 0;
                        anchor[i] = t.position;
                    }
                }
            }

            let indoor_ai = ever_indoor.iter().filter(|&&v| v).count();
            let cp_ai = ever_reached_cp.iter().filter(|&&v| v).count();
            assert!(
                indoor_ai >= 4,
                "seed {seed} ({biome:?}): expected >= 4 AI troopers entering compounds in 25s, got {indoor_ai}"
            );
            assert!(
                cp_ai >= 6,
                "seed {seed} ({biome:?}): expected >= 6 AI troopers reaching non-home CPs in 25s, got {cp_ai}"
            );
            assert!(
                ever_entered_compound_cp >= 10,
                "seed {seed} ({biome:?}): expected sustained indoor CP compound presence, got {ever_entered_compound_cp} ticks"
            );
            assert!(
                max_stall_s < 3.5,
                "seed {seed} ({biome:?}): prolonged wall pinning detected ({max_stall_s:.2}s)"
            );
        }
    }

    #[test]
    fn prd046_pause_menu_haptics_toggle_and_persistence() {
        let mut sim = Simulation::new(4601);
        assert!(sim.haptics_enabled);
        sim.game_phase = GamePhase::Playing;
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        let _ = sim.take_haptic();

        // Enter Pause menu
        let mut pause_in = InputState::default();
        pause_in.set_key(Key::P, true);
        sim.step(1.0 / 60.0, &pause_in);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        let frozen_t = sim.time;

        // Press [H] while Paused: ON -> OFF (silent, stays paused, time frozen)
        let mut press_h = InputState::default();
        press_h.set_key(Key::H, true);
        let (ev_off, eng_off) = sim.step(1.0 / 60.0, &press_h);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert_eq!(sim.time, frozen_t);
        assert!(!sim.haptics_enabled);
        assert!(ev_off.is_empty());
        assert!(eng_off.muted);
        assert_eq!(
            sim.take_haptic(),
            None,
            "toggling haptics OFF must emit zero pulse"
        );
        let snap_off = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(!snap_off.hud.haptics_enabled);

        // Click HAPTICS button at 1920x1080: OFF -> ON (emits single UiSelect tick)
        let pl = menu_layout::PauseMenuLayout::from_screen(1920.0, 1080.0);
        let mut click_h = InputState {
            window_width: 1920,
            window_height: 1080,
            mouse_pos: pl.button_center_px(menu_layout::PauseButton::Haptics),
            ..InputState::default()
        };
        click_h.set_mouse_left(true);
        sim.step(1.0 / 60.0, &click_h);
        assert_eq!(sim.game_phase, GamePhase::Paused);
        assert_eq!(sim.time, frozen_t);
        assert!(sim.haptics_enabled);
        assert_eq!(
            sim.take_haptic(),
            Some(HapticCue::UiSelect),
            "toggling haptics ON must emit immediate UiSelect detent"
        );
        let snap_on = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap_on.hud.haptics_enabled);

        // Preference persists across reset_match() and return_to_title()
        sim.set_haptics_enabled(false);
        sim.reset_match();
        assert!(!sim.haptics_enabled);
        sim.return_to_title();
        assert!(!sim.haptics_enabled);
    }

    #[test]
    fn prd056_web_haptics_engine_pause_toggle_and_packed_rumble_pipeline() {
        use crate::platform::HapticsEngine;

        let mut sim = Simulation::new(5601);
        let mut engine = HapticsEngine::new(true, false);
        sim.game_phase = GamePhase::Playing;

        let step_web_frame = |sim: &mut Simulation,
                              engine: &mut HapticsEngine,
                              input: &InputState,
                              dt: f32|
         -> u32 {
            let _ = sim.step(1.0 / 60.0, input);
            engine.set_enabled(sim.haptics_enabled);
            if let Some(cue) = sim.take_haptic() {
                engine.queue(cue);
            }
            engine.set_enabled(sim.haptics_enabled);
            let _ = engine.flush_rumble(dt);
            engine.take_rumble_packed()
        };

        // Enter Pause menu
        let mut pause_in = InputState::default();
        pause_in.set_key(Key::P, true);
        let _ = step_web_frame(&mut sim, &mut engine, &pause_in, 0.20);
        assert_eq!(sim.game_phase, GamePhase::Paused);

        // Press [H] while paused -> disables both sim and web HapticsEngine (returns 0)
        let mut press_h = InputState::default();
        press_h.set_key(Key::H, true);
        let packed_off = step_web_frame(&mut sim, &mut engine, &press_h, 0.20);
        assert!(!sim.haptics_enabled);
        assert!(!engine.is_enabled());
        assert_eq!(packed_off, 0);

        // Press [H] again -> re-enables and emits immediate packed UiSelect rumble
        let mut press_h_on = InputState::default();
        press_h_on.set_key(Key::H, true);
        let packed_on = step_web_frame(&mut sim, &mut engine, &press_h_on, 0.20);
        assert!(sim.haptics_enabled);
        assert!(engine.is_enabled());
        assert_eq!(packed_on, HapticCue::UiSelect.pack_u32());
        let (cue, dur_ms, strong, weak) =
            HapticCue::unpack_u32(packed_on).expect("valid packed UiSelect");
        assert_eq!(cue, HapticCue::UiSelect);
        assert_eq!(dur_ms, 22);
        assert!(strong.abs() < 1e-6);
        assert!((weak - 0.18).abs() <= 0.5 / 255.0 + 1e-6);
        // Consumed once -> subsequent poll without new cue yields 0
        assert_eq!(engine.take_rumble_packed(), 0);
    }

    #[test]
    fn prd046_weapons_automatic_never_emit_heavy_shot_while_ordnance_does() {
        // Silence AI troopers/fighters so only player weapon cues are observed
        let make_quiet_sim = || {
            let mut sim = Simulation::new(4602);
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
            }
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Ai {
                    s.alive = false;
                }
            }
            for tk in &mut sim.world.hover_tanks {
                if tk.pilot == PilotKind::Ai {
                    tk.alive = false;
                }
            }
            sim.world.projectiles.clear();
            let _ = sim.take_haptic();
            sim
        };

        // 1. Automatic / rapid-fire primaries MUST NOT emit HeavyShot
        for (class, variant) in [
            (InfantryClass::Trooper, WeaponVariant::PrimaryA),
            (InfantryClass::Trooper, WeaponVariant::PrimaryB),
            (InfantryClass::Engineer, WeaponVariant::PrimaryB),
            (InfantryClass::Jet, WeaponVariant::PrimaryA),
            (InfantryClass::Infiltrator, WeaponVariant::PrimaryA),
            (InfantryClass::Aegis, WeaponVariant::PrimaryA),
        ] {
            let mut sim = make_quiet_sim();
            sim.selected_class = class;
            sim.set_class_weapon(class, variant);
            {
                let p = sim.world.player_mut();
                p.apply_class(class);
                p.weapon_variant = variant;
                p.pitch = 0.35; // aim cleanly into open sky so no splash/hit
                p.fire_cooldown = 0.0;
            }
            let mut fire = InputState::default();
            fire.set_key(Key::F, true);
            for _ in 0..8 {
                sim.step(1.0 / 60.0, &fire);
                let cue = sim.take_haptic();
                assert_ne!(
                    cue,
                    Some(HapticCue::HeavyShot),
                    "automatic weapon {:?}/{:?} must never emit HeavyShot",
                    class,
                    variant
                );
                fire.begin_frame();
            }
        }

        // 2. Heavy single-shot primaries (Rail Rifle, Scattergun, Plasma Mortar) DO emit HeavyShot
        for (class, variant) in [
            (InfantryClass::Marksman, WeaponVariant::PrimaryA),
            (InfantryClass::Engineer, WeaponVariant::PrimaryA),
            (InfantryClass::Heavy, WeaponVariant::PrimaryB),
        ] {
            let mut sim = make_quiet_sim();
            sim.selected_class = class;
            sim.set_class_weapon(class, variant);
            {
                let p = sim.world.player_mut();
                p.apply_class(class);
                p.weapon_variant = variant;
                p.pitch = 0.35;
                p.fire_cooldown = 0.0;
            }
            let mut fire = InputState::default();
            fire.set_key(Key::F, true);
            sim.step(1.0 / 60.0, &fire);
            assert_eq!(
                sim.take_haptic(),
                Some(HapticCue::HeavyShot),
                "heavy primary {:?}/{:?} must emit HeavyShot",
                class,
                variant
            );
        }

        // 3. Heavy AV Rocket secondary emits HeavyShot
        {
            let mut sim = make_quiet_sim();
            sim.selected_class = InfantryClass::Heavy;
            {
                let p = sim.world.player_mut();
                p.apply_class(InfantryClass::Heavy);
                p.pitch = 0.35;
                p.secondary_cooldown = 0.0;
                p.ammo = 4;
            }
            let mut sec = InputState::default();
            sec.set_key(Key::Q, true);
            sim.step(1.0 / 60.0, &sec);
            assert_eq!(sim.take_haptic(), Some(HapticCue::HeavyShot));
        }

        // 4. Starfighter rapid lasers MUST NOT emit HeavyShot, while Missile launch DOES emit HeavyShot
        {
            let mut sim = make_quiet_sim();
            let s_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
                .unwrap();
            let s_id = sim.world.starfighters[s_idx].id;
            sim.world.starfighters[s_idx].pilot = PilotKind::Player;
            sim.world.starfighters[s_idx].alive = true;
            sim.world.starfighters[s_idx].position.y += 180.0;
            sim.world.starfighters[s_idx].fire_cooldown = 0.0;
            sim.world.starfighters[s_idx].missile_cooldown = 0.0;
            sim.world.player_mut().in_ship_id = Some(s_id);
            let _ = sim.take_haptic();

            let mut laser_in = InputState::default();
            laser_in.set_key(Key::F, true);
            sim.step(1.0 / 60.0, &laser_in);
            assert_ne!(
                sim.take_haptic(),
                Some(HapticCue::HeavyShot),
                "starfighter rapid lasers must never emit HeavyShot"
            );

            let mut msl_in = InputState::default();
            msl_in.set_key(Key::Q, true);
            sim.step(1.0 / 60.0, &msl_in);
            assert_eq!(
                sim.take_haptic(),
                Some(HapticCue::HeavyShot),
                "starfighter missile/torpedo launch must emit HeavyShot"
            );
        }

        // 5. Hover Tank main cannon DOES emit HeavyShot; rapid coax blasters do NOT
        {
            let mut sim = make_quiet_sim();
            let t_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
                .unwrap();
            let t_id = sim.world.hover_tanks[t_idx].id;
            sim.world.hover_tanks[t_idx].pilot = PilotKind::Player;
            sim.world.hover_tanks[t_idx].alive = true;
            sim.world.hover_tanks[t_idx].fire_cooldown = 0.0;
            sim.world.hover_tanks[t_idx].coax_cooldown = 0.0;
            sim.world.player_mut().in_tank_id = Some(t_id);
            let _ = sim.take_haptic();

            let mut coax_in = InputState::default();
            coax_in.set_key(Key::Q, true);
            sim.step(1.0 / 60.0, &coax_in);
            assert_ne!(
                sim.take_haptic(),
                Some(HapticCue::HeavyShot),
                "tank rapid coax blasters must never emit HeavyShot"
            );

            let mut cannon_in = InputState::default();
            cannon_in.set_key(Key::F, true);
            sim.step(1.0 / 60.0, &cannon_in);
            assert_eq!(
                sim.take_haptic(),
                Some(HapticCue::HeavyShot),
                "tank main cannon must emit HeavyShot"
            );
        }
    }

    #[test]
    fn prd046_combat_lock_shield_board_overheat_landing_and_cp_cues() {
        let make_quiet_sim = || {
            let mut sim = Simulation::new(4603);
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
            }
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Ai {
                    s.alive = false;
                }
            }
            for tk in &mut sim.world.hover_tanks {
                if tk.pilot == PilotKind::Ai {
                    tk.alive = false;
                }
            }
            sim.world.projectiles.clear();
            let _ = sim.take_haptic();
            sim
        };

        // 1. Manual [X] target lock acquisition -> TargetLock
        {
            let mut sim = make_quiet_sim();
            let p_pos = sim.world.player().position;
            let p_fwd = sim.world.player().forward_horizontal();
            let e_pos = Vec3::new(
                p_pos.x + p_fwd.x * 16.0,
                sim.world
                    .ground_support_y(p_pos.x + p_fwd.x * 16.0, p_pos.z + p_fwd.z * 16.0),
                p_pos.z + p_fwd.z * 16.0,
            );
            let enemy = sim
                .world
                .troopers
                .iter_mut()
                .find(|t| !t.is_player && t.faction == Faction::Dominion)
                .unwrap();
            enemy.alive = true;
            enemy.in_ship_id = None;
            enemy.in_tank_id = None;
            enemy.position = e_pos;
            enemy.cloak_timer = 0.0;
            sim.world.player_mut().pitch = 0.0;

            let mut lock_in = InputState::default();
            lock_in.set_key(Key::X, true);
            sim.step(1.0 / 60.0, &lock_in);
            assert_eq!(sim.take_haptic(), Some(HapticCue::TargetLock));
        }

        // 2. HitConfirm (non-lethal) and KillConfirm preemption over HitConfirm (lethal)
        {
            let mut sim = make_quiet_sim();
            let p_pos = sim.world.player().position;
            let enemy_idx = sim
                .world
                .troopers
                .iter()
                .position(|t| !t.is_player && t.faction == Faction::Dominion)
                .unwrap();
            let e_pos = p_pos + Vec3::new(12.0, 0.0, 0.0);
            {
                let e = &mut sim.world.troopers[enemy_idx];
                e.alive = true;
                e.in_ship_id = None;
                e.in_tank_id = None;
                e.spawn_invuln_timer = 0.0;
                e.riot_shield_max_hp = 0.0;
                e.riot_shield_hp = 0.0;
                e.position = e_pos;
                e.health = 100.0;
                e.shield = 40.0;
            }
            // Non-lethal player bolt -> HitConfirm
            sim.world.spawn_projectile(Projectile {
                position: e_pos + Vec3::new(-1.0, 1.05, 0.0),
                origin: e_pos + Vec3::new(-1.0, 1.05, 0.0),
                velocity: Vec3::new(240.0, 0.0, 0.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: 20.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [0.2, 0.9, 1.0, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(sim.take_haptic(), Some(HapticCue::HitConfirm));

            // Lethal player bolt -> HitConfirm + KillConfirm on same tick => KillConfirm wins!
            sim.world.troopers[enemy_idx].health = 10.0;
            sim.world.troopers[enemy_idx].shield = 0.0;
            sim.world.spawn_projectile(Projectile {
                position: e_pos + Vec3::new(-1.0, 1.05, 0.0),
                origin: e_pos + Vec3::new(-1.0, 1.05, 0.0),
                velocity: Vec3::new(240.0, 0.0, 0.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: 50.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [0.2, 0.9, 1.0, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(sim.take_haptic(), Some(HapticCue::KillConfirm));
        }

        // 3. Player ShieldBreak (shield > 0 -> 0) and HeavyDamage (>= 24 dmg when shield = 0)
        {
            let mut sim = make_quiet_sim();
            let p_pos = sim.world.player().position;
            {
                let p = sim.world.player_mut();
                p.spawn_invuln_timer = 0.0;
                p.riot_shield_max_hp = 0.0;
                p.riot_shield_hp = 0.0;
                p.shield = 15.0;
                p.health = 100.0;
            }
            sim.world.spawn_projectile(Projectile {
                position: p_pos + Vec3::new(1.0, 1.05, 0.0),
                origin: p_pos + Vec3::new(1.0, 1.05, 0.0),
                velocity: Vec3::new(-240.0, 0.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 30.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.2, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(
                sim.take_haptic(),
                Some(HapticCue::ShieldBreak),
                "shield drop >0 -> 0 must emit ShieldBreak"
            );

            // Shield is now 0: heavy hit (>= 24 dmg) emits HeavyDamage
            sim.world.spawn_projectile(Projectile {
                position: p_pos + Vec3::new(1.0, 1.05, 0.0),
                origin: p_pos + Vec3::new(1.0, 1.05, 0.0),
                velocity: Vec3::new(-240.0, 0.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 28.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.2, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(sim.take_haptic(), Some(HapticCue::HeavyDamage));

            // Shield is 0: light chip hit (< 24 dmg, non-explosive) emits None
            sim.world.spawn_projectile(Projectile {
                position: p_pos + Vec3::new(1.0, 1.05, 0.0),
                origin: p_pos + Vec3::new(1.0, 1.05, 0.0),
                velocity: Vec3::new(-240.0, 0.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 12.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.2, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(sim.take_haptic(), None);
        }

        // 4. VehicleBoard (boarding & disembarking Starfighter)
        {
            let mut sim = make_quiet_sim();
            let s_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
                .unwrap();
            let s_pos = sim.world.starfighters[s_idx].position;
            sim.world.player_mut().position = Vec3::new(
                s_pos.x + 2.0,
                sim.world.ground_support_y(s_pos.x + 2.0, s_pos.z),
                s_pos.z,
            );
            let mut press_e = InputState::default();
            press_e.set_key(Key::E, true);
            sim.step(1.0 / 60.0, &press_e);
            assert!(sim.world.player().in_ship_id.is_some());
            assert_eq!(sim.take_haptic(), Some(HapticCue::VehicleBoard));

            // Disembark while parked/slow near ground -> VehicleBoard
            let mut exit_e = InputState::default();
            exit_e.set_key(Key::E, true);
            sim.step(1.0 / 60.0, &exit_e);
            assert!(sim.world.player().in_ship_id.is_none());
            assert_eq!(sim.take_haptic(), Some(HapticCue::VehicleBoard));
        }

        // 5. WeaponOverheat rising edge
        {
            let mut sim = make_quiet_sim();
            {
                let p = sim.world.player_mut();
                p.weapon_heat = 0.96;
                p.overheated = false;
                p.fire_cooldown = 0.0;
                p.pitch = 0.35;
            }
            let mut fire = InputState::default();
            fire.set_key(Key::F, true);
            sim.step(1.0 / 60.0, &fire);
            assert!(sim.world.player().overheated);
            assert_eq!(sim.take_haptic(), Some(HapticCue::WeaponOverheat));
        }

        // 6. HardLanding (vy <= -11.0 triggers; soft landing does not)
        {
            let mut sim = make_quiet_sim();
            let p_pos = sim.world.player().position;
            let gy = sim.world.ground_support_y(p_pos.x, p_pos.z);
            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(p_pos.x, gy + 0.08, p_pos.z);
                p.velocity = Vec3::new(0.0, -12.5, 0.0);
                p.grounded = false;
            }
            sim.step(1.0 / 60.0, &InputState::default());
            assert!(sim.world.player().grounded);
            assert_eq!(sim.take_haptic(), Some(HapticCue::HardLanding));

            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(p_pos.x, gy + 0.05, p_pos.z);
                p.velocity = Vec3::new(0.0, -5.0, 0.0);
                p.grounded = false;
            }
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(sim.take_haptic(), None);
        }

        // 7. Player CP Capture emits CpCapture; disabled haptics suppresses it
        {
            let mut sim = make_quiet_sim();
            let cp_idx = sim.world.map.center_cp_idx();
            let cp_pos = sim.world.command_posts[cp_idx].position;
            sim.world.command_posts[cp_idx].owner = Faction::Neutral;
            sim.world.command_posts[cp_idx].capture_progress = 0.998;
            sim.world.player_mut().position = cp_pos;
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(sim.world.command_posts[cp_idx].owner, Faction::Vanguard);
            assert_eq!(sim.take_haptic(), Some(HapticCue::CpCapture));

            // When haptics disabled (--no-haptics / Pause OFF), CP capture emits None
            sim.set_haptics_enabled(false);
            sim.world.command_posts[cp_idx].owner = Faction::Neutral;
            sim.world.command_posts[cp_idx].capture_progress = 0.998;
            sim.step(1.0 / 60.0, &InputState::default());
            assert_eq!(sim.take_haptic(), None);
        }
    }

    #[test]
    fn prd062_rich_rumble_cues_across_infantry_vehicles_combat_and_trackpad_isolation() {
        let make_quiet_sim = || {
            let mut sim = Simulation::new(6201);
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Ai {
                    s.alive = false;
                    s.respawn_timer = 999.0;
                }
            }
            for tk in &mut sim.world.hover_tanks {
                if tk.pilot == PilotKind::Ai {
                    tk.alive = false;
                    tk.respawn_timer = 999.0;
                }
            }
            sim.world.projectiles.clear();
            let _ = sim.take_haptics();
            sim
        };

        // 1. Infantry automatic primary fire -> PrimaryShot on rumble, None on trackpad
        {
            let mut sim = make_quiet_sim();
            {
                let p = sim.world.player_mut();
                p.apply_class(InfantryClass::Trooper);
                p.pitch = 0.35;
                p.fire_cooldown = 0.0;
            }
            let mut fire = InputState::default();
            fire.set_key(Key::F, true);
            sim.step(1.0 / 60.0, &fire);
            let h = sim.take_haptics();
            assert_eq!(
                h.trackpad, None,
                "trackpad must stay silent on primary rifle"
            );
            assert_eq!(h.rumble, Some(HapticCue::PrimaryShot));
        }

        // 2. Infantry dodge roll, mid-air jet-dash, and jetpack thrust -> DashBurst / JetpackPulse on rumble ONLY
        {
            let mut sim = make_quiet_sim();
            sim.world.player_mut().grounded = true;
            sim.world.player_mut().dodge_timer = 0.0;
            let mut dodge = InputState::default();
            dodge.set_key(Key::C, true);
            sim.step(1.0 / 60.0, &dodge);
            let h = sim.take_haptics();
            assert_eq!(h.trackpad, None);
            assert_eq!(h.rumble, Some(HapticCue::DashBurst));

            // Mid-air Jet-Dash (Jet Commando)
            {
                let p = sim.world.player_mut();
                p.apply_class(InfantryClass::Jet);
                p.grounded = false;
                p.position.y += 8.0;
                p.velocity = Vec3::ZERO;
                p.dodge_timer = 0.0;
                p.jet_fuel = 1.0;
            }
            sim.stamina = 1.0;
            let mut dash = InputState::default();
            dash.set_key(Key::C, true);
            sim.step(1.0 / 60.0, &dash);
            let h2 = sim.take_haptics();
            assert_eq!(h2.trackpad, None);
            assert_eq!(h2.rumble, Some(HapticCue::DashBurst));

            // Active Jetpack thrusting -> JetpackPulse on rumble ONLY
            {
                let p = sim.world.player_mut();
                p.grounded = false;
                p.position.y += 8.0;
                p.velocity = Vec3::new(0.0, 1.0, 0.0);
                p.dodge_timer = 0.0;
                p.coyote_timer = 0.0;
                p.jump_buffer = 0.0;
                p.air_time = 0.3;
                p.jet_fuel = 1.0;
            }
            let mut jet = InputState::default();
            jet.set_key(Key::Space, true);
            sim.step(1.0 / 60.0, &jet);
            let h3 = sim.take_haptics();
            assert_eq!(h3.trackpad, None);
            assert_eq!(h3.rumble, Some(HapticCue::JetpackPulse));
        }

        // 3. Infantry secondary ordnance -> OrdnanceLaunch on rumble, HeavyShot (or None for utility) on trackpad
        {
            let mut sim = make_quiet_sim();
            {
                let p = sim.world.player_mut();
                p.apply_class(InfantryClass::Trooper);
                p.secondary_cooldown = 0.0;
                p.ammo = 3;
            }
            let mut sec = InputState::default();
            sec.set_key(Key::Q, true);
            sim.step(1.0 / 60.0, &sec);
            let h = sim.take_haptics();
            assert_eq!(h.trackpad, Some(HapticCue::HeavyShot));
            assert_eq!(h.rumble, Some(HapticCue::OrdnanceLaunch));

            // Infiltrator Cloak activation -> OrdnanceLaunch on rumble, None on trackpad
            {
                let p = sim.world.player_mut();
                p.apply_class(InfantryClass::Infiltrator);
                p.secondary_cooldown = 0.0;
                p.ammo = 2;
            }
            let mut cloak = InputState::default();
            cloak.set_key(Key::Q, true);
            sim.step(1.0 / 60.0, &cloak);
            let h2 = sim.take_haptics();
            assert_eq!(h2.trackpad, None);
            assert_eq!(h2.rumble, Some(HapticCue::OrdnanceLaunch));
        }

        // 4. Hover Tank main cannon & coax -> VehicleFire on rumble; trackpad unchanged (HeavyShot / None)
        {
            let mut sim = make_quiet_sim();
            let t_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Parked)
                .unwrap();
            let t_id = sim.world.hover_tanks[t_idx].id;
            sim.world.hover_tanks[t_idx].pilot = PilotKind::Player;
            sim.world.hover_tanks[t_idx].alive = true;
            sim.world.hover_tanks[t_idx].fire_cooldown = 0.0;
            sim.world.hover_tanks[t_idx].coax_cooldown = 0.0;
            sim.world.player_mut().in_tank_id = Some(t_id);
            let _ = sim.take_haptics();

            let mut cannon = InputState::default();
            cannon.set_key(Key::F, true);
            sim.step(1.0 / 60.0, &cannon);
            let h_can = sim.take_haptics();
            assert_eq!(h_can.trackpad, Some(HapticCue::HeavyShot));
            assert_eq!(h_can.rumble, Some(HapticCue::VehicleFire));

            let mut coax = InputState::default();
            coax.set_key(Key::Q, true);
            sim.step(1.0 / 60.0, &coax);
            let h_coax = sim.take_haptics();
            assert_eq!(h_coax.trackpad, None);
            assert_eq!(h_coax.rumble, Some(HapticCue::VehicleFire));
        }

        // 5. Starfighter lasers, missiles, and afterburner boost
        {
            let mut sim = make_quiet_sim();
            let s_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
                .unwrap();
            let s_id = sim.world.starfighters[s_idx].id;
            sim.world.starfighters[s_idx].pilot = PilotKind::Player;
            sim.world.starfighters[s_idx].alive = true;
            sim.world.starfighters[s_idx].position.y += 220.0;
            sim.world.starfighters[s_idx].fire_cooldown = 0.0;
            sim.world.starfighters[s_idx].missile_cooldown = 0.0;
            sim.world.starfighters[s_idx].boost = 1.0;
            sim.world.player_mut().in_ship_id = Some(s_id);
            let _ = sim.take_haptics();

            let mut laser = InputState::default();
            laser.set_key(Key::F, true);
            sim.step(1.0 / 60.0, &laser);
            let h_las = sim.take_haptics();
            assert_eq!(h_las.trackpad, None);
            assert_eq!(h_las.rumble, Some(HapticCue::VehicleFire));

            let mut msl = InputState::default();
            msl.set_key(Key::Q, true);
            sim.step(1.0 / 60.0, &msl);
            let h_msl = sim.take_haptics();
            assert_eq!(h_msl.trackpad, Some(HapticCue::HeavyShot));
            assert_eq!(h_msl.rumble, Some(HapticCue::OrdnanceLaunch));

            let mut boost = InputState::default();
            boost.set_key(Key::Shift, true);
            sim.step(1.0 / 60.0, &boost);
            let h_bst = sim.take_haptics();
            assert_eq!(h_bst.trackpad, None);
            assert_eq!(h_bst.rumble, Some(HapticCue::AfterburnerPulse));
        }

        // 6. Headshot hit -> HeadshotConfirm on rumble, HitConfirm on trackpad
        {
            let mut sim = make_quiet_sim();
            let p_pos = sim.world.player().position;
            let enemy_idx = sim
                .world
                .troopers
                .iter()
                .position(|t| !t.is_player && t.faction == Faction::Dominion)
                .unwrap();
            let e_pos = p_pos + Vec3::new(14.0, 0.0, 0.0);
            {
                let e = &mut sim.world.troopers[enemy_idx];
                e.alive = true;
                e.in_ship_id = None;
                e.in_tank_id = None;
                e.spawn_invuln_timer = 0.0;
                e.riot_shield_max_hp = 0.0;
                e.riot_shield_hp = 0.0;
                e.position = e_pos;
                e.health = 200.0;
                e.shield = 50.0;
            }
            sim.world.spawn_projectile(Projectile {
                position: e_pos + Vec3::new(-1.0, 1.62, 0.0),
                origin: e_pos + Vec3::new(-1.0, 1.62, 0.0),
                velocity: Vec3::new(240.0, 0.0, 0.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: true,
                source: ProjectileSource::Inferred,
                damage: 20.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [0.2, 0.9, 1.0, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let h = sim.take_haptics();
            assert_eq!(h.trackpad, Some(HapticCue::HitConfirm));
            assert_eq!(h.rumble, Some(HapticCue::HeadshotConfirm));
        }

        // 7. Light damage (< 24 dmg) -> LightDamage on rumble ONLY; lethal hit -> PlayerEliminated on rumble ONLY
        {
            let mut sim = make_quiet_sim();
            let p_pos = sim.world.player().position;
            {
                let p = sim.world.player_mut();
                p.spawn_invuln_timer = 0.0;
                p.riot_shield_max_hp = 0.0;
                p.riot_shield_hp = 0.0;
                p.shield = 0.0;
                p.shield_regen_delay = 5.0;
                p.health = 100.0;
            }
            sim.world.spawn_projectile(Projectile {
                position: p_pos + Vec3::new(1.0, 1.05, 0.0),
                origin: p_pos + Vec3::new(1.0, 1.05, 0.0),
                velocity: Vec3::new(-240.0, 0.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 10.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.2, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let h_light = sim.take_haptics();
            assert_eq!(h_light.trackpad, None);
            assert_eq!(h_light.rumble, Some(HapticCue::LightDamage));

            // Fatal hit -> PlayerEliminated overrides rumble channel; trackpad unchanged (HeavyDamage)
            sim.world.player_mut().health = 10.0;
            sim.world.spawn_projectile(Projectile {
                position: p_pos + Vec3::new(1.0, 1.05, 0.0),
                origin: p_pos + Vec3::new(1.0, 1.05, 0.0),
                velocity: Vec3::new(-240.0, 0.0, 0.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 40.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.2, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let h_elim = sim.take_haptics();
            assert_eq!(h_elim.trackpad, Some(HapticCue::HeavyDamage));
            assert_eq!(h_elim.rumble, Some(HapticCue::PlayerEliminated));
        }

        // 8. Nearby explosion (< 24 m) -> ExplosionNear on rumble ONLY; distant AI-on-AI explosion -> None on BOTH!
        {
            let mut sim = make_quiet_sim();
            let p_pos = sim.world.player().position;
            let far_pos = p_pos + Vec3::new(120.0, 2.0, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: far_pos,
                origin: far_pos,
                velocity: Vec3::ZERO,
                faction: Faction::Dominion,
                kind: ProjectileKind::Grenade,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 60.0,
                splash_radius: 9.0,
                ttl: 0.001,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.5, 0.1, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let h_far = sim.take_haptics();
            assert_eq!(h_far.trackpad, None);
            assert_eq!(
                h_far.rumble, None,
                "distant AI blast must never trigger haptics"
            );

            // Near blast (14 m < 24 m, outside splash damage radius 9 m) -> ExplosionNear on rumble ONLY!
            let near_pos = p_pos + Vec3::new(14.0, 1.5, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: near_pos,
                origin: near_pos,
                velocity: Vec3::ZERO,
                faction: Faction::Dominion,
                kind: ProjectileKind::Grenade,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 60.0,
                splash_radius: 9.0,
                ttl: 0.001,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.5, 0.1, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let h_near = sim.take_haptics();
            assert_eq!(h_near.trackpad, None);
            assert_eq!(h_near.rumble, Some(HapticCue::ExplosionNear));
        }

        // 9. Capital Cruiser Subsystem Destroy -> SubsystemDestroy on rumble, KillConfirm on trackpad
        {
            let mut sim = make_quiet_sim();
            let sub_pos = sim.world.capital_ships[1].subsystem_world_pos(1);
            sim.world.capital_ships[1].subsystems[1].destroyed = false;
            sim.world.capital_ships[1].subsystems[1].health = 20.0;
            sim.world.capital_ships[1].subsystems[1].max_health = 800.0;
            sim.world.spawn_projectile(Projectile {
                position: sub_pos + Vec3::new(-4.0, 0.0, 0.0),
                origin: sub_pos + Vec3::new(-4.0, 0.0, 0.0),
                velocity: Vec3::new(320.0, 0.0, 0.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::ProtonTorpedo,
                owner_is_player: true,
                source: ProjectileSource::SelfPlayer,
                damage: 150.0,
                splash_radius: 10.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.6, 0.15, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let h = sim.take_haptics();
            assert_eq!(h.trackpad, Some(HapticCue::KillConfirm));
            assert_eq!(h.rumble, Some(HapticCue::SubsystemDestroy));
        }

        // 10. Bonus class unlock -> CpCapture on rumble ONLY; AI-on-AI hit -> None on BOTH!
        {
            let mut sim = make_quiet_sim();
            sim.unlocked_jet = false;
            sim.player_score = InfantryClass::Jet.unlock_threshold();
            sim.step(1.0 / 60.0, &InputState::default());
            let h = sim.take_haptics();
            assert_eq!(h.trackpad, None);
            assert_eq!(h.rumble, Some(HapticCue::CpCapture));

            // AI-on-AI combat far away emits ZERO haptics on both channels
            let p_pos = sim.world.player().position;
            let victim_idx = sim
                .world
                .troopers
                .iter()
                .position(|t| !t.is_player && t.faction == Faction::Dominion)
                .unwrap();
            let v_pos = p_pos + Vec3::new(90.0, 0.0, 0.0);
            {
                let v = &mut sim.world.troopers[victim_idx];
                v.alive = true;
                v.spawn_invuln_timer = 0.0;
                v.position = v_pos;
                v.health = 10.0;
                v.shield = 0.0;
            }
            sim.world.spawn_projectile(Projectile {
                position: v_pos + Vec3::new(-1.0, 1.05, 0.0),
                origin: v_pos + Vec3::new(-1.0, 1.05, 0.0),
                velocity: Vec3::new(240.0, 0.0, 0.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: false,
                source: ProjectileSource::Inferred,
                damage: 50.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [0.2, 0.9, 1.0, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &InputState::default());
            let h_ai = sim.take_haptics();
            assert_eq!(h_ai.trackpad, None);
            assert_eq!(h_ai.rumble, None);
        }
    }

    #[test]
    fn single_player_death_attribution_covers_all_combat_vehicle_and_hazard_paths_and_clears_cleanly()
     {
        use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, WeatherKind};

        let make_quiet_sim = |ovr: MapOverrides| {
            let mut sim = Simulation::new_with_overrides(42, ovr);
            sim.game_phase = GamePhase::Playing;
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
                t.respawn_timer = 999.0;
            }
            for s in &mut sim.world.starfighters {
                if s.pilot == PilotKind::Ai {
                    s.alive = false;
                    s.respawn_timer = 999.0;
                }
            }
            for k in &mut sim.world.hover_tanks {
                if k.pilot == PilotKind::Ai {
                    k.alive = false;
                    k.respawn_timer = 999.0;
                }
            }
            sim.world.projectiles.clear();
            {
                let p = sim.world.player_mut();
                p.spawn_invuln_timer = 0.0;
                p.shield = 0.0;
                p.health = 20.0;
                p.riot_shield_hp = 0.0;
            }
            sim
        };
        let idle = InputState::default();

        // 1. Enemy Trooper primary weapon shot -> DOMINION TROOPER / PULSE RIFLE
        {
            let mut sim = make_quiet_sim(MapOverrides::default());
            let chest = sim.world.player().position + Vec3::new(0.0, 1.05, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: chest + Vec3::new(0.0, 0.0, 1.0),
                origin: chest + Vec3::new(0.0, 0.0, 1.0),
                velocity: Vec3::new(0.0, 0.0, -240.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::WeaponShot {
                    weapon_id: 0,
                    tier: 0,
                    bounces_left: 0,
                    pierce_left: 0,
                    flags: 0,
                    last_hit_id: u8::MAX,
                },
                owner_is_player: false,
                source: ProjectileSource::InfantryTrooper,
                damage: 80.0,
                splash_radius: 0.0,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::splat(0.4),
                color: [1.0, 0.26, 0.24, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert!(sim.death_info.active);
            assert_eq!(sim.death_info.killer_str(), "DOMINION TROOPER");
            assert_eq!(sim.death_info.cause_str(), "PULSE RIFLE");
            assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
            assert!(!sim.death_info.is_human_player);
            assert!(!sim.death_info.headshot);

            // HudState carries exact death_info; deploying clears it back to inactive
            let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
            assert_eq!(snap.hud.death_info, sim.death_info);

            sim.world.player_mut().respawn_timer = 0.0;
            let mut enter = InputState::default();
            enter.set_key(Key::Enter, true);
            sim.step(1.0 / 60.0, &enter);
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert!(!sim.death_info.active);
        }

        // 2. Enemy Marksman headshot -> DOMINION MARKSMAN / LONGSHOT RIFLE / headshot=true
        {
            let mut sim = make_quiet_sim(MapOverrides::default());
            let head = sim.world.player().position + Vec3::new(0.0, 1.62, 0.0);
            sim.world.spawn_projectile(Projectile {
                position: head + Vec3::new(0.0, 0.0, 1.0),
                origin: head + Vec3::new(0.0, 0.0, 1.0),
                velocity: Vec3::new(0.0, 0.0, -320.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::SniperBolt,
                owner_is_player: false,
                source: ProjectileSource::InfantryMarksman,
                damage: 85.0,
                splash_radius: 0.0,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::splat(0.4),
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert_eq!(sim.death_info.killer_str(), "DOMINION MARKSMAN");
            assert_eq!(sim.death_info.cause_str(), "LONGSHOT RIFLE");
            assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
            assert!(sim.death_info.headshot);
            assert!(!sim.death_info.is_human_player);

            // reset_match clears death_info cleanly
            sim.reset_match();
            assert!(!sim.death_info.active);
        }

        // 3. Enemy Hover Tank shell killing player inside their own Hover Tank -> DOMINION HOVER TANK / MAIN CANNON
        {
            let mut sim = make_quiet_sim(MapOverrides::default());
            let tank_idx = sim
                .world
                .hover_tanks
                .iter()
                .position(|k| k.alive && k.faction == Faction::Vanguard)
                .expect("expected Vanguard tank");
            let tank_id = sim.world.hover_tanks[tank_idx].id;
            let tpos = sim.world.hover_tanks[tank_idx].position;
            sim.world.hover_tanks[tank_idx].pilot = PilotKind::Player;
            sim.world.hover_tanks[tank_idx].shield = 0.0;
            sim.world.hover_tanks[tank_idx].health = 20.0;
            sim.world.player_mut().in_tank_id = Some(tank_id);
            sim.world.spawn_projectile(Projectile {
                position: tpos + Vec3::new(0.0, 1.4, 2.0),
                origin: tpos + Vec3::new(0.0, 1.4, 2.0),
                velocity: Vec3::new(0.0, 0.0, -240.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::TankShell,
                owner_is_player: false,
                source: ProjectileSource::HoverTank,
                damage: 140.0,
                splash_radius: 5.0,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::splat(1.2),
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert_eq!(sim.death_info.killer_str(), "DOMINION HOVER TANK");
            assert_eq!(sim.death_info.cause_str(), "MAIN CANNON");
            assert_eq!(sim.death_info.killer_faction, Faction::Dominion);

            // return_to_title clears death_info cleanly
            sim.return_to_title();
            assert!(!sim.death_info.active);
        }

        // 4. Enemy Starfighter laser killing player piloting a Starfighter -> DOMINION STARFIGHTER / LASER CANNONS
        {
            let mut sim = make_quiet_sim(MapOverrides::default());
            let ship_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.alive && s.faction == Faction::Vanguard)
                .expect("expected Vanguard fighter");
            let ship_id = sim.world.starfighters[ship_idx].id;
            let spos = Vec3::new(0.0, 2200.0, 0.0);
            {
                let s = &mut sim.world.starfighters[ship_idx];
                s.pilot = PilotKind::Player;
                s.position = spos;
                s.velocity = Vec3::ZERO;
                s.shield = 0.0;
                s.health = 15.0;
            }
            sim.world.player_mut().in_ship_id = Some(ship_id);
            sim.world.spawn_projectile(Projectile {
                position: spos + Vec3::new(0.0, 0.0, 3.0),
                origin: spos + Vec3::new(0.0, 0.0, 3.0),
                velocity: Vec3::new(0.0, 0.0, -400.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::FighterLaser,
                owner_is_player: false,
                source: ProjectileSource::StarfighterStriker,
                damage: 80.0,
                splash_radius: 0.0,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::splat(1.0),
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert_eq!(sim.death_info.killer_str(), "DOMINION STARFIGHTER");
            assert_eq!(sim.death_info.cause_str(), "LASER CANNONS");
            assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
        }

        // 5. Enemy Cruiser Auto-Turret killing player Starfighter -> IDS SOVEREIGN / TURBOLASER TURRET
        {
            let mut sim = make_quiet_sim(MapOverrides::default());
            let ship_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.alive && s.faction == Faction::Vanguard)
                .expect("expected Vanguard fighter");
            let ship_id = sim.world.starfighters[ship_idx].id;
            let spos = Vec3::new(0.0, 2600.0, 0.0);
            {
                let s = &mut sim.world.starfighters[ship_idx];
                s.pilot = PilotKind::Player;
                s.position = spos;
                s.velocity = Vec3::ZERO;
                s.shield = 0.0;
                s.health = 15.0;
            }
            sim.world.player_mut().in_ship_id = Some(ship_id);
            sim.world.spawn_projectile(Projectile {
                position: spos + Vec3::new(0.0, 0.0, 3.0),
                origin: spos + Vec3::new(0.0, 0.0, 3.0),
                velocity: Vec3::new(0.0, 0.0, -440.0),
                faction: Faction::Dominion,
                kind: ProjectileKind::Turbolaser,
                owner_is_player: false,
                source: ProjectileSource::CruiserTurretHeavy,
                damage: 80.0,
                splash_radius: 7.0,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::splat(3.0),
                color: [1.0, 0.3, 0.2, 1.0],
                homing_target: None,
            });
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert_eq!(sim.death_info.killer_str(), "IDS SOVEREIGN");
            assert_eq!(sim.death_info.cause_str(), "TURBOLASER TURRET");
            assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
        }

        // 6. Lethal Fall Impact -> HAZARD / FALL IMPACT / Neutral
        {
            let mut sim = make_quiet_sim(MapOverrides::default());
            let p_pos = sim.world.player().position;
            let gy = sim.world.ground_support_y(p_pos.x, p_pos.z);
            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(p_pos.x, gy + 0.10, p_pos.z);
                p.velocity = Vec3::new(0.0, -48.0, 0.0);
                p.grounded = false;
                p.shield = 0.0;
                p.health = 25.0;
            }
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert_eq!(sim.death_info.killer_str(), "HAZARD");
            assert_eq!(sim.death_info.cause_str(), "FALL IMPACT");
            assert_eq!(sim.death_info.killer_faction, Faction::Neutral);
            assert!(!sim.death_info.is_human_player);
        }

        // 7. Molten Lava Pool -> HAZARD / LAVA POOL / Neutral
        {
            let ovr = MapOverrides {
                biome: Some(BiomeId::VolcanicAsh),
                building_density: Some(BuildingDensity::Mixed),
                map_size: Some(MapSize::Medium),
                weather: Some(WeatherKind::Clear),
                ..MapOverrides::default()
            };
            let mut sim = make_quiet_sim(ovr);
            let lava_y = sim.world.map.liquid_level.expect("volcanic lava level");
            let mut lava_xz = None;
            'scan: for xi in -16..=16 {
                for zi in -16..=16 {
                    let x = xi as f32 * 18.0;
                    let z = zi as f32 * 18.0;
                    if sim.world.map.terrain_height(x, z) < lava_y - 1.0
                        && !sim.world.arch.overlaps_footprint(x, z, 2.0)
                    {
                        lava_xz = Some((x, z));
                        break 'scan;
                    }
                }
            }
            let (lx, lz) = lava_xz.expect("expected volcanic lava pool cell");
            let ly = sim.world.map.terrain_height(lx, lz);
            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(lx, ly, lz);
                p.velocity = Vec3::ZERO;
                p.shield = 0.0;
                p.health = 0.2;
            }
            sim.step(1.0 / 60.0, &idle);
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert_eq!(sim.death_info.killer_str(), "HAZARD");
            assert_eq!(sim.death_info.cause_str(), "LAVA POOL");
            assert_eq!(sim.death_info.killer_faction, Faction::Neutral);
            assert!(!sim.death_info.is_human_player);
        }
    }

    #[test]
    fn prd054_marksman_telescopic_scope_fov_sensitivity_eye_hide_ballistics_and_rangefinder() {
        use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, WeatherKind};

        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                building_density: Some(BuildingDensity::Outdoor),
                map_size: Some(MapSize::Medium),
                weather: Some(WeatherKind::Clear),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Playing;
        sim.first_person = false;
        sim.try_select_class(InfantryClass::Marksman, true);
        sim.set_class_weapon(InfantryClass::Marksman, WeaponVariant::PrimaryB);

        // Pick an open elevated vantage & clear ~95 m line of sight to an enemy Dominion trooper
        let cp = sim.world.command_posts[sim.world.map.center_cp_idx()].position;
        let mut pair = None;
        for k in 0..36 {
            let ang = (k as f32) * (TAU / 36.0);
            let (sa, ca) = ang.sin_cos();
            let px = cp.x + ca * 28.0;
            let pz = cp.z + sa * 28.0;
            let py = sim.world.ground_support_y(px, pz);
            let ex = px + ca * 95.0;
            let ez = pz + sa * 95.0;
            let ey = sim.world.ground_support_y(ex, ez);
            let p_cand = Vec3::new(px, py, pz);
            let e_cand = Vec3::new(ex, ey, ez);
            if sim
                .world
                .has_line_of_sight(p_cand + Vec3::Y * 1.62, e_cand + Vec3::Y * 1.1)
            {
                pair = Some((p_cand, e_cand));
                break;
            }
        }
        let (ppos, epos) = pair.expect("clear 95m sniper sightline on outdoor map");
        let aim_delta = (epos + Vec3::Y * 1.1) - (ppos + Vec3::Y * 1.62);
        let aim_dir = aim_delta.normalize();
        let target_yaw = (-aim_dir.x).atan2(-aim_dir.z);
        let target_pitch = aim_dir.y.asin();

        for t in &mut sim.world.troopers {
            if !t.is_player {
                t.alive = false;
            }
        }
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.in_tank_id = None;
            p.position = ppos;
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.yaw = target_yaw;
            p.pitch = target_pitch;
            p.spawn_invuln_timer = 10.0;
        }
        let foe_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| !t.is_player && t.faction == Faction::Dominion)
            .expect("enemy trooper slot");
        {
            let e = &mut sim.world.troopers[foe_idx];
            e.alive = true;
            e.in_ship_id = None;
            e.in_tank_id = None;
            e.apply_class(InfantryClass::Trooper);
            e.position = epos;
            e.velocity = Vec3::ZERO;
            e.grounded = true;
        }

        let idle = InputState::default();
        for _ in 0..10 {
            sim.step(1.0 / 60.0, &idle);
        }
        // Reset exact aim after settle and measure hipfire snapshot & look sensitivity
        {
            let p = sim.world.player_mut();
            p.position = ppos;
            p.velocity = Vec3::ZERO;
            p.yaw = target_yaw;
            p.pitch = target_pitch;
        }
        let tel = TelemetrySnapshot::default();
        let hip_snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            hip_snap.camera_fov_deg > 60.0,
            "hipfire FOV should be ~65 deg, got {}",
            hip_snap.camera_fov_deg
        );
        assert_eq!(
            hip_snap.hud.scope_range_m, 0.0,
            "rangefinder must stay off at hipfire"
        );
        let hip_player_bodies = hip_snap
            .opaque
            .iter()
            .filter(|i| {
                i.mesh == MeshId::TrooperBody && (i.model.w_axis.truncate() - ppos).length() < 2.5
            })
            .count();
        assert_eq!(
            hip_player_bodies, 1,
            "local 3P trooper body must be visible at hipfire"
        );

        let yaw_before_hip = sim.world.player().yaw;
        let mut mouse_turn = InputState {
            mouse_delta: Vec2::new(24.0, 0.0),
            ..InputState::default()
        };
        sim.step(1.0 / 60.0, &mouse_turn);
        let hip_yaw_step = (sim.world.player().yaw - yaw_before_hip).abs();
        assert!(hip_yaw_step > 1e-4, "hipfire mouse turn must rotate yaw");

        // Hold Zoom (Key::Z) to engage Marksman 3.0x telescopic scope
        {
            let p = sim.world.player_mut();
            p.position = ppos;
            p.velocity = Vec3::ZERO;
            p.yaw = target_yaw;
            p.pitch = target_pitch;
            sim.world.troopers[foe_idx].position = epos;
            sim.world.troopers[foe_idx].velocity = Vec3::ZERO;
        }
        let mut zoom_in = InputState::default();
        zoom_in.set_key(Key::Z, true);
        for _ in 0..55 {
            sim.step(1.0 / 60.0, &zoom_in);
            sim.world.troopers[foe_idx].position = epos;
            sim.world.troopers[foe_idx].velocity = Vec3::ZERO;
        }
        assert!(
            sim.ads_factor > 0.95,
            "holding Z must ramp ads_factor near 1.0, got {}",
            sim.ads_factor
        );

        let scoped_snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            scoped_snap.camera_fov_deg < 28.0 && scoped_snap.camera_fov_deg > 20.0,
            "Marksman scoped FOV must narrow to ~24 deg (<28), got {}",
            scoped_snap.camera_fov_deg
        );
        let eye_err = (scoped_snap.camera_eye - sim.world.player().eye_pos()).length();
        assert!(
            eye_err < 0.25,
            "Marksman scoped camera must move to eye-line, err={eye_err}"
        );
        let scoped_player_bodies = scoped_snap
            .opaque
            .iter()
            .filter(|i| {
                i.mesh == MeshId::TrooperBody
                    && (i.model.w_axis.truncate() - sim.world.player().position).length() < 2.5
            })
            .count();
        assert_eq!(
            scoped_player_bodies, 0,
            "local player trooper body must be hidden while scoped (ads_factor > 0.55)"
        );
        assert!(
            scoped_snap.hud.scope_range_m.is_finite()
                && scoped_snap.hud.scope_range_m > 1.0
                && scoped_snap.hud.scope_range_m <= 105.0,
            "live rangefinder must report finite target/terrain range ~95m, got {}",
            scoped_snap.hud.scope_range_m
        );

        // Verify mouse sensitivity scales smoothly down (< 0.5x) at full scope zoom
        sim.smooth_mouse_delta = Vec2::ZERO;
        let yaw_before_scope = sim.world.player().yaw;
        mouse_turn.set_key(Key::Z, true);
        sim.step(1.0 / 60.0, &mouse_turn);
        let scope_yaw_step = (sim.world.player().yaw - yaw_before_scope).abs();
        let ratio = scope_yaw_step / hip_yaw_step.max(1e-6);
        assert!(
            ratio < 0.50 && ratio > 0.20,
            "scoped sensitivity ratio must be ~0.34x (<0.5), got {ratio:.3} ({scope_yaw_step:.5} / {hip_yaw_step:.5})"
        );

        // Verify scoped shot originates cleanly along eye optical ray with pinpoint spread
        sim.world.projectiles.clear();
        {
            let p = sim.world.player_mut();
            p.yaw = target_yaw;
            p.pitch = target_pitch;
            p.fire_cooldown = 0.0;
            p.weapon_heat = 0.0;
            sim.cam_rig.recoil_pitch = 0.0;
        }
        let mut fire_scoped = InputState::default();
        fire_scoped.set_key(Key::Z, true);
        fire_scoped.set_mouse_left(true);
        sim.step(1.0 / 60.0, &fire_scoped);
        let proj = sim
            .world
            .projectiles
            .iter()
            .find(|pr| pr.owner_is_player)
            .expect("scoped primary shot must spawn");
        let expected_origin = sim.world.player().eye_pos() + aim_dir * 0.7;
        assert!(
            (proj.origin - expected_origin).length() < 0.12,
            "scoped bolt must originate directly on optical eye ray (no 0.24m side offset), err={}",
            (proj.origin - expected_origin).length()
        );
        let bolt_dir = proj.velocity.normalize_or_zero();
        assert!(
            bolt_dir.dot(aim_dir) > 0.99999,
            "scoped Marksman shot must converge tightly along optical ray, dot={}",
            bolt_dir.dot(aim_dir)
        );

        // Verify Recon Overcharge flag activates when pressing secondary [Q]
        let mut overcharge_in = InputState::default();
        overcharge_in.set_key(Key::Z, true);
        overcharge_in.set_key(Key::Q, true);
        sim.step(1.0 / 60.0, &overcharge_in);
        let oc_snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(
            oc_snap.hud.recon_overcharge_active,
            "Marksman secondary [Q] must activate recon_overcharge_active on HUD"
        );

        // Verify aiming straight up into empty sky clears rangefinder to 0.0
        sim.world.player_mut().pitch = 1.28;
        sim.step(1.0 / 60.0, &zoom_in);
        let sky_snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert_eq!(
            sky_snap.hud.scope_range_m, 0.0,
            "aiming at open sky (>600m) must report 0.0 rangefinder"
        );
    }

    #[test]
    fn prd054_non_marksman_and_vehicles_do_not_engage_sniper_scope() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.first_person = false;
        sim.player_score = 1000;
        sim.unlocked_jet = true;
        sim.unlocked_infiltrator = true;

        let mut zoom_in = InputState::default();
        zoom_in.set_key(Key::Z, true);
        zoom_in.set_mouse_right(true);
        let tel = TelemetrySnapshot::default();

        // 1. Every non-Marksman class keeps normal ADS FOV (> 42 deg), visible 3P body, rangefinder 0.0
        for cls in [
            InfantryClass::Trooper,
            InfantryClass::Heavy,
            InfantryClass::Engineer,
            InfantryClass::Jet,
            InfantryClass::Infiltrator,
            InfantryClass::Aegis,
        ] {
            sim.world.player_mut().faction = if cls == InfantryClass::Infiltrator {
                Faction::Dominion
            } else {
                Faction::Vanguard
            };
            sim.try_select_class(cls, true);
            sim.world.player_mut().alive = true;
            sim.world.player_mut().spawn_invuln_timer = 10.0;
            for _ in 0..45 {
                sim.step(1.0 / 60.0, &zoom_in);
            }
            let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
            assert!(
                snap.camera_fov_deg > 42.0,
                "{cls:?} must NOT narrow FOV to sniper scope (<28 deg), got {}",
                snap.camera_fov_deg
            );
            assert_eq!(
                snap.hud.scope_range_m, 0.0,
                "{cls:?} must NOT enable sniper rangefinder"
            );
        }

        // 2. Marksman inside Starfighter & HoverTank must NOT engage sniper scope
        sim.world.player_mut().faction = Faction::Vanguard;
        sim.try_select_class(InfantryClass::Marksman, true);
        let ship_id = sim.world.starfighters[0].id;
        sim.world.starfighters[0].alive = true;
        sim.world.starfighters[0].pilot = PilotKind::Player;
        sim.world.player_mut().in_ship_id = Some(ship_id);
        for _ in 0..30 {
            sim.step(1.0 / 60.0, &zoom_in);
        }
        let ship_snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(ship_snap.camera_fov_deg > 50.0);
        assert_eq!(ship_snap.hud.scope_range_m, 0.0);

        sim.world.starfighters[0].pilot = PilotKind::Parked;
        sim.world.player_mut().in_ship_id = None;
        let tank_id = sim.world.hover_tanks[0].id;
        sim.world.hover_tanks[0].alive = true;
        sim.world.hover_tanks[0].pilot = PilotKind::Player;
        sim.world.player_mut().in_tank_id = Some(tank_id);
        for _ in 0..30 {
            sim.step(1.0 / 60.0, &zoom_in);
        }
        let tank_snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        assert!(tank_snap.camera_fov_deg > 50.0);
        assert_eq!(tank_snap.hud.scope_range_m, 0.0);
    }

    #[test]
    fn controls_overlay_live_remapping_conflict_swap_tuning_and_gameplay_dispatch() {
        use crate::controls::{ControlBindings, GameAction, KeyOrMouse};
        use crate::platform::gamepad::GamepadSnapshot;

        let dt = 1.0 / 60.0;
        let mut sim = Simulation::new(42);
        let mut inp = InputState::default();
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(!sim.controls_open);

        // 1. Open Controls from Title screen via [K], switch to Controller tab [1], rebind Fire -> RB (conflict swaps Secondary -> RT)
        inp.set_key(Key::K, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::K, false);
        assert!(sim.controls_open, "[K] on Title must open Controls overlay");
        assert_eq!(sim.game_phase, GamePhase::Title);

        inp.set_key(Key::Num1, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::Num1, false);
        assert_eq!(sim.controls_tab, 0);

        // Enter listen mode on row 0 (Fire) via Enter -> must NOT self-bind on same tick
        inp.set_key(Key::Enter, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::Enter, false);
        assert_eq!(sim.controls_listening, Some(GameAction::Fire));

        // Press RB on controller -> binds Fire=RB and auto-swaps Secondary=RT!
        let idle_gp = GamepadSnapshot {
            connected: true,
            ..GamepadSnapshot::default()
        };
        inp.apply_gamepad_snapshot(&GamepadSnapshot {
            rb: true,
            ..idle_gp
        });
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.apply_gamepad_snapshot(&idle_gp);
        assert_eq!(sim.controls_listening, None);
        assert_eq!(
            sim.controls.gamepad_binding(GameAction::Fire),
            GamepadButton::Rb
        );
        assert_eq!(
            sim.controls.gamepad_binding(GameAction::Secondary),
            GamepadButton::Rt
        );
        assert!(
            sim.take_controls_dirty(),
            "rebinding must mark controls dirty"
        );

        // 2. Switch to KBM tab [2], click row 0 (Fire), cancel via Escape, then rebind Fire -> Key::H
        inp.set_key(Key::Num2, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::Num2, false);
        assert_eq!(sim.controls_tab, 1);

        let cl = menu_layout::ControlsLayout::from_screen(1280.0, 720.0);
        inp.mouse_pos = cl.action_rows[0].center() * cl.scale;
        inp.set_mouse_left(true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_mouse_left(false);
        assert_eq!(sim.controls_listening, Some(GameAction::Fire));

        // Escape cancels listen mode cleanly without closing the overlay
        inp.set_key(Key::Escape, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::Escape, false);
        assert!(sim.controls_open);
        assert_eq!(sim.controls_listening, None);
        assert_eq!(
            sim.controls.kbm_binding(GameAction::Fire),
            KeyOrMouse::MouseLeft
        );

        // Re-enter listen on Fire and bind Key::H
        inp.set_key(Key::Enter, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::Enter, false);
        inp.set_key(Key::H, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::H, false);
        assert_eq!(
            sim.controls.kbm_binding(GameAction::Fire),
            KeyOrMouse::Key(Key::H)
        );

        // 3. Switch to Tuning tab [3], click Sensitivity +, Deadzone +, Invert Y toggle, and Aim Assist +
        inp.set_key(Key::Num3, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::Num3, false);
        assert_eq!(sim.controls_tab, 2);
        assert_eq!(
            sim.controls.aim_assist,
            crate::controls::AimAssistLevel::Standard
        );

        for target in [
            cl.sens_plus,
            cl.deadzone_plus,
            cl.invert_toggle,
            cl.aim_assist_plus,
        ] {
            inp.mouse_pos = target.center() * cl.scale;
            inp.set_mouse_left(true);
            sim.step(dt, &inp);
            inp.begin_frame();
            inp.set_mouse_left(false);
        }
        assert!((sim.controls.look_sensitivity - 1.10).abs() < 1e-4);
        assert!((sim.look_sensitivity - 1.10).abs() < 1e-4);
        assert!((sim.controls.deadzone - 0.16).abs() < 1e-4);
        assert!(sim.controls.invert_y && sim.invert_flight_pitch);
        assert_eq!(
            sim.controls.aim_assist,
            crate::controls::AimAssistLevel::Strong
        );
        // Click Aim Assist minus twice -> Strong -> Standard -> Light
        for _ in 0..2 {
            inp.mouse_pos = cl.aim_assist_minus.center() * cl.scale;
            inp.set_mouse_left(true);
            sim.step(dt, &inp);
            inp.begin_frame();
            inp.set_mouse_left(false);
        }
        assert_eq!(
            sim.controls.aim_assist,
            crate::controls::AimAssistLevel::Light
        );

        // 4. Close via Escape -> returns to Title; deploy into Playing -> verify remapped Fire (Key::H & RB) fires!
        inp.set_key(Key::Escape, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::Escape, false);
        assert!(!sim.controls_open);
        assert_eq!(sim.game_phase, GamePhase::Title);

        sim.game_phase = GamePhase::Playing;
        sim.world.player_mut().fire_cooldown = 0.0;
        let p0 = sim.world.projectiles.len();
        inp.set_key(Key::H, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::H, false);
        assert!(
            sim.world.projectiles.len() > p0,
            "remapped Fire key [H] must fire primary weapon in Playing"
        );

        // Remapped controller Fire = RB fires, while RT now triggers Secondary instead of primary fire!
        sim.world.player_mut().fire_cooldown = 0.0;
        let p1 = sim.world.projectiles.len();
        let ammo0 = sim.world.player().ammo;
        inp.apply_gamepad_snapshot(&GamepadSnapshot {
            rb: true,
            ..idle_gp
        });
        sim.step(dt, &inp);
        inp.begin_frame();
        assert!(
            sim.world.projectiles.len() > p1,
            "remapped controller [RB] must fire primary weapon"
        );
        assert_eq!(sim.world.player().ammo, ammo0);

        // Pull RT -> triggers swapped Secondary ability!
        inp.apply_gamepad_snapshot(&GamepadSnapshot { rt: 0.9, ..idle_gp });
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.apply_gamepad_snapshot(&idle_gp);
        assert_eq!(
            sim.world.player().ammo,
            ammo0 - 1,
            "swapped controller [RT] must fire secondary ability"
        );

        // 5. Open Controls from Pause Menu via [K] and verify [R] Reset Defaults restores canonical bindings
        sim.game_phase = GamePhase::Paused;
        inp.set_key(Key::K, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::K, false);
        assert!(sim.controls_open, "[K] in Pause must open Controls overlay");

        inp.set_key(Key::R, true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_key(Key::R, false);
        assert_eq!(sim.controls, ControlBindings::defaults());
        assert!(!sim.invert_flight_pitch);
        assert!((sim.look_sensitivity - 1.0).abs() < 1e-4);
    }

    #[test]
    fn title_shared_map_config_tiles_side_switch_and_touch_safe_deploy() {
        use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype, MapSize, WeatherKind};
        use menu_layout::{MapConfigField, TitleButton, TitleLayout};

        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                archetype: Some(MapArchetype::CanyonCitadel),
                building_density: Some(BuildingDensity::Outdoor),
                map_size: Some(MapSize::Small),
                biome: Some(BiomeId::RedCanyon),
                weather: Some(WeatherKind::Clear),
                player_faction: Some(Faction::Vanguard),
                ..MapOverrides::default()
            },
        );
        assert_eq!(sim.game_phase, GamePhase::Title);

        let w = 2400u32;
        let h = 1080u32;
        let tl = TitleLayout::from_screen(w as f32, h as f32);
        let dt = 1.0 / 60.0;
        let click_at = |sim: &mut Simulation, pos: Vec2| {
            let mut inp = InputState {
                window_width: w,
                window_height: h,
                mouse_pos: pos,
                ..InputState::default()
            };
            inp.set_mouse_left(true);
            sim.step(dt, &inp)
        };

        // 1. Touch-safe miss protection: clicking empty background space or near-miss gap does NOT deploy!
        let rev0 = sim.map_generation_rev;
        let (cues_miss, _) = click_at(&mut sim, Vec2::new(w as f32 * 0.5, h as f32 * 0.45));
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.map_generation_rev, rev0);
        assert!(cues_miss.is_empty());

        // 2. Clicking each of the 6 MapConfigField tiles mutates the exact property, increments rev, plays click + haptic
        let mut rev = sim.map_generation_rev;

        // Mode: Outdoor -> Mixed
        let (cues, _) = click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Mode)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.building_density, BuildingDensity::Mixed);
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
        rev = sim.map_generation_rev;

        // Size: Small -> Medium
        let (cues, _) = click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Size)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.map_size, MapSize::Medium);
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
        rev = sim.map_generation_rev;

        // Terrain (outdoor/mixed): CanyonCitadel -> CalderaBasin
        let arch0 = sim.world.map.archetype;
        let (cues, _) = click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Terrain)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.archetype, arch0.next());
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
        rev = sim.map_generation_rev;

        // Biome: RedCanyon -> CryoTundra
        let biome0 = sim.world.map.biome;
        let (cues, _) = click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Biome)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.biome, biome0.next());
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
        rev = sim.map_generation_rev;

        // Weather (outdoors): Clear -> Rainstorm
        let weather0 = sim.world.map.weather;
        let (cues, _) = click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Weather)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.weather, weather0.next());
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
        rev = sim.map_generation_rev;

        // Seed: rolls new deterministic seed
        let seed0 = sim.world.seed;
        let (cues, _) = click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Seed)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_ne!(sim.world.seed, seed0);
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
        rev = sim.map_generation_rev;

        // 3. Mode -> Indoor, then Terrain tile cycles IndoorLayoutKind and Weather tile is a safe indoor no-op
        click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Mode)),
        );
        assert_eq!(sim.world.map.building_density, BuildingDensity::Indoor);
        assert!(sim.world.map.is_indoor());
        assert_eq!(sim.map_generation_rev, rev + 1);
        let _ = sim.take_haptic();
        rev = sim.map_generation_rev;

        let layout0 = sim.world.map.indoor_layout;
        click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Terrain)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(sim.world.map.is_indoor());
        assert_eq!(sim.world.map.indoor_layout, layout0.next());
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
        rev = sim.map_generation_rev;

        // Weather click in indoor mode does not rebuild or deploy
        click_at(
            &mut sim,
            tl.button_center_px(TitleButton::MapField(MapConfigField::Weather)),
        );
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.map_generation_rev, rev);

        // 4. Clicking SwitchSide flips Vanguard -> Dominion -> Vanguard while staying on Title
        assert_eq!(sim.world.map.player_faction, Faction::Vanguard);
        let (cues_side, _) = click_at(&mut sim, tl.button_center_px(TitleButton::SwitchSide));
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.player_faction, Faction::Dominion);
        assert_eq!(sim.world.player().faction, Faction::Dominion);
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues_side.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));

        // 5. Clicking Deploy enters GamePhase::Playing cleanly with click-fire guard active!
        let (cues_deploy, eng_deploy) =
            click_at(&mut sim, tl.button_center_px(TitleButton::Deploy));
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(cues_deploy.is_empty());
        assert!(!eng_deploy.muted);
        assert!(sim.world.player().fire_cooldown >= 0.14);
    }

    #[test]
    fn touch_only_controls_defaults_to_tuning_skips_kbm_and_hardware_kb_restores_all_tabs() {
        use crate::types::menu_layout::{ControlsLayout, TitleButton, TitleLayout};

        let (w, h) = (2400u32, 1080u32);
        let tl = TitleLayout::from_screen(w as f32, h as f32);
        let c2 = ControlsLayout::from_screen_for(w as f32, h as f32, false);
        let c3 = ControlsLayout::from_screen_for(w as f32, h as f32, true);

        let mut sim = Simulation::new(42);
        let mut input = InputState {
            window_width: w,
            window_height: h,
            using_touch: true,
            has_hardware_keyboard: false,
            ..InputState::default()
        };
        sim.step(1.0 / 60.0, &input);
        let snap0 = sim.build_snapshot(&TelemetrySnapshot::default(), w as f32 / h as f32);
        assert!(snap0.hud.is_touch_only());
        assert!(!snap0.hud.show_keyboard_ui());

        // 1. Tapping CONTROLS on Title in touch-only mode opens directly on TUNING (tab 2)
        input.mouse_pos = tl.button_center_px(TitleButton::Controls);
        input.set_mouse_left(true);
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        input.set_mouse_left(false);
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        assert!(sim.controls_open);
        assert_eq!(
            sim.controls_tab, 2,
            "touch-only Controls must open directly on TUNING tab (2)"
        );

        // 2. Tapping CONTROLLER tab in 2-tab layout switches cleanly to tab 0, and back to tab 2
        input.mouse_pos = c2.tabs[0].center() * c2.scale;
        input.set_mouse_left(true);
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        input.set_mouse_left(false);
        assert_eq!(sim.controls_tab, 0);

        // Pressing virtual Key::Num2 skips hidden KBM tab (1) and lands on TUNING (2)
        input.set_key(Key::Num2, true);
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        input.set_key(Key::Num2, false);
        assert_eq!(sim.controls_tab, 2);

        // 3. Connecting a physical hardware keyboard immediately restores KBM tab (1) & keyboard UI
        input.set_hardware_keyboard(true);
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        let snap_kb = sim.build_snapshot(&TelemetrySnapshot::default(), w as f32 / h as f32);
        assert!(!snap_kb.hud.is_touch_only());
        assert!(snap_kb.hud.show_keyboard_ui());

        input.mouse_pos = c3.tabs[1].center() * c3.scale;
        input.set_mouse_left(true);
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        input.set_mouse_left(false);
        assert_eq!(
            sim.controls_tab, 1,
            "hardware keyboard connected must allow selecting KEYBOARD & MOUSE tab (1)"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn prd064_capture_macos_desktop_screens() {
        let out_dir = std::env::var("PRD064_CAPTURE_DIR")
            .expect("set PRD064_CAPTURE_DIR to output directory");
        std::fs::create_dir_all(&out_dir).expect("create capture dir");
        let (w, h) = (1280u32, 720u32);
        let aspect = (w as f32) / (h as f32);

        let mut sim = Simulation::new(2026);
        let mut renderer = crate::render::Renderer::new(w, h, true).expect("Metal renderer");
        let meshes = crate::procgen::build_all_meshes(&sim.world.map);
        renderer.upload_meshes(&meshes);

        // 1. Desktop macOS Title screen (KBM mode: all keyboard hints visible)
        let mut input = InputState {
            window_width: w,
            window_height: h,
            using_touch: false,
            has_hardware_keyboard: true,
            ..InputState::default()
        };
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        let snap_title = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
        renderer.update_grass(
            &sim.world,
            snap_title.camera_eye,
            snap_title.camera_altitude,
        );
        renderer
            .render_to_png(
                &snap_title,
                &std::path::Path::new(&out_dir).join("macos_desktop_title.png"),
            )
            .expect("render macos_desktop_title.png");

        // 2. Desktop macOS Controls overlay (3 tabs: Controller | Keyboard & Mouse | Tuning)
        input.set_key(Key::K, true);
        sim.step(1.0 / 60.0, &input);
        input.begin_frame();
        assert!(sim.controls_open && sim.controls_tab == 1);
        let snap_ctrl = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
        renderer
            .render_to_png(
                &snap_ctrl,
                &std::path::Path::new(&out_dir).join("macos_desktop_controls.png"),
            )
            .expect("render macos_desktop_controls.png");
    }
}
