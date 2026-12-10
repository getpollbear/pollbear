//! Scripted checks for the Phase 0 spike.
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
//! - `POLLBEAR_SELFTEST_FULL`  also go through fullscreen/maximise and minimise
//! - `POLLBEAR_SELFTEST_OUT`   also write the report to this file
//! - `POLLBEAR_SELFTEST_PNG`   path prefix for pictures of the card itself

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;

use crate::layout::Hit;
use crate::platform::Panel;
use crate::{Card, Event, Snapshot};

struct Check {
    name: &'static str,
    pass: bool,
    detail: String,
}

struct Test {
    panel: Panel,
    host: String,
    events: Rc<RefCell<Vec<Event>>>,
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

pub(crate) fn run(panel: Panel, host: String) {
    let test = Rc::new(Test {
        panel,
        host,
        events: Rc::new(RefCell::new(Vec::new())),
        checks: RefCell::new(Vec::new()),
        notes: RefCell::new(Vec::new()),
        host_had_focus: Cell::new(false),
    });

    let mut stages = vec![
        Stage {
            act: |t| {
                let events = t.events.clone();
                t.panel.show(
                    Card::new("How was that export?", ["Bad", "Fine", "Good"]),
                    Box::new(move |event| events.borrow_mut().push(event)),
                );
            },
            settle_ms: 700,
            check: |t, s| {
                t.note("app_active", s.app_active.to_string());
                t.note("host_had_focus", s.host_has_focus.to_string());
                t.host_had_focus.set(s.host_has_focus);
                t.check("card is on screen after show", s.panel_visible, s);
                t.check("card belongs to the host window", s.attached, s);
                t.check("card sits in the bottom-right corner", s.pinned, s);
                t.check("showing the card did not take focus", !s.panel_has_focus, s);
            },
        },
        Stage {
            act: |t| t.panel.debug_resize_host(140.0, 90.0),
            settle_ms: 700,
            check: |t, s| t.check("card stays pinned after the host is resized", s.pinned, s),
        },
        Stage {
            act: |t| t.panel.debug_move_host(70.0, 50.0),
            settle_ms: 700,
            check: |t, s| t.check("card stays pinned after the host is moved", s.pinned, s),
        },
    ];

    if std::env::var_os("POLLBEAR_SELFTEST_FULL").is_some() {
        stages.extend([
            Stage {
                act: |t| t.panel.debug_set_zoomed(true),
                settle_ms: 2500,
                check: |t, s| {
                    t.check(
                        "card is on screen with the host fullscreen",
                        s.panel_visible,
                        s,
                    );
                    t.check("card is pinned with the host fullscreen", s.pinned, s);
                },
            },
            Stage {
                act: |t| t.panel.debug_set_zoomed(false),
                settle_ms: 2500,
                check: |t, s| {
                    t.check(
                        "card is on screen after leaving fullscreen",
                        s.panel_visible,
                        s,
                    );
                    t.check("card is pinned after leaving fullscreen", s.pinned, s);
                },
            },
            Stage {
                act: |t| t.panel.debug_set_minimized(true),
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
                act: |t| t.panel.debug_set_minimized(false),
                settle_ms: 1800,
                check: |t, s| {
                    t.check(
                        "card comes back when the host is restored",
                        s.panel_visible,
                        s,
                    );
                    t.check("card is pinned after the host is restored", s.pinned, s);
                    // Restoring can change which window has focus, so take a
                    // new baseline for the click check.
                    t.host_had_focus.set(s.host_has_focus);
                },
            },
        ]);
    }

    stages.extend([
        Stage {
            act: |t| {
                t.render("question");
                t.panel.debug_click(Hit::Option(2));
            },
            settle_ms: 700,
            check: |t, s| {
                let events = t.events.borrow().clone();
                let expected = [Event::Answered {
                    index: 2,
                    label: "Good".to_owned(),
                }];
                t.check_with(
                    "the click reached the card",
                    events == expected,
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
    ]);

    // Let the host finish putting its window on screen first.
    let stages = Rc::new(stages);
    let first = test.clone();
    test.panel
        .after(700, Box::new(move || run_stage(first, stages, 0)));
}

fn run_stage(test: Rc<Test>, stages: Rc<Vec<Stage>>, index: usize) {
    let Some(stage) = stages.get(index) else {
        test.finish();
    };
    (stage.act)(&test);
    let settle_ms = stage.settle_ms;
    let panel = test.panel.clone();
    panel.after(
        settle_ms,
        Box::new(move || {
            let snapshot = test.panel.snapshot();
            (stages[index].check)(&test, &snapshot);
            run_stage(test, stages, index + 1);
        }),
    );
}

impl Test {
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
            if let Err(e) = self.panel.debug_render_png(&path) {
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

/// Minimal JSON string quoting.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::quote;

    #[test]
    fn quote_escapes_what_json_requires() {
        assert_eq!(quote("plain"), "\"plain\"");
        assert_eq!(quote("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(quote("line\nbreak"), "\"line\\nbreak\"");
        assert_eq!(quote("\u{1}"), "\"\\u0001\"");
    }
}
