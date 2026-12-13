//! Example app: an iced app, with a text field to type in while the card is
//! up.
//!
//! Run it normally to see and click the card, or with `POLLBEAR_SELFTEST=1`
//! to run the scripted checks and exit.

use iced::widget::{column, text, text_input};
use iced::{Element, Task, window};
use pollbear::{PollBear, Survey};

/// Widget id of the text field, so it can be focused at startup.
const DRAFT: &str = "draft";

#[derive(Default)]
struct App {
    draft: String,
    status: String,
    /// Kept so the card lives as long as the app does.
    bear: Option<PollBear>,
}

#[derive(Debug, Clone)]
enum Message {
    Opened(window::Id),
    Attached(Result<PollBear, String>),
    DraftChanged(String),
}

/// iced lends the window handle inside a closure on the UI thread, which is
/// where PollBear has to attach. The handle it returns can then travel back
/// to the app in a message like any other value.
fn attach(window: &dyn window::Window) -> Result<PollBear, String> {
    let bear = PollBear::attach(window).map_err(|e| e.to_string())?;
    if PollBear::selftest_requested() {
        bear.run_selftest("iced");
    } else {
        bear.on_event(|event| println!("pollbear: {event:?}"));
        bear.show(Survey::choice(
            "export-quality",
            "How was that export?",
            ["Bad", "Fine", "Good"],
        ));
    }
    Ok(bear)
}

fn update(app: &mut App, message: Message) -> Task<Message> {
    match message {
        Message::Opened(id) => Task::batch([
            window::run(id, attach).map(Message::Attached),
            iced::widget::operation::focus(DRAFT),
        ]),
        Message::Attached(Ok(bear)) => {
            app.bear = Some(bear);
            app.status = "PollBear attached".to_owned();
            Task::none()
        }
        Message::Attached(Err(e)) => {
            app.status = format!("attach failed: {e}");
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
        .title("PollBear example: iced")
        .window_size((760.0, 520.0))
        .subscription(|_| window::open_events().map(Message::Opened))
        .run()
}
