//! How large the picture is, how many bits it gets, and how long the disk will last.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Small,
    Good,
    Best,
}

/// The size of the recording, in pixels, for a window of this size on a screen of this size. It stays the same
/// to the end, whatever the window does. A meeting's window often starts small and grows, so there the
/// recording is as large as the screen allows from the start.
pub fn canvas(win: (f64, f64), screen: (f64, f64), grows: bool) -> (u32, u32) {
    let (w, h) = (win.0.max(16.0), win.1.max(16.0));
    let (sw, sh) = (screen.0.max(640.0), screen.1.max(480.0));
    // Encoders take 4096 across at most, and more than that helps nobody.
    let most = (sw / w).min(sh / h).min(4096.0 / w).min(2304.0 / h);
    let k = if grows { most.clamp(0.1, 3.0) } else { most.min(1.0) };
    let even = |v: f64| (((v * k) / 2.0).round() as u32 * 2).max(128);
    (even(w), even(h))
}

/// Where a window of this size goes in the recording: as large as fits, in the middle.
pub fn fit(win: (f64, f64), canvas: (u32, u32)) -> (f64, f64, f64, f64) {
    let (cw, ch) = (canvas.0 as f64, canvas.1 as f64);
    let k = (cw / win.0.max(1.0)).min(ch / win.1.max(1.0));
    let (w, h) = ((win.0 * k).round().min(cw), (win.1 * k).round().min(ch));
    // Within a hair of filling it: fill it, rather than leave a thin black line.
    if cw - w <= (cw * 0.012).max(4.0) && ch - h <= (ch * 0.012).max(4.0) {
        return (0.0, 0.0, cw, ch);
    }
    (((cw - w) / 2.0).round(), ((ch - h) / 2.0).round(), w, h)
}

/// Bits a second for the picture, on average, when a lot happens in it. A still one takes far less.
pub fn bits(canvas: (u32, u32), fps: u32, q: Quality, hevc: bool) -> u32 {
    let share = (canvas.0 as f64 * canvas.1 as f64) / (1920.0 * 1080.0);
    let base = match q {
        Quality::Small => 2_000_000.0,
        Quality::Good => 6_000_000.0,
        Quality::Best => 14_000_000.0,
    };
    let b = base * share.powf(0.8) * (fps as f64 / 30.0).powf(0.6) * if hevc { 0.6 } else { 1.0 };
    (b as u32).clamp(250_000, 40_000_000)
}

pub const SOUND_BITS: u32 = 128_000;
/// Recording stops by itself with this much left, so the file can always be finished and the Mac goes on.
pub const RESERVE: u64 = 700 << 20;
/// No recording starts with less than this.
pub const NEEDED: u64 = 1500 << 20;

/// Seconds that still fit, going by how large the recording is so far.
pub fn seconds_left(free: u64, written: u64, seconds: f64, expected_bits: u32) -> f64 {
    let expected = (expected_bits + SOUND_BITS) as f64 / 8.0;
    // The first minutes say little yet.
    let trust = (seconds / 120.0).min(1.0);
    let so_far = if seconds > 1.0 { written as f64 / seconds } else { expected };
    let a_second = (so_far * trust + expected * (1.0 - trust)).max(10_000.0);
    free.saturating_sub(RESERVE) as f64 / a_second
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let screen = (1920.0, 1080.0);
        assert_eq!(canvas((1200.0, 750.0), screen, true), (1728, 1080));
        assert_eq!(canvas((1200.0, 751.0), screen, false), (1200, 752));
        assert_eq!(canvas((1920.0, 1055.0), screen, true), (1920, 1056));
        assert_eq!(canvas((240.0, 180.0), screen, true), (720, 540));
        assert_eq!(canvas((5120.0, 2880.0), (5120.0, 2880.0), false), (4096, 2304));
        for w in (100..2000).step_by(37) {
            for h in (130..1200).step_by(41).filter(|h| w < h * 3 && *h < w * 3) {
                let c = canvas((w as f64, h as f64), screen, w % 2 == 0);
                assert!(c.0 % 2 == 0 && c.1 % 2 == 0 && c.0 <= 4096 && c.1 <= 2304);
                let (x, y, a, b) = fit((w as f64, h as f64), c);
                assert!((x, y) == (0.0, 0.0) && (a, b) == (c.0 as f64, c.1 as f64), "{w}x{h} {c:?} {x} {y} {a} {b}");
            }
        }
    }

    #[test]
    fn another_shape_gets_bars() {
        assert_eq!(fit((1920.0, 1055.0), (1728, 1080)), (0.0, 65.0, 1728.0, 950.0));
        assert_eq!(fit((300.0, 900.0), (1728, 1080)), (684.0, 0.0, 360.0, 1080.0));
    }

    #[test]
    fn an_hour_of_meeting() {
        let b = bits((1920, 1080), 30, Quality::Good, false);
        assert_eq!(b, 6_000_000);
        assert!(bits((1920, 1080), 30, Quality::Good, true) < 4_000_000);
        // 46 GB free, nothing written yet.
        let left = seconds_left(46 << 30, 0, 0.0, b) / 3600.0;
        assert!((15.0..19.0).contains(&left), "{left}");
        // A meeting of mostly slides turns out smaller.
        assert!(seconds_left(46 << 30, 60 << 20, 600.0, b) / 3600.0 > 100.0);
        assert_eq!(seconds_left(RESERVE - 1, 1, 9.0, b), 0.0);
    }
}
