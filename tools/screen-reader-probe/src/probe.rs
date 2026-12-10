use std::ffi::c_void;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    AccessibleObjectFromWindow, CUIAutomation, IAccessible, IUIAutomation, IUIAutomationElement,
    IUIAutomationInvokePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
    UIA_EditControlTypeId, UIA_InvokePatternId, UIA_PaneControlTypeId, UIA_TextControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_CHILD, GW_HWNDNEXT, GetClassNameW, GetWindow, GetWindowThreadProcessId,
    OBJID_CLIENT,
};
use windows::core::{BOOL, Interface, Result};

/// What the older interface calls the kinds of thing on the card.
const ROLE_TEXT: i32 = 41;
const ROLE_TEXT_BOX: i32 = 42;
const ROLE_BUTTON: i32 = 43;

/// One thing UI Automation finds on the card.
struct Thing {
    /// "Button", "Text", "Edit", "Pane", or the number of another kind.
    kind: String,
    name: String,
    class: String,
    off_screen: bool,
    /// The way to press it, if it can be pressed.
    press: Option<IUIAutomationInvokePattern>,
}

impl Thing {
    fn said(&self) -> String {
        format!("{}: {}", self.kind, self.name)
    }
}

/// One control on the card, as the older interface describes it.
struct Older {
    class: String,
    role: i32,
    name: String,
    action: String,
    accessible: IAccessible,
}

pub fn run() -> i32 {
    let Some(host) = std::env::args().nth(1) else {
        eprintln!("usage: screen-reader-probe <path to a host>");
        return 2;
    };
    // SAFETY: COM is initialised once, on this thread, before any use.
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
        eprintln!("COM would not start: {error}");
        return 2;
    }
    // SAFETY: a COM call with the class and interface it documents.
    let automation: IUIAutomation =
        match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
            Ok(automation) => automation,
            Err(error) => {
                eprintln!("UI Automation would not start: {error}");
                return 2;
            }
        };

    let problems = whole_card(&automation, &host);

    // The same card with parts of its hidden controls left out. Nothing
    // here counts; it is to see what each part does to what is found.
    for (parts, what) in [
        (
            "bare",
            "neither cut to nothing nor with PollBear's procedure in front",
        ),
        (
            "cut",
            "cut to nothing, without PollBear's procedure in front",
        ),
        (
            "fronted",
            "with PollBear's procedure in front, not cut to nothing",
        ),
    ] {
        println!();
        println!("for comparison, the hidden controls {what}:");
        let mut child = start(&host, Some(parts));
        if let Some(card) = find_card(child.id()) {
            let _ = describe(&automation, card);
            let _ = describe_older(card);
        } else {
            println!("  the card was not found");
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    println!();
    if problems.is_empty() {
        println!("a screen reader finds everything and can press it");
        0
    } else {
        for problem in &problems {
            println!("PROBLEM: {problem}");
        }
        1
    }
}

/// The card as it ships: read it, press an answer, read the follow-up,
/// skip it, read the thank-you. Returns what was wrong.
fn whole_card(automation: &IUIAutomation, host: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut child = start(host, None);
    let Some(card) = find_card(child.id()) else {
        let _ = child.kill();
        let _ = child.wait();
        return vec!["the card was not found among the host's windows".to_owned()];
    };

    // The question.
    let things = describe(automation, card).unwrap_or_default();
    let older = describe_older(card);
    expect(
        &mut problems,
        "with the question up",
        &things,
        &[
            "Text: How was that export?",
            "Button: Bad",
            "Button: Fine",
            "Button: Good",
            "Button: Close",
        ],
    );
    expect_older(
        &mut problems,
        "with the question up",
        &older,
        &[
            (ROLE_TEXT, "How was that export?"),
            (ROLE_BUTTON, "Bad"),
            (ROLE_BUTTON, "Fine"),
            (ROLE_BUTTON, "Good"),
            (ROLE_BUTTON, "Close"),
        ],
    );

    // Press an answer through UI Automation. If that cannot be done, go on
    // through the older interface, so that the rest is still looked at.
    let bad = things.iter().find(|thing| thing.name == "Bad");
    let pressed = match bad.and_then(|thing| thing.press.as_ref()) {
        // SAFETY: a COM call on a live pattern.
        Some(press) => match unsafe { press.Invoke() } {
            Ok(()) => true,
            Err(error) => {
                problems.push(format!(
                    "pressing Bad through UI Automation failed: {error}"
                ));
                false
            }
        },
        None => {
            problems.push("UI Automation cannot press the button called Bad".to_owned());
            false
        }
    };
    if !pressed {
        match older.iter().find(|control| control.name == "Bad") {
            // SAFETY: a COM call on a live accessible object.
            Some(control) => {
                if let Err(error) = unsafe { control.accessible.accDoDefaultAction(&itself()) } {
                    problems.push(format!("the older interface could not press Bad: {error}"));
                }
            }
            None => problems.push("the older interface has no control called Bad".to_owned()),
        }
    }
    sleep(Duration::from_secs(2));

    // The follow-up.
    println!("after Bad was pressed:");
    let things = describe(automation, card).unwrap_or_default();
    let older = describe_older(card);
    expect(
        &mut problems,
        "with the follow-up up",
        &things,
        &[
            "Text: What went wrong?",
            "Edit: What went wrong?",
            "Button: Skip",
            "Button: Send",
            "Button: Close",
        ],
    );
    expect_older(
        &mut problems,
        "with the follow-up up",
        &older,
        &[
            (ROLE_TEXT, "What went wrong?"),
            (ROLE_TEXT_BOX, "What went wrong?"),
            (ROLE_BUTTON, "Skip"),
            (ROLE_BUTTON, "Send"),
            (ROLE_BUTTON, "Close"),
        ],
    );

    // Skip it through the older interface. The thank-you is only up for a
    // little over a second.
    match older.iter().find(|control| control.name == "Skip") {
        // SAFETY: a COM call on a live accessible object.
        Some(skip) => match unsafe { skip.accessible.accDoDefaultAction(&itself()) } {
            Ok(()) => {
                sleep(Duration::from_millis(400));
                println!("after Skip was pressed through the older interface:");
                let things = describe(automation, card).unwrap_or_default();
                expect(
                    &mut problems,
                    "after Skip was pressed",
                    &things,
                    &["Text: Thanks"],
                );
            }
            Err(error) => {
                problems.push(format!("the older interface could not press Skip: {error}"));
            }
        },
        None => problems.push("the older interface has no control called Skip".to_owned()),
    }

    let _ = child.kill();
    let _ = child.wait();
    problems
}

/// Start the host and give its card time to come up. `parts` leaves parts
/// of the card's hidden controls out; see `windows_access.rs`.
fn start(host: &str, parts: Option<&str>) -> Child {
    let mut command = Command::new(host);
    if let Some(parts) = parts {
        command.env("POLLBEAR_GHOSTS", parts);
    }
    let child = command.spawn().expect("start the host");
    sleep(Duration::from_secs(6));
    child
}

/// What every call to the older interface is about: the control itself, not
/// a part of it.
fn itself() -> VARIANT {
    VARIANT::from(0i32)
}

fn class_of(window: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: Win32 call writing at most `buffer.len()` UTF-16 units.
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

/// The card: the window of process `process` whose class is the card's.
fn find_card(process: u32) -> Option<HWND> {
    struct Search {
        process: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the pointer `find_card` passed, alive for
        // the whole of EnumWindows.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: Win32 query with a valid out-pointer.
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
        if owner == search.process && class_of(window).starts_with("PollBearCard-") {
            search.found = Some(window);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search {
        process,
        found: None,
    };
    // SAFETY: the callback only uses `search` while EnumWindows runs.
    // Stopping early makes it report failure, which means nothing here.
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut search as isize)) };
    search.found
}

/// Print and return everything UI Automation finds inside the card.
fn describe(automation: &IUIAutomation, card: HWND) -> Result<Vec<Thing>> {
    // SAFETY: COM calls on live objects, with the types they document.
    unsafe {
        let element = automation.ElementFromHandle(card)?;
        println!("UI Automation calls the card: {}", element.CurrentName()?);
        let everything = automation.CreateTrueCondition()?;
        let found = element.FindAll(TreeScope_Descendants, &everything)?;
        let mut things = Vec::new();
        for index in 0..found.Length()? {
            let thing = thing_from(&found.GetElement(index)?)?;
            println!(
                "  {}   [class {}, {}, {}]",
                thing.said(),
                thing.class,
                if thing.press.is_some() {
                    "can be pressed"
                } else {
                    "cannot be pressed"
                },
                if thing.off_screen {
                    "off screen"
                } else {
                    "on screen"
                },
            );
            things.push(thing);
        }
        if things.is_empty() {
            println!("  nothing inside it");
        }
        Ok(things)
    }
}

/// # Safety
/// `element` must be a live UI Automation element.
unsafe fn thing_from(element: &IUIAutomationElement) -> Result<Thing> {
    // SAFETY: COM calls on a live element.
    unsafe {
        let kind = element.CurrentControlType()?;
        let kind = if kind == UIA_ButtonControlTypeId {
            "Button".to_owned()
        } else if kind == UIA_TextControlTypeId {
            "Text".to_owned()
        } else if kind == UIA_EditControlTypeId {
            "Edit".to_owned()
        } else if kind == UIA_PaneControlTypeId {
            "Pane".to_owned()
        } else {
            format!("Kind {}", kind.0)
        };
        Ok(Thing {
            kind,
            name: element.CurrentName()?.to_string(),
            class: element.CurrentClassName()?.to_string(),
            off_screen: element.CurrentIsOffscreen()?.as_bool(),
            // Asking for a pattern that is not there gives nothing back.
            press: element
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .ok(),
        })
    }
}

/// Print and return what the older interface says of each control on the
/// card, front to back.
fn describe_older(card: HWND) -> Vec<Older> {
    let mut controls = Vec::new();
    // SAFETY: Win32 and COM calls on live windows, with a pointer of the
    // interface asked for.
    unsafe {
        let mut next = GetWindow(card, GW_CHILD).ok();
        while let Some(window) = next {
            let class = class_of(window);
            let mut raw: *mut c_void = std::ptr::null_mut();
            let asked = AccessibleObjectFromWindow(
                window,
                OBJID_CLIENT.0 as u32,
                &IAccessible::IID,
                &mut raw,
            );
            match asked {
                Ok(()) if !raw.is_null() => {
                    let accessible = IAccessible::from_raw(raw);
                    let role = accessible
                        .get_accRole(&itself())
                        .ok()
                        .and_then(|role| i32::try_from(&role).ok())
                        .unwrap_or(-1);
                    let name = accessible
                        .get_accName(&itself())
                        .map(|name| name.to_string())
                        .unwrap_or_default();
                    let action = accessible
                        .get_accDefaultAction(&itself())
                        .map(|action| action.to_string())
                        .unwrap_or_default();
                    println!(
                        "  older interface: class {class}, role {role}, name '{name}', action '{action}'"
                    );
                    controls.push(Older {
                        class,
                        role,
                        name,
                        action,
                        accessible,
                    });
                }
                Ok(()) => println!("  older interface: class {class}, nothing given"),
                Err(error) => println!("  older interface: class {class}, {error}"),
            }
            next = GetWindow(window, GW_HWNDNEXT).ok();
        }
    }
    if controls.is_empty() {
        println!("  older interface: no controls on the card");
    }
    controls
}

fn expect(problems: &mut Vec<String>, when: &str, things: &[Thing], wanted: &[&str]) {
    for want in wanted {
        if !things.iter().any(|thing| thing.said() == *want) {
            problems.push(format!("UI Automation, {when}, missing: {want}"));
        }
    }
}

fn expect_older(problems: &mut Vec<String>, when: &str, older: &[Older], wanted: &[(i32, &str)]) {
    for (role, name) in wanted {
        match older
            .iter()
            .find(|control| control.name == *name && control.role == *role)
        {
            Some(control) if *role == ROLE_BUTTON && control.action.is_empty() => {
                problems.push(format!(
                    "the older interface, {when}: '{name}' ({}) has no action",
                    control.class
                ));
            }
            Some(_) => {}
            None => problems.push(format!(
                "the older interface, {when}, missing: role {role} called '{name}'"
            )),
        }
    }
}
