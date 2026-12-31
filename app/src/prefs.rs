//! Settings: one page of grouped rows.
use crate::app;
use crate::form::*;
use crate::kit::*;
use crate::util::{guard, on_main_after};
use crate::{login, setup, sys};
use myna_core::keys::Chord;
use myna_core::settings::Settings;
use myna_core::size::{self, Quality};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::MainThreadOnly;
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

const MARGIN: f64 = 20.0;

struct Win {
    win: Retained<NSWindow>,
    form: Form,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
    /// The shortcut that waits for its new keys.
    static CHOOSING: Cell<Option<usize>> = const { Cell::new(None) };
    static MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    static NOTE: RefCell<Option<(usize, String)>> = const { RefCell::new(None) };
}

fn win() -> Option<Retained<NSWindow>> {
    WIN.with(|w| w.borrow().as_ref().map(|w| w.win.clone()))
}
pub fn is_open() -> bool {
    win().is_some_and(|w| w.isVisible() || w.isMiniaturized())
}
/// Once closed, it need not stay in memory. It is made again in a few milliseconds.
pub fn let_go() {
    if !is_open() {
        let old = WIN.with(|w| w.borrow_mut().take());
        drop(old);
    }
}

/// An ordinary window with a page that scrolls when it has to.
pub fn window(title: &str, high: f64) -> (Retained<NSWindow>, Form) {
    let m = mtm();
    let w = WIDE + MARGIN * 2.0;
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
    let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(m), area(w, high), style, NSBackingStoreType::Buffered, false) };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&s(title));
    window.setTabbingMode(NSWindowTabbingMode::Disallowed);
    let v = plain(m);
    v.setFrame(area(w, high));
    v.setTranslatesAutoresizingMaskIntoConstraints(true);
    let form = Form::new();
    scrolled(&form, &v, MARGIN);
    window.setContentView(Some(&v));
    if let Some(d) = app::delegate() {
        window.setDelegate(Some(ProtocolObject::from_ref(&*d)));
    }
    window.center();
    (window, form)
}

/// As high as the page needs, up to what the screen has room for.
pub fn fit(w: &NSWindow, f: &Form) {
    f.view.layoutSubtreeIfNeeded();
    let need = f.view.fittingSize().height + MARGIN * 2.0;
    let most = w.screen().or_else(|| NSScreen::mainScreen(mtm())).map_or(700.0, |s| s.visibleFrame().size.height - 60.0);
    let z = size(WIDE + MARGIN * 2.0, need.min(most));
    let old = w.frame();
    w.setContentSize(z);
    // It grows downwards, so the title stays where it is.
    if w.isVisible() {
        let new = w.frame();
        w.setFrameOrigin(NSPoint::new(old.origin.x, old.origin.y + old.size.height - new.size.height));
    }
}

pub fn ready() -> bool {
    if win().is_none() {
        let (w, form) = window("Myna Settings", 560.0);
        WIN.with(|c| *c.borrow_mut() = Some(Win { win: w, form }));
    }
    fill();
    win().is_some()
}
pub fn content() -> Option<Retained<NSView>> {
    win().and_then(|w| w.contentView())
}

pub fn open() {
    if ready() {
        if let Some(w) = win() {
            app::bring_forward(&w);
        }
    }
}

fn change(f: impl FnOnce(&mut Settings)) {
    app::change_settings(f);
    // The control that was used belongs to the page, so the page is made again only after this press.
    on_main_after(30, || {
        if is_open() {
            fill();
        }
    });
}

fn an_hour(s: &Settings) -> String {
    let b = size::bits((1920, 1080), s.fps, s.quality, s.hevc) + size::SOUND_BITS;
    format!("An hour takes up to {:.1} GB, and a call with mostly still pictures much less.", b as f64 / 8.0 * 3600.0 / 1e9)
}

fn fill() {
    let Some((view, form)) = WIN.with(|w| w.borrow().as_ref().map(|w| (w.win.clone(), Form { view: w.form.view.clone() }))) else { return };
    let c = app::settings();
    guard("the settings", || {
        form.clear();
        let dir = app::folder();
        let name = dir.file_name().map_or("Recordings".into(), |n| n.to_string_lossy().to_string());
        let place = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm()), area(180.0, 24.0), false);
        place.setTranslatesAutoresizingMaskIntoConstraints(false);
        place.addItemWithTitle(&s(&app::short(&name, 24)));
        if let Some(i) = place.itemAtIndex(0) {
            let icon = NSWorkspace::sharedWorkspace().iconForFile(&s(&if dir.exists() { dir.clone() } else { crate::util::home().join("Movies") }.to_string_lossy()));
            icon.setSize(size(16.0, 16.0));
            i.setImage(Some(&icon));
        }
        if let Some(m) = place.menu() {
            m.addItem(&NSMenuItem::separatorItem(mtm()));
            place.addItemWithTitle(&s("Choose a Folder…"));
            if !c.folder.is_empty() {
                place.addItemWithTitle(&s("Back to Movies"));
            }
        }
        on(&place, |o| {
            let Some(p) = o.downcast_ref::<NSPopUpButton>() else { return };
            match p.titleOfSelectedItem().map(|t| t.to_string()).as_deref() {
                Some("Choose a Folder…") => {
                    if let Some(f) = pick_folder() {
                        app::change_settings(|s| s.folder = f);
                    }
                }
                Some("Back to Movies") => app::change_settings(|s| s.folder.clear()),
                _ => return,
            }
            on_main_after(30, fill);
        });
        let q = choice(&["Small", "Good", "Best"], Some(c.quality as usize), |i| change(|s| s.quality = [Quality::Small, Quality::Good, Quality::Best][i.min(2)]));
        let k = choice(&["Plays everywhere", "Smaller files"], Some(c.hevc as usize), |i| change(|s| s.hevc = i == 1));
        let f = choice(&["15 a second", "30 a second", "60 a second"], [15, 30, 60].iter().position(|f| *f == c.fps), |i| change(|s| s.fps = [15, 30, 60][i.min(2)]));
        let pointer = switch(c.pointer, |v| change(|s| s.pointer = v));
        form.group(
            "Recordings",
            &[
                &row("Save in", "", Some(&place)),
                &row("Quality", "", Some(&q)),
                &row("Kind of file", if c.hevc { "MP4 with HEVC. Older Windows players may need an add-on." } else { "MP4 with H.264, for any player." }, Some(&k)),
                &row("Pictures", "", Some(&f)),
                &row("Show the pointer", "When it is over the window.", Some(&pointer)),
            ],
            &an_hour(&c),
        );
        let hide = switch(c.hide && sys::trusted(), |v| {
            if v && !sys::trusted() {
                on_main_after(30, fill);
                return setup::open();
            }
            change(|s| s.hide = v);
        });
        let hush = switch(c.hush, |v| change(|s| s.hush = v));
        let ends = switch(c.ends, |v| change(|s| s.ends = v));
        let offer = switch(c.offer, |v| {
            change(|s| s.offer = v);
            app::look_out();
        });
        let calls = switch(c.calls, |v| change(|s| s.calls = v));
        form.group(
            "Meetings",
            &[
                &row("Offer to record when a meeting starts", "In Zoom, Teams, Webex and FaceTime, or Google Meet in a browser.", Some(&offer)),
                &row("Offer to add a call in another app", "When you take a WhatsApp call on this Mac while recording Zoom, its sound can go into the same recording.", Some(&calls)),
                &row("Stop when the meeting is over", "After a minute with neither its window nor sound.", Some(&ends)),
                &row("Mute the app for me at the start", "You don't hear it, and the recording keeps its full sound. You can turn it up at any time.", Some(&hush)),
                &row("Hide the window at the start", "It leaves the screen and is still recorded. Click the app in the Dock to get it back.", Some(&hide)),
            ],
            "",
        );
        let taken = app::taken_shortcuts();
        let mut rows = vec![];
        for (i, (name, c)) in [("Record and stop", c.record), ("Pause and resume", c.pause), ("Hide and show the window", c.tuck), ("Mark a moment", c.mark), ("Mute it for me", c.mute)].into_iter().enumerate() {
            let waiting = CHOOSING.get() == Some(i);
            let note = NOTE.with(|n| n.borrow().clone()).filter(|n| n.0 == i).map(|n| n.1);
            let more = match note {
                Some(n) => n,
                None if waiting => "Press the new keys. Esc keeps the old ones, Delete leaves it without.".into(),
                None if c.is_some() && taken.contains(&(i as u32 + 1)) => "Another app has these keys. Choose others.".into(),
                None => String::new(),
            };
            let b = button(&if waiting { "Press keys…".into() } else { c.map_or("None".to_string(), |c| c.show()) }, move || if CHOOSING.get() == Some(i) { stop_choosing() } else { choose(i) });
            b.widthAnchor().constraintGreaterThanOrEqualToConstant(90.0).setActive(true);
            rows.push(row(name, &more, Some(&b)));
        }
        let r: Vec<&NSView> = rows.iter().map(|r| &**r).collect();
        form.group("Shortcuts", &r, "They work in every app.");
        let l = switch(login::is_on(), |v| {
            login::set(v);
            on_main_after(300, || {
                if is_open() {
                    fill();
                }
            });
        });
        let set = button("Set Up and Check…", setup::open);
        form.group("Myna", &[&row("Open at login", "Then the shortcuts always work.", Some(&l)), &row("Permissions and self-check", "", Some(&set))], &format!("Version {}", crate::util::VERSION));
        fit(&view, &form);
    });
}

fn pick_folder() -> Option<String> {
    let p = NSOpenPanel::openPanel(mtm());
    p.setCanChooseFiles(false);
    p.setCanChooseDirectories(true);
    p.setCanCreateDirectories(true);
    p.setAllowsMultipleSelection(false);
    p.setMessage(Some(&s("Choose where recordings are saved.")));
    p.setPrompt(Some(&s("Save Here")));
    app::to_front();
    if p.runModal() != NSModalResponseOK {
        return None;
    }
    p.URL().and_then(|u| u.path()).map(|p| p.to_string())
}

// ---- choosing keys ------------------------------------------------------------------------------------------

/// The next keys pressed in this window are the new shortcut. Meanwhile the old ones rest.
fn choose(i: usize) {
    stop_choosing();
    CHOOSING.set(Some(i));
    NOTE.with(|n| *n.borrow_mut() = None);
    sys::set_shortcuts(&[]);
    let see = block2::RcBlock::new(|e: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { e.as_ref() };
        if win().is_none_or(|w| ev.windowNumber() != w.windowNumber()) {
            return e.as_ptr();
        }
        guard("choosing keys", || chosen(ev));
        std::ptr::null_mut()
    });
    let m = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &see) };
    MONITOR.with(|c| *c.borrow_mut() = m);
    on_main_after(10, fill);
}

pub fn stop_choosing() {
    if let Some(m) = MONITOR.with(|c| c.borrow_mut().take()) {
        unsafe { NSEvent::removeMonitor(&m) };
    }
    if CHOOSING.take().is_some() {
        app::use_shortcuts();
        on_main_after(10, || {
            if is_open() {
                fill();
            }
        });
    }
}

fn chosen(e: &NSEvent) {
    let Some(i) = CHOOSING.get() else { return };
    if e.isARepeat() {
        return;
    }
    let f = e.modifierFlags();
    let has = |m| f.contains(m);
    let c = Chord { code: e.keyCode(), ctrl: has(NSEventModifierFlags::Control), opt: has(NSEventModifierFlags::Option), shift: has(NSEventModifierFlags::Shift), cmd: has(NSEventModifierFlags::Command) };
    let bare = !(c.ctrl || c.opt || c.shift || c.cmd);
    if bare && c.code == 53 {
        return stop_choosing();
    }
    let new = if bare && c.code == 51 { None } else { Some(c) };
    let old = app::settings();
    let all = [old.record, old.pause, old.tuck, old.mark, old.mute];
    let trouble = new.and_then(|c| c.trouble().map(String::from).or_else(|| all.iter().enumerate().any(|(j, o)| j != i && *o == Some(c)).then(|| format!("{} already does something else here.", c.show()))));
    let mut trouble = trouble;
    if trouble.is_none() {
        let put = |s: &mut Settings, k: Option<Chord>| *[&mut s.record, &mut s.pause, &mut s.tuck, &mut s.mark, &mut s.mute][i] = k;
        app::change_settings(|s| put(s, new));
        if app::use_shortcuts().contains(&(i as u32 + 1)) {
            app::change_settings(|s| put(s, all[i]));
            sys::set_shortcuts(&[]);
            trouble = Some("Another app has these keys. Press others.".into());
        }
    }
    match trouble {
        Some(t) => {
            NOTE.with(|n| *n.borrow_mut() = Some((i, t)));
            on_main_after(10, fill);
        }
        None => {
            NOTE.with(|n| *n.borrow_mut() = None);
            stop_choosing();
        }
    }
}
