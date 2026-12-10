//! macOS panel.
//!
//! A borderless, non-activating `NSPanel` is attached to the host window as a
//! child window, so AppKit moves, orders and hides it together with the host.
//! Its single view draws the card itself; nothing here uses the host's UI
//! toolkit.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::Path;
use std::ptr::NonNull;
use std::rc::{Rc, Weak as RcWeak};

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSBackingStoreType, NSBezierPath, NSBitmapImageFileType, NSColor, NSEvent,
    NSEventModifierFlags, NSEventType, NSFont, NSFontAttributeName, NSFontWeightMedium,
    NSFontWeightRegular, NSForegroundColorAttributeName, NSLineBreakMode, NSLineCapStyle,
    NSLineJoinStyle, NSMutableParagraphStyle, NSPanel, NSParagraphStyleAttributeName, NSResponder,
    NSStringDrawing, NSStringDrawingOptions, NSStringNSExtendedStringDrawing, NSTextAlignment,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowDidEndLiveResizeNotification,
    NSWindowDidEnterFullScreenNotification, NSWindowDidExitFullScreenNotification,
    NSWindowDidResizeNotification, NSWindowOrderingMode, NSWindowStyleMask,
    NSWindowWillCloseNotification,
};
use objc2_foundation::{
    NSArray, NSAttributedStringKey, NSDictionary, NSNotification, NSNotificationCenter,
    NSNotificationName, NSObject, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSRunLoopCommonModes,
    NSSize, NSString, NSTimer,
};
use raw_window_handle::RawWindowHandle;

use crate::layout::{self, Hit, Layout, Phase, Rect};
use crate::theme::{Rgba, Theme};
use crate::{Card, Error, Event, Snapshot};

/// How long the thank-you stays up before the card removes itself.
const THANKS_MS: u64 = 1200;

type Attrs = NSDictionary<NSAttributedStringKey, AnyObject>;

/// Everything the view needs to draw and hit-test. Plain Rust, no AppKit.
struct State {
    card: Option<Card>,
    layout: Layout,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    on_event: Option<Box<dyn FnMut(Event)>>,
    owner: RcWeak<Inner>,
}

struct Inner {
    mtm: MainThreadMarker,
    host: Weak<NSWindow>,
    panel: Retained<NSPanel>,
    view: Retained<CardView>,
    state: Rc<RefCell<State>>,
    observers: RefCell<Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    visible: Cell<bool>,
    /// Bumped on every show and hide, so a stale timer can tell it is stale.
    generation: Cell<u64>,
}

#[derive(Clone)]
pub(crate) struct Panel(Rc<Inner>);

impl Panel {
    pub(crate) fn attach(raw: RawWindowHandle) -> Result<Self, Error> {
        let mtm = MainThreadMarker::new().ok_or(Error::NotOnUiThread)?;
        let RawWindowHandle::AppKit(handle) = raw else {
            return Err(Error::UnsupportedWindowHandle);
        };
        // SAFETY: the caller promises the handle points at a live NSView, and
        // we are on the main thread.
        let ns_view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let host = ns_view.window().ok_or(Error::NoHostWindow)?;

        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(layout::WIDTH, 80.0));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let panel: Retained<NSPanel> = NSPanel::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: we keep the panel retained ourselves; AppKit must not
        // release it a second time when it closes.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setFloatingPanel(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setMovable(false);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle,
        );

        let state = Rc::new(RefCell::new(State {
            card: None,
            layout: Layout::default(),
            hover: None,
            pressed: None,
            on_event: None,
            owner: RcWeak::new(),
        }));
        let view = CardView::new(mtm, state.clone(), frame);
        panel.setContentView(Some(&view));

        let inner = Rc::new(Inner {
            mtm,
            host: Weak::from_retained(&host),
            panel,
            view,
            state,
            observers: RefCell::new(Vec::new()),
            visible: Cell::new(false),
            generation: Cell::new(0),
        });
        inner.state.borrow_mut().owner = Rc::downgrade(&inner);
        inner.observe(&host);
        Ok(Panel(inner))
    }

    pub(crate) fn show(&self, card: Card, on_event: Box<dyn FnMut(Event)>) {
        self.0.show(card, on_event);
    }

    pub(crate) fn hide(&self) {
        self.0.hide();
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.0.visible.get()
    }

    /// Run `f` once on the main thread after `ms` milliseconds.
    pub(crate) fn after(&self, ms: u64, f: Box<dyn FnOnce()>) {
        after(ms, f);
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let inner = &self.0;
        let app = NSApplication::sharedApplication(inner.mtm);
        let host = inner.host.load();
        let panel_frame = inner.panel.frame();
        let host_frame = host.as_ref().map(|h| h.frame());

        let pinned = host_frame.is_some_and(|hf| {
            let want_right = hf.origin.x + hf.size.width - layout::MARGIN;
            let want_bottom = hf.origin.y + layout::MARGIN;
            let right = panel_frame.origin.x + panel_frame.size.width;
            (right - want_right).abs() <= 1.0 && (panel_frame.origin.y - want_bottom).abs() <= 1.0
        });
        let attached = match (&host, inner.panel.parentWindow()) {
            (Some(host), Some(parent)) => Retained::as_ptr(host) == Retained::as_ptr(&parent),
            _ => false,
        };

        Snapshot {
            host: host_frame.map(rect4).unwrap_or_default(),
            panel: rect4(panel_frame),
            panel_visible: inner.panel.isVisible(),
            pinned,
            attached,
            host_has_focus: host.as_ref().is_some_and(|h| h.isKeyWindow()),
            panel_has_focus: inner.panel.isKeyWindow(),
            app_active: app.isActive(),
        }
    }

    pub(crate) fn debug_resize_host(&self, dw: f64, dh: f64) {
        if let Some(host) = self.0.host.load() {
            let f = host.frame();
            let size = NSSize::new(f.size.width + dw, f.size.height + dh);
            host.setFrame_display(NSRect::new(f.origin, size), true);
        }
    }

    pub(crate) fn debug_move_host(&self, dx: f64, dy: f64) {
        if let Some(host) = self.0.host.load() {
            let f = host.frame();
            host.setFrameOrigin(NSPoint::new(f.origin.x + dx, f.origin.y + dy));
        }
    }

    /// Enter or leave native fullscreen.
    pub(crate) fn debug_set_zoomed(&self, on: bool) {
        if let Some(host) = self.0.host.load() {
            let is_fullscreen = host.styleMask().contains(NSWindowStyleMask::FullScreen);
            if is_fullscreen != on {
                host.toggleFullScreen(None);
            }
        }
    }

    pub(crate) fn debug_set_minimized(&self, on: bool) {
        if let Some(host) = self.0.host.load() {
            if on {
                host.miniaturize(None);
            } else {
                host.deminiaturize(None);
            }
        }
    }

    /// Put the host fully on screen, clear of the menu bar and Dock, at about
    /// the given size.
    pub(crate) fn debug_place_host(&self, width: f64, height: f64) {
        let Some(host) = self.0.host.load() else {
            return;
        };
        let Some(screen) = host.screen() else {
            return;
        };
        let visible = screen.visibleFrame();
        let width = width.min(visible.size.width - 80.0);
        let height = height.min(visible.size.height - 80.0);
        let origin = NSPoint::new(
            visible.origin.x + 40.0,
            visible.origin.y + visible.size.height - 40.0 - height,
        );
        host.setFrame_display(NSRect::new(origin, NSSize::new(width, height)), true);
    }

    /// Post a real mouse-down/mouse-up pair to the application's event queue,
    /// aimed at the card. It travels the same `sendEvent:` path as a click
    /// from the window server. Returns a note on how the click was delivered.
    pub(crate) fn debug_click(&self, hit: Hit) -> Option<String> {
        let inner = &self.0;
        let rect = inner.state.borrow().layout.rect_of(hit)?;
        let (cx, cy) = rect.center();
        let in_window = inner.view.convertPoint_toView(NSPoint::new(cx, cy), None);
        let app = NSApplication::sharedApplication(inner.mtm);
        let now = NSProcessInfo::processInfo().systemUptime();
        for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                in_window,
                NSEventModifierFlags::empty(),
                now,
                inner.panel.windowNumber(),
                None,
                0,
                1,
                1.0,
            );
            if let Some(event) = event {
                app.postEvent_atStart(&event, false);
            }
        }
        Some("posted to the application's event queue".to_owned())
    }

    /// Render the card's own pixels to a PNG. Needs no screen-recording
    /// permission because the view draws into an offscreen bitmap.
    pub(crate) fn debug_render_png(&self, path: &Path) -> io::Result<()> {
        let view = &self.0.view;
        let bounds = view.bounds();
        let rep = view
            .bitmapImageRepForCachingDisplayInRect(bounds)
            .ok_or_else(|| io::Error::other("no bitmap for the card view"))?;
        view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
        let properties = NSDictionary::<NSString, AnyObject>::new();
        // SAFETY: PNG takes no required properties; an empty dictionary is valid.
        let data = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
        }
        .ok_or_else(|| io::Error::other("could not encode the card as PNG"))?;
        std::fs::write(path, data.to_vec())
    }
}

impl Inner {
    fn show(self: &Rc<Self>, card: Card, on_event: Box<dyn FnMut(Event)>) {
        self.generation.set(self.generation.get() + 1);
        let layout = measure(&card, Phase::Question);
        {
            let mut state = self.state.borrow_mut();
            state.card = Some(card);
            state.layout = layout;
            state.hover = None;
            state.pressed = None;
            state.on_event = Some(on_event);
        }
        self.present();
    }

    /// Size, place and draw the panel, attaching it to the host if needed.
    fn present(&self) {
        let Some(host) = self.host.load() else {
            return;
        };
        // Follow the host's light or dark appearance rather than the system's.
        self.panel.setAppearance(Some(&host.effectiveAppearance()));
        self.reposition();
        self.view.setNeedsDisplay(true);
        if !self.visible.get() {
            // SAFETY: both windows are alive and on the main thread; the panel
            // is not already a child of another window.
            unsafe { host.addChildWindow_ordered(&self.panel, NSWindowOrderingMode::Above) };
            self.visible.set(true);
        }
        self.panel.display();
        self.panel.invalidateShadow();
    }

    /// Pin the panel to the host's bottom-right corner. AppKit screen
    /// coordinates have their origin at the bottom-left.
    fn reposition(&self) {
        let Some(host) = self.host.load() else {
            return;
        };
        let (width, height) = {
            let state = self.state.borrow();
            (state.layout.width, state.layout.height)
        };
        let hf = host.frame();
        let origin = NSPoint::new(
            hf.origin.x + hf.size.width - layout::MARGIN - width,
            hf.origin.y + layout::MARGIN,
        );
        self.panel
            .setFrame_display(NSRect::new(origin, NSSize::new(width, height)), true);
    }

    fn hide(&self) {
        self.generation.set(self.generation.get() + 1);
        {
            let mut state = self.state.borrow_mut();
            state.hover = None;
            state.pressed = None;
        }
        if self.visible.replace(false) {
            if let Some(host) = self.host.load() {
                host.removeChildWindow(&self.panel);
            }
            self.panel.orderOut(None);
        }
    }

    /// The person clicked something on the card.
    fn activate(self: &Rc<Self>, hit: Hit) {
        match hit {
            Hit::Close => {
                self.hide();
                self.emit(Event::Dismissed);
            }
            Hit::Option(index) => {
                let (label, thanks) = {
                    let state = self.state.borrow();
                    let Some(card) = state.card.as_ref() else {
                        return;
                    };
                    let Some(label) = card.options.get(index).cloned() else {
                        return;
                    };
                    (label, measure(card, Phase::Thanks))
                };
                {
                    let mut state = self.state.borrow_mut();
                    state.layout = thanks;
                    state.hover = None;
                    state.pressed = None;
                }
                self.present();

                // Schedule the hide before calling out, so a callback that
                // shows another card is not cut short by this timer.
                let generation = self.generation.get();
                let weak = Rc::downgrade(self);
                after(
                    THANKS_MS,
                    Box::new(move || {
                        if let Some(inner) = weak.upgrade()
                            && inner.generation.get() == generation
                        {
                            inner.hide();
                        }
                    }),
                );
                self.emit(Event::Answered { index, label });
            }
        }
    }

    /// Call the host's callback without holding a borrow, so it may call back
    /// into `show` or `hide`.
    fn emit(&self, event: Event) {
        let callback = self.state.borrow_mut().on_event.take();
        if let Some(mut callback) = callback {
            callback(event);
            let mut state = self.state.borrow_mut();
            if state.on_event.is_none() {
                state.on_event = Some(callback);
            }
        }
    }

    /// Child windows follow the host when it moves, but not when its size
    /// changes, so re-pin on every resize.
    fn observe(self: &Rc<Self>, host: &NSWindow) {
        let center = NSNotificationCenter::defaultCenter();
        let host_object: &AnyObject = host;

        // SAFETY: AppKit notification name constants.
        let resize_names: [&NSNotificationName; 4] = unsafe {
            [
                NSWindowDidResizeNotification,
                NSWindowDidEndLiveResizeNotification,
                NSWindowDidEnterFullScreenNotification,
                NSWindowDidExitFullScreenNotification,
            ]
        };
        for name in resize_names {
            let weak = Rc::downgrade(self);
            let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
                if let Some(inner) = weak.upgrade()
                    && inner.visible.get()
                {
                    inner.reposition();
                }
            });
            // SAFETY: the block only touches main-thread state and the
            // notification is delivered on the posting (main) thread.
            let token = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    Some(host_object),
                    None,
                    &block,
                )
            };
            self.observers.borrow_mut().push(token);
        }

        let weak = Rc::downgrade(self);
        let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            if let Some(inner) = weak.upgrade() {
                inner.hide();
            }
        });
        // SAFETY: as above.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSWindowWillCloseNotification),
                Some(host_object),
                None,
                &block,
            )
        };
        self.observers.borrow_mut().push(token);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        for token in self.observers.borrow().iter() {
            let object: &AnyObject = (**token).as_ref();
            // SAFETY: the token came from addObserverForName on this center.
            unsafe { center.removeObserver(object) };
        }
        if let Some(host) = self.host.load() {
            host.removeChildWindow(&self.panel);
        }
        self.panel.orderOut(None);
    }
}

struct ViewIvars {
    state: Rc<RefCell<State>>,
}

define_class!(
    // SAFETY:
    // - NSView allows subclassing, and the overrides below keep its contract
    //   (super is called where AppKit requires it).
    // - CardView does not implement Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PollBearCardView"]
    #[ivars = ViewIvars]
    struct CardView;

    impl CardView {
        /// Top-left origin, matching `layout`.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// Take the click even when the app is not frontmost.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            // SAFETY: AppKit requires the super call here.
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            for area in self.trackingAreas().iter() {
                self.removeTrackingArea(&area);
            }
            // ActiveAlways: the panel is never key, and hover must still work.
            let options = NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect;
            let owner: &AnyObject = self;
            // SAFETY: the owner is this view, which outlives its tracking area.
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    self.mtm().alloc(),
                    self.bounds(),
                    options,
                    Some(owner),
                    None,
                )
            };
            self.addTrackingArea(&area);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.set_hover(self.hit(event));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.set_hover(self.hit(event));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.set_hover(None);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let hit = self.hit(event);
            self.ivars().state.borrow_mut().pressed = hit;
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let hit = self.hit(event);
            let (pressed, owner) = {
                let mut state = self.ivars().state.borrow_mut();
                (state.pressed.take(), state.owner.upgrade())
            };
            self.setNeedsDisplay(true);
            // A click counts only if it ends on the control it started on.
            if let (Some(hit), Some(owner)) = (hit.filter(|h| Some(*h) == pressed), owner) {
                owner.activate(hit);
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            self.setNeedsDisplay(true);
        }
    }
);

impl CardView {
    fn new(mtm: MainThreadMarker, state: Rc<RefCell<State>>, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars { state });
        // SAFETY: NSView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn hit(&self, event: &NSEvent) -> Option<Hit> {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        self.ivars()
            .state
            .borrow()
            .layout
            .hit_test(point.x, point.y)
    }

    fn set_hover(&self, hover: Option<Hit>) {
        let changed = {
            let mut state = self.ivars().state.borrow_mut();
            let changed = state.hover != hover;
            state.hover = hover;
            changed
        };
        if changed {
            self.setNeedsDisplay(true);
        }
    }

    fn is_dark(&self) -> bool {
        // SAFETY: AppKit appearance name constants.
        let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        let names = NSArray::from_slice(&[aqua, dark_aqua]);
        self.effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&names)
            .is_some_and(|best| best.isEqualToString(dark_aqua))
    }

    fn draw(&self) {
        let state = self.ivars().state.borrow();
        let theme = Theme::for_dark(self.is_dark());
        let bounds = self.bounds();

        // Card background, inset half a point so the hairline border is crisp.
        let card = NSRect::new(
            NSPoint::new(0.5, 0.5),
            NSSize::new(bounds.size.width - 1.0, bounds.size.height - 1.0),
        );
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
            card,
            layout::RADIUS,
            layout::RADIUS,
        );
        ns_color(theme.background).setFill();
        path.fill();
        ns_color(theme.border).setStroke();
        path.setLineWidth(1.0);
        path.stroke();

        let Some(card) = state.card.as_ref() else {
            return;
        };
        let layout = &state.layout;

        if layout.phase == Phase::Thanks {
            draw_thanks(layout.thanks, &theme);
            return;
        }

        let question = text_attrs(
            layout::QUESTION_FONT,
            true,
            theme.text,
            NSTextAlignment::Left,
        );
        draw_text(&card.question, layout.question, &question);

        // Close button: a hover wash and a small cross.
        let close = layout.close;
        if state.pressed == Some(Hit::Close) {
            fill_rounded(close, 5.0, theme.button_pressed);
        } else if state.hover == Some(Hit::Close) {
            fill_rounded(close, 5.0, theme.button_hover);
        }
        let (cx, cy) = close.center();
        let cross = NSBezierPath::bezierPath();
        cross.moveToPoint(NSPoint::new(cx - 3.5, cy - 3.5));
        cross.lineToPoint(NSPoint::new(cx + 3.5, cy + 3.5));
        cross.moveToPoint(NSPoint::new(cx + 3.5, cy - 3.5));
        cross.lineToPoint(NSPoint::new(cx - 3.5, cy + 3.5));
        cross.setLineWidth(1.4);
        cross.setLineCapStyle(NSLineCapStyle::Round);
        ns_color(theme.muted).setStroke();
        cross.stroke();

        let label = text_attrs(
            layout::LABEL_FONT,
            false,
            theme.text,
            NSTextAlignment::Center,
        );
        for (index, rect) in layout.options.iter().enumerate() {
            let hit = Some(Hit::Option(index));
            let fill = if state.pressed == hit {
                theme.button_pressed
            } else if state.hover == hit {
                theme.button_hover
            } else {
                theme.button
            };
            fill_rounded(*rect, layout::BUTTON_RADIUS, fill);
            if let Some(text) = card.options.get(index) {
                draw_text_centered(text, *rect, &label);
            }
        }
    }
}

/// Lay the card out using AppKit's text measurement.
fn measure(card: &Card, phase: Phase) -> Layout {
    let attrs = text_attrs(
        layout::QUESTION_FONT,
        true,
        Theme::light().text,
        NSTextAlignment::Left,
    );
    layout::compute(card, phase, &|text, max_width| {
        text_size(text, max_width, &attrs).height
    })
}

fn after(ms: u64, f: Box<dyn FnOnce()>) {
    let slot = Cell::new(Some(f));
    let block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
        if let Some(f) = slot.take() {
            f();
        }
    });
    // SAFETY: the block is 'static and runs on the main run loop, which is the
    // only place this module is used. Common modes keep it firing during a
    // live resize or while a menu is open.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(ms as f64 / 1000.0, false, &block);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
    }
}

fn rect4(r: NSRect) -> [f64; 4] {
    [r.origin.x, r.origin.y, r.size.width, r.size.height]
}

fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

fn ns_color(c: Rgba) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.0, c.1, c.2, c.3)
}

fn fill_rounded(rect: Rect, radius: f64, color: Rgba) {
    let path =
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(ns_rect(rect), radius, radius);
    ns_color(color).setFill();
    path.fill();
}

fn text_attrs(size: f64, medium: bool, color: Rgba, align: NSTextAlignment) -> Retained<Attrs> {
    // SAFETY: AppKit font weight constants.
    let weight = unsafe {
        if medium {
            NSFontWeightMedium
        } else {
            NSFontWeightRegular
        }
    };
    let font = NSFont::systemFontOfSize_weight(size, weight);
    let color = ns_color(color);
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setAlignment(align);
    paragraph.setLineBreakMode(NSLineBreakMode::ByWordWrapping);

    // SAFETY: AppKit attribute name constants.
    let keys: [&NSAttributedStringKey; 3] = unsafe {
        [
            NSFontAttributeName,
            NSForegroundColorAttributeName,
            NSParagraphStyleAttributeName,
        ]
    };
    let values: [&AnyObject; 3] = [&font, &color, &paragraph];
    NSDictionary::from_slices(&keys, &values)
}

fn text_size(text: &str, max_width: f64, attrs: &Attrs) -> NSSize {
    let options =
        NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::UsesFontLeading;
    // SAFETY: `attrs` holds the value types AppKit expects for its keys.
    let rect = unsafe {
        NSString::from_str(text).boundingRectWithSize_options_attributes_context(
            NSSize::new(max_width, 10_000.0),
            options,
            Some(attrs),
            None,
        )
    };
    rect.size
}

fn draw_text(text: &str, rect: Rect, attrs: &Attrs) {
    // SAFETY: as in `text_size`; called inside drawRect, so a graphics
    // context is current.
    unsafe { NSString::from_str(text).drawInRect_withAttributes(ns_rect(rect), Some(attrs)) };
}

/// Draw one line of text centred vertically in `rect`. Horizontal alignment
/// comes from the paragraph style in `attrs`.
fn draw_text_centered(text: &str, rect: Rect, attrs: &Attrs) {
    let height = text_size(text, rect.w, attrs).height.ceil();
    let line = Rect {
        x: rect.x,
        y: rect.y + ((rect.h - height) / 2.0).floor(),
        w: rect.w,
        h: height,
    };
    draw_text(text, line, attrs);
}

fn draw_thanks(rect: Rect, theme: &Theme) {
    let mid = rect.y + rect.h / 2.0;
    let tick = NSBezierPath::bezierPath();
    tick.moveToPoint(NSPoint::new(rect.x + 1.0, mid + 0.5));
    tick.lineToPoint(NSPoint::new(rect.x + 5.5, mid + 5.0));
    tick.lineToPoint(NSPoint::new(rect.x + 13.5, mid - 4.5));
    tick.setLineWidth(1.8);
    tick.setLineCapStyle(NSLineCapStyle::Round);
    tick.setLineJoinStyle(NSLineJoinStyle::Round);
    ns_color(theme.success).setStroke();
    tick.stroke();

    let attrs = text_attrs(
        layout::QUESTION_FONT,
        true,
        theme.text,
        NSTextAlignment::Left,
    );
    let text = Rect {
        x: rect.x + 23.0,
        y: rect.y,
        w: rect.w - 23.0,
        h: rect.h,
    };
    draw_text_centered("Thanks", text, &attrs);
}
