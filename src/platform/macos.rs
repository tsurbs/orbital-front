//! Native macOS AppKit window, `CAMetalLayer` host, and keyboard/mouse input capture.

#![cfg(target_os = "macos")]

use core::ffi::c_void;
use core::mem::transmute;

use crate::math::Vec2;
use crate::platform::objc::{
    AutoreleasePool, CGPoint, CGRect, CGSize, Id, NIL, NSDefaultRunLoopMode, Sel, cls, msg_f64,
    msg_id, msg_point, msg_rect, msg_u8, msg_u8_isize, msg_u16, msg_usize, msg_void, msg_void_f64,
    msg_void_id, msg_void_size, msg_void_u8, msg_void_usize, nsstring, nsstring_to_string,
    objc_msgSend, release, retain, sel,
};
use crate::types::{InputState, Key};

#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> Id;
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGAssociateMouseAndMouseCursorPosition(connected: u32) -> i32;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayHideCursor(display: u32) -> i32;
    fn CGDisplayShowCursor(display: u32) -> i32;
}

const NS_WINDOW_STYLE_MASK: usize = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3); // Titled | Closable | Miniaturizable | Resizable
const NS_BACKING_STORE_BUFFERED: usize = 2;
const MTL_PIXEL_FORMAT_BGRA8_UNORM: usize = 80;

const NS_EVENT_LEFT_MOUSE_DOWN: usize = 1;
const NS_EVENT_LEFT_MOUSE_UP: usize = 2;
const NS_EVENT_RIGHT_MOUSE_DOWN: usize = 3;
const NS_EVENT_RIGHT_MOUSE_UP: usize = 4;
const NS_EVENT_MOUSE_MOVED: usize = 5;
const NS_EVENT_LEFT_MOUSE_DRAGGED: usize = 6;
const NS_EVENT_RIGHT_MOUSE_DRAGGED: usize = 7;
const NS_EVENT_KEY_DOWN: usize = 10;
const NS_EVENT_KEY_UP: usize = 11;
const NS_EVENT_FLAGS_CHANGED: usize = 12;
const NS_EVENT_SCROLL_WHEEL: usize = 22;
const NS_EVENT_OTHER_MOUSE_DRAGGED: usize = 27;

const NS_EVENT_MODIFIER_SHIFT: usize = 1 << 17;
const NS_EVENT_MODIFIER_CONTROL: usize = 1 << 18;
const NS_EVENT_MODIFIER_COMMAND: usize = 1 << 20;

/// Probes the default system Metal GPU device with zero external crate dependencies.
pub fn probe_device() -> Result<String, String> {
    let _pool = AutoreleasePool::new();
    unsafe {
        let device = MTLCreateSystemDefaultDevice();
        if device.is_null() {
            return Err("MTLCreateSystemDefaultDevice returned null".to_string());
        }
        let ns_name = msg_id(device, sel(c"name"));
        let name = nsstring_to_string(ns_name);
        release(device);
        if name.is_empty() {
            Ok("Unknown Metal Device".to_string())
        } else {
            Ok(name)
        }
    }
}

/// Maps macOS virtual key codes (`Carbon/HIToolbox/Events.h`) to `crate::types::Key`.
#[inline]
pub const fn map_macos_keycode(code: u16) -> Option<Key> {
    match code {
        0 => Some(Key::A),
        1 => Some(Key::S),
        2 => Some(Key::D),
        5 => Some(Key::G),
        8 => Some(Key::C),
        9 => Some(Key::V),
        12 => Some(Key::Q),
        13 => Some(Key::W),
        14 => Some(Key::E),
        15 => Some(Key::R),
        18 => Some(Key::Num1),
        19 => Some(Key::Num2),
        20 => Some(Key::Num3),
        21 => Some(Key::Num4),
        36 | 76 => Some(Key::Enter),
        48 => Some(Key::Tab),
        49 => Some(Key::Space),
        53 => Some(Key::Escape),
        99 => Some(Key::F3),
        123 => Some(Key::Left),
        124 => Some(Key::Right),
        125 => Some(Key::Down),
        126 => Some(Key::Up),
        _ => None,
    }
}

/// Native macOS `NSWindow` hosting a Retina-aware `CAMetalLayer`.
pub struct PlatformWindow {
    app: Id,
    window: Id,
    metal_layer: Id,
    drawable_w: u32,
    drawable_h: u32,
    backing_scale: f64,
    cursor_locked: bool,
    closed: bool,
}

impl PlatformWindow {
    pub fn new(title: &str, width: u32, height: u32) -> Result<Self, String> {
        let _pool = AutoreleasePool::new();
        unsafe {
            let app = msg_id(cls(c"NSApplication"), sel(c"sharedApplication"));
            if app.is_null() {
                return Err("NSApplication.sharedApplication returned null".to_string());
            }
            // NSApplicationActivationPolicyRegular = 0
            let _ = msg_u8_isize(app, sel(c"setActivationPolicy:"), 0);
            msg_void(app, sel(c"finishLaunching"));

            let rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: width.max(64) as f64,
                    height: height.max(64) as f64,
                },
            };

            let win_alloc = msg_id(cls(c"NSWindow"), sel(c"alloc"));
            if win_alloc.is_null() {
                return Err("NSWindow alloc failed".to_string());
            }
            let init_win: unsafe extern "C" fn(Id, Sel, CGRect, usize, usize, u8) -> Id =
                transmute(objc_msgSend as *const ());
            let window = init_win(
                win_alloc,
                sel(c"initWithContentRect:styleMask:backing:defer:"),
                rect,
                NS_WINDOW_STYLE_MASK,
                NS_BACKING_STORE_BUFFERED,
                0,
            );
            if window.is_null() {
                return Err("NSWindow initWithContentRect failed".to_string());
            }

            msg_void_u8(window, sel(c"setReleasedWhenClosed:"), 0);
            msg_void_u8(window, sel(c"setAcceptsMouseMovedEvents:"), 1);
            let ns_title = nsstring(title);
            msg_void_id(window, sel(c"setTitle:"), ns_title);
            msg_void(window, sel(c"center"));

            let content_view = msg_id(window, sel(c"contentView"));
            if content_view.is_null() {
                release(window);
                return Err("NSWindow contentView was null".to_string());
            }

            let layer_autoreleased = msg_id(cls(c"CAMetalLayer"), sel(c"layer"));
            if layer_autoreleased.is_null() {
                release(window);
                return Err("CAMetalLayer.layer returned null".to_string());
            }
            let metal_layer = retain(layer_autoreleased);

            msg_void_usize(
                metal_layer,
                sel(c"setPixelFormat:"),
                MTL_PIXEL_FORMAT_BGRA8_UNORM,
            );
            msg_void_u8(metal_layer, sel(c"setFramebufferOnly:"), 1);
            msg_void_usize(metal_layer, sel(c"setMaximumDrawableCount:"), 3);

            msg_void_u8(content_view, sel(c"setWantsLayer:"), 1);
            msg_void_id(content_view, sel(c"setLayer:"), metal_layer);

            msg_void_id(window, sel(c"makeKeyAndOrderFront:"), NIL);
            msg_void_u8(app, sel(c"activateIgnoringOtherApps:"), 1);

            let mut win = Self {
                app,
                window,
                metal_layer,
                drawable_w: width.max(1),
                drawable_h: height.max(1),
                backing_scale: 1.0,
                cursor_locked: false,
                closed: false,
            };
            win.sync_drawable_size();
            Ok(win)
        }
    }

    unsafe fn sync_drawable_size(&mut self) {
        let mut scale = unsafe { msg_f64(self.window, sel(c"backingScaleFactor")) };
        if !scale.is_finite() || scale <= 0.0 {
            scale = 1.0;
        }
        let content_view = unsafe { msg_id(self.window, sel(c"contentView")) };
        let bounds = if !content_view.is_null() {
            unsafe { msg_rect(content_view, sel(c"bounds")) }
        } else {
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: self.drawable_w as f64,
                    height: self.drawable_h as f64,
                },
            }
        };

        let dw = (bounds.size.width * scale).round().max(1.0);
        let dh = (bounds.size.height * scale).round().max(1.0);
        let new_w = dw as u32;
        let new_h = dh as u32;

        if new_w != self.drawable_w
            || new_h != self.drawable_h
            || (scale - self.backing_scale).abs() > 1e-4
        {
            self.drawable_w = new_w;
            self.drawable_h = new_h;
            self.backing_scale = scale;
            unsafe {
                msg_void_f64(self.metal_layer, sel(c"setContentsScale:"), scale);
                msg_void_size(
                    self.metal_layer,
                    sel(c"setDrawableSize:"),
                    CGSize {
                        width: dw,
                        height: dh,
                    },
                );
            }
        }
    }

    pub fn poll_events(&mut self, input: &mut InputState) -> bool {
        if self.closed {
            return false;
        }
        let _pool = AutoreleasePool::new();
        unsafe {
            if msg_u8(self.window, sel(c"isVisible")) == 0 {
                self.closed = true;
                self.set_cursor_locked(false);
                return false;
            }

            let next_event_fn: unsafe extern "C" fn(Id, Sel, usize, Id, Id, u8) -> Id =
                transmute(objc_msgSend as *const ());
            let sel_next = sel(c"nextEventMatchingMask:untilDate:inMode:dequeue:");
            let sel_send = sel(c"sendEvent:");
            let sel_type = sel(c"type");
            let sel_keycode = sel(c"keyCode");
            let sel_mod = sel(c"modifierFlags");
            let sel_dx = sel(c"deltaX");
            let sel_dy = sel(c"deltaY");
            let sel_scroll = sel(c"scrollingDeltaY");
            let sel_loc = sel(c"locationInWindow");

            loop {
                let event =
                    next_event_fn(self.app, sel_next, usize::MAX, NIL, NSDefaultRunLoopMode, 1);
                if event.is_null() {
                    break;
                }

                let ev_type = msg_usize(event, sel_type);
                let mut forward_to_app = true;

                match ev_type {
                    NS_EVENT_KEY_DOWN => {
                        let code = msg_u16(event, sel_keycode);
                        let flags = msg_usize(event, sel_mod);
                        if (flags & NS_EVENT_MODIFIER_COMMAND) != 0 && (code == 12 || code == 13) {
                            // Cmd+Q or Cmd+W closes cleanly
                            self.closed = true;
                            self.set_cursor_locked(false);
                            return false;
                        }
                        if let Some(key) = map_macos_keycode(code) {
                            input.set_key(key, true);
                        }
                        // Suppress unhandled NSWindow key beep during gameplay.
                        forward_to_app = false;
                    }
                    NS_EVENT_KEY_UP => {
                        let code = msg_u16(event, sel_keycode);
                        if let Some(key) = map_macos_keycode(code) {
                            input.set_key(key, false);
                        }
                        forward_to_app = false;
                    }
                    NS_EVENT_FLAGS_CHANGED => {
                        let flags = msg_usize(event, sel_mod);
                        input.set_key(Key::Shift, (flags & NS_EVENT_MODIFIER_SHIFT) != 0);
                        input.set_key(Key::Ctrl, (flags & NS_EVENT_MODIFIER_CONTROL) != 0);
                    }
                    NS_EVENT_LEFT_MOUSE_DOWN => {
                        input.set_mouse_left(true);
                        self.update_mouse_pos(event, sel_loc, input);
                    }
                    NS_EVENT_LEFT_MOUSE_UP => {
                        input.set_mouse_left(false);
                        self.update_mouse_pos(event, sel_loc, input);
                    }
                    NS_EVENT_RIGHT_MOUSE_DOWN => {
                        input.set_mouse_right(true);
                        self.update_mouse_pos(event, sel_loc, input);
                    }
                    NS_EVENT_RIGHT_MOUSE_UP => {
                        input.set_mouse_right(false);
                        self.update_mouse_pos(event, sel_loc, input);
                    }
                    NS_EVENT_MOUSE_MOVED
                    | NS_EVENT_LEFT_MOUSE_DRAGGED
                    | NS_EVENT_RIGHT_MOUSE_DRAGGED
                    | NS_EVENT_OTHER_MOUSE_DRAGGED => {
                        let dx = msg_f64(event, sel_dx) as f32;
                        let dy = msg_f64(event, sel_dy) as f32;
                        input.mouse_delta.x += dx;
                        input.mouse_delta.y += dy;
                        self.update_mouse_pos(event, sel_loc, input);
                    }
                    NS_EVENT_SCROLL_WHEEL => {
                        let sy = msg_f64(event, sel_scroll) as f32;
                        input.scroll_delta += sy;
                    }
                    _ => {}
                }

                if forward_to_app {
                    msg_void_id(self.app, sel_send, event);
                }
            }

            msg_void(self.app, sel(c"updateWindows"));
            self.sync_drawable_size();

            if msg_u8(self.window, sel(c"isVisible")) == 0 {
                self.closed = true;
                self.set_cursor_locked(false);
                return false;
            }

            // Release pointer lock automatically if window loses key focus.
            if self.cursor_locked && msg_u8(self.window, sel(c"isKeyWindow")) == 0 {
                self.set_cursor_locked(false);
            }

            input.window_width = self.drawable_w;
            input.window_height = self.drawable_h;
            input.cursor_locked = self.cursor_locked;
            true
        }
    }

    unsafe fn update_mouse_pos(&self, event: Id, sel_loc: Sel, input: &mut InputState) {
        let loc = unsafe { msg_point(event, sel_loc) };
        let scale = self.backing_scale as f32;
        let px = (loc.x as f32) * scale;
        let py = (self.drawable_h as f32) - (loc.y as f32) * scale;
        input.mouse_pos = Vec2::new(
            crate::math::clamp(px, 0.0, self.drawable_w as f32),
            crate::math::clamp(py, 0.0, self.drawable_h as f32),
        );
    }

    pub fn metal_layer(&self) -> *mut c_void {
        self.metal_layer
    }

    pub fn drawable_size(&self) -> (u32, u32) {
        (self.drawable_w, self.drawable_h)
    }

    pub fn set_cursor_locked(&mut self, locked: bool) {
        // Only engage cursor lock while our window actually holds key focus.
        let want_locked = if locked {
            unsafe { msg_u8(self.window, sel(c"isKeyWindow")) != 0 }
        } else {
            false
        };

        if want_locked == self.cursor_locked {
            return;
        }
        self.cursor_locked = want_locked;
        unsafe {
            let display = CGMainDisplayID();
            if want_locked {
                let _ = CGAssociateMouseAndMouseCursorPosition(0);
                let _ = CGDisplayHideCursor(display);
            } else {
                let _ = CGAssociateMouseAndMouseCursorPosition(1);
                let _ = CGDisplayShowCursor(display);
            }
        }
    }
}

impl Drop for PlatformWindow {
    fn drop(&mut self) {
        let _pool = AutoreleasePool::new();
        if self.cursor_locked {
            self.cursor_locked = false;
            unsafe {
                let display = CGMainDisplayID();
                let _ = CGAssociateMouseAndMouseCursorPosition(1);
                let _ = CGDisplayShowCursor(display);
            }
        }
        unsafe {
            if !self.window.is_null() {
                msg_void(self.window, sel(c"close"));
                release(self.window);
                self.window = NIL;
            }
            if !self.metal_layer.is_null() {
                release(self.metal_layer);
                self.metal_layer = NIL;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keycode_mapping_covers_core_battlefront_controls() {
        assert_eq!(map_macos_keycode(13), Some(Key::W));
        assert_eq!(map_macos_keycode(0), Some(Key::A));
        assert_eq!(map_macos_keycode(1), Some(Key::S));
        assert_eq!(map_macos_keycode(2), Some(Key::D));
        assert_eq!(map_macos_keycode(12), Some(Key::Q));
        assert_eq!(map_macos_keycode(14), Some(Key::E));
        assert_eq!(map_macos_keycode(15), Some(Key::R));
        assert_eq!(map_macos_keycode(9), Some(Key::V));
        assert_eq!(map_macos_keycode(8), Some(Key::C));
        assert_eq!(map_macos_keycode(5), Some(Key::G));
        assert_eq!(map_macos_keycode(49), Some(Key::Space));
        assert_eq!(map_macos_keycode(48), Some(Key::Tab));
        assert_eq!(map_macos_keycode(36), Some(Key::Enter));
        assert_eq!(map_macos_keycode(53), Some(Key::Escape));
        assert_eq!(map_macos_keycode(99), Some(Key::F3));
        assert_eq!(map_macos_keycode(18), Some(Key::Num1));
        assert_eq!(map_macos_keycode(19), Some(Key::Num2));
        assert_eq!(map_macos_keycode(20), Some(Key::Num3));
        assert_eq!(map_macos_keycode(21), Some(Key::Num4));
        assert_eq!(map_macos_keycode(123), Some(Key::Left));
        assert_eq!(map_macos_keycode(124), Some(Key::Right));
        assert_eq!(map_macos_keycode(125), Some(Key::Down));
        assert_eq!(map_macos_keycode(126), Some(Key::Up));
        assert_eq!(map_macos_keycode(255), None);
    }
}
