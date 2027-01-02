//! Native Android JNI C-ABI entrypoint (`com.theourban.orbitalfront.NativeBridge`)
//! and raw NDK `JNI` / `liblog` bridge with zero external Rust crates.
//!
//! Exports `JNI_OnLoad` and all `Java_com_theourban_orbitalfront_NativeBridge_*`
//! methods documented in `android/JNI_ABI.md`.

#![cfg(target_os = "android")]

use core::ffi::{CStr, c_char, c_int, c_void};
use core::ptr;
use std::ffi::CString;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::audio::AudioEngine;
use crate::controls::{parse_bindings, serialize_bindings_into};
use crate::math::{Vec2, clamp};
use crate::net::ws_android;
use crate::observability::{FrameMetrics, MapOverrides, Telemetry};
use crate::platform::HapticsEngine;
use crate::platform::gamepad::GamepadSnapshot;
use crate::procgen;
use crate::procgen::grass::{GRASS_MESH_COUNT, build_grass_meshes};
use crate::render::frame_pack::{
    DrawBatch, FramePacker, MAX_POINT_LIGHTS, build_frame_uniforms, pack_point_lights,
};
use crate::render::gles3::{Gles3FrameData, Gles3Renderer};
use crate::render::grass::{GrassField, GrassInstance};
use crate::sim::Simulation;
use crate::types::{AltitudeRegime, GamePhase, InputState, Key, MeshData, MeshId, PointLight};

const FIXED_DT: f32 = 1.0 / 60.0;
const MAX_FIXED_STEPS_PER_FRAME: u32 = 6;
const TOTAL_MESH_COUNT: usize = MeshId::COUNT + GRASS_MESH_COUNT; // 44 + 4 = 48
const MAX_MOUSE_EVENT_DELTA: f32 = 120.0;

/// Bitmask flags returned by `NativeBridge.nativeFrame(dtSec)`.
pub const FLAG_IN_GAMEPLAY: i32 = 1 << 0;
pub const FLAG_IN_LOBBY_TEXT_INPUT: i32 = 1 << 1;
pub const FLAG_PERF_MODE: i32 = 1 << 2;
pub const FLAG_HAPTICS_ENABLED: i32 = 1 << 3;

// ============================================================================
// Android NDK `liblog` FFI (`__android_log_write`)
// ============================================================================

const ANDROID_LOG_INFO: c_int = 4;
const ANDROID_LOG_WARN: c_int = 5;
const ANDROID_LOG_ERROR: c_int = 6;
const ANDROID_LOG_FATAL: c_int = 7;

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

fn log_write(prio: c_int, msg: &str) {
    let clean = CString::new(msg.replace('\0', " "))
        .unwrap_or_else(|_| CString::new("log message error").expect("static cstr"));
    unsafe {
        __android_log_write(prio, c"OrbitalFront".as_ptr(), clean.as_ptr());
    }
}

pub(crate) fn log_info(msg: &str) {
    log_write(ANDROID_LOG_INFO, msg);
}

pub(crate) fn log_warn(msg: &str) {
    log_write(ANDROID_LOG_WARN, msg);
}

pub(crate) fn log_error(msg: &str) {
    log_write(ANDROID_LOG_ERROR, msg);
}

// ============================================================================
// Raw NDK JNI C-ABI Definitions (`jni.h`, Verified Against Android NDK r30)
// ============================================================================

#[allow(non_camel_case_types)]
pub type jboolean = u8;
#[allow(non_camel_case_types)]
pub type jbyte = i8;
#[allow(non_camel_case_types)]
pub type jint = i32;
#[allow(non_camel_case_types)]
pub type jlong = i64;
#[allow(non_camel_case_types)]
pub type jfloat = f32;
#[allow(non_camel_case_types)]
pub type jsize = jint;
#[allow(non_camel_case_types)]
pub type jobject = *mut c_void;
#[allow(non_camel_case_types)]
pub type jclass = jobject;
#[allow(non_camel_case_types)]
pub type jstring = jobject;
#[allow(non_camel_case_types)]
pub type jarray = jobject;
#[allow(non_camel_case_types)]
pub type jbyteArray = jarray;
#[allow(non_camel_case_types)]
pub type jmethodID = *mut c_void;

/// `JNIEnv` is `const struct JNINativeInterface*`; JNI functions receive `*mut JNIEnv`.
pub type JNIEnv = *const *const c_void;
/// `JavaVM` is `const struct JNIInvokeInterface*`; `JNI_OnLoad` receives `*mut JavaVM`.
pub type JavaVM = *const *const c_void;

pub const JNI_VERSION_1_6: jint = 0x0001_0006;
const JNI_OK: jint = 0;
const JNI_EDETACHED: jint = -2;

#[repr(C)]
#[derive(Clone, Copy)]
union JValue {
    i: jint,
    l: jobject,
    _pad: jlong,
}

const _: () = {
    assert!(core::mem::size_of::<JValue>() == 8);
};

// Exact `JNIInvokeInterface` function-table indices from NDK `jni.h`
const VM_ATTACH_CURRENT_THREAD: usize = 4;
const VM_DETACH_CURRENT_THREAD: usize = 5;
const VM_GET_ENV: usize = 6;

// Exact `JNINativeInterface` function-table indices from NDK `jni.h`
const ENV_FIND_CLASS: usize = 6;
const ENV_EXCEPTION_CLEAR: usize = 17;
const ENV_NEW_GLOBAL_REF: usize = 21;
const ENV_DELETE_LOCAL_REF: usize = 23;
const ENV_GET_STATIC_METHOD_ID: usize = 113;
const ENV_CALL_STATIC_VOID_METHOD_A: usize = 143;
const ENV_NEW_STRING_UTF: usize = 167;
const ENV_GET_STRING_UTF_CHARS: usize = 169;
const ENV_RELEASE_STRING_UTF_CHARS: usize = 170;
const ENV_GET_ARRAY_LENGTH: usize = 171;
const ENV_NEW_BYTE_ARRAY: usize = 176;
const ENV_GET_BYTE_ARRAY_REGION: usize = 200;
const ENV_SET_BYTE_ARRAY_REGION: usize = 208;
const ENV_EXCEPTION_CHECK: usize = 228;

#[inline]
unsafe fn jni_find_class(env: *mut JNIEnv, name: &CStr) -> jclass {
    let f: unsafe extern "C" fn(*mut JNIEnv, *const c_char) -> jclass =
        unsafe { core::mem::transmute(*(*env).add(ENV_FIND_CLASS)) };
    unsafe { f(env, name.as_ptr()) }
}

#[inline]
unsafe fn jni_exception_check(env: *mut JNIEnv) -> bool {
    let f: unsafe extern "C" fn(*mut JNIEnv) -> jboolean =
        unsafe { core::mem::transmute(*(*env).add(ENV_EXCEPTION_CHECK)) };
    unsafe { f(env) != 0 }
}

#[inline]
unsafe fn jni_exception_clear(env: *mut JNIEnv) {
    let f: unsafe extern "C" fn(*mut JNIEnv) =
        unsafe { core::mem::transmute(*(*env).add(ENV_EXCEPTION_CLEAR)) };
    unsafe { f(env) };
}

#[inline]
unsafe fn jni_new_global_ref(env: *mut JNIEnv, obj: jobject) -> jobject {
    let f: unsafe extern "C" fn(*mut JNIEnv, jobject) -> jobject =
        unsafe { core::mem::transmute(*(*env).add(ENV_NEW_GLOBAL_REF)) };
    unsafe { f(env, obj) }
}

#[inline]
unsafe fn jni_delete_local_ref(env: *mut JNIEnv, obj: jobject) {
    if obj.is_null() {
        return;
    }
    let f: unsafe extern "C" fn(*mut JNIEnv, jobject) =
        unsafe { core::mem::transmute(*(*env).add(ENV_DELETE_LOCAL_REF)) };
    unsafe { f(env, obj) };
}

#[inline]
unsafe fn jni_get_static_method_id(
    env: *mut JNIEnv,
    cls: jclass,
    name: &CStr,
    sig: &CStr,
) -> jmethodID {
    let f: unsafe extern "C" fn(*mut JNIEnv, jclass, *const c_char, *const c_char) -> jmethodID =
        unsafe { core::mem::transmute(*(*env).add(ENV_GET_STATIC_METHOD_ID)) };
    unsafe { f(env, cls, name.as_ptr(), sig.as_ptr()) }
}

#[inline]
unsafe fn jni_call_static_void_method_a(
    env: *mut JNIEnv,
    cls: jclass,
    mid: jmethodID,
    args: *const JValue,
) {
    let f: unsafe extern "C" fn(*mut JNIEnv, jclass, jmethodID, *const JValue) =
        unsafe { core::mem::transmute(*(*env).add(ENV_CALL_STATIC_VOID_METHOD_A)) };
    unsafe { f(env, cls, mid, args) };
}

#[inline]
unsafe fn jni_new_string_utf(env: *mut JNIEnv, text: &str) -> jstring {
    let cstr = CString::new(text.replace('\0', " "))
        .unwrap_or_else(|_| CString::new("").expect("empty cstr"));
    let f: unsafe extern "C" fn(*mut JNIEnv, *const c_char) -> jstring =
        unsafe { core::mem::transmute(*(*env).add(ENV_NEW_STRING_UTF)) };
    unsafe { f(env, cstr.as_ptr()) }
}

unsafe fn jni_read_string(env: *mut JNIEnv, s: jstring) -> Option<String> {
    if env.is_null() || s.is_null() {
        return None;
    }
    let get_chars: unsafe extern "C" fn(*mut JNIEnv, jstring, *mut jboolean) -> *const c_char =
        unsafe { core::mem::transmute(*(*env).add(ENV_GET_STRING_UTF_CHARS)) };
    let rel_chars: unsafe extern "C" fn(*mut JNIEnv, jstring, *const c_char) =
        unsafe { core::mem::transmute(*(*env).add(ENV_RELEASE_STRING_UTF_CHARS)) };
    let ptr = unsafe { get_chars(env, s, ptr::null_mut()) };
    if ptr.is_null() {
        if unsafe { jni_exception_check(env) } {
            unsafe { jni_exception_clear(env) };
        }
        return None;
    }
    let owned = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { rel_chars(env, s, ptr) };
    Some(owned)
}

unsafe fn jni_read_byte_array(env: *mut JNIEnv, arr: jbyteArray) -> Vec<u8> {
    if env.is_null() || arr.is_null() {
        return Vec::new();
    }
    let get_len: unsafe extern "C" fn(*mut JNIEnv, jarray) -> jsize =
        unsafe { core::mem::transmute(*(*env).add(ENV_GET_ARRAY_LENGTH)) };
    let len = unsafe { get_len(env, arr) };
    if len <= 0 {
        return Vec::new();
    }
    let mut out = vec![0u8; len as usize];
    let get_region: unsafe extern "C" fn(*mut JNIEnv, jbyteArray, jsize, jsize, *mut jbyte) =
        unsafe { core::mem::transmute(*(*env).add(ENV_GET_BYTE_ARRAY_REGION)) };
    unsafe {
        get_region(env, arr, 0, len, out.as_mut_ptr().cast::<jbyte>());
        if jni_exception_check(env) {
            jni_exception_clear(env);
            out.clear();
        }
    }
    out
}

unsafe fn jni_new_byte_array(env: *mut JNIEnv, bytes: &[u8]) -> jbyteArray {
    let new_arr: unsafe extern "C" fn(*mut JNIEnv, jsize) -> jbyteArray =
        unsafe { core::mem::transmute(*(*env).add(ENV_NEW_BYTE_ARRAY)) };
    let arr = unsafe { new_arr(env, bytes.len() as jsize) };
    if arr.is_null() {
        return ptr::null_mut();
    }
    if !bytes.is_empty() {
        let set_region: unsafe extern "C" fn(*mut JNIEnv, jbyteArray, jsize, jsize, *const jbyte) =
            unsafe { core::mem::transmute(*(*env).add(ENV_SET_BYTE_ARRAY_REGION)) };
        unsafe {
            set_region(
                env,
                arr,
                0,
                bytes.len() as jsize,
                bytes.as_ptr().cast::<jbyte>(),
            );
        }
    }
    arr
}

// ============================================================================
// Cached `JavaVM*` + `HttpWsBridge` Static Method Bridge (for `ws_android.rs`)
// ============================================================================

pub(crate) mod jni_bridge {
    use super::*;

    struct CachedBridge {
        vm: *mut JavaVM,
        bridge_cls: jclass,
        m_http_get: jmethodID,
        m_http_post: jmethodID,
        m_ws_connect: jmethodID,
        m_ws_send: jmethodID,
        m_ws_close: jmethodID,
    }

    // `JavaVM*`, global `jclass` references, and `jmethodID`s are thread-safe across JNI threads.
    unsafe impl Send for CachedBridge {}

    impl CachedBridge {
        const fn empty() -> Self {
            Self {
                vm: ptr::null_mut(),
                bridge_cls: ptr::null_mut(),
                m_http_get: ptr::null_mut(),
                m_http_post: ptr::null_mut(),
                m_ws_connect: ptr::null_mut(),
                m_ws_send: ptr::null_mut(),
                m_ws_close: ptr::null_mut(),
            }
        }
    }

    static BRIDGE: Mutex<CachedBridge> = Mutex::new(CachedBridge::empty());

    pub(crate) fn init_from_vm(vm: *mut JavaVM, env: *mut JNIEnv) {
        let mut guard = BRIDGE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.vm = vm;
        if env.is_null() {
            return;
        }
        unsafe {
            let local_cls = jni_find_class(env, c"com/theourban/orbitalfront/HttpWsBridge");
            if local_cls.is_null() || jni_exception_check(env) {
                if jni_exception_check(env) {
                    jni_exception_clear(env);
                }
                log_warn("HttpWsBridge class not found during JNI_OnLoad");
                return;
            }
            let global_cls = jni_new_global_ref(env, local_cls);
            jni_delete_local_ref(env, local_cls);
            if global_cls.is_null() {
                log_warn("Failed to create global ref for HttpWsBridge");
                return;
            }

            unsafe fn lookup_static_method(
                env: *mut JNIEnv,
                cls: jclass,
                name: &CStr,
                sig: &CStr,
            ) -> jmethodID {
                let mid = unsafe { jni_get_static_method_id(env, cls, name, sig) };
                if unsafe { jni_exception_check(env) } {
                    unsafe { jni_exception_clear(env) };
                    log_warn(&format!(
                        "HttpWsBridge static method missing during JNI_OnLoad: {}",
                        name.to_string_lossy()
                    ));
                    return ptr::null_mut();
                }
                mid
            }

            let m_http_get =
                lookup_static_method(env, global_cls, c"httpGet", c"(ILjava/lang/String;)V");
            let m_http_post = lookup_static_method(
                env,
                global_cls,
                c"httpPost",
                c"(ILjava/lang/String;Ljava/lang/String;)V",
            );
            let m_ws_connect =
                lookup_static_method(env, global_cls, c"wsConnect", c"(ILjava/lang/String;)V");
            let m_ws_send = lookup_static_method(env, global_cls, c"wsSend", c"(I[B)V");
            let m_ws_close = lookup_static_method(env, global_cls, c"wsClose", c"(I)V");

            guard.bridge_cls = global_cls;
            guard.m_http_get = m_http_get;
            guard.m_http_post = m_http_post;
            guard.m_ws_connect = m_ws_connect;
            guard.m_ws_send = m_ws_send;
            guard.m_ws_close = m_ws_close;
        }
    }

    fn snapshot_handles() -> (
        *mut JavaVM,
        jclass,
        jmethodID,
        jmethodID,
        jmethodID,
        jmethodID,
        jmethodID,
    ) {
        let g = BRIDGE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (
            g.vm,
            g.bridge_cls,
            g.m_http_get,
            g.m_http_post,
            g.m_ws_connect,
            g.m_ws_send,
            g.m_ws_close,
        )
    }

    /// Safely acquires a `JNIEnv*` for the current thread via `GetEnv` / `AttachCurrentThread`,
    /// detaching ONLY if this call attached the thread.
    fn with_jni_env<F>(vm: *mut JavaVM, f: F) -> bool
    where
        F: FnOnce(*mut JNIEnv) -> bool,
    {
        if vm.is_null() {
            return false;
        }
        unsafe {
            let get_env: unsafe extern "C" fn(*mut JavaVM, *mut *mut c_void, jint) -> jint =
                core::mem::transmute(*(*vm).add(VM_GET_ENV));
            let mut env_void: *mut c_void = ptr::null_mut();
            let st = get_env(vm, &mut env_void, JNI_VERSION_1_6);
            let (env, attached) = if st == JNI_OK && !env_void.is_null() {
                (env_void as *mut JNIEnv, false)
            } else if st == JNI_EDETACHED {
                let attach: unsafe extern "C" fn(
                    *mut JavaVM,
                    *mut *mut JNIEnv,
                    *mut c_void,
                ) -> jint = core::mem::transmute(*(*vm).add(VM_ATTACH_CURRENT_THREAD));
                let mut attached_env: *mut JNIEnv = ptr::null_mut();
                if attach(vm, &mut attached_env, ptr::null_mut()) != JNI_OK
                    || attached_env.is_null()
                {
                    return false;
                }
                (attached_env, true)
            } else {
                return false;
            };

            let ok = f(env);

            if jni_exception_check(env) {
                jni_exception_clear(env);
                log_error("JNI exception raised while invoking HttpWsBridge");
            }

            if attached {
                let detach: unsafe extern "C" fn(*mut JavaVM) -> jint =
                    core::mem::transmute(*(*vm).add(VM_DETACH_CURRENT_THREAD));
                let _ = detach(vm);
            }
            ok
        }
    }

    pub(crate) fn call_http_get(req_id: i32, url: &str) -> bool {
        let (vm, cls, mid, _, _, _, _) = snapshot_handles();
        if cls.is_null() || mid.is_null() {
            return false;
        }
        with_jni_env(vm, |env| unsafe {
            let j_url = jni_new_string_utf(env, url);
            if j_url.is_null() {
                return false;
            }
            let args = [JValue { i: req_id }, JValue { l: j_url }];
            jni_call_static_void_method_a(env, cls, mid, args.as_ptr());
            jni_delete_local_ref(env, j_url);
            !jni_exception_check(env)
        })
    }

    pub(crate) fn call_http_post(req_id: i32, url: &str, body: &str) -> bool {
        let (vm, cls, _, mid, _, _, _) = snapshot_handles();
        if cls.is_null() || mid.is_null() {
            return false;
        }
        with_jni_env(vm, |env| unsafe {
            let j_url = jni_new_string_utf(env, url);
            if j_url.is_null() || jni_exception_check(env) {
                if jni_exception_check(env) {
                    jni_exception_clear(env);
                }
                jni_delete_local_ref(env, j_url);
                return false;
            }
            let j_body = jni_new_string_utf(env, body);
            if j_body.is_null() || jni_exception_check(env) {
                if jni_exception_check(env) {
                    jni_exception_clear(env);
                }
                jni_delete_local_ref(env, j_url);
                jni_delete_local_ref(env, j_body);
                return false;
            }
            let args = [
                JValue { i: req_id },
                JValue { l: j_url },
                JValue { l: j_body },
            ];
            jni_call_static_void_method_a(env, cls, mid, args.as_ptr());
            jni_delete_local_ref(env, j_url);
            jni_delete_local_ref(env, j_body);
            !jni_exception_check(env)
        })
    }

    pub(crate) fn call_ws_connect(conn_id: i32, url: &str) -> bool {
        let (vm, cls, _, _, mid, _, _) = snapshot_handles();
        if cls.is_null() || mid.is_null() {
            return false;
        }
        with_jni_env(vm, |env| unsafe {
            let j_url = jni_new_string_utf(env, url);
            if j_url.is_null() {
                return false;
            }
            let args = [JValue { i: conn_id }, JValue { l: j_url }];
            jni_call_static_void_method_a(env, cls, mid, args.as_ptr());
            jni_delete_local_ref(env, j_url);
            !jni_exception_check(env)
        })
    }

    pub(crate) fn call_ws_send(conn_id: i32, bytes: &[u8]) -> bool {
        let (vm, cls, _, _, _, mid, _) = snapshot_handles();
        if cls.is_null() || mid.is_null() {
            return false;
        }
        with_jni_env(vm, |env| unsafe {
            let j_arr = jni_new_byte_array(env, bytes);
            if j_arr.is_null() {
                return false;
            }
            let args = [JValue { i: conn_id }, JValue { l: j_arr }];
            jni_call_static_void_method_a(env, cls, mid, args.as_ptr());
            jni_delete_local_ref(env, j_arr);
            !jni_exception_check(env)
        })
    }

    pub(crate) fn call_ws_close(conn_id: i32) -> bool {
        let (vm, cls, _, _, _, _, mid) = snapshot_handles();
        if cls.is_null() || mid.is_null() {
            return false;
        }
        with_jni_env(vm, |env| unsafe {
            let args = [JValue { i: conn_id }];
            jni_call_static_void_method_a(env, cls, mid, args.as_ptr());
            !jni_exception_check(env)
        })
    }
}

// ============================================================================
// Android Engine State
// ============================================================================

struct AndroidEngine {
    sim: Simulation,
    audio: AudioEngine,
    haptics: HapticsEngine,
    telemetry: Telemetry,
    renderer: Gles3Renderer,
    input: InputState,
    config_path: Option<PathBuf>,
    campaign_path: Option<PathBuf>,
    width: u32,
    height: u32,
    accumulator: f32,
    uploaded_map_rev: u32,
    pending_perf_mode: Option<bool>,

    meshes: Vec<MeshData>,
    grass_field: GrassField,
    packer: FramePacker,
    lights: Vec<PointLight>,
    grass_instances: Vec<GrassInstance>,
    grass_batches: Vec<DrawBatch>,
}

static ENGINE: Mutex<Option<Box<AndroidEngine>>> = Mutex::new(None);

#[inline]
fn lock_engine() -> std::sync::MutexGuard<'static, Option<Box<AndroidEngine>>> {
    ENGINE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

const fn key_from_index(idx: i32) -> Option<Key> {
    match idx {
        0 => Some(Key::W),
        1 => Some(Key::A),
        2 => Some(Key::S),
        3 => Some(Key::D),
        4 => Some(Key::Q),
        5 => Some(Key::E),
        6 => Some(Key::R),
        7 => Some(Key::V),
        8 => Some(Key::C),
        9 => Some(Key::G),
        10 => Some(Key::Space),
        11 => Some(Key::Shift),
        12 => Some(Key::Ctrl),
        13 => Some(Key::Tab),
        14 => Some(Key::Enter),
        15 => Some(Key::Escape),
        16 => Some(Key::F3),
        17 => Some(Key::Num1),
        18 => Some(Key::Num2),
        19 => Some(Key::Num3),
        20 => Some(Key::Num4),
        21 => Some(Key::Left),
        22 => Some(Key::Right),
        23 => Some(Key::Up),
        24 => Some(Key::Down),
        25 => Some(Key::F),
        26 => Some(Key::I),
        27 => Some(Key::J),
        28 => Some(Key::K),
        29 => Some(Key::L),
        30 => Some(Key::Z),
        31 => Some(Key::Alt),
        32 => Some(Key::BracketLeft),
        33 => Some(Key::BracketRight),
        34 => Some(Key::T),
        35 => Some(Key::P),
        36 => Some(Key::N),
        37 => Some(Key::B),
        38 => Some(Key::M),
        39 => Some(Key::Num5),
        40 => Some(Key::Num6),
        41 => Some(Key::H),
        42 => Some(Key::X),
        _ => None,
    }
}

fn save_controls_file(path: &PathBuf, bindings: &crate::controls::ControlBindings) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut buf = [0u8; 512];
    let len = serialize_bindings_into(bindings, &mut buf);
    let _ = std::fs::write(path, &buf[..len]);
}

// ============================================================================
// Exported JNI Entrypoints (`JNI_OnLoad` + `NativeBridge.*`)
// ============================================================================

/// Called automatically by the Android runtime when `System.loadLibrary("orbital_front_android")` runs.
///
/// Caches `JavaVM*` and a global reference to `com/theourban/orbitalfront/HttpWsBridge`
/// along with its 5 static method IDs, and installs a `logcat` panic hook.
///
/// # Safety
/// `vm` must be a valid `JavaVM*` provided by the Android JVM.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn JNI_OnLoad(vm: *mut JavaVM, _reserved: *mut c_void) -> jint {
    std::panic::set_hook(Box::new(|info| {
        log_write(ANDROID_LOG_FATAL, &format!("Rust panic: {info}"));
    }));

    if !vm.is_null() {
        let get_env: unsafe extern "C" fn(*mut JavaVM, *mut *mut c_void, jint) -> jint =
            unsafe { core::mem::transmute(*(*vm).add(VM_GET_ENV)) };
        let mut env_void: *mut c_void = ptr::null_mut();
        if unsafe { get_env(vm, &mut env_void, JNI_VERSION_1_6) } == JNI_OK && !env_void.is_null() {
            jni_bridge::init_from_vm(vm, env_void as *mut JNIEnv);
        } else {
            jni_bridge::init_from_vm(vm, ptr::null_mut());
        }
    }

    log_info("JNI_OnLoad initialized orbital_front_android");
    JNI_VERSION_1_6
}

/// Initializes simulation, low-latency `AAudio`, procedural meshes, and `controls.cfg` persistence.
///
/// # Safety
/// Called by the JVM for `NativeBridge.nativeInit(Int, Int, Int, String)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeInit(
    env: *mut JNIEnv,
    _class: jclass,
    seed: jint,
    width: jint,
    height: jint,
    config_dir: jstring,
) {
    let w = width.max(1) as u32;
    let h = height.max(1) as u32;
    let cfg_dir = unsafe { jni_read_string(env, config_dir) }.filter(|s| !s.trim().is_empty());
    let cfg_path = cfg_dir.as_ref().map(|dir| {
        let mut p = PathBuf::from(dir);
        p.push("controls.cfg");
        p
    });
    let camp_path = cfg_dir.map(|dir| {
        let mut p = PathBuf::from(dir);
        p.push("campaign.cfg");
        p
    });

    let mut sim = Simulation::new_with_overrides(seed as u32 as u64, MapOverrides::default());
    sim.using_touch = true;
    sim.has_hardware_keyboard = false;
    sim.campaign.persist_enabled = true;
    if let Some(ref path) = cfg_path
        && let Ok(text) = std::fs::read_to_string(path)
    {
        sim.set_controls(parse_bindings(&text));
        let _ = sim.take_controls_dirty();
    }
    if let Some(ref path) = camp_path
        && let Some(loaded) = crate::campaign::load_campaign_from_path(path)
    {
        sim.load_saved_campaign(loaded);
    }

    let mut meshes = Vec::with_capacity(TOTAL_MESH_COUNT);
    for (_, data) in procgen::build_all_meshes(&sim.world.map) {
        meshes.push(data);
    }
    for grass_mesh in build_grass_meshes() {
        meshes.push(grass_mesh);
    }

    let mut packer = FramePacker::new();
    packer.set_mesh_bounds_from_slice(&meshes);

    let uploaded_map_rev = sim.map_generation_rev;
    let engine = Box::new(AndroidEngine {
        sim,
        audio: AudioEngine::new(false),
        haptics: HapticsEngine::new(true, false),
        telemetry: Telemetry::new_in_memory(15),
        renderer: Gles3Renderer::new(w, h),
        input: InputState {
            window_width: w,
            window_height: h,
            using_touch: true,
            has_hardware_keyboard: false,
            ..InputState::default()
        },
        config_path: cfg_path,
        campaign_path: camp_path,
        width: w,
        height: h,
        accumulator: 0.0,
        uploaded_map_rev,
        pending_perf_mode: None,
        meshes,
        grass_field: GrassField::new(),
        packer,
        lights: Vec::with_capacity(MAX_POINT_LIGHTS),
        grass_instances: Vec::with_capacity(4096),
        grass_batches: Vec::with_capacity(GRASS_MESH_COUNT),
    });

    *lock_engine() = Some(engine);
    log_info("NativeBridge.nativeInit complete");
}

/// Initializes or rebuilds all OpenGL ES 3.0 GPU state on `GLSurfaceView.Renderer.onSurfaceCreated()`.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceCreated(
    _env: *mut JNIEnv,
    _class: jclass,
) {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        log_warn("nativeSurfaceCreated called before nativeInit");
        return;
    };
    if let Some(perf) = eng.pending_perf_mode.take() {
        eng.renderer.set_perf_mode(perf);
    }
    if let Err(err) = eng.renderer.on_surface_created(&eng.meshes) {
        log_error(&format!("GLES3 on_surface_created failed: {err}"));
    } else {
        log_info("GLES3 surface created and GPU resources uploaded");
    }
}

/// Updates viewport dimensions and recreates HDR/bloom FBOs on `GLSurfaceView.Renderer.onSurfaceChanged()`.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceChanged(
    _env: *mut JNIEnv,
    _class: jclass,
    width: jint,
    height: jint,
) {
    let w = width.max(1) as u32;
    let h = height.max(1) as u32;
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    eng.width = w;
    eng.height = h;
    eng.input.window_width = w;
    eng.input.window_height = h;
    if let Err(err) = eng.renderer.on_surface_changed(w, h) {
        log_error(&format!("GLES3 on_surface_changed failed: {err}"));
    }
}

/// Steps fixed 60 Hz simulation, updates outdoor grass, hot-swaps rebuilt map meshes,
/// and renders the full 5-pass GLES3 HDR frame directly in Rust.
///
/// Returns bitmask flags:
/// - `bit 0 (1)`: `in_gameplay`
/// - `bit 1 (2)`: `in_lobby_text_input`
/// - `bit 2 (4)`: `perf_mode`
/// - `bit 3 (8)`: `haptics_enabled`
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeFrame(
    _env: *mut JNIEnv,
    _class: jclass,
    dt_sec: jfloat,
) -> jint {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return 0;
    };

    if let Some(perf) = eng.pending_perf_mode.take() {
        eng.renderer.set_perf_mode(perf);
    }

    let raw_dt = if dt_sec.is_finite() && dt_sec > 0.0 {
        dt_sec.min(0.1)
    } else {
        0.0
    };
    eng.accumulator += raw_dt;

    let mut steps = 0u32;
    while eng.accumulator >= FIXED_DT && steps < MAX_FIXED_STEPS_PER_FRAME {
        let (cues, engine_state) = eng.sim.step(FIXED_DT, &eng.input);
        eng.audio.push_cues(&cues);
        eng.audio.update_engine(&engine_state);
        eng.haptics.set_enabled(eng.sim.haptics_enabled);
        eng.haptics.queue_pending(eng.sim.take_haptics());
        eng.input.begin_frame();
        eng.accumulator -= FIXED_DT;
        steps += 1;
    }
    if steps == MAX_FIXED_STEPS_PER_FRAME && eng.accumulator > FIXED_DT {
        eng.accumulator = 0.0;
    }
    eng.haptics.set_enabled(eng.sim.haptics_enabled);
    let _ = eng.haptics.flush_rumble(raw_dt);

    // Persist controls.cfg if player modified bindings or sensitivity
    if eng.sim.take_controls_dirty()
        && let Some(ref path) = eng.config_path
    {
        save_controls_file(path, &eng.sim.controls);
    }
    // Persist campaign.cfg when Galactic Campaign state changed (0 JNI ABI changes!)
    if eng.sim.campaign.persist_enabled
        && eng.sim.campaign.take_dirty()
        && let Some(ref path) = eng.campaign_path
        && let Some(state) = eng.sim.campaign_for_save()
    {
        let _ = crate::campaign::save_campaign_to_path(state, path);
    }

    // Live hot-swap Terrain (0) & PlanetSphere (23) when map generation revision advances
    if eng.sim.map_generation_rev != eng.uploaded_map_rev {
        let map_meshes = procgen::build_map_meshes(&eng.sim.world.map);
        for (id, data) in map_meshes {
            let idx = id.index();
            if idx < eng.meshes.len() {
                eng.packer.set_mesh_bounds(id, &data);
                eng.meshes[idx] = data;
                if eng.renderer.is_surface_ready() {
                    eng.renderer.upload_mesh(idx, &eng.meshes[idx]);
                }
            }
        }
        eng.uploaded_map_rev = eng.sim.map_generation_rev;
    }

    let aspect = (eng.width as f32) / (eng.height as f32).max(1.0);
    let snap_telemetry = eng.telemetry.snapshot();
    let snapshot = eng.sim.build_snapshot(&snap_telemetry, aspect);

    let in_campaign = snapshot.hud.game_phase == GamePhase::Campaign;
    if !in_campaign {
        eng.grass_field.update(
            &eng.sim.world,
            snapshot.camera_eye,
            snapshot.camera_altitude,
        );
    }

    let (mut uniforms, basis, _) = build_frame_uniforms(&snapshot, eng.width, eng.height, true);
    pack_point_lights(&snapshot.lights, &basis, &mut uniforms, &mut eng.lights);

    let mut total_instances =
        eng.packer
            .prepare_instance_batches(&snapshot, &basis, basis.shadow_fade > 0.01);
    if !in_campaign {
        total_instances += eng
            .packer
            .collect_grass(&eng.grass_field, &snapshot, &basis);
        eng.packer.pack_grass_contiguous(
            &eng.grass_field,
            &mut eng.grass_instances,
            &mut eng.grass_batches,
        );
    } else {
        eng.grass_instances.clear();
        eng.grass_batches.clear();
    }
    eng.packer.pack_hud(&snapshot, eng.width, eng.height);

    let frame_data = Gles3FrameData {
        uniforms: &uniforms,
        lights: &eng.lights,
        staged_instances: &eng.packer.staged_instances,
        shadow_range: eng.packer.shadow_range,
        shadow_batches: &eng.packer.shadow_batches,
        opaque_range: eng.packer.opaque_range,
        opaque_batches: &eng.packer.opaque_batches,
        transparent_range: eng.packer.transparent_range,
        transparent_batches: &eng.packer.transparent_batches,
        additive_range: eng.packer.additive_range,
        additive_batches: &eng.packer.additive_batches,
        grass_instances: &eng.grass_instances,
        grass_batches: &eng.grass_batches,
        hud_quads: &eng.packer.hud_quads,
    };
    let stats = eng.renderer.render_frame(&frame_data);

    let frame_ms = if raw_dt > 0.0 {
        raw_dt * 1000.0
    } else {
        16.667
    };
    eng.telemetry.record_frame(
        eng.sim.time,
        FrameMetrics {
            frame_ms,
            sim_ms: 0.0,
            render_ms: 0.0,
            draw_calls: stats.draw_calls,
            instances: total_instances,
            altitude_m: snapshot.camera_altitude,
            regime: AltitudeRegime::from_altitude(snapshot.camera_altitude),
            player_pos: snapshot.camera_eye,
        },
    );

    let in_gameplay = snapshot.hud.game_phase == GamePhase::Playing;
    eng.input.cursor_locked = in_gameplay;

    let mut flags: i32 = 0;
    if in_gameplay {
        flags |= FLAG_IN_GAMEPLAY;
    }
    if snapshot.hud.game_phase == GamePhase::Lobby && eng.sim.mp.lobby.code_focused {
        flags |= FLAG_IN_LOBBY_TEXT_INPUT;
    }
    if eng.renderer.perf_mode() {
        flags |= FLAG_PERF_MODE;
    }
    if eng.sim.haptics_enabled {
        flags |= FLAG_HAPTICS_ENABLED;
    }
    flags
}

/// Silences & releases `AAudio` and clears held inputs when the Activity pauses.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeOnPause(
    _env: *mut JNIEnv,
    _class: jclass,
) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.clear_held_inputs();
        eng.input.cursor_locked = false;
        eng.audio.pause();
    }
}

/// Reopens low-latency `AAudio` when the Activity resumes.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeOnResume(
    _env: *mut JNIEnv,
    _class: jclass,
) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.audio.resume();
    }
}

/// Shuts down audio, network connections, and engine state on Activity destroy.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeDestroy(
    _env: *mut JNIEnv,
    _class: jclass,
) {
    let taken = lock_engine().take();
    if let Some(mut eng) = taken {
        eng.audio.shutdown();
        drop(eng);
    }
    log_info("NativeBridge.nativeDestroy complete");
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeKey(
    _env: *mut JNIEnv,
    _class: jclass,
    key_idx: jint,
    down: jboolean,
) {
    let Some(key) = key_from_index(key_idx) else {
        return;
    };
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.set_key(key, down != 0);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeTextChar(
    _env: *mut JNIEnv,
    _class: jclass,
    ascii: jint,
) {
    if !(0..=127).contains(&ascii) {
        return;
    }
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.push_typed_ascii(ascii as u8);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeBackspace(
    _env: *mut JNIEnv,
    _class: jclass,
) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.backspace_pressed = true;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeTouchMove(
    _env: *mut JNIEnv,
    _class: jclass,
    active: jboolean,
    strafe: jfloat,
    forward: jfloat,
) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.set_touch_move(active != 0, strafe, forward);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeMouseMove(
    _env: *mut JNIEnv,
    _class: jclass,
    x: jfloat,
    y: jfloat,
    dx: jfloat,
    dy: jfloat,
) {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    let w = eng.width as f32;
    let h = eng.height as f32;
    if x.is_finite() && y.is_finite() {
        eng.input.mouse_pos = Vec2::new(clamp(x, 0.0, w), clamp(y, 0.0, h));
    }
    let dragging = eng.input.mouse_left_down || eng.input.mouse_right_down;
    if eng.input.cursor_locked || dragging {
        let fx = if dx.is_finite() {
            clamp(dx, -MAX_MOUSE_EVENT_DELTA, MAX_MOUSE_EVENT_DELTA)
        } else {
            0.0
        };
        let fy = if dy.is_finite() {
            clamp(dy, -MAX_MOUSE_EVENT_DELTA, MAX_MOUSE_EVENT_DELTA)
        } else {
            0.0
        };
        eng.input.mouse_delta.x += fx;
        eng.input.mouse_delta.y += fy;
        if fx * fx + fy * fy > 0.01 {
            eng.input.set_touch_mode(true);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeMouseButton(
    _env: *mut JNIEnv,
    _class: jclass,
    btn: jint,
    down: jboolean,
) {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    if down != 0 {
        eng.input.set_touch_mode(true);
    }
    match btn {
        0 => eng.input.set_mouse_left(down != 0),
        1 => eng.input.set_mouse_middle(down != 0),
        2 => eng.input.set_mouse_right(down != 0),
        _ => {}
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeGamepad(
    _env: *mut JNIEnv,
    _class: jclass,
    connected: jboolean,
    lx: jfloat,
    ly: jfloat,
    rx: jfloat,
    ry: jfloat,
    lt: jfloat,
    rt: jfloat,
    mask: jint,
) {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    let bits = mask as u32;
    let bit = |n: u32| (bits & (1u32 << n)) != 0;
    let snap = GamepadSnapshot {
        connected: connected != 0,
        lx,
        ly,
        rx,
        ry,
        lt,
        rt,
        a: bit(0),
        b: bit(1),
        x: bit(2),
        y: bit(3),
        lb: bit(4),
        rb: bit(5),
        l3: bit(6),
        r3: bit(7),
        dpad_up: bit(8),
        dpad_down: bit(9),
        dpad_left: bit(10),
        dpad_right: bit(11),
        menu: bit(12),
        view: bit(13),
    };
    eng.input.apply_gamepad_snapshot(&snap);
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeSetHardwareKeyboard(
    _env: *mut JNIEnv,
    _class: jclass,
    connected: jboolean,
) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.set_hardware_keyboard(connected != 0);
        eng.sim.has_hardware_keyboard = eng.input.has_hardware_keyboard;
        eng.sim.using_touch = eng.input.using_touch;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeSetPerfMode(
    _env: *mut JNIEnv,
    _class: jclass,
    perf: jboolean,
) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.pending_perf_mode = Some(perf != 0);
    }
}

/// Returns and clears the latest packed `u32` haptic cue descriptor (`0` = none).
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeTakeHaptic(
    _env: *mut JNIEnv,
    _class: jclass,
) -> jint {
    let mut guard = lock_engine();
    guard
        .as_deref_mut()
        .map_or(0, |eng| eng.haptics.take_rumble_packed() as jint)
}

// ============================================================================
// Network Bridge Callbacks (`HttpWsBridge` -> `NativeBridge.nativeNet*`)
// ============================================================================

/// # Safety
/// Called by the JVM for `NativeBridge.nativeNetHttpDone(Int, Int, ByteArray?, Int)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeNetHttpDone(
    env: *mut JNIEnv,
    _class: jclass,
    req_id: jint,
    status: jint,
    body: jbyteArray,
    rtt_ms: jint,
) {
    let bytes = unsafe { jni_read_byte_array(env, body) };
    ws_android::on_http_done(
        req_id as u32,
        status.max(0) as u32,
        bytes,
        rtt_ms.max(0) as u32,
    );
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsOpen(
    _env: *mut JNIEnv,
    _class: jclass,
    conn_id: jint,
) {
    ws_android::on_ws_open(conn_id as u32);
}

/// # Safety
/// Called by the JVM for `NativeBridge.nativeNetWsMessage(Int, ByteArray?)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsMessage(
    env: *mut JNIEnv,
    _class: jclass,
    conn_id: jint,
    data: jbyteArray,
) {
    let bytes = unsafe { jni_read_byte_array(env, data) };
    ws_android::on_ws_message(conn_id as u32, bytes);
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsClose(
    _env: *mut JNIEnv,
    _class: jclass,
    conn_id: jint,
    code: jint,
) {
    ws_android::on_ws_close(conn_id as u32, code.max(0) as u32);
}

/// # Safety
/// Called by the JVM for `NativeBridge.nativeNetWsError(Int, String?)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsError(
    env: *mut JNIEnv,
    _class: jclass,
    conn_id: jint,
    message: jstring,
) {
    let msg = unsafe { jni_read_string(env, message) };
    ws_android::on_ws_error(conn_id as u32, msg.as_deref());
}
