//! What macOS has to allow, and the check that tries everything on this Mac.
use crate::form::*;
use crate::kit::*;
use crate::util::{guard, log, log_tail, on_main, on_main_after, VERSION};
use crate::tap::{ask_to_hear, may_hear, May};
use crate::mic::{self, Mic};
use crate::{app, check, panel, prefs, sys};
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

struct Win {
    win: Retained<NSWindow>,
    form: Form,
}

#[derive(Clone, PartialEq, Default)]
struct Made {
    record: bool,
    trust: bool,
    hear: Option<May>,
    asked: (bool, bool),
    asked_sound: bool,
    rows: Vec<(bool, String)>,
    busy: Option<String>,
    copied: bool,
    mic: Mic,
    recording: bool,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
    static MADE: RefCell<Option<Made>> = const { RefCell::new(None) };
    static ASKED: Cell<(bool, bool)> = const { Cell::new((false, false)) };
    static ASKED_SOUND: Cell<bool> = const { Cell::new(false) };
    static COPIED: Cell<bool> = const { Cell::new(false) };
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

fn win() -> Option<Retained<NSWindow>> {
    WIN.with(|w| w.borrow().as_ref().map(|w| w.win.clone()))
}
pub fn is_open() -> bool {
    win().is_some_and(|w| w.isVisible() || w.isMiniaturized())
}
/// Once closed, it need not stay in memory.
pub fn let_go() {
    if !is_open() && check::busy().is_none() {
        MADE.with(|m| m.borrow_mut().take());
        let old = WIN.with(|w| w.borrow_mut().take());
        drop(old);
    }
}

pub fn ready() -> bool {
    if win().is_none() {
        let (w, form) = prefs::window("Set Up Myna", 460.0);
        WIN.with(|c| *c.borrow_mut() = Some(Win { win: w, form }));
    }
    fill();
    win().is_some()
}
pub fn content() -> Option<Retained<NSView>> {
    win().and_then(|w| w.contentView())
}

pub fn open() {
    panel::close();
    if !ready() {
        return;
    }
    if let Some(w) = win() {
        app::bring_forward(&w);
    }
    if TIMER.with(|t| t.borrow().is_some()) {
        return;
    }
    // Permissions are given elsewhere, so the page looks now and then whether they have come.
    let b = block2::RcBlock::new(|t: std::ptr::NonNull<NSTimer>| {
        if !is_open() {
            unsafe { t.as_ref() }.invalidate();
            TIMER.with(|t| t.borrow_mut().take());
            return;
        }
        guard("the set-up page", fill);
    });
    let t = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0, true, &b) };
    TIMER.with(|c| *c.borrow_mut() = Some(t));
}

pub fn refresh() {
    if is_open() {
        fill();
    }
}

fn card(good: bool, title: &str, text: &str, buttons: &[&NSButton]) -> Retained<NSView> {
    let v = plain(mtm());
    let icon = image_view(Some(&symbol_at(if good { sign::GOOD } else { sign::TODO }, 18.0)));
    icon.setContentTintColor(Some(&*if good { NSColor::systemGreenColor() } else { NSColor::controlAccentColor() }));
    wide(&icon, 24.0);
    left(&icon, &v, 12.0);
    top(&icon, &v, 12.0);
    let room = WIDE - 60.0;
    let words = stack(true, 5.0, &[&prose(title, Style::Headline, Ink::First, room), &prose(text, Style::Body, Ink::Second, room)]);
    if !buttons.is_empty() {
        let b: Vec<&NSView> = buttons.iter().map(|b| b as &NSView).collect();
        let r = stack(false, 8.0, &b);
        if let Some(l) = words.arrangedSubviews().lastObject() {
            words.addArrangedSubview(&r);
            words.setCustomSpacing_afterView(10.0, &l);
        }
    }
    v.addSubview(&words);
    after(&words, &icon, 10.0);
    top(&words, &v, 12.0);
    bottom(&words, &v, 13.0);
    words.trailingAnchor().constraintLessThanOrEqualToAnchor_constant(&v.trailingAnchor(), -12.0).setActive(true);
    v
}

/// For a Mac without a microphone, on which WhatsApp lets nobody take a call. Nothing at all where there is one.
fn mic_card(m: Mic, free: bool) -> Option<Retained<NSView>> {
    let add = |t: &str| {
        // After this press, since macOS's question for the password holds everything up.
        let b = button(t, || on_main_after(60, mic::put_in));
        b.setEnabled(free);
        b
    };
    let remove = || {
        let b = button("Remove…", || on_main_after(60, mic::take_out));
        b.setEnabled(free);
        b
    };
    Some(match m {
        Mic::Unknown | Mic::Real => return None,
        Mic::None => card(false, "Taking a WhatsApp call on this Mac", "This Mac has no microphone, and without one WhatsApp won't let you answer. Myna can add a silent one: you hear the call, nobody hears you, and the sound can go into your recording. macOS asks for your password once, and all sound stops for a second.", &[&add("Add Silent Mic…")]),
        Mic::Busy => card(false, "Taking a WhatsApp call on this Mac", "One moment. The Mac's sound starts anew…", &[]),
        Mic::Silent => card(true, "You can take calls on this Mac", "The silent microphone is in place. Answer in WhatsApp on this Mac or on its website, and allow the microphone when it asks. Nobody hears you, so tell them that you only listen.", &[&remove()]),
        Mic::Refused => card(false, "macOS didn't take the silent microphone", "Restarting the Mac can help. If it doesn't, press Copy Report below and paste it in a bug report.", &[&add("Try Again…"), &remove()]),
    })
}

fn settings_page(which: &str) {
    if let Some(u) = NSURL::URLWithString(&s(&format!("x-apple.systempreferences:com.apple.preference.security?{which}"))) {
        NSWorkspace::sharedWorkspace().openURL(&u);
    }
}

fn fill() {
    mic::look();
    let now = Made { mic: mic::now(), recording: app::session().is_some(), record: sys::may_record(), trust: sys::trusted(), hear: may_hear(), asked: ASKED.get(), asked_sound: ASKED_SOUND.get(), rows: check::rows(), busy: check::busy(), copied: COPIED.get() };
    if MADE.with(|m| m.borrow().as_ref() == Some(&now)) {
        return;
    }
    let Some((view, form)) = WIN.with(|w| w.borrow().as_ref().map(|w| (w.win.clone(), Form { view: w.form.view.clone() }))) else { return };
    guard("the set-up page", || {
        form.clear();
        let ask = button(if now.asked.0 { "Open System Settings" } else { "Allow…" }, || {
            let first = !ASKED.get().0;
            ASKED.set((true, ASKED.get().1));
            // macOS shows its own question only once. After that only its settings page helps.
            if !sys::ask_to_record() && !first {
                settings_page("Privacy_ScreenCapture");
            }
            on_main_after(30, refresh);
        });
        let again = button("Reopen Myna", app::restart);
        if !now.record {
            (if now.asked.0 { &again } else { &ask }).setKeyEquivalent(&s("\r"));
        }
        let one = if now.record {
            card(true, "Myna may record", "Only the app you pick, its window and its sound. The microphone is never used.", &[])
        } else if now.asked.0 {
            card(false, "Recording a window and its sound", "In System Settings, switch Myna on under Screen & System Audio Recording. Then macOS wants Myna opened again.", &[&again, &ask])
        } else {
            card(false, "Recording a window and its sound", "macOS asks you to allow this once. Myna records only the app you pick, never the microphone, and nothing leaves this Mac.", &[&ask])
        };
        let trust = button(if now.asked.1 { "Open System Settings" } else { "Allow…" }, || {
            let first = !ASKED.get().1;
            ASKED.set((ASKED.get().0, true));
            if !sys::ask_for_trust() && !first {
                settings_page("Privacy_Accessibility");
            }
            on_main_after(30, refresh);
        });
        if now.record && !now.trust && now.hear.is_none_or(|h| h == May::Yes) {
            trust.setKeyEquivalent(&s("\r"));
        }
        let two = if now.trust {
            card(true, "Minimized windows are recorded too", "Myna moves the window out of sight for you, since macOS records nothing of a minimized one, and puts it back afterwards.", &[])
        } else {
            card(false, "Recording while the window is minimized", "macOS stops the picture of a minimized window. With Accessibility allowed, Myna moves the window out of sight instead and puts it back afterwards. It is a wide permission: Myna uses it only to move the window it records. Without it, minimizing leaves only the sound.", &[&trust])
        };
        let sound = now.hear.map(|h| {
            let b = button(if now.asked_sound || h == May::No { "Open System Settings" } else { "Allow…" }, move || {
                let first = !ASKED_SOUND.replace(true);
                if h == May::No || !first || !ask_to_hear(|ok| {
                    log(&format!("asked about sound: {ok}"));
                    on_main(refresh);
                }) {
                    settings_page("Privacy_AudioCapture");
                }
                on_main_after(30, refresh);
            });
            if now.record && h != May::Yes {
                b.setKeyEquivalent(&s("\r"));
            }
            match h {
                May::Yes => card(true, "Myna may hear the app", "Its sound comes straight from the Mac's sound system, a browser's too.", &[]),
                May::No => card(false, "Hearing the app you record", "In System Settings, under Screen & System Audio Recording, switch Myna on in the list called System Audio Recording Only.", &[&b]),
                May::Unasked => card(false, "Hearing the app you record", "macOS 27 asks for the sound on its own. Without it, recordings of many apps stay silent. Myna hears only the app you pick, and only while you record.", &[&b]),
            }
        });
        let mut cards: Vec<&NSView> = vec![&one];
        cards.extend(sound.as_deref());
        cards.push(&two);
        form.group("", &cards, "");
        if let Some(c) = mic_card(now.mic, !now.recording) {
            form.group("Calls", &[&c], "");
        }
        let run = button(now.busy.as_deref().map_or("Run Check", |_| "Checking…"), check::start);
        run.setEnabled(now.busy.is_none() && now.record);
        if now.record && now.trust && now.rows.is_empty() && now.hear.is_none_or(|h| h == May::Yes) {
            run.setKeyEquivalent(&s("\r"));
        }
        let about = match &now.busy {
            Some(b) => b.clone(),
            None if !now.record => "It needs the first permission.".into(),
            None => "Takes half a minute. Myna opens a small test window, plays a tone too soft to notice, hides and minimizes the window, and looks at what was recorded.".into(),
        };
        let mut rows = vec![row("Try everything on this Mac", &about, Some(&run))];
        if !now.rows.is_empty() {
            let list = stack(true, 5.0, &[]);
            for (ok, t) in &now.rows {
                let i = image_view(Some(&symbol_at(if *ok { sign::GOOD } else { sign::BAD }, 12.0)));
                i.setContentTintColor(Some(&*if *ok { NSColor::systemGreenColor() } else { NSColor::systemRedColor() }));
                wide(&i, 16.0);
                let line = stack(false, 7.0, &[&i, &prose(t, Style::Callout, Ink::First, WIDE - 50.0)]);
                line.setAlignment(NSLayoutAttribute::Top);
                list.addArrangedSubview(&line);
            }
            let v = plain(mtm());
            pin(&list, &v, 11.0, 12.0, 11.0, 12.0);
            rows.push(v);
        }
        let copy = button(if now.copied { "Copied" } else { "Copy Report" }, copy_report);
        copy.setEnabled(now.busy.is_none());
        rows.push(row("Report", "Paste it in a bug report on GitHub. It holds no recording and no window titles.", Some(&copy)));
        let r: Vec<&NSView> = rows.iter().map(|r| &**r).collect();
        let (a, b, c) = sys::os_version();
        form.group("Check", &r, &format!("Myna {VERSION} on macOS {a}.{b}.{c}. Myna lives in the menu bar, at the top right of the screen."));
        if now.record && !app::settings().met {
            app::change_settings(|s| s.met = true);
        }
        prefs::fit(&view, &form);
    });
    MADE.with(|m| *m.borrow_mut() = Some(now));
}

pub fn report() -> String {
    let (a, b, c) = sys::os_version();
    let mb = sys::my_usage().mb;
    let mut t = format!("Myna {VERSION}, macOS {a}.{b}.{c}, {}, made for macOS {}\n", sys::fact(c"hw.model").unwrap_or_default(), sys::made_for().unwrap_or("?".into()));
    t += &format!("may record: {}, may hear apps: {:?}, may move windows: {}, memory now {mb:.0} MB\n", sys::may_record(), may_hear(), sys::trusted());
    for (ok, r) in check::rows() {
        t += &format!("{} {r}\n", if ok { "ok  " } else { "FAIL" });
    }
    t += "\nlog\n";
    t += &log_tail(120).join("\n");
    t
}

pub fn copy_report() {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    pb.setString_forType(&s(&report()), unsafe { NSPasteboardTypeString });
    log("report copied");
    COPIED.set(true);
    on_main_after(30, refresh);
    on_main_after(2500, || {
        COPIED.set(false);
        refresh();
    });
}
