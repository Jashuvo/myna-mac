//! Getting a window out of sight without minimizing it, because macOS stops sending the picture of a minimized
//! window. It is moved to a bottom corner of the screen, where only its last pixel shows, and goes back to
//! exactly where it was. Whatever happens, the person must get the window back, so the way home is written
//! down before the window moves.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Area {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Area {
        Area { x, y, w, h }
    }
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn low(&self) -> f64 {
        self.y + self.h
    }
    /// How much of this lies in the other, in square points.
    pub fn shared(&self, o: &Area) -> f64 {
        let w = self.right().min(o.right()) - self.x.max(o.x);
        let h = self.low().min(o.low()) - self.y.max(o.y);
        if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
    }
}

/// What can be done to one window of another app. `y` counts down from the top of the main screen.
pub trait Hands {
    fn place(&mut self) -> Option<Area>;
    fn put(&mut self, x: f64, y: f64) -> bool;
    fn minimized(&mut self) -> bool;
    fn unminimize(&mut self);
    fn hidden(&mut self) -> bool;
    fn unhide(&mut self);
    fn full_screen(&mut self) -> bool;
    fn screens(&mut self) -> Vec<Area>;
    fn wait(&mut self, ms: u64);
}

/// How much of a window can be seen.
pub fn seen(a: &Area, screens: &[Area]) -> f64 {
    screens.iter().map(|s| a.shared(s)).sum()
}
/// Few enough points to call it out of sight: a sliver at an edge, no more.
fn gone(a: &Area, screens: &[Area]) -> bool {
    seen(a, screens) <= (a.w * a.h * 0.02).clamp(60.0, 3000.0)
}

/// Where a window can go out of sight, best first. `inset` is how many points may still show; macOS wants one,
/// and some apps, Zoom it seems, only stay put at none.
pub fn spots(a: &Area, screens: &[Area], inset: f64) -> Vec<(f64, f64)> {
    let mut order: Vec<&Area> = screens.iter().collect();
    order.sort_by(|p, q| a.shared(q).total_cmp(&a.shared(p)));
    let mut out = vec![];
    for s in &order {
        for x in [s.right() - inset, s.x - a.w + inset] {
            let y = s.low() - inset;
            // Not where it would stick out onto the screen next to this one.
            if seen(&Area { x, y, ..*a }, screens) <= (inset * inset).max(4.0) + 1.0 {
                out.push((x, y));
            }
        }
    }
    out
}

/// A window that was put out of sight.
#[derive(Clone, Debug, PartialEq)]
pub struct Away {
    pub home: Area,
    pub spot: Area,
    /// Points that still show at the corner; worth remembering for this app.
    pub inset: f64,
    /// How often it came out again by itself lately.
    slips: u32,
}

impl Away {
    /// For a window whose home is known, wherever it is now.
    pub fn at(home: Area) -> Away {
        Away { home, spot: home, inset: 1.0, slips: 0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Hid {
    Away(Away),
    /// It fills a space of its own. macOS records it there, so it can stay.
    FullScreen,
    /// It would not stay out of sight, so it is back where it was.
    Stays,
    /// The window does not answer.
    Lost,
}

fn near(a: &Area, x: f64, y: f64) -> bool {
    (a.x - x).abs() < 2.0 && (a.y - y).abs() < 2.0
}

/// Whether this place could be a window's home: enough of it shows to take hold of it.
fn homely(a: &Area, screens: &[Area]) -> bool {
    screens.iter().any(|s| {
        let (w, h) = (a.right().min(s.right()) - a.x.max(s.x), s.low() - a.y);
        w >= 80.0 && h >= 40.0 && a.y >= s.y - 1.0
    })
}

/// A place as near to home as the screens there are now allow.
pub fn safe_home(home: &Area, screens: &[Area]) -> Area {
    if homely(home, screens) || screens.is_empty() {
        return *home;
    }
    let s = screens[0];
    Area { x: s.x + ((s.w - home.w) / 2.0).max(0.0), y: s.y + ((s.h - home.h) / 3.0).max(30.0), ..*home }
}

/// Puts the window out of sight. `note` is told the way home before anything moves.
pub fn put_away(h: &mut dyn Hands, first: f64, note: &mut dyn FnMut(&Area)) -> Hid {
    if h.full_screen() {
        return Hid::FullScreen;
    }
    let screens = h.screens();
    let Some(now) = h.place() else { return Hid::Lost };
    let home = safe_home(&now, &screens);
    note(&home);
    let up = h.minimized() || h.hidden();
    let second = if first == 0.0 { 1.0 } else { 0.0 };
    for inset in [first, second] {
        for (x, y) in spots(&home, &screens, inset) {
            // A minimized window is moved first, so that it opens out of sight at once.
            if !h.put(x, y) {
                continue;
            }
            if up {
                open(h);
            }
            // Some apps take their window back a moment later, so it is looked at twice.
            let mut ok = true;
            for ms in [80, 260] {
                h.wait(ms);
                match h.place() {
                    Some(p) if gone(&p, &screens) => {}
                    Some(p) if up && ms == 80 && !near(&p, x, y) => {
                        // It opened at its old place. Once more, now that it is open.
                        h.put(x, y);
                    }
                    Some(_) => ok = false,
                    None => return Hid::Lost,
                }
            }
            if let (true, Some(spot)) = (ok, h.place()) {
                if gone(&spot, &screens) {
                    return Hid::Away(Away { home, spot, inset, slips: 0 });
                }
            }
        }
    }
    h.put(home.x, home.y);
    Hid::Stays
}

fn open(h: &mut dyn Hands) {
    if h.hidden() {
        h.unhide();
    }
    if h.minimized() {
        h.unminimize();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Still {
    /// Out of sight, as it should be.
    Yes,
    /// It had been minimized or hidden, or had come out, and is out of sight again.
    Again,
    /// It keeps coming out, so it was put back where it was and is left alone.
    GaveUp,
    Lost,
}

/// Looks after a window that is out of sight. Runs a few times a second.
pub fn mind(h: &mut dyn Hands, a: &mut Away) -> Still {
    let was_down = h.minimized() || h.hidden();
    if was_down {
        h.put(a.spot.x, a.spot.y);
        open(h);
        h.wait(60);
    }
    let screens = h.screens();
    let Some(p) = h.place() else { return Still::Lost };
    if gone(&p, &screens) {
        // Zoom makes its window larger or smaller by itself. The place is what counts.
        a.spot = p;
        return if was_down { Still::Again } else { Still::Yes };
    }
    a.slips += 1;
    if a.slips > 4 {
        bring_back(h, a);
        return Still::GaveUp;
    }
    let (w, hh) = (p.w, p.h);
    let to = spots(&Area { w, h: hh, ..a.home }, &screens, a.inset).first().copied().unwrap_or((a.spot.x, a.spot.y));
    h.put(to.0, to.1);
    h.wait(60);
    match h.place() {
        Some(p) => {
            if gone(&p, &screens) {
                a.spot = p;
            }
            Still::Again
        }
        None => Still::Lost,
    }
}

/// Puts the window back exactly where it was, or as near as today's screens allow.
pub fn bring_back(h: &mut dyn Hands, a: &Away) -> bool {
    let screens = h.screens();
    let to = safe_home(&a.home, &screens);
    for _ in 0..3 {
        open(h);
        h.put(to.x, to.y);
        h.wait(40);
        match h.place() {
            Some(p) if near(&p, to.x, to.y) || homely(&p, &screens) => return true,
            Some(_) => h.wait(120),
            None => return false,
        }
    }
    false
}

// ---- whether an app goes on drawing -------------------------------------------------------------------------

/// Some apps stop drawing when nobody can see them, and nothing tells which. So a while after a window has gone
/// out of sight, its pictures are counted. If they stopped just then, a corner of it is shown; if that does not
/// help, the window goes back to where it was; and if even there nothing moves, it was only a still picture and
/// the window goes away again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Trial {
    None,
    Away { since: i64, count: u64 },
    Corner { since: i64, count: u64 },
    Home { since: i64, count: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Nothing,
    ShowCorner,
    GoHome,
    /// It draws only in view, so it stays at home for good.
    StayHome,
    HideAgain,
}

pub struct Drawing {
    trial: Trial,
    /// When, and how many pictures there had been by then: the last few seconds.
    past: std::collections::VecDeque<(i64, u64)>,
    settled: bool,
}

/// How many points of a corner are shown to an app that wants to be seen.
pub const CORNER: f64 = 48.0;
const PATIENCE: i64 = 6_000;

impl Default for Drawing {
    fn default() -> Drawing {
        Drawing { trial: Trial::None, past: Default::default(), settled: false }
    }
}

impl Drawing {
    /// Told a few times a second how many new pictures there have been in all. `now` in milliseconds.
    pub fn count(&mut self, now: i64, n: u64) {
        self.past.push_back((now, n));
        while self.past.front().is_some_and(|p| now - p.0 > 5_000) {
            self.past.pop_front();
        }
    }
    /// The window has just gone out of sight. Only one that was moving can be seen to stop.
    pub fn gone(&mut self, now: i64, n: u64) {
        let moving = match self.past.front() {
            Some(p) if now - p.0 >= 1_500 => (n - p.1) as f64 * 1000.0 / (now - p.0) as f64 >= 4.0,
            _ => false,
        };
        self.trial = if moving && !self.settled { Trial::Away { since: now, count: n } } else { Trial::None };
        self.past.clear();
    }
    /// Whether it is still finding out, and wants to be asked often.
    pub fn trying(&self) -> bool {
        self.trial != Trial::None
    }
    /// The person took it back, or it is another window now.
    pub fn over(&mut self) {
        self.trial = Trial::None;
        self.past.clear();
    }
    pub fn next(&mut self, now: i64, n: u64) -> Next {
        // The first second still brings pictures of the move itself.
        let (since, count) = match self.trial {
            Trial::None => return Next::Nothing,
            Trial::Away { since, count } | Trial::Corner { since, count } | Trial::Home { since, count } => (since, count),
        };
        if now - since < 1_200 {
            match &mut self.trial {
                Trial::Away { count, .. } | Trial::Corner { count, .. } | Trial::Home { count, .. } => *count = n,
                Trial::None => {}
            }
            return Next::Nothing;
        }
        let drew = n.saturating_sub(count) >= 4;
        match self.trial {
            // Not settled: were it put away once more, it would be looked at once more.
            Trial::Home { .. } if drew => {
                self.trial = Trial::None;
                Next::StayHome
            }
            _ if drew => {
                self.trial = Trial::None;
                self.settled = true;
                Next::Nothing
            }
            _ if now - since < PATIENCE => Next::Nothing,
            Trial::Away { .. } => {
                self.trial = Trial::Corner { since: now, count: n };
                Next::ShowCorner
            }
            Trial::Corner { .. } => {
                self.trial = Trial::Home { since: now, count: n };
                Next::GoHome
            }
            _ => {
                // Still at home too: nothing moved in it all along.
                self.trial = Trial::None;
                Next::HideAgain
            }
        }
    }
}

/// The way home, as it is kept on disk while a window is away.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub pid: i32,
    pub app: String,
    pub home: Area,
}

impl Note {
    pub fn write(&self) -> String {
        format!("{}\n{}\n{} {} {} {}\n", self.pid, self.app, self.home.x, self.home.y, self.home.w, self.home.h)
    }
    pub fn read(t: &str) -> Option<Note> {
        let mut l = t.lines();
        let pid = l.next()?.parse().ok()?;
        let app = l.next()?.to_string();
        let n: Vec<f64> = l.next()?.split(' ').filter_map(|x| x.parse().ok()).collect();
        (n.len() == 4).then(|| Note { pid, app, home: Area::new(n[0], n[1], n[2], n[3]) })
    }
}

/// Whether a window found at `a` is one Myna left at a corner: nearly nothing of it shows, and it hangs at the
/// bottom of a screen.
pub fn left_behind(a: &Area, screens: &[Area]) -> bool {
    gone(a, screens) && screens.iter().any(|s| (a.y - s.low()).abs() <= CORNER + 2.0 && ((a.x - s.right()).abs() <= CORNER + 2.0 || (a.right() - s.x).abs() <= CORNER + 2.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that behaves as macOS and the app in it would.
    struct Fake {
        at: Area,
        screens: Vec<Area>,
        min: bool,
        hid: bool,
        full: bool,
        /// macOS keeps at least this many points on the screen.
        keeps: f64,
        /// The app takes its window back when any of it shows at the corner.
        shy: bool,
        /// The app always takes its window back.
        stubborn: bool,
        alive: bool,
        moves: usize,
        back: Option<Area>,
    }
    impl Fake {
        fn new() -> Fake {
            Fake { at: Area::new(300.0, 120.0, 1200.0, 750.0), screens: vec![Area::new(0.0, 0.0, 1920.0, 1080.0)], min: false, hid: false, full: false, keeps: 1.0, shy: false, stubborn: false, alive: true, moves: 0, back: None }
        }
    }
    impl Hands for Fake {
        fn place(&mut self) -> Option<Area> {
            self.alive.then_some(self.at)
        }
        fn put(&mut self, x: f64, y: f64) -> bool {
            self.moves += 1;
            let old = self.at;
            let s = self.screens[0];
            let k = self.keeps;
            let clamp = self.screens.len() == 1;
            self.at.x = if clamp { x.clamp(s.x - self.at.w + k, s.right() - k) } else { x };
            self.at.y = if clamp { y.clamp(s.y, s.low() - k) } else { y };
            let shows = seen(&self.at, &self.screens);
            if self.stubborn && shows < 100.0 || self.shy && x < s.right() && shows < 100.0 {
                self.back = Some(old);
            }
            self.alive && !self.full
        }
        fn minimized(&mut self) -> bool {
            self.min
        }
        fn unminimize(&mut self) {
            self.min = false;
        }
        fn hidden(&mut self) -> bool {
            self.hid
        }
        fn unhide(&mut self) {
            self.hid = false;
        }
        fn full_screen(&mut self) -> bool {
            self.full
        }
        fn screens(&mut self) -> Vec<Area> {
            self.screens.clone()
        }
        fn wait(&mut self, ms: u64) {
            if ms > 100 || self.stubborn {
                if let Some(b) = self.back.take() {
                    self.at = b;
                }
            }
        }
    }

    fn away(f: &mut Fake) -> Away {
        let mut told = None;
        let r = put_away(f, 1.0, &mut |h| told = Some(*h));
        let Hid::Away(a) = r else { panic!("{r:?}") };
        assert_eq!(told, Some(a.home));
        assert!(seen(&f.at, &f.screens) <= 60.0, "{:?}", f.at);
        a
    }

    #[test]
    fn goes_to_the_corner_and_comes_back_exactly() {
        let mut f = Fake::new();
        let old = f.at;
        let a = away(&mut f);
        assert_eq!((f.at.x, f.at.y), (1919.0, 1079.0));
        assert_eq!(a.home, old);
        assert!(bring_back(&mut f, &a));
        assert_eq!(f.at, old);
    }

    #[test]
    fn an_app_that_minds_one_point_gets_none() {
        let mut f = Fake { shy: true, keeps: 0.0, ..Fake::new() };
        let old = f.at;
        let a = away(&mut f);
        assert_eq!(a.inset, 0.0);
        assert_eq!(a.home, old, "the way home is where it was first");
        assert!(bring_back(&mut f, &a));
        assert_eq!(f.at, old);
    }

    #[test]
    fn a_window_that_will_not_go_is_left_where_it_was() {
        let mut f = Fake { stubborn: true, ..Fake::new() };
        let old = f.at;
        assert_eq!(put_away(&mut f, 1.0, &mut |_| {}), Hid::Stays);
        assert_eq!(f.at, old);
        assert!(f.moves < 12);
        let mut f = Fake { full: true, ..Fake::new() };
        assert_eq!(put_away(&mut f, 1.0, &mut |_| panic!("nothing to note")), Hid::FullScreen);
    }

    #[test]
    fn minimizing_it_later_brings_it_up_out_of_sight() {
        let mut f = Fake::new();
        let old = f.at;
        let mut a = away(&mut f);
        for _ in 0..50 {
            f.min = true;
            assert_eq!(mind(&mut f, &mut a), Still::Again);
            assert!(!f.min && gone(&f.at, &f.screens));
            f.hid = true;
            assert_eq!(mind(&mut f, &mut a), Still::Again);
            assert_eq!(mind(&mut f, &mut a), Still::Yes);
        }
        // Already minimized or hidden when it is put away.
        assert!(bring_back(&mut f, &a));
        f.min = true;
        f.hid = true;
        let a = away(&mut f);
        assert!(!f.min && !f.hid);
        assert!(bring_back(&mut f, &a));
        assert_eq!(f.at, old);
    }

    #[test]
    fn does_not_fight_for_ever() {
        let mut f = Fake::new();
        let old = f.at;
        let mut a = away(&mut f);
        let mut n = 0;
        loop {
            f.at = Area { x: 200.0, y: 200.0, ..f.at };
            n += 1;
            match mind(&mut f, &mut a) {
                Still::GaveUp => break,
                s => assert_eq!(s, Still::Again),
            }
        }
        assert_eq!(n, 5);
        assert_eq!(f.at, old);
        f.alive = false;
        assert_eq!(mind(&mut f, &mut a), Still::Lost);
        assert!(!bring_back(&mut f, &a));
    }

    #[test]
    fn two_screens() {
        // One to the right: the corner between them would show it there, so it goes to the other side.
        let one = Area::new(0.0, 0.0, 1920.0, 1080.0);
        let side = Area::new(1920.0, 0.0, 1920.0, 1200.0);
        let win = Area::new(300.0, 120.0, 1200.0, 750.0);
        assert_eq!(spots(&win, &[one, side], 1.0)[0], (-1199.0, 1079.0));
        let mut f = Fake { screens: vec![one, side], ..Fake::new() };
        let old = f.at;
        let a = away(&mut f);
        // The other screen goes away in the meantime, with the window's home on it.
        let far = Away { home: Area::new(2500.0, 100.0, 1200.0, 750.0), ..a.clone() };
        f.screens = vec![one];
        assert!(bring_back(&mut f, &far));
        assert!(homely(&f.at, &f.screens), "{:?}", f.at);
        assert!(bring_back(&mut f, &a));
        assert_eq!(f.at, old);
    }

    /// Runs an app that draws 20 times a second while `draws` says so, and tells what was done and when.
    fn act(mut draws: impl FnMut(&str) -> bool) -> Vec<(i64, Next)> {
        let (mut d, mut n, mut place, mut out) = (Drawing::default(), 0u64, "home", vec![]);
        for i in 0..200i64 {
            let now = i * 330;
            if draws(place) {
                n += 6;
            }
            d.count(now, n);
            if i == 10 {
                place = "away";
                d.gone(now, n);
            }
            let x = d.next(now, n);
            match x {
                Next::Nothing => continue,
                Next::ShowCorner => place = "corner",
                Next::GoHome | Next::StayHome => place = "home",
                Next::HideAgain => {
                    place = "away";
                    d.gone(now, n);
                }
            }
            out.push((now, x));
        }
        out
    }

    #[test]
    fn notices_an_app_that_only_draws_in_view() {
        let only = |v: Vec<(i64, Next)>| v.into_iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(only(act(|_| true)), []);
        assert_eq!(only(act(|p| p != "away")), [Next::ShowCorner]);
        let v = act(|p| p == "home");
        assert_eq!(only(v.clone()), [Next::ShowCorner, Next::GoHome, Next::StayHome]);
        assert!(v[2].0 < 20_000, "{v:?}");
        // The picture came to a stand just as the window went away, by chance: found out, and left in peace.
        let mut t = 0;
        assert_eq!(
            only(act(|_| {
                t += 1;
                t < 12
            })),
            [Next::ShowCorner, Next::GoHome, Next::HideAgain]
        );
        // One that was still before is never bothered.
        assert_eq!(only(act(|_| false)), []);
    }

    #[test]
    fn a_corner_can_be_shown() {
        let mut f = Fake::new();
        let mut a = away(&mut f);
        a.inset = CORNER;
        let to = spots(&a.home, &f.screens, a.inset)[0];
        f.put(to.0, to.1);
        assert_eq!(mind(&mut f, &mut a), Still::Yes);
        assert_eq!(seen(&f.at, &f.screens), CORNER * CORNER);
        assert!(left_behind(&f.at, &f.screens));
    }

    #[test]
    fn the_way_home_survives_a_crash() {
        let n = Note { pid: 412, app: "us.zoom.xos".into(), home: Area::new(300.5, -20.0, 1200.0, 750.0) };
        assert_eq!(Note::read(&n.write()), Some(n));
        assert_eq!(Note::read("garbage"), None);
        assert_eq!(Note::read("1\nx\n1 2 3\n"), None);
        let mut f = Fake::new();
        assert!(!left_behind(&f.at, &f.screens));
        away(&mut f);
        assert!(left_behind(&f.at, &f.screens));
        assert!(!left_behind(&Area::new(0.0, 5000.0, 100.0, 100.0), &f.screens), "some other app's own trick");
    }
}
