//! Reads the sound out of any file macOS can play, and plays a recording together with other sound, so that one
//! can hear whether they fit. AVFoundation is loaded only when somebody does that.
use crate::encode;
use crate::sys;
use crate::util::log;
use myna_core::join::{Source, Steady};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::msg_send;
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags, CMTimeRange};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSRect, NSString, NSURL};
use objc2_quartz_core::CALayer;
use std::cell::Cell;
use std::path::Path;
use std::ptr::NonNull;

type Any = Retained<AnyObject>;

fn class(name: &std::ffi::CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name).or_else(|| {
        sys::load("/System/Library/Frameworks/AVFoundation.framework/Versions/A/AVFoundation");
        AnyClass::get(name)
    })
}
fn w(t: &str) -> Retained<NSString> {
    NSString::from_str(t)
}
fn seconds(t: CMTime) -> f64 {
    if t.flags.contains(CMTimeFlags::Valid) && t.timescale > 0 { t.value as f64 / t.timescale as f64 } else { 0.0 }
}
fn at(secs: f64) -> CMTime {
    crate::capture::time((secs * 48_000.0).round() as i64, 48_000)
}

fn asset(p: &Path) -> Option<Any> {
    let u = NSURL::fileURLWithPath(&w(&p.to_string_lossy()));
    let none: Option<&NSDictionary<NSString, AnyObject>> = None;
    let c = class(c"AVURLAsset")?;
    unsafe { msg_send![c, URLAssetWithURL: &*u, options: none] }
}
fn tracks(a: &AnyObject, kind: &str) -> Vec<Any> {
    let v: Retained<NSArray<AnyObject>> = unsafe { msg_send![a, tracksWithMediaType: &*w(kind)] };
    v.iter().collect()
}

/// How many seconds a file plays, or nothing when there is no sound in it that macOS can play.
pub fn sound_in(p: &Path) -> Option<f64> {
    let a = asset(p)?;
    (!tracks(&a, "soun").is_empty()).then_some(())?;
    let d: CMTime = unsafe { msg_send![&a, duration] };
    Some(seconds(d)).filter(|s| *s > 0.05)
}

/// The sound of a file, bit by bit: 48,000 samples a second, left and right by turns.
pub struct Reader {
    reader: Any,
    out: Any,
    steady: Steady,
    buf: Vec<f32>,
}
// Only ever used by one thread at a time.
unsafe impl Send for Reader {}

impl Reader {
    pub fn open(p: &Path) -> Option<Reader> {
        let a = asset(p)?;
        let track = tracks(&a, "soun").into_iter().next()?;
        unsafe {
            let mut e: *mut NSError = std::ptr::null_mut();
            let r: Option<Any> = msg_send![class(c"AVAssetReader")?, assetReaderWithAsset: &*a, error: &mut e];
            let r = r?;
            let n = |v: i64| Retained::into_super(Retained::into_super(NSNumber::new_i64(v)));
            let keys = ["AVFormatIDKey", "AVSampleRateKey", "AVNumberOfChannelsKey", "AVLinearPCMBitDepthKey", "AVLinearPCMIsFloatKey", "AVLinearPCMIsBigEndianKey", "AVLinearPCMIsNonInterleaved"].map(w);
            let all = [n(u32::from_be_bytes(*b"lpcm") as i64), n(48_000), n(2), n(32), n(1), n(0), n(0)];
            let form = NSDictionary::from_retained_objects(&keys.iter().map(|k| &**k).collect::<Vec<_>>(), &all);
            let out: Option<Any> = msg_send![class(c"AVAssetReaderTrackOutput")?, assetReaderTrackOutputWithTrack: &*track, outputSettings: &*form];
            let out = out?;
            let () = msg_send![&out, setAlwaysCopiesSampleData: false];
            let can: bool = msg_send![&r, canAddOutput: &*out];
            if !can {
                return None;
            }
            let () = msg_send![&r, addOutput: &*out];
            let on: bool = msg_send![&r, startReading];
            on.then_some(Reader { reader: r, out, steady: Steady::default(), buf: vec![] })
        }
    }
}

impl Source for Reader {
    fn more(&mut self, into: &mut Vec<f32>) -> bool {
        autoreleasepool(|_| unsafe {
            let b: *mut CMSampleBuffer = msg_send![&self.out, copyNextSampleBuffer];
            let Some(b) = NonNull::new(b) else {
                // 3: it broke off. What came until then still counts.
                let how: isize = msg_send![&self.reader, status];
                if how == 3 {
                    log("the sound of a file broke off");
                }
                return false;
            };
            let b = CFRetained::from_raw(b);
            if encode::samples(&b, &mut self.buf).is_some() && !self.buf.is_empty() {
                let t = seconds(b.presentation_time_stamp());
                self.steady.place((t.max(0.0) * 48_000.0).round() as u64, &self.buf, into);
            }
            true
        })
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        // 1: still reading.
        unsafe {
            let how: isize = msg_send![&self.reader, status];
            if how == 1 {
                let () = msg_send![&self.reader, cancelReading];
            }
        }
    }
}

/// A recording together with other sound, in a layer that shows it. Main thread only.
pub struct Player {
    player: Any,
    pub layer: Retained<CALayer>,
    film: Any,
    phone: Any,
    pub long: f64,
    /// Where it was told to go last. The player itself only knows once it is ready.
    want: Cell<f64>,
}

impl Player {
    pub fn new(film: &Path, phone: &Path) -> Option<Player> {
        let (film, phone) = (asset(film)?, asset(phone)?);
        unsafe {
            let player: Any = msg_send![class(c"AVPlayer")?, new];
            let layer: Any = msg_send![class(c"AVPlayerLayer")?, playerLayerWithPlayer: &*player];
            let layer = layer.downcast::<CALayer>().ok()?;
            let d: CMTime = msg_send![&film, duration];
            Some(Player { player, layer, long: seconds(d), film, phone, want: Cell::new(0.0) })
        }
    }

    /// Lines them up anew. `off`: where the other sound begins, in seconds. It goes on from where it was.
    pub fn set(&self, off: f64, own: bool) {
        let now = self.now();
        let on = self.on();
        let Some(item) = self.item(off, own) else { return log("no preview of the two together") };
        unsafe {
            let () = msg_send![&self.player, replaceCurrentItemWithPlayerItem: &*item];
        }
        self.seek(now);
        if on {
            self.play(true);
        }
    }

    fn item(&self, off: f64, own: bool) -> Option<Any> {
        unsafe {
            let c: Any = msg_send![class(c"AVMutableComposition")?, composition];
            let put = |of: &AnyObject, kind: &str, from: f64, long: f64, to: f64| -> Option<()> {
                let t = tracks(of, kind).into_iter().next()?;
                let into: Option<Any> = msg_send![&c, addMutableTrackWithMediaType: &*w(kind), preferredTrackID: 0i32];
                // Not a sample beyond what there is, or macOS takes none of it.
                let has: CMTimeRange = msg_send![&t, timeRange];
                let long = long.min(seconds(has.duration) - from);
                if long < 0.05 {
                    return None;
                }
                let r = CMTimeRange { start: at(from), duration: crate::capture::time((long * 48_000.0) as i64, 48_000) };
                let mut e: *mut NSError = std::ptr::null_mut();
                let ok: Bool = msg_send![&into?, insertTimeRange: r, ofTrack: &*t, atTime: at(to), error: &mut e];
                ok.as_bool().then_some(())
            };
            put(&self.film, "vide", 0.0, self.long, 0.0)?;
            if own {
                let _ = put(&self.film, "soun", 0.0, self.long, 0.0);
            }
            let d: CMTime = msg_send![&self.phone, duration];
            let from = (-off).max(0.0);
            let long = (seconds(d) - from).min(self.long - off.max(0.0));
            if long > 0.05 {
                let _ = put(&self.phone, "soun", from, long, off.max(0.0));
            }
            msg_send![class(c"AVPlayerItem")?, playerItemWithAsset: &*c]
        }
    }

    /// Whether macOS has got it ready to play.
    pub fn ready(&self) -> bool {
        unsafe {
            let i: Option<Any> = msg_send![&self.player, currentItem];
            i.is_some_and(|i| {
                let how: isize = msg_send![&i, status];
                how == 1
            })
        }
    }
    pub fn now(&self) -> f64 {
        if !self.ready() {
            return self.want.get();
        }
        let t: CMTime = unsafe { msg_send![&self.player, currentTime] };
        seconds(t).clamp(0.0, self.long)
    }
    pub fn seek(&self, to: f64) {
        self.want.set(to.clamp(0.0, (self.long - 0.05).max(0.0)));
        let t = at(self.want.get());
        // Close is good enough while somebody drags, and much quicker.
        let () = unsafe { msg_send![&self.player, seekToTime: t, toleranceBefore: at(0.05), toleranceAfter: at(0.05)] };
    }
    pub fn on(&self) -> bool {
        let r: f32 = unsafe { msg_send![&self.player, rate] };
        r != 0.0
    }
    pub fn play(&self, on: bool) {
        unsafe {
            if on {
                if self.now() >= self.long - 0.1 {
                    self.seek(0.0);
                }
                let () = msg_send![&self.player, play];
            } else {
                let () = msg_send![&self.player, pause];
            }
        }
    }
    pub fn place(&self, r: NSRect) {
        self.layer.setFrame(objc2_core_foundation::CGRect::new(objc2_core_foundation::CGPoint::new(r.origin.x, r.origin.y), objc2_core_foundation::CGSize::new(r.size.width, r.size.height)));
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.play(false);
        self.layer.removeFromSuperlayer();
    }
}
