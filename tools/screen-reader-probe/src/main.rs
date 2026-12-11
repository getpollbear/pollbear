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
//! Then it starts the host twice more to type the follow-up, once through
//! each interface. It asks for the keyboard to be in the text box, which
//! Windows itself must then say is where key presses go. It types with real
//! key presses and presses Send. The box must hold what was typed, the host
//! must be told it, and the keyboard must go back to the host's window.
//!
//! It prints everything it is told and exits with 1 if anything is missing.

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
