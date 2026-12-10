//! The winit host with PollBear left out, so the size PollBear adds to a
//! release binary can be measured as `host-winit` minus `baseline`.

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

#[derive(Default)]
struct App {
    window: Option<Window>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("PollBear spike: winit baseline")
            .with_inner_size(LogicalSize::new(760.0, 520.0));
        self.window = Some(
            event_loop
                .create_window(attributes)
                .expect("create the host window"),
        );
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let WindowEvent::CloseRequested = event {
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
