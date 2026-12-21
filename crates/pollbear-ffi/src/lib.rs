//! C interface to PollBear. See `include/pollbear.h`.
//!
//! The attach functions must be called on the UI thread (the main thread on
//! macOS). Everything else may be called from any thread. No function here
//! lets a Rust panic cross into the caller.

use std::ffi::{CStr, CString, c_char, c_void};
use std::num::NonZeroIsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::Duration;

use pollbear::{After, AnswerValue, App, Event, FollowUp, Limits, PollBear, Rule, Survey, Words};
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, Win32WindowHandle};

/// Opaque handle to a card attached to one host window.
pub struct PollBearPanel {
    bear: PollBear,
    /// The card's own words as last set through here, so that
    /// `pollbear_set_words` can change some of them and keep the rest.
    words: Mutex<Words>,
    /// Set by `pollbear_set_app`, for the functions that send answers.
    #[cfg(feature = "http")]
    app: Mutex<Option<App>>,
}

impl PollBearPanel {
    /// Change the card's own words and hand them to the card.
    fn change_words(&self, change: impl FnOnce(Words) -> Words) {
        if let Ok(mut words) = self.words.lock() {
            *words = change(words.clone());
            self.bear.set_words(words.clone());
        }
    }
}

/// A question for a card, being put together. Made by
/// `pollbear_survey_choice` or `pollbear_survey_score`, and released with
/// `pollbear_survey_free`.
pub struct PollBearSurvey {
    survey: Survey,
}

pub const POLLBEAR_ANSWERED: i32 = 0;
pub const POLLBEAR_DISMISSED: i32 = 1;
pub const POLLBEAR_SHOWN: i32 = 2;

/// Not an answer.
pub const POLLBEAR_ANSWER_NONE: i32 = 0;
/// One of the options was picked: `index` and `label` say which.
pub const POLLBEAR_ANSWER_CHOICE: i32 = 1;
/// A number was picked: `score` says which.
pub const POLLBEAR_ANSWER_SCORE: i32 = 2;
/// Words were typed into a follow-up: `text` holds them.
pub const POLLBEAR_ANSWER_TEXT: i32 = 3;

/// What happened to a card, as the callback sees it. The strings are only
/// valid for the duration of the call.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PollBearEvent {
    /// `POLLBEAR_SHOWN`, `POLLBEAR_ANSWERED` or `POLLBEAR_DISMISSED`.
    pub kind: i32,
    /// One of the `POLLBEAR_ANSWER_` values. `POLLBEAR_ANSWER_NONE` unless
    /// `kind` is `POLLBEAR_ANSWERED`.
    pub answer: i32,
    pub survey_id: *const c_char,
    /// An answer only: `"q1"` for the question, `"q2"` for its follow-up.
    /// Null otherwise.
    pub question_id: *const c_char,
    /// A choice only: which option, counting from 0. Otherwise -1.
    pub index: i32,
    /// A score only: the number that was picked. Otherwise -1.
    pub score: i32,
    /// A choice only: the words on the option. Null otherwise.
    pub label: *const c_char,
    /// Typed text only. Null otherwise.
    pub text: *const c_char,
}

/// Called on the UI thread, with an event that is only valid for the
/// duration of the call.
pub type PollBearCallback =
    Option<unsafe extern "C" fn(event: *const PollBearEvent, context: *mut c_void)>;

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
            words: Mutex::new(Words::english()),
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

/// `text` as a C string. A NUL in the middle would end it early, so any are
/// left out.
fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// Hand a finished survey to the caller.
fn into_survey_handle(survey: Option<Survey>) -> *mut PollBearSurvey {
    match survey {
        Some(survey) => Box::into_raw(Box::new(PollBearSurvey { survey })),
        None => std::ptr::null_mut(),
    }
}

/// An event with its strings copied, for as long as the callback runs.
#[derive(Debug, PartialEq, Eq)]
struct Told {
    kind: i32,
    answer: i32,
    survey_id: CString,
    question_id: Option<CString>,
    index: i32,
    score: i32,
    label: Option<CString>,
    text: Option<CString>,
}

impl Told {
    /// What the callback is told about `event`, or `None` for an event this
    /// interface has no way to describe yet.
    fn about(event: &Event) -> Option<Self> {
        let mut told = Told {
            kind: POLLBEAR_SHOWN,
            answer: POLLBEAR_ANSWER_NONE,
            survey_id: c_string(event.survey_id()),
            question_id: None,
            index: -1,
            score: -1,
            label: None,
            text: None,
        };
        match event {
            Event::Shown { .. } => {}
            Event::Dismissed { .. } => told.kind = POLLBEAR_DISMISSED,
            Event::Answered(answer) => {
                told.kind = POLLBEAR_ANSWERED;
                told.question_id = Some(c_string(&answer.question_id));
                match &answer.value {
                    AnswerValue::Choice { index, label } => {
                        told.answer = POLLBEAR_ANSWER_CHOICE;
                        told.index = i32::try_from(*index).unwrap_or(i32::MAX);
                        told.label = Some(c_string(label));
                    }
                    AnswerValue::Score { score } => {
                        told.answer = POLLBEAR_ANSWER_SCORE;
                        told.score = i32::try_from(*score).unwrap_or(i32::MAX);
                    }
                    AnswerValue::Text { text } => {
                        told.answer = POLLBEAR_ANSWER_TEXT;
                        told.text = Some(c_string(text));
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
        Some(told)
    }

    /// The same, laid out for C. It points into `self`.
    fn for_c(&self) -> PollBearEvent {
        let pointer =
            |text: &Option<CString>| text.as_ref().map_or(std::ptr::null(), |t| t.as_ptr());
        PollBearEvent {
            kind: self.kind,
            answer: self.answer,
            survey_id: self.survey_id.as_ptr(),
            question_id: pointer(&self.question_id),
            index: self.index,
            score: self.score,
            label: pointer(&self.label),
            text: pointer(&self.text),
        }
    }
}

/// `words` with each of `replacements` that was given put in: the card's
/// name, then close, skip, send and the thank-you. One that was not given,
/// or has nothing in it, leaves its word as it is.
fn words_with(words: Words, replacements: [Option<String>; 5]) -> Words {
    let [survey, close, skip, send, thanks] = replacements;
    let mut words = words;
    if let Some(word) = survey {
        words = words.survey(word);
    }
    if let Some(word) = close {
        words = words.close(word);
    }
    if let Some(word) = skip {
        words = words.skip(word);
    }
    if let Some(word) = send {
        words = words.send(word);
    }
    if let Some(word) = thanks {
        words = words.thanks(word);
    }
    words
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
            let Some(told) = Told::about(event) else {
                return;
            };
            let event = told.for_c();
            // SAFETY: the host supplied this function pointer and context,
            // and this closure runs on the UI thread. `event` points into
            // `told`, which outlives the call.
            unsafe { callback(&raw const event, context.get()) };
        });
    });
}

/// A question with one-click answers. Up to four short ones sit side by
/// side; more, or longer ones, are stacked. `survey_id` is your own stable
/// name for the question. The strings are copied before this returns.
///
/// Returns null if `survey_id` or `question` is null, or if `options` is
/// null with a count that is not zero. Release it with
/// `pollbear_survey_free`.
///
/// # Safety
/// `survey_id`, `question` and each of the `option_count` entries of
/// `options` must be null or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_choice(
    survey_id: *const c_char,
    question: *const c_char,
    options: *const *const c_char,
    option_count: usize,
) -> *mut PollBearSurvey {
    guard(std::ptr::null_mut(), || {
        // SAFETY: per this function's contract.
        let made = unsafe {
            match (
                string_from(survey_id),
                string_from(question),
                labels_from(options, option_count),
            ) {
                (Some(id), Some(question), Some(labels)) => {
                    Some(Survey::choice(id, question, labels))
                }
                _ => None,
            }
        };
        into_survey_handle(made)
    })
}

/// A question answered by picking a number from `min` to `max`: 0 to 10, or
/// 1 to 5. A range of more than eleven numbers is cut short at the top.
///
/// Returns null if `survey_id` or `question` is null. Release it with
/// `pollbear_survey_free`.
///
/// # Safety
/// `survey_id` and `question` must be null or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_score(
    survey_id: *const c_char,
    question: *const c_char,
    min: u32,
    max: u32,
) -> *mut PollBearSurvey {
    guard(std::ptr::null_mut(), || {
        // SAFETY: per this function's contract.
        let made = unsafe {
            match (string_from(survey_id), string_from(question)) {
                (Some(id), Some(question)) => Some(Survey::score(id, question, min, max)),
                _ => None,
            }
        };
        into_survey_handle(made)
    })
}

/// Put words under the two ends of a score: "Not likely" and "Very likely".
/// Either may be null for none. Does nothing to a survey that is not a
/// score.
///
/// # Safety
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed. The strings must be null or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_set_score_labels(
    survey: *mut PollBearSurvey,
    low: *const c_char,
    high: *const c_char,
) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(made) = (unsafe { survey.as_mut() }) else {
            return;
        };
        // SAFETY: per this function's contract.
        let (low, high) = unsafe { (string_from(low), string_from(high)) };
        made.survey.question = made
            .survey
            .question
            .clone()
            .labels(low.unwrap_or_default(), high.unwrap_or_default());
    });
}

/// Ask one more thing, answered in a few typed words, once the question is
/// answered. `placeholder` is shown in the box until something is typed and
/// may be null. A null `question` takes the follow-up away again.
///
/// The follow-up comes after any answer, unless one of the
/// `pollbear_survey_follow_up_after_` functions is called afterwards.
///
/// # Safety
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed. The strings must be null or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_set_follow_up(
    survey: *mut PollBearSurvey,
    question: *const c_char,
    placeholder: *const c_char,
) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(made) = (unsafe { survey.as_mut() }) else {
            return;
        };
        // SAFETY: per this function's contract.
        let (question, placeholder) = unsafe { (string_from(question), string_from(placeholder)) };
        made.survey.follow_up = question.map(|question| {
            let follow_up = FollowUp::text(question);
            match placeholder {
                Some(placeholder) => follow_up.placeholder(placeholder),
                None => follow_up,
            }
        });
    });
}

/// Say which answers bring the follow-up of `survey` up, if it has one.
///
/// # Safety
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed.
unsafe fn set_after(survey: *mut PollBearSurvey, after: After) {
    // SAFETY: per this function's contract.
    if let Some(made) = unsafe { survey.as_mut() }
        && let Some(follow_up) = made.survey.follow_up.as_mut()
    {
        follow_up.after = after;
    }
}

/// Ask the follow-up only after one of these options was picked, by
/// position, counting from 0. Call it after
/// `pollbear_survey_set_follow_up`.
///
/// # Safety
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed. `indexes` must be null (with `count` zero) or hold `count`
/// numbers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_follow_up_after_choices(
    survey: *mut PollBearSurvey,
    indexes: *const u32,
    count: usize,
) {
    guard((), || {
        if indexes.is_null() && count != 0 {
            return;
        }
        let options = (0..count)
            // SAFETY: per this function's contract.
            .map(|i| unsafe { *indexes.add(i) } as usize)
            .collect();
        // SAFETY: per this function's contract.
        unsafe { set_after(survey, After::Choices(options)) };
    });
}

/// Ask the follow-up only after a score of `score` or less. Call it after
/// `pollbear_survey_set_follow_up`.
///
/// # Safety
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_follow_up_after_score_at_most(
    survey: *mut PollBearSurvey,
    score: u32,
) {
    // SAFETY: per this function's contract.
    guard((), || unsafe {
        set_after(survey, After::ScoreAtMost(score))
    });
}

/// Ask the follow-up only after a score of `score` or more. Call it after
/// `pollbear_survey_set_follow_up`.
///
/// # Safety
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_follow_up_after_score_at_least(
    survey: *mut PollBearSurvey,
    score: u32,
) {
    // SAFETY: per this function's contract.
    guard((), || unsafe {
        set_after(survey, After::ScoreAtLeast(score))
    });
}

/// Release a survey. The cards and rules it was handed to keep their own
/// copies.
///
/// # Safety
/// `survey` must be null or come from a `pollbear_survey_` function, and
/// must not be used again afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_survey_free(survey: *mut PollBearSurvey) {
    guard((), || {
        if !survey.is_null() {
            // SAFETY: per this function's contract; the pointer came from
            // Box::into_raw.
            drop(unsafe { Box::from_raw(survey) });
        }
    });
}

/// Show `survey` on a card now. No rule or limit is consulted. The survey
/// is copied, so it can be freed or shown again afterwards.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_show(panel: *mut PollBearPanel, survey: *const PollBearSurvey) {
    guard((), || {
        // SAFETY: per this function's contract.
        if let (Some(panel), Some(made)) = (unsafe { panel.as_ref() }, unsafe { survey.as_ref() }) {
            panel.bear.show(made.survey.clone());
        }
    });
}

/// Add `survey` as one that PollBear asks on its own: when `event` is
/// tracked and `rule` allows it. `rule` may be null for the defaults (from
/// the first time, once per install). A survey whose id is already known is
/// replaced. The survey and the strings are copied before this returns.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `survey` must be null or come from a `pollbear_survey_` function and not
/// be freed. `event` must be null or NUL-terminated UTF-8. `rule` must be
/// null or point at a `PollBearRule`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_add_survey(
    panel: *mut PollBearPanel,
    survey: *const PollBearSurvey,
    event: *const c_char,
    rule: *const PollBearRule,
) {
    guard((), || {
        // SAFETY: per this function's contract.
        let (Some(panel), Some(made), Some(event)) = (
            unsafe { panel.as_ref() },
            unsafe { survey.as_ref() },
            unsafe { string_from(event) },
        ) else {
            return;
        };
        // SAFETY: per this function's contract.
        let rule = rule_from(event, unsafe { rule.as_ref() });
        panel.bear.add_survey(made.survey.clone().when(rule));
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

/// Put the card's own words (the Skip and Send of a follow-up, the
/// thank-you, and what a screen reader calls the card and its close button)
/// in a language that comes built in, named the way operating systems name
/// it: "de", "pt-BR", "zh-Hant". Returns false, and changes nothing, if
/// that language does not come built in. A card is in English until this is
/// called.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `tag` must be null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_set_language(
    panel: *mut PollBearPanel,
    tag: *const c_char,
) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        let (Some(panel), Some(tag)) = (unsafe { panel.as_ref() }, unsafe { string_from(tag) })
        else {
            return false;
        };
        match Words::for_language(&tag) {
            Some(words) => {
                panel.change_words(|_| words);
                true
            }
            None => false,
        }
    })
}

/// Replace any of the card's own words with words of yours. A null or empty
/// string leaves that word as it is.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// Each string must be null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_set_words(
    panel: *mut PollBearPanel,
    survey: *const c_char,
    close: *const c_char,
    skip: *const c_char,
    send: *const c_char,
    thanks: *const c_char,
) {
    guard((), || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return;
        };
        // SAFETY: per this function's contract.
        let replacements =
            [survey, close, skip, send, thanks].map(|word| unsafe { string_from(word) });
        panel.change_words(|words| words_with(words, replacements));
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

/// The headers to add to a webhook's requests: each name with the value at
/// the same place in the other array. `None` if a name or a value is
/// missing. A header that was quietly left out would not be noticed until
/// the server refused every row, and a refused row is dropped.
///
/// # Safety
/// `names` and `values` must each be null or hold `count` entries, each null
/// or NUL-terminated.
#[cfg(feature = "http")]
unsafe fn headers_from(
    names: *const *const c_char,
    values: *const *const c_char,
    count: usize,
) -> Option<Vec<(String, String)>> {
    if count == 0 {
        return Some(Vec::new());
    }
    if names.is_null() || values.is_null() {
        return None;
    }
    (0..count)
        .map(|i| {
            // SAFETY: per this function's contract.
            let (name, value) =
                unsafe { (string_from(*names.add(i)), string_from(*values.add(i))) };
            name.zip(value)
        })
        .collect()
}

/// Send a row to a table in a Supabase project each time a card is shown,
/// answered or dismissed. The table must exist first: see
/// `supabase/setup.sql`. Rows are queued on disk and sent in the
/// background, so an answer given offline goes out later.
/// Call `pollbear_set_app` first. Returns false if the queue could not be
/// set up, or if `project_url` does not start with `https://`.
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
///
/// `url` has to start with `https://`. Plain `http` is taken for this
/// machine alone (`localhost`, `127.0.0.1`), which is how a server is tried
/// out. A redirect is not followed: the row is dropped, and standard error
/// says so.
///
/// Returns false if the queue could not be set up, or if `url` is not such
/// an address.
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

/// Send the same rows as a JSON `POST` to `url`, with headers of your own
/// added to every request: a key the server asks for, say. Queued and
/// retried like `pollbear_send_to_webhook`. Call `pollbear_set_app` first.
///
/// `header_names` and `header_values` each hold `header_count` strings, and
/// a name goes with the value at the same place. They are copied before
/// this returns.
///
/// A header is part of where the rows go, as the URL is. Rows that could
/// not be sent wait on disk for a later run that sends to the same place,
/// so give a header the same value every time the app runs.
///
/// Returns false if the queue could not be set up, or if `url` is not an
/// address `pollbear_send_to_webhook` takes. Also returns false, and sends
/// nothing, if `header_count` is not zero and either array, or a string in
/// one, is null.
///
/// # Safety
/// `panel` must be null or come from an attach function and not be freed.
/// `url` must be null or NUL-terminated UTF-8. `header_names` and
/// `header_values` must each be null or hold `header_count` entries, each
/// null or NUL-terminated UTF-8.
#[cfg(feature = "http")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pollbear_send_to_webhook_with_headers(
    panel: *mut PollBearPanel,
    url: *const c_char,
    header_names: *const *const c_char,
    header_values: *const *const c_char,
    header_count: usize,
) -> bool {
    guard(false, || {
        // SAFETY: per this function's contract.
        let Some(panel) = (unsafe { panel.as_ref() }) else {
            return false;
        };
        // SAFETY: per this function's contract.
        let (Some(url), Some(headers)) = (unsafe { string_from(url) }, unsafe {
            headers_from(header_names, header_values, header_count)
        }) else {
            return false;
        };
        let builder = headers
            .into_iter()
            .fold(pollbear::http::webhook(url), |builder, (name, value)| {
                builder.header(name, value)
            });
        send_with(panel, builder)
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

    /// What `survey` holds, then release it.
    fn taken(survey: *mut PollBearSurvey) -> Option<Survey> {
        // SAFETY: the pointer is null or fresh from a `pollbear_survey_`
        // function, and is not used after this.
        unsafe {
            let held = survey.as_ref().map(|made| made.survey.clone());
            pollbear_survey_free(survey);
            held
        }
    }

    /// The text a pointer in an event leads to.
    fn text_at(pointer: *const c_char) -> Option<String> {
        // SAFETY: the pointers in an event are null or NUL-terminated.
        unsafe { string_from(pointer) }
    }

    #[test]
    fn a_showing_and_a_dismissal_carry_no_answer() {
        for (event, kind) in [
            (
                Event::Shown {
                    survey_id: "s".to_owned(),
                },
                POLLBEAR_SHOWN,
            ),
            (
                Event::Dismissed {
                    survey_id: "s".to_owned(),
                },
                POLLBEAR_DISMISSED,
            ),
        ] {
            let told = Told::about(&event).unwrap();
            let c = told.for_c();
            assert_eq!((c.kind, c.answer, c.index, c.score), (kind, 0, -1, -1));
            assert_eq!(text_at(c.survey_id).as_deref(), Some("s"));
            assert!(c.question_id.is_null() && c.label.is_null() && c.text.is_null());
        }
    }

    #[test]
    fn each_kind_of_answer_fills_its_own_fields() {
        use pollbear::Answer;
        use std::time::SystemTime;
        let answered = |question: &str, value| {
            let event = Event::Answered(Answer::new("s", question, value, SystemTime::now()));
            Told::about(&event).unwrap()
        };

        let told = answered(
            "q1",
            AnswerValue::Choice {
                index: 1,
                label: "Good".to_owned(),
            },
        );
        let c = told.for_c();
        assert_eq!(
            (c.kind, c.answer, c.index, c.score),
            (POLLBEAR_ANSWERED, POLLBEAR_ANSWER_CHOICE, 1, -1)
        );
        assert_eq!(text_at(c.question_id).as_deref(), Some("q1"));
        assert_eq!(text_at(c.label).as_deref(), Some("Good"));
        assert!(c.text.is_null());

        let told = answered("q1", AnswerValue::Score { score: 7 });
        let c = told.for_c();
        assert_eq!(
            (c.kind, c.answer, c.index, c.score),
            (POLLBEAR_ANSWERED, POLLBEAR_ANSWER_SCORE, -1, 7)
        );
        assert!(c.label.is_null() && c.text.is_null());

        // A score of zero is an answer, not a missing one.
        let told = answered("q1", AnswerValue::Score { score: 0 });
        assert_eq!(told.for_c().score, 0);

        let told = answered(
            "q2",
            AnswerValue::Text {
                text: "the audio drifted \u{1f43b}".to_owned(),
            },
        );
        let c = told.for_c();
        assert_eq!(
            (c.kind, c.answer, c.index, c.score),
            (POLLBEAR_ANSWERED, POLLBEAR_ANSWER_TEXT, -1, -1)
        );
        assert_eq!(text_at(c.question_id).as_deref(), Some("q2"));
        assert_eq!(
            text_at(c.text).as_deref(),
            Some("the audio drifted \u{1f43b}")
        );
        assert!(c.label.is_null());
    }

    #[test]
    fn text_with_a_nul_in_it_is_not_cut_short() {
        assert_eq!(c_string("ab\0cd").to_str(), Ok("abcd"));
        assert_eq!(c_string("").to_str(), Ok(""));
    }

    #[test]
    fn the_event_is_laid_out_as_the_header_says() {
        use std::mem::{align_of, offset_of, size_of};
        // Two numbers, two pointers, two numbers, two pointers: nothing
        // between them, on a 64-bit machine or a 32-bit one.
        let pointer = size_of::<*const c_char>();
        assert_eq!(offset_of!(PollBearEvent, kind), 0);
        assert_eq!(offset_of!(PollBearEvent, answer), 4);
        assert_eq!(offset_of!(PollBearEvent, survey_id), 8);
        assert_eq!(offset_of!(PollBearEvent, question_id), 8 + pointer);
        assert_eq!(offset_of!(PollBearEvent, index), 8 + 2 * pointer);
        assert_eq!(offset_of!(PollBearEvent, score), 12 + 2 * pointer);
        assert_eq!(offset_of!(PollBearEvent, label), 16 + 2 * pointer);
        assert_eq!(offset_of!(PollBearEvent, text), 16 + 3 * pointer);
        assert_eq!(size_of::<PollBearEvent>(), 16 + 4 * pointer);
        assert_eq!(align_of::<PollBearEvent>(), pointer);
    }

    #[test]
    fn a_choice_survey_is_built_from_c_strings() {
        let (id, question) = (c("export-quality"), c("How was that export?"));
        let (bad, good) = (c("Bad"), c("Good"));
        // A null entry in the middle is left out rather than read.
        let options = [bad.as_ptr(), std::ptr::null(), good.as_ptr()];
        // SAFETY: every pointer is null or a live C string, and the count
        // matches the array.
        let survey = unsafe {
            pollbear_survey_choice(
                id.as_ptr(),
                question.as_ptr(),
                options.as_ptr(),
                options.len(),
            )
        };
        assert_eq!(
            taken(survey),
            Some(Survey::choice(
                "export-quality",
                "How was that export?",
                ["Bad", "Good"]
            ))
        );
    }

    #[test]
    fn a_score_survey_carries_its_range_and_the_words_for_its_ends() {
        let (id, question) = (c("recommend"), c("How likely are you to recommend it?"));
        let (low, high) = (c("Not likely"), c("Very likely"));
        // SAFETY: every pointer is a live C string or a live survey.
        let survey = unsafe {
            let survey = pollbear_survey_score(id.as_ptr(), question.as_ptr(), 0, 10);
            pollbear_survey_set_score_labels(survey, low.as_ptr(), high.as_ptr());
            survey
        };
        assert_eq!(
            taken(survey),
            Some(
                Survey::score("recommend", "How likely are you to recommend it?", 0, 10)
                    .labels("Not likely", "Very likely")
            )
        );

        // Words for the ends mean nothing to a row of choices.
        // SAFETY: as above.
        let choice = unsafe {
            let survey =
                pollbear_survey_choice(id.as_ptr(), question.as_ptr(), std::ptr::null(), 0);
            pollbear_survey_set_score_labels(survey, low.as_ptr(), high.as_ptr());
            survey
        };
        assert_eq!(
            taken(choice),
            Some(Survey::choice(
                "recommend",
                "How likely are you to recommend it?",
                Vec::<String>::new()
            ))
        );
    }

    #[test]
    fn a_follow_up_comes_after_what_it_is_told_to() {
        let (id, question, why, hint) = (
            c("export-quality"),
            c("How was that export?"),
            c("What went wrong?"),
            c("A few words"),
        );
        let (bad, good) = (c("Bad"), c("Good"));
        let options = [bad.as_ptr(), good.as_ptr()];
        let plain = Survey::choice("export-quality", "How was that export?", ["Bad", "Good"]);
        let make = || {
            // SAFETY: every pointer is a live C string, and the count
            // matches the array.
            unsafe {
                pollbear_survey_choice(
                    id.as_ptr(),
                    question.as_ptr(),
                    options.as_ptr(),
                    options.len(),
                )
            }
        };

        // SAFETY (for every block below): the survey is live until `taken`
        // and the strings are live C strings.
        // After any answer, with words in the empty box.
        let survey = make();
        unsafe { pollbear_survey_set_follow_up(survey, why.as_ptr(), hint.as_ptr()) };
        assert_eq!(
            taken(survey),
            Some(
                plain
                    .clone()
                    .follow_up(FollowUp::text("What went wrong?").placeholder("A few words"))
            )
        );

        // Only after the first option.
        let survey = make();
        let first = [0u32];
        unsafe {
            pollbear_survey_set_follow_up(survey, why.as_ptr(), std::ptr::null());
            pollbear_survey_follow_up_after_choices(survey, first.as_ptr(), first.len());
        }
        assert_eq!(
            taken(survey),
            Some(
                plain
                    .clone()
                    .follow_up(FollowUp::text("What went wrong?").after_choices([0]))
            )
        );

        // After a low score, or a high one. The later call wins.
        let survey = make();
        unsafe {
            pollbear_survey_set_follow_up(survey, why.as_ptr(), std::ptr::null());
            pollbear_survey_follow_up_after_score_at_least(survey, 9);
            pollbear_survey_follow_up_after_score_at_most(survey, 6);
        }
        assert_eq!(
            taken(survey),
            Some(
                plain
                    .clone()
                    .follow_up(FollowUp::text("What went wrong?").after_score_at_most(6))
            )
        );
        let survey = make();
        unsafe {
            pollbear_survey_set_follow_up(survey, why.as_ptr(), std::ptr::null());
            pollbear_survey_follow_up_after_score_at_least(survey, 9);
        }
        assert_eq!(
            taken(survey),
            Some(
                plain
                    .clone()
                    .follow_up(FollowUp::text("What went wrong?").after_score_at_least(9))
            )
        );

        // Saying when, with no follow-up to say it about, changes nothing;
        // so does a count with no numbers to go with it; and a null
        // question takes the follow-up away again.
        let survey = make();
        unsafe {
            pollbear_survey_follow_up_after_score_at_most(survey, 6);
            pollbear_survey_follow_up_after_choices(survey, first.as_ptr(), first.len());
        }
        assert_eq!(taken(survey), Some(plain.clone()));
        let survey = make();
        unsafe {
            pollbear_survey_set_follow_up(survey, why.as_ptr(), std::ptr::null());
            pollbear_survey_follow_up_after_choices(survey, std::ptr::null(), 3);
        }
        assert_eq!(
            taken(survey),
            Some(plain.clone().follow_up(FollowUp::text("What went wrong?")))
        );
        let survey = make();
        unsafe {
            pollbear_survey_set_follow_up(survey, why.as_ptr(), hint.as_ptr());
            pollbear_survey_set_follow_up(survey, std::ptr::null(), std::ptr::null());
        }
        assert_eq!(taken(survey), Some(plain));
    }

    #[test]
    fn missing_strings_make_no_survey() {
        let text = c("x");
        // SAFETY: every pointer is null or a live C string.
        unsafe {
            assert!(
                pollbear_survey_choice(std::ptr::null(), text.as_ptr(), std::ptr::null(), 0)
                    .is_null()
            );
            assert!(
                pollbear_survey_choice(text.as_ptr(), std::ptr::null(), std::ptr::null(), 0)
                    .is_null()
            );
            // A count with no array to go with it is refused, not read.
            assert!(
                pollbear_survey_choice(text.as_ptr(), text.as_ptr(), std::ptr::null(), 3).is_null()
            );
            assert!(pollbear_survey_score(std::ptr::null(), text.as_ptr(), 0, 10).is_null());
            assert!(pollbear_survey_score(text.as_ptr(), std::ptr::null(), 0, 10).is_null());
            // No options at all is allowed.
            let empty = pollbear_survey_choice(text.as_ptr(), text.as_ptr(), std::ptr::null(), 0);
            assert!(!empty.is_null());
            pollbear_survey_free(empty);
        }
    }

    #[test]
    fn only_the_words_that_were_given_are_replaced() {
        let german = Words::for_language("de").expect("German is built in");
        let given = |word: &str| Some(word.to_owned());

        // Nothing given: nothing changes.
        assert_eq!(words_with(german.clone(), [const { None }; 5]), german);

        // Each place in the list is its own word.
        let mixed = words_with(
            german.clone(),
            [None, None, given("Später"), None, given("Vielen Dank")],
        );
        assert_eq!(mixed, german.clone().skip("Später").thanks("Vielen Dank"));
        let named = words_with(
            Words::english(),
            [given("Poll"), given("Dismiss"), None, given("Submit"), None],
        );
        assert_eq!(
            named,
            Words::english()
                .survey("Poll")
                .close("Dismiss")
                .send("Submit")
        );

        // A word with nothing in it is the same as one that was not given.
        assert_eq!(
            words_with(german.clone(), [given(""), given("  "), None, None, None]),
            german
        );
    }

    #[cfg(feature = "http")]
    #[test]
    fn a_header_is_a_name_and_the_value_at_the_same_place() {
        let (key, source) = (c("X-PollBear-Key"), c("X-Source"));
        let (secret, app) = (c("pb_123"), c("editor \u{1f43b}"));
        let names = [key.as_ptr(), source.as_ptr()];
        let values = [secret.as_ptr(), app.as_ptr()];
        // SAFETY: both arrays hold two live C strings.
        let headers = unsafe { headers_from(names.as_ptr(), values.as_ptr(), names.len()) };
        // They stay in the order they were given in.
        assert_eq!(
            headers,
            Some(vec![
                ("X-PollBear-Key".to_owned(), "pb_123".to_owned()),
                ("X-Source".to_owned(), "editor \u{1f43b}".to_owned()),
            ])
        );
    }

    #[cfg(feature = "http")]
    #[test]
    fn a_webhook_may_have_no_headers() {
        let text = c("x");
        let one = [text.as_ptr()];
        // SAFETY: with a count of zero neither array is read.
        unsafe {
            assert_eq!(
                headers_from(std::ptr::null(), std::ptr::null(), 0),
                Some(Vec::new())
            );
            assert_eq!(
                headers_from(one.as_ptr(), std::ptr::null(), 0),
                Some(Vec::new())
            );
        }
    }

    #[cfg(feature = "http")]
    #[test]
    fn a_header_with_its_name_or_its_value_missing_is_refused() {
        let text = c("x");
        let whole = [text.as_ptr(), text.as_ptr()];
        let gap = [text.as_ptr(), std::ptr::null()];
        // SAFETY: every array is null or holds two entries, each null or a
        // live C string.
        unsafe {
            // A count with an array missing is refused, not read.
            assert_eq!(headers_from(std::ptr::null(), whole.as_ptr(), 2), None);
            assert_eq!(headers_from(whole.as_ptr(), std::ptr::null(), 2), None);
            assert_eq!(headers_from(std::ptr::null(), std::ptr::null(), 2), None);
            // One string missing takes the rest with it: unlike an answer
            // on a card, a header cannot be left out and the rest sent.
            assert_eq!(headers_from(gap.as_ptr(), whole.as_ptr(), 2), None);
            assert_eq!(headers_from(whole.as_ptr(), gap.as_ptr(), 2), None);
            // The count says how far to read, so the same arrays are fine
            // up to the gap.
            assert_eq!(
                headers_from(gap.as_ptr(), gap.as_ptr(), 1),
                Some(vec![("x".to_owned(), "x".to_owned())])
            );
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
            let survey = pollbear_survey_score(text.as_ptr(), text.as_ptr(), 0, 10);
            pollbear_show(null, survey);
            pollbear_add_survey(null, survey, text.as_ptr(), std::ptr::null());
            pollbear_survey_free(survey);
            pollbear_track(null, text.as_ptr());
            pollbear_set_quiet(null, true);
            pollbear_set_gap(null, 0);
            assert!(!pollbear_set_language(null, text.as_ptr()));
            pollbear_set_words(
                null,
                text.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                text.as_ptr(),
            );
            pollbear_forget(null);
            assert!(!pollbear_is_visible(null));
            pollbear_hide(null);
            pollbear_free(null);
        }
    }

    #[cfg(feature = "http")]
    #[test]
    fn nothing_is_sent_without_a_panel() {
        let text = c("x");
        let null = std::ptr::null_mut();
        let headers = [text.as_ptr()];
        // SAFETY: a null panel is allowed by every function's contract, and
        // the rest are live C strings.
        unsafe {
            assert!(!pollbear_send_to_supabase(
                null,
                text.as_ptr(),
                text.as_ptr()
            ));
            assert!(!pollbear_send_to_webhook(null, text.as_ptr()));
            assert!(!pollbear_send_to_webhook_with_headers(
                null,
                text.as_ptr(),
                headers.as_ptr(),
                headers.as_ptr(),
                headers.len()
            ));
        }
    }

    #[test]
    fn null_surveys_are_ignored_everywhere() {
        let text = c("x");
        let null = std::ptr::null_mut();
        // SAFETY: a null survey is allowed by every function's contract.
        unsafe {
            pollbear_survey_set_score_labels(null, text.as_ptr(), text.as_ptr());
            pollbear_survey_set_follow_up(null, text.as_ptr(), text.as_ptr());
            pollbear_survey_follow_up_after_choices(null, std::ptr::null(), 0);
            pollbear_survey_follow_up_after_score_at_most(null, 6);
            pollbear_survey_follow_up_after_score_at_least(null, 9);
            pollbear_survey_free(null);
        }
    }
}
