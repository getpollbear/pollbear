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
//!   sink, cards asked for by rules, then full size and minimise
//! - `POLLBEAR_SELFTEST_OUT`   also write the report to this file
//! - `POLLBEAR_SELFTEST_PNG`   path prefix for pictures of the card itself

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::controller::Controller;
use crate::json::quote;
use crate::layout::Hit;
use crate::rules::{Limits, Rule};
use crate::survey::{AnswerValue, Event, Sink, Survey};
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
            // Back to showing by hand, for the window-state stages.
            Stage {
                act: |t| t.controller.show(survey()),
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
