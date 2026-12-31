use crate::math::{Mat4, PI, Quat, QuatExt, Vec3, clamp};
use crate::types::{Faction, MeshId, RenderInstance};
use crate::world::{FighterAiRole, FighterClass, HoverTank, PilotKind, Starfighter};

/// Per-chassis Hover Tank asymmetric combat specification (keyed on `tank.chassis_faction`).
#[derive(Debug, Clone, Copy)]
pub struct FactionTankSpec {
    pub name: &'static str,
    pub cannon_label: &'static str,
    pub cannon_short: &'static str,
    pub max_health: f32,
    pub max_shield: f32,
    pub shield_regen_rate: f32,
    pub shield_regen_delay: f32,
    pub speed_mul: f32,
    pub turn_rate_mul: f32,
    pub turret_slew_mul: f32,
    pub cannon_damage: f32,
    pub cannon_splash: f32,
    pub cannon_cooldown: f32,
    pub cannon_speed: f32,
    pub coax_damage: f32,
    pub coax_cooldown: f32,
    pub coax_heat: f32,
    pub coax_scale: [f32; 3],
    pub hull_scale: [f32; 3],
}

pub const VANGUARD_VALKYRIE_SPEC: FactionTankSpec = FactionTankSpec {
    name: "M-4 VALKYRIE",
    cannon_label: "PRECISION CANNON",
    cannon_short: "PREC",
    max_health: 400.0,
    max_shield: 260.0,
    shield_regen_rate: 28.0,
    shield_regen_delay: 3.2,
    speed_mul: 1.15,
    turn_rate_mul: 1.14,
    turret_slew_mul: 1.18,
    cannon_damage: 85.0,
    cannon_splash: 6.0,
    cannon_cooldown: 1.00,
    cannon_speed: 325.0,
    coax_damage: 17.0,
    coax_cooldown: 0.145,
    coax_heat: 0.062,
    coax_scale: [0.72, 0.72, 1.68],
    hull_scale: [0.95, 0.94, 1.05],
};

pub const DOMINION_IRONCLAD_SPEC: FactionTankSpec = FactionTankSpec {
    name: "D-9 IRONCLAD",
    cannon_label: "SIEGE CANNON",
    cannon_short: "SIEGE",
    max_health: 620.0,
    max_shield: 110.0,
    shield_regen_rate: 14.0,
    shield_regen_delay: 4.2,
    speed_mul: 0.85,
    turn_rate_mul: 0.88,
    turret_slew_mul: 0.90,
    cannon_damage: 122.0,
    cannon_splash: 9.2,
    cannon_cooldown: 1.28,
    cannon_speed: 260.0,
    coax_damage: 22.0,
    coax_cooldown: 0.13,
    coax_heat: 0.072,
    coax_scale: [0.88, 0.88, 1.85],
    hull_scale: [1.10, 1.06, 0.98],
};

#[inline]
pub const fn tank_spec(chassis_faction: Faction) -> &'static FactionTankSpec {
    match chassis_faction {
        Faction::Dominion => &DOMINION_IRONCLAD_SPEC,
        _ => &VANGUARD_VALKYRIE_SPEC,
    }
}

#[inline]
pub const fn tank_display_name(chassis_faction: Faction) -> &'static str {
    tank_spec(chassis_faction).name
}

/// Base class envelope for `FighterClass::{Interceptor, Striker, Bomber}`.
#[derive(Debug, Clone, Copy)]
pub struct FighterClassSpec {
    pub max_health: f32,
    pub base_max_shield: f32,
    pub speed_mul: f32,
    pub turn_mul: f32,
    pub boost_drain_mul: f32,
    pub laser_cd: f32,
    pub laser_dmg: f32,
    pub laser_speed: f32,
    pub laser_heat: f32,
    pub ordnance_name: &'static str,
    pub ordnance_short: &'static str,
    pub ordnance_is_torpedo: bool,
    pub ordnance_salvo: u8,
    pub ordnance_dmg: f32,
    pub ordnance_splash: f32,
    pub ordnance_speed: f32,
    pub ordnance_cd: f32,
    pub hull_scale: [f32; 3],
}

pub const FIGHTER_CLASS_SPECS: [FighterClassSpec; 3] = [
    // Interceptor: agile dogfighter (Dominion bias)
    FighterClassSpec {
        max_health: 175.0,
        base_max_shield: 75.0,
        speed_mul: 1.15,
        turn_mul: 1.18,
        boost_drain_mul: 0.82,
        laser_cd: 0.088,
        laser_dmg: 16.0,
        laser_speed: 780.0,
        laser_heat: 0.048,
        ordnance_name: "CONCUSSION MISSILE",
        ordnance_short: "MSL",
        ordnance_is_torpedo: false,
        ordnance_salvo: 1,
        ordnance_dmg: 120.0,
        ordnance_splash: 14.0,
        ordnance_speed: 310.0,
        ordnance_cd: 2.1,
        hull_scale: [0.90, 0.92, 1.06],
    },
    // Striker: balanced multi-role baseline (Vanguard bias)
    FighterClassSpec {
        max_health: 220.0,
        base_max_shield: 120.0,
        speed_mul: 1.00,
        turn_mul: 1.00,
        boost_drain_mul: 1.00,
        laser_cd: 0.13,
        laser_dmg: 34.0,
        laser_speed: 640.0,
        laser_heat: 0.075,
        ordnance_name: "CONCUSSION MISSILE",
        ordnance_short: "MSL",
        ordnance_is_torpedo: false,
        ordnance_salvo: 1,
        ordnance_dmg: 180.0,
        ordnance_splash: 16.0,
        ordnance_speed: 290.0,
        ordnance_cd: 3.0,
        hull_scale: [1.00, 1.00, 1.00],
    },
    // Bomber: heavy anti-cruiser / anti-tank with Twin Proton Torpedo Salvo (2.0x anti-armor)
    FighterClassSpec {
        max_health: 310.0,
        base_max_shield: 165.0,
        speed_mul: 0.84,
        turn_mul: 0.78,
        boost_drain_mul: 1.15,
        laser_cd: 0.22,
        laser_dmg: 28.0,
        laser_speed: 580.0,
        laser_heat: 0.095,
        ordnance_name: "PROTON TORPEDO",
        ordnance_short: "TRP",
        ordnance_is_torpedo: true,
        ordnance_salvo: 2,
        ordnance_dmg: 190.0,
        ordnance_splash: 14.0,
        ordnance_speed: 245.0,
        ordnance_cd: 4.2,
        hull_scale: [1.18, 1.10, 1.04],
    },
];

/// Faction flight doctrine modifier layered atop `FighterClassSpec` (keyed on `chassis_faction`).
#[derive(Debug, Clone, Copy)]
pub struct FactionFlightMod {
    pub shield_mul: f32,
    pub shield_regen_rate: f32,
    pub speed_mul: f32,
    pub turn_mul: f32,
    pub laser_cd_mul: f32,
}

pub const FACTION_FLIGHT_MODS: [FactionFlightMod; 3] = [
    // Vanguard: heavier deflector shields & rapid recharge
    FactionFlightMod {
        shield_mul: 1.20,
        shield_regen_rate: 28.0,
        speed_mul: 1.00,
        turn_mul: 1.00,
        laser_cd_mul: 1.00,
    },
    // Dominion: faster engines, tighter pitch/yaw, faster cycling lasers
    FactionFlightMod {
        shield_mul: 0.82,
        shield_regen_rate: 17.0,
        speed_mul: 1.09,
        turn_mul: 1.10,
        laser_cd_mul: 0.91,
    },
    // Neutral fallback
    FactionFlightMod {
        shield_mul: 1.00,
        shield_regen_rate: 22.0,
        speed_mul: 1.00,
        turn_mul: 1.00,
        laser_cd_mul: 1.00,
    },
];

/// Combined effective runtime parameters for a Starfighter hull (`class` + `chassis_faction`).
#[derive(Debug, Clone, Copy)]
pub struct EffectiveFighterStats {
    pub max_health: f32,
    pub max_shield: f32,
    pub shield_regen_rate: f32,
    pub speed_mul: f32,
    pub turn_mul: f32,
    pub boost_drain_mul: f32,
    pub laser_cd: f32,
    pub laser_dmg: f32,
    pub laser_speed: f32,
    pub laser_heat: f32,
    pub ordnance_name: &'static str,
    pub ordnance_is_torpedo: bool,
    pub ordnance_salvo: u8,
    pub ordnance_dmg: f32,
    pub ordnance_splash: f32,
    pub ordnance_speed: f32,
    pub ordnance_cd: f32,
    pub hull_scale: [f32; 3],
}

pub const PROTON_TORPEDO_ANTI_ARMOR_MUL: f32 = 2.0;
pub const PROTON_TORPEDO_HOMING_TURN_RATE: f32 = 0.95;

#[inline]
pub const fn fighter_class_spec(class: FighterClass) -> &'static FighterClassSpec {
    &FIGHTER_CLASS_SPECS[class as usize]
}

#[inline]
pub const fn faction_flight_mod(chassis_faction: Faction) -> &'static FactionFlightMod {
    &FACTION_FLIGHT_MODS[chassis_faction as usize]
}

#[inline]
pub const fn effective_fighter_stats(
    class: FighterClass,
    chassis_faction: Faction,
) -> EffectiveFighterStats {
    let c = fighter_class_spec(class);
    let f = faction_flight_mod(chassis_faction);
    EffectiveFighterStats {
        max_health: c.max_health,
        max_shield: c.base_max_shield * f.shield_mul,
        shield_regen_rate: f.shield_regen_rate,
        speed_mul: c.speed_mul * f.speed_mul,
        turn_mul: c.turn_mul * f.turn_mul,
        boost_drain_mul: c.boost_drain_mul,
        laser_cd: c.laser_cd * f.laser_cd_mul,
        laser_dmg: c.laser_dmg,
        laser_speed: c.laser_speed,
        laser_heat: c.laser_heat,
        ordnance_name: c.ordnance_name,
        ordnance_is_torpedo: c.ordnance_is_torpedo,
        ordnance_salvo: c.ordnance_salvo,
        ordnance_dmg: c.ordnance_dmg,
        ordnance_splash: c.ordnance_splash,
        ordnance_speed: c.ordnance_speed,
        ordnance_cd: c.ordnance_cd,
        hull_scale: c.hull_scale,
    }
}

/// Pure uppercase ASCII chassis designation for HUD & `[X]` target telemetry.
#[inline]
pub const fn fighter_display_name(class: FighterClass, chassis_faction: Faction) -> &'static str {
    const NAMES: [[&str; 3]; 2] = [
        ["A-WING INTERCEPTOR", "V-WING STRIKER", "ARC BOMBER"],
        ["D-TIE INTERCEPTOR", "D-TIE STRIKER", "D-TIE BOMBER"],
    ];
    let fi = matches!(chassis_faction, Faction::Dominion) as usize;
    NAMES[fi][class as usize]
}

#[inline]
pub const fn fighter_ordnance_name(class: FighterClass) -> &'static str {
    fighter_class_spec(class).ordnance_name
}

/// Initializes a Starfighter's vitals to match its `(class, chassis_faction)` envelope.
#[inline]
pub fn apply_fighter_stats(ship: &mut Starfighter) {
    let st = effective_fighter_stats(ship.class, ship.chassis_faction);
    ship.max_health = st.max_health;
    ship.health = st.max_health;
    ship.max_shield = st.max_shield;
    ship.shield = st.max_shield;
}

/// Smart ground Landing Pad class distribution:
/// primary pad = `Striker`, flanking pads bias `Bomber` (Vanguard) / `Interceptor` (Dominion).
#[inline]
pub const fn pad_fighter_class(faction: Faction, per_faction_idx: usize) -> FighterClass {
    match (faction, per_faction_idx % 3) {
        (_, 0) => FighterClass::Striker,
        (Faction::Dominion, 1) => FighterClass::Interceptor,
        (Faction::Dominion, _) => FighterClass::Bomber,
        (_, 1) => FighterClass::Bomber,
        _ => FighterClass::Interceptor,
    }
}

/// Smart Capital Cruiser hangar bay staged aircraft:
/// Vanguard stages an anti-cruiser `Bomber`; Dominion stages a fast-scramble `Interceptor`.
#[inline]
pub const fn cruiser_hangar_fighter_class(faction: Faction) -> FighterClass {
    match faction {
        Faction::Dominion => FighterClass::Interceptor,
        _ => FighterClass::Bomber,
    }
}

/// Smart AI squadron class assignment matched to mission profile.
#[inline]
pub const fn ai_role_fighter_class(role: FighterAiRole, slot_idx: usize) -> FighterClass {
    match role {
        FighterAiRole::OrbitalDogfight => FighterClass::Interceptor,
        FighterAiRole::CruiserAssault => FighterClass::Bomber,
        FighterAiRole::GroundStrafe => {
            if slot_idx.is_multiple_of(2) {
                FighterClass::Bomber
            } else {
                FighterClass::Striker
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn push_part(
    dst: &mut Vec<RenderInstance>,
    mesh: MeshId,
    pos: Vec3,
    rot: Quat,
    scale: [f32; 3],
    color: [f32; 4],
    mat: [f32; 4],
    shadow: bool,
) {
    dst.push(RenderInstance::new(
        mesh,
        Mat4::from_scale_rotation_translation(Vec3::from_array(scale), rot, pos),
        color,
        mat,
        shadow,
    ));
}

/// Emits distinct faction-chassis procedural geometry for Hover Tanks:
/// - **Vanguard `M-4 VALKYRIE`**: swept cyan-trimmed forward repulsor fins, elongated precision
///   rail-style barrel shroud, twin side hover stabilizer nacelles, glowing cyan shield projector ring.
/// - **Dominion `D-9 IRONCLAD`**: wider beveled dark-crimson armored glacis cheek plates, chunky
///   twin siege barrel sleeves, dorsal reactive armor bricks, ember-red vent strips.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn emit_tank_class_attachments(
    tank: &HoverTank,
    tpos: Vec3,
    hull_rot: Quat,
    turret_rot: Quat,
    cannon_rot: Quat,
    recoil_kick: f32,
    time: f32,
    hull_col: [f32; 4],
    active_mul: f32,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    const MAT_ARMOR: [f32; 4] = [0.56, 0.36, 0.0, 2.0];
    const MAT_METAL: [f32; 4] = [0.66, 0.32, 0.0, 2.0];
    const DARK_TRIM: [f32; 4] = [0.20, 0.23, 0.28, 1.0];
    const CRIMSON_PLATE: [f32; 4] = [0.42, 0.14, 0.16, 1.0];
    const ERA_BRICK: [f32; 4] = [0.30, 0.15, 0.17, 1.0];
    const CYAN_GLOW: [f32; 4] = [0.22, 0.90, 1.0, 0.90];
    const EMBER_GLOW: [f32; 4] = [1.0, 0.26, 0.10, 0.92];

    let turret_base = tpos + hull_rot.mul_vec3(Vec3::new(0.0, 2.48, 0.22));
    let cyl_to_neg_z = Quat::from_rotation_x(-PI * 0.5);

    if tank.chassis_faction == Faction::Dominion {
        // --- Dominion D-9 IRONCLAD (Heavy Siege Tank) ---
        let vent_mat = [0.0, 1.0, 2.8 * active_mul, 3.0];

        // 1. Wide beveled dark-crimson armored glacis cheek plates
        for &side in &[-1.0f32, 1.0] {
            let cheek_rot = hull_rot * Quat::from_euler_yxz(side * 0.22, 0.16, -side * 0.18);
            let cheek_pos = tpos + hull_rot.mul_vec3(Vec3::new(side * 2.75, 1.48, -2.35));
            push_part(
                opaque,
                MeshId::Cube,
                cheek_pos,
                cheek_rot,
                [1.12, 0.72, 3.20],
                CRIMSON_PLATE,
                MAT_ARMOR,
                true,
            );
            // Outer heavy side armor skirt bumper
            let flank_pos = tpos + hull_rot.mul_vec3(Vec3::new(side * 3.42, 1.12, 0.45));
            push_part(
                opaque,
                MeshId::Cube,
                flank_pos,
                hull_rot,
                [0.44, 0.96, 6.20],
                DARK_TRIM,
                MAT_METAL,
                true,
            );
            // Ember-red flank & rear radiator vent strips
            let flank_vent = tpos + hull_rot.mul_vec3(Vec3::new(side * 3.66, 1.38, 1.65));
            push_part(
                additive,
                MeshId::Cube,
                flank_vent,
                hull_rot,
                [0.10, 0.22, 2.30],
                EMBER_GLOW,
                vent_mat,
                false,
            );
            let rear_vent = tpos + hull_rot.mul_vec3(Vec3::new(side * 1.18, 2.18, 4.10));
            push_part(
                additive,
                MeshId::Cube,
                rear_vent,
                hull_rot,
                [0.92, 0.14, 0.46],
                EMBER_GLOW,
                vent_mat,
                false,
            );
        }

        // 2. Chunky twin siege barrel sleeves + reinforced muzzle collar
        let sleeve_rot = cannon_rot * cyl_to_neg_z;
        for &side in &[-0.42f32, 0.42] {
            let sleeve_pos =
                turret_base + cannon_rot.mul_vec3(Vec3::new(side, 0.04, -3.25 + recoil_kick));
            push_part(
                opaque,
                MeshId::Cylinder,
                sleeve_pos,
                sleeve_rot,
                [0.34, 3.25, 0.34],
                CRIMSON_PLATE,
                MAT_METAL,
                true,
            );
        }
        let collar_pos =
            turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -4.65 + recoil_kick));
        push_part(
            opaque,
            MeshId::Cylinder,
            collar_pos,
            sleeve_rot,
            [0.82, 0.68, 0.82],
            DARK_TRIM,
            MAT_METAL,
            true,
        );

        // 3. Dorsal reactive armor bricks (turret roof + rear reactor deck)
        for &side in &[-0.78f32, 0.78] {
            for &tz in &[-0.72f32, 0.35] {
                let bpos = turret_base + turret_rot.mul_vec3(Vec3::new(side, 0.50, tz));
                push_part(
                    opaque,
                    MeshId::Cube,
                    bpos,
                    turret_rot,
                    [0.72, 0.24, 0.86],
                    ERA_BRICK,
                    MAT_ARMOR,
                    true,
                );
            }
            for &rz in &[2.15f32, 3.25] {
                let rpos = tpos + hull_rot.mul_vec3(Vec3::new(side * 1.32, 2.24, rz));
                push_part(
                    opaque,
                    MeshId::Cube,
                    rpos,
                    hull_rot,
                    [0.84, 0.26, 0.78],
                    CRIMSON_PLATE,
                    MAT_ARMOR,
                    true,
                );
            }
        }
    } else {
        // --- Vanguard M-4 VALKYRIE (Shielded Interceptor Tank) ---
        let pulse = 0.85 + 0.15 * (time * 4.5 + tank.id as f32).sin();
        let cyan_mat = [0.0, 1.0, 2.6 * active_mul * pulse, 3.0];

        // 1. Sleek cyan-trimmed forward repulsor fins + twin side hover stabilizer nacelles
        for &side in &[-1.0f32, 1.0] {
            let fin_rot = hull_rot * Quat::from_euler_yxz(-side * 0.30, -0.06, side * 0.10);
            let fin_pos = tpos + hull_rot.mul_vec3(Vec3::new(side * 2.08, 0.88, -4.55));
            push_part(
                opaque,
                MeshId::Cube,
                fin_pos,
                fin_rot,
                [0.88, 0.18, 2.35],
                hull_col,
                MAT_ARMOR,
                true,
            );
            let fin_trim = tpos + hull_rot.mul_vec3(Vec3::new(side * 2.22, 0.90, -4.92));
            push_part(
                additive,
                MeshId::Cube,
                fin_trim,
                fin_rot,
                [0.16, 0.22, 1.95],
                CYAN_GLOW,
                cyan_mat,
                false,
            );

            // Outer aerodynamic stabilizer nacelle
            let nac_pos = tpos + hull_rot.mul_vec3(Vec3::new(side * 3.38, 0.98, 0.72));
            push_part(
                opaque,
                MeshId::Cylinder,
                nac_pos,
                hull_rot * cyl_to_neg_z,
                [0.54, 4.70, 0.54],
                hull_col,
                MAT_METAL,
                true,
            );
            let nac_trim = tpos + hull_rot.mul_vec3(Vec3::new(side * 3.68, 0.98, 0.72));
            push_part(
                additive,
                MeshId::Cube,
                nac_trim,
                hull_rot,
                [0.12, 0.16, 4.10],
                CYAN_GLOW,
                cyan_mat,
                false,
            );
        }

        // 2. Elongated precision rail-style barrel shroud + cyan magnetic rail slit
        for &dy in &[-0.28f32, 0.28] {
            let rail_pos =
                turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02 + dy, -4.25 + recoil_kick));
            push_part(
                opaque,
                MeshId::Cube,
                rail_pos,
                cannon_rot,
                [0.24, 0.12, 4.95],
                DARK_TRIM,
                MAT_METAL,
                true,
            );
        }
        let rail_tip = turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -6.42 + recoil_kick));
        push_part(
            additive,
            MeshId::Cube,
            rail_tip,
            cannon_rot,
            [0.36, 0.10, 1.35],
            CYAN_GLOW,
            cyan_mat,
            false,
        );

        // 3. Glowing cyan 8-segment shield projector ring around the turret ring
        const RING_SEGS: usize = 8;
        let ring_r = 2.75;
        let seg_len = 1.98;
        for i in 0..RING_SEGS {
            let ang = (i as f32) * (2.0 * PI / RING_SEGS as f32);
            let local_off = Vec3::new(ang.sin() * ring_r, 2.08, 0.22 + ang.cos() * ring_r);
            let seg_rot = hull_rot * Quat::from_rotation_y(ang);
            push_part(
                additive,
                MeshId::Cube,
                tpos + hull_rot.mul_vec3(local_off),
                seg_rot,
                [seg_len, 0.12, 0.16],
                CYAN_GLOW,
                cyan_mat,
                false,
            );
        }
    }
}

/// Emits class-distinct procedural silhouettes for Starfighters:
/// - **`Interceptor`**: sleek twin forward wingtip accelerator spikes with glowing plasma needles.
/// - **`Bomber`**: heavy twin underwing armored torpedo ordnance pods with glowing amber-cyan warheads.
/// - **`Striker`**: standard iconic fighter mesh (zero extra attachments).
#[inline(never)]
pub fn emit_fighter_class_attachments(
    ship: &Starfighter,
    render_pos: Vec3,
    time: f32,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    if ship.class == FighterClass::Striker {
        return;
    }
    const MAT_METAL: [f32; 4] = [0.64, 0.34, 0.0, 2.0];
    const DARK_POD: [f32; 4] = [0.22, 0.24, 0.28, 1.0];
    const ACCENT_VAN: [f32; 4] = [0.34, 0.56, 0.78, 1.0];
    const ACCENT_DOM: [f32; 4] = [0.54, 0.18, 0.20, 1.0];
    const AMBER_TIP: [f32; 4] = [1.0, 0.70, 0.16, 0.96];
    const CYAN_RING: [f32; 4] = [0.24, 0.92, 1.0, 0.90];

    let rot = ship.rotation;
    let fwd = rot.forward();
    let right = rot.right();
    let up = rot.up();
    let cyl_to_neg_z = rot * Quat::from_rotation_x(-PI * 0.5);
    let is_dom = ship.chassis_faction == Faction::Dominion;
    let pod_accent = if is_dom { ACCENT_DOM } else { ACCENT_VAN };
    let scale = fighter_class_spec(ship.class).hull_scale;
    let pulse = 0.85 + 0.15 * (time * 5.2 + ship.id as f32).sin();

    match ship.class {
        FighterClass::Interceptor => {
            let (wx, wy, wz) = if is_dom {
                (3.45 * scale[0], 0.0, 4.95 * scale[2])
            } else {
                (4.92 * scale[0], 0.08, 4.35 * scale[2])
            };
            let glow = if is_dom {
                [1.0, 0.30, 0.18, 0.92]
            } else {
                [0.24, 0.90, 1.0, 0.92]
            };
            let emat = [0.0, 1.0, 3.0 * pulse, 3.0];
            for &side in &[-1.0f32, 1.0] {
                let blade_pos = render_pos + right * (side * wx) + up * wy + fwd * wz;
                push_part(
                    opaque,
                    MeshId::Cylinder,
                    blade_pos,
                    cyl_to_neg_z,
                    [0.20, 4.60, 0.20],
                    DARK_POD,
                    MAT_METAL,
                    false,
                );
                let needle_pos = blade_pos + fwd * 2.95;
                push_part(
                    additive,
                    MeshId::Cone,
                    needle_pos,
                    cyl_to_neg_z,
                    [0.18, 1.85, 0.18],
                    glow,
                    emat,
                    false,
                );
            }
        }
        FighterClass::Bomber => {
            let (wx, wy, wz) = if is_dom {
                (2.85 * scale[0], -1.18 * scale[1], 0.65 * scale[2])
            } else {
                (3.55 * scale[0], -0.88 * scale[1], 0.95 * scale[2])
            };
            let amber_mat = [0.0, 1.0, 3.4 * pulse, 3.0];
            let cyan_mat = [0.0, 1.0, 2.8 * pulse, 3.0];
            for &side in &[-1.0f32, 1.0] {
                let pod_pos = render_pos + right * (side * wx) + up * wy + fwd * wz;
                // Pylon strut locking pod flush to underside of inner wing
                push_part(
                    opaque,
                    MeshId::Cube,
                    pod_pos + up * 0.58,
                    rot,
                    [0.34, 0.72, 2.25],
                    DARK_POD,
                    MAT_METAL,
                    false,
                );
                // Heavy armored torpedo tube housing
                push_part(
                    opaque,
                    MeshId::Cylinder,
                    pod_pos,
                    cyl_to_neg_z,
                    [0.78, 3.85, 0.78],
                    pod_accent,
                    MAT_METAL,
                    false,
                );
                // Glowing cyan arming collar + amber Proton Torpedo warhead nose tip
                let ring_pos = pod_pos + fwd * 1.98;
                push_part(
                    additive,
                    MeshId::Cylinder,
                    ring_pos,
                    cyl_to_neg_z,
                    [0.58, 0.34, 0.58],
                    CYAN_RING,
                    cyan_mat,
                    false,
                );
                let tip_pos = pod_pos + fwd * 2.38;
                push_part(
                    additive,
                    MeshId::ExplosionSphere,
                    tip_pos,
                    rot,
                    [0.38, 0.38, 0.55],
                    AMBER_TIP,
                    amber_mat,
                    false,
                );
            }
        }
        FighterClass::Striker => {}
    }
}

/// Computes scaled engine plume offsets and glow brightness for `ship`.
#[inline]
pub fn fighter_plume_params(ship: &Starfighter, time: f32) -> (f32, f32, f32) {
    let base_len = if ship.boosting {
        0.92
    } else {
        0.18 + ship.throttle * 0.34
    };
    let class_mul = match ship.class {
        FighterClass::Interceptor => 1.15,
        FighterClass::Striker => 1.00,
        FighterClass::Bomber => 0.88,
    };
    let plume_len = base_len * class_mul * (1.0 + 0.12 * (time * 38.0 + ship.id as f32).sin());
    let width = match ship.class {
        FighterClass::Interceptor => 0.34,
        FighterClass::Striker => 0.42,
        FighterClass::Bomber => 0.58,
    };
    let emissive = if ship.boosting {
        4.2
    } else {
        1.8 + ship.throttle * 1.1
    };
    (width, plume_len, emissive)
}

/// Ensures parked ship respawns keep their class hull synchronized with updated `chassis_faction`.
#[inline]
pub fn refresh_parked_ship_stats(ship: &mut Starfighter) {
    let st = effective_fighter_stats(ship.class, ship.chassis_faction);
    ship.max_health = st.max_health;
    ship.health = st.max_health;
    ship.max_shield = st.max_shield;
    ship.shield = st.max_shield;
    ship.pilot = PilotKind::Parked;
}

/// Convenience helper returning `(speed_mul, turn_mul)` for a tank hull.
#[inline]
pub const fn tank_mobility(chassis_faction: Faction) -> (f32, f32) {
    let s = tank_spec(chassis_faction);
    (s.speed_mul, s.turn_rate_mul)
}

/// Clamps turret angular delta by the chassis slew multiplier.
#[inline]
pub fn scale_turret_slew(delta: f32, chassis_faction: Faction) -> f32 {
    delta * tank_spec(chassis_faction).turret_slew_mul
}

/// Returns `true` if `speed` exceeds safe hangar landing threshold.
#[inline]
pub fn validate_render_instances(instances: &[RenderInstance]) -> bool {
    instances.iter().all(|inst| {
        let cols = inst.model.to_cols_array();
        cols.iter().all(|v| v.is_finite())
            && inst.color.iter().all(|v| v.is_finite())
            && inst.material.iter().all(|v| v.is_finite())
            && {
                let sx = inst.model.x_axis.truncate().length();
                let sy = inst.model.y_axis.truncate().length();
                let sz = inst.model.z_axis.truncate().length();
                sx > 0.01 && sy > 0.01 && sz > 0.01
            }
    })
}

/// Clamps boost drain per second for Starfighter `class`.
#[inline]
pub fn fighter_boost_drain(class: FighterClass, dt: f32) -> f32 {
    0.082 * fighter_class_spec(class).boost_drain_mul * clamp(dt, 0.0, 0.25)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Quat, Vec3};
    use crate::sim::{Simulation, combat};
    use crate::types::{GamePhase, InputState, Key, TelemetrySnapshot};
    use crate::world::{BoardingKind, ExteriorTurretKind, PilotKind, Projectile, ProjectileKind};

    fn is_upper_ascii(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| (32..=95).contains(&b))
    }

    #[test]
    fn tank_specs_valkyrie_vs_ironclad_asymmetry() {
        let van = tank_spec(Faction::Vanguard);
        let dom = tank_spec(Faction::Dominion);

        assert_eq!(van.name, "M-4 VALKYRIE");
        assert_eq!(dom.name, "D-9 IRONCLAD");
        assert!(is_upper_ascii(van.name) && is_upper_ascii(van.cannon_label));
        assert!(is_upper_ascii(dom.name) && is_upper_ascii(dom.cannon_label));

        assert_eq!(van.max_health, 400.0);
        assert_eq!(van.max_shield, 260.0);
        assert_eq!(van.shield_regen_rate, 28.0);
        assert_eq!(van.shield_regen_delay, 3.2);
        assert_eq!(van.speed_mul, 1.15);
        assert_eq!(van.turn_rate_mul, 1.14);
        assert_eq!(van.turret_slew_mul, 1.18);
        assert_eq!(van.cannon_damage, 85.0);
        assert_eq!(van.cannon_splash, 6.0);
        assert_eq!(van.cannon_cooldown, 1.00);
        assert_eq!(van.cannon_speed, 325.0);

        assert_eq!(dom.max_health, 620.0);
        assert_eq!(dom.max_shield, 110.0);
        assert_eq!(dom.shield_regen_rate, 14.0);
        assert_eq!(dom.shield_regen_delay, 4.2);
        assert_eq!(dom.speed_mul, 0.85);
        assert_eq!(dom.turn_rate_mul, 0.88);
        assert_eq!(dom.turret_slew_mul, 0.90);
        assert_eq!(dom.cannon_damage, 122.0);
        assert_eq!(dom.cannon_splash, 9.2);
        assert_eq!(dom.cannon_cooldown, 1.28);
        assert_eq!(dom.cannon_speed, 260.0);

        assert!(van.max_shield > dom.max_shield);
        assert!(dom.max_health > van.max_health);
        assert!(van.speed_mul > dom.speed_mul);
        assert!(van.turn_rate_mul > dom.turn_rate_mul);
        assert!(van.turret_slew_mul > dom.turret_slew_mul);
        assert!(dom.cannon_damage > van.cannon_damage);
        assert!(dom.cannon_splash > van.cannon_splash);
        assert!(van.cannon_speed > dom.cannon_speed);
        assert!(dom.coax_damage > van.coax_damage);

        // Live tank instantiation & shield_regen_delay respect chassis_faction
        let mut vt = HoverTank::new_parked(1, Faction::Vanguard, Vec3::ZERO, 0.0, None);
        let mut dt = HoverTank::new_parked(2, Faction::Dominion, Vec3::ZERO, 0.0, None);
        assert_eq!((vt.max_health, vt.max_shield), (400.0, 260.0));
        assert_eq!((dt.max_health, dt.max_shield), (620.0, 110.0));
        vt.take_damage(10.0);
        dt.take_damage(10.0);
        assert!((vt.shield_regen_delay - 3.2).abs() < 1e-4);
        assert!((dt.shield_regen_delay - 4.2).abs() < 1e-4);
    }

    #[test]
    fn fighter_classes_and_faction_flight_doctrine() {
        let int_s = fighter_class_spec(FighterClass::Interceptor);
        let str_s = fighter_class_spec(FighterClass::Striker);
        let bom_s = fighter_class_spec(FighterClass::Bomber);

        assert_eq!((int_s.max_health, int_s.base_max_shield), (175.0, 75.0));
        assert_eq!((str_s.max_health, str_s.base_max_shield), (220.0, 120.0));
        assert_eq!((bom_s.max_health, bom_s.base_max_shield), (310.0, 165.0));
        assert!(int_s.speed_mul > str_s.speed_mul && str_s.speed_mul > bom_s.speed_mul);
        assert!(int_s.turn_mul > str_s.turn_mul && str_s.turn_mul > bom_s.turn_mul);
        assert!(int_s.boost_drain_mul < str_s.boost_drain_mul);
        assert!(bom_s.boost_drain_mul > str_s.boost_drain_mul);
        assert_eq!(int_s.laser_cd, 0.088);
        assert_eq!(int_s.laser_dmg, 16.0);
        assert_eq!(bom_s.laser_cd, 0.22);
        assert_eq!(bom_s.laser_dmg, 28.0);
        assert_eq!(bom_s.ordnance_salvo, 2);
        assert_eq!(bom_s.ordnance_dmg, 190.0);
        assert_eq!(bom_s.ordnance_splash, 14.0);

        // Vanguard shield doctrine vs Dominion speed/turn/cadence doctrine
        let van_str = effective_fighter_stats(FighterClass::Striker, Faction::Vanguard);
        let dom_str = effective_fighter_stats(FighterClass::Striker, Faction::Dominion);
        assert!((van_str.max_shield - 144.0).abs() < 1e-3);
        assert!((dom_str.max_shield - 98.4).abs() < 1e-3);
        assert_eq!(van_str.shield_regen_rate, 28.0);
        assert_eq!(dom_str.shield_regen_rate, 17.0);
        assert!((dom_str.speed_mul - 1.09).abs() < 1e-3);
        assert!((dom_str.turn_mul - 1.10).abs() < 1e-3);
        assert!((dom_str.laser_cd - 0.13 * 0.91).abs() < 1e-4);

        let dom_int = effective_fighter_stats(FighterClass::Interceptor, Faction::Dominion);
        let van_bom = effective_fighter_stats(FighterClass::Bomber, Faction::Vanguard);
        assert!(dom_int.speed_mul > van_bom.speed_mul * 1.45);
        assert!(van_bom.max_shield > dom_int.max_shield * 3.0);

        for fac in [Faction::Vanguard, Faction::Dominion] {
            for cls in FighterClass::ALL {
                assert!(is_upper_ascii(fighter_display_name(cls, fac)));
                assert!(is_upper_ascii(fighter_ordnance_name(cls)));
                for bk in [
                    BoardingKind::BoardParked,
                    BoardingKind::HijackEnemy,
                    BoardingKind::CommandAlliedAi,
                    BoardingKind::TransferAlliedAi,
                ] {
                    assert!(is_upper_ascii(bk.fighter_prompt(cls)));
                }
            }
        }
        assert_eq!(
            fighter_display_name(FighterClass::Striker, Faction::Vanguard),
            "V-WING STRIKER"
        );
        assert_eq!(
            fighter_display_name(FighterClass::Interceptor, Faction::Dominion),
            "D-TIE INTERCEPTOR"
        );
        assert_eq!(
            fighter_display_name(FighterClass::Bomber, Faction::Vanguard),
            "ARC BOMBER"
        );
        assert_eq!(
            BoardingKind::BoardParked.fighter_prompt(FighterClass::Bomber),
            "[E] BOARD BOMBER"
        );
    }

    #[test]
    fn bomber_twin_proton_torpedo_salvo_and_double_anti_armor_damage() {
        let mut sim = Simulation::new(940);
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        for c in &mut sim.world.capital_ships {
            c.broadside_cooldown = 999.0;
            c.flak_cooldown = 999.0;
            for tur in &mut c.turrets {
                tur.cooldown = 999.0;
            }
        }
        for f in &mut sim.world.starfighters {
            f.alive = false;
            f.respawn_timer = 999.0;
        }

        // 1. Player Bomber launches Twin Proton Torpedo Salvo (2 glowing ProtonTorpedo projectiles)
        let b_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.class == FighterClass::Bomber)
            .expect("Vanguard Bomber must exist in world");
        let b_id = sim.world.starfighters[b_idx].id;
        {
            let b = &mut sim.world.starfighters[b_idx];
            b.alive = true;
            b.pilot = PilotKind::Player;
            b.position = Vec3::new(0.0, 1200.0, 0.0);
            b.velocity = Vec3::ZERO;
            b.rotation = Quat::IDENTITY;
            b.yaw = 0.0;
            b.pitch = 0.0;
            b.missile_cooldown = 0.0;
            sim.world.player_mut().in_ship_id = Some(b_id);
        }
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert_eq!(snap.hud.weapon_name, "ARC BOMBER");
        assert_eq!(snap.hud.secondary_name, "PROTON TORPEDO");
        assert_eq!(snap.hud.ammo, 2);

        sim.world.projectiles.clear();
        let mut press_q = InputState::default();
        press_q.set_key(Key::Q, true);
        sim.step(1.0 / 60.0, &press_q);
        let torps: Vec<&Projectile> = sim
            .world
            .projectiles
            .iter()
            .filter(|p| p.kind == ProjectileKind::ProtonTorpedo)
            .collect();
        assert_eq!(
            torps.len(),
            2,
            "Bomber [Q] must launch twin Proton Torpedo salvo"
        );
        for t in &torps {
            assert_eq!(t.damage, 190.0);
            assert_eq!(t.splash_radius, 14.0);
            assert_eq!(t.armor_multiplier_tank(), 2.0);
            assert_eq!(t.subsystem_multiplier(), 2.0);
        }
        const {
            assert!(PROTON_TORPEDO_HOMING_TURN_RATE < 1.45);
        }

        // 2. Direct Proton Torpedo deals 2.0x (380) to Hover Tank, Cruiser Subsystem, and Exterior Turret
        let idle = InputState::default();
        sim.world.projectiles.clear();
        let dt_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        let tank_pos = Vec3::new(120.0, sim.world.map.terrain_height(120.0, 0.0) + 1.45, 0.0);
        {
            let dt = &mut sim.world.hover_tanks[dt_idx];
            dt.alive = true;
            dt.position = tank_pos;
            dt.health = dt.max_health;
            dt.shield = dt.max_shield;
        }
        let tank_ehp_before =
            sim.world.hover_tanks[dt_idx].health + sim.world.hover_tanks[dt_idx].shield;
        sim.world.spawn_projectile(Projectile {
            position: tank_pos + Vec3::new(0.0, 1.4, -3.0),
            origin: tank_pos + Vec3::new(0.0, 1.4, -3.0),
            velocity: Vec3::new(0.0, 0.0, 245.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::ProtonTorpedo,
            owner_is_player: true,
            source: crate::world::ProjectileSource::SelfPlayer,
            damage: 190.0,
            splash_radius: 14.0,
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::new(1.85, 1.85, 3.6),
            color: [1.0, 0.72, 0.18, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let tank_dmg = tank_ehp_before
            - (sim.world.hover_tanks[dt_idx].health + sim.world.hover_tanks[dt_idx].shield);
        assert!(
            (tank_dmg - 380.0).abs() < 1.0,
            "Proton Torpedo must deal 2.0x (380) to Hover Tank, got {tank_dmg}"
        );

        // Cruiser Subsystem (Bridge = idx 1)
        sim.world.projectiles.clear();
        let sub_pos = sim.world.capital_ships[1].subsystem_world_pos(1);
        sim.world.capital_ships[1].subsystems[1].destroyed = false;
        let sub_hp_before = sim.world.capital_ships[1].subsystems[1].max_health;
        sim.world.capital_ships[1].subsystems[1].health = sub_hp_before;
        sim.world.spawn_projectile(Projectile {
            position: sub_pos + Vec3::new(0.0, 0.0, -3.0),
            origin: sub_pos + Vec3::new(0.0, 0.0, -3.0),
            velocity: Vec3::new(0.0, 0.0, 245.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::ProtonTorpedo,
            owner_is_player: true,
            source: crate::world::ProjectileSource::SelfPlayer,
            damage: 190.0,
            splash_radius: 14.0,
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::new(1.85, 1.85, 3.6),
            color: [1.0, 0.72, 0.18, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        let sub_dmg = sub_hp_before - sim.world.capital_ships[1].subsystems[1].health;
        assert!(
            (sub_dmg - 380.0).abs() < 1.0,
            "Proton Torpedo must deal 2.0x (380) to Capital Cruiser Subsystem, got {sub_dmg}"
        );

        // Exterior Auto-Turret (Heavy Turbolaser = 240 HP -> one-shot by 380 dmg!)
        sim.world.projectiles.clear();
        let tur_pos = sim.world.capital_ships[1].turret_world_pos(0)
            + sim.world.capital_ships[1].turret_world_normal(0) * 1.6;
        sim.world.capital_ships[1].turrets[0].destroyed = false;
        sim.world.capital_ships[1].turrets[0].kind = ExteriorTurretKind::HeavyTurbolaser;
        sim.world.capital_ships[1].turrets[0].health = 240.0;
        sim.world.spawn_projectile(Projectile {
            position: tur_pos + Vec3::new(0.0, 4.0, 0.0),
            origin: tur_pos + Vec3::new(0.0, 4.0, 0.0),
            velocity: Vec3::new(0.0, -245.0, 0.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::ProtonTorpedo,
            owner_is_player: true,
            source: crate::world::ProjectileSource::SelfPlayer,
            damage: 190.0,
            splash_radius: 14.0,
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::new(1.85, 1.85, 3.6),
            color: [1.0, 0.72, 0.18, 1.0],
            homing_target: None,
        });
        sim.step(1.0 / 60.0, &idle);
        assert!(
            sim.world.capital_ships[1].turrets[0].destroyed,
            "Single Proton Torpedo (190 * 2.0 = 380) must destroy a 240 HP exterior auto-turret"
        );
        let _ = combat::hit_confirm_pitch(0.5, false, false);
    }

    #[test]
    fn smart_spawning_pads_hangars_and_ai_squadrons() {
        let sim = Simulation::new(404);
        let van_hangar = sim
            .world
            .starfighters
            .iter()
            .find(|s| s.home_cruiser == Some(0))
            .expect("Vanguard cruiser hangar ship");
        let dom_hangar = sim
            .world
            .starfighters
            .iter()
            .find(|s| s.home_cruiser == Some(1))
            .expect("Dominion cruiser hangar ship");
        assert_eq!(van_hangar.class, FighterClass::Bomber);
        assert_eq!(dom_hangar.class, FighterClass::Interceptor);

        for f in &sim.world.starfighters {
            if f.pilot == PilotKind::Ai {
                match f.ai_role {
                    FighterAiRole::OrbitalDogfight => {
                        assert_eq!(f.class, FighterClass::Interceptor)
                    }
                    FighterAiRole::CruiserAssault => assert_eq!(f.class, FighterClass::Bomber),
                    FighterAiRole::GroundStrafe => assert!(matches!(
                        f.class,
                        FighterClass::Bomber | FighterClass::Striker
                    )),
                }
            }
        }
        assert_eq!(
            pad_fighter_class(Faction::Vanguard, 0),
            FighterClass::Striker
        );
        assert_eq!(
            pad_fighter_class(Faction::Vanguard, 1),
            FighterClass::Bomber
        );
        assert_eq!(
            pad_fighter_class(Faction::Dominion, 1),
            FighterClass::Interceptor
        );
    }

    #[test]
    fn procedural_attachments_emit_distinct_valid_instances() {
        let vt = HoverTank::new_parked(1, Faction::Vanguard, Vec3::ZERO, 0.0, None);
        let dt = HoverTank::new_parked(2, Faction::Dominion, Vec3::new(14.0, 0.0, 0.0), 0.0, None);

        let (mut vo, mut va, mut do_, mut da) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        emit_tank_class_attachments(
            &vt,
            vt.position,
            Quat::IDENTITY,
            Quat::IDENTITY,
            Quat::IDENTITY,
            0.0,
            1.2,
            [0.7, 0.84, 0.98, 1.0],
            1.0,
            &mut vo,
            &mut va,
        );
        emit_tank_class_attachments(
            &dt,
            dt.position,
            Quat::IDENTITY,
            Quat::IDENTITY,
            Quat::IDENTITY,
            0.0,
            1.2,
            [0.58, 0.44, 0.46, 1.0],
            1.0,
            &mut do_,
            &mut da,
        );
        assert!(!vo.is_empty() && !va.is_empty());
        assert!(!do_.is_empty() && !da.is_empty());
        assert!(validate_render_instances(&vo) && validate_render_instances(&va));
        assert!(validate_render_instances(&do_) && validate_render_instances(&da));
        assert_ne!(
            (vo.len(), va.len()),
            (do_.len(), da.len()),
            "M-4 Valkyrie and D-9 Ironclad must emit distinct procedural silhouettes"
        );

        let interceptor = Starfighter::new_parked_classed(
            10,
            Faction::Dominion,
            FighterClass::Interceptor,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
        );
        let striker = Starfighter::new_parked_classed(
            11,
            Faction::Vanguard,
            FighterClass::Striker,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
        );
        let bomber = Starfighter::new_parked_classed(
            12,
            Faction::Vanguard,
            FighterClass::Bomber,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
        );
        let (mut io, mut ia, mut so, mut sa, mut bo, mut ba) = (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        emit_fighter_class_attachments(&interceptor, Vec3::ZERO, 1.0, &mut io, &mut ia);
        emit_fighter_class_attachments(&striker, Vec3::ZERO, 1.0, &mut so, &mut sa);
        emit_fighter_class_attachments(&bomber, Vec3::ZERO, 1.0, &mut bo, &mut ba);
        assert!(!io.is_empty() && !ia.is_empty());
        assert!(so.is_empty() && sa.is_empty());
        assert!(!bo.is_empty() && !ba.is_empty());
        assert!(validate_render_instances(&io) && validate_render_instances(&ia));
        assert!(validate_render_instances(&bo) && validate_render_instances(&ba));
        assert_ne!((io.len(), ia.len()), (bo.len(), ba.len()));
    }

    #[test]
    #[ignore]
    fn capture_prd040_verification_pngs() {
        let out_dir = std::path::PathBuf::from("captures_prd040");
        std::fs::create_dir_all(&out_dir).expect("mkdir captures_prd040");
        let (w, h) = (1920u32, 1080u32);
        let aspect = (w as f32) / (h as f32);
        let mut renderer = crate::render::Renderer::new(w, h, true).expect("Metal renderer init");
        let base_sim = Simulation::new(42);
        let meshes = crate::procgen::build_all_meshes(&base_sim.world.map);
        renderer.upload_meshes(&meshes);

        // 1. Side-by-side M-4 VALKYRIE vs D-9 IRONCLAD Hover Tanks showcase
        {
            let mut sim = Simulation::new(42);
            sim.game_phase = GamePhase::Playing;
            sim.time = 1.2;
            let cp = sim.world.command_posts[sim.world.map.center_cp_idx()].position;
            let base_y = sim.world.ground_support_y(cp.x, cp.z);
            for t in sim.world.troopers.iter_mut().skip(1) {
                t.alive = false;
            }
            for s in &mut sim.world.starfighters {
                s.alive = false;
            }
            let vi = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.chassis_faction == Faction::Vanguard)
                .unwrap();
            let di = sim
                .world
                .hover_tanks
                .iter()
                .position(|t| t.chassis_faction == Faction::Dominion)
                .unwrap();
            let vx = cp.x + 7.4;
            let dx = cp.x - 7.4;
            let vz = cp.z - 16.0;
            let dz = cp.z - 16.0;
            let v_pos = Vec3::new(vx, sim.world.ground_support_y(vx, vz) + 1.45, vz);
            let d_pos = Vec3::new(dx, sim.world.ground_support_y(dx, dz) + 1.45, dz);
            {
                let v = &mut sim.world.hover_tanks[vi];
                v.alive = true;
                v.pilot = PilotKind::Player;
                v.faction = Faction::Vanguard;
                v.position = v_pos;
                v.yaw = -0.52;
                v.turret_yaw = -0.34;
                v.turret_pitch = 0.04;
                v.fire_cooldown = 0.0;
                v.muzzle_flash_timer = 0.0;
                v.boosting = true;
                sim.world.player_mut().in_tank_id = Some(v.id);
                sim.world.player_mut().position = v_pos;
            }
            {
                let d = &mut sim.world.hover_tanks[di];
                d.alive = true;
                d.pilot = PilotKind::Ai;
                d.faction = Faction::Dominion;
                d.position = d_pos;
                d.yaw = 0.52;
                d.turret_yaw = 0.34;
                d.turret_pitch = 0.04;
                d.fire_cooldown = 0.0;
                d.muzzle_flash_timer = 0.0;
                d.boosting = true;
            }
            sim.ground_lock.clear();

            let eye = Vec3::new(cp.x, base_y + 8.6, cp.z - 33.5);
            let target = Vec3::new(cp.x, base_y + 2.3, cp.z - 15.5);
            let tel = TelemetrySnapshot::default();
            let snap = sim.build_snapshot_with_override(
                &tel,
                aspect,
                Some(&crate::sim::CameraOverride {
                    eye,
                    target,
                    up: Vec3::Y,
                    fov_deg: 56.0,
                    reentry_intensity: 0.0,
                    speed_factor: 0.0,
                    damage_flash: 0.0,
                }),
            );
            renderer
                .render_to_png(&snap, &out_dir.join("tanks_faction_compare.png"))
                .expect("render tanks_faction_compare.png");
        }

        // 2. Heavy ARC BOMBER firing Twin Proton Torpedoes alongside Interceptors in orbit
        {
            let mut sim = Simulation::new(42);
            sim.game_phase = GamePhase::Playing;
            sim.time = 1.4;
            let cruiser_pos = sim.world.capital_ships[1].position;
            let anchor = cruiser_pos + Vec3::new(0.0, 48.0, 420.0);
            let to_cruiser = (cruiser_pos - anchor).normalize_or_zero();
            let yaw = (-to_cruiser.x).atan2(-to_cruiser.z);
            let pitch = to_cruiser.y.asin();
            let fwd_rot = Quat::from_euler_yxz(yaw, pitch, -0.14);
            let right = fwd_rot.right();
            let fwd = fwd_rot.forward();
            let up = fwd_rot.up();

            // Place player ARC BOMBER centered foreground
            let b_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| s.faction == Faction::Vanguard && s.class == FighterClass::Bomber)
                .unwrap();
            let i1_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| {
                    s.faction == Faction::Vanguard && s.class == FighterClass::Interceptor
                })
                .unwrap();
            let i2_idx = sim
                .world
                .starfighters
                .iter()
                .position(|s| {
                    s.faction == Faction::Dominion && s.class == FighterClass::Interceptor
                })
                .unwrap();

            for (idx, s) in sim.world.starfighters.iter_mut().enumerate() {
                s.alive = idx == b_idx || idx == i1_idx || idx == i2_idx;
            }
            {
                let b = &mut sim.world.starfighters[b_idx];
                b.pilot = PilotKind::Player;
                b.position = anchor;
                b.rotation = fwd_rot;
                b.yaw = yaw;
                b.pitch = pitch;
                b.roll = -0.14;
                b.throttle = 0.92;
                b.speed = 138.0;
                b.boosting = true;
                b.velocity = fwd * 138.0;
                b.missile_cooldown = 0.0;
                b.locked_target = Some(crate::world::LockTarget::CruiserSubsystem(1, 0));
                b.missile_lock = 1.0;
                sim.world.player_mut().in_ship_id = Some(b.id);
                sim.world.player_mut().position = anchor;
            }
            {
                let esc = &mut sim.world.starfighters[i1_idx];
                esc.pilot = PilotKind::Ai;
                esc.position = anchor - right * 14.5 + up * 4.5 + fwd * 8.0;
                esc.rotation = Quat::from_euler_yxz(yaw + 0.08, pitch, -0.35);
                esc.throttle = 1.0;
                esc.boosting = true;
            }
            {
                let foe = &mut sim.world.starfighters[i2_idx];
                foe.pilot = PilotKind::Ai;
                foe.position = anchor + right * 15.0 + up * 5.2 + fwd * 18.0;
                foe.rotation = Quat::from_euler_yxz(yaw + PI - 0.35, -pitch * 0.4, 0.42);
                foe.throttle = 1.0;
                foe.boosting = true;
            }

            // Spawn Twin Proton Torpedo salvo surging straight out of the Bomber's underwing pods!
            sim.world.projectiles.clear();
            for &side in &[-4.2f32, 4.2] {
                for &(dist, sc) in &[(13.0f32, 1.25f32), (38.0, 1.35)] {
                    let p = anchor + right * side - up * 0.95 + fwd * dist;
                    sim.world.spawn_projectile(Projectile {
                        position: p,
                        origin: anchor,
                        velocity: fwd * 245.0,
                        faction: Faction::Vanguard,
                        kind: ProjectileKind::ProtonTorpedo,
                        owner_is_player: true,
                        source: crate::world::ProjectileSource::SelfPlayer,
                        damage: 190.0,
                        splash_radius: 14.0,
                        ttl: 4.5,
                        max_ttl: 4.5,
                        scale: Vec3::new(sc, sc, sc * 2.2),
                        color: [1.0, 0.58, 0.14, 1.0],
                        homing_target: Some(crate::world::LockTarget::CruiserSubsystem(1, 0)),
                    });
                }
            }

            let eye = anchor - fwd * 20.0 + right * 6.5 - up * 3.8;
            let target = anchor + fwd * 24.0 - up * 0.5;
            let tel = TelemetrySnapshot::default();
            let snap = sim.build_snapshot_with_override(
                &tel,
                aspect,
                Some(&crate::sim::CameraOverride {
                    eye,
                    target,
                    up: Vec3::Y,
                    fov_deg: 62.0,
                    reentry_intensity: 0.0,
                    speed_factor: 0.55,
                    damage_flash: 0.0,
                }),
            );
            renderer
                .render_to_png(&snap, &out_dir.join("bomber_proton_torpedo.png"))
                .expect("render bomber_proton_torpedo.png");
        }
    }
}
