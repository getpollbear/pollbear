//! Example app: a Tauri app. The page is plain HTML with a text field; the
//! card is PollBear's own native panel, not part of the webview.
//!
//! Run it normally to see and click the card, or with `POLLBEAR_SELFTEST=1`
//! to run the scripted checks and exit.

use pollbear::{PollBear, Survey};
use tauri::Manager;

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
                bear.on_event(|event| println!("pollbear: {event:?}"));
                bear.show(Survey::choice(
                    "export-quality",
                    "How was that export?",
                    ["Bad", "Fine", "Good"],
                ));
            }
            // Ordinary managed state: any command can now reach the card
            // with `State<PollBear>`.
            app.manage(bear);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("run the Tauri app");
}
