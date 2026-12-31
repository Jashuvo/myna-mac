//! The windows on this Mac, as macOS lists them.
use crate::hide_hands::screens_now;
use myna_core::hide::Area;
use myna_core::pick::Win;
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::*;
use std::collections::HashMap;
use std::sync::Mutex;

static NAMES: Mutex<Option<HashMap<i32, (String, String)>>> = Mutex::new(None);

/// An app's own id and its name.
pub fn app_of(pid: i32) -> (String, String) {
    let mut g = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_default();
    if m.len() > 300 {
        m.clear();
    }
    m.entry(pid)
        .or_insert_with(|| {
            let a = NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
            let id = a.as_ref().and_then(|a| a.bundleIdentifier()).map(|s| s.to_string()).unwrap_or_default();
            let name = a.as_ref().and_then(|a| a.localizedName()).map(|s| s.to_string()).unwrap_or_default();
            (id, name)
        })
        .clone()
}
/// Numbers are used again for other programs after a while.
pub fn forget(pid: i32) {
    if let Some(m) = NAMES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(&pid);
    }
}

type Dict = CFDictionary<CFString, CFType>;

fn num(d: &Dict, k: &CFString) -> Option<f64> {
    d.get(k)?.downcast::<CFNumber>().ok()?.as_f64()
}
fn text(d: &Dict, k: &CFString) -> String {
    d.get(k).and_then(|t| t.downcast::<CFString>().ok()).map(|t| t.to_string()).unwrap_or_default()
}

/// All ordinary windows, front to back, or only one app's.
pub fn list(of: Option<i32>) -> Vec<Win> {
    let Some(a) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionAll | CGWindowListOption::ExcludeDesktopElements, 0) else { return vec![] };
    let a: CFRetained<CFArray<Dict>> = unsafe { CFRetained::cast_unchecked(a) };
    let mut out = vec![];
    for d in a.iter() {
        unsafe {
            let Some(pid) = num(&d, kCGWindowOwnerPID).map(|p| p as i32) else { continue };
            if of.is_some_and(|o| o != pid) {
                continue;
            }
            let layer = num(&d, kCGWindowLayer).unwrap_or(0.0) as i32;
            // Zoom's floating picture lies a little higher than ordinary windows. Menus and the Dock lie far above.
            if !(0..=8).contains(&layer) || num(&d, kCGWindowAlpha).is_some_and(|a| a <= 0.01) {
                continue;
            }
            let mut r = CGRect::ZERO;
            let ok = d.get(kCGWindowBounds).and_then(|b| b.downcast::<CFDictionary>().ok()).is_some_and(|b| CGRectMakeWithDictionaryRepresentation(Some(&b), &mut r));
            if !ok || r.size.width < 60.0 || r.size.height < 40.0 {
                continue;
            }
            let (app, name) = app_of(pid);
            out.push(Win {
                id: num(&d, kCGWindowNumber).unwrap_or(0.0) as u32,
                pid,
                name: if name.is_empty() { text(&d, kCGWindowOwnerName) } else { name },
                app,
                title: text(&d, kCGWindowName),
                x: r.origin.x,
                y: r.origin.y,
                w: r.size.width,
                h: r.size.height,
                layer,
                on_screen: d.get(kCGWindowIsOnscreen).and_then(|b| b.downcast::<CFBoolean>().ok()).is_some_and(|b| b.as_bool()),
            });
        }
    }
    out
}

/// The screen a window is mostly on: its area, and its size in real pixels.
pub fn screen_of(w: &Win) -> (Area, (f64, f64)) {
    let a = Area::new(w.x, w.y, w.w, w.h);
    let all = screens_now();
    let best = all.iter().max_by(|p, q| a.shared(&p.0).total_cmp(&a.shared(&q.0))).copied();
    best.map_or((Area::new(0.0, 0.0, 1920.0, 1080.0), (1920.0, 1080.0)), |(s, k)| (s, (s.w * k, s.h * k)))
}
