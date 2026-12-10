//! The row that leaves the app for each answer, and the small pieces it is
//! made of: a random id, a timestamp, and who (anonymously) it came from.

use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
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

/// One answer or dismissal as a flat JSON object, ready to send.
///
/// `id` is the row's primary key. It is chosen here, not by the server, so
/// that sending the same answer twice cannot store it twice.
pub(crate) fn to_json(event: &Event, context: &Context, id: &str, now: SystemTime) -> String {
    let (outcome, question_id, index, label, at) = match event {
        Event::Answered(answer) => match &answer.value {
            AnswerValue::Choice { index, label } => (
                "answered",
                answer.question_id.as_str(),
                Some(*index),
                Some(label.as_str()),
                answer.answered_at,
            ),
        },
        Event::Dismissed { .. } => ("dismissed", "", None, None, now),
    };

    let mut fields: Vec<(&str, String)> = vec![
        ("id", quote(id)),
        ("survey_id", quote(event.survey_id())),
        ("outcome", quote(outcome)),
    ];
    // A dismissal is about the whole card, not one question.
    fields.push((
        "question_id",
        if question_id.is_empty() {
            "null".to_owned()
        } else {
            quote(question_id)
        },
    ));
    fields.push((
        "choice_index",
        index.map_or_else(|| "null".to_owned(), |i| i.to_string()),
    ));
    fields.push((
        "choice_label",
        label.map_or_else(|| "null".to_owned(), quote),
    ));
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

/// A random version-4 UUID.
///
/// The randomness comes from the standard library's hash seeds, which the
/// operating system supplies. That is plenty for an id that only has to be
/// unique; it is not meant to be unguessable.
pub(crate) fn uuid_v4() -> String {
    let high = random_u64();
    let low = random_u64();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&high.to_be_bytes());
    bytes[8..].copy_from_slice(&low.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn random_u64() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // Each `RandomState` carries fresh keys seeded by the operating system.
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u128(unix_millis(SystemTime::now()));
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::survey::Answer;
    use std::collections::HashSet;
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
    fn ids_look_like_version_4_uuids_and_do_not_repeat() {
        let mut seen = HashSet::new();
        for _ in 0..2_000 {
            let id = uuid_v4();
            assert_eq!(id.len(), 36);
            let bytes = id.as_bytes();
            assert_eq!(bytes[14], b'4', "version nibble in {id}");
            assert!(
                matches!(bytes[19], b'8' | b'9' | b'a' | b'b'),
                "variant in {id}"
            );
            for (i, b) in bytes.iter().enumerate() {
                if matches!(i, 8 | 13 | 18 | 23) {
                    assert_eq!(*b, b'-');
                } else {
                    assert!(b.is_ascii_hexdigit());
                }
            }
            assert!(seen.insert(id), "duplicate id");
        }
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
