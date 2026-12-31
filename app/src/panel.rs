//! What comes down from the sign in the menu bar: what to record and a red button, then the running recording,
//! then what became of it. Apple's own popover with Apple's own controls in it.
use crate::app::{self, Saved};
use crate::kit::*;
use crate::encode::Small;
use crate::recorder::{Hiding, Live, Order, Phase, Trouble, Why, SHOWN};
use crate::util::{guard, in_background, log, on_main, on_main_after, Carry};
use crate::wave::Wave;
use crate::{capture, form, prefs, setup, sys};
use dispatch2::{DispatchQueue, DispatchRetained};
use myna_core::pen;
use myna_core::pick::{self, Offer, Target};
use myna_core::size;
use myna_core::words;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Mutex;

const WIDE: f64 = 300.0;
const EDGE: f64 = 16.0;
const SHOW: (f64, f64) = (WIDE, 169.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Allow,
    /// A meeting has begun, and nobody asked for the panel.
    Offer,
    /// While recording, a call has begun in another app.
    Call,
    Ready,
    Live,
    Saved,
}

/// The controls that change while a page stays.
#[derive(Default)]
struct Parts {
    popup: Option<Retained<NSPopUpButton>>,
    offers: Vec<Offer>,
    picture: Option<Retained<NSImageView>>,
    over: Option<Retained<NSTextField>>,
    start: Option<Retained<NSButton>>,
    clock: Option<Retained<NSTextField>>,
    title: Option<Retained<NSTextField>>,
    dot: Option<Retained<NSImageView>>,
    wave: Option<Retained<Wave>>,
    quiet: Option<Retained<NSTextField>>,
    mark: Option<Retained<NSButton>>,
    name: Option<Retained<NSTextField>>,
    pause: Option<Retained<NSButton>>,
    stop: Option<Retained<NSButton>>,
    hide: Option<Retained<NSSwitch>>,
    hide_note: Option<Retained<NSTextField>>,
    foot: Option<Retained<NSTextField>>,
    trouble: Option<Retained<NSTextField>>,
    others: Option<Retained<NSTextField>>,
    also: Option<Retained<NSButton>>,
    call: Option<Retained<NSButton>>,
    level: Option<Retained<NSSlider>>,
    mute: Option<Retained<NSButton>>,
    level_note: Option<Retained<NSTextField>>,
}

/// What Myna asks by itself.
#[derive(Clone)]
enum Asked {
    Meeting(Target, String),
    /// The app somebody is on a call in: its id and its name.
    Call(String, String),
}

#[derive(Default)]
struct Panel {
    popover: RefCell<Option<Retained<NSPopover>>>,
    /// Stands in for the popover when macOS shows no sign to hang it on.
    window: RefCell<Option<Retained<NSWindow>>>,
    kind: Cell<Option<Kind>>,
    parts: RefCell<Parts>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    beats: Cell<u32>,
    said: RefCell<Option<String>>,
    snapping: Cell<bool>,
    /// What is offered to be recorded, and how many offers there have been.
    offer: RefCell<Option<Asked>>,
    offers: Cell<u32>,
    closed: Cell<f64>,
    /// When the switch for hiding was used last.
    pressed: Cell<f64>,
}

thread_local! {
    static PANEL: Panel = Panel::default();
}

fn p<R>(f: impl FnOnce(&Panel) -> R) -> R {
    PANEL.with(f)
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaPopoverWatch"]
    struct Watcher;

    unsafe impl NSObjectProtocol for Watcher {}

    unsafe impl NSPopoverDelegate for Watcher {
        #[unsafe(method(popoverDidClose:))]
        fn closed(&self, _n: &NSNotification) {
            // Closed because it comes as a window now: that one goes on with everything.
            guard("closing the panel", || if !is_window() { closed() });
        }
    }
);

thread_local! {
    static WATCHER: RefCell<Option<Retained<Watcher>>> = const { RefCell::new(None) };
}

pub fn is_open() -> bool {
    p(|p| p.popover.borrow().as_ref().is_some_and(|o| o.isShown())) || is_window()
}
/// Whether it stands as a window of its own.
pub fn is_window() -> bool {
    p(|p| p.window.borrow().as_ref().is_some_and(|w| w.isVisible() || w.isMiniaturized()))
}
/// One of Myna's windows is closing. When it is the panel's, the panel rests as it does when it closes itself.
pub fn window_closed(which: &objc2::runtime::AnyObject) {
    let ours = p(|p| p.window.borrow().as_ref().is_some_and(|w| std::ptr::eq(Retained::as_ptr(w).cast(), which)));
    if ours {
        closed();
    }
}

pub fn toggle() {
    // The press that closes it also reaches the sign, a moment later.
    let just = NSProcessInfo::processInfo().systemUptime() - p(|p| p.closed.get()) < 0.25;
    if is_open() {
        close();
    } else if !just {
        open();
    }
}

pub fn close() {
    let (o, w) = p(|p| (p.popover.borrow().clone(), p.window.borrow().clone()));
    if let Some(o) = o.filter(|o| o.isShown()) {
        o.close();
    }
    if let Some(w) = w.filter(|w| w.isVisible() || w.isMiniaturized()) {
        // The window tells of it itself, and the rest follows from there.
        w.close();
    }
}

fn closed() {
    commit_name();
    let t = p(|p| {
        p.closed.set(NSProcessInfo::processInfo().systemUptime());
        *p.said.borrow_mut() = None;
        *p.offer.borrow_mut() = None;
        p.timer.borrow_mut().take()
    });
    if let Some(t) = t {
        t.invalidate();
    }
    // The controls and pictures go; the panel is made again in a few milliseconds when it is wanted.
    on_main_after(400, || {
        if !is_open() {
            let old = p(|p| {
                p.kind.set(None);
                (p.parts.take(), p.popover.borrow_mut().take(), p.window.borrow_mut().take())
            });
            drop(old);
            forget_icons();
            *SMALL.lock().unwrap_or_else(|e| e.into_inner()) = None;
            app::mind_windows();
            if app::session().is_none() {
                on_main_after(300, sys::relieve);
            }
        }
    });
    give_back();
}

/// The app that was in front before the panel came gets the keyboard back.
pub fn give_back() {
    let a = NSApplication::sharedApplication(mtm());
    let own = a.windows().iter().any(|w| w.isVisible() && w.canBecomeMainWindow() && w.styleMask().contains(NSWindowStyleMask::Titled));
    if own || !a.isActive() {
        return;
    }
    // Not to the app whose window is out of sight: that would bring it back.
    let away = app::session().filter(|s| s.live().hiding == Hiding::Yes).map_or(0, |s| s.target.pid);
    if let Some(pid) = app::lately(away) {
        if let Some(r) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
            a.yieldActivationToApplication(&r);
            r.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }
}

pub fn open() {
    guard("the panel", || {
        if !sys::may_record() && app::session().is_none() {
            p(|p| p.kind.set(None));
        }
        let _ = p(|p| p.offer.borrow_mut().take());
        let anchor = app::sign_button();
        make();
        if let Some(o) = p(|p| p.popover.borrow().clone()) {
            o.setBehavior(NSPopoverBehavior::Transient);
        }
        app::to_front();
        match anchor {
            Some(b) => {
                let Some(o) = p(|p| p.popover.borrow().clone()) else { return };
                if !o.isShown() {
                    o.showRelativeToRect_ofView_preferredEdge(b.bounds(), &b, NSRectEdge::MinY);
                    if let Some(w) = o.contentViewController().and_then(|c| c.view().window()) {
                        w.makeKeyWindow();
                        // Nothing is being typed yet, and a name should not be changed by a slip of the hand.
                        w.makeFirstResponder(None);
                    }
                }
            }
            None => stand_alone(),
        }
        tick_on();
        app::seen();
    });
}

/// The same page as a window of its own: when Myna is opened from Applications while it runs already. It stays
/// until it is closed, whatever else is being done.
pub fn open_window() {
    guard("the panel's window", || {
        if let Some(o) = p(|p| p.popover.borrow().clone()).filter(|o| o.isShown()) {
            o.close();
        }
        let _ = p(|p| p.offer.borrow_mut().take());
        if let Some(w) = p(|p| p.window.borrow().clone()).filter(|w| w.isVisible() || w.isMiniaturized()) {
            app::bring_forward(&w);
        } else {
            make();
            stand_alone();
        }
        tick_on();
        app::seen();
    });
}

/// A meeting has just begun. Comes up under the sign without taking the keyboard from anybody, and goes again
/// by itself.
pub fn offer(t: Target, title: String) {
    if !is_open() && app::session().is_none() {
        ask(Asked::Meeting(t, title), 30);
    }
}

/// The same for a call that has begun in another app while recording. With the panel open, that shows it.
pub fn offer_call(app: String, name: String) {
    if is_open() {
        return refresh();
    }
    ask(Asked::Call(app, name), 45);
}

fn ask(what: Asked, secs: i64) {
    let Some(b) = app::sign_button() else { return log("no sign on the screen to offer it from") };
    let n = p(|p| {
        *p.offer.borrow_mut() = Some(what);
        p.offers.replace(p.offers.get() + 1) + 1
    });
    guard("the offer", || {
        make();
        let Some(o) = p(|p| p.popover.borrow().clone()) else { return };
        // The person is busy joining, so a click elsewhere is no answer.
        o.setBehavior(NSPopoverBehavior::ApplicationDefined);
        o.showRelativeToRect_ofView_preferredEdge(b.bounds(), &b, NSRectEdge::MinY);
    });
    on_main_after(secs * 1000, move || {
        if p(|p| p.offers.get() == n && p.offer.borrow().is_some()) {
            close();
        }
    });
}

/// Puts the page into a small window.
fn stand_alone() {
    let Some(o) = p(|p| p.popover.borrow().clone()) else { return };
    let Some(c) = o.contentViewController() else { return };
    let w = NSWindow::windowWithContentViewController(&c);
    w.setTitle(&s("Myna"));
    w.setStyleMask(NSWindowStyleMask::Titled | NSWindowStyleMask::Closable);
    unsafe { w.setReleasedWhenClosed(false) };
    w.setTabbingMode(NSWindowTabbingMode::Disallowed);
    if let Some(d) = app::delegate() {
        w.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*d)));
    }
    w.center();
    app::bring_forward(&w);
    let old = p(|p| p.window.replace(Some(w)));
    if let Some(o) = old {
        o.orderOut(None);
    }
}

fn tick_on() {
    if p(|p| p.timer.borrow().is_some()) {
        return;
    }
    let b = block2::RcBlock::new(|_t: std::ptr::NonNull<NSTimer>| {
        guard("the panel", beat);
    });
    // Only while the panel is open, and not while its list is.
    let t = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.1, true, &b) };
    t.setTolerance(0.03);
    p(|p| *p.timer.borrow_mut() = Some(t));
    p(|p| p.beats.set(0));
    beat();
}

/// Says one thing on the panel, until it closes or something begins.
pub fn say(t: &str) {
    p(|p| *p.said.borrow_mut() = Some(t.into()));
    if !is_open() {
        open();
    } else {
        make();
        update(true);
    }
}

pub fn refresh() {
    if is_open() {
        make();
        update(true);
    }
}

pub fn toggle_hidden() {
    let Some(se) = app::session() else { return };
    if !sys::trusted() {
        return ask_trust();
    }
    let away = se.live().hiding == Hiding::Yes;
    se.order(Order::Hide(!away));
    on_main_after(700, refresh);
}

fn ask_trust() {
    close();
    setup::open();
}

// ---- the pages ----------------------------------------------------------------------------------------------

fn kind() -> Kind {
    let asked = p(|p| p.offer.borrow().as_ref().map(|o| matches!(o, Asked::Call(..))));
    if app::session().is_some() {
        if asked == Some(true) { Kind::Call } else { Kind::Live }
    } else if asked == Some(false) {
        Kind::Offer
    } else if !sys::may_record() {
        Kind::Allow
    } else if app::saved().is_some() && p(|p| p.said.borrow().is_none()) {
        Kind::Saved
    } else {
        Kind::Ready
    }
}

/// Makes the page that belongs to the state of things, unless it is there already.
fn make() {
    let k = kind();
    let there = p(|p| p.kind.get() == Some(k) && p.popover.borrow().is_some());
    if there && k != Kind::Saved {
        return;
    }
    let mut parts = Parts::default();
    let page = stack(true, 12.0, &[]);
    wide(&page, WIDE);
    match k {
        Kind::Allow => allow(&page),
        Kind::Offer | Kind::Call => match p(|p| p.offer.borrow().clone()) {
            Some(Asked::Meeting(t, title)) => offered(&page, &t, &title),
            Some(Asked::Call(app, name)) => called(&page, &app, &name),
            None => {}
        },
        Kind::Ready => ready(&page, &mut parts),
        Kind::Live => live(&page, &mut parts),
        Kind::Saved => saved(&page, &mut parts, &app::saved()),
    }
    let v = plain(mtm());
    pin(&page, &v, EDGE, EDGE, EDGE - 2.0, EDGE);
    v.layoutSubtreeIfNeeded();
    let z = v.fittingSize();
    let popover = p(|p| p.popover.borrow().clone()).unwrap_or_else(|| {
        let o = NSPopover::new(mtm());
        o.setBehavior(NSPopoverBehavior::Transient);
        o.setAnimates(true);
        let w = WATCHER.with(|c| {
            c.borrow_mut()
                .get_or_insert_with(|| {
                    let w = Watcher::alloc(mtm()).set_ivars(());
                    unsafe { msg_send![super(w), init] }
                })
                .clone()
        });
        o.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*w)));
        p(|p| *p.popover.borrow_mut() = Some(o.clone()));
        o
    });
    let c = NSViewController::new(mtm());
    c.setView(&v);
    popover.setContentViewController(Some(&c));
    popover.setContentSize(z);
    if let Some(w) = p(|p| p.window.borrow().clone()).filter(|w| w.isVisible() || w.isMiniaturized()) {
        w.setContentViewController(Some(&c));
        w.setContentSize(z);
    }
    // A new page starts with nothing picked out, or its first button gets a blue ring.
    if let Some(w) = v.window() {
        w.makeFirstResponder(None);
    }
    let old = p(|p| {
        p.kind.set(Some(k));
        p.parts.replace(parts)
    });
    drop(old);
    update(true);
}

/// A strong button across the page.
fn big(t: &str, sym: &str, red: bool, f: impl Fn() + 'static) -> Retained<NSButton> {
    let b = eager_button(t, f);
    b.setControlSize(NSControlSize::Large);
    if red {
        // macOS 27 writes in black on a red button, whatever tint it is given, so the words come as a picture.
        b.setImage(Some(&white_words(t, sym == sign::STOP)));
        b.setImagePosition(NSCellImagePosition::ImageOnly);
        b.setAccessibilityLabel(Some(&s(t)));
    } else if !sym.is_empty() {
        b.setImage(Some(&symbol(sym, "")));
        b.setImagePosition(NSCellImagePosition::ImageLeading);
        b.setImageHugsTitle(true);
    }
    if red {
        b.setBezelColor(Some(&NSColor::systemRedColor()));
    }
    b
}

fn full(page: &NSStackView, v: &NSView) {
    page.addArrangedSubview(v);
    v.widthAnchor().constraintEqualToAnchor(&page.widthAnchor()).setActive(true);
}

/// A rounded place for a picture, with words in the middle while there is none.
fn frame_for(parts: &mut Parts) -> Retained<NSView> {
    let (v, _) = filled(10.0);
    v.setWantsLayer(true);
    if let Some(l) = v.layer() {
        l.setCornerRadius(10.0);
        l.setMasksToBounds(true);
    }
    tall(&v, SHOW.1);
    let i = image_view(None);
    i.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    i.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    i.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
    pin(&i, &v, 0.0, 0.0, 0.0, 0.0);
    let t = prose("", Style::Callout, Ink::Second, WIDE - 40.0);
    t.setAlignment(NSTextAlignment::Center);
    center(&t, &v);
    middle(&t, &v);
    t.widthAnchor().constraintLessThanOrEqualToConstant(WIDE - 40.0).setActive(true);
    parts.picture = Some(i);
    parts.over = Some(t);
    v
}

fn hide_row(parts: &mut Parts, on_: bool, f: impl Fn(bool) + 'static) -> Retained<NSView> {
    let v = plain(mtm());
    let t = label("Hide the window", Style::Body, Ink::First);
    let n = prose("", Style::Small, Ink::Second, WIDE - 60.0);
    let words = stack(true, 1.0, &[&t, &n]);
    let w = form::switch(on_, f);
    w.setAccessibilityLabel(Some(&s("Hide the window while recording")));
    pin(&words, &v, 0.0, 0.0, 0.0, 50.0);
    right(&w, &v, 0.0);
    w.topAnchor().constraintEqualToAnchor_constant(&v.topAnchor(), 1.0).setActive(true);
    parts.hide = Some(w);
    parts.hide_note = Some(n);
    v
}

fn foot(parts: &mut Parts) -> Retained<NSView> {
    let v = plain(mtm());
    let t = label("", Style::Small, Ink::Second);
    let f = symbol_button(sign::FOLDER, "Show recordings in Finder", || {
        app::open_folder();
        close();
    });
    let g = symbol_button(sign::GEAR, "Settings", || {
        close();
        prefs::open();
    });
    let h = menu_button(sign::PAST, "Recent recordings", app::recent_menu);
    left(&t, &v, 0.0);
    middle(&t, &v);
    right(&g, &v, 0.0);
    middle(&g, &v);
    v.addSubview(&f);
    middle(&f, &v);
    f.trailingAnchor().constraintEqualToAnchor_constant(&g.leadingAnchor(), -10.0).setActive(true);
    v.addSubview(&h);
    middle(&h, &v);
    h.trailingAnchor().constraintEqualToAnchor_constant(&f.leadingAnchor(), -10.0).setActive(true);
    clear_of(&h, &t, 8.0);
    tall(&v, 20.0);
    parts.foot = Some(t);
    v
}

fn allow(page: &NSStackView) {
    let i = image_view(Some(&symbol_at(sign::VIDEO, 30.0)));
    i.setContentTintColor(Some(&NSColor::controlAccentColor()));
    page.addArrangedSubview(&i);
    page.addArrangedSubview(&label("Allow Myna to record", Style::Title, Ink::First));
    page.addArrangedSubview(&prose("macOS asks you once before an app may record a window and its sound. Myna records only the app you pick, and nothing leaves this Mac.", Style::Body, Ink::Second, WIDE));
    let b = big("Set Up Myna…", sign::TODO, false, || {
        close();
        setup::open();
    });
    b.setKeyEquivalent(&s("\r"));
    full(page, &b);
}

/// An app's icon, and beside it a question and what it is about.
fn question(page: &NSStackView, app: &str, ask: &str, about: &str) {
    let i = image_view(app_icon(app, 40.0).as_deref());
    wide(&i, 40.0);
    tall(&i, 40.0);
    let words = stack(true, 2.0, &[&label(ask, Style::Headline, Ink::First), &label(&app::short(about, 40), Style::Callout, Ink::Second)]);
    let head = stack(false, 10.0, &[&i, &words]);
    full(page, &head);
}

/// While recording, a call has begun in another app.
fn called(page: &NSStackView, app: &str, name: &str) {
    question(page, app, "Add this call's sound?", &format!("A call in {name}"));
    page.addArrangedSubview(&prose("Its sound goes into the recording that runs. Your microphone stays out. The others are not told, so let them know.", Style::Small, Ink::Second, WIDE));
    if app::session().is_some_and(|s| s.live().level <= 0.0) {
        page.addArrangedSubview(&prose("You have the sound muted for yourself, so this call goes quiet for you too. Turn it up in Myna to hear it.", Style::Small, Ink::First, WIDE));
    }
    let a = big("Not Now", "", false, close);
    let (app, name) = (app.to_string(), name.to_string());
    let b = big("Add Sound", sign::PLUS, false, move || {
        let x = (app.clone(), name.clone());
        close();
        app::set_also(Some(x));
    });
    b.setKeyEquivalent(&s("\r"));
    let two = stack(false, 10.0, &[&a, &b]);
    two.setDistribution(NSStackViewDistribution::FillEqually);
    full(page, &two);
}

/// A meeting has begun.
fn offered(page: &NSStackView, t: &Target, title: &str) {
    let (t, title) = (t.clone(), title.to_string());
    question(page, &t.app, "Record this meeting?", &title);
    page.addArrangedSubview(&prose("The others are not told that you record, so let them know.", Style::Small, Ink::Second, WIDE));
    let a = big("Not Now", "", false, close);
    let b = big("Record", sign::DOT_ON, true, move || {
        let (t, title) = (t.clone(), title.clone());
        close();
        app::begin_with(t, title);
    });
    let two = stack(false, 10.0, &[&a, &b]);
    two.setDistribution(NSStackViewDistribution::FillEqually);
    full(page, &two);
}

/// How loud the person hears what is recorded.
fn level_row(parts: &mut Parts, now: f32) -> Retained<NSView> {
    let v = plain(mtm());
    let t = label("What you hear", Style::Body, Ink::First);
    let b = symbol_button(loudness(now), "Mute it for you, or turn it up again", app::toggle_mute);
    let c = slider(now as f64, |x| {
        // The last bit at either end counts as the end.
        let x = if x < 0.02 { 0.0 } else if x > 0.98 { 1.0 } else { x as f32 };
        app::set_level(x);
        if let Some(l) = app::session().map(|s| s.live().level) {
            p(|p| {
                if let Some(b) = &p.parts.borrow().mute {
                    show_loudness(b, l);
                }
            });
        }
    });
    c.setAccessibilityLabel(Some(&s("How loud you hear it")));
    c.setToolTip(Some(&s("How loud you hear it. The recording is always as loud as the app itself.")));
    wide(&c, 112.0);
    wide(&b, 20.0);
    let n = prose(" ", Style::Small, Ink::Second, WIDE);
    let top_ = plain(mtm());
    left(&t, &top_, 0.0);
    middle(&t, &top_);
    right(&c, &top_, 0.0);
    middle(&c, &top_);
    top_.addSubview(&b);
    middle(&b, &top_);
    b.trailingAnchor().constraintEqualToAnchor_constant(&c.leadingAnchor(), -6.0).setActive(true);
    clear_of(&b, &t, 8.0);
    tall(&top_, 20.0);
    let all = stack(true, 1.0, &[&top_, &n]);
    top_.widthAnchor().constraintEqualToAnchor(&all.widthAnchor()).setActive(true);
    pin(&all, &v, 0.0, 0.0, 0.0, 0.0);
    parts.level = Some(c);
    parts.mute = Some(b);
    parts.level_note = Some(n);
    v
}
fn loudness(l: f32) -> &'static str {
    match l {
        l if l <= 0.0 => sign::MUTE,
        l if l < 0.6 => sign::SOFT,
        _ => sign::SOUND,
    }
}
fn show_loudness(b: &NSButton, l: f32) {
    let n = loudness(l);
    let tag = n.len() as NSInteger;
    if b.tag() != tag {
        b.setTag(tag);
        b.setImage(Some(&symbol(n, "Mute it for you, or turn it up again")));
    }
}

/// Which second app's sound goes into the recording, and a list to choose it from.
fn also_row(parts: &mut Parts) -> Retained<NSView> {
    let v = plain(mtm());
    let t = label("Add sound from", Style::Body, Ink::First);
    let b = eager_button("Nothing else", || {});
    b.setControlSize(NSControlSize::Small);
    b.setFont(Some(&NSFont::systemFontOfSize(NSFont::smallSystemFontSize())));
    b.setImage(Some(&symbol(sign::UPDOWN, "")));
    b.setImagePosition(NSCellImagePosition::ImageTrailing);
    b.setImageHugsTitle(true);
    b.setToolTip(Some(&s("Takes the sound of a second app into the same recording, such as a WhatsApp call when the meeting has no sound.")));
    b.setAccessibilityLabel(Some(&s("Add the sound of a second app")));
    on(&b, |o| {
        if let Some(b) = o.downcast_ref::<NSButton>() {
            also_menu().popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, b.bounds().size.height + 5.0), Some(b));
        }
    });
    left(&t, &v, 0.0);
    middle(&t, &v);
    right(&b, &v, 0.0);
    middle(&b, &v);
    clear_of(&b, &t, 8.0);
    tall(&v, 22.0);
    parts.also = Some(b);
    v
}

/// The apps whose sound can be added: those on a call, those that play, and all others that are open.
fn also_menu() -> Retained<NSMenu> {
    let m = NSMenu::new(mtm());
    m.setAutoenablesItems(false);
    let now = app::also();
    let i = menu_item(&m, "Nothing Else", || app::set_also(None));
    i.setState(if now.is_none() { NSControlStateValueOn } else { NSControlStateValueOff });
    // The app that is recorded is in it anyway.
    let own = match app::session() {
        Some(s) => (s.target.pid, s.target.app.clone()),
        None => p(|p| {
            let a = p.parts.borrow();
            a.popup.as_ref().and_then(|b| b.selectedItem()).and_then(|i| a.offers.get(i.tag() as usize)).map(|o| (o.pid, o.app.clone()))
        })
        .unwrap_or_default(),
    };
    let loud = crate::tap::others_now(own.0, &own.1);
    let mut open: Vec<(String, String)> = NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular && a.processIdentifier() != app::own() && a.processIdentifier() != own.0)
        .filter_map(|a| Some((a.bundleIdentifier()?.to_string(), a.localizedName()?.to_string())))
        .filter(|a| a.0 != "com.apple.finder" && !loud.iter().any(|o| o.app == a.0))
        .collect();
    open.sort_by_key(|a| a.1.to_lowercase());
    open.dedup_by(|a, b| a.0 == b.0);
    let of = |call: bool| loud.iter().filter(|o| o.call == call).map(|o| (o.app.clone(), o.name.clone())).collect::<Vec<_>>();
    for (head, apps) in [("On a Call", of(true)), ("Playing Now", of(false)), ("Open Apps", open)] {
        if apps.is_empty() {
            continue;
        }
        m.addItem(&NSMenuItem::sectionHeaderWithTitle(&s(head), mtm()));
        for a in apps {
            let on = now.as_ref().is_some_and(|n| n.0 == a.0);
            let icon = app_icon(&a.0, 18.0);
            let i = menu_item(&m, &app::short(&a.1, 40), move || app::set_also(Some(a.clone())));
            i.setImage(icon.as_deref());
            i.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        }
    }
    m
}

fn show_also(b: &NSButton, a: &Option<(String, String)>) {
    let t = a.as_ref().map_or("Nothing else".to_string(), |a| app::short(&a.1, 22));
    if b.title().to_string() != t {
        b.setTitle(&s(&t));
    }
}

fn ready(page: &NSStackView, parts: &mut Parts) {
    let pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm()), area(WIDE, 28.0), false);
    pop.setControlSize(NSControlSize::Large);
    pop.setAccessibilityLabel(Some(&s("App to record")));
    pop.setTranslatesAutoresizingMaskIntoConstraints(false);
    pop.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    on(&pop, |_| {
        let o = p(|p| {
            let a = p.parts.borrow();
            let i = a.popup.as_ref()?.selectedItem()?.tag();
            a.offers.get(i as usize).cloned()
        });
        if let Some(o) = o {
            app::choose(app::target(&o, o.several));
            p(|p| *p.said.borrow_mut() = None);
            snap();
            update(true);
        }
    });
    full(page, &pop);
    parts.popup = Some(pop);
    let f = frame_for(parts);
    full(page, &f);
    let row = hide_row(parts, app::settings().hide && sys::trusted(), |on| {
        if on && !sys::trusted() {
            return ask_trust();
        }
        app::change_settings(|s| s.hide = on);
        update(true);
    });
    full(page, &row);
    let row = also_row(parts);
    full(page, &row);
    let b = big("Record", sign::DOT_ON, true, app::begin);
    b.setKeyEquivalent(&s("\r"));
    full(page, &b);
    parts.start = Some(b);
    let o = prose("The others in the call are not told that you record, so let them know.", Style::Small, Ink::Second, WIDE);
    o.setHidden(true);
    page.addArrangedSubview(&o);
    parts.others = Some(o);
    let f = foot(parts);
    full(page, &f);
}

fn live(page: &NSStackView, parts: &mut Parts) {
    let dot = image_view(Some(&symbol(sign::DOT_ON, "Recording")));
    dot.setContentTintColor(Some(&NSColor::systemRedColor()));
    let t = label("", Style::Headline, Ink::First);
    let head = stack(false, 6.0, &[&dot, &t]);
    full(page, &head);
    let c = label("0:00", Style::Clock, Ink::First);
    page.setCustomSpacing_afterView(2.0, &head);
    page.addArrangedSubview(&c);
    page.setCustomSpacing_afterView(8.0, &c);
    parts.dot = Some(dot);
    parts.title = Some(t);
    parts.clock = Some(c);
    let f = frame_for(parts);
    full(page, &f);
    // The sound of the last moments, so that nobody records an hour of silence.
    let l = Wave::make();
    l.setAccessibilityLabel(Some(&s("Sound of the last seconds")));
    tall(&l, 28.0);
    full(page, &l);
    parts.wave = Some(l);
    let q = label("", Style::Small, Ink::Second);
    q.setHidden(true);
    page.addArrangedSubview(&q);
    parts.quiet = Some(q);
    let c = big("Add the Call", sign::CALL, false, || {
        if let Some(c) = app::session().and_then(|s| s.live().call) {
            app::set_also(Some(c));
        }
    });
    c.setHidden(true);
    full(page, &c);
    parts.call = Some(c);
    let w = prose("", Style::Callout, Ink::Bad, WIDE);
    w.setHidden(true);
    page.addArrangedSubview(&w);
    parts.trouble = Some(w);
    let a = big("Pause", sign::PAUSE, false, app::toggle_pause);
    let m = big("Mark", sign::MARK, false, app::mark);
    m.setToolTip(Some(&s("Marks this moment. Marks are chapters in the finished recording.")));
    let b = big("Stop", sign::STOP, true, || app::stop(Why::Asked));
    let two = stack(false, 8.0, &[&a, &m, &b]);
    two.setDistribution(NSStackViewDistribution::FillEqually);
    full(page, &two);
    parts.mark = Some(m);
    parts.pause = Some(a);
    parts.stop = Some(b);
    let away = app::session().is_some_and(|s| s.live().hiding == Hiding::Yes);
    let row = hide_row(parts, away, |on| {
        let Some(se) = app::session() else { return };
        if on && !sys::trusted() {
            return ask_trust();
        }
        p(|p| p.pressed.set(NSProcessInfo::processInfo().systemUptime()));
        se.order(Order::Hide(on));
        on_main_after(1600, refresh);
    });
    full(page, &row);
    let row = level_row(parts, app::session().map_or(1.0, |s| s.live().level));
    full(page, &row);
    let row = also_row(parts);
    full(page, &row);
    let f = foot(parts);
    full(page, &f);
}

/// Takes the name as it stands in the field.
fn commit_name() {
    let t = p(|p| p.parts.borrow().name.as_ref().map(|n| n.stringValue().to_string()));
    if let Some(t) = t {
        app::rename_saved(&t);
    }
}

/// What can still be done with the recording just saved.
fn more_menu() -> Retained<NSMenu> {
    let m = NSMenu::new(mtm());
    m.setAutoenablesItems(false);
    let i = menu_item(&m, "Save the Sound on Its Own", || {
        commit_name();
        let files = app::saved().map(|x| x.files).unwrap_or_default();
        in_background("the sound alone", move || {
            let done: Vec<_> = files.iter().filter_map(|f| pen::sound_beside(f).map_err(|e| log(&format!("no sound file: {:?}", e.kind()))).ok()).collect();
            log(&format!("saved the sound of {} recording(s) on its own", done.len()));
            on_main(move || if done.is_empty() { say("There is no sound to save, or no room for it.") } else { app::show_in_finder(&done) });
        });
    });
    i.setImage(Some(&symbol(sign::WAVE, "")));
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    let i = menu_item(&m, "Move to Trash", || {
        let files = app::saved().map(|x| x.files).unwrap_or_default();
        p(|p| p.parts.borrow_mut().name = None);
        if app::trash(&files) {
            app::forget_saved();
            say("The recording is in the Trash.");
        }
    });
    i.setImage(Some(&symbol(sign::TRASH, "")));
    m
}

fn saved(page: &NSStackView, parts: &mut Parts, x: &Option<Saved>) {
    let Some(x) = x.clone() else { return };
    let i = image_view(Some(&symbol(sign::GOOD, "Saved")));
    i.setContentTintColor(Some(&NSColor::systemGreenColor()));
    let head = plain(mtm());
    let words = stack(false, 6.0, &[&i, &label(if x.why == Why::Quitting { "Recording kept safe" } else { "Recording saved" }, Style::Headline, Ink::First)]);
    pin(&words, &head, 0.0, 0.0, 0.0, 40.0);
    let more = menu_button(sign::MORE, "More", more_menu);
    right(&more, &head, 0.0);
    middle(&more, &head);
    full(page, &head);
    if let Some(img) = x.picture.as_ref().and_then(|p| p.image()).map(|i| NSImage::initWithCGImage_size(<NSImage as objc2::AllocAnyThread>::alloc(), &i, NSSize::ZERO)) {
        let mut unused = Parts::default();
        let f = frame_for(&mut unused);
        if let Some(v) = &unused.picture {
            v.setImage(Some(&img));
        }
        full(page, &f);
    }
    let name = x.files.first().and_then(|f| f.file_stem()).map_or(x.title.clone(), |n| n.to_string_lossy().to_string());
    let t = NSTextField::textFieldWithString(&s(&name), mtm());
    t.setPlaceholderString(Some(&s("Name")));
    t.setAccessibilityLabel(Some(&s("Name of the recording")));
    t.setControlSize(NSControlSize::Large);
    t.setTranslatesAutoresizingMaskIntoConstraints(false);
    t.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    if let Some(c) = t.cell() {
        c.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        c.setScrollable(true);
        c.setSendsActionOnEndEditing(true);
    }
    on(&t, |_| commit_name());
    full(page, &t);
    page.setCustomSpacing_afterView(6.0, &t);
    parts.name = Some(t);
    let mut about = format!("{}, {}", words::long(x.seconds), words::bytes(x.bytes));
    if x.files.len() > 1 {
        about += &format!(", in {} files", x.files.len());
    }
    if x.marks > 0 {
        about += &format!(", {} marked moment{}", x.marks, if x.marks == 1 { "" } else { "s" });
    }
    page.addArrangedSubview(&label(&about, Style::Callout, Ink::Second));
    let ended = match x.why {
        Why::AppQuit => "It ended because the app quit.",
        Why::MeetingOver => "It ended by itself after a quiet minute without the meeting.",
        Why::DiskFull => "It ended because the disk is nearly full.",
        Why::DiskGone => "It ended because the disk stopped taking it. Everything up to then is saved.",
        Why::AskedMac => "It ended from macOS's own menu.",
        _ => "",
    };
    if !ended.is_empty() {
        page.addArrangedSubview(&prose(ended, Style::Callout, Ink::Second, WIDE));
    }
    if !x.heard {
        page.addArrangedSubview(&prose("There is no sound in it. If the call was on your phone, add the phone's recording.", Style::Callout, Ink::Second, WIDE));
    }
    let files = || {
        commit_name();
        app::saved().map(|x| x.files).unwrap_or_default()
    };
    let a = big("Play", sign::PLAY, false, move || {
        if let Some(f) = files().first() {
            app::open_file(f);
        }
        close();
    });
    let b = big("Show in Finder", sign::FOLDER, false, move || {
        app::show_in_finder(&files());
        close();
    });
    let two = stack(false, 10.0, &[&a, &b]);
    two.setDistribution(NSStackViewDistribution::FillEqually);
    full(page, &two);
    let j = big("Add a Phone Recording…", sign::PHONE, false, move || {
        let f = files().into_iter().next();
        close();
        crate::join::open(f);
    });
    j.setToolTip(Some(&s("Puts the sound of a call recorded on a phone into this recording, at the right moment.")));
    if !x.heard {
        j.setKeyEquivalent(&s("\r"));
    }
    full(page, &j);
    let n = big("New Recording", sign::PLUS, false, || {
        commit_name();
        p(|p| p.parts.borrow_mut().name = None);
        app::forget_saved();
        refresh();
    });
    full(page, &n);
}

// ---- keeping it up to date ----------------------------------------------------------------------------------

fn beat() {
    let n = p(|p| p.beats.replace(p.beats.get() + 1));
    // A window that stays open behind others, or in the Dock, needs only a look now and then.
    let shown = p(|p| p.window.borrow().as_ref().is_none_or(|w| w.occlusionState().contains(NSWindowOcclusionState::Visible)));
    if !shown && n % 20 != 0 {
        return;
    }
    // Nobody stares at a list for minutes.
    let calm = if n < 300 { 1 } else { 5 };
    if p(|p| p.kind.get()) != Some(kind()) {
        make();
        return;
    }
    update(n % 3 == 0);
    if n % (20 * calm) == 0 && kind() == Kind::Ready {
        fill_list();
        if n % (40 * calm) == 0 {
            snap();
        }
    }
    if shown && kind() == Kind::Live {
        show_live();
    }
}

/// `slow`: also what changes seldom.
fn update(slow: bool) {
    match p(|p| p.kind.get()) {
        Some(Kind::Live) => {
            if let Some(se) = app::session() {
                let mut l = se.live();
                p(|p| {
                    if let Some(w) = &p.parts.borrow().wave {
                        w.show(se.bars(), l.phase == Phase::Running);
                    }
                });
                if slow {
                    l.elapsed = se.elapsed();
                    update_live(&l, &se.target.name);
                }
            }
        }
        Some(Kind::Ready) if slow => update_ready(),
        _ => {}
    }
}

fn update_live(l: &Live, app: &str) {
    p(|p| {
        let a = p.parts.borrow();
        if let Some(c) = &a.clock {
            set_text(c, &words::clock(l.elapsed / 1_000_000_000));
        }
        if let Some(t) = &a.title {
            let head = match l.phase {
                Phase::Starting if app::session().is_some_and(|s| s.born.elapsed().as_secs() >= 2) => "Press Allow if macOS asks…".to_string(),
                Phase::Starting => "Starting…".to_string(),
                Phase::Running => l.title.clone(),
                Phase::Paused => format!("Paused: {}", l.title),
                Phase::Finishing => "Saving…".into(),
            };
            set_text(t, &head);
        }
        if let Some(d) = &a.dot {
            // The tag remembers whether it beats, so that it is not started over again and again.
            let on = l.phase == Phase::Running;
            if (d.tag() == 1) != on {
                d.setTag(on as NSInteger);
                d.setContentTintColor(Some(&*if on { NSColor::systemRedColor() } else { NSColor::secondaryLabelColor() }));
                pulse(d, on);
            }
        }
        if let Some(q) = &a.quiet {
            let t = match (l.phase, l.heard) {
                (Phase::Running, false) if l.elapsed > 12_000_000_000 => format!("Nothing heard from {} yet", app::short(app, 24)),
                (Phase::Running, true) if l.quiet >= 120 => format!("No sound for {}", words::long(l.quiet as f64)),
                _ => String::new(),
            };
            set_text(q, &t);
            if q.isHidden() != t.is_empty() {
                q.setHidden(t.is_empty());
            }
        }
        if let Some(b) = &a.also {
            show_also(b, &l.also);
        }
        if let Some(b) = &a.call {
            let t = l.call.as_ref().map(|c| format!("Add the Call in {}", app::short(&c.1, 20)));
            if let Some(t) = t.as_ref().filter(|t| b.title().to_string() != **t) {
                b.setTitle(&s(t));
            }
            if b.isHidden() != t.is_none() {
                b.setHidden(t.is_none());
            }
        }
        let busy = matches!(l.phase, Phase::Starting | Phase::Finishing);
        if let Some(b) = &a.pause {
            b.setEnabled(!busy);
            let paused = l.phase == Phase::Paused;
            let t = if paused { "Resume" } else { "Pause" };
            if b.title().to_string() != t {
                b.setTitle(&s(t));
                b.setImage(Some(&symbol(if paused { sign::PLAY } else { sign::PAUSE }, "")));
            }
        }
        if let Some(b) = &a.stop {
            b.setEnabled(l.phase != Phase::Finishing);
        }
        if let Some(b) = &a.mark {
            b.setEnabled(!busy);
        }
        if let Some(f) = &a.foot {
            let room = match l.marks {
                _ if l.left > 0.0 && l.left < 7200.0 => format!(" · {}", words::room(l.left)),
                0 if l.left > 0.0 => format!(" · {}", words::room(l.left)),
                0 => String::new(),
                1 => " · 1 marked moment".to_string(),
                n => format!(" · {n} marked moments"),
            };
            set_text(f, &format!("{}{room}", words::bytes(l.bytes)));
        }
        if let (Some(c), Some(b), Some(n)) = (&a.level, &a.mute, &a.level_note) {
            if (c.doubleValue() - l.level as f64).abs() > 0.02 {
                c.setDoubleValue(l.level as f64);
            }
            show_loudness(b, l.level);
            let (_, cant) = app::session().map_or((false, false), |s| s.hushed());
            for x in [&**c as &NSControl, &**b] {
                x.setEnabled(!cant || l.level < 1.0);
            }
            let both = l.also.as_ref().map(|a| format!(" and {}", app::short(&a.1, 18))).unwrap_or_default();
            let t = match l.level {
                _ if cant => "macOS won't let Myna turn this app down. Allow the sound in Set Up and Check.".to_string(),
                x if x <= 0.0 => format!("You don't hear {}{both}. The recording has the full sound.", app::short(app, 22)),
                x if x < 1.0 => "Quieter only for you. The recording has the full sound.".to_string(),
                _ => "Turn it down for you, and it is still recorded in full.".to_string(),
            };
            set_text(n, &t);
        }
        if let (Some(w), Some(n)) = (&a.hide, &a.hide_note) {
            let on = l.hiding == Hiding::Yes;
            // Moving the window takes a moment, and until then the switch keeps what the person chose.
            let fresh = NSProcessInfo::processInfo().systemUptime() - p.pressed.get() < 1.5;
            if (w.state() == NSControlStateValueOn) != on && !busy && !fresh {
                w.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
            }
            set_text(
                n,
                match l.hiding {
                    Hiding::Yes => "Out of sight and still recorded. Click the app in the Dock to get it back.",
                    Hiding::FullScreen => "It fills the screen, so it is recorded where it is.",
                    Hiding::WontStay => "This app takes its window back, so leave it open, behind others if you like.",
                    Hiding::StopsDrawing => "This app stops drawing out of sight, so leave it open, behind others if you like.",
                    Hiding::No if sys::trusted() => "It leaves the screen, and the recording goes on.",
                    Hiding::No => "Needs your permission once.",
                },
            );
        }
        if let Some(w) = &a.trouble {
            let t = match l.trouble {
                Some(Trouble::Minimized) => "The window is minimized, so only the sound is new. Bring it back, or allow Accessibility in Set Up and Check.",
                Some(Trouble::NoWindow) => "The app has no window open. The sound goes on.",
                Some(Trouble::NoPicture) => "macOS stopped sending the picture. Asking for it again…",
                Some(Trouble::MayNotHear) => "macOS doesn't let Myna hear this app, so there may be no sound. Allow it in Set Up and Check.",
                Some(Trouble::NoSound) => "macOS sends no sound of this app. Asking for it again…",
                None => "",
            };
            set_text(w, t);
            if w.isHidden() != t.is_empty() {
                w.setHidden(t.is_empty());
            }
        }
    });
    fit();
}

fn update_ready() {
    fill_list_once();
    let said = p(|p| p.said.borrow().clone());
    let (cfg, also) = (app::settings(), app::also());
    p(|p| {
        let a = p.parts.borrow();
        if let Some(b) = &a.start {
            b.setEnabled(!a.offers.is_empty());
        }
        if let Some(b) = &a.also {
            show_also(b, &also);
        }
        let now = a.popup.as_ref().and_then(|b| b.selectedItem()).and_then(|i| a.offers.get(i.tag() as usize).cloned());
        if let Some(n) = &a.hide_note {
            set_text(
                n,
                &match (&now, sys::trusted()) {
                    (_, false) => "Needs your permission once. Then you can also minimize it.".to_string(),
                    (Some(o), true) if cfg.hide => format!("{} leaves the screen when recording starts. Click it in the Dock to get it back.", app::short(&o.name, 20)),
                    _ => "You can still minimize it while recording.".to_string(),
                },
            );
        }
        if let Some(o) = &a.others {
            let meeting = now.as_ref().is_some_and(|n| n.meeting);
            if o.isHidden() == meeting {
                o.setHidden(!meeting);
            }
        }
        if let Some(f) = &a.foot {
            let dir = app::folder();
            let free = sys::free_space(&dir).or_else(|| dir.parent().and_then(sys::free_space)).unwrap_or(0);
            set_text(f, &words::room(size::seconds_left(free, 0, 0.0, size::bits((1920, 1080), cfg.fps, cfg.quality, cfg.hevc))));
        }
        if let (Some(t), Some(i)) = (&a.over, &a.picture) {
            let words = match (&said, &now) {
                (Some(t), _) => t.clone(),
                (None, None) => "Open the app you want to record, and it shows up here.".into(),
                _ => String::new(),
            };
            // A message goes before the picture.
            let shown = said.is_some() || i.image().is_none();
            set_text(t, &words);
            t.setHidden(!shown);
            i.setHidden(said.is_some());
        }
    });
    fit();
}

/// Grows or shrinks the popover when a line appears or goes.
fn fit() {
    let Some(o) = p(|p| p.popover.borrow().clone()) else { return };
    let Some(v) = o.contentViewController().map(|c| c.view()) else { return };
    let z = v.fittingSize();
    if z.height <= 40.0 {
        return;
    }
    // The window is measured by itself, since the popover may have the right size already while it doesn't. Its
    // top stays where it is.
    if let Some(w) = p(|p| p.window.borrow().clone()).filter(|w| w.isVisible()) {
        let f = w.frame();
        if (z.height - w.contentRectForFrameRect(f).size.height).abs() > 0.5 {
            let n = w.frameRectForContentRect(NSRect::new(f.origin, z)).size;
            w.setFrame_display(NSRect::new(NSPoint::new(f.origin.x, f.origin.y + f.size.height - n.height), n), true);
        }
    }
    if (z.height - o.contentSize().height).abs() > 0.5 {
        o.setContentSize(z);
    }
}

fn fill_list_once() {
    if p(|p| p.parts.borrow().popup.as_ref().is_some_and(|b| b.numberOfItems() == 0)) {
        fill_list();
        snap();
    }
}

fn fill_list() {
    let all = app::offers();
    let pick = app::chosen(&all);
    let Some(b) = p(|p| p.parts.borrow().popup.clone()) else { return };
    let same = p(|p| p.parts.borrow().offers == all) && b.numberOfItems() > 0;
    if !same {
        let m = NSMenu::new(mtm());
        m.setAutoenablesItems(false);
        let meetings = all.iter().any(|o| o.meeting);
        let (mut was, mut at) = (None, 0);
        for (i, o) in all.iter().enumerate() {
            if meetings && was != Some(o.meeting) {
                m.addItem(&NSMenuItem::sectionHeaderWithTitle(&s(if o.meeting { "Meetings" } else { "Other Apps" }), mtm()));
                was = Some(o.meeting);
            }
            let t = if o.meeting && !pick::is_browser(&o.app) || o.title == o.name {
                o.title.clone()
            } else if o.several || pick::is_browser(&o.app) {
                format!("{}: {}", o.name, o.title)
            } else {
                o.name.clone()
            };
            let it = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm()), &s(&app::short(&t, 46)), None, &s("")) };
            it.setTag(i as NSInteger);
            it.setEnabled(true);
            it.setImage(app_icon(&o.app, 18.0).as_deref());
            m.addItem(&it);
            if Some(i) == pick {
                at = m.numberOfItems() - 1;
            }
        }
        b.setMenu(Some(&m));
        if !all.is_empty() {
            b.selectItemAtIndex(at);
        }
        p(|p| p.parts.borrow_mut().offers = all);
    }
}

/// Asks macOS for a picture of the chosen window as it is now.
fn snap() {
    let o = p(|p| {
        let a = p.parts.borrow();
        let i = a.popup.as_ref()?.selectedItem()?.tag();
        a.offers.get(i as usize).cloned()
    });
    let Some(o) = o else { return };
    if p(|p| p.snapping.replace(true)) {
        return;
    }
    let win = crate::windows::list(Some(o.pid)).into_iter().find(|w| w.id == o.win);
    in_background("a preview", move || {
        let done = |i: Option<CFRetained<CGImage>>| {
            let i = i.map(Carry);
            on_main(move || {
                p(|p| p.snapping.set(false));
                if p(|p| p.kind.get()) == Some(Kind::Ready) {
                    show_picture(i.map(|i| i.take()));
                }
            });
        };
        match win.filter(|w| w.on_screen) {
            Some(w) => {
                let k = (SHOW.0 * 2.0 / w.w).min(SHOW.1 * 2.0 / w.h).min(2.0);
                capture::snapshot(w.id, (((w.w * k) as u32).max(2), ((w.h * k) as u32).max(2)), done);
            }
            None => done(None),
        }
    });
}

fn show_picture(i: Option<CFRetained<CGImage>>) {
    let img = i.map(|i| NSImage::initWithCGImage_size(<NSImage as objc2::AllocAnyThread>::alloc(), &i, NSSize::ZERO));
    p(|p| {
        if let Some(v) = &p.parts.borrow().picture {
            v.setImage(img.as_deref());
        }
    });
    if p(|p| p.kind.get()) == Some(Kind::Ready) {
        update(true);
    }
}

static SMALL: Mutex<Option<Small>> = Mutex::new(None);
/// The number of the picture shown last.
static LAST: AtomicU64 = AtomicU64::new(0);

/// Lets go of what making small pictures took.
pub fn rest() {
    if !is_open() {
        *SMALL.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

thread_local! {
    static LOOKS: DispatchRetained<DispatchQueue> = DispatchQueue::new("app.myna.look", None);
}

/// The newest picture of the recording itself, which is the proof that it goes on. Up to ten times a second,
/// only when there is a new one, and never bigger than it is shown.
fn show_live() {
    let Some(se) = app::session() else { return };
    let n = se.facts.new.load(SeqCst);
    let none = p(|p| p.parts.borrow().picture.as_ref().is_some_and(|v| v.image().is_none()));
    if !none && LAST.load(SeqCst) == n || p(|p| p.snapping.replace(true)) {
        return;
    }
    LAST.store(n, SeqCst);
    LOOKS.with(|q| {
        q.exec_async(move || {
            let i = guard("a look", || {
                let shot = se.newest()?;
                let mut g = SMALL.lock().unwrap_or_else(|e| e.into_inner());
                if g.is_none() {
                    *g = Small::new();
                }
                g.as_mut()?.of(&shot, SHOWN)?.image().map(Carry)
            })
            .flatten();
            on_main(move || {
                p(|p| p.snapping.set(false));
                if p(|p| p.kind.get()) == Some(Kind::Live) {
                    let img = i.map(|i| i.take()).map(|i| NSImage::initWithCGImage_size(<NSImage as objc2::AllocAnyThread>::alloc(), &i, NSSize::ZERO));
                    p(|p| {
                        if let (Some(v), Some(i)) = (&p.parts.borrow().picture, &img) {
                            v.setImage(Some(i));
                        }
                    });
                }
            });
        })
    });
}

// ---- for the check ------------------------------------------------------------------------------------------

/// Builds every page once, unseen, and tells what looks wrong in it.
pub fn look_at_pages() -> Vec<(bool, String)> {
    let mut rows = vec![];
    let x = Saved { title: "A test".into(), files: vec!["/tmp/A test 2026-12-29 at 17.30.mp4".into()], seconds: 2880.0, bytes: 812_000_000, why: Why::MeetingOver, picture: None, marks: 2, heard: false };
    let y = Target { pid: 0, app: "us.zoom.xos".into(), name: "zoom.us".into(), win: 0, fixed: false };
    for (name, f) in [
        ("welcome", Box::new(|g: &NSStackView, _: &mut Parts| allow(g)) as Box<dyn Fn(&NSStackView, &mut Parts)>),
        ("offer", Box::new(move |g: &NSStackView, _: &mut Parts| offered(g, &y, "Zoom Meeting"))),
        ("call", Box::new(|g: &NSStackView, _: &mut Parts| called(g, "net.whatsapp.WhatsApp", "WhatsApp"))),
        ("choosing", Box::new(ready)),
        ("recording", Box::new(live)),
        ("saved", Box::new(move |g: &NSStackView, a: &mut Parts| saved(g, a, &Some(x.clone())))),
    ] {
        let r = guard(name, || {
            let mut parts = Parts::default();
            let page = stack(true, 12.0, &[]);
            wide(&page, WIDE);
            f(&page, &mut parts);
            let v = plain(mtm());
            pin(&page, &v, EDGE, EDGE, EDGE, EDGE);
            let z = v.fittingSize();
            v.setFrame(area(z.width, z.height));
            v.layoutSubtreeIfNeeded();
            (z, look_over(&v))
        });
        rows.push(match r {
            Some((z, bad)) if bad.is_empty() => (true, format!("Panel, {name}: {:.0}x{:.0}", z.width, z.height)),
            Some((z, bad)) => (false, format!("Panel, {name}: {:.0}x{:.0}, {}", z.width, z.height, bad.join("; "))),
            None => (false, format!("Panel, {name}: macOS would not build it")),
        });
    }
    rows
}
