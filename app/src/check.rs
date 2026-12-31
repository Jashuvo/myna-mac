//! The self-check: records a test window on this very Mac through everything that can happen to a window, and
//! tells in plain numbers what macOS did. Its report holds nothing of the person's.
use crate::encode::{Coded, Ears, Eyes};
use crate::recorder::{Finished, Order, Phase, Session, Why};
use crate::util::{guard, home, in_background, log, on_main, Carry};
use crate::{app, av, guardian, join, kit, mic, panel, prefs, setup, stage, sys, windows};
use myna_core::keys::Chord;
use myna_core::mp4::{mend, Mended};
use myna_core::names;
use myna_core::pick::{Target, Win};
use myna_core::settings::Settings;
use myna_core::size::Quality;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_media::CMTime;
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Row = (bool, String);

static ROWS: Mutex<Vec<Row>> = Mutex::new(vec![]);
static BUSY: Mutex<Option<String>> = Mutex::new(None);
static HALT: AtomicBool = AtomicBool::new(false);
static ENDED: Mutex<Option<Carry<Finished>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
pub fn rows() -> Vec<Row> {
    lock(&ROWS).clone()
}
pub fn busy() -> Option<String> {
    lock(&BUSY).clone()
}
/// Something more important begins, so a check that runs gives way.
pub fn rest() {
    HALT.store(true, SeqCst);
}

fn doing(t: &str) {
    log(&format!("check: {t}"));
    *lock(&BUSY) = Some(t.into());
    on_main(setup::refresh);
}
fn row(ok: bool, t: String) {
    log(&format!("check: {} {t}", if ok { "ok" } else { "FAIL" }));
    lock(&ROWS).push((ok, t));
    on_main(setup::refresh);
}
fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

pub fn start() {
    if busy().is_some() || app::session().is_some() {
        return;
    }
    HALT.store(false, SeqCst);
    lock(&ROWS).clear();
    doing("Looking at Myna's own parts…");
    looks();
    in_background("the check", || {
        guard("the encoders", encoders);
        if guard("the test recording", trial).is_none() {
            row(false, "The test recording stopped short".into());
        }
        nap(1500);
        sys::relieve();
        nap(200);
        row(true, format!("At rest afterwards: {:.0} MB of memory", sys::my_usage().mb));
        *lock(&BUSY) = None;
        on_main(setup::refresh);
    });
}

/// On the main thread: whether every page can be built and nothing in it is out of place.
fn looks() {
    if let Some(at) = guardian::stopped_at() {
        row(false, format!("The start before this one stopped at: {at}"));
    }
    let missing = kit::missing();
    row(missing.is_empty(), if missing.is_empty() { "Symbols: all there".into() } else { format!("Symbols this Mac lacks: {}", missing.join(", ")) });
    for r in panel::look_at_pages() {
        row(r.0, r.1);
    }
    let r = join::look_at_page();
    row(r.0, r.1);
    // Whatever the pages leave behind would show here.
    let before = sys::my_usage().mb;
    for _ in 0..12 {
        objc2::rc::autoreleasepool(|_| panel::look_at_pages());
    }
    sys::relieve();
    let more = sys::my_usage().mb - before;
    row(more < 6.0, format!("Making every page of the panel 12 times left {more:.1} MB behind"));
    for (name, ready, view) in [("Settings", prefs::ready as fn() -> bool, prefs::content as fn() -> Option<Retained<objc2_app_kit::NSView>>), ("Set-up", setup::ready, setup::content)] {
        let bad = guard(name, || {
            ready();
            view().map(|v| {
                v.layoutSubtreeIfNeeded();
                kit::look_over(&v)
            })
        })
        .flatten();
        match bad {
            Some(b) if b.is_empty() => row(true, format!("{name} page: fine")),
            Some(b) => row(false, format!("{name} page: {}", b.join("; "))),
            None => row(false, format!("{name} page: macOS would not build it")),
        }
    }
    let sign = app::sign_button().is_some();
    row(sign, if sign { "The sign is in the menu bar".into() } else { "macOS does not show the sign in the menu bar. See System Settings, Menu Bar".into() });
    row(true, mic::told());
    let c = app::settings();
    let show = |c: Option<Chord>| c.map_or("none".into(), |c| c.show());
    let u = sys::my_usage();
    row(true, format!("Before the test recording: {:.0} MB of memory, {:.1} s of processor time since Myna opened", u.mb, u.ms / 1000.0));
    let taken = app::taken_shortcuts();
    row(taken.is_empty(), format!("Shortcuts: {}, {}, {}, {}, {}{}", show(c.record), show(c.pause), show(c.tuck), show(c.mark), show(c.mute), if taken.is_empty() { String::new() } else { format!("; other apps have number {taken:?}") }));
    let n = guardian::REVIVED.load(SeqCst);
    row(n == 0, format!("Opened again after a crash: {n} times this week"));
}

/// The encoders on their own, as fast as they go.
fn encoders() {
    doing("Trying the encoders…");
    for hevc in [false, true] {
        let name = if hevc { "HEVC" } else { "H.264" };
        let (n, bytes, spec) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (n2, b2, s2) = (n.clone(), bytes.clone(), spec.clone());
        let e = Eyes::new((1920, 1080), 30, 3_000_000, hevc, Quality::Good, move |c| {
            if let Coded::Picture { data, spec, .. } = c {
                n2.fetch_add(1, SeqCst);
                b2.fetch_add(data.len() as u64, SeqCst);
                if spec.is_some_and(|s| s.config.len() > 20) {
                    s2.store(true, SeqCst);
                }
            }
        });
        match e {
            Ok(e) => {
                let Some(p) = e.black() else { return row(false, format!("{name}: no picture to encode")) };
                let t = Instant::now();
                for i in 0..90u64 {
                    e.encode(&p, i * 3000, i == 0);
                }
                e.flush();
                let ms = t.elapsed().as_secs_f64() * 1000.0 / 90.0;
                let ok = n.load(SeqCst) == 90 && spec.load(SeqCst);
                row(ok, format!("{name}: {} of 90 pictures, {ms:.1} ms each, on the media chip: {}, described itself: {}", n.load(SeqCst), e.on_chip, spec.load(SeqCst)));
            }
            Err(c) => row(false, format!("{name}: no encoder, code {c}")),
        }
    }
    match Ears::new(128_000) {
        Ok(mut e) => {
            let (mut n, mut bytes) = (0u32, 0usize);
            let s: Vec<f32> = (0..96_000).map(|i| ((i / 2) as f32 * 0.05).sin() * 0.3).collect();
            let mut out = |p: &[u8]| {
                n += 1;
                bytes += p.len();
            };
            for c in s.chunks(1920) {
                e.push(c, &mut out);
            }
            e.finish(&mut out);
            // One second is 47 packets, plus one to three that the encoder adds before and after.
            row((47..=51).contains(&n), format!("AAC: {n} packets for one second, {bytes} bytes, {} samples ahead", e.lead));
        }
        Err(c) => row(false, format!("AAC: no encoder, code {c}")),
    }
}

// ---- the test recording -------------------------------------------------------------------------------------

struct Actor {
    child: Child,
    to: ChildStdin,
    said: Receiver<String>,
}
impl Drop for Actor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Actor {
    fn enter() -> Option<Actor> {
        let mut child = Command::new(std::env::current_exe().ok()?).arg("--stage").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let (to, from) = (child.stdin.take()?, child.stdout.take()?);
        let (tx, said) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(from).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        let a = Actor { child, to, said };
        (a.said.recv_timeout(Duration::from_secs(8)).ok()? == "ready").then_some(a)
    }
    fn tell(&mut self, t: &str) {
        let _ = writeln!(self.to, "{t}");
        let _ = self.to.flush();
    }
    /// What the window knows of itself: whether macOS says it can be seen, and how often it has drawn.
    fn ask(&mut self) -> Option<(bool, u64, bool, bool)> {
        while self.said.try_recv().is_ok() {}
        self.tell("tell");
        let l = self.said.recv_timeout(Duration::from_secs(2)).ok()?;
        let get = |k: &str| l.split(' ').find_map(|p| p.strip_prefix(k)).and_then(|v| v.parse::<u64>().ok());
        Some((get("seen=")? == 1, get("drawn=")?, get("minimized=")? == 1, get("hidden=")? == 1))
    }
    fn window(&self) -> Option<Win> {
        windows::list(Some(self.child.id() as i32)).into_iter().find(|w| w.title == stage::TITLE || (w.w - stage::SIZE.0).abs() < 2.0)
    }
}

fn ended(f: Finished) {
    *lock(&ENDED) = Some(Carry(f));
}

struct Seen {
    /// New pictures a second, and how often the window itself drew.
    pictures: f64,
    drawn: f64,
    heard: bool,
    /// The loudest of it, in dB.
    top: f64,
    visible: bool,
}

fn watch(se: &Session, a: &mut Actor, ms: u64) -> Seen {
    let drawn = a.ask().map_or(0, |x| x.1);
    let (n, t) = (se.facts.new.load(SeqCst), Instant::now());
    se.facts.loud.store(0, SeqCst);
    nap(ms);
    let secs = t.elapsed().as_secs_f64();
    let now = a.ask();
    Seen {
        pictures: (se.facts.new.load(SeqCst) - n) as f64 / secs,
        drawn: now.map_or(0.0, |x| (x.1.saturating_sub(drawn)) as f64 / secs),
        heard: se.facts.loud.load(SeqCst) > 1_500,
        top: 20.0 * (se.facts.loud.load(SeqCst).max(1) as f64 / 1e6).log10(),
        visible: now.is_some_and(|x| x.0),
    }
}

fn tell(name: &str, s: &Seen, more: &str) {
    row(
        s.pictures >= 15.0 && s.heard,
        format!("{name}: {:.0} pictures a second, sound {}{more} (the window drew {:.0} a second, macOS told it that it is {})", s.pictures, if s.heard { "heard" } else { "MISSING" }, s.drawn, if s.visible { "in view" } else { "out of view" }),
    );
}

/// The longest wait for a new picture within this time.
fn gap(se: &Session, ms: u64) -> f64 {
    let (t, mut n, mut last, mut most) = (Instant::now(), se.facts.new.load(SeqCst), Instant::now(), 0f64);
    while t.elapsed() < Duration::from_millis(ms) {
        nap(20);
        let m = se.facts.new.load(SeqCst);
        if m != n {
            n = m;
            most = most.max(last.elapsed().as_secs_f64());
            last = Instant::now();
        }
    }
    most.max(last.elapsed().as_secs_f64())
}

fn trial() {
    let dir = home().join("Library/Caches/Myna/check");
    let _ = std::fs::remove_dir_all(&dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return row(false, "No place for a test file".into());
    }
    let r = run_trial(&dir);
    if let Err(e) = r {
        row(false, e);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn run_trial(dir: &Path) -> Result<(), String> {
    doing("Opening the test window. If macOS asks, press Allow…");
    let mut a = Actor::enter().ok_or("The test window did not open")?;
    nap(700);
    let w = a.window().ok_or("macOS does not list the test window")?;
    let cfg = Settings { folder: dir.to_string_lossy().to_string(), ends: false, hide: false, ..Default::default() };
    *lock(&ENDED) = None;
    let before = sys::my_usage();
    let t = Instant::now();
    let se = Session::start(Target { pid: w.pid, app: w.app.clone(), name: w.name.clone(), win: w.id, fixed: true }, "Check".into(), None, 1.0, cfg, 1, ended);
    let failed = || lock(&ENDED).as_ref().map(|f| format!("The test recording did not start: {:?}", f.0.why));
    while se.live().phase == Phase::Starting {
        if let Some(e) = failed() {
            return Err(e);
        }
        if t.elapsed() > Duration::from_secs(70) {
            se.order(Order::Stop(Why::Asked));
            return Err("The test recording did not start within 70 seconds".into());
        }
        nap(20);
    }
    let first = t.elapsed();
    while se.facts.new.load(SeqCst) == 0 && t.elapsed() < Duration::from_secs(6) {
        nap(10);
    }
    row(se.facts.new.load(SeqCst) > 0, format!("Under way after {} ms, first picture after {} ms", first.as_millis(), t.elapsed().as_millis()));
    let played = scenes(&se, &mut a, dir, &w);
    let used = sys::my_usage();
    let wall = t.elapsed().as_secs_f64();
    let live = se.live();
    se.order(Order::Stop(Why::Asked));
    let t = Instant::now();
    let f = loop {
        if let Some(f) = lock(&ENDED).take() {
            break f.take();
        }
        if t.elapsed() > Duration::from_secs(15) {
            return Err("The test recording did not end within 15 seconds".into());
        }
        nap(10);
    };
    let ending = t.elapsed();
    played?;
    let f = f.written;
    let file = f.files.first().ok_or("No file came of it")?;
    let elapsed = live.elapsed as f64 / 1e9;
    let p = playable(file);
    row(
        p.as_ref().is_some_and(|p| p.plays && p.pictures == 1 && p.sounds == 1 && (p.seconds - elapsed).abs() < 0.7),
        match p {
            Some(p) => format!("The file: plays {}, {:.2} s of {elapsed:.2} s, {} picture and {} sound track, {} kB, finished in {} ms", p.plays, p.seconds, p.pictures, p.sounds, f.bytes / 1000, ending.as_millis()),
            None => "The file: macOS can't open it".into(),
        },
    );
    let n = playable(file).map_or(0, |p| p.chapters);
    // The beginning, and the one moment marked.
    row(n == 2, format!("Marked moments: macOS sees {n} chapters"));
    let alone = myna_core::pen::sound_beside(file).ok().and_then(|f| playable(&f));
    row(
        alone.as_ref().is_some_and(|p| p.plays && p.pictures == 0 && p.sounds == 1 && (p.seconds - elapsed).abs() < 0.7),
        alone.as_ref().map_or("The sound on its own: could not be saved".into(), |p| format!("The sound on its own: plays {}, {:.2} s", p.plays, p.seconds)),
    );
    if let Some(sound) = alone.as_ref().map(|_| file.with_extension("m4a")) {
        together(file, &sound, elapsed);
    }
    let (cpu, wakes) = used.since(&before, wall);
    let canvas = se.facts.canvas.load(SeqCst);
    row(
        used.mb < 250.0,
        format!("While recording {}x{}: {:.0} MB of memory ({:.0} before), {cpu:.1}% of one processor core, {wakes:.0} wake-ups a second, {} pictures coded, lines asked for again {} times", canvas >> 32, canvas & 0xFFFF_FFFF, used.mb, before.mb, se.facts.coded.load(SeqCst), se.facts.restarts.load(SeqCst)),
    );
    Ok(())
}

/// Puts sound into a recording a second time, as with one made on a phone.
fn together(film: &Path, sound: &Path, elapsed: f64) {
    doing("Adding other sound to the test recording…");
    let l = join::listen(sound);
    row((l.seconds() - elapsed).abs() < 0.7 && l.any(), format!("Reading a sound file: {:.2} s, {}", l.seconds(), if l.any() { "heard" } else { "SILENT" }));
    let t = Instant::now();
    match join::write(film, sound, 1.0, true, 1.0, &mut |_| {}) {
        Ok(f) => {
            let ms = t.elapsed().as_millis();
            let p = playable(&f);
            let loud = |p: &Path| {
                let l = join::listen(p);
                l.v.iter().skip(300).map(|v| *v as f64).sum::<f64>()
            };
            let more = loud(&f) / loud(film).max(1e-9);
            row(
                p.as_ref().is_some_and(|p| p.plays && p.pictures == 1 && p.sounds == 1 && p.chapters == 2 && (p.seconds - elapsed).abs() < 0.7) && (more - 1.0).abs() > 0.05,
                p.map_or("Other sound added: macOS can't open the file".into(), |p| format!("Other sound added in {ms} ms: plays {}, {:.2} s, {} picture and {} sound track, {} chapters, {more:.2} times as loud", p.plays, p.seconds, p.pictures, p.sounds, p.chapters)),
            );
        }
        Err(e) => row(false, format!("Other sound could not be added: {e}")),
    }
    // The preview, unseen: whether macOS gets the two ready to play together.
    let (tx, rx) = channel();
    let (a, b) = (film.to_path_buf(), sound.to_path_buf());
    on_main(move || {
        let p = av::Player::new(&a, &b);
        if let Some(p) = &p {
            p.set(1.0, true);
        }
        PREVIEW.with(|c| *c.borrow_mut() = p);
    });
    let t = Instant::now();
    let ok = loop {
        nap(60);
        let tx = tx.clone();
        on_main(move || {
            let _ = tx.send(PREVIEW.with(|c| c.borrow().as_ref().is_some_and(|p| p.ready())));
        });
        if rx.recv_timeout(Duration::from_secs(3)).unwrap_or(false) {
            break true;
        }
        if t.elapsed() > Duration::from_secs(5) {
            break false;
        }
    };
    row(ok, format!("Preview of both together: {}", if ok { format!("ready after {} ms", t.elapsed().as_millis()) } else { "macOS did not get it ready".into() }));
    on_main(|| {
        let old = PREVIEW.with(|c| c.borrow_mut().take());
        drop(old);
    });
}

thread_local! {
    static PREVIEW: std::cell::RefCell<Option<av::Player>> = const { std::cell::RefCell::new(None) };
}

fn scenes(se: &Arc<Session>, a: &mut Actor, dir: &Path, w: &Win) -> Result<(), String> {
    let on = || if HALT.load(SeqCst) { Err("The check gave way to something more important".to_string()) } else { Ok(()) };
    doing("Recording the test window in view…");
    nap(500);
    tell("In view", &watch(se, a, 2000), "");
    on()?;
    doing("Muting it for the person, and only for them…");
    let full = watch(se, a, 700).top;
    for (l, name) in [(0.0, "Muted for you"), (0.5, "Turned down for you"), (1.0, "Turned up again")] {
        se.set_level(l);
        nap(900);
        let x = watch(se, a, 1200);
        let (hushed, cant) = se.hushed();
        // The recording must not change at all.
        row(
            x.heard && hushed == (l < 1.0) && !cant && (x.top - full).abs() < 1.5,
            format!("{name}: the app is kept from the speakers: {hushed}, macOS refuses: {cant}, recorded at {:.1} dB, before {full:.1} dB", x.top),
        );
    }
    on()?;
    doing("Covering it with another window…");
    a.tell("cover");
    nap(600);
    tell("Covered", &watch(se, a, 2000), "");
    a.tell("uncover");
    on()?;
    if sys::trusted() {
        doing("Moving it out of sight…");
        se.order(Order::Hide(true));
        nap(1100);
        let at = a.window();
        let away = se.live().hiding;
        row(away == crate::recorder::Hiding::Yes, format!("Out of sight: {away:?}, now at {}", at.as_ref().map_or("?".into(), |p| format!("{:.0},{:.0}", p.x, p.y))));
        tell("Out of sight", &watch(se, a, 2000), "");
        on()?;
        se.order(Order::Hide(false));
        nap(500);
        let back = a.window();
        let same = back.as_ref().is_some_and(|b| (b.x - w.x).abs() < 1.5 && (b.y - w.y).abs() < 1.5 && b.w == w.w && b.h == w.h);
        row(same, format!("Put back where it was: {}", if same { "yes".into() } else { format!("no, {:?} instead of {},{}", back.map(|b| (b.x, b.y)), w.x, w.y) }));
        doing("Minimizing it, as with its yellow button…");
        a.tell("minimize");
        let g = gap(se, 3500);
        tell("Minimized", &watch(se, a, 2000), &format!(", picture stood still for {g:.1} s"));
        on()?;
        doing("Hiding the app, as with ⌘H…");
        a.tell("hide");
        let g = gap(se, 3000);
        tell("App hidden", &watch(se, a, 2000), &format!(", picture stood still for {g:.1} s"));
        on()?;
        se.order(Order::Hide(false));
        nap(600);
        let back = a.window();
        let same = back.as_ref().is_some_and(|b| (b.x - w.x).abs() < 1.5 && (b.y - w.y).abs() < 1.5 && b.on_screen);
        row(same, format!("Put back again: {}", if same { "yes".into() } else { format!("no, {:?}", back.map(|b| (b.x, b.y, b.on_screen))) }));
    } else {
        row(false, "Moving windows is not allowed yet, so hiding and minimizing were not tried".into());
    }
    doing("Leaving it minimized, to see what macOS does…");
    se.order(Order::HandsOff(true));
    a.tell("minimize");
    nap(1500);
    let x = watch(se, a, 2000);
    // Not a fault of anything: it tells what this macOS does when nobody helps.
    row(true, format!("Left minimized without help: {:.0} pictures a second, sound {}", x.pictures, if x.heard { "goes on" } else { "stops" }));
    se.order(Order::HandsOff(false));
    if sys::trusted() {
        nap(1500);
        tell("Helped again", &watch(se, a, 1500), "");
        se.order(Order::Hide(false));
        nap(500);
    }
    on()?;
    se.order(Order::Mark);
    doing("Pausing, going on, and changing its size…");
    let e = se.live().elapsed;
    se.order(Order::Pause);
    nap(1000);
    se.order(Order::Resume);
    nap(150);
    let took = (se.live().elapsed - e) as f64 / 1e9;
    row(took < 0.7, format!("A pause of 1 s added {took:.2} s"));
    if sys::trusted() {
        a.tell("larger");
        nap(1200);
        tell("Larger", &watch(se, a, 1200), "");
    }
    on()?;
    // What a crash at this moment would leave behind.
    let half = std::fs::read_dir(dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains(names::RUNNING)));
    let cut = half.and_then(|p| {
        let c = dir.join("cut.mp4");
        std::fs::copy(&p, &c).ok()?;
        let asis = playable(&c).is_some_and(|p| p.plays);
        let mut f = std::fs::File::options().read(true).write(true).open(&c).ok()?;
        let m = mend(&mut f).ok()?;
        drop(f);
        let whole = playable(&c)?;
        Some((asis, m, whole))
    });
    let now = se.live().elapsed as f64 / 1e9;
    row(
        cut.as_ref().is_some_and(|c| c.2.plays && now - c.2.seconds < 4.5),
        match &cut {
            Some((asis, Mended::Saved { seconds, lost }, p)) => format!("Cut off in the middle: plays as it is {asis}, mended {}, {seconds:.1} s of {now:.1} s kept, {lost} bytes lost", p.plays),
            _ => "Cut off in the middle: could not be mended".into(),
        },
    );
    Ok(())
}

struct Plays {
    plays: bool,
    seconds: f64,
    pictures: usize,
    sounds: usize,
    chapters: usize,
}

/// What macOS's own player makes of a file.
fn playable(p: &Path) -> Option<Plays> {
    let c = AnyClass::get(c"AVURLAsset").or_else(|| {
        sys::load("/System/Library/Frameworks/AVFoundation.framework/Versions/A/AVFoundation");
        AnyClass::get(c"AVURLAsset")
    })?;
    let u = NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()));
    let none: Option<&NSDictionary<NSString, AnyObject>> = None;
    unsafe {
        let a: Retained<AnyObject> = msg_send![c, URLAssetWithURL: &*u, options: none];
        let plays: bool = msg_send![&a, isPlayable];
        let d: CMTime = msg_send![&a, duration];
        let tracks: Retained<NSArray<AnyObject>> = msg_send![&a, tracks];
        let of = |k: &str| {
            tracks
                .iter()
                .filter(|t| {
                    let m: Retained<NSString> = msg_send![t, mediaType];
                    m.to_string() == k
                })
                .count()
        };
        // Chapters come with the language they are in, and ours name none.
        let langs: Retained<NSArray<AnyObject>> = msg_send![&a, availableChapterLocales];
        let chapters = langs.iter().next().map_or(0, |l| {
            let keys: Retained<NSArray<AnyObject>> = NSArray::new();
            let g: Retained<NSArray<AnyObject>> = msg_send![&a, chapterMetadataGroupsWithTitleLocale: &*l, containingItemsWithCommonKeys: &*keys];
            g.count()
        });
        Some(Plays { plays, seconds: if d.timescale > 0 { d.value as f64 / d.timescale as f64 } else { 0.0 }, pictures: of("vide"), sounds: of("soun"), chapters })
    }
}
