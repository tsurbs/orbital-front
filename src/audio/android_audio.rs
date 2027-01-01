//! Low-latency Android `AAudio` (`libaaudio.so`, NDK API 26+) stereo `f32` audio backend.
//!
//! Zero external crates: links directly to `libaaudio.so` via raw C-ABI FFI, pulls
//! interleaved stereo `f32` PCM from [`crate::audio::synth::SynthState`], resamples
//! click-free to the device's native hardware sample rate (`AAudioStream_getSampleRate`)
//! using a zero-allocation fixed-buffer linear resampler on the real-time callback thread,
//! and cleanly silences & releases hardware on `pause()` / `resume()` / `close()`.

use crate::audio::synth::{SAMPLE_RATE, SynthState};

#[cfg(target_os = "android")]
use core::ffi::c_void;
#[cfg(target_os = "android")]
use core::ptr;
#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
#[cfg(target_os = "android")]
use std::sync::{Arc, Mutex, TryLockError};

const RESAMPLE_CHUNK_FRAMES: usize = 256;
// Worst-case source frames for 256 output frames at minimum supported 8 kHz (44100/8000 = 5.5125x)
// -> 256 * 6 = 1536 frames = 3072 f32 samples. Preallocated so the RT callback never allocates.
const RESAMPLE_SRC_SAMPLES: usize = 3200;

/// Stateful, zero-allocation linear stereo resampler converting native `44100 Hz` synth PCM
/// to any Android hardware sample rate (`44100`, `48000`, `96000`, etc.) without clicks.
pub struct StereoResampler {
    out_rate_hz: u32,
    phase: f64,
    prev_l: f32,
    prev_r: f32,
    curr_l: f32,
    curr_r: f32,
    primed: bool,
    src_buf: [f32; RESAMPLE_SRC_SAMPLES],
}

impl Default for StereoResampler {
    fn default() -> Self {
        Self::new()
    }
}

impl StereoResampler {
    pub const fn new() -> Self {
        Self {
            out_rate_hz: SAMPLE_RATE as u32,
            phase: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
            curr_l: 0.0,
            curr_r: 0.0,
            primed: false,
            src_buf: [0.0; RESAMPLE_SRC_SAMPLES],
        }
    }

    pub fn set_rate(&mut self, rate_hz: u32) {
        let clamped = rate_hz.clamp(8_000, 192_000);
        if clamped != self.out_rate_hz {
            self.out_rate_hz = clamped;
            self.phase = 0.0;
            self.primed = false;
        }
    }

    #[inline]
    pub const fn out_rate_hz(&self) -> u32 {
        self.out_rate_hz
    }

    /// Renders interleaved stereo `f32` PCM into `out` with zero heap allocations.
    pub fn render_into(&mut self, synth: &mut SynthState, out: &mut [f32]) {
        let native = SAMPLE_RATE as u32;
        if self.out_rate_hz == native {
            synth.render_block(out);
            return;
        }
        let total_frames = out.len() / 2;
        if total_frames == 0 {
            return;
        }

        let step = (native as f64) / (self.out_rate_hz as f64);
        if !self.primed {
            let mut init_pair = [0.0f32; 4];
            synth.render_block(&mut init_pair);
            self.prev_l = init_pair[0];
            self.prev_r = init_pair[1];
            self.curr_l = init_pair[2];
            self.curr_r = init_pair[3];
            self.phase = 0.0;
            self.primed = true;
        }

        let mut offset_frames = 0usize;
        while offset_frames < total_frames {
            let chunk_frames = (total_frames - offset_frames).min(RESAMPLE_CHUNK_FRAMES);
            let mut src_steps_needed = 0usize;
            {
                let mut p = self.phase;
                for _ in 0..chunk_frames {
                    p += step;
                    let adv = p.floor() as usize;
                    src_steps_needed += adv;
                    p -= adv as f64;
                }
            }
            let max_src_frames = self.src_buf.len() / 2;
            let clamped_src = src_steps_needed.min(max_src_frames);
            if clamped_src > 0 {
                synth.render_block(&mut self.src_buf[..clamped_src * 2]);
            }

            let mut src_idx = 0usize;
            let mut phase = self.phase;
            let mut prev_l = self.prev_l;
            let mut prev_r = self.prev_r;
            let mut curr_l = self.curr_l;
            let mut curr_r = self.curr_r;

            let dst = &mut out[offset_frames * 2..(offset_frames + chunk_frames) * 2];
            for frame in 0..chunk_frames {
                let t = phase as f32;
                dst[frame * 2] = prev_l + (curr_l - prev_l) * t;
                dst[frame * 2 + 1] = prev_r + (curr_r - prev_r) * t;

                phase += step;
                while phase >= 1.0 {
                    phase -= 1.0;
                    prev_l = curr_l;
                    prev_r = curr_r;
                    if src_idx < clamped_src {
                        curr_l = self.src_buf[src_idx * 2];
                        curr_r = self.src_buf[src_idx * 2 + 1];
                        src_idx += 1;
                    }
                }
            }

            self.phase = phase;
            self.prev_l = prev_l;
            self.prev_r = prev_r;
            self.curr_l = curr_l;
            self.curr_r = curr_r;
            offset_frames += chunk_frames;
        }
    }
}

// ============================================================================
// Raw Android NDK `libaaudio.so` C-ABI Bindings (API 26+)
// ============================================================================

#[cfg(target_os = "android")]
mod aaudio_ffi {
    use core::ffi::c_void;

    pub type AAudioStreamBuilder = c_void;
    pub type AAudioStream = c_void;
    pub type AAudioResult = i32;
    pub type AAudioDataCallbackResult = i32;

    pub const AAUDIO_OK: AAudioResult = 0;
    pub const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
    pub const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
    pub const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
    pub const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    pub const AAUDIO_CALLBACK_RESULT_CONTINUE: AAudioDataCallbackResult = 0;

    pub type AAudioDataCallback = extern "C" fn(
        stream: *mut AAudioStream,
        user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> AAudioDataCallbackResult;

    #[link(name = "aaudio")]
    unsafe extern "C" {
        pub fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> AAudioResult;
        pub fn AAudioStreamBuilder_setDirection(builder: *mut AAudioStreamBuilder, direction: i32);
        pub fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
        pub fn AAudioStreamBuilder_setChannelCount(
            builder: *mut AAudioStreamBuilder,
            channel_count: i32,
        );
        pub fn AAudioStreamBuilder_setSharingMode(
            builder: *mut AAudioStreamBuilder,
            sharing_mode: i32,
        );
        pub fn AAudioStreamBuilder_setPerformanceMode(builder: *mut AAudioStreamBuilder, mode: i32);
        pub fn AAudioStreamBuilder_setDataCallback(
            builder: *mut AAudioStreamBuilder,
            callback: Option<AAudioDataCallback>,
            user_data: *mut c_void,
        );
        pub fn AAudioStreamBuilder_openStream(
            builder: *mut AAudioStreamBuilder,
            stream: *mut *mut AAudioStream,
        ) -> AAudioResult;
        pub fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> AAudioResult;

        pub fn AAudioStream_requestStart(stream: *mut AAudioStream) -> AAudioResult;
        pub fn AAudioStream_requestPause(stream: *mut AAudioStream) -> AAudioResult;
        pub fn AAudioStream_requestStop(stream: *mut AAudioStream) -> AAudioResult;
        pub fn AAudioStream_requestFlush(stream: *mut AAudioStream) -> AAudioResult;
        pub fn AAudioStream_close(stream: *mut AAudioStream) -> AAudioResult;
        pub fn AAudioStream_getSampleRate(stream: *mut AAudioStream) -> i32;
        pub fn AAudioStream_getChannelCount(stream: *mut AAudioStream) -> i32;
        pub fn AAudioStream_getFormat(stream: *mut AAudioStream) -> i32;
    }
}

/// Shared state accessed by both the game thread and AAudio's real-time output callback.
#[cfg(target_os = "android")]
pub struct AndroidAudioShared {
    pub synth: Mutex<SynthState>,
    pub running: AtomicBool,
    pub paused: AtomicBool,
    last_frame: AtomicU64,
}

#[cfg(target_os = "android")]
impl AndroidAudioShared {
    pub fn new() -> Self {
        Self {
            synth: Mutex::new(SynthState::new()),
            running: AtomicBool::new(true),
            paused: AtomicBool::new(false),
            last_frame: AtomicU64::new(0),
        }
    }
}

#[cfg(target_os = "android")]
struct CallbackCtx {
    shared: Arc<AndroidAudioShared>,
    resampler: StereoResampler,
    out_rate_hz: AtomicU32,
}

/// Live Android low-latency `AAudio` stereo `f32` output stream with clean pause/resume/close.
#[cfg(target_os = "android")]
pub struct AndroidAudioOutput {
    stream: *mut aaudio_ffi::AAudioStream,
    ctx: *mut CallbackCtx,
    shared: Arc<AndroidAudioShared>,
    sample_rate_hz: u32,
}

// AAudio control functions (`requestStop`/`close`) are thread-safe across Android lifecycle threads.
#[cfg(target_os = "android")]
unsafe impl Send for AndroidAudioOutput {}

#[cfg(target_os = "android")]
impl AndroidAudioOutput {
    /// Opens and starts a low-latency stereo `f32` `AAudio` output stream.
    /// Returns `None` gracefully if the device cannot open an audio output stream.
    pub fn start(shared: Arc<AndroidAudioShared>) -> Option<Self> {
        let mut out = Self {
            stream: ptr::null_mut(),
            ctx: ptr::null_mut(),
            shared,
            sample_rate_hz: SAMPLE_RATE as u32,
        };
        if out.open_and_start() {
            Some(out)
        } else {
            None
        }
    }

    #[inline]
    pub const fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    fn open_and_start(&mut self) -> bool {
        if !self.stream.is_null() {
            return true;
        }
        self.shared.running.store(true, Ordering::Release);
        self.shared.paused.store(false, Ordering::Release);

        let mut builder: *mut aaudio_ffi::AAudioStreamBuilder = ptr::null_mut();
        let res = unsafe { aaudio_ffi::AAudio_createStreamBuilder(&mut builder) };
        if res != aaudio_ffi::AAUDIO_OK || builder.is_null() {
            return false;
        }

        let ctx = Box::into_raw(Box::new(CallbackCtx {
            shared: Arc::clone(&self.shared),
            resampler: StereoResampler::new(),
            out_rate_hz: AtomicU32::new(SAMPLE_RATE as u32),
        }));

        let mut stream: *mut aaudio_ffi::AAudioStream = ptr::null_mut();
        let open_res = unsafe {
            aaudio_ffi::AAudioStreamBuilder_setDirection(
                builder,
                aaudio_ffi::AAUDIO_DIRECTION_OUTPUT,
            );
            aaudio_ffi::AAudioStreamBuilder_setFormat(builder, aaudio_ffi::AAUDIO_FORMAT_PCM_FLOAT);
            aaudio_ffi::AAudioStreamBuilder_setChannelCount(builder, 2);
            aaudio_ffi::AAudioStreamBuilder_setSharingMode(
                builder,
                aaudio_ffi::AAUDIO_SHARING_MODE_SHARED,
            );
            aaudio_ffi::AAudioStreamBuilder_setPerformanceMode(
                builder,
                aaudio_ffi::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY,
            );
            aaudio_ffi::AAudioStreamBuilder_setDataCallback(
                builder,
                Some(aaudio_data_callback),
                ctx.cast(),
            );
            let r = aaudio_ffi::AAudioStreamBuilder_openStream(builder, &mut stream);
            aaudio_ffi::AAudioStreamBuilder_delete(builder);
            r
        };

        if open_res != aaudio_ffi::AAUDIO_OK || stream.is_null() {
            unsafe {
                drop(Box::from_raw(ctx));
            }
            return false;
        }

        let (actual_rate, actual_ch, actual_fmt) = unsafe {
            (
                aaudio_ffi::AAudioStream_getSampleRate(stream),
                aaudio_ffi::AAudioStream_getChannelCount(stream),
                aaudio_ffi::AAudioStream_getFormat(stream),
            )
        };
        if actual_ch != 2 || actual_fmt != aaudio_ffi::AAUDIO_FORMAT_PCM_FLOAT {
            unsafe {
                aaudio_ffi::AAudioStream_close(stream);
                drop(Box::from_raw(ctx));
            }
            return false;
        }

        let rate_hz = if actual_rate > 0 {
            (actual_rate as u32).clamp(8_000, 192_000)
        } else {
            SAMPLE_RATE as u32
        };
        unsafe {
            (*ctx).out_rate_hz.store(rate_hz, Ordering::Release);
        }

        let start_res = unsafe { aaudio_ffi::AAudioStream_requestStart(stream) };
        if start_res != aaudio_ffi::AAUDIO_OK {
            unsafe {
                aaudio_ffi::AAudioStream_close(stream);
                drop(Box::from_raw(ctx));
            }
            return false;
        }

        self.stream = stream;
        self.ctx = ctx;
        self.sample_rate_hz = rate_hz;
        true
    }

    /// Silences and releases the Android audio stream immediately when backgrounded.
    pub fn pause(&mut self) {
        self.shared.paused.store(true, Ordering::Release);
        self.stop_and_close_stream();
    }

    /// Resumes audio output cleanly on foreground resume (reopening to follow BT/headset routes).
    pub fn resume(&mut self) {
        self.shared.paused.store(false, Ordering::Release);
        let _ = self.open_and_start();
    }

    /// Permanently stops and closes the `AAudio` stream.
    pub fn close(&mut self) {
        self.shared.running.store(false, Ordering::Release);
        self.shared.paused.store(true, Ordering::Release);
        self.stop_and_close_stream();
    }

    fn stop_and_close_stream(&mut self) {
        if !self.stream.is_null() {
            unsafe {
                let _ = aaudio_ffi::AAudioStream_requestPause(self.stream);
                let _ = aaudio_ffi::AAudioStream_requestFlush(self.stream);
                let _ = aaudio_ffi::AAudioStream_requestStop(self.stream);
                // `AAudioStream_close` joins any active callback before returning.
                let _ = aaudio_ffi::AAudioStream_close(self.stream);
            }
            self.stream = ptr::null_mut();
        }
        if !self.ctx.is_null() {
            unsafe {
                drop(Box::from_raw(self.ctx));
            }
            self.ctx = ptr::null_mut();
        }
    }
}

#[cfg(target_os = "android")]
impl Drop for AndroidAudioOutput {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(target_os = "android")]
extern "C" fn aaudio_data_callback(
    _stream: *mut aaudio_ffi::AAudioStream,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    num_frames: i32,
) -> aaudio_ffi::AAudioDataCallbackResult {
    if user_data.is_null() || audio_data.is_null() || num_frames <= 0 {
        return aaudio_ffi::AAUDIO_CALLBACK_RESULT_CONTINUE;
    }

    let ctx = unsafe { &mut *(user_data as *mut CallbackCtx) };
    let sample_count = (num_frames as usize).saturating_mul(2);
    let out = unsafe { core::slice::from_raw_parts_mut(audio_data as *mut f32, sample_count) };

    if !ctx.shared.running.load(Ordering::Acquire) || ctx.shared.paused.load(Ordering::Acquire) {
        out.fill(0.0);
        return aaudio_ffi::AAUDIO_CALLBACK_RESULT_CONTINUE;
    }

    let rate = ctx.out_rate_hz.load(Ordering::Acquire);
    ctx.resampler.set_rate(rate);

    let guard_opt = match ctx.shared.synth.try_lock() {
        Ok(g) => Some(g),
        Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    };

    if let Some(mut guard) = guard_opt {
        ctx.resampler.render_into(&mut guard, out);
        drop(guard);
        if let Some(&[l, r]) = out.as_chunks::<2>().0.last() {
            let packed = u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32);
            ctx.shared.last_frame.store(packed, Ordering::Relaxed);
        }
    } else {
        // Click-free smooth decay when simulation thread momentarily holds the synth mutex.
        let packed = ctx.shared.last_frame.load(Ordering::Relaxed);
        let mut l = f32::from_bits(packed as u32);
        let mut r = f32::from_bits((packed >> 32) as u32);
        let (frames, _) = out.as_chunks_mut::<2>();
        for [dst_l, dst_r] in frames {
            l *= 0.96;
            r *= 0.96;
            *dst_l = l;
            *dst_r = r;
        }
        let out_packed = u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32);
        ctx.shared.last_frame.store(out_packed, Ordering::Relaxed);
    }

    aaudio_ffi::AAUDIO_CALLBACK_RESULT_CONTINUE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SoundEvent;

    #[test]
    fn stereo_resampler_produces_bounded_click_free_pcm_at_44k_48k_and_96k() {
        for rate_hz in [44_100u32, 48_000, 96_000] {
            let mut synth = SynthState::new();
            synth.trigger_event(SoundEvent::CaptureComplete);
            let mut resampler = StereoResampler::new();
            resampler.set_rate(rate_hz);
            assert_eq!(resampler.out_rate_hz(), rate_hz);

            // Render 600 frames across multiple calls to exercise phase continuity & chunking
            let mut all = vec![0.0f32; 1200 * 2];
            resampler.render_into(&mut synth, &mut all[..192 * 2]);
            resampler.render_into(&mut synth, &mut all[192 * 2..704 * 2]);
            resampler.render_into(&mut synth, &mut all[704 * 2..]);

            let mut peak = 0.0f32;
            let mut max_step = 0.0f32;
            let mut prev = [0.0f32; 2];
            for &[l, r] in all.as_chunks::<2>().0 {
                assert!(l.is_finite() && r.is_finite());
                assert!((-1.0..=1.0).contains(&l) && (-1.0..=1.0).contains(&r));
                peak = peak.max(l.abs()).max(r.abs());
                max_step = max_step.max((l - prev[0]).abs()).max((r - prev[1]).abs());
                prev = [l, r];
            }
            assert!(peak > 0.10, "rate {rate_hz} produced silence (peak={peak})");
            assert!(
                max_step < 0.25,
                "rate {rate_hz} produced click discontinuity (max_step={max_step})"
            );
        }
    }
}
