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

"Passes" means the scripted checks (see below), 41 of them. They show a card,
resize and move the host, click an answer, show a card from another thread,
and make one listener panic on purpose. Then they leave the asking to rules:
a card that waits for its event and its delay, quiet, asking once, and the gap
between cards. Last, they take the host through full size and minimise. After
each step they confirm that the card is still pinned to the bottom-right
corner and that keyboard focus never left the host.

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

The winit host also has a rule in it: close the first card, then click the
window. The third click asks a second question.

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

The listener hears three things: `Shown` when a card goes up, then `Answered`
or `Dismissed` if the person does either. It is never called from inside your
own call to `show`.

## Letting it pick the moment

`show` asks right now. Usually it is better to say what happens in your app
and let PollBear decide. Give each survey a rule, then report events.

```rust
use pollbear::{App, Rule, Survey};

// Once, at startup.
let app = App::new("com.example.editor", env!("CARGO_PKG_VERSION"));
bear.remember(&app)?; // know on the next run what was asked on this one

bear.add_survey(
    Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"])
        .when(Rule::on("export-finished").from_nth(3)),
);

// Wherever it happens, from any thread.
bear.track("export-finished");

// While a card would be in the way: recording, presenting, mid-export.
bear.set_quiet(true);
```

A rule starts from an event and narrows it down.

| Add to the rule | To |
|---|---|
| `.from_nth(3)` | wait for the third time the event happens, counted across runs |
| `.delay(Duration::from_secs(2))` | let a moment pass after the event |
| `.chance(0.2)` | ask only one time in five |
| `.installed_for(days(14))` | leave a new install alone for two weeks |
| `.repeat_every(days(90))` | ask again every three months |
| `.until_answered(days(7))` | try again a week after a card was closed, until it is answered |

`days` is `pollbear::days`; the delay is a `std::time::Duration`.

What PollBear will not do:

- **Ask twice.** A survey is asked once per install unless its rule lets it
  come back.
- **Crowd.** At most one card a week across all surveys. One event asks at
  most one survey, and none while a card is up.
- **Interrupt.** `set_quiet(true)` takes down the card that is up and holds
  every rule back until `set_quiet(false)`.
- **Nag when it cannot remember.** If its history cannot be saved, rules stop
  asking. Asking again on every run would be worse.

`show` skips rules, limits and quiet: it is for a card the person asked for,
such as a feedback button.

Three things that catch people out:

- **Without `remember`, "once" means once per run.** PollBear then forgets
  when the app quits.
- **The week between cards applies while you are developing too.** Your
  second survey will not appear minutes after your first. Use
  `bear.set_limits(Limits::none())` while trying things out, and
  `bear.forget()` to start over.
- **A misspelt event is silent.** Nothing is waiting for it, so nothing
  happens.

To see why a card did or did not appear, run a debug build or set
`POLLBEAR_DEBUG=1`:

```text
pollbear: not asking "export-quality": its event has happened 1 of 3 times
pollbear: asking "export-quality"
pollbear: not asking "nps": another card was shown recently; the gap between cards ends in 6 days
```

What it remembers is one small text file, `history.txt`, in the app's data
folder: how often each event has happened and which surveys were shown. It
never leaves the machine.

From C the same things are `pollbear_set_app`, `pollbear_add_survey`,
`pollbear_track` and `pollbear_set_quiet`.

## From Swift

`swift/PollBearKit` is a Swift package around the C interface.

```swift
import PollBearKit

let bear = PollBear(window: window) // on the main thread
bear?.setApp(id: "com.example.editor", version: "1.2.0")
bear?.add(
    .init(id: "export-quality", question: "How was that export?", options: ["Bad", "Fine", "Good"]),
    when: .on("export-finished", fromNth: 3)
)

bear?.track("export-finished") // wherever it happens, from any thread
bear?.setQuiet(true)           // while a card would be in the way
bear?.onEvent { event in print(event) }
```

The package links a prebuilt library that is not in the repository. Build it
once with `swift/build-xcframework.sh`: one file for Apple Silicon and Intel
Macs, about 2.4 MB. `swift/vendor.sh <folder>` builds it and copies the whole
package into another project.

## Sending answers somewhere

Turn on the `http` feature and add a sink. It can be a table in your own
Supabase project, or any URL that accepts a JSON `POST`.

```rust
use pollbear::{App, http};

let app = App::new("com.example.editor", env!("CARGO_PKG_VERSION"));
bear.add_sink(
    http::supabase("https://abcdefgh.supabase.co", "sb_publishable_...").start(&app)?,
);
// or: http::webhook("https://example.com/hooks/pollbear").start(&app)?
```

For Supabase, run [`supabase/setup.sql`](supabase/setup.sql) in the project's
SQL editor first. It creates the `pollbear_responses` table and makes it
insert-only for the publishable key. It is safe to run again, and worth doing
after updating PollBear: it brings an older table up to date.

One row arrives each time a card is shown, answered or closed, so the table
can tell you how a survey is doing:

```sql
select survey_id,
       count(*) filter (where outcome = 'shown')     as shown,
       count(*) filter (where outcome = 'answered')  as answered,
       count(*) filter (where outcome = 'dismissed') as dismissed
from pollbear_responses
group by survey_id;
```

Shown, minus answered and dismissed, is how often a card was ignored, or
taken away by the app before anyone got to it.

- **Offline is fine.** Each row is written to a small queue on disk and
  sent from a background thread. An answer given offline, or just before the
  app quits, goes out the next time there is a connection.
- **The key is safe to ship.** Anyone can read a key out of a desktop app, so
  the table accepts new rows from it and nothing else: no reading, changing
  or deleting.
- **No extra libraries.** Requests go through the operating system's own
  networking (`NSURLSession`, WinHTTP), so the machine's proxy settings and
  certificates apply.
- **What is sent:** the survey and question ids, the choice, the time, your
  app's id and version, the platform, and a random install id made on first
  run. That is the whole row.

One limit to know about: because the key is public, anyone who extracts it
can add junk rows. The table's constraints reject malformed ones, but
PollBear does not rate-limit.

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
| `crates/pollbear` | The library: the card's behaviour and look (shared), the two native panels, when to ask (rules and what is remembered), sending answers (`http` feature), the self-test |
| `crates/pollbear-ffi` | C interface (`include/pollbear.h`) for Swift, C++ and others |
| `swift/` | The Swift package (`PollBearKit`) and the scripts that build its library |
| `hosts/` | One small app per toolkit, each showing the same card |
| `supabase/setup.sql` | The table the rows go to, for your own Supabase project |
