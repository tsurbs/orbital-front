//! Galactic Campaign simulation state machine, battle launch/debrief bridge,
//! 2D tactical sector map projection, bay purchases, and persistence helpers (PRD 069).

use crate::campaign::{
    BattleOutcome, CampaignDiff, CampaignEndState, CampaignHubState, CampaignState, FlagshipStatus,
    FleetOrders, HUB_APPROACH_RANGE_M, HubStepOutcome, MAX_LANES, MAX_PLANETS,
    MAX_SITES_PER_PLANET, PlanetPerk, PostBattleReport, SUB_BRIDGE, SUB_ENGINES, SUB_SHIELD_GEN,
    SUB_TURRETS, SectorSize, WarpKind, apply_campaign_flagship_state, build_battle_setup,
    buy_elite_license, buy_fleet_order, buy_hull_repair, buy_jet_license, buy_mk2_mastery,
    buy_subsystem_repair, evaluate_end_state, initial_class_mastery_from_mk2,
    resolve_battle_outcome,
};
use crate::math::{Mat4, Quat, QuatExt, Vec2, Vec3, clamp, world_to_screen};
use crate::platform::HapticCue;
use crate::platform::gamepad::GamepadButton;
use crate::types::{
    AudioCue, CampaignHud, CampaignPlanetHud, CampaignSiteHud, Faction, GamePhase, InfantryClass,
    InputState, Key, SoundEvent, WeaponVariant, menu_layout,
};
use crate::world::{PilotKind, Starfighter};

use super::Simulation;

/// Starfighter altitude (`y >= 2,900 m`) where High Orbit Ready jump prompt activates (PRD 070).
pub const HIGH_ORBIT_READY_ALT_M: f32 = 2_900.0;
/// Hysteresis altitude below which `orbital_escape_charge` decays (`< 3,450 m`).
pub const ORBITAL_ESCAPE_DECAY_ALT_M: f32 = 3_450.0;
/// Escape altitude (`y >= 3,500 m`) where `orbital_escape_charge` fills automatically (`2.0 s`).
pub const ORBITAL_ESCAPE_ALT_M: f32 = 3_500.0;
/// Duration (`2.0 s`) spent above `ORBITAL_ESCAPE_ALT_M` to auto-trigger reverse Warp-Out.
pub const ORBITAL_ESCAPE_CHARGE_SECS: f32 = 2.0;

/// Transient UI, 3D hub flight & selection state for `GamePhase::Campaign` (hoisted across `rebuild_map`).
#[derive(Debug, Clone)]
pub struct CampaignUiState {
    pub entry_open: bool,
    pub map_open: bool,
    pub confirm_overwrite: bool,
    pub draft_size: SectorSize,
    pub draft_diff: CampaignDiff,
    pub draft_faction: Faction,
    pub draft_seed: u64,
    pub selected_node: u8,
    pub selected_site: u8,
    pub bay_tab: u8,
    pub hovered_node: Option<u8>,
    pub hovered_btn: Option<u8>,
    pub notice: &'static str,
    pub notice_timer: f32,
    pub hub: CampaignHubState,
}

impl Default for CampaignUiState {
    fn default() -> Self {
        Self {
            entry_open: true,
            map_open: false,
            confirm_overwrite: false,
            draft_size: SectorSize::Medium,
            draft_diff: CampaignDiff::Standard,
            draft_faction: Faction::Vanguard,
            draft_seed: 0x000A_42F1,
            selected_node: 0,
            selected_site: 0,
            bay_tab: 0,
            hovered_node: None,
            hovered_btn: None,
            notice: "",
            notice_timer: 0.0,
            hub: CampaignHubState::default(),
        }
    }
}

#[inline]
fn next_campaign_seed(seed: u64) -> u64 {
    let mut x = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 17;
    (x & 0xFFFF_FFFF).max(1)
}

impl Simulation {
    /// Returns `true` when an ongoing active run or loaded saved campaign exists (Title shows `CONTINUE`).
    /// Finished runs (`Victory | Defeat`) are never resumable.
    #[inline]
    pub fn has_saved_campaign(&self) -> bool {
        (self.campaign.active && self.campaign.end_state == CampaignEndState::Ongoing)
            || self
                .saved_campaign
                .as_ref()
                .is_some_and(|s| s.end_state == CampaignEndState::Ongoing)
    }

    /// Returns the canonical ongoing `CampaignState` to serialize for platform persistence.
    #[inline]
    pub fn campaign_for_save(&self) -> Option<&CampaignState> {
        if self.campaign.active && self.campaign.end_state == CampaignEndState::Ongoing {
            Some(&self.campaign)
        } else {
            self.saved_campaign
                .as_ref()
                .filter(|s| s.end_state == CampaignEndState::Ongoing)
        }
    }

    /// Stores a loaded/imported campaign save into the lightweight Title preview slot without
    /// entering `GamePhase::Campaign` (so standalone skirmish remains unaffected until `CONTINUE`).
    /// Rejects already-finished (`Victory | Defeat`) saves cleanly.
    #[inline(never)]
    pub fn load_saved_campaign(&mut self, mut state: CampaignState) {
        let end = evaluate_end_state(&state);
        state.end_state = end;
        if end != CampaignEndState::Ongoing {
            self.saved_campaign = None;
            return;
        }
        state.persist_enabled = self.campaign.persist_enabled;
        state.dirty = false;
        self.saved_campaign = Some(state);
    }

    #[inline(never)]
    fn mirror_campaign_save_snapshot(&mut self) {
        if self.campaign.active && self.campaign.end_state == CampaignEndState::Ongoing {
            let mut snap = self.campaign.clone();
            snap.dirty = false;
            snap.warp.reset();
            self.saved_campaign = Some(snap);
        } else if self.campaign.end_state != CampaignEndState::Ongoing {
            self.saved_campaign = None;
        }
    }

    /// Enables `~/.config/orbital-front/campaign.cfg` load & auto-save for interactive desktop runs.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    pub fn enable_native_campaign_persistence(&mut self) {
        if let Some(loaded) = crate::campaign::load_native_campaign() {
            self.load_saved_campaign(loaded);
        }
        self.campaign.persist_enabled = true;
    }

    /// Flushes `~/.config/orbital-front/campaign.cfg` when interactive persistence is enabled and dirty.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    pub fn flush_native_campaign_if_dirty(&mut self) {
        if self.campaign.persist_enabled
            && self.campaign.take_dirty()
            && let Some(state) = self.campaign_for_save()
        {
            let _ = crate::campaign::save_native_campaign(state);
        }
    }

    #[inline(never)]
    pub(super) fn enter_campaign_from_title(&mut self) {
        self.campaign.warp.reset();
        self.game_phase = GamePhase::Campaign;
        self.hovered_menu_btn = None;
        self.campaign_ui.entry_open = true;
        self.campaign_ui.map_open = false;
        self.campaign_ui.confirm_overwrite = false;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui.notice = "";
        self.campaign_ui.notice_timer = 0.0;
    }

    #[inline(never)]
    fn pick_default_campaign_node(&self) -> u8 {
        let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            return 0;
        }
        if let Some(def) = self.campaign.defense_node
            && (def as usize) < n
        {
            return def;
        }
        for i in 0..n {
            if self.campaign.is_planet_drop_ready(i) {
                return i as u8;
            }
        }
        self.campaign.player_node.min((n - 1) as u8)
    }

    #[inline(never)]
    fn pick_default_site_for_node(&self, node_idx: u8) -> u8 {
        let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        let idx = (node_idx as usize).min(n.saturating_sub(1));
        if self.campaign.defense_node == Some(node_idx) {
            return 0;
        }
        let site_count = self.campaign.galaxy.planets[idx].site_count.max(1);
        if site_count >= 2 && (self.campaign.site_masks[idx] & 0b01) != 0 {
            1
        } else {
            0
        }
    }

    /// Starts a fresh Galactic Campaign run and drops directly into the 3D Sector Flight Hub.
    #[inline(never)]
    pub fn start_new_campaign(
        &mut self,
        seed: u64,
        size: SectorSize,
        diff: CampaignDiff,
        faction: Faction,
    ) {
        let persist = self.campaign.persist_enabled;
        self.campaign = CampaignState::new_campaign(seed, size, diff, faction);
        self.campaign.persist_enabled = persist;
        self.campaign.dirty = true;
        self.campaign_patrol = false;
        self.orbital_escape_charge = 0.0;
        self.mirror_campaign_save_snapshot();

        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = false;
        self.campaign_ui.confirm_overwrite = false;
        self.campaign_ui.bay_tab = 0;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui.selected_node = self.pick_default_campaign_node();
        self.campaign_ui.selected_site =
            self.pick_default_site_for_node(self.campaign_ui.selected_node);
        self.campaign_ui
            .hub
            .spawn_at_planet(&self.campaign, self.campaign.player_node);
        self.campaign_ui.notice = "GALAXY GENERATED // FREE-ROAM READY";
        self.campaign_ui.notice_timer = 2.6;
        self.game_phase = GamePhase::Campaign;
    }

    /// Resumes an ongoing active or loaded saved campaign run in the 3D Sector Flight Hub.
    /// Never reopens an already-finished (`Victory | Defeat`) campaign.
    #[inline(never)]
    pub fn continue_saved_campaign(&mut self) -> bool {
        if self.campaign.active {
            let end = evaluate_end_state(&self.campaign);
            self.campaign.end_state = end;
            if end != CampaignEndState::Ongoing {
                self.campaign.active = false;
                self.saved_campaign = None;
                return false;
            }
        } else {
            let Some(mut saved) = self.saved_campaign.clone() else {
                return false;
            };
            let end = evaluate_end_state(&saved);
            saved.end_state = end;
            if end != CampaignEndState::Ongoing {
                self.saved_campaign = None;
                return false;
            }
            let persist = self.campaign.persist_enabled;
            self.campaign = saved;
            self.campaign.active = true;
            self.campaign.persist_enabled = persist;
            self.campaign.dirty = false;
        }
        self.campaign_patrol = false;
        self.orbital_escape_charge = 0.0;
        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = false;
        self.campaign_ui.confirm_overwrite = false;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui.selected_node = self.pick_default_campaign_node();
        self.campaign_ui.selected_site =
            self.pick_default_site_for_node(self.campaign_ui.selected_node);
        self.campaign_ui
            .hub
            .spawn_at_planet(&self.campaign, self.campaign.player_node);
        self.campaign_ui.notice = "CAMPAIGN RESUMED";
        self.campaign_ui.notice_timer = 2.0;
        self.game_phase = GamePhase::Campaign;
        true
    }

    /// Saves the active ongoing campaign snapshot cleanly and returns to `GamePhase::Title`
    /// without erasing progress (clears `saved_campaign` if the run has already ended).
    #[inline(never)]
    pub fn save_campaign_and_return_to_title(&mut self) {
        if self.campaign.active {
            self.campaign.active_battle = None;
            self.campaign.warp.reset();
            if self.campaign.end_state == CampaignEndState::Ongoing {
                self.mirror_campaign_save_snapshot();
                self.campaign.dirty = true;
            } else {
                self.saved_campaign = None;
                self.campaign.dirty = false;
            }
            self.campaign.active = false;
        }
        self.campaign_patrol = false;
        self.orbital_escape_charge = 0.0;
        self.campaign_ui.entry_open = false;
        self.campaign_ui.confirm_overwrite = false;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.return_to_title();
    }

    /// Initiates the `1.3 s` hyperspace / warp-dive transition into `(node_idx, site_idx)`
    /// (combat drop OR friendly `LAND / PATROL`, PRD 069 §5.2 & PRD 070):
    /// ramps FOV `70 -> 106 deg`, `fx_params.z` `0 -> 1`, and cyan-white fullscreen `HudQuad`
    /// flash `0 -> 1.0`, executes `rebuild_map` at `alpha == 1.0`, then fades out during descent.
    #[inline(never)]
    pub fn begin_campaign_warp_drop(
        &mut self,
        node_idx: usize,
        site_idx: usize,
        sounds: &mut Vec<AudioCue>,
    ) -> bool {
        if !self.campaign.active
            || self.campaign.warp.active
            || !self.campaign.is_planet_landable(node_idx)
        {
            return false;
        }
        let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if node_idx >= n {
            return false;
        }
        let max_site = self.campaign.galaxy.planets[node_idx]
            .site_count
            .max(1)
            .saturating_sub(1) as usize;
        let clamped_site = site_idx.min(max_site);
        let patrol = self.campaign.is_planet_patrol_ready(node_idx);

        self.campaign
            .warp
            .start_to_battle(node_idx as u8, clamped_site as u8, patrol);
        self.campaign_ui.map_open = false;
        self.campaign_ui.selected_node = node_idx as u8;
        self.campaign_ui.selected_site = clamped_site as u8;
        self.campaign_ui.hub.autopilot_target = None;
        self.campaign_ui.hub.boosting = true;
        self.campaign_ui.notice = if patrol {
            "ENGAGING ORBITAL LANDING APPROACH"
        } else {
            "ENGAGING HYPERSPACE WARP DIVE"
        };
        self.campaign_ui.notice_timer = 1.4;

        AudioCue::push_ui_pitched(sounds, SoundEvent::ReentryWhoosh, 1.18);
        AudioCue::push_ui_pitched(sounds, SoundEvent::ShipBoard, 1.05);
        self.push_dual_haptic(HapticCue::VehicleBoard, HapticCue::AfterburnerPulse);
        true
    }

    /// Initiates the reverse `1.3 s` orbital breakout Warp-Out from high orbit (`GamePhase::Playing`)
    /// directly back into the 3D Sector Flight Hub outside `from_node` (PRD 070).
    #[inline(never)]
    pub fn start_warp_to_hub(&mut self, sounds: &mut Vec<AudioCue>) -> bool {
        if !self.campaign.active
            || self.campaign.warp.active
            || self.game_phase != GamePhase::Playing
        {
            return false;
        }
        let from_node = self
            .campaign
            .active_battle
            .map(|(p, _)| p)
            .unwrap_or(self.campaign.player_node);
        let patrol = self.campaign_patrol;
        self.campaign.warp.start_to_hub(from_node, patrol);
        self.orbital_escape_charge = 0.0;
        self.map_expanded = false;

        AudioCue::push_ui_pitched(sounds, SoundEvent::ReentryWhoosh, 1.24);
        AudioCue::push_ui_pitched(sounds, SoundEvent::ShipBoard, 1.08);
        self.push_dual_haptic(HapticCue::VehicleBoard, HapticCue::AfterburnerPulse);
        true
    }

    /// Returns `true` when the player is piloting a live starfighter in High Orbit (`y >= 2,900 m`)
    /// during an active Galactic Campaign session and can trigger an immediate jump to the 3D Hub.
    #[inline]
    pub(super) fn can_orbital_breakout_jump(&self) -> bool {
        if self.game_phase != GamePhase::Playing
            || !self.campaign.active
            || self.campaign.warp.active
            || !self.world.player().alive
        {
            return false;
        }
        let Some(ship_id) = self.world.player().in_ship_id else {
            return false;
        };
        self.world
            .fighter_by_id(ship_id)
            .is_some_and(|s| s.alive && s.position.y >= HIGH_ORBIT_READY_ALT_M)
    }

    /// Steps high-orbit starfighter breakout (`y >= 2,900 m` instant jump, `y >= 3,500 m` 2.0 s
    /// auto-charge, smooth decay below `3,450 m`) during `GamePhase::Playing` (PRD 070).
    #[inline(never)]
    pub(super) fn step_orbital_breakout(
        &mut self,
        dt: f32,
        input: &InputState,
        sounds: &mut Vec<AudioCue>,
    ) {
        if self.game_phase != GamePhase::Playing
            || !self.campaign.active
            || self.campaign.warp.active
            || !self.world.player().alive
        {
            self.orbital_escape_charge = 0.0;
            return;
        }
        let Some(ship_id) = self.world.player().in_ship_id else {
            self.orbital_escape_charge = 0.0;
            return;
        };
        let Some(alt) = self
            .world
            .fighter_by_id(ship_id)
            .filter(|s| s.alive)
            .map(|s| s.position.y)
        else {
            self.orbital_escape_charge = 0.0;
            return;
        };

        if alt < HIGH_ORBIT_READY_ALT_M {
            self.orbital_escape_charge = (self.orbital_escape_charge - dt * 1.2).max(0.0);
            return;
        }

        // Instant manual sector jump in High Orbit (`>= 2,900 m`) via [ENTER] or Gamepad [VIEW]
        if input.just_pressed(Key::Enter) || input.gamepad.pressed(GamepadButton::View) {
            let _ = self.start_warp_to_hub(sounds);
            return;
        }

        // Escape Velocity Auto-Charge (`>= 3,500 m`, 2.0 s fill; decays below 3,450 m)
        if alt >= ORBITAL_ESCAPE_ALT_M {
            self.orbital_escape_charge =
                (self.orbital_escape_charge + dt / ORBITAL_ESCAPE_CHARGE_SECS).min(1.0);
            if self.orbital_escape_charge >= 0.9995 {
                let _ = self.start_warp_to_hub(sounds);
            }
        } else if alt < ORBITAL_ESCAPE_DECAY_ALT_M {
            self.orbital_escape_charge = (self.orbital_escape_charge - dt * 1.2).max(0.0);
        }
    }

    /// Advances an in-flight `WarpKind::ToHub` ramp (`0.00..0.45 s`) during `GamePhase::Playing`
    /// and executes the atomic swap at `alpha == 1.0`. Returns `true` on the tick it leaves `Playing`.
    #[inline(never)]
    pub(super) fn step_playing_warp_out(&mut self, dt: f32, sounds: &mut Vec<AudioCue>) -> bool {
        if !self.campaign.warp.active || self.campaign.warp.swapped {
            return false;
        }
        if self.game_phase != GamePhase::Playing {
            self.campaign.warp.reset();
            return false;
        }
        let WarpKind::ToHub { from_node, patrol } = self.campaign.warp.kind else {
            return false;
        };

        let should_swap = self.campaign.warp.advance(dt);

        // Gently punch forward velocity while FOV & warp streaks ramp to 100%
        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id_mut(ship_id)
        {
            ship.boosting = true;
            ship.throttle = 1.0;
            ship.speed = ship.speed.max(360.0);
            let fwd = ship.rotation.forward();
            ship.velocity = fwd * ship.speed;
        }

        if should_swap && !self.campaign.warp.swapped {
            debug_assert!((self.campaign.warp.alpha - 1.0).abs() < 1e-4);
            self.campaign.warp.swapped = true;
            self.orbital_escape_charge = 0.0;
            if patrol {
                self.enter_hub_after_patrol(from_node, "ORBITAL BREAKOUT // SECTOR HUB READY");
            } else {
                self.retreat_campaign_battle_to_orbit();
                if self.game_phase == GamePhase::Campaign {
                    self.campaign_ui
                        .hub
                        .spawn_breakout_from_planet(&self.campaign, from_node);
                    self.campaign_ui.notice = "ORBITAL BREAKOUT // SALVAGE RECOVERED";
                    self.campaign_ui.notice_timer = 2.6;
                }
            }
            AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.12);
            self.push_rumble_haptic(HapticCue::AfterburnerPulse);
            return true;
        }
        false
    }

    #[inline(never)]
    fn step_campaign_warp(&mut self, dt: f32, sounds: &mut Vec<AudioCue>) -> bool {
        if !self.campaign.warp.active {
            return false;
        }
        match self.campaign.warp.kind {
            WarpKind::ToBattle {
                node_idx,
                site_idx,
                patrol,
            } => {
                let target_planet = node_idx as usize;
                let target_site = site_idx as usize;
                let should_swap = self.campaign.warp.advance(dt);

                // Gently pitch & accelerate starfighter toward target world during warp ramp-up
                let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
                if !self.campaign.warp.swapped && target_planet < n {
                    let p = &self.campaign.galaxy.planets[target_planet];
                    let dir = (p.pos - self.campaign_ui.hub.ship_pos).normalize_or_zero();
                    if dir.length_squared() > 1e-4 {
                        self.campaign_ui.hub.ship_pos += dir * (480.0 * dt);
                        self.campaign_ui.hub.ship_speed = 680.0;
                        self.campaign_ui.hub.cam_eye =
                            self.campaign_ui.hub.ship_pos - dir * 24.0 + Vec3::Y * 5.2;
                        self.campaign_ui.hub.cam_target = p.pos;
                    }
                }

                if should_swap && !self.campaign.warp.swapped {
                    debug_assert!((self.campaign.warp.alpha - 1.0).abs() < 1e-4);
                    self.campaign.warp.swapped = true;
                    if self.launch_campaign_battle_mode(target_planet, target_site, patrol) {
                        AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.12);
                        self.push_rumble_haptic(HapticCue::AfterburnerPulse);
                    } else {
                        self.campaign.warp.reset();
                    }
                }
                true
            }
            WarpKind::ToHub { .. } => {
                let _ = self.campaign.warp.advance(dt);
                self.campaign_ui.hub.step_breakout_glide(dt, &self.campaign);
                true
            }
        }
    }

    /// Advances the post-swap (`0.45..1.30 s`) warp hold & fade-out during `Playing`/`Defeat`.
    #[inline(never)]
    pub(super) fn step_campaign_warp_fade(&mut self, dt: f32) {
        if self.campaign.warp.active {
            let _ = self.campaign.warp.advance(dt);
        }
    }

    /// Launches a Galactic Campaign battle (or Friendly World Patrol if `node_idx` is a friendly
    /// non-raid world) on `(node_idx, site_idx)`.
    #[inline(never)]
    pub fn launch_campaign_battle(&mut self, node_idx: usize, site_idx: usize) -> bool {
        let patrol = self.campaign.is_planet_patrol_ready(node_idx);
        self.launch_campaign_battle_mode(node_idx, site_idx, patrol)
    }

    /// Launches a Galactic Campaign mission on `(node_idx, site_idx)` in either active combat
    /// (`patrol == false`) or Friendly World Patrol (`patrol == true`, PRD 070).
    #[inline(never)]
    pub fn launch_campaign_battle_mode(
        &mut self,
        node_idx: usize,
        site_idx: usize,
        patrol: bool,
    ) -> bool {
        if !self.campaign.active {
            return false;
        }
        let eligible = if patrol {
            self.campaign.is_planet_patrol_ready(node_idx)
        } else {
            self.campaign.is_planet_drop_ready(node_idx)
        };
        if !eligible {
            return false;
        }
        let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if node_idx >= n {
            return false;
        }
        let max_site = self.campaign.galaxy.planets[node_idx]
            .site_count
            .max(1)
            .saturating_sub(1) as usize;
        let clamped_site = site_idx.min(max_site);
        let Some(setup) = build_battle_setup(&self.campaign, node_idx, clamped_site) else {
            return false;
        };

        self.campaign.active_battle = Some((setup.planet_idx, setup.site_idx));
        self.campaign.last_report = None;
        self.rebuild_map(setup.battle_seed, setup.map_overrides, GamePhase::Playing);
        self.campaign_patrol = patrol;
        self.orbital_escape_charge = 0.0;

        let pf = self.campaign.player_faction;
        let ef = pf.enemy();

        // 1. Permanent unlocks, MK II mastery floors, and persisted weapon variants
        self.unlocked_jet = setup.unlocked_jet;
        self.unlocked_infiltrator = setup.unlocked_elite;
        self.class_mastery = initial_class_mastery_from_mk2(setup.mk2_mask);
        self.selected_weapon_variant = setup.weapon_variants;
        let active_slot = self.selected_class.slot_index();
        self.world.player_mut().weapon_variant = self.selected_weapon_variant[active_slot];

        // 2. Friendly flagship scars (`cruiser_ops` spawn-patch contract)
        let p_fi = crate::world::flagship_index(pf);
        let e_fi = crate::world::flagship_index(ef);
        if let Some(ship) = self.world.capital_ships.get_mut(p_fi) {
            apply_campaign_flagship_state(ship, setup.player_flagship);
        }

        if patrol {
            self.configure_friendly_patrol_world(pf, ef, e_fi, setup.player_starting_tickets);
            self.hovered_menu_btn = None;
            self.apply_resume_fire_guard(0.15);
            return true;
        }

        // 3. Active Combat Tickets (Munitions, Momentum, Defense, Reinforcements, Barrage, Difficulty)
        if pf == Faction::Dominion {
            self.dominion_tickets = setup.player_starting_tickets;
            self.vanguard_tickets = setup.enemy_starting_tickets;
        } else {
            self.vanguard_tickets = setup.player_starting_tickets;
            self.dominion_tickets = setup.enemy_starting_tickets;
        }
        self.starting_tickets = setup
            .player_starting_tickets
            .max(setup.enemy_starting_tickets);

        // 4. Sensor Relay starting CP bias (+1 CP flipped to player faction)
        if setup.cp_bias > 0 && self.world.command_posts.len() > 2 {
            let cap_val = if pf == Faction::Vanguard { 1.0 } else { -1.0 };
            let mut remaining = setup.cp_bias as usize;
            // First flip Neutral CPs
            for cp in &mut self.world.command_posts {
                if remaining == 0 {
                    break;
                }
                if cp.owner == Faction::Neutral {
                    cp.owner = pf;
                    cp.capture_progress = cap_val;
                    remaining -= 1;
                }
            }
            // If no Neutral CPs remain, flip one non-last enemy CP
            if remaining > 0 {
                let enemy_cnt = self
                    .world
                    .command_posts
                    .iter()
                    .filter(|c| c.owner == ef)
                    .count();
                if enemy_cnt > 1 {
                    for cp in &mut self.world.command_posts {
                        if cp.owner == ef {
                            cp.owner = pf;
                            cp.capture_progress = cap_val;
                            break;
                        }
                    }
                }
            }
        }

        // 5. Progress-normalized AI bonus-class slots & PrimaryB weapon mix escalation
        self.ai
            .set_campaign_enemy_bonus_slots(ef, setup.ai_bonus_slots);
        if setup.ai_bonus_slots > 0 {
            let enemy_elite = crate::sim::shields::class_for_slot(ef, 5);
            let mut promoted = 0usize;
            for t in self.world.troopers.iter_mut().skip(1) {
                if promoted >= setup.ai_bonus_slots {
                    break;
                }
                if t.faction == ef && t.cruiser_home.is_none() {
                    let bonus_cls = if promoted.is_multiple_of(2) {
                        InfantryClass::Jet
                    } else {
                        enemy_elite
                    };
                    t.apply_class(bonus_cls);
                    promoted += 1;
                }
            }
        }
        if setup.ai_tier > 0 {
            let alt_pct = match setup.ai_tier {
                1 => 25usize,
                2 => 45,
                _ => 65,
            };
            let mut seen = 0usize;
            for t in self.world.troopers.iter_mut().skip(1) {
                if t.faction == ef {
                    if (seen * 37 + 11) % 100 < alt_pct {
                        t.weapon_variant = WeaponVariant::PrimaryB;
                    }
                    seen += 1;
                }
            }
        }

        // 6. Enemy flagship scars (`cruiser_ops` spawn-patch contract)
        if let Some(ship) = self.world.capital_ships.get_mut(e_fi) {
            apply_campaign_flagship_state(ship, setup.enemy_flagship);
        }

        self.hovered_menu_btn = None;
        self.apply_resume_fire_guard(0.15);
        true
    }

    /// Configures a friendly world in `LAND / PATROL` mode (PRD 070):
    /// all CPs friendly, zero enemy tickets, zero active enemy troopers/tanks/fighters/cruiser,
    /// friendly garrison troopers + friendly flagship in orbit, and `>= 2` parked boardable
    /// friendly starfighters guaranteed!
    #[inline(never)]
    fn configure_friendly_patrol_world(
        &mut self,
        pf: Faction,
        ef: Faction,
        enemy_cruiser_idx: usize,
        friendly_tickets: i32,
    ) {
        let cap_val = if pf == Faction::Vanguard { 1.0 } else { -1.0 };
        for cp in &mut self.world.command_posts {
            cp.owner = pf;
            cp.capture_progress = cap_val;
            cp.contested = false;
        }
        if pf == Faction::Dominion {
            self.dominion_tickets = friendly_tickets;
            self.vanguard_tickets = 0;
        } else {
            self.vanguard_tickets = friendly_tickets;
            self.dominion_tickets = 0;
        }
        self.starting_tickets = friendly_tickets.max(1);

        // Keep player (index 0) + friendly garrison troopers; remove all enemy troopers & marines
        self.world
            .troopers
            .retain(|t| t.is_player || t.faction == pf);

        // Remove enemy AI hover tanks; convert any parked tanks at CPs to friendly garrison armor
        self.world
            .hover_tanks
            .retain(|k| k.faction == pf || k.pilot == PilotKind::Parked);
        for k in &mut self.world.hover_tanks {
            k.faction = pf;
            k.chassis_faction = pf;
            k.alive = true;
            k.health = k.max_health;
            k.shield = k.max_shield;
        }

        // Remove enemy AI starfighters & enemy cruiser's hangar ship; convert all ground/indoor parked ships to friendly
        self.world.starfighters.retain(|s| {
            if s.home_cruiser == Some(enemy_cruiser_idx) {
                return false;
            }
            !(s.pilot == PilotKind::Ai && s.faction == ef)
        });
        for s in &mut self.world.starfighters {
            if s.pilot == PilotKind::Parked {
                s.alive = true;
                s.faction = pf;
                s.chassis_faction = pf;
                crate::sim::vehicle_specs::refresh_parked_ship_stats(s);
            }
        }

        // Guarantee at least 2 parked, alive, boardable friendly starfighters on the planet!
        let mut parked_friendly = self
            .world
            .starfighters
            .iter()
            .filter(|s| s.alive && s.pilot == PilotKind::Parked && s.faction == pf)
            .count();
        let anchor = self.world.player().position;
        while parked_friendly < 2 {
            let offset_x = if parked_friendly == 0 { 16.0 } else { -16.0 };
            let px = anchor.x + offset_x;
            let pz = anchor.z + 18.0;
            let py = self.world.ground_support_y(px, pz) + 2.4;
            let id = self.world.next_entity_id;
            self.world.next_entity_id += 1;
            let fclass = crate::sim::vehicle_specs::pad_fighter_class(pf, parked_friendly);
            let ship = Starfighter::new_parked_classed(
                id,
                pf,
                fclass,
                Vec3::new(px, py, pz),
                Quat::from_rotation_y(self.world.player().yaw),
                None,
                None,
            );
            self.world.starfighters.push(ship);
            parked_friendly += 1;
        }

        // Disable & park the enemy Capital Cruiser high out of airspace (`y = 20,000 m`) so
        // `flagship_index(pf)` stays valid while zero enemy hulls/turrets/broadsides exist!
        if let Some(eship) = self.world.capital_ships.get_mut(enemy_cruiser_idx) {
            eship.position = Vec3::new(0.0, 20_000.0, 0.0);
            eship.hull = 0.0;
            eship.shield = 0.0;
            eship.destroyed_notified = true;
            eship.prev_sub_alive_mask = 0;
            for sub in &mut eship.subsystems {
                sub.health = 0.0;
                sub.destroyed = true;
            }
        }
    }

    /// Cleanly returns to the 3D Sector Flight Hub from a Friendly World Patrol with zero penalty
    /// (preserves `turn`, `credits`, territory, and flagships untouched, PRD 070).
    #[inline(never)]
    fn enter_hub_after_patrol(&mut self, from_node: u8, notice: &'static str) {
        self.campaign.active_battle = None;
        self.campaign_patrol = false;
        self.orbital_escape_charge = 0.0;
        self.hovered_menu_btn = None;
        self.map_expanded = false;
        self.campaign.player_node = from_node;
        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = false;
        self.campaign_ui.selected_node = self.pick_default_campaign_node();
        self.campaign_ui.selected_site =
            self.pick_default_site_for_node(self.campaign_ui.selected_node);
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui
            .hub
            .spawn_breakout_from_planet(&self.campaign, from_node);
        self.campaign_ui.notice = notice;
        self.campaign_ui.notice_timer = 2.6;
        self.game_phase = GamePhase::Campaign;
    }

    /// Pause-menu action during Friendly World Patrol (`RETURN TO ORBIT`):
    /// zero penalty, returns straight back to the 3D Sector Flight Hub outside the planet.
    #[inline(never)]
    pub fn return_from_campaign_patrol_to_orbit(&mut self) {
        let from_node = self
            .campaign
            .active_battle
            .map(|(p, _)| p)
            .unwrap_or(self.campaign.player_node);
        self.campaign.warp.reset();
        self.enter_hub_after_patrol(from_node, "RETURNED TO ORBIT // SECTOR HUB READY");
    }

    #[inline(never)]
    fn capture_flagship_status(&self, faction: Faction) -> (FlagshipStatus, bool) {
        let fi = crate::world::flagship_index(faction);
        let Some(ship) = self.world.capital_ships.get(fi) else {
            let prev = if faction == self.campaign.player_faction {
                self.campaign.player_flagship
            } else {
                self.campaign.enemy_flagship
            };
            return (prev, false);
        };
        let hull_frac = (ship.hull / ship.max_hull.max(1.0)).clamp(0.0, 1.0);
        let mut offline_sub_mask = 0u8;
        for (i, sub) in ship.subsystems.iter().enumerate().take(4) {
            if sub.destroyed || sub.health <= 0.0 {
                offline_sub_mask |= 1u8 << i;
            }
        }
        let crippled = ship.hull <= 0.0 || ship.destroyed_notified;
        (
            FlagshipStatus {
                hull_frac,
                offline_sub_mask,
            },
            crippled,
        )
    }

    /// Resolves the active campaign battle once (Victory, Defeat, or Tactical Retreat), saving
    /// weapon variants, computing payouts/territory/AI raids, and marking `campaign.dirty = true`.
    #[inline(never)]
    pub fn finish_campaign_battle(
        &mut self,
        player_won: bool,
        retreated: bool,
    ) -> Option<PostBattleReport> {
        if !self.campaign.active {
            return None;
        }
        let (planet_idx, site_idx) = self.campaign.active_battle?;
        self.campaign.weapon_variants = self.selected_weapon_variant;
        let (player_flagship_end, player_flagship_crippled) =
            self.capture_flagship_status(self.campaign.player_faction);
        let (enemy_flagship_end, enemy_flagship_crippled) =
            self.capture_flagship_status(self.campaign.player_faction.enemy());

        let outcome = BattleOutcome {
            planet_idx,
            site_idx,
            player_won,
            retreated,
            player_score: self.player_score,
            player_flagship_end,
            enemy_flagship_end,
            enemy_flagship_crippled,
            player_flagship_crippled,
        };
        let report = resolve_battle_outcome(&mut self.campaign, outcome);
        if self.campaign.end_state != CampaignEndState::Ongoing {
            // Finished campaign cannot be resumed via CONTINUE
            self.saved_campaign = None;
        } else {
            self.mirror_campaign_save_snapshot();
        }
        Some(report)
    }

    /// Mid-battle Campaign Pause action: resolves as tactical retreat with salvage `CR`,
    /// transitions to `GamePhase::Defeat` if retreat triggers `CampaignEndState::Defeat`,
    /// otherwise auto-saves and returns directly to the 3D Sector Flight Hub.
    #[inline(never)]
    pub fn retreat_campaign_battle_to_orbit(&mut self) {
        self.campaign_patrol = false;
        self.orbital_escape_charge = 0.0;
        let _ = self.finish_campaign_battle(false, true);
        self.hovered_menu_btn = None;
        self.map_expanded = false;
        if self.campaign.end_state == CampaignEndState::Defeat {
            self.saved_campaign = None;
            self.game_phase = GamePhase::Defeat;
            return;
        }
        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = false;
        self.campaign_ui.selected_node = self.campaign.player_node;
        self.campaign_ui.selected_site = 0;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui
            .hub
            .spawn_at_planet(&self.campaign, self.campaign.player_node);
        self.campaign_ui.notice = "TACTICAL RETREAT // SALVAGE RECOVERED";
        self.campaign_ui.notice_timer = 2.6;
        self.game_phase = GamePhase::Campaign;
    }

    /// Returns from post-battle Debrief directly to the 3D Sector Flight Hub outside the planet
    /// you just fought over (or Campaign Entry when starting a fresh run after Victory / Defeat).
    #[inline(never)]
    pub(super) fn return_to_campaign_orbit_from_debrief(&mut self) {
        self.campaign.warp.reset();
        self.hovered_menu_btn = None;
        if self.campaign.end_state != CampaignEndState::Ongoing {
            // Campaign ended -> clear saved run and offer fresh galaxy on Campaign Entry
            self.campaign.active = false;
            self.saved_campaign = None;
            self.campaign_ui.draft_seed = next_campaign_seed(self.campaign.galaxy.seed);
            self.campaign_ui.entry_open = true;
            self.campaign_ui.map_open = false;
            self.campaign_ui.confirm_overwrite = false;
            self.game_phase = GamePhase::Campaign;
            return;
        }
        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = false;
        self.campaign_ui.selected_node = self.pick_default_campaign_node();
        self.campaign_ui.selected_site =
            self.pick_default_site_for_node(self.campaign_ui.selected_node);
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui
            .hub
            .spawn_at_planet(&self.campaign, self.campaign.player_node);
        self.campaign_ui.notice = if self.campaign.defense_node.is_some() {
            "DISTRESS RAID DETECTED ON FRONTIER"
        } else {
            "ORBIT ESTABLISHED // FREE-ROAM READY"
        };
        self.campaign_ui.notice_timer = 2.6;
        self.game_phase = GamePhase::Campaign;
    }

    /// Projects all active galaxy planets `(pos.x, pos.z)` into normalized `[0.08..0.92] x [0.12..0.88]`
    /// 2D sector-map coordinates fitting all 4 procedural topologies cleanly.
    #[inline(never)]
    pub fn project_campaign_planet_positions(&self) -> [Vec2; MAX_PLANETS] {
        let mut out = [Vec2::new(0.5, 0.5); MAX_PLANETS];
        let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            return out;
        }
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for p in &self.campaign.galaxy.planets[..n] {
            min_x = min_x.min(p.pos.x);
            max_x = max_x.max(p.pos.x);
            min_z = min_z.min(p.pos.z);
            max_z = max_z.max(p.pos.z);
        }
        let span_x = (max_x - min_x).max(400.0);
        let span_z = (max_z - min_z).max(400.0);
        for (dst, p) in out
            .iter_mut()
            .zip(self.campaign.galaxy.planets.iter())
            .take(n)
        {
            let nx = (p.pos.x - min_x) / span_x;
            let nz = (p.pos.z - min_z) / span_z;
            *dst = Vec2::new(
                clamp(0.08 + nx * 0.84, 0.08, 0.92),
                clamp(0.12 + nz * 0.76, 0.12, 0.88),
            );
        }
        out
    }

    #[inline(never)]
    pub(super) fn step_campaign_menu(
        &mut self,
        dt: f32,
        input: &InputState,
        esc_key: bool,
        sounds: &mut Vec<AudioCue>,
    ) {
        self.campaign_ui.notice_timer = (self.campaign_ui.notice_timer - dt).max(0.0);
        if self.campaign_ui.notice_timer <= 0.0 {
            self.campaign_ui.notice = "";
        }

        if self.campaign_ui.entry_open || !self.campaign.active {
            self.step_campaign_entry(input, esc_key, sounds);
        } else if self.step_campaign_warp(dt, sounds) {
            // Warp-dive transition actively in progress
        } else if self.campaign_ui.map_open {
            self.step_campaign_sector_map(input, esc_key, sounds);
        } else {
            self.step_campaign_hub(dt, input, esc_key, sounds);
        }
    }

    #[inline(never)]
    fn step_campaign_hub(
        &mut self,
        dt: f32,
        input: &InputState,
        esc_key: bool,
        sounds: &mut Vec<AudioCue>,
    ) {
        use menu_layout::{CampaignHubHit as Hit, CampaignHubLayout};

        let gp = &input.gamepad;
        let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            self.campaign_ui.entry_open = true;
            return;
        }
        if !self.campaign_ui.hub.initialized {
            self.campaign_ui
                .hub
                .spawn_at_planet(&self.campaign, self.campaign.player_node);
        }
        let sel_idx = (self.campaign_ui.selected_node as usize).min(n - 1);
        self.campaign_ui.selected_node = sel_idx as u8;
        let site_count = self.campaign.galaxy.planets[sel_idx].site_count.max(1);
        if self.campaign_ui.selected_site >= site_count {
            self.campaign_ui.selected_site = 0;
        }

        // Toggle 2D Tactical Map & Repair/Upgrade Bay (`[M]` or Gamepad `[X]`)
        if input.just_pressed(Key::M) || gp.pressed(GamepadButton::X) {
            self.campaign_ui.map_open = true;
            self.campaign_ui.hovered_btn = None;
            self.campaign_ui.hovered_node = None;
            self.ui_feedback(sounds);
            return;
        }

        // `[ESC]` / Gamepad `[B]`: cancel autopilot if active, else Save & Return to Title
        if esc_key || gp.pressed(GamepadButton::B) {
            if self.campaign_ui.hub.autopilot_target.is_some() {
                self.campaign_ui.hub.autopilot_target = None;
                self.campaign_ui.notice = "AUTOPILOT DISENGAGED";
                self.campaign_ui.notice_timer = 1.6;
                self.ui_feedback(sounds);
            } else {
                self.save_campaign_and_return_to_title();
            }
            return;
        }

        let layout =
            CampaignHubLayout::from_screen(input.window_width as f32, input.window_height as f32);
        let mp_log = layout.to_logical(input.mouse_pos);

        // Determine active focus planet (approached planet takes priority for immediate Drop!)
        let focus_node = self
            .campaign_ui
            .hub
            .approached_node
            .unwrap_or(self.campaign_ui.selected_node);
        let focus_idx = (focus_node as usize).min(n - 1);
        let focus_p = &self.campaign.galaxy.planets[focus_idx];
        let focus_dist =
            (self.campaign_ui.hub.ship_pos.distance(focus_p.pos) - focus_p.radius_m).max(0.0);
        let focus_landable = self.campaign.is_planet_landable(focus_idx);
        let focus_near = focus_dist <= HUB_APPROACH_RANGE_M;
        let ap_active = self.campaign_ui.hub.autopilot_target.is_some();
        let show_drop_or_cruise = ap_active || focus_landable || !focus_near;
        let show_site_toggle =
            !ap_active && focus_landable && focus_near && focus_p.site_count >= 2;

        let hov_ctrl = layout.hit_test(mp_log, show_drop_or_cruise, show_site_toggle, ap_active);
        self.campaign_ui.hovered_btn = hov_ctrl.map(Hit::as_u8);

        let mut ui_consumed_click = false;
        if input.mouse_left_pressed
            && let Some(hit) = hov_ctrl
        {
            ui_consumed_click = true;
            match hit {
                Hit::SaveTitle => {
                    self.save_campaign_and_return_to_title();
                    return;
                }
                Hit::MapBtn => {
                    self.campaign_ui.map_open = true;
                    self.campaign_ui.hovered_btn = None;
                    self.ui_feedback(sounds);
                    return;
                }
                Hit::CancelAutopilot => {
                    self.campaign_ui.hub.autopilot_target = None;
                    self.campaign_ui.notice = "AUTOPILOT DISENGAGED";
                    self.campaign_ui.notice_timer = 1.6;
                    self.ui_feedback(sounds);
                }
                Hit::SiteToggle => {
                    self.campaign_ui.selected_node = focus_idx as u8;
                    let sc = focus_p.site_count.max(1);
                    self.campaign_ui.selected_site = (self.campaign_ui.selected_site + 1) % sc;
                    self.ui_feedback(sounds);
                }
                Hit::DropBtn => {
                    self.campaign_ui.selected_node = focus_idx as u8;
                    let site = if self.campaign_ui.selected_site < focus_p.site_count.max(1) {
                        self.campaign_ui.selected_site as usize
                    } else {
                        self.pick_default_site_for_node(focus_idx as u8) as usize
                    };
                    if focus_landable && focus_near {
                        let _ = self.begin_campaign_warp_drop(focus_idx, site, sounds);
                        return;
                    } else if !focus_near {
                        if self
                            .campaign_ui
                            .hub
                            .start_autopilot(&self.campaign, focus_idx as u8)
                        {
                            self.campaign_ui.notice = "AUTOPILOT CRUISE ENGAGED";
                            self.campaign_ui.notice_timer = 2.0;
                            self.push_rumble_haptic(HapticCue::AfterburnerPulse);
                            self.ui_feedback(sounds);
                        }
                    } else {
                        self.campaign_ui.notice = "WORLD LOCKED // ADVANCE FRONT";
                        self.campaign_ui.notice_timer = 1.8;
                    }
                }
            }
        }

        let outcome = self.campaign_ui.hub.step(
            dt,
            &self.campaign,
            input,
            self.campaign_ui.selected_node,
            ui_consumed_click,
            layout.vw,
            layout.vh,
            layout.scale,
        );

        // Hover planet pin feedback for desktop cursor
        self.campaign_ui.hovered_node = if hov_ctrl.is_none() {
            self.campaign_ui.hub.hit_test_pin(
                &self.campaign,
                mp_log,
                layout.vw,
                layout.vh,
                input.using_touch,
            )
        } else {
            None
        };

        // Keep selected_node synced to approached planet when player flies right into a new world's orbit
        if let Some(app) = self.campaign_ui.hub.approached_node
            && self.campaign_ui.hub.autopilot_target.is_none()
            && self.campaign_ui.selected_node != app
            && self.campaign_ui.hub.approach_dist_m < 320.0
        {
            self.campaign_ui.selected_node = app;
            self.campaign_ui.selected_site = self.pick_default_site_for_node(app);
        }

        match outcome {
            HubStepOutcome::None => {}
            HubStepOutcome::StartedAutopilot(p_idx) => {
                self.campaign_ui.selected_node = p_idx;
                self.campaign_ui.selected_site = self.pick_default_site_for_node(p_idx);
                self.campaign_ui.notice = "SLIPSTREAM AUTOPILOT ENGAGED";
                self.campaign_ui.notice_timer = 2.4;
                self.push_rumble_haptic(HapticCue::AfterburnerPulse);
                AudioCue::push_ui_pitched(sounds, SoundEvent::ShipBoard, 1.15);
            }
            HubStepOutcome::SelectedPlanet(p_idx) => {
                self.campaign_ui.selected_node = p_idx;
                self.campaign_ui.selected_site = self.pick_default_site_for_node(p_idx);
                self.campaign_ui.notice = if self.campaign.is_planet_drop_ready(p_idx as usize) {
                    "ORBITAL DROP RING READY"
                } else if self.campaign.is_planet_patrol_ready(p_idx as usize) {
                    "FRIENDLY PORT // LANDING READY"
                } else {
                    "WORLD INSPECTED"
                };
                self.campaign_ui.notice_timer = 2.2;
                self.ui_feedback(sounds);
            }
            HubStepOutcome::RequestDrop(p_idx) => {
                self.campaign_ui.selected_node = p_idx;
                let site = if self.campaign_ui.selected_site
                    < self.campaign.galaxy.planets[p_idx as usize]
                        .site_count
                        .max(1)
                {
                    self.campaign_ui.selected_site as usize
                } else {
                    self.pick_default_site_for_node(p_idx) as usize
                };
                if !self.begin_campaign_warp_drop(p_idx as usize, site, sounds) {
                    self.campaign_ui.notice = "WORLD NOT DROP-READY";
                    self.campaign_ui.notice_timer = 1.8;
                }
            }
            HubStepOutcome::CancelledAutopilot => {
                self.campaign_ui.notice = "MANUAL FLIGHT ENGAGED";
                self.campaign_ui.notice_timer = 1.6;
            }
        }
    }

    #[inline(never)]
    fn step_campaign_entry(
        &mut self,
        input: &InputState,
        esc_key: bool,
        sounds: &mut Vec<AudioCue>,
    ) {
        use menu_layout::{CampaignEntryButton as Btn, CampaignEntryLayout};

        let gp = &input.gamepad;
        let has_save = self.has_saved_campaign();
        let layout =
            CampaignEntryLayout::from_screen(input.window_width as f32, input.window_height as f32);
        let hovered = layout.hit_test(layout.to_logical(input.mouse_pos), has_save);
        self.campaign_ui.hovered_btn = hovered.map(|b| b as u8);
        self.campaign_ui.hovered_node = None;
        let clicked = |b: Btn| input.mouse_left_pressed && hovered == Some(b);

        if esc_key || gp.pressed(GamepadButton::B) || clicked(Btn::Back) {
            if self.campaign_ui.confirm_overwrite {
                self.campaign_ui.confirm_overwrite = false;
                self.ui_feedback(sounds);
            } else {
                self.campaign_ui.entry_open = false;
                self.game_phase = GamePhase::Title;
                self.hovered_menu_btn = None;
                self.ui_feedback(sounds);
            }
            return;
        }

        if has_save && (clicked(Btn::Continue) || input.just_pressed(Key::C)) {
            if self.continue_saved_campaign() {
                self.ui_feedback(sounds);
            }
            return;
        }

        if clicked(Btn::Size) || input.just_pressed(Key::S) || gp.pressed(GamepadButton::DpadLeft) {
            self.campaign_ui.draft_size = self.campaign_ui.draft_size.next();
            self.campaign_ui.confirm_overwrite = false;
            self.ui_feedback(sounds);
            return;
        }
        if clicked(Btn::Difficulty)
            || input.just_pressed(Key::D)
            || gp.pressed(GamepadButton::DpadRight)
        {
            self.campaign_ui.draft_diff = self.campaign_ui.draft_diff.next();
            self.campaign_ui.confirm_overwrite = false;
            self.ui_feedback(sounds);
            return;
        }
        if clicked(Btn::Faction) || input.just_pressed(Key::F) || gp.pressed(GamepadButton::Lb) {
            self.campaign_ui.draft_faction =
                crate::world::toggle_playable(self.campaign_ui.draft_faction);
            self.campaign_ui.confirm_overwrite = false;
            self.ui_feedback(sounds);
            return;
        }
        if clicked(Btn::Seed) || input.just_pressed(Key::N) || gp.pressed(GamepadButton::X) {
            self.campaign_ui.draft_seed = next_campaign_seed(self.campaign_ui.draft_seed);
            self.campaign_ui.confirm_overwrite = false;
            self.ui_feedback(sounds);
            return;
        }

        if clicked(Btn::Launch) || input.just_pressed(Key::Enter) || gp.pressed(GamepadButton::A) {
            if has_save && !self.campaign_ui.confirm_overwrite {
                // If pressing Enter/A when save exists and not clicking Launch, continue cleanly;
                // clicking Launch explicitly arms inline overwrite confirmation!
                if !clicked(Btn::Launch) {
                    if self.continue_saved_campaign() {
                        self.ui_feedback(sounds);
                    }
                    return;
                }
                self.campaign_ui.confirm_overwrite = true;
                self.ui_feedback(sounds);
                return;
            }
            let seed = self.campaign_ui.draft_seed;
            let size = self.campaign_ui.draft_size;
            let diff = self.campaign_ui.draft_diff;
            let fac = self.campaign_ui.draft_faction;
            self.start_new_campaign(seed, size, diff, fac);
            self.ui_feedback(sounds);
        }
    }

    #[inline(never)]
    fn step_campaign_sector_map(
        &mut self,
        input: &InputState,
        esc_key: bool,
        sounds: &mut Vec<AudioCue>,
    ) {
        use menu_layout::{CampaignMapHit as Hit, CampaignMapLayout};

        let gp = &input.gamepad;
        let n = (self.campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            self.campaign_ui.entry_open = true;
            return;
        }
        let sel_idx = (self.campaign_ui.selected_node as usize).min(n - 1);
        self.campaign_ui.selected_node = sel_idx as u8;
        let site_count = self.campaign.galaxy.planets[sel_idx].site_count.max(1);
        if self.campaign_ui.selected_site >= site_count {
            self.campaign_ui.selected_site = 0;
        }

        if input.just_pressed(Key::M) || gp.pressed(GamepadButton::X) {
            self.campaign_ui.map_open = !self.campaign_ui.map_open;
            self.ui_feedback(sounds);
            return;
        }

        let layout =
            CampaignMapLayout::from_screen(input.window_width as f32, input.window_height as f32);
        let mp_log = layout.to_logical(input.mouse_pos);
        let norm_pos = self.project_campaign_planet_positions();

        let hov_planet = if self.campaign_ui.map_open {
            layout.hit_test_planet(mp_log, &norm_pos[..n])
        } else {
            None
        };
        let hov_ctrl = layout.hit_test_controls(
            mp_log,
            self.campaign_ui.map_open,
            site_count,
            self.campaign_ui.bay_tab,
        );
        self.campaign_ui.hovered_node = hov_planet;
        self.campaign_ui.hovered_btn = hov_ctrl.map(Hit::as_u8);

        if esc_key || gp.pressed(GamepadButton::B) {
            self.campaign_ui.map_open = false;
            self.campaign_ui.hovered_btn = None;
            self.campaign_ui.hovered_node = None;
            self.ui_feedback(sounds);
            return;
        }

        if !self.campaign_ui.map_open {
            if input.mouse_left_pressed && hov_ctrl == Some(Hit::MapToggle) {
                self.campaign_ui.map_open = true;
                self.ui_feedback(sounds);
            }
            return;
        }

        // Keyboard / D-pad planet cycling
        if input.just_pressed(Key::Right) || gp.pressed(GamepadButton::DpadRight) {
            let next = ((sel_idx + 1) % n) as u8;
            self.campaign_ui.selected_node = next;
            self.campaign_ui.selected_site = self.pick_default_site_for_node(next);
            self.ui_feedback(sounds);
            return;
        }
        if input.just_pressed(Key::Left) || gp.pressed(GamepadButton::DpadLeft) {
            let prev = ((sel_idx + n - 1) % n) as u8;
            self.campaign_ui.selected_node = prev;
            self.campaign_ui.selected_site = self.pick_default_site_for_node(prev);
            self.ui_feedback(sounds);
            return;
        }

        // Keyboard / Gamepad bay tab switches
        if gp.pressed(GamepadButton::Lb) {
            self.campaign_ui.bay_tab = (self.campaign_ui.bay_tab + 2) % 3;
            self.ui_feedback(sounds);
            return;
        }
        if gp.pressed(GamepadButton::Rb) {
            self.campaign_ui.bay_tab = (self.campaign_ui.bay_tab + 1) % 3;
            self.ui_feedback(sounds);
            return;
        }

        // Launch battle shortcut (`Enter` / `E` / Gamepad `A`) via 1.3 s warp-dive transition
        if input.just_pressed(Key::Enter)
            || input.just_pressed(Key::E)
            || gp.pressed(GamepadButton::A)
        {
            let target_node = self.campaign_ui.selected_node as usize;
            let target_site = self.campaign_ui.selected_site as usize;
            if !self.begin_campaign_warp_drop(target_node, target_site, sounds) {
                self.campaign_ui.notice = "TARGET LOCKED // SELECT DROP-READY WORLD";
                self.campaign_ui.notice_timer = 2.0;
            }
            return;
        }

        if !input.mouse_left_pressed {
            return;
        }

        if let Some(p_idx) = hov_planet {
            self.campaign_ui.selected_node = p_idx;
            self.campaign_ui.selected_site = self.pick_default_site_for_node(p_idx);
            self.ui_feedback(sounds);
            return;
        }

        let Some(hit) = hov_ctrl else {
            return;
        };

        const SUB_BITS: [u8; 4] = [SUB_SHIELD_GEN, SUB_BRIDGE, SUB_ENGINES, SUB_TURRETS];
        const ORDER_BITS: [u8; 3] = [
            FleetOrders::REINFORCEMENTS,
            FleetOrders::ORBITAL_BARRAGE,
            FleetOrders::COVERT_SABOTAGE,
        ];

        match hit {
            Hit::SaveTitle => {
                self.save_campaign_and_return_to_title();
            }
            Hit::MapToggle => {
                self.campaign_ui.map_open = !self.campaign_ui.map_open;
                self.campaign_ui.hovered_btn = None;
                self.ui_feedback(sounds);
            }
            Hit::Site(s) => {
                if s < site_count {
                    self.campaign_ui.selected_site = s;
                    self.ui_feedback(sounds);
                }
            }
            Hit::DropIn => {
                let target_node = self.campaign_ui.selected_node as usize;
                let target_site = self.campaign_ui.selected_site as usize;
                if !self.begin_campaign_warp_drop(target_node, target_site, sounds) {
                    self.campaign_ui.notice = "WORLD NOT DROP-READY";
                    self.campaign_ui.notice_timer = 2.0;
                }
            }
            Hit::BayTab(t) => {
                self.campaign_ui.bay_tab = t.min(2);
                self.ui_feedback(sounds);
            }
            Hit::RepairHull => {
                if buy_hull_repair(&mut self.campaign) {
                    self.mirror_campaign_save_snapshot();
                    self.campaign_ui.notice = "HULL REPAIRED +35%";
                    self.campaign_ui.notice_timer = 2.0;
                    self.ui_feedback(sounds);
                } else {
                    self.campaign_ui.notice = "HULL FULL OR INSUFFICIENT CR";
                    self.campaign_ui.notice_timer = 1.8;
                }
            }
            Hit::RepairSub(i) => {
                let bit = SUB_BITS[(i as usize).min(3)];
                if buy_subsystem_repair(&mut self.campaign, bit) {
                    self.mirror_campaign_save_snapshot();
                    self.campaign_ui.notice = "SUBSYSTEM REPAIRED";
                    self.campaign_ui.notice_timer = 2.0;
                    self.ui_feedback(sounds);
                } else {
                    self.campaign_ui.notice = "ONLINE OR INSUFFICIENT CR";
                    self.campaign_ui.notice_timer = 1.8;
                }
            }
            Hit::BuyJet => {
                if buy_jet_license(&mut self.campaign) {
                    self.mirror_campaign_save_snapshot();
                    self.campaign_ui.notice = "JET LICENSE UNLOCKED";
                    self.campaign_ui.notice_timer = 2.2;
                    self.ui_feedback(sounds);
                } else {
                    self.campaign_ui.notice = "OWNED OR INSUFFICIENT CR";
                    self.campaign_ui.notice_timer = 1.8;
                }
            }
            Hit::BuyElite => {
                if buy_elite_license(&mut self.campaign) {
                    self.mirror_campaign_save_snapshot();
                    self.campaign_ui.notice = "ELITE LICENSE UNLOCKED";
                    self.campaign_ui.notice_timer = 2.2;
                    self.ui_feedback(sounds);
                } else {
                    self.campaign_ui.notice = "OWNED OR INSUFFICIENT CR";
                    self.campaign_ui.notice_timer = 1.8;
                }
            }
            Hit::BuyMk2(slot) => {
                if buy_mk2_mastery(&mut self.campaign, slot as usize) {
                    self.mirror_campaign_save_snapshot();
                    self.campaign_ui.notice = "MK II MASTERY FLOOR UNLOCKED";
                    self.campaign_ui.notice_timer = 2.2;
                    self.ui_feedback(sounds);
                } else {
                    self.campaign_ui.notice = "OWNED OR INSUFFICIENT CR";
                    self.campaign_ui.notice_timer = 1.8;
                }
            }
            Hit::BuyOrder(idx) => {
                let bit = ORDER_BITS[(idx as usize).min(2)];
                if buy_fleet_order(&mut self.campaign, bit) {
                    self.mirror_campaign_save_snapshot();
                    self.campaign_ui.notice = "FLEET ORDER ARMED FOR NEXT DROP";
                    self.campaign_ui.notice_timer = 2.2;
                    self.ui_feedback(sounds);
                } else {
                    self.campaign_ui.notice = "ARMED OR INSUFFICIENT CR";
                    self.campaign_ui.notice_timer = 1.8;
                }
            }
        }
    }

    /// Builds a complete zero-heap-at-draw-time `CampaignHud` snapshot for HUD rendering.
    #[inline(never)]
    pub(super) fn build_campaign_hud(&self, view_proj: Option<&Mat4>) -> CampaignHud {
        let mut ch = CampaignHud {
            active: self.campaign.active,
            entry_open: self.campaign_ui.entry_open || !self.campaign.active,
            map_open: self.campaign_ui.map_open,
            confirm_overwrite: self.campaign_ui.confirm_overwrite,
            has_save: self.has_saved_campaign(),
            draft_size: self.campaign_ui.draft_size,
            draft_diff: self.campaign_ui.draft_diff,
            draft_faction: self.campaign_ui.draft_faction,
            draft_seed: self.campaign_ui.draft_seed,
            selected_node: self.campaign_ui.selected_node,
            selected_site: self.campaign_ui.selected_site,
            bay_tab: self.campaign_ui.bay_tab,
            hovered_node: self.campaign_ui.hovered_node,
            hovered_btn: self.campaign_ui.hovered_btn,
            notice: self.campaign_ui.notice,
            hub_speed: self.campaign_ui.hub.ship_speed,
            hub_boosting: self.campaign_ui.hub.boosting,
            hub_in_slipstream: self.campaign_ui.hub.in_slipstream,
            hub_approached_node: self.campaign_ui.hub.approached_node,
            hub_autopilot_target: self.campaign_ui.hub.autopilot_target,
            hub_autopilot_frac: self.campaign_ui.hub.autopilot_progress(),
            ..CampaignHud::default()
        };

        if let Some(save) = self.campaign_for_save() {
            ch.save_faction = save.player_faction;
            ch.save_size = save.galaxy.size_class;
            ch.save_diff = save.diff;
            ch.save_turn = save.turn;
            ch.save_credits = save.credits;
            ch.save_worlds_held = save.count_owned(save.player_owner()) as u8;
            ch.save_worlds_total = save.galaxy.planet_count;
        }

        if self.campaign.active {
            let c = &self.campaign;
            let n = (c.galaxy.planet_count as usize).min(MAX_PLANETS);
            let lane_n = (c.galaxy.lane_count as usize).min(MAX_LANES);
            ch.galaxy_seed = c.galaxy.seed;
            ch.topology = c.galaxy.topology;
            ch.size_class = c.galaxy.size_class;
            ch.diff = c.diff;
            ch.player_faction = c.player_faction;
            ch.turn = c.turn;
            ch.credits = c.credits;
            ch.player_worlds = c.count_owned(c.player_owner()) as u8;
            ch.planet_count = n as u8;
            ch.lane_count = lane_n as u8;
            ch.player_node = c.player_node;
            ch.enemy_node = c.enemy_node;
            ch.defense_node = c.defense_node;
            ch.ai_target_node = c.ai_target_node;
            ch.has_sensor_relay = c.player_has_perk(PlanetPerk::SensorRelay);
            ch.player_flagship = c.player_flagship;
            ch.enemy_flagship = c.enemy_flagship;
            ch.unlock_mask = c.unlock_mask;
            ch.mk2_mask = c.mk2_mask;
            ch.pending_orders = c.pending_orders;
            ch.end_state = c.end_state;
            ch.last_report = c.last_report;
            ch.lanes[..lane_n].copy_from_slice(&c.galaxy.lanes[..lane_n]);

            let norm_pos = self.project_campaign_planet_positions();
            let enemy_hw = c.enemy_homeworld();
            let hub = &self.campaign_ui.hub;
            let cam_eye = hub.cam_eye;
            let cam_fwd = (hub.cam_target - cam_eye).normalize_or_zero();
            let mut cam_right = cam_fwd.cross(hub.cam_up);
            if cam_right.length_squared() < 1e-6 {
                cam_right = cam_fwd.cross(Vec3::Y);
            }
            cam_right = cam_right.normalize_or_zero();

            for (i, &mp) in norm_pos.iter().enumerate().take(n) {
                let p = &c.galaxy.planets[i];
                let owner = c.owners[i];
                let is_def = c.defense_node == Some(i as u8);
                let mut sites = [CampaignSiteHud::default(); MAX_SITES_PER_PLANET];
                let sc = (p.site_count as usize).min(MAX_SITES_PER_PLANET);
                for (si, dst) in sites.iter_mut().enumerate().take(sc) {
                    let s = &p.sites[si];
                    *dst = CampaignSiteHud {
                        name_buf: s.name_buf,
                        name_len: s.name_len,
                        role: s.role,
                        map_size: s.map_size,
                        captured: owner == c.player_owner() || (c.site_masks[i] & (1u8 << si)) != 0,
                        momentum: !is_def && c.is_operational_momentum(i, si),
                    };
                }
                let anchor = p.pos + Vec3::Y * (p.radius_m * 0.28);
                let distance_m = (hub.ship_pos.distance(p.pos) - p.radius_m).max(0.0);
                let (screen_pos, offscreen_angle) = if let Some(vp) = view_proj {
                    if let Some(sp) = world_to_screen(vp, anchor, 1.0, 1.0)
                        && (0.02..=0.98).contains(&sp.x)
                        && (0.04..=0.96).contains(&sp.y)
                    {
                        (Some(Vec2::new(sp.x, sp.y)), None)
                    } else {
                        let rel = anchor - cam_eye;
                        let rx = rel.dot(cam_right);
                        let rz = rel.dot(cam_fwd).min(-1e-4);
                        (None, Some(rx.atan2(rz)))
                    }
                } else {
                    (hub.pin_screen[i], hub.pin_offscreen_angle[i])
                };
                ch.planets[i] = CampaignPlanetHud {
                    id: p.id,
                    map_pos: mp,
                    screen_pos,
                    distance_m,
                    offscreen_angle,
                    name_buf: p.name_buf,
                    name_len: p.name_len,
                    owner,
                    tier: p.tier,
                    biome: p.biome,
                    mood: p.mood,
                    perk: p.perk,
                    site_count: p.site_count,
                    sites,
                    dispatch: p.dispatch_label(owner, is_def, c.player_faction),
                    drop_ready: c.is_planet_drop_ready(i),
                    patrol_ready: c.is_planet_patrol_ready(i),
                    fortified: (c.fortified_mask & (1u32 << i)) != 0,
                    is_enemy_homeworld: i as u8 == enemy_hw,
                };
            }
        }
        ch
    }
}
