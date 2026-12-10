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
    pub id: String,
    pub question: Question,
    /// When PollBear may ask this on its own. Without a rule the survey is
    /// only ever shown when the app says so.
    pub rule: Option<Rule>,
}

impl Survey {
    pub fn new(id: impl Into<String>, question: Question) -> Self {
        Self {
            id: id.into(),
            question,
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

    /// A question with a row of one-click answers.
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
}

/// The question on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Question {
    /// Stable within its survey. Defaults to `"q1"`.
    pub id: String,
    pub text: String,
    pub kind: QuestionKind,
}

impl Question {
    /// A row of one-click answers.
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

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    /// The one-click answers, if this question has them.
    pub(crate) fn options(&self) -> &[String] {
        match &self.kind {
            QuestionKind::Choice { options } => options,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum QuestionKind {
    /// A row of one-click answers.
    Choice { options: Vec<String> },
}

/// What one person said to one question.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Answer {
    pub survey_id: String,
    pub question_id: String,
    pub value: AnswerValue,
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

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnswerValue {
    /// The option at `index` of a [`QuestionKind::Choice`].
    Choice { index: usize, label: String },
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
        survey_id: String,
    },
    Answered(Answer),
    /// They closed the card without answering.
    Dismissed {
        survey_id: String,
    },
}

impl Event {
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
    fn event(&mut self, event: &Event);
}

/// Where surveys come from.
///
/// A `Vec<Survey>` written in code is the source that exists today. A survey
/// from a source is asked when its rule allows, and can be shown by id with
/// [`PollBear::show_id`](crate::PollBear::show_id).
pub trait Source: Send + 'static {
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
        assert_eq!(survey.question.options(), ["Bad", "Good"]);
        assert_eq!(survey.question.with_id("first").id, "first");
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
