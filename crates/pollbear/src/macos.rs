//! macOS panel.
//!
//! A borderless, non-activating `NSPanel` is attached to the host window as a
//! child window, so AppKit moves, orders and hides it together with the host.
//! Its single view paints what the controller tells it to and reports the
//! pointer back. Nothing here uses the host's UI toolkit, and nothing here
//! decides how the card behaves: that is `controller.rs`.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::{Rc, Weak as RcWeak};

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBackingStoreType,
    NSBezierPath, NSColor, NSEvent, NSFont, NSFontAttributeName, NSFontWeightMedium,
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
    NSNotificationName, NSObject, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSString, NSTimer,
};
use raw_window_handle::RawWindowHandle;

use crate::Error;
use crate::controller::{Controller, Surface};
use crate::guard::guard;
use crate::layout::{self, Rect};
use crate::paint::{Align, FontRole, Painter};
use crate::theme::Rgba;

#[cfg(feature = "selftest")]
#[path = "macos_selftest.rs"]
mod selftest_hooks;

type Attrs = NSDictionary<NSAttributedStringKey, AnyObject>;

/// The way back from AppKit callbacks to the controller. Shared by the panel
/// and its view; empty until `Panel::connect`.
struct Link {
    controller: RefCell<RcWeak<Controller>>,
}

impl Link {
    fn controller(&self) -> Option<Rc<Controller>> {
        self.controller.borrow().upgrade()
    }
}

struct Inner {
    /// Proof that this panel lives on the main thread.
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    mtm: MainThreadMarker,
    host: Weak<NSWindow>,
    panel: Retained<NSPanel>,
    view: Retained<CardView>,
    link: Rc<Link>,
    observers: RefCell<Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    /// The card's current size in points, for re-pinning after a host resize.
    size: Cell<(f64, f64)>,
    /// Whether the panel is attached to the host and on screen.
    shown: Cell<bool>,
}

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

        let link = Rc::new(Link {
            controller: RefCell::new(RcWeak::new()),
        });
        let view = CardView::new(mtm, link.clone(), frame);
        panel.setContentView(Some(&view));

        let inner = Rc::new(Inner {
            mtm,
            host: Weak::from_retained(&host),
            panel,
            view,
            link,
            observers: RefCell::new(Vec::new()),
            size: Cell::new((layout::WIDTH, 80.0)),
            shown: Cell::new(false),
        });
        inner.observe(&host);
        Ok(Panel(inner))
    }

    /// Tell the panel which controller its events go to.
    pub(crate) fn connect(&self, controller: RcWeak<Controller>) {
        *self.0.link.controller.borrow_mut() = controller;
    }

    pub(crate) fn ui_thread(&self) -> UiThread {
        UiThread
    }
}

impl Surface for Panel {
    fn text_height(&self, text: &str, font: FontRole, max_width: f64) -> f64 {
        let attrs = text_attrs(font, Rgba(0.0, 0.0, 0.0, 1.0), Align::Left);
        text_size(text, max_width, &attrs).height
    }

    fn present(&self, width: f64, height: f64) {
        let inner = &self.0;
        let Some(host) = inner.host.load() else {
            return;
        };
        inner.size.set((width, height));
        // Follow the host's light or dark appearance rather than the system's.
        inner.panel.setAppearance(Some(&host.effectiveAppearance()));
        inner.reposition();
        inner.view.setNeedsDisplay(true);
        if !inner.shown.replace(true) {
            // SAFETY: both windows are alive and on the main thread; the panel
            // is not a child of any other window.
            unsafe { host.addChildWindow_ordered(&inner.panel, NSWindowOrderingMode::Above) };
        }
        inner.panel.display();
        inner.panel.invalidateShadow();
    }

    fn dismiss(&self) {
        let inner = &self.0;
        if inner.shown.replace(false) {
            if let Some(host) = inner.host.load() {
                host.removeChildWindow(&inner.panel);
            }
            inner.panel.orderOut(None);
        }
    }

    fn redraw(&self) {
        self.0.view.setNeedsDisplay(true);
    }

    fn after(&self, ms: u64, f: Box<dyn FnOnce()>) {
        let slot = Cell::new(Some(f));
        let block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
            if let Some(f) = slot.take() {
                guard((), f);
            }
        });
        // SAFETY: the block is 'static and runs on the main run loop, which is
        // the only place this module is used. Common modes keep it firing
        // during a live resize or while a menu is open.
        unsafe {
            let timer =
                NSTimer::timerWithTimeInterval_repeats_block(ms as f64 / 1000.0, false, &block);
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
    }
}

impl Inner {
    /// Pin the panel to the host's bottom-right corner. AppKit screen
    /// coordinates have their origin at the bottom-left.
    fn reposition(&self) {
        let Some(host) = self.host.load() else {
            return;
        };
        let (width, height) = self.size.get();
        let hf = host.frame();
        let origin = NSPoint::new(
            hf.origin.x + hf.size.width - layout::MARGIN - width,
            hf.origin.y + layout::MARGIN,
        );
        self.panel
            .setFrame_display(NSRect::new(origin, NSSize::new(width, height)), true);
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
                guard((), || {
                    if let Some(inner) = weak.upgrade()
                        && inner.shown.get()
                    {
                        inner.reposition();
                    }
                });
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

        let link = self.link.clone();
        let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            guard((), || {
                if let Some(controller) = link.controller() {
                    controller.host_closed();
                }
            });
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

/// Runs closures on the main thread, from any thread.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UiThread;

impl UiThread {
    pub(crate) fn is_current(&self) -> bool {
        MainThreadMarker::new().is_some()
    }

    /// Run `f` on the main thread: at once if already there, otherwise on
    /// the main dispatch queue.
    pub(crate) fn run(&self, f: Box<dyn FnOnce() + Send>) {
        if self.is_current() {
            f();
            return;
        }
        let context = Box::into_raw(Box::new(f)).cast::<c_void>();
        // SAFETY: `dispatch_async_f` takes ownership of `context` and calls
        // `run_boxed` with it exactly once, on the main thread. The main
        // queue lives for the whole process.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, context, run_boxed) };
    }
}

/// The main dispatch queue. `dispatch_get_main_queue()` is a C macro for the
/// address of this symbol.
#[repr(C)]
struct DispatchQueue {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    static _dispatch_main_q: DispatchQueue;
    fn dispatch_async_f(
        queue: *const DispatchQueue,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

extern "C" fn run_boxed(context: *mut c_void) {
    // SAFETY: `context` is the box leaked in `UiThread::run`, handed back
    // exactly once.
    let f = unsafe { Box::from_raw(context.cast::<Box<dyn FnOnce() + Send>>()) };
    guard((), *f);
}

struct ViewIvars {
    link: Rc<Link>,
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

    // Every method body runs inside `guard`: a panic must not unwind into
    // AppKit.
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
            guard((), || {
                if let Some(controller) = self.ivars().link.controller() {
                    controller.paint(self.is_dark(), &mut AppKitPainter);
                }
            });
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            // SAFETY: AppKit requires the super call here.
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            guard((), || {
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
            });
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.pointer(event, |controller, x, y| controller.pointer_moved(x, y));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.pointer(event, |controller, x, y| controller.pointer_moved(x, y));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            self.pointer(event, |controller, _, _| controller.pointer_left());
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.pointer(event, |controller, x, y| controller.pointer_down(x, y));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.pointer(event, |controller, x, y| controller.pointer_up(x, y));
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            self.setNeedsDisplay(true);
        }
    }
);

impl CardView {
    fn new(mtm: MainThreadMarker, link: Rc<Link>, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars { link });
        // SAFETY: NSView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    /// Hand a pointer event to the controller, with the position in layout
    /// units.
    fn pointer(&self, event: &NSEvent, f: impl FnOnce(&Rc<Controller>, f64, f64)) {
        guard((), || {
            if let Some(controller) = self.ivars().link.controller() {
                let point = self.convertPoint_fromView(event.locationInWindow(), None);
                f(&controller, point.x, point.y);
            }
        });
    }

    fn is_dark(&self) -> bool {
        // SAFETY: AppKit appearance name constants.
        let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        let names = NSArray::from_slice(&[aqua, dark_aqua]);
        self.effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&names)
            .is_some_and(|best| best.isEqualToString(dark_aqua))
    }
}

/// Carries out the controller's drawing calls with AppKit. Only valid inside
/// `drawRect:`, where a graphics context is current.
struct AppKitPainter;

impl Painter for AppKitPainter {
    fn card(&mut self, width: f64, height: f64, radius: f64, background: Rgba, border: Rgba) {
        // Inset half a point so the hairline border is crisp.
        let rect = NSRect::new(
            NSPoint::new(0.5, 0.5),
            NSSize::new(width - 1.0, height - 1.0),
        );
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius);
        ns_color(background).setFill();
        path.fill();
        ns_color(border).setStroke();
        path.setLineWidth(1.0);
        path.stroke();
    }

    fn fill_round_rect(&mut self, rect: Rect, radius: f64, color: Rgba) {
        let path =
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(ns_rect(rect), radius, radius);
        ns_color(color).setFill();
        path.fill();
    }

    fn polyline(&mut self, points: &[(f64, f64)], width: f64, color: Rgba) {
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(NSPoint::new(first.0, first.1));
        for point in rest {
            path.lineToPoint(NSPoint::new(point.0, point.1));
        }
        path.setLineWidth(width);
        path.setLineCapStyle(NSLineCapStyle::Round);
        path.setLineJoinStyle(NSLineJoinStyle::Round);
        ns_color(color).setStroke();
        path.stroke();
    }

    fn text(&mut self, text: &str, rect: Rect, font: FontRole, color: Rgba, align: Align) {
        draw_text(text, rect, &text_attrs(font, color, align));
    }

    fn text_line(&mut self, text: &str, rect: Rect, font: FontRole, color: Rgba, align: Align) {
        let attrs = text_attrs(font, color, align);
        let height = text_size(text, rect.w, &attrs).height.ceil();
        let line = Rect {
            x: rect.x,
            y: rect.y + ((rect.h - height) / 2.0).floor(),
            w: rect.w,
            h: height,
        };
        draw_text(text, line, &attrs);
    }
}

fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

fn ns_color(c: Rgba) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.0, c.1, c.2, c.3)
}

fn text_attrs(font: FontRole, color: Rgba, align: Align) -> Retained<Attrs> {
    // SAFETY: AppKit font weight constants.
    let weight = unsafe {
        if font.emphasized() {
            NSFontWeightMedium
        } else {
            NSFontWeightRegular
        }
    };
    let font = NSFont::systemFontOfSize_weight(font.size(), weight);
    let color = ns_color(color);
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setAlignment(match align {
        Align::Left => NSTextAlignment::Left,
        Align::Center => NSTextAlignment::Center,
    });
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
