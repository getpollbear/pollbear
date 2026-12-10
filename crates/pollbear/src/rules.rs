//! When to ask.
//!
//! A [`Rule`] says which moment in the app makes a survey worth asking, and
//! how often it may come back. [`Limits`] hold for every survey together.
//! Deciding is a plain function of the rule, what PollBear remembers and the
//! time, so all of it is tested without a window.

use std::fmt;
use std::time::Duration;

use crate::clock::to_ms;
use crate::memory::Memory;

/// `n` days, for the settings here that are usually counted in days.
///
/// ```
/// use pollbear::days;
/// assert_eq!(days(2).as_secs(), 172_800);
/// ```
pub const fn days(n: u64) -> Duration {
    Duration::from_secs(n.saturating_mul(24 * 60 * 60))
}

/// A chance of one, in the parts per million a rule stores it in.
const ALWAYS: u32 = 1_000_000;

/// When a survey may be asked on its own.
///
/// A rule starts from something that happens in your app, which you report
/// with [`PollBear::track`](crate::PollBear::track). Everything else narrows
/// it down.
///
/// ```
/// use pollbear::{Rule, Survey, days};
/// use std::time::Duration;
///
/// let survey = Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"])
///     .when(
///         Rule::on("export-finished")
///             .from_nth(3)                   // not before the third export
///             .delay(Duration::from_secs(2)) // let the export sheet close first
///             .repeat_every(days(90)),       // and again every three months
///     );
/// # assert!(survey.rule.is_some());
/// ```
///
/// Without [`Rule::repeat_every`] or [`Rule::until_answered`], a survey is
/// shown once per install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    event: String,
    from_nth: u64,
    installed_for: Duration,
    delay: Duration,
    /// In parts per million, so that surveys can still be compared exactly.
    chance: u32,
    repeat: Repeat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Repeat {
    Never,
    Every(Duration),
    UntilAnswered(Duration),
}

impl Rule {
    /// Ask when `event` happens: a name of your own, the same one you pass to
    /// [`PollBear::track`](crate::PollBear::track).
    pub fn on(event: impl Into<String>) -> Self {
        Self {
            event: event.into(),
            from_nth: 1,
            installed_for: Duration::ZERO,
            delay: Duration::ZERO,
            chance: ALWAYS,
            repeat: Repeat::Never,
        }
    }

    /// Not before the event has happened `n` times on this install, counted
    /// across runs. `from_nth(3)` asks on the third time, or on a later one
    /// if something was in the way then.
    pub fn from_nth(mut self, n: u64) -> Self {
        self.from_nth = n.max(1);
        self
    }

    /// Not until PollBear has been part of this install for at least `time`,
    /// counted from the first run that remembered anything.
    pub fn installed_for(mut self, time: Duration) -> Self {
        self.installed_for = time;
        self
    }

    /// Wait this long after the event before the card appears. If something
    /// gets in the way meanwhile (the app goes quiet, another card is shown),
    /// the card is not shown.
    pub fn delay(mut self, wait: Duration) -> Self {
        self.delay = wait;
        self
    }

    /// Ask only some of the time: with this probability, from 0.0 (never) to
    /// 1.0 (always, the default), each time everything else allows it.
    pub fn chance(mut self, probability: f64) -> Self {
        let probability = if probability.is_nan() {
            1.0
        } else {
            probability.clamp(0.0, 1.0)
        };
        self.chance = (probability * f64::from(ALWAYS)).round() as u32;
        self
    }

    /// Let the survey come back: it may be asked again once `time` has
    /// passed since it was last shown, whatever the person did with it.
    pub fn repeat_every(mut self, time: Duration) -> Self {
        self.repeat = Repeat::Every(time);
        self
    }

    /// Keep asking until there is an answer: a card that was closed or
    /// ignored may be asked again once `retry_after` has passed. Once
    /// answered, it never comes back.
    pub fn until_answered(mut self, retry_after: Duration) -> Self {
        self.repeat = Repeat::UntilAnswered(retry_after);
        self
    }

    pub(crate) fn event(&self) -> &str {
        &self.event
    }

    pub(crate) fn delay_ms(&self) -> u64 {
        to_ms(self.delay)
    }

    /// Whether `survey_id` may be asked at this moment. Chance is not part
    /// of it: see [`Rule::wins`].
    pub(crate) fn allows(&self, survey_id: &str, at: &Moment<'_>) -> Result<(), Skip> {
        if at.quiet {
            return Err(Skip::Quiet);
        }
        if at.memory_failed {
            return Err(Skip::MemoryFailed);
        }

        let seen = at.memory.count(&self.event);
        if seen < self.from_nth {
            return Err(Skip::NotYet {
                seen,
                needed: self.from_nth,
            });
        }

        let installed = at.now.saturating_sub(at.memory.first_seen());
        let needed = to_ms(self.installed_for);
        if installed < needed {
            return Err(Skip::InstallTooNew {
                wait: Duration::from_millis(needed - installed),
            });
        }

        if let Some(asked) = at.memory.asked(survey_id) {
            let since = at.now.saturating_sub(asked.last);
            let again_after = match self.repeat {
                Repeat::Never => return Err(Skip::AskedBefore),
                Repeat::UntilAnswered(_) if asked.answered => return Err(Skip::Answered),
                Repeat::UntilAnswered(retry_after) => to_ms(retry_after),
                Repeat::Every(time) => to_ms(time),
            };
            if since < again_after {
                return Err(Skip::AskedRecently {
                    wait: Duration::from_millis(again_after - since),
                });
            }
        }

        if at.card_up {
            return Err(Skip::CardUp);
        }

        if let Some(last) = at.memory.last_card() {
            let since = at.now.saturating_sub(last);
            let gap = to_ms(at.limits.gap);
            if since < gap {
                return Err(Skip::GapNotOver {
                    wait: Duration::from_millis(gap - since),
                });
            }
        }

        Ok(())
    }

    /// Whether chance says yes, given a roll from 0 up to (not including) 1.
    pub(crate) fn wins(&self, roll: f64) -> bool {
        roll * f64::from(ALWAYS) < f64::from(self.chance)
    }
}

/// Limits that hold for every survey together.
///
/// ```
/// use pollbear::{Limits, days};
/// let limits = Limits::default().gap(days(3));
/// assert_eq!(limits.gap, days(3));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// The least time between two cards, whichever surveys they are. A week
    /// unless changed.
    pub gap: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self { gap: days(7) }
    }
}

impl Limits {
    /// No limits at all. Handy while trying things out; an app people use
    /// should keep a gap.
    pub fn none() -> Self {
        Self {
            gap: Duration::ZERO,
        }
    }

    /// Set the least time between two cards.
    pub fn gap(mut self, gap: Duration) -> Self {
        self.gap = gap;
        self
    }
}

/// Everything outside the rule that a decision depends on.
pub(crate) struct Moment<'a> {
    pub memory: &'a Memory,
    pub limits: &'a Limits,
    /// Milliseconds since 1970.
    pub now: u64,
    /// The host said this is a bad moment.
    pub quiet: bool,
    /// What is remembered cannot be saved, so "once" cannot be promised.
    pub memory_failed: bool,
    /// A card is on screen, or one is waiting out its delay.
    pub card_up: bool,
}

/// Why a survey was not asked this time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    Quiet,
    MemoryFailed,
    NotYet { seen: u64, needed: u64 },
    InstallTooNew { wait: Duration },
    AskedBefore,
    Answered,
    AskedRecently { wait: Duration },
    CardUp,
    GapNotOver { wait: Duration },
    Chance,
}

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Skip::Quiet => write!(f, "the app asked for quiet"),
            Skip::MemoryFailed => write!(
                f,
                "what has been asked cannot be saved, so nothing is asked without being told to"
            ),
            Skip::NotYet { seen, needed } => {
                write!(f, "its event has happened {seen} of {needed} times")
            }
            Skip::InstallTooNew { wait } => {
                write!(
                    f,
                    "the install is too new for it, for another {}",
                    span(*wait)
                )
            }
            Skip::AskedBefore => write!(f, "it has been asked before, and its rule asks once"),
            Skip::Answered => write!(f, "it has been answered"),
            Skip::AskedRecently { wait } => {
                write!(
                    f,
                    "it was asked recently; it can come back in {}",
                    span(*wait)
                )
            }
            Skip::CardUp => write!(f, "a card is already up or on its way"),
            Skip::GapNotOver { wait } => write!(
                f,
                "another card was shown recently; the gap between cards ends in {}",
                span(*wait)
            ),
            Skip::Chance => write!(f, "chance said not this time"),
        }
    }
}

/// A length of time in the largest unit that fits, for messages.
fn span(time: Duration) -> String {
    let secs = time.as_secs();
    let (count, unit) = match secs {
        86_400.. => (secs / 86_400, "day"),
        3_600.. => (secs / 3_600, "hour"),
        60.. => (secs / 60, "minute"),
        1.. => (secs, "second"),
        0 => return "under a second".to_owned(),
    };
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{s}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed starting time, in milliseconds since 1970.
    const T0: u64 = 1_800_000_000_000;
    const HOUR: u64 = 3_600_000;
    const DAY: u64 = 24 * HOUR;

    struct World {
        memory: Memory,
        limits: Limits,
        quiet: bool,
        memory_failed: bool,
        card_up: bool,
    }

    impl World {
        fn new() -> Self {
            Self {
                memory: Memory::new(T0),
                limits: Limits::none(),
                quiet: false,
                memory_failed: false,
                card_up: false,
            }
        }

        fn happened(mut self, event: &str, times: u64) -> Self {
            for _ in 0..times {
                assert!(self.memory.bump(event));
            }
            self
        }

        fn check(&self, rule: &Rule, survey: &str, now: u64) -> Result<(), Skip> {
            rule.allows(
                survey,
                &Moment {
                    memory: &self.memory,
                    limits: &self.limits,
                    now,
                    quiet: self.quiet,
                    memory_failed: self.memory_failed,
                    card_up: self.card_up,
                },
            )
        }
    }

    #[test]
    fn a_rule_waits_for_the_nth_time() {
        let rule = Rule::on("export").from_nth(3);
        let world = World::new().happened("export", 2);
        assert_eq!(
            world.check(&rule, "s", T0),
            Err(Skip::NotYet { seen: 2, needed: 3 })
        );
        let world = world.happened("export", 1);
        assert_eq!(world.check(&rule, "s", T0), Ok(()));
        // And it stays open afterwards, in case the third time was blocked.
        let world = world.happened("export", 5);
        assert_eq!(world.check(&rule, "s", T0), Ok(()));
    }

    #[test]
    fn another_event_does_not_count() {
        let rule = Rule::on("export");
        let world = World::new().happened("import", 4);
        assert_eq!(
            world.check(&rule, "s", T0),
            Err(Skip::NotYet { seen: 0, needed: 1 })
        );
    }

    #[test]
    fn from_nth_of_zero_means_the_first_time() {
        let rule = Rule::on("export").from_nth(0);
        let world = World::new().happened("export", 1);
        assert_eq!(world.check(&rule, "s", T0), Ok(()));
    }

    #[test]
    fn a_survey_is_asked_once_unless_the_rule_says_otherwise() {
        let rule = Rule::on("export");
        let mut world = World::new().happened("export", 1);
        world.memory.record_shown("s", T0);
        assert_eq!(
            world.check(&rule, "s", T0 + 400 * DAY),
            Err(Skip::AskedBefore)
        );
        // A different survey on the same event is its own matter.
        assert_eq!(world.check(&rule, "other", T0 + 400 * DAY), Ok(()));
    }

    #[test]
    fn repeat_every_brings_it_back_after_the_wait() {
        let rule = Rule::on("export").repeat_every(days(90));
        let mut world = World::new().happened("export", 1);
        world.memory.record_shown("s", T0);
        world.memory.record_answered("s");
        assert_eq!(
            world.check(&rule, "s", T0 + 89 * DAY),
            Err(Skip::AskedRecently { wait: days(1) })
        );
        assert_eq!(world.check(&rule, "s", T0 + 90 * DAY), Ok(()));
    }

    #[test]
    fn until_answered_retries_a_closed_card_but_not_an_answered_one() {
        let rule = Rule::on("export").until_answered(days(7));
        let mut world = World::new().happened("export", 1);
        world.memory.record_shown("s", T0);
        assert_eq!(
            world.check(&rule, "s", T0 + 6 * DAY),
            Err(Skip::AskedRecently { wait: days(1) })
        );
        assert_eq!(world.check(&rule, "s", T0 + 7 * DAY), Ok(()));

        world.memory.record_shown("s", T0 + 7 * DAY);
        world.memory.record_answered("s");
        assert_eq!(world.check(&rule, "s", T0 + 400 * DAY), Err(Skip::Answered));
    }

    #[test]
    fn the_gap_holds_between_different_surveys() {
        let rule = Rule::on("export");
        let mut world = World::new().happened("export", 1);
        world.limits = Limits::default();
        world.memory.record_shown("first", T0);
        assert_eq!(
            world.check(&rule, "second", T0 + 5 * DAY),
            Err(Skip::GapNotOver { wait: days(2) })
        );
        assert_eq!(world.check(&rule, "second", T0 + 7 * DAY), Ok(()));
    }

    #[test]
    fn nothing_is_asked_while_quiet_or_while_a_card_is_up() {
        let rule = Rule::on("export");
        let mut world = World::new().happened("export", 1);
        world.card_up = true;
        assert_eq!(world.check(&rule, "s", T0), Err(Skip::CardUp));
        // Quiet is the first thing checked, so it is the reason given.
        world.quiet = true;
        assert_eq!(world.check(&rule, "s", T0), Err(Skip::Quiet));
    }

    #[test]
    fn nothing_is_asked_when_memory_cannot_be_saved() {
        let rule = Rule::on("export");
        let mut world = World::new().happened("export", 1);
        world.memory_failed = true;
        assert_eq!(world.check(&rule, "s", T0), Err(Skip::MemoryFailed));
    }

    #[test]
    fn a_new_install_can_be_left_alone_for_a_while() {
        let rule = Rule::on("launch").installed_for(days(14));
        let world = World::new().happened("launch", 1);
        assert_eq!(
            world.check(&rule, "s", T0 + 13 * DAY),
            Err(Skip::InstallTooNew { wait: days(1) })
        );
        assert_eq!(world.check(&rule, "s", T0 + 14 * DAY), Ok(()));
    }

    #[test]
    fn a_clock_set_back_does_not_open_the_gates_early() {
        // Shown at T0; the clock then reads a day earlier. No time counts as
        // having passed, so the wait is the whole gap.
        let rule = Rule::on("export").repeat_every(days(30));
        let mut world = World::new().happened("export", 1);
        world.memory.record_shown("s", T0);
        assert_eq!(
            world.check(&rule, "s", T0 - DAY),
            Err(Skip::AskedRecently { wait: days(30) })
        );
    }

    #[test]
    fn chance_is_a_share_of_the_rolls() {
        let rule = Rule::on("export").chance(0.25);
        assert!(rule.wins(0.0));
        assert!(rule.wins(0.249));
        assert!(!rule.wins(0.25));
        assert!(!rule.wins(0.999));

        let always = Rule::on("export");
        assert!(always.wins(0.0) && always.wins(0.999_999_9));
        let never = Rule::on("export").chance(0.0);
        assert!(!never.wins(0.0));
    }

    #[test]
    fn chance_outside_its_range_is_pulled_back_in() {
        assert_eq!(Rule::on("e").chance(7.0), Rule::on("e"));
        assert_eq!(Rule::on("e").chance(-1.0), Rule::on("e").chance(0.0));
        assert_eq!(Rule::on("e").chance(f64::NAN), Rule::on("e"));
    }

    #[test]
    fn reasons_read_as_sentences() {
        assert_eq!(
            Skip::NotYet { seen: 1, needed: 3 }.to_string(),
            "its event has happened 1 of 3 times"
        );
        assert_eq!(
            Skip::GapNotOver { wait: days(2) }.to_string(),
            "another card was shown recently; the gap between cards ends in 2 days"
        );
        assert_eq!(span(Duration::from_secs(1)), "1 second");
        assert_eq!(span(Duration::from_secs(90)), "1 minute");
        assert_eq!(span(Duration::from_secs(2 * 3_600)), "2 hours");
        assert_eq!(span(Duration::from_millis(300)), "under a second");
    }

    #[test]
    fn days_do_not_overflow() {
        assert_eq!(days(1), Duration::from_secs(86_400));
        assert_eq!(days(u64::MAX), Duration::from_secs(u64::MAX));
    }
}
