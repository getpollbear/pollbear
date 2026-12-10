//! Card geometry, shared by every platform.
//!
//! Units are logical points with a top-left origin. The platform layer scales
//! them to pixels and flips the axis where it needs to.

use crate::survey::Question;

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

const PAD_X: f64 = 14.0;
const PAD_Y: f64 = 12.0;
const CLOSE: f64 = 20.0;
const GAP: f64 = 6.0;
const ROW_GAP: f64 = 10.0;
const BUTTON_H: f64 = 30.0;
const THANKS_H: f64 = 20.0;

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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Question,
    Thanks,
}

/// Something on the card that can be clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Close,
    Option(usize),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
    pub phase: Phase,
    pub width: f64,
    pub height: f64,
    pub question: Rect,
    pub close: Rect,
    pub options: Vec<Rect>,
    pub thanks: Rect,
}

impl Layout {
    pub fn hit_test(&self, x: f64, y: f64) -> Option<Hit> {
        if self.phase != Phase::Question {
            return None;
        }
        if self.close.contains(x, y) {
            return Some(Hit::Close);
        }
        self.options
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Option)
    }

    #[cfg(any(test, feature = "selftest"))]
    pub fn rect_of(&self, hit: Hit) -> Option<Rect> {
        match hit {
            Hit::Close => Some(self.close),
            Hit::Option(i) => self.options.get(i).copied(),
        }
    }
}

/// Lay the card out. `question_height(text, max_width)` returns the height of
/// the question once wrapped to `max_width`.
pub(crate) fn compute(
    question: &Question,
    phase: Phase,
    question_height: &dyn Fn(&str, f64) -> f64,
) -> Layout {
    let inner = WIDTH - 2.0 * PAD_X;

    if phase == Phase::Thanks {
        return Layout {
            phase,
            width: WIDTH,
            height: 2.0 * PAD_Y + THANKS_H,
            thanks: Rect {
                x: PAD_X,
                y: PAD_Y,
                w: inner,
                h: THANKS_H,
            },
            ..Layout::default()
        };
    }

    let question_w = inner - CLOSE - GAP;
    let question_h = question_height(&question.text, question_w).ceil().max(16.0);
    let question_rect = Rect {
        x: PAD_X,
        y: PAD_Y,
        w: question_w,
        h: question_h,
    };
    // The close button hangs slightly into the padding so its glyph lines up
    // with the first line of text and the card's right edge.
    let close = Rect {
        x: WIDTH - PAD_X - CLOSE + 4.0,
        y: PAD_Y - 2.0,
        w: CLOSE,
        h: CLOSE,
    };

    let row_y = PAD_Y + question_h.max(CLOSE - 2.0) + ROW_GAP;
    let option_count = question.options().len();
    let count = option_count.max(1) as f64;
    let button_w = (inner - GAP * (count - 1.0)) / count;
    let options = (0..option_count)
        .map(|i| Rect {
            x: PAD_X + i as f64 * (button_w + GAP),
            y: row_y,
            w: button_w,
            h: BUTTON_H,
        })
        .collect();

    Layout {
        phase,
        width: WIDTH,
        height: row_y + BUTTON_H + PAD_Y,
        question: question_rect,
        close,
        options,
        thanks: Rect::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Question {
        Question::choice("How was that export?", ["Bad", "Fine", "Good"])
    }

    #[test]
    fn buttons_fill_the_row_without_overlapping() {
        let layout = compute(&card(), Phase::Question, &|_, _| 16.0);
        assert_eq!(layout.options.len(), 3);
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
        let two_lines = compute(&card(), Phase::Question, &|_, _| 32.0);
        let three_lines = compute(&card(), Phase::Question, &|_, _| 48.0);
        assert_eq!(three_lines.height - two_lines.height, 16.0);
        assert_eq!(three_lines.options[0].y - two_lines.options[0].y, 16.0);
    }

    #[test]
    fn short_question_still_clears_the_close_button() {
        // The first row is never shorter than the close button beside it.
        let layout = compute(&card(), Phase::Question, &|_, _| 4.0);
        assert!(layout.options[0].y >= layout.close.y + layout.close.h);
    }

    #[test]
    fn hit_test_finds_buttons_and_close() {
        let layout = compute(&card(), Phase::Question, &|_, _| 16.0);
        let (x, y) = layout.options[1].center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Option(1)));
        let (x, y) = layout.close.center();
        assert_eq!(layout.hit_test(x, y), Some(Hit::Close));
        assert_eq!(layout.hit_test(2.0, 2.0), None);
    }

    #[test]
    fn thanks_has_nothing_to_click() {
        let layout = compute(&card(), Phase::Thanks, &|_, _| 16.0);
        let (x, y) = layout.thanks.center();
        assert_eq!(layout.hit_test(x, y), None);
        assert!(layout.height < 60.0);
    }
}
