# Letting it pick the moment

Tell PollBear what happens in your app and give each survey a rule. It asks
when the rule allows, never more than once a week, and never while you have
asked for quiet.

`show` asks right now. Usually it is better to say what happens in your app
and let PollBear decide. Give each survey a rule, then report events.

```rust
use pollbear::{App, Rule, Survey};

// Once, at startup.
let app = App::new("com.example.editor", env!("CARGO_PKG_VERSION"));
bear.remember(&app)?; // know on the next run what was asked on this one

bear.add_survey(
    Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"])
        .when(Rule::on("export-finished").from_nth(3)),
);

// Wherever it happens, from any thread.
bear.track("export-finished");

// While a card would be in the way: recording, presenting, mid-export.
bear.set_quiet(true);
```

A rule starts from an event and narrows it down.

| Add to the rule | To |
|---|---|
| `.from_nth(3)` | wait for the third time the event happens, counted across runs |
| `.delay(Duration::from_secs(2))` | let a moment pass after the event |
| `.chance(0.2)` | ask only one time in five |
| `.installed_for(days(14))` | leave a new install alone for two weeks |
| `.repeat_every(days(90))` | ask again every three months |
| `.until_answered(days(7))` | try again a week after a card was closed, until it is answered |

`days` is `pollbear::days`; the delay is a `std::time::Duration`.

What PollBear will not do:

- **Ask twice.** A survey is asked once per install unless its rule lets it
  come back.
- **Crowd.** At most one card a week across all surveys. One event asks at
  most one survey, and none while a card is up.
- **Interrupt.** `set_quiet(true)` takes down the card that is up and holds
  every rule back until `set_quiet(false)`.
- **Nag when it cannot remember.** If its history cannot be saved, rules stop
  asking. Asking again on every run would be worse.

`show` skips rules, limits and quiet: it is for a card the person asked for,
such as a feedback button.

Three things that catch people out:

- **Without `remember`, "once" means once per run.** PollBear then forgets
  when the app quits.
- **The week between cards applies while you are developing too.** Your
  second survey will not appear minutes after your first. Use
  `bear.set_limits(Limits::none())` while trying things out, and
  `bear.forget()` to start over.
- **A misspelt event is silent.** Nothing is waiting for it, so nothing
  happens.

To see why a card did or did not appear, run a debug build or set
`POLLBEAR_DEBUG=1`:

```text
pollbear: not asking "export-quality": its event has happened 1 of 3 times
pollbear: asking "export-quality"
pollbear: not asking "nps": another card was shown recently; the gap between cards ends in 6 days
```

What it remembers is one small text file, `history.txt`, in the app's data
folder: how often each event has happened and which surveys were shown. It
never leaves the machine.

From C the same things are `pollbear_set_app`, `pollbear_add_survey`,
`pollbear_track` and `pollbear_set_quiet`. A survey is put together first with
`pollbear_survey_choice` or `pollbear_survey_score`; everything is described
in [`pollbear.h`](../crates/pollbear-ffi/include/pollbear.h).

---

[Back to the README](../README.md)
