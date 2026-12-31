//! Moving one window of another app, with the Accessibility permission. Only public calls.
use crate::util::log;
use myna_core::hide::{Area, Hands};
use myna_core::pick::Win;
use objc2::rc::Retained;
use objc2_app_kit::NSRunningApplication;
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFArray, CFBoolean, CFRetained, CFString, CFType, CGPoint, CGSize};
use objc2_core_graphics::*;
use std::ptr::NonNull;

/// Every screen, with `y` counting down from the top of the main one, and how many pixels make a point.
pub fn screens_now() -> Vec<(Area, f64)> {
    let mut ids = [0u32; 16];
    let mut n = 0;
    if unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut n) } != CGError::Success {
        return vec![];
    }
    ids[..n as usize]
        .iter()
        .map(|id| {
            let r = CGDisplayBounds(*id);
            let px = CGDisplayCopyDisplayMode(*id).map_or(0, |m| CGDisplayMode::pixel_width(Some(&m)));
            let k = if px > 0 && r.size.width > 0.0 { (px as f64 / r.size.width).clamp(1.0, 3.0) } else { 1.0 };
            (Area::new(r.origin.x, r.origin.y, r.size.width, r.size.height), k)
        })
        .collect()
}

fn get(e: &AXUIElement, name: &'static str) -> Option<CFRetained<CFType>> {
    let mut v: *const CFType = std::ptr::null();
    let r = unsafe { e.copy_attribute_value(&CFString::from_static_str(name), NonNull::from(&mut v)) };
    if r != AXError::Success {
        return None;
    }
    NonNull::new(v as *mut CFType).map(|v| unsafe { CFRetained::from_raw(v) })
}
fn yes(e: &AXUIElement, name: &'static str) -> bool {
    get(e, name).and_then(|v| v.downcast::<CFBoolean>().ok()).is_some_and(|b| b.as_bool())
}
fn set(e: &AXUIElement, name: &'static str, v: &CFType) -> bool {
    unsafe { e.set_attribute_value(&CFString::from_static_str(name), v) == AXError::Success }
}
fn area(e: &AXUIElement) -> Option<Area> {
    let (mut p, mut z) = (CGPoint::ZERO, CGSize::ZERO);
    let (a, b) = (get(e, "AXPosition")?.downcast::<AXValue>().ok()?, get(e, "AXSize")?.downcast::<AXValue>().ok()?);
    let ok = unsafe { a.value(AXValueType::CGPoint, NonNull::from(&mut p).cast()) && b.value(AXValueType::CGSize, NonNull::from(&mut z).cast()) };
    ok.then(|| Area::new(p.x, p.y, z.width, z.height))
}

fn app(pid: i32) -> CFRetained<AXUIElement> {
    let a = unsafe { AXUIElement::new_application(pid) };
    // An app that is busy must not hold Myna up for long.
    unsafe { a.set_messaging_timeout(0.8) };
    a
}
fn windows(a: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    let Some(l) = get(a, "AXWindows").and_then(|v| v.downcast::<CFArray>().ok()) else { return vec![] };
    let l: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(l) };
    l.iter().filter_map(|w| w.downcast::<AXUIElement>().ok()).collect()
}

/// Every window of an app that answers, with its place.
pub fn places(pid: i32) -> Vec<(Area, Grip)> {
    let a = app(pid);
    windows(&a).into_iter().filter_map(|w| Some((area(&w)?, Grip { app: a.clone(), win: w, run: NSRunningApplication::runningApplicationWithProcessIdentifier(pid) }))).collect()
}

/// Makes an app the one in front. Works also while Myna itself is not, which macOS no longer allows otherwise.
pub fn bring_front(pid: i32) -> bool {
    set(&app(pid), "AXFrontmost", CFBoolean::new(true).as_ref())
}

/// A hold on one window of another app.
pub struct Grip {
    app: CFRetained<AXUIElement>,
    win: CFRetained<AXUIElement>,
    run: Option<Retained<NSRunningApplication>>,
}

impl Grip {
    /// macOS has no public way from a window in its list to the one Accessibility knows. Place, size and title
    /// together tell them apart.
    pub fn on(w: &Win) -> Option<Grip> {
        let a = app(w.pid);
        let all = windows(&a);
        let n = all.len();
        let mut best: Option<(i32, CFRetained<AXUIElement>)> = None;
        for e in all {
            let Some(p) = area(&e) else { continue };
            let title = get(&e, "AXTitle").and_then(|t| t.downcast::<CFString>().ok()).map(|t| t.to_string()).unwrap_or_default();
            let same = |x: f64, y: f64| (x - y).abs() <= 3.0;
            let mut points = 0;
            points += if same(p.x, w.x) && same(p.y, w.y) { 3 } else { 0 };
            points += if same(p.w, w.w) && same(p.h, w.h) { 3 } else { 0 };
            points += if !w.title.is_empty() && title == w.title { 4 } else { 0 };
            if points >= 4 && best.as_ref().is_none_or(|b| points > b.0) {
                best = Some((points, e));
            }
        }
        if best.is_none() {
            log(&format!("no hold on the window: the app shows {n} to Accessibility"));
        }
        best.map(|(_, win)| Grip { app: a, win, run: NSRunningApplication::runningApplicationWithProcessIdentifier(w.pid) })
    }
    /// In front of the app's other windows.
    pub fn raise(&self) {
        let _ = unsafe { self.win.perform_action(&CFString::from_static_str("AXRaise")) };
    }
}

impl Hands for Grip {
    fn place(&mut self) -> Option<Area> {
        area(&self.win)
    }
    fn put(&mut self, x: f64, y: f64) -> bool {
        let mut p = CGPoint { x, y };
        let Some(v) = (unsafe { AXValue::new(AXValueType::CGPoint, NonNull::from(&mut p).cast()) }) else { return false };
        set(&self.win, "AXPosition", v.as_ref())
    }
    fn minimized(&mut self) -> bool {
        yes(&self.win, "AXMinimized")
    }
    fn unminimize(&mut self) {
        set(&self.win, "AXMinimized", CFBoolean::new(false).as_ref());
    }
    fn hidden(&mut self) -> bool {
        self.run.as_ref().is_some_and(|r| r.isHidden())
    }
    fn unhide(&mut self) {
        if !set(&self.app, "AXHidden", CFBoolean::new(false).as_ref()) {
            if let Some(r) = &self.run {
                r.unhide();
            }
        }
    }
    fn full_screen(&mut self) -> bool {
        yes(&self.win, "AXFullScreen")
    }
    fn screens(&mut self) -> Vec<Area> {
        screens_now().into_iter().map(|s| s.0).collect()
    }
    fn wait(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}
