//! PollBear: a tiny native survey card for desktop apps.
//!
//! A small card, drawn in its own native panel, sits pinned to the
//! bottom-right corner of a host window. It does not use the host's UI
//! toolkit and never takes keyboard focus.
//!
//! ```no_run
//! # fn demo(window: &impl raw_window_handle::HasWindowHandle) -> Result<(), pollbear::Error> {
//! use pollbear::{PollBear, Survey};
//!
//! // On the UI thread, once the window exists.
//! let bear = PollBear::attach(window)?;
//! bear.on_event(|event| println!("{event:?}"));
//!
//! // From any thread, whenever it is a good moment to ask.
//! bear.show(Survey::choice(
//!     "export-quality",
//!     "How was that export?",
//!     ["Bad", "Fine", "Good"],
//! ));
//! # Ok(())
//! # }
//! ```
//!
//! [`PollBear::attach`] must be called on the UI thread (the main thread on
//! macOS), because that is the only place a window handle is valid. The
//! handle it returns can be cloned and used from any thread.

mod controller;
mod guard;
#[cfg(feature = "http")]
pub mod http;
#[cfg(any(feature = "http", feature = "selftest"))]
mod json;
mod layout;
mod paint;
#[cfg(feature = "selftest")]
mod selftest;
mod survey;
mod theme;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

#[cfg(not(any(target_os = "macos", windows)))]
#[path = "unsupported.rs"]
mod platform;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle};

use controller::Controller;
pub use survey::{Answer, AnswerValue, Event, Question, QuestionKind, Sink, Source, Survey};

#[derive(Debug)]
pub enum Error {
    /// PollBear has no panel for this operating system yet.
    UnsupportedPlatform,
    /// The window handle is not one this platform's panel understands.
    UnsupportedWindowHandle,
    /// `attach` was called off the UI thread.
    NotOnUiThread,
    /// The handle's view is not in a window yet.
    NoHostWindow,
    /// The window would not give out its handle.
    Handle(HandleError),
    /// The operating system refused to create the panel.
    Platform(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnsupportedPlatform => write!(f, "PollBear does not support this platform yet"),
            Error::UnsupportedWindowHandle => write!(f, "unsupported window handle type"),
            Error::NotOnUiThread => write!(f, "PollBear must be attached on the UI thread"),
            Error::NoHostWindow => write!(f, "the view is not in a window yet"),
            Error::Handle(e) => write!(f, "window handle unavailable: {e}"),
            Error::Platform(e) => write!(f, "could not create the panel: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<HandleError> for Error {
    fn from(e: HandleError) -> Self {
        Error::Handle(e)
    }
}

thread_local! {
    /// The controllers living on this (UI) thread, by handle id. A handle on
    /// any thread reaches its controller by sending a closure here.
    static CONTROLLERS: RefCell<HashMap<u64, Rc<Controller>>> = RefCell::new(HashMap::new());
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A survey card attached to one host window.
///
/// Cloning gives another handle to the same card. Handles can be sent to and
/// used from any thread; the work itself always happens on the UI thread.
/// The card is removed when the last handle is dropped.
#[derive(Clone)]
pub struct PollBear {
    inner: Arc<Handle>,
}

struct Handle {
    id: u64,
    ui: platform::UiThread,
    visible: Arc<AtomicBool>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        let id = self.id;
        self.ui.run(Box::new(move || {
            // Take the controller out first and drop it after the borrow
            // ends. The thread-local may already be gone at thread exit.
            let removed = CONTROLLERS
                .try_with(|all| all.borrow_mut().remove(&id))
                .ok()
                .flatten();
            drop(removed);
        }));
    }
}

impl fmt::Debug for PollBear {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PollBear")
            .field("id", &self.inner.id)
            .field("visible", &self.is_visible())
            .finish()
    }
}

impl PollBear {
    /// Attach to a host window. Nothing is shown until [`PollBear::show`].
    ///
    /// Must be called on the UI thread. Accepts unsized handles too, because
    /// some toolkits (iced) only hand out a `&dyn` window.
    pub fn attach<W: HasWindowHandle + ?Sized>(window: &W) -> Result<Self, Error> {
        let raw = window.window_handle()?.as_raw();
        // SAFETY: the handle was just borrowed from a live window.
        unsafe { Self::attach_raw(raw) }
    }

    /// Attach using a raw handle. Must be called on the UI thread.
    ///
    /// # Safety
    /// The handle must point at a live window (an `NSView` on macOS, an `HWND`
    /// on Windows) that outlives this call.
    pub unsafe fn attach_raw(handle: RawWindowHandle) -> Result<Self, Error> {
        let visible = Arc::new(AtomicBool::new(false));
        let panel = platform::Panel::attach(handle)?;
        let ui = panel.ui_thread();
        let controller = Controller::new(panel, visible.clone());
        controller.surface().connect(Rc::downgrade(&controller));

        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        CONTROLLERS.with(|all| all.borrow_mut().insert(id, controller));
        Ok(Self {
            inner: Arc::new(Handle { id, ui, visible }),
        })
    }

    /// Show a card now, in the bottom-right corner of the host window. It
    /// replaces any card already up.
    pub fn show(&self, survey: Survey) {
        self.on_ui(move |controller| controller.show(survey));
    }

    /// Show a survey that came from a [`Source`], by its id. An unknown id
    /// does nothing.
    pub fn show_id(&self, id: impl Into<String>) {
        let id = id.into();
        self.on_ui(move |controller| {
            if !controller.show_id(&id) && cfg!(debug_assertions) {
                eprintln!("pollbear: no survey with id {id:?}");
            }
        });
    }

    /// Take the card away.
    pub fn hide(&self) {
        self.on_ui(|controller| controller.hide());
    }

    /// Whether a card is up right now. Called off the UI thread this can lag
    /// a `show` or `hide` made a moment earlier, which has to travel to the
    /// UI thread first.
    pub fn is_visible(&self) -> bool {
        self.inner.visible.load(Ordering::SeqCst)
    }

    /// Call `f` on the UI thread whenever someone answers or dismisses a
    /// card. It must return quickly.
    pub fn on_event(&self, f: impl FnMut(&Event) + Send + 'static) {
        self.add_sink(Callback(f));
    }

    /// Send every answer and dismissal to `sink` as well.
    pub fn add_sink(&self, sink: impl Sink) {
        let sink: Box<dyn Sink> = Box::new(sink);
        self.on_ui(move |controller| controller.add_sink(sink));
    }

    /// Make a source's surveys available to [`PollBear::show_id`]. The source
    /// is read once, now; a survey whose id is already known is replaced.
    pub fn add_source(&self, source: impl Source) {
        let surveys = source.surveys();
        self.on_ui(move |controller| controller.add_surveys(surveys));
    }

    /// True when the `POLLBEAR_SELFTEST` environment variable is set.
    #[cfg(feature = "selftest")]
    #[doc(hidden)]
    pub fn selftest_requested() -> bool {
        std::env::var_os("POLLBEAR_SELFTEST").is_some()
    }

    /// Run the scripted checks against this window, print a JSON report, and
    /// exit the process. `host` names the host in the report.
    #[cfg(feature = "selftest")]
    #[doc(hidden)]
    pub fn run_selftest(&self, host: &str) {
        let handle = self.clone();
        let host = host.to_owned();
        self.on_ui(move |controller| selftest::run(controller.clone(), handle, host));
    }

    /// Run `f` with this handle's controller on the UI thread: at once if
    /// already there, otherwise as soon as the UI thread gets to it. If the
    /// card is already gone, `f` is dropped unrun.
    fn on_ui(&self, f: impl FnOnce(&Rc<Controller>) + Send + 'static) {
        let id = self.inner.id;
        self.inner.ui.run(Box::new(move || {
            // Clone the Rc out so the map is not borrowed while `f` runs;
            // `f` may reach back into it (by dropping a handle, say).
            let controller = CONTROLLERS
                .try_with(|all| all.borrow().get(&id).cloned())
                .ok()
                .flatten();
            if let Some(controller) = controller {
                f(&controller);
            }
        }));
    }
}

/// Adapts a closure to [`Sink`].
struct Callback<F>(F);

impl<F: FnMut(&Event) + Send + 'static> Sink for Callback<F> {
    fn event(&mut self, event: &Event) {
        (self.0)(event);
    }
}

/// A point-in-time reading of the host window and the card, for the self-test.
#[cfg(feature = "selftest")]
#[derive(Clone, Debug, Default)]
pub(crate) struct Snapshot {
    /// Host anchor rectangle: x, y, width, height in the platform's screen units.
    pub host: [f64; 4],
    pub panel: [f64; 4],
    pub panel_visible: bool,
    /// The card's corner sits where the layout says it should.
    pub pinned: bool,
    /// The card belongs to the host window (child or owned window).
    pub attached: bool,
    pub host_has_focus: bool,
    pub panel_has_focus: bool,
    pub app_active: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn the_handle_can_cross_threads() {
        assert_send_sync::<PollBear>();
    }
}
