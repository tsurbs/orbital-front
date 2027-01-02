//! Native macOS AppKit window, `CAMetalLayer` host, and keyboard/mouse input capture
//! via typed `objc2-app-kit`, `objc2-quartz-core`, `objc2-metal`, and `objc2-foundation` bindings.

#![cfg(target_os = "macos")]

use objc2::MainThreadMarker;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSWindow, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSDefaultRunLoopMode, NSString};
use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice, MTLPixelFormat};
use objc2_quartz_core::CAMetalLayer;

use crate::math::Vec2;
use crate::platform::gamepad::GamepadPoller;
use crate::types::{InputState, Key};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGAssociateMouseAndMouseCursorPosition(connected: u32) -> i32;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayHideCursor(display: u32) -> i32;
    fn CGDisplayShowCursor(display: u32) -> i32;
}

const PRECISE_SCROLL_SCALE: f32 = 0.08;
const WHEEL_SCROLL_SCALE: f32 = 1.0;
const MAX_SCROLL_EVENT_DELTA: f32 = 8.0;
const MAX_MOUSE_EVENT_DELTA: f32 = 120.0;
const CURSOR_LOCK_SETTLE_EVENTS: u8 = 2;

/// Probes the default system Metal GPU device via typed `objc2-metal`.
pub fn probe_device() -> Result<String, String> {
    autoreleasepool(|_| {
        let device = MTLCreateSystemDefaultDevice()
            .ok_or_else(|| "MTLCreateSystemDefaultDevice returned null".to_string())?;
        let name = device.name().to_string();
        if name.is_empty() {
            Ok("Unknown Metal Device".to_string())
        } else {
            Ok(name)
        }
    })
}

/// Maps macOS virtual key codes (`Carbon/HIToolbox/Events.h`) to `crate::types::Key`.
#[inline]
pub const fn map_macos_keycode(code: u16) -> Option<Key> {
    match code {
        0 => Some(Key::A),
        1 => Some(Key::S),
        2 => Some(Key::D),
        3 => Some(Key::F),
        4 => Some(Key::H),
        5 => Some(Key::G),
        6 => Some(Key::Z),
        7 => Some(Key::X),
        8 => Some(Key::C),
        9 => Some(Key::V),
        11 => Some(Key::B),
        12 => Some(Key::Q),
        13 => Some(Key::W),
        14 => Some(Key::E),
        15 => Some(Key::R),
        17 => Some(Key::T),
        18 => Some(Key::Num1),
        19 => Some(Key::Num2),
        20 => Some(Key::Num3),
        21 => Some(Key::Num4),
        22 => Some(Key::Num6),
        23 => Some(Key::Num5),
        30 => Some(Key::BracketRight),
        33 => Some(Key::BracketLeft),
        34 => Some(Key::I),
        35 => Some(Key::P),
        36 | 76 => Some(Key::Enter),
        37 => Some(Key::L),
        38 => Some(Key::J),
        40 => Some(Key::K),
        45 => Some(Key::N),
        46 => Some(Key::M),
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

/// Normalizes macOS `NSEvent` scroll deltas so precise trackpad gestures and stepped mouse wheels
/// produce consistent, smooth magnitudes.
#[inline]
pub fn normalize_scroll_delta(raw: f64, precise: bool) -> f32 {
    if !raw.is_finite() {
        return 0.0;
    }
    let scale = if precise {
        PRECISE_SCROLL_SCALE
    } else {
        WHEEL_SCROLL_SCALE
    };
    crate::math::clamp(
        (raw as f32) * scale,
        -MAX_SCROLL_EVENT_DELTA,
        MAX_SCROLL_EVENT_DELTA,
    )
}

/// Filters raw macOS mouse-move deltas: drops initial warp-spike events right after cursor lock
/// engages, ignores unlocked non-drag cursor motion, and clamps extreme event spikes.
#[inline]
fn filter_mouse_delta(
    dx: f64,
    dy: f64,
    cursor_locked: bool,
    dragging: bool,
    lock_settle_events: &mut u8,
) -> Vec2 {
    if *lock_settle_events > 0 {
        *lock_settle_events -= 1;
        return Vec2::ZERO;
    }
    if !cursor_locked && !dragging {
        return Vec2::ZERO;
    }
    let fx = if dx.is_finite() {
        crate::math::clamp(dx as f32, -MAX_MOUSE_EVENT_DELTA, MAX_MOUSE_EVENT_DELTA)
    } else {
        0.0
    };
    let fy = if dy.is_finite() {
        crate::math::clamp(dy as f32, -MAX_MOUSE_EVENT_DELTA, MAX_MOUSE_EVENT_DELTA)
    } else {
        0.0
    };
    Vec2::new(fx, fy)
}

/// Native macOS `NSWindow` hosting a Retina-aware `CAMetalLayer`.
pub struct PlatformWindow {
    app: Retained<NSApplication>,
    window: Retained<NSWindow>,
    metal_layer: Retained<CAMetalLayer>,
    drawable_w: u32,
    drawable_h: u32,
    backing_scale: f64,
    cursor_locked: bool,
    lock_settle_events: u8,
    closed: bool,
    gamepad: GamepadPoller,
}

impl PlatformWindow {
    pub fn new(title: &str, width: u32, height: u32) -> Result<Self, String> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| "PlatformWindow must be created on the main thread".to_string())?;
        autoreleasepool(|_| {
            let app = NSApplication::sharedApplication(mtm);
            let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            app.finishLaunching();

            let rect = CGRect::new(
                CGPoint::new(0.0, 0.0),
                CGSize::new(width.max(64) as f64, height.max(64) as f64),
            );
            let style_mask = NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable;

            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    mtm.alloc::<NSWindow>(),
                    rect,
                    style_mask,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };

            unsafe {
                window.setReleasedWhenClosed(false);
            }
            window.setAcceptsMouseMovedEvents(true);
            let ns_title = NSString::from_str(title);
            window.setTitle(&ns_title);
            window.center();

            let content_view = window
                .contentView()
                .ok_or_else(|| "NSWindow contentView was null".to_string())?;

            let metal_layer = CAMetalLayer::layer();
            metal_layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
            metal_layer.setFramebufferOnly(true);
            metal_layer.setMaximumDrawableCount(3);

            content_view.setWantsLayer(true);
            content_view.setLayer(Some(&metal_layer));

            window.makeKeyAndOrderFront(None);
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);

            let mut win = Self {
                app,
                window,
                metal_layer,
                drawable_w: width.max(1),
                drawable_h: height.max(1),
                backing_scale: 1.0,
                cursor_locked: false,
                lock_settle_events: 0,
                closed: false,
                gamepad: GamepadPoller::new(),
            };
            win.sync_drawable_size();
            Ok(win)
        })
    }

    fn sync_drawable_size(&mut self) {
        let mut scale = self.window.backingScaleFactor();
        if !scale.is_finite() || scale <= 0.0 {
            scale = 1.0;
        }
        let bounds = self
            .window
            .contentView()
            .map(|view| view.bounds())
            .unwrap_or_else(|| {
                CGRect::new(
                    CGPoint::new(0.0, 0.0),
                    CGSize::new(self.drawable_w as f64, self.drawable_h as f64),
                )
            });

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
            self.metal_layer.setContentsScale(scale);
            self.metal_layer.setDrawableSize(CGSize::new(dw, dh));
        }
    }

    pub fn poll_events(&mut self, input: &mut InputState) -> bool {
        if self.closed {
            return false;
        }
        autoreleasepool(|_| {
            if !self.window.isVisible() {
                self.closed = true;
                self.set_cursor_locked(false);
                return false;
            }

            let run_loop_mode = unsafe { NSDefaultRunLoopMode };
            while let Some(event) = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                None,
                run_loop_mode,
                true,
            ) {
                let mut forward_to_app = true;

                match event.r#type() {
                    NSEventType::KeyDown => {
                        let code = event.keyCode();
                        let flags = event.modifierFlags();
                        if flags.contains(NSEventModifierFlags::Command) {
                            if code == 12 || code == 13 {
                                // Cmd+Q or Cmd+W closes cleanly
                                self.closed = true;
                                self.set_cursor_locked(false);
                                return false;
                            }
                        } else {
                            if code == 51 {
                                input.backspace_pressed = true;
                            }
                            if !flags.contains(NSEventModifierFlags::Control)
                                && let Some(chars) = event.characters()
                            {
                                let s = chars.to_string();
                                for &b in s.as_bytes() {
                                    input.push_typed_ascii(b);
                                }
                            }
                            if let Some(key) = map_macos_keycode(code) {
                                input.set_key(key, true);
                                input.using_touch = false;
                            }
                            // Suppress unhandled NSWindow key beep during gameplay.
                            forward_to_app = false;
                        }
                    }
                    NSEventType::KeyUp => {
                        let code = event.keyCode();
                        if let Some(key) = map_macos_keycode(code) {
                            input.set_key(key, false);
                        }
                        forward_to_app = false;
                    }
                    NSEventType::FlagsChanged => {
                        let flags = event.modifierFlags();
                        input.set_key(Key::Shift, flags.contains(NSEventModifierFlags::Shift));
                        input.set_key(Key::Ctrl, flags.contains(NSEventModifierFlags::Control));
                        input.set_key(Key::Alt, flags.contains(NSEventModifierFlags::Option));
                    }
                    NSEventType::LeftMouseDown => {
                        input.set_mouse_left(true);
                        input.using_touch = false;
                        self.update_mouse_pos(&event, input);
                    }
                    NSEventType::LeftMouseUp => {
                        input.set_mouse_left(false);
                        self.update_mouse_pos(&event, input);
                    }
                    NSEventType::RightMouseDown => {
                        input.set_mouse_right(true);
                        input.using_touch = false;
                        self.update_mouse_pos(&event, input);
                    }
                    NSEventType::RightMouseUp => {
                        input.set_mouse_right(false);
                        self.update_mouse_pos(&event, input);
                    }
                    NSEventType::OtherMouseDown => {
                        if event.buttonNumber() == 2 {
                            input.set_mouse_middle(true);
                            input.using_touch = false;
                        }
                        self.update_mouse_pos(&event, input);
                    }
                    NSEventType::OtherMouseUp => {
                        if event.buttonNumber() == 2 {
                            input.set_mouse_middle(false);
                        }
                        self.update_mouse_pos(&event, input);
                    }
                    NSEventType::MouseMoved
                    | NSEventType::LeftMouseDragged
                    | NSEventType::RightMouseDragged
                    | NSEventType::OtherMouseDragged => {
                        let dx = event.deltaX();
                        let dy = event.deltaY();
                        let dragging = input.mouse_left_down || input.mouse_right_down;
                        let delta = filter_mouse_delta(
                            dx,
                            dy,
                            self.cursor_locked,
                            dragging,
                            &mut self.lock_settle_events,
                        );
                        input.mouse_delta.x += delta.x;
                        input.mouse_delta.y += delta.y;
                        if delta.length_squared() > 4.0 {
                            input.using_gamepad = false;
                            input.using_touch = false;
                        }
                        self.update_mouse_pos(&event, input);
                    }
                    NSEventType::ScrollWheel => {
                        let precise = event.hasPreciseScrollingDeltas();
                        if precise {
                            input.has_precise_scroll = true;
                        }
                        let sx = normalize_scroll_delta(event.scrollingDeltaX(), precise);
                        let sy = normalize_scroll_delta(event.scrollingDeltaY(), precise);
                        input.scroll_delta_x += sx;
                        input.scroll_delta += sy;
                        if sx.abs() > 0.05 || sy.abs() > 0.05 {
                            input.using_gamepad = false;
                            input.using_touch = false;
                        }
                    }
                    _ => {}
                }

                if forward_to_app {
                    self.app.sendEvent(&event);
                }
            }

            self.app.updateWindows();
            self.sync_drawable_size();

            if !self.window.isVisible() {
                self.closed = true;
                self.set_cursor_locked(false);
                return false;
            }

            // Release pointer lock and clear held keys/buttons if window loses key focus.
            if !self.window.isKeyWindow() {
                if self.cursor_locked {
                    self.set_cursor_locked(false);
                }
                input.clear_held_inputs();
            } else {
                self.gamepad.poll(input);
            }

            input.window_width = self.drawable_w;
            input.window_height = self.drawable_h;
            input.cursor_locked = self.cursor_locked;
            input.has_hardware_keyboard = true;
            input.using_touch = false;
            true
        })
    }

    fn update_mouse_pos(&self, event: &NSEvent, input: &mut InputState) {
        let loc = event.locationInWindow();
        let scale = self.backing_scale as f32;
        let px = (loc.x as f32) * scale;
        let py = (self.drawable_h as f32) - (loc.y as f32) * scale;
        input.mouse_pos = Vec2::new(
            crate::math::clamp(px, 0.0, self.drawable_w as f32),
            crate::math::clamp(py, 0.0, self.drawable_h as f32),
        );
    }

    pub fn metal_layer(&self) -> Retained<CAMetalLayer> {
        self.metal_layer.clone()
    }

    pub fn drawable_size(&self) -> (u32, u32) {
        (self.drawable_w, self.drawable_h)
    }

    pub fn set_cursor_locked(&mut self, locked: bool) {
        // Only engage cursor lock while our window actually holds key focus.
        let want_locked = locked && self.window.isKeyWindow();

        if want_locked == self.cursor_locked {
            return;
        }
        self.cursor_locked = want_locked;
        self.lock_settle_events = if want_locked {
            CURSOR_LOCK_SETTLE_EVENTS
        } else {
            0
        };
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
        autoreleasepool(|_| {
            if self.cursor_locked {
                self.cursor_locked = false;
                unsafe {
                    let display = CGMainDisplayID();
                    let _ = CGAssociateMouseAndMouseCursorPosition(1);
                    let _ = CGDisplayShowCursor(display);
                }
            }
            self.window.close();
        });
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
        assert_eq!(map_macos_keycode(3), Some(Key::F));
        assert_eq!(map_macos_keycode(12), Some(Key::Q));
        assert_eq!(map_macos_keycode(14), Some(Key::E));
        assert_eq!(map_macos_keycode(15), Some(Key::R));
        assert_eq!(map_macos_keycode(17), Some(Key::T));
        assert_eq!(map_macos_keycode(9), Some(Key::V));
        assert_eq!(map_macos_keycode(8), Some(Key::C));
        assert_eq!(map_macos_keycode(5), Some(Key::G));
        assert_eq!(map_macos_keycode(6), Some(Key::Z));
        assert_eq!(map_macos_keycode(7), Some(Key::X));
        assert_eq!(map_macos_keycode(33), Some(Key::BracketLeft));
        assert_eq!(map_macos_keycode(30), Some(Key::BracketRight));
        assert_eq!(map_macos_keycode(34), Some(Key::I));
        assert_eq!(map_macos_keycode(35), Some(Key::P));
        assert_eq!(map_macos_keycode(38), Some(Key::J));
        assert_eq!(map_macos_keycode(40), Some(Key::K));
        assert_eq!(map_macos_keycode(37), Some(Key::L));
        assert_eq!(map_macos_keycode(45), Some(Key::N));
        assert_eq!(map_macos_keycode(11), Some(Key::B));
        assert_eq!(map_macos_keycode(46), Some(Key::M));
        assert_eq!(map_macos_keycode(49), Some(Key::Space));
        assert_eq!(map_macos_keycode(48), Some(Key::Tab));
        assert_eq!(map_macos_keycode(36), Some(Key::Enter));
        assert_eq!(map_macos_keycode(76), Some(Key::Enter));
        assert_eq!(map_macos_keycode(53), Some(Key::Escape));
        assert_eq!(map_macos_keycode(99), Some(Key::F3));
        assert_eq!(map_macos_keycode(18), Some(Key::Num1));
        assert_eq!(map_macos_keycode(19), Some(Key::Num2));
        assert_eq!(map_macos_keycode(20), Some(Key::Num3));
        assert_eq!(map_macos_keycode(21), Some(Key::Num4));
        assert_eq!(map_macos_keycode(23), Some(Key::Num5));
        assert_eq!(map_macos_keycode(22), Some(Key::Num6));
        assert_eq!(map_macos_keycode(123), Some(Key::Left));
        assert_eq!(map_macos_keycode(124), Some(Key::Right));
        assert_eq!(map_macos_keycode(125), Some(Key::Down));
        assert_eq!(map_macos_keycode(126), Some(Key::Up));
        assert_eq!(map_macos_keycode(255), None);
    }

    #[test]
    fn scroll_normalization_scales_trackpad_and_clamps_spikes() {
        let precise_up = normalize_scroll_delta(12.5, true);
        assert!((precise_up - 1.0).abs() < 1e-5);
        let precise_down = normalize_scroll_delta(-10.0, true);
        assert!((precise_down + 0.8).abs() < 1e-5);
        assert_eq!(normalize_scroll_delta(250.0, true), MAX_SCROLL_EVENT_DELTA);
        assert_eq!(
            normalize_scroll_delta(-250.0, true),
            -MAX_SCROLL_EVENT_DELTA
        );

        assert_eq!(normalize_scroll_delta(1.0, false), 1.0);
        assert_eq!(normalize_scroll_delta(-3.0, false), -3.0);
        assert_eq!(normalize_scroll_delta(20.0, false), MAX_SCROLL_EVENT_DELTA);
        assert_eq!(normalize_scroll_delta(f64::NAN, true), 0.0);
        assert_eq!(normalize_scroll_delta(f64::INFINITY, false), 0.0);
    }

    #[test]
    fn mouse_delta_filter_suppresses_lock_spike_and_gates_unlocked_motion() {
        let mut settle = CURSOR_LOCK_SETTLE_EVENTS;
        // First 2 events after cursor lock are swallowed even if huge warp spikes occur
        assert_eq!(
            filter_mouse_delta(640.0, -360.0, true, false, &mut settle),
            Vec2::ZERO
        );
        assert_eq!(settle, 1);
        assert_eq!(
            filter_mouse_delta(-420.0, 310.0, true, false, &mut settle),
            Vec2::ZERO
        );
        assert_eq!(settle, 0);

        // Subsequent locked deltas pass through clamped to [-120, 120]
        assert_eq!(
            filter_mouse_delta(14.5, -8.25, true, false, &mut settle),
            Vec2::new(14.5, -8.25)
        );
        assert_eq!(
            filter_mouse_delta(500.0, -500.0, true, false, &mut settle),
            Vec2::new(MAX_MOUSE_EVENT_DELTA, -MAX_MOUSE_EVENT_DELTA)
        );
        assert_eq!(
            filter_mouse_delta(f64::NAN, f64::NEG_INFINITY, true, false, &mut settle),
            Vec2::ZERO
        );

        // Unlocked cursor travel is ignored unless dragging with a mouse button held
        assert_eq!(
            filter_mouse_delta(22.0, -15.0, false, false, &mut settle),
            Vec2::ZERO
        );
        assert_eq!(
            filter_mouse_delta(22.0, -15.0, false, true, &mut settle),
            Vec2::new(22.0, -15.0)
        );
    }
}
