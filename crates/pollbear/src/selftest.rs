//! Scripted checks that run inside a real host.
//!
//! The script runs on the platform's own timers inside the host's event loop,
//! so the same checks work in any host without the host having to cooperate.
//! Each stage does one thing to the host window or the card, waits for it to
//! settle, then records whether the card is still where it should be and
//! whether focus stayed put. The result is printed as one line of JSON and
//! the process exits with 0 on a full pass and 1 otherwise.
//!
//! Environment:
//! - `POLLBEAR_SELFTEST`       run the script (checked by the host)
//! - `POLLBEAR_SELFTEST_FULL`  also: show from another thread, a panicking
//!   sink, cards asked for by rules, a score, a stacked list, a follow-up
//!   that is typed into, then full size and minimise
//! - `POLLBEAR_SELFTEST_OUT`   also write the report to this file
//! - `POLLBEAR_SELFTEST_PNG`   path prefix for pictures of the card itself

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::controller::{Controller, Surface};
use crate::json::quote;
use crate::layout::{self, Hit};
use crate::paint::FontRole;
use crate::rules::{Limits, Rule};
use crate::survey::{AnswerValue, Event, FollowUp, Sink, Survey};
use crate::{PollBear, Snapshot};

struct Check {
    name: &'static str,
    pass: bool,
    detail: String,
}

struct Test {
    controller: Rc<Controller>,
    /// The public handle, for the stages that go through it.
    handle: PollBear,
    host: String,
    events: Arc<Mutex<Vec<Event>>>,
    /// When set, the next event makes one sink panic.
    panic_on_next_event: Arc<AtomicBool>,
    checks: RefCell<Vec<Check>>,
    notes: RefCell<Vec<(&'static str, String)>>,
    host_had_focus: Cell<bool>,
    /// Whether the card's text box was asked, the way a screen reader asks,
    /// to take the keyboard. Only the Mac card is asked from in here.
    reader_asked_for_keyboard: Cell<bool>,
    /// How many events there were at the last `mark_events`.
    marked: Cell<usize>,
}

/// Do `act`, wait `settle_ms`, then `check` a fresh snapshot.
struct Stage {
    act: fn(&Test),
    settle_ms: u64,
    check: fn(&Test, &Snapshot),
}

/// Panics once when armed. Registered before the recorder, so a pass shows
/// that a panic in one sink does not stop the next from hearing the event.
struct PanicWhenArmed(Arc<AtomicBool>);

impl Sink for PanicWhenArmed {
    fn event(&mut self, _event: &Event) {
        if self.0.swap(false, Ordering::SeqCst) {
            panic!("pollbear selftest: this sink panics on purpose");
        }
    }
}

struct Recorder(Arc<Mutex<Vec<Event>>>);

impl Sink for Recorder {
    fn event(&mut self, event: &Event) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event.clone());
        }
    }
}

pub(crate) fn run(controller: Rc<Controller>, handle: PollBear, host: String) {
    // Whatever the host set up, the script remembers for this run only and
    // writes nothing to disk.
    controller.detach_memory();

    let events = Arc::new(Mutex::new(Vec::new()));
    let panic_on_next_event = Arc::new(AtomicBool::new(false));
    controller.add_sink(Box::new(PanicWhenArmed(panic_on_next_event.clone())));
    controller.add_sink(Box::new(Recorder(events.clone())));

    let test = Rc::new(Test {
        controller,
        handle,
        host,
        events,
        panic_on_next_event,
        checks: RefCell::new(Vec::new()),
        notes: RefCell::new(Vec::new()),
        host_had_focus: Cell::new(false),
        reader_asked_for_keyboard: Cell::new(false),
        marked: Cell::new(0),
    });

    let mut stages = vec![
        // Start from a known place: fully on screen and clear of the taskbar
        // or Dock, with room for the resize and move below. Without this a
        // small screen can leave the card under the taskbar, where a click
        // lands on the taskbar instead.
        Stage {
            act: |t| t.controller.surface().debug_place_host(800.0, 560.0),
            settle_ms: 600,
            check: |_, _| {},
        },
        Stage {
            act: |t| t.controller.show(survey()),
            settle_ms: 700,
            check: |t, s| {
                t.note("app_active", s.app_active.to_string());
                t.note("host_had_focus", s.host_has_focus.to_string());
                t.host_had_focus.set(s.host_has_focus);
                t.check("card is on screen after show", s.panel_visible, s);
                t.check("card belongs to the host window", s.attached, s);
                t.check("card sits in the bottom-right corner", s.pinned, s);
                t.check("showing the card did not take focus", !s.panel_has_focus, s);
                let (framed, found) = t.controller.surface().debug_edge_and_shadow();
                t.check_with("the card has its rounded edge and shadow", framed, found);
                let events = t.events();
                t.check_with(
                    "the card going up was reported",
                    matches!(
                        events.as_slice(),
                        [Event::Shown { survey_id }] if survey_id == "selftest"
                    ),
                    format!("events={events:?}"),
                );
            },
        },
        Stage {
            act: |t| t.controller.surface().debug_resize_host(80.0, 50.0),
            settle_ms: 700,
            check: |t, s| t.check("card stays pinned after the host is resized", s.pinned, s),
        },
        Stage {
            act: |t| t.controller.surface().debug_move_host(40.0, 30.0),
            settle_ms: 700,
            check: |t, s| t.check("card stays pinned after the host is moved", s.pinned, s),
        },
        // The click comes before the window-state stages below, while the
        // host still has the focus it started with.
        Stage {
            act: |t| {
                t.render("question");
                t.click(Hit::Option(2));
            },
            settle_ms: 700,
            check: |t, s| {
                let events = t.events();
                let reached = matches!(
                    events.as_slice(),
                    [Event::Shown { .. }, Event::Answered(answer)]
                        if answer.survey_id == "selftest"
                            && answer.value == AnswerValue::Choice { index: 2, label: "Good".to_owned() }
                );
                t.check_with(
                    "the click reached the card",
                    reached,
                    format!("events={events:?}"),
                );
                t.check(
                    "clicking did not give the card focus",
                    !s.panel_has_focus,
                    s,
                );
                t.check(
                    "host focus is unchanged by the click",
                    s.host_has_focus == t.host_had_focus.get(),
                    s,
                );
                t.check("card is still pinned while it says thanks", s.pinned, s);
                t.render("thanks");
            },
        },
        Stage {
            act: |_| {},
            settle_ms: 2000,
            check: |t, s| {
                t.check(
                    "card removes itself after the thank-you",
                    !s.panel_visible,
                    s,
                );
            },
        },
    ];

    if std::env::var_os("POLLBEAR_SELFTEST_FULL").is_some() {
        stages.extend([
            // Through the public handle, from a thread that is not the UI
            // thread: the request has to travel to the UI thread to work.
            Stage {
                act: |t| {
                    let handle = t.handle.clone();
                    std::thread::spawn(move || handle.show(survey()));
                },
                settle_ms: 900,
                check: |t, s| {
                    t.check(
                        "a card shown from another thread appears",
                        s.panel_visible,
                        s,
                    );
                    t.check("a card shown from another thread is pinned", s.pinned, s);
                    t.check_with(
                        "the handle reports the card as showing",
                        t.handle.is_visible(),
                        String::new(),
                    );
                },
            },
            Stage {
                act: |t| {
                    eprintln!("pollbear selftest: the panic reported next is deliberate");
                    t.panic_on_next_event.store(true, Ordering::SeqCst);
                    t.click(Hit::Option(0));
                },
                settle_ms: 700,
                check: |t, _| {
                    let events = t.events();
                    let answers = events
                        .iter()
                        .filter(|event| matches!(event, Event::Answered(_)))
                        .count();
                    t.check_with(
                        "an answer still arrives after another sink panics",
                        answers == 2 && !t.panic_on_next_event.load(Ordering::SeqCst),
                        format!("events={events:?}"),
                    );
                },
            },
            Stage {
                act: |_| {},
                settle_ms: 2000,
                check: |t, s| {
                    t.check(
                        "card still removes itself after a sink panicked",
                        !s.panel_visible,
                        s,
                    );
                },
            },
            // In the stages down to the gap, the app never calls `show`: it
            // only says what happened, from another thread, and rules
            // decide. They come before the window-state stages so that the
            // host is still in front and the click on the close button can
            // be real input.
            Stage {
                act: |t| {
                    t.handle.set_limits(Limits::none());
                    t.handle.add_survey(asked_by(
                        "selftest-rule",
                        Rule::on("selftest-export")
                            .from_nth(2)
                            .delay(Duration::from_millis(RULE_DELAY_MS)),
                    ));
                    t.track_elsewhere("selftest-export");
                },
                settle_ms: 700,
                check: |t, s| {
                    t.check(
                        "a rule waits until its event has happened often enough",
                        !s.panel_visible,
                        s,
                    );
                },
            },
            Stage {
                act: |t| t.track_elsewhere("selftest-export"),
                settle_ms: 600,
                check: |t, s| t.check("a rule's card waits out its delay", !s.panel_visible, s),
            },
            Stage {
                act: |_| {},
                settle_ms: RULE_DELAY_MS + 300,
                check: |t, s| {
                    t.check("a rule's card appears after its delay", s.panel_visible, s);
                    t.check("a rule's card is pinned", s.pinned, s);
                    t.check("a rule's card did not take focus", !s.panel_has_focus, s);
                    let events = t.events();
                    let reported = events
                        .iter()
                        .filter(|event| {
                            matches!(event, Event::Shown { survey_id } if survey_id == "selftest-rule")
                        })
                        .count();
                    t.check_with(
                        "a rule's card going up was reported, once",
                        reported == 1,
                        format!("events={events:?}"),
                    );
                },
            },
            Stage {
                act: |t| t.handle.set_quiet(true),
                settle_ms: 500,
                check: |t, s| {
                    t.check("going quiet takes the card down", !s.panel_visible, s);
                    t.check_with(
                        "the handle reports quiet",
                        t.handle.is_quiet(),
                        String::new(),
                    );
                },
            },
            Stage {
                act: |t| {
                    t.handle
                        .add_survey(asked_by("selftest-second", Rule::on("selftest-import")));
                    t.track_elsewhere("selftest-import");
                },
                settle_ms: 700,
                check: |t, s| t.check("nothing is asked while quiet", !s.panel_visible, s),
            },
            Stage {
                act: |t| {
                    t.handle.set_quiet(false);
                    t.track_elsewhere("selftest-import");
                },
                settle_ms: 700,
                check: |t, s| t.check("asking resumes after the quiet", s.panel_visible, s),
            },
            Stage {
                act: |t| t.click(Hit::Close),
                settle_ms: 600,
                check: |t, s| {
                    let events = t.events();
                    t.check_with(
                        "closing a rule's card reports a dismissal",
                        matches!(
                            events.last(),
                            Some(Event::Dismissed { survey_id }) if survey_id == "selftest-second"
                        ),
                        format!("events={events:?}"),
                    );
                    t.check("the closed card is gone", !s.panel_visible, s);
                },
            },
            // Both surveys have now been shown, and their rules ask once.
            Stage {
                act: |t| {
                    t.track_elsewhere("selftest-export");
                    t.track_elsewhere("selftest-import");
                },
                settle_ms: RULE_DELAY_MS + 700,
                check: |t, s| {
                    t.check(
                        "a survey asked once is not asked again",
                        !s.panel_visible,
                        s,
                    );
                },
            },
            // A card was up seconds ago, and the usual gap is a week.
            Stage {
                act: |t| {
                    t.handle.set_limits(Limits::default());
                    t.handle
                        .add_survey(asked_by("selftest-third", Rule::on("selftest-open")));
                    t.track_elsewhere("selftest-open");
                },
                settle_ms: 700,
                check: |t, s| t.check("the gap between cards holds", !s.panel_visible, s),
            },
            // The other kinds of question. A score first.
            Stage {
                act: |t| {
                    t.controller.show(
                        Survey::score("selftest-score", "How likely are you to recommend it?", 0, 10)
                            .labels("Not likely", "Very likely"),
                    );
                },
                settle_ms: 600,
                check: |t, s| {
                    t.check("a score card is on screen", s.panel_visible, s);
                    t.check("a score card is pinned", s.pinned, s);
                    t.render("score");
                },
            },
            Stage {
                act: |t| t.click(Hit::Option(7)),
                settle_ms: 600,
                check: |t, _| {
                    let events = t.events();
                    t.check_with(
                        "clicking a number reports that score",
                        matches!(
                            events.last(),
                            Some(Event::Answered(answer))
                                if answer.survey_id == "selftest-score"
                                    && answer.value == AnswerValue::Score { score: 7 }
                        ),
                        format!("last={:?}", events.last()),
                    );
                },
            },
            // Five answers do not fit in a row, so they are stacked.
            Stage {
                act: |t| {
                    t.controller.show(Survey::choice(
                        "selftest-list",
                        "How did you hear about us?",
                        ["A friend", "YouTube", "Discord", "Search", "Somewhere else"],
                    ));
                },
                settle_ms: 600,
                check: |t, s| {
                    let first = t.controller.rect_of(Hit::Option(0));
                    let last = t.controller.rect_of(Hit::Option(4));
                    let stacked = matches!((first, last), (Some(a), Some(b)) if a.x == b.x && b.y > a.y);
                    t.check_with(
                        "five answers are stacked",
                        stacked,
                        format!("first={first:?} last={last:?}"),
                    );
                    t.check("a taller card is still pinned", s.pinned, s);
                    t.render("list");
                },
            },
            Stage {
                act: |t| t.click(Hit::Option(4)),
                settle_ms: 600,
                check: |t, _| {
                    let events = t.events();
                    t.check_with(
                        "clicking the last of a stack reports it",
                        matches!(
                            events.last(),
                            Some(Event::Answered(answer))
                                if answer.value
                                    == AnswerValue::Choice { index: 4, label: "Somewhere else".to_owned() }
                        ),
                        format!("last={:?}", events.last()),
                    );
                },
            },
            // A follow-up in words. The card may take the keyboard here, and
            // only here: when the person clicks into its text box.
            Stage {
                act: |t| t.controller.show(with_follow_up()),
                settle_ms: 600,
                check: |_, _| {},
            },
            Stage {
                act: |t| t.click(Hit::Option(0)),
                settle_ms: 700,
                check: |t, s| {
                    let events = t.events();
                    t.check_with(
                        "the first answer is reported before the follow-up",
                        matches!(
                            events.last(),
                            Some(Event::Answered(answer))
                                if answer.survey_id == "selftest-follow-up" && answer.question_id == "q1"
                        ),
                        format!("last={:?}", events.last()),
                    );
                    t.check_with(
                        "the follow-up's text box is up",
                        t.controller.text_box_rect().is_some(),
                        String::new(),
                    );
                    t.check("the follow-up card is on screen and pinned", s.panel_visible && s.pinned, s);
                    t.check(
                        "asking a follow-up does not take the keyboard",
                        !s.panel_has_focus && s.host_has_focus == t.host_had_focus.get(),
                        s,
                    );
                    t.render("follow-up");
                },
            },
            Stage {
                act: |t| {
                    if let Some(rect) = t.controller.text_box_rect() {
                        let (x, y) = rect.center();
                        if let Some(how) = t.controller.surface().debug_click_at(x, y) {
                            t.note("click", how);
                        }
                    }
                },
                settle_ms: 700,
                check: |t, s| {
                    // Only a host that had the keyboard can be seen to lend it.
                    t.check(
                        "clicking into the box gives the card the keyboard",
                        s.panel_has_focus || !t.host_had_focus.get(),
                        s,
                    );
                },
            },
            Stage {
                act: |t| t.controller.surface().debug_type("hello bear"),
                settle_ms: 700,
                check: |t, _| {
                    let typed = crate::controller::Surface::text_box_text(t.controller.surface());
                    t.check_with(
                        "typing goes into the box",
                        typed == "hello bear" || !t.host_had_focus.get(),
                        format!("typed={typed:?}"),
                    );
                    t.render("typed");
                },
            },
            Stage {
                // Return, the way someone finishing a sentence would send it.
                act: |t| t.controller.surface().debug_type("\r"),
                settle_ms: 800,
                check: |t, s| {
                    let events = t.events();
                    let sent = matches!(
                        events.last(),
                        Some(Event::Answered(answer))
                            if answer.question_id == "q2"
                                && answer.value == AnswerValue::Text { text: "hello bear".to_owned() }
                    );
                    t.check_with(
                        "Return sends what was typed",
                        sent || !t.host_had_focus.get(),
                        format!("last={:?}", events.last()),
                    );
                    t.check(
                        "the keyboard goes back to the host",
                        !s.panel_has_focus && s.host_has_focus == t.host_had_focus.get(),
                        s,
                    );
                },
            },
            // And the quiet way out: Skip says nothing more.
            Stage {
                act: |t| {
                    t.controller.hide();
                    t.controller.show(with_follow_up());
                },
                settle_ms: 500,
                check: |_, _| {},
            },
            Stage {
                act: |t| t.click(Hit::Option(0)),
                settle_ms: 600,
                check: |_, _| {},
            },
            Stage {
                act: |t| {
                    t.mark_events();
                    t.click(Hit::Skip);
                },
                settle_ms: 600,
                check: |t, s| {
                    let since = t.events_since_mark();
                    t.check_with(
                        "skipping a follow-up reports nothing more",
                        since.is_empty(),
                        format!("since={since:?}"),
                    );
                    t.check_with(
                        "skipping takes the text box away",
                        t.controller.text_box_rect().is_none(),
                        String::new(),
                    );
                    t.check("the card says thanks after a skip", s.panel_visible, s);
                },
            },
            Stage {
                act: |_| {},
                settle_ms: 1600,
                check: |t, s| {
                    t.check("the card goes away after the follow-up", !s.panel_visible, s);
                },
            },
            // What a screen reader is told, and what it can do. The card is
            // read and pressed through the system's own accessibility
            // calls, not through anything of PollBear's.
            Stage {
                act: |t| t.controller.show(with_follow_up()),
                settle_ms: 500,
                check: |t, _| {
                    let spoken = t.controller.surface().debug_spoken();
                    t.check_with(
                        "a screen reader is told what is on the card",
                        said(&spoken)
                            == [
                                ("text", "How was that export?"),
                                ("button", "Bad"),
                                ("button", "Fine"),
                                ("button", "Good"),
                                ("button", "Close"),
                            ],
                        format!("spoken={spoken:?}"),
                    );
                    if let Some((right, found)) = t.controller.surface().debug_press_offered() {
                        t.check_with(
                            "a screen reader is offered a press for the buttons only",
                            right,
                            found,
                        );
                    }
                },
            },
            Stage {
                act: |t| {
                    t.mark_events();
                    let pressed = t.controller.surface().debug_press_spoken("Bad");
                    t.note("pressed", pressed.to_string());
                },
                settle_ms: 700,
                check: |t, s| {
                    let since = t.events_since_mark();
                    t.check_with(
                        "a screen reader can press an answer",
                        matches!(
                            since.as_slice(),
                            [Event::Answered(answer)]
                                if answer.value
                                    == AnswerValue::Choice { index: 0, label: "Bad".to_owned() }
                        ),
                        format!("since={since:?}"),
                    );
                    let spoken = t.controller.surface().debug_spoken();
                    t.check_with(
                        "the follow-up and its text box are described too",
                        said(&spoken)
                            == [
                                ("text", "What went wrong?"),
                                ("edit", "What went wrong?"),
                                ("button", "Skip"),
                                ("button", "Send"),
                                ("button", "Close"),
                            ],
                        format!("spoken={spoken:?}"),
                    );
                    t.check(
                        "pressing for a screen reader does not take the keyboard",
                        !s.panel_has_focus && s.host_has_focus == t.host_had_focus.get(),
                        s,
                    );
                },
            },
            // A screen reader can ask for the keyboard to be in the text
            // box. Besides a click, that is the only way the card takes the
            // keyboard.
            Stage {
                act: |t| {
                    let asked = t.controller.surface().debug_focus_text_box();
                    t.reader_asked_for_keyboard.set(asked);
                },
                settle_ms: 700,
                check: |t, s| {
                    if t.reader_asked_for_keyboard.get() {
                        t.check(
                            "a screen reader can move the keyboard into the box",
                            s.panel_has_focus || !t.host_had_focus.get(),
                            s,
                        );
                    }
                },
            },
            Stage {
                act: |t| {
                    if t.reader_asked_for_keyboard.get() {
                        t.controller.surface().debug_type("by ear");
                    }
                },
                settle_ms: 700,
                check: |t, _| {
                    if t.reader_asked_for_keyboard.get() {
                        let typed =
                            crate::controller::Surface::text_box_text(t.controller.surface());
                        t.check_with(
                            "typing then goes into the box",
                            typed == "by ear" || !t.host_had_focus.get(),
                            format!("typed={typed:?}"),
                        );
                    }
                },
            },
            Stage {
                act: |t| {
                    t.controller.surface().debug_press_spoken("Skip");
                },
                settle_ms: 600,
                check: |t, s| {
                    let spoken = t.controller.surface().debug_spoken();
                    t.check_with(
                        "the thank-you is read out as well",
                        said(&spoken) == [("text", "Thanks")],
                        format!("spoken={spoken:?}"),
                    );
                    if t.reader_asked_for_keyboard.get() {
                        t.check(
                            "the keyboard goes back to the host after a screen reader had it",
                            !s.panel_has_focus && s.host_has_focus == t.host_had_focus.get(),
                            s,
                        );
                    }
                },
            },
            // The card's own words in another language. German has the
            // longest Skip of those that come built in, so the button has
            // to grow for it.
            Stage {
                act: |t| {
                    let known = t.handle.set_language("de");
                    t.note("german_built_in", known.to_string());
                    t.controller.show(in_german());
                },
                settle_ms: 600,
                check: |t, _| {
                    let spoken = t.controller.surface().debug_spoken();
                    t.check_with(
                        "a card told it is in German names its close button in German",
                        said(&spoken)
                            == [
                                ("text", "Wie war der Export?"),
                                ("button", "Schlecht"),
                                ("button", "Okay"),
                                ("button", "Gut"),
                                ("button", "Schließen"),
                            ],
                        format!("spoken={spoken:?}"),
                    );
                },
            },
            Stage {
                act: |t| t.click(Hit::Option(0)),
                settle_ms: 700,
                check: |t, s| {
                    let spoken = t.controller.surface().debug_spoken();
                    t.check_with(
                        "its follow-up's buttons are in German",
                        said(&spoken)
                            == [
                                ("text", "Was ist schiefgelaufen?"),
                                ("edit", "Was ist schiefgelaufen?"),
                                ("button", "Überspringen"),
                                ("button", "Senden"),
                                ("button", "Schließen"),
                            ],
                        format!("spoken={spoken:?}"),
                    );
                    let (fit, found) = t.buttons_fit("Überspringen", "Senden");
                    t.check_with("the buttons are wide enough for their words", fit, found);
                    t.check(
                        "the card is still in its corner with wider buttons",
                        s.panel_visible && s.pinned,
                        s,
                    );
                    t.render("follow-up-de");
                },
            },
            Stage {
                // A click in the middle of the wider Skip.
                act: |t| t.click(Hit::Skip),
                settle_ms: 600,
                check: |t, _| {
                    let spoken = t.controller.surface().debug_spoken();
                    t.check_with(
                        "the thank-you is in German",
                        said(&spoken) == [("text", "Danke")],
                        format!("spoken={spoken:?}"),
                    );
                    t.render("thanks-de");
                },
            },
            // And in a script that is not Latin.
            Stage {
                act: |t| {
                    let known = t.handle.set_language("ja");
                    t.note("japanese_built_in", known.to_string());
                    t.controller.show(in_japanese());
                },
                settle_ms: 600,
                check: |_, _| {},
            },
            Stage {
                act: |t| t.click(Hit::Option(0)),
                settle_ms: 700,
                check: |t, _| {
                    let spoken = t.controller.surface().debug_spoken();
                    t.check_with(
                        "a card told it is in Japanese says its own words in Japanese",
                        said(&spoken)
                            == [
                                ("text", "何がうまくいきませんでしたか？"),
                                ("edit", "何がうまくいきませんでしたか？"),
                                ("button", "スキップ"),
                                ("button", "送信"),
                                ("button", "閉じる"),
                            ],
                        format!("spoken={spoken:?}"),
                    );
                    t.render("follow-up-ja");
                },
            },
            // Back to English and to showing by hand, for the window-state
            // stages.
            Stage {
                act: |t| {
                    t.handle.set_language("en");
                    t.controller.show(survey());
                },
                settle_ms: 700,
                check: |t, s| t.check("card can be shown again", s.panel_visible, s),
            },
            // Full size is native fullscreen on macOS and maximised on Windows.
            Stage {
                act: |t| t.controller.surface().debug_set_zoomed(true),
                settle_ms: 2500,
                check: |t, s| {
                    t.check(
                        "card is on screen with the host at full size",
                        s.panel_visible,
                        s,
                    );
                    t.check("card is pinned with the host at full size", s.pinned, s);
                },
            },
            Stage {
                act: |t| t.controller.surface().debug_set_zoomed(false),
                settle_ms: 2500,
                check: |t, s| {
                    t.check(
                        "card is on screen after leaving full size",
                        s.panel_visible,
                        s,
                    );
                    t.check("card is pinned after leaving full size", s.pinned, s);
                },
            },
            Stage {
                act: |t| t.controller.surface().debug_set_minimized(true),
                settle_ms: 1800,
                check: |t, s| {
                    t.check(
                        "card leaves the screen with a minimised host",
                        !s.panel_visible,
                        s,
                    );
                },
            },
            Stage {
                act: |t| t.controller.surface().debug_set_minimized(false),
                settle_ms: 1800,
                check: |t, s| {
                    t.check(
                        "card comes back when the host is restored",
                        s.panel_visible,
                        s,
                    );
                    t.check("card is pinned after the host is restored", s.pinned, s);
                },
            },
            Stage {
                act: |t| t.handle.hide(),
                settle_ms: 400,
                check: |t, s| {
                    t.check("card goes away when the host hides it", !s.panel_visible, s);
                    t.check_with(
                        "the handle reports the card as hidden",
                        !t.handle.is_visible(),
                        String::new(),
                    );
                },
            },
        ]);
    }

    // Let the host finish putting its window on screen first.
    let stages = Rc::new(stages);
    let first = test.clone();
    crate::controller::Surface::after(
        test.controller.surface(),
        700,
        Box::new(move || run_stage(first, stages, 0)),
    );
}

/// How long the first rule's card waits. Long next to the settle times
/// around it, so a slow machine cannot blur "not yet" into "now".
const RULE_DELAY_MS: u64 = 1500;

fn survey() -> Survey {
    Survey::choice("selftest", "How was that export?", ["Bad", "Fine", "Good"])
}

/// What a screen reader was told, in a form that can be compared with what
/// it should have been told.
fn said(spoken: &[(String, String)]) -> Vec<(&str, &str)> {
    spoken
        .iter()
        .map(|(kind, words)| (kind.as_str(), words.as_str()))
        .collect()
}

/// A question with a follow-up for anyone who picks the first answer.
fn with_follow_up() -> Survey {
    Survey::choice(
        "selftest-follow-up",
        "How was that export?",
        ["Bad", "Fine", "Good"],
    )
    .follow_up(
        FollowUp::text("What went wrong?")
            .after_choices([0])
            .placeholder("A few words"),
    )
}

/// The same question and follow-up as a German app would write them.
fn in_german() -> Survey {
    Survey::choice(
        "selftest-de",
        "Wie war der Export?",
        ["Schlecht", "Okay", "Gut"],
    )
    .follow_up(
        FollowUp::text("Was ist schiefgelaufen?")
            .after_choices([0])
            .placeholder("Ein paar Worte"),
    )
}

/// And as a Japanese one would.
fn in_japanese() -> Survey {
    Survey::choice(
        "selftest-ja",
        "書き出しはいかがでしたか？",
        ["悪い", "普通", "良い"],
    )
    .follow_up(
        FollowUp::text("何がうまくいきませんでしたか？")
            .after_choices([0])
            .placeholder("ひとことで"),
    )
}

/// A survey that is asked by `rule`.
fn asked_by(id: &str, rule: Rule) -> Survey {
    Survey::choice(id, "Asked by a rule. Was that right?", ["No", "Yes"]).when(rule)
}

fn run_stage(test: Rc<Test>, stages: Rc<Vec<Stage>>, index: usize) {
    let Some(stage) = stages.get(index) else {
        test.finish();
    };
    (stage.act)(&test);
    let settle_ms = stage.settle_ms;
    let controller = test.controller.clone();
    crate::controller::Surface::after(
        controller.surface(),
        settle_ms,
        Box::new(move || {
            let snapshot = test.controller.surface().snapshot();
            (stages[index].check)(&test, &snapshot);
            run_stage(test, stages, index + 1);
        }),
    );
}

impl Test {
    fn events(&self) -> Vec<Event> {
        self.events.lock().map(|e| e.clone()).unwrap_or_default()
    }

    /// Remember how many events there have been, for `events_since_mark`.
    fn mark_events(&self) {
        self.marked.set(self.events().len());
    }

    fn events_since_mark(&self) -> Vec<Event> {
        self.events()
            .split_off(self.marked.get().min(self.events().len()))
    }

    /// Say that `event` happened, the way an app's worker thread would.
    fn track_elsewhere(&self, event: &'static str) {
        let handle = self.handle.clone();
        std::thread::spawn(move || handle.track(event));
    }

    /// Click the middle of a control on the card.
    fn click(&self, hit: Hit) {
        let Some(rect) = self.controller.rect_of(hit) else {
            self.note("click", "nothing to click".to_owned());
            return;
        };
        let (x, y) = rect.center();
        if let Some(how) = self.controller.surface().debug_click_at(x, y) {
            self.note("click", how);
        }
    }

    /// Whether the follow-up's Skip and Send are wide enough for the words
    /// `skip` and `send`, sit beside each other and are on the card, with
    /// what was found. The words are measured as the panel measures them.
    fn buttons_fit(&self, skip: &str, send: &str) -> (bool, String) {
        let surface = self.controller.surface();
        let (Some(skip_at), Some(send_at)) = (
            self.controller.rect_of(Hit::Skip),
            self.controller.rect_of(Hit::Send),
        ) else {
            return (false, "Skip and Send are not on the card".to_owned());
        };
        let skip_needs = Surface::text_width(surface, skip, FontRole::Label);
        let send_needs = Surface::text_width(surface, send, FontRole::Label);
        // A word of this length in this font is some tens of units wide. A
        // measure far outside that is counting in the wrong units.
        let believable = |needs: f64, letters: usize| {
            let letters = letters as f64;
            needs > 3.0 * letters && needs < 10.0 * letters
        };
        let fit = believable(skip_needs, skip.chars().count())
            && believable(send_needs, send.chars().count())
            && skip_at.w >= skip_needs + 8.0
            && send_at.w >= send_needs + 8.0
            && skip_at.x >= 0.0
            && skip_at.x + skip_at.w <= send_at.x
            && send_at.x + send_at.w <= layout::WIDTH;
        (
            fit,
            format!(
                "skip is {:.1} wide at {:.1} and its word needs {skip_needs:.1}; \
                 send is {:.1} wide at {:.1} and its word needs {send_needs:.1}",
                skip_at.w, skip_at.x, send_at.w, send_at.x
            ),
        )
    }

    fn note(&self, key: &'static str, value: String) {
        self.notes.borrow_mut().push((key, value));
    }

    fn check(&self, name: &'static str, pass: bool, s: &Snapshot) {
        self.check_with(
            name,
            pass,
            format!(
                "host={:?} card={:?} visible={} host_focus={} card_focus={}",
                s.host, s.panel, s.panel_visible, s.host_has_focus, s.panel_has_focus
            ),
        );
    }

    fn check_with(&self, name: &'static str, pass: bool, detail: String) {
        self.checks.borrow_mut().push(Check { name, pass, detail });
    }

    /// Save the card's own pixels if `POLLBEAR_SELFTEST_PNG` names a path
    /// prefix. Best effort; a platform without a renderer skips it.
    fn render(&self, suffix: &'static str) {
        if let Some(prefix) = std::env::var_os("POLLBEAR_SELFTEST_PNG") {
            let mut path = PathBuf::from(prefix).into_os_string();
            path.push(format!("-{suffix}.png"));
            let path = PathBuf::from(path);
            if let Some(folder) = path.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            if let Err(e) = self.controller.surface().debug_render_png(&path) {
                self.note("png_error", e.to_string());
            }
        }
    }

    fn finish(&self) -> ! {
        let checks = self.checks.borrow();
        let pass = checks.iter().all(|c| c.pass);

        let mut json = String::new();
        let _ = write!(
            json,
            "{{\"host\":{},\"os\":{},\"pass\":{},\"notes\":{{",
            quote(&self.host),
            quote(std::env::consts::OS),
            pass
        );
        for (i, (key, value)) in self.notes.borrow().iter().enumerate() {
            let comma = if i == 0 { "" } else { "," };
            let _ = write!(json, "{comma}{}:{}", quote(key), quote(value));
        }
        json.push_str("},\"checks\":[");
        for (i, check) in checks.iter().enumerate() {
            let comma = if i == 0 { "" } else { "," };
            let _ = write!(
                json,
                "{comma}{{\"name\":{},\"pass\":{},\"detail\":{}}}",
                quote(check.name),
                check.pass,
                quote(&check.detail)
            );
        }
        json.push_str("]}");

        println!("{json}");
        if let Some(path) = std::env::var_os("POLLBEAR_SELFTEST_OUT")
            && let Err(e) = std::fs::write(&path, format!("{json}\n"))
        {
            eprintln!("pollbear selftest: could not write report: {e}");
        }
        std::process::exit(if pass { 0 } else { 1 });
    }
}
