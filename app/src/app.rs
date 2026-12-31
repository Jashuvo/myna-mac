//! Myna itself: the sign in the menu bar, its menu, the shortcuts, and what happens when recordings begin and end.
use crate::kit::*;
use crate::recorder::{self, Finished, Order, Phase, Session, Why};
use crate::util::{data_dir, guard, in_background, log, on_main, on_main_after};
use crate::{check, guardian, join, panel, prefs, scribe, setup, sys, windows};
use myna_core::keys::Chord;
use myna_core::meet::Meets;
use myna_core::mp4::{self, mend, Mended};
use myna_core::names;
use myna_core::pen;
use myna_core::pick::{self, Offer, Target, Win};
use myna_core::settings::Settings;
use myna_core::words;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// How the last recording went, until the next one.
#[derive(Clone)]
pub struct Saved {
    pub title: String,
    pub files: Vec<PathBuf>,
    pub seconds: f64,
    pub bytes: u64,
    pub why: Why,
    /// Its last picture, small.
    pub picture: Option<crate::encode::Shot>,
    pub marks: u32,
    pub heard: bool,
}

#[derive(Default)]
struct State {
    settings: RefCell<Settings>,
    session: RefCell<Option<Arc<Session>>>,
    saved: RefCell<Option<Saved>>,
    chosen: RefCell<Option<Target>>,
    /// A second app whose sound goes into the next recording: its id and its name.
    also: RefCell<Option<(String, String)>>,
    /// The level it goes back to when it is no longer muted.
    before: Cell<f32>,
    status: OnceCell<Retained<NSStatusItem>>,
    delegate: OnceCell<Retained<Delegate>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    /// Looks for meetings that begin, while there is anywhere one could.
    lookout: RefCell<Option<Retained<NSTimer>>>,
    meets: RefCell<Meets>,
    /// Whether an app made for meetings is open.
    meeting_app: Cell<bool>,
    /// Until then the sign says that a moment was marked.
    marked: Cell<f64>,
    /// Picture of the menu bar sign when nothing is recorded.
    sign: OnceCell<Retained<NSImage>>,
    shown: RefCell<String>,
    quitting: Cell<bool>,
    /// A recording was saved, and nobody has looked at it yet.
    fresh: Cell<bool>,
    /// Shortcuts another app has already, by number.
    taken: RefCell<Vec<u32>>,
}

thread_local! {
    static STATE: State = State::default();
}

/// Apps by how recently they were in front, newest first.
static FRONT: Mutex<Vec<i32>> = Mutex::new(Vec::new());

fn state<R>(f: impl FnOnce(&State) -> R) -> R {
    STATE.with(f)
}

pub fn settings() -> Settings {
    state(|s| s.settings.borrow().clone())
}
fn settings_file() -> PathBuf {
    data_dir().join("settings")
}
pub fn change_settings(f: impl FnOnce(&mut Settings)) {
    let t = state(|s| {
        let mut s = s.settings.borrow_mut();
        f(&mut s);
        s.write()
    });
    let _ = std::fs::create_dir_all(data_dir());
    if let Err(e) = std::fs::write(settings_file(), t) {
        log(&format!("settings not kept: {:?}", e.kind()));
    }
}
pub fn remember_shy(app: &str) {
    change_settings(|s| {
        if !s.shy.iter().any(|a| a == app) {
            s.shy.push(app.into());
        }
    });
}

pub fn folder() -> PathBuf {
    let f = settings().folder;
    if f.is_empty() { scribe::usual_folder() } else { PathBuf::from(f) }
}

pub fn session() -> Option<Arc<Session>> {
    state(|s| s.session.borrow().clone())
}
pub fn saved() -> Option<Saved> {
    state(|s| s.saved.borrow().clone())
}
pub fn forget_saved() {
    state(|s| *s.saved.borrow_mut() = None);
}

/// Gives the recording just saved another name. Its parts keep their numbers.
pub fn rename_saved(title: &str) {
    let Some(mut x) = saved() else { return };
    let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    if title.trim().is_empty() || x.files.first().is_none_or(|f| stem(f) == title.trim()) {
        return;
    }
    for (i, f) in x.files.iter_mut().enumerate() {
        match pen::rename(f, &if i == 0 { title.to_string() } else { format!("{title} part {}", i + 1) }) {
            Ok(new) => *f = new,
            Err(e) => log(&format!("a recording keeps its name: {:?}", e.kind())),
        }
    }
    log("a recording got another name");
    state(|s| *s.saved.borrow_mut() = Some(x));
}

/// Into the Trash, where it can be taken out again.
pub fn trash(files: &[PathBuf]) -> bool {
    let all = files.iter().all(|f| NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&NSURL::fileURLWithPath(&s(&f.to_string_lossy())), None).is_ok());
    log(&format!("moved {} recording(s) to the Trash: {all}", files.len()));
    all
}

// ---- apps in front ------------------------------------------------------------------------------------------

pub fn own() -> i32 {
    std::process::id() as i32
}
fn note_front(pid: i32) {
    if pid == own() {
        return;
    }
    let mut f = FRONT.lock().unwrap_or_else(|e| e.into_inner());
    f.retain(|p| *p != pid);
    f.insert(0, pid);
    f.truncate(40);
}
pub fn fronts() -> Vec<i32> {
    FRONT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
/// The app that was in front most recently and is not this one. Finder when there is none.
pub fn lately(not: i32) -> Option<i32> {
    fronts().into_iter().find(|p| *p != not && sys::is_alive(*p)).or_else(|| NSRunningApplication::runningApplicationsWithBundleIdentifier(&s("com.apple.finder")).firstObject().map(|a| a.processIdentifier()))
}

// ---- what to record -----------------------------------------------------------------------------------------

pub fn offers() -> Vec<Offer> {
    pick::offers(&windows::list(None), own(), &fronts())
}

pub fn target(o: &Offer, fixed: bool) -> Target {
    Target { pid: o.pid, app: o.app.clone(), name: o.name.clone(), win: o.win, fixed }
}

/// The line in the list that is chosen: what the person picked while it is there, else a meeting, else the app
/// recorded last, else the one in front.
pub fn chosen(all: &[Offer]) -> Option<usize> {
    let c = state(|s| s.chosen.borrow().clone());
    if let Some(c) = c {
        let same = all.iter().position(|o| o.pid == c.pid && o.win == c.win).or_else(|| all.iter().position(|o| o.pid == c.pid));
        if same.is_some() {
            return same;
        }
        state(|s| *s.chosen.borrow_mut() = None);
    }
    let last = settings().last;
    all.iter().position(|o| o.meeting).or_else(|| all.iter().position(|o| o.app == last)).or(if all.is_empty() { None } else { Some(0) })
}
pub fn choose(t: Target) {
    state(|s| *s.chosen.borrow_mut() = Some(t));
}

/// The second app whose sound is taken: in the recording that runs, or else in the next one.
pub fn also() -> Option<(String, String)> {
    match session() {
        Some(s) => s.live().also,
        None => state(|s| s.also.borrow().clone()),
    }
}
pub fn set_also(a: Option<(String, String)>) {
    match session() {
        Some(s) => {
            s.order(Order::Also(a));
            on_main_after(150, panel::refresh);
        }
        None => {
            state(|s| *s.also.borrow_mut() = a);
            panel::refresh();
        }
    }
}

/// How loud the person hears what is recorded, from 0 to 1. Only while it is recorded.
pub fn set_level(l: f32) {
    let Some(s) = session() else { return };
    if l > 0.0 {
        state(|s| s.before.set(l));
    }
    s.set_level(l);
}
pub fn toggle_mute() {
    let Some(s) = session() else { return };
    // At the level it had before, unless it has never been turned up.
    let up = state(|s| s.before.get());
    set_level(if s.live().level > 0.0 { 0.0 } else if up > 0.0 { up } else { 1.0 });
    panel::refresh();
}

/// While recording, somebody has taken a call in another app.
pub fn call_began(app: String, name: String) {
    if session().is_some() && settings().calls {
        panel::offer_call(app, name);
    }
}

// ---- recording ----------------------------------------------------------------------------------------------

/// The sign goes back to the bird.
pub fn seen() {
    if state(|s| s.fresh.replace(false)) {
        show_sign();
    }
}

/// Starts with this one, as offered.
pub fn begin_with(t: Target, title: String) {
    if session().is_none() && sys::may_record() {
        start(t, title, None, None, 1);
    }
}

/// Starts with what is chosen in the panel.
pub fn begin() {
    if session().is_some() {
        return;
    }
    if !sys::may_record() {
        return setup::open();
    }
    let all = offers();
    let Some(i) = chosen(&all) else {
        return panel::say("There is no open window to record.");
    };
    let picked = state(|s| s.chosen.borrow().as_ref().is_some_and(|c| c.fixed && c.win == all[i].win));
    let also = also().filter(|a| a.0 != all[i].app);
    start(target(&all[i], picked && all[i].several), all[i].title.clone(), also, None, 1);
}

fn start(t: Target, title: String, also: Option<(String, String)>, level: Option<f32>, part: u32) {
    let app = t.app.clone();
    change_settings(|s| s.last = app);
    forget_saved();
    state(|s| s.fresh.set(false));
    check::rest();
    state(|s| s.meets.borrow_mut().know(t.pid, &t.app, crate::util::now()));
    let mut cfg = settings();
    // Without the permission there is nothing to hide with; the panel says so.
    cfg.hide &= sys::trusted();
    let level = level.unwrap_or(if cfg.hush { 0.0 } else { 1.0 });
    state(|s| s.before.set(level));
    let s = Session::start(t, title, also, level, cfg, part, finished);
    state(|st| *st.session.borrow_mut() = Some(s));
    watch(true);
    look_out();
    show_sign();
    panel::refresh();
}

pub fn stop(why: Why) {
    if let Some(s) = session() {
        s.order(Order::Stop(why));
        show_sign();
    }
}
pub fn toggle_pause() {
    if let Some(s) = session() {
        match s.live().phase {
            Phase::Running => s.order(Order::Pause),
            Phase::Paused => s.order(Order::Resume),
            _ => {}
        }
        on_main_after(130, || {
            show_sign();
            panel::refresh();
        });
    }
}

/// Marks this moment, so that it can be found in the player's list of chapters.
pub fn mark() {
    let Some(se) = session().filter(|s| matches!(s.live().phase, Phase::Running | Phase::Paused)) else { return };
    se.order(Order::Mark);
    state(|s| s.marked.set(uptime() + 1.4));
    show_sign();
    on_main_after(1450, show_sign);
    on_main_after(60, panel::refresh);
}
fn uptime() -> f64 {
    NSProcessInfo::processInfo().systemUptime()
}
pub fn toggle_record() {
    if session().is_some() { stop(Why::Asked) } else { begin() }
}

fn finished(f: Finished) {
    let s = state(|s| s.session.borrow_mut().take());
    drop(s);
    watch(false);
    state(|s| {
        let (mut m, now) = (s.meets.borrow_mut(), crate::util::now());
        m.still(&windows::list(None), now, i64::MAX);
        m.know(f.target.pid, &f.target.app, now);
    });
    look_out();
    // Once the last of it is gone, what it took goes back to macOS.
    on_main_after(1500, || {
        if session().is_none() {
            panel::rest();
            sys::relieve();
            log(&format!("at rest again with {:.0} MB", sys::my_usage().mb));
        }
    });
    on_main_after(30_000, || {
        if session().is_none() {
            sys::relieve();
            log(&format!("half a minute later {:.0} MB", sys::my_usage().mb));
        }
    });
    log(&format!("finished: {:?}", f.why));
    if let Why::NotStarted(code) = f.why {
        show_sign();
        let t = not_started(code, &f.target.name);
        if code == recorder::NOT_ALLOWED {
            setup::open();
        } else {
            panel::open();
        }
        panel::say(&t);
    } else {
        let seconds = f.written.seconds;
        let saved = Saved { title: f.title, files: f.written.files, seconds, bytes: f.written.bytes, why: f.why, picture: f.last, marks: f.marks, heard: f.heard };
        // A choice is for one recording. The next one starts with a meeting again if there is one, or the shortcut
        // would record what was picked hours ago while a call is on.
        state(|st| {
            *st.saved.borrow_mut() = Some(saved);
            *st.chosen.borrow_mut() = None;
            *st.also.borrow_mut() = None;
        });
        show_sign();
        if state(|s| s.quitting.get()) {
            NSApplication::sharedApplication(mtm()).replyToApplicationShouldTerminate(true);
            return;
        }
        // Nothing comes up over what the person is doing: the sign says it, and a click shows the rest. When it
        // ended by itself, the sign says so until somebody has looked.
        state(|s| s.fresh.set(true));
        show_sign();
        if matches!(f.why, Why::Asked | Why::AskedMac) {
            on_main_after(8000, seen);
        }
        if panel::is_open() {
            seen();
            panel::refresh();
        }
    }
    if state(|s| s.quitting.get()) {
        NSApplication::sharedApplication(mtm()).replyToApplicationShouldTerminate(true);
    }
}

fn not_started(code: i64, app: &str) -> String {
    match code {
        recorder::NO_WINDOW => format!("{app} has no window open to record."),
        recorder::NO_ROOM => "There is too little room on the disk. Myna needs at least 1.5 GB to begin.".into(),
        recorder::NO_FOLDER => "Nothing can be saved in the folder you chose. Pick another in Settings.".into(),
        recorder::NOT_ALLOWED => "macOS has not allowed Myna to record yet.".into(),
        c => format!("macOS would not start the recording (code {c}). Run the check in Set Up, then paste its report in a bug report."),
    }
}

/// Files that a crash or a power cut left unfinished get finished now, off to the side.
fn recover(revived: bool) {
    recorder::window_home();
    join::tidy();
    let cut = recorder::cut_short();
    let mut files: Vec<PathBuf> = cut.as_ref().map(|c| c.files.clone()).unwrap_or_default();
    for dir in [folder(), scribe::usual_folder()] {
        let Ok(d) = std::fs::read_dir(&dir) else { continue };
        for e in d.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.ends_with(&format!("{}.mp4", names::RUNNING)) && !files.contains(&e.path()) {
                files.push(e.path());
            }
        }
    }
    if !files.is_empty() {
        in_background("mending", move || {
            let mut done = vec![];
            let mut seconds = 0.0;
            for p in files {
                if let Some((p, s)) = mend_file(&p) {
                    done.push(p);
                    seconds += s;
                }
            }
            if done.is_empty() {
                return;
            }
            on_main(move || {
                if session().is_some() {
                    return;
                }
                let title = done[0].file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let bytes = done.iter().filter_map(|p| p.metadata().ok()).map(|m| m.len()).sum();
                state(|s| *s.saved.borrow_mut() = Some(Saved { title, files: done, seconds, bytes, why: Why::Quitting, picture: None, marks: 0, heard: true }));
                panel::refresh();
            });
        });
    }
    // Back after a crash in the middle of a recording: go on with it, in a second file.
    if let Some(c) = cut.filter(|c| revived && c.part < 20 && sys::is_alive(c.target.pid) && windows::app_of(c.target.pid).0 == c.target.app) {
        log("going on with the recording");
        on_main_after(600, move || start(c.target.clone(), c.title.clone(), c.also.clone(), Some(c.level), c.part + 1));
    }
}

fn mend_file(p: &Path) -> Option<(PathBuf, f64)> {
    let mut f = std::fs::File::options().read(true).write(true).open(p).ok()?;
    let r = mend(&mut f);
    log(&match &r {
        Ok(m) => format!("an unfinished recording: {m:?}"),
        Err(e) => format!("an unfinished recording could not be mended: {e}"),
    });
    drop(f);
    match r {
        Ok(Mended::Saved { seconds, .. }) => Some((scribe::christen(p), seconds)),
        Ok(Mended::Fine) => Some((scribe::christen(p), 0.0)),
        Err(_) => None,
    }
}

// ---- meetings that begin ------------------------------------------------------------------------------------

fn count_apps() {
    let any = NSWorkspace::sharedWorkspace().runningApplications().iter().any(|a| a.bundleIdentifier().is_some_and(|b| pick::is_meeting_app(&b.to_string())));
    state(|s| s.meeting_app.set(any));
}

/// Looks for meetings only while an app for them is open or a browser is in front, and not while recording.
/// The rest of the time nothing runs at all.
pub fn look_out() {
    let browser = || fronts().first().is_some_and(|p| pick::is_browser(&windows::app_of(*p).0));
    let on = settings().offer && session().is_none() && sys::may_record() && (state(|s| s.meeting_app.get()) || browser());
    let there = state(|s| s.lookout.borrow().is_some());
    if on == there {
        return;
    }
    if !on {
        if let Some(t) = state(|s| s.lookout.borrow_mut().take()) {
            t.invalidate();
        }
        return;
    }
    // Back at a browser after a while elsewhere, the call in it is most likely still the same.
    state(|s| s.meets.borrow_mut().still(&windows::list(None), crate::util::now(), 3_600_000));
    let b = block2::RcBlock::new(|_t: std::ptr::NonNull<NSTimer>| {
        guard("the lookout", any_meeting);
    });
    let t = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(3.0, true, &b) };
    t.setTolerance(1.0);
    state(|s| *s.lookout.borrow_mut() = Some(t));
}

fn any_meeting() {
    let ws = windows::list(None);
    let w: Option<Win> = state(|s| s.meets.borrow_mut().look(&ws, crate::util::now()).cloned());
    if let Some(w) = w {
        log("a meeting began, and Myna offers to record it");
        let t = Target { pid: w.pid, app: w.app.clone(), name: w.name.clone(), win: w.id, fixed: false };
        panel::offer(t, pick::title(&w));
    }
}

// ---- the sign in the menu bar -------------------------------------------------------------------------------

fn watch(on: bool) {
    let old = state(|s| s.timer.borrow_mut().take());
    if let Some(t) = old {
        t.invalidate();
    }
    if !on {
        return;
    }
    let b = block2::RcBlock::new(|_t: std::ptr::NonNull<NSTimer>| {
        guard("the sign", || {
            show_sign();
            if session().is_some() {
                watch(true);
            }
        });
    });
    // Once a second, just after the time has gone on to the next one.
    let ms = session().filter(|s| s.live().phase == Phase::Running).map_or(0, |s| s.elapsed() / 1_000_000 % 1000);
    let t = unsafe { NSTimer::timerWithTimeInterval_repeats_block((1020 - ms) as f64 / 1000.0, false, &b) };
    t.setTolerance(0.05);
    // Also while a menu is open.
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes) };
    state(|s| *s.timer.borrow_mut() = Some(t));
}

/// Brings the sign up to date: the bird at rest, a red dot and the time while recording.
pub fn show_sign() {
    let Some(b) = state(|s| s.status.get().and_then(|i| i.button(mtm()))) else { return };
    let live = session().map(|s| {
        let mut l = s.live();
        l.elapsed = s.elapsed();
        l
    });
    let marked = state(|s| s.marked.get()) > uptime();
    let (look, text, tip) = match &live {
        None if state(|s| s.fresh.get()) => ("saved", "Saved".into(), "Myna: recording saved".to_string()),
        None => ("idle", String::new(), "Myna".to_string()),
        Some(l) => {
            let t = words::clock(l.elapsed / 1_000_000_000);
            let warn = l.trouble.is_some();
            match l.phase {
                Phase::Paused => ("paused", t, format!("Myna: paused, {}", l.title)),
                Phase::Finishing => ("saving", "Saving…".into(), "Myna: saving".into()),
                _ if marked => ("marked", t, "Myna: this moment is marked".into()),
                _ if warn => ("warn", t, format!("Myna: recording {}, but something needs a look", l.title)),
                _ => ("on", t, format!("Myna: recording {}", l.title)),
            }
        }
    };
    let now = format!("{look}{text}");
    let was = state(|s| s.shown.replace(now.clone()));
    if was == now {
        return;
    }
    if !was.starts_with(look) || was.is_empty() {
        // The colours are in the pictures themselves. A tint on the button (contentTintColor) comes out black on
        // macOS 27, words and all, and black on a black menu bar is no sign at all.
        let own = |name: &str, or: &str, say: &str| {
            let i = own_picture(name).unwrap_or_else(|| symbol(or, say));
            i.setAccessibilityDescription(Some(&s(say)));
            i
        };
        let img = match look {
            "idle" => state(|s| s.sign.get().cloned()).unwrap_or_else(|| symbol(sign::DOT, "Myna")),
            "paused" => symbol("pause.circle.fill", "Paused"),
            "warn" => own("SignWarn", sign::WARN, "Recording, needs a look"),
            "saved" => symbol("checkmark.circle.fill", "Recording saved"),
            "marked" => own("SignMark", sign::MARK, "Moment marked"),
            "saving" => symbol(sign::DOT, "Saving"),
            _ => own("SignOn", sign::DOT_ON, "Recording"),
        };
        b.setImage(Some(&img));
        b.setImagePosition(if look == "idle" { NSCellImagePosition::ImageOnly } else { NSCellImagePosition::ImageLeading });
        b.setToolTip(Some(&s(&tip)));
    }
    b.setTitle(&s(&if text.is_empty() { String::new() } else { format!(" {text}") }));
}

/// Where the sign is on the screen, or nothing when macOS has put it out of sight.
pub fn sign_button() -> Option<Retained<NSStatusBarButton>> {
    let b = state(|s| s.status.get().and_then(|i| i.button(mtm())))?;
    let w = b.window()?;
    let f = w.frame();
    let on = NSScreen::screens(mtm()).iter().any(|s| {
        let a = s.frame();
        f.origin.x >= a.origin.x && f.origin.x + f.size.width <= a.origin.x + a.size.width + 1.0 && f.origin.y >= a.origin.y
    });
    (on && w.isVisible() && f.size.width > 4.0).then_some(b)
}

/// One of the pictures for the menu bar that come with Myna, in the colours it was drawn in.
fn own_picture(name: &str) -> Option<Retained<NSImage>> {
    let p = NSBundle::mainBundle().pathForResource_ofType(Some(&s(name)), Some(&s("png")))?;
    let i = NSImage::initWithContentsOfFile(<NSImage as objc2::AllocAnyThread>::alloc(), &p)?;
    i.setSize(size(18.0, 18.0));
    i.setTemplate(false);
    Some(i)
}

fn put_sign(d: &Delegate) {
    let i = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    i.setAutosaveName(Some(&s("Myna")));
    if let Some(img) = own_picture("MenuIcon") {
        img.setTemplate(true);
        state(|st| {
            let _ = st.sign.set(img);
        });
    }
    if let Some(b) = i.button(mtm()) {
        // Figures of one width, so the sign does not wobble as time goes by.
        b.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(NSFont::menuBarFontOfSize(0.0).pointSize(), unsafe { NSFontWeightRegular })));
        unsafe {
            b.setTarget(Some(d));
            b.setAction(Some(sel!(signPressed:)));
        }
        b.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
    }
    state(|st| {
        let _ = st.status.set(i);
    });
    show_sign();
}

fn shortcut_on(i: &NSMenuItem, c: Option<Chord>) {
    let Some((c, k)) = c.and_then(|c| Some((c, c.key()?))).filter(|(_, k)| k.chars().count() == 1) else { return };
    i.setKeyEquivalent(&s(&k.to_lowercase()));
    let all = [(c.cmd, NSEventModifierFlags::Command), (c.ctrl, NSEventModifierFlags::Control), (c.opt, NSEventModifierFlags::Option), (c.shift, NSEventModifierFlags::Shift)];
    i.setKeyEquivalentModifierMask(all.iter().filter(|a| a.0).fold(NSEventModifierFlags::empty(), |f, a| f | a.1));
}

/// Recordings in the folder, newest first.
pub fn recent(n: usize) -> Vec<PathBuf> {
    let Ok(d) = std::fs::read_dir(folder()) else { return vec![] };
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = d
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.ends_with(".mp4") && !n.contains(names::RUNNING) && !n.contains(names::JOINING) && !n.starts_with('.')
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(n).map(|x| x.1).collect()
}

fn menu() -> Retained<NSMenu> {
    let m = NSMenu::new(mtm());
    m.setAutoenablesItems(false);
    let cfg = settings();
    let line = || m.addItem(&NSMenuItem::separatorItem(mtm()));
    let icon = |i: &NSMenuItem, n: &str| i.setImage(Some(&symbol(n, "")));
    match session().map(|s| s.live()) {
        Some(l) => {
            let i = menu_item(&m, "Mark This Moment", mark);
            shortcut_on(&i, cfg.mark);
            icon(&i, sign::MARK);
            let i = menu_item(&m, "Stop Recording", || stop(Why::Asked));
            shortcut_on(&i, cfg.record);
            icon(&i, sign::STOP);
            let i = menu_item(&m, if l.phase == Phase::Paused { "Resume" } else { "Pause" }, toggle_pause);
            shortcut_on(&i, cfg.pause);
            icon(&i, if l.phase == Phase::Paused { sign::PLAY } else { sign::PAUSE });
            let away = l.hiding == recorder::Hiding::Yes;
            let i = menu_item(&m, if away { "Show Its Window" } else { "Hide Its Window" }, panel::toggle_hidden);
            shortcut_on(&i, cfg.tuck);
            icon(&i, if away { "eye" } else { sign::HIDE });
            let mute = l.level <= 0.0;
            let i = menu_item(&m, if mute { "Let Me Hear It Again" } else { "Mute It for Me" }, toggle_mute);
            shortcut_on(&i, cfg.mute);
            icon(&i, if mute { sign::SOUND } else { sign::MUTE });
        }
        None => {
            let all = offers();
            let what = chosen(&all).map(|i| all[i].title.clone());
            let i = menu_item(&m, &what.as_ref().map_or("Start Recording".into(), |t| format!("Record “{}”", short(t, 32))), begin);
            i.setEnabled(what.is_some());
            shortcut_on(&i, cfg.record);
            icon(&i, sign::DOT);
        }
    }
    line();
    let i = NSMenuItem::new(mtm());
    i.setTitle(&s("Recent Recordings"));
    icon(&i, sign::PAST);
    i.setSubmenu(Some(&recent_menu()));
    m.addItem(&i);
    if session().is_none() {
        icon(&menu_item(&m, "Add a Phone Recording…", || join::open(None)), sign::PHONE);
    }
    line();
    let i = menu_item(&m, "Settings…", prefs::open);
    i.setKeyEquivalent(&s(","));
    icon(&i, sign::GEAR);
    icon(&menu_item(&m, "Set Up and Check…", setup::open), "checkmark.seal");
    line();
    let i = menu_item(&m, "Quit Myna", || NSApplication::sharedApplication(mtm()).terminate(None));
    i.setKeyEquivalent(&s("q"));
    m
}

/// The newest recordings, with how long and how big each is. One press plays it.
pub fn recent_menu() -> Retained<NSMenu> {
    let m = NSMenu::new(mtm());
    m.setAutoenablesItems(false);
    let files = recent(8);
    if files.is_empty() {
        menu_item(&m, "No Recordings Yet", || {}).setEnabled(false);
    }
    for f in files {
        let n = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let bytes = f.metadata().map(|m| m.len()).unwrap_or(0);
        let long = std::fs::File::open(&f).and_then(|mut f| mp4::seconds(&mut f)).ok();
        let i = menu_item(&m, &short(&n, 56), move || {
            panel::close();
            open_file(&f);
        });
        i.setImage(Some(&symbol(sign::FILM, "")));
        subtitle(&i, &long.map_or(words::bytes(bytes), |s| format!("{}, {}", words::long(s), words::bytes(bytes))));
    }
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    if session().is_none() {
        let i = menu_item(&m, "Add a Phone Recording…", || {
            panel::close();
            join::open(None);
        });
        i.setImage(Some(&symbol(sign::PHONE, "")));
    }
    let i = menu_item(&m, "Show All in Finder", || {
        panel::close();
        open_folder();
    });
    i.setImage(Some(&symbol(sign::FOLDER, "")));
    m
}

/// No longer than `n` letters.
pub fn short(t: &str, n: usize) -> String {
    if t.chars().count() <= n { t.into() } else { t.chars().take(n - 1).collect::<String>().trim_end().to_string() + "…" }
}

pub fn open_file(p: &Path) {
    NSWorkspace::sharedWorkspace().openURL(&NSURL::fileURLWithPath(&s(&p.to_string_lossy())));
}
pub fn show_in_finder(files: &[PathBuf]) {
    let u: Vec<_> = files.iter().map(|p| NSURL::fileURLWithPath(&s(&p.to_string_lossy()))).collect();
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&u));
}
pub fn open_folder() {
    let f = folder();
    let _ = std::fs::create_dir_all(&f);
    open_file(&f);
}

// ---- shortcuts ----------------------------------------------------------------------------------------------

pub fn use_shortcuts() -> Vec<u32> {
    let c = settings();
    let t = sys::set_shortcuts(&[c.record, c.pause, c.tuck, c.mark, c.mute]);
    if !t.is_empty() {
        log(&format!("shortcuts another app has: {t:?}"));
    }
    state(|s| *s.taken.borrow_mut() = t.clone());
    t
}
pub fn taken_shortcuts() -> Vec<u32> {
    state(|s| s.taken.borrow().clone())
}
pub fn shortcut(n: u32) {
    match n {
        1 => toggle_record(),
        2 => toggle_pause(),
        3 => panel::toggle_hidden(),
        4 => mark(),
        5 => toggle_mute(),
        _ => {}
    }
}

// ---- the app ------------------------------------------------------------------------------------------------

pub fn to_front() {
    let a = NSApplication::sharedApplication(mtm());
    #[allow(deprecated)]
    a.activateIgnoringOtherApps(true);
}

/// While one of its windows is open, Myna is an ordinary app with a place in the Dock and among open windows.
/// Otherwise it is only the sign in the menu bar.
pub fn mind_windows() {
    let open = prefs::is_open() || setup::is_open() || panel::is_window() || join::is_open();
    let a = NSApplication::sharedApplication(mtm());
    let want = if open { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
    if a.activationPolicy() != want {
        a.setActivationPolicy(want);
        if !open {
            panel::give_back();
        }
    }
}

/// After a window has closed: it goes from memory too, not only from the screen.
fn window_closed(which: Option<&AnyObject>) {
    prefs::stop_choosing();
    if let Some(w) = which {
        panel::window_closed(w);
        join::window_closed(w);
    }
    on_main_after(500, || {
        prefs::let_go();
        setup::let_go();
        mind_windows();
        if session().is_none() && !panel::is_open() {
            sys::relieve();
        }
    });
}

/// Shows one of Myna's own windows.
pub fn bring_forward(w: &NSWindow) {
    NSApplication::sharedApplication(mtm()).setActivationPolicy(NSApplicationActivationPolicy::Regular);
    to_front();
    w.makeKeyAndOrderFront(None);
}

pub fn quit() {
    NSApplication::sharedApplication(mtm()).terminate(None);
}

/// Closes Myna and opens it again, which macOS wants after a permission is given.
pub fn restart() {
    let Some(b) = guardian::bundle() else { return };
    let _ = std::process::Command::new("/bin/sh").args(["-c", "while /bin/kill -0 \"$1\" 2>/dev/null; do /bin/sleep 0.2; done; exec /usr/bin/open \"$0\""]).arg(b).arg(std::process::id().to_string()).spawn();
    quit();
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaDelegate"]
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish(&self, _n: &NSNotification) {
            guard("the start", || self.launched());
        }
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _a: &NSApplication, _v: bool) -> bool {
            guard("opening again", || match () {
                // From the Dock, while one of its windows is open: that one.
                _ if panel::is_window() => panel::open_window(),
                _ if join::is_open() => join::open(None),
                _ if prefs::is_open() => prefs::open(),
                _ if setup::is_open() || !sys::may_record() || crate::tap::may_hear() == Some(crate::tap::May::Unasked) => setup::open(),
                _ => panel::open_window(),
            });
            false
        }
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _a: &NSApplication) -> NSApplicationTerminateReply {
            check::rest();
            if session().is_some() {
                // The recording is finished first; `finished` then lets Myna go.
                state(|s| s.quitting.set(true));
                stop(Why::Quitting);
                return NSApplicationTerminateReply::TerminateLater;
            }
            NSApplicationTerminateReply::TerminateNow
        }
        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _n: &NSNotification) {
            guardian::rest();
            log("closed");
        }
        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure(&self, _a: &NSApplication) -> bool {
            true
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, n: &NSNotification) {
            guard("closing a window", || window_closed(n.object().as_deref()));
        }
    }

    impl Delegate {
        #[unsafe(method(signPressed:))]
        fn sign_pressed(&self, _b: Option<&AnyObject>) {
            guard("the sign", || {
                let e = NSApplication::sharedApplication(mtm()).currentEvent();
                let other = e.is_some_and(|e| e.r#type() == NSEventType::RightMouseUp || e.modifierFlags().contains(NSEventModifierFlags::Control));
                if other {
                    panel::close();
                    let m = menu();
                    if let Some(i) = state(|s| s.status.get().cloned()) {
                        // With a menu of its own for the length of this one click, macOS puts it where it belongs.
                        i.setMenu(Some(&m));
                        if let Some(b) = i.button(mtm()) {
                            unsafe { b.performClick(None) };
                        }
                        i.setMenu(None);
                    }
                } else {
                    panel::toggle();
                }
            });
        }
        #[unsafe(method(appInFront:))]
        fn app_in_front(&self, n: &NSNotification) {
            guard("a change of app", || {
                if let Some(a) = app_in(n) {
                    let pid = a.processIdentifier();
                    if let Some(s) = session() {
                        s.order(Order::Front(pid));
                    }
                    note_front(pid);
                    look_out();
                }
            });
        }
        #[unsafe(method(appGone:))]
        fn app_gone(&self, n: &NSNotification) {
            guard("an app that quit", || {
                if let Some(a) = app_in(n) {
                    windows::forget(a.processIdentifier());
                }
                count_apps();
                look_out();
            });
        }
        #[unsafe(method(appHere:))]
        fn app_here(&self, _n: &NSNotification) {
            guard("an app that opened", || {
                count_apps();
                look_out();
            });
        }
        #[unsafe(method(appHidden:))]
        fn app_hidden(&self, n: &NSNotification) {
            guard("an app that was hidden", || {
                if let (Some(a), Some(s)) = (app_in(n), session()) {
                    if a.processIdentifier() == s.target.pid {
                        s.order(Order::Look);
                    }
                }
            });
        }
        #[unsafe(method(goingToSleep:))]
        fn going_to_sleep(&self, _n: &NSNotification) {
            if let Some(s) = session() {
                s.order(Order::Sleep);
            }
            log("the Mac goes to sleep");
        }
    }
);

fn app_in(n: &NSNotification) -> Option<Retained<NSRunningApplication>> {
    let u = n.userInfo()?;
    let a: Option<Retained<AnyObject>> = unsafe { msg_send![&u, objectForKey: NSWorkspaceApplicationKey] };
    a?.downcast::<NSRunningApplication>().ok()
}

/// Whether macOS opened Myna because the person logged in.
fn at_login() -> bool {
    let Some(e) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else { return false };
    let p: Option<Retained<NSAppleEventDescriptor>> = unsafe { msg_send![&e, paramDescriptorForKeyword: u32::from_be_bytes(*b"prdt")] };
    p.is_some_and(|p| p.enumCodeValue() == u32::from_be_bytes(*b"lgit"))
}

impl Delegate {
    fn launched(&self) {
        let revived = std::env::args().any(|a| a == "--revived");
        let quiet = at_login();
        guardian::stage("settings");
        let t = std::fs::read_to_string(settings_file()).unwrap_or_default();
        state(|s| *s.settings.borrow_mut() = Settings::read(&t));
        guardian::stage("the menu bar");
        put_sign(self);
        guard("the menu for typing", edit_menu);
        guardian::stage("shortcuts");
        use_shortcuts();
        guardian::stage("listening to macOS");
        self.listen();
        if let Some(p) = recorder::front_pid() {
            note_front(p);
        }
        count_apps();
        on_main_after(3000, look_out);
        guardian::watch(revived);
        guardian::started();
        log("started well");
        recover(revived);
        if revived || quiet {
            return;
        }
        if !sys::may_record() || !settings().met || crate::tap::may_hear() == Some(crate::tap::May::Unasked) {
            setup::open();
        } else {
            // The sign needs a moment to take its place.
            on_main_after(600, || {
                if session().is_none() {
                    panel::open();
                }
            });
        }
    }

    fn listen(&self) {
        let c = NSWorkspace::sharedWorkspace().notificationCenter();
        unsafe {
            for (n, what) in [
                (NSWorkspaceDidActivateApplicationNotification, sel!(appInFront:)),
                (NSWorkspaceDidTerminateApplicationNotification, sel!(appGone:)),
                (NSWorkspaceDidLaunchApplicationNotification, sel!(appHere:)),
                (NSWorkspaceDidHideApplicationNotification, sel!(appHidden:)),
                (NSWorkspaceWillSleepNotification, sel!(goingToSleep:)),
            ] {
                c.addObserver_selector_name_object(self, what, Some(n), None);
            }
        }
    }
}

/// Myna has no menus on the screen, but ⌘C, ⌘W and ⌘Q in its windows are looked up there.
fn edit_menu() {
    let m = mtm();
    let bar = NSMenu::new(m);
    let add = |title: &str, items: &[(&str, objc2::runtime::Sel, &str)]| {
        let sub = NSMenu::initWithTitle(NSMenu::alloc(m), &s(title));
        for (t, a, k) in items {
            let i = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(m), &s(t), Some(*a), &s(k)) };
            sub.addItem(&i);
        }
        if title == "Myna" {
            let i = menu_item(&sub, "Settings…", prefs::open);
            i.setKeyEquivalent(&s(","));
            let i = menu_item(&sub, "Set Up and Check…", setup::open);
            i.setImage(Some(&symbol("checkmark.seal", "")));
        }
        let i = NSMenuItem::new(m);
        i.setSubmenu(Some(&sub));
        bar.addItem(&i);
    };
    add("Myna", &[("Hide Myna", sel!(hide:), "h"), ("Quit Myna", sel!(terminate:), "q")]);
    add("Edit", &[("Cut", sel!(cut:), "x"), ("Copy", sel!(copy:), "c"), ("Paste", sel!(paste:), "v"), ("Select All", sel!(selectAll:), "a")]);
    add("Window", &[("Close", sel!(performClose:), "w"), ("Minimize", sel!(performMiniaturize:), "m")]);
    NSApplication::sharedApplication(m).setMainMenu(Some(&bar));
}

pub fn delegate() -> Option<Retained<Delegate>> {
    state(|s| s.delegate.get().cloned())
}

/// An error nothing caught. macOS ends the app after this; the line tells why.
extern "C" fn uncaught(e: *const AnyObject) {
    if let Some(e) = unsafe { e.as_ref() } {
        log(&format!("an error nobody caught: {}", format!("{e:?}").chars().take(400).collect::<String>()));
    }
}

pub fn run() {
    let m = MainThreadMarker::new().expect("starts on the main thread");
    if let Some(f) = sys::find::<extern "C" fn(extern "C" fn(*const AnyObject))>(c"NSSetUncaughtExceptionHandler") {
        f(uncaught);
    }
    guardian::stage("the app object");
    let app = NSApplication::sharedApplication(m);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let d = Delegate::alloc(m).set_ivars(());
    let d: Retained<Delegate> = unsafe { msg_send![super(d), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*d)));
    state(|s| {
        let _ = s.delegate.set(d.retain());
    });
    guardian::stage("the run loop");
    app.run();
}
