//! Example app: an egui app (eframe), with a text field to type in while the
//! card is up.
//!
//! Run it normally to see and click the card, or with `POLLBEAR_SELFTEST=1`
//! to run the scripted checks and exit.

use eframe::egui;
use pollbear::{PollBear, Survey};

#[derive(Default)]
struct App {
    draft: String,
    status: String,
    bear: Option<PollBear>,
    attach_tried: bool,
    focused_once: bool,
}

impl App {
    /// eframe hands out the window handle through `Frame`, so attach on the
    /// first pass.
    fn attach(&mut self, frame: &eframe::Frame) {
        self.attach_tried = true;
        match PollBear::attach(frame) {
            Ok(bear) => {
                if PollBear::selftest_requested() {
                    bear.run_selftest("egui");
                } else {
                    bear.on_event(|event| println!("pollbear: {event:?}"));
                    bear.show(Survey::choice(
                        "export-quality",
                        "How was that export?",
                        ["Bad", "Fine", "Good"],
                    ));
                }
                self.status = "PollBear attached".to_owned();
                self.bear = Some(bear);
            }
            Err(e) => self.status = format!("attach failed: {e}"),
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if !self.attach_tried {
            self.attach(frame);
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("egui host");
            ui.label("Type below, then click the card. Typing should carry on.");
            ui.add_space(8.0);
            let field = ui.text_edit_singleline(&mut self.draft);
            if !self.focused_once {
                field.request_focus();
                self.focused_once = true;
            }
            if field.changed() {
                println!("draft={}", self.draft);
            }
            ui.add_space(8.0);
            ui.label(&self.status);
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "PollBear example: egui",
        options,
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
}
