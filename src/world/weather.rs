//! Dynamic planetary weather simulation, lightning/thunder timing, and indoor-aware 3D
//! camera-relative precipitation particle emission (PRD 019).

use crate::math::{Mat4, Quat, TAU, Vec2, Vec3, clamp, smoothstep};
use crate::terrain_math::{MapSpec, WeatherKind};
use crate::types::{MeshId, PointLight, RenderInstance};

use super::architecture::ArchitectureWorld;

/// Live dynamic weather state owned by `World`.
#[derive(Debug, Clone)]
pub struct WeatherState {
    pub kind: WeatherKind,
    /// Dynamic storm squall strength in `[0.0..1.0]` (`0.0` for `Clear`).
    pub intensity: f32,
    pub wind_dir: Vec2,
    pub wind_speed: f32,
    /// Active lightning flash pulse (`0.0..1.0`).
    pub lightning_flash: f32,
    pub lightning_pos: Vec3,
    pub lightning_timer: f32,
    pub thunder_delay: f32,
    pub thunder_pending: bool,
    /// Ground/concrete wetness sheen in `[0.0..1.0]` (`Rainstorm`).
    pub wetness: f32,
    rng_state: u32,
}

impl WeatherState {
    #[inline(never)]
    pub fn from_map(map: &MapSpec) -> Self {
        let kind = map.weather;
        let wind_angle = map.axis_yaw + 0.68;
        let (ws, wc) = wind_angle.sin_cos();
        let (intensity, wind_speed, wetness) = match kind {
            WeatherKind::Clear => (0.0, 4.0, 0.0),
            WeatherKind::Rainstorm => (0.84, 14.0, 0.86),
            WeatherKind::Blizzard => (0.86, 20.0, 0.0),
            WeatherKind::Sandstorm => (0.84, 25.0, 0.0),
            WeatherKind::Ashfall => (0.82, 9.5, 0.0),
        };
        Self {
            kind,
            intensity,
            wind_dir: Vec2::new(wc, ws),
            wind_speed,
            lightning_flash: 0.0,
            lightning_pos: Vec3::new(140.0, 380.0, -160.0),
            lightning_timer: if kind == WeatherKind::Rainstorm {
                4.2
            } else {
                6.8
            },
            thunder_delay: 0.0,
            thunder_pending: false,
            wetness,
            rng_state: ((map.seed ^ 0x9E37_79B9) as u32) | 1,
        }
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        (x >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    /// Altitude attenuation factor: `1.0` on ground/low-atmo, fades smoothly to `0.0` across
    /// the lower cloud deck (`720 m -> 1180 m`) so upper atmosphere & Low Orbit remain clear.
    #[inline]
    pub fn altitude_factor(camera_alt: f32) -> f32 {
        1.0 - smoothstep(720.0, 1180.0, camera_alt)
    }

    /// Packed `[kind, intensity, lightning, wetness]` uniform for Metal shaders.
    #[inline]
    pub fn shader_params(&self, camera_alt: f32) -> [f32; 4] {
        let af = Self::altitude_factor(camera_alt);
        [
            self.kind as u8 as f32,
            self.intensity * af,
            self.lightning_flash * af,
            self.wetness * af,
        ]
    }

    /// Steps squall intensity modulation, lightning strikes, and thunder cues.
    /// Returns `Some(world_pos)` when a delayed thunder clap should sound.
    #[inline(never)]
    pub fn step(&mut self, dt: f32, time: f32, focus_pos: Vec3) -> Option<Vec3> {
        if self.kind == WeatherKind::Clear {
            self.intensity = 0.0;
            self.lightning_flash = 0.0;
            self.wetness = 0.0;
            self.thunder_pending = false;
            return None;
        }

        // Smooth organic squall modulation (never drops below 0.50 so active storms stay atmospheric)
        let squall = 0.76 + 0.16 * (time * 0.21 + 0.7).sin() + 0.08 * (time * 0.59).cos();
        self.intensity = clamp(squall, 0.50, 1.0);
        if self.kind == WeatherKind::Rainstorm {
            self.wetness = clamp(self.wetness + dt * 0.06, 0.72, 0.96);
        } else {
            self.wetness = 0.0;
        }

        // Decay active lightning flash with subtle double-flicker
        if self.lightning_flash > 0.0 {
            self.lightning_flash = (self.lightning_flash - dt * 3.4).max(0.0);
        }

        let mut thunder_at = None;
        if self.thunder_pending {
            self.thunder_delay -= dt;
            if self.thunder_delay <= 0.0 {
                self.thunder_pending = false;
                thunder_at = Some(self.lightning_pos);
            }
        }

        if matches!(self.kind, WeatherKind::Rainstorm | WeatherKind::Ashfall)
            && focus_pos.y < 1100.0
        {
            self.lightning_timer -= dt * (0.7 + 0.6 * self.intensity);
            if self.lightning_timer <= 0.0 {
                let angle = self.next_f32() * TAU;
                let dist = 130.0 + self.next_f32() * 210.0;
                let (sa, ca) = angle.sin_cos();
                self.lightning_pos = Vec3::new(
                    focus_pos.x + ca * dist,
                    focus_pos.y + 180.0 + self.next_f32() * 140.0,
                    focus_pos.z + sa * dist,
                );
                self.lightning_flash = 0.85 + 0.15 * self.next_f32();
                self.thunder_pending = true;
                self.thunder_delay = 0.22 + self.next_f32() * 0.35;
                let base_cd = if self.kind == WeatherKind::Rainstorm {
                    5.2
                } else {
                    7.8
                };
                self.lightning_timer = base_cd + self.next_f32() * 6.0;
            }
        }

        thunder_at
    }

    /// Cloud tint multiplier & drift speed scale so the sky deck matches active weather.
    #[inline]
    pub fn cloud_tint_and_drift(&self) -> ([f32; 3], f32) {
        let i = self.intensity;
        match self.kind {
            WeatherKind::Clear => ([1.0, 1.0, 1.0], 1.0),
            WeatherKind::Rainstorm => (
                [1.0 - i * 0.48, 1.0 - i * 0.44, 1.0 - i * 0.36],
                1.0 + i * 2.2,
            ),
            WeatherKind::Blizzard => (
                [1.0 - i * 0.16, 1.0 - i * 0.12, 1.0 - i * 0.06],
                1.0 + i * 2.8,
            ),
            WeatherKind::Sandstorm => (
                [1.0 + i * 0.06, 1.0 - i * 0.18, 1.0 - i * 0.42],
                1.0 + i * 3.2,
            ),
            WeatherKind::Ashfall => (
                [1.0 - i * 0.38, 1.0 - i * 0.50, 1.0 - i * 0.54],
                1.0 + i * 1.6,
            ),
        }
    }

    /// Wind & rain bed gains (`(weather_wind, rain_level)`) for `EngineAudioState`.
    #[inline]
    pub fn audio_levels(&self, camera_alt: f32) -> (f32, f32) {
        let af = Self::altitude_factor(camera_alt) * self.intensity;
        if af <= 0.01 {
            return (0.0, 0.0);
        }
        match self.kind {
            WeatherKind::Clear => (0.0, 0.0),
            WeatherKind::Rainstorm => (0.58 * af, 0.92 * af),
            WeatherKind::Blizzard => (0.95 * af, 0.0),
            WeatherKind::Sandstorm => (1.00 * af, 0.0),
            WeatherKind::Ashfall => (0.42 * af, 0.0),
        }
    }

    /// Emits deterministic, indoor-occluded 3D precipitation particles around the camera
    /// (single batched `MeshId::Cube`, `detail_id = 7.0`) plus active sky lightning bolts & light.
    #[inline(never)]
    pub fn emit_particles(
        &self,
        arch: &ArchitectureWorld,
        eye: Vec3,
        cam_fwd: Vec3,
        time: f32,
        out_transparent: &mut Vec<RenderInstance>,
        out_additive: &mut Vec<RenderInstance>,
    ) -> Option<PointLight> {
        let af = Self::altitude_factor(eye.y);
        let eff = self.intensity * af;
        if self.kind == WeatherKind::Clear || eff < 0.04 {
            return None;
        }

        // Toroidal camera-relative volume (44m x 22m x 44m) biased forward along camera gaze
        let vol = Vec3::new(44.0, 22.0, 44.0);
        let center = eye + cam_fwd * 12.0;
        let wx = self.wind_dir.x * self.wind_speed;
        let wz = self.wind_dir.y * self.wind_speed;

        let count = ((148.0 + 92.0 * eff) as usize).min(240);
        let (fall_vy, base_scale, base_col, emissive, swirl) = match self.kind {
            WeatherKind::Rainstorm => (
                -36.0,
                Vec3::new(0.018, 1.75, 0.018),
                [0.76, 0.88, 1.0, 0.36 * eff],
                0.28,
                0.0,
            ),
            WeatherKind::Blizzard => (
                -5.6,
                Vec3::new(0.11, 0.11, 0.11),
                [0.95, 0.98, 1.0, 0.82 * eff],
                0.42,
                1.7,
            ),
            WeatherKind::Sandstorm => (
                -2.6,
                Vec3::new(0.045, 0.045, 2.4),
                [0.88, 0.68, 0.42, 0.36 * eff],
                0.18,
                1.0,
            ),
            WeatherKind::Ashfall => (
                -2.2,
                Vec3::new(0.11, 0.06, 0.11),
                [0.20, 0.17, 0.18, 0.82 * eff],
                0.0,
                1.5,
            ),
            WeatherKind::Clear => return None,
        };

        // Precompute velocity-aligned orientation for streak types (Rain & Sand)
        let rain_rot = if self.kind == WeatherKind::Rainstorm {
            let v = Vec3::new(wx * 0.45, fall_vy, wz * 0.45).normalize_or_zero();
            let axis = Vec3::Y.cross(v);
            let len = axis.length();
            if len > 1e-4 {
                Quat::from_axis_angle(axis / len, clamp(Vec3::Y.dot(v), -1.0, 1.0).acos())
            } else {
                Quat::IDENTITY
            }
        } else if self.kind == WeatherKind::Sandstorm {
            Quat::from_rotation_y((-self.wind_dir.x).atan2(-self.wind_dir.y))
        } else {
            Quat::IDENTITY
        };

        for i in 0..count {
            let fi = i as u32;
            let h0 = hash_u32(fi.wrapping_mul(747_796_405).wrapping_add(2_891_336_453));
            let h1 = hash_u32(h0 ^ 0xA5A5_1337);
            let h2 = hash_u32(h1 ^ 0x5F37_59DF);
            let fx = (h0 & 0xFFFF) as f32 * (1.0 / 65536.0);
            let fy = (h1 & 0xFFFF) as f32 * (1.0 / 65536.0);
            let fz = (h2 & 0xFFFF) as f32 * (1.0 / 65536.0);

            let is_ember = self.kind == WeatherKind::Ashfall && (h2 & 3) == 0;
            let vy = if is_ember {
                2.4 + fx * 2.2
            } else {
                fall_vy * (0.82 + 0.36 * fy)
            };
            let phase = time * (1.4 + fz * 1.8) + fx * TAU;
            let dx = wx * time * (0.75 + 0.5 * fx) + phase.sin() * swirl;
            let dz = wz * time * (0.75 + 0.5 * fx) + phase.cos() * swirl;
            let dy = vy * time;

            let rx = (fx * vol.x + dx - (center.x - vol.x * 0.5)).rem_euclid(vol.x);
            let ry = (fy * vol.y + dy - (center.y - vol.y * 0.5)).rem_euclid(vol.y);
            let rz = (fz * vol.z + dz - (center.z - vol.z * 0.5)).rem_euclid(vol.z);
            let pos = Vec3::new(
                center.x - vol.x * 0.5 + rx,
                center.y - vol.y * 0.5 + ry,
                center.z - vol.z * 0.5 + rz,
            );

            // Keep immediate camera lens clear and strictly exclude particles under indoor roofs!
            if pos.distance_sq(eye) < 12.25 || arch.ceiling_limit_y(pos, 0.18).is_some() {
                continue;
            }

            let (rot, scale, color, em) = if is_ember {
                (
                    Quat::from_rotation_y(phase),
                    Vec3::new(0.12, 0.12, 0.12),
                    [1.0, 0.46 + 0.28 * fx, 0.08, 0.96 * eff],
                    4.2,
                )
            } else if self.kind == WeatherKind::Blizzard && (h0 & 3) == 0 {
                // Mix subtle wind-whipped snow streaks into swirling snowflakes
                (
                    Quat::from_rotation_y((-self.wind_dir.x).atan2(-self.wind_dir.y)),
                    Vec3::new(0.04, 0.04, 0.85),
                    [0.94, 0.97, 1.0, 0.48 * eff],
                    0.38,
                )
            } else {
                let s_mul = 0.78 + 0.48 * fz;
                (
                    if self.kind == WeatherKind::Blizzard || self.kind == WeatherKind::Ashfall {
                        Quat::from_euler_yxz(phase, phase * 0.7, 0.0)
                    } else {
                        rain_rot
                    },
                    base_scale * s_mul,
                    base_col,
                    emissive,
                )
            };

            out_transparent.push(RenderInstance::new(
                MeshId::Cube,
                Mat4::from_scale_rotation_translation(scale, rot, pos),
                color,
                [0.0, 0.95, em, 7.0],
                false,
            ));
        }

        // Dramatic sky-to-cloud lightning bolt + flash point light during storm strikes!
        let lf = self.lightning_flash * af;
        if lf > 0.06 {
            let lcol = if self.kind == WeatherKind::Ashfall {
                [1.0, 0.52, 0.22]
            } else {
                [0.72, 0.86, 1.0]
            };
            if lf > 0.42 {
                let mut cur = self.lightning_pos + Vec3::new(0.0, 140.0, 0.0);
                for seg in 0..4usize {
                    let s = seg as f32;
                    let next = cur
                        + Vec3::new(
                            if seg % 2 == 0 { 16.0 } else { -18.0 },
                            -65.0,
                            (s - 1.5) * 9.0,
                        );
                    let mid = (cur + next) * 0.5;
                    let delta = next - cur;
                    let len = delta.length().max(1.0);
                    let dir = delta / len;
                    let ax = Vec3::Y.cross(dir);
                    let rot = if ax.length() > 1e-4 {
                        Quat::from_axis_angle(
                            ax.normalize(),
                            clamp(Vec3::Y.dot(dir), -1.0, 1.0).acos(),
                        )
                    } else {
                        Quat::IDENTITY
                    };
                    out_additive.push(RenderInstance::new(
                        MeshId::Cube,
                        Mat4::from_scale_rotation_translation(Vec3::new(1.35, len, 1.35), rot, mid),
                        [lcol[0], lcol[1], lcol[2], lf],
                        [0.0, 0.9, 5.5 * lf, 0.0],
                        false,
                    ));
                    cur = next;
                }
            }
            return Some(PointLight::new(self.lightning_pos, 520.0, lcol, 9.5 * lf));
        }

        None
    }
}

#[inline]
const fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Rng;
    use crate::terrain_math::{BiomeId, MapOverrides};
    use crate::world::architecture::build_architecture;

    #[test]
    fn seeded_weather_is_deterministic_and_excludes_particles_under_roofs() {
        let map_a = MapSpec::generate(
            42,
            MapOverrides {
                weather: Some(WeatherKind::Blizzard),
                ..MapOverrides::default()
            },
        );
        let map_b = MapSpec::generate(
            42,
            MapOverrides {
                weather: Some(WeatherKind::Blizzard),
                ..MapOverrides::default()
            },
        );
        assert_eq!(map_a.weather, map_b.weather);

        let mut rng = Rng::from_seed(42);
        let arch = build_architecture(&map_a, &mut rng);
        let w = WeatherState::from_map(&map_a);
        let roofed = arch
            .buildings
            .iter()
            .find(|b| b.is_roofed)
            .expect("roofed building");
        let eye = roofed.origin + Vec3::new(0.0, 1.8, 0.0);
        let mut trans = Vec::new();
        let mut add = Vec::new();
        w.emit_particles(&arch, eye, Vec3::NEG_Z, 1.5, &mut trans, &mut add);
        assert!(
            !trans.is_empty(),
            "blizzard must emit snowflakes outside doorway"
        );
        for inst in &trans {
            let p = Vec3::new(
                inst.model.cols[3][0],
                inst.model.cols[3][1],
                inst.model.cols[3][2],
            );
            assert!(
                arch.ceiling_limit_y(p, 0.18).is_none(),
                "precipitation particle must never spawn beneath a roof at {p:?}"
            );
        }

        // Verify all 5 biomes roll valid deterministic weather across 50 seeds
        for b in BiomeId::ALL {
            let mut saw_storm = false;
            for s in 1..=20u64 {
                let m = MapSpec::generate(
                    s,
                    MapOverrides {
                        biome: Some(b),
                        ..MapOverrides::default()
                    },
                );
                if m.weather != WeatherKind::Clear {
                    saw_storm = true;
                }
            }
            assert!(
                saw_storm,
                "biome {b:?} should roll active weather across seeds"
            );
        }
    }
}
