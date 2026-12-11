//! macOS panel.
//!
//! A borderless, non-activating `NSPanel` is attached to the host window as a
//! child window, so AppKit moves, orders and hides it together with the host.
//! Its single view paints what the controller tells it to and reports the
//! pointer back. Nothing here uses the host's UI toolkit, and nothing here
//! decides how the card behaves: that is `controller.rs`.
//!
//! The panel never takes the keyboard, with one exception: a follow-up puts
//! a text field on the card, and clicking into that field makes the panel
//! the key window until the follow-up is sent, skipped or closed. A screen
//! reader that asks for the keyboard to be in the field gets the same.
//!
//! The card is drawn, not built from controls, so a screen reader would find
//! nothing in it. The view therefore says what it holds: it is a group
//! called "Survey" (or the word for it in the card's language), and for
//! each thing the controller lists (the question, each answer, the close
//! button) it hands VoiceOver an element that can be read and, if it is a
//! button, pressed.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::{Rc, Weak as RcWeak};

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityAnnouncementKey,
    NSAccessibilityAnnouncementRequestedNotification, NSAccessibilityButtonRole,
    NSAccessibilityElement, NSAccessibilityGroupRole, NSAccessibilityLayoutChangedNotification,
    NSAccessibilityPostNotification, NSAccessibilityPostNotificationWithUserInfo,
    NSAccessibilityPriorityKey, NSAccessibilityPriorityLevel, NSAccessibilityStaticTextRole,
    NSAccessibilityUnignoredDescendant, NSAppearanceCustomization, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSApplication, NSBackingStoreType, NSBezierPath, NSColor, NSControl,
    NSEvent, NSFocusRingType, NSFont, NSFontAttributeName, NSFontWeightMedium, NSFontWeightRegular,
    NSForegroundColorAttributeName, NSLineBreakMode, NSLineCapStyle, NSLineJoinStyle,
    NSMutableParagraphStyle, NSPanel, NSParagraphStyleAttributeName, NSResponder, NSStringDrawing,
    NSStringDrawingOptions, NSStringNSExtendedStringDrawing, NSTextAlignment, NSTextField,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowDidBecomeKeyNotification,
    NSWindowDidEndLiveResizeNotification, NSWindowDidEnterFullScreenNotification,
    NSWindowDidExitFullScreenNotification, NSWindowDidResignKeyNotification,
    NSWindowDidResizeNotification, NSWindowOrderingMode, NSWindowStyleMask,
    NSWindowWillCloseNotification,
};
use objc2_foundation::{
    NSArray, NSAttributedStringKey, NSCopying, NSDictionary, NSNotification, NSNotificationCenter,
    NSNotificationName, NSNumber, NSObject, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes,
    NSSize, NSString, NSTimer,
};
use raw_window_handle::RawWindowHandle;

use crate::Error;
use crate::controller::{Controller, Item, ItemKind, Surface};
use crate::guard::guard;
use crate::layout::{self, Hit, Rect};
use crate::paint::{Align, FontRole, Painter};
use crate::theme::Rgba;
use crate::words::Words;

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

    /// What a screen reader calls the card, in the language the card is in.
    fn card_name(&self) -> String {
        match self.controller() {
            Some(controller) => controller.card_name(),
            None => Words::english().survey,
        }
    }
}

struct Inner {
    /// Proof that this panel lives on the main thread.
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    mtm: MainThreadMarker,
    host: Weak<NSWindow>,
    panel: Retained<CardPanel>,
    view: Retained<CardView>,
    /// The follow-up's text box, while one is up.
    text_field: RefCell<Option<Retained<NSTextField>>>,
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
        let panel = CardPanel::new(mtm, frame, style);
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
        // Never drawn, since the panel has no title bar. It is what a screen
        // reader calls the window, and `content_changed` keeps it in the
        // card's language.
        panel.setTitle(&NSString::from_str(&Words::english().survey));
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
            text_field: RefCell::new(None),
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

    fn text_width(&self, text: &str, font: FontRole) -> f64 {
        let attrs = text_attrs(font, Rgba(0.0, 0.0, 0.0, 1.0), Align::Left);
        // Room enough that nothing wraps.
        text_size(text, 10_000.0, &attrs).width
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
        run_after(ms, f);
    }

    fn show_text_box(&self, rect: Rect, placeholder: &str) {
        let inner = &self.0;
        // The field sits inside the box the card draws, with room for one
        // line of the question's font.
        const LINE: f64 = 18.0;
        let frame = NSRect::new(
            NSPoint::new(
                rect.x + layout::TEXT_BOX_INSET,
                rect.y + ((rect.h - LINE) / 2.0).floor(),
            ),
            NSSize::new((rect.w - 2.0 * layout::TEXT_BOX_INSET).max(0.0), LINE),
        );
        if let Some(field) = inner.text_field.borrow().as_ref() {
            field.setFrame(frame);
            return;
        }

        let field: Retained<NSTextField> = BoxField::new(inner.mtm, frame).into_super();
        // The card draws the box. The field is only the text in it.
        field.setBordered(false);
        field.setBezeled(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setEditable(true);
        field.setSelectable(true);
        field.setFont(Some(&NSFont::systemFontOfSize(layout::QUESTION_FONT)));
        field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
        // One line, scrolling sideways when the text is longer than the box.
        field.setUsesSingleLineMode(true);
        field.setLineBreakMode(NSLineBreakMode::ByClipping);
        if let Some(cell) = field.cell() {
            cell.setWraps(false);
            cell.setScrollable(true);
        }
        let view: &AnyObject = &inner.view;
        // SAFETY: the view outlives the field, which it holds as a subview
        // and which `hide_text_box` removes. The view implements the action
        // and the one delegate method it is asked for.
        unsafe {
            field.setTarget(Some(view));
            field.setAction(Some(sel!(pollbearSubmit:)));
            let _: () = msg_send![&*field, setDelegate: view];
        }
        inner.view.addSubview(&field);
        // From here on a click in the field may make the panel the key
        // window, and so may a screen reader that asks for the keyboard to
        // be in the field. Clicks elsewhere on the card still do not.
        inner.panel.ivars().accepts_key.set(true);
        *inner.text_field.borrow_mut() = Some(field);
    }

    fn hide_text_box(&self) {
        let inner = &self.0;
        let Some(field) = inner.text_field.borrow_mut().take() else {
            return;
        };
        let had_keyboard = inner.panel.isKeyWindow();
        // End editing before the field goes.
        inner.panel.makeFirstResponder(None);
        field.removeFromSuperview();
        inner.panel.ivars().accepts_key.set(false);
        if had_keyboard && let Some(host) = inner.host.load() {
            host.makeKeyWindow();
        }
    }

    fn text_box_text(&self) -> String {
        self.0
            .text_field
            .borrow()
            .as_ref()
            .map(|field| field.stringValue().to_string())
            .unwrap_or_default()
    }

    fn content_changed(&self) {
        let inner = &self.0;
        // The elements made for what was on the card are of no more use.
        inner.view.ivars().spoken.borrow_mut().take();
        // The window is called what the card is called, in its language.
        inner
            .panel
            .setTitle(&NSString::from_str(&inner.link.card_name()));
        if let Some(field) = inner.text_field.borrow().as_ref() {
            // The text box is AppKit's own, so it can be read and typed
            // into already. What it lacks is a name: the question it is for.
            let label = inner
                .link
                .controller()
                .and_then(|controller| controller.text_box_label())
                .map(|label| NSString::from_str(&label));
            field.setAccessibilityLabel(label.as_deref());
            // The cell inside the field is what a screen reader reads.
            if let Some(cell) = field.cell() {
                cell.setAccessibilityLabel(label.as_deref());
            }
        }
        let view: &AnyObject = &inner.view;
        // SAFETY: an AppKit function, given the view whose contents changed
        // and an AppKit constant.
        unsafe { NSAccessibilityPostNotification(view, NSAccessibilityLayoutChangedNotification) };
    }

    fn announce(&self, text: &str) {
        // AppKit wants an announcement to come from the app's main window.
        let Some(host) = self.0.host.load() else {
            return;
        };
        let said = NSString::from_str(text);
        // Medium: said when the screen reader has finished what it is
        // saying, without cutting it off.
        let priority = NSNumber::new_isize(NSAccessibilityPriorityLevel::Medium.0);
        // SAFETY: AppKit constants; the values are the string and the number
        // AppKit expects for these two keys.
        unsafe {
            let keys: [&NSString; 2] = [NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey];
            let values: [&AnyObject; 2] = [&said, &priority];
            let info = NSDictionary::from_slices(&keys, &values);
            let window: &AnyObject = &host;
            NSAccessibilityPostNotificationWithUserInfo(
                window,
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&info),
            );
        }
    }
}

/// Run `f` once on the main run loop after `ms` milliseconds.
fn run_after(ms: u64, f: Box<dyn FnOnce()>) {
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
        let timer = NSTimer::timerWithTimeInterval_repeats_block(ms as f64 / 1000.0, false, &block);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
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

        // The panel is the key window exactly while its text box has the
        // keyboard, so these two say when typing starts and stops.
        let panel_object: &AnyObject = &self.panel;
        // SAFETY: AppKit notification name constants.
        let key_names: [(&NSNotificationName, bool); 2] = unsafe {
            [
                (NSWindowDidBecomeKeyNotification, true),
                (NSWindowDidResignKeyNotification, false),
            ]
        };
        for (name, typing) in key_names {
            let link = self.link.clone();
            let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
                guard((), || {
                    if let Some(controller) = link.controller() {
                        controller.text_focus_changed(typing);
                    }
                });
            });
            // SAFETY: as above.
            let token = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    Some(panel_object),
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

struct PanelIvars {
    /// Whether the panel may become the key window: only while a text box
    /// is on the card.
    accepts_key: Cell<bool>,
}

define_class!(
    // SAFETY:
    // - NSPanel allows subclassing, and the one override only answers a
    //   question AppKit asks.
    // - CardPanel does not implement Drop.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PollBearCardPanel"]
    #[ivars = PanelIvars]
    struct CardPanel;

    impl CardPanel {
        /// A borderless panel cannot take the keyboard unless it says it
        /// can. This one says so only while there is something to type in,
        /// and even then `becomesKeyOnlyIfNeeded` keeps it from taking the
        /// keyboard for a click that is not in the text field.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            self.ivars().accepts_key.get()
        }
    }
);

impl CardPanel {
    fn new(mtm: MainThreadMarker, frame: NSRect, style: NSWindowStyleMask) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PanelIvars {
            accepts_key: Cell::new(false),
        });
        // SAFETY: NSPanel's designated initializer, with the argument types
        // it declares.
        unsafe {
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        }
    }
}

define_class!(
    // SAFETY:
    // - NSTextField allows subclassing, and the one override does what
    //   NSTextField does before it adds to it.
    // - BoxField does not implement Drop.
    #[unsafe(super(NSTextField, NSControl, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PollBearBoxField"]
    struct BoxField;

    impl BoxField {
        /// The request that puts the keyboard in the box without a click,
        /// which is how a screen reader gets it there. AppKit's own answer
        /// is to make the box its window's first responder. That moves no
        /// keys while the window is not the key window, and the card's
        /// panel is not until someone clicks into the box. So the panel
        /// takes the keyboard here, as it does for that click.
        #[unsafe(method(setAccessibilityFocused:))]
        fn set_accessibility_focused(&self, focused: bool) {
            // SAFETY: the method this overrides, with the argument it was
            // given.
            let _: () = unsafe { msg_send![super(self), setAccessibilityFocused: focused] };
            guard((), || {
                if !focused {
                    return;
                }
                let Some(window) = self.window() else {
                    return;
                };
                // Only in the app the person is using: asking this of an
                // app in the background must not take the keyboard from
                // the one in front.
                let in_front = NSApplication::sharedApplication(self.mtm()).isActive();
                if in_front && !window.isKeyWindow() && window.canBecomeKeyWindow() {
                    window.makeKeyWindow();
                }
            });
        }
    }
);

impl BoxField {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSTextField's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

/// What a screen reader was given for the card: the things on it, and the
/// elements made for them.
type Spoken = (Vec<Item>, Retained<NSArray<AnyObject>>);

struct ViewIvars {
    link: Rc<Link>,
    /// What a screen reader was last given. Kept until the card changes, so
    /// that a screen reader's place on the card holds.
    spoken: RefCell<Option<Spoken>>,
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

        /// To a screen reader the card is one thing with others inside it:
        /// a group called "Survey".
        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn accessibility_role(&self) -> Option<Retained<NSString>> {
            // SAFETY: an AppKit constant.
            Some(unsafe { NSAccessibilityGroupRole }.copy())
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            guard(None, || {
                Some(NSString::from_str(&self.ivars().link.card_name()))
            })
        }

        /// What is inside the card.
        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self) -> Option<Retained<NSArray<AnyObject>>> {
            guard(None, || Some(self.spoken_children()))
        }

        /// What is at a point on screen, for a screen reader that follows
        /// the pointer or a finger: the thing of the card's that is there,
        /// or else the card itself.
        #[unsafe(method_id(accessibilityHitTest:))]
        fn accessibility_hit_test(&self, point: NSPoint) -> Option<Retained<AnyObject>> {
            guard(None, || {
                for thing in self.spoken_children().iter() {
                    // SAFETY: a message every accessibility element answers.
                    let frame: NSRect = unsafe { msg_send![&*thing, accessibilityFrame] };
                    let inside = point.x >= frame.origin.x
                        && point.x < frame.origin.x + frame.size.width
                        && point.y >= frame.origin.y
                        && point.y < frame.origin.y + frame.size.height;
                    if inside {
                        return Some(thing);
                    }
                }
                Some(plain(objc2::Message::retain(self)))
            })
        }

        /// The text box's action: Return was pressed in it.
        #[unsafe(method(pollbearSubmit:))]
        fn submit(&self, _sender: Option<&AnyObject>) {
            self.soon(|controller| controller.text_submitted());
        }

        /// The text box asks what to do with a key command. Escape skips
        /// the follow-up; everything else is the field's own business.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(&self, _control: &AnyObject, _text_view: &AnyObject, command: Sel) -> bool {
            if command == sel!(cancelOperation:) {
                self.soon(|controller| controller.text_cancelled());
                true
            } else {
                false
            }
        }
    }
);

impl CardView {
    fn new(mtm: MainThreadMarker, link: Rc<Link>, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars {
            link,
            spoken: RefCell::new(None),
        });
        // SAFETY: NSView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    /// What a screen reader finds inside the card: an element for each
    /// thing the controller says is on it, and the text box where there is
    /// one. They are made again only when what is on the card has changed.
    fn spoken_children(&self) -> Retained<NSArray<AnyObject>> {
        let items = self
            .ivars()
            .link
            .controller()
            .map(|controller| controller.items())
            .unwrap_or_default();
        if let Some((known, children)) = self.ivars().spoken.borrow().as_ref()
            && *known == items
        {
            return children.clone();
        }

        let mut children: Vec<Retained<AnyObject>> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            children.push(plain(CardElement::new(self.mtm(), self, item)));
            if index == 0 {
                // The text box comes straight after the question it answers.
                // It is the card's only subview, and what a screen reader
                // deals with is not the field's view but the cell inside
                // it, which is what this asks AppKit for.
                for subview in self.subviews().iter() {
                    let view: &AnyObject = &subview;
                    // SAFETY: an AppKit function, given a view.
                    children.extend(unsafe { NSAccessibilityUnignoredDescendant(view) });
                }
            }
        }
        let children = NSArray::from_retained_slice(&children);
        *self.ivars().spoken.borrow_mut() = Some((items, children.clone()));
        children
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

    /// Tell the controller on the next turn of the run loop. What it does
    /// next takes the text field away, which must not happen while the
    /// field is still in the middle of telling us.
    fn soon(&self, f: impl FnOnce(&Rc<Controller>) + 'static) {
        let link = self.ivars().link.clone();
        run_after(
            0,
            Box::new(move || {
                if let Some(controller) = link.controller() {
                    f(&controller);
                }
            }),
        );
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

/// Any object, as the plain object that AppKit's lists hold.
fn plain<T: objc2::Message>(object: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: every Objective-C object is an `AnyObject`.
    unsafe { Retained::cast_unchecked(object) }
}

struct ElementIvars {
    link: Rc<Link>,
    view: Weak<CardView>,
    /// Where the thing is on the card, in the view's own coordinates.
    rect: NSRect,
    /// What pressing it does. `None` for words that are only read.
    hit: Option<Hit>,
}

define_class!(
    // SAFETY:
    // - NSAccessibilityElement is made to be subclassed, and the overrides
    //   below answer what AppKit asks without changing what it may expect.
    // - CardElement does not implement Drop.
    #[unsafe(super(NSAccessibilityElement, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PollBearCardElement"]
    #[ivars = ElementIvars]
    struct CardElement;

    impl CardElement {
        /// Where this is on screen. Worked out each time it is asked, so
        /// that it is right wherever the card and its host have got to.
        #[unsafe(method(accessibilityFrame))]
        fn accessibility_frame(&self) -> NSRect {
            let nowhere = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
            guard(nowhere, || {
                let Some(view) = self.ivars().view.load() else {
                    return nowhere;
                };
                let Some(window) = view.window() else {
                    return nowhere;
                };
                window.convertRectToScreen(view.convertRect_toView(self.ivars().rect, None))
            })
        }

        /// Whether a screen reader may be offered `selector`. A press is
        /// offered for buttons only: without this, the question's words
        /// would say they can be pressed, because the press below exists
        /// for every element.
        #[unsafe(method(isAccessibilitySelectorAllowed:))]
        fn is_selector_allowed(&self, selector: Sel) -> bool {
            if selector == sel!(accessibilityPerformPress) {
                self.ivars().hit.is_some()
            } else {
                // SAFETY: the method this overrides, with the argument it
                // was given.
                unsafe { msg_send![super(self), isAccessibilitySelectorAllowed: selector] }
            }
        }

        /// A screen reader pressed this.
        #[unsafe(method(accessibilityPerformPress))]
        fn perform_press(&self) -> bool {
            guard(false, || {
                let Some(hit) = self.ivars().hit else {
                    return false;
                };
                let link = self.ivars().link.clone();
                // On the next turn of the run loop: the press changes the
                // card, which throws these very elements away, and that
                // must not happen while AppKit is calling one of them.
                run_after(
                    0,
                    Box::new(move || {
                        if let Some(controller) = link.controller() {
                            controller.press(hit);
                        }
                    }),
                );
                true
            })
        }
    }
);

impl CardElement {
    /// The element for `item`, which is on the card that `view` draws.
    fn new(mtm: MainThreadMarker, view: &CardView, item: &Item) -> Retained<Self> {
        let hit = match item.kind {
            ItemKind::Button(hit) => Some(hit),
            ItemKind::Text => None,
        };
        let this = Self::alloc(mtm).set_ivars(ElementIvars {
            link: view.ivars().link.clone(),
            view: Weak::new(view),
            rect: NSRect::new(
                NSPoint::new(item.rect.x, item.rect.y),
                NSSize::new(item.rect.w, item.rect.h),
            ),
            hit,
        });
        // SAFETY: NSObject's initializer, which NSAccessibilityElement uses.
        let element: Retained<Self> = unsafe { msg_send![super(this), init] };

        let words = NSString::from_str(&item.label);
        let parent: &AnyObject = view;
        // SAFETY: AppKit constants, a string where AppKit expects one for a
        // value, and the view these elements belong to as their parent.
        unsafe {
            match item.kind {
                ItemKind::Button(_) => {
                    element.setAccessibilityRole(Some(NSAccessibilityButtonRole));
                    element.setAccessibilityLabel(Some(&words));
                }
                // Words to be read are a text's value, not its name.
                ItemKind::Text => {
                    element.setAccessibilityRole(Some(NSAccessibilityStaticTextRole));
                    let value: &AnyObject = &words;
                    element.setAccessibilityValue(Some(value));
                }
            }
            element.setAccessibilityParent(Some(parent));
        }
        element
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
        Align::Right => NSTextAlignment::Right,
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
