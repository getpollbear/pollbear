<!-- Thank you. A few lines are plenty. CONTRIBUTING.md says what a change has to keep true. -->

## What this changes, and why

## How it was checked

Checked on (system, and which example app):

- [ ] `cargo test -p pollbear --features http,selftest` passes
- [ ] The scripted checks pass in an example app (`POLLBEAR_SELFTEST=1 cargo run -p host-winit`)
- [ ] No library was added or dropped, or `THIRD-PARTY-NOTICES.md` says so (`tools/check-notices.sh` passes)
