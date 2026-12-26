use crate::math::Vec3;
use crate::terrain_math::{
    CommandPostSpec, LandingPadSpec, command_post_coords, landing_pad_coords, terrain_height,
};
use crate::types::Faction;

#[derive(Debug, Clone)]
pub struct CommandPostState {
    pub spec: CommandPostSpec,
    pub position: Vec3,
    pub owner: Faction,
    pub capture_progress: f32,
    pub contested: bool,
}

#[derive(Debug, Clone)]
pub struct LandingPadState {
    pub spec: LandingPadSpec,
    pub position: Vec3,
}

/// Core world container holding ground Command Posts, landing pads, and orbital state.
pub struct World {
    pub seed: u64,
    pub command_posts: Vec<CommandPostState>,
    pub landing_pads: Vec<LandingPadState>,
}

impl World {
    pub fn new(seed: u64) -> Self {
        let command_posts = command_post_coords()
            .into_iter()
            .map(|spec| {
                let y = terrain_height(spec.x, spec.z);
                let progress = match spec.initial_faction {
                    Faction::Vanguard => 1.0,
                    Faction::Dominion => -1.0,
                    Faction::Neutral => 0.0,
                };
                CommandPostState {
                    spec,
                    position: Vec3::new(spec.x, y, spec.z),
                    owner: spec.initial_faction,
                    capture_progress: progress,
                    contested: false,
                }
            })
            .collect();

        let landing_pads = landing_pad_coords()
            .into_iter()
            .map(|spec| {
                let y = terrain_height(spec.x, spec.z);
                LandingPadState {
                    spec,
                    position: Vec3::new(spec.x, y, spec.z),
                }
            })
            .collect();

        Self {
            seed,
            command_posts,
            landing_pads,
        }
    }
}
