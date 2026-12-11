//! Card geometry, shared by every platform.
//!
//! Units are logical points with a top-left origin. The platform layer scales
//! them to pixels and flips the axis where it needs to.

use crate::paint::FontRole;
use crate::survey::{FollowUp, Question, QuestionKind};
use crate::words::Words;

/// Card width.
pub(crate) const WIDTH: f64 = 300.0;
/// Gap between the card and the host window's edges.
pub(crate) const MARGIN: f64 = 16.0;
/// Card corner radius. Unused on Windows, where the system rounds the window.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const RADIUS: f64 = 12.0;
pub(crate) const BUTTON_RADIUS: f64 = 7.0;
pub(crate) const QUESTION_FONT: f64 = 13.0;
pub(crate) const LABEL_FONT: f64 = 12.5;
pub(crate) const SMALL_FONT: f64 = 11.0;
/// How far a stacked answer's label sits in from the edge of its button.
pub(crate) const LABEL_INSET: f64 = 10.0;
/// How far typed text sits in from the edge of the text box.
pub(crate) const TEXT_BOX_INSET: f64 = 7.0;
/// The card shows this many answers at most.
pub(crate) const MAX_OPTIONS: usize = 8;

const PAD_X: f64 = 14.0;
const PAD_Y: f64 = 12.0;
const CLOSE: f64 = 20.0;
const GAP: f64 = 6.0;
const ROW_GAP: f64 = 10.0;
const BUTTON_H: f64 = 30.0;
const THANKS_H: f64 = 20.0;
/// A row holds this many answers at most; more are stacked.
const MAX_IN_ROW: usize = 4;
/// Space kept clear on each side of a label in a row.
const ROW_LABEL_PAD: f64 = 8.0;
const STACK_H: f64 = 28.0;
const SCORE_H: f64 = 28.0;
/// Gap between the numbers of a long score. A short one uses `GAP`.
const SCORE_GAP: f64 = 3.0;
const END_LABELS_H: f64 = 14.0;
const END_LABELS_GAP: f64 = 5.0;
/// Room for one line of typing. Longer text scrolls sideways.
const TEXT_BOX_H: f64 = 30.0;
const ACTION_H: f64 = 26.0;
const ACTION_GAP: f64 = 8.0;
/// The least Send and Skip are wide: what their English words need. A longer
/// word widens its button.
const SEND_W: f64 = 58.0;
const SKIP_W: f64 = 52.0;
/// Space kept clear on each side of the word on Send and on Skip.
const ACTION_PAD: f64 = 12.0;

/// Measures text: the height of `text` in `font` once wrapped to a width.
pub(crate) type Measure<'a> = &'a dyn Fn(&str, FontRole, f64) -> f64;

/// Measures text: the width of `text` in `font` on one line.
pub(crate) type MeasureWidth<'a> = &'a dyn Fn(&str, FontRole) -> f64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// The same rectangle, smaller by `by` on every side.
    pub fn inset(&self, by: f64) -> Rect {
        Rect {
            x: self.x + by,
            y: self.y + by,
            w: (self.w - 2.0 * by).max(0.0),
            h: (self.h - 2.0 * by).max(0.0),
        }
    }
}

/// What the card is showing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The question and its answers.
    #[default]
    Question,
    /// The follow-up and its text box.
    FollowUp,
    Thanks,
}

/// Something on the card that can be clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Close,
    Option(usize),
    /// Leave the follow-up unanswered.
    Skip,
    /// Send what was typed.
    Send,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
    pub phase: Phase,
    pub width: f64,
    pub height: f64,
    pub question: Rect,
    pub close: Rect,
    pub options: Vec<Rect>,
    /// The answers are one under another, each with its label on the left.
    pub stacked: bool,
    /// Where the words for the low and high end of a score go. Empty when
    /// there are none.
    pub low_label: Rect,
    pub high_label: Rect,
    /// The follow-up's text box and its two buttons.
    pub text_box: Rect,
    pub skip: Rect,
    pub send: Rect,
    pub thanks: Rect,
}

impl Layout {
    pub fn hit_test(&self, x: f64, y: f64) -> Option<Hit> {
        match self.phase {
            Phase::Thanks => None,
            Phase::Question => {
                if self.close.contains(x, y) {
                    return Some(Hit::Close);
                }
                self.options
                    .iter()
                    .position(|r| r.contains(x, y))
                    .map(Hit::Option)
            }
            Phase::FollowUp => {
                if self.close.contains(x, y) {
                    Some(Hit::Close)
                } else if self.skip.contains(x, y) {
                    Some(Hit::Skip)
                } else if self.send.contains(x, y) {
                    Some(Hit::Send)
                } else {
                    None
                }
            }
        }
    }

    /// Where `hit` is, if it is on the card in this phase.
    pub fn rect_of(&self, hit: Hit) -> Option<Rect> {
        match (self.phase, hit) {
            (Phase::Thanks, _) => None,
            (_, Hit::Close) => Some(self.close),
            (Phase::Question, Hit::Option(i)) => self.options.get(i).copied(),
            (Phase::FollowUp, Hit::Skip) => Some(self.skip),
            (Phase::FollowUp, Hit::Send) => Some(self.send),
            _ => None,
        }
    }
}

/// The top of a card: its text with the close button beside it. Returns the
/// two rectangles and where the next row starts.
fn header(text: &str, measure: Measure<'_>) -> (Rect, Rect, f64) {
    let inner = WIDTH - 2.0 * PAD_X;
    let text_w = inner - CLOSE - GAP;
    let text_h = measure(text, FontRole::Question, text_w).ceil().max(16.0);
    let text_rect = Rect {
        x: PAD_X,
        y: PAD_Y,
        w: text_w,
        h: text_h,
    };
    // The close button hangs slightly into the padding so its glyph lines up
    // with the first line of text and the card's right edge.
    let close = Rect {
        x: WIDTH - PAD_X - CLOSE + 4.0,
        y: PAD_Y - 2.0,
        w: CLOSE,
        h: CLOSE,
    };
    let row_y = PAD_Y + text_h.max(CLOSE - 2.0) + ROW_GAP;
    (text_rect, close, row_y)
}

/// A row of `count` equal buttons across the card, `gap` apart.
fn row(count: usize, y: f64, height: f64, gap: f64) -> Vec<Rect> {
    let inner = WIDTH - 2.0 * PAD_X;
    let n = count.max(1) as f64;
    let width = (inner - gap * (n - 1.0)) / n;
    (0..count)
        .map(|i| Rect {
            x: PAD_X + i as f64 * (width + gap),
            y,
            w: width,
            h: height,
        })
        .collect()
}

/// Lay out a question and its answers.
pub(crate) fn question(question: &Question, measure: Measure<'_>) -> Layout {
    let inner = WIDTH - 2.0 * PAD_X;
    let (question_rect, close, row_y) = header(&question.text, measure);
    let mut layout = Layout {
        phase: Phase::Question,
        width: WIDTH,
        question: question_rect,
        close,
        ..Layout::default()
    };

    match &question.kind {
        QuestionKind::Choice { options } => {
            let shown = &options[..options.len().min(MAX_OPTIONS)];
            let in_a_row = row(shown.len(), row_y, BUTTON_H, GAP);
            let fits = shown.len() <= MAX_IN_ROW && {
                let one_line = measure("Ag", FontRole::Label, 10_000.0);
                let room = in_a_row.first().map_or(inner, |r| r.w) - 2.0 * ROW_LABEL_PAD;
                shown
                    .iter()
                    .all(|label| measure(label, FontRole::Label, room) <= one_line + 0.5)
            };
            if fits {
                layout.options = in_a_row;
                layout.height = row_y + BUTTON_H + PAD_Y;
            } else {
                layout.stacked = true;
                layout.options = (0..shown.len())
                    .map(|i| Rect {
                        x: PAD_X,
                        y: row_y + i as f64 * (STACK_H + GAP),
                        w: inner,
                        h: STACK_H,
                    })
                    .collect();
                let bottom = layout.options.last().map_or(row_y, |r| r.y + r.h);
                layout.height = bottom + PAD_Y;
            }
        }
        QuestionKind::Score {
            min,
            max,
            low_label,
            high_label,
        } => {
            let count = (max - min) as usize + 1;
            let gap = if count > 6 { SCORE_GAP } else { GAP };
            layout.options = row(count, row_y, SCORE_H, gap);
            let mut bottom = row_y + SCORE_H;
            if low_label.is_some() || high_label.is_some() {
                let y = bottom + END_LABELS_GAP;
                layout.low_label = Rect {
                    x: PAD_X,
                    y,
                    w: inner / 2.0,
                    h: END_LABELS_H,
                };
                layout.high_label = Rect {
                    x: PAD_X + inner / 2.0,
                    y,
                    w: inner / 2.0,
                    h: END_LABELS_H,
                };
                bottom = y + END_LABELS_H;
            }
            layout.height = bottom + PAD_Y;
        }
    }
    layout
}

/// Lay out a follow-up: its question, a text box, and Skip and Send.
pub(crate) fn follow_up(
    follow_up: &FollowUp,
    words: &Words,
    measure: Measure<'_>,
    width: MeasureWidth<'_>,
) -> Layout {
    let inner = WIDTH - 2.0 * PAD_X;
    let (question_rect, close, row_y) = header(&follow_up.text, measure);
    let actions_y = row_y + TEXT_BOX_H + ACTION_GAP;
    // Each button is as wide as its word needs and no narrower than its
    // English one, so an English card looks as it always has. Neither takes
    // more than half the row, so that both always fit.
    let most = (inner - GAP) / 2.0;
    let fitted = |word: &str, least: f64| {
        (width(word, FontRole::Label).ceil() + 2.0 * ACTION_PAD).clamp(least, most)
    };
    let send_w = fitted(&words.send, SEND_W);
    let skip_w = fitted(&words.skip, SKIP_W);
    let send = Rect {
        x: WIDTH - PAD_X - send_w,
        y: actions_y,
        w: send_w,
        h: ACTION_H,
    };
    Layout {
        phase: Phase::FollowUp,
        width: WIDTH,
        height: actions_y + ACTION_H + PAD_Y,
        question: question_rect,
        close,
        text_box: Rect {
            x: PAD_X,
            y: row_y,
            w: inner,
            h: TEXT_BOX_H,
        },
        skip: Rect {
            x: send.x - GAP - skip_w,
            y: actions_y,
            w: skip_w,
            h: ACTION_H,
        },
        send,
        ..Layout::default()
    }
}

/// Lay out the thank-you.
pub(crate) fn thanks() -> Layout {
    Layout {
        phase: Phase::Thanks,
        width: WIDTH,
        height: 2.0 * PAD_Y + THANKS_H,
        thanks: Rect {
            x: PAD_X,
            y: PAD_Y,
            w: WIDTH - 2.0 * PAD_X,
            h: THANKS_H,
        },
        ..Layout::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every line is 16 high and nothing ever wraps.
    fn flat(_text: &str, _font: FontRole, _max_width: f64) -> f64 {
        16.0
    }

    /// Text is seven units a character and wraps when it runs out of room.
    fn by_length(text: &str, _font: FontRole, max_width: f64) -> f64 {
        let lines = (text.chars().count() as f64 * 7.0 / max_width.max(1.0)).ceil();
        16.0 * lines.max(1.0)
    }

    /// Text is seven units a character wide.
    fn seven_a_letter(text: &str, _font: FontRole) -> f64 {
        text.chars().count() as f64 * 7.0
    }

    fn card() -> Question {
        Question::choice("How was that export?", ["Bad", "Fine", "Good"])
    }

    /// A follow-up laid out with the card's words being `words`.
    fn follow_up_in(words: &Words) -> Layout {
        follow_up(
            &FollowUp::text("What went wrong?"),
            words,
            &flat,
            &seven_a_letter,
        )
    }

    fn laid_out(question: &Question) -> Layout {
        super::question(question, &flat)
    }

    #[test]
    fn buttons_fill_the_row_without_overlapping() {
        let layout = laid_out(&card());
        assert_eq!(layout.options.len(), 3);
        assert!(!layout.stacked);
        let first = layout.options[0];
        let last = layout.options[2];
        assert_eq!(first.x, PAD_X);
        assert!((last.x + last.w - (WIDTH - PAD_X)).abs() < 1e-9);
        for pair in layout.options.windows(2) {
            assert!((pair[1].x - (pair[0].x + pair[0].w) - GAP).abs() < 1e-9);
        }
        assert!(layout.height > first.y + first.h);
    }

    #[test]
    fn taller_question_pushes_the_buttons_down() {
        let two_lines = super::question(&card(), &|_, _, _| 32.0);
        let three_lines = super::question(&card(), &|_, _, _| 48.0);
        assert_eq!(three_lines.height - two_lines.height, 16.0);
        assert_eq!(three_lines.options[0].y - two_lines.options[0].y, 16.0);
    }

    #[test]
    fn short_question_still_clears_the_close_button() {
        // The first row is never shorter than the close button beside it.
        let layout = super::question(&card(), &|_, _, _| 4.0);
        assert!(layout.options[0].y >= layout.close.y + layout.close.h);
    }

    #[test]
    fn hit_test_finds_buttons_and_close() {
        let layout = laid_out(&card());
        let (x, y) = layout.options[1].center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Option(1)));
        let (x, y) = layout.close.center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Close));
        assert_eq!(layout.hit_test(2.0, 2.0), None);
    }

    #[test]
    fn thanks_has_nothing_to_click() {
        let layout = thanks();
        let (x, y) = layout.thanks.center();
        assert_eq!(layout.hit_test(x, y), None);
        assert!(layout.height < 60.0);
        assert_eq!(layout.rect_of(Hit::Close), None);
    }

    #[test]
    fn up_to_four_short_answers_share_a_row() {
        let four = Question::choice("Which?", ["One", "Two", "Three", "Four"]);
        let layout = super::question(&four, &by_length);
        assert!(!layout.stacked);
        assert_eq!(layout.options.len(), 4);
        let top = layout.options[0].y;
        assert!(layout.options.iter().all(|r| r.y == top));
    }

    #[test]
    fn five_answers_are_stacked() {
        let five = Question::choice(
            "How did you hear about us?",
            ["A friend", "YouTube", "Discord", "Search", "Somewhere else"],
        );
        let layout = super::question(&five, &by_length);
        assert!(layout.stacked);
        assert_eq!(layout.options.len(), 5);
        for pair in layout.options.windows(2) {
            assert_eq!(pair[1].y - pair[0].y, STACK_H + GAP);
            assert_eq!(pair[1].x, PAD_X);
            assert_eq!(pair[1].w, WIDTH - 2.0 * PAD_X);
        }
        let last = layout.options[4];
        assert_eq!(layout.height, last.y + last.h + PAD_Y);
        // And each is still something that can be clicked.
        let (x, y) = last.center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Option(4)));
    }

    #[test]
    fn an_answer_too_long_for_its_share_of_a_row_stacks_them_all() {
        let wordy = Question::choice("Which?", ["Yes", "Only on the weekends"]);
        assert!(super::question(&wordy, &by_length).stacked);
        let terse = Question::choice("Which?", ["Yes", "No"]);
        assert!(!super::question(&terse, &by_length).stacked);
    }

    #[test]
    fn no_more_than_eight_answers_are_shown() {
        let many = Question::choice("Which?", (0..12).map(|n| format!("Option {n}")));
        let layout = super::question(&many, &by_length);
        assert_eq!(layout.options.len(), MAX_OPTIONS);
        let (x, y) = layout.options[MAX_OPTIONS - 1].center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Option(MAX_OPTIONS - 1)));
    }

    #[test]
    fn a_score_of_eleven_numbers_fits_across_the_card() {
        let score = Question::score("How likely?", 0, 10);
        let layout = laid_out(&score);
        assert_eq!(layout.options.len(), 11);
        assert!(!layout.stacked);
        let first = layout.options[0];
        let last = layout.options[10];
        assert_eq!(first.x, PAD_X);
        assert!((last.x + last.w - (WIDTH - PAD_X)).abs() < 1e-9);
        // Wide enough for two digits and to be hit with a pointer.
        assert!(first.w >= 20.0, "each number is {} wide", first.w);
        for pair in layout.options.windows(2) {
            assert!((pair[1].x - (pair[0].x + pair[0].w) - SCORE_GAP).abs() < 1e-9);
        }
        // With no words for the ends, nothing is set aside for them.
        assert_eq!(layout.low_label, Rect::default());
        assert_eq!(layout.height, first.y + SCORE_H + PAD_Y);
    }

    #[test]
    fn a_short_score_gets_roomier_buttons() {
        let stars = Question::score("How was it?", 1, 5);
        let layout = laid_out(&stars);
        assert_eq!(layout.options.len(), 5);
        assert!(
            (layout.options[1].x - (layout.options[0].x + layout.options[0].w) - GAP).abs() < 1e-9
        );
    }

    #[test]
    fn words_for_the_ends_of_a_score_go_under_it() {
        let plain = laid_out(&Question::score("How likely?", 0, 10));
        let labelled =
            laid_out(&Question::score("How likely?", 0, 10).labels("Not likely", "Very likely"));
        assert_eq!(
            labelled.height - plain.height,
            END_LABELS_GAP + END_LABELS_H
        );
        let numbers_bottom = labelled.options[0].y + labelled.options[0].h;
        assert!(labelled.low_label.y >= numbers_bottom);
        assert_eq!(labelled.low_label.x, PAD_X);
        assert!((labelled.high_label.x + labelled.high_label.w - (WIDTH - PAD_X)).abs() < 1e-9);
    }

    #[test]
    fn a_follow_up_has_a_box_and_two_buttons() {
        let layout = follow_up_in(&Words::english());
        assert_eq!(layout.phase, Phase::FollowUp);
        assert!(layout.options.is_empty());
        assert_eq!(layout.text_box.w, WIDTH - 2.0 * PAD_X);
        assert!(layout.text_box.y >= layout.close.y + layout.close.h);
        assert!(layout.send.y >= layout.text_box.y + layout.text_box.h);
        // Send is at the right edge, with Skip to its left.
        assert!((layout.send.x + layout.send.w - (WIDTH - PAD_X)).abs() < 1e-9);
        assert!(layout.skip.x + layout.skip.w <= layout.send.x);
        assert_eq!(layout.height, layout.send.y + layout.send.h + PAD_Y);

        let (x, y) = layout.send.center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Send));
        let (x, y) = layout.skip.center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Skip));
        let (x, y) = layout.close.center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Close));
        // The box belongs to the platform's own text field, not to us.
        let (x, y) = layout.text_box.center();
        assert_eq!(layout.hit_test(x, y), None);
        assert_eq!(layout.rect_of(Hit::Option(0)), None);
    }

    #[test]
    fn the_english_buttons_are_as_wide_as_they_always_were() {
        let layout = follow_up_in(&Words::english());
        assert_eq!(layout.send.w, SEND_W);
        assert_eq!(layout.skip.w, SKIP_W);
    }

    #[test]
    fn a_longer_word_widens_its_button() {
        let german = Words::for_language("de").expect("German is built in");
        let layout = follow_up_in(&german);
        // Each word has room on both sides.
        assert_eq!(layout.skip.w, 12.0 * 7.0 + 2.0 * ACTION_PAD);
        assert_eq!(layout.send.w, 6.0 * 7.0 + 2.0 * ACTION_PAD);
        // Send is still at the right edge with Skip beside it, and both are
        // on the card.
        assert!((layout.send.x + layout.send.w - (WIDTH - PAD_X)).abs() < 1e-9);
        assert!((layout.send.x - (layout.skip.x + layout.skip.w) - GAP).abs() < 1e-9);
        assert!(layout.skip.x >= PAD_X);
        // A wider button does not make the card any taller.
        assert_eq!(layout.height, follow_up_in(&Words::english()).height);
        let (x, y) = layout.skip.center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Skip));
    }

    #[test]
    fn two_very_long_words_still_share_the_row() {
        let wordy = Words::english()
            .skip("Ask me about this some other time")
            .send("Send this to the people who made it");
        let layout = follow_up_in(&wordy);
        assert!((layout.skip.x - PAD_X).abs() < 1e-9);
        assert!((layout.send.x + layout.send.w - (WIDTH - PAD_X)).abs() < 1e-9);
        assert!(layout.skip.x + layout.skip.w <= layout.send.x);
        assert_eq!(layout.skip.w, layout.send.w);
    }

    #[test]
    fn every_built_in_language_fits_its_buttons_on_the_card() {
        for tag in Words::languages() {
            let words = Words::for_language(tag).expect("listed, so built in");
            let layout = follow_up_in(&words);
            let most = (WIDTH - 2.0 * PAD_X - GAP) / 2.0;
            // Narrower than the most a button may be: the word was not cut.
            assert!(layout.skip.w < most, "{tag}: Skip needs {}", layout.skip.w);
            assert!(layout.send.w < most, "{tag}: Send needs {}", layout.send.w);
            assert!(layout.skip.x >= PAD_X, "{tag}: Skip starts off the card");
        }
    }

    #[test]
    fn a_rectangle_can_be_made_smaller_all_round() {
        let rect = Rect {
            x: 10.0,
            y: 20.0,
            w: 100.0,
            h: 40.0,
        };
        assert_eq!(
            rect.inset(1.0),
            Rect {
                x: 11.0,
                y: 21.0,
                w: 98.0,
                h: 38.0
            }
        );
        assert_eq!(rect.inset(60.0).w, 0.0);
    }
}
