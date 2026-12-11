# What it can ask

One question, answered with one click: a few choices, or a score. Then, if
you want, one more answered in a few typed words.

| A score | A longer list | A follow-up in words |
|---|---|---|
| ![A card with the numbers 0 to 10 in a row](card-score.png) | ![A card with five answers stacked one under another](card-list.png) | ![A card with a one-line text box, Skip and Send](card-follow-up.png) |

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
  person puts it there: by clicking into the box, or with a
  [screen reader](screen-readers.md). While they type, your window is told
  it lost focus, as it would be for any other window. It gets the keyboard
  back when they send, skip or close.
- **A list shows eight answers at most**, and a score eleven numbers.

## Hearing the answer

```rust
bear.on_event(|event| println!("{event:?}"));
```

The listener hears three things: `Shown` when a card goes up, then `Answered`
or `Dismissed` if the person does either. It runs on the UI thread, so it
must return quickly, and it is never called from inside your own call to
`show`.

To have PollBear send every answer to a table or a URL itself, see
[Sending answers somewhere](answers.md).

---

[Back to the README](../README.md)
