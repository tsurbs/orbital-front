pub mod gamepad;
pub mod haptics;

#[cfg(target_os = "macos")]
mod macos;

pub use haptics::{
    HapticCue, HapticPattern, HapticPriority, HapticsEngine, HapticsThrottle, PendingHaptics,
    RumbleSpec, RumbleThrottle,
};
#[cfg(target_os = "macos")]
pub use macos::PlatformWindow;

/// Probes native macOS Metal availability and returns the GPU device name.
pub fn probe_metal_device() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        macos::probe_device()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Metal device probing is only supported on macOS".to_string())
    }
}

#[cfg(not(target_os = "macos"))]
mod fallback {
    use core::ffi::c_void;

    use crate::types::InputState;

    pub struct PlatformWindow {
        width: u32,
        height: u32,
    }

    impl PlatformWindow {
        pub fn new(_title: &str, width: u32, height: u32) -> Result<Self, String> {
            Err(format!(
                "Native Metal window ({width}x{height}) requires macOS"
            ))
        }

        pub fn poll_events(&mut self, input: &mut InputState) -> bool {
            input.window_width = self.width;
            input.window_height = self.height;
            false
        }

        pub fn metal_layer(&self) -> *mut c_void {
            core::ptr::null_mut()
        }

        pub fn drawable_size(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn set_cursor_locked(&mut self, _locked: bool) {}
    }
}

#[cfg(not(target_os = "macos"))]
pub use fallback::PlatformWindow;
