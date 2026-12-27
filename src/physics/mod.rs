//! Unified zero-dependency 3D physics & collision engine (`src/physics/` — PRD 020).

pub mod primitives;
pub mod solver;
pub mod terrain;
#[cfg(test)]
mod tests;
pub mod world_colliders;

pub use primitives::{Contact, Obb, ray_sphere, sphere_sphere_contact};
pub use solver::{
    INFANTRY_DROP_SLOPE_COS, INFANTRY_MAX_SLOPE_COS, MoveResult, TANK_DROP_SLOPE_COS,
    TANK_MAX_SLOPE_COS, find_safe_disembark_pos, move_and_slide_infantry,
    move_and_slide_starfighter, move_and_slide_tank, overlaps_any_solid_capsule,
    probe_ground_obstacle, probe_terrain_drop_hazard, raycast_camera_fraction,
    resolve_static_capsule, starfighter_impact_damage,
};
pub use terrain::{
    FootprintSample, TERRAIN_CELL_STEP, TERRAIN_INNER_CELLS, TERRAIN_INNER_HALF, TerrainCollider,
};
pub use world_colliders::{
    CRUISER_CORE_COLLIDERS, CRUISER_INTERIOR_COVER, CRUISER_INTERIOR_WALLS,
    cruiser_capsule_contact, cruiser_sphere_contact, hover_tank_obb, landing_pad_support_y,
    natural_obstacle_capsule_contact, natural_obstacle_sphere_contact,
    probe_natural_obstacle_padded, raycast_cruiser_hull, raycast_cruiser_interior,
    raycast_natural_obstacle, starfighter_obbs, structure_obb,
};
