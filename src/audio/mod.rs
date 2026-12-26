use crate::types::{EngineAudioState, SoundEvent};

/// Pure-Rust procedural CoreAudio synthesizer stub (implemented in Phase 1).
pub struct AudioEngine {
    headless: bool,
    events_processed: u64,
}

impl AudioEngine {
    pub fn new(headless: bool) -> Self {
        Self {
            headless,
            events_processed: 0,
        }
    }

    pub fn push_events(&mut self, events: &[SoundEvent]) {
        self.events_processed += events.len() as u64;
    }

    pub fn update_engine(&mut self, _state: &EngineAudioState) {}

    pub const fn is_headless(&self) -> bool {
        self.headless
    }

    pub const fn events_processed(&self) -> u64 {
        self.events_processed
    }

    pub fn shutdown(&mut self) {}
}
