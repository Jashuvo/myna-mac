//! One recording from start to end. A thread of its own, the conductor, holds the lines from macOS, looks
//! after the window, and notices everything that can go wrong. Pictures and sound go straight from macOS to
//! the encoders, past it.
use crate::capture::{self, Line, Sink, Stream};
use crate::encode::{self, Coded, Ears, Eyes, Shot, Small};
use crate::hide_hands::{bring_front, places, Grip};
use crate::scribe::{usual_folder, Msg, Scribe};
use crate::sys;
use crate::tap::{self, Ear};
use crate::util::{data_dir, log, on_main};
use crate::windows;
use myna_core::clock::{Clock, Put};
use myna_core::hide::{self, Area, Away, Drawing, Hands, Hid, Next, Note, Still};
use myna_core::mp4::TICKS;
use myna_core::pen::{Told, Written};
use myna_core::pick::{self, Follow, Step, Target, Win};
use myna_core::settings::Settings;
use myna_core::size;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The person said so.
    Asked,
    /// In macOS's own menu for recordings.
    AskedMac,
    AppQuit,
    MeetingOver,
    DiskFull,
    DiskGone,
    /// It never got going; the code is macOS's.
    NotStarted(i64),
    Quitting,
}

pub enum Order {
    Pause,
    Resume,
    Stop(Why),
    Hide(bool),
    /// This app is the one in front now.
    Front(i32),
    Sleep,
    /// A moment to find again.
    Mark,
    /// Something may have changed about the window.
    Look,
    /// Takes the sound of this app too, by its id and its name, or of no other.
    Also(Option<(String, String)>),
    /// Only for the check: leaves a minimized window alone, to see what macOS does by itself.
    HandsOff(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    Paused,
    Finishing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hiding {
    No,
    Yes,
    FullScreen,
    WontStay,
    /// The app stops drawing when its window is out of sight.
    StopsDrawing,
}

/// What the person should know about, if anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Minimized or hidden, and Myna may not move windows, so only the sound is new.
    Minimized,
    NoWindow,
    NoPicture,
    NoSound,
    /// The person, or a rule on this Mac, said no to the sound.
    MayNotHear,
}

#[derive(Clone, Debug)]
pub struct Live {
    pub phase: Phase,
    pub title: String,
    pub elapsed: i64,
    pub bytes: u64,
    pub left: f64,
    pub hiding: Hiding,
    pub trouble: Option<Trouble>,
    /// Moments marked so far.
    pub marks: u32,
    /// For how many seconds the app has made no sound, and whether it ever made any.
    pub quiet: i64,
    pub heard: bool,
    /// The second app whose sound is taken, and one that is on a call and not taken: id and name.
    pub also: Option<(String, String)>,
    pub call: Option<(String, String)>,
    /// How loud the person hears it, from 0 to 1. The recording is always whole.
    pub level: f32,
}

/// How many bars the sound of the last while has, four for each second.
pub const BARS: usize = 60;
/// The size of a picture that is only for showing, in pixels.
pub const SHOWN: (f64, f64) = (600.0, 338.0);

pub struct Finished {
    pub why: Why,
    pub title: String,
    pub written: Written,
    pub target: Target,
    /// The last picture in it, small.
    pub last: Option<Shot>,
    pub marks: u32,
    /// Whether there was ever any sound.
    pub heard: bool,
}

struct Work {
    clock: Clock<Shot>,
    eyes: Eyes,
    ears: Ears,
    buf: Vec<f32>,
    tx: Sender<Msg>,
    told: Arc<Told>,
    /// Added to macOS's times when they are not on the clock they should be on.
    shift: Option<i64>,
}

#[derive(Default)]
pub struct Facts {
    /// Pictures that showed something new, and every word from the picture line.
    pub new: AtomicU64,
    pub any: AtomicU64,
    pub coded: AtomicU64,
    pub sounds: AtomicU64,
    /// The loudest sample since somebody last looked, times a million.
    pub loud: AtomicU32,
    /// The same, for the bars in the panel.
    peak: AtomicU32,
    heard: AtomicBool,
    /// The loudest of all, times a million, and how many samples were more than silence.
    top: AtomicU32,
    lively: AtomicU64,
    /// The sound comes from the sound system itself, so what ScreenCaptureKit sends is left out.
    tapped: AtomicBool,
    /// What macOS last said of the picture line.
    word: AtomicI64,
    last_loud: AtomicI64,
    last_any: AtomicI64,
    last_sound: AtomicI64,
    picture_code: AtomicI64,
    sound_code: AtomicI64,
    pub restarts: AtomicU32,
    pub on_chip: AtomicBool,
    pub canvas: AtomicU64,
}

pub struct Session {
    pub target: Target,
    pub facts: Facts,
    live: Mutex<Live>,
    work: Mutex<Option<Work>>,
    /// How loud it was lately, from 0 to 100, newest last.
    bars: Mutex<VecDeque<u8>>,
    tx: Mutex<Sender<Order>>,
    /// What listens to the app, once it does.
    ear: Mutex<Option<Arc<tap::State>>>,
    pub born: std::time::Instant,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Below this, sound counts as silence: about -60 dB.
const FAINT: f32 = 0.001;

impl Facts {
    fn listen(&self, s: &[f32]) {
        let (mut loud, mut n) = (0f32, 0u64);
        for v in s {
            let v = v.abs();
            loud = loud.max(v);
            n += (v > FAINT) as u64;
        }
        let l = (loud.min(4.0) * 1e6) as u32;
        for a in [&self.loud, &self.peak, &self.top] {
            a.fetch_max(l, SeqCst);
        }
        if loud > FAINT {
            self.lively.fetch_add(n / 2, SeqCst);
            self.last_loud.store(sys::clock(), SeqCst);
            self.heard.store(true, SeqCst);
        }
    }
}

impl Work {
    /// Puts sound where it belongs. Left and right by turns, at least two of each.
    fn hear(&mut self, at: i64, buf: &[f32]) {
        let Some(f) = self.clock.sound(at, buf.len() as u64 / 2) else { return };
        let tx = &self.tx;
        let mut out = |p: &[u8]| {
            let _ = tx.send(Msg::Sound(p.to_vec()));
        };
        self.ears.silence(f.silence, &mut out);
        let from = f.skip as usize * 2;
        match f.nudge {
            1 => {
                self.ears.push(&buf[from..], &mut out);
                let last = [buf[buf.len() - 2], buf[buf.len() - 1]];
                self.ears.push(&last, &mut out);
            }
            -1 => self.ears.push(&buf[from..buf.len() - 2], &mut out),
            _ => self.ears.push(&buf[from..], &mut out),
        }
    }
    fn write(&mut self, p: Put<Shot>) {
        let key = p.key || self.told.key_wanted.swap(false, SeqCst);
        let r = self.eyes.encode(&p.picture, p.at, key);
        if r != 0 {
            log(&format!("a picture would not encode: {r}"));
            self.told.key_wanted.store(true, SeqCst);
        }
    }
    fn time(&mut self, t: Option<i64>) -> i64 {
        let now = sys::clock();
        let Some(t) = t else { return now };
        let shift = *self.shift.get_or_insert_with(|| {
            let off = now - t;
            // It is the same clock as ours on every Mac so far. If one ever differs, the time of arrival serves.
            if (-2_000_000_000..5_000_000_000).contains(&off) {
                0
            } else {
                log(&format!("macOS's times are {} ms off", off / 1_000_000));
                off
            }
        });
        t + shift
    }
}

impl Sink for Session {
    fn picture(&self, b: &CMSampleBuffer) {
        self.facts.any.fetch_add(1, SeqCst);
        self.facts.last_any.store(sys::clock(), SeqCst);
        let word = capture::status(b).unwrap_or(0);
        if self.facts.word.swap(word, SeqCst) != word && word >= capture::BLANK {
            // The window was minimized or hidden just now. Seen to at once, not at the next look.
            self.order(Order::Look);
        }
        if word != capture::COMPLETE {
            return;
        }
        let Some(shot) = encode::shot(b).map(|c| c.take()) else { return };
        self.facts.new.fetch_add(1, SeqCst);
        let mut g = lock(&self.work);
        let Some(w) = g.as_mut() else { return };
        let at = w.time(capture::nanos(unsafe { b.presentation_time_stamp() }));
        let Some(shot) = w.eyes.fitted(shot) else { return };
        if let Some(p) = w.clock.picture(at, shot) {
            w.write(p);
        }
    }

    fn sound(&self, b: &CMSampleBuffer) {
        self.facts.last_sound.store(sys::clock(), SeqCst);
        self.facts.sounds.fetch_add(1, SeqCst);
        if self.facts.tapped.load(SeqCst) {
            return;
        }
        let mut g = lock(&self.work);
        let Some(w) = g.as_mut() else { return };
        let mut buf = std::mem::take(&mut w.buf);
        if encode::samples(b, &mut buf).is_some() {
            let at = w.time(capture::nanos(unsafe { b.presentation_time_stamp() }));
            self.facts.listen(&buf);
            w.hear(at, &buf);
        }
        w.buf = buf;
    }

    fn heard(&self, at: i64, s: &[f32]) {
        self.facts.sounds.fetch_add(1, SeqCst);
        if s.len() < 4 {
            return;
        }
        if !self.facts.tapped.load(SeqCst) {
            // Real sound from here is all the proof it takes, so not even its first moment gets lost.
            if s.iter().all(|v| v.abs() < 1e-6) {
                return;
            }
            self.facts.tapped.store(true, SeqCst);
            log("the first sound, from the sound system");
        }
        self.facts.listen(s);
        if let Some(w) = lock(&self.work).as_mut() {
            w.hear(at, s);
        }
    }

    fn stopped(&self, which: Line, code: i64) {
        log(&format!("macOS ended the {which:?}: {code}"));
        let c = if which == Line::Picture { &self.facts.picture_code } else { &self.facts.sound_code };
        c.store(if code == 0 { -1 } else { code }, SeqCst);
    }
}

impl Session {
    /// Starts recording. `done` is told on the main thread how it ended, also when it never began.
    pub fn start(target: Target, title: String, also: Option<(String, String)>, level: f32, s: Settings, part: u32, done: fn(Finished)) -> Arc<Session> {
        let (tx, rx) = channel();
        let me = Arc::new(Session {
            target,
            facts: Facts::default(),
            live: Mutex::new(Live { phase: Phase::Starting, title: title.clone(), elapsed: 0, bytes: 0, left: 0.0, hiding: Hiding::No, trouble: None, marks: 0, quiet: 0, heard: false, also, call: None, level }),
            work: Mutex::new(None),
            bars: Mutex::new(VecDeque::with_capacity(BARS + 1)),
            tx: Mutex::new(tx),
            ear: Mutex::new(None),
            born: std::time::Instant::now(),
        });
        let m = me.clone();
        crate::util::in_background("conductor", move || {
            let t = m.target.clone();
            let r = Conductor::begin(m.clone(), &s, part, rx).map(|c| c.run());
            let f = match r {
                Ok((why, written, last)) => Finished { why, title, written, target: t, last, marks: m.live().marks, heard: m.facts.heard.load(SeqCst) },
                Err(code) => {
                    *lock(&m.work) = None;
                    let _ = std::fs::remove_file(running());
                    Finished { why: Why::NotStarted(code), title, written: Written::default(), target: t, last: None, marks: 0, heard: false }
                }
            };
            let f = crate::util::Carry(f);
            on_main(move || done(f.take()));
        });
        me
    }

    pub fn order(&self, o: Order) {
        let _ = lock(&self.tx).send(o);
    }
    pub fn live(&self) -> Live {
        lock(&self.live).clone()
    }
    /// How loud the person hears what is recorded. At once, without a way through the conductor.
    pub fn set_level(&self, l: f32) {
        lock(&self.live).level = l;
        if let Some(e) = &*lock(&self.ear) {
            e.level(l);
        }
    }
    /// Whether the app is kept from the speakers now, and whether macOS won't have that.
    pub fn hushed(&self) -> (bool, bool) {
        // Without that line there is nothing to turn, except at the very start.
        lock(&self.ear).as_ref().map_or((false, lock(&self.live).phase != Phase::Starting), |e| (e.hushed(), e.cant()))
    }
    pub fn newest(&self) -> Option<Shot> {
        lock(&self.work).as_ref().and_then(|w| w.clock.newest().cloned())
    }
    pub fn bars(&self) -> Vec<u8> {
        lock(&self.bars).iter().copied().collect()
    }
    /// How long it has gone on, in nanoseconds, right now.
    pub fn elapsed(&self) -> i64 {
        let e = lock(&self.work).as_ref().map(|w| w.clock.elapsed(sys::clock()));
        e.unwrap_or_else(|| lock(&self.live).elapsed)
    }
}

/// Written while a recording runs, so that the next start knows of it, whatever happens to this one.
fn running() -> PathBuf {
    data_dir().join("running")
}
fn away_note() -> PathBuf {
    data_dir().join("window-away")
}

/// Two threads write that note.
static NOTE: Mutex<()> = Mutex::new(());

pub fn note_file(p: &Path) {
    let _one = lock(&NOTE);
    let _ = std::fs::create_dir_all(data_dir());
    let old = std::fs::read_to_string(running()).unwrap_or_default();
    let _ = std::fs::write(running(), format!("{old}file {}\n", p.display()));
}
/// Changes one line of that note.
fn note_change(key: &str, to: Option<String>) {
    let _one = lock(&NOTE);
    let Ok(old) = std::fs::read_to_string(running()) else { return };
    let mut t: String = old.lines().filter(|l| !l.starts_with(key)).map(|l| format!("{l}\n")).collect();
    if let Some(v) = to {
        t += &format!("{key}{}\n", v.replace(['\n', '\r'], " "));
    }
    let _ = std::fs::write(running(), t);
}
fn note_start(t: &Target, title: &str, also: &Option<(String, String)>, part: u32) {
    let _ = std::fs::create_dir_all(data_dir());
    let one = |s: &str| s.replace(['\n', '\r'], " ");
    let also = also.as_ref().map(|a| format!("also {} {}\n", one(&a.0), one(&a.1))).unwrap_or_default();
    let _ = std::fs::write(running(), format!("pid {}\napp {}\nname {}\nwin {}\nfixed {}\npart {part}\ntitle {}\n{also}", t.pid, t.app, one(&t.name), t.win, t.fixed, one(title)));
}

/// A recording that a crash cut short.
pub struct CutShort {
    pub target: Target,
    pub title: String,
    pub also: Option<(String, String)>,
    pub level: f32,
    pub part: u32,
    pub files: Vec<PathBuf>,
}

pub fn cut_short() -> Option<CutShort> {
    let t = std::fs::read_to_string(running()).ok()?;
    let _ = std::fs::remove_file(running());
    let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)).map(str::to_string);
    Some(CutShort {
        target: Target { pid: get("pid ")?.parse().ok()?, app: get("app ")?, name: get("name ").unwrap_or_default(), win: get("win ")?.parse().ok()?, fixed: get("fixed ")? == "true" },
        title: get("title ").unwrap_or_default(),
        also: get("also ").and_then(|a| a.split_once(' ').map(|a| (a.0.to_string(), a.1.to_string()))),
        level: get("level ").and_then(|l| l.parse().ok()).unwrap_or(1.0),
        part: get("part ").and_then(|p| p.parse().ok()).unwrap_or(1),
        files: t.lines().filter_map(|l| l.strip_prefix("file ")).map(PathBuf::from).collect(),
    })
}

/// Puts back a window that was left at the corner. Any copy of Myna can do it, also the small one that waits.
pub fn window_home() {
    let Some(n) = std::fs::read_to_string(away_note()).ok().and_then(|t| Note::read(&t)) else { return };
    if !sys::trusted() {
        return log("a window may still be at the corner, but moving it is not allowed");
    }
    let same = NSRunningApplication::runningApplicationWithProcessIdentifier(n.pid).and_then(|a| a.bundleIdentifier()).is_some_and(|b| b.to_string() == n.app);
    if same {
        let screens: Vec<Area> = crate::hide_hands::screens_now().into_iter().map(|s| s.0).collect();
        for (at, mut g) in places(n.pid) {
            if hide::left_behind(&at, &screens) || g.minimized() {
                let ok = hide::bring_back(&mut g, &Away::at(n.home));
                log(&format!("a window left at the corner is back: {ok}"));
            }
        }
    }
    let _ = std::fs::remove_file(away_note());
}

// ---- the conductor ------------------------------------------------------------------------------------------

struct Held {
    grip: Grip,
    away: Away,
    win: u32,
    /// Since when it is away; what happens right after is our own doing.
    since: i64,
}

struct Lines {
    picture: Option<Stream>,
    /// The app's sound from the sound system, where the Mac can do that, and otherwise from ScreenCaptureKit.
    ear: Option<Ear>,
    sound: Option<Stream>,
    picture_tries: u32,
    sound_tries: u32,
    picture_next: i64,
    sound_next: i64,
}

struct Conductor {
    me: Arc<Session>,
    s: Settings,
    rx: Receiver<Order>,
    scribe: Scribe,
    follow: Follow,
    lines: Lines,
    canvas: (u32, u32),
    /// The size macOS was asked for, and the window size it was worked out from.
    asked: (u32, u32),
    win_size: (f64, f64),
    unsettled: u32,
    scale: f64,
    held: Option<Held>,
    drawing: Drawing,
    hiding: Hiding,
    /// The person wants it out of sight.
    want_hidden: bool,
    bits: u32,
    folder: PathBuf,
    begun: i64,
    app_gone: Option<i64>,
    hands_off: bool,
    /// When the last bar of sound was drawn.
    barred: i64,
    /// Until then it looks more often, since something has just happened.
    lively: i64,
    /// Apps on a call that the person was asked about: since when each has been, and when it was last seen so.
    calls: Vec<(String, i64, i64, bool)>,
    /// For the line in the log each minute.
    minute: (i64, u64, sys::Used),
    /// The level that stands in the note for the next start.
    noted: f32,
    activity: Option<objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>>,
}

const MS: i64 = 1_000_000;
/// For so long after something happened it looks three times a second, and otherwise once.
const LIVELY: i64 = 6_000 * MS;

fn even(v: f64) -> u32 {
    ((v / 2.0).round() as u32 * 2).max(2)
}

fn asked_for(win: (f64, f64), scale: f64, canvas: (u32, u32)) -> (u32, u32) {
    let f = size::fit((win.0 * scale, win.1 * scale), canvas);
    (even(f.2).min(canvas.0), even(f.3).min(canvas.1))
}

impl Conductor {
    fn begin(me: Arc<Session>, s: &Settings, part: u32, rx: Receiver<Order>) -> Result<Conductor, i64> {
        let t = me.target.clone();
        let title = me.live().title;
        let ws = windows::list(Some(t.pid));
        let win = ws.iter().find(|w| w.id == t.win).or_else(|| pick::best(&ws)).cloned().ok_or(NO_WINDOW)?;
        let (screen, px) = windows::screen_of(&win);
        let scale = px.0 / screen.w;
        let canvas = size::canvas((win.w * scale, win.h * scale), px,  true);
        let bits = size::bits(canvas, s.fps, s.quality, s.hevc);
        me.facts.canvas.store((canvas.0 as u64) << 32 | canvas.1 as u64, SeqCst);
        let folder = if s.folder.is_empty() { usual_folder() } else { PathBuf::from(&s.folder) };
        // A folder on a drive that is not there now: the usual one serves.
        let folder = if std::fs::create_dir_all(&folder).is_ok() { folder } else { usual_folder() };
        let free = sys::free_space(&folder).or_else(|| folder.parent().and_then(sys::free_space));
        if free.is_some_and(|f| f < size::NEEDED) {
            return Err(NO_ROOM);
        }
        let ears = Ears::new(size::SOUND_BITS).map_err(|c| c as i64)?;
        let lead = ears.lead;
        let scribe = Scribe::new(folder.clone(), &title, &t.name, sys::wall_clock(), lead, size::SOUND_BITS, part).map_err(|e| {
            log(&format!("no recording can be made in that folder: {:?}", e.kind()));
            NO_FOLDER
        })?;
        note_start(&t, &title, &me.live().also, part);
        let tx = scribe.tx.clone();
        let count = me.clone();
        let eyes = Eyes::new(canvas, s.fps, bits, s.hevc, s.quality, move |c| {
            if matches!(c, Coded::Picture { .. }) {
                count.facts.coded.fetch_add(1, SeqCst);
            }
            let _ = tx.send(Msg::Picture(c));
        })
        .map_err(|c| c as i64)?;
        me.facts.on_chip.store(eyes.on_chip, SeqCst);
        let begun = sys::clock();
        for a in [&me.facts.last_any, &me.facts.last_loud, &me.facts.last_sound] {
            a.store(begun, SeqCst);
        }
        log(&format!("recording {}x{} at {} a second, {} kbit/s, {:?}, on the chip: {}", canvas.0, canvas.1, s.fps, bits / 1000, eyes.codec, eyes.on_chip));
        *lock(&me.work) = Some(Work { clock: Clock::new(begun), eyes, ears, buf: vec![], tx: scribe.tx.clone(), told: scribe.told.clone(), shift: None });
        let mut c = Conductor {
            follow: Follow::new(&Target { win: win.id, ..t }),
            s: s.clone(),
            rx,
            scribe,
            lines: Lines { picture: None, ear: None, sound: None, picture_tries: 0, sound_tries: 0, picture_next: 0, sound_next: 0 },
            canvas,
            asked: asked_for((win.w, win.h), scale, canvas),
            win_size: (win.w, win.h),
            unsettled: 0,
            scale,
            held: None,
            drawing: Drawing::default(),
            hiding: Hiding::No,
            want_hidden: s.hide,
            bits,
            folder,
            begun,
            app_gone: None,
            hands_off: false,
            barred: begun,
            lively: begun + LIVELY,
            calls: vec![],
            minute: (begun, 0, sys::my_usage()),
            noted: 1.0,
            activity: None,
            me,
        };
        c.lines.ear = Ear::new(c.me.target.pid, &c.me.target.app, c.also(), c.me.live().level, c.sink());
        *lock(&c.me.ear) = c.lines.ear.as_ref().map(|e| e.state.clone());
        // Should it have been turned in this very moment.
        c.me.set_level(c.me.live().level);
        let first = c.connect(true, c.lines.ear.is_none(), 50);
        // Without a picture it goes on with the sound, unless macOS allows neither.
        if c.lines.picture.is_none() && c.lines.sound.is_none() && (c.lines.ear.is_none() || first == Err(NOT_ALLOWED)) {
            if let Some(e) = c.lines.ear.take() {
                e.stop();
            }
            return Err(c.give_up(first.err().unwrap_or(-1)));
        }
        let what = NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled | NSActivityOptions::LatencyCritical;
        c.activity = Some(NSProcessInfo::processInfo().beginActivityWithOptions_reason(what, &NSString::from_str("Recording")));
        log(&format!("under way after {} ms", (sys::clock() - begun) / MS));
        Ok(c)
    }

    /// Nothing came of it: leaves nothing behind.
    fn give_up(&mut self, code: i64) -> i64 {
        *lock(&self.me.work) = None;
        let _ = std::fs::remove_file(running());
        code
    }

    fn sink(&self) -> Arc<dyn Sink> {
        self.me.clone()
    }
    fn also(&self) -> Option<String> {
        lock(&self.me.live).also.as_ref().map(|a| a.0.clone())
    }

    /// Another app is on a call, say because the meeting has no sound and somebody rang elsewhere. Its sound is
    /// offered once for each call, and never taken without a word from the person.
    fn mind_calls(&mut self, now: i64) {
        let Some(e) = &self.lines.ear else { return };
        let on: Vec<_> = e.state.others().into_iter().filter(|o| o.call).collect();
        self.calls.retain(|c| now - c.2 < 8_000 * MS);
        for o in &on {
            match self.calls.iter_mut().find(|c| c.0 == o.app) {
                Some(c) => {
                    c.2 = now;
                    // A moment, so that a sound check or a dictated word is no call.
                    if !c.3 && now - c.1 > 2_500 * MS {
                        c.3 = true;
                        log("another app is on a call");
                        let (app, name) = (o.app.clone(), o.name.clone());
                        on_main(move || crate::app::call_began(app, name));
                    }
                }
                None => self.calls.push((o.app.clone(), now, now, false)),
            }
        }
        let call = on.iter().find(|o| self.calls.iter().any(|c| c.0 == o.app && c.3)).map(|o| (o.app.clone(), o.name.clone()));
        lock(&self.me.live).call = call;
    }

    /// Opens the lines to macOS that are not open.
    fn connect(&mut self, picture: bool, sound: bool, patience: u64) -> Result<(), i64> {
        let now = sys::clock();
        let wait = |tries: u32| now + [300, 1000, 2000, 5000][tries.min(3) as usize] * MS;
        let c = match capture::content(patience) {
            Ok(c) => c,
            Err(e) => {
                log(&format!("macOS would not say what is open: {e}"));
                self.lines.picture_tries += 1;
                self.lines.sound_tries += 1;
                self.lines.picture_next = wait(self.lines.picture_tries);
                self.lines.sound_next = wait(self.lines.sound_tries);
                return Err(e);
            }
        };
        let mut said = Ok(());
        if sound && self.lines.sound.is_none() {
            self.me.facts.sound_code.store(0, SeqCst);
            let r = capture::sound_filter(&c, self.me.target.pid, &self.me.target.app, self.also().as_deref()).ok_or(-3).and_then(|(f, n)| {
                log(&format!("sound from {n} program(s)"));
                Stream::start(Line::Sound, &f, &capture::sound_config(), self.sink(), patience)
            });
            match r {
                Ok(s) => (self.lines.sound, self.lines.sound_tries) = (Some(s), 0),
                Err(e) => {
                    said = Err(e);
                    self.lines.sound_tries += 1;
                    self.lines.sound_next = wait(self.lines.sound_tries);
                }
            }
            self.me.facts.last_sound.store(sys::clock(), SeqCst);
        }
        if picture && self.lines.picture.is_none() {
            self.me.facts.picture_code.store(0, SeqCst);
            let r = self.follow.win.and_then(|w| capture::window_filter(&c, w)).ok_or(-4).and_then(|f| Stream::start(Line::Picture, &f, &capture::picture_config(self.asked, self.s.fps, self.s.pointer), self.sink(), patience));
            match r {
                Ok(s) => (self.lines.picture, self.lines.picture_tries) = (Some(s), 0),
                Err(e) => {
                    said = Err(e);
                    self.lines.picture_tries += 1;
                    self.lines.picture_next = wait(self.lines.picture_tries);
                }
            }
            self.me.facts.last_any.store(sys::clock(), SeqCst);
        }
        said
    }

    fn run(mut self) -> (Why, Written, Option<Shot>) {
        lock(&self.me.live).phase = Phase::Running;
        if self.want_hidden {
            self.hide();
        }
        let (mut looked, mut spaced) = (0i64, 0i64);
        let why = loop {
            // An order wakes it at once, whatever the wait.
            let o = self.rx.recv_timeout(Duration::from_millis(if sys::clock() < self.lively { 110 } else { 250 }));
            // macOS leaves small things behind at every turn. Without a pool of its own for each turn they would
            // pile up in memory until the meeting is over.
            if let Some(w) = objc2::rc::autoreleasepool(|_| self.turn(o, &mut looked, &mut spaced)) {
                break w;
            }
        };
        self.end(why)
    }

    /// One turn: an order, or a look at how things are.
    fn turn(&mut self, o: Result<Order, RecvTimeoutError>, looked: &mut i64, spaced: &mut i64) -> Option<Why> {
        match o {
            Ok(o) => {
                let now = sys::clock();
                self.lively = now + LIVELY;
                // Many hints in a row are no reason to look all the time.
                if !matches!(o, Order::Look) || now - *looked > 150 * MS {
                    *looked = 0;
                }
                if let Some(w) = self.obey(o) {
                    return Some(w);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Some(Why::Asked),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = sys::clock();
        self.beat(now);
        if now - *looked >= if now < self.lively { 330 * MS } else { 950 * MS } {
            *looked = now;
            if let Some(w) = self.look(now) {
                return Some(w);
            }
        }
        if now - *spaced >= 3000 * MS {
            *spaced = now;
            if let Some(f) = sys::free_space(&self.folder) {
                if f < size::RESERVE {
                    return Some(Why::DiskFull);
                }
                let mut l = lock(&self.me.live);
                l.left = size::seconds_left(f, l.bytes, l.elapsed as f64 / 1e9, self.bits);
            }
        }
        if self.scribe.told.broken.load(SeqCst) {
            return Some(if self.scribe.told.full.load(SeqCst) { Why::DiskFull } else { Why::DiskGone });
        }
        None
    }

    fn obey(&mut self, o: Order) -> Option<Why> {
        let now = sys::clock();
        match o {
            Order::Stop(w) => return Some(w),
            Order::Pause => {
                if let Some(w) = lock(&self.me.work).as_mut() {
                    w.clock.pause(now);
                }
                lock(&self.me.live).phase = Phase::Paused;
                log("paused");
            }
            Order::Resume => {
                if let Some(w) = lock(&self.me.work).as_mut() {
                    w.clock.resume(now);
                }
                lock(&self.me.live).phase = Phase::Running;
                log("going on");
            }
            Order::Hide(true) => {
                self.want_hidden = true;
                self.hide();
            }
            Order::Hide(false) => {
                self.want_hidden = false;
                self.drawing.over();
                self.show(true);
            }
            Order::Front(pid) => {
                if pid == self.me.target.pid {
                    if let Some(h) = &self.held {
                        if now - h.since > 900 * MS {
                            // They want to see it: a click in the Dock, or ⌘Tab.
                            self.want_hidden = false;
                            self.drawing.over();
                            self.show(true);
                        } else {
                            self.give_focus();
                        }
                    }
                }
            }
            Order::HandsOff(on) => {
                self.show(false);
                self.hands_off = on;
            }
            Order::Sleep => {
                let _ = self.scribe.tx.send(Msg::Settle);
            }
            Order::Mark => {
                let at = lock(&self.me.work).as_ref().map(|w| w.clock.elapsed(now));
                if let Some(at) = at {
                    let n = {
                        let mut l = lock(&self.me.live);
                        l.marks += 1;
                        l.marks
                    };
                    let _ = self.scribe.tx.send(Msg::Mark((at as i128 * TICKS as i128 / 1_000_000_000) as u64, format!("Mark {n}")));
                    log("marked a moment");
                }
            }
            Order::Also(a) => {
                log(if a.is_some() { "the sound of a second app is taken too" } else { "no second app's sound any more" });
                if let Some(e) = &self.lines.ear {
                    e.state.also(a.as_ref().map(|a| a.0.clone()));
                }
                note_change("also ", a.as_ref().map(|a| format!("{} {}", a.0, a.1)));
                {
                    let mut l = lock(&self.me.live);
                    (l.also, l.call) = (a, None);
                }
                // This line is told what to listen to only when it is opened.
                if let Some(s) = self.lines.sound.take() {
                    s.stop();
                    self.lines.sound_next = 0;
                }
            }
            // Being woken is all it takes: the look comes right after.
            Order::Look => {}
        }
        None
    }

    /// Several times a second: keeps pictures and sound coming, and the numbers people see up to date.
    fn beat(&mut self, now: i64) {
        let elapsed = {
            let mut g = lock(&self.me.work);
            let Some(w) = g.as_mut() else { return };
            let (clock, eyes) = (&mut w.clock, &w.eyes);
            if let Some(p) = clock.tick(now, || eyes.black()) {
                w.write(p);
            }
            let n = w.clock.hush(now);
            if n > 0 {
                let tx = w.tx.clone();
                w.ears.silence(n, &mut |p| {
                    let _ = tx.send(Msg::Sound(p.to_vec()));
                });
            }
            w.clock.elapsed(now)
        };
        // One bar for each quarter of a second, also while nobody watches, so the panel opens with them.
        if now - self.barred >= 240 * MS {
            self.barred = now;
            let loud = self.me.facts.peak.swap(0, SeqCst) as f64 / 1e6;
            // From -54 dB to 0.
            let v = if loud > 0.0 { ((20.0 * loud.log10() + 54.0) / 54.0).clamp(0.0, 1.0) } else { 0.0 };
            let mut b = lock(&self.me.bars);
            b.push_back((v * 100.0) as u8);
            if b.len() > BARS {
                b.pop_front();
            }
        }
        let f = &self.me.facts;
        let (quiet, heard) = ((now - f.last_loud.load(SeqCst)) / 1_000_000_000, f.heard.load(SeqCst));
        let mut l = lock(&self.me.live);
        (l.quiet, l.heard) = (quiet, heard);
        l.elapsed = elapsed;
        l.bytes = self.scribe.told.bytes.load(SeqCst);
        l.hiding = if self.held.is_some() { Hiding::Yes } else { self.hiding };
    }

    /// Up to three times a second: the windows, the app, the lines.
    fn look(&mut self, now: i64) -> Option<Why> {
        let pid = self.me.target.pid;
        if !sys::is_alive(pid) {
            let since = *self.app_gone.get_or_insert(now);
            // A moment for its last sounds.
            return (now - since > 1500 * MS).then_some(Why::AppQuit);
        }
        if self.me.facts.picture_code.load(SeqCst) == USER_STOPPED || self.me.facts.sound_code.load(SeqCst) == USER_STOPPED {
            return Some(Why::AskedMac);
        }
        let ws = windows::list(Some(pid));
        let mut trouble = None;
        match self.follow.look(&ws, now / MS) {
            Step::Stay => {
                if let Some(w) = ws.iter().find(|w| Some(w.id) == self.follow.win) {
                    trouble = self.tend(&w.clone(), now);
                }
            }
            Step::Go(id) => {
                self.lively = now + LIVELY;
                if let Some(w) = ws.iter().find(|w| w.id == id) {
                    self.change(&w.clone());
                }
            }
            Step::None => trouble = Some(Trouble::NoWindow),
        }
        if now - self.minute.0 >= 60_000 * MS {
            // Numbers only. They tell afterwards whether an app went on drawing while its window was away.
            let n = self.me.facts.new.load(SeqCst);
            let quiet = (now - self.me.facts.last_loud.load(SeqCst)) / 1_000_000_000;
            let u = sys::my_usage();
            let (cpu, wakes) = u.since(&self.minute.2, (now - self.minute.0) as f64 / 1e9);
            log(&format!("a minute: {} new pictures, window {}, last sound {quiet} s ago{}, {:?}, {:.0} MB, {cpu:.1}% of a core, {wakes:.0} wake-ups a second", n - self.minute.1, if self.held.is_some() { "out of sight" } else { "left alone" }, if self.lines.ear.as_ref().is_some_and(|e| e.state.playing()) { " while it plays" } else { "" }, trouble, u.mb));
            self.minute = (now, n, u);
        }
        let level = self.me.live().level;
        if level != self.noted {
            self.noted = level;
            note_change("level ", Some(level.to_string()));
            log(&format!("the person hears it at {:.0}%", level * 100.0));
        }
        self.still_drawing(now);
        self.mind_calls(now);
        let seen = ws.iter().any(|w| Some(w.id) == self.follow.win && w.on_screen);
        self.mend_lines(now, trouble.is_none(), seen, &mut trouble);
        if trouble.is_some() || self.drawing.trying() {
            self.lively = now + LIVELY;
        }
        lock(&self.me.live).trouble = trouble;
        if self.s.ends && self.follow.over(now / MS, self.me.facts.last_loud.load(SeqCst) / MS) {
            return Some(Why::MeetingOver);
        }
        None
    }

    /// Looks after the window that is being recorded.
    fn tend(&mut self, w: &Win, now: i64) -> Option<Trouble> {
        if (w.w, w.h) != self.win_size {
            self.unsettled += 1;
            self.lively = now + LIVELY;
            // Not at every step while somebody is dragging its corner.
            if self.unsettled >= 2 {
                self.resize(w);
            }
        } else {
            self.unsettled = 0;
        }
        if let Some(h) = &mut self.held {
            match hide::mind(&mut h.grip, &mut h.away) {
                Still::Yes => {}
                Still::Again => {
                    log("the window had come back up, and is out of sight again");
                    h.since = now;
                    self.lively = now + LIVELY;
                }
                Still::GaveUp => {
                    log("the window will not stay out of sight, so it is back where it was");
                    self.held = None;
                    self.hiding = Hiding::WontStay;
                    let _ = std::fs::remove_file(away_note());
                }
                Still::Lost => {
                    log("lost hold of the window");
                    self.held = None;
                }
            }
            if self.held.is_some() && front_pid() == Some(self.me.target.pid) && now - self.held.as_ref().map_or(now, |h| h.since) < 900 * MS {
                self.give_focus();
            }
            return None;
        }
        if w.on_screen {
            return None;
        }
        if self.hands_off {
            return Some(Trouble::Minimized);
        }
        // Not on the screen: minimized, hidden, or merely in another space, where macOS goes on recording it.
        if !sys::trusted() {
            let hidden = NSRunningApplication::runningApplicationWithProcessIdentifier(w.pid).is_some_and(|a| a.isHidden());
            let still = now - self.me.facts.last_any.load(SeqCst) > 1500 * MS;
            return (hidden || still).then_some(Trouble::Minimized);
        }
        let mut g = Grip::on(w)?;
        if g.minimized() || g.hidden() {
            if self.hiding == Hiding::WontStay || self.hiding == Hiding::StopsDrawing {
                return self.open_again(g);
            }
            log("minimized or hidden, so it is brought up out of sight");
            self.hide_with(g, w);
        }
        None
    }

    /// For apps that can't be recorded out of sight: a minimized window is opened where it was.
    fn open_again(&mut self, mut g: Grip) -> Option<Trouble> {
        log("minimized or hidden, and opened again where it was");
        if g.hidden() {
            g.unhide();
        }
        g.unminimize();
        self.give_focus();
        None
    }

    /// Whether the app still draws with its window out of sight, and what to do if not.
    fn still_drawing(&mut self, now: i64) {
        let n = self.me.facts.new.load(SeqCst);
        self.drawing.count(now / MS, n);
        let next = self.drawing.next(now / MS, n);
        if next != Next::Nothing {
            log(&format!("nothing new since the window went out of sight: {next:?}"));
        }
        match next {
            Next::Nothing => {}
            Next::ShowCorner => {
                if let Some(h) = &mut self.held {
                    h.away.inset = hide::CORNER;
                    let screens = h.grip.screens();
                    if let Some(p) = hide::spots(&h.away.home, &screens, hide::CORNER).first() {
                        h.grip.put(p.0, p.1);
                    }
                }
            }
            Next::GoHome => {
                let want = self.want_hidden;
                self.show(false);
                self.want_hidden = want;
            }
            Next::StayHome => {
                self.want_hidden = false;
                self.hiding = Hiding::StopsDrawing;
            }
            Next::HideAgain => self.hide(),
        }
    }

    fn resize(&mut self, w: &Win) {
        self.unsettled = 0;
        self.win_size = (w.w, w.h);
        let want = asked_for((w.w, w.h), self.scale, self.canvas);
        if want != self.asked {
            self.asked = want;
            if let Some(p) = &self.lines.picture {
                let _ = p.change(&capture::picture_config(want, self.s.fps, self.s.pointer));
            }
        }
    }

    /// Another window carries the meeting on.
    fn change(&mut self, w: &Win) {
        log(&format!("on to another window, {}x{}", w.w, w.h));
        let was_away = self.held.is_some();
        self.drawing.over();
        self.show(false);
        self.resize(w);
        match (&self.lines.picture, capture::content(5).ok().and_then(|c| capture::window_filter(&c, w.id))) {
            (Some(p), Some(f)) => {
                if p.point_at(&f).is_err() {
                    self.drop_picture();
                }
            }
            _ => self.drop_picture(),
        }
        if was_away && self.want_hidden {
            self.hide();
        }
    }
    fn drop_picture(&mut self) {
        if let Some(p) = self.lines.picture.take() {
            p.stop();
        }
        self.lines.picture_next = 0;
    }

    /// Opens lines again that macOS closed, or that have gone silent.
    fn mend_lines(&mut self, now: i64, window: bool, seen: bool, trouble: &mut Option<Trouble>) {
        let f = &self.me.facts;
        if f.picture_code.swap(0, SeqCst) != 0 {
            self.lines.picture = None;
        }
        if f.sound_code.swap(0, SeqCst) != 0 {
            self.lines.sound = None;
        }
        // A line that says nothing at all for long may be dead without a word. Asking again less and less often.
        let long = |tries: u32| [10, 60, 300][tries.min(2) as usize] * 1000 * MS;
        if self.lines.picture.is_some() && seen && now - f.last_any.load(SeqCst) > long(f.restarts.load(SeqCst)) {
            log("no word on the picture for long, so it is asked for again");
            f.restarts.fetch_add(1, SeqCst);
            self.drop_picture();
        }
        let tapped = self.lines.ear.as_ref().is_some_and(|e| e.state.on());
        if self.me.facts.tapped.swap(tapped, SeqCst) != tapped {
            log(if tapped { "the sound comes from the sound system" } else { "the sound comes from ScreenCaptureKit" });
        }
        // The sound system gets a moment before the other way is tried.
        let wanted = !tapped && (self.lines.ear.is_none() || now - self.begun > 2000 * MS);
        if !wanted {
            if let Some(s) = self.lines.sound.take() {
                s.stop();
            }
        }
        if self.lines.sound.is_some() && now - self.me.facts.last_sound.load(SeqCst) > long(self.me.facts.restarts.load(SeqCst)) {
            log("no word on the sound for long, so it is asked for again");
            self.me.facts.restarts.fetch_add(1, SeqCst);
            if let Some(s) = self.lines.sound.take() {
                s.stop();
            }
            self.lines.sound_next = 0;
        }
        let picture = self.lines.picture.is_none() && now >= self.lines.picture_next && window;
        let sound = wanted && self.lines.sound.is_none() && now >= self.lines.sound_next;
        if picture || sound {
            let _ = self.connect(picture, sound, 8);
        }
        if trouble.is_none() {
            *trouble = if self.lines.picture.is_none() && window {
                Some(Trouble::NoPicture)
            } else if !self.me.facts.heard.load(SeqCst) && self.lines.ear.as_ref().is_some_and(|e| e.state.refused()) {
                Some(Trouble::MayNotHear)
            } else if wanted && self.lines.sound.is_none() {
                Some(Trouble::NoSound)
            } else {
                None
            };
        }
    }

    fn hide(&mut self) {
        if self.held.is_some() || !sys::trusted() {
            return;
        }
        let ws = windows::list(Some(self.me.target.pid));
        let Some(w) = ws.iter().find(|w| Some(w.id) == self.follow.win).cloned() else { return };
        if let Some(g) = Grip::on(&w) {
            self.hide_with(g, &w);
        }
    }

    fn hide_with(&mut self, mut grip: Grip, w: &Win) {
        let t = &self.me.target;
        let first = if self.s.shy.contains(&t.app) { 0.0 } else { 1.0 };
        let r = hide::put_away(&mut grip, first, &mut |home| {
            let _ = std::fs::create_dir_all(data_dir());
            let _ = std::fs::write(away_note(), Note { pid: t.pid, app: t.app.clone(), home: *home }.write());
        });
        log(&format!("out of sight: {}", match &r {
            Hid::Away(a) => format!("yes, at {},{} with {} showing", a.spot.x, a.spot.y, a.inset),
            Hid::FullScreen => "it fills the screen, so it stays".into(),
            Hid::Stays => "it will not stay there".into(),
            Hid::Lost => "it does not answer".into(),
        }));
        self.hiding = Hiding::No;
        match r {
            Hid::Away(away) => {
                if away.inset == 0.0 && first != 0.0 {
                    self.s.shy.push(t.app.clone());
                    let app = t.app.clone();
                    on_main(move || crate::app::remember_shy(&app));
                }
                let now = sys::clock();
                self.held = Some(Held { grip, away, win: w.id, since: now });
                self.drawing.gone(now / MS, self.me.facts.new.load(SeqCst));
                self.give_focus();
            }
            Hid::FullScreen => self.hiding = Hiding::FullScreen,
            Hid::Stays => self.hiding = Hiding::WontStay,
            Hid::Lost => {}
        }
        if self.held.is_none() {
            let _ = std::fs::remove_file(away_note());
        }
    }

    /// With its window out of sight, an app must not stay the one in front: going to it would then change
    /// nothing, and that is how the person gets the window back.
    fn give_focus(&self) {
        let t = self.me.target.pid;
        if front_pid() == Some(t) {
            if let Some(p) = crate::app::lately(t) {
                bring_front(p);
            }
        }
    }

    fn show(&mut self, front: bool) {
        self.hiding = Hiding::No;
        let Some(mut h) = self.held.take() else { return };
        let there = windows::list(Some(self.me.target.pid)).iter().any(|w| w.id == h.win);
        if there {
            let ok = hide::bring_back(&mut h.grip, &h.away);
            log(&format!("back where it was: {ok}"));
            if front && front_pid() == Some(self.me.target.pid) {
                h.grip.raise();
            }
        }
        let _ = std::fs::remove_file(away_note());
    }

    fn end(mut self, why: Why) -> (Why, Written, Option<Shot>) {
        let now = sys::clock();
        lock(&self.me.live).phase = Phase::Finishing;
        log(&format!("ending: {why:?}"));
        // First, so that its last bit still gets in.
        if let Some(e) = self.lines.ear.take() {
            e.stop();
        }
        let work = lock(&self.me.work).take();
        // Small, so that the whole one and everything it hangs on can go.
        let last = work.as_ref().and_then(|w| w.clock.newest().cloned()).and_then(|p| Small::new()?.of(&p, SHOWN));
        self.show(false);
        if let Some(mut w) = work {
            let (at, silence, heard) = w.clock.end(now);
            let tx = w.tx.clone();
            let mut out = |p: &[u8]| {
                let _ = tx.send(Msg::Sound(p.to_vec()));
            };
            w.ears.silence(silence, &mut out);
            w.ears.finish(&mut out);
            w.eyes.flush();
            let _ = tx.send(Msg::End { at, heard });
        }
        for l in [self.lines.picture.take(), self.lines.sound.take()].into_iter().flatten() {
            l.stop();
        }
        let written = self.scribe.wait();
        if !written.unfinished {
            let _ = std::fs::remove_file(running());
        }
        if let Some(a) = self.activity.take() {
            unsafe { NSProcessInfo::processInfo().endActivity(&a) };
        }
        let usual = usual_folder();
        let place = if written.files.iter().all(|f| f.parent() == Some(&usual)) { "the Movies folder" } else { "a folder of their choice" };
        log(&format!("saved {:.1} s in {} file(s) in {place}, {} bytes, {} s after it began", written.seconds, written.files.len(), written.bytes, (now - self.begun) / 1_000_000_000));
        let f = &self.me.facts;
        let top = f.top.load(SeqCst) as f64 / 1e6;
        log(&format!(
            "sound: {}, {:.1} s of it more than silence, from {}",
            if top > 0.0 { format!("{:.0} dB at most", 20.0 * top.log10()) } else { "nothing but silence".into() },
            f.lively.load(SeqCst) as f64 / 48_000.0,
            if f.tapped.load(SeqCst) { "the sound system" } else { "ScreenCaptureKit" }
        ));
        (why, written, last)
    }
}

/// macOS's word for "the person pressed Stop in the menu bar".
const USER_STOPPED: i64 = -3817;
/// Our own words for why nothing began.
pub const NO_WINDOW: i64 = 1;
pub const NO_ROOM: i64 = 2;
pub const NO_FOLDER: i64 = 3;
/// macOS's word for "not allowed".
pub const NOT_ALLOWED: i64 = -3801;

pub fn front_pid() -> Option<i32> {
    NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| a.processIdentifier())
}

