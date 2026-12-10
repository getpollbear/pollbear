//! What the card looks like, written once.
//!
//! `paint` turns the card's current state into a handful of drawing calls.
//! Each platform supplies a [`Painter`] that carries them out with its own
//! graphics API, so the look is decided here and nowhere else.

use crate::layout::{self, Hit, Layout, Phase, Rect};
use crate::survey::Question;
use crate::theme::{Rgba, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FontRole {
    /// The question and the thank-you: slightly heavier.
    Question,
    /// Button labels.
    Label,
}

impl FontRole {
    /// Size in layout units.
    pub fn size(self) -> f64 {
        match self {
            FontRole::Question => layout::QUESTION_FONT,
            FontRole::Label => layout::LABEL_FONT,
        }
    }

    pub fn emphasized(self) -> bool {
        matches!(self, FontRole::Question)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align {
    Left,
    Center,
}

/// The drawing calls a platform has to provide. Coordinates are layout units
/// with a top-left origin.
pub(crate) trait Painter {
    /// The card's own background and edge, covering `width` by `height`.
    fn card(&mut self, width: f64, height: f64, radius: f64, background: Rgba, border: Rgba);
    fn fill_round_rect(&mut self, rect: Rect, radius: f64, color: Rgba);
    /// A stroked open path with round ends and joins.
    fn polyline(&mut self, points: &[(f64, f64)], width: f64, color: Rgba);
    /// Wrapped text starting at the top of `rect`.
    fn text(&mut self, text: &str, rect: Rect, font: FontRole, color: Rgba, align: Align);
    /// One line of text, centred vertically in `rect`.
    fn text_line(&mut self, text: &str, rect: Rect, font: FontRole, color: Rgba, align: Align);
}

/// Everything `paint` needs to know about the card right now.
pub(crate) struct Scene<'a> {
    pub question: Option<&'a Question>,
    pub layout: &'a Layout,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
}

pub(crate) fn paint(scene: &Scene<'_>, theme: &Theme, painter: &mut dyn Painter) {
    let layout = scene.layout;
    painter.card(
        layout.width,
        layout.height,
        layout::RADIUS,
        theme.background,
        theme.border,
    );
    let Some(question) = scene.question else {
        return;
    };

    if layout.phase == Phase::Thanks {
        paint_thanks(layout.thanks, theme, painter);
        return;
    }

    painter.text(
        &question.text,
        layout.question,
        FontRole::Question,
        theme.text,
        Align::Left,
    );

    // Close button: a wash under the pointer and a small cross.
    let close = layout.close;
    if scene.pressed == Some(Hit::Close) {
        painter.fill_round_rect(close, 5.0, theme.button_pressed);
    } else if scene.hover == Some(Hit::Close) {
        painter.fill_round_rect(close, 5.0, theme.button_hover);
    }
    const ARM: f64 = 3.5;
    let (cx, cy) = close.center();
    painter.polyline(
        &[(cx - ARM, cy - ARM), (cx + ARM, cy + ARM)],
        1.4,
        theme.muted,
    );
    painter.polyline(
        &[(cx + ARM, cy - ARM), (cx - ARM, cy + ARM)],
        1.4,
        theme.muted,
    );

    for (index, rect) in layout.options.iter().enumerate() {
        let hit = Some(Hit::Option(index));
        let fill = if scene.pressed == hit {
            theme.button_pressed
        } else if scene.hover == hit {
            theme.button_hover
        } else {
            theme.button
        };
        painter.fill_round_rect(*rect, layout::BUTTON_RADIUS, fill);
        if let Some(label) = question.options().get(index) {
            painter.text_line(label, *rect, FontRole::Label, theme.text, Align::Center);
        }
    }
}

fn paint_thanks(rect: Rect, theme: &Theme, painter: &mut dyn Painter) {
    let mid = rect.y + rect.h / 2.0;
    painter.polyline(
        &[
            (rect.x + 1.0, mid + 0.5),
            (rect.x + 5.5, mid + 5.0),
            (rect.x + 13.5, mid - 4.5),
        ],
        1.8,
        theme.success,
    );
    let text = Rect {
        x: rect.x + 23.0,
        y: rect.y,
        w: rect.w - 23.0,
        h: rect.h,
    };
    painter.text_line("Thanks", text, FontRole::Question, theme.text, Align::Left);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::survey::Survey;

    /// Records what was asked for, so tests can check the card's look
    /// without a screen.
    #[derive(Default)]
    struct Recorder {
        calls: Vec<String>,
        fills: Vec<Rgba>,
    }

    impl Painter for Recorder {
        fn card(&mut self, width: f64, height: f64, _radius: f64, _bg: Rgba, _border: Rgba) {
            self.calls.push(format!("card {width}x{height}"));
        }
        fn fill_round_rect(&mut self, _rect: Rect, _radius: f64, color: Rgba) {
            self.calls.push("fill".to_owned());
            self.fills.push(color);
        }
        fn polyline(&mut self, points: &[(f64, f64)], _width: f64, _color: Rgba) {
            self.calls.push(format!("line {}", points.len()));
        }
        fn text(&mut self, text: &str, _rect: Rect, _font: FontRole, _color: Rgba, _align: Align) {
            self.calls.push(format!("text {text}"));
        }
        fn text_line(
            &mut self,
            text: &str,
            _rect: Rect,
            _font: FontRole,
            _color: Rgba,
            _align: Align,
        ) {
            self.calls.push(format!("line-text {text}"));
        }
    }

    fn survey() -> Survey {
        Survey::choice("s", "How was that export?", ["Bad", "Fine", "Good"])
    }

    fn painted(phase: Phase, hover: Option<Hit>, pressed: Option<Hit>) -> Recorder {
        let survey = survey();
        let layout = layout::compute(&survey.question, phase, &|_, _| 16.0);
        let mut recorder = Recorder::default();
        paint(
            &Scene {
                question: Some(&survey.question),
                layout: &layout,
                hover,
                pressed,
            },
            &Theme::light(),
            &mut recorder,
        );
        recorder
    }

    #[test]
    fn question_card_draws_the_question_a_cross_and_each_answer() {
        let recorder = painted(Phase::Question, None, None);
        assert_eq!(
            recorder.calls,
            [
                "card 300x82",
                "text How was that export?",
                "line 2",
                "line 2",
                "fill",
                "line-text Bad",
                "fill",
                "line-text Fine",
                "fill",
                "line-text Good",
            ]
        );
    }

    #[test]
    fn hover_and_press_change_only_the_button_under_the_pointer() {
        let theme = Theme::light();
        let hovered = painted(Phase::Question, Some(Hit::Option(1)), None);
        assert_eq!(
            hovered.fills,
            [theme.button, theme.button_hover, theme.button]
        );
        let pressed = painted(Phase::Question, Some(Hit::Option(1)), Some(Hit::Option(1)));
        assert_eq!(
            pressed.fills,
            [theme.button, theme.button_pressed, theme.button]
        );
    }

    #[test]
    fn hovering_the_cross_puts_a_wash_under_it() {
        let recorder = painted(Phase::Question, Some(Hit::Close), None);
        assert_eq!(recorder.fills[0], Theme::light().button_hover);
        assert_eq!(recorder.fills.len(), 4);
    }

    #[test]
    fn thanks_card_has_a_tick_and_no_buttons() {
        let recorder = painted(Phase::Thanks, None, None);
        assert_eq!(
            recorder.calls,
            ["card 300x44", "line 3", "line-text Thanks"]
        );
    }

    #[test]
    fn an_empty_card_is_just_its_background() {
        let layout = Layout::default();
        let mut recorder = Recorder::default();
        paint(
            &Scene {
                question: None,
                layout: &layout,
                hover: None,
                pressed: None,
            },
            &Theme::dark(),
            &mut recorder,
        );
        assert_eq!(recorder.calls, ["card 0x0"]);
    }
}
