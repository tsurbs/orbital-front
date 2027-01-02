use crate::math::{Vec2, clamp};

/// Computes `(logical_vw, logical_vh, ui_scale)` matching `HudBuilder`'s 720p logical scaling.
#[inline(never)]
pub(crate) fn screen_metrics(width_px: f32, height_px: f32) -> (f32, f32, f32) {
    let w = if width_px > 64.0 { width_px } else { 1280.0 };
    let h = if height_px > 64.0 { height_px } else { 720.0 };
    let s = clamp(h / 720.0, 0.75, 2.5);
    (w / s, h / s, s)
}

#[inline]
pub(crate) fn to_logical_px(mouse_px: Vec2, scale: f32) -> Vec2 {
    mouse_px / scale.max(0.01)
}

#[inline]
fn hit_test_slice<T: Copy>(mp: Vec2, rects: &[respawn_layout::UiRect], values: &[T]) -> Option<T> {
    rects
        .iter()
        .zip(values.iter())
        .find(|(r, _)| r.contains(mp))
        .map(|(_, &v)| v)
}

#[inline]
fn hit_test_index(mp: Vec2, rects: &[respawn_layout::UiRect]) -> Option<usize> {
    rects.iter().position(|r| r.contains(mp))
}

#[inline]
fn grid_2x3_rects(
    x: f32,
    y: f32,
    col_w: f32,
    row_h: f32,
    gap_x: f32,
    gap_y: f32,
) -> [respawn_layout::UiRect; 6] {
    core::array::from_fn(|i| {
        respawn_layout::UiRect::new(
            x + ((i % 2) as f32) * (col_w + gap_x),
            y + ((i / 2) as f32) * (row_h + gap_y),
            col_w,
            row_h,
        )
    })
}

macro_rules! impl_screen_layout {
    ($($ty:ident),+ $(,)?) => {
        $(
            impl $ty {
                #[inline(never)]
                pub fn from_screen(width_px: f32, height_px: f32) -> Self {
                    let (vw, vh, s) = screen_metrics(width_px, height_px);
                    Self::from_logical(vw, vh, s)
                }

                #[inline]
                pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
                    to_logical_px(mouse_px, self.scale)
                }
            }
        )+
    };
}

/// Shared pure-math logical layout and pixel-accurate hit-testing for `GamePhase::Respawn`.
pub mod respawn_layout {
    use super::{grid_2x3_rects, hit_test_index, screen_metrics, to_logical_px};
    use crate::math::Vec2;
    use crate::types::{ORBITAL_SPAWN_ID, WeaponVariant};

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct UiRect {
        pub x: f32,
        pub y: f32,
        pub w: f32,
        pub h: f32,
    }

    impl UiRect {
        #[inline]
        pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
            Self { x, y, w, h }
        }

        #[inline]
        pub fn contains(self, p: Vec2) -> bool {
            p.x >= self.x && p.x <= self.x + self.w && p.y >= self.y && p.y <= self.y + self.h
        }

        #[inline]
        pub fn center(self) -> Vec2 {
            Vec2::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
        }

        #[inline]
        pub fn center_px(self, scale: f32) -> Vec2 {
            self.center() * scale
        }

        #[inline]
        pub fn overlaps(self, other: Self) -> bool {
            self.x < other.x + other.w
                && self.x + self.w > other.x
                && self.y < other.y + other.h
                && self.y + self.h > other.y
        }
    }

    #[derive(Debug, Clone, Copy)]
    pub struct RespawnLayout {
        pub scale: f32,
        pub modal: UiRect,
        pub switch_side_btn: UiRect,
        pub killer_card: Option<UiRect>,
        pub map_panel: UiRect,
        pub map_canvas: UiRect,
        pub orbital_badge: UiRect,
        pub zone_info: UiRect,
        pub class_cards: [UiRect; 6],
        pub weapon_strip: UiRect,
        pub weapon_btn_a: UiRect,
        pub weapon_btn_b: UiRect,
        pub deploy_btn: UiRect,
    }

    impl RespawnLayout {
        /// Computes exact logical 720p coordinates matching `HudBuilder`'s scaling.
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            Self::from_logical_for(vw, vh, scale, false)
        }

        /// Computes exact logical 720p coordinates with optional top "ELIMINATED BY" banner card (PRD 049).
        #[inline(never)]
        pub fn from_logical_for(vw: f32, vh: f32, scale: f32, has_killer: bool) -> Self {
            let mw = 760.0;
            let (mh, col_off) = if has_killer {
                (534.0, 108.0)
            } else {
                (476.0, 50.0)
            };
            let mx = (vw - mw) * 0.5;
            let my = ((vh + 104.0 - mh) * 0.5).max(110.0);
            let col_y = my + col_off;
            let map_panel = UiRect::new(mx + 16.0, col_y, 420.0, 410.0);
            let map_canvas = UiRect::new(map_panel.x + 8.0, map_panel.y + 24.0, 404.0, 360.0);
            let (rx, rw, bw) = (mx + 450.0, 294.0, 144.0);
            let weapon_strip = UiRect::new(rx, col_y + 322.0, rw, 36.0);

            Self {
                scale,
                modal: UiRect::new(mx, my, mw, mh),
                switch_side_btn: UiRect::new(mx + mw - 228.0, my + 8.0, 210.0, 28.0),
                killer_card: has_killer.then_some(UiRect::new(
                    mx + 16.0,
                    my + 50.0,
                    mw - 32.0,
                    48.0,
                )),
                map_panel,
                map_canvas,
                orbital_badge: UiRect::new(
                    map_canvas.x + map_canvas.w - 150.0,
                    map_canvas.y + 6.0,
                    144.0,
                    34.0,
                ),
                zone_info: UiRect::new(rx, col_y, rw, 68.0),
                class_cards: grid_2x3_rects(rx, col_y + 88.0, 143.0, 72.0, 8.0, 6.0),
                weapon_strip,
                weapon_btn_a: UiRect::new(rx, weapon_strip.y + 14.0, bw, 22.0),
                weapon_btn_b: UiRect::new(rx + bw + 6.0, weapon_strip.y + 14.0, bw, 22.0),
                deploy_btn: UiRect::new(rx, col_y + 364.0, rw, 46.0),
            }
        }

        /// Builds the layout directly from drawable device-pixel dimensions.
        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            Self::from_screen_for(width_px, height_px, false)
        }

        /// Builds the layout from drawable device-pixel dimensions with optional killer banner card.
        #[inline(never)]
        pub fn from_screen_for(width_px: f32, height_px: f32, has_killer: bool) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical_for(vw, vh, s, has_killer)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            to_logical_px(mouse_px, self.scale)
        }

        /// Projects a normalized `[0..1] x [0..1]` map point into logical coordinates inside `map_canvas`.
        #[inline]
        pub fn map_point(&self, norm: Vec2) -> Vec2 {
            Vec2::new(
                self.map_canvas.x + norm.x * self.map_canvas.w,
                self.map_canvas.y + norm.y * self.map_canvas.h,
            )
        }

        /// Returns a CP node's center in device pixels.
        #[inline]
        pub fn cp_center_px(&self, norm: Vec2) -> Vec2 {
            self.map_point(norm) * self.scale
        }

        /// Returns the `VCS RESOLUTE` orbital badge center in device pixels.
        #[inline]
        pub fn orbital_center_px(&self) -> Vec2 {
            self.orbital_badge.center_px(self.scale)
        }

        /// Hit-tests `mp_logical` against the orbital hangar badge and all active CP map nodes (`3..=9`).
        #[inline(never)]
        pub fn hit_test_spawn(
            &self,
            mp_logical: Vec2,
            cp_map_pos: &[Vec2],
            orbital_available: bool,
        ) -> Option<usize> {
            if orbital_available && self.orbital_badge.contains(mp_logical) {
                return Some(ORBITAL_SPAWN_ID);
            }
            const HIT_R_SQ: f32 = 22.0 * 22.0;
            let mut best: Option<(usize, f32)> = None;
            for (i, &norm) in cp_map_pos.iter().enumerate() {
                let d2 = (self.map_point(norm) - mp_logical).length_squared();
                if d2 <= HIT_R_SQ && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((i, d2));
                }
            }
            best.map(|(i, _)| i)
        }

        /// Hit-tests `mp_logical` against the 6 infantry class cards (`2x3` grid).
        #[inline(never)]
        pub fn hit_test_class(&self, mp_logical: Vec2) -> Option<usize> {
            hit_test_index(mp_logical, &self.class_cards)
        }

        /// Hit-tests `mp_logical` against the 2-primary weapon selector strip buttons.
        #[inline]
        pub fn hit_test_weapon(&self, mp_logical: Vec2) -> Option<WeaponVariant> {
            if self.weapon_btn_a.contains(mp_logical) {
                Some(WeaponVariant::PrimaryA)
            } else if self.weapon_btn_b.contains(mp_logical) {
                Some(WeaponVariant::PrimaryB)
            } else {
                None
            }
        }

        /// Hit-tests `mp_logical` against the bottom `[DEPLOY]` button.
        #[inline]
        pub fn hit_test_deploy(&self, mp_logical: Vec2) -> bool {
            self.deploy_btn.contains(mp_logical)
        }

        /// Hit-tests `mp_logical` against the online header `[F] SWITCH SIDE` pill (PRD 053).
        #[inline]
        pub fn hit_test_switch_side(&self, mp_logical: Vec2) -> bool {
            self.switch_side_btn.contains(mp_logical)
        }
    }
}

/// Shared pure-math logical layout and pixel-accurate hit-testing for `GamePhase::Paused`
/// and `GamePhase::Victory | GamePhase::Defeat` action buttons (PRD 030).
pub mod menu_layout {
    pub use super::respawn_layout::UiRect;
    use super::{grid_2x3_rects, hit_test_index, hit_test_slice, screen_metrics, to_logical_px};
    use crate::math::Vec2;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PauseButton {
        Resume = 0,
        Controls = 1,
        Haptics = 2,
        Restart = 3,
        MainMenu = 4,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct PauseMenuLayout {
        pub scale: f32,
        pub card: UiRect,
        pub resume_btn: UiRect,
        pub controls_btn: UiRect,
        pub haptics_btn: UiRect,
        pub restart_btn: UiRect,
        pub main_menu_btn: UiRect,
    }

    impl PauseMenuLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let cx = vw * 0.5;
            let (cw, ch, bw) = (620.0, 370.0, 360.0);
            let py = ((vh - ch) * 0.5).max(108.0);
            let bx = cx - bw * 0.5;
            Self {
                scale,
                card: UiRect::new(cx - cw * 0.5, py, cw, ch),
                resume_btn: UiRect::new(bx, py + 76.0, bw, 42.0),
                controls_btn: UiRect::new(bx, py + 128.0, bw, 38.0),
                haptics_btn: UiRect::new(bx, py + 176.0, bw, 38.0),
                restart_btn: UiRect::new(bx, py + 224.0, bw, 38.0),
                main_menu_btn: UiRect::new(bx, py + 272.0, bw, 38.0),
            }
        }

        #[inline]
        pub fn button_rect(&self, btn: PauseButton) -> UiRect {
            [
                self.resume_btn,
                self.controls_btn,
                self.haptics_btn,
                self.restart_btn,
                self.main_menu_btn,
            ][btn as usize]
        }

        #[inline]
        pub fn button_center_px(&self, btn: PauseButton) -> Vec2 {
            self.button_rect(btn).center_px(self.scale)
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<PauseButton> {
            const BTNS: [PauseButton; 5] = [
                PauseButton::Resume,
                PauseButton::Controls,
                PauseButton::Haptics,
                PauseButton::Restart,
                PauseButton::MainMenu,
            ];
            let rects = [
                self.resume_btn,
                self.controls_btn,
                self.haptics_btn,
                self.restart_btn,
                self.main_menu_btn,
            ];
            hit_test_slice(mp_logical, &rects, &BTNS)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EndgameButton {
        Rematch = 0,
        MainMenu = 1,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct EndgameLayout {
        pub scale: f32,
        pub banner: UiRect,
        pub rematch_btn: UiRect,
        pub main_menu_btn: UiRect,
    }

    impl EndgameLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let (cx, bh, bw, gap) = (vw * 0.5, 240.0, 250.0, 24.0);
            let by = vh * 0.5 - bh * 0.5;
            let btn_y = by + 162.0;
            Self {
                scale,
                banner: UiRect::new(0.0, by, vw, bh),
                rematch_btn: UiRect::new(cx - bw - gap * 0.5, btn_y, bw, 44.0),
                main_menu_btn: UiRect::new(cx + gap * 0.5, btn_y, bw, 44.0),
            }
        }

        #[inline]
        pub fn button_rect(&self, btn: EndgameButton) -> UiRect {
            match btn {
                EndgameButton::Rematch => self.rematch_btn,
                EndgameButton::MainMenu => self.main_menu_btn,
            }
        }

        #[inline]
        pub fn button_center_px(&self, btn: EndgameButton) -> Vec2 {
            self.button_rect(btn).center_px(self.scale)
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<EndgameButton> {
            hit_test_slice(
                mp_logical,
                &[self.rematch_btn, self.main_menu_btn],
                &[EndgameButton::Rematch, EndgameButton::MainMenu],
            )
        }
    }

    /// Shared map configuration tile identifiers used by both Single-Player Title (`1x6` strip)
    /// and Multiplayer Intermission (`2x3` grid) (PRD 063).
    #[repr(u8)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MapConfigField {
        Mode = 0,
        Size = 1,
        Terrain = 2,
        Biome = 3,
        Weather = 4,
        Seed = 5,
    }

    impl MapConfigField {
        pub const COUNT: usize = 6;
        pub const ALL: [Self; Self::COUNT] = [
            Self::Mode,
            Self::Size,
            Self::Terrain,
            Self::Biome,
            Self::Weather,
            Self::Seed,
        ];

        #[inline]
        pub const fn index(self) -> usize {
            self as usize
        }

        #[inline]
        pub const fn from_offset(hovered: Option<u8>, base: u8) -> Option<Self> {
            match hovered {
                Some(v) if v >= base && (v - base) < (Self::COUNT as u8) => {
                    Some(Self::ALL[(v - base) as usize])
                }
                _ => None,
            }
        }
    }

    /// Shared 6-tile map configuration grid embedded by both `TitleLayout` and `IntermissionLayout` (PRD 063).
    #[derive(Debug, Clone, Copy)]
    pub struct MapConfigGrid {
        pub tiles: [UiRect; MapConfigField::COUNT],
    }

    impl MapConfigGrid {
        /// Builds a 2-column × 3-row tile grid (used by Multiplayer Intermission).
        #[inline(never)]
        pub fn grid_2x3(x: f32, y: f32, col_w: f32, row_h: f32, gap_x: f32, gap_y: f32) -> Self {
            Self {
                tiles: grid_2x3_rects(x, y, col_w, row_h, gap_x, gap_y),
            }
        }

        /// Builds a single-row 1×6 horizontal tile strip (used by Single-Player Title).
        #[inline(never)]
        pub fn strip_1x6(x: f32, y: f32, total_w: f32, row_h: f32, gap_x: f32) -> Self {
            let n = MapConfigField::COUNT as f32;
            let tile_w = (total_w - gap_x * (n - 1.0)) / n;
            Self {
                tiles: core::array::from_fn(|i| {
                    UiRect::new(x + (i as f32) * (tile_w + gap_x), y, tile_w, row_h)
                }),
            }
        }

        #[inline]
        pub const fn rect(self, field: MapConfigField) -> UiRect {
            self.tiles[field.index()]
        }

        #[inline(never)]
        pub fn hit_test(self, mp_logical: Vec2) -> Option<MapConfigField> {
            hit_test_index(mp_logical, &self.tiles).map(|i| MapConfigField::ALL[i])
        }

        #[inline]
        pub fn field_center_px(self, field: MapConfigField, scale: f32) -> Vec2 {
            self.rect(field).center_px(scale)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TitleButton {
        Online,
        Controls,
        SwitchSide,
        Campaign,
        MapField(MapConfigField),
        Deploy,
    }

    impl TitleButton {
        #[inline]
        pub const fn as_u8(self) -> u8 {
            match self {
                Self::Online => 0,
                Self::Controls => 1,
                Self::SwitchSide => 2,
                Self::Deploy => 3,
                Self::Campaign => 4,
                Self::MapField(field) => 10 + (field as u8),
            }
        }

        #[inline]
        pub const fn hovered_map_field(hovered_menu_btn: Option<u8>) -> Option<MapConfigField> {
            MapConfigField::from_offset(hovered_menu_btn, 10)
        }
    }

    /// Pure-math logical layout and pixel-accurate hit-testing for `GamePhase::Title` (PRD 063 & 069).
    #[derive(Debug, Clone, Copy)]
    pub struct TitleLayout {
        pub scale: f32,
        pub side_btn: UiRect,
        pub controls_btn: UiRect,
        pub online_btn: UiRect,
        pub campaign_btn: UiRect,
        pub map_grid: MapConfigGrid,
        pub deploy_btn: UiRect,
    }

    impl TitleLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let compact = vw < 1040.0;
            let (side_margin, gap_x) = if compact { (16.0, 8.0) } else { (20.0, 10.0) };
            let total_w = (vw - 2.0 * side_margin).min(1212.0);
            Self {
                scale,
                side_btn: UiRect::new(16.0, 14.0, 208.0, 44.0),
                controls_btn: UiRect::new(16.0, 94.0, 208.0, 36.0),
                online_btn: UiRect::new(vw - 224.0, 14.0, 208.0, 44.0),
                campaign_btn: UiRect::new(vw - 224.0, 94.0, 208.0, 36.0),
                map_grid: MapConfigGrid::strip_1x6(
                    (vw - total_w) * 0.5,
                    vh - 166.0,
                    total_w,
                    46.0,
                    gap_x,
                ),
                deploy_btn: UiRect::new((vw - 420.0) * 0.5, vh - 108.0, 420.0, 46.0),
            }
        }

        #[inline]
        pub const fn button_rect(&self, btn: TitleButton) -> UiRect {
            match btn {
                TitleButton::Online => self.online_btn,
                TitleButton::Controls => self.controls_btn,
                TitleButton::SwitchSide => self.side_btn,
                TitleButton::Campaign => self.campaign_btn,
                TitleButton::MapField(field) => self.map_grid.rect(field),
                TitleButton::Deploy => self.deploy_btn,
            }
        }

        #[inline]
        pub fn button_center_px(&self, btn: TitleButton) -> Vec2 {
            self.button_rect(btn).center_px(self.scale)
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<TitleButton> {
            if let Some(field) = self.map_grid.hit_test(mp_logical) {
                return Some(TitleButton::MapField(field));
            }
            const BTNS: [TitleButton; 5] = [
                TitleButton::Online,
                TitleButton::Controls,
                TitleButton::SwitchSide,
                TitleButton::Campaign,
                TitleButton::Deploy,
            ];
            let rects = [
                self.online_btn,
                self.controls_btn,
                self.side_btn,
                self.campaign_btn,
                self.deploy_btn,
            ];
            hit_test_slice(mp_logical, &rects, &BTNS)
        }
    }

    #[inline]
    pub fn title_online_rect(vw: f32) -> UiRect {
        TitleLayout::from_logical(vw, 720.0, 1.0).online_btn
    }

    #[inline(never)]
    pub fn hit_test_title_online(width_px: f32, height_px: f32, mouse_px: Vec2) -> bool {
        let layout = TitleLayout::from_screen(width_px, height_px);
        layout.online_btn.contains(layout.to_logical(mouse_px))
    }

    #[inline]
    pub fn title_controls_rect(vw: f32, vh: f32) -> UiRect {
        TitleLayout::from_logical(vw, vh, 1.0).controls_btn
    }

    #[inline(never)]
    pub fn hit_test_title_controls(width_px: f32, height_px: f32, mouse_px: Vec2) -> bool {
        let layout = TitleLayout::from_screen(width_px, height_px);
        layout.controls_btn.contains(layout.to_logical(mouse_px))
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ControlsHit {
        Tab(u8),
        Row(u8),
        SensMinus,
        SensPlus,
        DeadzoneMinus,
        DeadzonePlus,
        InvertYToggle,
        AimAssistMinus,
        AimAssistPlus,
        AimAssistCycle,
        ResetDefaults,
        Back,
    }

    impl ControlsHit {
        #[inline]
        pub const fn as_u8(self) -> u8 {
            match self {
                Self::Tab(i) => i,
                Self::Row(i) => 10 + i,
                Self::SensMinus => 20,
                Self::SensPlus => 21,
                Self::DeadzoneMinus => 22,
                Self::DeadzonePlus => 23,
                Self::InvertYToggle => 24,
                Self::AimAssistMinus => 25,
                Self::AimAssistPlus => 26,
                Self::AimAssistCycle => 27,
                Self::ResetDefaults => 30,
                Self::Back => 31,
            }
        }
    }

    /// Pure-math layout and hit-testing for the GPU Controls Remapping Overlay (PRD 055, PRD 060 & PRD 064).
    #[derive(Debug, Clone, Copy)]
    pub struct ControlsLayout {
        pub scale: f32,
        pub show_kbm_tab: bool,
        pub modal: UiRect,
        pub tabs: [UiRect; 3],
        pub action_rows: [UiRect; 10],
        pub tuning_cards: [UiRect; 4],
        pub sens_minus: UiRect,
        pub sens_plus: UiRect,
        pub deadzone_minus: UiRect,
        pub deadzone_plus: UiRect,
        pub invert_toggle: UiRect,
        pub aim_assist_minus: UiRect,
        pub aim_assist_value: UiRect,
        pub aim_assist_plus: UiRect,
        pub reset_btn: UiRect,
        pub back_btn: UiRect,
    }

    impl ControlsLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            Self::from_logical_for(vw, vh, scale, true)
        }

        #[inline(never)]
        pub fn from_logical_for(vw: f32, vh: f32, scale: f32, show_kbm_tab: bool) -> Self {
            let (mw, mh) = (760.0, 544.0);
            let (mx, my) = ((vw - mw) * 0.5, ((vh + 104.0 - mh) * 0.5).max(106.0));
            let (inner_x, inner_w, tab_gap, tab_y) = (mx + 22.0, mw - 44.0, 10.0, my + 62.0);
            let tabs = if show_kbm_tab {
                core::array::from_fn(|i| {
                    UiRect::new(inner_x + (i as f32) * (232.0 + tab_gap), tab_y, 232.0, 34.0)
                })
            } else {
                let tab_w = (inner_w - tab_gap) * 0.5;
                [
                    UiRect::new(inner_x, tab_y, tab_w, 34.0),
                    UiRect::new(0.0, 0.0, 0.0, 0.0),
                    UiRect::new(inner_x + tab_w + tab_gap, tab_y, tab_w, 34.0),
                ]
            };
            let action_rows = core::array::from_fn(|i| {
                UiRect::new(inner_x, my + 110.0 + (i as f32) * 36.0, inner_w, 32.0)
            });
            let tuning_cards = [
                UiRect::new(inner_x, my + 110.0, inner_w, 72.0),
                UiRect::new(inner_x, my + 190.0, inner_w, 72.0),
                UiRect::new(inner_x, my + 270.0, inner_w, 68.0),
                UiRect::new(inner_x, my + 346.0, inner_w, 76.0),
            ];
            let cr = inner_x + inner_w - 16.0;
            let stepper = |y: f32, w: f32| {
                (
                    UiRect::new(cr - 188.0, y, w, 36.0),
                    UiRect::new(cr - w, y, w, 36.0),
                )
            };
            let (sens_minus, sens_plus) = stepper(tuning_cards[0].y + 18.0, 44.0);
            let (deadzone_minus, deadzone_plus) = stepper(tuning_cards[1].y + 18.0, 44.0);
            let (aim_assist_minus, aim_assist_plus) = stepper(tuning_cards[3].y + 20.0, 40.0);
            let aim_assist_value = UiRect::new(
                aim_assist_minus.x + 46.0,
                tuning_cards[3].y + 20.0,
                aim_assist_plus.x - (aim_assist_minus.x + 52.0),
                36.0,
            );
            let footer_y = my + 490.0;
            Self {
                scale,
                show_kbm_tab,
                modal: UiRect::new(mx, my, mw, mh),
                tabs,
                action_rows,
                tuning_cards,
                sens_minus,
                sens_plus,
                deadzone_minus,
                deadzone_plus,
                invert_toggle: UiRect::new(cr - 188.0, tuning_cards[2].y + 16.0, 188.0, 36.0),
                aim_assist_minus,
                aim_assist_value,
                aim_assist_plus,
                reset_btn: UiRect::new(inner_x, footer_y, 196.0, 36.0),
                back_btn: UiRect::new(mx + mw - 170.0, footer_y, 148.0, 36.0),
            }
        }

        #[inline(never)]
        pub fn from_screen_for(width_px: f32, height_px: f32, show_kbm_tab: bool) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical_for(vw, vh, s, show_kbm_tab)
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2, tab: u8) -> Option<ControlsHit> {
            for (i, r) in self.tabs.iter().enumerate() {
                if (i != 1 || self.show_kbm_tab) && r.contains(mp_logical) {
                    return Some(ControlsHit::Tab(i as u8));
                }
            }
            if let Some(hit) = hit_test_slice(
                mp_logical,
                &[self.reset_btn, self.back_btn],
                &[ControlsHit::ResetDefaults, ControlsHit::Back],
            ) {
                return Some(hit);
            }
            if tab == 2 {
                const TUNING_HITS: [ControlsHit; 8] = [
                    ControlsHit::SensMinus,
                    ControlsHit::SensPlus,
                    ControlsHit::DeadzoneMinus,
                    ControlsHit::DeadzonePlus,
                    ControlsHit::InvertYToggle,
                    ControlsHit::AimAssistMinus,
                    ControlsHit::AimAssistPlus,
                    ControlsHit::AimAssistCycle,
                ];
                let rects = [
                    self.sens_minus,
                    self.sens_plus,
                    self.deadzone_minus,
                    self.deadzone_plus,
                    self.invert_toggle,
                    self.aim_assist_minus,
                    self.aim_assist_plus,
                    self.aim_assist_value,
                ];
                hit_test_slice(mp_logical, &rects, &TUNING_HITS)
            } else {
                hit_test_index(mp_logical, &self.action_rows).map(|i| ControlsHit::Row(i as u8))
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LobbyButton {
        QuickPlay = 0,
        HostRoom = 1,
        JoinCode = 2,
        CodeInput = 3,
        Faction = 4,
        Refresh = 5,
        Back = 6,
    }

    /// Pure-math layout and hit-testing for `GamePhase::Lobby` (PRD 048).
    #[derive(Debug, Clone, Copy)]
    pub struct LobbyLayout {
        pub scale: f32,
        pub modal: UiRect,
        pub faction_btn: UiRect,
        pub quick_play_btn: UiRect,
        pub host_room_btn: UiRect,
        pub code_input_rect: UiRect,
        pub join_code_btn: UiRect,
        pub back_btn: UiRect,
        pub browser_panel: UiRect,
        pub refresh_btn: UiRect,
        pub room_rows: [UiRect; 8],
    }

    impl LobbyLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let (mw, mh) = (840.0, 500.0);
            let (mx, my) = ((vw - mw) * 0.5, ((vh - mh) * 0.5).max(58.0));
            let (lx, lw, rx, rw) = (mx + 20.0, 276.0, mx + 312.0, 508.0);
            Self {
                scale,
                modal: UiRect::new(mx, my, mw, mh),
                faction_btn: UiRect::new(lx, my + 60.0, 250.0, 28.0),
                quick_play_btn: UiRect::new(lx, my + 104.0, lw, 46.0),
                host_room_btn: UiRect::new(lx, my + 162.0, lw, 46.0),
                code_input_rect: UiRect::new(lx, my + 244.0, 178.0, 38.0),
                join_code_btn: UiRect::new(lx + 186.0, my + 244.0, 90.0, 38.0),
                back_btn: UiRect::new(lx, my + 412.0, lw, 38.0),
                browser_panel: UiRect::new(rx, my + 104.0, rw, 346.0),
                refresh_btn: UiRect::new(rx + rw - 116.0, my + 110.0, 106.0, 24.0),
                room_rows: core::array::from_fn(|i| {
                    UiRect::new(rx + 10.0, my + 160.0 + (i as f32) * 34.0, rw - 20.0, 30.0)
                }),
            }
        }

        #[inline(never)]
        pub fn hit_test_button(&self, mp_logical: Vec2) -> Option<LobbyButton> {
            const BTNS: [LobbyButton; 7] = [
                LobbyButton::QuickPlay,
                LobbyButton::HostRoom,
                LobbyButton::JoinCode,
                LobbyButton::CodeInput,
                LobbyButton::Faction,
                LobbyButton::Refresh,
                LobbyButton::Back,
            ];
            let rects = [
                self.quick_play_btn,
                self.host_room_btn,
                self.join_code_btn,
                self.code_input_rect,
                self.faction_btn,
                self.refresh_btn,
                self.back_btn,
            ];
            hit_test_slice(mp_logical, &rects, &BTNS)
        }

        #[inline(never)]
        pub fn hit_test_room(&self, mp_logical: Vec2, count: usize) -> Option<usize> {
            hit_test_index(mp_logical, &self.room_rows[..count.min(8)])
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum OnlinePauseButton {
        Resume = 0,
        SwitchSide = 1,
        Controls = 2,
        Haptics = 3,
        LeaveMatch = 4,
    }

    /// Pure-math layout and hit-testing for `GamePhase::Paused` while online (PRD 048 & PRD 053).
    #[derive(Debug, Clone, Copy)]
    pub struct OnlinePauseLayout {
        pub scale: f32,
        pub card: UiRect,
        pub resume_btn: UiRect,
        pub switch_side_btn: UiRect,
        pub controls_btn: UiRect,
        pub haptics_btn: UiRect,
        pub leave_btn: UiRect,
        pub map_lock_note: UiRect,
        pub roster_panel: UiRect,
    }

    impl OnlinePauseLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let (cw, ch) = (840.0, 446.0);
            let (cx, py) = ((vw - cw) * 0.5, ((vh - ch) * 0.5).max(108.0));
            let (lx, lw) = (cx + 24.0, 280.0);
            Self {
                scale,
                card: UiRect::new(cx, py, cw, ch),
                resume_btn: UiRect::new(lx, py + 74.0, lw, 40.0),
                switch_side_btn: UiRect::new(lx, py + 122.0, lw, 40.0),
                controls_btn: UiRect::new(lx, py + 170.0, lw, 38.0),
                haptics_btn: UiRect::new(lx, py + 216.0, lw, 36.0),
                leave_btn: UiRect::new(lx, py + 260.0, lw, 40.0),
                map_lock_note: UiRect::new(lx, py + 310.0, lw, 68.0),
                roster_panel: UiRect::new(cx + 324.0, py + 74.0, 492.0, 304.0),
            }
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<OnlinePauseButton> {
            const BTNS: [OnlinePauseButton; 5] = [
                OnlinePauseButton::Resume,
                OnlinePauseButton::SwitchSide,
                OnlinePauseButton::Controls,
                OnlinePauseButton::Haptics,
                OnlinePauseButton::LeaveMatch,
            ];
            let rects = [
                self.resume_btn,
                self.switch_side_btn,
                self.controls_btn,
                self.haptics_btn,
                self.leave_btn,
            ];
            hit_test_slice(mp_logical, &rects, &BTNS)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IntermissionButton {
        Mode = 0,
        Size = 1,
        Terrain = 2,
        Biome = 3,
        Weather = 4,
        Seed = 5,
        SwitchSide = 6,
        Ready = 7,
        LeaveMatch = 8,
    }

    impl IntermissionButton {
        #[inline]
        pub const fn from_map_field(field: MapConfigField) -> Self {
            const MAP: [IntermissionButton; MapConfigField::COUNT] = [
                IntermissionButton::Mode,
                IntermissionButton::Size,
                IntermissionButton::Terrain,
                IntermissionButton::Biome,
                IntermissionButton::Weather,
                IntermissionButton::Seed,
            ];
            MAP[field.index()]
        }

        #[inline]
        pub const fn hovered_map_field(hovered_menu_btn: Option<u8>) -> Option<MapConfigField> {
            MapConfigField::from_offset(hovered_menu_btn, 0)
        }
    }

    /// Pure-math layout and hit-testing for Online Between-Rounds Intermission (PRD 053 & PRD 063).
    #[derive(Debug, Clone, Copy)]
    pub struct IntermissionLayout {
        pub scale: f32,
        pub modal: UiRect,
        pub summary_bar: UiRect,
        pub map_grid: MapConfigGrid,
        pub switch_side_btn: UiRect,
        pub ready_btn: UiRect,
        pub leave_btn: UiRect,
        pub roster_panel: UiRect,
        pub notice_bar: UiRect,
    }

    impl IntermissionLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let (mw, mh) = (920.0, 520.0);
            let (mx, my) = ((vw - mw) * 0.5, ((vh + 104.0 - mh) * 0.5).max(108.0));
            let lx = mx + 20.0;
            Self {
                scale,
                modal: UiRect::new(mx, my, mw, mh),
                summary_bar: UiRect::new(lx, my + 82.0, mw - 40.0, 30.0),
                map_grid: MapConfigGrid::grid_2x3(lx, my + 142.0, 238.0, 44.0, 10.0, 10.0),
                switch_side_btn: UiRect::new(lx, my + 312.0, 486.0, 46.0),
                ready_btn: UiRect::new(lx, my + 372.0, 310.0, 48.0),
                leave_btn: UiRect::new(lx + 322.0, my + 372.0, 164.0, 48.0),
                roster_panel: UiRect::new(mx + 524.0, my + 122.0, 376.0, 298.0),
                notice_bar: UiRect::new(lx, my + 434.0, mw - 40.0, 28.0),
            }
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<IntermissionButton> {
            if let Some(field) = self.map_grid.hit_test(mp_logical) {
                return Some(IntermissionButton::from_map_field(field));
            }
            const BTNS: [IntermissionButton; 3] = [
                IntermissionButton::SwitchSide,
                IntermissionButton::Ready,
                IntermissionButton::LeaveMatch,
            ];
            hit_test_slice(
                mp_logical,
                &[self.switch_side_btn, self.ready_btn, self.leave_btn],
                &BTNS,
            )
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CampaignEntryButton {
        Continue = 0,
        Size = 1,
        Difficulty = 2,
        Faction = 3,
        Seed = 4,
        Launch = 5,
        Back = 6,
    }

    /// Pure-math layout and hit-testing for the Campaign Entry modal (PRD 069).
    #[derive(Debug, Clone, Copy)]
    pub struct CampaignEntryLayout {
        pub scale: f32,
        pub modal: UiRect,
        pub save_card: UiRect,
        pub continue_btn: UiRect,
        pub config_tiles: [UiRect; 4],
        pub summary_bar: UiRect,
        pub confirm_bar: UiRect,
        pub launch_btn: UiRect,
        pub back_btn: UiRect,
    }

    impl CampaignEntryLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let (mw, mh) = (680.0, 528.0);
            let mx = (vw - mw) * 0.5;
            let my = ((vh - mh) * 0.5).max(24.0);
            let ix = mx + 24.0;
            let iw = mw - 48.0;
            let col_w = (iw - 12.0) * 0.5;
            Self {
                scale,
                modal: UiRect::new(mx, my, mw, mh),
                save_card: UiRect::new(ix, my + 70.0, iw, 86.0),
                continue_btn: UiRect::new(ix + iw - 208.0, my + 90.0, 194.0, 46.0),
                config_tiles: [
                    UiRect::new(ix, my + 188.0, col_w, 62.0),
                    UiRect::new(ix + col_w + 12.0, my + 188.0, col_w, 62.0),
                    UiRect::new(ix, my + 262.0, col_w, 62.0),
                    UiRect::new(ix + col_w + 12.0, my + 262.0, col_w, 62.0),
                ],
                summary_bar: UiRect::new(ix, my + 340.0, iw, 42.0),
                confirm_bar: UiRect::new(ix, my + 394.0, iw, 44.0),
                launch_btn: UiRect::new(ix, my + 454.0, 412.0, 48.0),
                back_btn: UiRect::new(ix + 428.0, my + 454.0, iw - 428.0, 48.0),
            }
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2, has_save: bool) -> Option<CampaignEntryButton> {
            if has_save && self.continue_btn.contains(mp_logical) {
                return Some(CampaignEntryButton::Continue);
            }
            const BTNS: [CampaignEntryButton; 6] = [
                CampaignEntryButton::Size,
                CampaignEntryButton::Difficulty,
                CampaignEntryButton::Faction,
                CampaignEntryButton::Seed,
                CampaignEntryButton::Launch,
                CampaignEntryButton::Back,
            ];
            let rects = [
                self.config_tiles[0],
                self.config_tiles[1],
                self.config_tiles[2],
                self.config_tiles[3],
                self.launch_btn,
                self.back_btn,
            ];
            hit_test_slice(mp_logical, &rects, &BTNS)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CampaignMapHit {
        SaveTitle,
        MapToggle,
        Site(u8),
        DropIn,
        BayTab(u8),
        RepairHull,
        RepairSub(u8),
        BuyJet,
        BuyElite,
        BuyMk2(u8),
        BuyOrder(u8),
    }

    impl CampaignMapHit {
        #[inline]
        pub const fn as_u8(self) -> u8 {
            match self {
                Self::SaveTitle => 0,
                Self::MapToggle => 1,
                Self::DropIn => 2,
                Self::RepairHull => 3,
                Self::BuyJet => 4,
                Self::BuyElite => 5,
                Self::Site(i) => 10 + i,
                Self::BayTab(i) => 20 + i,
                Self::RepairSub(i) => 30 + i,
                Self::BuyMk2(i) => 40 + i,
                Self::BuyOrder(i) => 50 + i,
            }
        }
    }

    /// Pure-math layout and hit-testing for the 2D Tactical Sector Map & Repair/Unlocks/Orders Bay (PRD 069).
    #[derive(Debug, Clone, Copy)]
    pub struct CampaignMapLayout {
        pub scale: f32,
        pub header: UiRect,
        pub save_title_btn: UiRect,
        pub map_panel: UiRect,
        pub map_canvas: UiRect,
        pub inspect_panel: UiRect,
        pub site_cards: [UiRect; 2],
        pub scar_panel: UiRect,
        pub drop_btn: UiRect,
        pub bay_panel: UiRect,
        pub bay_tabs: [UiRect; 3],
        pub hull_card: UiRect,
        pub repair_hull_btn: UiRect,
        pub sub_btns: [UiRect; 4],
        pub jet_btn: UiRect,
        pub elite_btn: UiRect,
        pub mk2_btns: [UiRect; 6],
        pub order_btns: [UiRect; 3],
        pub map_toggle_btn: UiRect,
    }

    impl CampaignMapLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let mw = (vw - 24.0).clamp(920.0, 1140.0);
            let mh = 688.0;
            let mx = (vw - mw) * 0.5;
            let my = ((vh - mh) * 0.5).max(16.0);

            let header = UiRect::new(mx, my, mw, 48.0);
            let save_title_btn = UiRect::new(mx + mw - 166.0, my + 8.0, 154.0, 32.0);

            let mid_y = my + 56.0;
            let mid_h = 408.0;
            let right_w = 356.0;
            let gap = 10.0;
            let left_w = mw - right_w - gap;

            let map_panel = UiRect::new(mx, mid_y, left_w, mid_h);
            let map_canvas = UiRect::new(mx + 12.0, mid_y + 28.0, left_w - 24.0, mid_h - 40.0);

            let inspect_panel = UiRect::new(mx + left_w + gap, mid_y, right_w, mid_h);
            let rx = inspect_panel.x + 12.0;
            let rw = right_w - 24.0;
            let site_cards = [
                UiRect::new(rx, mid_y + 150.0, rw, 58.0),
                UiRect::new(rx, mid_y + 216.0, rw, 58.0),
            ];
            let scar_panel = UiRect::new(rx, mid_y + 284.0, rw, 56.0);
            let drop_btn = UiRect::new(rx, mid_y + 348.0, rw, 48.0);

            let bay_y = mid_y + mid_h + 10.0;
            let bay_h = 214.0;
            let bay_panel = UiRect::new(mx, bay_y, mw, bay_h);
            let tab_w = 186.0;
            let tab_gap = 8.0;
            let bay_tabs = core::array::from_fn(|i| {
                UiRect::new(
                    mx + 12.0 + (i as f32) * (tab_w + tab_gap),
                    bay_y + 10.0,
                    tab_w,
                    34.0,
                )
            });

            let cx = mx + 12.0;
            let cy = bay_y + 52.0;
            let cw = mw - 24.0;
            let ch = 150.0;

            let hull_card = UiRect::new(cx, cy, 290.0, ch);
            let repair_hull_btn = UiRect::new(cx + 12.0, cy + 94.0, 266.0, 44.0);
            let sub_x = cx + 302.0;
            let sub_w = (cw - 302.0 - 10.0) * 0.5;
            let sub_btns = [
                UiRect::new(sub_x, cy, sub_w, 70.0),
                UiRect::new(sub_x + sub_w + 10.0, cy, sub_w, 70.0),
                UiRect::new(sub_x, cy + 80.0, sub_w, 70.0),
                UiRect::new(sub_x + sub_w + 10.0, cy + 80.0, sub_w, 70.0),
            ];

            let half_w = (cw - 12.0) * 0.5;
            let jet_btn = UiRect::new(cx, cy + 4.0, half_w, 58.0);
            let elite_btn = UiRect::new(cx + half_w + 12.0, cy + 4.0, half_w, 58.0);
            let mk2_gap = 8.0;
            let mk2_w = (cw - mk2_gap * 5.0) / 6.0;
            let mk2_btns = core::array::from_fn(|i| {
                UiRect::new(cx + (i as f32) * (mk2_w + mk2_gap), cy + 78.0, mk2_w, 64.0)
            });

            let ord_gap = 12.0;
            let ord_w = (cw - ord_gap * 2.0) / 3.0;
            let order_btns = core::array::from_fn(|i| {
                UiRect::new(cx + (i as f32) * (ord_w + ord_gap), cy + 12.0, ord_w, 126.0)
            });

            let map_toggle_btn = UiRect::new(mx + mw - 306.0, my + 8.0, 130.0, 32.0);

            Self {
                scale,
                header,
                save_title_btn,
                map_panel,
                map_canvas,
                inspect_panel,
                site_cards,
                scar_panel,
                drop_btn,
                bay_panel,
                bay_tabs,
                hull_card,
                repair_hull_btn,
                sub_btns,
                jet_btn,
                elite_btn,
                mk2_btns,
                order_btns,
                map_toggle_btn,
            }
        }

        #[inline]
        pub fn map_point(&self, norm: Vec2) -> Vec2 {
            Vec2::new(
                self.map_canvas.x + norm.x * self.map_canvas.w,
                self.map_canvas.y + norm.y * self.map_canvas.h,
            )
        }

        #[inline]
        pub fn planet_center_px(&self, norm: Vec2) -> Vec2 {
            self.map_point(norm) * self.scale
        }

        #[inline(never)]
        pub fn hit_test_planet(&self, mp_logical: Vec2, norm_positions: &[Vec2]) -> Option<u8> {
            const HIT_R_SQ: f32 = 24.0 * 24.0;
            let mut best: Option<(u8, f32)> = None;
            for (i, &norm) in norm_positions.iter().enumerate() {
                let d2 = (self.map_point(norm) - mp_logical).length_squared();
                if d2 <= HIT_R_SQ && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((i as u8, d2));
                }
            }
            best.map(|(i, _)| i)
        }

        #[inline(never)]
        pub fn hit_test_controls(
            &self,
            mp_logical: Vec2,
            map_open: bool,
            site_count: u8,
            bay_tab: u8,
        ) -> Option<CampaignMapHit> {
            if !map_open {
                return self
                    .map_toggle_btn
                    .contains(mp_logical)
                    .then_some(CampaignMapHit::MapToggle);
            }
            if self.save_title_btn.contains(mp_logical) {
                return Some(CampaignMapHit::SaveTitle);
            }
            if self.map_toggle_btn.contains(mp_logical) {
                return Some(CampaignMapHit::MapToggle);
            }
            if self.drop_btn.contains(mp_logical) {
                return Some(CampaignMapHit::DropIn);
            }
            for (s, card) in self
                .site_cards
                .iter()
                .enumerate()
                .take((site_count as usize).min(2))
            {
                if card.contains(mp_logical) {
                    return Some(CampaignMapHit::Site(s as u8));
                }
            }
            if let Some(t) = hit_test_index(mp_logical, &self.bay_tabs) {
                return Some(CampaignMapHit::BayTab(t as u8));
            }
            match bay_tab {
                0 => {
                    if self.repair_hull_btn.contains(mp_logical) {
                        return Some(CampaignMapHit::RepairHull);
                    }
                    hit_test_index(mp_logical, &self.sub_btns)
                        .map(|i| CampaignMapHit::RepairSub(i as u8))
                }
                1 => {
                    if self.jet_btn.contains(mp_logical) {
                        return Some(CampaignMapHit::BuyJet);
                    }
                    if self.elite_btn.contains(mp_logical) {
                        return Some(CampaignMapHit::BuyElite);
                    }
                    hit_test_index(mp_logical, &self.mk2_btns)
                        .map(|i| CampaignMapHit::BuyMk2(i as u8))
                }
                _ => hit_test_index(mp_logical, &self.order_btns)
                    .map(|i| CampaignMapHit::BuyOrder(i as u8)),
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CampaignHubHit {
        SaveTitle = 0,
        MapBtn = 1,
        DropBtn = 2,
        SiteToggle = 3,
        CancelAutopilot = 4,
    }

    impl CampaignHubHit {
        #[inline]
        pub const fn as_u8(self) -> u8 {
            self as u8
        }
    }

    /// Pure-math layout and hit-testing for the 3D Free-Roam Sector Flight Hub HUD (PRD 069 Slice 3).
    #[derive(Debug, Clone, Copy)]
    pub struct CampaignHubLayout {
        pub scale: f32,
        pub vw: f32,
        pub vh: f32,
        pub header_pill: UiRect,
        pub save_title_btn: UiRect,
        pub map_btn: UiRect,
        pub drop_btn: UiRect,
        pub site_toggle_btn: UiRect,
    }

    impl CampaignHubLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            Self {
                scale,
                vw,
                vh,
                header_pill: UiRect::new(16.0, 14.0, 336.0, 38.0),
                save_title_btn: UiRect::new(vw - 156.0, 14.0, 140.0, 36.0),
                map_btn: UiRect::new(16.0, vh - 60.0, 184.0, 44.0),
                // Clears Android bottom-right PERF pill (vw-110, vh-60) & Web #util-bar (vw-220, vh-46)
                drop_btn: UiRect::new(vw - 226.0, vh - 120.0, 210.0, 48.0),
                site_toggle_btn: UiRect::new(vw - 226.0, vh - 160.0, 210.0, 32.0),
            }
        }

        #[inline(never)]
        pub fn hit_test(
            &self,
            mp_logical: Vec2,
            show_drop: bool,
            show_site_toggle: bool,
            autopilot_active: bool,
        ) -> Option<CampaignHubHit> {
            if self.save_title_btn.contains(mp_logical) {
                return Some(CampaignHubHit::SaveTitle);
            }
            if self.map_btn.contains(mp_logical) {
                return Some(CampaignHubHit::MapBtn);
            }
            if autopilot_active && self.drop_btn.contains(mp_logical) {
                return Some(CampaignHubHit::CancelAutopilot);
            }
            if show_drop && self.drop_btn.contains(mp_logical) {
                return Some(CampaignHubHit::DropBtn);
            }
            if show_site_toggle && self.site_toggle_btn.contains(mp_logical) {
                return Some(CampaignHubHit::SiteToggle);
            }
            None
        }
    }

    /// Pure-math layout for the Campaign Post-Battle Debrief & Campaign Victory/Defeat modal (PRD 069).
    #[derive(Debug, Clone, Copy)]
    pub struct CampaignDebriefLayout {
        pub scale: f32,
        pub card: UiRect,
        pub primary_btn: UiRect,
        pub secondary_btn: UiRect,
    }

    impl CampaignDebriefLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let (mw, mh) = (680.0, 384.0);
            let mx = (vw - mw) * 0.5;
            let my = ((vh - mh) * 0.5).max(108.0);
            Self {
                scale,
                card: UiRect::new(mx, my, mw, mh),
                primary_btn: UiRect::new(mx + 32.0, my + 318.0, 332.0, 46.0),
                secondary_btn: UiRect::new(mx + 380.0, my + 318.0, 268.0, 46.0),
            }
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<EndgameButton> {
            hit_test_slice(
                mp_logical,
                &[self.primary_btn, self.secondary_btn],
                &[EndgameButton::Rematch, EndgameButton::MainMenu],
            )
        }
    }

    impl_screen_layout!(
        PauseMenuLayout,
        EndgameLayout,
        TitleLayout,
        ControlsLayout,
        LobbyLayout,
        OnlinePauseLayout,
        IntermissionLayout,
        CampaignEntryLayout,
        CampaignMapLayout,
        CampaignHubLayout,
        CampaignDebriefLayout,
    );
}
