//! Puts sound that was recorded elsewhere, on a phone say, together with a recording of Myna's: works out when
//! it was recorded, lines the two up, and mixes them.

pub const RATE: usize = 48_000;
/// Samples in one value of how loud it is.
const STEP: usize = 480;
/// Values a second.
const PER: f64 = (RATE / STEP) as f64;

// ---- how loud it is over time -------------------------------------------------------------------------------

/// How loud a sound is, a hundred times a second. All that is needed to draw it and to compare it.
#[derive(Clone, Debug, Default)]
pub struct Loud {
    pub v: Vec<f32>,
    sum: f32,
    n: usize,
    pub samples: u64,
}

impl Loud {
    /// Left and right by turns.
    pub fn push(&mut self, s: &[f32]) {
        let mut rest = s;
        self.samples += s.len() as u64 / 2;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(rest.len().min((STEP - self.n) * 2));
            self.sum += now.iter().map(|v| v * v).sum::<f32>();
            self.n += now.len() / 2;
            rest = later;
            if self.n >= STEP || now.is_empty() {
                self.v.push((self.sum / (STEP * 2) as f32).sqrt());
                (self.sum, self.n) = (0.0, 0);
            }
        }
    }
    pub fn seconds(&self) -> f64 {
        self.samples as f64 / RATE as f64
    }
    /// Whether there is anything in it but silence.
    pub fn any(&self) -> bool {
        self.v.iter().filter(|v| **v > 0.002).count() > 50
    }
    /// What to multiply a quiet recording by, so that voices come out as loud as they should. A loud one stays.
    pub fn gain(&self) -> f32 {
        let mut l: Vec<f32> = self.v.iter().copied().filter(|v| *v > 0.001).collect();
        if l.len() < 50 {
            return 1.0;
        }
        // As loud as the louder part of the speech, not as the loudest bang.
        let at = l.len() * 9 / 10;
        let (_, loud, _) = l.select_nth_unstable_by(at, |a, b| a.total_cmp(b));
        (0.14 / *loud).clamp(1.0, 8.0)
    }
    /// `n` bars from `from` to `to` seconds, each from 0 to 1, for drawing.
    pub fn bars(&self, n: usize, from: f64, to: f64) -> Vec<f32> {
        let per = (to - from) / n.max(1) as f64;
        (0..n)
            .map(|i| {
                let a = ((from + i as f64 * per) * PER).floor().max(0.0) as usize;
                let b = (((from + (i + 1) as f64 * per) * PER).ceil().max(0.0) as usize).min(self.v.len());
                let top = self.v.get(a..b.max(a)).unwrap_or(&[]).iter().fold(0f32, |m, v| m.max(*v));
                // From -54 dB to 0.
                if top > 0.0 { ((20.0 * (top as f64).log10() + 54.0) / 54.0).clamp(0.0, 1.0) as f32 } else { 0.0 }
            })
            .collect()
    }
}

// ---- when it was recorded -----------------------------------------------------------------------------------

/// A time on the clock on the wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wall {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Wall {
    fn new(p: &[u32]) -> Option<Wall> {
        let g = |i: usize| p.get(i).copied().unwrap_or(0);
        let w = Wall { year: g(0) as i32, month: g(1), day: g(2), hour: g(3), minute: g(4), second: g(5) };
        let year = if w.year < 100 { w.year + 2000 } else { w.year };
        ((2015..2100).contains(&year) && (1..=12).contains(&w.month) && (1..=31).contains(&w.day) && w.hour < 24 && w.minute < 60 && w.second < 60).then_some(Wall { year, ..w })
    }
}

/// The date and time in a file's name, the way recorders on phones write it: 20261230_143012, 261230-1430,
/// 2026-12-30 14.30.12, 2026-12-30 at 2.30.12 PM.
pub fn time_in(name: &str) -> Option<Wall> {
    // Every row of figures, and what stands before it.
    let mut runs: Vec<(String, String)> = vec![];
    let mut between = String::new();
    let mut end = String::new();
    for c in name.chars() {
        if c.is_ascii_digit() {
            match runs.last_mut().filter(|_| between.is_empty()) {
                Some((_, d)) => d.push(c),
                None => runs.push((std::mem::take(&mut between), c.into())),
            }
        } else {
            between.push(c);
            end = between.clone();
        }
    }
    let near = |s: &str| s.len() <= 6 && s.chars().all(|c| " _-.,T@at\u{202f}\u{a0}()".contains(c));
    let n = |s: &str| s.parse::<u32>().unwrap_or(9999);
    let cut = |s: &str, at: &[usize]| -> Vec<u32> {
        let mut from = 0;
        at.iter().map(|l| { let v = n(&s[from..from + l]); from += l; v }).collect()
    };
    for i in 0..runs.len() {
        let of = |k: usize| runs.get(i + k).filter(|r| k == 0 || near(&r.0)).map(|r| r.1.as_str());
        let Some(first) = of(0) else { continue };
        // The date, and how many rows it took.
        let (date, used): (Vec<u32>, usize) = match first.len() {
            14 => {
                if let Some(w) = Wall::new(&cut(first, &[4, 2, 2, 2, 2, 2])) {
                    return Some(w);
                }
                continue;
            }
            12 => {
                if let Some(w) = Wall::new(&cut(first, &[4, 2, 2, 2, 2])).or_else(|| Wall::new(&cut(first, &[2, 2, 2, 2, 2, 2]))) {
                    return Some(w);
                }
                continue;
            }
            8 => {
                let a = cut(first, &[4, 2, 2]);
                (if (2015..2100).contains(&a[0]) { a } else { let b = cut(first, &[2, 2, 4]); vec![b[2], b[1], b[0]] }, 1)
            }
            6 => (cut(first, &[2, 2, 2]), 1),
            4 if (2015..2100).contains(&n(first)) => match (of(1), of(2)) {
                (Some(m), Some(d)) if m.len() <= 2 && d.len() <= 2 => (vec![n(first), n(m), n(d)], 3),
                _ => continue,
            },
            1 | 2 => match (of(1), of(2)) {
                // Day first, or month first where only that makes sense.
                (Some(m), Some(y)) if m.len() <= 2 && y.len() == 4 && (2015..2100).contains(&n(y)) => (if n(m) > 12 { vec![n(y), n(first), n(m)] } else { vec![n(y), n(m), n(first)] }, 3),
                _ => continue,
            },
            _ => continue,
        };
        let Some(t) = of(used) else { continue };
        let (time, more): (Vec<u32>, usize) = match t.len() {
            6 => (cut(t, &[2, 2, 2]), 1),
            4 => (cut(t, &[2, 2]), 1),
            1 | 2 => match (of(used + 1), of(used + 2)) {
                (Some(m), Some(s)) if m.len() == 2 && s.len() == 2 => (vec![n(t), n(m), n(s)], 3),
                (Some(m), _) if m.len() == 2 => (vec![n(t), n(m)], 2),
                _ => continue,
            },
            _ => continue,
        };
        let mut all = date;
        all.extend(time);
        // AM or PM right after it.
        let tail = runs.get(i + used + more).map(|r| r.0.clone()).unwrap_or_else(|| end.clone());
        let tail = tail.trim_start_matches([' ', '_', '-', '\u{202f}', '\u{a0}']).to_ascii_lowercase();
        if tail.starts_with("pm") && all[3] < 12 {
            all[3] += 12;
        } else if tail.starts_with("am") && all[3] == 12 {
            all[3] = 0;
        }
        if let Some(w) = Wall::new(&all) {
            return Some(w);
        }
    }
    None
}

/// What is known of when a file was recorded, in seconds since 1970.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stamps {
    /// From its name.
    pub name: Option<f64>,
    /// The name is one that a messenger gave it when it was sent.
    pub sent: bool,
    /// Written inside it.
    pub inside: Option<f64>,
    /// When it was last changed.
    pub changed: Option<f64>,
}

/// How the two were lined up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// The same sounds are in both.
    Sound,
    Name,
    Clock,
    /// Not at all: it begins where the recording begins.
    Nothing,
}

/// Works out when a file `long` seconds long began, and how that is known. `rec`: when the recording it should
/// go with began, and how many seconds that lasts. `None` when no guess would put the two together.
pub fn began(rec: (f64, f64), long: f64, s: &Stamps) -> Option<(f64, By)> {
    // Phones write down the start or the end, and nothing tells which. Every reading is a guess with a weight,
    // and guesses that agree with each other gain.
    let mut all: Vec<(f64, f64, By)> = vec![];
    if let Some(n) = s.name {
        all.push((n, if s.sent { 0.5 } else { 3.0 }, By::Name));
        all.push((n - long, if s.sent { 0.8 } else { 1.2 }, By::Name));
    }
    if let Some(i) = s.inside {
        // Android writes it when the recording ends.
        all.push((i - long, 2.0, By::Clock));
        all.push((i, 1.8, By::Clock));
    }
    // A messenger's file was changed when it came in, which says no more than its name does.
    if let Some(c) = s.changed.filter(|c| !s.sent || s.name.is_none_or(|n| (c - n).abs() > 120.0)) {
        all.push((c - long, 1.6, By::Clock));
    }
    let over = |b: f64| (rec.0 + rec.1).min(b + long) - rec.0.max(b);
    let need = rec.1.min(long);
    all.iter()
        .filter(|g| over(g.0) > 0.0)
        .map(|g| {
            let others: f64 = all.iter().filter(|o| (o.0 - g.0).abs() < 4.0 && !std::ptr::eq(*o, g)).map(|o| o.1).sum();
            (g, g.1 + others + 1.5 * (over(g.0) / need.max(1.0)).min(1.0))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        // Of those that agree, the one that is worth the most by itself.
        .and_then(|(best, _)| all.iter().filter(|g| (g.0 - best.0).abs() < 4.0).max_by(|a, b| a.1.total_cmp(&b.1)))
        .map(|g| (g.0, g.2))
}

// ---- the same sounds in both --------------------------------------------------------------------------------

/// What changes in how loud it is: speech goes up and down in a way that is its own.
fn shape(v: &[f32], every: usize) -> Vec<f32> {
    let l: Vec<f32> = v.chunks(every).map(|c| ((c.iter().sum::<f32>() / c.len() as f32 + 0.003) as f64).ln() as f32).collect();
    // Against the second around it, so that one that is louder all along does not matter.
    let half = (PER / every as f64 / 2.0).max(2.0) as usize;
    let mut sums = vec![0f64];
    for x in &l {
        sums.push(sums.last().unwrap() + *x as f64);
    }
    (0..l.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(half), (i + half + 1).min(l.len()));
            (l[i] - ((sums[b] - sums[a]) / (b - a) as f64) as f32).clamp(-2.5, 2.5)
        })
        .collect()
}

/// How alike two are when `b` begins `lag` values into `a`, and how sure that is.
fn alike(a: &[f32], b: &[f32], lag: i64, squares: (&[f64], &[f64])) -> (f64, f64) {
    let from = lag.max(0) as usize;
    let to = (lag + b.len() as i64).min(a.len() as i64).max(0) as usize;
    if to <= from {
        return (0.0, 0.0);
    }
    let bf = (from as i64 - lag) as usize;
    let n = to - from;
    let mut dot = [0f32; 8];
    let (x, y) = (&a[from..to], &b[bf..bf + n]);
    for (p, q) in x.chunks_exact(8).zip(y.chunks_exact(8)) {
        for k in 0..8 {
            dot[k] += p[k] * q[k];
        }
    }
    let whole = n / 8 * 8;
    let rest: f32 = x[whole..].iter().zip(&y[whole..]).map(|(p, q)| p * q).sum();
    let power = (squares.0[to] - squares.0[from]) * (squares.1[bf + n] - squares.1[bf]);
    let r = (dot.iter().sum::<f32>() + rest) as f64 / power.sqrt().max(1e-9);
    (r, r * (n as f64).sqrt())
}
fn squares(v: &[f32]) -> Vec<f64> {
    let mut s = Vec::with_capacity(v.len() + 1);
    s.push(0.0);
    let mut t = 0.0;
    for x in v {
        t += (*x as f64).powi(2);
        s.push(t);
    }
    s
}

/// Where `b` begins in `a`, in seconds, when the same sounds are plainly in both. `near`: only within so many
/// seconds of a place.
pub fn same_sounds(a: &Loud, b: &Loud, near: Option<(f64, f64)>) -> Option<f64> {
    if !a.any() || !b.any() {
        return None;
    }
    // First in steps of a tenth of a second, or longer ones for very long recordings.
    let every = if a.v.len().max(b.v.len()) > 720_000 { 20 } else { 10 };
    let (x, y) = (shape(&a.v, every), shape(&b.v, every));
    let (sx, sy) = (squares(&x), squares(&y));
    let rate = PER / every as f64;
    // Ten seconds of both at least.
    let least = (10.0 * rate) as i64;
    let (mut from, mut to) = (least - y.len() as i64, x.len() as i64 - least);
    if let Some((at, by)) = near {
        from = from.max(((at - by) * rate) as i64);
        to = to.min(((at + by) * rate) as i64);
    }
    if to - from < 20 {
        return None;
    }
    let all: Vec<f64> = (from..=to).map(|l| alike(&x, &y, l, (&sx, &sy)).1).collect();
    let best = (0..all.len()).max_by(|p, q| all[*p].total_cmp(&all[*q]))?;
    // How it looks where nothing fits.
    let far: Vec<f64> = all.iter().enumerate().filter(|(i, _)| i.abs_diff(best) as f64 > rate).map(|x| *x.1).collect();
    let mean = far.iter().sum::<f64>() / far.len().max(1) as f64;
    let spread = (far.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / far.len().max(1) as f64).sqrt().max(0.3);
    let second = far.iter().copied().fold(f64::MIN, f64::max);
    let lag = from + best as i64;
    let r = alike(&x, &y, lag, (&sx, &sy)).0;
    let sure = (all[best] - mean) / spread;
    if sure < 7.0 || r < 0.12 || all[best] < second * 1.35 {
        return None;
    }
    // Then to the hundredth.
    let (x, y) = (shape(&a.v, 1), shape(&b.v, 1));
    let (sx, sy) = (squares(&x), squares(&y));
    let mid = lag * every as i64;
    let l = (mid - 25..=mid + 25).max_by(|p, q| alike(&x, &y, *p, (&sx, &sy)).1.total_cmp(&alike(&x, &y, *q, (&sx, &sy)).1))?;
    Some(l as f64 / PER)
}

/// Where `b` begins in the recording `a`, in seconds, and how that was found out. `guess`: from the clocks.
pub fn line_up(a: &Loud, b: &Loud, guess: Option<(f64, By)>) -> (f64, By) {
    // Clocks are off by seconds, so the sound has the last word near there, and any word at all without them.
    let near = guess.map(|g| (g.0, 45.0));
    if let Some(at) = same_sounds(a, b, near) {
        return (at, By::Sound);
    }
    guess.unwrap_or((0.0, By::Nothing))
}

// ---- mixing -------------------------------------------------------------------------------------------------

/// Bits of sound with their places, made into one without holes.
#[derive(Default)]
pub struct Steady {
    pub next: u64,
}
impl Steady {
    /// `at`: where the first of these belongs, in samples from the start.
    pub fn place(&mut self, at: u64, s: &[f32], out: &mut Vec<f32>) {
        let n = s.len() as u64 / 2;
        let off = at as i64 - self.next as i64;
        // Off by less than ten milliseconds is only how the times were rounded.
        if off > 480 {
            out.resize(out.len() + (off as usize).min(RATE * 3600) * 2, 0.0);
            self.next += (off as u64).min(RATE as u64 * 3600);
        } else if off < -480 {
            let skip = (-off) as u64;
            if skip >= n {
                return;
            }
            out.extend_from_slice(&s[skip as usize * 2..]);
            self.next += n - skip;
            return;
        }
        out.extend_from_slice(s);
        self.next += n;
    }
}

/// One sound that is read bit by bit.
pub trait Source {
    /// Adds the next bit, left and right by turns. False at the end.
    fn more(&mut self, into: &mut Vec<f32>) -> bool;
}

struct Tape<'a> {
    from: &'a mut dyn Source,
    have: Vec<f32>,
    over: bool,
}
impl Tape<'_> {
    /// The next `n` samples are added to `to` at `gain`, as far as there are any.
    fn add(&mut self, to: &mut [f32], gain: f32) {
        while !self.over && self.have.len() < to.len() {
            self.over = !self.from.more(&mut self.have);
        }
        let n = self.have.len().min(to.len());
        for (t, v) in to.iter_mut().zip(self.have.drain(..n)) {
            *t += v * gain;
        }
    }
    fn skip(&mut self, mut n: u64) {
        while n > 0 {
            if self.have.is_empty() {
                if self.over {
                    return;
                }
                self.over = !self.from.more(&mut self.have);
                continue;
            }
            let k = (self.have.len() as u64 / 2).min(n);
            self.have.drain(..k as usize * 2);
            n -= k;
        }
    }
}

/// Loud together, two voices may be more than there is room for. The top is rounded off, not cut.
pub fn soften(v: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let a = v.abs();
    if a <= KNEE { v } else { (KNEE + (1.0 - KNEE) * (((a - KNEE) / (1.0 - KNEE)) as f64).tanh() as f32).copysign(v) }
}

/// Mixes `b`, which begins `at` samples into `a`, for `long` samples in all. `out` gets it bit by bit, with how
/// much is done from 0 to 1, and says whether to go on.
pub fn mix(long: u64, at: i64, a: Option<&mut dyn Source>, b: (&mut dyn Source, f32), out: &mut dyn FnMut(&[f32], f64) -> bool) -> bool {
    const BIT: usize = 4800;
    let mut a = a.map(|from| Tape { from, have: vec![], over: false });
    let (mut b, gain) = (Tape { from: b.0, have: vec![], over: false }, b.1);
    if at < 0 {
        b.skip(at.unsigned_abs());
    }
    let mut buf = vec![0f32; BIT * 2];
    let mut now = 0u64;
    while now < long {
        let n = (long - now).min(BIT as u64) as usize;
        let bit = &mut buf[..n * 2];
        bit.fill(0.0);
        if let Some(a) = &mut a {
            a.add(bit, 1.0);
        }
        let wait = (at - now as i64).clamp(0, n as i64) as usize;
        b.add(&mut bit[wait * 2..], gain);
        for v in bit.iter_mut() {
            *v = soften(*v);
        }
        now += n as u64;
        if !out(bit, now as f64 / long as f64) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<Wall> {
        Some(Wall { year: y, month: mo, day: d, hour: h, minute: mi, second: s })
    }

    #[test]
    fn reads_the_time_in_names() {
        for n in [
            "Screen_Recording_20261230_143012_WhatsApp.mp4", "Call recording Alex_261230_143012.m4a", "Recording 2026-12-30 14-30-12.m4a", "2026_12_30_14_30_12.mp3",
            "Record_2026-12-30-14-30-12.mp4", "20261230143012.wav", "WhatsApp Audio 2026-12-30 at 14.30.12.mp4", "WhatsApp Audio 2026-12-30 at 2.30.12 PM (1).mpeg",
            "XRecorder_30122026_143012.mp4", "ScreenRecording_12-30-2026 14-30-12_1.mp4", "voice 30.12.2026 14.30.12.m4a", "+8801711000000-2026-12-30T14.30.12.amr",
        ] {
            assert_eq!(time_in(n), w(2026, 12, 30, 14, 30, 12), "{n}");
        }
        assert_eq!(time_in("Zoom Meeting 2026-12-30 at 14.02"), w(2026, 12, 30, 14, 2, 0));
        assert_eq!(time_in("Audio 2026-12-30 at 12.05.09 AM.m4a"), w(2026, 12, 30, 0, 5, 9));
        for n in ["AUD-20261230-WA0012.m4a", "PTT-20261230-WA0003.opus", "Recording 12.m4a", "Voice 0007.m4a", "", "2026.m4a", "20261399_996012.m4a", "Alex 01711000000.m4a"] {
            assert_eq!(time_in(n), None, "{n}");
        }
    }

    #[test]
    fn works_out_when_it_began() {
        let rec = (1_000_000.0, 1800.0);
        let g = |s: Stamps| began(rec, 600.0, &s).map(|x| (x.0 - rec.0, x.1));
        let none = Stamps::default();
        // The start in the name, and the end inside it and on the file.
        let all = Stamps { name: Some(rec.0 + 120.0), inside: Some(rec.0 + 721.0), changed: Some(rec.0 + 720.6), ..none };
        assert_eq!(g(all), Some((120.0, By::Name)));
        // Android's own time is the end, and the file agrees.
        assert_eq!(g(Stamps { inside: Some(rec.0 + 720.0), changed: Some(rec.0 + 721.0), ..none }), Some((120.0, By::Clock)));
        // A recorder that writes down the start.
        assert_eq!(g(Stamps { inside: Some(rec.0 + 120.0), changed: Some(rec.0 + 720.0), ..none }), Some((120.0, By::Clock)));
        // A name given when it was saved.
        let end = rec.0 + 720.0;
        assert_eq!(g(Stamps { name: Some(end), inside: Some(end), changed: Some(end + 1.0), ..none }).map(|x| x.0), Some(120.0));
        // Sent over a messenger hours later: only the time inside counts.
        assert_eq!(g(Stamps { name: Some(rec.0 + 9000.0), sent: true, inside: Some(rec.0 + 720.0), changed: Some(rec.0 + 9001.0) }), Some((120.0, By::Clock)));
        assert_eq!(g(Stamps { name: Some(rec.0 + 900.0), sent: true, inside: Some(rec.0 + 720.0), changed: Some(rec.0 + 901.0) }), Some((120.0, By::Clock)));
        // Another day.
        assert_eq!(g(Stamps { name: Some(rec.0 + 90_000.0), changed: Some(rec.0 + 90_600.0), ..none }), None);
        assert_eq!(g(none), None);
        // It may have begun before the recording did.
        assert_eq!(g(Stamps { name: Some(rec.0 - 50.0), ..none }), Some((-50.0, By::Name)));
    }

    /// Something like speech: words and pauses that never repeat.
    struct Talk(u64);
    impl Talk {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }
        /// How loud, a hundred times a second.
        fn say(&mut self, seconds: f64) -> Vec<f32> {
            let mut v = vec![];
            while (v.len() as f64) < seconds * 100.0 {
                let (word, rest, loud) = (8 + (self.next() * 50.0) as usize, 3 + (self.next().powi(3) * 150.0) as usize, 0.05 + self.next() * 0.15);
                for i in 0..word {
                    v.push(loud * (i as f32 / word as f32 * 3.1).sin().max(0.1) * (0.7 + 0.6 * self.next()));
                }
                v.extend((0..rest).map(|_| 0.0006));
            }
            v.truncate((seconds * 100.0) as usize);
            v
        }
    }
    fn loud(v: Vec<f32>) -> Loud {
        Loud { samples: v.len() as u64 * STEP as u64, v, ..Default::default() }
    }

    #[test]
    fn finds_the_same_sounds_in_both() {
        let mut t = Talk(0x9E37_79B9_7F4A_7C15);
        let said = t.say(900.0);
        // The phone hears it more quietly, in a noisy room, with somebody else talking now and then.
        let other = t.say(400.0);
        let phone: Vec<f32> = said[30_000..70_000].iter().zip(&other).map(|(a, b)| ((a * 0.3).powi(2) + (b * 0.12).powi(2)).sqrt() + 0.004 + 0.002 * t.next()).collect();
        let (a, b) = (loud(said), loud(phone));
        let at = same_sounds(&a, &b, None).expect("it is in there");
        assert!((at - 300.0).abs() < 0.03, "{at}");
        assert!((same_sounds(&a, &b, Some((290.0, 45.0))).unwrap() - 300.0).abs() < 0.03);
        assert_eq!(line_up(&a, &b, Some((296.0, By::Name))).1, By::Sound);
        // It began before the recording did.
        let early = Loud { v: a.v[2_000..60_000].to_vec(), ..loud(vec![0.0; 58_000]) };
        assert!((same_sounds(&early, &loud(a.v[..40_000].to_vec()), None).unwrap() + 20.0).abs() < 0.03);
        // Two that have nothing to do with each other are not forced together, whatever they are.
        for i in 0..30 {
            let mut t = Talk(77 + i * 1_000_003);
            let (x, y) = (loud(t.say(500.0)), loud(t.say(120.0 + i as f64 * 9.0)));
            assert_eq!(same_sounds(&x, &y, None), None, "{i}");
            assert_eq!(same_sounds(&x, &y, Some((40.0, 45.0))), None, "{i}");
            assert_eq!(line_up(&x, &y, Some((40.0, By::Clock))), (40.0, By::Clock));
        }
        // Silence in the recording, which is why there is a phone at all.
        assert_eq!(line_up(&loud(vec![0.0; 50_000]), &b, None), (0.0, By::Nothing));
    }

    #[test]
    fn hours_are_compared_in_a_moment() {
        let mut t = Talk(5);
        let said = t.say(3.0 * 3600.0);
        let part = loud(said[400_000..900_000].to_vec());
        let at = same_sounds(&loud(said), &part, None).unwrap();
        assert!((at - 4000.0).abs() < 0.03, "{at}");
    }

    #[test]
    fn loudness() {
        let mut l = Loud::default();
        let s: Vec<f32> = (0..48_000 * 3).flat_map(|i| { let v = if i < 48_000 { 0.0 } else { (i as f32 * 0.06).sin() * 0.02 }; [v, v] }).collect();
        for c in s.chunks(1234) {
            l.push(c);
        }
        assert_eq!((l.v.len(), l.seconds()), (300, 3.0));
        assert!(l.v[50] == 0.0 && (l.v[200] - 0.01414).abs() < 0.001, "{}", l.v[200]);
        assert_eq!(l.gain(), 8.0);
        assert!(l.any());
        let b = l.bars(3, 0.0, 3.0);
        assert!(b[0] == 0.0 && b[1] > 0.2 && b[2] > 0.2, "{b:?}");
        assert_eq!(l.bars(2, -4.0, -2.0), [0.0, 0.0]);
        assert_eq!(l.bars(2, 90.0, 92.0), [0.0, 0.0]);
        assert_eq!(loud(vec![0.3; 500]).gain(), 1.0);
    }

    struct Same(f32, usize, usize);
    impl Source for Same {
        fn more(&mut self, into: &mut Vec<f32>) -> bool {
            let n = self.1.min(self.2);
            into.extend((0..n * 2).map(|_| self.0));
            self.1 -= n;
            self.1 > 0
        }
    }

    #[test]
    fn mixes_in_the_right_place() {
        let run = |long: u64, at: i64, a: Option<Same>, b: Same| {
            let (mut a, mut b, mut all) = (a, b, vec![]);
            assert!(mix(long, at, a.as_mut().map(|a| a as &mut dyn Source), (&mut b, 1.0), &mut |s, _| {
                all.extend(s.iter().step_by(2).copied());
                true
            }));
            all
        };
        let v = run(20_000, 7_001, Some(Same(0.25, 15_000, 999)), Same(0.5, 6_000, 1_111));
        assert_eq!(v.len(), 20_000);
        assert_eq!((v[0], v[7_000], v[7_001], v[13_000], v[13_001], v[14_999], v[15_000]), (0.25, 0.25, 0.75, 0.75, 0.25, 0.25, 0.0));
        // It began earlier: its beginning is left out.
        let v = run(10_000, -5_000, None, Same(0.5, 6_000, 700));
        assert_eq!((v[0], v[999], v[1000]), (0.5, 0.5, 0.0));
        // All of it lies elsewhere.
        assert!(run(5_000, 9_000, None, Same(0.5, 100, 10)).iter().all(|v| *v == 0.0));
        assert!(run(5_000, -9_000, None, Same(0.5, 100, 10)).iter().all(|v| *v == 0.0));
        // Never beyond what there is room for, and what is not loud is left as it is.
        assert!(run(100, 0, Some(Same(0.9, 100, 10)), Same(0.9, 100, 10)).iter().all(|v| *v > 0.95 && *v <= 1.0));
        assert_eq!(soften(-0.5), -0.5);
        assert!(soften(-3.0) >= -1.0);
    }

    #[test]
    fn holes_become_silence() {
        let (mut s, mut out) = (Steady::default(), vec![]);
        s.place(0, &[0.5; 2000], &mut out);
        s.place(1002, &[0.5; 2000], &mut out);
        assert_eq!(out.len(), 4000);
        s.place(5000, &[0.25; 200], &mut out);
        assert_eq!((out.len(), out[3999], out[4000], out[9999], out[10_000]), (10_200, 0.5, 0.0, 0.0, 0.25));
        // What was there already is not said twice.
        s.place(2000, &[0.9; 2000], &mut out);
        s.place(2600, &[0.75; 6000], &mut out);
        assert_eq!((out.len(), out[10_200], s.next), (11_200, 0.75, 5600));
    }
}
