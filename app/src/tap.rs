//! What an app plays, straight from the Mac's sound system. macOS 14.2 and later can hand out the sound of
//! single programs, helpers included. The older way, through ScreenCaptureKit, gives silence for browsers on
//! macOS 27, since their sound comes from a helper it doesn't count as theirs. It still serves on older Macs,
//! and whenever this one gets no sound.
//!
//! All of it runs on a thread of its own, because macOS lets the first start wait until the person has
//! answered its question about sound, and the picture must not wait with it.
use crate::capture::Sink;
use crate::sys;
use crate::util::{guard, log};
use crate::voice::Voice;
use myna_core::hear::{gain, Hear};
use myna_core::pick::{plays_for, Player};
use myna_core::rate::{usual, Rate};
use myna_core::ring::Ring;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSNumber, NSString, NSUUID};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut, NonNull};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::*};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const MS: i64 = 1_000_000;

// ---- macOS's sound system -----------------------------------------------------------------------------------

type Id = u32;
type ProcId = *mut c_void;
type IoProc = unsafe extern "C-unwind" fn(Id, *const AudioTimeStamp, *const AudioBufferList, *const AudioTimeStamp, *mut AudioBufferList, *const AudioTimeStamp, *mut c_void) -> i32;

#[repr(C)]
struct Address {
    what: u32,
    scope: u32,
    element: u32,
}
const fn code(b: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*b)
}
const fn all_of(what: &[u8; 4]) -> Address {
    Address { what: code(what), scope: code(b"glob"), element: 0 }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Input,
    #[allow(dead_code)]
    All,
}
/// The sound system itself.
const SYSTEM: Id = 1;

/// Looked up while running, so Myna also starts on a Mac that lacks some of it.
pub struct Hal {
    size: unsafe extern "C" fn(Id, *const Address, u32, *const c_void, *mut u32) -> i32,
    get: unsafe extern "C" fn(Id, *const Address, u32, *const c_void, *mut u32, *mut c_void) -> i32,
    put: unsafe extern "C" fn(Id, *const Address, u32, *const c_void, u32, *const c_void) -> i32,
    make_device: unsafe extern "C" fn(*const c_void, *mut Id) -> i32,
    drop_device: unsafe extern "C" fn(Id) -> i32,
    make_proc: unsafe extern "C" fn(Id, IoProc, *mut c_void, *mut ProcId) -> i32,
    drop_proc: unsafe extern "C" fn(Id, ProcId) -> i32,
    start: unsafe extern "C" fn(Id, ProcId) -> i32,
    stop: unsafe extern "C" fn(Id, ProcId) -> i32,
    make_tap: unsafe extern "C" fn(*const AnyObject, *mut Id) -> i32,
    drop_tap: unsafe extern "C" fn(Id) -> i32,
    shape: &'static AnyClass,
    /// Turns the ticks in the sound's times into nanoseconds.
    tick: (u64, u64),
}

pub fn hal() -> Option<&'static Hal> {
    static HAL: OnceLock<Option<Hal>> = OnceLock::new();
    HAL.get_or_init(|| {
        sys::load("/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio");
        let mut t = [0u32; 2];
        let f: unsafe extern "C" fn(*mut u32) -> i32 = sys::find(c"mach_timebase_info")?;
        unsafe { f(t.as_mut_ptr()) };
        Some(Hal {
            size: sys::find(c"AudioObjectGetPropertyDataSize")?,
            get: sys::find(c"AudioObjectGetPropertyData")?,
            put: sys::find(c"AudioObjectSetPropertyData")?,
            make_device: sys::find(c"AudioHardwareCreateAggregateDevice")?,
            drop_device: sys::find(c"AudioHardwareDestroyAggregateDevice")?,
            make_proc: sys::find(c"AudioDeviceCreateIOProcID")?,
            drop_proc: sys::find(c"AudioDeviceDestroyIOProcID")?,
            start: sys::find(c"AudioDeviceStart")?,
            stop: sys::find(c"AudioDeviceStop")?,
            make_tap: sys::find(c"AudioHardwareCreateProcessTap")?,
            drop_tap: sys::find(c"AudioHardwareDestroyProcessTap")?,
            shape: AnyClass::get(c"CATapDescription")?,
            tick: (t[0].max(1) as u64, t[1].max(1) as u64),
        })
    })
    .as_ref()
}

impl Hal {
    /// Only for plain numbers and bundles of them.
    pub fn one<T: Copy>(&self, of: Id, what: &[u8; 4]) -> Option<T> {
        let (a, mut v, mut n) = (all_of(what), std::mem::MaybeUninit::<T>::zeroed(), size_of::<T>() as u32);
        let r = unsafe { (self.get)(of, &a, 0, null(), &mut n, v.as_mut_ptr().cast()) };
        (r == 0 && n as usize == size_of::<T>()).then(|| unsafe { v.assume_init() })
    }
    /// How many things such a list names, on one side of a device.
    pub fn count(&self, of: Id, what: &[u8; 4], side: Scope) -> usize {
        let (a, mut n) = (Address { what: code(what), scope: code(if side == Scope::Input { b"inpt" } else { b"glob" }), element: 0 }, 0u32);
        if unsafe { (self.size)(of, &a, 0, null(), &mut n) } == 0 { n as usize / 4 } else { 0 }
    }
    /// Changes a plain number. 0: done.
    pub fn set<T: Copy>(&self, of: Id, what: &[u8; 4], to: &T) -> i32 {
        unsafe { (self.put)(of, &all_of(what), 0, null(), size_of::<T>() as u32, (to as *const T).cast()) }
    }
    pub fn many(&self, of: Id, what: &[u8; 4]) -> Vec<Id> {
        let (a, mut n) = (all_of(what), 0u32);
        if unsafe { (self.size)(of, &a, 0, null(), &mut n) } != 0 || n == 0 {
            return vec![];
        }
        // Room for a few more, in case some come up right now.
        let mut v = vec![0 as Id; n as usize / 4 + 8];
        let mut n = (v.len() * 4) as u32;
        if unsafe { (self.get)(of, &a, 0, null(), &mut n, v.as_mut_ptr().cast()) } != 0 {
            return vec![];
        }
        v.truncate(n as usize / 4);
        v
    }
    pub fn text(&self, of: Id, what: &[u8; 4]) -> Option<String> {
        let (a, mut v, mut n) = (all_of(what), null::<CFString>(), size_of::<*const CFString>() as u32);
        let r = unsafe { (self.get)(of, &a, 0, null(), &mut n, (&raw mut v).cast()) };
        NonNull::new(v as *mut CFString).filter(|_| r == 0).map(|v| unsafe { CFRetained::from_raw(v) }.to_string())
    }
    /// Where the Mac plays by default, and how fast that runs.
    fn output(&self) -> (Id, f64) {
        let d: Id = self.one(SYSTEM, b"dOut").unwrap_or(0);
        (d, self.one(d, b"nsrt").unwrap_or(0.0))
    }
    fn nanos(&self, ticks: u64) -> i64 {
        (ticks as u128 * self.tick.0 as u128 / self.tick.1 as u128) as i64
    }
}

/// The programs above this one, nearest first.
fn above(pid: i32) -> Vec<i32> {
    static INFO: OnceLock<Option<unsafe extern "C" fn(i32, i32, u64, *mut c_void, i32) -> i32>> = OnceLock::new();
    let Some(f) = *INFO.get_or_init(|| sys::find(c"proc_pidinfo")) else { return vec![] };
    let (mut v, mut p) = (vec![], pid);
    for _ in 0..6 {
        let mut b = [0u32; 34];
        if unsafe { f(p, 3, 0, b.as_mut_ptr().cast(), 136) } < 20 {
            break;
        }
        p = b[4] as i32;
        if p <= 1 {
            break;
        }
        v.push(p);
    }
    v
}
/// The app macOS holds responsible for what this program does.
fn owner(pid: i32) -> i32 {
    static WHO: OnceLock<Option<unsafe extern "C" fn(i32) -> i32>> = OnceLock::new();
    WHO.get_or_init(|| sys::find(c"responsibility_get_pid_responsible_for_pid")).map_or(0, |f| unsafe { f(pid) })
}

/// A program that plays or listens, and the app with windows it does that for.
struct Known {
    who: Player,
    app: Option<(String, String)>,
}

/// An app other than the one that is recorded, which plays something now.
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub app: String,
    pub name: String,
    /// It listens too, so somebody is on a call in it.
    pub call: bool,
}

/// Brings `known` up to date. What was found out about a program before doesn't change.
fn look_round(h: &Hal, known: &mut HashMap<Id, Known>) {
    let all = h.many(SYSTEM, b"prs#");
    known.retain(|id, _| all.contains(id));
    for id in all {
        if known.contains_key(&id) {
            continue;
        }
        // Gone again already: nothing to remember.
        let Some(pid) = h.one::<i32>(id, b"ppid") else { continue };
        let who = Player { pid, app: h.text(id, b"pbid").unwrap_or_default(), above: above(pid), owner: owner(pid) };
        let app = [pid, who.owner].into_iter().chain(who.above.iter().copied()).filter(|p| *p > 1 && *p != std::process::id() as i32).find_map(|p| {
            let a = NSRunningApplication::runningApplicationWithProcessIdentifier(p)?;
            (a.activationPolicy() == NSApplicationActivationPolicy::Regular).then_some(())?;
            Some((a.bundleIdentifier()?.to_string(), a.localizedName()?.to_string()))
        });
        known.insert(id, Known { who, app });
    }
}

impl Hal {
    fn plays(&self, id: Id) -> bool {
        self.one::<u32>(id, b"piro").unwrap_or(0) != 0
    }
    fn listens(&self, id: Id) -> bool {
        self.one::<u32>(id, b"piri").unwrap_or(0) != 0
    }
}

/// The programs that play for these apps, by their numbers in the sound system, and whether one plays right now.
fn players(h: &Hal, apps: &[(i32, &str)], known: &HashMap<Id, Known>) -> (Vec<Id>, bool) {
    let mut v: Vec<Id> = known.iter().filter(|(_, k)| apps.iter().any(|(pid, app)| plays_for(&k.who, *pid, app))).map(|k| *k.0).collect();
    v.sort_unstable();
    let on = v.iter().any(|id| h.plays(*id));
    (v, on)
}

/// Every app but these that plays now, those on a call first.
fn others(h: &Hal, not: &[(i32, &str)], known: &HashMap<Id, Known>) -> Vec<Other> {
    let mut v: Vec<(Other, bool)> = vec![];
    for (id, k) in known {
        let Some((app, name)) = &k.app else { continue };
        if not.iter().any(|(pid, a)| plays_for(&k.who, *pid, a) || a == app) {
            continue;
        }
        let (plays, listens) = (h.plays(*id), h.listens(*id));
        match v.iter_mut().find(|o| o.0.app == *app) {
            Some(o) => (o.0.call, o.1) = (o.0.call | listens, o.1 | plays),
            None => v.push((Other { app: app.clone(), name: name.clone(), call: listens }, plays)),
        }
    }
    let mut v: Vec<Other> = v.into_iter().filter(|o| o.1).map(|o| o.0).collect();
    v.sort_by(|a, b| b.call.cmp(&a.call).then(a.name.cmp(&b.name)));
    v
}

/// The apps that play something right now, this one left out.
pub fn others_now(pid: i32, app: &str) -> Vec<Other> {
    let Some(h) = hal() else { return vec![] };
    let mut known = HashMap::new();
    look_round(h, &mut known);
    others(h, &[(pid, app)], &known)
}

/// The program number an app has now. -1 when it is not open.
fn pid_of(app: &str) -> i32 {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(app)).firstObject().map_or(-1, |a| a.processIdentifier())
}

// ---- permission ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum May {
    Yes,
    No,
    /// macOS has not asked the person yet, or won't tell.
    #[default]
    Unasked,
}

const SERVICE: &str = "kTCCServiceAudioCapture";

fn tcc() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| sys::load("/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC"));
}

/// Whether this Mac can hand out an app's sound, and lets Myna have it. `None`: it can't, so there is nothing to
/// allow.
pub fn may_hear() -> Option<May> {
    hal()?;
    tcc();
    let f: unsafe extern "C" fn(*const CFString, *const c_void) -> i32 = sys::find(c"TCCAccessPreflight")?;
    Some(match unsafe { f(&*CFString::from_static_str(SERVICE), null()) } {
        0 => May::Yes,
        1 => May::No,
        _ => May::Unasked,
    })
}

/// Has macOS put its question. It does so once; after that only its settings help.
pub fn ask_to_hear(then: impl Fn(bool) + 'static) -> bool {
    tcc();
    let Some(f) = sys::find::<unsafe extern "C" fn(*const CFString, *const c_void, *const c_void)>(c"TCCAccessRequest") else { return false };
    let b = block2::RcBlock::new(move |ok: u8| then(ok != 0));
    unsafe { f(&*CFString::from_static_str(SERVICE), null(), (&*b as *const block2::DynBlock<dyn Fn(u8)>).cast()) };
    // macOS keeps its own copy, but it may answer only much later.
    std::mem::forget(b);
    true
}

// ---- from the sound system's thread to ours ------------------------------------------------------------------

/// What the sound system's thread knows.
#[derive(Default)]
struct Line {
    ring: Ring,
    calls: AtomicU64,
    /// How many buffers came at once, and the channels of the last, for the log.
    form: AtomicU64,
    /// Where it goes besides, while the person hears it from Myna instead of from the app.
    hear: Arc<Hear>,
    aloud: AtomicBool,
}

impl Line {
    /// On the sound system's thread: no waiting, no memory, no words.
    unsafe fn write(&self, ticks: u64, l: *const AudioBufferList) {
        unsafe {
            self.calls.fetch_add(1, Relaxed);
            let n = ((*l).mNumberBuffers as usize).min(64);
            if n == 0 {
                return;
            }
            let bufs = (&raw const (*l).mBuffers).cast::<AudioBuffer>();
            // What was tapped comes last, behind anything the device itself brings.
            let b = &*bufs.add(n - 1);
            let ch = b.mNumberChannels as usize;
            self.form.store((n as u64) << 32 | ch as u64, Relaxed);
            if ch == 0 || b.mData.is_null() {
                return;
            }
            let right = b.mData as *const f32;
            let mut left = right;
            let mut to_right = (ch > 1) as usize;
            if ch == 1 && n > 1 {
                let a = &*bufs.add(n - 2);
                if a.mNumberChannels == 1 && a.mDataByteSize == b.mDataByteSize && !a.mData.is_null() {
                    // Left and right each in a buffer of its own.
                    left = a.mData as *const f32;
                    to_right = 0;
                }
            }
            let (n, sample) = (b.mDataByteSize as usize / 4 / ch, |i: usize| (*left.add(i * ch), *right.add(i * ch + to_right)));
            if self.aloud.load(Relaxed) {
                self.hear.put(n, sample);
            }
            self.ring.write(ticks, n, sample);
        }
    }
}

unsafe extern "C-unwind" fn arrived(_d: Id, _now: *const AudioTimeStamp, l: *const AudioBufferList, at: *const AudioTimeStamp, _o: *mut AudioBufferList, _t: *const AudioTimeStamp, me: *mut c_void) -> i32 {
    unsafe {
        if !me.is_null() && !l.is_null() {
            // 2: the time on the Mac's clock is there.
            let t = at.as_ref().filter(|t| t.mFlags.0 & 2 != 0).map_or(0, |t| t.mHostTime);
            (*(me as *const Line)).write(t, l);
        }
    }
    0
}

// ---- one tap ------------------------------------------------------------------------------------------------

struct Tap {
    h: &'static Hal,
    tap: Id,
    device: Id,
    run: ProcId,
    line: Arc<Line>,
    of: Vec<Id>,
    /// While it runs, the app itself can't be heard.
    hush: bool,
    voice: Option<Voice>,
    output: (Id, f64),
    rate: Rate,
    /// For measuring how fast it really runs: the first time, and the samples since.
    since: Option<(i64, u64)>,
    measured: bool,
    made: i64,
}

fn number(n: i32) -> CFRetained<CFNumber> {
    CFNumber::new_i32(n)
}
type Words = CFRetained<CFDictionary<CFString, CFType>>;
fn words(k: &[(&'static str, &CFType)]) -> Words {
    let keys: Vec<_> = k.iter().map(|k| CFString::from_static_str(k.0)).collect();
    let (a, b): (Vec<&CFString>, Vec<&CFType>) = (keys.iter().map(|k| &**k).collect(), k.iter().map(|k| k.1).collect());
    CFDictionary::from_slices(&a, &b)
}

impl Tap {
    /// `behind`: lets it run on the clock of the Mac's output instead of its own. `hush`: keeps what the app
    /// plays from the speakers. That ends with the tap, also when Myna crashes.
    fn open(h: &'static Hal, of: &[Id], behind: bool, hush: bool) -> Result<Tap, (&'static str, i32)> {
        let output = h.output();
        let mut t = Tap { h, tap: 0, device: 0, run: null_mut(), line: Arc::new(Line::default()), of: of.to_vec(), hush, voice: None, output, rate: Rate::new(48_000.0), since: None, measured: false, made: sys::clock() };
        let uid = NSUUID::new().UUIDString().to_string();
        unsafe {
            let ids: Vec<Retained<NSNumber>> = of.iter().map(|i| NSNumber::new_u32(*i)).collect();
            let ids = NSArray::from_retained_slice(&ids);
            let d: *mut AnyObject = msg_send![h.shape, alloc];
            let d: *mut AnyObject = msg_send![d, initStereoMixdownOfProcesses: &*ids];
            let d = Retained::from_raw(d).ok_or(("a description", -1))?;
            let () = msg_send![&*d, setName: &*NSString::from_str("Myna")];
            // Only Myna sees it, and it goes when Myna goes.
            for f in [objc2::sel!(setPrivate:), objc2::sel!(setPrivateTap:)] {
                let has: bool = msg_send![&*d, respondsToSelector: f];
                if has {
                    if f == objc2::sel!(setPrivate:) {
                        let () = msg_send![&*d, setPrivate: true];
                    } else {
                        let () = msg_send![&*d, setPrivateTap: true];
                    }
                    break;
                }
            }
            if hush {
                let has: bool = msg_send![&*d, respondsToSelector: objc2::sel!(setMuteBehavior:)];
                if !has {
                    return Err(("keeping it quiet", -1));
                }
                // Quiet as long as somebody listens to the tap.
                let () = msg_send![&*d, setMuteBehavior: 2isize];
            }
            let r = (h.make_tap)(&*d, &mut t.tap);
            if r != 0 || t.tap == 0 {
                return Err(("the tap", r));
            }
        }
        let own = h.text(t.tap, b"tuid").ok_or(("the tap's name", -1))?;
        let form: AudioStreamBasicDescription = h.one(t.tap, b"tfmt").ok_or(("the tap's form", -1))?;
        if form.mBitsPerChannel != 32 || form.mFormatFlags & 1 == 0 {
            return Err(("the tap's form", form.mBitsPerChannel as i32));
        }
        let (own, uid) = (CFString::from_str(&own), CFString::from_str(&format!("app.myna.sound.{uid}")));
        let (yes, no) = (number(1), number(0));
        let tap = words(&[("uid", own.as_ref()), ("drift", if behind { yes.as_ref() } else { no.as_ref() })]);
        let taps: CFRetained<CFArray<CFType>> = CFArray::from_objects(&[tap.as_ref()]);
        let name = CFString::from_static_str("Myna");
        let mut all: Vec<(&'static str, &CFType)> = vec![("name", name.as_ref()), ("uid", uid.as_ref()), ("private", yes.as_ref()), ("stacked", no.as_ref()), ("taps", taps.as_ref())];
        let out = h.text(output.0, b"uid ").map(|u| CFString::from_str(&u));
        let sub: Option<CFRetained<CFArray<CFType>>> = out.as_ref().map(|u| CFArray::from_objects(&[words(&[("uid", u.as_ref())]).as_ref()]));
        if let (true, Some(u), Some(s)) = (behind, &out, &sub) {
            all.push(("master", u.as_ref()));
            all.push(("subdevices", s.as_ref()));
        }
        let all = words(&all);
        unsafe {
            let r = (h.make_device)((&*all as *const CFDictionary<CFString, CFType>).cast(), &mut t.device);
            if r != 0 || t.device == 0 {
                return Err(("the device", r));
            }
            let r = (h.make_proc)(t.device, arrived, Arc::as_ptr(&t.line) as *mut c_void, &mut t.run);
            if r != 0 || t.run.is_null() {
                return Err(("the line", r));
            }
            // The first time, macOS asks the person here and waits for the answer.
            let r = (h.start)(t.device, t.run);
            if r != 0 {
                return Err(("the start", r));
            }
        }
        let runs: f64 = h.one(t.device, b"nsrt").filter(|r| *r > 7_000.0).unwrap_or(form.mSampleRate);
        t.rate = Rate::new(runs);
        t.made = sys::clock();
        log(&format!("listening to {} program(s), {} channels at {runs}{}{}", of.len(), form.mChannelsPerFrame, if behind { ", on the output's clock" } else { "" }, if hush { ", kept from the speakers" } else { "" }));
        Ok(t)
    }

    /// Plays the app's sound in its stead, at this level, when the app itself is kept quiet. False: macOS won't.
    fn speak(&mut self, level: f32, playing: bool) -> bool {
        self.line.hear.set(gain(level));
        if !(self.hush && level > 0.0 && playing) {
            self.line.aloud.store(false, Relaxed);
            self.voice = None;
        } else if self.voice.is_none() && level < 1.0 {
            // At its full level the app speaks for itself again in a moment.
            self.line.aloud.store(true, Relaxed);
            match Voice::new(self.line.hear.clone(), self.rate.from()) {
                Ok(v) => self.voice = Some(v),
                Err((what, r)) => {
                    log(&format!("can't play it for the person, at {what}: {r}"));
                    return false;
                }
            }
        }
        true
    }

    /// Hands on all that has come.
    fn drain(&mut self, sink: &dyn Sink, buf: &mut (Vec<f32>, Vec<f32>)) {
        loop {
            buf.0.clear();
            let (h, rate) = (self.h, self.rate.from());
            let Some((ticks, n)) = self.line.ring.read(&mut buf.0, |first, n, t| {
                // Within ten milliseconds of where it should be, it goes on from the bit before.
                let due = h.nanos(first) + (n as f64 * 1e9 / rate) as i64;
                n < 24_000 && (t == 0 || (h.nanos(t) - due).abs() < 10 * MS)
            }) else {
                return;
            };
            let long = (n as f64 * 1e9 / rate) as i64;
            let at = if ticks == 0 { sys::clock() - long } else { h.nanos(ticks) };
            self.measure(at, n);
            buf.1.clear();
            let first = at - self.rate.behind();
            self.rate.push(&buf.0, &mut buf.1);
            if !buf.1.is_empty() {
                sink.heard(first, &buf.1);
            }
        }
    }

    /// macOS says how fast the sound runs. Should that be wrong, it would come out like a chipmunk, so the first
    /// seconds are measured.
    fn measure(&mut self, at: i64, n: u32) {
        if self.measured {
            return;
        }
        let Some((t, so_far)) = &mut self.since else {
            self.since = Some((at, n as u64));
            return;
        };
        let secs = (at - *t) as f64 / 1e9;
        if secs > 2.0 {
            self.measured = true;
            let real = *so_far as f64 / secs;
            let (says, near) = (self.rate.from(), usual(real));
            // With gaps in it, it looks slower than it is, so only faster counts, and slower by a usual step.
            if (near / says - 1.0).abs() > 0.05 && (real / near - 1.0).abs() < 0.01 {
                log(&format!("the sound runs at {near}, not at {says}"));
                self.rate = Rate::new(near);
            }
        }
        *so_far += n as u64;
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.voice = None;
        unsafe {
            if !self.run.is_null() {
                (self.h.stop)(self.device, self.run);
                (self.h.drop_proc)(self.device, self.run);
            }
            if self.device != 0 {
                (self.h.drop_device)(self.device);
            }
            if self.tap != 0 {
                (self.h.drop_tap)(self.tap);
            }
        }
        if !self.run.is_null() {
            // The sound system's thread may be on its last round through the ring.
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

// ---- keeping at it ------------------------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    /// Its sound is the one that counts, so the older way can rest.
    on: AtomicBool,
    /// Something other than silence has come.
    loud: AtomicBool,
    may: AtomicI32,
    playing: AtomicBool,
    /// The app whose sound is wanted beside the recorded one's.
    also: Mutex<Option<String>>,
    /// That has just changed.
    hurry: AtomicBool,
    others: Mutex<Vec<Other>>,
    /// How loud the person hears it: the bits of a number from 0 to 1.
    level: AtomicU32,
    /// The app is kept from the speakers right now.
    hushed: AtomicBool,
    /// macOS won't have it kept from them, or not at that level.
    cant: AtomicBool,
}
impl State {
    /// How loud the person hears what is recorded. The recording stays as it is.
    pub fn level(&self, l: f32) {
        let l = l.clamp(0.0, 1.0);
        let old = f32::from_bits(self.level.swap(l.to_bits(), SeqCst));
        // In between, only Myna's own voice changes.
        if (old < 1.0) != (l < 1.0) {
            self.hurry.store(true, SeqCst);
        }
    }
    pub fn hushed(&self) -> bool {
        self.hushed.load(SeqCst)
    }
    pub fn cant(&self) -> bool {
        self.cant.load(SeqCst) || self.refused()
    }
    pub fn also(&self, app: Option<String>) {
        *self.also.lock().unwrap_or_else(|e| e.into_inner()) = app;
        self.hurry.store(true, SeqCst);
    }
    /// Other apps that play now, those on a call first.
    pub fn others(&self) -> Vec<Other> {
        self.others.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn on(&self) -> bool {
        self.on.load(SeqCst)
    }
    pub fn refused(&self) -> bool {
        self.may.load(SeqCst) == 1
    }
    /// The app is playing something, silence included.
    pub fn playing(&self) -> bool {
        self.playing.load(SeqCst)
    }
}

/// Listens to one app until it is stopped, and to a second one if that is wanted. The Mac itself mixes the two.
pub struct Ear {
    stop: Arc<AtomicBool>,
    done: Receiver<()>,
    pub state: Arc<State>,
}

impl Ear {
    /// `None` when this Mac can't do it.
    pub fn new(pid: i32, app: &str, also: Option<String>, level: f32, sink: Arc<dyn Sink>) -> Option<Ear> {
        let h = hal()?;
        let (stop, state) = (Arc::new(AtomicBool::new(false)), Arc::new(State::default()));
        state.also(also);
        state.level(level);
        let (tx, done) = channel();
        let (s, st, app) = (stop.clone(), state.clone(), app.to_string());
        crate::util::in_background("listening", move || {
            guard("listening", || keep(h, pid, &app, &*sink, &s, &st));
            st.on.store(false, SeqCst);
            st.hushed.store(false, SeqCst);
            drop(sink);
            let _ = tx.send(());
        });
        Some(Ear { stop, done, state })
    }

    /// Hands on what is still there, then lets go. Doesn't wait for long, since macOS may still be waiting for
    /// an answer to its question.
    pub fn stop(self) {
        self.stop.store(true, SeqCst);
        let _ = self.done.recv_timeout(Duration::from_millis(400));
    }
}

fn allowed() -> i32 {
    match may_hear() {
        Some(May::Yes) => 0,
        Some(May::No) => 1,
        _ => 2,
    }
}

fn keep(h: &'static Hal, pid: i32, app: &str, sink: &dyn Sink, stop: &AtomicBool, st: &State) {
    let mut tap: Option<Tap> = None;
    let mut buf = (vec![], vec![]);
    let begun = sys::clock();
    let (mut look_at, mut not_before, mut tries) = (0i64, 0i64, 0u32);
    let (mut behind, mut may) = (false, allowed());
    st.may.store(may, SeqCst);
    // Calls so far, and when that number last grew.
    let mut calls = (0u64, begun);
    let (mut known, mut asked) = (HashMap::new(), begun);
    // Since when the app plays without a single sample other than silence.
    let mut mute: Option<i64> = None;
    // macOS won't play it for the person at a lower level, or won't keep the app quiet.
    let (mut dumb, mut open_ears, mut was_level) = (false, 0u32, 1f32);
    let mut opened = 0i64;
    while !stop.load(SeqCst) {
        let level = f32::from_bits(st.level.load(SeqCst));
        if let Some(t) = &mut tap {
            t.drain(sink, &mut buf);
            // Anew with each new wish for quiet.
            if (level < 1.0) != (was_level < 1.0) {
                (dumb, open_ears) = (false, 0);
            }
            dumb |= !t.speak(if dumb { 0.0 } else { level }, st.playing.load(Relaxed));
            was_level = level;
            if !st.loud.load(Relaxed) && buf.1.iter().any(|v| v.abs() > 1e-6) {
                st.loud.store(true, SeqCst);
                st.on.store(true, SeqCst);
            }
        }
        let now = sys::clock();
        if now >= look_at || st.hurry.swap(false, SeqCst) {
            look_at = now + if now - begun < 15_000 * MS || may != 0 { 250 } else { 1000 } * MS;
            objc2::rc::autoreleasepool(|_| {
                let was = may;
                if may != 0 || now - asked > 10_000 * MS {
                    (may, asked) = (allowed(), now);
                }
                st.may.store(may, SeqCst);
                look_round(h, &mut known);
                let also = st.also.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let mut apps = vec![(pid, app)];
                if let Some(a) = &also {
                    // Asked for anew each time, since it may be closed and opened again.
                    apps.push((pid_of(a), a));
                }
                let (of, playing) = players(h, &apps, &known);
                st.playing.store(playing, SeqCst);
                *st.others.lock().unwrap_or_else(|e| e.into_inner()) = others(h, &apps, &known);
                let n = tap.as_ref().map_or(0, |t| t.line.calls.load(Relaxed));
                if n != calls.0 || !playing {
                    calls = (n, now);
                }
                let dead = tap.is_some() && playing && now - calls.1 > 4_000 * MS;
                if dead {
                    log("the app plays, but nothing comes, so another way is tried");
                    behind = !behind;
                }
                // Never while it may be the older way that brings the sound: nobody knows whether that one
                // still hears an app that is kept quiet.
                let sure = st.loud.load(SeqCst) || may == 0 && mute.is_none_or(|m| now - m < 5_000 * MS);
                let hush = level < 1.0 && sure && open_ears < 2 && !(dumb && level > 0.0);
                let turned = tap.as_ref().is_some_and(|t| t.hush != hush);
                let stale = tap.as_ref().is_none_or(|t| t.of != of || t.output != h.output() || dead || (was != 0 && may == 0));
                // A press should be felt at once, but not start two taps in one blink.
                let turn = turned && now - opened > 120 * MS;
                if turned {
                    look_at = now + 60 * MS;
                }
                if of.is_empty() {
                    tap = None;
                } else if may != 1 && (stale && now >= not_before || turn) {
                    // The old one goes on until the new one runs.
                    match Tap::open(h, &of, behind, hush) {
                        Ok(mut t) => {
                            t.speak(level, playing);
                            if let Some(o) = &mut tap {
                                o.drain(sink, &mut buf);
                            }
                            tap = Some(t);
                            tries = 0;
                            opened = sys::clock();
                            // The next that is asked for so soon would be the same one again.
                            not_before = sys::clock() + 700 * MS;
                        }
                        Err((what, r)) if hush => {
                            log(&format!("the app can't be kept quiet, at {what}: {r}"));
                            open_ears += 1;
                            opened = sys::clock();
                            not_before = opened;
                        }
                        Err((what, r)) => {
                            log(&format!("no sound from the sound system, at {what}: {r}"));
                            tries += 1;
                            behind = !behind;
                            not_before = sys::clock() + [500, 1000, 3000, 10_000][tries.min(4) as usize - 1] * MS;
                        }
                    }
                    calls = (0, sys::clock());
                }
                st.hushed.store(tap.as_ref().is_some_and(|t| t.hush), SeqCst);
                st.cant.store(open_ears >= 2 || dumb && level > 0.0, SeqCst);
                let loud = st.loud.load(SeqCst);
                mute = if playing && !loud { mute.or(Some(now)) } else { None };
                // Allowed, and either it runs or there is nothing to hear yet. An app that plays on and on in
                // silence may just be a quiet call, but then the older way gets to listen too.
                let fine = may == 0 && tries < 2 && (tap.is_some() || of.is_empty()) && mute.is_none_or(|m| now - m < 5_000 * MS);
                st.on.store(may != 1 && (fine || loud && tap.is_some()), SeqCst);
            });
        }
        std::thread::sleep(Duration::from_millis(if tap.is_some() && st.playing.load(Relaxed) { 45 } else { 90 }));
    }
    if let Some(mut t) = tap {
        t.drain(sink, &mut buf);
        let (f, lost) = (t.line.form.load(Relaxed), t.line.ring.lost.load(Relaxed));
        log(&format!("listened: {} bits, {} buffer(s) with {} channel(s), {lost} samples lost", t.line.calls.load(Relaxed), f >> 32, f & 0xffff_ffff));
    }
}
