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

mod camera;
mod campaign_ops;
mod hud_sync;
mod menus;
mod player;
mod scene_emit;
#[cfg(test)]
mod tests;

pub use campaign_ops::{
    CampaignUiState, HIGH_ORBIT_READY_ALT_M, ORBITAL_ESCAPE_ALT_M, ORBITAL_ESCAPE_CHARGE_SECS,
    ORBITAL_ESCAPE_DECAY_ALT_M,
};

use crate::ai::AiController;
use crate::campaign::CampaignState;
use crate::controls::{ControlBindings, GameAction, KeyOrMouse};
use crate::math::{PI, Quat, QuatExt, Rng, Vec2, Vec3, Vec3Swizzles, clamp, lerp};
use crate::platform::gamepad::GamepadButton;
use crate::platform::{HapticCue, PendingHaptics};
use crate::terrain_math::{MAX_CPS, MapOverrides, MapSpec};
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use crate::types::CaptureShot;
use crate::types::{
    AltitudeRegime, AudioCue, DeathAttribution, EngineAudioState, Faction, GamePhase,
    InfantryClass, InputState, Key, KillFeedEntry, ORBITAL_SPAWN_ID, ScorePopup, SoundEvent,
    WeaponVariant,
};
use crate::world::{LockTarget, PilotKind, World, push_explosion};

use aim_assist::{AimAssistRemotes, AimAssistState};
pub use camera::CameraOverride;
use camera::CameraRig;
use combat::{
    MatchState, step_conquest, step_cruiser_exterior_turrets, step_projectiles_and_explosions,
};
pub use combat::{hit_confirm_pitch, spatialize_cue};
use cruiser_ops::{step_capital_ship_dynamics, step_cruiser_marines};
use flight::{
    FlightControlParams, TargetLockState, damp, handle_destroyed_player_starfighter,
    step_player_starfighter,
};
pub(crate) use hud_sync::trooper_target_name;
#[cfg(test)]
pub(crate) use hud_sync::{offscreen_angle, relative_bearing_xz};
use player::read_class_hotkey;
use scene_emit::{
    emit_hover_tank_instances, emit_trooper_instances, update_trooper_legs_yaw, wrap_angle_rad,
};
use tank::{handle_destroyed_player_tank, step_player_hover_tank};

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

/// Stored world-space directional damage source so HUD arcs dynamically track camera rotation.
#[derive(Debug, Clone, Copy)]
pub struct DamageSource {
    /// Unit horizontal world direction `(x, z)` pointing FROM player TOWARD attacker.
    pub world_dir_xz: Vec2,
    pub remaining_sec: f32,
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
    pub campaign: CampaignState,
    pub saved_campaign: Option<CampaignState>,
    pub campaign_ui: CampaignUiState,
    pub campaign_patrol: bool,
    pub orbital_escape_charge: f32,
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
            campaign: CampaignState::default(),
            saved_campaign: None,
            campaign_ui: CampaignUiState::default(),
            campaign_patrol: false,
            orbital_escape_charge: 0.0,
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

        let rebuilt = if let Some(w) = self.mp.pending_welcome.take() {
            Some((
                w.seed,
                multiplayer::wire_map_overrides(
                    w.biome,
                    w.archetype,
                    w.density,
                    w.map_size,
                    w.weather,
                    w.assigned_faction,
                ),
            ))
        } else if let Some(mr) = self.mp.pending_match_reset.take() {
            Some((
                mr.new_seed as u64,
                multiplayer::wire_map_overrides(
                    mr.biome,
                    mr.archetype,
                    mr.density,
                    mr.map_size,
                    mr.weather,
                    self.mp.assigned_faction,
                ),
            ))
        } else {
            None
        };
        if let Some((seed, ovr)) = rebuilt {
            self.rebuild_map(seed, ovr, GamePhase::Playing);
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
            GamePhase::Victory
            | GamePhase::Defeat
            | GamePhase::Title
            | GamePhase::Lobby
            | GamePhase::Campaign => {}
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
        let campaign = core::mem::take(&mut self.campaign);
        let saved_campaign = core::mem::take(&mut self.saved_campaign);
        let campaign_ui = core::mem::take(&mut self.campaign_ui);
        *self = Self::new_with_overrides(seed, overrides);
        self.mp = mp;
        self.campaign = campaign;
        self.saved_campaign = saved_campaign;
        self.campaign_ui = campaign_ui;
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

    fn begin_vehicle_tick(
        &mut self,
        dt: f32,
        input: &InputState,
        kb_axis: Vec2,
    ) -> FlightControlParams {
        self.ads_factor = lerp(self.ads_factor, 0.0, clamp(dt * 12.0, 0.0, 1.0));
        self.recon_overcharge_timer = (self.recon_overcharge_timer - dt).max(0.0);
        self.stamina = (self.stamina + 0.34 * dt).min(1.0);
        self.aim_assist_state.reset();
        FlightControlParams {
            mouse_delta: self.smooth_mouse_delta,
            kb_axis,
            look_sensitivity: self.look_sensitivity,
            invert_pitch: self.invert_flight_pitch || self.controls.invert_y,
            has_precise_scroll: input.has_precise_scroll,
            engineer_pilot: self.selected_class == InfantryClass::Engineer,
            controls: self.controls,
        }
    }

    fn enter_respawn_after_death(&mut self, online_match: bool) {
        self.push_rumble_override_haptic(HapticCue::PlayerEliminated);
        self.ground_lock.clear();
        self.aim_assist_state.reset();
        self.orbital_escape_charge = 0.0;
        if self.campaign.warp.active && !self.campaign.warp.swapped {
            self.campaign.warp.reset();
        }
        if !online_match && !self.campaign_patrol {
            self.deduct_player_ticket();
        }
        self.game_phase = GamePhase::Respawn;
        self.map_expanded = false;
        self.interact_prompt = None;
        self.selected_spawn_cp = self.closest_friendly_cp_to_center();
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
            || (self.game_phase == GamePhase::Playing && pause_key && !self.campaign.warp.active)
        {
            return self.step_pause_menu(dt, input, pause_key);
        }

        let dt = clamp(dt, 0.0001, 0.05);
        self.time += dt;

        // Galactic Campaign phase: skip battle combat/AI/radar/capture updates cleanly!
        if self.game_phase == GamePhase::Campaign {
            let mut sounds: Vec<AudioCue> = Vec::with_capacity(4);
            self.step_campaign_menu(dt, input, esc_key, &mut sounds);
            self.smooth_mouse_delta = Vec2::ZERO;
            self.kb_look_ramp = 0.0;
            return (sounds, self.build_engine_audio_state());
        }

        // Advance active bidirectional hyperspace warp transitions (PRD 069 §5.2 & PRD 070)
        let mut sounds: Vec<AudioCue> = Vec::with_capacity(8);
        if self.campaign.warp.active {
            if self.campaign.warp.swapped {
                self.step_campaign_warp_fade(dt);
            } else if self.step_playing_warp_out(dt, &mut sounds) {
                self.smooth_mouse_delta = Vec2::ZERO;
                self.kb_look_ramp = 0.0;
                return (sounds, self.build_engine_audio_state());
            }
        }

        let prev_score = self.player_score;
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
                if let Some(res) = self.step_title_menu(input, esc_key, &mut sounds) {
                    return res;
                }
            }
            GamePhase::Lobby => {
                if let Some(res) = self.step_lobby_menu(input, esc_key) {
                    return res;
                }
            }
            GamePhase::Campaign => {}
            GamePhase::Paused => {}
            GamePhase::Victory | GamePhase::Defeat => {
                if let Some(res) = self.step_endgame_menu(input, esc_key, &mut sounds) {
                    return res;
                }
            }
            GamePhase::Respawn => {
                self.step_respawn_menu(dt, input, &mut sounds);
            }
            GamePhase::Playing => {
                let suppress_view_map =
                    self.can_orbital_breakout_jump() && gp.pressed(GamepadButton::View);
                if !suppress_view_map && self.controls.action_pressed(GameAction::MapToggle, input)
                {
                    self.map_expanded = !self.map_expanded;
                }
                if self.mp.is_online_match() && input.just_pressed(Key::B) {
                    let callout = self.mp.send_next_chat_ping();
                    self.control_alert_text = callout;
                    self.control_alert_timer = 2.0;
                    AudioCue::push_ui_pitched(&mut sounds, SoundEvent::CaptureTick, 1.24);
                }
                let prev_proj_len = self.world.projectiles.len();
                if let Some(ship_id) = self.world.player().in_ship_id {
                    let ctrl = self.begin_vehicle_tick(dt, input, kb_axis);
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
                    let ctrl = self.begin_vehicle_tick(dt, input, kb_axis);
                    self.interact_prompt = None;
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

                // High-Orbit Starfighter Breakout to 3D Sector Flight Hub (PRD 070)
                self.step_orbital_breakout(dt, input, &mut sounds);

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
                    self.enter_respawn_after_death(self.mp.is_online_match());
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
                && !self.campaign_patrol
                && (self.game_phase == GamePhase::Playing || self.game_phase == GamePhase::Respawn)
            {
                self.vanguard_tickets = (self.vanguard_tickets - ai_outcome.vanguard_spawns).max(0);
                self.dominion_tickets = (self.dominion_tickets - ai_outcome.dominion_spawns).max(0);
            }
            sounds.extend(ai_outcome.sounds);

            let (ml_pos, ml_right) = self.listener_frame();
            step_cruiser_marines(
                dt,
                self.time,
                &mut self.world,
                ml_pos,
                ml_right,
                &mut sounds,
            );
            if !self.campaign_patrol {
                step_cruiser_exterior_turrets(
                    dt,
                    &mut self.world,
                    &mut self.turret_rng,
                    ml_pos,
                    ml_right,
                    &mut sounds,
                );
            }
        }

        // Sync procedural animation timers & facing for AI troopers, AI starfighters, and hover tanks
        self.sync_ai_animations(dt);

        // Spawn periodic burning fireballs on destroyed Capital Cruiser subsystems
        const BURN_COL: [f32; 4] = [1.0, 0.45, 0.12, 1.0];
        let pf_patrol = self.world.player().faction;
        for ship in &mut self.world.capital_ships {
            if self.campaign_patrol && ship.faction != pf_patrol {
                continue;
            }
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
            let c_alert = if self.campaign_patrol {
                None
            } else {
                step_capital_ship_dynamics(
                    dt,
                    self.time,
                    apply_match_shock && !online_match,
                    &mut self.world,
                    &mut self.turret_rng,
                    &mut match_state,
                )
            };
            if apply_match_shock && !online_match && !self.campaign_patrol {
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
            self.enter_respawn_after_death(online_match);
        }

        // Check Victory / Defeat transitions relative to player's chosen faction (frozen in Friendly Patrol)
        if !self.campaign_patrol
            && matches!(self.game_phase, GamePhase::Playing | GamePhase::Respawn)
        {
            let (my_tickets, enemy_tickets) = if self.world.player().faction == Faction::Dominion {
                (self.dominion_tickets, self.vanguard_tickets)
            } else {
                (self.vanguard_tickets, self.dominion_tickets)
            };
            if enemy_tickets <= 0 {
                if self.campaign.warp.active && !self.campaign.warp.swapped {
                    self.campaign.warp.reset();
                }
                self.game_phase = GamePhase::Victory;
                self.map_expanded = false;
                if self.campaign.active && self.campaign.active_battle.is_some() {
                    let _ = self.finish_campaign_battle(true, false);
                }
                if !self.match_end_sound_played {
                    self.match_end_sound_played = true;
                    AudioCue::push_ui(&mut sounds, SoundEvent::Victory);
                }
            } else if my_tickets <= 0 {
                if self.campaign.warp.active && !self.campaign.warp.swapped {
                    self.campaign.warp.reset();
                }
                self.game_phase = GamePhase::Defeat;
                self.map_expanded = false;
                if self.campaign.active && self.campaign.active_battle.is_some() {
                    let _ = self.finish_campaign_battle(false, false);
                }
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
                let spawn = if let Some(pad_idx) = home_pad {
                    let pad = &self.world.landing_pads[pad_idx];
                    let owner = self.world.command_posts[pad.spec.owner_cp].owner;
                    let dir = Vec3::new(-pad.position.x, 0.0, -pad.position.z).normalize_or_zero();
                    Some((
                        owner,
                        pad.position + Vec3::new(0.0, 2.4, 0.0),
                        Quat::looking_to(dir, Vec3::Y),
                        false,
                    ))
                } else if let Some(bay_idx) = home_indoor_bay
                    && let Some(bay) = self.world.arch.hangar_bays.get(bay_idx).copied().flatten()
                {
                    let owner = if self.campaign_patrol {
                        self.world.player().faction
                    } else {
                        bay.faction
                    };
                    Some((
                        owner,
                        bay.ship_spawn,
                        Quat::looking_to(bay.launch_dir, Vec3::Y),
                        true,
                    ))
                } else if let Some(ci) = home_cruiser {
                    let ship = &self.world.capital_ships[ci];
                    Some((
                        ship.faction,
                        ship.hangar_center_world(),
                        Quat::looking_to(ship.rotation.right(), Vec3::Y),
                        true,
                    ))
                } else {
                    None
                };
                let s = &mut self.world.starfighters[idx];
                if let Some((owner, pos, rot, sync_euler)) = spawn {
                    s.alive = true;
                    s.faction = owner;
                    s.chassis_faction = owner;
                    vehicle_specs::refresh_parked_ship_stats(s);
                    s.position = pos;
                    s.rotation = rot;
                    if sync_euler {
                        let fwd = rot.forward();
                        s.yaw = (-fwd.x).atan2(-fwd.z);
                        s.pitch = 0.0;
                        s.roll = 0.0;
                    }
                } else {
                    // Former AI starfighter destroyed after disembarking -> return to AI orbital pool
                    s.pilot = PilotKind::Ai;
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
    pub(super) fn project_world_to_map(x: f32, z: f32, extent: f32) -> Vec2 {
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
        self.orbital_escape_charge = 0.0;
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
        // Live starfighter cruise / warp-dive thruster audio inside the 3D Sector Flight Hub
        if self.game_phase == GamePhase::Campaign
            && self.campaign.active
            && !self.campaign_ui.entry_open
            && (!self.campaign_ui.map_open || self.campaign.warp.active)
        {
            let hub = &self.campaign_ui.hub;
            let warp = &self.campaign.warp;
            return EngineAudioState {
                in_ship: true,
                throttle: if warp.active {
                    1.0
                } else {
                    hub.throttle.clamp(0.16, 1.0)
                },
                speed: if warp.active {
                    420.0 + warp.speed_factor() * 340.0
                } else {
                    hub.ship_speed
                },
                boosting: warp.active || hub.boosting || hub.in_slipstream,
                altitude: 4_500.0,
                reentry_intensity: warp.reentry_intensity(),
                weather_wind: 0.0,
                rain_level: 0.0,
                sheltered: false,
                muted: false,
            };
        }
        let muted = matches!(
            self.game_phase,
            GamePhase::Title | GamePhase::Lobby | GamePhase::Campaign | GamePhase::Paused
        );
        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            let (weather_wind, rain_level) = self.world.weather.audio_levels(ship.position.y);
            let warp_out = self.campaign.warp.active && self.campaign.warp.is_to_hub();
            return EngineAudioState {
                in_ship: true,
                throttle: if warp_out { 1.0 } else { ship.throttle },
                speed: if warp_out {
                    ship.speed
                        .max(420.0 + self.campaign.warp.speed_factor() * 340.0)
                } else {
                    ship.speed
                },
                boosting: warp_out || ship.boosting,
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

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pub fn build_capture_tour(&mut self, aspect: f32) -> Vec<CaptureShot> {
        capture::build_capture_tour(self, aspect)
    }
}
