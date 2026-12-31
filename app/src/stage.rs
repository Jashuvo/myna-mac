//! The test window: a program of its own, started by the check, that behaves like any other app. It shows
//! something that moves, plays a tone too soft to notice, and does as it is told: be covered, minimized, hidden.
use crate::kit::{area, mtm, s, size};
use crate::util::{guard, on_main};
use objc2::rc::Retained;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::io::{BufRead, Write};

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaStage"]
    #[ivars = Cell<u32>]
    struct Stage;

    unsafe impl NSObjectProtocol for Stage {}

    impl Stage {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _r: NSRect) {
            let n = self.ivars().get();
            self.ivars().set(n + 1);
            let b = self.bounds();
            NSColor::windowBackgroundColor().setFill();
            NSBezierPath::fillRect(b);
            NSColor::systemRedColor().setFill();
            let w = b.size.width - 80.0;
            NSBezierPath::fillRect(NSRect::new(NSPoint::new((n * 7) as f64 % w, 60.0), size(80.0, 80.0)));
            // A bar for each bit of the count, so every picture differs from the one before in many places.
            NSColor::labelColor().setFill();
            for i in 0..12 {
                if n >> i & 1 == 1 {
                    NSBezierPath::fillRect(NSRect::new(NSPoint::new(20.0 + i as f64 * 40.0, 200.0), size(30.0, 90.0)));
                }
            }
        }
    }
);

thread_local! {
    static VIEW: RefCell<Option<Retained<Stage>>> = const { RefCell::new(None) };
    static COVER: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
    static KEEP: RefCell<Vec<Retained<NSObject>>> = const { RefCell::new(vec![]) };
}

pub const TITLE: &str = "Myna Test Window";
pub const SIZE: (f64, f64) = (720.0, 450.0);

/// Two seconds of a very soft tone, as a WAV file.
fn tone() -> Vec<u8> {
    let n = 96_000u32;
    let mut b = b"RIFF".to_vec();
    b.extend((36 + n * 2).to_le_bytes());
    b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    b.extend(48_000u32.to_le_bytes());
    b.extend(96_000u32.to_le_bytes());
    b.extend(b"\x02\0\x10\0data");
    b.extend((n * 2).to_le_bytes());
    for i in 0..n {
        let v = (i as f64 * 330.0 * std::f64::consts::TAU / 48_000.0).sin() * 0.004;
        b.extend(((v * 32_767.0) as i16).to_le_bytes());
    }
    b
}

fn window(title: &str, at: (f64, f64), z: (f64, f64)) -> Retained<NSWindow> {
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    let w = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm()), NSRect::new(NSPoint::new(at.0, at.1), size(z.0, z.1)), style, NSBackingStoreType::Buffered, false) };
    unsafe { w.setReleasedWhenClosed(false) };
    w.setTitle(&s(title));
    w
}

fn main_window() -> Option<Retained<NSWindow>> {
    VIEW.with(|v| v.borrow().as_ref().and_then(|v| v.window()))
}

fn obey(line: &str) {
    let Some(w) = main_window() else { return };
    let app = NSApplication::sharedApplication(mtm());
    match line {
        "cover" => {
            let f = w.frame();
            let c = window("Myna Cover", (f.origin.x - 60.0, f.origin.y - 60.0), (f.size.width + 120.0, f.size.height + 100.0));
            c.orderFrontRegardless();
            COVER.with(|x| *x.borrow_mut() = Some(c));
        }
        "uncover" => {
            if let Some(c) = COVER.with(|x| x.borrow_mut().take()) {
                c.orderOut(None);
            }
        }
        "minimize" => w.miniaturize(None),
        "hide" => app.hide(None),
        "larger" => w.setContentSize(size(SIZE.0 + 200.0, SIZE.1 + 40.0)),
        "tell" => {
            let seen = w.occlusionState().contains(NSWindowOcclusionState::Visible);
            let n = VIEW.with(|v| v.borrow().as_ref().map_or(0, |v| v.ivars().get()));
            println!("seen={} drawn={n} minimized={} hidden={}", seen as u8, w.isMiniaturized() as u8, app.isHidden() as u8);
            let _ = std::io::stdout().flush();
        }
        "quit" => std::process::exit(0),
        _ => {}
    }
}

pub fn run() {
    let m = mtm();
    let app = NSApplication::sharedApplication(m);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let screen = NSScreen::mainScreen(m).map_or(area(1440.0, 900.0), |s| s.visibleFrame());
    let w = window(TITLE, (screen.origin.x + (screen.size.width - SIZE.0) / 2.0, screen.origin.y + (screen.size.height - SIZE.1) / 2.0), SIZE);
    let v = Stage::alloc(m).set_ivars(Cell::new(0));
    let v: Retained<Stage> = unsafe { msg_send![super(v), initWithFrame: area(SIZE.0, SIZE.1)] };
    w.setContentView(Some(&v));
    w.orderFrontRegardless();
    VIEW.with(|c| *c.borrow_mut() = Some(v));
    if let Some(t) = NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(&tone())) {
        t.setLoops(true);
        t.play();
        KEEP.with(|k| k.borrow_mut().push(Retained::into_super(t)));
    }
    let b = block2::RcBlock::new(|_t: std::ptr::NonNull<NSTimer>| {
        VIEW.with(|v| {
            if let Some(v) = &*v.borrow() {
                v.setNeedsDisplay(true);
            }
        });
    });
    let t = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / 30.0, true, &b) };
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes) };
    std::thread::spawn(|| {
        for l in std::io::stdin().lock().lines() {
            let Ok(l) = l else { break };
            on_main(move || {
                guard("the test window", || obey(&l));
            });
        }
        // The check is gone, and so is the reason to be here.
        std::process::exit(0);
    });
    println!("ready");
    let _ = std::io::stdout().flush();
    app.run();
}
