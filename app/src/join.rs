//! The window that puts a phone's recording into one of Myna's: both sounds as waves above each other, a
//! picture to check them by, and one press to save them as one file. The first recording stays as it is.
use crate::encode::Ears;
use crate::kit::*;
use crate::util::{data_dir, guard, in_background, log, on_main};
use crate::{app, av, form, sys};
use myna_core::join::{self, By, Loud, Source, Stamps};
use myna_core::mp4::{self, Resound, Sound};
use myna_core::{names, size, words};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

const WIDE: f64 = 600.0;
const HIGH: f64 = 338.0;
const LANE: f64 = 34.0;
const EDGE: f64 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// No phone recording yet.
    Empty,
    Busy,
    /// Both are there and can be moved.
    Fit,
    Saving,
    Done,
}

struct Job {
    step: Step,
    film: Option<PathBuf>,
    /// The person chose the recording, so no other one is looked for.
    chosen: bool,
    phone: Option<PathBuf>,
    a: Arc<Loud>,
    b: Arc<Loud>,
    long: f64,
    /// Where the phone's sound begins in the recording, in seconds.
    off: f64,
    by: By,
    own: bool,
    said: String,
    done: Option<PathBuf>,
}
impl Default for Job {
    fn default() -> Job {
        Job { step: Step::Empty, film: None, chosen: false, phone: None, a: Arc::default(), b: Arc::default(), long: 0.0, off: 0.0, by: By::Nothing, own: true, said: String::new(), done: None }
    }
}

struct Win {
    win: Retained<NSWindow>,
    films: Retained<NSPopUpButton>,
    pick: Retained<NSButton>,
    /// Where the picture is shown.
    screen: Retained<NSView>,
    over: Retained<NSTextField>,
    pick2: Retained<NSButton>,
    strip: Retained<Strip>,
    play: Retained<NSButton>,
    time: Retained<NSTextField>,
    nudge: Retained<NSSegmentedControl>,
    about: Retained<NSTextField>,
    own: Retained<NSSwitch>,
    save: Retained<NSButton>,
    files: RefCell<Vec<PathBuf>>,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
    static JOB: RefCell<Job> = RefCell::default();
    static PLAYER: RefCell<Option<av::Player>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
    static HELD: Cell<Option<(f64, f64)>> = const { Cell::new(None) };
}
/// Which round of work is the newest. What an older one brings is left alone.
static ROUND: AtomicU32 = AtomicU32::new(0);

fn w<R>(f: impl FnOnce(&Win) -> R) -> Option<R> {
    WIN.with(|c| c.borrow().as_ref().map(f))
}
fn j<R>(f: impl FnOnce(&mut Job) -> R) -> R {
    JOB.with(|c| f(&mut c.borrow_mut()))
}
fn name(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

pub fn is_open() -> bool {
    w(|w| w.win.isVisible() || w.win.isMiniaturized()).unwrap_or(false)
}

/// Opens the window for this recording, or for the one that fits the phone's best.
pub fn open(film: Option<PathBuf>) {
    crate::panel::close();
    if w(|_| ()).is_none() && guard("the window for joining", make).is_none() {
        return;
    }
    if film.is_some() {
        ROUND.fetch_add(1, SeqCst);
        let_player_go();
        j(|j| *j = Job { chosen: film.is_some(), film, ..Default::default() });
    }
    list_films();
    show();
    if let Some(win) = w(|w| w.win.clone()) {
        app::bring_forward(&win);
    }
}

/// One of Myna's windows is closing. When it is this one, nothing of it stays in memory.
pub fn window_closed(which: &AnyObject) {
    if !w(|w| std::ptr::eq(Retained::as_ptr(&w.win).cast(), which)).unwrap_or(false) {
        return;
    }
    if let Some(t) = TIMER.with(|t| t.borrow_mut().take()) {
        t.invalidate();
    }
    let_player_go();
    // Saving goes on to its end; it has all it needs.
    if j(|j| j.step) != Step::Saving {
        ROUND.fetch_add(1, SeqCst);
    }
    crate::util::on_main_after(400, || {
        if !is_open() {
            let old = WIN.with(|c| c.borrow_mut().take());
            drop(old);
            j(|j| *j = Job::default());
        }
    });
}

fn let_player_go() {
    let old = PLAYER.with(|p| p.borrow_mut().take());
    drop(old);
}

// ---- the window ---------------------------------------------------------------------------------------------

fn make() {
    let m = mtm();
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
    let win = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(m), area(WIDE + EDGE * 2.0, 600.0), style, NSBackingStoreType::Buffered, false) };
    unsafe { win.setReleasedWhenClosed(false) };
    win.setTitle(&s("Add a Phone Recording"));
    win.setTabbingMode(NSWindowTabbingMode::Disallowed);
    let (view, parts) = build();
    win.setContentView(Some(&view));
    view.layoutSubtreeIfNeeded();
    win.setContentSize(view.fittingSize());
    if let Some(d) = app::delegate() {
        win.setDelegate(Some(ProtocolObject::from_ref(&*d)));
    }
    win.center();
    WIN.with(|c| *c.borrow_mut() = Some(parts(win)));
}

/// Everything in the window, and what makes it one once there is a window for it.
fn build() -> (Retained<NSView>, impl FnOnce(Retained<NSWindow>) -> Win) {
    let m = mtm();
    let page = stack(true, 12.0, &[]);
    wide(&page, WIDE);
    let full = |v: &NSView| {
        page.addArrangedSubview(v);
        v.widthAnchor().constraintEqualToAnchor(&page.widthAnchor()).setActive(true);
    };
    let films = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(m), area(300.0, 24.0), false);
    films.setTranslatesAutoresizingMaskIntoConstraints(false);
    films.setAccessibilityLabel(Some(&s("Recording")));
    films.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    films.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    on(&films, |o| {
        let i = o.downcast_ref::<NSPopUpButton>().map_or(-1, |p| p.indexOfSelectedItem());
        if let Some(f) = w(|w| w.files.borrow().get(i.max(0) as usize).cloned()).flatten() {
            j(|j| (j.film, j.chosen) = (Some(f), true));
            match j(|j| j.phone.clone()) {
                Some(p) => take(p),
                None => show(),
            }
        }
    });
    let pick = button("Other Phone File…", choose);
    let head = stack(false, 10.0, &[&films, &pick]);
    full(&head);

    let (stage, screen) = make_stage();
    let over = prose("", Style::Body, Ink::Second, WIDE - 120.0);
    over.setAlignment(NSTextAlignment::Center);
    let pick2 = button("Choose File…", choose);
    let words = stack(true, 12.0, &[&over, &pick2]);
    words.setAlignment(NSLayoutAttribute::CenterX);
    center(&words, &stage);
    middle(&words, &stage);
    full(&stage);

    let strip = Strip::make();
    tall(&strip, LANE * 2.0 + 6.0);
    full(&strip);

    let play = button("Play", || {
        PLAYER.with(|p| {
            if let Some(p) = &*p.borrow() {
                p.play(!p.on());
            }
        });
        tick();
        // It may take a moment to get going.
        crate::util::on_main_after(250, tick);
    });
    play.setImage(Some(&symbol(sign::PLAY, "")));
    play.setImagePosition(NSCellImagePosition::ImageLeading);
    play.setImageHugsTitle(true);
    wide(&play, 84.0);
    let time = label("", Style::Callout, Ink::Second);
    time.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(12.0, unsafe { NSFontWeightRegular })));
    let labels: Vec<_> = ["◀ 5 s", "◀ 1 s", "◀ 0.1 s", "0.1 s ▶", "1 s ▶", "5 s ▶"].iter().map(|t| s(t)).collect();
    let nudge = unsafe { NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(&NSArray::from_retained_slice(&labels), NSSegmentSwitchTracking::Momentary, None, None, m) };
    nudge.setTranslatesAutoresizingMaskIntoConstraints(false);
    nudge.setAccessibilityLabel(Some(&s("Move the phone's sound")));
    on(&nudge, |o| {
        let i = o.downcast_ref::<NSSegmentedControl>().map_or(-1, |c| c.selectedSegment());
        if let Some(by) = [-5.0, -1.0, -0.1, 0.1, 1.0, 5.0].get(i.max(0) as usize) {
            moved(j(|j| j.off) + by, true);
        }
    });
    let row = plain(m);
    left(&play, &row, 0.0);
    middle(&play, &row);
    middle(&time, &row);
    after(&time, &play, 10.0);
    right(&nudge, &row, 0.0);
    middle(&nudge, &row);
    clear_of(&nudge, &time, 10.0);
    tall(&row, 28.0);
    full(&row);

    let about = prose("", Style::Callout, Ink::Second, WIDE);
    full(&about);
    // Room for two lines, so that nothing jumps when the words change.
    about.heightAnchor().constraintGreaterThanOrEqualToConstant(34.0).setActive(true);

    let own = form::switch(true, |v| {
        j(|j| j.own = v);
        refit();
    });
    own.setAccessibilityLabel(Some(&s("Keep the recording's own sound")));
    let t = label("Keep the recording's own sound too", Style::Body, Ink::First);
    let save = button("Save as One File", save);
    save.setKeyEquivalent(&s("\r"));
    let row = plain(m);
    left(&own, &row, 0.0);
    middle(&own, &row);
    middle(&t, &row);
    after(&t, &own, 8.0);
    right(&save, &row, 0.0);
    middle(&save, &row);
    clear_of(&save, &t, 10.0);
    tall(&row, 28.0);
    full(&row);

    let v: Retained<NSView> = Retained::into_super(Drop::make());
    pin(&page, &v, EDGE - 4.0, EDGE, EDGE, EDGE);
    (v, move |win| Win { win, films, pick, screen, over, pick2, strip, play, time, nudge, about, own, save, files: RefCell::default() })
}

/// A rounded place, and in it a view of its own for the picture.
fn make_stage() -> (Retained<NSView>, Retained<NSView>) {
    let (v, _) = filled(10.0);
    v.setWantsLayer(true);
    if let Some(l) = v.layer() {
        l.setCornerRadius(10.0);
        l.setMasksToBounds(true);
    }
    tall(&v, HIGH);
    let screen = plain(mtm());
    screen.setWantsLayer(true);
    pin(&screen, &v, 0.0, 0.0, 0.0, 0.0);
    (v, screen)
}

fn list_films() {
    let mut files = app::recent(20);
    let film = j(|j| {
        if j.film.as_ref().is_none_or(|f| !f.exists()) {
            (j.film, j.chosen) = (files.first().cloned(), false);
        }
        j.film.clone()
    });
    if let Some(f) = film.as_ref().filter(|f| !files.contains(f)) {
        files.insert(0, f.clone());
    }
    w(|w| {
        w.films.removeAllItems();
        let Some(m) = w.films.menu() else { return };
        for f in &files {
            // Straight into the menu, since two of one name would become one the other way.
            let i = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm()), &s(&app::short(&name(f), 60)), None, &s("")) };
            i.setImage(Some(&symbol(sign::FILM, "")));
            m.addItem(&i);
        }
        if let Some(i) = film.as_ref().and_then(|f| files.iter().position(|x| x == f)) {
            w.films.selectItemAtIndex(i as NSInteger);
        }
        w.films.setEnabled(!files.is_empty());
        *w.files.borrow_mut() = files;
    });
}

fn how(by: By) -> &'static str {
    match by {
        By::Sound => "Lined up by the sounds that are in both.",
        By::Name | By::Clock => "Lined up by the clock, so it can be a second or two off.",
        By::Nothing => "The file doesn't tell when it was recorded.",
    }
}

/// Brings the window up to date.
fn show() {
    let (step, off, by, said, film, done) = j(|j| (j.step, j.off, j.by, j.said.clone(), j.film.clone(), j.done.clone()));
    w(|w| {
        let fit = matches!(step, Step::Fit | Step::Done);
        let words = match step {
            _ if film.is_none() => "There is no recording yet. Record a meeting first, then add the phone's sound to it here.".to_string(),
            Step::Empty if !said.is_empty() => said.clone(),
            Step::Empty => "Drop the phone's recording here. A sound file or a screen recording will do.".into(),
            Step::Busy => said.clone(),
            _ => String::new(),
        };
        set_text(&w.over, &words);
        w.over.setHidden(words.is_empty());
        w.pick2.setHidden(step != Step::Empty || film.is_none());
        w.pick.setHidden(!fit);
        w.films.setEnabled(film.is_some() && !matches!(step, Step::Busy | Step::Saving));
        w.play.setEnabled(fit);
        w.nudge.setEnabled(step == Step::Fit);
        w.own.setEnabled(step == Step::Fit);
        let about = match step {
            Step::Empty | Step::Busy => "Myna finds out when it was recorded and puts it at the right moment. You can move it before you save.".to_string(),
            Step::Fit => {
                let at = if off < -0.05 { format!("It starts {} before the recording.", short_time(-off)) } else { format!("It starts at {}.", short_time(off)) };
                format!("{} {at} If voices and picture don't fit, drag the blue wave or use the arrows.", how(by))
            }
            Step::Saving => said.clone(),
            Step::Done => format!("Saved as “{}”. The first recording is still there too.", done.as_ref().map(|d| name(d)).unwrap_or_default()),
        };
        set_text(&w.about, &about);
        let t = if step == Step::Done { "Show in Finder" } else { "Save as One File" };
        if w.save.title().to_string() != t {
            w.save.setTitle(&s(t));
        }
        w.save.setEnabled(fit);
    });
    draw_strip();
    tick();
}

fn short_time(secs: f64) -> String {
    let tenths = (secs * 10.0).round() as i64;
    format!("{}.{}", words::clock(tenths / 10), tenths % 10)
}

fn draw_strip() {
    let (a, b, long, off) = j(|j| (j.a.clone(), j.b.clone(), j.long, j.off));
    let now = PLAYER.with(|p| p.borrow().as_ref().map_or(0.0, |p| p.now()));
    w(|w| {
        *w.strip.ivars().borrow_mut() = Drawn { a, b, long, off, now };
        w.strip.setNeedsDisplay(true);
    });
}

/// The time, and where the picture is. Several times a second while it plays.
fn tick() {
    let (on, now, long) = PLAYER.with(|p| p.borrow().as_ref().map_or((false, 0.0, 0.0), |p| (p.on(), p.now(), p.long)));
    w(|w| {
        set_text(&w.time, &if long > 0.0 { format!("{} of {}", words::clock(now as i64), words::clock(long as i64)) } else { String::new() });
        let t = if on { "Pause" } else { "Play" };
        if w.play.title().to_string() != t {
            w.play.setTitle(&s(t));
            w.play.setImage(Some(&symbol(if on { sign::PAUSE } else { sign::PLAY }, "")));
        }
        let was = w.strip.ivars().borrow().now;
        if (was - now).abs() > 0.02 {
            w.strip.ivars().borrow_mut().now = now;
            w.strip.setNeedsDisplay(true);
        }
    });
    let runs = TIMER.with(|t| t.borrow().is_some());
    if on && !runs {
        let b = block2::RcBlock::new(|_t: std::ptr::NonNull<NSTimer>| {
            guard("the picture's time", tick);
        });
        let t = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.1, true, &b) };
        t.setTolerance(0.03);
        TIMER.with(|c| *c.borrow_mut() = Some(t));
    } else if !on && runs {
        if let Some(t) = TIMER.with(|t| t.borrow_mut().take()) {
            t.invalidate();
        }
    }
}

// ---- the phone's file ---------------------------------------------------------------------------------------

fn choose() {
    let p = NSOpenPanel::openPanel(mtm());
    p.setCanChooseFiles(true);
    p.setCanChooseDirectories(false);
    p.setAllowsMultipleSelection(false);
    p.setMessage(Some(&s("Choose the phone's recording of the call.")));
    sys::load("/System/Library/Frameworks/UniformTypeIdentifiers.framework/Versions/A/UniformTypeIdentifiers");
    if let Some(c) = AnyClass::get(c"UTType") {
        let of = |k: &str| -> Option<Retained<AnyObject>> { unsafe { msg_send![c, typeWithIdentifier: &*s(k)] } };
        let all: Vec<_> = ["public.audio", "public.movie"].iter().filter_map(|k| of(k)).collect();
        if all.len() == 2 {
            let () = unsafe { msg_send![&p, setAllowedContentTypes: &*NSArray::from_retained_slice(&all)] };
        }
    }
    app::to_front();
    if p.runModal() == NSModalResponseOK {
        if let Some(f) = p.URL().and_then(|u| u.path()) {
            take(PathBuf::from(f.to_string()));
        }
    }
}

/// When a recording of Myna's began, in seconds since 1970, and how long it plays.
fn film_time(p: &Path) -> Option<(f64, f64)> {
    let (at, long) = mp4::when(&mut std::fs::File::open(p).ok()?).ok()?;
    let made = p.metadata().ok()?.created().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64());
    // The disk knows it to a fraction of a second, unless the file was copied since.
    Some((made.filter(|m| (*m - at as f64 - 0.5).abs() < 1.6).unwrap_or(at as f64 + 0.5), long))
}

fn stamps(p: &Path) -> Stamps {
    let n = name(p);
    let changed = p.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64());
    let inside = std::fs::File::open(p).ok().and_then(|mut f| mp4::stamp(&mut f)).map(|t| t as f64);
    Stamps { name: join::time_in(&n).and_then(|t| sys::since_1970(&t)).map(|t| t as f64), sent: ["WhatsApp ", "audio_", "video_", "voice_"].iter().any(|x| n.starts_with(x)), inside, changed }
}

/// How loud a file is over time.
pub fn listen(p: &Path) -> Loud {
    let (mut l, mut buf) = (Loud::default(), vec![]);
    if let Some(mut r) = av::Reader::open(p) {
        loop {
            buf.clear();
            let more = r.more(&mut buf);
            l.push(&buf);
            if !more {
                break;
            }
        }
    }
    l
}

/// The phone's recording is this file.
pub fn take(phone: PathBuf) {
    if matches!(j(|j| j.step), Step::Saving) {
        return;
    }
    // One of Myna's own is the recording to add to.
    if mp4::when(&mut match std::fs::File::open(&phone) { Ok(f) => f, Err(_) => return say_no("Myna can't open that file.") }).is_ok() && phone.parent() == Some(&app::folder()) {
        j(|j| (j.film, j.chosen) = (Some(phone), true));
        list_films();
        return match j(|j| j.phone.clone()) {
            Some(p) => take(p),
            None => show(),
        };
    }
    let round = ROUND.fetch_add(1, SeqCst) + 1;
    let_player_go();
    let (film, chosen) = j(|j| {
        (j.step, j.phone, j.said) = (Step::Busy, Some(phone.clone()), "Listening to both…".into());
        (j.a, j.b, j.long, j.done) = (Arc::default(), Arc::default(), 0.0, None);
        (j.film.clone(), j.chosen)
    });
    show();
    let Some(film) = film else { return say_no("There is no recording yet.") };
    let others = if chosen { vec![] } else { app::recent(60) };
    in_background("listening to both", move || {
        let r = guard("listening to both", || {
            let long = av::sound_in(&phone).ok_or("There is no sound in that file that macOS can play. An M4A, MP3 or MP4 will do.")?;
            let st = stamps(&phone);
            // The recording that ran while the phone recorded.
            let film = others
                .into_iter()
                .filter_map(|f| {
                    let (at, l) = film_time(&f)?;
                    let b = join::began((at, l), long, &st)?.0;
                    Some(((at + l).min(b + long) - at.max(b), f))
                })
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map_or(film, |x| x.1);
            let rec = film_time(&film).ok_or("Myna can't read that recording.")?;
            let f = film.clone();
            let t = std::thread::spawn(move || objc2::rc::autoreleasepool(|_| guard("listening to the recording", || listen(&f)).unwrap_or_default()));
            let b = listen(&phone);
            let a = t.join().unwrap_or_default();
            if b.samples == 0 {
                return Err("macOS can't play the sound in that file. An M4A, MP3 or MP4 will do.");
            }
            let guess = join::began(rec, b.seconds(), &st);
            let (off, by) = join::line_up(&a, &b, guess);
            log(&format!("a phone recording of {:.0} s for one of {:.0} s, lined up by {by:?} (name {}, inside {}), {:.1} s in, {}", b.seconds(), rec.1, st.name.is_some(), st.inside.is_some(), off, if b.any() { "with sound" } else { "silent" }));
            Ok((film, a, b, rec.1, off, by))
        });
        on_main(move || {
            if ROUND.load(SeqCst) != round || !is_open() {
                return;
            }
            match r {
                Some(Ok((film, a, b, long, off, by))) => {
                    // So far apart that the two would never sound together: the beginning is as good a place as any.
                    let (off, by) = if off >= long || off + b.seconds() <= 0.0 { (0.0, By::Nothing) } else { (off, by) };
                    j(|j| {
                        (j.film, j.a, j.b, j.long, j.off, j.by) = (Some(film), Arc::new(a), Arc::new(b), long, off, by);
                        (j.step, j.said) = (Step::Fit, String::new());
                    });
                    list_films();
                    preview();
                    show();
                }
                Some(Err(t)) => say_no(t),
                None => say_no("macOS could not read that file."),
            }
        });
    });
}

fn say_no(t: &str) {
    j(|j| (j.step, j.phone, j.said) = (Step::Empty, None, t.into()));
    show();
}

// ---- fitting them together ----------------------------------------------------------------------------------

fn preview() {
    let (film, phone, off, own) = j(|j| (j.film.clone(), j.phone.clone(), j.off, j.own));
    let (Some(film), Some(phone)) = (film, phone) else { return };
    let Some(p) = av::Player::new(&film, &phone) else { return log("no preview on this Mac") };
    w(|w| {
        if let Some(l) = w.screen.layer() {
            p.place(w.screen.bounds());
            l.addSublayer(&p.layer);
        }
    });
    p.set(off, own);
    // A little before the phone's sound begins, which is where one can tell.
    p.seek((off - 1.0).max(0.0));
    PLAYER.with(|c| *c.borrow_mut() = Some(p));
}

fn refit() {
    let (off, own) = j(|j| (j.off, j.own));
    PLAYER.with(|p| {
        if let Some(p) = &*p.borrow() {
            p.set(off, own);
        }
    });
}

/// Moves the phone's sound there. `rest`: the person has let go of it.
fn moved(off: f64, rest: bool) {
    if j(|j| j.step) != Step::Fit {
        return;
    }
    j(|j| j.off = ((off * 100.0).round() / 100.0).clamp((1.0 - j.b.seconds()).min(0.0), (j.long - 1.0).max(0.0)));
    if rest {
        refit();
    }
    show();
}

fn seek(to: f64) {
    PLAYER.with(|p| {
        if let Some(p) = &*p.borrow() {
            p.seek(to);
        }
    });
    tick();
}

// ---- saving -------------------------------------------------------------------------------------------------

fn note() -> PathBuf {
    data_dir().join("adding-sound")
}
/// Takes away half a copy that a crash left behind. What it was made of is all still there.
pub fn tidy() {
    let Ok(t) = std::fs::read_to_string(note()) else { return };
    let p = PathBuf::from(t.trim_end_matches('\n'));
    if p.to_string_lossy().ends_with(&format!("{}.mp4", names::JOINING)) {
        let _ = std::fs::remove_file(&p);
    }
    let _ = std::fs::remove_file(note());
}

/// Writes one file with the recording's pictures and both sounds. Gives back where it is.
pub fn write(film: &Path, phone: &Path, off: f64, own: bool, gain: f32, tell: &mut dyn FnMut(f64)) -> Result<PathBuf, String> {
    let dir = film.parent().ok_or("no folder")?;
    let stem = name(film);
    // A second round on one that has a phone's sound already keeps its name short.
    let stem = stem.strip_suffix(" with phone sound").unwrap_or(&stem);
    let base = names::free(&format!("{stem} with phone sound"), |n| dir.join(n).exists());
    let tmp = dir.join(format!("{base}{}.mp4", names::JOINING));
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(note(), format!("{}\n", tmp.display()));
    let r = (|| {
        // On a Mac's own disk this takes no time and no room: both files share what is the same.
        std::fs::copy(film, &tmp).map_err(|e| format!("copying: {:?}", e.kind()))?;
        let f = std::fs::File::options().read(true).write(true).open(&tmp).map_err(|e| format!("opening: {:?}", e.kind()))?;
        let mut ears = Ears::new(size::SOUND_BITS).map_err(|c| format!("encoder {c}"))?;
        let mut new = Resound::new(f, &Sound { rate: 48_000, channels: 2, lead: ears.lead, bits_per_second: size::SOUND_BITS }).map_err(|e| e.to_string())?;
        let mut a = if own { av::Reader::open(film) } else { None };
        let mut b = av::Reader::open(phone).ok_or("the phone's file")?;
        let long = new.samples();
        let (mut bad, mut told) = (None, 0.0);
        join::mix(long, (off * 48_000.0).round() as i64, a.as_mut().map(|a| a as &mut dyn Source), (&mut b, gain), &mut |s, part| {
            ears.push(s, &mut |p| {
                if let Err(e) = new.sound(p) {
                    bad = Some(format!("writing: {:?}", e.kind()));
                }
            });
            if part - told >= 0.01 {
                told = part;
                tell(part);
            }
            bad.is_none()
        });
        ears.finish(&mut |p| {
            if let Err(e) = new.sound(p) {
                bad = Some(format!("writing: {:?}", e.kind()));
            }
        });
        if let Some(b) = bad {
            return Err(b);
        }
        new.finish(long).map_err(|e| format!("ending: {:?}", e.kind()))?;
        let to = dir.join(format!("{base}.mp4"));
        std::fs::rename(&tmp, &to).map_err(|e| format!("naming: {:?}", e.kind()))?;
        Ok(to)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    let _ = std::fs::remove_file(note());
    r
}

fn save() {
    let (step, done) = j(|j| (j.step, j.done.clone()));
    if step == Step::Done {
        return app::show_in_finder(&done.into_iter().collect::<Vec<_>>());
    }
    let (film, phone, off, own, gain) = j(|j| (j.film.clone(), j.phone.clone(), j.off, j.own, j.b.gain()));
    let (Some(film), Some(phone), Step::Fit) = (film, phone, step) else { return };
    PLAYER.with(|p| {
        if let Some(p) = &*p.borrow() {
            p.play(false);
        }
    });
    let round = ROUND.fetch_add(1, SeqCst) + 1;
    j(|j| (j.step, j.said) = (Step::Saving, "Saving…".into()));
    show();
    in_background("adding sound", move || {
        let t = std::time::Instant::now();
        let r = guard("adding sound", || {
            write(&film, &phone, off, own, gain, &mut |part| {
                on_main(move || {
                    if ROUND.load(SeqCst) == round && j(|j| j.step) == Step::Saving {
                        let t = format!("Saving… {:.0}%", part * 100.0);
                        j(|j| j.said = t.clone());
                        w(|w| set_text(&w.about, &t));
                    }
                })
            })
        })
        .unwrap_or_else(|| Err("macOS refused something".into()));
        log(&format!("a phone's sound added in {:.1} s, {gain:.1} times as loud: {}", t.elapsed().as_secs_f64(), r.as_ref().map_or_else(|e| e.clone(), |_| "done".into())));
        on_main(move || {
            if ROUND.load(SeqCst) != round {
                return;
            }
            if !is_open() {
                return j(|j| *j = Job::default());
            }
            match r {
                Ok(p) => j(|j| (j.step, j.done) = (Step::Done, Some(p))),
                Err(_) => {
                    j(|j| (j.step, j.said) = (Step::Fit, String::new()));
                    show();
                    w(|w| set_text(&w.about, "It could not be saved. Is there room on the disk? Both files are as they were."));
                    return;
                }
            }
            show();
        });
    });
}

// ---- the two waves ------------------------------------------------------------------------------------------

#[derive(Default)]
pub struct Drawn {
    a: Arc<Loud>,
    b: Arc<Loud>,
    long: f64,
    off: f64,
    now: f64,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaStrip"]
    #[ivars = RefCell<Drawn>]
    pub struct Strip;

    unsafe impl NSObjectProtocol for Strip {}

    impl Strip {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _r: NSRect) {
            guard("the waves", || self.paint());
        }
        #[unsafe(method(acceptsFirstMouse:))]
        fn first(&self, _e: Option<&NSEvent>) -> bool {
            true
        }
        /// Otherwise a drag here would move the window on some Macs.
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn moves(&self) -> bool {
            false
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            guard("a press on the waves", || {
                let (t, y) = self.place(e);
                let off = self.ivars().borrow().off;
                // The lower one is the phone's, and it can be moved.
                HELD.set((y < LANE).then_some((t, off)));
                if y >= LANE {
                    seek(t);
                }
            });
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            guard("a drag on the waves", || {
                let (t, _) = self.place(e);
                match HELD.get() {
                    Some((from, off)) => moved(off + t - from, false),
                    None => seek(t),
                }
            });
        }
        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            guard("the end of a drag", || {
                let (t, _) = self.place(e);
                match HELD.take() {
                    Some((from, off)) if (t - from).abs() > 0.0 => moved(off + t - from, true),
                    // Only pressed: there the picture goes too.
                    Some(_) => seek(t),
                    None => {}
                }
            });
        }
    }
);

impl Strip {
    fn make() -> Retained<Strip> {
        let v = Strip::alloc(mtm()).set_ivars(RefCell::default());
        let v: Retained<Strip> = unsafe { msg_send![super(v), initWithFrame: area(WIDE, LANE * 2.0 + 6.0)] };
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
        v.setAccessibilityLabel(Some(&s("The recording's sound above, the phone's sound below")));
        v
    }

    /// The moment under the pointer, and how high up it is.
    fn place(&self, e: &NSEvent) -> (f64, f64) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let wide = self.bounds().size.width.max(1.0);
        (p.x / wide * self.ivars().borrow().long, p.y)
    }

    fn paint(&self) {
        let d = self.ivars().borrow();
        let z = self.bounds().size;
        let rect = |x: f64, y: f64, w: f64, h: f64| NSRect::new(NSPoint::new(x, y), size_(w, h));
        let round = |r: NSRect, by: f64| NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, by, by).fill();
        let upper = z.height - LANE;
        NSColor::quaternarySystemFillColor().setFill();
        round(rect(0.0, upper, z.width, LANE), 6.0);
        round(rect(0.0, 0.0, z.width, LANE), 6.0);
        if d.long <= 0.0 {
            return;
        }
        const STEP: f64 = 3.0;
        let n = (z.width / STEP) as usize;
        let bars = |v: Vec<f32>, y: f64| {
            for (i, h) in v.into_iter().enumerate().filter(|b| b.1 > 0.02) {
                let h = (h as f64 * (LANE - 8.0)).max(1.5);
                round(rect(i as f64 * STEP + 0.5, y + (LANE - h) / 2.0, STEP - 1.0, h), 1.0);
            }
        };
        NSColor::secondaryLabelColor().setFill();
        bars(d.a.bars(n, 0.0, d.long), upper);
        let x = |t: f64| (t / d.long * z.width).clamp(0.0, z.width);
        let (from, to) = (x(d.off), x(d.off + d.b.seconds()));
        if to > from {
            let blue = NSColor::systemBlueColor();
            blue.colorWithAlphaComponent(0.22).setFill();
            round(rect(from, 0.0, (to - from).max(4.0), LANE), 6.0);
            blue.setFill();
            bars(d.b.bars(n, -d.off, d.long - d.off), 0.0);
        }
        NSColor::systemRedColor().setFill();
        round(rect((x(d.now) - 1.0).clamp(0.0, z.width - 2.0), 0.0, 2.0, z.height), 1.0);
    }
}
fn size_(w: f64, h: f64) -> NSSize {
    NSSize::new(w, h)
}

// ---- dropping a file on it ----------------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaDrop"]
    pub struct Drop;

    unsafe impl NSObjectProtocol for Drop {}

    impl Drop {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, i: &AnyObject) -> NSDragOperation {
            match guard("something dragged over", || dropped(i)).flatten() {
                Some(_) => NSDragOperation::Copy,
                None => NSDragOperation::None,
            }
        }
        #[unsafe(method(performDragOperation:))]
        fn perform(&self, i: &AnyObject) -> bool {
            let f = guard("something dropped", || dropped(i)).flatten();
            let ok = f.is_some();
            if let Some(f) = f {
                on_main(move || take(f));
            }
            ok
        }
    }
);

impl Drop {
    fn make() -> Retained<Drop> {
        let v = Drop::alloc(mtm()).set_ivars(());
        let v: Retained<Drop> = unsafe { msg_send![super(v), initWithFrame: area(WIDE + EDGE * 2.0, 600.0)] };
        v.registerForDraggedTypes(&NSArray::from_retained_slice(&[s("public.file-url")]));
        v
    }
}

fn dropped(i: &AnyObject) -> Option<PathBuf> {
    let pb: Retained<NSPasteboard> = unsafe { msg_send![i, draggingPasteboard] };
    let u = NSURL::URLFromPasteboard(&pb)?;
    let p = u.filePathURL().unwrap_or(u).path()?.to_string();
    Some(PathBuf::from(p)).filter(|p| p.is_file())
}

// ---- for the check ------------------------------------------------------------------------------------------

/// Builds the window's page once, unseen, and tells what looks wrong in it.
pub fn look_at_page() -> (bool, String) {
    match guard("the page for joining", || {
        let (v, _) = build();
        let z = v.fittingSize();
        v.setFrame(area(z.width, z.height));
        v.layoutSubtreeIfNeeded();
        (z, look_over(&v))
    }) {
        Some((z, bad)) if bad.is_empty() => (true, format!("Adding a phone recording: {:.0}x{:.0}", z.width, z.height)),
        Some((z, bad)) => (false, format!("Adding a phone recording: {:.0}x{:.0}, {}", z.width, z.height, bad.join("; "))),
        None => (false, "Adding a phone recording: macOS would not build the page".into()),
    }
}
