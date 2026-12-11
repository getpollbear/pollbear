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

"Passes" means the scripted checks (see below): 71 of them on Windows and 75
on macOS. They show a card, look for its rounded edge and shadow, resize and
move the host, click an answer, show a card from another thread, and make one
listener panic on purpose. Then they leave the asking to rules: a card that
waits for its event and its delay, quiet, asking once, and the gap between
cards. They pick a score, pick from a stacked list, and type an answer into a
follow-up. They read the card the way a screen reader does and press an answer
through it. On macOS they also ask, as a screen reader does, for the keyboard
to go into the follow-up's text box, and type there. The Windows card is asked
the same from outside the app, by `tools/screen-reader-probe`. They put a card
in German, where the Skip button has to grow for its word, and in Japanese,
and read the card's own words back. Last, they take the host through full size
and minimise. After each step they confirm that the card is still pinned to
the bottom-right corner and that the keyboard never left the host, except
while the follow-up's text box was being typed into.

The macOS results are from a developer machine. The Windows results are from
a hosted CI runner (one small screen at 100% scale), where the script clicks
the card with real input; the badge above shows the latest run. Nobody has
used it at a Windows desktop yet, so high-DPI screens, several monitors, and
how it looks and feels there are still unjudged, typing into a follow-up
included. CI saves a picture of the card in each host as the `card-windows`
artifact.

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

The winit and SwiftUI hosts ask a follow-up if you pick "Bad": click into its
box, type, and press Return. The winit host also has a rule in it: once the
first card is gone, click the window. The third click asks for a score.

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

## What it can ask

| A score | A longer list | A follow-up in words |
|---|---|---|
| ![A card with the numbers 0 to 10 in a row](docs/card-score.png) | ![A card with five answers stacked one under another](docs/card-list.png) | ![A card with a one-line text box, Skip and Send](docs/card-follow-up.png) |

```rust
use pollbear::{FollowUp, Survey};

// One-click answers. Up to four short ones share a row; more are stacked.
Survey::choice(
    "heard-from",
    "How did you hear about us?",
    ["A friend", "YouTube", "Discord", "Search", "Somewhere else"],
);

// A score: 0 to 10, or 1 to 5.
Survey::score("recommend", "How likely are you to recommend Editor?", 0, 10)
    .labels("Not likely", "Very likely");

// One more question, answered in a few typed words.
Survey::choice("export-quality", "How was that export?", ["Bad", "Fine", "Good"])
    .follow_up(FollowUp::text("What went wrong?").after_choices([0]));
```

A follow-up comes after any answer unless you narrow it:
`.after_choices([0])`, `.after_score_at_most(6)` or `.after_score_at_least(9)`.

- **The first answer is never lost.** It is reported the moment it is clicked.
  What is typed arrives as a second `Answered`, with the question id `"q2"`.
  Skipping the follow-up reports nothing more.
- **The text box is one line.** Return sends and Escape skips. What is typed
  is trimmed and cut off at 1000 characters.
- **This is the one place the card takes the keyboard**, and only when the
  person puts it there: by clicking into the box, or with a screen reader
  (see below). While they type, your window is told it lost focus, as it
  would be for any other window. It gets the keyboard back when they send,
  skip or close.
- **A list shows eight answers at most**, and a score eleven numbers.

## With a screen reader

The card is drawn, not built from buttons, so it says what it holds.

- **What is read:** the card is called "Survey". Inside it are the question,
  each answer as a button, and Close. A score's first and last numbers are
  read with the words for their ends ("0, Not likely"). A follow-up's text box
  is named after its question.
- **When a card goes up it is announced**, without moving the keyboard or the
  screen reader's place.
- **Answers can be pressed from the screen reader.** The card still never
  takes the keyboard by itself.
- **A follow-up can be typed.** When a screen reader asks for the keyboard to
  be in the text box, the card takes it, as it does for a click.
- **macOS:** VoiceOver finds the card as a group in a window of its own. The
  card takes the keyboard for a screen reader only while your app is the one
  in front: the same request made of an app in the background takes nothing
  from the app the person is in.
- **Windows:** Narrator, NVDA and JAWS find real buttons and text, which the
  card puts where it draws and which draw nothing themselves. If a screen
  reader moves the keyboard onto one, Return and Space press it, Tab and the
  arrow keys move on, and Escape hands the keyboard back to your window.

Two limits. There is not yet a way to reach the card with the keyboard alone,
without a screen reader. And all of this has been checked through the
interfaces screen readers use, from inside and outside the app, not yet by
listening with one.

## In another language

The question, its answers and the follow-up are yours, in whatever language
you write them. The card adds five words of its own: Skip and Send under a
follow-up, the thank-you, and what a screen reader calls the card and its
close button. Say which language those are in:

```rust
bear.set_language("de"); // false if German did not come built in

bear.show(
    Survey::choice("export-quality", "Wie war der Export?", ["Schlecht", "Okay", "Gut"])
        .follow_up(FollowUp::text("Was ist schiefgelaufen?").after_choices([0])),
);
```

- **English until you say otherwise.** The card does not go by the
  computer's language. Only you know what language your question is in, and
  a German Skip under an English question helps nobody.
- **28 languages come built in:** Chinese in simplified characters `zh-Hans`
  and in traditional ones `zh-Hant`, Czech `cs`, Danish `da`, Dutch `nl`,
  English `en`, Finnish `fi`, French `fr`, German `de`, Greek `el`, Hindi
  `hi`, Hungarian `hu`, Indonesian `id`, Italian `it`, Japanese `ja`, Korean
  `ko`, Norwegian `nb`, Polish `pl`, Portuguese as written in Brazil `pt-BR`
  and in Portugal `pt-PT`, Romanian `ro`, Russian `ru`, Spanish `es`, Swedish
  `sv`, Thai `th`, Turkish `tr`, Ukrainian `uk` and Vietnamese `vi`.
- **A tag is read loosely.** `de-AT`, `de_CH` and `DE` are all German.
  `zh-TW` gets traditional characters, and `pt` alone is Brazil's.
- **Words of your own** work too, for a language that is not built in or for
  a different tone. Any you leave out stay as they are:

  ```rust
  bear.set_words(Words::english().skip("Not now").thanks("Thank you!"));
  ```

- **A longer word gets a wider button.** Skip and Send grow to fit, up to
  half the row each.

Two limits here. The built-in words are the ones each language's own apps
use for these things, and have not yet been checked by native speakers. And
languages written right to left, such as Arabic and Hebrew, are not built in:
the card is not laid out the other way round yet.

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
`pollbear_track` and `pollbear_set_quiet`. A survey is put together first with
`pollbear_survey_choice` or `pollbear_survey_score`; everything is described
in [`pollbear.h`](crates/pollbear-ffi/include/pollbear.h).

## From Swift

`swift/PollBearKit` is a Swift package around the C interface.

```swift
import PollBearKit

let bear = PollBear(window: window) // on the main thread
bear?.setApp(id: "com.example.editor", version: "1.2.0")
bear?.add(
    .init(
        id: "export-quality", question: "How was that export?", options: ["Bad", "Fine", "Good"],
        followUp: .init("What went wrong?", after: .choices([0]))),
    when: .on("export-finished", fromNth: 3)
)
bear?.add(
    .score(
        id: "recommend", question: "How likely are you to recommend Editor?",
        lowLabel: "Not likely", highLabel: "Very likely"),
    when: .on("export-finished", fromNth: 20)
)

bear?.track("export-finished") // wherever it happens, from any thread
bear?.setQuiet(true)           // while a card would be in the way
bear?.setLanguage("de")        // the card's own words; English until told

bear?.onEvent { event in
    if case .answered(let answer) = event {
        print(answer.surveyID, answer.questionID, answer.value) // .choice, .score or .text
    }
}
```

The package links a prebuilt library that is not in the repository. Build it
once with `swift/build-xcframework.sh`: one file for Apple Silicon and Intel
Macs, about 2.5 MB. `swift/vendor.sh <folder>` builds it and copies the whole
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
       count(*) filter (where outcome = 'shown')                            as shown,
       count(*) filter (where outcome = 'answered' and answer_text is null) as answered,
       count(*) filter (where outcome = 'dismissed')                        as dismissed
from pollbear_responses
group by survey_id;
```

Shown, minus answered and dismissed, is how often a card was ignored, or
taken away by the app before anyone got to it. (A typed follow-up is a second
`answered` row for the same card, which is why the count leaves those out.)

An answer fills one of three columns: `choice_index` (with `choice_label`),
`score`, or `answer_text` for a follow-up, whose row has the question id
`q2`.

```sql
-- The average of each score.
select survey_id, round(avg(score), 1) as average, count(*) as answers
from pollbear_responses
where score is not null
group by survey_id;

-- What people typed, newest first.
select occurred_at, survey_id, answer_text
from pollbear_responses
where answer_text is not null
order by occurred_at desc;
```

Two things that catch people out:

- **Run `setup.sql` again after updating PollBear.** A table made before
  scores and typed answers existed refuses those rows. PollBear drops a row
  that is refused and tells `on_error`; it does not keep retrying it.
- **Typed answers are free text.** People write whatever they like there,
  sometimes about themselves, so treat `answer_text` as personal data.

- **Offline is fine.** Each row is written to a small queue on disk and
  sent from a background thread. An answer given offline, or just before the
  app quits, goes out the next time there is a connection.
- **The key is safe to ship.** Anyone can read a key out of a desktop app, so
  the table accepts new rows from it and nothing else: no reading, changing
  or deleting.
- **No extra libraries.** Requests go through the operating system's own
  networking (`NSURLSession`, WinHTTP), so the machine's proxy settings and
  certificates apply.
- **What is sent:** the survey and question ids, the answer (a choice, a
  score, or the words typed), the time, your app's id and version, the
  platform, and a random install id made on first run. That is the whole row.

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

## What is here

| Path | What |
|---|---|
| `crates/pollbear` | The library: the card's behaviour and look (shared), the two native panels, when to ask (rules and what is remembered), sending answers (`http` feature), the self-test |
| `crates/pollbear-ffi` | C interface (`include/pollbear.h`) for Swift, C++ and others |
| `swift/` | The Swift package (`PollBearKit`) and the scripts that build its library |
| `hosts/` | One small app per toolkit, each showing the same card |
| `tools/screen-reader-probe` | Reads the card the way a screen reader on Windows does, for CI |
| `supabase/setup.sql` | The table the rows go to, for your own Supabase project |
