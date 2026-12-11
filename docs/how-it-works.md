# How it works, and how it is checked

The card is a small native window of its own, pinned to yours. This page says
how that is done on each system, what has been checked and how, and what is
in the repository.

## How it works

- **macOS:** a borderless, non-activating `NSPanel` is added to the host
  window as a child window. AppKit moves, orders and hides it with the host;
  PollBear re-pins it when the host's size changes. One custom view draws the
  card.
- **Windows:** an owned popup window with `WS_EX_NOACTIVATE`. Windows keeps it
  above its owner and hides it when the owner is minimised; a WinEvent hook
  re-pins it when the owner moves or resizes. Drawing is GDI. GDI cannot draw
  a smooth corner or a shadow, and Windows only rounds a window by itself on
  some versions, so a second, click-through window around the card shows a
  picture of its rounded edge and shadow. It looks the same on Windows 10 and
  11, with or without a graphics card.

Neither side uses a webview or an async runtime. What the card does and how it
looks is written once and shared; each panel only draws and reports the
pointer.

The follow-up's text box is the system's own one-line text field, placed
inside the card (`NSTextField`, or an `EDIT` control), so typing, selection,
paste and input methods behave as they do everywhere else. The card's window
can take the keyboard only while that box is up, and only by a click into it
or a screen reader's asking.

## How it is checked

![CI](https://github.com/beb050123/pollbear/actions/workflows/ci.yml/badge.svg)

| Host | macOS | Windows |
|---|---|---|
| winit | passes | passes |
| egui (eframe) | passes | passes |
| iced | passes | passes |
| Tauri | passes | passes |
| SwiftUI, through the C interface | passes | not applicable |

"Passes" means a script of checks, run inside the app against a real
window: 75 of them on macOS and 71 on Windows. In order, they:

- **Show a card** and look for its rounded edge and shadow.
- **Resize and move the host**, to see the card stay in its corner.
- **Click an answer**, show a card from another thread, and make one listener
  panic on purpose.
- **Leave the asking to rules:** a card that waits for its event and its
  delay, quiet, asking once, and the gap between cards.
- **Ask each kind of question:** pick a score, pick from a stacked list, and
  type an answer into a follow-up.
- **Read the card the way a screen reader does** and press an answer through
  it. On macOS they also ask, as a screen reader does, for the keyboard to go
  into the follow-up's text box, and type there. The Windows card is asked
  the same from outside the app, by `tools/screen-reader-probe`.
- **Put a card in German**, where the Skip button has to grow for its word,
  and in Japanese, and read the card's own words back.
- **Take the host through full size and minimise.**

After each step they confirm that the card is still pinned to the
bottom-right corner and that the keyboard never left the host, except while
the follow-up's text box was being typed into.

The macOS results are from a developer machine. The Windows results are from
a hosted CI runner (one small screen at 100% scale), where the script clicks
the card with real input; the badge above shows the latest run. Nobody has
used it at a Windows desktop yet, so high-DPI screens, several monitors, and
how it looks and feels there are still unjudged, typing into a follow-up
included. CI saves a picture of the card in each host as the `card-windows`
artifact.

### Running the checks yourself

To run the scripted checks, set `POLLBEAR_SELFTEST=1`. The host prints
one line of JSON and exits with 0 on a full pass.

```sh
POLLBEAR_SELFTEST=1 cargo run -p host-winit
POLLBEAR_SELFTEST=1 POLLBEAR_SELFTEST_FULL=1 cargo run -p host-egui   # the longer script
hosts/swift/build.sh selftest
```

## What is in the repository

| Path | What |
|---|---|
| `crates/pollbear` | The library: the card's behaviour and look (shared), the two native panels, when to ask (rules and what is remembered), sending answers (`http` feature), the self-test |
| `crates/pollbear-ffi` | C interface (`include/pollbear.h`) for Swift, C++ and others |
| `swift/` | The Swift package (`PollBearKit`) and the scripts that build its library |
| `hosts/` | One small app per toolkit, each showing the same card |
| `tools/screen-reader-probe` | Reads the card the way a screen reader on Windows does, for CI |
| `supabase/setup.sql` | The table the rows go to, for your own Supabase project |

---

[Back to the README](../README.md)
