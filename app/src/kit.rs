//! Small helpers around Apple's own controls: text styles, colours, symbols and layout. Nothing here draws a
//! control of its own.
use crate::util::{guard, log};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;
use std::collections::HashMap;

/// One of the system's text styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    Title,
    Headline,
    Body,
    Callout,
    Small,
    /// The running time, in figures that don't jump about.
    Clock,
}

/// One of the system's text colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ink {
    First,
    Second,
    Bad,
}

pub fn s(t: &str) -> Retained<NSString> {
    NSString::from_str(t)
}

pub fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("main thread")
}

pub fn size(w: f64, h: f64) -> NSSize {
    NSSize::new(w, h)
}
pub fn area(w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(0.0, 0.0), size(w, h))
}

// ---- text ---------------------------------------------------------------------------------------------------

thread_local! {
    static FONTS: RefCell<HashMap<Style, Retained<NSFont>>> = RefCell::default();
    static ICONS: RefCell<HashMap<String, Retained<NSImage>>> = RefCell::default();
    static MISSING: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
}

/// The system's own text styles, so sizes follow macOS.
pub fn font(st: Style) -> Retained<NSFont> {
    if let Some(f) = FONTS.with(|c| c.borrow().get(&st).cloned()) {
        return f;
    }
    let of = |t: &NSFontTextStyle| unsafe { NSFont::preferredFontForTextStyle_options(t, &NSDictionary::new()) };
    let f = unsafe {
        match st {
            Style::Title => of(NSFontTextStyleTitle2),
            Style::Headline => of(NSFontTextStyleHeadline),
            Style::Body => of(NSFontTextStyleBody),
            Style::Callout => of(NSFontTextStyleCallout),
            Style::Small => of(NSFontTextStyleSubheadline),
            Style::Clock => NSFont::monospacedDigitSystemFontOfSize_weight(34.0, NSFontWeightSemibold),
        }
    };
    FONTS.with(|c| c.borrow_mut().insert(st, f.clone()));
    f
}

pub fn ink(i: Ink) -> Retained<NSColor> {
    match i {
        Ink::First => NSColor::labelColor(),
        Ink::Second => NSColor::secondaryLabelColor(),
        Ink::Bad => NSColor::systemRedColor(),
    }
}

/// One line of text that ends in … when there is no room.
pub fn label(t: &str, st: Style, k: Ink) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&s(t), mtm());
    l.setFont(Some(&font(st)));
    l.setTextColor(Some(&ink(k)));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l.setTranslatesAutoresizingMaskIntoConstraints(false);
    l.setContentCompressionResistancePriority_forOrientation(240.0, NSLayoutConstraintOrientation::Horizontal);
    l
}

/// Text that goes on to as many lines as it needs, `wide` points across.
pub fn prose(t: &str, st: Style, k: Ink, wide: f64) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&s(t), mtm());
    l.setFont(Some(&font(st)));
    l.setTextColor(Some(&ink(k)));
    l.setSelectable(false);
    l.setPreferredMaxLayoutWidth(wide);
    l.setTranslatesAutoresizingMaskIntoConstraints(false);
    l
}

pub fn set_text(l: &NSTextField, t: &str) {
    if l.stringValue().to_string() != t {
        l.setStringValue(&s(t));
    }
}

// ---- symbols and small pictures --------------------------------------------------------------------------------

/// Every symbol Myna uses, so that the check can tell when a Mac lacks one.
pub mod sign {
    pub const DOT: &str = "record.circle";
    pub const DOT_ON: &str = "record.circle.fill";
    pub const PAUSE: &str = "pause.fill";
    pub const PLAY: &str = "play.fill";
    pub const STOP: &str = "stop.fill";
    pub const HIDE: &str = "eye.slash";
    pub const FOLDER: &str = "folder";
    pub const GEAR: &str = "gearshape";
    pub const GOOD: &str = "checkmark.circle.fill";
    pub const TODO: &str = "arrow.right.circle.fill";
    pub const BAD: &str = "xmark.circle.fill";
    pub const WARN: &str = "exclamationmark.triangle.fill";
    pub const SOUND: &str = "speaker.wave.2.fill";
    pub const SOFT: &str = "speaker.wave.1.fill";
    pub const MUTE: &str = "speaker.slash.fill";
    pub const WINDOW: &str = "macwindow";
    pub const VIDEO: &str = "video.fill";
    pub const PLUS: &str = "plus";
    pub const MARK: &str = "bookmark.fill";
    pub const PAST: &str = "clock";
    pub const MORE: &str = "ellipsis.circle";
    pub const TRASH: &str = "trash";
    pub const WAVE: &str = "waveform";
    pub const FILM: &str = "play.rectangle";
    pub const PHONE: &str = "phone.badge.plus";
    pub const CALL: &str = "phone.fill";
    pub const UPDOWN: &str = "chevron.up.chevron.down";
    pub const ALL: [&str; 27] = [SOFT, MUTE, PHONE, CALL, UPDOWN, DOT, DOT_ON, PAUSE, PLAY, STOP, HIDE, FOLDER, GEAR, GOOD, TODO, BAD, WARN, SOUND, WINDOW, VIDEO, PLUS, MARK, PAST, MORE, TRASH, WAVE, FILM];
}

/// One of Apple's symbols. A name this Mac does not know gives a plain square and a line in the report.
pub fn symbol(name: &str, say: &str) -> Retained<NSImage> {
    let words = (!say.is_empty()).then(|| s(say));
    if let Some(i) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&s(name), words.as_deref()) {
        return i;
    }
    MISSING.with(|m| {
        let mut m = m.borrow_mut();
        if !m.iter().any(|x| x == name) {
            m.push(name.into());
            log(&format!("this Mac has no symbol called {name}"));
        }
    });
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&s("square"), words.as_deref()).unwrap_or_else(|| NSImage::initWithSize(NSImage::alloc(), size(16.0, 16.0)))
}

/// Words in white behind a stop square or a record dot, as one picture for a red button.
pub fn white_words(t: &str, stop: bool) -> Retained<NSImage> {
    let font = NSFont::systemFontOfSize_weight(NSFont::systemFontSize(), unsafe { NSFontWeightSemibold });
    let ink = NSColor::whiteColor();
    let words = unsafe {
        let v: [&AnyObject; 2] = [&font, &ink];
        let d = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &v);
        NSAttributedString::new_with_attributes(&s(t), &d)
    };
    let (z, side, gap) = (words.size(), 12.0, 5.0);
    let all = size((side + gap + z.width).ceil(), z.height.ceil().max(16.0));
    let b = block2::RcBlock::new(move |r: NSRect| {
        NSColor::whiteColor().set();
        let y = (r.size.height - side) / 2.0;
        let sq = |inset: f64| NSRect::new(NSPoint::new(inset, y + inset), size(side - 2.0 * inset, side - 2.0 * inset));
        if stop {
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(sq(1.0), 2.0, 2.0).fill();
        } else {
            let ring = NSBezierPath::bezierPathWithOvalInRect(sq(0.75));
            ring.setLineWidth(1.5);
            ring.stroke();
            NSBezierPath::bezierPathWithOvalInRect(sq(3.0)).fill();
        }
        words.drawAtPoint(NSPoint::new(side + gap, (r.size.height - words.size().height) / 2.0));
        objc2::runtime::Bool::YES
    });
    let i = NSImage::imageWithSize_flipped_drawingHandler(all, false, &b);
    i.setTemplate(false);
    i
}

pub fn symbol_at(name: &str, points: f64) -> Retained<NSImage> {
    let i = symbol(name, "");
    i.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPointSize_weight(points, unsafe { NSFontWeightRegular })).unwrap_or(i)
}

/// Symbols this Mac turned out not to have.
pub fn missing() -> Vec<String> {
    for n in sign::ALL {
        let _ = symbol(n, "");
    }
    MISSING.with(|m| m.borrow().clone())
}

pub fn image_view(i: Option<&NSImage>) -> Retained<NSImageView> {
    let v = NSImageView::initWithFrame(NSImageView::alloc(mtm()), area(16.0, 16.0));
    v.setImage(i);
    v.setEditable(false);
    v.setImageScaling(NSImageScaling::ScaleProportionallyDown);
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    v
}

/// An app's own icon, at the size it is shown. Kept, since macOS reads it from disk each time.
pub fn app_icon(id: &str, side: f64) -> Option<Retained<NSImage>> {
    let key = format!("{side}{id}");
    if let Some(i) = ICONS.with(|c| c.borrow().get(&key).cloned()) {
        return Some(i);
    }
    let p = NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&s(id))?.path()?;
    let i = NSWorkspace::sharedWorkspace().iconForFile(&p);
    i.setSize(size(side, side));
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 60 {
            c.clear();
        }
        c.insert(key, i.clone());
    });
    Some(i)
}
pub fn forget_icons() {
    ICONS.with(|c| c.borrow_mut().clear());
}

// ---- layout -----------------------------------------------------------------------------------------------------

pub fn plain(m: MainThreadMarker) -> Retained<NSView> {
    let v = NSView::initWithFrame(NSView::alloc(m), area(10.0, 10.0));
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    v
}

fn put(parent: &NSView, child: &NSView) {
    child.setTranslatesAutoresizingMaskIntoConstraints(false);
    if unsafe { child.superview() }.is_none_or(|p| !std::ptr::eq(&*p, parent)) {
        parent.addSubview(child);
    }
}

/// Places `child` inside `parent`, this far from its top, left, bottom and right.
pub fn pin(child: &NSView, parent: &NSView, t: f64, l: f64, b: f64, r: f64) {
    put(parent, child);
    child.topAnchor().constraintEqualToAnchor_constant(&parent.topAnchor(), t).setActive(true);
    child.leadingAnchor().constraintEqualToAnchor_constant(&parent.leadingAnchor(), l).setActive(true);
    child.bottomAnchor().constraintEqualToAnchor_constant(&parent.bottomAnchor(), -b).setActive(true);
    child.trailingAnchor().constraintEqualToAnchor_constant(&parent.trailingAnchor(), -r).setActive(true);
}

pub fn left(child: &NSView, parent: &NSView, by: f64) {
    put(parent, child);
    child.leadingAnchor().constraintEqualToAnchor_constant(&parent.leadingAnchor(), by).setActive(true);
}
pub fn right(child: &NSView, parent: &NSView, by: f64) {
    put(parent, child);
    child.trailingAnchor().constraintEqualToAnchor_constant(&parent.trailingAnchor(), -by).setActive(true);
}
pub fn top(child: &NSView, parent: &NSView, by: f64) {
    put(parent, child);
    child.topAnchor().constraintEqualToAnchor_constant(&parent.topAnchor(), by).setActive(true);
}
pub fn bottom(child: &NSView, parent: &NSView, by: f64) {
    put(parent, child);
    child.bottomAnchor().constraintEqualToAnchor_constant(&parent.bottomAnchor(), -by).setActive(true);
}
pub fn middle(child: &NSView, parent: &NSView) {
    put(parent, child);
    child.centerYAnchor().constraintEqualToAnchor(&parent.centerYAnchor()).setActive(true);
}
pub fn center(child: &NSView, parent: &NSView) {
    put(parent, child);
    child.centerXAnchor().constraintEqualToAnchor(&parent.centerXAnchor()).setActive(true);
}
/// `b` starts this far to the right of `a`.
pub fn after(b: &NSView, a: &NSView, by: f64) {
    b.leadingAnchor().constraintEqualToAnchor_constant(&a.trailingAnchor(), by).setActive(true);
}
/// `b` starts at least this far to the right of `a`.
pub fn clear_of(b: &NSView, a: &NSView, by: f64) {
    b.leadingAnchor().constraintGreaterThanOrEqualToAnchor_constant(&a.trailingAnchor(), by).setActive(true);
}
pub fn wide(v: &NSView, w: f64) -> Retained<NSLayoutConstraint> {
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    let c = v.widthAnchor().constraintEqualToConstant(w);
    c.setActive(true);
    c
}
pub fn tall(v: &NSView, h: f64) -> Retained<NSLayoutConstraint> {
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    let c = v.heightAnchor().constraintEqualToConstant(h);
    c.setActive(true);
    c
}

pub fn stack(vertical: bool, gap: f64, views: &[&NSView]) -> Retained<NSStackView> {
    for v in views {
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
    }
    let st = NSStackView::stackViewWithViews(&NSArray::from_slice(views), mtm());
    st.setOrientation(if vertical { NSUserInterfaceLayoutOrientation::Vertical } else { NSUserInterfaceLayoutOrientation::Horizontal });
    st.setAlignment(if vertical { NSLayoutAttribute::Leading } else { NSLayoutAttribute::CenterY });
    st.setSpacing(gap);
    st.setTranslatesAutoresizingMaskIntoConstraints(false);
    st
}

/// A thin line across, or down.
pub fn rule(vertical: bool) -> Retained<NSBox> {
    let b = NSBox::initWithFrame(NSBox::alloc(mtm()), if vertical { area(1.0, 50.0) } else { area(50.0, 1.0) });
    b.setBoxType(NSBoxType::Separator);
    b.setTranslatesAutoresizingMaskIntoConstraints(false);
    if vertical {
        wide(&b, 1.0);
    } else {
        tall(&b, 1.0);
    }
    b
}

/// One of the system's soft fills with round corners, the way settings are grouped, behind whatever is put in
/// the view. The box only paints: it has no say in the size.
pub fn filled(radius: f64) -> (Retained<NSView>, Retained<NSBox>) {
    let v = plain(mtm());
    let b = NSBox::initWithFrame(NSBox::alloc(mtm()), area(100.0, 30.0));
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setCornerRadius(radius);
    b.setFillColor(&NSColor::quaternarySystemFillColor());
    pin(&b, &v, 0.0, 0.0, 0.0, 0.0);
    (v, b)
}

// ---- buttons and what they do -----------------------------------------------------------------------------------------

type Does = Box<dyn Fn(&AnyObject)>;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaHook"]
    #[ivars = Does]
    struct Hook;

    unsafe impl NSObjectProtocol for Hook {}

    impl Hook {
        #[unsafe(method(fire:))]
        fn fire(&self, from: Option<&AnyObject>) {
            if let Some(o) = from {
                // What it does can take the control itself away, and this with it. Both stay until it is over.
                let _both = (self.retain(), o.retain());
                guard("a button", || (self.ivars())(o));
            }
        }
    }
);

static KEPT_BY: u8 = 0;

/// Runs `f` when this control (or menu item, or toolbar item) is used. It lives as long as the control does.
pub fn on(o: &AnyObject, f: impl Fn(&AnyObject) + 'static) {
    let h = Hook::alloc(mtm()).set_ivars(Box::new(f) as Does);
    let h: Retained<Hook> = unsafe { msg_send![super(h), init] };
    unsafe {
        let _: () = msg_send![o, setTarget: &*h];
        let _: () = msg_send![o, setAction: sel!(fire:)];
        objc2::ffi::objc_setAssociatedObject(o as *const AnyObject as *mut AnyObject, (&raw const KEPT_BY).cast(), Retained::as_ptr(&h) as *mut AnyObject, objc2::ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
}

pub fn button(t: &str, f: impl Fn() + 'static) -> Retained<NSButton> {
    let b = unsafe { NSButton::buttonWithTitle_target_action(&s(t), None, None, mtm()) };
    b.setTranslatesAutoresizingMaskIntoConstraints(false);
    on(&b, move |_| f());
    b
}

define_class!(
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MynaButton"]
    struct Eager;

    unsafe impl NSObjectProtocol for Eager {}

    impl Eager {
        /// The panel can come up while another app is in front. One press is enough then too.
        #[unsafe(method(acceptsFirstMouse:))]
        fn first(&self, _e: Option<&NSEvent>) -> bool {
            true
        }
    }
);

/// Apple's own button, which also takes the first press on a panel that is not the active one.
pub fn eager_button(t: &str, f: impl Fn() + 'static) -> Retained<NSButton> {
    let b: Retained<Eager> = unsafe { msg_send![Eager::class(), buttonWithTitle: &*s(t), target: None::<&AnyObject>, action: None::<objc2::runtime::Sel>] };
    let b: Retained<NSButton> = Retained::into_super(b);
    b.setTranslatesAutoresizingMaskIntoConstraints(false);
    on(&b, move |_| f());
    b
}

/// A slider from 0 to 1 that tells where it is at every step.
pub fn slider(now: f64, f: impl Fn(f64) + 'static) -> Retained<NSSlider> {
    let c = NSSlider::new(mtm());
    c.setMinValue(0.0);
    c.setMaxValue(1.0);
    c.setDoubleValue(now);
    c.setContinuous(true);
    c.setControlSize(NSControlSize::Small);
    c.setTranslatesAutoresizingMaskIntoConstraints(false);
    on(&c, move |o| {
        if let Some(c) = o.downcast_ref::<NSSlider>() {
            f(c.doubleValue());
        }
    });
    c
}

/// Has a symbol beat softly while something goes on, unless the person wants less motion.
pub fn pulse(v: &NSImageView, on: bool) {
    let calm = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    unsafe {
        let _: () = msg_send![v, removeAllSymbolEffects];
        if let Some(c) = objc2::runtime::AnyClass::get(c"NSSymbolPulseEffect").filter(|_| on && !calm) {
            let e: Retained<AnyObject> = msg_send![c, effect];
            let _: () = msg_send![v, addSymbolEffect: &*e];
        }
    }
}

/// A small button that opens a menu, made fresh each time.
pub fn menu_button(name: &str, say: &str, menu: impl Fn() -> Retained<NSMenu> + 'static) -> Retained<NSButton> {
    let b = symbol_button(name, say, || {});
    on(&b, move |o| {
        if let Some(b) = o.downcast_ref::<NSButton>() {
            menu().popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, b.bounds().size.height + 5.0), Some(b));
        }
    });
    b
}

/// A smaller second line under a menu item, where macOS has them.
pub fn subtitle(i: &NSMenuItem, t: &str) {
    if i.respondsToSelector(sel!(setSubtitle:)) {
        i.setSubtitle(Some(&s(t)));
    }
}

/// A symbol to press, with the words VoiceOver and the pointer show.
pub fn symbol_button(name: &str, say: &str, f: impl Fn() + 'static) -> Retained<NSButton> {
    let b = unsafe { NSButton::buttonWithImage_target_action(&symbol(name, say), None, None, mtm()) };
    b.setBordered(false);
    b.setToolTip(Some(&s(say)));
    b.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    b.setTranslatesAutoresizingMaskIntoConstraints(false);
    on(&b, move |_| f());
    b
}

pub fn menu_item(m: &NSMenu, t: &str, f: impl Fn() + 'static) -> Retained<NSMenuItem> {
    let i = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm()), &s(t), None, &s("")) };
    on(&i, move |_| f());
    m.addItem(&i);
    i
}

// ---- looking over what was built ------------------------------------------------------------------------------

/// Goes through a window's controls and tells what looks wrong: places macOS could not work out, text cut
/// off that should not be, controls hanging outside their parent. For the report, since nobody can see it from afar.
pub fn look_over(v: &NSView) -> Vec<String> {
    let mut bad = vec![];
    walk(v, &mut bad, 0);
    bad.sort();
    bad.dedup();
    bad
}

fn walk(v: &NSView, bad: &mut Vec<String>, deep: usize) {
    if v.isHidden() || deep > 40 {
        return;
    }
    let class = v.class().name().to_string_lossy().into_owned();
    let name = v.identifier().map_or(class.clone(), |i| format!("{class} {i}"));
    if v.hasAmbiguousLayout() {
        bad.push(format!("no sure place: {name}"));
    }
    let b = v.frame();
    if let Some(p) = unsafe { v.superview() } {
        let o = p.bounds();
        let own = ["NSScroll", "NSClip", "_NS", "NSTable", "NSText"].iter().any(|x| class.starts_with(x));
        if !own && v.downcast_ref::<NSControl>().is_some() && b.size.width > 0.0 && (b.origin.x < -2.0 || b.origin.x + b.size.width > o.size.width + 2.0 || b.origin.y < -2.0 || b.origin.y + b.size.height > o.size.height + 2.0) {
            bad.push(format!("sticks out: {name}"));
        }
    }
    if let Some(t) = v.downcast_ref::<NSButton>() {
        let need = t.intrinsicContentSize().width;
        if b.size.width + 1.0 < need {
            bad.push(format!("cut short by {:.0}: a button", need - b.size.width));
        }
    }
    for c in v.subviews().iter() {
        walk(&c, bad, deep + 1);
    }
}
