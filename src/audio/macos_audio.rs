use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};

use crate::audio::synth::{SAMPLE_RATE, SynthState};

const NUM_BUFFERS: usize = 3;
const BUFFER_FRAMES: usize = 512;
const CHANNELS: usize = 2;
const BUFFER_SAMPLES: usize = BUFFER_FRAMES * CHANNELS;
const BUFFER_BYTES: u32 = (BUFFER_SAMPLES * core::mem::size_of::<f32>()) as u32;

const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
const K_LINEAR_PCM_FORMAT_FLAG_IS_FLOAT: u32 = 1 << 0;
const K_LINEAR_PCM_FORMAT_FLAG_IS_PACKED: u32 = 1 << 3;

type OSStatus = i32;
type AudioQueueRef = *mut c_void;
type AudioQueueBufferRef = *mut AudioQueueBuffer;

#[repr(C)]
struct AudioStreamBasicDescription {
    m_sample_rate: f64,
    m_format_id: u32,
    m_format_flags: u32,
    m_bytes_per_packet: u32,
    m_frames_per_packet: u32,
    m_bytes_per_frame: u32,
    m_channels_per_frame: u32,
    m_bits_per_channel: u32,
    m_reserved: u32,
}

#[repr(C)]
struct AudioQueueBuffer {
    m_audio_data_bytes_capacity: u32,
    m_audio_data: *mut c_void,
    m_audio_data_byte_size: u32,
    m_user_data: *mut c_void,
    m_packet_description_capacity: u32,
    m_packet_descriptions: *mut c_void,
    m_packet_description_count: u32,
}

type AudioQueueOutputCallback =
    extern "C" fn(in_user_data: *mut c_void, in_aq: AudioQueueRef, in_buffer: AudioQueueBufferRef);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(
        in_format: *const AudioStreamBasicDescription,
        in_callback_proc: AudioQueueOutputCallback,
        in_user_data: *mut c_void,
        in_callback_run_loop: *mut c_void,
        in_callback_run_loop_mode: *const c_void,
        in_flags: u32,
        out_aq: *mut AudioQueueRef,
    ) -> OSStatus;

    fn AudioQueueAllocateBuffer(
        in_aq: AudioQueueRef,
        in_buffer_byte_size: u32,
        out_buffer: *mut AudioQueueBufferRef,
    ) -> OSStatus;

    fn AudioQueueEnqueueBuffer(
        in_aq: AudioQueueRef,
        in_buffer: AudioQueueBufferRef,
        in_num_packet_descs: u32,
        in_packet_descs: *const c_void,
    ) -> OSStatus;

    fn AudioQueueStart(in_aq: AudioQueueRef, in_start_time: *const c_void) -> OSStatus;
    fn AudioQueueStop(in_aq: AudioQueueRef, in_immediate: u8) -> OSStatus;
    fn AudioQueueDispose(in_aq: AudioQueueRef, in_immediate: u8) -> OSStatus;
}

/// Shared state accessed by both the main simulation thread and CoreAudio's real-time callback.
pub struct AudioSharedState {
    pub synth: Mutex<SynthState>,
    pub running: AtomicBool,
    /// Packed last rendered stereo frame (`low 32 = L bits, high 32 = R bits`) for click-free fallback.
    last_frame: AtomicU64,
}

impl AudioSharedState {
    pub fn new() -> Self {
        Self {
            synth: Mutex::new(SynthState::new()),
            running: AtomicBool::new(true),
            last_frame: AtomicU64::new(0),
        }
    }
}

/// Live macOS `AudioToolbox` `AudioQueue` output stream.
pub struct MacOsAudioOutput {
    queue: AudioQueueRef,
    user_data: *const AudioSharedState,
    shared: Arc<AudioSharedState>,
}

// `AudioQueueRef` is thread-safe for control calls (`AudioQueueStop`/`Dispose`) on macOS.
unsafe impl Send for MacOsAudioOutput {}

impl MacOsAudioOutput {
    /// Opens a low-latency 44.1 kHz stereo float32 CoreAudio `AudioQueue` output stream.
    /// Returns `None` gracefully if no audio output device is available.
    pub fn start(shared: Arc<AudioSharedState>) -> Option<Self> {
        let format = AudioStreamBasicDescription {
            m_sample_rate: SAMPLE_RATE as f64,
            m_format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            m_format_flags: K_LINEAR_PCM_FORMAT_FLAG_IS_FLOAT | K_LINEAR_PCM_FORMAT_FLAG_IS_PACKED,
            m_bytes_per_packet: (CHANNELS * 4) as u32,
            m_frames_per_packet: 1,
            m_bytes_per_frame: (CHANNELS * 4) as u32,
            m_channels_per_frame: CHANNELS as u32,
            m_bits_per_channel: 32,
            m_reserved: 0,
        };

        shared.running.store(true, Ordering::Release);
        let user_data = Arc::into_raw(Arc::clone(&shared));
        let mut queue: AudioQueueRef = ptr::null_mut();

        let status = unsafe {
            AudioQueueNewOutput(
                &format,
                audio_queue_callback,
                user_data as *mut c_void,
                ptr::null_mut(),
                ptr::null(),
                0,
                &mut queue,
            )
        };
        if status != 0 || queue.is_null() {
            unsafe {
                drop(Arc::from_raw(user_data));
            }
            return None;
        }

        // Allocate and prime 3 low-latency buffers (~11.6 ms each)
        for _ in 0..NUM_BUFFERS {
            let mut buf: AudioQueueBufferRef = ptr::null_mut();
            let alloc_st = unsafe { AudioQueueAllocateBuffer(queue, BUFFER_BYTES, &mut buf) };
            if alloc_st != 0 || buf.is_null() {
                unsafe {
                    AudioQueueDispose(queue, 1);
                    drop(Arc::from_raw(user_data));
                }
                return None;
            }
            fill_and_enqueue_buffer(&shared, queue, buf);
        }

        let start_st = unsafe { AudioQueueStart(queue, ptr::null()) };
        if start_st != 0 {
            shared.running.store(false, Ordering::Release);
            unsafe {
                AudioQueueDispose(queue, 1);
                drop(Arc::from_raw(user_data));
            }
            return None;
        }

        Some(Self {
            queue,
            user_data,
            shared,
        })
    }

    pub fn shutdown(&mut self) {
        if self.queue.is_null() {
            return;
        }
        self.shared.running.store(false, Ordering::Release);
        unsafe {
            // Immediate stop drains queued buffers and joins any in-flight callback safely.
            AudioQueueStop(self.queue, 1);
            AudioQueueDispose(self.queue, 1);
            self.queue = ptr::null_mut();
            if !self.user_data.is_null() {
                drop(Arc::from_raw(self.user_data));
                self.user_data = ptr::null();
            }
        }
    }
}

impl Drop for MacOsAudioOutput {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Renders one real-time buffer without ever blocking CoreAudio's real-time thread.
/// If the synth mutex is momentarily contended, smoothly decays from the last stereo
/// sample to silence (~3 ms) so there is neither thread stall nor audible click.
fn fill_and_enqueue_buffer(shared: &AudioSharedState, aq: AudioQueueRef, buf: AudioQueueBufferRef) {
    if buf.is_null() || aq.is_null() || !shared.running.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        let data_ptr = (*buf).m_audio_data as *mut f32;
        let max_floats =
            ((*buf).m_audio_data_bytes_capacity as usize) / core::mem::size_of::<f32>();
        let sample_count = BUFFER_SAMPLES.min(max_floats);
        if data_ptr.is_null() || sample_count == 0 {
            return;
        }
        let slice = core::slice::from_raw_parts_mut(data_ptr, sample_count);
        let guard_opt = match shared.synth.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(mut guard) = guard_opt {
            guard.render_block(slice);
            drop(guard);
            if let Some(&[l, r]) = slice.as_chunks::<2>().0.last() {
                let packed = u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32);
                shared.last_frame.store(packed, Ordering::Relaxed);
            }
        } else {
            let packed = shared.last_frame.load(Ordering::Relaxed);
            let mut l = f32::from_bits(packed as u32);
            let mut r = f32::from_bits((packed >> 32) as u32);
            let (frames, _) = slice.as_chunks_mut::<2>();
            for [dst_l, dst_r] in frames {
                l *= 0.96;
                r *= 0.96;
                *dst_l = l;
                *dst_r = r;
            }
            let out_packed = u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32);
            shared.last_frame.store(out_packed, Ordering::Relaxed);
        }

        if !shared.running.load(Ordering::Acquire) {
            return;
        }
        (*buf).m_audio_data_byte_size = (sample_count * core::mem::size_of::<f32>()) as u32;
        AudioQueueEnqueueBuffer(aq, buf, 0, ptr::null());
    }
}

extern "C" fn audio_queue_callback(
    in_user_data: *mut c_void,
    in_aq: AudioQueueRef,
    in_buffer: AudioQueueBufferRef,
) {
    if in_user_data.is_null() || in_aq.is_null() || in_buffer.is_null() {
        return;
    }
    let shared = unsafe { &*(in_user_data as *const AudioSharedState) };
    if !shared.running.load(Ordering::Acquire) {
        return;
    }
    fill_and_enqueue_buffer(shared, in_aq, in_buffer);
}
