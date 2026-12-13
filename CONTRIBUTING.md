# Helping with PollBear

PollBear is small on purpose and looked after by very few people, so this
page is short: where help counts most, how to say something is wrong, and how
to check a change before sending it.

## Where help counts most

The README lists [what has not been done yet](README.md#where-it-stands).
Three of those need no code at all, only someone at the right desk:

- **Try it at a Windows desktop.** Every Windows result so far comes from a
  hosted machine with one small screen. Nobody has seen the card on a
  high-DPI screen or across several monitors.
- **Listen to it with a screen reader.** The card is checked through the
  interfaces screen readers use. Nobody has yet listened to it with
  VoiceOver, Narrator, NVDA or JAWS.
- **Read the card's words in your language.** The five words the card
  supplies itself come in 28 languages, and no native speaker has checked
  them.

Two of the forms under [New issue](../../issues/new/choose) are for exactly
this: one for what you found at a desk or with a screen reader, and one for
a word that is wrong. Good news is as useful as bad: "it sat in the right
corner on two monitors at 150%" fills in a blank.

## Saying something is wrong

Open an issue with the "Something is wrong" form. The most useful line in it
is whether the trouble also shows in one of the example apps in `hosts/`:
that says at once whether it is PollBear, or how PollBear meets your app.

A security problem is the one thing not to open an issue for. Report it
privately, as [SECURITY.md](SECURITY.md) describes.

The guides are on the website, at
[pollbear.io/docs](https://pollbear.io/docs), and are not kept in this
repository. If one of them is wrong or unclear, an issue here is still the
way to say so.

## Changing the code

A small change with one purpose is the easiest to say yes to. For anything
larger, open an issue first and say what you have in mind, so that nobody
builds something that cannot go in.

You need stable Rust. The Swift package and the SwiftUI example also need a
Mac with Xcode.

### What a change has to keep true

These are what PollBear is for, so a change that gives one of them up will
not go in:

- **The card never takes the keyboard** from the app's window. Only a
  follow-up's text box does, and only when the person puts it there.
- **Native, and nothing else.** No webview, no async runtime, no UI toolkit.
- **The app is never held up or brought down.** Sending never waits on the
  UI thread, and a panic inside PollBear does not reach the app.
- **Nothing leaves the app that the app did not send.** PollBear has no
  telemetry of its own.
- **Very few libraries.** Sending answers uses the system's own networking
  and adds none. If a change adds or drops a library,
  `THIRD-PARTY-NOTICES.md` has to say so, and CI fails until it does
  (`tools/check-notices.sh`).
- **The oldest Rust it promises still builds it.** That is `rust-version` in
  `crates/pollbear/Cargo.toml`, and CI builds with exactly that.

### Checking it

```sh
cargo test -p pollbear --features http,selftest
cargo test -p pollbear-ffi
```

Then the scripted checks, which put the card in a real window and click it:

```sh
POLLBEAR_SELFTEST=1 cargo run -p host-winit
```

The app prints one line of JSON and exits with 0 when every check passes.
Leave the machine alone while it runs: the checks watch where the keyboard
is. [How it is checked](https://pollbear.io/docs/how-it-works#how-it-is-checked)
says what the script covers, and how to run the longer one.

For a change to the C interface or the Swift package, on a Mac:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin   # once
swift/build-xcframework.sh
swift test
```

CI runs the checks on Windows for every pull request. It runs them on a Mac
only when started by hand, so say in the pull request which system you
checked on.

## What happens to it

- **Licence.** As the README says: unless you say otherwise, what you submit
  is under the same two licences as the rest, with no further terms.
- **What changed.** A change that people who ship PollBear will notice gets
  a line in [CHANGELOG.md](CHANGELOG.md), under "Not released yet".
- **Time.** A first reply can take a few days.

PollBear's name and logo are not part of the licences.
[TRADEMARKS.md](TRADEMARKS.md) says what they may be used for.
