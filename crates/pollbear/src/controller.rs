//! The card's behaviour, written once.
//!
//! The controller owns what is being asked, where the pointer is, and what a
//! click does. A platform panel only draws what it is told and reports
//! pointer movement back, so nothing here is written twice. Everything in
//! this module runs on the UI thread.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::guard::guard;
use crate::layout::{self, Hit, Layout, Phase};
use crate::paint::{self, FontRole, Painter, Scene};
use crate::platform::Panel;
use crate::survey::{Answer, AnswerValue, Event, Sink, Survey};
use crate::theme::Theme;

/// How long the thank-you stays up before the card removes itself.
const THANKS_MS: u64 = 1200;

/// What the controller needs from a platform panel.
pub(crate) trait Surface {
    /// Height of `text` wrapped to `max_width`, in layout units.
    fn text_height(&self, text: &str, font: FontRole, max_width: f64) -> f64;
    /// Size the card, pin it to the host's corner and put it on screen
    /// without taking focus. Called again whenever the size changes.
    fn present(&self, width: f64, height: f64);
    /// Take the card off screen.
    fn dismiss(&self);
    /// Ask for the card to be painted again.
    fn redraw(&self);
    /// Run `f` once on the UI thread after `ms` milliseconds.
    fn after(&self, ms: u64, f: Box<dyn FnOnce()>);
}

struct State {
    survey: Option<Survey>,
    layout: Layout,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    sinks: Vec<Box<dyn Sink>>,
    /// Surveys that can be shown by id.
    catalog: Vec<Survey>,
}

pub(crate) struct Controller<S: Surface = Panel> {
    surface: S,
    state: RefCell<State>,
    /// Bumped on every show and hide, so a stale timer can tell it is stale.
    generation: Cell<u64>,
    /// Mirrors whether the card is up, readable from any thread.
    visible: Arc<AtomicBool>,
}

impl<S: Surface + 'static> Controller<S> {
    pub(crate) fn new(surface: S, visible: Arc<AtomicBool>) -> Rc<Self> {
        Rc::new(Self {
            surface,
            state: RefCell::new(State {
                survey: None,
                layout: Layout::default(),
                hover: None,
                pressed: None,
                sinks: Vec::new(),
                catalog: Vec::new(),
            }),
            generation: Cell::new(0),
            visible,
        })
    }

    pub(crate) fn surface(&self) -> &S {
        &self.surface
    }

    /// Show `survey` now, replacing whatever card is up.
    pub(crate) fn show(&self, survey: Survey) {
        self.generation.set(self.generation.get() + 1);
        let layout = self.measure(&survey, Phase::Question);
        {
            let mut state = self.state.borrow_mut();
            state.survey = Some(survey);
            state.layout = layout;
            state.hover = None;
            state.pressed = None;
        }
        self.present();
    }

    /// Show a survey from the catalog. Returns false if the id is unknown.
    pub(crate) fn show_id(&self, id: &str) -> bool {
        let survey = self
            .state
            .borrow()
            .catalog
            .iter()
            .find(|survey| survey.id == id)
            .cloned();
        match survey {
            Some(survey) => {
                self.show(survey);
                true
            }
            None => false,
        }
    }

    pub(crate) fn hide(&self) {
        self.generation.set(self.generation.get() + 1);
        {
            let mut state = self.state.borrow_mut();
            state.hover = None;
            state.pressed = None;
        }
        if self.visible.swap(false, Ordering::SeqCst) {
            self.surface.dismiss();
        }
    }

    pub(crate) fn add_sink(&self, sink: Box<dyn Sink>) {
        self.state.borrow_mut().sinks.push(sink);
    }

    /// Add surveys to the catalog. A survey with an id already present
    /// replaces the old one.
    pub(crate) fn add_surveys(&self, surveys: Vec<Survey>) {
        let mut state = self.state.borrow_mut();
        for survey in surveys {
            match state.catalog.iter_mut().find(|s| s.id == survey.id) {
                Some(existing) => *existing = survey,
                None => state.catalog.push(survey),
            }
        }
    }

    // --- Called by the platform panel -----------------------------------

    pub(crate) fn pointer_moved(&self, x: f64, y: f64) {
        let hit = self.hit(x, y);
        self.set_hover(hit);
    }

    pub(crate) fn pointer_left(&self) {
        self.set_hover(None);
    }

    pub(crate) fn pointer_down(&self, x: f64, y: f64) {
        let hit = self.hit(x, y);
        self.state.borrow_mut().pressed = hit;
        self.surface.redraw();
    }

    pub(crate) fn pointer_up(self: &Rc<Self>, x: f64, y: f64) {
        let hit = self.hit(x, y);
        let pressed = self.state.borrow_mut().pressed.take();
        self.surface.redraw();
        // A click counts only if it ends on the control it started on.
        if let Some(hit) = hit.filter(|h| Some(*h) == pressed) {
            self.activate(hit);
        }
    }

    pub(crate) fn paint(&self, dark: bool, painter: &mut dyn Painter) {
        let state = self.state.borrow();
        let scene = Scene {
            question: state.survey.as_ref().map(|survey| &survey.question),
            layout: &state.layout,
            hover: state.hover,
            pressed: state.pressed,
        };
        paint::paint(&scene, &Theme::for_dark(dark), painter);
    }

    /// Text metrics changed (a different screen scale, for instance): lay
    /// the card out again and put it back. Only Windows needs this today;
    /// AppKit measures in points, which do not change with the screen.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn relayout(&self) {
        let layout = {
            let state = self.state.borrow();
            state
                .survey
                .as_ref()
                .map(|survey| self.measure(survey, state.layout.phase))
        };
        if let Some(layout) = layout {
            self.state.borrow_mut().layout = layout;
            if self.visible.load(Ordering::SeqCst) {
                self.present();
            }
        }
    }

    /// The host window is going away.
    pub(crate) fn host_closed(&self) {
        self.hide();
    }

    /// Where a control is on the card right now. For tests and the self-test.
    #[cfg(any(test, feature = "selftest"))]
    pub(crate) fn rect_of(&self, hit: Hit) -> Option<layout::Rect> {
        self.state.borrow().layout.rect_of(hit)
    }

    // --- Internals ------------------------------------------------------

    fn measure(&self, survey: &Survey, phase: Phase) -> Layout {
        layout::compute(&survey.question, phase, &|text, max_width| {
            self.surface
                .text_height(text, FontRole::Question, max_width)
        })
    }

    fn present(&self) {
        let (width, height) = {
            let state = self.state.borrow();
            (state.layout.width, state.layout.height)
        };
        self.visible.store(true, Ordering::SeqCst);
        self.surface.present(width, height);
    }

    fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        self.state.borrow().layout.hit_test(x, y)
    }

    fn set_hover(&self, hover: Option<Hit>) {
        let changed = {
            let mut state = self.state.borrow_mut();
            let changed = state.hover != hover;
            state.hover = hover;
            changed
        };
        if changed {
            self.surface.redraw();
        }
    }

    /// The person clicked something on the card.
    fn activate(self: &Rc<Self>, hit: Hit) {
        let Some(survey) = self.state.borrow().survey.clone() else {
            return;
        };
        match hit {
            Hit::Close => {
                self.hide();
                self.emit(Event::Dismissed {
                    survey_id: survey.id,
                });
            }
            Hit::Option(index) => {
                let Some(label) = survey.question.options().get(index).cloned() else {
                    return;
                };
                let thanks = self.measure(&survey, Phase::Thanks);
                {
                    let mut state = self.state.borrow_mut();
                    state.layout = thanks;
                    state.hover = None;
                    state.pressed = None;
                }
                self.present();

                // Schedule the hide before calling out, so a sink that shows
                // another card is not cut short by this timer.
                let generation = self.generation.get();
                let weak = Rc::downgrade(self);
                self.surface.after(
                    THANKS_MS,
                    Box::new(move || {
                        if let Some(controller) = weak.upgrade()
                            && controller.generation.get() == generation
                        {
                            controller.hide();
                        }
                    }),
                );

                self.emit(Event::Answered(Answer {
                    survey_id: survey.id,
                    question_id: survey.question.id,
                    value: AnswerValue::Choice { index, label },
                    answered_at: SystemTime::now(),
                }));
            }
        }
    }

    /// Tell every sink. The sinks are taken out of the shared state first, so
    /// a sink may add another sink or show a new card without a double
    /// borrow. A sink is the host's code: if one panics, the others are still
    /// told and the panic stops here.
    fn emit(&self, event: Event) {
        let mut sinks = std::mem::take(&mut self.state.borrow_mut().sinks);
        for sink in sinks.iter_mut() {
            guard((), || sink.event(&event));
        }
        let mut state = self.state.borrow_mut();
        let added_meanwhile = std::mem::replace(&mut state.sinks, sinks);
        state.sinks.extend(added_meanwhile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::quietly;
    use std::sync::Mutex;

    /// A delay in milliseconds and what to run after it.
    type Timer = (u64, Box<dyn FnOnce()>);

    /// A panel that draws nothing and records what it was asked to do.
    #[derive(Default)]
    struct FakeSurface {
        presented: RefCell<Vec<(f64, f64)>>,
        dismissed: Cell<u32>,
        redraws: Cell<u32>,
        timers: RefCell<Vec<Timer>>,
    }

    impl Surface for FakeSurface {
        fn text_height(&self, _text: &str, _font: FontRole, _max_width: f64) -> f64 {
            16.0
        }
        fn present(&self, width: f64, height: f64) {
            self.presented.borrow_mut().push((width, height));
        }
        fn dismiss(&self) {
            self.dismissed.set(self.dismissed.get() + 1);
        }
        fn redraw(&self) {
            self.redraws.set(self.redraws.get() + 1);
        }
        fn after(&self, ms: u64, f: Box<dyn FnOnce()>) {
            self.timers.borrow_mut().push((ms, f));
        }
    }

    impl FakeSurface {
        fn fire_timers(&self) {
            let timers: Vec<_> = self.timers.borrow_mut().drain(..).collect();
            for (_, f) in timers {
                f();
            }
        }
    }

    struct Fixture {
        controller: Rc<Controller<FakeSurface>>,
        visible: Arc<AtomicBool>,
        events: Arc<Mutex<Vec<Event>>>,
    }

    fn fixture() -> Fixture {
        let visible = Arc::new(AtomicBool::new(false));
        let controller = Controller::new(FakeSurface::default(), visible.clone());
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        controller.add_sink(Box::new(Recorder(log)));
        Fixture {
            controller,
            visible,
            events,
        }
    }

    struct Recorder(Arc<Mutex<Vec<Event>>>);
    impl Sink for Recorder {
        fn event(&mut self, event: &Event) {
            self.0.lock().unwrap().push(event.clone());
        }
    }

    struct Panicker;
    impl Sink for Panicker {
        fn event(&mut self, _event: &Event) {
            panic!("a sink that panics");
        }
    }

    fn survey() -> Survey {
        Survey::choice(
            "export-quality",
            "How was that export?",
            ["Bad", "Fine", "Good"],
        )
    }

    fn click(controller: &Rc<Controller<FakeSurface>>, hit: Hit) {
        let (x, y) = controller.rect_of(hit).expect("control exists").center();
        controller.pointer_down(x, y);
        controller.pointer_up(x, y);
    }

    #[test]
    fn show_presents_the_card_at_its_measured_size() {
        let f = fixture();
        f.controller.show(survey());
        assert!(f.visible.load(Ordering::SeqCst));
        assert_eq!(*f.controller.surface().presented.borrow(), [(300.0, 82.0)]);
    }

    #[test]
    fn answering_reports_once_says_thanks_then_goes_away() {
        let f = fixture();
        f.controller.show(survey());
        click(&f.controller, Hit::Option(2));

        let events = f.events.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        let Event::Answered(answer) = &events[0] else {
            panic!("expected an answer, got {events:?}");
        };
        assert_eq!(answer.survey_id, "export-quality");
        assert_eq!(answer.question_id, "q1");
        assert_eq!(
            answer.value,
            AnswerValue::Choice {
                index: 2,
                label: "Good".to_owned()
            }
        );

        // The thank-you is a smaller card, still on screen.
        let surface = f.controller.surface();
        assert_eq!(surface.presented.borrow().last(), Some(&(300.0, 44.0)));
        assert!(f.visible.load(Ordering::SeqCst));
        assert_eq!(surface.timers.borrow().len(), 1);
        assert_eq!(surface.timers.borrow()[0].0, THANKS_MS);

        surface.fire_timers();
        assert!(!f.visible.load(Ordering::SeqCst));
        assert_eq!(surface.dismissed.get(), 1);
    }

    #[test]
    fn the_thank_you_cannot_be_clicked() {
        let f = fixture();
        f.controller.show(survey());
        click(&f.controller, Hit::Option(0));
        // Click where a button used to be.
        f.controller.pointer_down(150.0, 22.0);
        f.controller.pointer_up(150.0, 22.0);
        assert_eq!(f.events.lock().unwrap().len(), 1);
    }

    #[test]
    fn closing_reports_a_dismissal_and_hides_at_once() {
        let f = fixture();
        f.controller.show(survey());
        click(&f.controller, Hit::Close);
        assert_eq!(
            *f.events.lock().unwrap(),
            [Event::Dismissed {
                survey_id: "export-quality".to_owned()
            }]
        );
        assert!(!f.visible.load(Ordering::SeqCst));
        assert!(f.controller.surface().timers.borrow().is_empty());
    }

    #[test]
    fn a_press_that_ends_elsewhere_is_not_a_click() {
        let f = fixture();
        f.controller.show(survey());
        let (x, y) = f.controller.rect_of(Hit::Option(0)).unwrap().center();
        let (x2, y2) = f.controller.rect_of(Hit::Option(1)).unwrap().center();
        f.controller.pointer_down(x, y);
        f.controller.pointer_up(x2, y2);
        assert!(f.events.lock().unwrap().is_empty());
        assert!(f.visible.load(Ordering::SeqCst));
    }

    #[test]
    fn hover_redraws_only_when_the_control_under_the_pointer_changes() {
        let f = fixture();
        f.controller.show(survey());
        let surface = f.controller.surface();
        let (x, y) = f.controller.rect_of(Hit::Option(0)).unwrap().center();
        f.controller.pointer_moved(x, y);
        f.controller.pointer_moved(x + 1.0, y);
        assert_eq!(surface.redraws.get(), 1);
        f.controller.pointer_left();
        assert_eq!(surface.redraws.get(), 2);
    }

    #[test]
    fn a_stale_thanks_timer_does_not_hide_a_newer_card() {
        let f = fixture();
        f.controller.show(survey());
        click(&f.controller, Hit::Option(1));
        // A new card is shown before the first thank-you timer fires.
        f.controller.show(survey());
        f.controller.surface().fire_timers();
        assert!(f.visible.load(Ordering::SeqCst));
        assert_eq!(f.controller.surface().dismissed.get(), 0);
    }

    #[test]
    fn a_panicking_sink_does_not_stop_the_others_or_the_card() {
        let f = fixture();
        // The recorder from `fixture` hears the event first, then this sink
        // panics, and the recorder added after it must still be told.
        f.controller.add_sink(Box::new(Panicker));
        let late = Arc::new(Mutex::new(Vec::new()));
        f.controller.add_sink(Box::new(Recorder(late.clone())));

        f.controller.show(survey());
        quietly(|| click(&f.controller, Hit::Option(0)));

        assert_eq!(f.events.lock().unwrap().len(), 1);
        assert_eq!(late.lock().unwrap().len(), 1);
        // The card carried on to its thank-you and can still be hidden.
        f.controller.surface().fire_timers();
        assert!(!f.visible.load(Ordering::SeqCst));
    }

    #[test]
    fn a_sink_may_show_another_card_from_inside_its_callback() {
        struct Chain(std::rc::Weak<Controller<FakeSurface>>);
        // SAFETY: test-only; the controller and this sink stay on one thread.
        unsafe impl Send for Chain {}
        impl Sink for Chain {
            fn event(&mut self, event: &Event) {
                if event.survey_id() == "export-quality"
                    && let Some(controller) = self.0.upgrade()
                {
                    controller.show(Survey::choice("follow-up", "Why?", ["Slow", "Wrong"]));
                }
            }
        }

        let f = fixture();
        f.controller
            .add_sink(Box::new(Chain(Rc::downgrade(&f.controller))));
        f.controller.show(survey());
        click(&f.controller, Hit::Option(0));

        // The follow-up is up, and the first card's timer must not hide it.
        f.controller.surface().fire_timers();
        assert!(f.visible.load(Ordering::SeqCst));
        click(&f.controller, Hit::Option(1));
        let ids: Vec<String> = f
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.survey_id().to_owned())
            .collect();
        assert_eq!(ids, ["export-quality", "follow-up"]);
    }

    #[test]
    fn surveys_can_be_shown_by_id_and_replaced_by_id() {
        let f = fixture();
        f.controller.add_surveys(vec![survey()]);
        assert!(!f.controller.show_id("missing"));
        assert!(!f.visible.load(Ordering::SeqCst));

        f.controller.add_surveys(vec![Survey::choice(
            "export-quality",
            "Reworded?",
            ["No", "Yes"],
        )]);
        assert!(f.controller.show_id("export-quality"));
        // Two options now, so the second button is the last one.
        assert!(f.controller.rect_of(Hit::Option(1)).is_some());
        assert!(f.controller.rect_of(Hit::Option(2)).is_none());
    }

    #[test]
    fn hide_is_safe_to_call_when_nothing_is_showing() {
        let f = fixture();
        f.controller.hide();
        f.controller.hide();
        assert_eq!(f.controller.surface().dismissed.get(), 0);
    }

    #[test]
    fn relayout_presents_again_only_while_showing() {
        let f = fixture();
        f.controller.relayout();
        assert!(f.controller.surface().presented.borrow().is_empty());
        f.controller.show(survey());
        f.controller.relayout();
        assert_eq!(f.controller.surface().presented.borrow().len(), 2);
    }
}
