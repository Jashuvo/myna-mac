//! Grouped rows with system switches, pop-ups and buttons, the way settings look on a Mac now.
use crate::kit::*;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;

pub const WIDE: f64 = 540.0;

/// A column of groups. Everything in it is as wide as the form.
pub struct Form {
    pub view: Retained<NSStackView>,
}

impl Form {
    pub fn new() -> Form {
        let view = stack(true, 20.0, &[]);
        wide(&view, WIDE);
        Form { view }
    }
    fn add(&self, v: &NSView, gap: f64) {
        self.view.addArrangedSubview(v);
        v.widthAnchor().constraintEqualToAnchor(&self.view.widthAnchor()).setActive(true);
        self.view.setCustomSpacing_afterView(gap, v);
    }
    /// A heading, a rounded box with the rows, and small print under it.
    pub fn group(&self, head: &str, rows: &[&NSView], foot: &str) {
        if !head.is_empty() {
            let h = plain(mtm());
            let l = label(head, Style::Headline, Ink::First);
            pin(&l, &h, 0.0, 10.0, 0.0, 10.0);
            self.add(&h, 8.0);
        }
        let (b, _) = filled(10.0);
        let inner = stack(true, 0.0, &[]);
        for (i, r) in rows.iter().enumerate() {
            if i > 0 {
                let line = plain(mtm());
                let r = rule(false);
                pin(&r, &line, 0.0, 12.0, 0.0, 12.0);
                inner.addArrangedSubview(&line);
                line.widthAnchor().constraintEqualToAnchor(&inner.widthAnchor()).setActive(true);
            }
            inner.addArrangedSubview(r);
            r.widthAnchor().constraintEqualToAnchor(&inner.widthAnchor()).setActive(true);
        }
        pin(&inner, &b, 0.0, 0.0, 0.0, 0.0);
        self.add(&b, if foot.is_empty() { 20.0 } else { 8.0 });
        if !foot.is_empty() {
            let h = plain(mtm());
            let l = prose(foot, Style::Small, Ink::Second, WIDE - 20.0);
            pin(&l, &h, 0.0, 10.0, 0.0, 10.0);
            self.add(&h, 20.0);
        }
    }
    pub fn clear(&self) {
        for v in self.view.arrangedSubviews().iter() {
            self.view.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
    }
}

/// Words on the left, with a smaller line under them when there is more to say, and a control on the right.
pub fn row(name: &str, more: &str, control: Option<&NSView>) -> Retained<NSView> {
    row_with(&label(name, Style::Body, Ink::First), more, control)
}

pub fn row_with(name: &NSTextField, more: &str, control: Option<&NSView>) -> Retained<NSView> {
    let v = plain(mtm());
    let room = WIDE - 24.0 - control.map_or(0.0, |c| c.fittingSize().width + 16.0);
    // The name keeps its full width also when the line under it is shorter. Only a missing place cuts it.
    name.setContentCompressionResistancePriority_forOrientation(740.0, NSLayoutConstraintOrientation::Horizontal);
    let words = stack(true, 2.0, &[name]);
    if !more.is_empty() {
        words.addArrangedSubview(&prose(more, Style::Small, Ink::Second, room));
    }
    left(&words, &v, 12.0);
    middle(&words, &v);
    words.topAnchor().constraintGreaterThanOrEqualToAnchor_constant(&v.topAnchor(), 9.0).setActive(true);
    words.bottomAnchor().constraintLessThanOrEqualToAnchor_constant(&v.bottomAnchor(), -9.0).setActive(true);
    v.heightAnchor().constraintGreaterThanOrEqualToConstant(40.0).setActive(true);
    // As low as its content allows, so rows don't stretch.
    let low = v.heightAnchor().constraintEqualToConstant(40.0);
    low.setPriority(500.0);
    low.setActive(true);
    match control {
        Some(c) => {
            right(c, &v, 12.0);
            middle(c, &v);
            clear_of(c, &words, 12.0);
            c.setContentCompressionResistancePriority_forOrientation(900.0, NSLayoutConstraintOrientation::Horizontal);
            c.setContentHuggingPriority_forOrientation(800.0, NSLayoutConstraintOrientation::Horizontal);
            if let Some(c) = c.downcast_ref::<NSControl>() {
                c.setAccessibilityLabel(Some(&name.stringValue()));
            }
        }
        None => words.trailingAnchor().constraintLessThanOrEqualToAnchor_constant(&v.trailingAnchor(), -12.0).setActive(true),
    }
    v
}

pub fn switch(on_: bool, f: impl Fn(bool) + 'static) -> Retained<NSSwitch> {
    let w = NSSwitch::initWithFrame(NSSwitch::alloc(mtm()), area(38.0, 22.0));
    w.setControlSize(NSControlSize::Small);
    w.setState(if on_ { NSControlStateValueOn } else { NSControlStateValueOff });
    w.setTranslatesAutoresizingMaskIntoConstraints(false);
    on(&w, move |o| {
        if let Some(w) = o.downcast_ref::<NSSwitch>() {
            f(w.state() == NSControlStateValueOn);
        }
    });
    w
}

pub fn choice(names: &[&str], now: Option<usize>, f: impl Fn(usize) + 'static) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm()), area(120.0, 24.0), false);
    for n in names {
        p.addItemWithTitle(&s(n));
    }
    match now {
        Some(i) => p.selectItemAtIndex(i as NSInteger),
        None => p.selectItem(None),
    }
    p.setTranslatesAutoresizingMaskIntoConstraints(false);
    on(&p, move |o| {
        if let Some(p) = o.downcast_ref::<NSPopUpButton>() {
            f(p.indexOfSelectedItem().max(0) as usize);
        }
    });
    p
}

/// The form in a scroll view that fills `holder`, starting at its top.
pub fn scrolled(form: &Form, holder: &NSView, margin: f64) -> Retained<NSScrollView> {
    let sc = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), area(WIDE + margin * 2.0, 400.0));
    sc.setDrawsBackground(false);
    sc.setHasVerticalScroller(true);
    sc.setAutohidesScrollers(true);
    sc.setBorderType(NSBorderType::NoBorder);
    let doc = Flipped::make();
    doc.addSubview(&form.view);
    top(&form.view, &doc, margin);
    center(&form.view, &doc);
    bottom(&form.view, &doc, margin);
    sc.setDocumentView(Some(&doc));
    let clip = sc.contentView();
    top(&doc, &clip, 0.0);
    left(&doc, &clip, 0.0);
    doc.widthAnchor().constraintEqualToAnchor(&clip.widthAnchor()).setActive(true);
    pin(&sc, holder, 0.0, 0.0, 0.0, 0.0);
    sc
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaFlipped"]
    pub struct Flipped;

    unsafe impl NSObjectProtocol for Flipped {}

    impl Flipped {
        /// Counts from the top, so a short page starts there.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl Flipped {
    pub fn make() -> Retained<Flipped> {
        let v = Flipped::alloc(mtm()).set_ivars(());
        let v: Retained<Flipped> = unsafe { msg_send![super(v), initWithFrame: area(100.0, 100.0)] };
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
        v
    }
}
