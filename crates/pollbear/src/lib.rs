//! PollBear: a tiny native survey card for desktop apps.
//!
//! A small card, drawn in its own native panel, sits pinned to the
//! bottom-right corner of a host window. It does not use the host's UI
//! toolkit, and it takes the keyboard only when the person puts it in the
//! text box of a follow-up, by a click or with a screen reader.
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
//!
//! # What it can ask
//!
//! A [`Survey`] is one question answered with one click: a few choices, or
//! a score. A [`FollowUp`] asks one more thing, answered in a few typed
//! words, of whoever gave the answers you name.
//!
//! ```
//! use pollbear::{FollowUp, Survey};
//!
//! let recommend = Survey::score("recommend", "How likely are you to recommend Editor?", 0, 10)
//!     .labels("Not likely", "Very likely")
//!     .follow_up(FollowUp::text("What is the main reason?").after_score_at_most(6));
//! # assert!(recommend.follow_up.is_some());
//! ```
//!
//! The first answer is reported as soon as it is clicked. What is typed
//! into the follow-up arrives as a second [`Event::Answered`], whose
//! [`AnswerValue`] is `Text`.
//!
//! # In another language
//!
//! The question is yours, in whatever language you write it. The card's own
//! few words (Skip, Send, the thank-you) are in English until you say
//! otherwise, with [`PollBear::set_language`] for a language that comes
//! built in or [`PollBear::set_words`] for [`Words`] of your own.
//!
//! # Letting PollBear pick the moment
//!
//! Give a survey a [`Rule`] and tell PollBear what happens in the app. It
//! asks when the rule allows, never more often than its [`Limits`] permit,
//! and never while the app has asked for quiet.
//!
//! ```no_run
//! # fn demo(bear: &pollbear::PollBear) -> std::io::Result<()> {
//! use pollbear::{App, Rule, Survey};
//!
//! // Once, at startup: remember across runs what has been asked.
//! bear.remember(&App::new("com.example.editor", env!("CARGO_PKG_VERSION")))?;
//! bear.add_survey(
//!     Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"])
//!         .when(Rule::on("export-finished").from_nth(3)),
//! );
//!
//! // Wherever it happens, from any thread.
//! bear.track("export-finished");
//!
//! // While a card would be in the way.
//! bear.set_quiet(true);
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

mod app;
mod clock;
mod controller;
#[cfg(any(windows, test))]
mod frame;
mod guard;
#[cfg(feature = "http")]
pub mod http;
#[cfg(any(windows, test))]
mod inbox;
#[cfg(any(feature = "http", feature = "selftest"))]
mod json;
mod layout;
mod memory;
mod paint;
#[cfg(any(all(windows, feature = "selftest"), test))]
mod png;
mod random;
mod rules;
#[cfg(feature = "selftest")]
mod selftest;
mod survey;
#[cfg(test)]
mod testing;
mod theme;
mod words;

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
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::{fmt, io};

use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle};

pub use app::App;
use controller::{Controller, Flags};
pub use rules::{Limits, Rule, days};
pub use survey::{
    After, Answer, AnswerValue, Event, FollowUp, Question, QuestionKind, Sink, Source, Survey,
};
pub use words::Words;

/// Why PollBear could not attach to a window.
///
/// More reasons may be added, so a `match` on this needs a `_` arm.
#[derive(Debug)]
#[non_exhaustive]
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
    flags: Arc<Flags>,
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
            .field("quiet", &self.is_quiet())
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
        let flags = Arc::new(Flags::default());
        let panel = platform::Panel::attach(handle)?;
        let ui = panel.ui_thread();
        let controller = Controller::new(panel, flags.clone());
        controller.surface().connect(Rc::downgrade(&controller));

        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        CONTROLLERS.with(|all| all.borrow_mut().insert(id, controller));
        Ok(Self {
            inner: Arc::new(Handle { id, ui, flags }),
        })
    }

    /// Show a card now, in the bottom-right corner of the host window. It
    /// replaces any card already up.
    ///
    /// This is the direct way: no [`Rule`], no [`Limits`], and it works
    /// while quiet. The card is still remembered, so the limits count it
    /// when a rule next wants to ask.
    pub fn show(&self, survey: Survey) {
        self.on_ui(move |controller| controller.show(survey));
    }

    /// Show a survey that was added earlier, by its id, as [`PollBear::show`]
    /// would. An unknown id does nothing.
    pub fn show_id(&self, id: impl Into<String>) {
        let id = id.into();
        self.on_ui(move |controller| {
            if !controller.show_id(&id) && cfg!(debug_assertions) {
                eprintln!("pollbear: no survey with id {id:?}");
            }
        });
    }

    /// Take the card away. A card that a rule asked for and that is still
    /// waiting out its delay is called off too.
    pub fn hide(&self) {
        self.on_ui(|controller| controller.hide());
    }

    /// Whether a card is up right now. Called off the UI thread this can lag
    /// a `show` or `hide` made a moment earlier, which has to travel to the
    /// UI thread first.
    pub fn is_visible(&self) -> bool {
        self.inner.flags.visible.load(Ordering::SeqCst)
    }

    /// Add a survey. If it has a [`Rule`] (see [`Survey::when`]), PollBear
    /// asks it when the rule allows; either way it can be shown with
    /// [`PollBear::show_id`]. A survey whose id is already known is replaced.
    pub fn add_survey(&self, survey: Survey) {
        self.on_ui(move |controller| controller.add_surveys(vec![survey]));
    }

    /// Say that something just happened in the app, by a name of your own.
    ///
    /// PollBear counts it and, if a survey's [`Rule`] was waiting for it and
    /// this is a good moment, asks that survey. One event asks at most one
    /// survey: the first added whose rule allows it. Events are counted even
    /// when no survey is waiting for them, so a rule added in a later
    /// version starts with the history already there.
    ///
    /// To see why a card did or did not appear, run a debug build or set the
    /// `POLLBEAR_DEBUG` environment variable: each decision is explained on
    /// standard error.
    pub fn track(&self, event: impl Into<String>) {
        let event = event.into();
        // Note the time here, where it happened, not when the UI thread
        // gets to it.
        let now = clock::now_ms();
        self.on_ui(move |controller| controller.track(&event, now));
    }

    /// Say whether this is a bad moment for a card: during a recording, a
    /// presentation, or anything the person should not be pulled out of.
    ///
    /// Going quiet takes down the card that is up and calls off one that is
    /// on its way. While quiet, no rule asks anything; events are still
    /// counted, but nothing is saved up to be asked afterwards.
    /// [`PollBear::show`] still shows a card while quiet.
    pub fn set_quiet(&self, quiet: bool) {
        // Set here so that it holds from this instant, whichever thread
        // this is. The UI thread only has to take the card down.
        self.inner.flags.quiet.store(quiet, Ordering::SeqCst);
        if quiet {
            self.on_ui(|controller| controller.hide());
        }
    }

    /// Whether the app has asked for quiet.
    pub fn is_quiet(&self) -> bool {
        self.inner.flags.quiet.load(Ordering::SeqCst)
    }

    /// Change the limits that hold for every survey together. The default
    /// is at most one card a week.
    pub fn set_limits(&self, limits: Limits) {
        self.on_ui(move |controller| controller.set_limits(limits));
    }

    /// Put the card's own words (the Skip and Send of a follow-up, the
    /// thank-you, and what a screen reader calls the card and its close
    /// button) in a language that comes built in. `tag` names it the way
    /// operating systems do: `"de"`, `"pt-BR"`, `"zh-Hant"`.
    ///
    /// Returns false, and changes nothing, if that language does not come
    /// built in; see [`Words::languages`] for the ones that do.
    ///
    /// A card is in English until this is called. PollBear does not go by
    /// the computer's language: the question is yours, and only you know
    /// what language you wrote it in.
    ///
    /// ```no_run
    /// # fn demo(bear: &pollbear::PollBear) {
    /// use pollbear::Survey;
    ///
    /// bear.set_language("de");
    /// bear.show(Survey::choice(
    ///     "export-quality",
    ///     "Wie war der Export?",
    ///     ["Schlecht", "Okay", "Gut"],
    /// ));
    /// # }
    /// ```
    pub fn set_language(&self, tag: &str) -> bool {
        match Words::for_language(tag) {
            Some(words) => {
                self.set_words(words);
                true
            }
            None => false,
        }
    }

    /// Replace the card's own words: with a built-in language's, with your
    /// own, or with a mix. A card that is up changes at once.
    ///
    /// ```no_run
    /// # fn demo(bear: &pollbear::PollBear) {
    /// use pollbear::Words;
    ///
    /// bear.set_words(Words::english().skip("Not now").thanks("Thank you!"));
    /// # }
    /// ```
    pub fn set_words(&self, words: Words) {
        self.on_ui(move |controller| controller.set_words(words));
    }

    /// Remember across runs what has happened and what has been asked, in
    /// the app's folder (see [`App::storage_dir`]). Call it once, at
    /// startup, before the first [`PollBear::track`].
    ///
    /// Without this, PollBear remembers only until the app quits, and a
    /// survey meant to be asked once comes back on the next run.
    ///
    /// If the folder cannot be used this returns the error, and from then
    /// on no rule asks anything: asking again on every run would be worse
    /// than not asking. [`PollBear::show`] still works.
    pub fn remember(&self, app: &App) -> io::Result<()> {
        let opened = app
            .dir()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "no data folder found for this app; pass one with App::storage_dir",
                )
            })
            .and_then(|dir| memory::Store::open(&dir, clock::now_ms()));
        match opened {
            Ok((store, memory)) => {
                self.on_ui(move |controller| controller.use_store(store, memory));
                Ok(())
            }
            Err(e) => {
                self.on_ui(|controller| controller.memory_failed());
                Err(e)
            }
        }
    }

    /// Forget every count and everything that has been asked, as on a new
    /// install. Useful while developing, or behind a reset in your settings.
    pub fn forget(&self) {
        self.on_ui(|controller| controller.forget());
    }

    /// Call `f` on the UI thread whenever a card is shown, answered or
    /// dismissed. It must return quickly.
    pub fn on_event(&self, f: impl FnMut(&Event) + Send + 'static) {
        self.add_sink(Callback(f));
    }

    /// Tell `sink` as well whenever a card is shown, answered or dismissed.
    pub fn add_sink(&self, sink: impl Sink) {
        let sink: Box<dyn Sink> = Box::new(sink);
        self.on_ui(move |controller| controller.add_sink(sink));
    }

    /// Add every survey from a source, as [`PollBear::add_survey`] would. The
    /// source is read once, now.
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

/// Whether to explain decisions on standard error: always in a debug build,
/// and in any build when `POLLBEAR_DEBUG` is set.
fn verbose() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cfg!(debug_assertions) || std::env::var_os("POLLBEAR_DEBUG").is_some())
}

/// Tell the developer something, if they are listening.
pub(crate) fn note(message: fmt::Arguments<'_>) {
    if verbose() {
        eprintln!("pollbear: {message}");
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
