//! Where every picture and every bit of sound belongs in the recording. Pictures only come when something
//! changes, sound can stop and start, the Mac can sleep, and a pause takes time out. What leaves here is one
//! steady line: a picture at least every second, and sound without holes.
use crate::mp4::TICKS;

pub const RATE: u64 = 48_000;
const SEC: i64 = 1_000_000_000;
/// With nothing new on screen, the same picture is written again after this long.
const STILL: i64 = SEC;
/// When the first picture is this late, a black one opens the recording.
const LATE: i64 = 1_500_000_000;
/// Sound that is off by less than this is let in as it comes.
const NEAR: i64 = 5_000_000;
/// Off by up to this much: one sample more or less in each bit until it fits, which nobody hears.
const FAR: i64 = 40_000_000;
/// Sound that has not come for this long is not coming, so silence takes its place.
const QUIET: i64 = SEC;

/// What to do with a picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Put<P> {
    pub picture: P,
    /// In ticks from the start.
    pub at: u64,
    /// It has to stand on its own.
    pub key: bool,
}

/// What to do with a bit of sound that came in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fit {
    /// Samples of silence before it.
    pub silence: u64,
    /// Samples to leave out at its start.
    pub skip: u64,
    /// One sample to say twice (1) or to leave out (-1).
    pub nudge: i8,
}

pub struct Clock<P> {
    begun: i64,
    /// Time taken out by pauses so far.
    out: i64,
    paused: Option<i64>,
    last: Option<P>,
    last_at: i64,
    any: bool,
    fresh: bool,
    heard: u64,
    /// How often sound had to be patched, for the report.
    pub patched: u32,
}

impl<P: Clone> Clock<P> {
    /// `now` in nanoseconds of the Mac's own clock, as are all other times here.
    pub fn new(now: i64) -> Clock<P> {
        Clock { begun: now, out: 0, paused: None, last: None, last_at: -1, any: false, fresh: false, heard: 0, patched: 0 }
    }

    /// Time since the start, without pauses.
    pub fn elapsed(&self, now: i64) -> i64 {
        (self.paused.unwrap_or(now) - self.begun - self.out).max(0)
    }
    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }
    pub fn pause(&mut self, now: i64) {
        if self.paused.is_none() {
            self.paused = Some(now.max(self.begun));
        }
    }
    pub fn resume(&mut self, now: i64) {
        if let Some(p) = self.paused.take() {
            self.out += (now - p).max(0);
            self.fresh = true;
        }
    }
    /// The Mac slept, so this stretch counts as a pause that nobody asked for.
    pub fn skip(&mut self, from: i64, to: i64) {
        if self.paused.is_none() {
            self.pause(from);
            self.resume(to);
        }
    }

    fn put(&mut self, p: P, at: i64) -> Option<Put<P>> {
        let at = at.max(0);
        let ticks = |t: i64| (t as i128 * TICKS as i128 / SEC as i128) as u64;
        if self.any && ticks(at) <= ticks(self.last_at) {
            // Too close to the one before to be seen. It is still the newest there is.
            self.last = Some(p);
            return None;
        }
        self.last = Some(p.clone());
        self.last_at = at;
        let key = !self.any || std::mem::take(&mut self.fresh);
        self.any = true;
        Some(Put { picture: p, at: ticks(at), key })
    }

    /// A new picture that was on screen at `at`.
    pub fn picture(&mut self, at: i64, p: P) -> Option<Put<P>> {
        if self.paused.is_some() {
            // Kept, so that going on starts with what is there now.
            self.last = Some(p);
            return None;
        }
        // The first picture always opens the recording.
        let t = if self.any { self.elapsed(at) } else { 0 };
        self.put(p, t)
    }

    /// Runs a few times a second. Writes the last picture again when nothing new came.
    pub fn tick(&mut self, now: i64, black: impl FnOnce() -> Option<P>) -> Option<Put<P>> {
        if self.paused.is_some() {
            return None;
        }
        let t = self.elapsed(now);
        if !self.any {
            let p = (t >= LATE).then(black).flatten()?;
            return self.put(p, 0);
        }
        if t - self.last_at < STILL && !self.fresh {
            return None;
        }
        let p = self.last.clone()?;
        self.put(p, t)
    }

    pub fn has_picture(&self) -> bool {
        self.any
    }
    /// The newest picture there is.
    pub fn newest(&self) -> Option<&P> {
        self.last.as_ref()
    }

    /// Where `n` samples that were heard from `at` on belong. `None` when none of it does.
    pub fn sound(&mut self, at: i64, n: u64) -> Option<Fit> {
        if self.paused.is_some() || n == 0 {
            return None;
        }
        let here = at - self.begun - self.out;
        let off = here - samples_ns(self.heard);
        let mut f = Fit::default();
        if off > FAR {
            f.silence = ns_samples(off);
            self.patched += (self.heard > 0) as u32;
        } else if off < -FAR {
            f.skip = ns_samples(-off);
            if f.skip >= n {
                return None;
            }
        } else if off.abs() > NEAR {
            f.nudge = off.signum() as i8;
        }
        self.heard = (self.heard + f.silence + n - f.skip).saturating_add_signed(f.nudge as i64);
        Some(f)
    }

    /// Samples of silence to add when no sound has come for a while.
    pub fn hush(&mut self, now: i64) -> u64 {
        if self.paused.is_some() {
            return 0;
        }
        let missing = self.elapsed(now) - samples_ns(self.heard);
        if missing < QUIET {
            return 0;
        }
        let n = ns_samples(missing - QUIET / 2);
        self.heard += n;
        n
    }

    /// The end of the recording in ticks, and how many samples of silence bring the sound up to it.
    pub fn end(&mut self, now: i64) -> (u64, u64, u64) {
        let t = self.elapsed(now).max(self.last_at + SEC / 60);
        let whole = ns_samples(t);
        let silence = whole.saturating_sub(self.heard);
        self.heard += silence;
        ((t as i128 * TICKS as i128 / SEC as i128) as u64, silence, whole)
    }
}

fn samples_ns(n: u64) -> i64 {
    (n as i128 * SEC as i128 / RATE as i128) as i64
}
fn ns_samples(t: i64) -> u64 {
    (t.max(0) as i128 * RATE as i128 / SEC as i128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    const MS: i64 = 1_000_000;
    const T0: i64 = 77 * SEC;

    #[test]
    fn pictures_keep_coming_when_nothing_moves() {
        let mut c = Clock::new(T0);
        // The first one is a little late and still opens the recording.
        assert_eq!(c.picture(T0 + 90 * MS, 'a'), Some(Put { picture: 'a', at: 0, key: true }));
        assert_eq!(c.tick(T0 + 500 * MS, || None), None);
        assert_eq!(c.tick(T0 + 1250 * MS, || None), Some(Put { picture: 'a', at: 112_500, key: false }));
        assert_eq!(c.picture(T0 + 1300 * MS, 'b').unwrap().at, 117_000);
        // One that was on screen before what is already written is not put out of order, but is the newest.
        assert_eq!(c.picture(T0 + 1290 * MS, 'c'), None);
        assert_eq!(c.tick(T0 + 2400 * MS, || None).unwrap().picture, 'c');
    }

    #[test]
    fn a_black_picture_opens_when_none_comes() {
        let mut c = Clock::new(T0);
        assert_eq!(c.tick(T0 + 1000 * MS, || Some('#')), None);
        assert_eq!(c.tick(T0 + 1600 * MS, || Some('#')), Some(Put { picture: '#', at: 0, key: true }));
        assert_eq!(c.picture(T0 + 1700 * MS, 'a').unwrap().at, 153_000);
    }

    #[test]
    fn a_pause_takes_its_time_out() {
        let mut c = Clock::new(T0);
        c.picture(T0, 'a');
        assert_eq!(c.sound(T0, 48_000), Some(Fit::default()));
        c.pause(T0 + 1000 * MS);
        assert_eq!(c.picture(T0 + 5000 * MS, 'b'), None);
        assert_eq!(c.sound(T0 + 5000 * MS, 960), None);
        assert_eq!(c.elapsed(T0 + 9000 * MS), 1000 * MS);
        c.resume(T0 + 11_000 * MS);
        // Straight away the newest picture, and one that stands on its own.
        assert_eq!(c.tick(T0 + 11_100 * MS, || None), Some(Put { picture: 'b', at: 99_000, key: true }));
        assert_eq!(c.sound(T0 + 11_000 * MS, 960), Some(Fit::default()));
        assert_eq!(c.end(T0 + 12_000 * MS).0, 180_000);
    }

    #[test]
    fn sound_stays_in_step() {
        let mut c: Clock<char> = Clock::new(T0);
        // It starts late: silence first.
        assert_eq!(c.sound(T0 + 100 * MS, 960), Some(Fit { silence: 4800, skip: 0, nudge: 0 }));
        // A hole, then a bit that partly came already, then one that came whole already.
        assert_eq!(c.sound(T0 + 220 * MS, 960).unwrap().silence, 4800);
        assert_eq!(c.sound(T0 + 180 * MS, 4800), Some(Fit { silence: 0, skip: 2880, nudge: 0 }));
        assert_eq!(c.sound(T0 + 100 * MS, 960), None);
        // A clock that runs a little fast for hours never drifts away, and never jumps.
        let mut c: Clock<char> = Clock::new(T0);
        let (mut worst, mut had) = (0i64, 0i64);
        for i in 0..540_000i64 {
            let at = T0 + (i as i128 * 20_000_000 * 1_000_100 / 1_000_000) as i64;
            let f = c.sound(at, 960).unwrap();
            assert_eq!((f.silence, f.skip), (0, 0), "jumped at {i}");
            worst = worst.max((at - T0 - samples_ns(had as u64)).abs());
            had += 960 + f.nudge as i64;
        }
        assert!(worst < 6 * MS, "{worst}");
        assert_eq!(c.patched, 0);
    }

    #[test]
    fn silence_fills_in_when_no_sound_comes() {
        let mut c: Clock<char> = Clock::new(T0);
        assert_eq!(c.hush(T0 + 900 * MS), 0);
        let n = c.hush(T0 + 2000 * MS);
        assert_eq!(n, 72_000);
        assert_eq!(c.hush(T0 + 2100 * MS), 0);
        // Real sound again: it fits on without a hole.
        assert_eq!(c.sound(T0 + 2200 * MS, 960).unwrap().silence, 33_600);
        let (end, silence, whole) = c.end(T0 + 3000 * MS);
        assert_eq!((end, whole), (270_000, 144_000));
        assert_eq!(silence, 144_000 - 72_000 - 33_600 - 960);
    }

    #[test]
    fn sleep_is_left_out() {
        let mut c = Clock::new(T0);
        c.picture(T0, 'a');
        c.skip(T0 + 2 * SEC, T0 + 3600 * SEC);
        assert_eq!(c.elapsed(T0 + 3601 * SEC), 3 * SEC);
        assert!(c.tick(T0 + 3600 * SEC + MS, || None).unwrap().key);
    }
}
