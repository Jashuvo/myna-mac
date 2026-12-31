//! Hands sound from the sound system's own thread, which must never wait, to one of ours.
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};

/// Numbers kept, left and right by turns: well over two seconds at the usual rate.
pub const ROOM: usize = 1 << 18;
/// Bits whose times are kept.
const BITS: usize = 1 << 10;

/// One thread writes, one reads.
pub struct Ring {
    data: Box<[UnsafeCell<f32>]>,
    bits: Box<[UnsafeCell<(u64, u32)>]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    bit_head: AtomicUsize,
    bit_tail: AtomicUsize,
    /// Samples there was no room for.
    pub lost: AtomicU64,
}
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

impl Default for Ring {
    fn default() -> Ring {
        let n = || AtomicUsize::new(0);
        Ring { data: (0..ROOM).map(|_| UnsafeCell::new(0.0)).collect(), bits: (0..BITS).map(|_| UnsafeCell::new((0, 0))).collect(), head: n(), tail: n(), bit_head: n(), bit_tail: n(), lost: AtomicU64::new(0) }
    }
}

impl Ring {
    /// No waiting, no memory, no words. Only ever from one thread at a time.
    pub fn write(&self, at: u64, frames: usize, sample: impl Fn(usize) -> (f32, f32)) {
        let (head, tail) = (self.head.load(Relaxed), self.tail.load(Acquire));
        let (bh, bt) = (self.bit_head.load(Relaxed), self.bit_tail.load(Acquire));
        if frames == 0 || frames > ROOM / 2 || head.wrapping_sub(tail) + frames * 2 > ROOM || bh.wrapping_sub(bt) >= BITS {
            self.lost.fetch_add(frames as u64, Relaxed);
            return;
        }
        for i in 0..frames {
            let (l, r) = sample(i);
            // Free for the writer until `head` moves on.
            unsafe {
                *self.data[(head.wrapping_add(i * 2)) & (ROOM - 1)].get() = l;
                *self.data[(head.wrapping_add(i * 2 + 1)) & (ROOM - 1)].get() = r;
            }
        }
        unsafe { *self.bits[bh & (BITS - 1)].get() = (at, frames as u32) };
        self.head.store(head.wrapping_add(frames * 2), Release);
        self.bit_head.store(bh.wrapping_add(1), Release);
    }

    /// The next stretch without a gap: when it began, and how many samples of it were added to `into`. `on` says
    /// whether a bit goes on from a stretch: when that began, its samples so far, when the bit begins.
    pub fn read(&self, into: &mut Vec<f32>, on: impl Fn(u64, u32, u64) -> bool) -> Option<(u64, u32)> {
        let (bh, mut bt) = (self.bit_head.load(Acquire), self.bit_tail.load(Relaxed));
        let (mut first, mut total) = (None, 0u32);
        while bt != bh {
            let (at, n) = unsafe { *self.bits[bt & (BITS - 1)].get() };
            match first {
                None => first = Some(at),
                Some(f) if !on(f, total, at) => break,
                _ => {}
            }
            let tail = self.tail.load(Relaxed);
            into.extend((0..n as usize * 2).map(|i| unsafe { *self.data[tail.wrapping_add(i) & (ROOM - 1)].get() }));
            self.tail.store(tail.wrapping_add(n as usize * 2), Release);
            bt = bt.wrapping_add(1);
            self.bit_tail.store(bt, Release);
            total += n;
        }
        first.map(|f| (f, total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn nothing_is_lost_or_mixed_up_between_two_threads() {
        let r = Arc::new(Ring::default());
        let w = r.clone();
        const N: u64 = 4_000;
        let t = std::thread::spawn(move || {
            let mut at = 0u64;
            for k in 0..N {
                let n = 100 + (k as usize * 37) % 900;
                let before = w.lost.load(Relaxed);
                loop {
                    w.write(at, n, |i| { let v = ((at + i as u64) % 1_000_003) as f32; (v, -v) });
                    if w.lost.load(Relaxed) == before { break; }
                    w.lost.store(before, Relaxed);
                    std::thread::yield_now();
                }
                at += n as u64;
            }
            at
        });
        let (mut seen, mut buf) = (0u64, vec![]);
        loop {
            let over = t.is_finished();
            buf.clear();
            match r.read(&mut buf, |f, n, at| n < 5_000 && f + n as u64 == at) {
                Some((at, n)) => {
                    assert_eq!((at, buf.len()), (seen, n as usize * 2));
                    assert!(buf.chunks(2).enumerate().all(|(i, c)| c[0] == ((seen + i as u64) % 1_000_003) as f32 && c[1] == -c[0]));
                    seen += n as u64;
                }
                None if over => break,
                None => std::thread::yield_now(),
            }
        }
        assert_eq!(seen, t.join().unwrap());
    }

    #[test]
    fn a_gap_ends_the_stretch_and_a_full_ring_says_so() {
        let r = Ring::default();
        r.write(0, 10, |_| (0.1, 0.2));
        r.write(10, 10, |_| (0.3, 0.4));
        r.write(50, 5, |_| (0.5, 0.6));
        let (mut b, on) = (vec![], |f: u64, n: u32, at: u64| f + n as u64 == at);
        assert_eq!(r.read(&mut b, on), Some((0, 20)));
        assert_eq!((b[0], b[21]), (0.1, 0.4));
        b.clear();
        assert_eq!((r.read(&mut b, on), r.read(&mut b, on)), (Some((50, 5)), None));
        for _ in 0..300 {
            r.write(0, 512, |_| (0.0, 0.0));
        }
        assert!(r.lost.load(Relaxed) > 0);
    }
}
