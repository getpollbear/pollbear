//! Reads the PollBear card the way a screen reader on Windows does.
//!
//!     screen-reader-probe <path to a host built with the selftest feature>
//!
//! It starts the host, finds the card, and asks Windows about it through
//! the two interfaces screen readers use: UI Automation (Narrator) and the
//! older Microsoft Active Accessibility (NVDA and JAWS, for controls like
//! these). The question, its answers and the close button must be there by
//! name and kind. Pressing an answer through UI Automation must bring up
//! the follow-up, with its text box named after its question. Pressing Skip
//! through the older interface must bring up the thank-you.
//!
//! It prints everything it is told and exits with 1 if anything is missing.
//! Afterwards it starts the host again with parts of the card's hidden
//! controls left out, and prints what is found then, for comparison only.

#[cfg(windows)]
mod probe;

#[cfg(windows)]
fn main() {
    std::process::exit(probe::run());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("screen-reader-probe only does anything on Windows");
}
