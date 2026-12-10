//! The winit host the way a real app would use PollBear: attach, listen,
//! show. It never touches the self-test, so `plain` minus `baseline` is the
//! size PollBear adds to a shipping binary.

use pollbear::{PollBear, Survey};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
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
            .with_title("PollBear: winit")
            .with_inner_size(LogicalSize::new(760.0, 520.0));
        let window = event_loop
            .create_window(attributes)
            .expect("create the host window");

        let bear = PollBear::attach(&window).expect("attach PollBear");
        bear.on_event(|event| println!("pollbear: {event:?}"));
        bear.show(Survey::choice(
            "export-quality",
            "How was that export?",
            ["Bad", "Fine", "Good"],
        ));

        self.bear = Some(bear);
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let WindowEvent::CloseRequested = event {
            self.bear = None;
            event_loop.exit();
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("create the event loop");
    event_loop
        .run_app(&mut App::default())
        .expect("run the event loop");
}
