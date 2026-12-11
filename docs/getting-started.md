# Getting started

PollBear attaches to a window your app already has. After that you can show
a card in that window's bottom-right corner, from any thread.

There are three steps. Only the second differs from one toolkit to the next.

1. [Add PollBear](#1-add-pollbear)
2. [Attach it to your window](#2-attach-it-to-your-window):
   [winit](#winit), [egui](#egui), [iced](#iced), [Tauri](#tauri),
   [SwiftUI and AppKit](#swiftui-and-appkit), [C and C++](#c-and-c)
3. [Show a card](#3-show-a-card)

## 1. Add PollBear

```toml
[dependencies]
pollbear = { git = "https://github.com/beb050123/pollbear" }
```

It is not on crates.io yet, and needs Rust 1.88 or later. Add
`features = ["http"]` if PollBear should
[send answers somewhere](answers.md) itself.

macOS and Windows are supported. On anything else `attach` returns
`Error::UnsupportedPlatform`, so that is where you decide what your app does
without a card.

## 2. Attach it to your window

Attach once, **on the UI thread, after the window exists**. `attach` takes
anything that can hand out a raw window handle, which every toolkit below
can. Keep what it returns for as long as you want the card.

Three things that catch people out, whatever the toolkit:

- **The wrong thread.** A window handle is only good on the UI thread, which
  on macOS is the main thread. Off it, `attach` returns
  `Error::NotOnUiThread`. Once attached, everything else works from any
  thread.
- **Too early.** A view that is not in a window yet gives
  `Error::NoHostWindow`. Each section below shows the first moment that
  works.
- **Dropping the handle.** The card is removed when the last `PollBear` for
  it is dropped. Keep one in your app's state. It is cheap to clone and can
  be sent to other threads.

Each snippet below is cut down from a working app in [`hosts/`](../hosts),
which you can run with `cargo run -p host-winit` and so on.

### winit

Attach in `resumed`, right after creating the window.

```rust
use pollbear::PollBear;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowId};

#[derive(Default)]
struct App {
    // Above the window, so that the card is dropped first.
    bear: Option<PollBear>,
    window: Option<Window>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window = event_loop
            .create_window(Window::default_attributes())
            .expect("create the window");
        self.bear = PollBear::attach(&window).ok();
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let WindowEvent::CloseRequested = event {
            self.bear = None;
            event_loop.exit();
        }
    }
}
```

- **Not in `main`.** winit has no window until `resumed`.
- **Mind the order of the fields.** Rust drops them top to bottom, and the
  card should go before its window does.

Checked with winit 0.30.

### egui

eframe hands out the window through its `Frame`, so the first pass over your
UI is the first chance to attach.

```rust
use eframe::egui;
use pollbear::PollBear;

#[derive(Default)]
struct App {
    bear: Option<PollBear>,
    attach_tried: bool,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if !self.attach_tried {
            self.attach_tried = true;
            self.bear = PollBear::attach(frame).ok();
        }
        // ... your own UI ...
    }
}
```

- **On the first pass, from the `Frame`.** That is the place that has been
  checked. Attaching earlier, in the closure you give `run_native`, has not
  been tried.
- **Try once.** This method runs on every pass, so remember that you tried,
  whether or not it worked.

Checked with eframe 0.38.

### iced

iced lends you the window inside a closure, on the UI thread. Attach there
and send the handle back to your app in a message.

```rust
use iced::{Task, window};
use pollbear::PollBear;

#[derive(Debug, Clone)]
enum Message {
    Opened(window::Id),
    Attached(Result<PollBear, String>),
}

fn attach(window: &dyn window::Window) -> Result<PollBear, String> {
    PollBear::attach(window).map_err(|e| e.to_string())
}

fn update(app: &mut App, message: Message) -> Task<Message> {
    match message {
        Message::Opened(id) => window::run(id, attach).map(Message::Attached),
        Message::Attached(bear) => {
            // Kept, so that the card lives as long as the app does.
            app.bear = bear.ok();
            Task::none()
        }
    }
}

// And where the app is built:
//     .subscription(|_| window::open_events().map(Message::Opened))
```

- **There is no window to borrow in `update` or `view`.** `window::run` is
  the way in.
- **Keep the handle in your state.** One that only lives in the message is
  dropped as soon as the message is handled, and the card goes with it.

Checked with iced 0.14.

### Tauri

Attach in `setup`, then hand the card to Tauri's own state so that commands
can reach it.

```rust
use pollbear::PollBear;
use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let window = app
                .get_webview_window("main")
                .ok_or("the main window is missing")?;
            let bear = PollBear::attach(&window)?;
            // Any command can now take `State<PollBear>`.
            app.manage(bear);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("run the Tauri app");
}
```

- **The card is not part of your page.** It is a native panel over the
  window, so HTML and CSS cannot reach it, and it does not appear in the
  webview's inspector. Show it from Rust, or from a command your page calls.

Checked with Tauri 2.

### SwiftUI and AppKit

Use the Swift package. [From Swift, and from C](swift.md) has how to add it,
how to find your window from SwiftUI, and the rest of what it does.

```swift
import PollBearKit

let bear = PollBear(window: window) // on the main thread
```

### C and C++

One header, [`pollbear.h`](../crates/pollbear-ffi/include/pollbear.h), and a
static library. [From Swift, and from C](swift.md#from-c-and-c) shows both.

## 3. Show a card

```rust
use pollbear::Survey;

bear.on_event(|event| println!("{event:?}"));
bear.show(Survey::choice(
    "export-quality",          // your own stable id; results are grouped by it
    "How was that export?",
    ["Bad", "Fine", "Good"],
));
```

A card appears in the bottom-right corner of your window. Click an answer:
it says thanks and goes, and your listener is told which answer it was.

Keep typing in your own window while the card is up. It never takes the
keyboard by itself.

## Where next

| To | Read |
|---|---|
| Ask a score, a longer list, or a typed follow-up | [What it can ask](questions.md) |
| Ask at the right moment, and not too often | [Letting it pick the moment](when-to-ask.md) |
| Collect the answers | [Sending answers somewhere](answers.md) |
| Ship in a language other than English | [In another language](languages.md) |
| Know what a screen reader user gets | [With a screen reader](screen-readers.md) |

---

[Back to the README](../README.md)
