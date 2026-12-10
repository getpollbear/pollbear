//! What the Windows card tells a screen reader.
//!
//! The card is drawn, not built from controls, so a screen reader would find
//! nothing in it. For each thing the controller lists, this puts a control of
//! the system's own on the card, exactly where the thing is drawn: a static
//! text for words to be read, a button for something to press. They are
//! ghosts: each is cut down to no visible area at all, so it can draw
//! nothing and the pointer goes straight through it, and the card looks and
//! clicks as it does without them. What they bring is what Windows gives
//! every control of its own: a name, a kind, a place on screen, and an action
//! that a screen reader can carry out.
//!
//! They have to be ordinary controls. One that is marked as drawn by its
//! owner is reported to a screen reader as a nameless kind of pane, because
//! Windows cannot tell what an owner-drawn control is meant to be.
//!
//! The card still does not take the keyboard by itself. If a screen reader
//! puts the keyboard on a ghost, the ghost keeps it: Return and Space press,
//! Tab and the arrow keys move on, and Escape hands the keyboard back to the
//! host.

use std::mem::zeroed;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateRectRgn, DeleteObject, EndPaint, PAINTSTRUCT, SetWindowRgn,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, CHILDID_SELF, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    EVENT_SYSTEM_ALERT, GWLP_USERDATA, GWLP_WNDPROC, HTTRANSPARENT, HWND_BOTTOM, OBJID_CLIENT,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_SETFOCUS, WNDPROC, WS_CHILD, WS_VISIBLE,
};

use super::{Inner, panel_for, wide};
use crate::controller::{CARD_NAME, ItemKind};
use crate::guard::guard;
use crate::layout::Hit;

// From winuser.h, filed in the bindings under a feature that is not worth
// enabling for one number: a static that takes "&" as it is written.
const SS_NOPREFIX: u32 = 0x0080;

/// A control put on the card for a screen reader to find.
pub(super) struct Ghost {
    pub(super) hwnd: HWND,
    /// What pressing it does. `None` for words that are only read.
    pub(super) hit: Option<Hit>,
    /// The control's own window procedure, which ours stands in front of.
    /// Zero if ours was left out (see `ghost_parts`).
    before: isize,
}

/// Whether a ghost is cut down to no visible area, and whether PollBear's
/// procedure goes in front of its own. Both, always, except in a build made
/// for the scripted checks, where `POLLBEAR_GHOSTS` can leave either out.
/// That is for finding out what a screen reader makes of each part: a ghost
/// that is not cut draws itself over the card, and one without the
/// procedure in front can be clicked.
fn ghost_parts() -> (bool, bool) {
    if cfg!(feature = "selftest") {
        match std::env::var("POLLBEAR_GHOSTS").as_deref() {
            Ok("bare") => return (false, false),
            Ok("cut") => return (true, false),
            Ok("fronted") => return (false, true),
            _ => {}
        }
    }
    (true, true)
}

impl Inner {
    /// Put up ghosts for what is on the card now, in place of the ones for
    /// what was on it before, and name the card after what it is asking.
    pub(super) fn rebuild_ghosts(&self) {
        self.remove_ghosts();
        let hwnd = self.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        let items = self
            .controller()
            .map(|controller| controller.items())
            .unwrap_or_default();

        // The card's own name is the first thing a screen reader says of
        // it, and what it says when the card announces itself.
        let name = match items.first() {
            Some(first) if first.kind == ItemKind::Text => format!("{CARD_NAME}: {}", first.label),
            _ => CARD_NAME.to_owned(),
        };
        let scale = self.scale();
        let px = |v: f64| (v * scale).round() as i32;
        let (cut, fronted) = ghost_parts();
        // SAFETY: Win32 calls on the card's window and on controls made
        // here; results are checked where they matter.
        unsafe {
            SetWindowTextW(hwnd, wide(&name).as_ptr());
            for item in &items {
                // Plain text and a plain push button, which is what a
                // screen reader is told they are.
                let (class, style, text, hit) = match item.kind {
                    ItemKind::Text => ("STATIC", SS_NOPREFIX, item.label.clone(), None),
                    // A button reads "&" as the mark of a shortcut key.
                    ItemKind::Button(hit) => {
                        ("BUTTON", 0, item.label.replace('&', "&&"), Some(hit))
                    }
                };
                let ghost = CreateWindowExW(
                    0,
                    wide(class).as_ptr(),
                    wide(&text).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    px(item.rect.x),
                    px(item.rect.y),
                    px(item.rect.w).max(1),
                    px(item.rect.h).max(1),
                    hwnd,
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                if ghost.is_null() {
                    continue;
                }
                // No visible area: nothing of it can be drawn or clicked,
                // whatever the control itself decides to do. It is still
                // there, with its place and size, for a screen reader.
                // Windows owns the region once it has taken it.
                if cut {
                    let nothing = CreateRectRgn(0, 0, 0, 0);
                    if SetWindowRgn(ghost, nothing, 0) == 0 && !nothing.is_null() {
                        DeleteObject(nothing);
                    }
                }
                // Reading order is the order they sit in, front to back, so
                // each new one goes behind the ones before it.
                SetWindowPos(
                    ghost,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                // Our procedure goes in front of the control's own. It
                // finds this panel through the control's user data.
                let before = if fronted {
                    SetWindowLongPtrW(ghost, GWLP_USERDATA, std::ptr::from_ref(self) as isize);
                    SetWindowLongPtrW(ghost, GWLP_WNDPROC, ghost_proc as *const () as isize)
                } else {
                    0
                };
                self.ghosts.borrow_mut().push(Ghost {
                    hwnd: ghost,
                    hit,
                    before,
                });
            }

            // The text box is read straight after the question it answers.
            // That is also how Windows finds a name for it: the text before.
            let edit = self.edit.get();
            let question = self.ghosts.borrow().first().map(|ghost| ghost.hwnd);
            if !edit.is_null()
                && let Some(question) = question
            {
                SetWindowPos(
                    edit,
                    question,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    /// What pressing `control` does, if it is one of the card's ghosts and
    /// a button.
    pub(super) fn ghost_hit(&self, control: HWND) -> Option<Hit> {
        self.ghosts
            .borrow()
            .iter()
            .find(|ghost| ghost.hwnd == control)
            .and_then(|ghost| ghost.hit)
    }

    /// Take the ghosts away. If one of them had the keyboard, Windows hands
    /// it to the card, which passes it to the text box or back to the host.
    pub(super) fn remove_ghosts(&self) {
        let ghosts = std::mem::take(&mut *self.ghosts.borrow_mut());
        for ghost in ghosts {
            // SAFETY: Win32 calls on a control this panel made.
            unsafe {
                // The control's own procedure goes back first, so that
                // nothing it is sent from here on comes near this panel.
                if ghost.before != 0 {
                    SetWindowLongPtrW(ghost.hwnd, GWLP_WNDPROC, ghost.before);
                    SetWindowLongPtrW(ghost.hwnd, GWLP_USERDATA, 0);
                }
                DestroyWindow(ghost.hwnd);
            }
        }
    }

    /// Tell a screen reader that the card has something to say, without
    /// taking the keyboard: the card's name, which is what it is asking.
    pub(super) fn alert(&self) {
        let hwnd = self.hwnd.get();
        if !hwnd.is_null() {
            // SAFETY: Win32 call on our own window.
            unsafe { NotifyWinEvent(EVENT_SYSTEM_ALERT, hwnd, OBJID_CLIENT, CHILDID_SELF as i32) };
        }
    }

    /// Move the keyboard from `from` to the next thing on the card that can
    /// have it, or to the one before: the text box, then each button.
    pub(super) fn focus_step(&self, from: HWND, forward: bool) {
        let mut stops: Vec<HWND> = Vec::new();
        let edit = self.edit.get();
        if !edit.is_null() {
            stops.push(edit);
        }
        stops.extend(
            self.ghosts
                .borrow()
                .iter()
                .filter(|ghost| ghost.hit.is_some())
                .map(|ghost| ghost.hwnd),
        );
        let Some(at) = stops.iter().position(|stop| *stop == from) else {
            return;
        };
        let next = if forward {
            (at + 1) % stops.len()
        } else {
            (at + stops.len() - 1) % stops.len()
        };
        // SAFETY: Win32 call on a control of this panel's.
        unsafe { SetFocus(stops[next]) };
    }
}

/// A ghost's window procedure, standing in front of the control's own.
unsafe extern "system" fn ghost_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: called by Windows on the control's own thread. While this
    // procedure is installed, the control's user data is its panel.
    let Some(inner) = (unsafe { panel_for(hwnd) }) else {
        // SAFETY: the default procedure, for a control we no longer know.
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };
    let known = inner
        .ghosts
        .borrow()
        .iter()
        .find(|ghost| ghost.hwnd == hwnd)
        .map(|ghost| (ghost.hit, ghost.before));
    let Some((hit, before)) = known else {
        // SAFETY: as above.
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };
    // SAFETY: the value SetWindowLongPtrW gave back for GWLP_WNDPROC is a
    // window procedure or nothing, which is what WNDPROC holds.
    let before = unsafe { std::mem::transmute::<isize, WNDPROC>(before) };
    let press = |hit: Hit| {
        // On a later turn of the message loop: the press changes the card,
        // which takes this very control away.
        inner.soon(move |controller| {
            controller.press(hit);
        });
    };

    // A panic must never unwind into the host's message loop.
    let handled = guard(None, || match (message, hit) {
        // A ghost has no visible area, so neither the pointer nor a request
        // to paint should ever reach it. If one does, the pointer belongs
        // to the card under it, and nothing is drawn.
        (WM_NCHITTEST, _) => Some(HTTRANSPARENT as LRESULT),
        (WM_PAINT, _) => {
            // SAFETY: the standard BeginPaint/EndPaint pairing.
            unsafe {
                let mut paint: PAINTSTRUCT = zeroed();
                BeginPaint(hwnd, &mut paint);
                EndPaint(hwnd, &paint);
            }
            Some(0)
        }
        (WM_ERASEBKGND, _) => Some(1),
        // A screen reader carrying out a button's action ends up here.
        (BM_CLICK, Some(hit)) => {
            press(hit);
            Some(0)
        }
        // No real click reaches a ghost, but a made-up one can be sent
        // straight to it. It counts when the button comes up.
        (WM_LBUTTONDOWN, Some(_)) => Some(0),
        (WM_LBUTTONUP, Some(hit)) => {
            press(hit);
            Some(0)
        }
        (WM_KEYDOWN, Some(hit)) => {
            let key = wparam as u16;
            if key == VK_RETURN || key == VK_SPACE {
                press(hit);
            } else if key == VK_ESCAPE {
                inner.return_keyboard();
            } else if key == VK_TAB {
                // SAFETY: Win32 query. A negative state means held down.
                let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
                inner.focus_step(hwnd, !shift);
            } else if key == VK_RIGHT || key == VK_DOWN {
                inner.focus_step(hwnd, true);
            } else if key == VK_LEFT || key == VK_UP {
                inner.focus_step(hwnd, false);
            } else {
                return None;
            }
            Some(0)
        }
        // The control would act on these keys a second time, and draw
        // itself pressed while it did.
        (WM_KEYUP | WM_CHAR, Some(_)) => Some(0),
        (WM_SETFOCUS, _) => {
            inner.note_focus_before(wparam as HWND);
            if let Some(controller) = inner.controller() {
                controller.focus_changed(hit);
            }
            None
        }
        (WM_KILLFOCUS, _) => {
            if let Some(controller) = inner.controller() {
                controller.focus_changed(None);
            }
            None
        }
        (WM_NCDESTROY, _) => {
            // Windows is destroying the card, and this control with it.
            // SAFETY: the control's own procedure, saved when ours went in.
            let result = unsafe { CallWindowProcW(before, hwnd, message, wparam, lparam) };
            inner.ghosts.borrow_mut().retain(|ghost| ghost.hwnd != hwnd);
            Some(result)
        }
        _ => None,
    });
    match handled {
        Some(result) => result,
        // SAFETY: the control's own procedure, saved when ours went in.
        None => unsafe { CallWindowProcW(before, hwnd, message, wparam, lparam) },
    }
}
