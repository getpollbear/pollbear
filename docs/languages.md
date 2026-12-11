# In another language

The card's own few words come in 28 languages. You say which one; the card
never guesses.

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

---

[Back to the README](../README.md)
