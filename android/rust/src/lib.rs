//! Thin `cdylib` crate re-exporting ORBITAL FRONT's native Android JNI C-ABI entrypoints.
//!
//! Built strictly for `aarch64-linux-android` with zero external Android/JNI/OpenGL crates.

#[cfg(target_os = "android")]
pub use orbital_front::android::{
    JNI_OnLoad, Java_com_theourban_orbitalfront_NativeBridge_nativeBackspace,
    Java_com_theourban_orbitalfront_NativeBridge_nativeDestroy,
    Java_com_theourban_orbitalfront_NativeBridge_nativeFrame,
    Java_com_theourban_orbitalfront_NativeBridge_nativeGamepad,
    Java_com_theourban_orbitalfront_NativeBridge_nativeInit,
    Java_com_theourban_orbitalfront_NativeBridge_nativeKey,
    Java_com_theourban_orbitalfront_NativeBridge_nativeMouseButton,
    Java_com_theourban_orbitalfront_NativeBridge_nativeMouseMove,
    Java_com_theourban_orbitalfront_NativeBridge_nativeNetHttpDone,
    Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsClose,
    Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsError,
    Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsMessage,
    Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsOpen,
    Java_com_theourban_orbitalfront_NativeBridge_nativeOnPause,
    Java_com_theourban_orbitalfront_NativeBridge_nativeOnResume,
    Java_com_theourban_orbitalfront_NativeBridge_nativeSetHardwareKeyboard,
    Java_com_theourban_orbitalfront_NativeBridge_nativeSetPerfMode,
    Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceChanged,
    Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceCreated,
    Java_com_theourban_orbitalfront_NativeBridge_nativeTakeHaptic,
    Java_com_theourban_orbitalfront_NativeBridge_nativeTextChar,
    Java_com_theourban_orbitalfront_NativeBridge_nativeTouchMove,
};
