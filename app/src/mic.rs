//! The silent microphone: puts it on this Mac and takes it off again. Apps like WhatsApp let nobody take a call
//! on a Mac without a microphone, not even only to listen. It stands in for one and hears nothing.
use crate::kit::s;
use crate::tap::{hal, Scope};
use crate::util::{guard, in_background, log, on_main};
use crate::{app, setup};
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_foundation::{NSAppleScript, NSBundle, NSString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::Duration;

/// Where macOS looks for such things. Written out in full wherever something is taken away.
const PLACE: &str = "/Library/Audio/Plug-Ins/HAL/MynaMic.driver";
const UID: &str = "app.myna.mic";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mic {
    /// Not looked yet.
    #[default]
    Unknown,
    /// This Mac has a real one, so nothing is needed.
    Real,
    /// There is none.
    None,
    /// The silent one is there, and apps see it.
    Silent,
    /// Its files are there, but macOS doesn't show it.
    Refused,
    /// Being put in or taken away right now.
    Busy,
}

static NOW: Mutex<Mic> = Mutex::new(Mic::Unknown);
static LOOKING: AtomicBool = AtomicBool::new(false);
static LOOKED: AtomicI64 = AtomicI64::new(0);

pub fn now() -> Mic {
    *NOW.lock().unwrap_or_else(|e| e.into_inner())
}
fn note(m: Mic) {
    let was = std::mem::replace(&mut *NOW.lock().unwrap_or_else(|e| e.into_inner()), m);
    if was != m {
        log(&format!("microphone: {m:?}"));
        on_main(setup::refresh);
    }
}

/// The devices one can listen to, by what the sound system calls them.
fn inputs() -> Vec<(u32, String)> {
    let Some(h) = hal() else { return vec![] };
    h.many(1, b"dev#").into_iter().filter(|d| h.count(*d, b"stm#", Scope::Input) > 0).map(|d| (d, h.text(d, b"uid ").unwrap_or_default())).filter(|d| !d.1.starts_with("app.myna.sound.")).collect()
}

fn look_now() -> Mic {
    let all = inputs();
    if all.iter().any(|d| d.1 == UID) {
        Mic::Silent
    } else if Path::new(PLACE).exists() {
        Mic::Refused
    } else if all.is_empty() {
        Mic::None
    } else {
        Mic::Real
    }
}

/// Looks again, off to the side, since the sound system may take its time.
pub fn look() {
    let t = crate::util::now();
    if now() == Mic::Busy || t - LOOKED.load(SeqCst) < 2000 || LOOKING.swap(true, SeqCst) {
        return;
    }
    in_background("looking for microphones", move || {
        let m = guard("looking for microphones", look_now).unwrap_or_default();
        LOOKED.store(crate::util::now(), SeqCst);
        LOOKING.store(false, SeqCst);
        if now() != Mic::Busy {
            note(m);
        }
    });
}

/// Has macOS ask for the person's password and then run this. Nothing of it is seen here. Main thread only.
fn as_admin(sh: &str, why: &str) -> Result<(), i64> {
    let q = |t: &str| t.replace('\\', "\\\\").replace('"', "\\\"");
    let t = format!("do shell script \"{}\" with prompt \"{}\" with administrator privileges", q(sh), q(why));
    let a = NSAppleScript::initWithSource(NSAppleScript::alloc(), &s(&t)).ok_or(-1i64)?;
    let mut e = None;
    unsafe { a.executeAndReturnError(Some(&mut e)) };
    match e {
        None => Ok(()),
        Some(d) => {
            let n: Option<Retained<objc2_foundation::NSNumber>> = d.objectForKey(&*NSString::from_str("NSAppleScriptErrorNumber")).and_then(|n| n.downcast().ok());
            Err(n.map_or(-1, |n| n.as_i64()))
        }
    }
}

pub fn put_in() {
    if app::session().is_some() || now() == Mic::Busy {
        return;
    }
    let Some(from) = NSBundle::mainBundle().pathForResource_ofType(Some(&s("MynaMic")), Some(&s("driver"))) else { return log("the silent microphone did not come with this copy") };
    let from = from.to_string().replace('\'', "'\\''");
    note(Mic::Busy);
    let sh = format!(
        "/bin/mkdir -p /Library/Audio/Plug-Ins/HAL && /bin/rm -rf /Library/Audio/Plug-Ins/HAL/MynaMic.driver && /usr/bin/ditto --noqtn '{from}' /Library/Audio/Plug-Ins/HAL/MynaMic.driver && /usr/sbin/chown -R root:wheel /Library/Audio/Plug-Ins/HAL/MynaMic.driver && /bin/chmod -R u=rwX,go=rX /Library/Audio/Plug-Ins/HAL/MynaMic.driver && {{ /usr/bin/killall coreaudiod || true; }}"
    );
    let r = as_admin(&sh, "Myna puts a silent microphone on this Mac, so that WhatsApp lets you take calls here.");
    after(r, true);
}

pub fn take_out() {
    if app::session().is_some() || now() == Mic::Busy {
        return;
    }
    note(Mic::Busy);
    let r = as_admin("/bin/rm -rf /Library/Audio/Plug-Ins/HAL/MynaMic.driver && { /usr/bin/killall coreaudiod || true; }", "Myna takes its silent microphone off this Mac.");
    after(r, false);
}

/// The sound system starts anew and needs a moment to find what is there.
fn after(r: Result<(), i64>, put: bool) {
    if let Err(e) = r {
        // -128: the person pressed Cancel.
        log(&format!("the silent microphone was not {}: {e}", if put { "put in" } else { "taken away" }));
        note(Mic::Unknown);
        LOOKED.store(0, SeqCst);
        return look();
    }
    in_background("waiting for the microphone", move || {
        let mut m = Mic::Unknown;
        for i in 0..30 {
            std::thread::sleep(Duration::from_millis(500));
            m = guard("looking for microphones", look_now).unwrap_or_default();
            // Gone is only believed once the sound system has had time to come back.
            if (m == Mic::Silent) == put && i > 2 {
                break;
            }
        }
        if m == Mic::Silent {
            choose();
        } else if put {
            why_not();
        }
        note(m);
    });
}

/// With no other microphone chosen, this one is the one apps get.
fn choose() {
    let Some(h) = hal() else { return };
    let Some(ours) = inputs().into_iter().find(|d| d.1 == UID).map(|d| d.0) else { return };
    let chosen: u32 = h.one(1, b"dIn ").unwrap_or(0);
    if chosen == 0 {
        log(&format!("apps get the silent microphone by themselves: {}", h.set(1, b"dIn ", &ours) == 0));
    } else {
        log(&format!("the microphone apps get by themselves is the silent one: {}", chosen == ours));
    }
}

/// What macOS says of it, into the log, so that one can tell from afar. Only lines that name it.
fn why_not() {
    let o = std::process::Command::new("/usr/bin/log").args(["show", "--last", "1m", "--style", "compact", "--predicate", "eventMessage CONTAINS \"MynaMic\" OR eventMessage CONTAINS \"app.myna.mic\""]).output();
    let t = o.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let v: Vec<&str> = t.lines().filter(|l| l.contains("MynaMic") || l.contains("app.myna.mic")).collect();
    log(&format!("macOS does not show the silent microphone; it says {} thing(s) about it", v.len()));
    for l in &v[v.len().saturating_sub(12)..] {
        log(&format!("  {}", l.chars().take(300).collect::<String>()));
    }
}

/// For the report.
pub fn told() -> String {
    let all = inputs();
    format!("Microphones: {} real, the silent one: {:?}", all.iter().filter(|d| d.1 != UID).count(), look_now())
}
