//! Example app: a bare winit window with nothing drawn in it.
//!
//! Run it normally to see and click the card, or with `POLLBEAR_SELFTEST=1`
//! to run the scripted checks and exit.
//!
//! The first card asks a follow-up of anyone who picks "Bad". It also shows
//! a rule at work: answer or close the first card, then click the window.
//! The third click asks for a score.

use pollbear::{App as BearApp, FollowUp, Limits, PollBear, Rule, Survey, http};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

#[derive(Default)]
struct App {
    // Declared before the window so the card is dropped first.
    bear: Option<PollBear>,
    window: Option<Window>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("PollBear example: winit")
            .with_inner_size(LogicalSize::new(760.0, 520.0));
        let window = event_loop
            .create_window(attributes)
            .expect("create the host window");

        let bear = PollBear::attach(&window).expect("attach PollBear");
        send_answers(&bear);
        if PollBear::selftest_requested() {
            bear.run_selftest("winit");
        } else {
            bear.on_event(|event| println!("pollbear: {event:?}"));
            bear.show(
                Survey::choice(
                    "export-quality",
                    "How was that export?",
                    ["Bad", "Fine", "Good"],
                )
                .follow_up(
                    FollowUp::text("What went wrong?")
                        .after_choices([0])
                        .placeholder("A few words"),
                ),
            );

            // A second survey, asked by a rule. A real app would keep the
            // default limits and call `remember`, so that this is asked once
            // per install and not once per run.
            bear.set_limits(Limits::none());
            bear.add_survey(
                Survey::score(
                    "third-click",
                    "Three clicks in. How likely are you to recommend this window?",
                    0,
                    10,
                )
                .labels("Not likely", "Very likely")
                .when(Rule::on("window-clicked").from_nth(3)),
            );
        }

        self.bear = Some(bear);
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.bear = None;
                event_loop.exit();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } => {
                if let Some(bear) = &self.bear {
                    bear.track("window-clicked");
                }
            }
            _ => {}
        }
    }
}

/// Send answers somewhere if the environment says where: `POLLBEAR_WEBHOOK`,
/// or `POLLBEAR_SUPABASE_URL` with `POLLBEAR_SUPABASE_KEY`. A real app would
/// pass its own settings instead of reading the environment.
fn send_answers(bear: &PollBear) {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let builder = if let Some(url) = var("POLLBEAR_WEBHOOK") {
        http::webhook(url)
    } else if let (Some(url), Some(key)) =
        (var("POLLBEAR_SUPABASE_URL"), var("POLLBEAR_SUPABASE_KEY"))
    {
        http::supabase(url, key)
    } else {
        return;
    };
    let app = BearApp::new("io.pollbear.host.winit", env!("CARGO_PKG_VERSION"));
    match builder
        .on_error(|error| eprintln!("pollbear: {error}"))
        .start(&app)
    {
        Ok(sink) => bear.add_sink(sink),
        Err(e) => eprintln!("pollbear: {e}"),
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("create the event loop");
    event_loop
        .run_app(&mut App::default())
        .expect("run the event loop");
}
