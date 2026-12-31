//! Notices when a meeting begins, so that Myna can offer to record it, once for each meeting.
use crate::pick::{rank, Rank, Win};

/// Seen for this long, in milliseconds, it is no window that only passed by.
const REAL: i64 = 1_500;
/// Away for this long, the meeting is over, and the next one is a new one. Shorter gaps are breakout rooms and
/// lost connections.
const OVER: i64 = 90_000;

#[derive(Default)]
pub struct Meets {
    /// Apps in a meeting that was offered or recorded: number, id, and when it was last seen there.
    known: Vec<(i32, String, i64)>,
    fresh: Option<(i32, i64)>,
}

impl Meets {
    /// The windows there are now. Gives back the window of a meeting that has just begun.
    pub fn look<'a>(&mut self, ws: &'a [Win], now: i64) -> Option<&'a Win> {
        self.known.retain(|k| now - k.2 < OVER);
        let mut new = None;
        for w in ws.iter().filter(|w| rank(w) == Rank::Meeting) {
            match self.known.iter_mut().find(|k| k.0 == w.pid && k.1 == w.app) {
                Some(k) => k.2 = now,
                None => new = new.or(Some(w)),
            }
        }
        let Some(w) = new else {
            self.fresh = None;
            return None;
        };
        match self.fresh {
            Some((p, since)) if p == w.pid => {
                if now - since < REAL {
                    return None;
                }
                self.fresh = None;
                self.know(w.pid, &w.app, now);
                Some(w)
            }
            _ => {
                self.fresh = Some((w.pid, now));
                None
            }
        }
    }

    /// Myna is looking again after a while of not looking, as after recording something else. A meeting that was
    /// known no more than `gap` ago and is still there is the same one, however long that was.
    pub fn still(&mut self, ws: &[Win], now: i64, gap: i64) {
        for k in self.known.iter_mut().filter(|k| now - k.2 <= gap) {
            if ws.iter().any(|w| w.pid == k.0 && w.app == k.1 && rank(w) == Rank::Meeting) {
                k.2 = now;
            }
        }
    }

    /// This app's meeting needs no offer: it is being recorded, or was.
    pub fn know(&mut self, pid: i32, app: &str, now: i64) {
        self.known.retain(|k| k.0 != pid);
        self.known.push((pid, app.into(), now));
    }
    /// Whether a meeting may have begun that has not been there for long enough yet.
    pub fn waiting(&self) -> bool {
        self.fresh.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(pid: i32, title: &str) -> Win {
        Win { id: pid as u32 * 10, pid, app: "us.zoom.xos".into(), name: "zoom.us".into(), title: title.into(), w: 900.0, h: 600.0, on_screen: true, ..Default::default() }
    }

    #[test]
    fn offers_each_meeting_once() {
        let mut m = Meets::default();
        let (home, wait, meet) = (w(5, "Zoom Workplace"), w(5, "Waiting Room"), w(5, "Zoom Meeting"));
        assert!(m.look(&[home.clone(), wait], 0).is_none());
        assert!(!m.waiting(), "the waiting room is not the meeting");
        assert!(m.look(&[home.clone(), meet.clone()], 3_000).is_none() && m.waiting());
        assert_eq!(m.look(&[home.clone(), meet.clone()], 6_000).unwrap().id, 50);
        for t in 3..1000 {
            assert!(m.look(&[home.clone(), meet.clone()], t * 3_000).is_none());
        }
        // Out into a breakout room and back.
        let t = 3_000_000;
        assert!(m.look(&[home.clone()], t).is_none());
        assert!(m.look(&[meet.clone()], t + 30_000).is_none() && !m.waiting());
        // The next meeting, after a break.
        assert!(m.look(&[home.clone()], t + 60_000).is_none());
        assert!(m.look(&[home.clone()], t + 130_000).is_none());
        assert!(m.look(&[meet.clone()], t + 133_000).is_none());
        assert!(m.look(&[meet.clone()], t + 136_000).is_some());
    }

    #[test]
    fn a_meeting_that_went_on_meanwhile_is_not_offered_again() {
        let meet = w(5, "Zoom Meeting");
        let offered = |back: &dyn Fn(&mut Meets)| {
            let mut m = Meets::default();
            assert!(m.look(&[meet.clone()], 0).is_none());
            assert!(m.look(&[meet.clone()], 3_000).is_some());
            back(&mut m);
            let first = m.look(&[meet.clone()], 603_000).is_some();
            first || m.look(&[meet.clone()], 606_000).is_some()
        };
        // Ten minutes of recording something else, with the meeting there all along.
        assert!(!offered(&|m| m.still(&[meet.clone()], 600_000, i64::MAX)));
        assert!(!offered(&|m| m.still(&[meet.clone()], 600_000, 3_600_000)));
        // Over when Myna looked again, or not known for too long.
        assert!(offered(&|m| m.still(&[], 600_000, i64::MAX)));
        assert!(offered(&|m| m.still(&[meet.clone()], 600_000, 300_000)));
    }

    #[test]
    fn a_recorded_meeting_is_not_offered_again() {
        let mut m = Meets::default();
        m.know(5, "us.zoom.xos", 1_000);
        let meet = w(5, "Zoom Meeting");
        assert!(m.look(&[meet.clone()], 4_000).is_none() && m.look(&[meet.clone()], 8_000).is_none());
        // One that flashes by is none.
        assert!(m.look(&[w(6, "Zoom Meeting")], 9_000).is_none());
        assert!(m.look(&[], 9_500).is_none());
        assert!(m.look(&[w(6, "Zoom Meeting")], 12_000).is_none());
    }
}
