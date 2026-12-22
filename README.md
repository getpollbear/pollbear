<!-- Pictures and links to files are written as full addresses on purpose.
     crates.io shows this page too, and it looks for a plain path such as
     docs/card.png inside crates/pollbear, where none of these files are. -->

<p align="center">
  <img src="https://raw.githubusercontent.com/getpollbear/pollbear/main/assets/logo/pollbear-c-peek.svg" width="128" height="128" alt="PollBear logo: a polar bear peeking up from the bottom edge of the icon">
</p>

<h1 align="center">PollBear</h1>

<p align="center">A tiny native survey card for desktop apps. One question, one click, gone.</p>

<picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/window-dark.png"><img src="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/window-light.png" alt="The card pinned to the corner of a SwiftUI window"></picture>

PollBear asks the people using your desktop app one question, at a moment
you choose, in a small card in the corner of your window. They click an
answer and carry on. The answer goes to your own code, or to a table or URL
of yours.

- **It never takes the keyboard.** The card can be clicked while the person
  keeps typing in your window. Only a follow-up's text box takes the
  keyboard, and only when the person puts it there.
- **Native, not a webview.** A small panel of its own on macOS and Windows,
  drawn with the system's own text and graphics. No webview, no async
  runtime, no UI toolkit to adopt.
- **It picks the moment.** Give a survey a rule ("after the third export")
  and report what happens in your app. It asks once, never more than one
  card a week, and never while you have asked for quiet.
- **The answers are yours.** A callback, a table in your own Supabase
  project, or any URL that takes a JSON `POST`. Nothing goes to us unless
  you send it there.
- **Readable by screen readers**, and its own words come in 28 languages.
- **For Rust, Swift and C.** Checked in winit, egui, iced, Tauri and SwiftUI.

## A first card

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

Where `window` comes from differs by toolkit.
[Getting started](https://pollbear.io/docs/getting-started) has the few lines for winit, egui,
iced, Tauri, SwiftUI and C, with what catches people out in each.

## What it can ask

| A score | A longer list | A follow-up in words |
|---|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/card-score-dark.png"><img src="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/card-score-light.png" alt="A card with the numbers 0 to 10 in a row"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/card-list-dark.png"><img src="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/card-list-light.png" alt="A card with five answers stacked one under another"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/card-follow-up-dark.png"><img src="https://raw.githubusercontent.com/getpollbear/pollbear/main/docs/card-follow-up-light.png" alt="A card with a one-line text box, Skip and Send"></picture> |

```rust
Survey::score("recommend", "How likely are you to recommend Editor?", 0, 10)
    .labels("Not likely", "Very likely")
    .follow_up(FollowUp::text("What is the main reason?").after_score_at_most(6))
    .when(Rule::on("export-finished").from_nth(20));
```

## Guides

The guides live on the website, at [pollbear.io/docs](https://pollbear.io/docs).

| Guide | What is in it |
|---|---|
| [Getting started](https://pollbear.io/docs/getting-started) | Adding PollBear and attaching it to a window in each toolkit |
| [What it can ask](https://pollbear.io/docs/questions) | Choices, scores, typed follow-ups, and hearing the answer |
| [Letting it pick the moment](https://pollbear.io/docs/when-to-ask) | Rules, the limits that hold for every survey, quiet, and why a card did not appear |
| [Sending answers somewhere](https://pollbear.io/docs/answers) | Your own Supabase table or a webhook, what is sent, and queries to read it back |
| [In another language](https://pollbear.io/docs/languages) | The card's own words in 28 languages, or in words of yours |
| [With a screen reader](https://pollbear.io/docs/screen-readers) | What is read, pressed and typed with VoiceOver, Narrator, NVDA and JAWS |
| [From Swift, and from C](https://pollbear.io/docs/swift) | The Swift package, finding your window in SwiftUI, and the C header |
| [How it works, and how it is checked](https://pollbear.io/docs/how-it-works) | The native panels, the scripted checks, and what is in the repository |

## Reading the answers

The library ends where the answers arrive: in your code, your table or your
URL. What you make of them from there is yours to build.

If you would rather not build it, [pollbear.io](https://pollbear.io) keeps
the answers for you and shows how many people were asked, how many answered,
what they chose and what they wrote. That is the paid plan, and
[its dashboard can be tried with sample data](https://pollbear.io/demo).
Sending to it uses the library's own webhook, so nothing in your app changes
but a line. The library is free, and complete without it.

## Where it stands

![CI](https://github.com/getpollbear/pollbear/actions/workflows/ci.yml/badge.svg)

| Host | macOS | Windows |
|---|---|---|
| winit | passes | passes |
| egui (eframe) | passes | passes |
| iced | passes | passes |
| Tauri | passes | passes |
| SwiftUI, through the C interface | passes | not applicable |

"Passes" means a script of 75 checks on macOS and 71 on Windows, run inside
each of these apps against a real window.
[How it is checked](https://pollbear.io/docs/how-it-works#how-it-is-checked) says what they
cover.

What has not been done yet:

- **Nobody has used it at a Windows desktop.** The Windows results come from
  a hosted CI machine with one small screen, so high-DPI screens and several
  monitors are unjudged.
- **Nobody has listened to it with a screen reader.** It is checked through
  the interfaces screen readers use.
- **The card cannot be reached with the keyboard alone**, without a screen
  reader.
- **Languages written right to left** are not built in, and no native
  speaker has checked the built-in words.
- **Linux** is not supported.

## Try it

```sh
cargo run -p host-winit    # a bare window
cargo run -p host-egui
cargo run -p host-iced
cargo run -p host-tauri
hosts/swift/build.sh       # SwiftUI, linked against the C interface
```

Each shows the card. Type in the app's text field, click an answer, and keep
typing: the text should carry on in the field.

The winit and SwiftUI apps ask a follow-up if you pick "Bad": click into its
box, type, and press Return. The winit app also has a rule in it: once the
first card is gone, click the window. The third click asks for a score.

## Helping

The most useful help needs no code: trying the card at a Windows desktop,
listening to it with a screen reader, or reading its words in your own
language. [CONTRIBUTING.md](https://github.com/getpollbear/pollbear/blob/main/CONTRIBUTING.md) says how, and what a change to
the code has to keep true.

A security problem is reported privately. [SECURITY.md](https://github.com/getpollbear/pollbear/blob/main/SECURITY.md) says
how.

## Licence

PollBear is yours to use under either of

- the Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/getpollbear/pollbear/blob/main/LICENSE-APACHE)), or
- the MIT licence ([LICENSE-MIT](https://github.com/getpollbear/pollbear/blob/main/LICENSE-MIT)),

whichever you prefer. Both let you ship it in an app of any kind.

An app that ships PollBear also carries the few libraries PollBear is built
with. [THIRD-PARTY-NOTICES.md](https://github.com/getpollbear/pollbear/blob/main/THIRD-PARTY-NOTICES.md) is their notice, ready
to go wherever your app lists its acknowledgements.

The name PollBear and the bear logo are not part of either licence.
[TRADEMARKS.md](https://github.com/getpollbear/pollbear/blob/main/TRADEMARKS.md) says what they may be used for.

Unless you say otherwise, anything you intentionally submit to be included
in PollBear, as defined in the Apache-2.0 licence, is licensed as above,
with no further terms or conditions.
