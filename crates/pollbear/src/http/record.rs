//! The row that leaves the app for each answer, and the small pieces it is
//! made of: a timestamp, and who (anonymously) it came from.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::json::quote;
use crate::survey::{AnswerValue, Event};

/// What is the same for every answer from this install of this app.
#[derive(Clone, Debug)]
pub(crate) struct Context {
    pub app_id: String,
    pub app_version: String,
    /// Random, made once per install, tied to nothing else.
    pub install_id: String,
}

/// One showing, answer or dismissal as a flat JSON object, ready to send.
///
/// `id` is the row's primary key. It is chosen here, not by the server, so
/// that sending the same answer twice cannot store it twice.
pub(crate) fn to_json(event: &Event, context: &Context, id: &str, now: SystemTime) -> String {
    let null = || "null".to_owned();
    let mut outcome = "answered";
    // A showing or a dismissal is about the whole card, not one question.
    let mut question_id = null();
    let mut choice_index = null();
    let mut choice_label = null();
    let mut score = None;
    let mut answer_text = None;
    let mut at = now;
    match event {
        Event::Shown { .. } => outcome = "shown",
        Event::Dismissed { .. } => outcome = "dismissed",
        Event::Answered(answer) => {
            question_id = quote(&answer.question_id);
            at = answer.answered_at;
            match &answer.value {
                AnswerValue::Choice { index, label } => {
                    choice_index = index.to_string();
                    choice_label = quote(label);
                }
                AnswerValue::Score { score: given } => score = Some(given.to_string()),
                AnswerValue::Text { text } => answer_text = Some(quote(text)),
            }
        }
    }

    let mut fields: Vec<(&str, String)> = vec![
        ("id", quote(id)),
        ("survey_id", quote(event.survey_id())),
        ("outcome", quote(outcome)),
        ("question_id", question_id),
        ("choice_index", choice_index),
        ("choice_label", choice_label),
    ];
    // These two came later than the table did. They are left out of a row
    // that does not use them, so that a table made before them still takes
    // every row it took before.
    if let Some(score) = score {
        fields.push(("score", score));
    }
    if let Some(answer_text) = answer_text {
        fields.push(("answer_text", answer_text));
    }
    fields.push(("occurred_at", quote(&iso8601(at))));
    fields.push(("app_id", quote(&context.app_id)));
    fields.push(("app_version", quote(&context.app_version)));
    fields.push(("install_id", quote(&context.install_id)));
    fields.push(("platform", quote(std::env::consts::OS)));
    fields.push(("sdk_version", quote(env!("CARGO_PKG_VERSION"))));

    let body: Vec<String> = fields
        .into_iter()
        .map(|(key, value)| format!("{}:{}", quote(key), value))
        .collect();
    format!("{{{}}}", body.join(","))
}

/// A UTC timestamp like `2026-12-10T07:15:02.123Z`.
pub(crate) fn iso8601(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since_epoch.as_secs() as i64;
    let millis = since_epoch.subsec_millis();
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let of_day = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

/// Days since 1970-01-01 to a calendar date. Howard Hinnant's algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Milliseconds since 1970, for ordering queued files.
pub(crate) fn unix_millis(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::survey::Answer;
    use std::time::Duration;

    fn context() -> Context {
        Context {
            app_id: "com.example.editor".to_owned(),
            app_version: "1.2.0".to_owned(),
            install_id: "11111111-2222-4333-8444-555555555555".to_owned(),
        }
    }

    fn at(secs: u64, millis: u32) -> SystemTime {
        UNIX_EPOCH + Duration::new(secs, millis * 1_000_000)
    }

    #[test]
    fn timestamps_are_iso8601_in_utc() {
        assert_eq!(iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        // A leap day, and the last second of a year.
        assert_eq!(iso8601(at(951_782_400, 0)), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso8601(at(1_767_225_599, 999)), "2025-12-31T23:59:59.999Z");
        assert_eq!(iso8601(at(1_796_886_902, 123)), "2026-12-10T07:15:02.123Z");
    }

    #[test]
    fn an_answer_becomes_a_flat_row() {
        let event = Event::Answered(Answer {
            survey_id: "export-quality".to_owned(),
            question_id: "q1".to_owned(),
            value: AnswerValue::Choice {
                index: 2,
                label: "Good \"enough\"".to_owned(),
            },
            answered_at: at(1_796_886_902, 123),
        });
        let json = to_json(&event, &context(), "abc", at(0, 0));
        assert_eq!(
            json,
            concat!(
                r#"{"id":"abc","survey_id":"export-quality","outcome":"answered","#,
                r#""question_id":"q1","choice_index":2,"choice_label":"Good \"enough\"","#,
                r#""occurred_at":"2026-12-10T07:15:02.123Z","app_id":"com.example.editor","#,
                r#""app_version":"1.2.0","install_id":"11111111-2222-4333-8444-555555555555","#
            )
            .to_owned()
                + &format!(
                    r#""platform":"{}","sdk_version":"{}"}}"#,
                    std::env::consts::OS,
                    env!("CARGO_PKG_VERSION")
                )
        );
    }

    #[test]
    fn a_score_is_a_number_of_its_own() {
        let event = Event::Answered(Answer {
            survey_id: "recommend".to_owned(),
            question_id: "q1".to_owned(),
            value: AnswerValue::Score { score: 7 },
            answered_at: at(1_796_886_902, 0),
        });
        let json = to_json(&event, &context(), "abc", at(0, 0));
        assert!(json.contains(
            r#""outcome":"answered","question_id":"q1","choice_index":null,"choice_label":null,"score":7,"occurred_at""#
        ));
        assert!(!json.contains("answer_text"));
    }

    #[test]
    fn typed_words_are_sent_as_text() {
        let event = Event::Answered(Answer {
            survey_id: "export-quality".to_owned(),
            question_id: "q2".to_owned(),
            value: AnswerValue::Text {
                text: "The audio was \"off\"\nby a second".to_owned(),
            },
            answered_at: at(1_796_886_902, 0),
        });
        let json = to_json(&event, &context(), "abc", at(0, 0));
        assert!(json.contains(
            r#""question_id":"q2","choice_index":null,"choice_label":null,"answer_text":"The audio was \"off\"\nby a second","occurred_at""#
        ));
        assert!(!json.contains("\"score\""));
    }

    #[test]
    fn a_choice_row_is_the_same_as_before_scores_and_text_existed() {
        let event = Event::Answered(Answer {
            survey_id: "s".to_owned(),
            question_id: "q1".to_owned(),
            value: AnswerValue::Choice {
                index: 0,
                label: "Bad".to_owned(),
            },
            answered_at: at(1_796_886_902, 0),
        });
        let json = to_json(&event, &context(), "abc", at(0, 0));
        assert!(!json.contains("score"));
        assert!(!json.contains("answer_text"));
    }

    #[test]
    fn a_showing_has_no_question_or_choice() {
        let event = Event::Shown {
            survey_id: "export-quality".to_owned(),
        };
        let json = to_json(&event, &context(), "abc", at(1_796_886_902, 0));
        assert!(json.contains(r#""survey_id":"export-quality","outcome":"shown""#));
        assert!(json.contains(r#""question_id":null,"choice_index":null,"choice_label":null"#));
        assert!(json.contains(r#""occurred_at":"2026-12-10T07:15:02.000Z""#));
    }

    #[test]
    fn a_dismissal_has_no_question_or_choice() {
        let event = Event::Dismissed {
            survey_id: "export-quality".to_owned(),
        };
        let json = to_json(&event, &context(), "abc", at(1_796_886_902, 0));
        assert!(json.contains(r#""outcome":"dismissed""#));
        assert!(json.contains(r#""question_id":null,"choice_index":null,"choice_label":null"#));
        assert!(json.contains(r#""occurred_at":"2026-12-10T07:15:02.000Z""#));
    }
}
