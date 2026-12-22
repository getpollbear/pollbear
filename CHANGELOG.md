# What changed

What is new in each version of PollBear, newest first, for people who ship it
in an app.

Versions follow [semantic versioning](https://semver.org). Until 1.0, a
change that could break your build, or change what the card does in an app
that is already shipped, raises the middle number.

## Not released yet

## 0.1.1

On 22 December 2026. The library itself is the same as in 0.1.0.

- **The page on crates.io.** Its pictures show and its links open. The
  README that went out with 0.1.0 named them in a way crates.io could not
  follow.

## 0.1.0

The first release, on 22 December 2026.

- **The card.** A native panel on macOS and Windows, pinned to the corner of
  your window, that never takes the keyboard from it.
- **Questions.** A few choices, a score, a longer list stacked one under
  another, and a follow-up answered in a few typed words.
- **Picking the moment.** Rules on what happens in your app, limits that
  hold for every survey, quiet, and a memory of what has been asked that
  lasts across runs.
- **Answers.** A callback in your own code. With the `http` feature, a table
  in your own Supabase project or any URL that takes a JSON `POST`, queued
  on disk and sent in the background. They go over `https` only, and never
  on to wherever a redirect points.
- **Languages.** The card's own words in 28 languages, or in words of yours.
- **Screen readers.** What is on the card can be read, an answer pressed and
  a follow-up typed, through the interfaces VoiceOver, Narrator, NVDA and
  JAWS use.
- **Swift and C.** A C interface, and a Swift package around it.
