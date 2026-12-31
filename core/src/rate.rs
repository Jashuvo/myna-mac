//! Turns sound of any rate into 48,000 samples a second. A Mac's sound runs at whatever its speakers or
//! headphones like: 44,100 for some, 24,000 for a Bluetooth headset in a call.

pub const TO: f64 = 48_000.0;
/// Samples looked at on each side, when nothing has to be cut off at the top.
const SIDE: f64 = 16.0;
/// Steps between two samples for which the curve is worked out ahead.
const STEPS: usize = 256;

pub struct Rate {
    from: f64,
    /// Half the width of the curve, in samples of the source.
    side: usize,
    curve: Vec<f32>,
    /// Left and right by turns: what is still needed of the past, and what is new.
    past: Vec<f32>,
    /// Where the next sample lies in `past`, in samples of the source.
    at: f64,
}

impl Rate {
    pub fn new(from: f64) -> Rate {
        let from = if (8_000.0..=400_000.0).contains(&from) { from } else { TO };
        // Going down, whatever the lower rate can't hold has to go first.
        let cut = (TO / from).min(1.0) * 0.96;
        let side = (SIDE / cut).ceil() as usize;
        let n = side * STEPS;
        let curve = (0..=n + 1)
            .map(|i| {
                let x = i as f64 / STEPS as f64;
                let w = x / side as f64;
                if w >= 1.0 {
                    return 0.0;
                }
                let p = std::f64::consts::PI;
                let sinc = if x == 0.0 { 1.0 } else { (p * x * cut).sin() / (p * x * cut) };
                // Blackman's window.
                (cut * sinc * (0.42 + 0.5 * (p * w).cos() + 0.08 * (2.0 * p * w).cos())) as f32
            })
            .collect();
        // Silence before the first sample, so that the first one can be worked out as well.
        Rate { from, side, curve, past: vec![0.0; side * 2], at: side as f64 }
    }

    pub fn from(&self) -> f64 {
        self.from
    }
    pub fn as_it_is(&self) -> bool {
        (self.from - TO).abs() < 0.5
    }
    /// By how much what comes out is behind what went in, in nanoseconds.
    pub fn behind(&self) -> i64 {
        if self.as_it_is() { 0 } else { ((self.past.len() / 2) as f64 - self.at) as i64 * 1_000_000_000 / self.from as i64 }
    }

    /// Adds sound, left and right by turns, and puts what can be worked out from it into `out`.
    pub fn push(&mut self, s: &[f32], out: &mut Vec<f32>) {
        if self.as_it_is() {
            return out.extend_from_slice(s);
        }
        self.past.extend_from_slice(s);
        let step = self.from / TO;
        let have = self.past.len() / 2;
        while self.at + (self.side as f64) < have as f64 {
            let whole = self.at.floor();
            let (i, part) = (whole as usize, self.at - whole);
            let (mut l, mut r) = (0f32, 0f32);
            for k in 0..self.side * 2 {
                // From `side - 1` before to `side` after.
                let j = i + k + 1 - self.side;
                let far = ((j as f64 - i as f64) - part).abs() * STEPS as f64;
                let (a, b) = (far as usize, far.fract() as f32);
                let v = self.curve.get(a + 1).map_or(0.0, |n| self.curve[a] * (1.0 - b) + n * b);
                l += self.past[j * 2] * v;
                r += self.past[j * 2 + 1] * v;
            }
            out.push(l);
            out.push(r);
            self.at += step;
        }
        let done = (self.at.floor() as usize).saturating_sub(self.side);
        if done > 0 {
            self.past.drain(..done * 2);
            self.at -= done as f64;
        }
    }
}

/// The usual rate closest to what was measured.
pub fn usual(measured: f64) -> f64 {
    let all = [8_000.0, 11_025.0, 12_000.0, 16_000.0, 22_050.0, 24_000.0, 32_000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0f64];
    all.into_iter().min_by(|a, b| (a - measured).abs().total_cmp(&(b - measured).abs())).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(from: f64, hz: f64, bit: usize) -> Vec<f32> {
        let mut r = Rate::new(from);
        let s: Vec<f32> = (0..from as usize).flat_map(|i| { let v = (i as f64 * hz * std::f64::consts::TAU / from).sin() as f32 * 0.5; [v, -v] }).collect();
        let mut out = vec![];
        s.chunks(bit * 2).for_each(|c| r.push(c, &mut out));
        out
    }

    #[test]
    fn keeps_a_tone_as_it_was() {
        for from in [16_000.0, 24_000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
            let out = run(from, 440.0, 512);
            let n = out.len() / 2;
            assert!((n as i64 - 48_000).abs() < 80, "{from}: {n}");
            let mut worst = 0f64;
            for i in 1000..n - 1000 {
                let want = (i as f64 * 440.0 * std::f64::consts::TAU / TO).sin() * 0.5;
                worst = worst.max((out[i * 2] as f64 - want).abs()).max((out[i * 2 + 1] as f64 + want).abs());
            }
            assert!(worst < 0.002, "{from}: off by {worst}");
        }
    }

    #[test]
    fn what_does_not_fit_is_gone() {
        // 30,000 Hz in a sound of 96,000 a second would come back as a whistle at 18,000.
        let out = run(96_000.0, 30_000.0, 700);
        assert!(out[4000..].iter().take(80_000).all(|v| v.abs() < 0.002));
    }

    #[test]
    fn small_bits_and_large_ones_come_out_the_same() {
        let (a, b) = (run(44_100.0, 1000.0, 7), run(44_100.0, 1000.0, 4096));
        assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-5));
        assert!((a.len() as i64 - b.len() as i64).abs() < 8);
    }

    #[test]
    fn usual_rates() {
        assert_eq!((usual(47_300.0), usual(24_400.0), usual(44_500.0)), (48_000.0, 24_000.0, 44_100.0));
    }
}
