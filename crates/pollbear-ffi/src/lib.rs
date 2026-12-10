//! C interface to PollBear. See `include/pollbear.h`.
//!
//! Every function must be called on the UI thread (the main thread on macOS).

use std::ffi::{CStr, c_char, c_void};
use std::num::NonZeroIsize;
use std::ptr::NonNull;

use pollbear::{Card, Event, PollBear};
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, Win32WindowHandle};

/// Opaque handle to a card attached to one host window.
pub struct PollBearPanel {
    bear: PollBear,
}

pub const POLLBEAR_ANSWERED: i32 = 0;
pub const POLLBEAR_DISMISSED: i32 = 1;

/// Called on the UI thread. `event` is `POLLBEAR_ANSWERED` (with the option's
/// index) or `POLLBEAR_DISMISSED` (with index -1).
pub type PollBearCallback =
    Option<unsafe extern "C" fn(event: i32, index: i32, context: *mut c_void)>;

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

/// Attach to the window that contains `ns_view` (an `NSView *`).
/// Returns null on failure.
///
/// # Safety
/// `ns_view` must be null or a live `NSView`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_attach_ns_view(ns_view: *mut c_void) -> *mut PollBearPanel {
    match NonNull::new(ns_view) {
        Some(view) => into_handle(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))),
        None => std::ptr::null_mut(),
    }
}

/// Attach to a top-level window given its `HWND`. Returns null on failure.
///
/// # Safety
/// `hwnd` must be null or a live window handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_attach_hwnd(hwnd: *mut c_void) -> *mut PollBearPanel {
    match NonZeroIsize::new(hwnd as isize) {
        Some(hwnd) => into_handle(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))),
        None => std::ptr::null_mut(),
    }
}

/// Show a card. The strings are copied before this returns.
///
/// # Safety
/// `panel` must come from an attach function and not be freed. `question` and
/// each of the `option_count` entries of `options` must be NUL-terminated
/// UTF-8. `context` is passed back to `callback` untouched and must stay
/// valid for as long as the card can call it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_show(
    panel: *mut PollBearPanel,
    question: *const c_char,
    options: *const *const c_char,
    option_count: usize,
    callback: PollBearCallback,
    context: *mut c_void,
) {
    // SAFETY: per this function's contract.
    let Some(panel) = (unsafe { panel.as_ref() }) else {
        return;
    };
    if question.is_null() || (options.is_null() && option_count > 0) {
        return;
    }
    // SAFETY: per this function's contract.
    let question = unsafe { CStr::from_ptr(question) }
        .to_string_lossy()
        .into_owned();
    let labels: Vec<String> = (0..option_count)
        .filter_map(|i| {
            // SAFETY: `options` holds `option_count` entries.
            let entry = unsafe { *options.add(i) };
            if entry.is_null() {
                None
            } else {
                // SAFETY: per this function's contract.
                Some(
                    unsafe { CStr::from_ptr(entry) }
                        .to_string_lossy()
                        .into_owned(),
                )
            }
        })
        .collect();

    panel.bear.show(Card::new(question, labels), move |event| {
        let Some(callback) = callback else {
            return;
        };
        let (kind, index) = match event {
            Event::Answered { index, .. } => (POLLBEAR_ANSWERED, index as i32),
            Event::Dismissed => (POLLBEAR_DISMISSED, -1),
        };
        // SAFETY: the host supplied this function pointer and context.
        unsafe { callback(kind, index, context) };
    });
}

/// Take the card away.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_hide(panel: *mut PollBearPanel) {
    // SAFETY: per this function's contract.
    if let Some(panel) = unsafe { panel.as_ref() } {
        panel.bear.hide();
    }
}

/// Remove the card and release the handle.
///
/// # Safety
/// `panel` must be null or come from an attach function, and must not be used
/// again afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_free(panel: *mut PollBearPanel) {
    if !panel.is_null() {
        // SAFETY: per this function's contract; the pointer came from Box::into_raw.
        drop(unsafe { Box::from_raw(panel) });
    }
}

/// True when the `POLLBEAR_SELFTEST` environment variable is set.
#[unsafe(no_mangle)]
pub extern "C" fn pollbear_selftest_requested() -> bool {
    PollBear::selftest_requested()
}

/// Run the scripted spike checks, print a JSON report, and exit the process.
///
/// # Safety
/// `panel` must come from an attach function and not be freed. `host` must be
/// null or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_run_selftest(panel: *mut PollBearPanel, host: *const c_char) {
    // SAFETY: per this function's contract.
    let Some(panel) = (unsafe { panel.as_ref() }) else {
        return;
    };
    let host = if host.is_null() {
        "c".to_owned()
    } else {
        // SAFETY: per this function's contract.
        unsafe { CStr::from_ptr(host) }
            .to_string_lossy()
            .into_owned()
    };
    panel.bear.run_selftest(&host);
}
