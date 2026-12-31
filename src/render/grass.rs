//! Camera-centered chunk-ring GPU-instanced grass and ground-cover field (PRD 044).
//!
//! - Uses a toroidal `9x9` ring of `28 m` chunks (`252 m x 252 m`, guaranteed `>= 112 m`
//!   radius around the camera) rebuilt ONLY when the camera crosses a chunk boundary or the
//!   world map changes.
//! - All CPU storage (instance pool + per-chunk build scratch) is preallocated once at
//!   construction: zero heap allocations during steady-state updates or chunk rebuilds.
//! - Density is driven by `terrain_math::perlin2d` / `fbm2d` plus slope & elevation rules,
//!   with strict exclusions for steep slopes, water/lava, concrete pads, CP rings, roads,
//!   buildings, static structures, Indoor mode, and altitudes above `300 m`.

use crate::math::{Mat4, Quat, TAU, Vec2, Vec3, clamp, lerp, smoothstep};
use crate::procgen::grass::{GRASS_MESH_COUNT, GrassMeshKind};
use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype, MapSize, fbm2d, perlin2d};
use crate::world::World;

/// World-space chunk edge length in metres (`24..32 m` range).
pub const CHUNK_SIZE: f32 = 30.0;
/// Half-width of the square chunk ring in chunks (`9x9 = 81` chunks, `>= 120 m` min radius).
pub const HALF_GRID: i32 = 4;
pub const GRID_DIM: usize = (HALF_GRID * 2 + 1) as usize;
pub const CHUNK_COUNT: usize = GRID_DIM * GRID_DIM;
/// Hard per-chunk instance cap (keeps total pool strictly bounded).
pub const MAX_PER_CHUNK: usize = 560;
/// Hard total instance pool cap (`81 * 560 = 45,360` preallocated slots).
pub const MAX_TOTAL_INSTANCES: usize = CHUNK_COUNT * MAX_PER_CHUNK;

/// Camera altitude above which outdoor ground cover is hidden.
pub const GRASS_MAX_ALTITUDE: f32 = 300.0;
/// Distance where grass starts thinning from 100% full density.
pub const GRASS_FADE_START: f32 = 42.0;
/// Distance where grass reaches zero density (strictly inside the `>= 120 m` chunk ring).
pub const GRASS_FADE_END: f32 = 116.0;

/// GPU instance payload matching `GpuInstance` (`96` bytes, `detail_id = 16.0`).
///
/// For `detail_id == 16.0`, fields carry ground-cover parameters:
/// - `color.a`: accent-shading mode (`0.0` = tuft, `0.5` = wildflower, `0.75` = scrub/stalks, `1.0` = moss/ember)
/// - `material[0]`: deterministic LOD rank in `[0.0, 1.0)` (sorted ascending per mesh sub-range)
/// - `material[1]`: wind sway flexibility in `[0.0, 1.0]`
/// - `material[2]`: accent-tip emissive strength (used for volcanic glowing ember moss)
/// - `material[3]`: `16.0` (`detail_id`)
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GrassInstance {
    pub model: [[f32; 4]; 4],
    pub color: [f32; 4],
    pub material: [f32; 4],
}

/// Per-chunk metadata stored inline in a fixed `[GrassChunkMeta; CHUNK_COUNT]` array.
#[derive(Debug, Clone, Copy)]
pub struct GrassChunkMeta {
    pub cx: i32,
    pub cz: i32,
    pub valid: bool,
    pub generation: u64,
    pub min_y: f32,
    pub max_y: f32,
    /// `(offset_within_chunk, count)` for each `GrassMeshKind`, each sorted by `rand_rank` ascending.
    pub ranges: [(u16, u16); GRASS_MESH_COUNT],
    pub total_count: u16,
}

impl Default for GrassChunkMeta {
    fn default() -> Self {
        Self {
            cx: i32::MIN,
            cz: i32::MIN,
            valid: false,
            generation: 0,
            min_y: 0.0,
            max_y: 0.0,
            ranges: [(0, 0); GRASS_MESH_COUNT],
            total_count: 0,
        }
    }
}

/// A single frustum- and distance-culled instanced draw slice inside the flat `GrassField` pool.
#[derive(Debug, Clone, Copy)]
pub struct GrassDrawSlice {
    pub mesh_idx: usize,
    pub start: usize,
    pub count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorldSig {
    seed: u64,
    biome: BiomeId,
    archetype: MapArchetype,
    density: BuildingDensity,
    map_size: MapSize,
    is_indoor: bool,
    cp_count: usize,
    building_count: usize,
}

impl WorldSig {
    fn from_world(world: &World) -> Self {
        Self {
            seed: world.seed,
            biome: world.map.biome,
            archetype: world.map.archetype,
            density: world.map.building_density,
            map_size: world.map.map_size,
            is_indoor: world.arch.is_indoor_base,
            cp_count: world.map.cp_count,
            building_count: world.arch.buildings.len(),
        }
    }
}

/// Preallocated toroidal chunk-ring ground-cover manager (zero per-frame heap allocations).
pub struct GrassField {
    instances: Vec<GrassInstance>,
    chunks: [GrassChunkMeta; CHUNK_COUNT],
    scratch: Vec<(u8, GrassInstance)>,
    last_world_sig: Option<WorldSig>,
    last_center: Option<(i32, i32)>,
    active: bool,
    rebuilt_chunks_total: u64,
}

impl Default for GrassField {
    fn default() -> Self {
        Self::new()
    }
}

impl GrassField {
    /// Allocates the fixed-capacity CPU instance pool & chunk scratch buffer once.
    #[inline(never)]
    pub fn new() -> Self {
        Self {
            instances: vec![GrassInstance::default(); MAX_TOTAL_INSTANCES],
            chunks: [GrassChunkMeta::default(); CHUNK_COUNT],
            scratch: Vec::with_capacity(MAX_PER_CHUNK),
            last_world_sig: None,
            last_center: None,
            active: false,
            rebuilt_chunks_total: 0,
        }
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.active
    }

    #[inline]
    pub fn instances(&self) -> &[GrassInstance] {
        &self.instances
    }

    #[inline]
    pub fn chunks(&self) -> &[GrassChunkMeta; CHUNK_COUNT] {
        &self.chunks
    }

    #[inline]
    pub fn chunk_slice(&self, slot: usize) -> &[GrassInstance] {
        let base = slot * MAX_PER_CHUNK;
        &self.instances[base..base + MAX_PER_CHUNK]
    }

    #[inline]
    pub fn rebuilt_chunks_total(&self) -> u64 {
        self.rebuilt_chunks_total
    }

    /// Returns total live grass instances currently residing in the active chunk ring.
    pub fn active_instance_count(&self) -> usize {
        if !self.active {
            return 0;
        }
        self.chunks
            .iter()
            .filter(|c| c.valid)
            .map(|c| c.total_count as usize)
            .sum()
    }

    /// Updates the camera-centered chunk ring. Rebuilds chunks ONLY when the camera crosses a
    /// chunk boundary or the world map changes. Returns the number of chunks rebuilt on this call.
    /// Performs zero heap allocations.
    #[inline(never)]
    pub fn update(&mut self, world: &World, camera_eye: Vec3, camera_altitude: f32) -> usize {
        if world.arch.is_indoor_base || camera_altitude > GRASS_MAX_ALTITUDE {
            self.active = false;
            return 0;
        }
        self.active = true;

        let sig = WorldSig::from_world(world);
        if self.last_world_sig != Some(sig) {
            for c in &mut self.chunks {
                c.valid = false;
                c.total_count = 0;
                c.ranges = [(0, 0); GRASS_MESH_COUNT];
                c.generation = c.generation.wrapping_add(1);
            }
            self.last_world_sig = Some(sig);
            self.last_center = None;
        }

        let center = camera_chunk(camera_eye.x, camera_eye.z);
        if self.last_center == Some(center) {
            return 0;
        }
        self.last_center = Some(center);

        let mut rebuilt = 0usize;
        for dz in -HALF_GRID..=HALF_GRID {
            for dx in -HALF_GRID..=HALF_GRID {
                let cx = center.0 + dx;
                let cz = center.1 + dz;
                let slot = slot_index(cx, cz);
                let meta = &self.chunks[slot];
                if meta.valid && meta.cx == cx && meta.cz == cz {
                    continue;
                }
                self.rebuild_chunk(world, slot, cx, cz);
                rebuilt += 1;
            }
        }
        self.rebuilt_chunks_total += rebuilt as u64;
        rebuilt
    }

    /// Appends frustum- and distance-culled, LOD-trimmed draw slices into `out` (reusing `out`'s
    /// capacity for zero per-frame allocations).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub fn collect_visible_draws(
        &self,
        camera_eye: Vec3,
        camera_fwd: Vec3,
        camera_right: Vec3,
        camera_up: Vec3,
        tan_half_fov: f32,
        aspect: f32,
        out: &mut Vec<GrassDrawSlice>,
    ) {
        out.clear();
        if !self.active {
            return;
        }

        let hx = tan_half_fov * aspect;
        let hy = tan_half_fov;
        let sx = (1.0 + hx * hx).sqrt();
        let sy = (1.0 + hy * hy).sqrt();
        let half = CHUNK_SIZE * 0.5;

        for (slot, meta) in self.chunks.iter().enumerate() {
            if !meta.valid || meta.total_count == 0 {
                continue;
            }
            let center_x = meta.cx as f32 * CHUNK_SIZE;
            let center_z = meta.cz as f32 * CHUNK_SIZE;
            let min_x = center_x - half;
            let max_x = center_x + half;
            let min_z = center_z - half;
            let max_z = center_z + half;

            // Exact minimum Euclidean distance from camera to chunk AABB.
            let dx = if camera_eye.x < min_x {
                min_x - camera_eye.x
            } else if camera_eye.x > max_x {
                camera_eye.x - max_x
            } else {
                0.0
            };
            let dy = if camera_eye.y < meta.min_y {
                meta.min_y - camera_eye.y
            } else if camera_eye.y > meta.max_y {
                camera_eye.y - meta.max_y
            } else {
                0.0
            };
            let dz = if camera_eye.z < min_z {
                min_z - camera_eye.z
            } else if camera_eye.z > max_z {
                camera_eye.z - max_z
            } else {
                0.0
            };
            let d_min = (dx * dx + dy * dy + dz * dz).sqrt();
            if d_min >= GRASS_FADE_END {
                continue;
            }

            // Conservative bounding sphere frustum test directly in camera basis.
            let half_y = ((meta.max_y - meta.min_y) * 0.5).max(1.5);
            let center = Vec3::new(center_x, (meta.min_y + meta.max_y) * 0.5, center_z);
            let radius = (half * half * 2.0 + half_y * half_y).sqrt() + 1.5;
            let v = center - camera_eye;
            let vz = v.dot(camera_fwd);
            if vz + radius < 0.1 {
                continue;
            }
            let vx = v.dot(camera_right).abs();
            if vx > vz * hx + radius * sx {
                continue;
            }
            let vy = v.dot(camera_up).abs();
            if vy > vz * hy + radius * sy {
                continue;
            }

            // Exact prefix LOD rank cap matching `vs_scene` smoothstep(rank * 0.84, ...).
            let keep = 1.0 - smoothstep(GRASS_FADE_START, GRASS_FADE_END, d_min);
            let max_rank = (keep / 0.84).min(1.0);
            if max_rank <= 0.001 {
                continue;
            }

            let slot_base = slot * MAX_PER_CHUNK;
            for (mesh_idx, &(off, count)) in meta.ranges.iter().enumerate() {
                if count == 0 {
                    continue;
                }
                let start = slot_base + off as usize;
                let full_count = count as usize;
                let draw_count = if max_rank >= 0.999 {
                    full_count
                } else {
                    self.instances[start..start + full_count]
                        .partition_point(|inst| inst.material[0] <= max_rank)
                };
                if draw_count > 0 {
                    out.push(GrassDrawSlice {
                        mesh_idx,
                        start,
                        count: draw_count,
                    });
                }
            }
        }
    }

    #[inline(never)]
    fn rebuild_chunk(&mut self, world: &World, slot: usize, cx: i32, cz: i32) {
        self.scratch.clear();
        let biome = world.map.biome;
        let cfg = BiomeGrassCfg::for_biome(biome);
        let seed = world.seed ^ 0x4752_4153_535F_3434;

        let half = CHUNK_SIZE * 0.5;
        let origin_x = cx as f32 * CHUNK_SIZE - half;
        let origin_z = cz as f32 * CHUNK_SIZE - half;
        let cell_step = CHUNK_SIZE / cfg.grid_n as f32;

        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        'outer: for iz in 0..cfg.grid_n {
            for ix in 0..cfg.grid_n {
                if self.scratch.len() >= MAX_PER_CHUNK {
                    break 'outer;
                }
                let gx = cx * cfg.grid_n as i32 + ix as i32;
                let gz = cz * cfg.grid_n as i32 + iz as i32;
                let h0 = hash_grid(gx, gz, seed);
                let h1 = hash_grid(gx, gz, seed ^ 0x9E37_79B9_7F4A_7C15);
                let h2 = hash_grid(gx, gz, seed ^ 0xBF58_476D_1CE4_E5B9);
                let h3 = hash_grid(gx, gz, seed ^ 0x94D0_49BB_1331_11EB);

                // Jittered candidate world position inside this grid cell
                let x = origin_x + (ix as f32 + 0.10 + 0.80 * h0) * cell_step;
                let z = origin_z + (iz as f32 + 0.10 + 0.80 * h1) * cell_step;

                // 1. Cheap playable-bounds & exact terrain height/normal lookup first
                if x.abs() > 1180.0 || z.abs() > 1180.0 {
                    continue;
                }
                let (y, normal) = world.terrain.sample(&world.map, x, z);
                if normal.y < cfg.min_normal_y {
                    continue;
                }
                if let Some(liq_y) = world.map.liquid_level
                    && y < liq_y + 1.15
                {
                    continue;
                }

                // 2. Perlin/fBm natural patch density + elevation taper
                let patch = fbm2d(x * cfg.patch_freq, z * cfg.patch_freq, seed, 3);
                let elev_pen = smoothstep(cfg.elev_fade_start, cfg.elev_fade_end, y) * 0.42;
                let slope_pen = smoothstep(0.06, 0.22, 1.0 - normal.y) * 0.26;
                let density = clamp((patch - cfg.patch_thresh) * cfg.patch_gain, 0.0, 1.0)
                    * (1.0 - elev_pen)
                    * (1.0 - slope_pen);
                if density <= 0.04 || h2 > density {
                    continue;
                }

                // 3. Strict world clearance exclusions (CP rings, pads, roads, buildings, props)
                if !is_grass_spot_clear(world, x, z, y, normal.y) {
                    continue;
                }

                // 4. Select primary vs secondary flora mesh, scale, tint, and wind flex
                let cluster = perlin2d(
                    x * 0.062 + 13.7,
                    z * 0.062 - 8.3,
                    seed ^ 0xF10E_55AA_1234_5678,
                );
                let is_secondary = cluster > cfg.secondary_thresh && h3 < cfg.secondary_chance;
                let (mesh_kind, color, sway, emissive, sx, sy, align_to_slope) =
                    sample_biome_flora(biome, is_secondary, density, h0, h1, h2, h3, patch);

                // Align tuft up-axis smoothly toward terrain normal (nearly flat for moss/lichen)
                let up = Vec3::Y.lerp(normal, align_to_slope).normalize_or_zero();
                let yaw = h3 * TAU;
                let align_q = Quat::from_rotation_arc(Vec3::Y, up);
                let rot = align_q * Quat::from_rotation_y(yaw);
                let model = Mat4::from_scale_rotation_translation(
                    Vec3::new(sx, sy, sx),
                    rot,
                    Vec3::new(x, y, z),
                );

                // Deterministic LOD rank in [0.0, 0.999]
                let rank = hash_grid(gx, gz, seed ^ 0x517C_C1B7_2722_0A95) * 0.999;

                min_y = min_y.min(y - 0.1);
                max_y = max_y.max(y + sy + 0.3);

                self.scratch.push((
                    mesh_kind.index() as u8,
                    GrassInstance {
                        model: model.to_cols_array_2d(),
                        color,
                        material: [rank, sway, emissive, 16.0],
                    },
                ));
            }
        }

        // Group by mesh kind (ascending) and within each mesh kind sort by `rand_rank` ascending
        // so distance LOD is an exact O(log N) prefix slice!
        self.scratch.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.material[0].total_cmp(&b.1.material[0]))
        });

        let slot_base = slot * MAX_PER_CHUNK;
        let mut ranges = [(0u16, 0u16); GRASS_MESH_COUNT];
        for (i, &(kind_u8, inst)) in self.scratch.iter().enumerate() {
            self.instances[slot_base + i] = inst;
            let k = kind_u8 as usize;
            if ranges[k].1 == 0 {
                ranges[k].0 = i as u16;
            }
            ranges[k].1 += 1;
        }

        let prev_gen = self.chunks[slot].generation;
        self.chunks[slot] = GrassChunkMeta {
            cx,
            cz,
            valid: true,
            generation: prev_gen.wrapping_add(1),
            min_y: if min_y.is_finite() { min_y } else { 0.0 },
            max_y: if max_y.is_finite() { max_y } else { 2.0 },
            ranges,
            total_count: self.scratch.len() as u16,
        };
    }
}

#[derive(Clone, Copy)]
struct BiomeGrassCfg {
    grid_n: usize,
    min_normal_y: f32,
    patch_freq: f32,
    patch_thresh: f32,
    patch_gain: f32,
    elev_fade_start: f32,
    elev_fade_end: f32,
    secondary_thresh: f32,
    secondary_chance: f32,
}

impl BiomeGrassCfg {
    const fn for_biome(biome: BiomeId) -> Self {
        match biome {
            BiomeId::VerdantHigh => Self {
                grid_n: 26,
                min_normal_y: 0.82,
                patch_freq: 0.020,
                patch_thresh: -0.62,
                patch_gain: 1.90,
                elev_fade_start: 92.0,
                elev_fade_end: 155.0,
                secondary_thresh: 0.18,
                secondary_chance: 0.24,
            },
            BiomeId::RedCanyon => Self {
                grid_n: 19,
                min_normal_y: 0.78,
                patch_freq: 0.024,
                patch_thresh: -0.34,
                patch_gain: 1.50,
                elev_fade_start: 78.0,
                elev_fade_end: 140.0,
                secondary_thresh: -0.04,
                secondary_chance: 0.56,
            },
            BiomeId::DuskSaltFlat => Self {
                grid_n: 18,
                min_normal_y: 0.78,
                patch_freq: 0.024,
                patch_thresh: -0.28,
                patch_gain: 1.45,
                elev_fade_start: 74.0,
                elev_fade_end: 135.0,
                secondary_thresh: -0.04,
                secondary_chance: 0.54,
            },
            BiomeId::CryoTundra => Self {
                grid_n: 18,
                min_normal_y: 0.78,
                patch_freq: 0.026,
                patch_thresh: -0.28,
                patch_gain: 1.42,
                elev_fade_start: 82.0,
                elev_fade_end: 145.0,
                secondary_thresh: 0.04,
                secondary_chance: 0.42,
            },
            BiomeId::VolcanicAsh => Self {
                grid_n: 19,
                min_normal_y: 0.78,
                patch_freq: 0.025,
                patch_thresh: -0.34,
                patch_gain: 1.50,
                elev_fade_start: 90.0,
                elev_fade_end: 160.0,
                secondary_thresh: 0.08,
                secondary_chance: 0.36,
            },
        }
    }
}

/// Returns `(mesh_kind, inst_color, sway_flex, emissive, scale_xz, scale_y, slope_align)`.
#[allow(clippy::too_many_arguments)]
fn sample_biome_flora(
    biome: BiomeId,
    is_secondary: bool,
    density: f32,
    h0: f32,
    h1: f32,
    h2: f32,
    h3: f32,
    patch: f32,
) -> (GrassMeshKind, [f32; 4], f32, f32, f32, f32, f32) {
    let lush = clamp(0.45 + 0.55 * density + 0.18 * patch, 0.35, 1.15);
    match biome {
        BiomeId::VerdantHigh => {
            if is_secondary {
                // Clover + wildflowers: cream daisies, buttercup gold, soft highland violet
                let petal = if h0 < 0.48 {
                    [0.95, 0.93, 0.84, 0.50]
                } else if h0 < 0.80 {
                    [0.94, 0.78, 0.28, 0.50]
                } else {
                    [0.74, 0.58, 0.86, 0.50]
                };
                let s = lerp(0.85, 1.30, h1);
                (
                    GrassMeshKind::Flower,
                    petal,
                    0.78,
                    0.0,
                    s,
                    s * lerp(0.85, 1.15, h2),
                    0.45,
                )
            } else {
                // Lush meadow grass warmly harmonized to VerdantHigh dust [0.38, 0.54, 0.31]
                let warm = smoothstep(-0.25, 0.50, patch);
                let r = lerp(0.37, 0.54, warm) * lerp(0.90, 1.12, h0);
                let g = lerp(0.54, 0.66, 0.45 + 0.55 * h1) * lerp(0.92, 1.10, h2);
                let b = lerp(0.22, 0.30, 1.0 - warm) * lerp(0.88, 1.10, h3);
                let sx = lerp(1.12, 1.68, h1);
                let sy = lerp(0.72, 1.28, h2) * lush;
                (GrassMeshKind::Tuft, [r, g, b, 0.0], 1.0, 0.0, sx, sy, 0.38)
            }
        }
        BiomeId::RedCanyon => {
            if is_secondary {
                // Arid dusty sage / canyon scrub
                let col = [
                    lerp(0.46, 0.62, h0),
                    lerp(0.48, 0.56, h1),
                    lerp(0.30, 0.38, h2),
                    0.75,
                ];
                let sx = lerp(0.85, 1.45, h1);
                let sy = lerp(0.60, 1.15, h2);
                (GrassMeshKind::Scrub, col, 0.45, 0.0, sx, sy, 0.45)
            } else {
                // Sun-baked ochre / dry straw bunchgrass
                let col = [
                    lerp(0.64, 0.80, h0),
                    lerp(0.52, 0.64, h1),
                    lerp(0.30, 0.40, h2),
                    0.0,
                ];
                let sx = lerp(0.82, 1.32, h1);
                let sy = lerp(0.42, 0.82, h2) * lush;
                (GrassMeshKind::Tuft, col, 0.72, 0.0, sx, sy, 0.42)
            }
        }
        BiomeId::DuskSaltFlat => {
            if is_secondary {
                // Hardy pale alkali scrub
                let col = [
                    lerp(0.52, 0.66, h0),
                    lerp(0.50, 0.58, h1),
                    lerp(0.44, 0.52, h2),
                    0.75,
                ];
                let sx = lerp(0.80, 1.35, h1);
                let sy = lerp(0.52, 0.98, h2);
                (GrassMeshKind::Scrub, col, 0.42, 0.0, sx, sy, 0.45)
            } else {
                // Bleached straw salt-flat grass tufts
                let col = [
                    lerp(0.70, 0.84, h0),
                    lerp(0.62, 0.74, h1),
                    lerp(0.48, 0.60, h2),
                    0.0,
                ];
                let sx = lerp(0.78, 1.24, h1);
                let sy = lerp(0.38, 0.76, h2) * lush;
                (GrassMeshKind::Tuft, col, 0.70, 0.0, sx, sy, 0.42)
            }
        }
        BiomeId::CryoTundra => {
            if is_secondary {
                // Pale arctic crustose lichen mats hugging snow/rock edges
                let col = [
                    lerp(0.60, 0.74, h0),
                    lerp(0.68, 0.78, h1),
                    lerp(0.68, 0.80, h2),
                    1.0,
                ];
                let sx = lerp(0.80, 1.32, h1);
                let sy = lerp(0.68, 1.10, h2);
                (GrassMeshKind::Moss, col, 0.06, 0.0, sx, sy, 0.88)
            } else {
                // Sparse wind-swept frosted tundra sedge
                let col = [
                    lerp(0.56, 0.74, h0),
                    lerp(0.66, 0.78, h1),
                    lerp(0.70, 0.84, h2),
                    0.0,
                ];
                let sx = lerp(0.82, 1.28, h1);
                let sy = lerp(0.38, 0.74, h2) * lush;
                (GrassMeshKind::Tuft, col, 0.65, 0.0, sx, sy, 0.45)
            }
        }
        BiomeId::VolcanicAsh => {
            if is_secondary {
                // Dark ashy basalt moss with warm smoldering ember tips
                let col = [1.0, lerp(0.28, 0.48, h0), lerp(0.05, 0.12, h1), 1.0];
                let sx = lerp(0.78, 1.30, h1);
                let sy = lerp(0.75, 1.20, h2);
                let em = lerp(1.30, 2.25, h3);
                (GrassMeshKind::Moss, col, 0.04, em, sx, sy, 0.88)
            } else {
                // Charred ash-dusted dead stalks
                let ash = lerp(0.38, 0.54, h0);
                let col = [ash, ash * 0.96, ash * 0.94, 0.75];
                let sx = lerp(0.82, 1.38, h1);
                let sy = lerp(0.58, 1.12, h2);
                (GrassMeshKind::Scrub, col, 0.28, 0.0, sx, sy, 0.42)
            }
        }
    }
}

#[inline]
pub fn camera_chunk(x: f32, z: f32) -> (i32, i32) {
    (
        (x / CHUNK_SIZE).round() as i32,
        (z / CHUNK_SIZE).round() as i32,
    )
}

#[inline]
fn slot_index(cx: i32, cz: i32) -> usize {
    let rx = cx.rem_euclid(GRID_DIM as i32) as usize;
    let rz = cz.rem_euclid(GRID_DIM as i32) as usize;
    rz * GRID_DIM + rx
}

#[inline]
fn hash_grid(x: i32, z: i32, seed: u64) -> f32 {
    let mut h = (x as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((z as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        ^ seed;
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    ((h >> 40) as u32) as f32 * (1.0 / 16_777_215.0)
}

#[inline]
fn dist_sq_point_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-4 {
        return (p - a).length_squared();
    }
    let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
    (p - (a + ab * t)).length_squared()
}

/// Strict ground-cover clearance check (switches to `World::is_placement_clear` once
/// `compact-maps-eng` merges). Excludes steep slopes, water/lava, concrete pads, CP rings,
/// landing pads + takeoff aprons, roads (corridor tracks & tank lanes), buildings, static
/// structures, and solid tree trunks / boulder cores.
#[inline(never)]
pub fn is_grass_spot_clear(world: &World, x: f32, z: f32, y: f32, normal_y: f32) -> bool {
    if world.arch.is_indoor_base {
        return false;
    }
    if x.abs() > 1180.0 || z.abs() > 1180.0 {
        return false;
    }
    if normal_y < 0.78 {
        return false;
    }
    if let Some(liq_y) = world.map.liquid_level
        && y < liq_y + 1.15
    {
        return false;
    }

    // 1. Command Post rings & concrete plazas
    for cp in world.map.cps() {
        let min_r = cp.flat_radius.max(26.0) + 1.5;
        let dx = x - cp.x;
        let dz = z - cp.z;
        if dx * dx + dz * dz < min_r * min_r {
            return false;
        }
    }

    // 2. Starfighter Landing Pads & concrete aprons
    for pad in &world.map.landing_pads {
        let min_r = (pad.radius + 5.0).max(32.0);
        let dx = x - pad.x;
        let dz = z - pad.z;
        if dx * dx + dz * dz < min_r * min_r {
            return false;
        }
    }

    // 3. Roads: central beaten corridor tracks & Hover Tank patrol lanes
    let p = Vec2::new(x, z);
    for c in world.map.corridors() {
        if dist_sq_point_segment_2d(p, c.a, c.b) < 5.0 * 5.0 {
            return false;
        }
    }
    for lane in &world.map.tank_lanes {
        for i in 0..lane.len() {
            let a = lane[i];
            let b = lane[(i + 1) % lane.len()];
            if dist_sq_point_segment_2d(p, a, b) < 5.8 * 5.8 {
                return false;
            }
        }
    }

    // 4. Buildings (footprint + doorway perimeter + roof overhangs)
    if world.arch.overlaps_footprint(x, z, 1.8) {
        return false;
    }
    if world.arch.is_indoors(Vec3::new(x, y + 0.5, z)) {
        return false;
    }

    // 5. Static fortifications / structures
    const STRUCT_PAD: f32 = 1.4;
    for prop in &world.structures {
        if x >= prop.aabb.min.x - STRUCT_PAD
            && x <= prop.aabb.max.x + STRUCT_PAD
            && z >= prop.aabb.min.z - STRUCT_PAD
            && z <= prop.aabb.max.z + STRUCT_PAD
        {
            return false;
        }
    }

    // 6. Solid tree trunks & boulder cores (grass still grows under tree canopies!)
    for obs in &world.natural_obstacles {
        let r = if obs.trunk_radius > 0.0 {
            obs.trunk_radius + 0.45
        } else {
            (obs.footprint_radius * 0.72).max(1.5)
        };
        let dx = x - obs.position.x;
        let dz = z - obs.position.z;
        if dx * dx + dz * dz < r * r {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_math::{MapOverrides, MapSpec};

    fn make_world(biome: BiomeId, density: BuildingDensity) -> World {
        let map = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(biome),
                building_density: Some(density),
                map_size: Some(MapSize::Medium),
                ..MapOverrides::default()
            },
        );
        World::from_map(map)
    }

    #[test]
    fn grass_exclusions_enforced_for_slopes_liquids_pads_cps_roads_and_buildings() {
        for biome in [
            BiomeId::VerdantHigh,
            BiomeId::RedCanyon,
            BiomeId::CryoTundra,
            BiomeId::VolcanicAsh,
            BiomeId::DuskSaltFlat,
        ] {
            let world = make_world(biome, BuildingDensity::Mixed);
            let center = world.command_posts[world.map.center_cp_idx()].position;
            let mut field = GrassField::new();
            let rebuilt = field.update(&world, center + Vec3::new(45.0, 2.0, 35.0), 25.0);
            assert_eq!(rebuilt, CHUNK_COUNT);
            assert!(field.is_active());
            let total = field.active_instance_count();
            assert!(
                total > 200,
                "{biome:?} should populate outdoor terrain with grass, got {total}"
            );
            assert!(
                total <= MAX_TOTAL_INSTANCES,
                "{biome:?} exceeded hard cap: {total} > {MAX_TOTAL_INSTANCES}"
            );

            for (slot, meta) in field.chunks().iter().enumerate() {
                assert!(meta.total_count as usize <= MAX_PER_CHUNK);
                let slice = field.chunk_slice(slot);
                for inst in &slice[..meta.total_count as usize] {
                    let pos = Vec3::new(inst.model[3][0], inst.model[3][1], inst.model[3][2]);
                    let (ty, tn) = world.terrain.sample(&world.map, pos.x, pos.z);
                    assert!(
                        (pos.y - ty).abs() < 1e-2,
                        "tuft not anchored to terrain: {} vs {ty}",
                        pos.y
                    );
                    assert!(tn.y >= 0.78, "grass placed on steep slope ny={}", tn.y);
                    if let Some(liq) = world.map.liquid_level {
                        assert!(
                            pos.y >= liq + 1.14,
                            "grass placed in/too close to liquid: y={} liq={liq}",
                            pos.y
                        );
                    }
                    for cp in world.map.cps() {
                        let d = ((pos.x - cp.x).powi(2) + (pos.z - cp.z).powi(2)).sqrt();
                        assert!(
                            d >= cp.flat_radius.max(26.0) + 1.49,
                            "grass inside CP ring/pad: d={d}"
                        );
                    }
                    for pad in &world.map.landing_pads {
                        let d = ((pos.x - pad.x).powi(2) + (pos.z - pad.z).powi(2)).sqrt();
                        assert!(
                            d >= (pad.radius + 5.0).max(32.0) - 0.01,
                            "grass inside landing pad: d={d}"
                        );
                    }
                    for c in world.map.corridors() {
                        let d = dist_sq_point_segment_2d(Vec2::new(pos.x, pos.z), c.a, c.b).sqrt();
                        assert!(d >= 4.99, "grass inside corridor road: d={d}");
                    }
                    assert!(
                        !world.arch.overlaps_footprint(pos.x, pos.z, 1.79),
                        "grass inside building footprint at {pos:?}"
                    );
                    assert!(
                        !world.arch.is_indoors(pos + Vec3::Y * 0.5),
                        "grass under indoor roof at {pos:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn grass_chunk_rebuilds_only_on_chunk_crossing_and_never_reallocates() {
        let world = make_world(BiomeId::VerdantHigh, BuildingDensity::Mixed);
        let mut field = GrassField::new();
        let initial_ptr = field.instances.as_ptr();
        let initial_cap = field.instances.capacity();
        let scratch_ptr = field.scratch.as_ptr();
        let scratch_cap = field.scratch.capacity();

        let base = Vec3::new(CHUNK_SIZE * 2.0, 20.0, CHUNK_SIZE * 2.0);
        let r0 = field.update(&world, base, 20.0);
        assert_eq!(r0, CHUNK_COUNT);

        // Moving inside the same 28 m chunk must rebuild ZERO chunks
        for step in 1..20 {
            let jitter = Vec3::new((step as f32 - 10.0) * 0.6, 0.0, (step as f32 - 10.0) * 0.4);
            let r = field.update(&world, base + jitter, 20.0);
            assert_eq!(
                r, 0,
                "intra-chunk movement should rebuild 0 chunks, got {r}"
            );
        }

        // Crossing 1 chunk border along +X must rebuild exactly GRID_DIM (9) chunks
        let r1 = field.update(&world, base + Vec3::new(CHUNK_SIZE, 0.0, 0.0), 20.0);
        assert_eq!(
            r1, GRID_DIM,
            "1-chunk step should rebuild exactly {GRID_DIM} chunks, got {r1}"
        );

        // Crossing several more chunks keeps pool bounded and never reallocates
        for k in 2..8 {
            let _ = field.update(
                &world,
                base + Vec3::new(CHUNK_SIZE * k as f32, 0.0, 0.0),
                20.0,
            );
            assert!(field.active_instance_count() <= MAX_TOTAL_INSTANCES);
        }

        assert_eq!(
            field.instances.as_ptr(),
            initial_ptr,
            "instance buffer reallocated!"
        );
        assert_eq!(field.instances.capacity(), initial_cap);
        assert_eq!(
            field.scratch.as_ptr(),
            scratch_ptr,
            "scratch buffer reallocated!"
        );
        assert_eq!(field.scratch.capacity(), scratch_cap);
    }

    #[test]
    fn grass_is_hidden_in_indoor_mode_and_above_300m_altitude() {
        let indoor = make_world(BiomeId::VerdantHigh, BuildingDensity::Indoor);
        let mut field = GrassField::new();
        assert_eq!(field.update(&indoor, Vec3::ZERO, 24.0), 0);
        assert!(!field.is_active());
        assert_eq!(field.active_instance_count(), 0);

        let outdoor = make_world(BiomeId::VerdantHigh, BuildingDensity::Mixed);
        assert_eq!(field.update(&outdoor, Vec3::new(0.0, 350.0, 0.0), 350.0), 0);
        assert!(!field.is_active());
        assert_eq!(field.active_instance_count(), 0);

        // Dropping back below 300 m activates and populates grass
        assert!(field.update(&outdoor, Vec3::new(60.0, 40.0, 60.0), 40.0) > 0);
        assert!(field.is_active());
        assert!(field.active_instance_count() > 100);
    }
}
