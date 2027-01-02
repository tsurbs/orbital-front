//! Galactic Campaign simulation state machine, battle launch/debrief bridge,
//! 2D tactical sector map projection, bay purchases, and persistence helpers (PRD 069).

use crate::campaign::{
    BattleOutcome, CampaignDiff, CampaignEndState, CampaignState, FlagshipStatus, FleetOrders,
    MAX_LANES, MAX_PLANETS, MAX_SITES_PER_PLANET, PlanetPerk, PostBattleReport, SUB_BRIDGE,
    SUB_ENGINES, SUB_SHIELD_GEN, SUB_TURRETS, SectorSize, apply_campaign_flagship_state,
    build_battle_setup, buy_elite_license, buy_fleet_order, buy_hull_repair, buy_jet_license,
    buy_mk2_mastery, buy_subsystem_repair, initial_class_mastery_from_mk2, resolve_battle_outcome,
};
use crate::math::{Vec2, clamp};
use crate::platform::HapticCue;
use crate::platform::gamepad::GamepadButton;
use crate::types::{
    AudioCue, CampaignHud, CampaignPlanetHud, CampaignSiteHud, Faction, GamePhase, InputState, Key,
    SoundEvent, WeaponVariant, menu_layout,
};

use super::Simulation;

/// Transient UI & selection state for `GamePhase::Campaign` (hoisted across `rebuild_map`).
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
}

impl Default for CampaignUiState {
    fn default() -> Self {
        Self {
            entry_open: true,
            map_open: true,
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
    /// Returns `true` when an active run or loaded saved campaign exists (Title shows `CONTINUE`).
    #[inline]
    pub fn has_saved_campaign(&self) -> bool {
        self.campaign.active || self.saved_campaign.is_some()
    }

    /// Returns the canonical `CampaignState` to serialize for platform persistence.
    #[inline]
    pub fn campaign_for_save(&self) -> Option<&CampaignState> {
        if self.campaign.active {
            Some(&self.campaign)
        } else {
            self.saved_campaign.as_ref()
        }
    }

    /// Stores a loaded/imported campaign save into the lightweight Title preview slot without
    /// entering `GamePhase::Campaign` (so standalone skirmish remains unaffected until `CONTINUE`).
    #[inline(never)]
    pub fn load_saved_campaign(&mut self, mut state: CampaignState) {
        state.persist_enabled = self.campaign.persist_enabled;
        state.dirty = false;
        self.saved_campaign = Some(state);
    }

    #[inline(never)]
    fn mirror_campaign_save_snapshot(&mut self) {
        if self.campaign.active {
            let mut snap = self.campaign.clone();
            snap.dirty = false;
            self.saved_campaign = Some(snap);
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
        self.game_phase = GamePhase::Campaign;
        self.hovered_menu_btn = None;
        self.campaign_ui.entry_open = true;
        self.campaign_ui.map_open = true;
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

    /// Starts a fresh Galactic Campaign run and opens the 2D Tactical Sector Map.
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
        self.mirror_campaign_save_snapshot();

        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = true;
        self.campaign_ui.confirm_overwrite = false;
        self.campaign_ui.bay_tab = 0;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui.selected_node = self.pick_default_campaign_node();
        self.campaign_ui.selected_site =
            self.pick_default_site_for_node(self.campaign_ui.selected_node);
        self.campaign_ui.notice = "GALAXY GENERATED // SELECT TARGET";
        self.campaign_ui.notice_timer = 2.6;
        self.game_phase = GamePhase::Campaign;
    }

    /// Resumes an active or loaded saved campaign run and opens the 2D Tactical Sector Map.
    #[inline(never)]
    pub fn continue_saved_campaign(&mut self) -> bool {
        if !self.campaign.active {
            let Some(saved) = self.saved_campaign.clone() else {
                return false;
            };
            let persist = self.campaign.persist_enabled;
            self.campaign = saved;
            self.campaign.active = true;
            self.campaign.persist_enabled = persist;
            self.campaign.dirty = false;
        }
        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = true;
        self.campaign_ui.confirm_overwrite = false;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui.selected_node = self.pick_default_campaign_node();
        self.campaign_ui.selected_site =
            self.pick_default_site_for_node(self.campaign_ui.selected_node);
        self.campaign_ui.notice = "CAMPAIGN RESUMED";
        self.campaign_ui.notice_timer = 2.0;
        self.game_phase = GamePhase::Campaign;
        true
    }

    /// Saves the active campaign snapshot cleanly and returns to `GamePhase::Title` without
    /// erasing campaign progress or letting standalone skirmish overwrite campaign state.
    #[inline(never)]
    pub fn save_campaign_and_return_to_title(&mut self) {
        if self.campaign.active {
            self.campaign.active_battle = None;
            self.mirror_campaign_save_snapshot();
            self.campaign.active = false;
            self.campaign.dirty = true;
        }
        self.campaign_ui.entry_open = false;
        self.campaign_ui.confirm_overwrite = false;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.return_to_title();
    }

    /// Launches a Galactic Campaign battle on `(node_idx, site_idx)`, applying all territory,
    /// perk, ticket, unlock, MK II mastery, weapon variant, AI escalation, and flagship scar
    /// modifiers (including the exact `cruiser_ops` spawn-patch contract).
    #[inline(never)]
    pub fn launch_campaign_battle(&mut self, node_idx: usize, site_idx: usize) -> bool {
        if !self.campaign.active || !self.campaign.is_planet_drop_ready(node_idx) {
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

        // 1. Tickets (Munitions, Momentum, Defense, Reinforcements, Barrage, Difficulty)
        if self.campaign.player_faction == Faction::Dominion {
            self.dominion_tickets = setup.player_starting_tickets;
            self.vanguard_tickets = setup.enemy_starting_tickets;
        } else {
            self.vanguard_tickets = setup.player_starting_tickets;
            self.dominion_tickets = setup.enemy_starting_tickets;
        }
        self.starting_tickets = setup
            .player_starting_tickets
            .max(setup.enemy_starting_tickets);

        // 2. Sensor Relay starting CP bias (+1 CP flipped to player faction)
        if setup.cp_bias > 0 && self.world.command_posts.len() > 2 {
            let pf = self.campaign.player_faction;
            let ef = pf.enemy();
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

        // 3. Permanent unlocks, MK II mastery floors, and persisted weapon variants
        self.unlocked_jet = setup.unlocked_jet;
        self.unlocked_infiltrator = setup.unlocked_elite;
        self.class_mastery = initial_class_mastery_from_mk2(setup.mk2_mask);
        self.selected_weapon_variant = setup.weapon_variants;
        let active_slot = self.selected_class.slot_index();
        self.world.player_mut().weapon_variant = self.selected_weapon_variant[active_slot];

        // 4. Progress-normalized AI PrimaryB weapon mix escalation
        if setup.ai_tier > 0 {
            let ef = self.campaign.player_faction.enemy();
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

        // 5. Exact `cruiser_ops` spawn-patch contract on BOTH capital ships
        let p_fi = crate::world::flagship_index(self.campaign.player_faction);
        let e_fi = crate::world::flagship_index(self.campaign.player_faction.enemy());
        if let Some(ship) = self.world.capital_ships.get_mut(p_fi) {
            apply_campaign_flagship_state(ship, setup.player_flagship);
        }
        if let Some(ship) = self.world.capital_ships.get_mut(e_fi) {
            apply_campaign_flagship_state(ship, setup.enemy_flagship);
        }

        self.hovered_menu_btn = None;
        self.apply_resume_fire_guard(0.15);
        true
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
        self.mirror_campaign_save_snapshot();
        Some(report)
    }

    /// Mid-battle Campaign Pause action: resolves as tactical retreat with salvage `CR`,
    /// auto-saves, and returns directly to the 2D Tactical Sector Map.
    #[inline(never)]
    pub fn retreat_campaign_battle_to_orbit(&mut self) {
        let _ = self.finish_campaign_battle(false, true);
        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = true;
        self.campaign_ui.selected_node = self.campaign.player_node;
        self.campaign_ui.selected_site = 0;
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui.notice = "TACTICAL RETREAT // SALVAGE RECOVERED";
        self.campaign_ui.notice_timer = 2.6;
        self.hovered_menu_btn = None;
        self.game_phase = GamePhase::Campaign;
    }

    /// Returns from post-battle Debrief directly to the 2D Tactical Sector Map (or Campaign Entry
    /// when starting a fresh run after Campaign Victory / Defeat).
    #[inline(never)]
    pub(super) fn return_to_campaign_orbit_from_debrief(&mut self) {
        self.hovered_menu_btn = None;
        if self.campaign.end_state != CampaignEndState::Ongoing {
            // Campaign ended -> offer fresh galaxy on Campaign Entry with a rerolled seed
            self.campaign.active = false;
            self.campaign_ui.draft_seed = next_campaign_seed(self.campaign.galaxy.seed);
            self.campaign_ui.entry_open = true;
            self.campaign_ui.map_open = true;
            self.campaign_ui.confirm_overwrite = false;
            self.game_phase = GamePhase::Campaign;
            return;
        }
        self.campaign_ui.entry_open = false;
        self.campaign_ui.map_open = true;
        self.campaign_ui.selected_node = self.pick_default_campaign_node();
        self.campaign_ui.selected_site =
            self.pick_default_site_for_node(self.campaign_ui.selected_node);
        self.campaign_ui.hovered_btn = None;
        self.campaign_ui.hovered_node = None;
        self.campaign_ui.notice = if self.campaign.defense_node.is_some() {
            "DISTRESS RAID DETECTED ON FRONTIER"
        } else {
            "ORBIT ESTABLISHED // SELECT NEXT TARGET"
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
        } else {
            self.step_campaign_sector_map(input, esc_key, sounds);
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
            self.save_campaign_and_return_to_title();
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

        // Launch battle shortcut (`Enter` / `E` / Gamepad `A`)
        if input.just_pressed(Key::Enter)
            || input.just_pressed(Key::E)
            || gp.pressed(GamepadButton::A)
        {
            let target_node = self.campaign_ui.selected_node as usize;
            let target_site = self.campaign_ui.selected_site as usize;
            if self.launch_campaign_battle(target_node, target_site) {
                AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.15);
                self.push_rumble_haptic(HapticCue::AfterburnerPulse);
            } else {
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
                self.campaign_ui.map_open = true;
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
                if self.launch_campaign_battle(target_node, target_site) {
                    AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.15);
                    self.push_rumble_haptic(HapticCue::AfterburnerPulse);
                } else {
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
    pub(super) fn build_campaign_hud(&self) -> CampaignHud {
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
                ch.planets[i] = CampaignPlanetHud {
                    id: p.id,
                    map_pos: mp,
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
                    fortified: (c.fortified_mask & (1u32 << i)) != 0,
                    is_enemy_homeworld: i as u8 == enemy_hw,
                };
            }
        }
        ch
    }
}
