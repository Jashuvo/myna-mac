//! What the person hears of an app whose own sound is held back while it is recorded: the same sound, made
//! quieter, passed on from the thread that brings it to the thread that plays it. Neither ever waits.
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};

/// Samples kept, each left and right: a third of a second at the usual rate.
const ROOM: usize = 1 << 14;
/// How many wait before it starts to play, so that a late bit is not missed. Each time one is missed all the
/// same, a few more wait, up to the second number.
const AHEAD: usize = 1_024;
const MOST: usize = 3_072;
/// More than this and it lags behind the picture, so some is left out.
const TOO_MANY: usize = 4_096;
/// Over how many samples one place goes over into another.
const FADE: usize = 256;

struct Play {
    going: bool,
    ahead: usize,
    gain: f32,
    /// What came out last. It dies away when nothing follows, rather than break off with a click.
    last: [f32; 2],
}

/// One thread puts in, one takes out.
pub struct Hear {
    data: Box<[UnsafeCell<[f32; 2]>]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    gain: AtomicU32,
    /// The largest bit that came at once lately.
    bit: AtomicUsize,
    play: UnsafeCell<Play>,
}
unsafe impl Send for Hear {}
unsafe impl Sync for Hear {}

impl Default for Hear {
    fn default() -> Hear {
        Hear { data: (0..ROOM).map(|_| UnsafeCell::new([0.0; 2])).collect(), head: AtomicUsize::new(0), tail: AtomicUsize::new(0), gain: AtomicU32::new(0), bit: AtomicUsize::new(0), play: UnsafeCell::new(Play { going: false, ahead: AHEAD, gain: 0.0, last: [0.0; 2] }) }
    }
}

/// How much of the sound is left when a slider stands at `level`, from 0 to 1. Ears count in steps of the same
/// ratio, so half way must be far less than half.
pub fn gain(level: f32) -> f32 {
    let l = if level.is_finite() { level.clamp(0.0, 1.0) } else { 1.0 };
    l * l
}

impl Hear {
    pub fn set(&self, gain: f32) {
        self.gain.store(gain.to_bits(), Relaxed);
    }

    /// No waiting, no memory. What there is no room for is left out.
    pub fn put(&self, n: usize, sample: impl Fn(usize) -> (f32, f32)) {
        let (head, tail) = (self.head.load(Relaxed), self.tail.load(Acquire));
        // Forgotten little by little, so that one hiccup doesn't count for ever.
        let bit = self.bit.load(Relaxed);
        self.bit.store(n.max(bit - bit / 64), Relaxed);
        let n = n.min(ROOM - head.wrapping_sub(tail).min(ROOM));
        for i in 0..n {
            let (l, r) = sample(i);
            // Free for this thread until `head` moves on.
            unsafe { *self.data[head.wrapping_add(i) & (ROOM - 1)].get() = [l, r] };
        }
        self.head.store(head.wrapping_add(n), Release);
    }

    /// Fills `out`, left and right by turns, with what is there, and with silence for the rest.
    pub fn take(&self, out: &mut [f32]) {
        let want = out.len() / 2;
        let (head, mut tail) = (self.head.load(Acquire), self.tail.load(Relaxed));
        // Only the thread that plays ever touches this.
        let p = unsafe { &mut *self.play.get() };
        let at = |i: usize| unsafe { *self.data[i & (ROOM - 1)].get() };
        let have = head.wrapping_sub(tail);
        let to = f32::from_bits(self.gain.load(Relaxed));
        let mut begins = false;
        if !p.going && have >= want.max(p.ahead) {
            (p.going, p.gain, begins) = (true, to, true);
        }
        let mut jump = 0;
        if p.going && have > TOO_MANY.max(want + p.ahead + 2 * self.bit.load(Relaxed)) {
            jump = have - p.ahead.max(want) - FADE;
        }
        let n = if p.going { want.min(have) } else { 0 };
        let step = (to - p.gain) / want.max(1) as f32;
        for (i, o) in out.chunks_exact_mut(2).enumerate() {
            if i >= n {
                p.last = p.last.map(|v| if v.abs() < 1e-5 { 0.0 } else { v * 0.985 });
                o.copy_from_slice(&p.last);
                continue;
            }
            let mut s = at(tail.wrapping_add(i));
            if jump > 0 {
                let new = at(tail.wrapping_add(i + jump));
                let k = (i as f32 / FADE.min(n) as f32).min(1.0);
                s = [s[0] + (new[0] - s[0]) * k, s[1] + (new[1] - s[1]) * k];
            }
            p.gain += step;
            let mut g = p.gain;
            if begins {
                g *= (i as f32 / FADE as f32).min(1.0);
            }
            p.last = [s[0] * g, s[1] * g];
            o.copy_from_slice(&p.last);
        }
        p.gain = to;
        if p.going && n < want {
            (p.going, p.ahead) = (false, (p.ahead + 512).min(MOST));
        }
        tail = tail.wrapping_add(n + jump);
        self.tail.store(tail, Release);
    }

    /// How many samples wait.
    pub fn waiting(&self) -> usize {
        self.head.load(Acquire).wrapping_sub(self.tail.load(Acquire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn wave(i: usize) -> (f32, f32) {
        let v = (i as f32 * 0.03).sin() * 0.5;
        (v, -v)
    }
    /// The largest step from one sample to the next.
    fn step(v: &[f32]) -> f32 {
        v.chunks(2).zip(v.chunks(2).skip(1)).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn quieter_and_otherwise_the_same() {
        let (h, mut at, mut all) = (Hear::default(), 0, vec![]);
        h.set(gain(0.5));
        for _ in 0..200 {
            h.put(512, |i| wave(at + i));
            at += 512;
            let mut o = vec![9.0; 1024];
            h.take(&mut o);
            all.extend(o);
        }
        let first = all.chunks(2).position(|c| c[0] != 0.0).unwrap();
        // Behind its start, it is the wave itself at a quarter.
        let from = first - 1;
        for i in 1000..90_000 {
            let w = wave(i);
            assert!((all[(from + i) * 2] - w.0 * 0.25).abs() < 1e-4 && (all[(from + i) * 2 + 1] - w.1 * 0.25).abs() < 1e-4, "{i}");
        }
        assert!(first <= 1024 + 1 && step(&all) < 0.006, "{first} {}", step(&all));
        assert_eq!((gain(0.0), gain(1.0), gain(f32::NAN), gain(7.0)), (0.0, 1.0, 1.0, 1.0));
    }

    #[test]
    fn no_clicks_when_it_runs_dry_or_over_or_is_turned() {
        let (h, mut at, mut all) = (Hear::default(), 0, vec![]);
        h.set(1.0);
        for k in 0..600usize {
            // Dry for a while, then far too much at once, then a little faster than it is played.
            let n = match k {
                100..=110 => 0,
                200 => 7_000,
                300..=500 => 520,
                _ => 512,
            };
            h.put(n, |i| wave(at + i));
            at += n;
            if k % 50 == 25 {
                h.set(if k % 100 == 25 { 0.1 } else { 1.0 });
            }
            let mut o = vec![9.0; 1024];
            h.take(&mut o);
            all.extend(o);
        }
        assert!(all.iter().all(|v| v.abs() <= 0.5), "never louder than it came");
        assert!(step(&all) < 0.03, "{}", step(&all));
        assert!(h.waiting() <= TOO_MANY + 1024, "never far behind: {}", h.waiting());
        assert!(all.chunks(2).filter(|c| c[0] == 0.0 && c[1] == 0.0).count() < 13 * 512, "it goes on after a gap");
    }

    #[test]
    fn two_threads() {
        let h = Arc::new(Hear::default());
        h.set(1.0);
        let w = h.clone();
        let t = std::thread::spawn(move || {
            for k in 0..3_000usize {
                w.put(480, |i| ((k * 480 + i) as f32, 1.0));
                if k % 8 == 0 {
                    std::thread::yield_now();
                }
            }
        });
        let mut o = vec![0.0; 1024];
        let mut last = 0.0;
        while !t.is_finished() {
            h.take(&mut o);
            // Time never runs backwards.
            for c in o.chunks(2).filter(|c| c[1] >= 1.0) {
                assert!(c[0] >= last);
                last = c[0];
            }
        }
        t.join().unwrap();
    }
}
