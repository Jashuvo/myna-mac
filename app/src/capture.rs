//! What macOS sends of the chosen app, through ScreenCaptureKit: the picture of one window, and on a line of
//! its own the sound of the whole app. The sound does not hang on any window, so it goes on whatever happens
//! to them.
use crate::util::{guard, log, Carry};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{kCGColorSpaceITUR_709, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::*;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Picture,
    Sound,
}

pub trait Sink: Send + Sync {
    fn picture(&self, s: &CMSampleBuffer);
    fn sound(&self, s: &CMSampleBuffer);
    /// Sound from the Mac's sound system: 48,000 samples a second, left and right by turns, the first of them
    /// played at `at`.
    fn heard(&self, at: i64, s: &[f32]);
    fn stopped(&self, which: Line, code: i64);
}

pub struct EarVars {
    line: Line,
    sink: Arc<dyn Sink>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "MynaEar"]
    #[ivars = EarVars]
    struct Ear;

    unsafe impl NSObjectProtocol for Ear {}

    unsafe impl SCStreamOutput for Ear {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn got(&self, _s: &SCStream, b: &CMSampleBuffer, kind: SCStreamOutputType) {
            objc2::rc::autoreleasepool(|_| guard("a bit of recording", || {
                if !unsafe { b.is_valid() } {
                    return;
                }
                if kind == SCStreamOutputType::Screen {
                    self.ivars().sink.picture(b);
                } else if kind == SCStreamOutputType::Audio {
                    self.ivars().sink.sound(b);
                }
            }));
        }
    }

    unsafe impl SCStreamDelegate for Ear {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _s: &SCStream, e: &NSError) {
            let v = self.ivars();
            guard("a stop", || v.sink.stopped(v.line, e.code() as i64));
        }
    }
);

/// What can be recorded now, straight from macOS. Takes a few hundredths of a second, or as long as the person
/// takes to answer when macOS asks them something first.
pub fn content(patience: u64) -> Result<Retained<SCShareableContent>, i64> {
    let (tx, rx) = channel();
    let done = RcBlock::new(move |c: *mut SCShareableContent, e: *mut NSError| {
        let r = match unsafe { Retained::retain(c) } {
            Some(c) => Ok(Carry(c)),
            None => Err(unsafe { e.as_ref() }.map_or(-1, |e| e.code() as i64)),
        };
        let _ = tx.send(r);
    });
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, false, &done) };
    match rx.recv_timeout(Duration::from_secs(patience)) {
        Ok(r) => r.map(|c| c.take()),
        Err(_) => Err(-2),
    }
}

/// The filter for one window's picture.
pub fn window_filter(c: &SCShareableContent, id: u32) -> Option<Retained<SCContentFilter>> {
    let w = unsafe { c.windows() }.iter().find(|w| unsafe { w.windowID() } == id)?;
    Some(unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &w) })
}

/// The filter for an app's sound, its helper programs included, and for that of a second app if there is one.
pub fn sound_filter(c: &SCShareableContent, pid: i32, app: &str, also: Option<&str>) -> Option<(Retained<SCContentFilter>, usize)> {
    use myna_core::pick::family;
    let family: Vec<_> = unsafe { c.applications() }
        .iter()
        .filter(|a| {
            let id = unsafe { a.bundleIdentifier() }.to_string();
            let own = unsafe { a.processID() } == pid;
            own || family(app, &id) || also.is_some_and(|x| family(x, &id))
        })
        .collect();
    if family.is_empty() {
        return None;
    }
    let screen = unsafe { c.displays() }.firstObject()?;
    let n = family.len();
    let f = unsafe { SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(SCContentFilter::alloc(), &screen, &NSArray::from_retained_slice(&family), &NSArray::new()) };
    Some((f, n))
}

pub fn time(value: i64, scale: i32) -> CMTime {
    CMTime { value, timescale: scale, flags: CMTimeFlags::Valid, epoch: 0 }
}
/// Nanoseconds on the Mac's own clock.
pub fn nanos(t: CMTime) -> Option<i64> {
    (t.flags.contains(CMTimeFlags::Valid) && t.timescale > 0).then(|| (t.value as i128 * 1_000_000_000 / t.timescale as i128) as i64)
}

pub fn picture_config(size: (u32, u32), fps: u32, pointer: bool) -> Retained<SCStreamConfiguration> {
    unsafe {
        let c = SCStreamConfiguration::new();
        c.setWidth(size.0 as usize);
        c.setHeight(size.1 as usize);
        c.setMinimumFrameInterval(time(1, fps as i32));
        // What the encoder takes as it is, at less than half the memory of ordinary pictures.
        c.setPixelFormat(u32::from_be_bytes(*b"420v"));
        c.setColorSpaceName(kCGColorSpaceITUR_709);
        c.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
        c.setScalesToFit(true);
        c.setPreservesAspectRatio(true);
        c.setShowsCursor(pointer);
        // One is kept as the newest picture, one is with the encoder, one is on its way, and one is to spare.
        c.setQueueDepth(if fps > 30 { 5 } else { 4 });
        c.setCapturesAudio(false);
        c.setIgnoreShadowsSingleWindow(true);
        c.setShouldBeOpaque(true);
        c
    }
}

pub fn sound_config() -> Retained<SCStreamConfiguration> {
    unsafe {
        let c = SCStreamConfiguration::new();
        // Nobody looks at this line's picture, so it is as small and as seldom as can be.
        c.setWidth(2);
        c.setHeight(2);
        c.setMinimumFrameInterval(time(5, 1));
        c.setQueueDepth(3);
        c.setShowsCursor(false);
        c.setCapturesAudio(true);
        c.setSampleRate(48_000);
        c.setChannelCount(2);
        c
    }
}

/// One line from macOS. Belongs to the thread that made it.
pub struct Stream {
    s: Retained<SCStream>,
    ear: Retained<Ear>,
}

fn wait_for(what: &str, secs: u64, run: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), i64> {
    let (tx, rx) = channel();
    let done = RcBlock::new(move |e: *mut NSError| {
        let _ = tx.send(unsafe { e.as_ref() }.map(|e| e.code() as i64));
    });
    run(&done);
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(None) => Ok(()),
        Ok(Some(c)) => {
            log(&format!("{what}: macOS said {c}"));
            Err(c)
        }
        Err(_) => {
            log(&format!("{what}: macOS did not answer"));
            Err(-2)
        }
    }
}

impl Stream {
    pub fn start(line: Line, f: &SCContentFilter, c: &SCStreamConfiguration, sink: Arc<dyn Sink>, patience: u64) -> Result<Stream, i64> {
        let ear = Ear::alloc().set_ivars(EarVars { line, sink });
        let ear: Retained<Ear> = unsafe { msg_send![super(ear), init] };
        let s = unsafe { SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), f, c, Some(ProtocolObject::from_ref(&*ear))) };
        let (kind, name) = if line == Line::Picture { (SCStreamOutputType::Screen, "app.myna.picture") } else { (SCStreamOutputType::Audio, "app.myna.sound") };
        let q = DispatchQueue::new(name, None);
        unsafe { s.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*ear), kind, Some(&q)) }.map_err(|e| {
            log(&format!("no place for the {line:?}: {}", e.code()));
            e.code() as i64
        })?;
        wait_for(if line == Line::Picture { "starting the picture" } else { "starting the sound" }, patience, |b| unsafe { s.startCaptureWithCompletionHandler(Some(b)) })?;
        Ok(Stream { s, ear })
    }
    pub fn point_at(&self, f: &SCContentFilter) -> Result<(), i64> {
        wait_for("changing the window", 5, |b| unsafe { self.s.updateContentFilter_completionHandler(f, Some(b)) })
    }
    pub fn change(&self, c: &SCStreamConfiguration) -> Result<(), i64> {
        wait_for("changing the size", 5, |b| unsafe { self.s.updateConfiguration_completionHandler(c, Some(b)) })
    }
    pub fn stop(self) {
        let _ = wait_for("stopping", 4, |b| unsafe { self.s.stopCaptureWithCompletionHandler(Some(b)) });
        let _ = &self.ear;
    }
}

/// A picture that shows something new.
pub const COMPLETE: i64 = SCFrameStatus::Complete.0 as i64;
/// From here on: blank, suspended, stopped. In between lies "nothing has changed".
pub const BLANK: i64 = SCFrameStatus::Blank.0 as i64;

/// What macOS says about what it sends.
pub fn status(b: &CMSampleBuffer) -> Option<i64> {
    let a = unsafe { b.sample_attachments_array(false) }?;
    let a: CFRetained<objc2_core_foundation::CFArray<CFDictionary<CFString, CFType>>> = unsafe { CFRetained::cast_unchecked(a) };
    let d = a.get(0)?;
    let k: &CFString = unsafe { SCStreamFrameInfoStatus }.as_ref();
    d.get(k)?.downcast::<CFNumber>().ok()?.as_i64()
}

/// One picture of a window, for showing what will be recorded. `then` runs on some other thread.
pub fn snapshot(id: u32, size: (u32, u32), then: impl Fn(Option<CFRetained<objc2_core_graphics::CGImage>>) + Send + 'static) {
    let Some(f) = content(8).ok().and_then(|c| window_filter(&c, id)) else { return then(None) };
    let c = picture_config(size, 1, false);
    unsafe { c.setPixelFormat(u32::from_be_bytes(*b"BGRA")) };
    let done = RcBlock::new(move |i: *mut objc2_core_graphics::CGImage, _e: *mut NSError| {
        then(std::ptr::NonNull::new(i).map(|i| unsafe { CFRetained::retain(i) }));
    });
    unsafe { SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(&f, &c, Some(&done)) };
}
