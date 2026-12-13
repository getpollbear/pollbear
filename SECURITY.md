# Reporting a security problem

PollBear runs inside other people's apps, so a weakness in it is a weakness
in each of them. If you have found one, thank you. Please report it
privately first.

## How to report it

Use GitHub's private report form: on this repository, **Security › Report a
vulnerability** ([straight to the form](../../security/advisories/new)).
Only the people who look after PollBear can read what you send there.

Please do not open an issue or a pull request for it. Both are public the
moment they are made.

Say what you found, in which version or commit, on which system, and how to
make it happen. A small example helps more than anything else.

## What to expect

PollBear is looked after by very few people, so a first reply can take a few
days. A fix goes out as a new version. If you would like to be named when it
does, say so.

## Which versions get fixes

Until 1.0, only the newest release. A version that is already out cannot be
changed, so a fix is always a new version of the crate and of the Swift
package.

## What counts

- The library in `crates/pollbear`: the card's window, what it keeps on
  disk, and what it sends when the `http` feature is on.
- The C interface and the Swift package.
- The files attached to a release.
- The website and the dashboard at pollbear.io. Their code is not in this
  repository, but a problem with them can be reported the same way.

## What is as intended

A few things look like weaknesses and are not:

- **The key can be read out of the app.** Any key shipped inside a desktop
  app can be. `supabase/setup.sql` is written for that: whoever holds the
  publishable key can add rows, and cannot read, change or delete a single
  one.
- **Whoever holds that key can add rows no card produced.** The table turns
  away rows of the wrong shape. It cannot tell an honest row from an
  invented one, and nor can any other place a desktop app writes to.

What would never be as intended is PollBear sending something the app did not
ask it to. [Sending answers somewhere](https://pollbear.io/docs/answers) lists
every field that is sent, and they go only to the table or URL the app
names. Anything else, or anywhere else, is a problem worth reporting.
