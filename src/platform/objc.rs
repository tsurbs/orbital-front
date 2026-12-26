//! Zero-dependency Objective-C runtime FFI helpers for macOS (`aarch64-apple-darwin`).
//!
//! All `objc_msgSend` dispatches use exact typed `extern "C"` function pointer casts,
//! matching the arm64 Apple ABI without external crates.

#![cfg(target_os = "macos")]
#![allow(dead_code)]

use core::ffi::{CStr, c_char, c_void};
use core::mem::transmute;

pub type Id = *mut c_void;
pub type Sel = *mut c_void;
pub type Class = *mut c_void;

pub const NIL: Id = core::ptr::null_mut();

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Class;
    fn sel_registerName(name: *const c_char) -> Sel;
    pub fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    pub static NSDefaultRunLoopMode: Id;
}

/// RAII wrapper around an Objective-C autorelease pool so temporary Cocoa/Metal
/// objects created during a frame or event poll are reclaimed immediately.
pub struct AutoreleasePool {
    token: *mut c_void,
}

impl AutoreleasePool {
    #[inline]
    pub fn new() -> Self {
        let token = unsafe { objc_autoreleasePoolPush() };
        Self { token }
    }
}

impl Default for AutoreleasePool {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AutoreleasePool {
    #[inline]
    fn drop(&mut self) {
        unsafe {
            objc_autoreleasePoolPop(self.token);
        }
    }
}

#[inline]
pub fn cls(name: &CStr) -> Class {
    unsafe { objc_getClass(name.as_ptr()) }
}

#[inline]
pub fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

#[inline]
pub unsafe fn msg_void(obj: Id, s: Sel) {
    let f: unsafe extern "C" fn(Id, Sel) = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_void_id(obj: Id, s: Sel, a: Id) {
    let f: unsafe extern "C" fn(Id, Sel, Id) = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_void_u8(obj: Id, s: Sel, a: u8) {
    let f: unsafe extern "C" fn(Id, Sel, u8) = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_void_usize(obj: Id, s: Sel, a: usize) {
    let f: unsafe extern "C" fn(Id, Sel, usize) = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_void_isize(obj: Id, s: Sel, a: isize) {
    let f: unsafe extern "C" fn(Id, Sel, isize) = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_void_f64(obj: Id, s: Sel, a: f64) {
    let f: unsafe extern "C" fn(Id, Sel, f64) = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_void_size(obj: Id, s: Sel, a: CGSize) {
    let f: unsafe extern "C" fn(Id, Sel, CGSize) = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_id(obj: Id, s: Sel) -> Id {
    let f: unsafe extern "C" fn(Id, Sel) -> Id = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_id_id(obj: Id, s: Sel, a: Id) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, Id) -> Id =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_id_usize(obj: Id, s: Sel, a: usize) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, usize) -> Id =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_u8(obj: Id, s: Sel) -> u8 {
    let f: unsafe extern "C" fn(Id, Sel) -> u8 = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_u8_isize(obj: Id, s: Sel, a: isize) -> u8 {
    let f: unsafe extern "C" fn(Id, Sel, isize) -> u8 =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s, a) }
}

#[inline]
pub unsafe fn msg_u16(obj: Id, s: Sel) -> u16 {
    let f: unsafe extern "C" fn(Id, Sel) -> u16 = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_usize(obj: Id, s: Sel) -> usize {
    let f: unsafe extern "C" fn(Id, Sel) -> usize = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_f64(obj: Id, s: Sel) -> f64 {
    let f: unsafe extern "C" fn(Id, Sel) -> f64 = unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_point(obj: Id, s: Sel) -> CGPoint {
    let f: unsafe extern "C" fn(Id, Sel) -> CGPoint =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_rect(obj: Id, s: Sel) -> CGRect {
    let f: unsafe extern "C" fn(Id, Sel) -> CGRect =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn msg_cstr(obj: Id, s: Sel) -> *const c_char {
    let f: unsafe extern "C" fn(Id, Sel) -> *const c_char =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, s) }
}

#[inline]
pub unsafe fn retain(obj: Id) -> Id {
    if !obj.is_null() {
        unsafe { msg_id(obj, sel(c"retain")) }
    } else {
        NIL
    }
}

#[inline]
pub unsafe fn release(obj: Id) {
    if !obj.is_null() {
        unsafe { msg_void(obj, sel(c"release")) }
    }
}

/// Creates an autoreleased `NSString` from a Rust `&str`. Must be called inside an `AutoreleasePool`.
pub unsafe fn nsstring(text: &str) -> Id {
    let cls_nsstring = cls(c"NSString");
    let alloc = unsafe { msg_id(cls_nsstring, sel(c"alloc")) };
    let init_sel = sel(c"initWithBytes:length:encoding:");
    let f: unsafe extern "C" fn(Id, Sel, *const u8, usize, usize) -> Id =
        unsafe { transmute(objc_msgSend as *const ()) };
    // NSUTF8StringEncoding = 4
    let obj = unsafe { f(alloc, init_sel, text.as_ptr(), text.len(), 4) };
    unsafe { msg_id(obj, sel(c"autorelease")) }
}

/// Converts an `NSString*` (or `NSError.localizedDescription`) to an owned Rust `String`.
pub unsafe fn nsstring_to_string(ns: Id) -> String {
    if ns.is_null() {
        return String::new();
    }
    let ptr = unsafe { msg_cstr(ns, sel(c"UTF8String")) };
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() }
    }
}
