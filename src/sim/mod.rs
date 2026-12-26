use crate::ai::AiController;
use crate::math::{Mat4, Vec3};
use crate::types::{
    AltitudeRegime, CaptureShot, CommandPostHud, EngineAudioState, InputState, MeshId, PointLight,
    RenderInstance, SceneSnapshot, SoundEvent, TelemetrySnapshot,
};
use crate::world::World;

/// Fixed-timestep simulation orchestrator (fleshed out in Phase 1 by gameplay worker).
pub struct Simulation {
    pub world: World,
    pub ai: AiController,
    pub time: f32,
    pub show_telemetry: bool,
}

impl Simulation {
    pub fn new(seed: u64) -> Self {
        Self {
            world: World::new(seed),
            ai: AiController::new(seed),
            time: 0.0,
            show_telemetry: false,
        }
    }

    pub fn step(&mut self, dt: f32, input: &InputState) -> (Vec<SoundEvent>, EngineAudioState) {
        self.time += dt;
        if input.just_pressed(crate::types::Key::F3) {
            self.show_telemetry = !self.show_telemetry;
        }
        self.ai.tick(dt, &mut self.world);
        (Vec::new(), EngineAudioState::default())
    }

    pub fn build_snapshot(&self, telemetry: &TelemetrySnapshot, _aspect: f32) -> SceneSnapshot {
        let mut snap = SceneSnapshot {
            time: self.time,
            ..SceneSnapshot::default()
        };

        snap.opaque.push(RenderInstance::new(
            MeshId::Terrain,
            Mat4::IDENTITY,
            [0.65, 0.52, 0.40, 1.0],
            [0.05, 0.92, 0.0, 1.0],
            true,
        ));

        for cp in &self.world.command_posts {
            snap.opaque.push(RenderInstance::new(
                MeshId::CommandPostBase,
                Mat4::from_translation(cp.position),
                cp.owner.color(),
                [0.4, 0.45, 0.0, 2.0],
                true,
            ));
            snap.additive.push(RenderInstance::new(
                MeshId::CommandPostBeacon,
                Mat4::from_translation(cp.position + Vec3::new(0.0, 40.0, 0.0)),
                cp.owner.color(),
                [0.0, 1.0, 2.5, 3.0],
                false,
            ));
            let c = cp.owner.color();
            snap.lights.push(PointLight::new(
                cp.position + Vec3::new(0.0, 10.0, 0.0),
                60.0,
                [c[0], c[1], c[2]],
                3.0,
            ));
            snap.hud.command_posts.push(CommandPostHud {
                id: cp.spec.id,
                name: cp.spec.name,
                world_pos: cp.position,
                screen_pos: None,
                owner: cp.owner,
                capture_progress: cp.capture_progress,
                contested: cp.contested,
            });
        }

        snap.hud.telemetry_snapshot = *telemetry;
        snap.hud.show_telemetry = self.show_telemetry;
        snap.hud.altitude = snap.camera_altitude;
        snap.hud.regime = AltitudeRegime::from_altitude(snap.camera_altitude);
        snap
    }

    pub fn build_capture_tour(&mut self, aspect: f32) -> Vec<CaptureShot> {
        let telemetry = TelemetrySnapshot::default();
        let shot = self.build_snapshot(&telemetry, aspect);
        vec![CaptureShot {
            name: "01_title_overview".to_string(),
            description: "Scaffold overview shot over Central Citadel".to_string(),
            snapshot: shot,
        }]
    }
}
