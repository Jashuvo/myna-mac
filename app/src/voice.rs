//! Plays an app's sound to the person in the app's stead, at the level they chose, while the app itself is kept
//! from the speakers. Goes to wherever the Mac plays, and follows when that changes.
use crate::sys;
use myna_core::hear::Hear;
use objc2_core_audio_types::AudioStreamBasicDescription;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};

type Queue = *mut c_void;
/// As macOS lays it out.
#[repr(C)]
struct Buffer {
    room: u32,
    data: *mut c_void,
    bytes: u32,
    user: *mut c_void,
    packets_room: u32,
    packets: *mut c_void,
    n_packets: u32,
}
type Empty = unsafe extern "C-unwind" fn(*mut c_void, Queue, *mut Buffer);

struct Calls {
    make: unsafe extern "C" fn(*const AudioStreamBasicDescription, Empty, *mut c_void, *const c_void, *const c_void, u32, *mut Queue) -> i32,
    buffer: unsafe extern "C" fn(Queue, u32, *mut *mut Buffer) -> i32,
    queue: unsafe extern "C" fn(Queue, *mut Buffer, u32, *const c_void) -> i32,
    start: unsafe extern "C" fn(Queue, *const c_void) -> i32,
    stop: unsafe extern "C" fn(Queue, u8) -> i32,
    drop: unsafe extern "C" fn(Queue, u8) -> i32,
}
fn calls() -> Option<&'static Calls> {
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    CALLS
        .get_or_init(|| {
            sys::load("/System/Library/Frameworks/AudioToolbox.framework/Versions/A/AudioToolbox");
            Some(Calls {
                make: sys::find(c"AudioQueueNewOutput")?,
                buffer: sys::find(c"AudioQueueAllocateBuffer")?,
                queue: sys::find(c"AudioQueueEnqueueBuffer")?,
                start: sys::find(c"AudioQueueStart")?,
                stop: sys::find(c"AudioQueueStop")?,
                drop: sys::find(c"AudioQueueDispose")?,
            })
        })
        .as_ref()
}

/// Four small buffers go round: together less than a twentieth of a second.
const FRAMES: usize = 512;
const BUFFERS: usize = 4;

/// On macOS's own thread for this.
unsafe extern "C-unwind" fn empty(me: *mut c_void, q: Queue, b: *mut Buffer) {
    unsafe {
        if me.is_null() || b.is_null() || (*b).data.is_null() {
            return;
        }
        let out = std::slice::from_raw_parts_mut((*b).data as *mut f32, FRAMES * 2);
        (*(me as *const Hear)).take(out);
        (*b).bytes = (FRAMES * 8) as u32;
        if let Some(c) = calls() {
            // While it is being stopped this is refused, and that is that.
            (c.queue)(q, b, 0, null());
        }
    }
}

pub struct Voice {
    q: Queue,
    /// Read by macOS's thread for as long as the queue is there.
    _hear: Arc<Hear>,
}
// The queue may be handled from any thread.
unsafe impl Send for Voice {}

impl Voice {
    pub fn new(hear: Arc<Hear>, rate: f64) -> Result<Voice, (&'static str, i32)> {
        let c = calls().ok_or(("the calls", -1))?;
        let form = AudioStreamBasicDescription {
            mSampleRate: rate,
            mFormatID: u32::from_be_bytes(*b"lpcm"),
            // Plain numbers with a point, closely packed.
            mFormatFlags: 1 | 8,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let mut v = Voice { q: null_mut(), _hear: hear };
        unsafe {
            let r = (c.make)(&form, empty, Arc::as_ptr(&v._hear) as *mut c_void, null(), null(), 0, &mut v.q);
            if r != 0 || v.q.is_null() {
                return Err(("the queue", r));
            }
            for _ in 0..BUFFERS {
                let mut b: *mut Buffer = null_mut();
                let r = (c.buffer)(v.q, (FRAMES * 8) as u32, &mut b);
                if r != 0 || b.is_null() || ((*b).room as usize) < FRAMES * 8 {
                    return Err(("a buffer", r));
                }
                std::ptr::write_bytes((*b).data as *mut u8, 0, FRAMES * 8);
                (*b).bytes = (FRAMES * 8) as u32;
                let r = (c.queue)(v.q, b, 0, null());
                if r != 0 {
                    return Err(("queueing", r));
                }
            }
            let r = (c.start)(v.q, null());
            if r != 0 {
                return Err(("the start", r));
            }
        }
        Ok(v)
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        if let Some(c) = calls().filter(|_| !self.q.is_null()) {
            // Both wait until macOS's thread is through with it.
            unsafe {
                (c.stop)(self.q, 1);
                (c.drop)(self.q, 1);
            }
        }
    }
}
