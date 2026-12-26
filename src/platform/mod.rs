use core::ffi::c_void;

use crate::types::InputState;

#[cfg(target_os = "macos")]
mod macos_metal_probe {
    use core::ffi::{CStr, c_char, c_void};

    #[link(name = "Metal", kind = "framework")]
    unsafe extern "C" {
        fn MTLCreateSystemDefaultDevice() -> *mut c_void;
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    /// Probes the default system Metal GPU device with zero external crate dependencies.
    pub fn probe_device() -> Result<String, String> {
        unsafe {
            let device = MTLCreateSystemDefaultDevice();
            if device.is_null() {
                return Err("MTLCreateSystemDefaultDevice returned null".to_string());
            }

            let msg_send_id: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                core::mem::transmute(objc_msgSend as *const ());
            let msg_send_cstr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char =
                core::mem::transmute(objc_msgSend as *const ());
            let msg_send_void: unsafe extern "C" fn(*mut c_void, *mut c_void) =
                core::mem::transmute(objc_msgSend as *const ());

            let sel_name = sel_registerName(c"name".as_ptr());
            let sel_utf8 = sel_registerName(c"UTF8String".as_ptr());
            let sel_release = sel_registerName(c"release".as_ptr());

            let ns_name = msg_send_id(device, sel_name);
            let device_name = if !ns_name.is_null() {
                let utf8_ptr = msg_send_cstr(ns_name, sel_utf8);
                if !utf8_ptr.is_null() {
                    CStr::from_ptr(utf8_ptr).to_string_lossy().into_owned()
                } else {
                    "Unknown Metal Device".to_string()
                }
            } else {
                "Unknown Metal Device".to_string()
            };

            msg_send_void(device, sel_release);
            Ok(device_name)
        }
    }
}

/// Probes native macOS Metal availability and returns the GPU device name.
pub fn probe_metal_device() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        macos_metal_probe::probe_device()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Metal device probing is only supported on macOS".to_string())
    }
}

/// Native macOS AppKit / CAMetalLayer window stub (implemented in Phase 1).
pub struct PlatformWindow {
    width: u32,
    height: u32,
}

impl PlatformWindow {
    pub fn new(_title: &str, width: u32, height: u32) -> Result<Self, String> {
        Ok(Self { width, height })
    }

    pub fn poll_events(&mut self, input: &mut InputState) -> bool {
        input.window_width = self.width;
        input.window_height = self.height;
        false
    }

    pub fn metal_layer(&self) -> *mut c_void {
        core::ptr::null_mut()
    }

    pub const fn drawable_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn set_cursor_locked(&mut self, _locked: bool) {}
}
