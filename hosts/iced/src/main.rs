//! Spike host: an iced app, with a text field to type in while the card is up.
//!
//! Run it normally to see and click the card, or with `POLLBEAR_SELFTEST=1`
//! to run the scripted checks and exit.

use std::cell::RefCell;

use iced::widget::{column, text, text_input};
use iced::{Element, Task, window};
use pollbear::{Card, PollBear};

thread_local! {
    /// iced only lends the window handle inside a closure whose result must
    /// be `Send`. PollBear is tied to the UI thread, so it cannot travel back
    /// through a message; park it on the UI thread instead.
    static BEAR: RefCell<Option<PollBear>> = const { RefCell::new(None) };
}

/// Widget id of the text field, so it can be focused at startup.
const DRAFT: &str = "draft";

#[derive(Default)]
struct App {
    draft: String,
    status: String,
}

#[derive(Debug, Clone)]
enum Message {
    Opened(window::Id),
    Attached(Result<(), String>),
    DraftChanged(String),
}

fn attach(window: &dyn window::Window) -> Result<(), String> {
    let bear = PollBear::attach(window).map_err(|e| e.to_string())?;
    if PollBear::selftest_requested() {
        bear.run_selftest("iced");
    } else {
        bear.show(
            Card::new("How was that export?", ["Bad", "Fine", "Good"]),
            |event| println!("pollbear: {event:?}"),
        );
    }
    BEAR.with(|slot| *slot.borrow_mut() = Some(bear));
    Ok(())
}

fn update(app: &mut App, message: Message) -> Task<Message> {
    match message {
        Message::Opened(id) => Task::batch([
            window::run(id, attach).map(Message::Attached),
            iced::widget::operation::focus(DRAFT),
        ]),
        Message::Attached(result) => {
            app.status = match result {
                Ok(()) => "PollBear attached".to_owned(),
                Err(e) => format!("attach failed: {e}"),
            };
            Task::none()
        }
        Message::DraftChanged(draft) => {
            println!("draft={draft}");
            app.draft = draft;
            Task::none()
        }
    }
}

fn view(app: &App) -> Element<'_, Message> {
    column![
        text("iced host").size(24),
        text("Type below, then click the card. Typing should carry on."),
        text_input("Type here", &app.draft)
            .id(DRAFT)
            .on_input(Message::DraftChanged),
        text(&app.status),
    ]
    .spacing(10)
    .padding(20)
    .into()
}

fn main() -> iced::Result {
    iced::application(App::default, update, view)
        .title("PollBear spike: iced")
        .window_size((760.0, 520.0))
        .subscription(|_| window::open_events().map(Message::Opened))
        .run()
}
