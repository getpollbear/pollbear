# PollBear

A tiny native survey card for desktop apps. One question, one click, gone.

![The card pinned to the corner of a SwiftUI window](docs/spike-swiftui.png)

This repository is at Phase 0: a spike that answers one question. Can a small
card, drawn in its own native panel, sit in the corner of any desktop app's
window without using that app's UI toolkit and without taking focus?

## Where it stands

| Host | macOS | Windows |
|---|---|---|
| winit | 21 of 21 checks pass | compiles, not run yet |
| egui (eframe) | 21 of 21 | compiles, not run yet |
| iced | 21 of 21 | compiles, not run yet |
| Tauri | 21 of 21 | not built yet (needs a Windows machine) |
| SwiftUI, through the C interface | 21 of 21 | not applicable |

The checks are scripted (see below). They show a card, resize and move the
host, click an answer, then take the host through full size and minimise, and
confirm after each step that the card is still pinned to the bottom-right
corner and that keyboard focus never left the host.

The Windows panel in `crates/pollbear/src/windows.rs` type-checks against the
Windows API but has never been run. The CI workflow runs the same scripted
checks on a Windows runner; until that has passed, treat Windows as unproven.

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
POLLBEAR_SELFTEST=1 POLLBEAR_SELFTEST_FULL=1 cargo run -p host-egui   # adds fullscreen and minimise
hosts/swift/build.sh selftest
```

## Using it

```rust
use pollbear::{Card, PollBear};

let bear = PollBear::attach(&window)?; // anything with a raw window handle
bear.show(
    Card::new("How was that export?", ["Bad", "Fine", "Good"]),
    |event| println!("{event:?}"),
);
```

For now every call must happen on the UI thread.

## How it works

- **macOS:** a borderless, non-activating `NSPanel` is added to the host
  window as a child window. AppKit moves, orders and hides it with the host;
  PollBear re-pins it when the host's size changes. One custom view draws the
  card.
- **Windows:** an owned popup window with `WS_EX_NOACTIVATE`. Windows keeps it
  above its owner and hides it when the owner is minimised; a WinEvent hook
  re-pins it when the owner moves or resizes. Drawing is GDI for now.

Neither side uses a webview or an async runtime.

## What is here

| Path | What |
|---|---|
| `crates/pollbear` | The library: card layout, the two native panels, the self-test |
| `crates/pollbear-ffi` | C interface (`include/pollbear.h`) for Swift, C++ and others |
| `hosts/` | One small app per toolkit, each showing the same card |
