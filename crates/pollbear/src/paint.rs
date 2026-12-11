//! What the card looks like, written once.
//!
//! `paint` turns the card's current state into a handful of drawing calls.
//! Each platform supplies a [`Painter`] that carries them out with its own
//! graphics API, so the look is decided here and nowhere else.

use crate::layout::{self, Hit, Layout, Rect};
use crate::survey::{FollowUp, Question, QuestionKind};
use crate::theme::{Rgba, Theme};
use crate::words::Words;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FontRole {
    /// The question and the thank-you: slightly heavier.
    Question,
    /// Button labels.
    Label,
    /// The words under the ends of a score.
    Small,
}

impl FontRole {
    /// Size in layout units.
    pub fn size(self) -> f64 {
        match self {
            FontRole::Question => layout::QUESTION_FONT,
            FontRole::Label => layout::LABEL_FONT,
            FontRole::Small => layout::SMALL_FONT,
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
    Right,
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

/// What the card is showing.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Content<'a> {
    /// No survey yet: just the card.
    Nothing,
    Question(&'a Question),
    FollowUp(&'a FollowUp),
    Thanks,
}

/// Everything `paint` needs to know about the card right now.
pub(crate) struct Scene<'a> {
    pub content: Content<'a>,
    pub layout: &'a Layout,
    /// The card's own words, in the language it is in.
    pub words: &'a Words,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    /// The text box has the keyboard.
    pub typing: bool,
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
    match scene.content {
        Content::Nothing => {}
        Content::Thanks => paint_thanks(layout.thanks, &scene.words.thanks, theme, painter),
        Content::Question(question) => {
            paint_header(&question.text, scene, theme, painter);
            paint_answers(question, scene, theme, painter);
        }
        Content::FollowUp(follow_up) => {
            paint_header(&follow_up.text, scene, theme, painter);
            paint_text_box(scene, theme, painter);
        }
    }
}

/// The fill of a button, given what the pointer is doing to it.
fn wash(scene: &Scene<'_>, hit: Hit, theme: &Theme, at_rest: Option<Rgba>) -> Option<Rgba> {
    if scene.pressed == Some(hit) {
        Some(theme.button_pressed)
    } else if scene.hover == Some(hit) {
        Some(theme.button_hover)
    } else {
        at_rest
    }
}

/// The text at the top of the card, and the close button beside it.
fn paint_header(text: &str, scene: &Scene<'_>, theme: &Theme, painter: &mut dyn Painter) {
    let layout = scene.layout;
    painter.text(
        text,
        layout.question,
        FontRole::Question,
        theme.text,
        Align::Left,
    );

    // Close button: a wash under the pointer and a small cross.
    let close = layout.close;
    if let Some(fill) = wash(scene, Hit::Close, theme, None) {
        painter.fill_round_rect(close, 5.0, fill);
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
}

/// The things to click: a row of answers, a stack of them, or a score.
fn paint_answers(question: &Question, scene: &Scene<'_>, theme: &Theme, painter: &mut dyn Painter) {
    let layout = scene.layout;
    let labels = question.button_labels();
    for (index, rect) in layout.options.iter().enumerate() {
        if let Some(fill) = wash(scene, Hit::Option(index), theme, Some(theme.button)) {
            painter.fill_round_rect(*rect, layout::BUTTON_RADIUS, fill);
        }
        let Some(label) = labels.get(index) else {
            continue;
        };
        if layout.stacked {
            let inset = Rect {
                x: rect.x + layout::LABEL_INSET,
                w: (rect.w - 2.0 * layout::LABEL_INSET).max(0.0),
                ..*rect
            };
            painter.text_line(label, inset, FontRole::Label, theme.text, Align::Left);
        } else {
            painter.text_line(label, *rect, FontRole::Label, theme.text, Align::Center);
        }
    }

    if let QuestionKind::Score {
        low_label,
        high_label,
        ..
    } = &question.kind
    {
        if let Some(low) = low_label {
            painter.text_line(
                low,
                layout.low_label,
                FontRole::Small,
                theme.muted,
                Align::Left,
            );
        }
        if let Some(high) = high_label {
            painter.text_line(
                high,
                layout.high_label,
                FontRole::Small,
                theme.muted,
                Align::Right,
            );
        }
    }
}

/// The follow-up's text box, with Skip and Send under it. The platform's own
/// text field sits on top of the box and draws what is typed.
fn paint_text_box(scene: &Scene<'_>, theme: &Theme, painter: &mut dyn Painter) {
    let layout = scene.layout;
    // An edge and an inside, as one shape over another. Both are flattened
    // onto the card first, so that the inside hides the edge colour under it.
    let edge = if scene.typing {
        theme.accent
    } else {
        theme.field_border
    };
    painter.fill_round_rect(
        layout.text_box,
        layout::BUTTON_RADIUS,
        edge.over(theme.background),
    );
    painter.fill_round_rect(
        layout.text_box.inset(1.0),
        layout::BUTTON_RADIUS - 1.0,
        theme.field.over(theme.background),
    );

    // Skip is quiet until the pointer is on it; Send is a button.
    if let Some(fill) = wash(scene, Hit::Skip, theme, None) {
        painter.fill_round_rect(layout.skip, layout::BUTTON_RADIUS, fill);
    }
    painter.text_line(
        &scene.words.skip,
        layout.skip,
        FontRole::Label,
        theme.muted,
        Align::Center,
    );
    if let Some(fill) = wash(scene, Hit::Send, theme, Some(theme.button)) {
        painter.fill_round_rect(layout.send, layout::BUTTON_RADIUS, fill);
    }
    painter.text_line(
        &scene.words.send,
        layout.send,
        FontRole::Label,
        theme.text,
        Align::Center,
    );
}

fn paint_thanks(rect: Rect, thanks: &str, theme: &Theme, painter: &mut dyn Painter) {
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
    painter.text_line(thanks, text, FontRole::Question, theme.text, Align::Left);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Phase;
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
        let (content, layout) = match phase {
            Phase::Thanks => (Content::Thanks, layout::thanks()),
            _ => (
                Content::Question(&survey.question),
                layout::question(&survey.question, &|_, _, _| 16.0),
            ),
        };
        draw(content, &layout, hover, pressed, false)
    }

    fn draw(
        content: Content<'_>,
        layout: &Layout,
        hover: Option<Hit>,
        pressed: Option<Hit>,
        typing: bool,
    ) -> Recorder {
        draw_in(&Words::english(), content, layout, hover, pressed, typing)
    }

    /// The same, with the card's own words being `words`.
    fn draw_in(
        words: &Words,
        content: Content<'_>,
        layout: &Layout,
        hover: Option<Hit>,
        pressed: Option<Hit>,
        typing: bool,
    ) -> Recorder {
        let mut recorder = Recorder::default();
        paint(
            &Scene {
                content,
                layout,
                words,
                hover,
                pressed,
                typing,
            },
            &Theme::light(),
            &mut recorder,
        );
        recorder
    }

    /// A follow-up's layout, with every line 16 high and seven units a
    /// character wide.
    fn follow_up_layout(follow_up: &FollowUp, words: &Words) -> Layout {
        layout::follow_up(follow_up, words, &|_, _, _| 16.0, &|text, _| {
            text.chars().count() as f64 * 7.0
        })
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
                content: Content::Nothing,
                layout: &layout,
                words: &Words::english(),
                hover: None,
                pressed: None,
                typing: false,
            },
            &Theme::dark(),
            &mut recorder,
        );
        assert_eq!(recorder.calls, ["card 0x0"]);
    }

    #[test]
    fn a_score_draws_every_number_and_the_words_for_its_ends() {
        let survey = Survey::score("s", "How likely?", 0, 10).labels("Not likely", "Very likely");
        let layout = layout::question(&survey.question, &|_, _, _| 16.0);
        let recorder = draw(
            Content::Question(&survey.question),
            &layout,
            None,
            None,
            false,
        );
        let numbers: Vec<&String> = recorder
            .calls
            .iter()
            .filter(|call| call.starts_with("line-text ") && call.len() <= 12)
            .collect();
        assert_eq!(numbers.len(), 11);
        assert_eq!(numbers[0], "line-text 0");
        assert_eq!(numbers[10], "line-text 10");
        assert!(recorder.calls.contains(&"line-text Not likely".to_owned()));
        assert_eq!(
            recorder.calls.last().map(String::as_str),
            Some("line-text Very likely")
        );
        assert_eq!(recorder.fills.len(), 11);
    }

    #[test]
    fn a_follow_up_draws_its_question_a_box_and_two_buttons() {
        let follow_up = FollowUp::text("What went wrong?");
        let layout = follow_up_layout(&follow_up, &Words::english());
        let theme = Theme::light();

        let at_rest = draw(Content::FollowUp(&follow_up), &layout, None, None, false);
        assert_eq!(
            at_rest.calls,
            [
                "card 300x116",
                "text What went wrong?",
                "line 2",
                "line 2",
                "fill",
                "fill",
                "line-text Skip",
                "fill",
                "line-text Send",
            ]
        );
        // The box: an edge, then its inside. Then Send; Skip has no fill.
        assert_eq!(at_rest.fills[0], theme.field_border.over(theme.background));
        assert_eq!(at_rest.fills[2], theme.button);

        // With the keyboard, the edge of the box takes the accent colour.
        let typing = draw(Content::FollowUp(&follow_up), &layout, None, None, true);
        assert_eq!(typing.fills[0], theme.accent);

        // Skip gets a wash only under the pointer.
        let over_skip = draw(
            Content::FollowUp(&follow_up),
            &layout,
            Some(Hit::Skip),
            None,
            false,
        );
        assert_eq!(over_skip.fills.len(), 4);
        assert_eq!(over_skip.fills[2], theme.button_hover);
    }

    #[test]
    fn a_card_in_another_language_draws_that_languages_words() {
        let german = Words::for_language("de").expect("German is built in");
        let follow_up = FollowUp::text("Was ist schiefgelaufen?");
        let layout = follow_up_layout(&follow_up, &german);
        let asked = draw_in(
            &german,
            Content::FollowUp(&follow_up),
            &layout,
            None,
            None,
            false,
        );
        assert!(asked.calls.contains(&"line-text Überspringen".to_owned()));
        assert!(asked.calls.contains(&"line-text Senden".to_owned()));
        assert!(!asked.calls.iter().any(|call| call.ends_with("Skip")));

        let thanked = draw_in(
            &german,
            Content::Thanks,
            &layout::thanks(),
            None,
            None,
            false,
        );
        assert_eq!(
            thanked.calls.last().map(String::as_str),
            Some("line-text Danke")
        );
    }
}
