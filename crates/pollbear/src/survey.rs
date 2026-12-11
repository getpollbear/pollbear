//! The public vocabulary: what to ask, what came back, and the two seams
//! (where surveys come from, where answers go). When to ask is in `rules`.
//!
//! The structs and enums here are `#[non_exhaustive]` so that question types
//! and fields can be added without breaking apps that already use them.
//! Build values with the constructors rather than struct literals.

use std::time::SystemTime;

use crate::rules::Rule;

/// One thing to ask.
///
/// The `id` is stable and chosen by you. Results are grouped by it, so the
/// wording of the question can change later without splitting them. It is
/// also how PollBear remembers that this survey has been asked.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Survey {
    /// Your own stable name for this survey. Results are grouped by it.
    pub id: String,
    /// The question on the card.
    pub question: Question,
    /// One more thing to ask once the question is answered.
    pub follow_up: Option<FollowUp>,
    /// When PollBear may ask this on its own. Without a rule the survey is
    /// only ever shown when the app says so.
    pub rule: Option<Rule>,
}

impl Survey {
    /// A survey that asks `question`. [`Survey::choice`] and
    /// [`Survey::score`] are shorter for the usual cases.
    pub fn new(id: impl Into<String>, question: Question) -> Self {
        Self {
            id: id.into(),
            question,
            follow_up: None,
            rule: None,
        }
    }

    /// Let PollBear ask this on its own, when `rule` allows. Hand the survey
    /// to [`PollBear::add_survey`](crate::PollBear::add_survey) afterwards.
    ///
    /// ```
    /// use pollbear::{Rule, Survey};
    /// let survey = Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"])
    ///     .when(Rule::on("export-finished").from_nth(3));
    /// assert!(survey.rule.is_some());
    /// ```
    pub fn when(mut self, rule: Rule) -> Self {
        self.rule = Some(rule);
        self
    }

    /// A question with one-click answers. See [`Question::choice`].
    ///
    /// ```
    /// use pollbear::Survey;
    /// let survey = Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"]);
    /// assert_eq!(survey.id, "export-quality");
    /// ```
    pub fn choice<I, S>(id: impl Into<String>, text: impl Into<String>, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::new(id, Question::choice(text, options))
    }

    /// A question answered with a number, from `min` to `max`. See
    /// [`Question::score`].
    ///
    /// ```
    /// use pollbear::{Question, Survey};
    /// let survey = Survey::new(
    ///     "recommend",
    ///     Question::score("How likely are you to recommend Editor?", 0, 10)
    ///         .labels("Not likely", "Very likely"),
    /// );
    /// assert_eq!(survey, Survey::score("recommend", "How likely are you to recommend Editor?", 0, 10)
    ///     .labels("Not likely", "Very likely"));
    /// ```
    pub fn score(id: impl Into<String>, text: impl Into<String>, min: u32, max: u32) -> Self {
        Self::new(id, Question::score(text, min, max))
    }

    /// Words for the two ends of a score. See [`Question::labels`].
    pub fn labels(mut self, low: impl Into<String>, high: impl Into<String>) -> Self {
        self.question = self.question.labels(low, high);
        self
    }

    /// Ask one more thing, in words, once the question is answered.
    ///
    /// ```
    /// use pollbear::{FollowUp, Survey};
    /// let survey = Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"])
    ///     // Only someone who picked "Bad" is asked why.
    ///     .follow_up(FollowUp::text("What went wrong?").after_choices([0]));
    /// assert!(survey.follow_up.is_some());
    /// ```
    pub fn follow_up(mut self, follow_up: FollowUp) -> Self {
        self.follow_up = Some(follow_up);
        self
    }
}

/// The question on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Question {
    /// Stable within its survey. Defaults to `"q1"`.
    pub id: String,
    /// The words of the question.
    pub text: String,
    /// How it is answered.
    pub kind: QuestionKind,
}

/// The most numbers a score can offer: 0 to 10.
const MAX_SCORE_STEPS: u32 = 10;
/// The highest number a score can be. The table the answers go to holds the
/// same line (`supabase/setup.sql`).
const MAX_SCORE: u32 = 1000;

impl Question {
    /// One-click answers. Up to four short ones sit side by side; more than
    /// that, or longer ones, are stacked one under another. The card shows
    /// the first eight.
    pub fn choice<I, S>(text: impl Into<String>, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            id: "q1".to_owned(),
            text: text.into(),
            kind: QuestionKind::Choice {
                options: options.into_iter().map(Into::into).collect(),
            },
        }
    }

    /// A row of numbers to pick from, `min` to `max`: 0 to 10, or 1 to 5.
    /// A range of more than eleven numbers is cut short at the top, and no
    /// number is higher than 1000.
    pub fn score(text: impl Into<String>, min: u32, max: u32) -> Self {
        let (min, max) = if max >= min { (min, max) } else { (max, min) };
        let min = min.min(MAX_SCORE - 1);
        let max = max.clamp(min + 1, (min + MAX_SCORE_STEPS).min(MAX_SCORE));
        Self {
            id: "q1".to_owned(),
            text: text.into(),
            kind: QuestionKind::Score {
                min,
                max,
                low_label: None,
                high_label: None,
            },
        }
    }

    /// Words for the two ends of a score, shown under the row: "Not likely"
    /// and "Very likely". An empty one leaves that end bare. Does nothing
    /// to other kinds of question.
    pub fn labels(mut self, low: impl Into<String>, high: impl Into<String>) -> Self {
        if let QuestionKind::Score {
            low_label,
            high_label,
            ..
        } = &mut self.kind
        {
            let words = |label: String| Some(label).filter(|label| !label.trim().is_empty());
            *low_label = words(low.into());
            *high_label = words(high.into());
        }
        self
    }

    /// Report answers to this question under `id`, in place of `"q1"`.
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    /// What is written on each thing that can be clicked, in order.
    pub(crate) fn button_labels(&self) -> Vec<String> {
        match &self.kind {
            QuestionKind::Choice { options } => options.clone(),
            QuestionKind::Score { min, max, .. } => (*min..=*max).map(|n| n.to_string()).collect(),
        }
    }

    /// What a screen reader says for each thing that can be clicked, in
    /// order. For a score, the first and last numbers carry the words for
    /// their ends, since the words are otherwise only seen.
    pub(crate) fn spoken_labels(&self) -> Vec<String> {
        let mut labels = self.button_labels();
        if let QuestionKind::Score {
            low_label,
            high_label,
            ..
        } = &self.kind
        {
            let last = labels.len().saturating_sub(1);
            for (index, words) in [(0, low_label), (last, high_label)] {
                if let (Some(label), Some(words)) = (labels.get_mut(index), words) {
                    *label = format!("{label}, {words}");
                }
            }
        }
        labels
    }

    /// The answer that clicking button `index` gives.
    pub(crate) fn answer_at(&self, index: usize) -> Option<AnswerValue> {
        match &self.kind {
            QuestionKind::Choice { options } => {
                options.get(index).map(|label| AnswerValue::Choice {
                    index,
                    label: label.clone(),
                })
            }
            QuestionKind::Score { min, max, .. } => {
                let score = min.checked_add(u32::try_from(index).ok()?)?;
                (score <= *max).then_some(AnswerValue::Score { score })
            }
        }
    }
}

/// How a question is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum QuestionKind {
    /// One-click answers, in a row or stacked.
    Choice {
        /// What is written on each answer, in order.
        options: Vec<String>,
    },
    /// A row of numbers, `min` to `max`, with optional words for each end.
    #[non_exhaustive]
    Score {
        /// The lowest number.
        min: u32,
        /// The highest number.
        max: u32,
        /// Words shown under the low end, if any.
        low_label: Option<String>,
        /// Words shown under the high end, if any.
        high_label: Option<String>,
    },
}

/// One more thing to ask once the question is answered: a few words, typed.
///
/// The card swaps its buttons for a small text box. It takes the keyboard
/// only when the person puts it there, by a click or with a screen reader,
/// and gives it back when they send, skip or close. The first answer is
/// reported as soon as it is given, so it is kept even if the follow-up is
/// skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FollowUp {
    /// Stable within its survey. Defaults to `"q2"`.
    pub id: String,
    /// What to ask.
    pub text: String,
    /// Shown in the box until something is typed.
    pub placeholder: Option<String>,
    /// Which answers bring it up.
    pub after: After,
}

/// Which answers to the first question bring up a [`FollowUp`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum After {
    /// Whatever was answered.
    AnyAnswer,
    /// One of these options, by position, counting from zero.
    Choices(Vec<usize>),
    /// A score of this or less.
    ScoreAtMost(u32),
    /// A score of this or more.
    ScoreAtLeast(u32),
}

impl FollowUp {
    /// Ask `text` and take a few typed words for an answer.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            id: "q2".to_owned(),
            text: text.into(),
            placeholder: None,
            after: After::AnyAnswer,
        }
    }

    /// Only after one of these options was picked, by position, counting
    /// from zero.
    pub fn after_choices(mut self, options: impl IntoIterator<Item = usize>) -> Self {
        self.after = After::Choices(options.into_iter().collect());
        self
    }

    /// Only after a score of `score` or less.
    pub fn after_score_at_most(mut self, score: u32) -> Self {
        self.after = After::ScoreAtMost(score);
        self
    }

    /// Only after a score of `score` or more.
    pub fn after_score_at_least(mut self, score: u32) -> Self {
        self.after = After::ScoreAtLeast(score);
        self
    }

    /// Show this in the box until something is typed.
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    /// Report what is typed here under `id`, in place of `"q2"`.
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    /// Whether `answer` to the first question brings this up.
    pub(crate) fn follows(&self, answer: &AnswerValue) -> bool {
        match (&self.after, answer) {
            (After::AnyAnswer, _) => true,
            (After::Choices(options), AnswerValue::Choice { index, .. }) => options.contains(index),
            (After::ScoreAtMost(most), AnswerValue::Score { score }) => score <= most,
            (After::ScoreAtLeast(least), AnswerValue::Score { score }) => score >= least,
            _ => false,
        }
    }
}

/// What one person said to one question.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Answer {
    /// The id of the survey that was answered.
    pub survey_id: String,
    /// Which of its questions: `"q1"` for the question and `"q2"` for a
    /// follow-up, unless you named them otherwise.
    pub question_id: String,
    /// What was answered.
    pub value: AnswerValue,
    /// When, by this machine's clock.
    pub answered_at: SystemTime,
}

impl Answer {
    /// An answer made by hand. PollBear makes the real ones; this is for
    /// testing a [`Sink`] of your own.
    ///
    /// ```
    /// use pollbear::{Answer, AnswerValue, Event};
    /// use std::time::SystemTime;
    ///
    /// let value = AnswerValue::Choice { index: 2, label: "Good".to_owned() };
    /// let event = Event::Answered(Answer::new("export-quality", "q1", value, SystemTime::now()));
    /// assert_eq!(event.survey_id(), "export-quality");
    /// ```
    pub fn new(
        survey_id: impl Into<String>,
        question_id: impl Into<String>,
        value: AnswerValue,
        answered_at: SystemTime,
    ) -> Self {
        Self {
            survey_id: survey_id.into(),
            question_id: question_id.into(),
            value,
            answered_at,
        }
    }
}

/// What was answered: an option, a number, or typed words.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnswerValue {
    /// The option at `index` of a [`QuestionKind::Choice`].
    Choice {
        /// Its place among the options, counting from zero.
        index: usize,
        /// What was written on it.
        label: String,
    },
    /// The number picked from a [`QuestionKind::Score`].
    Score {
        /// The number.
        score: u32,
    },
    /// The words typed into a [`FollowUp`].
    Text {
        /// The words, with the space around them trimmed, cut off at 1000
        /// characters.
        text: String,
    },
}

/// What happened to a card.
///
/// Every card reports `Shown` once, when it goes up. `Answered` or
/// `Dismissed` may follow. A card that is shown and then neither answered
/// nor dismissed was ignored, or taken away by the app.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// The card went up, whether a rule asked for it or the app did.
    Shown {
        /// The id of the survey on the card.
        survey_id: String,
    },
    /// They answered the question, or its follow-up.
    Answered(Answer),
    /// They closed the card without answering.
    Dismissed {
        /// The id of the survey that was on the card.
        survey_id: String,
    },
}

impl Event {
    /// The id of the survey this happened to.
    pub fn survey_id(&self) -> &str {
        match self {
            Event::Shown { survey_id } => survey_id,
            Event::Answered(answer) => &answer.survey_id,
            Event::Dismissed { survey_id } => survey_id,
        }
    }
}

/// Where answers go.
///
/// A sink is called on the UI thread every time a card is shown, answered or
/// dismissed, for every survey. It must return quickly: hand slow work such
/// as a network request to another thread.
///
/// It is never called from inside your own call into PollBear: a card you
/// show is reported on the next turn of the event loop.
///
/// For a plain closure use [`PollBear::on_event`](crate::PollBear::on_event).
pub trait Sink: Send + 'static {
    /// Something happened to a card.
    fn event(&mut self, event: &Event);
}

/// Where surveys come from.
///
/// A `Vec<Survey>` written in code is the source that exists today. A survey
/// from a source is asked when its rule allows, and can be shown by id with
/// [`PollBear::show_id`](crate::PollBear::show_id).
pub trait Source: Send + 'static {
    /// Every survey this source has. Read once, when the source is added.
    fn surveys(&self) -> Vec<Survey>;
}

impl Source for Vec<Survey> {
    fn surveys(&self) -> Vec<Survey> {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_builds_a_question_with_a_default_id() {
        let survey = Survey::choice("export-quality", "How was that export?", ["Bad", "Good"]);
        assert_eq!(survey.question.id, "q1");
        assert_eq!(survey.question.button_labels(), ["Bad", "Good"]);
        assert_eq!(
            survey.question.answer_at(1),
            Some(AnswerValue::Choice {
                index: 1,
                label: "Good".to_owned()
            })
        );
        assert_eq!(survey.question.answer_at(2), None);
        assert_eq!(survey.question.with_id("first").id, "first");
    }

    #[test]
    fn a_score_offers_every_number_in_its_range() {
        let question = Question::score("How likely?", 0, 10);
        assert_eq!(question.button_labels().len(), 11);
        assert_eq!(question.button_labels()[0], "0");
        assert_eq!(question.button_labels()[10], "10");
        assert_eq!(question.answer_at(7), Some(AnswerValue::Score { score: 7 }));
        assert_eq!(question.answer_at(11), None);

        // A score that does not start at zero answers with the number shown.
        let stars = Question::score("How was it?", 1, 5);
        assert_eq!(stars.button_labels(), ["1", "2", "3", "4", "5"]);
        assert_eq!(stars.answer_at(0), Some(AnswerValue::Score { score: 1 }));
        assert_eq!(stars.answer_at(4), Some(AnswerValue::Score { score: 5 }));
    }

    #[test]
    fn a_score_range_is_put_in_order_and_kept_small() {
        let backwards = Question::score("?", 5, 1);
        assert_eq!(backwards.button_labels(), ["1", "2", "3", "4", "5"]);
        let too_long = Question::score("?", 0, 100);
        assert_eq!(too_long.button_labels().len(), 11);
        let single = Question::score("?", 3, 3);
        assert_eq!(single.button_labels(), ["3", "4"]);
        // No number goes past 1000, which is as high as the table goes.
        let at_the_top = Question::score("?", u32::MAX, u32::MAX);
        assert_eq!(at_the_top.button_labels(), ["999", "1000"]);
        let near_the_top = Question::score("?", 995, 2000);
        assert_eq!(near_the_top.button_labels().len(), 6);
        assert_eq!(
            near_the_top.answer_at(5),
            Some(AnswerValue::Score { score: 1000 })
        );
    }

    #[test]
    fn labels_belong_to_scores_only() {
        let score = Question::score("How likely?", 0, 10).labels("Not likely", "Very likely");
        assert!(matches!(
            &score.kind,
            QuestionKind::Score { low_label: Some(low), high_label: Some(high), .. }
                if low == "Not likely" && high == "Very likely"
        ));
        let choice = Question::choice("A?", ["Yes", "No"]);
        assert_eq!(choice.clone().labels("x", "y"), choice);

        // An empty label is no label, so the card keeps no room for it.
        let bare = Question::score("How likely?", 0, 10);
        assert_eq!(bare.clone().labels("", "  "), bare);
        assert!(matches!(
            &bare.labels("Bad", "").kind,
            QuestionKind::Score { low_label: Some(low), high_label: None, .. } if low == "Bad"
        ));
    }

    #[test]
    fn a_follow_up_comes_after_the_answers_it_names() {
        let bad = AnswerValue::Choice {
            index: 0,
            label: "Bad".to_owned(),
        };
        let good = AnswerValue::Choice {
            index: 2,
            label: "Good".to_owned(),
        };
        let low = AnswerValue::Score { score: 3 };
        let high = AnswerValue::Score { score: 9 };

        let always = FollowUp::text("Why?");
        assert!(always.follows(&bad) && always.follows(&high));
        assert_eq!(always.id, "q2");

        let after_bad = FollowUp::text("What went wrong?").after_choices([0]);
        assert!(after_bad.follows(&bad));
        assert!(!after_bad.follows(&good));
        // A rule about options says nothing about a score.
        assert!(!after_bad.follows(&low));

        let detractors = FollowUp::text("What would make it better?").after_score_at_most(6);
        assert!(detractors.follows(&low));
        assert!(detractors.follows(&AnswerValue::Score { score: 6 }));
        assert!(!detractors.follows(&high));
        assert!(!detractors.follows(&bad));

        let promoters = FollowUp::text("What do you like most?").after_score_at_least(9);
        assert!(promoters.follows(&high));
        assert!(!promoters.follows(&low));
    }

    #[test]
    fn a_survey_carries_its_follow_up() {
        let survey = Survey::choice("s", "A?", ["Yes", "No"]).follow_up(
            FollowUp::text("Why?")
                .placeholder("A few words")
                .with_id("why"),
        );
        let follow_up = survey.follow_up.expect("set above");
        assert_eq!(follow_up.id, "why");
        assert_eq!(follow_up.placeholder.as_deref(), Some("A few words"));
    }

    #[test]
    fn a_survey_has_no_rule_until_given_one() {
        let survey = Survey::choice("a", "A?", ["Yes", "No"]);
        assert_eq!(survey.rule, None);
        let rule = Rule::on("export-finished").from_nth(3);
        assert_eq!(survey.when(rule.clone()).rule, Some(rule));
    }

    #[test]
    fn an_event_knows_its_survey() {
        let dismissed = Event::Dismissed {
            survey_id: "a".to_owned(),
        };
        assert_eq!(dismissed.survey_id(), "a");
        let shown = Event::Shown {
            survey_id: "c".to_owned(),
        };
        assert_eq!(shown.survey_id(), "c");
        let answered = Event::Answered(Answer {
            survey_id: "b".to_owned(),
            question_id: "q1".to_owned(),
            value: AnswerValue::Choice {
                index: 0,
                label: "Bad".to_owned(),
            },
            answered_at: SystemTime::now(),
        });
        assert_eq!(answered.survey_id(), "b");
    }

    #[test]
    fn a_vec_of_surveys_is_a_source() {
        let source = vec![Survey::choice("a", "A?", ["Yes", "No"])];
        assert_eq!(source.surveys().len(), 1);
    }
}
