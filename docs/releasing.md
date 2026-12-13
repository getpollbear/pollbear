# Releasing

For whoever looks after PollBear. A release has two halves, and they can be
done on different days: the library on crates.io for Rust apps, and a built
library on GitHub for Swift apps.

**Neither half can be taken back.** A version on crates.io stays there for
good, and so does a tag that people's apps have been built against. Read the
whole page before starting.

## Before either half

1. **Choose the version** and put it in `Cargo.toml` at the top of the
   repository (`version` under `[workspace.package]`). Build once so that
   `Cargo.lock` takes it.
2. **Say what changed.** In `CHANGELOG.md`, move what is under "Not released
   yet" under a heading for the version, and leave "Not released yet" empty
   above it. Commit it with the two files from the first step, and push.
3. **Wait for CI to pass** on that commit. It builds the library with the
   oldest Rust it promises, runs the scripted checks in every example app on
   Windows, reads the card as a screen reader does, and checks that
   `THIRD-PARTY-NOTICES.md` still names everything PollBear is built with.
4. **Run the checks on a Mac.** CI does not, unless its Mac job is started by
   hand: `POLLBEAR_SELFTEST=1 POLLBEAR_SELFTEST_FULL=1` with each example
   app, as [How it is checked](https://pollbear.io/docs/how-it-works#how-it-is-checked) describes.
   The Mac has to be unlocked and left alone while they run.

## The library on crates.io

Only the library, `pollbear`, goes there. The C interface is not published:
nothing on crates.io could use it.

1. **Take out the switch.** `crates/pollbear/Cargo.toml` has a line
   `publish = false`, with a comment above it. Delete the line and its
   comment, and commit.
2. **Look at what would be sent:**

   ```sh
   cargo package -p pollbear --list
   cargo publish -p pollbear --dry-run
   ```

3. **Send it:** `cargo publish -p pollbear`. This needs a crates.io account
   and its token (`cargo login`).

Three things that catch people out:

- **The name is only yours once the first version is up.** Until then
  anyone can take `pollbear`.
- **The README is what crates.io shows.** Its pictures and links are read
  from GitHub, so they only work if the repository is public.
- **A mistake means a new version.** A version can be hidden ("yanked") but
  never replaced.

## The library for Swift apps

An app that adds PollBear by the repository's address needs a library that
is already built. A release is where it gets it.

1. **Start the workflow.** On GitHub: Actions › Release › Run workflow, and
   give it the version, the same one as in `Cargo.toml`.
2. **Let it work.** On a Mac that GitHub lends, it builds the library for
   both kinds of Mac, writes the file's address and checksum into
   `Package.swift`, runs the Swift package's tests against it, commits that
   one file, tags the commit `v` and the version, and drafts a release with
   the file attached.
3. **Publish the draft.** Releases › the draft › Publish. Until then nothing
   can be downloaded.

Three things that catch people out:

- **It commits to the branch it was started from.** Start it from `main`,
  and pull afterwards: your copy is one commit behind.
- **The repository has to be public** for anyone else's Xcode to download
  the file.
- **Do not run `swift/package-release.sh` and commit what it writes.** The
  checksum has to be the one of the file the workflow attaches, and a file
  built on your Mac is not that file.

## Afterwards

The guides are on the website, so these two edits are made in the
`pollbear-web` repository, in `content/docs`:

- In [From Swift, and from C](https://pollbear.io/docs/swift) (`swift.md`), take out the "Not
  yet" line under "By the repository's address".
- In [Getting started](https://pollbear.io/docs/getting-started) (`getting-started.md`), replace
  the `git` line with the version, and take out "It is not on crates.io
  yet".

---

[Back to the README](../README.md)
