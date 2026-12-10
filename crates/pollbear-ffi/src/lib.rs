//! C interface to PollBear. See `include/pollbear.h`.
//!
//! The attach functions must be called on the UI thread (the main thread on
//! macOS). Everything else may be called from any thread. No function here
//! lets a Rust panic cross into the caller.

use std::ffi::{CStr, CString, c_char, c_void};
use std::num::NonZeroIsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

use pollbear::{AnswerValue, Event, PollBear, Survey};
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, Win32WindowHandle};

/// Opaque handle to a card attached to one host window.
pub struct PollBearPanel {
    bear: PollBear,
}

pub const POLLBEAR_ANSWERED: i32 = 0;
pub const POLLBEAR_DISMISSED: i32 = 1;

/// Called on the UI thread. `event` is `POLLBEAR_ANSWERED` (with the option's
/// index) or `POLLBEAR_DISMISSED` (with index -1). `survey_id` is only valid
/// for the duration of the call.
pub type PollBearCallback = Option<
    unsafe extern "C" fn(event: i32, survey_id: *const c_char, index: i32, context: *mut c_void),
>;

/// The host's context pointer, carried to the UI thread with its callback.
struct Context(*mut c_void);

// SAFETY: the pointer is never dereferenced here. It is only handed back to
// the host's own callback, on the UI thread, which is what the C interface
// promises.
unsafe impl Send for Context {}

impl Context {
    fn get(&self) -> *mut c_void {
        self.0
    }
}

/// Run `f`; if it panics, return `fallback` instead of unwinding into C.
fn guard<R>(fallback: R, f: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

fn into_handle(raw: RawWindowHandle) -> *mut PollBearPanel {
    // SAFETY: the callers below pass on their own callers' promise that the
    // handle points at a live window.
    match unsafe { PollBear::attach_raw(raw) } {
        Ok(bear) => Box::into_raw(Box::new(PollBearPanel { bear })),
        Err(e) => {
            eprintln!("pollbear: attach failed: {e}");
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `text` must be null or NUL-terminated.
unsafe fn string_from(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: per this function's contract.
    Some(
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// Attach to the window that contains `ns_view` (an `NSView *`). Call on the
/// main thread. Returns null on failure.
///
/// # Safety
/// `ns_view` must be null or a live `NSView`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_attach_ns_view(ns_view: *mut c_void) -> *mut PollBearPanel {
    guard(std::ptr::null_mut(), || match NonNull::new(ns_view) {
        Some(view) => into_handle(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))),
        None => std::ptr::null_mut(),
    })
}

/// Attach to a top-level window given its `HWND`. Call on the window's own
/// thread. Returns null on failure.
///
/// # Safety
/// `hwnd` must be null or a live window handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_attach_hwnd(hwnd: *mut c_void) -> *mut PollBearPanel {
    guard(std::ptr::null_mut(), || {
        match NonZeroIsize::new(hwnd as isize) {
            Some(hwnd) => into_handle(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))),
            None => std::ptr::null_mut(),
        }
    })
}

/// Call `callback` on the UI thread whenever someone answers or dismisses a
/// card. Each call adds a listener; none are replaced.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `context` is passed back to `callback` untouched and must stay valid for
/// as long as the panel exists.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_on_event(
    panel: *mut PollBearPanel,
    callback: PollBearCallback,
    context: *mut c_void,
) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return;
        };
        let Some(callback) = callback else {
            return;
        };
        let context = Context(context);
        panel.bear.on_event(move |event| {
            let (kind, index) = match event {
                Event::Answered(answer) => match &answer.value {
                    AnswerValue::Choice { index, .. } => (POLLBEAR_ANSWERED, *index as i32),
                    _ => return,
                },
                Event::Dismissed { .. } => (POLLBEAR_DISMISSED, -1),
                _ => return,
            };
            let Ok(survey_id) = CString::new(event.survey_id()) else {
                return;
            };
            // SAFETY: the host supplied this function pointer and context,
            // and this closure runs on the UI thread.
            unsafe { callback(kind, survey_id.as_ptr(), index, context.get()) };
        });
    });
}

/// Show a card with a row of one-click answers. The strings are copied
/// before this returns.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `survey_id`, `question` and each of the `option_count` entries of
/// `options` must be NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_show(
    panel: *mut PollBearPanel,
    survey_id: *const c_char,
    question: *const c_char,
    options: *const *const c_char,
    option_count: usize,
) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return;
        };
        // SAFETY: per this function's contract.
        let (Some(survey_id), Some(question)) = (unsafe { string_from(survey_id) }, unsafe {
            string_from(question)
        }) else {
            return;
        };
        if options.is_null() && option_count > 0 {
            return;
        }
        let labels: Vec<String> = (0..option_count)
            // SAFETY: `options` holds `option_count` entries, each null or
            // NUL-terminated.
            .filter_map(|i| unsafe { string_from(*options.add(i)) })
            .collect();
        panel.bear.show(Survey::choice(survey_id, question, labels));
    });
}

/// Start sending with `builder`, reporting problems on standard error.
#[cfg(feature = "http")]
fn send_with(
    panel: &PollBearPanel,
    builder: pollbear::http::Builder,
    app: pollbear::http::App,
) -> bool {
    match builder
        .on_error(|error| eprintln!("pollbear: {error}"))
        .start(app)
    {
        Ok(sink) => {
            panel.bear.add_sink(sink);
            true
        }
        Err(e) => {
            eprintln!("pollbear: {e}");
            false
        }
    }
}

/// Send every answer and dismissal to a table in a Supabase project. The
/// table must exist first: see `supabase/setup.sql`. Answers are queued on
/// disk and sent in the background, so one given offline goes out later.
/// Returns false if the queue could not be set up.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// The strings must be null or NUL-terminated UTF-8.
#[cfg(feature = "http")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_send_to_supabase(
    panel: *mut PollBearPanel,
    project_url: *const c_char,
    publishable_key: *const c_char,
    app_id: *const c_char,
    app_version: *const c_char,
) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return false;
        };
        // SAFETY: per this function's contract.
        let strings = unsafe {
            (
                string_from(project_url),
                string_from(publishable_key),
                string_from(app_id),
                string_from(app_version),
            )
        };
        let (Some(url), Some(key), Some(id), Some(version)) = strings else {
            return false;
        };
        send_with(
            panel,
            pollbear::http::supabase(url, key),
            pollbear::http::App::new(id, version),
        )
    })
}

/// Send every answer and dismissal as a JSON `POST` to `url`. Queued and
/// retried like `pollbear_send_to_supabase`. Returns false if the queue
/// could not be set up.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// The strings must be null or NUL-terminated UTF-8.
#[cfg(feature = "http")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_send_to_webhook(
    panel: *mut PollBearPanel,
    url: *const c_char,
    app_id: *const c_char,
    app_version: *const c_char,
) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return false;
        };
        // SAFETY: per this function's contract.
        let strings = unsafe {
            (
                string_from(url),
                string_from(app_id),
                string_from(app_version),
            )
        };
        let (Some(url), Some(id), Some(version)) = strings else {
            return false;
        };
        send_with(
            panel,
            pollbear::http::webhook(url),
            pollbear::http::App::new(id, version),
        )
    })
}

/// Take the card away.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_hide(panel: *mut PollBearPanel) {
    guard((), || {
        // SAFETY: per this function's contract.
        if let Some(panel) = unsafe { panel.as_ref() } {
            panel.bear.hide();
        }
    });
}

/// Remove the card and release the handle.
///
/// # Safety
/// `panel` must be null or come from an attach function, and must not be used
/// again afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_free(panel: *mut PollBearPanel) {
    guard((), || {
        if !panel.is_null() {
            // SAFETY: per this function's contract; the pointer came from
            // Box::into_raw.
            drop(unsafe { Box::from_raw(panel) });
        }
    });
}

/// True when the `POLLBEAR_SELFTEST` environment variable is set.
#[cfg(feature = "selftest")]
#[unsafe(no_mangle)]
pub extern "C" fn pollbear_selftest_requested() -> bool {
    guard(false, PollBear::selftest_requested)
}

/// Run the scripted checks, print a JSON report, and exit the process.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `host` must be null or NUL-terminated UTF-8.
#[cfg(feature = "selftest")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_run_selftest(panel: *mut PollBearPanel, host: *const c_char) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return;
        };
        // SAFETY: per this function's contract.
        let host = unsafe { string_from(host) }.unwrap_or_else(|| "c".to_owned());
        panel.bear.run_selftest(&host);
    });
}
