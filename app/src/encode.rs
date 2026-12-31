//! The Mac's own encoders: pictures on the media chip, sound to AAC.
use crate::capture::time;
use crate::util::{log, Carry};
use myna_core::mp4::{Codec, Picture, TICKS};
use myna_core::size::Quality;
use objc2_audio_toolbox::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::*;
use objc2_core_graphics::CGImage;
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_video_toolbox::*;
use std::ffi::c_void;
use std::ptr::{null, null_mut, NonNull};

/// A picture that can go to other threads. macOS keeps it unchanged as long as somebody holds it.
#[derive(Clone)]
pub struct Shot(pub CFRetained<CVPixelBuffer>);
unsafe impl Send for Shot {}
unsafe impl Sync for Shot {}

impl Shot {
    pub fn size(&self) -> (u32, u32) {
        (CVPixelBufferGetWidth(&self.0) as u32, CVPixelBufferGetHeight(&self.0) as u32)
    }
    pub fn image(&self) -> Option<CFRetained<CGImage>> {
        let mut i: *mut CGImage = null_mut();
        let r = unsafe { VTCreateCGImageFromCVPixelBuffer(&self.0, None, NonNull::from(&mut i)) };
        NonNull::new(i).filter(|_| r == 0).map(|i| unsafe { CFRetained::from_raw(i) })
    }
}

/// Makes small copies of pictures, for showing. A whole picture of a big window takes megabytes each time, and
/// the panel has room for a small one only.
pub struct Small {
    t: CFRetained<VTPixelTransferSession>,
    pool: Option<((usize, usize), CFRetained<CVPixelBufferPool>)>,
}
unsafe impl Send for Small {}

impl Small {
    pub fn new() -> Option<Small> {
        let mut t: *mut VTPixelTransferSession = null_mut();
        let r = unsafe { VTPixelTransferSession::create(None, NonNull::from(&mut t)) };
        let t = NonNull::new(t).filter(|_| r == 0).map(|t| unsafe { CFRetained::from_raw(t) })?;
        Some(Small { t, pool: None })
    }

    /// `p` in the same shape, no bigger than `most`.
    pub fn of(&mut self, p: &Shot, most: (f64, f64)) -> Option<Shot> {
        let (w, h) = p.size();
        let k = (most.0 / w as f64).min(most.1 / h as f64).min(1.0);
        let even = |v: u32| (((v as f64 * k) / 2.0).round() as usize * 2).max(2);
        let size = (even(w), even(h));
        unsafe {
            if self.pool.as_ref().is_none_or(|p| p.0 != size) {
                let (w, h, f, surf) = (number(size.0 as i32), number(size.1 as i32), number(i32::from_be_bytes(*b"BGRA")), CFDictionary::<CFString, CFType>::empty());
                let how: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(&[kCVPixelBufferWidthKey, kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferIOSurfacePropertiesKey], &[w.as_ref(), h.as_ref(), f.as_ref(), surf.as_ref()]);
                let mut p: *mut CVPixelBufferPool = null_mut();
                let r = CVPixelBufferPool::create(None, None, Some(how.as_opaque()), NonNull::from(&mut p));
                let p = NonNull::new(p).filter(|_| r == 0).map(|p| CFRetained::from_raw(p))?;
                self.pool = Some((size, p));
            }
            let mut b: *mut CVPixelBuffer = null_mut();
            let r = CVPixelBufferPool::create_pixel_buffer(None, &self.pool.as_ref()?.1, NonNull::from(&mut b));
            let b = NonNull::new(b).filter(|_| r == 0).map(|b| Shot(CFRetained::from_raw(b)))?;
            (self.t.transfer_image(&p.0, &b.0) == 0).then_some(b)
        }
    }
}
impl Drop for Small {
    fn drop(&mut self) {
        unsafe { self.t.invalidate() };
    }
}

/// What comes out of the picture encoder.
pub enum Coded {
    Picture { at: u64, key: bool, data: Vec<u8>, spec: Option<Picture> },
    Failed(i32),
}

struct Out {
    send: Box<dyn Fn(Coded) + Send + Sync>,
    codec: Codec,
    size: (u32, u32),
}

pub struct Eyes {
    s: CFRetained<VTCompressionSession>,
    fitter: Option<CFRetained<VTPixelTransferSession>>,
    size: (u32, u32),
    out: *const Out,
    pub on_chip: bool,
    pub codec: Codec,
}
unsafe impl Send for Eyes {}

fn number(n: i32) -> CFRetained<CFNumber> {
    CFNumber::new_i32(n)
}

unsafe extern "C-unwind" fn coded(me: *mut c_void, _frame: *mut c_void, status: i32, _f: VTEncodeInfoFlags, b: *mut CMSampleBuffer) {
    let Some(o) = (unsafe { (me as *const Out).as_ref() }) else { return };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if status != 0 {
            return (o.send)(Coded::Failed(status));
        }
        // None: the encoder left this one out.
        let Some(b) = (unsafe { b.as_ref() }) else { return };
        if let Some(c) = unsafe { read(b, o) } {
            (o.send)(c)
        }
    }));
}

unsafe fn read(b: &CMSampleBuffer, o: &Out) -> Option<Coded> {
    unsafe {
        let block = b.data_buffer()?;
        let n = block.data_length();
        let mut data = vec![0u8; n];
        if n == 0 || block.copy_data_bytes(0, n, NonNull::new(data.as_mut_ptr())?.cast()) != 0 {
            return None;
        }
        let at = b.presentation_time_stamp();
        let at = (at.value as i128 * TICKS as i128 / at.timescale.max(1) as i128) as u64;
        let not_key = b
            .sample_attachments_array(false)
            .and_then(|a| {
                let a: CFRetained<CFArray<CFDictionary<CFString, CFType>>> = CFRetained::cast_unchecked(a);
                a.get(0)?.get(kCMSampleAttachmentKey_NotSync)?.downcast::<CFBoolean>().ok()
            })
            .is_some_and(|v| v.as_bool());
        let spec = if not_key { None } else { spec(b, o) };
        Some(Coded::Picture { at, key: !not_key, data, spec })
    }
}

/// The encoder's description of itself, which every player needs.
unsafe fn spec(b: &CMSampleBuffer, o: &Out) -> Option<Picture> {
    unsafe {
        let d = b.format_description()?;
        let atoms = d.extension(kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms)?;
        let atoms: &CFType = atoms.as_ref();
        let atoms = atoms.downcast_ref::<CFDictionary>()?;
        let atoms: &CFDictionary<CFString, CFType> = &*(atoms as *const CFDictionary).cast();
        let name = CFString::from_static_str(if o.codec == Codec::H264 { "avcC" } else { "hvcC" });
        let v = atoms.get(&name)?;
        // One box, or a list with one in it.
        let v = match v.downcast::<CFArray>() {
            Ok(a) => {
                let a: CFRetained<CFArray<CFType>> = CFRetained::cast_unchecked(a);
                a.get(0)?
            }
            Err(v) => v,
        };
        let c = v.downcast::<CFData>().ok()?;
        Some(Picture { codec: o.codec, width: o.size.0 as u16, height: o.size.1 as u16, config: c.to_vec() })
    }
}

impl Eyes {
    pub fn new(size: (u32, u32), fps: u32, bits: u32, hevc: bool, q: Quality, send: impl Fn(Coded) + Send + Sync + 'static) -> Result<Eyes, i32> {
        unsafe {
            let codec = if hevc { Codec::Hevc } else { Codec::H264 };
            let out = Box::into_raw(Box::new(Out { send: Box::new(send), codec, size }));
            let want: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(&[kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder], &[CFBoolean::new(true).as_ref()]);
            let (w, h, f, surf) = (number(size.0 as i32), number(size.1 as i32), number(i32::from_be_bytes(*b"420v")), CFDictionary::<CFString, CFType>::empty());
            let from: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(&[kCVPixelBufferWidthKey, kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferIOSurfacePropertiesKey], &[w.as_ref(), h.as_ref(), f.as_ref(), surf.as_ref()]);
            let mut s: *mut VTCompressionSession = null_mut();
            let kind = u32::from_be_bytes(if hevc { *b"hvc1" } else { *b"avc1" });
            let r = VTCompressionSession::create(None, size.0 as i32, size.1 as i32, kind, Some(want.as_opaque()), Some(from.as_opaque()), None, Some(coded), out.cast(), NonNull::from(&mut s));
            let Some(s) = NonNull::new(s).filter(|_| r == 0) else {
                drop(Box::from_raw(out));
                return Err(r);
            };
            let s = CFRetained::from_raw(s);
            let set = |k: &CFString, v: &CFType| {
                let r = VTSessionSetProperty(&s, k, Some(v));
                if r != 0 {
                    log(&format!("the encoder would not take {k}: {r}"));
                }
            };
            set(kVTCompressionPropertyKey_RealTime, CFBoolean::new(true).as_ref());
            set(kVTCompressionPropertyKey_ProfileLevel, if hevc { kVTProfileLevel_HEVC_Main_AutoLevel } else { kVTProfileLevel_H264_High_AutoLevel });
            // Pictures leave in the order they came in, so nothing waits and a cut loses nothing extra.
            set(kVTCompressionPropertyKey_AllowFrameReordering, CFBoolean::new(false).as_ref());
            set(kVTCompressionPropertyKey_AverageBitRate, number(bits as i32).as_ref());
            // Never more than two and a half times that over any two seconds, so a disk is never flooded.
            let limit = [number((bits as f64 / 8.0 * 2.5 * 2.0) as i32), number(2)];
            set(kVTCompressionPropertyKey_DataRateLimits, CFArray::from_retained_objects(&limit).as_ref());
            set(kVTCompressionPropertyKey_ExpectedFrameRate, number(fps as i32).as_ref());
            set(kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, number(if q == Quality::Best { 4 } else { 6 }).as_ref());
            set(kVTCompressionPropertyKey_MaxKeyFrameInterval, number(fps as i32 * 10).as_ref());
            set(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
            set(kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
            set(kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
            // The chip is quick enough either way, so it may take the time to do it well.
            set(&CFString::from_static_str("PrioritizeEncodingSpeedOverQuality"), CFBoolean::new(false).as_ref());
            let _ = s.prepare_to_encode_frames();
            let mut v: *const CFType = null();
            let r = VTSessionCopyProperty(&s, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, None, (&raw mut v).cast());
            let on_chip = r == 0 && NonNull::new(v as *mut CFType).map(|v| CFRetained::from_raw(v)).and_then(|v| v.downcast::<CFBoolean>().ok()).is_some_and(|b| b.as_bool());
            Ok(Eyes { s, fitter: None, size, out, on_chip, codec })
        }
    }

    /// An empty picture of the recording's size.
    fn blank(&self) -> Option<Shot> {
        unsafe {
            let pool = self.s.pixel_buffer_pool()?;
            let mut b: *mut CVPixelBuffer = null_mut();
            let r = CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut b));
            NonNull::new(b).filter(|_| r == 0).map(|b| Shot(CFRetained::from_raw(b)))
        }
    }

    pub fn black(&self) -> Option<Shot> {
        let b = self.blank()?;
        unsafe {
            CVPixelBufferLockBaseAddress(&b.0, CVPixelBufferLockFlags(0));
            for (plane, v) in [(0, 16u8), (1, 128u8)] {
                let p = CVPixelBufferGetBaseAddressOfPlane(&b.0, plane) as *mut u8;
                if !p.is_null() {
                    std::ptr::write_bytes(p, v, CVPixelBufferGetBytesPerRowOfPlane(&b.0, plane) * CVPixelBufferGetHeightOfPlane(&b.0, plane));
                }
            }
            CVPixelBufferUnlockBaseAddress(&b.0, CVPixelBufferLockFlags(0));
        }
        Some(b)
    }

    /// The same picture in the recording's shape, with black beside it where the shapes differ.
    pub fn fitted(&mut self, p: Shot) -> Option<Shot> {
        if p.size() == self.size {
            return Some(p);
        }
        let to = self.blank()?;
        unsafe {
            if self.fitter.is_none() {
                let mut t: *mut VTPixelTransferSession = null_mut();
                VTPixelTransferSession::create(None, NonNull::from(&mut t));
                let t = CFRetained::from_raw(NonNull::new(t)?);
                VTSessionSetProperty(&t, kVTPixelTransferPropertyKey_ScalingMode, Some(kVTScalingMode_Letterbox));
                self.fitter = Some(t);
            }
            (self.fitter.as_ref()?.transfer_image(&p.0, &to.0) == 0).then_some(to)
        }
    }

    pub fn encode(&self, p: &Shot, at: u64, key: bool) -> i32 {
        unsafe {
            let must: Option<CFRetained<CFDictionary<CFString, CFType>>> = key.then(|| CFDictionary::from_slices(&[kVTEncodeFrameOptionKey_ForceKeyFrame], &[CFBoolean::new(true).as_ref()]));
            self.s.encode_frame(&p.0, time(at as i64, TICKS as i32), kCMTimeInvalid, must.as_ref().map(|d| d.as_opaque()), null_mut(), null_mut())
        }
    }

    /// Waits until everything given has come out.
    pub fn flush(&self) {
        unsafe { self.s.complete_frames(kCMTimeInvalid) };
    }
}

impl Drop for Eyes {
    fn drop(&mut self) {
        unsafe {
            self.s.complete_frames(kCMTimeInvalid);
            self.s.invalidate();
            if let Some(t) = &self.fitter {
                t.invalidate();
            }
            // After `invalidate` nothing comes any more.
            drop(Box::from_raw(self.out as *mut Out));
        }
    }
}

// ---- sound --------------------------------------------------------------------------------------------------

const FRAME: usize = 1024;
/// "No more for now", as opposed to the end.
const LATER: i32 = i32::from_be_bytes(*b"more");

pub struct Ears {
    c: AudioConverterRef,
    fifo: Vec<f32>,
    /// Samples the encoder puts before the real ones.
    pub lead: u32,
    biggest: u32,
}
unsafe impl Send for Ears {}

struct Feed<'a> {
    from: &'a [f32],
    end: bool,
}

unsafe extern "C-unwind" fn feed(_c: AudioConverterRef, n: NonNull<u32>, l: NonNull<AudioBufferList>, _d: *mut *mut AudioStreamPacketDescription, me: *mut c_void) -> i32 {
    unsafe {
        let f = &mut *(me as *mut Feed);
        let have = (f.from.len() / 2).min(*n.as_ptr() as usize);
        if have == 0 {
            *n.as_ptr() = 0;
            return if f.end { 0 } else { LATER };
        }
        let (now, rest) = f.from.split_at(have * 2);
        f.from = rest;
        let b = &mut (*l.as_ptr()).mBuffers[0];
        b.mNumberChannels = 2;
        b.mDataByteSize = (now.len() * 4) as u32;
        b.mData = now.as_ptr() as *mut c_void;
        *n.as_ptr() = have as u32;
        0
    }
}

impl Ears {
    pub fn new(bits: u32) -> Result<Ears, i32> {
        unsafe {
            let rate = 48_000.0;
            let from = AudioStreamBasicDescription {
                mSampleRate: rate,
                mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
                mBytesPerPacket: 8,
                mFramesPerPacket: 1,
                mBytesPerFrame: 8,
                mChannelsPerFrame: 2,
                mBitsPerChannel: 32,
                mReserved: 0,
            };
            let to = AudioStreamBasicDescription { mSampleRate: rate, mFormatID: kAudioFormatMPEG4AAC, mFormatFlags: 0, mBytesPerPacket: 0, mFramesPerPacket: FRAME as u32, mBytesPerFrame: 0, mChannelsPerFrame: 2, mBitsPerChannel: 0, mReserved: 0 };
            let mut c: AudioConverterRef = null_mut();
            let r = AudioConverterNew(NonNull::from(&from), NonNull::from(&to), NonNull::from(&mut c));
            if r != 0 || c.is_null() {
                return Err(r);
            }
            let r = AudioConverterSetProperty(c, kAudioConverterEncodeBitRate, 4, NonNull::from(&bits).cast());
            if r != 0 {
                log(&format!("the sound encoder would not take {bits} bits: {r}"));
            }
            let (mut prime, mut n) = ([0u32; 2], 8u32);
            let r = AudioConverterGetProperty(c, kAudioConverterPrimeInfo, NonNull::from(&mut n), NonNull::from(&mut prime).cast());
            let lead = if r == 0 && (1..=4096).contains(&prime[0]) { prime[0] } else { 2112 };
            let (mut biggest, mut n) = (0u32, 4u32);
            AudioConverterGetProperty(c, kAudioConverterPropertyMaximumOutputPacketSize, NonNull::from(&mut n), NonNull::from(&mut biggest).cast());
            Ok(Ears { c, fifo: Vec::with_capacity(FRAME * 8), lead, biggest: biggest.clamp(1536, 8192) })
        }
    }

    fn run(&mut self, end: bool, out: &mut dyn FnMut(&[u8])) {
        let mut buf = vec![0u8; self.biggest as usize];
        let taken;
        {
            let mut f = Feed { from: &self.fifo, end };
            loop {
                let mut l = AudioBufferList { mNumberBuffers: 1, mBuffers: [AudioBuffer { mNumberChannels: 2, mDataByteSize: self.biggest, mData: buf.as_mut_ptr().cast() }] };
                let mut n = 1u32;
                let mut d = AudioStreamPacketDescription { mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: 0 };
                let r = unsafe { AudioConverterFillComplexBuffer(self.c, Some(feed), (&raw mut f).cast(), NonNull::from(&mut n), NonNull::from(&mut l), &mut d) };
                if n > 0 {
                    let size = if d.mDataByteSize > 0 { d.mDataByteSize } else { l.mBuffers[0].mDataByteSize };
                    out(&buf[..(size as usize).min(buf.len())]);
                }
                if r != 0 && r != LATER {
                    log(&format!("the sound encoder stumbled: {r}"));
                }
                if r != 0 || n == 0 {
                    break;
                }
            }
            taken = self.fifo.len() - f.from.len();
        }
        self.fifo.drain(..taken);
    }

    /// Left and right by turns.
    pub fn push(&mut self, s: &[f32], out: &mut dyn FnMut(&[u8])) {
        self.fifo.extend_from_slice(s);
        if self.fifo.len() >= FRAME * 2 {
            self.run(false, out);
        }
    }
    pub fn silence(&mut self, mut n: u64, out: &mut dyn FnMut(&[u8])) {
        let quiet = [0f32; FRAME * 2];
        while n > 0 {
            let k = n.min(FRAME as u64) as usize;
            self.push(&quiet[..k * 2], out);
            n -= k as u64;
        }
    }
    pub fn finish(&mut self, out: &mut dyn FnMut(&[u8])) {
        self.run(true, out);
    }
}

impl Drop for Ears {
    fn drop(&mut self) {
        unsafe { AudioConverterDispose(self.c) };
    }
}

/// The samples in a bit of sound from macOS, left and right by turns, and how loud the loudest is.
pub fn samples(b: &CMSampleBuffer, into: &mut Vec<f32>) -> Option<f32> {
    unsafe {
        let d = b.format_description()?;
        let d = CMAudioFormatDescriptionGetStreamBasicDescription(&d).as_ref()?;
        if d.mFormatID != kAudioFormatLinearPCM || d.mFormatFlags & kAudioFormatFlagIsFloat == 0 || d.mBitsPerChannel != 32 || (d.mSampleRate - 48_000.0).abs() > 1.0 {
            return None;
        }
        // Room for the list with up to eight channels, each in a buffer of its own.
        #[repr(C, align(16))]
        struct Room([u8; 16 + 8 * size_of::<AudioBuffer>()]);
        let mut room = Room([0; 16 + 8 * size_of::<AudioBuffer>()]);
        let l = room.0.as_mut_ptr() as *mut AudioBufferList;
        let mut block: *mut CMBlockBuffer = null_mut();
        let r = b.audio_buffer_list_with_retained_block_buffer(null_mut(), l, size_of::<Room>(), None, None, 0, &mut block);
        let _held = NonNull::new(block).map(|b| CFRetained::from_raw(b));
        if r != 0 {
            return None;
        }
        let n = ((*l).mNumberBuffers as usize).min(8);
        let bufs = std::slice::from_raw_parts((&raw const (*l).mBuffers).cast::<AudioBuffer>(), n);
        let part = |i: usize| -> &[f32] {
            let b = &bufs[i];
            if b.mData.is_null() { &[] } else { std::slice::from_raw_parts(b.mData as *const f32, b.mDataByteSize as usize / 4) }
        };
        into.clear();
        let mut loud = 0f32;
        let mut put = |l: f32, r: f32| {
            loud = loud.max(l.abs()).max(r.abs());
            into.push(l);
            into.push(r);
        };
        if n >= 2 {
            part(0).iter().zip(part(1)).for_each(|(l, r)| put(*l, *r));
        } else if n == 1 && d.mChannelsPerFrame >= 2 {
            part(0).chunks_exact(d.mChannelsPerFrame as usize).for_each(|c| put(c[0], c[1]));
        } else if n == 1 {
            part(0).iter().for_each(|s| put(*s, *s));
        }
        Some(loud)
    }
}

/// The picture in what macOS sent.
pub fn shot(b: &CMSampleBuffer) -> Option<Carry<Shot>> {
    unsafe { b.image_buffer() }.map(|i| Carry(Shot(i)))
}
