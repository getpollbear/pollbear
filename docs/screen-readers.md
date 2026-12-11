# With a screen reader

Someone who cannot see the card is told when it goes up, can have it read,
can press an answer, and can type a follow-up.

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

---

[Back to the README](../README.md)
