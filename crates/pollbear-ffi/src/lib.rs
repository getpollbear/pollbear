//! C interface to PollBear. See `include/pollbear.h`.
//!
//! The attach functions must be called on the UI thread (the main thread on
//! macOS). Everything else may be called from any thread. No function here
//! lets a Rust panic cross into the caller.

use std::ffi::{CStr, CString, c_char, c_void};
use std::num::NonZeroIsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
#[cfg(feature = "http")]
use std::sync::Mutex;
use std::time::Duration;

use pollbear::{AnswerValue, App, Event, Limits, PollBear, Rule, Survey};
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, Win32WindowHandle};

/// Opaque handle to a card attached to one host window.
pub struct PollBearPanel {
    bear: PollBear,
    /// Set by `pollbear_set_app`, for the functions that send answers.
    #[cfg(feature = "http")]
    app: Mutex<Option<App>>,
}

pub const POLLBEAR_ANSWERED: i32 = 0;
pub const POLLBEAR_DISMISSED: i32 = 1;
pub const POLLBEAR_SHOWN: i32 = 2;

/// Called on the UI thread. `event` is `POLLBEAR_SHOWN` or
/// `POLLBEAR_DISMISSED` (both with index -1), or `POLLBEAR_ANSWERED` (with
/// the option's index). `survey_id` is only valid for the duration of the
/// call.
pub type PollBearCallback = Option<
    unsafe extern "C" fn(event: i32, survey_id: *const c_char, index: i32, context: *mut c_void),
>;

/// When a survey may be asked on its own. Every field may be left at zero,
/// which means: from the first time the event happens, straight away, every
/// time it is allowed, and once per install.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PollBearRule {
    /// Not before the event has happened this many times. 0 and 1 both mean
    /// the first time.
    pub from_nth: u32,
    /// Not until PollBear has been part of this install for this long.
    pub installed_for_seconds: u64,
    /// Wait this long after the event before the card appears.
    pub delay_ms: u64,
    /// Ask only some of the time: a probability between 0 and 1. Anything
    /// else, zero included, means always.
    pub chance: f64,
    /// Let the survey come back this long after it was last shown. 0 means
    /// it is asked once per install.
    pub again_after_seconds: u64,
    /// With `again_after_seconds`: only come back if it was never answered.
    pub again_only_if_unanswered: bool,
}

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
        Ok(bear) => Box::into_raw(Box::new(PollBearPanel {
            bear,
            #[cfg(feature = "http")]
            app: Mutex::new(None),
        })),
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

/// The labels of a row of answers. Null entries are left out.
///
/// # Safety
/// `options` must be null (with `count` zero) or hold `count` entries, each
/// null or NUL-terminated.
unsafe fn labels_from(options: *const *const c_char, count: usize) -> Option<Vec<String>> {
    if options.is_null() {
        return (count == 0).then(Vec::new);
    }
    Some(
        (0..count)
            // SAFETY: per this function's contract.
            .filter_map(|i| unsafe { string_from(*options.add(i)) })
            .collect(),
    )
}

/// A choice survey from C strings.
///
/// # Safety
/// As [`string_from`] and [`labels_from`].
unsafe fn survey_from(
    survey_id: *const c_char,
    question: *const c_char,
    options: *const *const c_char,
    option_count: usize,
) -> Option<Survey> {
    // SAFETY: per this function's contract.
    let (survey_id, question, labels) = unsafe {
        (
            string_from(survey_id)?,
            string_from(question)?,
            labels_from(options, option_count)?,
        )
    };
    Some(Survey::choice(survey_id, question, labels))
}

/// The rule for `event` with the settings in `options`, if any were given.
fn rule_from(event: String, options: Option<&PollBearRule>) -> Rule {
    let rule = Rule::on(event);
    let Some(options) = options else {
        return rule;
    };
    let mut rule = rule
        .from_nth(u64::from(options.from_nth))
        .installed_for(Duration::from_secs(options.installed_for_seconds))
        .delay(Duration::from_millis(options.delay_ms));
    // Zero is what an untouched struct holds, so it has to mean "always".
    if options.chance > 0.0 && options.chance < 1.0 {
        rule = rule.chance(options.chance);
    }
    if options.again_after_seconds > 0 {
        let wait = Duration::from_secs(options.again_after_seconds);
        rule = if options.again_only_if_unanswered {
            rule.until_answered(wait)
        } else {
            rule.repeat_every(wait)
        };
    }
    rule
}

/// The app named `id`, keeping its files in `storage_dir` if one is given.
fn app_from(id: String, version: String, storage_dir: Option<String>) -> App {
    let app = App::new(id, version);
    match storage_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => app.storage_dir(dir),
        None => app,
    }
}

/// The event code and option index the C callback gets for `event`, or
/// `None` for an event this interface has no code for yet.
fn code_for(event: &Event) -> Option<(i32, i32)> {
    match event {
        Event::Shown { .. } => Some((POLLBEAR_SHOWN, -1)),
        Event::Answered(answer) => match &answer.value {
            AnswerValue::Choice { index, .. } => Some((POLLBEAR_ANSWERED, *index as i32)),
            _ => None,
        },
        Event::Dismissed { .. } => Some((POLLBEAR_DISMISSED, -1)),
        _ => None,
    }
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

/// Say which app this is. `app_id` names it and `app_version` is stored with
/// every answer. From here on PollBear remembers across runs what has
/// happened and what it has asked. Call it once, right after attaching.
///
/// `storage_dir` is the folder PollBear keeps its files in. Pass null for
/// `<the user's app data folder>/<app_id>/pollbear`.
///
/// Returns false if the folder cannot be used. Then no rule asks anything
/// (asking again on every run would be worse than not asking);
/// `pollbear_show` still works.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// The strings must be null or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_set_app(
    panel: *mut PollBearPanel,
    app_id: *const c_char,
    app_version: *const c_char,
    storage_dir: *const c_char,
) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return false;
        };
        // SAFETY: per this function's contract.
        let (Some(id), Some(version)) = (unsafe { string_from(app_id) }, unsafe {
            string_from(app_version)
        }) else {
            return false;
        };
        let app = app_from(
            id,
            version,
            // SAFETY: per this function's contract.
            unsafe { string_from(storage_dir) },
        );
        let remembered = match panel.bear.remember(&app) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("pollbear: cannot remember what has been asked: {e}");
                false
            }
        };
        #[cfg(feature = "http")]
        {
            *panel.app.lock().unwrap_or_else(|p| p.into_inner()) = Some(app);
        }
        remembered
    })
}

/// Call `callback` on the UI thread whenever a card is shown, answered or
/// dismissed. Each call adds a listener; none are replaced. It is never
/// called from inside one of your own calls into PollBear.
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
            let Some((kind, index)) = code_for(event) else {
                return;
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

/// Show a card now, with a row of one-click answers. No rule or limit is
/// consulted. The strings are copied before this returns.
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
        if let Some(survey) = unsafe { survey_from(survey_id, question, options, option_count) } {
            panel.bear.show(survey);
        }
    });
}

/// Add a survey that PollBear asks on its own: when `event` is tracked and
/// `rule` allows it. `rule` may be null for the defaults (from the first
/// time, once per install). A survey whose id is already known is replaced.
/// The strings are copied before this returns.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `survey_id`, `question`, `event` and each of the `option_count` entries
/// of `options` must be NUL-terminated UTF-8. `rule` must be null or point
/// at a `PollBearRule`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_add_survey(
    panel: *mut PollBearPanel,
    survey_id: *const c_char,
    question: *const c_char,
    options: *const *const c_char,
    option_count: usize,
    event: *const c_char,
    rule: *const PollBearRule,
) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return;
        };
        // SAFETY: per this function's contract.
        let (Some(survey), Some(event)) = (
            unsafe { survey_from(survey_id, question, options, option_count) },
            unsafe { string_from(event) },
        ) else {
            return;
        };
        // SAFETY: per this function's contract.
        let rule = rule_from(event, unsafe { rule.as_ref() });
        panel.bear.add_survey(survey.when(rule));
    });
}

/// Say that something just happened in the app. PollBear counts it and asks
/// a survey that was waiting for it, if this is a good moment.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `event` must be null or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_track(panel: *mut PollBearPanel, event: *const c_char) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return;
        };
        // SAFETY: per this function's contract.
        if let Some(event) = unsafe { string_from(event) } {
            panel.bear.track(event);
        }
    });
}

/// Say whether this is a bad moment for a card. Going quiet takes down the
/// card that is up; while quiet, no rule asks anything.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_set_quiet(panel: *mut PollBearPanel, quiet: bool) {
    guard((), || {
        // SAFETY: per this function's contract.
        if let Some(panel) = unsafe { panel.as_ref() } {
            panel.bear.set_quiet(quiet);
        }
    });
}

/// Set the least time between two cards, whichever surveys they are. It is
/// a week unless changed.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_set_gap(panel: *mut PollBearPanel, seconds: u64) {
    guard((), || {
        // SAFETY: per this function's contract.
        if let Some(panel) = unsafe { panel.as_ref() } {
            panel
                .bear
                .set_limits(Limits::default().gap(Duration::from_secs(seconds)));
        }
    });
}

/// Forget every count and everything that has been asked, as on a new
/// install.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_forget(panel: *mut PollBearPanel) {
    guard((), || {
        // SAFETY: per this function's contract.
        if let Some(panel) = unsafe { panel.as_ref() } {
            panel.bear.forget();
        }
    });
}

/// Whether a card is up right now.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_is_visible(panel: *mut PollBearPanel) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        unsafe { panel.as_ref() }.is_some_and(|panel| panel.bear.is_visible())
    })
}

/// Start sending with `builder`, reporting problems on standard error.
#[cfg(feature = "http")]
fn send_with(panel: &PollBearPanel, builder: pollbear::http::Builder) -> bool {
    let app = panel.app.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let Some(app) = app else {
        eprintln!("pollbear: call pollbear_set_app before sending answers");
        return false;
    };
    match builder
        .on_error(|error| eprintln!("pollbear: {error}"))
        .start(&app)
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

/// Send a row to a table in a Supabase project each time a card is shown,
/// answered or dismissed. The table must exist first: see
/// `supabase/setup.sql`. Rows are queued on disk and sent in the
/// background, so an answer given offline goes out later.
/// Call `pollbear_set_app` first. Returns false if the queue could not be
/// set up.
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
) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return false;
        };
        // SAFETY: per this function's contract.
        let (Some(url), Some(key)) = (unsafe { string_from(project_url) }, unsafe {
            string_from(publishable_key)
        }) else {
            return false;
        };
        send_with(panel, pollbear::http::supabase(url, key))
    })
}

/// Send the same rows as a JSON `POST` to `url`. Queued and retried like
/// `pollbear_send_to_supabase`. Call `pollbear_set_app` first.
/// Returns false if the queue could not be set up.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `url` must be null or NUL-terminated UTF-8.
#[cfg(feature = "http")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_send_to_webhook(
    panel: *mut PollBearPanel,
    url: *const c_char,
) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return false;
        };
        // SAFETY: per this function's contract.
        let Some(url) = (unsafe { string_from(url) }) else {
            return false;
        };
        send_with(panel, pollbear::http::webhook(url))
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

#[cfg(test)]
mod tests {
    use super::*;
    use pollbear::days;

    fn c(text: &str) -> CString {
        CString::new(text).unwrap()
    }

    #[test]
    fn an_untouched_rule_is_the_default_rule() {
        let untouched = PollBearRule::default();
        assert_eq!(
            rule_from("export".to_owned(), Some(&untouched)),
            Rule::on("export")
        );
        assert_eq!(rule_from("export".to_owned(), None), Rule::on("export"));
    }

    #[test]
    fn every_field_of_a_rule_carries_over() {
        let options = PollBearRule {
            from_nth: 3,
            installed_for_seconds: 14 * 86_400,
            delay_ms: 1_500,
            chance: 0.25,
            again_after_seconds: 90 * 86_400,
            again_only_if_unanswered: false,
        };
        assert_eq!(
            rule_from("export".to_owned(), Some(&options)),
            Rule::on("export")
                .from_nth(3)
                .installed_for(days(14))
                .delay(Duration::from_millis(1_500))
                .chance(0.25)
                .repeat_every(days(90))
        );

        let unanswered = PollBearRule {
            again_after_seconds: 7 * 86_400,
            again_only_if_unanswered: true,
            ..PollBearRule::default()
        };
        assert_eq!(
            rule_from("export".to_owned(), Some(&unanswered)),
            Rule::on("export").until_answered(days(7))
        );
    }

    #[test]
    fn a_chance_outside_zero_to_one_means_always() {
        for chance in [0.0, 1.0, -0.5, 7.0, f64::NAN] {
            let options = PollBearRule {
                chance,
                ..PollBearRule::default()
            };
            assert_eq!(
                rule_from("export".to_owned(), Some(&options)),
                Rule::on("export"),
                "chance {chance}"
            );
        }
    }

    #[test]
    fn without_a_wait_the_unanswered_flag_changes_nothing() {
        let options = PollBearRule {
            again_only_if_unanswered: true,
            ..PollBearRule::default()
        };
        assert_eq!(
            rule_from("export".to_owned(), Some(&options)),
            Rule::on("export")
        );
    }

    #[test]
    fn an_app_keeps_its_files_where_it_is_told_to() {
        // `App` does not show its folder, but its debug form does.
        let given = app_from(
            "a".to_owned(),
            "1".to_owned(),
            Some("/tmp/notes".to_owned()),
        );
        assert!(format!("{given:?}").contains("/tmp/notes"));
        for unset in [None, Some(String::new())] {
            let default = app_from("a".to_owned(), "1".to_owned(), unset);
            assert!(format!("{default:?}").contains("storage_dir: None"));
        }
    }

    #[test]
    fn each_event_has_a_code_for_the_callback() {
        use pollbear::Answer;
        use std::time::SystemTime;

        let shown = Event::Shown {
            survey_id: "s".to_owned(),
        };
        assert_eq!(code_for(&shown), Some((POLLBEAR_SHOWN, -1)));
        let dismissed = Event::Dismissed {
            survey_id: "s".to_owned(),
        };
        assert_eq!(code_for(&dismissed), Some((POLLBEAR_DISMISSED, -1)));

        let second_option = AnswerValue::Choice {
            index: 1,
            label: "Good".to_owned(),
        };
        let answered = Event::Answered(Answer::new("s", "q1", second_option, SystemTime::now()));
        assert_eq!(code_for(&answered), Some((POLLBEAR_ANSWERED, 1)));
    }

    #[test]
    fn a_survey_is_built_from_c_strings() {
        let (id, question) = (c("export-quality"), c("How was that export?"));
        let (bad, good) = (c("Bad"), c("Good"));
        // A null entry in the middle is left out rather than read.
        let options = [bad.as_ptr(), std::ptr::null(), good.as_ptr()];
        // SAFETY: every pointer is null or a live C string, and the count
        // matches the array.
        let survey = unsafe {
            survey_from(
                id.as_ptr(),
                question.as_ptr(),
                options.as_ptr(),
                options.len(),
            )
        };
        assert_eq!(
            survey,
            Some(Survey::choice(
                "export-quality",
                "How was that export?",
                ["Bad", "Good"]
            ))
        );
    }

    #[test]
    fn missing_strings_make_no_survey() {
        let text = c("x");
        // SAFETY: every pointer is null or a live C string.
        unsafe {
            assert_eq!(
                survey_from(std::ptr::null(), text.as_ptr(), std::ptr::null(), 0),
                None
            );
            assert_eq!(
                survey_from(text.as_ptr(), std::ptr::null(), std::ptr::null(), 0),
                None
            );
            // A count with no array to go with it is refused, not read.
            assert_eq!(
                survey_from(text.as_ptr(), text.as_ptr(), std::ptr::null(), 3),
                None
            );
            // No options at all is allowed.
            assert!(survey_from(text.as_ptr(), text.as_ptr(), std::ptr::null(), 0).is_some());
        }
    }

    #[test]
    fn null_panels_are_ignored_everywhere() {
        let text = c("x");
        let null = std::ptr::null_mut();
        // SAFETY: a null panel is allowed by every function's contract.
        unsafe {
            assert!(!pollbear_set_app(
                null,
                text.as_ptr(),
                text.as_ptr(),
                std::ptr::null()
            ));
            pollbear_on_event(null, None, std::ptr::null_mut());
            pollbear_show(null, text.as_ptr(), text.as_ptr(), std::ptr::null(), 0);
            pollbear_add_survey(
                null,
                text.as_ptr(),
                text.as_ptr(),
                std::ptr::null(),
                0,
                text.as_ptr(),
                std::ptr::null(),
            );
            pollbear_track(null, text.as_ptr());
            pollbear_set_quiet(null, true);
            pollbear_set_gap(null, 0);
            pollbear_forget(null);
            assert!(!pollbear_is_visible(null));
            pollbear_hide(null);
            pollbear_free(null);
        }
    }
}
