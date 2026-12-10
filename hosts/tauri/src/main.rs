//! Spike host: a Tauri app. The page is plain HTML with a text field; the
//! card is PollBear's own native panel, not part of the webview.
//!
//! Run it normally to see and click the card, or with `POLLBEAR_SELFTEST=1`
//! to run the scripted checks and exit.

use std::cell::RefCell;

use pollbear::{Card, PollBear};
use tauri::Manager;

thread_local! {
    /// Tauri's managed state must be `Send + Sync`. PollBear is tied to the
    /// UI thread, so park it there instead.
    static BEAR: RefCell<Option<PollBear>> = const { RefCell::new(None) };
}

/// The page reports what is typed, so a test can see that typing carried on.
#[tauri::command]
fn report(text: String) {
    println!("draft={text}");
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![report])
        .setup(|app| {
            let window = app
                .get_webview_window("main")
                .ok_or("the main window is missing")?;
            let bear = PollBear::attach(&window)?;
            if PollBear::selftest_requested() {
                bear.run_selftest("tauri");
            } else {
                bear.show(
                    Card::new("How was that export?", ["Bad", "Fine", "Good"]),
                    |event| println!("pollbear: {event:?}"),
                );
            }
            BEAR.with(|slot| *slot.borrow_mut() = Some(bear));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("run the Tauri app");
}
