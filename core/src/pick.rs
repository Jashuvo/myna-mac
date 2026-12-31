//! Which window to record. Knows the usual meeting apps by the names of their windows, and keeps to the
//! meeting while windows come and go.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Win {
    pub id: u32,
    pub pid: i32,
    /// The app's own id, such as us.zoom.xos.
    pub app: String,
    /// The app's name as people know it.
    pub name: String,
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub layer: i32,
    /// Somewhere on the screen now, also when covered. Not when minimized, hidden or in another space.
    pub on_screen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// Not something to record: toolbars, tiny or empty windows.
    Never,
    /// Settings, chat, a list of people.
    Side,
    /// An ordinary window, and a meeting app's front page.
    Plain,
    /// The small floating picture of a meeting.
    Small,
    /// Before the meeting lets you in.
    Lobby,
    Meeting,
}

const BROWSERS: [&str; 12] = [
    "com.apple.Safari", "com.google.Chrome", "com.google.Chrome.beta", "com.google.Chrome.canary", "company.thebrowser.Browser", "company.thebrowser.dia",
    "com.microsoft.edgemac", "com.brave.Browser", "org.mozilla.firefox", "com.operasoftware.Opera", "com.vivaldi.Vivaldi", "org.chromium.Chromium",
];

pub fn is_browser(app: &str) -> bool {
    BROWSERS.contains(&app)
}
pub fn is_zoom(app: &str) -> bool {
    app == "us.zoom.xos"
}
/// Apps that are there for meetings.
pub fn is_meeting_app(app: &str) -> bool {
    is_zoom(app) || matches!(app, "com.microsoft.teams2" | "com.microsoft.teams" | "com.cisco.webexmeetingsapp" | "com.webex.meetingmanager" | "Cisco-Systems.Spark" | "com.apple.FaceTime" | "com.skype.skype")
}

/// Whether this program belongs to the app: its helpers often play the sound.
pub fn family(app: &str, other: &str) -> bool {
    let root = if is_zoom(app) { "us.zoom" } else { app };
    !app.is_empty() && (other == app || other.strip_prefix(root).is_some_and(|r| r.starts_with('.')))
}

pub fn rank(w: &Win) -> Rank {
    let t = w.title.trim().to_lowercase();
    if w.layer != 0 && !(is_zoom(&w.app) && t.contains("floating video")) || w.w < 120.0 || w.h < 80.0 {
        return Rank::Never;
    }
    let has = |l: &[&str]| l.iter().any(|x| t.contains(x));
    if is_zoom(&w.app) {
        return if has(&["toolbar", "statusbar", "status bar", "tooltip", "annotation", "sharing indicator"]) {
            Rank::Never
        } else if has(&["floating video", "thumbnail"]) {
            Rank::Small
        } else if has(&["waiting room", "waiting for", "connecting", "joining"]) {
            Rank::Lobby
        } else if has(&["chat", "participants", "settings", "sign in", "log in", "login", "about", "polls", "q&a", "schedule", "breakout rooms -", "reactions"]) {
            Rank::Side
        } else if has(&["meeting", "webinar", "breakout room"]) {
            Rank::Meeting
        } else if t.is_empty() && !w.on_screen {
            Rank::Never
        } else {
            Rank::Plain
        };
    }
    if t.is_empty() && !w.on_screen {
        return Rank::Never;
    }
    if is_browser(&w.app) {
        let meet = t.starts_with("meet - ") || t.starts_with("meet – ") || t.starts_with("meet: ") || has(&["google meet", "zoom meeting", "| microsoft teams meeting"]);
        return if meet { Rank::Meeting } else { Rank::Plain };
    }
    if w.app.starts_with("com.microsoft.teams") {
        return if has(&["compact view"]) {
            Rank::Small
        } else if t.contains("meeting") || t.starts_with("call with") || t.contains("| call") {
            Rank::Meeting
        } else {
            Rank::Plain
        };
    }
    if matches!(w.app.as_str(), "com.cisco.webexmeetingsapp" | "com.webex.meetingmanager" | "Cisco-Systems.Spark") {
        return if t.contains("meeting") || t.contains("call") { Rank::Meeting } else { Rank::Plain };
    }
    if w.app == "com.tinyspeck.slackmacgap" && t.contains("huddle") {
        return Rank::Meeting;
    }
    Rank::Plain
}

/// The best window of these to record. They should all be one app's.
pub fn best(ws: &[Win]) -> Option<&Win> {
    ws.iter().filter(|w| rank(w) > Rank::Never && !passing(w, ws)).max_by(|a, b| key(a).partial_cmp(&key(b)).unwrap())
}
/// A window without a name beside ones that have one: the little card over a browser's tab, a menu, a hint. It
/// is gone in a moment, and nobody means it when they pick the app.
fn passing(w: &Win, all: &[Win]) -> bool {
    w.title.trim().is_empty() && all.iter().any(|o| o.pid == w.pid && !o.title.trim().is_empty() && rank(o) > Rank::Never)
}

/// A program that plays sound, as macOS lists them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub pid: i32,
    pub app: String,
    /// The programs that started it, nearest first, and the one macOS holds responsible for it.
    pub above: Vec<i32>,
    pub owner: i32,
}

/// Whether what this program plays is the sound of the app `pid`, called `app`. A browser's sound comes from a
/// helper without a window, Safari's from one that macOS itself started, FaceTime's from one of the system's.
pub fn plays_for(p: &Player, pid: i32, app: &str) -> bool {
    p.pid == pid
        || p.owner == pid
        || p.above.contains(&pid)
        || app == "com.apple.FaceTime" && p.app.contains("avconference")
        || family(app, &p.app) && !(p.app != app && is_browser(&p.app))
}
fn key(w: &Win) -> (Rank, bool, f64) {
    (rank(w), w.on_screen, w.w * w.h)
}

/// One line in the list of what can be recorded.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub pid: i32,
    pub app: String,
    pub name: String,
    /// The window to start with. When the app has several, each has its own line.
    pub win: u32,
    pub title: String,
    pub meeting: bool,
    /// Whether this app has other lines too.
    pub several: bool,
}

/// What can be recorded: meetings first, then the app in front, then the others by name. `front`: apps by
/// how recently they were used, newest first.
pub fn offers(all: &[Win], own: i32, front: &[i32]) -> Vec<Offer> {
    let mut by: Vec<(i32, Vec<&Win>)> = vec![];
    for w in all.iter().filter(|w| w.pid != own && rank(w) > Rank::Never && !w.app.is_empty() && !passing(w, all)) {
        match by.iter_mut().find(|b| b.0 == w.pid) {
            Some(b) => b.1.push(w),
            None => by.push((w.pid, vec![w])),
        }
    }
    let mut out = vec![];
    for (pid, mut ws) in by {
        ws.sort_by(|a, b| key(b).partial_cmp(&key(a)).unwrap());
        // With a meeting going on, the app's other windows are not what anybody is after.
        let top = rank(ws[0]);
        if is_meeting_app(&ws[0].app) && top >= Rank::Small {
            ws.truncate(1);
        }
        ws.retain(|w| rank(w) > Rank::Side || top == Rank::Side);
        ws.truncate(8);
        let several = ws.len() > 1;
        for w in ws {
            out.push(Offer { pid, app: w.app.clone(), name: w.name.clone(), win: w.id, title: title(w), meeting: rank(w) >= Rank::Small, several });
        }
    }
    let place = |o: &Offer| (!o.meeting, front.iter().position(|p| *p == o.pid).unwrap_or(usize::MAX), o.name.to_lowercase());
    out.sort_by_key(place);
    out
}

/// What to call a window. Browsers add their own name and the profile's to every title.
pub fn title(w: &Win) -> String {
    let t = w.title.trim();
    if t.is_empty() {
        return w.name.clone();
    }
    if is_zoom(&w.app) && rank(w) == Rank::Small {
        return "Zoom Meeting".into();
    }
    let mut t = t.to_string();
    if is_browser(&w.app) {
        for cut in [" - Google Chrome", " – Google Chrome", " - Brave", " - Microsoft\u{200b} Edge", " - Microsoft Edge", " — Mozilla Firefox"] {
            if let Some(i) = t.find(cut) {
                t.truncate(i);
            }
        }
    }
    t
}

/// What is chosen: an app, and maybe one window of it and no other.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub pid: i32,
    pub app: String,
    pub name: String,
    /// The window to begin with.
    pub win: u32,
    /// The person chose this very window, so a better-looking one does not take over.
    pub fixed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// All is well with the window in hand.
    Stay,
    /// Record this one from now on.
    Go(u32),
    /// There is no window. The sound goes on, and the last picture stays.
    None,
}

/// Follows the meeting from window to window.
pub struct Follow {
    pub win: Option<u32>,
    fixed: bool,
    better: Option<(u32, i64)>,
    /// Since when there has been no window of a meeting, in milliseconds.
    pub without: Option<i64>,
    pub had_meeting: bool,
}

/// A better window has to be there this long, so that ones that only flash by are passed over.
const STEADY: i64 = 900;

impl Follow {
    pub fn new(t: &Target) -> Follow {
        Follow { win: Some(t.win), fixed: t.fixed, better: None, without: None, had_meeting: false }
    }

    /// `ws`: all windows of the app, also those not on the screen. `now` in milliseconds.
    pub fn look(&mut self, ws: &[Win], now: i64) -> Step {
        let best = best(ws);
        let meeting = best.is_some_and(|b| rank(b) >= Rank::Small);
        self.had_meeting |= meeting;
        self.without = if meeting { None } else { self.without.or(Some(now)) };
        let here = self.win.and_then(|id| ws.iter().find(|w| w.id == id));
        let Some(here) = here else {
            // It is gone. Any other window of the app will do, best first.
            self.better = None;
            let was = self.win.take();
            return match best {
                Some(b) if rank(b) > Rank::Side || was.is_none() && !self.had_meeting => {
                    self.win = Some(b.id);
                    self.fixed = false;
                    Step::Go(b.id)
                }
                _ => Step::None,
            };
        };
        let up = best.filter(|b| !self.fixed && b.id != here.id && rank(b) > rank(here) && rank(b) >= Rank::Small);
        match (up, self.better) {
            (Some(b), Some((id, since))) if id == b.id => {
                if now - since >= STEADY {
                    self.better = None;
                    self.win = Some(b.id);
                    return Step::Go(b.id);
                }
            }
            (Some(b), _) => self.better = Some((b.id, now)),
            (None, _) => self.better = None,
        }
        Step::Stay
    }

    /// Whether the meeting is over: there was one, and for a minute there has been neither window nor sound of it.
    pub fn over(&self, now: i64, last_sound: i64) -> bool {
        self.had_meeting && self.without.is_some_and(|w| now - w >= 60_000) && now - last_sound >= 60_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(id: u32, pid: i32, app: &str, title: &str, size: (f64, f64), on: bool) -> Win {
        Win { id, pid, app: app.into(), name: app.rsplit('.').next().unwrap().into(), title: title.into(), x: 10.0, y: 40.0, w: size.0, h: size.1, layer: 0, on_screen: on }
    }
    const Z: &str = "us.zoom.xos";

    #[test]
    fn finds_the_zoom_meeting_among_its_windows() {
        let home = w(1, 5, Z, "Zoom Workplace", (1200.0, 800.0), true);
        let meet = w(2, 5, Z, "Zoom Meeting", (900.0, 600.0), true);
        let chat = w(3, 5, Z, "Meeting Chat", (1900.0, 1000.0), true);
        let bar = w(4, 5, Z, "zoom share toolbar window", (700.0, 90.0), true);
        let mut float = w(5, 5, Z, "zoom floating video window", (240.0, 180.0), true);
        float.layer = 3;
        let wait = w(6, 5, Z, "Waiting Room", (600.0, 400.0), true);
        assert_eq!(best(&[home.clone(), meet.clone(), chat.clone(), bar.clone(), float.clone(), wait.clone()]).unwrap().id, 2);
        assert_eq!(best(&[home.clone(), chat.clone(), bar.clone(), float.clone(), wait.clone()]).unwrap().id, 6);
        assert_eq!(best(&[home.clone(), chat.clone(), bar.clone(), float]).unwrap().id, 5);
        assert_eq!(best(&[home, chat.clone(), bar.clone()]).unwrap().id, 1);
        assert_eq!(best(&[chat]).unwrap().id, 3);
        assert_eq!(best(&[bar]), None);
        // Minimized, the meeting is still the one.
        let min = w(2, 5, Z, "Zoom Meeting 40-Minutes", (900.0, 600.0), false);
        assert_eq!(rank(&min), Rank::Meeting);
    }

    #[test]
    fn a_card_over_a_tab_is_no_window_to_record() {
        const C: &str = "com.google.Chrome";
        let (page, card) = (w(1, 2, C, "Sounds - Google Chrome", (1920.0, 1050.0), true), w(2, 2, C, "", (376.0, 242.0), true));
        let all = [card.clone(), page.clone()];
        assert_eq!(best(&all).unwrap().id, 1);
        assert_eq!(offers(&all, 9, &[2]).iter().map(|o| o.win).collect::<Vec<_>>(), [1]);
        // An app whose windows have no names is still there, and so is one beside an app that has them.
        assert_eq!(best(&[card.clone()]).unwrap().id, 2);
        assert_eq!(offers(&[w(3, 4, "x.y", "", (400.0, 300.0), true), page], 9, &[]).len(), 2);
    }

    #[test]
    fn knows_who_plays_for_whom() {
        const C: &str = "com.google.Chrome";
        let p = |pid, app: &str, above: &[i32], owner| Player { pid, app: app.into(), above: above.to_vec(), owner };
        assert!(plays_for(&p(7, C, &[1], 7), 7, C));
        assert!(plays_for(&p(8, "com.google.Chrome.helper", &[7, 1], 8), 7, C));
        assert!(plays_for(&p(8, "com.google.Chrome.helper", &[], 0), 7, C));
        assert!(plays_for(&p(9, "com.apple.WebKit.GPU", &[1], 5), 5, "com.apple.Safari"));
        assert!(!plays_for(&p(9, "com.apple.WebKit.GPU", &[1], 6), 5, "com.apple.Safari"));
        assert!(!plays_for(&p(8, "com.google.Chrome.canary", &[1], 8), 7, C));
        assert!(!plays_for(&p(8, "com.brave.Browser.helper", &[6], 6), 7, C));
        assert!(plays_for(&p(8, "us.zoom.caphost", &[1], 8), 7, Z));
        assert!(plays_for(&p(3, "com.apple.avconferenced", &[1], 3), 7, "com.apple.FaceTime"));
    }

    #[test]
    fn helpers_belong_to_their_app() {
        assert!(family(Z, "us.zoom.CptHost") && family(Z, Z) && family("com.google.Chrome", "com.google.Chrome.helper"));
        assert!(!family("com.google.Chrome", "com.google.ChromeRemote") && !family("", "") && !family(Z, "us.zoomed.app"));
    }

    #[test]
    fn the_list_puts_meetings_first() {
        let all = vec![
            w(10, 1, "com.apple.Notes", "Shopping", (500.0, 500.0), true),
            w(11, 2, "com.google.Chrome", "News - Google Chrome – Home", (900.0, 700.0), true),
            w(12, 2, "com.google.Chrome", "Meet - abc-defg-hij - Google Chrome", (900.0, 700.0), true),
            w(13, 3, Z, "Zoom Meeting", (900.0, 700.0), false),
            w(14, 3, Z, "Zoom Workplace", (900.0, 700.0), true),
            w(15, 9, "app.myna.personal", "Settings", (400.0, 300.0), true),
            w(16, 4, "com.apple.TextEdit", "", (500.0, 500.0), false),
            w(17, 1, "com.apple.Notes", "Second", (700.0, 500.0), true),
        ];
        let o = offers(&all, 9, &[1, 2, 3]);
        let t: Vec<(&str, bool)> = o.iter().map(|o| (o.title.as_str(), o.meeting)).collect();
        assert_eq!(t, [("Meet - abc-defg-hij", true), ("Zoom Meeting", true), ("Second", false), ("Shopping", false), ("News", false)]);
        assert!(o[0].several && !o[1].several && o[2].several);
    }

    #[test]
    fn follows_from_the_waiting_room_into_the_meeting_and_out() {
        let t = Target { pid: 5, app: Z.into(), name: "zoom.us".into(), win: 6, fixed: false };
        let mut f = Follow::new(&t);
        let home = w(1, 5, Z, "Zoom Workplace", (1200.0, 800.0), true);
        let wait = w(6, 5, Z, "Waiting Room", (600.0, 400.0), true);
        let meet = w(7, 5, Z, "Zoom Meeting", (900.0, 600.0), true);
        assert_eq!(f.look(&[home.clone(), wait.clone()], 0), Step::Stay);
        // Both for a moment: it has to stay before it is believed.
        assert_eq!(f.look(&[home.clone(), wait.clone(), meet.clone()], 300), Step::Stay);
        assert_eq!(f.look(&[home.clone(), wait.clone(), meet.clone()], 1300), Step::Go(7));
        // Gone at once: no waiting.
        let mut f = Follow::new(&t);
        assert_eq!(f.look(&[home.clone(), meet.clone()], 0), Step::Go(7));
        // Minimized or in another space is not gone.
        let away = Win { on_screen: false, ..meet.clone() };
        assert_eq!(f.look(&[home.clone(), away], 900), Step::Stay);
        // Sharing your own screen leaves only the floating picture.
        let mut float = w(9, 5, Z, "zoom floating video window", (240.0, 180.0), true);
        float.layer = 3;
        assert_eq!(f.look(&[home.clone(), float.clone()], 2000), Step::Go(9));
        assert_eq!(f.look(&[home.clone(), float.clone(), meet.clone()], 3000), Step::Stay);
        assert_eq!(f.look(&[home.clone(), float, meet.clone()], 4000), Step::Go(7));
        // Over: back to the front page. Not ended until a quiet minute has gone by.
        assert_eq!(f.look(&[home.clone()], 5000), Step::Go(1));
        assert!(!f.over(50_000, 0));
        assert!(!f.over(66_000, 30_000), "somebody still talks");
        assert!(f.over(66_000, 4000));
        // A new meeting in the same recording.
        assert_eq!(f.look(&[home.clone(), meet.clone()], 70_000), Step::Stay);
        assert_eq!(f.look(&[home, meet], 71_000), Step::Go(7));
        assert!(!f.over(200_000, 4000));
        assert_eq!(f.look(&[], 80_000), Step::None);
        assert_eq!(f.look(&[], 80_300), Step::None);
    }

    #[test]
    fn a_window_you_chose_yourself_is_kept() {
        let t = Target { pid: 5, app: Z.into(), name: "zoom.us".into(), win: 1, fixed: true };
        let mut f = Follow::new(&t);
        let home = w(1, 5, Z, "Zoom Workplace", (1200.0, 800.0), true);
        let meet = w(7, 5, Z, "Zoom Meeting", (900.0, 600.0), true);
        for i in 0..20 {
            assert_eq!(f.look(&[home.clone(), meet.clone()], i * 500), Step::Stay);
        }
        assert_eq!(f.look(&[meet], 20_000), Step::Go(7));
        // An ordinary app never counts as a meeting that ends.
        let mut f = Follow::new(&Target { app: "com.apple.Notes".into(), win: 3, ..t });
        f.look(&[w(3, 5, "com.apple.Notes", "x", (500.0, 500.0), true)], 0);
        f.look(&[], 1000);
        assert!(!f.over(1_000_000, 0));
    }
}
