use crate::math::{PI, Vec3, clamp, lerp, smoothstep};
use crate::types::Faction;

/// Half-extent of the active ground battlefield (`2400m x 2400m`).
pub const BATTLEFIELD_HALF_EXTENT: f32 = 1200.0;
/// Outer radius of the sculpted terrain apron curving toward the planet horizon.
pub const TERRAIN_OUTER_RADIUS: f32 = 5600.0;
/// Altitude band of the volumetric cloud deck.
pub const CLOUD_DECK_MIN_Y: f32 = 900.0;
pub const CLOUD_DECK_MAX_Y: f32 = 1700.0;
/// Altitude where low orbit begins and orbital cruisers patrol.
pub const ORBIT_START_Y: f32 = 3000.0;
pub const CRUISER_ALTITUDE_Y: f32 = 3600.0;
pub const ORBIT_CEILING_Y: f32 = 5500.0;

#[derive(Debug, Clone, Copy)]
pub struct CommandPostSpec {
    pub id: usize,
    pub name: &'static str,
    pub x: f32,
    pub z: f32,
    pub target_height: f32,
    pub flat_radius: f32,
    pub initial_faction: Faction,
}

#[derive(Debug, Clone, Copy)]
pub struct LandingPadSpec {
    pub id: usize,
    pub name: &'static str,
    pub x: f32,
    pub z: f32,
    pub target_height: f32,
    pub yaw: f32,
    pub radius: f32,
    pub owner_cp: usize,
}

/// The 5 ground Command Posts forming the Battlefront canyon/citadel battlefield.
pub const fn command_post_coords() -> [CommandPostSpec; 5] {
    [
        CommandPostSpec {
            id: 0,
            name: "VANGUARD FORWARD BASE",
            x: 0.0,
            z: -680.0,
            target_height: 24.0,
            flat_radius: 74.0,
            initial_faction: Faction::Vanguard,
        },
        CommandPostSpec {
            id: 1,
            name: "WEST CANYON OUTPOST",
            x: -520.0,
            z: -140.0,
            target_height: 44.0,
            flat_radius: 56.0,
            initial_faction: Faction::Vanguard,
        },
        CommandPostSpec {
            id: 2,
            name: "CENTRAL CITADEL",
            x: 0.0,
            z: 0.0,
            target_height: 58.0,
            flat_radius: 68.0,
            initial_faction: Faction::Neutral,
        },
        CommandPostSpec {
            id: 3,
            name: "EAST MESA BATTERY",
            x: 520.0,
            z: 140.0,
            target_height: 44.0,
            flat_radius: 56.0,
            initial_faction: Faction::Dominion,
        },
        CommandPostSpec {
            id: 4,
            name: "DOMINION GARRISON",
            x: 0.0,
            z: 680.0,
            target_height: 24.0,
            flat_radius: 74.0,
            initial_faction: Faction::Dominion,
        },
    ]
}

/// Dedicated starfighter landing pads flattened cleanly into the terrain.
pub const fn landing_pad_coords() -> [LandingPadSpec; 6] {
    [
        LandingPadSpec {
            id: 0,
            name: "VANGUARD PAD ALPHA",
            x: -66.0,
            z: -735.0,
            target_height: 24.0,
            yaw: 0.0,
            radius: 26.0,
            owner_cp: 0,
        },
        LandingPadSpec {
            id: 1,
            name: "VANGUARD PAD BRAVO",
            x: 66.0,
            z: -735.0,
            target_height: 24.0,
            yaw: 0.0,
            radius: 26.0,
            owner_cp: 0,
        },
        LandingPadSpec {
            id: 2,
            name: "WEST OUTPOST PAD",
            x: -585.0,
            z: -190.0,
            target_height: 44.0,
            yaw: 0.65,
            radius: 24.0,
            owner_cp: 1,
        },
        LandingPadSpec {
            id: 3,
            name: "EAST MESA PAD",
            x: 585.0,
            z: 190.0,
            target_height: 44.0,
            yaw: PI + 0.65,
            radius: 24.0,
            owner_cp: 3,
        },
        LandingPadSpec {
            id: 4,
            name: "DOMINION PAD ALPHA",
            x: -66.0,
            z: 735.0,
            target_height: 24.0,
            yaw: PI,
            radius: 26.0,
            owner_cp: 4,
        },
        LandingPadSpec {
            id: 5,
            name: "DOMINION PAD BRAVO",
            x: 66.0,
            z: 735.0,
            target_height: 24.0,
            yaw: PI,
            radius: 26.0,
            owner_cp: 4,
        },
    ]
}

/// Fast deterministic smooth value-like trigonometric fBM (zero heap allocations, `C^inf`).
#[inline(never)]
fn analytical_fbm(x: f32, z: f32) -> f32 {
    let mut sum = 0.0f32;
    let mut amp = 0.52f32;
    let mut freq = 0.0022f32;
    let mut px = x;
    let mut pz = z;

    for i in 0..4 {
        let phase = (i as f32) * 1.73;
        let n1 = (px * freq + phase).sin() * (pz * freq * 0.91 - phase * 0.6).cos();
        let n2 = ((px + pz) * freq * 0.71 + phase * 1.3).cos()
            * ((px - pz) * freq * 0.63 + phase * 0.4).sin();
        sum += (0.55 * n1 + 0.45 * n2) * amp;
        // Rotate domain slightly between octaves to eliminate grid artifacts
        let nx = 0.8 * px - 0.6 * pz;
        let nz = 0.6 * px + 0.8 * pz;
        px = nx;
        pz = nz;
        freq *= 2.08;
        amp *= 0.48;
    }
    sum
}

/// Ridged canyon noise in `[0.0, 1.0]`.
#[inline(never)]
fn canyon_ridge(x: f32, z: f32) -> f32 {
    let a = (x * 0.0026 + (z * 0.0019).sin() * 1.1).sin().abs();
    let b = (z * 0.0021 - (x * 0.0017).cos() * 0.9).cos().abs();
    let r = 1.0 - (0.55 * a + 0.45 * b);
    r * r
}

/// Deterministic analytical heightfield shared identically by `procgen` and `world`/`sim`.
#[inline(never)]
pub fn terrain_height(x: f32, z: f32) -> f32 {
    let dist_center = (x * x + z * z).sqrt();

    // 1. Base undulating canyon terrain + terraced rock ridges
    let fbm = analytical_fbm(x, z);
    let ridge = canyon_ridge(x, z);
    let mut h = 18.0 + fbm * 26.0 + ridge * 38.0;

    // 2. Sculpt dramatic flanking canyon walls/mesas on West & East sides of the central valley
    let valley_curve_x = x - (z * 0.0032).sin() * 95.0;
    let wall_factor = smoothstep(140.0, 480.0, valley_curve_x.abs());
    let mesa_height = 46.0 + 34.0 * ridge + 18.0 * ((z * 0.0045).cos() * 0.5 + 0.5);
    h += wall_factor * mesa_height;

    // 3. Carve clean central valley approaches running N-S between the two main bases
    let main_corridor = 1.0 - smoothstep(70.0, 210.0, valley_curve_x.abs());
    let corridor_z_mask =
        smoothstep(155.0, 260.0, z.abs()) * (1.0 - smoothstep(660.0, 920.0, z.abs()));
    h = lerp(h, 20.0 + fbm * 7.0, main_corridor * corridor_z_mask * 0.78);

    // 4. Sculpt the Central Citadel raised mesa plateau with N/S assault ramps
    let citadel_r = dist_center;
    let citadel_mound = 1.0 - smoothstep(68.0, 175.0, citadel_r);
    // Gentle ramped causeways along X ~ 0 (North & South)
    let ramp_mask = (1.0 - smoothstep(26.0, 62.0, x.abs()))
        * smoothstep(64.0, 90.0, z.abs())
        * (1.0 - smoothstep(170.0, 225.0, z.abs()));
    let ramp_t = 1.0 - smoothstep(68.0, 215.0, z.abs());
    h = lerp(h, 58.0, citadel_mound);
    h = lerp(h, lerp(22.0, 58.0, ramp_t), ramp_mask * 0.85);

    // 5. Dramatic outer mountain ring framing the battlefield (r = 1050m .. 2200m)
    let outer_ring =
        smoothstep(980.0, 1480.0, dist_center) * (1.0 - smoothstep(2050.0, 2900.0, dist_center));
    let mountain_peaks = 115.0 + 130.0 * canyon_ridge(x * 0.85, z * 0.85) + 45.0 * fbm;
    h += outer_ring * mountain_peaks;

    // 6. Smooth planetary curvature dropoff across the far outer apron (r > 1900m)
    if dist_center > 1900.0 {
        let over = dist_center - 1900.0;
        let curvature_drop = (over * over) * 0.000048;
        h -= curvature_drop;
    }

    // 7. Flatten Command Post plateaus cleanly (zero floating/clipping structures)
    for cp in command_post_coords() {
        let dx = x - cp.x;
        let dz = z - cp.z;
        let d = (dx * dx + dz * dz).sqrt();
        let blend = 1.0 - smoothstep(cp.flat_radius, cp.flat_radius + 58.0, d);
        if blend > 0.0 {
            h = lerp(h, cp.target_height, blend);
        }
    }

    // 8. Flatten Starfighter Landing Pads strictly level
    for pad in landing_pad_coords() {
        let dx = x - pad.x;
        let dz = z - pad.z;
        let d = (dx * dx + dz * dz).sqrt();
        let blend = 1.0 - smoothstep(pad.radius, pad.radius + 26.0, d);
        if blend > 0.0 {
            h = lerp(h, pad.target_height, blend);
        }
    }

    h
}

/// Surface unit normal of the analytical terrain heightfield at `(x, z)`.
#[inline(never)]
pub fn terrain_normal(x: f32, z: f32) -> Vec3 {
    let eps = 0.75;
    let h_l = terrain_height(x - eps, z);
    let h_r = terrain_height(x + eps, z);
    let h_d = terrain_height(x, z - eps);
    let h_u = terrain_height(x, z + eps);
    Vec3::new(h_l - h_r, 2.0 * eps, h_d - h_u).normalize_or_zero()
}

/// Returns normalized terrain surface biome weights `[valley_dust, canyon_rock, highland_basalt, pad_concrete]`.
#[inline(never)]
pub fn terrain_biome_weights(x: f32, z: f32) -> [f32; 4] {
    let h = terrain_height(x, z);
    let n = terrain_normal(x, z);
    let slope = 1.0 - clamp(n.y, 0.0, 1.0);

    let mut concrete = 0.0f32;
    for cp in command_post_coords() {
        let d = ((x - cp.x).powi(2) + (z - cp.z).powi(2)).sqrt();
        concrete = concrete.max(1.0 - smoothstep(cp.flat_radius * 0.65, cp.flat_radius, d));
    }
    for pad in landing_pad_coords() {
        let d = ((x - pad.x).powi(2) + (z - pad.z).powi(2)).sqrt();
        concrete = concrete.max(1.0 - smoothstep(pad.radius * 0.85, pad.radius + 4.0, d));
    }

    let rock = smoothstep(0.12, 0.36, slope);
    let highland = smoothstep(60.0, 130.0, h) * (1.0 - rock * 0.5);
    let dust = (1.0 - rock) * (1.0 - highland) * (1.0 - concrete);

    let sum = (dust + rock + highland + concrete).max(1e-5);
    [dust / sum, rock / sum, highland / sum, concrete / sum]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_posts_sit_on_flat_level_plateaus() {
        for cp in command_post_coords() {
            let center_h = terrain_height(cp.x, cp.z);
            assert!(
                (center_h - cp.target_height).abs() < 0.05,
                "CP {} height {} != expected {}",
                cp.name,
                center_h,
                cp.target_height
            );

            // Sample ring well inside the flat radius
            let r = cp.flat_radius * 0.6;
            for angle_idx in 0..8 {
                let a = (angle_idx as f32) * (crate::math::TAU / 8.0);
                let sample_h = terrain_height(cp.x + a.cos() * r, cp.z + a.sin() * r);
                assert!(
                    (sample_h - cp.target_height).abs() < 0.25,
                    "CP {} plateau uneven at offset: {} vs {}",
                    cp.name,
                    sample_h,
                    cp.target_height
                );
            }

            let normal = terrain_normal(cp.x, cp.z);
            assert!(
                normal.y > 0.99,
                "CP {} normal not upright: {:?}",
                cp.name,
                normal
            );
        }
    }

    #[test]
    fn landing_pads_are_strictly_level() {
        for pad in landing_pad_coords() {
            let h0 = terrain_height(pad.x, pad.z);
            assert!(
                (h0 - pad.target_height).abs() < 0.05,
                "Pad {} height mismatch: {} vs {}",
                pad.name,
                h0,
                pad.target_height
            );
            let h_edge = terrain_height(pad.x + pad.radius * 0.75, pad.z);
            assert!(
                (h_edge - pad.target_height).abs() < 0.1,
                "Pad {} edge uneven: {} vs {}",
                pad.name,
                h_edge,
                pad.target_height
            );
        }
    }

    #[test]
    fn terrain_is_finite_and_has_dramatic_relief() {
        let mut min_h = f32::INFINITY;
        let mut max_h = f32::NEG_INFINITY;
        for xi in -12..=12 {
            for zi in -12..=12 {
                let x = (xi as f32) * 100.0;
                let z = (zi as f32) * 100.0;
                let h = terrain_height(x, z);
                assert!(h.is_finite());
                min_h = min_h.min(h);
                max_h = max_h.max(h);
                let n = terrain_normal(x, z);
                assert!(n.y > 0.0 && (n.length() - 1.0).abs() < 1e-3);
            }
        }
        assert!(
            max_h - min_h > 60.0,
            "expected dramatic canyon relief > 60m, got {}..{}",
            min_h,
            max_h
        );
    }

    #[test]
    fn outer_apron_curves_downward_for_planetary_horizon() {
        let edge_h = terrain_height(4800.0, 0.0);
        assert!(
            edge_h < -100.0,
            "expected horizon curvature drop, got {}",
            edge_h
        );
    }
}
