//! The card's behaviour, written once.
//!
//! The controller owns what is being asked, where the pointer is, what a
//! click does, and whether this is a moment to ask at all. A platform panel
//! only draws what it is told and reports pointer movement back, so nothing
//! here is written twice. Everything in this module runs on the UI thread.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::clock::{now_ms, to_ms};
use crate::guard::guard;
use crate::layout::{self, Hit, Layout, Phase};
use crate::memory::{self, FLUSH_AFTER, Memory, Notebook, Store};
use crate::paint::{self, Content, FontRole, Painter, Scene};
use crate::platform::Panel;
use crate::rules::{Limits, Moment, Rule, Skip};
use crate::survey::{Answer, AnswerValue, Event, FollowUp, Sink, Survey};
use crate::theme::Theme;
use crate::words::Words;

/// How long the thank-you stays up before the card removes itself.
const THANKS_MS: u64 = 1200;

/// The most that is kept of what someone types into a follow-up.
pub(crate) const MAX_TEXT: usize = 1000;

/// A delayed card whose timer is this late is not coming: the timer was
/// lost. Its wait then stops counting as a card on its way, so that one lost
/// timer cannot hold every rule back for the rest of the run.
const WAIT_GRACE: Duration = Duration::from_secs(10);

/// What a handle on any thread can read without a trip to the UI thread.
#[derive(Debug, Default)]
pub(crate) struct Flags {
    /// A card is up.
    pub visible: AtomicBool,
    /// The app said this is a bad moment for a card.
    pub quiet: AtomicBool,
}

/// Whether a survey gets asked, or why not.
pub(crate) type Decision = Result<(), Skip>;

/// What the controller needs from a platform panel.
pub(crate) trait Surface {
    /// Height of `text` wrapped to `max_width`, in layout units.
    fn text_height(&self, text: &str, font: FontRole, max_width: f64) -> f64;
    /// Width of `text` on one line, in layout units.
    fn text_width(&self, text: &str, font: FontRole) -> f64;
    /// Size the card, pin it to the host's corner and put it on screen
    /// without taking focus. Called again whenever the size changes.
    fn present(&self, width: f64, height: f64);
    /// Take the card off screen.
    fn dismiss(&self);
    /// Ask for the card to be painted again.
    fn redraw(&self);
    /// Run `f` once on the UI thread after `ms` milliseconds.
    fn after(&self, ms: u64, f: Box<dyn FnOnce()>);
    /// Put a text box on the card at `rect`, showing `placeholder` until
    /// something is typed. If the box is already up, move it and keep what
    /// is in it. The box takes the keyboard only when the person clicks into
    /// it or their screen reader asks for the keyboard to be there, and
    /// tells the controller through `text_focus_changed`, `text_submitted`
    /// and `text_cancelled`.
    fn show_text_box(&self, _rect: layout::Rect, _placeholder: &str) {}
    /// Take the text box away and forget what is in it. If it had the
    /// keyboard, the host gets it back.
    fn hide_text_box(&self) {}
    /// What has been typed into the text box.
    fn text_box_text(&self) -> String {
        String::new()
    }
    /// What is on the card has changed: another question, a follow-up, the
    /// thank-you, or nothing at all. A panel that tells a screen reader
    /// what the card holds reads it again from `Controller::items`.
    fn content_changed(&self) {}
    /// Say `text` to someone using a screen reader, without taking them
    /// away from what they are doing.
    fn announce(&self, _text: &str) {}
}

/// One thing on the card, as it is told to someone who cannot see it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub kind: ItemKind,
    /// What a screen reader says for it.
    pub label: String,
    /// Where it is on the card, in layout units.
    pub rect: layout::Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemKind {
    /// Words to be read: the question, or the thank-you.
    Text,
    /// Something to press, and what pressing it does.
    Button(Hit),
}

struct State {
    survey: Option<Survey>,
    /// The card's own words, in the language the app says it is in.
    words: Words,
    layout: Layout,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    /// The button the keyboard is on, where a platform lets it be on one.
    focus: Option<Hit>,
    /// The follow-up's text box has the keyboard.
    typing: bool,
    sinks: Vec<Box<dyn Sink>>,
    /// Surveys that can be shown by id, or asked by their rule.
    catalog: Vec<Survey>,
    limits: Limits,
    /// Set while a rule's card waits out its delay.
    waiting: Option<Wait>,
}

/// A rule's card waiting out its delay.
#[derive(Clone, Copy, Debug)]
struct Wait {
    /// Tells one wait from the next.
    number: u64,
    /// When its timer is due.
    due: Instant,
}

pub(crate) struct Controller<S: Surface = Panel> {
    surface: S,
    state: RefCell<State>,
    /// Bumped on every show and hide, so a stale timer can tell it is stale.
    generation: Cell<u64>,
    flags: Arc<Flags>,
    /// What has happened and been asked so far. Replaced when the app says
    /// where to keep it.
    notes: RefCell<Rc<RefCell<Notebook>>>,
    /// Numbers each [`Wait`].
    waits: Cell<u64>,
    /// What has happened to cards and not been told to the sinks yet,
    /// oldest first.
    news: RefCell<VecDeque<Event>>,
    /// The sinks are being told right now.
    telling: Cell<bool>,
    #[cfg(test)]
    fixed_now: Cell<Option<u64>>,
    #[cfg(test)]
    fixed_roll: Cell<Option<f64>>,
}

impl<S: Surface + 'static> Controller<S> {
    pub(crate) fn new(surface: S, flags: Arc<Flags>) -> Rc<Self> {
        Rc::new(Self {
            surface,
            state: RefCell::new(State {
                survey: None,
                words: Words::english(),
                layout: Layout::default(),
                hover: None,
                pressed: None,
                focus: None,
                typing: false,
                sinks: Vec::new(),
                catalog: Vec::new(),
                limits: Limits::default(),
                waiting: None,
            }),
            generation: Cell::new(0),
            flags,
            notes: RefCell::new(Rc::new(RefCell::new(Notebook::unkept(now_ms())))),
            waits: Cell::new(0),
            news: RefCell::new(VecDeque::new()),
            telling: Cell::new(false),
            #[cfg(test)]
            fixed_now: Cell::new(None),
            #[cfg(test)]
            fixed_roll: Cell::new(None),
        })
    }

    pub(crate) fn surface(&self) -> &S {
        &self.surface
    }

    /// Show `survey` now, replacing whatever card is up. Rules and limits
    /// are not consulted, but the card is remembered, so they count it.
    pub(crate) fn show(self: &Rc<Self>, survey: Survey) {
        // Shown because the app said so: it goes up even if it cannot be
        // remembered.
        let _ = self.put_up(survey, false);
    }

    /// Show a survey from the catalog. Returns false if the id is unknown.
    pub(crate) fn show_id(self: &Rc<Self>, id: &str) -> bool {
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

    /// Take the card away, and call off one that is waiting out its delay.
    pub(crate) fn hide(&self) {
        self.generation.set(self.generation.get() + 1);
        {
            let mut state = self.state.borrow_mut();
            state.hover = None;
            state.pressed = None;
            state.focus = None;
            state.typing = false;
            state.waiting = None;
        }
        // Before the card goes, so that the keyboard is handed back to the
        // host while the card can still give it up.
        self.surface.hide_text_box();
        if self.flags.visible.swap(false, Ordering::SeqCst) {
            self.surface.dismiss();
            self.surface.content_changed();
        }
    }

    pub(crate) fn add_sink(&self, sink: Box<dyn Sink>) {
        self.state.borrow_mut().sinks.push(sink);
    }

    /// Add surveys to the catalog. A survey with an id already present
    /// replaces the old one, rule included.
    pub(crate) fn add_surveys(&self, surveys: Vec<Survey>) {
        let mut state = self.state.borrow_mut();
        for survey in surveys {
            match state.catalog.iter_mut().find(|s| s.id == survey.id) {
                Some(existing) => *existing = survey,
                None => state.catalog.push(survey),
            }
        }
    }

    pub(crate) fn set_limits(&self, limits: Limits) {
        self.state.borrow_mut().limits = limits;
    }

    /// Change the card's own words. A card that is up is put up again in
    /// them, where it is and as far along as it is.
    pub(crate) fn set_words(&self, words: Words) {
        {
            let mut state = self.state.borrow_mut();
            if state.words == words {
                return;
            }
            state.words = words;
        }
        self.relayout();
    }

    /// What a screen reader calls the card as a whole.
    #[cfg_attr(not(any(target_os = "macos", windows, test)), allow(dead_code))]
    pub(crate) fn card_name(&self) -> String {
        self.state.borrow().words.survey.clone()
    }

    // --- When to ask ----------------------------------------------------

    /// Something happened in the app. Count it and, if a survey was waiting
    /// for it and this is a good moment, ask. What was decided is explained
    /// on standard error when that is switched on.
    pub(crate) fn track(self: &Rc<Self>, event: &str, now: u64) {
        for (survey_id, decision) in self.decide(event, now) {
            explain(&survey_id, &decision);
        }
    }

    /// The working part of [`Controller::track`]. Returns the decision for
    /// each survey that was waiting for `event`, in catalog order, up to and
    /// including the one that is asked. One event asks at most one survey.
    pub(crate) fn decide(self: &Rc<Self>, event: &str, now: u64) -> Vec<(String, Decision)> {
        let (counted, arrange_flush) = {
            let notes = self.notes();
            let mut notes = notes.borrow_mut();
            let counted = notes.memory.bump(event);
            (counted, counted && notes.touch(Instant::now()))
        };
        if arrange_flush {
            self.flush_later();
        }
        if !counted {
            crate::note(format_args!(
                "too many different events to remember, so {event:?} is not counted"
            ));
        }

        let waiting_for_it: Vec<Survey> = self
            .state
            .borrow()
            .catalog
            .iter()
            .filter(|survey| {
                survey
                    .rule
                    .as_ref()
                    .is_some_and(|rule| rule.event() == event)
            })
            .cloned()
            .collect();

        let mut decisions = Vec::new();
        for survey in waiting_for_it {
            let Some(rule) = survey.rule.clone() else {
                continue;
            };
            let id = survey.id.clone();
            // Chance is rolled last, so it is only spent on a moment that
            // would otherwise have been used.
            let decision = self
                .allows(&rule, &id, now)
                .and_then(|()| {
                    if rule.wins(self.roll()) {
                        Ok(())
                    } else {
                        Err(Skip::Chance)
                    }
                })
                .and_then(|()| self.ask(survey, rule));
            let asked = decision.is_ok();
            decisions.push((id, decision));
            if asked {
                break;
            }
        }
        decisions
    }

    /// Keep what is remembered in `store` from now on, starting from the
    /// `memory` just read from it.
    pub(crate) fn use_store(&self, store: Store, memory: Memory) {
        let kept = memory::share(store, memory);
        let current = self.notes();
        if Rc::ptr_eq(&kept, &current) {
            return;
        }
        {
            let current = current.borrow();
            // What happened in this run before the app said where to
            // remember still counts.
            if !current.is_kept() && !current.has_failed() && !current.memory.is_empty() {
                let mut kept = kept.borrow_mut();
                kept.memory.absorb(&current.memory);
                kept.save();
            }
        }
        *self.notes.borrow_mut() = kept;
    }

    /// The app's folder could not be used. From here on no rule asks:
    /// without a memory, "once" would mean once per run.
    pub(crate) fn memory_failed(&self) {
        *self.notes.borrow_mut() = Rc::new(RefCell::new(Notebook::failed(self.now())));
    }

    /// Forget every count and everything that was asked.
    pub(crate) fn forget(&self) {
        let notes = self.notes();
        let mut notes = notes.borrow_mut();
        notes.memory = Memory::new(self.now());
        notes.save();
    }

    /// Remember for this run only, starting from nothing, and leave any
    /// file alone. The self-test uses this so that it never writes to disk.
    #[cfg(any(test, feature = "selftest"))]
    pub(crate) fn detach_memory(&self) {
        *self.notes.borrow_mut() = Rc::new(RefCell::new(Notebook::unkept(self.now())));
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
        let content = match (&state.survey, state.layout.phase) {
            (None, _) => Content::Nothing,
            (Some(survey), Phase::Question) => Content::Question(&survey.question),
            (Some(survey), Phase::FollowUp) => match &survey.follow_up {
                Some(follow_up) => Content::FollowUp(follow_up),
                None => Content::Thanks,
            },
            (Some(_), Phase::Thanks) => Content::Thanks,
        };
        let scene = Scene {
            content,
            layout: &state.layout,
            words: &state.words,
            // A button the keyboard is on is shown the way one under the
            // pointer is.
            hover: state.hover.or(state.focus),
            pressed: state.pressed,
            typing: state.typing,
        };
        paint::paint(&scene, &Theme::for_dark(dark), painter);
    }

    // --- For screen readers -------------------------------------------------

    /// What is on the card right now, in reading order. Empty while no card
    /// is up. The follow-up's text box is not in the list: it is a control
    /// of the system's own, which the panel names with `text_box_label`.
    #[cfg_attr(not(any(target_os = "macos", windows, test)), allow(dead_code))]
    pub(crate) fn items(&self) -> Vec<Item> {
        if !self.flags.visible.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let state = self.state.borrow();
        let Some(survey) = &state.survey else {
            return Vec::new();
        };
        let layout = &state.layout;
        let words = &state.words;
        let text = |label: &str, rect| Item {
            kind: ItemKind::Text,
            label: label.to_owned(),
            rect,
        };
        let button = |label: &str, rect, hit| Item {
            kind: ItemKind::Button(hit),
            label: label.to_owned(),
            rect,
        };
        match (layout.phase, &survey.follow_up) {
            (Phase::Question, _) => {
                let mut items = vec![text(&survey.question.text, layout.question)];
                let labels = survey.question.spoken_labels();
                for (index, (label, rect)) in labels.iter().zip(&layout.options).enumerate() {
                    items.push(button(label, *rect, Hit::Option(index)));
                }
                items.push(button(&words.close, layout.close, Hit::Close));
                items
            }
            (Phase::FollowUp, Some(follow_up)) => vec![
                text(&follow_up.text, layout.question),
                button(&words.skip, layout.skip, Hit::Skip),
                button(&words.send, layout.send, Hit::Send),
                button(&words.close, layout.close, Hit::Close),
            ],
            _ => vec![text(&words.thanks, layout.thanks)],
        }
    }

    /// What the follow-up's text box is for, while a follow-up is up. Only
    /// macOS asks: Windows names a text box after the text before it.
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    pub(crate) fn text_box_label(&self) -> Option<String> {
        if !self.flags.visible.load(Ordering::SeqCst) {
            return None;
        }
        let state = self.state.borrow();
        match (state.layout.phase, &state.survey) {
            (Phase::FollowUp, Some(survey)) => survey.follow_up.as_ref().map(|f| f.text.clone()),
            _ => None,
        }
    }

    /// Press `hit` the way a click on it would, for a screen reader. False
    /// if there is no such thing on the card right now.
    #[cfg_attr(not(any(target_os = "macos", windows, test)), allow(dead_code))]
    pub(crate) fn press(self: &Rc<Self>, hit: Hit) -> bool {
        let on_the_card = self.flags.visible.load(Ordering::SeqCst)
            && self.state.borrow().layout.rect_of(hit).is_some();
        if on_the_card {
            self.activate(hit);
        }
        on_the_card
    }

    /// The keyboard is on `focus`, or on no button of the card's. Only
    /// Windows can put it on one, and only when a screen reader does.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn focus_changed(&self, focus: Option<Hit>) {
        let changed = {
            let mut state = self.state.borrow_mut();
            let changed = state.focus != focus;
            state.focus = focus;
            changed
        };
        if changed {
            self.surface.redraw();
        }
    }

    // --- Called by the platform's text box --------------------------------

    /// The text box got the keyboard, or gave it up.
    pub(crate) fn text_focus_changed(&self, focused: bool) {
        let changed = {
            let mut state = self.state.borrow_mut();
            let changed = state.typing != focused;
            state.typing = focused;
            changed
        };
        if changed {
            self.surface.redraw();
        }
    }

    /// Return was pressed in the text box: the same as clicking Send.
    pub(crate) fn text_submitted(self: &Rc<Self>) {
        self.send_follow_up();
    }

    /// Escape was pressed in the text box: the same as clicking Skip.
    pub(crate) fn text_cancelled(self: &Rc<Self>) {
        self.skip_follow_up();
    }

    /// What the card's text measures changed: its words, or the screen's
    /// scale (on Windows; AppKit measures in points, which do not change
    /// with the screen). Lay the card out again and put it back.
    pub(crate) fn relayout(&self) {
        let layout = {
            let state = self.state.borrow();
            state
                .survey
                .as_ref()
                .map(|survey| self.lay_out(survey, state.layout.phase))
        };
        if let Some(layout) = layout {
            let text_box = (layout.phase == Phase::FollowUp).then_some(layout.text_box);
            self.state.borrow_mut().layout = layout;
            if self.flags.visible.load(Ordering::SeqCst) {
                self.present();
                // The box moves with the card and keeps what is in it.
                if let Some(text_box) = text_box {
                    self.surface.show_text_box(text_box, "");
                }
                self.surface.content_changed();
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

    /// Where the follow-up's text box is, while a follow-up is up.
    #[cfg(feature = "selftest")]
    pub(crate) fn text_box_rect(&self) -> Option<layout::Rect> {
        let state = self.state.borrow();
        (state.layout.phase == Phase::FollowUp).then_some(state.layout.text_box)
    }

    // --- Internals ------------------------------------------------------

    fn notes(&self) -> Rc<RefCell<Notebook>> {
        self.notes.borrow().clone()
    }

    /// The time, in milliseconds since 1970.
    fn now(&self) -> u64 {
        #[cfg(test)]
        if let Some(now) = self.fixed_now.get() {
            return now;
        }
        now_ms()
    }

    /// A number from 0 up to (not including) 1, for a rule's chance.
    fn roll(&self) -> f64 {
        #[cfg(test)]
        if let Some(roll) = self.fixed_roll.get() {
            return roll;
        }
        crate::random::unit()
    }

    /// Whether `rule` lets `survey_id` be asked at `now`, chance aside.
    fn allows(&self, rule: &Rule, survey_id: &str, now: u64) -> Decision {
        let notes = self.notes();
        let notes = notes.borrow();
        let state = self.state.borrow();
        rule.allows(
            survey_id,
            &Moment {
                memory: &notes.memory,
                limits: &state.limits,
                now,
                quiet: self.flags.quiet.load(Ordering::SeqCst),
                memory_failed: notes.has_failed(),
                card_up: self.flags.visible.load(Ordering::SeqCst)
                    || state
                        .waiting
                        .is_some_and(|wait| Instant::now() < wait.due + WAIT_GRACE),
            },
        )
    }

    /// A rule said yes: show the card, now or after the rule's delay.
    fn ask(self: &Rc<Self>, survey: Survey, rule: Rule) -> Decision {
        let delay = rule.delay_ms();
        if delay == 0 {
            return self.put_up(survey, true);
        }

        let number = self.waits.get() + 1;
        self.waits.set(number);
        self.state.borrow_mut().waiting = Some(Wait {
            number,
            due: Instant::now() + Duration::from_millis(delay),
        });
        let weak = Rc::downgrade(self);
        self.surface.after(
            delay,
            Box::new(move || {
                let Some(controller) = weak.upgrade() else {
                    return;
                };
                // Shown, hidden or replaced meanwhile: this wait is off.
                let current = controller.state.borrow().waiting.map(|wait| wait.number);
                if current != Some(number) {
                    return;
                }
                controller.state.borrow_mut().waiting = None;
                // Things may have changed during the wait, so look again.
                let id = survey.id.clone();
                let decision = controller
                    .allows(&rule, &id, controller.now())
                    .and_then(|()| controller.put_up(survey, true));
                if decision.is_err() {
                    explain(&id, &decision);
                }
            }),
        );
        Ok(())
    }

    /// Remember that `survey` is being shown, show it, and report that.
    ///
    /// A card that a rule asked for is shown only once that is safely
    /// written down. If it cannot be, the card stays away: asking again on
    /// every run would be worse than not asking.
    fn put_up(self: &Rc<Self>, survey: Survey, by_rule: bool) -> Decision {
        {
            let notes = self.notes();
            let mut notes = notes.borrow_mut();
            notes.memory.record_shown(&survey.id, self.now());
            notes.save();
            if by_rule && notes.has_failed() {
                return Err(Skip::MemoryFailed);
            }
        }

        self.generation.set(self.generation.get() + 1);
        // A card that replaces a follow-up takes its text box away.
        self.surface.hide_text_box();
        let layout = self.lay_out(&survey, Phase::Question);
        let survey_id = survey.id.clone();
        let asking = format!("{}: {}", self.card_name(), survey.question.text);
        {
            let mut state = self.state.borrow_mut();
            state.survey = Some(survey);
            state.layout = layout;
            state.hover = None;
            state.pressed = None;
            state.focus = None;
            state.typing = false;
            state.waiting = None;
        }
        self.present();
        self.surface.content_changed();
        // Someone who cannot see the card go up is told that it has.
        self.surface.announce(&asking);
        self.emit_later(Event::Shown { survey_id });
        Ok(())
    }

    /// Arrange for counts to be written a moment from now.
    fn flush_later(&self) {
        let notes = Rc::downgrade(&self.notes());
        self.surface.after(
            to_ms(FLUSH_AFTER),
            Box::new(move || {
                if let Some(notes) = notes.upgrade() {
                    notes.borrow_mut().flush();
                }
            }),
        );
    }

    /// Lay the card out for `phase` of `survey`.
    fn lay_out(&self, survey: &Survey, phase: Phase) -> Layout {
        let measure = |text: &str, font: FontRole, max_width: f64| {
            self.surface.text_height(text, font, max_width)
        };
        let width = |text: &str, font: FontRole| self.surface.text_width(text, font);
        match (phase, &survey.follow_up) {
            (Phase::Question, _) => layout::question(&survey.question, &measure),
            (Phase::FollowUp, Some(follow_up)) => {
                let words = self.state.borrow().words.clone();
                layout::follow_up(follow_up, &words, &measure, &width)
            }
            _ => layout::thanks(),
        }
    }

    fn present(&self) {
        let (width, height) = {
            let state = self.state.borrow();
            (state.layout.width, state.layout.height)
        };
        self.flags.visible.store(true, Ordering::SeqCst);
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
        let (survey, phase) = {
            let state = self.state.borrow();
            let Some(survey) = state.survey.clone() else {
                return;
            };
            (survey, state.layout.phase)
        };
        match (phase, hit) {
            (Phase::Question, Hit::Close) => {
                self.hide();
                self.emit(Event::Dismissed {
                    survey_id: survey.id,
                });
            }
            (Phase::Question, Hit::Option(index)) => {
                let Some(value) = survey.question.answer_at(index) else {
                    return;
                };
                // Change the card before calling out, so that a sink which
                // shows another card is not undone by what follows here.
                match survey.follow_up.as_ref().filter(|f| f.follows(&value)) {
                    Some(follow_up) => self.ask_follow_up(&survey, follow_up),
                    None => self.say_thanks(),
                }

                // An answered survey may never need asking again, so this
                // is written down before anyone is told.
                {
                    let notes = self.notes();
                    let mut notes = notes.borrow_mut();
                    notes.memory.record_answered(&survey.id);
                    notes.save();
                }

                self.emit(Event::Answered(Answer {
                    survey_id: survey.id,
                    question_id: survey.question.id,
                    value,
                    answered_at: SystemTime::now(),
                }));
            }
            // The question was answered and that has been reported. Closing
            // the follow-up is not a dismissal of the survey.
            (Phase::FollowUp, Hit::Close) => self.hide(),
            (Phase::FollowUp, Hit::Skip) => self.skip_follow_up(),
            (Phase::FollowUp, Hit::Send) => self.send_follow_up(),
            _ => {}
        }
    }

    /// Swap the answers for the follow-up and its text box.
    fn ask_follow_up(&self, survey: &Survey, follow_up: &FollowUp) {
        let layout = self.lay_out(survey, Phase::FollowUp);
        let text_box = layout.text_box;
        {
            let mut state = self.state.borrow_mut();
            state.layout = layout;
            state.hover = None;
            state.pressed = None;
            state.focus = None;
            state.typing = false;
        }
        self.present();
        self.surface
            .show_text_box(text_box, follow_up.placeholder.as_deref().unwrap_or(""));
        self.surface.content_changed();
        self.surface.announce(&follow_up.text);
    }

    /// Leave the follow-up unanswered. The question itself was answered, so
    /// the card still says thanks.
    fn skip_follow_up(self: &Rc<Self>) {
        if self.state.borrow().layout.phase == Phase::FollowUp {
            self.say_thanks();
        }
    }

    /// Report what was typed into the follow-up, if anything was.
    fn send_follow_up(self: &Rc<Self>) {
        let (survey, follow_up) = {
            let state = self.state.borrow();
            if state.layout.phase != Phase::FollowUp {
                return;
            }
            let Some(survey) = state.survey.clone() else {
                return;
            };
            let Some(follow_up) = survey.follow_up.clone() else {
                return;
            };
            (survey, follow_up)
        };
        // Read the box before it is taken away.
        let text = tidy(&self.surface.text_box_text());
        self.say_thanks();
        if !text.is_empty() {
            self.emit(Event::Answered(Answer {
                survey_id: survey.id,
                question_id: follow_up.id,
                value: AnswerValue::Text { text },
                answered_at: SystemTime::now(),
            }));
        }
    }

    /// Show the thank-you, and take the card away a moment later.
    fn say_thanks(self: &Rc<Self>) {
        self.surface.hide_text_box();
        {
            let mut state = self.state.borrow_mut();
            state.layout = layout::thanks();
            state.hover = None;
            state.pressed = None;
            state.focus = None;
            state.typing = false;
        }
        self.present();
        self.surface.content_changed();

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
    }

    /// Tell every sink about `event` now, after anything still waiting to be
    /// told. For what the person did, which arrives from the event loop.
    fn emit(&self, event: Event) {
        self.news.borrow_mut().push_back(event);
        self.tell();
    }

    /// Tell every sink about `event` on the next turn of the event loop.
    ///
    /// For what PollBear did because the app asked: a card going up. The
    /// app may be in the middle of its own call into PollBear, holding a
    /// lock that its listener also takes, so a listener is never called
    /// from inside such a call.
    fn emit_later(self: &Rc<Self>, event: Event) {
        self.news.borrow_mut().push_back(event);
        let weak = Rc::downgrade(self);
        self.surface.after(
            0,
            Box::new(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.tell();
                }
            }),
        );
    }

    /// Tell the sinks everything that is waiting, in order.
    ///
    /// The sinks are taken out of the shared state while they are told, so
    /// a sink may add another sink or show a new card without a double
    /// borrow. What a sink sets off while being told joins the queue and
    /// is told after the event in hand, to every sink. A sink is the host's
    /// code: if one panics, the others are still told and the panic stops
    /// here.
    fn tell(&self) {
        if self.telling.replace(true) {
            return;
        }
        loop {
            let Some(event) = self.news.borrow_mut().pop_front() else {
                break;
            };
            let mut sinks = std::mem::take(&mut self.state.borrow_mut().sinks);
            for sink in sinks.iter_mut() {
                guard((), || sink.event(&event));
            }
            let mut state = self.state.borrow_mut();
            let added_meanwhile = std::mem::replace(&mut state.sinks, sinks);
            state.sinks.extend(added_meanwhile);
        }
        self.telling.set(false);
    }
}

/// What someone typed, without the space around it and cut to a length
/// that is safe to keep.
fn tidy(text: &str) -> String {
    text.trim()
        .chars()
        .take(MAX_TEXT)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Say on standard error what was decided, when that is switched on.
fn explain(survey_id: &str, decision: &Decision) {
    match decision {
        Ok(()) => crate::note(format_args!("asking {survey_id:?}")),
        Err(skip) => crate::note(format_args!("not asking {survey_id:?}: {skip}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::quietly;
    use crate::rules::days;
    use crate::testing::Scratch;
    use std::sync::Mutex;

    /// A fixed starting time, in milliseconds since 1970.
    const T0: u64 = 1_800_000_000_000;
    const DAY: u64 = 86_400_000;

    /// A delay in milliseconds and what to run after it.
    type Timer = (u64, Box<dyn FnOnce()>);

    /// A panel that draws nothing and records what it was asked to do.
    #[derive(Default)]
    struct FakeSurface {
        presented: RefCell<Vec<(f64, f64)>>,
        dismissed: Cell<u32>,
        redraws: Cell<u32>,
        timers: RefCell<Vec<Timer>>,
        /// Where the text box is and what it shows when empty, while up.
        text_box: RefCell<Option<(layout::Rect, String)>>,
        /// What the person has typed into it.
        typed: RefCell<String>,
        text_box_hides: Cell<u32>,
        /// What a screen reader was asked to say, and how often it was
        /// told that the card's contents changed.
        announced: RefCell<Vec<String>>,
        content_changes: Cell<u32>,
    }

    impl Surface for FakeSurface {
        fn text_height(&self, _text: &str, _font: FontRole, _max_width: f64) -> f64 {
            16.0
        }
        fn text_width(&self, text: &str, _font: FontRole) -> f64 {
            text.chars().count() as f64 * 7.0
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
        fn show_text_box(&self, rect: layout::Rect, placeholder: &str) {
            let mut text_box = self.text_box.borrow_mut();
            match text_box.as_mut() {
                // Already up: it moves, and keeps its placeholder and text.
                Some(existing) => existing.0 = rect,
                None => *text_box = Some((rect, placeholder.to_owned())),
            }
        }
        fn hide_text_box(&self) {
            self.text_box_hides.set(self.text_box_hides.get() + 1);
            *self.text_box.borrow_mut() = None;
            self.typed.borrow_mut().clear();
        }
        fn content_changed(&self) {
            self.content_changes.set(self.content_changes.get() + 1);
        }
        fn announce(&self, text: &str) {
            self.announced.borrow_mut().push(text.to_owned());
        }
        fn text_box_text(&self) -> String {
            self.typed.borrow().clone()
        }
    }

    impl FakeSurface {
        /// What a person does at the keyboard once they have clicked into
        /// the box.
        fn type_text(&self, text: &str) {
            assert!(
                self.text_box.borrow().is_some(),
                "there is no box to type in"
            );
            self.typed.borrow_mut().push_str(text);
        }

        fn has_text_box(&self) -> bool {
            self.text_box.borrow().is_some()
        }

        fn fire_timers(&self) {
            let timers: Vec<_> = self.timers.borrow_mut().drain(..).collect();
            for (_, f) in timers {
                f();
            }
        }

        /// Fire the timers due within `ms`, and leave the rest waiting.
        /// With zero, that is one turn of the event loop.
        fn fire_up_to(&self, ms: u64) {
            let (due, later): (Vec<_>, Vec<_>) = self
                .timers
                .borrow_mut()
                .drain(..)
                .partition(|(delay, _)| *delay <= ms);
            *self.timers.borrow_mut() = later;
            for (_, f) in due {
                f();
            }
        }

        /// The delays of the timers that have not fired yet.
        fn pending(&self) -> Vec<u64> {
            self.timers.borrow().iter().map(|(ms, _)| *ms).collect()
        }
    }

    struct Fixture {
        controller: Rc<Controller<FakeSurface>>,
        flags: Arc<Flags>,
        events: Arc<Mutex<Vec<Event>>>,
    }

    impl Fixture {
        fn visible(&self) -> bool {
            self.flags.visible.load(Ordering::SeqCst)
        }

        /// The id of the survey on the card, if a card is up.
        fn showing(&self) -> Option<String> {
            let state = self.controller.state.borrow();
            state
                .survey
                .as_ref()
                .filter(|_| self.visible())
                .map(|survey| survey.id.clone())
        }

        /// What the sinks have been told people did, showings left out.
        fn outcomes(&self) -> Vec<Event> {
            outcomes_of(&self.events)
        }

        /// The surveys whose cards the sinks were told went up, in order.
        fn shown(&self) -> Vec<String> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    Event::Shown { survey_id } => Some(survey_id.clone()),
                    _ => None,
                })
                .collect()
        }

        fn set_now(&self, now: u64) {
            self.controller.fixed_now.set(Some(now));
        }

        /// What the app's handle does when the app asks for quiet.
        fn set_quiet(&self, quiet: bool) {
            self.flags.quiet.store(quiet, Ordering::SeqCst);
            if quiet {
                self.controller.hide();
            }
        }

        /// Track `event` at `now`, and return the survey that was asked.
        fn track(&self, event: &str, now: u64) -> Option<String> {
            self.set_now(now);
            self.controller
                .decide(event, now)
                .into_iter()
                .find(|(_, decision)| decision.is_ok())
                .map(|(id, _)| id)
        }

        /// Track `event` at `now`, and return why `survey` was not asked.
        fn refusal(&self, event: &str, survey: &str, now: u64) -> Option<Skip> {
            self.set_now(now);
            self.controller
                .decide(event, now)
                .into_iter()
                .find(|(id, _)| id == survey)
                .and_then(|(_, decision)| decision.err())
        }

        /// Keep this card's memory in `scratch`, as `PollBear::remember` does.
        fn remember_in(&self, scratch: &Scratch) {
            let (store, memory) = Store::open(&scratch.0, self.controller.now()).unwrap();
            self.controller.use_store(store, memory);
        }
    }

    /// A card with no limits and the clock at `T0`.
    fn fixture() -> Fixture {
        let flags = Arc::new(Flags::default());
        let controller = Controller::new(FakeSurface::default(), flags.clone());
        controller.fixed_now.set(Some(T0));
        controller.set_limits(Limits::none());
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        controller.add_sink(Box::new(Recorder(log)));
        Fixture {
            controller,
            flags,
            events,
        }
    }

    struct Recorder(Arc<Mutex<Vec<Event>>>);
    impl Sink for Recorder {
        fn event(&mut self, event: &Event) {
            self.0.lock().unwrap().push(event.clone());
        }
    }

    /// The events in `log` that are about what a person did.
    fn outcomes_of(log: &Arc<Mutex<Vec<Event>>>) -> Vec<Event> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|event| !matches!(event, Event::Shown { .. }))
            .cloned()
            .collect()
    }

    fn shown(survey_id: &str) -> Event {
        Event::Shown {
            survey_id: survey_id.to_owned(),
        }
    }

    fn dismissed(survey_id: &str) -> Event {
        Event::Dismissed {
            survey_id: survey_id.to_owned(),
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

    /// A survey asked by `rule`.
    fn asked_by(id: &str, rule: Rule) -> Survey {
        Survey::choice(id, "A question?", ["No", "Yes"]).when(rule)
    }

    fn click(controller: &Rc<Controller<FakeSurface>>, hit: Hit) {
        let (x, y) = controller.rect_of(hit).expect("control exists").center();
        controller.pointer_down(x, y);
        controller.pointer_up(x, y);
    }

    fn history(scratch: &Scratch) -> String {
        std::fs::read_to_string(scratch.0.join("history.txt")).unwrap()
    }

    #[test]
    fn show_presents_the_card_at_its_measured_size() {
        let f = fixture();
        f.controller.show(survey());
        assert!(f.visible());
        assert_eq!(*f.controller.surface().presented.borrow(), [(300.0, 82.0)]);
    }

    #[test]
    fn answering_reports_once_says_thanks_then_goes_away() {
        let f = fixture();
        f.controller.show(survey());
        f.controller.surface().fire_up_to(0);
        click(&f.controller, Hit::Option(2));

        let events = f.outcomes();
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
        assert!(f.visible());
        assert_eq!(surface.pending(), [THANKS_MS]);

        surface.fire_timers();
        assert!(!f.visible());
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
        assert_eq!(f.outcomes().len(), 1);
    }

    #[test]
    fn closing_reports_a_dismissal_and_hides_at_once() {
        let f = fixture();
        f.controller.show(survey());
        f.controller.surface().fire_up_to(0);
        click(&f.controller, Hit::Close);
        assert_eq!(f.outcomes(), [dismissed("export-quality")]);
        assert!(!f.visible());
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
        assert!(f.outcomes().is_empty());
        assert!(f.visible());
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
        assert!(f.visible());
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

        // Both the showing and the answer are told during the click, so the
        // sink panics twice, and neither time may it cost the others.
        f.controller.show(survey());
        quietly(|| click(&f.controller, Hit::Option(0)));

        assert_eq!(f.events.lock().unwrap().len(), 2);
        assert_eq!(late.lock().unwrap().len(), 2);
        assert_eq!(outcomes_of(&late).len(), 1);
        // The card carried on to its thank-you and can still be hidden.
        f.controller.surface().fire_timers();
        assert!(!f.visible());
    }

    #[test]
    fn a_sink_may_show_another_card_from_inside_its_callback() {
        struct Chain(std::rc::Weak<Controller<FakeSurface>>);
        // SAFETY: test-only; the controller and this sink stay on one thread.
        unsafe impl Send for Chain {}
        impl Sink for Chain {
            fn event(&mut self, event: &Event) {
                if matches!(event, Event::Answered(answer) if answer.survey_id == "export-quality")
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
        assert!(f.visible());
        click(&f.controller, Hit::Option(1));

        // Every sink hears everything, in the order it happened: the
        // follow-up going up is told after the answer that set it off, not
        // lost because sinks were busy being told about that answer.
        let story: Vec<(&str, String)> = f
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|event| {
                let what = match event {
                    Event::Shown { .. } => "shown",
                    Event::Answered(_) => "answered",
                    Event::Dismissed { .. } => "dismissed",
                };
                (what, event.survey_id().to_owned())
            })
            .collect();
        assert_eq!(
            story,
            [
                ("shown", "export-quality".to_owned()),
                ("answered", "export-quality".to_owned()),
                ("shown", "follow-up".to_owned()),
                ("answered", "follow-up".to_owned()),
            ]
        );
    }

    #[test]
    fn surveys_can_be_shown_by_id_and_replaced_by_id() {
        let f = fixture();
        f.controller.add_surveys(vec![survey()]);
        assert!(!f.controller.show_id("missing"));
        assert!(!f.visible());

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

    // --- Scores, longer lists and follow-ups ----------------------------

    /// "How was that export?", and "What went wrong?" for anyone who says
    /// "Bad".
    fn with_follow_up() -> Survey {
        survey().follow_up(
            FollowUp::text("What went wrong?")
                .after_choices([0])
                .placeholder("A few words"),
        )
    }

    /// The last thing the sinks were told.
    fn last_event(f: &Fixture) -> Option<Event> {
        f.events.lock().unwrap().last().cloned()
    }

    fn answered_text(f: &Fixture) -> Vec<(String, String)> {
        f.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                Event::Answered(answer) => match &answer.value {
                    AnswerValue::Text { text } => Some((answer.question_id.clone(), text.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_score_answers_with_the_number_picked() {
        let f = fixture();
        f.controller.show(
            Survey::score("recommend", "How likely are you to recommend it?", 0, 10)
                .labels("Not likely", "Very likely"),
        );
        // Eleven numbers, and words under them, make a taller card.
        assert_eq!(
            f.controller.surface().presented.borrow().last(),
            Some(&(300.0, 99.0))
        );
        click(&f.controller, Hit::Option(7));
        let Some(Event::Answered(answer)) = last_event(&f) else {
            panic!("expected an answer");
        };
        assert_eq!(answer.survey_id, "recommend");
        assert_eq!(answer.value, AnswerValue::Score { score: 7 });
        // And then thanks, as for any other answer.
        assert_eq!(
            f.controller.surface().presented.borrow().last(),
            Some(&(300.0, 44.0))
        );
    }

    #[test]
    fn a_score_that_starts_at_one_reports_the_number_shown() {
        let f = fixture();
        f.controller
            .show(Survey::score("stars", "How was it?", 1, 5));
        click(&f.controller, Hit::Option(0));
        let Some(Event::Answered(answer)) = last_event(&f) else {
            panic!("expected an answer");
        };
        assert_eq!(answer.value, AnswerValue::Score { score: 1 });
        assert!(
            f.controller.rect_of(Hit::Option(0)).is_none(),
            "thanks has no buttons"
        );
    }

    #[test]
    fn a_longer_list_is_stacked_and_answered_like_a_short_one() {
        let f = fixture();
        f.controller.show(Survey::choice(
            "heard",
            "How did you hear about us?",
            ["A friend", "YouTube", "Discord", "Search", "Somewhere else"],
        ));
        let first = f.controller.rect_of(Hit::Option(0)).unwrap();
        let last = f.controller.rect_of(Hit::Option(4)).unwrap();
        assert_eq!(first.x, last.x, "one under another");
        assert!(last.y > first.y);

        click(&f.controller, Hit::Option(4));
        let Some(Event::Answered(answer)) = last_event(&f) else {
            panic!("expected an answer");
        };
        assert_eq!(
            answer.value,
            AnswerValue::Choice {
                index: 4,
                label: "Somewhere else".to_owned()
            }
        );
    }

    #[test]
    fn a_follow_up_comes_up_only_after_the_answers_it_names() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(2));
        assert!(
            !f.controller.surface().has_text_box(),
            "\"Good\" needs no why"
        );
        f.controller.surface().fire_timers();
        assert!(!f.visible());

        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        // The first answer is reported straight away, follow-up or not.
        assert!(matches!(
            last_event(&f),
            Some(Event::Answered(answer)) if answer.question_id == "q1"
        ));
        // The card is now the follow-up: a box, Skip and Send, and no thanks
        // on the way.
        let surface = f.controller.surface();
        let text_box = surface.text_box.borrow().clone().expect("a text box");
        assert_eq!(text_box.1, "A few words");
        assert!(f.controller.rect_of(Hit::Send).is_some());
        assert!(f.controller.rect_of(Hit::Option(0)).is_none());
        assert!(f.visible());
        assert!(surface.pending().iter().all(|ms| *ms != THANKS_MS));
    }

    #[test]
    fn sending_a_follow_up_reports_what_was_typed() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller
            .surface()
            .type_text("  The audio was out of sync \n");
        click(&f.controller, Hit::Send);

        assert_eq!(
            answered_text(&f),
            [("q2".to_owned(), "The audio was out of sync".to_owned())]
        );
        let surface = f.controller.surface();
        assert!(!surface.has_text_box());
        assert_eq!(surface.presented.borrow().last(), Some(&(300.0, 44.0)));
        surface.fire_timers();
        assert!(!f.visible());
    }

    #[test]
    fn skipping_a_follow_up_reports_nothing_more_and_still_says_thanks() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        let before = f.events.lock().unwrap().len();
        f.controller.surface().type_text("never mind");
        click(&f.controller, Hit::Skip);

        assert_eq!(f.events.lock().unwrap().len(), before);
        assert!(!f.controller.surface().has_text_box());
        assert_eq!(
            f.controller.surface().presented.borrow().last(),
            Some(&(300.0, 44.0))
        );
    }

    #[test]
    fn sending_nothing_is_the_same_as_skipping() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.surface().type_text("   \n ");
        click(&f.controller, Hit::Send);
        assert!(answered_text(&f).is_empty());
        assert!(!f.controller.surface().has_text_box());
    }

    #[test]
    fn closing_a_follow_up_is_not_a_dismissal() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        click(&f.controller, Hit::Close);
        assert!(!f.visible());
        assert!(!f.controller.surface().has_text_box());
        // The question was answered. Nobody is told it was waved away.
        assert_eq!(f.outcomes().len(), 1);
        assert!(matches!(f.outcomes()[0], Event::Answered(_)));
    }

    #[test]
    fn return_sends_and_escape_skips() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.surface().type_text("Too slow");
        f.controller.text_submitted();
        assert_eq!(
            answered_text(&f),
            [("q2".to_owned(), "Too slow".to_owned())]
        );

        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.surface().type_text("half a thought");
        f.controller.text_cancelled();
        assert_eq!(answered_text(&f).len(), 1, "nothing more was sent");
        assert!(!f.controller.surface().has_text_box());

        // Neither does anything once the follow-up is gone.
        f.controller.text_submitted();
        f.controller.text_cancelled();
        assert_eq!(answered_text(&f).len(), 1);
    }

    #[test]
    fn what_is_typed_is_cut_to_a_safe_length() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.surface().type_text(&"x".repeat(5_000));
        click(&f.controller, Hit::Send);
        assert_eq!(answered_text(&f)[0].1.chars().count(), MAX_TEXT);
    }

    #[test]
    fn the_card_redraws_when_the_box_takes_or_gives_up_the_keyboard() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        let surface = f.controller.surface();
        let before = surface.redraws.get();
        f.controller.text_focus_changed(true);
        f.controller.text_focus_changed(true);
        assert_eq!(surface.redraws.get(), before + 1);
        f.controller.text_focus_changed(false);
        assert_eq!(surface.redraws.get(), before + 2);
    }

    #[test]
    fn whatever_takes_the_card_away_takes_the_box_with_it() {
        // Hiding, as going quiet does.
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.hide();
        assert!(!f.controller.surface().has_text_box());

        // Another card taking its place.
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.show(survey());
        assert!(!f.controller.surface().has_text_box());
        assert!(f.controller.rect_of(Hit::Option(0)).is_some());

        // The host window closing.
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.host_closed();
        assert!(!f.controller.surface().has_text_box());
    }

    #[test]
    fn laying_out_again_moves_the_box_and_keeps_what_was_typed() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        f.controller.surface().type_text("half a sentence");
        f.controller.relayout();
        let surface = f.controller.surface();
        assert_eq!(surface.text_box_text(), "half a sentence");
        assert_eq!(
            surface.text_box.borrow().as_ref().map(|b| b.1.as_str()),
            Some("A few words")
        );
    }

    #[test]
    fn a_low_score_can_be_asked_why() {
        let recommend = || {
            Survey::score("recommend", "How likely?", 0, 10)
                .follow_up(FollowUp::text("What would make it better?").after_score_at_most(6))
        };
        let f = fixture();
        f.controller.show(recommend());
        click(&f.controller, Hit::Option(9));
        assert!(!f.controller.surface().has_text_box());

        f.controller.show(recommend());
        click(&f.controller, Hit::Option(3));
        assert!(f.controller.surface().has_text_box());
        f.controller.surface().type_text("Faster exports");
        click(&f.controller, Hit::Send);
        assert_eq!(
            answered_text(&f),
            [("q2".to_owned(), "Faster exports".to_owned())]
        );
    }

    #[test]
    fn an_answered_survey_stays_answered_when_its_follow_up_is_skipped() {
        let f = fixture();
        f.controller.add_surveys(vec![
            with_follow_up().when(Rule::on("export-finished").until_answered(days(1))),
        ]);
        assert!(f.track("export-finished", T0).is_some());
        click(&f.controller, Hit::Option(0));
        click(&f.controller, Hit::Skip);
        f.controller.surface().fire_timers();
        assert_eq!(
            f.refusal("export-finished", "export-quality", T0 + 30 * DAY),
            Some(Skip::Answered)
        );
    }

    // --- Saying that a card went up -------------------------------------

    #[test]
    fn a_card_going_up_is_reported_after_the_call_that_showed_it() {
        let f = fixture();
        f.controller.show(survey());
        // Not from inside `show`: the app may be holding a lock that its
        // own listener takes.
        assert!(f.events.lock().unwrap().is_empty());
        assert_eq!(f.controller.surface().pending(), [0]);

        f.controller.surface().fire_up_to(0);
        assert_eq!(*f.events.lock().unwrap(), [shown("export-quality")]);

        // Laying the card out again, or saying thanks, is not a new showing.
        f.controller.relayout();
        click(&f.controller, Hit::Option(0));
        f.controller.surface().fire_timers();
        assert_eq!(f.shown(), ["export-quality"]);
    }

    #[test]
    fn a_showing_is_told_before_what_was_done_with_the_card() {
        let f = fixture();
        f.controller.show(survey());
        // The click lands before the loop has come round to the showing.
        click(&f.controller, Hit::Close);
        assert_eq!(
            *f.events.lock().unwrap(),
            [shown("export-quality"), dismissed("export-quality")]
        );
        // The turn of the loop that was arranged finds nothing left to tell.
        f.controller.surface().fire_timers();
        assert_eq!(f.events.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_card_that_replaces_another_is_reported_too() {
        let f = fixture();
        f.controller.show(survey());
        f.controller
            .show(Survey::choice("second", "Another?", ["No", "Yes"]));
        f.controller.surface().fire_timers();
        assert_eq!(f.shown(), ["export-quality", "second"]);
    }

    #[test]
    fn a_rules_card_is_reported_when_it_goes_up_and_not_before() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "by-rule",
            Rule::on("export-finished").delay(Duration::from_secs(2)),
        )]);
        f.track("export-finished", T0);
        f.controller.surface().fire_up_to(0);
        assert!(f.shown().is_empty(), "it is still waiting out its delay");

        // The delay ends and the card goes up; one more turn of the loop
        // reports it.
        f.controller.surface().fire_timers();
        assert!(f.visible());
        f.controller.surface().fire_up_to(0);
        assert_eq!(f.shown(), ["by-rule"]);
    }

    #[test]
    fn a_card_that_was_held_back_is_not_reported() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "by-rule",
            Rule::on("export-finished").from_nth(2),
        )]);
        f.track("export-finished", T0);
        f.set_quiet(true);
        f.track("export-finished", T0);
        f.controller.surface().fire_timers();
        assert!(f.events.lock().unwrap().is_empty());
    }

    // --- When to ask ----------------------------------------------------

    #[test]
    fn a_rule_asks_on_the_nth_time_its_event_happens() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "export-quality",
            Rule::on("export-finished").from_nth(3),
        )]);

        assert_eq!(
            f.refusal("export-finished", "export-quality", T0),
            Some(Skip::NotYet { seen: 1, needed: 3 })
        );
        assert_eq!(f.track("export-finished", T0), None);
        assert!(!f.visible());

        assert_eq!(
            f.track("export-finished", T0).as_deref(),
            Some("export-quality")
        );
        assert_eq!(f.showing().as_deref(), Some("export-quality"));
    }

    #[test]
    fn an_event_no_survey_waits_for_is_still_counted() {
        let f = fixture();
        for _ in 0..3 {
            assert_eq!(f.track("export-finished", T0), None);
        }
        // The survey arrives later, in an update say, and the history is
        // already there for it.
        f.controller.add_surveys(vec![asked_by(
            "late",
            Rule::on("export-finished").from_nth(4),
        )]);
        assert_eq!(f.track("export-finished", T0).as_deref(), Some("late"));
    }

    #[test]
    fn a_survey_without_a_rule_is_never_asked_on_its_own() {
        let f = fixture();
        f.controller.add_surveys(vec![survey()]);
        assert_eq!(f.track("export-finished", T0), None);
        assert!(f.controller.decide("export-finished", T0).is_empty());
        assert!(!f.visible());
    }

    #[test]
    fn one_event_asks_at_most_one_survey() {
        let f = fixture();
        f.controller.add_surveys(vec![
            asked_by("first", Rule::on("export-finished")),
            asked_by("second", Rule::on("export-finished")),
        ]);

        let decisions = f.controller.decide("export-finished", T0);
        assert_eq!(decisions, [("first".to_owned(), Ok(()))]);
        assert_eq!(f.showing().as_deref(), Some("first"));

        // While that card is up, the next event asks nothing.
        assert_eq!(
            f.refusal("export-finished", "second", T0),
            Some(Skip::CardUp)
        );

        // Once it is gone, the second survey gets its turn.
        click(&f.controller, Hit::Close);
        assert_eq!(
            f.controller.decide("export-finished", T0),
            [
                ("first".to_owned(), Err(Skip::AskedBefore)),
                ("second".to_owned(), Ok(())),
            ]
        );
        assert_eq!(f.showing().as_deref(), Some("second"));
    }

    #[test]
    fn a_delayed_card_waits_then_shows() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "export-quality",
            Rule::on("export-finished").delay(Duration::from_secs(2)),
        )]);

        assert_eq!(
            f.track("export-finished", T0).as_deref(),
            Some("export-quality")
        );
        assert!(!f.visible(), "the card waits out its delay");
        assert_eq!(f.controller.surface().pending(), [2_000]);

        // Nothing else is asked while it is on its way.
        f.controller
            .add_surveys(vec![asked_by("other", Rule::on("import-finished"))]);
        assert_eq!(
            f.refusal("import-finished", "other", T0),
            Some(Skip::CardUp)
        );

        f.controller.surface().fire_timers();
        assert_eq!(f.showing().as_deref(), Some("export-quality"));
    }

    #[test]
    fn a_delayed_card_is_called_off_by_hide() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "export-quality",
            Rule::on("export-finished").delay(Duration::from_secs(2)),
        )]);
        f.track("export-finished", T0);
        f.controller.hide();
        f.controller.surface().fire_timers();
        assert!(!f.visible());
        // It was never shown, so it is still to be asked.
        assert_eq!(
            f.track("export-finished", T0).as_deref(),
            Some("export-quality")
        );
    }

    #[test]
    fn a_delayed_card_gives_way_to_one_the_app_shows() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "by-rule",
            Rule::on("export-finished").delay(Duration::from_secs(2)),
        )]);
        f.track("export-finished", T0);
        f.controller.show(survey());
        f.controller.surface().fire_timers();
        assert_eq!(f.showing().as_deref(), Some("export-quality"));
    }

    #[test]
    fn a_delayed_card_stays_away_if_the_app_went_quiet_meanwhile() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "export-quality",
            Rule::on("export-finished").delay(Duration::from_secs(2)),
        )]);
        f.track("export-finished", T0);
        // Only the flag, without the hide that normally goes with it: the
        // wait itself has to look again before showing.
        f.flags.quiet.store(true, Ordering::SeqCst);
        f.controller.surface().fire_timers();
        assert!(!f.visible());
    }

    #[test]
    fn a_delayed_card_whose_timer_was_lost_does_not_block_the_rest_for_ever() {
        let f = fixture();
        f.controller
            .add_surveys(vec![asked_by("by-rule", Rule::on("export-finished"))]);
        // A wait whose timer should have fired long ago and never did. (A
        // machine that has only just started cannot go back that far.)
        let Some(long_ago) = Instant::now().checked_sub(WAIT_GRACE + Duration::from_secs(1)) else {
            return;
        };
        f.controller.state.borrow_mut().waiting = Some(Wait {
            number: 99,
            due: long_ago,
        });
        assert_eq!(f.track("export-finished", T0).as_deref(), Some("by-rule"));
    }

    #[test]
    fn quiet_takes_the_card_down_and_holds_rules_back() {
        let f = fixture();
        f.controller.add_surveys(vec![
            asked_by("first", Rule::on("export-finished")),
            asked_by("second", Rule::on("import-finished")),
        ]);
        f.track("export-finished", T0);
        assert!(f.visible());

        f.set_quiet(true);
        assert!(!f.visible());
        assert_eq!(
            f.refusal("import-finished", "second", T0),
            Some(Skip::Quiet)
        );
        assert!(!f.visible());
        // Nobody closed the card, so nobody is told it was dismissed.
        assert!(f.outcomes().is_empty());

        // What happened during the quiet still counts afterwards.
        f.set_quiet(false);
        assert_eq!(f.track("import-finished", T0).as_deref(), Some("second"));
    }

    #[test]
    fn a_card_the_app_shows_counts_towards_the_gap() {
        let f = fixture();
        f.controller.set_limits(Limits::default());
        f.controller
            .add_surveys(vec![asked_by("by-rule", Rule::on("export-finished"))]);

        f.controller.show(survey());
        click(&f.controller, Hit::Close);
        assert_eq!(
            f.refusal("export-finished", "by-rule", T0 + 2 * DAY),
            Some(Skip::GapNotOver { wait: days(5) })
        );
        assert_eq!(
            f.track("export-finished", T0 + 7 * DAY).as_deref(),
            Some("by-rule")
        );
    }

    #[test]
    fn until_answered_comes_back_after_a_close_but_not_after_an_answer() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "how-did-you-hear",
            Rule::on("app-opened").until_answered(days(3)),
        )]);

        assert!(f.track("app-opened", T0).is_some());
        click(&f.controller, Hit::Close);
        assert_eq!(
            f.refusal("app-opened", "how-did-you-hear", T0 + DAY),
            Some(Skip::AskedRecently { wait: days(2) })
        );

        assert!(f.track("app-opened", T0 + 3 * DAY).is_some());
        click(&f.controller, Hit::Option(1));
        f.controller.surface().fire_timers();
        assert_eq!(
            f.refusal("app-opened", "how-did-you-hear", T0 + 300 * DAY),
            Some(Skip::Answered)
        );
    }

    #[test]
    fn repeat_every_brings_a_survey_back() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "mood",
            Rule::on("app-opened").repeat_every(days(90)),
        )]);
        assert!(f.track("app-opened", T0).is_some());
        click(&f.controller, Hit::Option(0));
        f.controller.surface().fire_timers();
        assert_eq!(f.track("app-opened", T0 + 30 * DAY), None);
        assert!(f.track("app-opened", T0 + 90 * DAY).is_some());
    }

    #[test]
    fn chance_decides_only_when_everything_else_allows() {
        let f = fixture();
        f.controller.add_surveys(vec![asked_by(
            "mood",
            Rule::on("app-opened").from_nth(2).chance(0.5),
        )]);

        // Too early: the reason is the count, whatever the roll.
        f.controller.fixed_roll.set(Some(0.9));
        assert_eq!(
            f.refusal("app-opened", "mood", T0),
            Some(Skip::NotYet { seen: 1, needed: 2 })
        );
        assert_eq!(f.refusal("app-opened", "mood", T0), Some(Skip::Chance));
        f.controller.fixed_roll.set(Some(0.1));
        assert_eq!(f.track("app-opened", T0).as_deref(), Some("mood"));
    }

    #[test]
    fn what_was_asked_is_still_known_after_a_restart() {
        let scratch = Scratch::new("controller-restart");
        let rule = || Rule::on("export-finished").from_nth(2);

        {
            let first_run = fixture();
            first_run.remember_in(&scratch);
            first_run
                .controller
                .add_surveys(vec![asked_by("export-quality", rule())]);
            first_run.track("export-finished", T0);
            assert!(first_run.track("export-finished", T0).is_some());
            // The showing is on disk before the card is even answered.
            assert!(history(&scratch).contains(&format!("asked\t1\t{T0}\t0\texport-quality\n")));
            click(&first_run.controller, Hit::Option(1));
            assert!(history(&scratch).contains(&format!("asked\t1\t{T0}\t1\texport-quality\n")));
        }

        let second_run = fixture();
        second_run.remember_in(&scratch);
        second_run
            .controller
            .add_surveys(vec![asked_by("export-quality", rule())]);
        assert_eq!(
            second_run.refusal("export-finished", "export-quality", T0 + 30 * DAY),
            Some(Skip::AskedBefore)
        );
        assert!(!second_run.visible());
        // The count carried over too: two from the first run and one now.
        second_run.controller.surface().fire_timers();
        assert!(history(&scratch).contains("event\t3\texport-finished\n"));
    }

    #[test]
    fn counts_reach_the_disk_a_moment_later() {
        let scratch = Scratch::new("controller-flush");
        let f = fixture();
        f.remember_in(&scratch);

        f.track("export-finished", T0);
        f.track("export-finished", T0);
        f.track("import-finished", T0);
        assert_eq!(
            f.controller.surface().pending(),
            [1_000],
            "one write is arranged for all three"
        );
        assert!(!history(&scratch).contains("event"));

        f.controller.surface().fire_timers();
        let text = history(&scratch);
        assert!(text.contains("event\t2\texport-finished\n"));
        assert!(text.contains("event\t1\timport-finished\n"));
    }

    #[test]
    fn without_a_usable_folder_rules_stay_silent_but_show_still_works() {
        let f = fixture();
        f.controller
            .add_surveys(vec![asked_by("by-rule", Rule::on("export-finished"))]);
        f.controller.memory_failed();

        assert_eq!(
            f.refusal("export-finished", "by-rule", T0),
            Some(Skip::MemoryFailed)
        );
        assert!(!f.visible());

        f.controller.show(survey());
        assert_eq!(f.showing().as_deref(), Some("export-quality"));
    }

    #[test]
    fn a_rule_does_not_show_a_card_it_cannot_remember_showing() {
        let scratch = Scratch::new("controller-unwritable");
        let dir = scratch.0.join("pollbear");
        let f = fixture();
        let (store, memory) = Store::open(&dir, T0).unwrap();
        f.controller.use_store(store, memory);
        f.controller
            .add_surveys(vec![asked_by("by-rule", Rule::on("export-finished"))]);

        // The folder disappears under the app.
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            f.refusal("export-finished", "by-rule", T0),
            Some(Skip::MemoryFailed)
        );
        assert!(!f.visible());
        // A card that never went up is not reported as shown.
        f.controller.surface().fire_timers();
        assert!(f.shown().is_empty());
    }

    #[test]
    fn what_happened_before_remembering_still_counts() {
        let scratch = Scratch::new("controller-absorb");
        let f = fixture();
        f.track("export-finished", T0);
        f.track("export-finished", T0);
        f.controller.show(survey());

        f.remember_in(&scratch);
        let text = history(&scratch);
        assert!(text.contains("event\t2\texport-finished\n"));
        assert!(text.contains(&format!("asked\t1\t{T0}\t0\texport-quality\n")));

        // Remembering in the same folder again must not count it all twice.
        f.remember_in(&scratch);
        f.track("export-finished", T0);
        f.controller.surface().fire_timers();
        assert!(history(&scratch).contains("event\t3\texport-finished\n"));
    }

    #[test]
    fn two_cards_in_one_app_share_what_they_remember() {
        let scratch = Scratch::new("controller-shared");
        let main_window = fixture();
        let other_window = fixture();
        main_window.remember_in(&scratch);
        other_window.remember_in(&scratch);
        other_window.controller.set_limits(Limits::default());
        other_window
            .controller
            .add_surveys(vec![asked_by("by-rule", Rule::on("export-finished"))]);

        // A card goes up in one window. The other window knows, and keeps
        // the gap.
        main_window.controller.show(survey());
        assert_eq!(
            other_window.refusal("export-finished", "by-rule", T0 + DAY),
            Some(Skip::GapNotOver { wait: days(6) })
        );
        // Counts from both windows land in the one file.
        main_window.track("export-finished", T0 + DAY);
        main_window.controller.surface().fire_timers();
        other_window.controller.surface().fire_timers();
        assert!(history(&scratch).contains("event\t2\texport-finished\n"));
    }

    #[test]
    fn forgetting_starts_over() {
        let scratch = Scratch::new("controller-forget");
        let f = fixture();
        f.remember_in(&scratch);
        f.controller
            .add_surveys(vec![asked_by("by-rule", Rule::on("export-finished"))]);
        assert!(f.track("export-finished", T0).is_some());
        click(&f.controller, Hit::Close);
        assert_eq!(f.track("export-finished", T0), None);

        f.controller.forget();
        assert_eq!(
            history(&scratch),
            format!("pollbear-history 1\nfirst\t{T0}\n")
        );
        assert_eq!(f.track("export-finished", T0).as_deref(), Some("by-rule"));
    }

    #[test]
    fn detaching_leaves_the_file_alone() {
        let scratch = Scratch::new("controller-detach");
        let f = fixture();
        f.remember_in(&scratch);
        f.controller.detach_memory();
        f.controller.show(survey());
        f.track("export-finished", T0);
        f.controller.surface().fire_timers();
        assert_eq!(
            history(&scratch),
            format!("pollbear-history 1\nfirst\t{T0}\n")
        );
    }

    // --- For screen readers -----------------------------------------------

    /// What kind of thing each item is, and what is said for it.
    fn spoken(f: &Fixture) -> Vec<(ItemKind, String)> {
        f.controller
            .items()
            .into_iter()
            .map(|item| (item.kind, item.label))
            .collect()
    }

    fn said(kind: ItemKind, label: &str) -> (ItemKind, String) {
        (kind, label.to_owned())
    }

    #[test]
    fn a_question_is_described_in_reading_order() {
        let f = fixture();
        assert_eq!(spoken(&f), [], "nothing is up yet");

        f.controller.show(survey());
        assert_eq!(
            spoken(&f),
            [
                said(ItemKind::Text, "How was that export?"),
                said(ItemKind::Button(Hit::Option(0)), "Bad"),
                said(ItemKind::Button(Hit::Option(1)), "Fine"),
                said(ItemKind::Button(Hit::Option(2)), "Good"),
                said(ItemKind::Button(Hit::Close), "Close"),
            ]
        );
        // Each thing is where the card draws it.
        for item in f.controller.items() {
            if let ItemKind::Button(hit) = item.kind {
                assert_eq!(f.controller.rect_of(hit), Some(item.rect));
            }
            assert!(item.rect.w > 0.0 && item.rect.h > 0.0, "{item:?}");
        }
        assert_eq!(f.controller.text_box_label(), None);

        f.controller.hide();
        assert_eq!(spoken(&f), [], "and nothing once it is gone");
    }

    #[test]
    fn the_ends_of_a_score_are_spoken_with_their_numbers() {
        let f = fixture();
        f.controller.show(
            Survey::score("recommend", "How likely are you to recommend it?", 0, 10)
                .labels("Not likely", "Very likely"),
        );
        let items = spoken(&f);
        assert_eq!(items.len(), 1 + 11 + 1);
        assert_eq!(
            items[1],
            said(ItemKind::Button(Hit::Option(0)), "0, Not likely")
        );
        assert_eq!(items[6], said(ItemKind::Button(Hit::Option(5)), "5"));
        assert_eq!(
            items[11],
            said(ItemKind::Button(Hit::Option(10)), "10, Very likely")
        );

        // Without words for its ends, a score is only numbers.
        f.controller
            .show(Survey::score("stars", "How was it?", 1, 5));
        let items = spoken(&f);
        assert_eq!(items[1], said(ItemKind::Button(Hit::Option(0)), "1"));
        assert_eq!(items[5], said(ItemKind::Button(Hit::Option(4)), "5"));
    }

    #[test]
    fn a_follow_up_and_the_thank_you_are_described_too() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        assert_eq!(
            spoken(&f),
            [
                said(ItemKind::Text, "What went wrong?"),
                said(ItemKind::Button(Hit::Skip), "Skip"),
                said(ItemKind::Button(Hit::Send), "Send"),
                said(ItemKind::Button(Hit::Close), "Close"),
            ]
        );
        // The text box is the system's own control; this is its name.
        assert_eq!(
            f.controller.text_box_label().as_deref(),
            Some("What went wrong?")
        );

        click(&f.controller, Hit::Skip);
        assert_eq!(spoken(&f), [said(ItemKind::Text, "Thanks")]);
        assert_eq!(f.controller.text_box_label(), None);
    }

    #[test]
    fn pressing_for_a_screen_reader_is_the_same_as_a_click() {
        let f = fixture();
        // Nothing is up, so there is nothing to press.
        assert!(!f.controller.press(Hit::Option(0)));

        f.controller.show(with_follow_up());
        // Not on this card: it has no Send yet, and no ninth answer.
        assert!(!f.controller.press(Hit::Send));
        assert!(!f.controller.press(Hit::Option(8)));
        assert_eq!(f.events.lock().unwrap().len(), 0);

        assert!(f.controller.press(Hit::Option(0)));
        let Some(Event::Answered(answer)) = last_event(&f) else {
            panic!("expected an answer");
        };
        assert_eq!(
            answer.value,
            AnswerValue::Choice {
                index: 0,
                label: "Bad".to_owned()
            }
        );
        // The follow-up is up now, with its own things to press.
        assert!(!f.controller.press(Hit::Option(0)));
        f.controller.surface().type_text("the audio drifted");
        assert!(f.controller.press(Hit::Send));
        assert_eq!(
            answered_text(&f),
            [("q2".to_owned(), "the audio drifted".to_owned())]
        );

        // And closing is a dismissal, as it is with the pointer.
        f.controller.show(survey());
        assert!(f.controller.press(Hit::Close));
        assert!(matches!(last_event(&f), Some(Event::Dismissed { .. })));
    }

    #[test]
    fn a_button_the_keyboard_is_on_is_drawn_like_one_under_the_pointer() {
        let f = fixture();
        let surface = f.controller.surface();
        f.controller.show(survey());
        /// The colours the card's buttons are filled with, which is where
        /// the pointer being over one shows.
        struct Fills(Vec<crate::theme::Rgba>);
        impl Painter for Fills {
            fn card(
                &mut self,
                _: f64,
                _: f64,
                _: f64,
                _: crate::theme::Rgba,
                _: crate::theme::Rgba,
            ) {
            }
            fn fill_round_rect(&mut self, _: layout::Rect, _: f64, color: crate::theme::Rgba) {
                self.0.push(color);
            }
            fn polyline(&mut self, _: &[(f64, f64)], _: f64, _: crate::theme::Rgba) {}
            fn text(
                &mut self,
                _: &str,
                _: layout::Rect,
                _: FontRole,
                _: crate::theme::Rgba,
                _: paint::Align,
            ) {
            }
            fn text_line(
                &mut self,
                _: &str,
                _: layout::Rect,
                _: FontRole,
                _: crate::theme::Rgba,
                _: paint::Align,
            ) {
            }
        }
        let fills = |controller: &Controller<FakeSurface>| {
            let mut painter = Fills(Vec::new());
            controller.paint(false, &mut painter);
            painter.0
        };
        let at_rest = fills(&f.controller);

        let before = surface.redraws.get();
        f.controller.focus_changed(Some(Hit::Option(1)));
        assert_eq!(surface.redraws.get(), before + 1);
        let focused = fills(&f.controller);
        assert_ne!(focused, at_rest);
        // The same as the pointer being over it.
        f.controller.focus_changed(None);
        let (x, y) = f.controller.rect_of(Hit::Option(1)).unwrap().center();
        f.controller.pointer_moved(x, y);
        assert_eq!(fills(&f.controller), focused);
        f.controller.pointer_left();

        // Saying the same thing twice draws nothing again.
        f.controller.focus_changed(Some(Hit::Option(1)));
        let before = surface.redraws.get();
        f.controller.focus_changed(Some(Hit::Option(1)));
        assert_eq!(surface.redraws.get(), before);

        // A new card starts with the keyboard on nothing.
        f.controller.show(survey());
        assert_eq!(fills(&f.controller), at_rest);
    }

    #[test]
    fn a_card_going_up_is_said_and_every_change_is_passed_on() {
        let f = fixture();
        let surface = f.controller.surface();
        f.controller.show(with_follow_up());
        assert_eq!(
            *surface.announced.borrow(),
            ["Survey: How was that export?"]
        );
        assert_eq!(surface.content_changes.get(), 1);

        // The follow-up is said as well: it is a new question.
        click(&f.controller, Hit::Option(0));
        assert_eq!(
            *surface.announced.borrow(),
            ["Survey: How was that export?", "What went wrong?"]
        );
        assert_eq!(surface.content_changes.get(), 2);

        // The thank-you and the card going away change what is there,
        // without anything being said.
        click(&f.controller, Hit::Skip);
        assert_eq!(surface.content_changes.get(), 3);
        f.controller.hide();
        assert_eq!(surface.content_changes.get(), 4);
        assert_eq!(surface.announced.borrow().len(), 2);

        // Hiding a card that is not up changes nothing.
        f.controller.hide();
        assert_eq!(surface.content_changes.get(), 4);
    }

    // --- The card's own words ---------------------------------------------

    fn german() -> Words {
        Words::for_language("de").expect("German is built in")
    }

    /// The same survey as `with_follow_up`, written in German.
    fn german_follow_up() -> Survey {
        Survey::choice("export", "Wie war der Export?", ["Schlecht", "Okay", "Gut"])
            .follow_up(FollowUp::text("Was ist schiefgelaufen?").after_choices([0]))
    }

    #[test]
    fn a_card_says_its_own_words_in_the_language_it_is_in() {
        let f = fixture();
        f.controller.set_words(german());
        // Words alone put no card up.
        assert!(!f.visible());
        assert!(f.controller.surface().presented.borrow().is_empty());
        assert_eq!(f.controller.card_name(), "Umfrage");

        f.controller.show(german_follow_up());
        assert_eq!(
            *f.controller.surface().announced.borrow(),
            ["Umfrage: Wie war der Export?"]
        );
        assert_eq!(
            spoken(&f).last(),
            Some(&said(ItemKind::Button(Hit::Close), "Schließen"))
        );

        click(&f.controller, Hit::Option(0));
        assert_eq!(
            spoken(&f),
            [
                said(ItemKind::Text, "Was ist schiefgelaufen?"),
                said(ItemKind::Button(Hit::Skip), "Überspringen"),
                said(ItemKind::Button(Hit::Send), "Senden"),
                said(ItemKind::Button(Hit::Close), "Schließen"),
            ]
        );

        click(&f.controller, Hit::Skip);
        assert_eq!(spoken(&f), [said(ItemKind::Text, "Danke")]);
    }

    #[test]
    fn a_longer_word_gets_a_wider_button_on_the_card() {
        let f = fixture();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        let english = f.controller.rect_of(Hit::Skip).expect("Skip is up");

        f.controller.set_words(german());
        let german = f.controller.rect_of(Hit::Skip).expect("Skip is still up");
        assert!(german.w > english.w);
        // The fake surface makes every letter seven wide.
        assert!(german.w >= 12.0 * 7.0);
        // It grew to the left: Send keeps the right edge.
        let send = f.controller.rect_of(Hit::Send).expect("Send is up");
        assert!(german.x + german.w <= send.x);
        // And a click still lands on it.
        click(&f.controller, Hit::Skip);
        assert_eq!(spoken(&f), [said(ItemKind::Text, "Danke")]);
    }

    #[test]
    fn changing_the_words_puts_a_card_that_is_up_up_again() {
        let f = fixture();
        let surface = f.controller.surface();
        f.controller.show(with_follow_up());
        click(&f.controller, Hit::Option(0));
        surface.type_text("the audio drifted");
        let (presented, changes) = (
            surface.presented.borrow().len(),
            surface.content_changes.get(),
        );

        f.controller.set_words(german());
        assert_eq!(surface.presented.borrow().len(), presented + 1);
        assert_eq!(surface.content_changes.get(), changes + 1);
        assert!(spoken(&f).contains(&said(ItemKind::Button(Hit::Send), "Senden")));
        // The follow-up is still up, with what was typed still in its box,
        // and nothing was said or reported for the change.
        assert!(surface.has_text_box());
        assert_eq!(surface.announced.borrow().len(), 2);
        click(&f.controller, Hit::Send);
        assert_eq!(
            answered_text(&f),
            [("q2".to_owned(), "the audio drifted".to_owned())]
        );

        // The same words again change nothing.
        f.controller.show(survey());
        let presented = surface.presented.borrow().len();
        f.controller.set_words(german());
        assert_eq!(surface.presented.borrow().len(), presented);
    }

    #[test]
    fn words_of_the_apps_own_are_used_as_given() {
        let f = fixture();
        f.controller
            .set_words(Words::english().thanks("Cheers").close("Go away"));
        f.controller.show(survey());
        assert_eq!(
            spoken(&f).last(),
            Some(&said(ItemKind::Button(Hit::Close), "Go away"))
        );
        click(&f.controller, Hit::Option(1));
        assert_eq!(spoken(&f), [said(ItemKind::Text, "Cheers")]);
        // The ones that were not replaced are still English.
        assert_eq!(f.controller.card_name(), "Survey");
    }
}
