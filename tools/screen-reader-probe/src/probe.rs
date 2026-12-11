use std::ffi::c_void;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    AccessibleObjectFromWindow, CUIAutomation, IAccessible, IUIAutomation, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationValuePattern, TreeScope_Descendants,
    UIA_ButtonControlTypeId, UIA_EditControlTypeId, UIA_InvokePatternId, UIA_PaneControlTypeId,
    UIA_TextControlTypeId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GUITHREADINFO, GW_CHILD, GW_HWNDNEXT, GetClassNameW, GetForegroundWindow,
    GetGUIThreadInfo, GetWindow, GetWindowThreadProcessId, OBJID_CLIENT,
};
use windows::core::{BOOL, Interface, Result};

/// What the older interface calls the kinds of thing on the card.
const ROLE_TEXT: i32 = 41;
const ROLE_TEXT_BOX: i32 = 42;
const ROLE_BUTTON: i32 = 43;

/// The older interface's words for "take the keyboard" and "has the
/// keyboard".
const TAKE_KEYBOARD: i32 = 0x1;
const HAS_KEYBOARD: i32 = 0x4;

/// What is typed into the follow-up's text box.
const WORDS: &str = "by ear";

/// One thing UI Automation finds on the card.
struct Thing {
    /// "Button", "Text", "Edit", "Pane", or the number of another kind.
    kind: String,
    name: String,
    class: String,
    off_screen: bool,
    /// The way to press it, if it can be pressed.
    press: Option<IUIAutomationInvokePattern>,
    element: IUIAutomationElement,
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

    let mut problems = whole_card(&automation, &host);
    for way in [Way::Automation, Way::Older] {
        println!();
        problems.extend(typed_follow_up(&automation, &host, way));
    }

    println!();
    if problems.is_empty() {
        println!("a screen reader finds everything, can press it, and can type the follow-up");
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
    let mut child = start(host);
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

/// The two interfaces a screen reader may ask through.
#[derive(Clone, Copy)]
enum Way {
    /// UI Automation, which Narrator uses.
    Automation,
    /// The older one, which NVDA and JAWS use for controls like these.
    Older,
}

impl Way {
    fn name(self) -> &'static str {
        match self {
            Way::Automation => "UI Automation",
            Way::Older => "the older interface",
        }
    }
}

/// The card's text box, as one interface or the other gives it.
enum TextBox<'a> {
    Automation(&'a IUIAutomation, &'a IUIAutomationElement),
    Older(&'a IAccessible),
}

impl TextBox<'_> {
    /// Ask for the keyboard to be in the box, which is what a screen reader
    /// does when typing is to go there. Whether the request was taken.
    fn ask_for_keyboard(&self) -> bool {
        // SAFETY: COM calls on live objects.
        unsafe {
            match self {
                TextBox::Automation(_, element) => element.SetFocus().is_ok(),
                TextBox::Older(accessible) => {
                    accessible.accSelect(TAKE_KEYBOARD, &itself()).is_ok()
                }
            }
        }
    }

    /// Whether the box says it has the keyboard.
    fn says_it_has_keyboard(&self) -> bool {
        // SAFETY: COM calls on live objects.
        unsafe {
            match self {
                TextBox::Automation(automation, element) => {
                    element
                        .CurrentHasKeyboardFocus()
                        .is_ok_and(|has| has.as_bool())
                        && automation
                            .GetFocusedElement()
                            .and_then(|focused| automation.CompareElements(&focused, *element))
                            .is_ok_and(|same| same.as_bool())
                }
                TextBox::Older(accessible) => accessible
                    .get_accState(&itself())
                    .ok()
                    .and_then(|state| i32::try_from(&state).ok())
                    .is_some_and(|state| state & HAS_KEYBOARD != 0),
            }
        }
    }

    /// What the box holds.
    fn holds(&self) -> String {
        // SAFETY: COM calls on live objects.
        unsafe {
            match self {
                TextBox::Automation(_, element) => element
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|value| value.CurrentValue())
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                TextBox::Older(accessible) => accessible
                    .get_accValue(&itself())
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            }
        }
    }
}

/// What the host has printed so far, line by line.
type Heard = Arc<Mutex<Vec<String>>>;

/// Where the keyboard is, as Windows itself tells it.
struct Keyboard {
    /// The window in front.
    foreground: HWND,
    /// The window key presses go to.
    focus: HWND,
    /// The process the window in front belongs to.
    process: u32,
}

impl Keyboard {
    fn now() -> Self {
        // SAFETY: Win32 queries with valid out-pointers.
        unsafe {
            let foreground = GetForegroundWindow();
            let mut process = 0u32;
            GetWindowThreadProcessId(foreground, Some(&mut process));
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            // Thread 0 means whichever thread has the keyboard.
            let focus = match GetGUIThreadInfo(0, &mut info) {
                Ok(()) => info.hwndFocus,
                Err(_) => HWND::default(),
            };
            Keyboard {
                foreground,
                focus,
                process,
            }
        }
    }

    fn said(&self, host: u32) -> String {
        format!(
            "the window in front is {} of {}, and key presses go to {}",
            named(self.foreground),
            if self.process == host {
                "the host"
            } else {
                "another program"
            },
            named(self.focus),
        )
    }
}

/// A window by the name of its class, for printing.
fn named(window: HWND) -> String {
    if window.is_invalid() {
        "no window".to_owned()
    } else {
        format!("a '{}'", class_of(window))
    }
}

/// The follow-up as someone using a screen reader answers it, through one
/// interface: ask for the keyboard to be in the text box, type, and send.
/// Returns what was wrong.
fn typed_follow_up(automation: &IUIAutomation, host: &str, way: Way) -> Vec<String> {
    println!("typing the follow-up through {}:", way.name());
    let (mut child, heard) = start_listening(host);
    let mut problems = Vec::new();
    type_into_card(automation, child.id(), &heard, way, &mut problems);
    let _ = child.kill();
    let _ = child.wait();
    problems
        .into_iter()
        .map(|problem| format!("typing through {}: {problem}", way.name()))
        .collect()
}

fn type_into_card(
    automation: &IUIAutomation,
    process: u32,
    heard: &Heard,
    way: Way,
    problems: &mut Vec<String>,
) {
    let Some(card) = find_card(process) else {
        problems.push("the card was not found among the host's windows".to_owned());
        return;
    };
    let things = describe(automation, card).unwrap_or_default();
    let older = describe_older(card);
    if !press(way, &things, &older, "Bad") {
        problems.push("Bad could not be pressed, so the follow-up never came up".to_owned());
        return;
    }
    sleep(Duration::from_secs(2));

    println!("after Bad was pressed:");
    let things = describe(automation, card).unwrap_or_default();
    let older = describe_older(card);
    let text_box = match way {
        Way::Automation => things
            .iter()
            .find(|thing| thing.kind == "Edit")
            .map(|thing| TextBox::Automation(automation, &thing.element)),
        Way::Older => older
            .iter()
            .find(|control| control.role == ROLE_TEXT_BOX)
            .map(|control| TextBox::Older(&control.accessible)),
    };
    let (Some(text_box), Some(window)) = (text_box, text_box_window(card)) else {
        problems.push("the follow-up has no text box".to_owned());
        return;
    };

    // The keyboard has to be the host's to begin with, or there is nothing
    // to move.
    let before = Keyboard::now();
    println!("  before asking, {}", before.said(process));
    if before.process != process {
        problems.push(
            "the host did not have the keyboard to begin with, so moving it could not be tried"
                .to_owned(),
        );
        return;
    }

    let asked = text_box.ask_for_keyboard();
    sleep(Duration::from_millis(700));
    let says = text_box.says_it_has_keyboard();
    let after = Keyboard::now();
    // What Windows says counts: the box is where key presses go.
    let there = after.focus == window;
    println!(
        "  after asking for the keyboard to be in the text box: request taken: {asked}; \
         the box says it has the keyboard: {says}; {}",
        after.said(process)
    );
    if !(asked && says && there) {
        problems.push(format!(
            "asking for the keyboard to be in the text box did not put it there \
             (request taken: {asked}; the box says it has it: {says}; \
             Windows says key presses go to the box: {there})"
        ));
    }
    if !there {
        // Typing now would land in some other window.
        return;
    }

    // Real key presses, which Windows gives to whatever has the keyboard.
    if !type_keys(WORDS) {
        problems.push("Windows refused the key presses".to_owned());
        return;
    }
    sleep(Duration::from_millis(600));
    let holds = text_box.holds();
    println!("  after typing '{WORDS}', the box holds '{holds}'");
    if holds != WORDS {
        problems.push(format!(
            "'{WORDS}' was typed with the keyboard in the text box, which then held '{holds}'"
        ));
    }

    // Send it. The host has to be told, and to get the keyboard back.
    if !press(way, &things, &older, "Send") {
        problems.push("Send could not be pressed".to_owned());
        return;
    }
    sleep(Duration::from_millis(400));
    println!("after Send was pressed:");
    let thanks = describe(automation, card).unwrap_or_default();
    expect(
        problems,
        "after Send was pressed",
        &thanks,
        &["Text: Thanks"],
    );

    let told = || {
        heard.lock().is_ok_and(|lines| {
            lines
                .iter()
                .any(|line| line.contains("\"q2\"") && line.contains(WORDS))
        })
    };
    let patience = Instant::now();
    while !told() && patience.elapsed() < Duration::from_secs(2) {
        sleep(Duration::from_millis(100));
    }
    if !told() {
        problems.push(format!("the host was not told that '{WORDS}' was sent"));
    }
    let end = Keyboard::now();
    println!("  after Send, {}", end.said(process));
    if end.foreground != before.foreground || end.focus == window {
        problems.push("after Send the keyboard did not go back to the host's window".to_owned());
    }
}

/// Press the button called `name` through one interface. False if it is
/// not there or would not be pressed.
fn press(way: Way, things: &[Thing], older: &[Older], name: &str) -> bool {
    match way {
        Way::Automation => things
            .iter()
            .find(|thing| thing.name == name)
            .and_then(|thing| thing.press.as_ref())
            // SAFETY: a COM call on a live pattern.
            .is_some_and(|press| unsafe { press.Invoke() }.is_ok()),
        Way::Older => older
            .iter()
            .find(|control| control.name == name && control.role == ROLE_BUTTON)
            // SAFETY: a COM call on a live accessible object.
            .is_some_and(|control| unsafe {
                control.accessible.accDoDefaultAction(&itself()).is_ok()
            }),
    }
}

/// The window of the card's text box, to ask Windows itself about.
fn text_box_window(card: HWND) -> Option<HWND> {
    // SAFETY: Win32 queries on live windows.
    unsafe {
        let mut next = GetWindow(card, GW_CHILD).ok();
        while let Some(window) = next {
            if class_of(window).eq_ignore_ascii_case("edit") {
                return Some(window);
            }
            next = GetWindow(window, GW_HWNDNEXT).ok();
        }
    }
    None
}

/// Type `text` with real key presses, which Windows gives to whichever
/// window has the keyboard. False if Windows refused them.
fn type_keys(text: &str) -> bool {
    let key = |unit: u16, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    for unit in text.encode_utf16() {
        let presses = [
            key(unit, KEYEVENTF_UNICODE),
            key(unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        ];
        // SAFETY: a Win32 call with plain data.
        let sent = unsafe { SendInput(&presses, size_of::<INPUT>() as i32) };
        if sent != presses.len() as u32 {
            return false;
        }
        sleep(Duration::from_millis(20));
    }
    true
}

/// Start the host with what it prints read here, and give its card time to
/// come up. Each line is printed again and kept.
fn start_listening(host: &str) -> (Child, Heard) {
    let mut child = Command::new(host)
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the host");
    let heard = Heard::default();
    if let Some(output) = child.stdout.take() {
        let heard = heard.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(|line| line.ok()) {
                println!("{line}");
                if let Ok(mut lines) = heard.lock() {
                    lines.push(line);
                }
            }
        });
    }
    sleep(Duration::from_secs(6));
    (child, heard)
}

/// Start the host and give its card time to come up.
fn start(host: &str) -> Child {
    let child = Command::new(host).spawn().expect("start the host");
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
            element: element.clone(),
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
