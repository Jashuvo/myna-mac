//! The few plain C calls into macOS that have no ready-made binding, and facts about this Mac.
use myna_core::keys::Chord;
use myna_core::names::When;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::NSProcessInfo;
use std::cell::{Cell, RefCell};
use std::ffi::{c_void, CStr, CString};
use std::path::Path;
use std::ptr::null_mut;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrustedWithOptions(options: Option<&CFDictionary>) -> bool;
    static kAXTrustedCheckOptionPrompt: &'static CFString;
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct HotKeyId {
    signature: u32,
    id: u32,
}
#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(target: *mut c_void, handler: extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32, n: usize, list: *const EventTypeSpec, data: *mut c_void, out: *mut *mut c_void) -> i32;
    fn RegisterEventHotKey(code: u32, mods: u32, id: HotKeyId, target: *mut c_void, options: u32, out: *mut *mut c_void) -> i32;
    fn UnregisterEventHotKey(key: *mut c_void) -> i32;
    fn GetEventParameter(e: *mut c_void, name: u32, kind: u32, actual: *mut u32, size: usize, actual_size: *mut usize, out: *mut c_void) -> i32;
}

extern "C" {
    fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut c_void;
    fn dlsym(from: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
    fn proc_pid_rusage(pid: i32, flavor: i32, out: *mut Usage) -> i32;
    fn kill(pid: i32, what: i32) -> i32;
    fn clock_gettime_nsec_np(which: i32) -> u64;
    fn time(t: *mut i64) -> i64;
    fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    #[cfg_attr(target_arch = "x86_64", link_name = "statfs$INODE64")]
    fn statfs(path: *const std::ffi::c_char, out: *mut StatFs) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    rest: [i64; 6],
}

#[repr(C)]
struct StatFs {
    bsize: u32,
    iosize: i32,
    blocks: u64,
    bfree: u64,
    bavail: u64,
    /// The rest is names and flags, 2168 bytes in all; with room to spare.
    rest: [u64; 300],
}

#[repr(C)]
#[derive(Default)]
struct Usage {
    uuid: [u8; 16],
    user: u64,
    system: u64,
    idle_wakeups: u64,
    interrupt_wakeups: u64,
    pageins: u64,
    wired: u64,
    resident: u64,
    footprint: u64,
    started: u64,
    ended: u64,
    /// Never filled in; room in case macOS ever writes more than it says.
    spare: [[u64; 10]; 4],
}

/// The clock macOS stamps pictures and sound with, in nanoseconds. It stands still while the Mac sleeps.
pub fn clock() -> i64 {
    unsafe { clock_gettime_nsec_np(8) as i64 }
}

pub fn is_alive(pid: i32) -> bool {
    unsafe { kill(pid, 0) == 0 }
}

pub fn wall_clock() -> When {
    let (mut t, mut m) = (0i64, Tm::default());
    unsafe {
        time(&mut t);
        localtime_r(&t, &mut m);
    }
    When { year: m.year + 1900, month: m.mon as u32 + 1, day: m.mday as u32, hour: m.hour as u32, minute: m.min as u32 }
}

/// A time on this Mac's clock on the wall, in seconds since 1970.
pub fn since_1970(w: &myna_core::join::Wall) -> Option<i64> {
    let f = find::<unsafe extern "C" fn(*mut Tm) -> i64>(c"mktime")?;
    // -1 in the third of the smaller numbers that follow: macOS works out by itself whether it is summer time.
    let mut m = Tm { sec: w.second as i32, min: w.minute as i32, hour: w.hour as i32, mday: w.day as i32, mon: w.month as i32 - 1, year: w.year - 1900, rest: [0, 0xFFFF_FFFF, 0, 0, 0, 0] };
    Some(unsafe { f(&mut m) }).filter(|t| *t > 0)
}

/// Bytes that can still be written where this folder is.
pub fn free_space(p: &Path) -> Option<u64> {
    let c = CString::new(p.to_string_lossy().as_bytes()).ok()?;
    let mut s = StatFs { bsize: 0, iosize: 0, blocks: 0, bfree: 0, bavail: 0, rest: [0; 300] };
    (unsafe { statfs(c.as_ptr(), &mut s) } == 0 && s.bsize > 0).then(|| s.bavail * s.bsize as u64)
}

// ---- permissions --------------------------------------------------------------------------------------------

pub fn trusted() -> bool {
    unsafe { AXIsProcessTrustedWithOptions(None) }
}
/// Has macOS put Myna in its list and show its own question.
pub fn ask_for_trust() -> bool {
    let d = unsafe { CFDictionary::from_slices(&[kAXTrustedCheckOptionPrompt], &[CFBoolean::new(true)]) };
    unsafe { AXIsProcessTrustedWithOptions(Some(d.as_opaque())) }
}
pub fn may_record() -> bool {
    CGPreflightScreenCaptureAccess()
}
pub fn ask_to_record() -> bool {
    CGRequestScreenCaptureAccess()
}

pub fn os_version() -> (i64, i64, i64) {
    let v = NSProcessInfo::processInfo().operatingSystemVersion();
    (v.majorVersion as i64, v.minorVersion as i64, v.patchVersion as i64)
}

/// The macOS this app says it was made for, which decides the look macOS gives it. Read back from macOS.
pub fn made_for() -> Option<String> {
    let v = find::<extern "C" fn() -> u32>(c"dyld_get_program_sdk_version")?();
    (v > 0).then(|| format!("{}.{}", v >> 16, v >> 8 & 0xFF))
}

/// Looks a function of macOS up by name while running, for those Myna can do without.
pub fn find<T: Copy>(name: &CStr) -> Option<T> {
    assert!(std::mem::size_of::<T>() == std::mem::size_of::<*mut c_void>());
    let f = unsafe { dlsym(-2isize as *mut c_void, name.as_ptr()) };
    (!f.is_null()).then(|| unsafe { std::mem::transmute_copy(&f) })
}

/// Loads a part of macOS that only some moments need.
pub fn load(path: &str) {
    if let Ok(c) = CString::new(path) {
        unsafe { dlopen(c.as_ptr(), 1) };
    }
}

/// A fact macOS keeps under a name, such as hw.model.
pub fn fact(name: &CStr) -> Option<String> {
    type Ask = extern "C" fn(*const std::ffi::c_char, *mut c_void, *mut usize, *const c_void, usize) -> i32;
    let ask: Ask = find(c"sysctlbyname")?;
    let (mut b, mut n) = ([0u8; 256], 255usize);
    (ask(name.as_ptr(), b.as_mut_ptr().cast(), &mut n, std::ptr::null(), 0) == 0).then(|| String::from_utf8_lossy(&b[..n.min(255)]).trim_end_matches('\0').to_string())
}

// ---- shortcuts ----------------------------------------------------------------------------------------------

const CMD: u32 = 1 << 8;
const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;

thread_local! {
    static HANDLER: Cell<bool> = const { Cell::new(false) };
    static KEYS: RefCell<Vec<*mut c_void>> = const { RefCell::new(vec![]) };
}

extern "C" fn pressed(_: *mut c_void, e: *mut c_void, _: *mut c_void) -> i32 {
    let mut id = HotKeyId::default();
    // The number the shortcut was given below.
    let r = unsafe { GetEventParameter(e, u32::from_be_bytes(*b"----"), u32::from_be_bytes(*b"hkid"), null_mut(), size_of::<HotKeyId>(), null_mut(), (&raw mut id).cast()) };
    if r == 0 {
        crate::util::guard("shortcut", || crate::app::shortcut(id.id));
    }
    0
}

/// Uses these shortcuts from now on, numbered from 1. This way of listening needs no permission. Gives back
/// the numbers of those another app has already. Main thread only.
pub fn set_shortcuts(keys: &[Option<Chord>]) -> Vec<u32> {
    const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
    unsafe {
        let target = GetApplicationEventTarget();
        if !HANDLER.replace(true) {
            let spec = EventTypeSpec { class: KEYBOARD, kind: 5 };
            let mut h = null_mut();
            let r = InstallEventHandler(target, pressed, 1, &spec, null_mut(), &mut h);
            if r != 0 {
                HANDLER.set(false);
                crate::util::log(&format!("no shortcuts: {r}"));
                return (1..=keys.len() as u32).collect();
            }
        }
        for k in KEYS.take() {
            UnregisterEventHotKey(k);
        }
        let (mut got, mut taken) = (vec![], vec![]);
        for (i, c) in keys.iter().enumerate() {
            let Some(c) = c else { continue };
            let m = [(c.cmd, CMD), (c.shift, SHIFT), (c.opt, OPTION), (c.ctrl, CONTROL)].iter().filter(|m| m.0).map(|m| m.1).sum();
            let mut k = null_mut();
            let r = RegisterEventHotKey(c.code as u32, m, HotKeyId { signature: u32::from_be_bytes(*b"Myna"), id: i as u32 + 1 }, target, 0, &mut k);
            if r == 0 && !k.is_null() {
                got.push(k);
            } else {
                taken.push(i as u32 + 1);
            }
        }
        KEYS.set(got);
        taken
    }
}

// ---- what a program uses ------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct Used {
    /// Memory as Activity Monitor counts it.
    pub mb: f64,
    /// Processor time since it began, in milliseconds.
    pub ms: f64,
    /// How often it woke the processor.
    pub wakes: u64,
}

impl Used {
    /// What was used since `then`, `secs` ago: percent of one processor core, and wake-ups a second.
    pub fn since(&self, then: &Used, secs: f64) -> (f64, f64) {
        let secs = secs.max(0.001);
        ((self.ms - then.ms) / 10.0 / secs, self.wakes.saturating_sub(then.wakes) as f64 / secs)
    }
}

pub fn usage(pid: i32) -> Option<Used> {
    let mut u = Usage::default();
    if unsafe { proc_pid_rusage(pid, 0, &mut u) } != 0 {
        return None;
    }
    // Processor time is in ticks of the chip's own clock: on Apple chips one is about 42 nanoseconds.
    #[repr(C)]
    #[derive(Default)]
    struct Base {
        n: u32,
        d: u32,
    }
    let mut b = Base::default();
    if let Some(f) = find::<extern "C" fn(*mut Base) -> i32>(c"mach_timebase_info") {
        f(&mut b);
    }
    let k = if b.d > 0 { b.n as f64 / b.d as f64 } else { 1.0 };
    Some(Used { mb: u.footprint as f64 / 1_048_576.0, ms: (u.user + u.system) as f64 * k / 1e6, wakes: u.idle_wakeups + u.interrupt_wakeups })
}
pub fn my_usage() -> Used {
    usage(std::process::id() as i32).unwrap_or_default()
}

/// Gives memory back to macOS that was freed but is still held on to, so that a finished recording leaves
/// nothing behind.
pub fn relieve() {
    if let Some(f) = find::<extern "C" fn(*mut c_void, usize) -> usize>(c"malloc_zone_pressure_relief") {
        f(null_mut(), 0);
    }
}
