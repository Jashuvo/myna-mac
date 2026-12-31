//! The sound of the last quarter of a minute as a row of bars, newest at the right, so one glance tells that
//! the app is being heard. Drawn four times a second, and only while the panel is open.
use crate::kit::{mtm, size};
use crate::recorder::BARS;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;

const BAR: f64 = 3.0;

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaWave"]
    #[ivars = RefCell<(Vec<u8>, bool)>]
    pub struct Wave;

    unsafe impl NSObjectProtocol for Wave {}

    impl Wave {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _r: NSRect) {
            let v = self.ivars().borrow();
            let b = self.bounds();
            let step = (b.size.width - BAR) / (BARS - 1) as f64;
            let ink = if v.1 { NSColor::systemRedColor() } else { NSColor::secondaryLabelColor() };
            let missing = BARS - v.0.len().min(BARS);
            for i in 0..BARS {
                let level = i.checked_sub(missing).map_or(0, |i| v.0[i]) as f64 / 100.0;
                if level > 0.02 {
                    // The older, the fainter.
                    ink.colorWithAlphaComponent(0.35 + 0.65 * (i + 1) as f64 / BARS as f64).setFill();
                } else {
                    NSColor::tertiaryLabelColor().setFill();
                }
                let h = (level * b.size.height).max(BAR);
                let at = NSRect::new(NSPoint::new(i as f64 * step, (b.size.height - h) / 2.0), size(BAR, h));
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(at, BAR / 2.0, BAR / 2.0).fill();
            }
        }
    }
);

impl Wave {
    pub fn make() -> Retained<Wave> {
        let v = Wave::alloc(mtm()).set_ivars(RefCell::new((vec![], true)));
        let v: Retained<Wave> = unsafe { msg_send![super(v), initWithFrame: crate::kit::area(200.0, 28.0)] };
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
        v
    }
    pub fn show(&self, bars: Vec<u8>, on: bool) {
        let new = (bars, on);
        if *self.ivars().borrow() != new {
            *self.ivars().borrow_mut() = new;
            self.setNeedsDisplay(true);
        }
    }
}
