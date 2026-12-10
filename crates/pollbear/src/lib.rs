//! PollBear: a tiny native survey card for desktop apps.
//!
//! This is the Phase 0 spike. It proves one thing: a small card, drawn in its
//! own native panel, can sit pinned to the bottom-right corner of a host
//! window without touching the host's UI toolkit and without taking focus.
//!
//! ```no_run
//! # fn demo(window: &impl raw_window_handle::HasWindowHandle) {
//! use pollbear::{Card, PollBear};
//!
//! let bear = PollBear::attach(window).expect("attach");
//! bear.show(
//!     Card::new("How was that export?", ["Bad", "Fine", "Good"]),
//!     |event| println!("{event:?}"),
//! );
//! # }
//! ```
//!
//! For now every call must happen on the UI thread (the main thread on macOS).

mod layout;
mod selftest;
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

use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle};

/// One question with a row of one-click answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub question: String,
    pub options: Vec<String>,
}

impl Card {
    pub fn new<Q, I, S>(question: Q, options: I) -> Self
    where
        Q: Into<String>,
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            question: question.into(),
            options: options.into_iter().map(Into::into).collect(),
        }
    }
}

/// What the person did with the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// They picked the option at `index`.
    Answered { index: usize, label: String },
    /// They closed the card without answering.
    Dismissed,
}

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

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

/// A survey card attached to one host window.
///
/// Dropping it removes the card.
pub struct PollBear {
    panel: platform::Panel,
}

impl PollBear {
    /// Attach to a host window. Nothing is shown until [`PollBear::show`].
    ///
    /// Accepts unsized handles too, because some toolkits (iced) only hand
    /// out a `&dyn` window.
    pub fn attach<W: HasWindowHandle + ?Sized>(window: &W) -> Result<Self, Error> {
        let raw = window.window_handle()?.as_raw();
        // SAFETY: the handle was just borrowed from a live window.
        unsafe { Self::attach_raw(raw) }
    }

    /// Attach using a raw handle.
    ///
    /// # Safety
    /// The handle must point at a live window (an `NSView` on macOS, an `HWND`
    /// on Windows) that outlives this call.
    pub unsafe fn attach_raw(handle: RawWindowHandle) -> Result<Self, Error> {
        Ok(Self {
            panel: platform::Panel::attach(handle)?,
        })
    }

    /// Show a card in the bottom-right corner of the host window.
    ///
    /// `on_event` is called on the UI thread when the person answers or
    /// dismisses. Showing a new card replaces the current one.
    pub fn show(&self, card: Card, on_event: impl FnMut(Event) + 'static) {
        self.panel.show(card, Box::new(on_event));
    }

    /// Take the card away.
    pub fn hide(&self) {
        self.panel.hide();
    }

    pub fn is_visible(&self) -> bool {
        self.panel.is_visible()
    }

    /// True when the `POLLBEAR_SELFTEST` environment variable is set.
    #[doc(hidden)]
    pub fn selftest_requested() -> bool {
        std::env::var_os("POLLBEAR_SELFTEST").is_some()
    }

    /// Run the scripted spike checks against this window, print a JSON
    /// report, and exit the process. `host` names the host in the report.
    #[doc(hidden)]
    pub fn run_selftest(&self, host: &str) {
        selftest::run(self.panel.clone(), host.to_owned());
    }
}

/// A point-in-time reading of the host window and the card, for the self-test.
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
