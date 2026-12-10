<p align="center">
  <img src="assets/logo/pollbear-c-peek.svg" width="128" height="128" alt="PollBear logo: a polar bear peeking up from the bottom edge of the icon">
</p>

<h1 align="center">PollBear</h1>

<p align="center">A tiny native survey card for desktop apps. One question, one click, gone.</p>

![The card pinned to the corner of a SwiftUI window](docs/spike-swiftui.png)

## Where it stands

![CI](https://github.com/beb050123/pollbear/actions/workflows/ci.yml/badge.svg)

| Host | macOS | Windows |
|---|---|---|
| winit | passes | passes |
| egui (eframe) | passes | passes |
| iced | passes | passes |
| Tauri | passes | passes |
| SwiftUI, through the C interface | passes | not applicable |

"Passes" means the scripted checks (see below), 26 of them. They show a card,
resize and move the host, click an answer, show a card from another thread,
make one listener panic on purpose, then take the host through full size and
minimise. After each step they confirm that the card is still pinned to the
bottom-right corner and that keyboard focus never left the host.

The macOS results are from a developer machine. The Windows results are from
a hosted CI runner (one small screen at 100% scale), where the script clicks
the card with real input; the badge above shows the latest run. Nobody has
used it at a Windows desktop yet, so high-DPI screens, several monitors, and
how it looks and feels there are still unjudged. CI saves a picture of the
card in each host as the `card-windows` artifact.

## Try it

```sh
cargo run -p host-winit    # a bare window
cargo run -p host-egui
cargo run -p host-iced
cargo run -p host-tauri
hosts/swift/build.sh       # SwiftUI, linked against the C interface
```

Each host shows the card. Type in the host's text field, click an answer, and
keep typing: the text should carry on in the field.

To run the scripted checks instead, set `POLLBEAR_SELFTEST=1`. The host prints
one line of JSON and exits with 0 on a full pass.

```sh
POLLBEAR_SELFTEST=1 cargo run -p host-winit
POLLBEAR_SELFTEST=1 POLLBEAR_SELFTEST_FULL=1 cargo run -p host-egui   # the longer script
hosts/swift/build.sh selftest
```

## Using it

```rust
use pollbear::{PollBear, Survey};

// On the UI thread, once the window exists.
let bear = PollBear::attach(&window)?; // anything with a raw window handle
bear.on_event(|event| println!("{event:?}"));

// From any thread, whenever it is a good moment to ask.
bear.show(Survey::choice(
    "export-quality",          // your own stable id; results are grouped by it
    "How was that export?",
    ["Bad", "Fine", "Good"],
));
```

`attach` has to run on the UI thread, because that is the only place a window
handle is valid. The handle it returns can be cloned, stored anywhere and
used from any thread.

## How it works

- **macOS:** a borderless, non-activating `NSPanel` is added to the host
  window as a child window. AppKit moves, orders and hides it with the host;
  PollBear re-pins it when the host's size changes. One custom view draws the
  card.
- **Windows:** an owned popup window with `WS_EX_NOACTIVATE`. Windows keeps it
  above its owner and hides it when the owner is minimised; a WinEvent hook
  re-pins it when the owner moves or resizes. Drawing is GDI for now.

Neither side uses a webview or an async runtime. What the card does and how it
looks is written once and shared; each panel only draws and reports the
pointer.

## What is here

| Path | What |
|---|---|
| `crates/pollbear` | The library: the card's behaviour and look (shared), the two native panels, the self-test |
| `crates/pollbear-ffi` | C interface (`include/pollbear.h`) for Swift, C++ and others |
| `hosts/` | One small app per toolkit, each showing the same card |
