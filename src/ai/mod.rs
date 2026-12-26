use crate::math::Rng;
use crate::world::World;

/// Autonomous Battlefront AI coordinator stub (implemented in Phase 1).
pub struct AiController {
    rng: Rng,
    ticks: u64,
}

impl AiController {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: Rng::from_seed(seed ^ 0xA1B2_C3D4_E5F6_0718),
            ticks: 0,
        }
    }

    pub fn tick(&mut self, _dt: f32, _world: &mut World) {
        self.ticks += 1;
        let _ = self.rng.next_u32();
    }

    pub const fn ticks(&self) -> u64 {
        self.ticks
    }
}
