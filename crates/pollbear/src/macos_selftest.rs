//! Self-test hooks for the macOS panel: reading window state, moving the
//! host about, and clicking the card. Only built with the `selftest` feature.

use std::io;
use std::path::Path;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSEvent, NSEventModifierFlags, NSEventType,
    NSWindowStyleMask,
};
use objc2_foundation::{NSArray, NSDictionary, NSPoint, NSProcessInfo, NSRect, NSSize, NSString};

use super::Panel;
use crate::{Snapshot, layout};

impl Panel {
    pub(crate) fn snapshot(&self) -> Snapshot {
        let inner = &self.0;
        let app = NSApplication::sharedApplication(inner.mtm);
        let host = inner.host.load();
        let panel_frame = inner.panel.frame();
        let host_frame = host.as_ref().map(|h| h.frame());

        let pinned = host_frame.is_some_and(|hf| {
            let want_right = hf.origin.x + hf.size.width - layout::MARGIN;
            let want_bottom = hf.origin.y + layout::MARGIN;
            let right = panel_frame.origin.x + panel_frame.size.width;
            (right - want_right).abs() <= 1.0 && (panel_frame.origin.y - want_bottom).abs() <= 1.0
        });
        let attached = match (&host, inner.panel.parentWindow()) {
            (Some(host), Some(parent)) => Retained::as_ptr(host) == Retained::as_ptr(&parent),
            _ => false,
        };

        Snapshot {
            host: host_frame.map(rect4).unwrap_or_default(),
            panel: rect4(panel_frame),
            panel_visible: inner.panel.isVisible(),
            pinned,
            attached,
            host_has_focus: host.as_ref().is_some_and(|h| h.isKeyWindow()),
            panel_has_focus: inner.panel.isKeyWindow(),
            app_active: app.isActive(),
        }
    }

    /// Put the host fully on screen, clear of the menu bar and Dock, at about
    /// the given size.
    pub(crate) fn debug_place_host(&self, width: f64, height: f64) {
        let Some(host) = self.0.host.load() else {
            return;
        };
        let Some(screen) = host.screen() else {
            return;
        };
        let visible = screen.visibleFrame();
        let width = width.min(visible.size.width - 80.0);
        let height = height.min(visible.size.height - 80.0);
        let origin = NSPoint::new(
            visible.origin.x + 40.0,
            visible.origin.y + visible.size.height - 40.0 - height,
        );
        host.setFrame_display(NSRect::new(origin, NSSize::new(width, height)), true);
    }

    pub(crate) fn debug_resize_host(&self, dw: f64, dh: f64) {
        if let Some(host) = self.0.host.load() {
            let f = host.frame();
            let size = NSSize::new(f.size.width + dw, f.size.height + dh);
            host.setFrame_display(NSRect::new(f.origin, size), true);
        }
    }

    pub(crate) fn debug_move_host(&self, dx: f64, dy: f64) {
        if let Some(host) = self.0.host.load() {
            let f = host.frame();
            host.setFrameOrigin(NSPoint::new(f.origin.x + dx, f.origin.y + dy));
        }
    }

    /// Enter or leave native fullscreen.
    pub(crate) fn debug_set_zoomed(&self, on: bool) {
        if let Some(host) = self.0.host.load() {
            let is_fullscreen = host.styleMask().contains(NSWindowStyleMask::FullScreen);
            if is_fullscreen != on {
                host.toggleFullScreen(None);
            }
        }
    }

    pub(crate) fn debug_set_minimized(&self, on: bool) {
        if let Some(host) = self.0.host.load() {
            if on {
                host.miniaturize(None);
            } else {
                host.deminiaturize(None);
            }
        }
    }

    /// Post a real mouse-down/mouse-up pair to the application's event queue,
    /// aimed at a point on the card (layout units, top-left origin). It
    /// travels the same `sendEvent:` path as a click from the window server.
    /// Returns a note on how the click was delivered.
    pub(crate) fn debug_click_at(&self, x: f64, y: f64) -> Option<String> {
        let inner = &self.0;
        let in_window = inner.view.convertPoint_toView(NSPoint::new(x, y), None);
        let app = NSApplication::sharedApplication(inner.mtm);
        let now = NSProcessInfo::processInfo().systemUptime();
        for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                in_window,
                NSEventModifierFlags::empty(),
                now,
                inner.panel.windowNumber(),
                None,
                0,
                1,
                1.0,
            );
            if let Some(event) = event {
                app.postEvent_atStart(&event, false);
            }
        }
        Some("posted to the application's event queue".to_owned())
    }

    /// Type `text` as key presses posted to the application's event queue,
    /// aimed at whichever window has the keyboard at that moment. If that
    /// is not the card, the card does not get them, which is what a check
    /// wants to find out. A carriage return is the Return key.
    pub(crate) fn debug_type(&self, text: &str) {
        let inner = &self.0;
        let app = NSApplication::sharedApplication(inner.mtm);
        let Some(key_window) = app.keyWindow() else {
            return;
        };
        let now = NSProcessInfo::processInfo().systemUptime();
        for character in text.chars() {
            let characters = NSString::from_str(&character.to_string());
            // Only Return needs its real key code; text goes by its characters.
            let key_code = if character == '\r' { 36 } else { 0 };
            for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
                let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                    kind,
                    NSPoint::new(0.0, 0.0),
                    NSEventModifierFlags::empty(),
                    now,
                    key_window.windowNumber(),
                    None,
                    &characters,
                    &characters,
                    false,
                    key_code,
                );
                if let Some(event) = event {
                    app.postEvent_atStart(&event, false);
                }
            }
        }
    }

    /// Whether the card's rounded edge and shadow are up around it, with
    /// what was found. Here the card's view draws the rounded edge itself
    /// and AppKit shadows the panel, so the question is whether it is
    /// asked to.
    pub(crate) fn debug_edge_and_shadow(&self) -> (bool, String) {
        let panel = &self.0.panel;
        let (shadowed, see_through) = (panel.hasShadow(), !panel.isOpaque());
        (
            shadowed && see_through,
            format!("has_shadow={shadowed} see_through_corners={see_through}"),
        )
    }

    /// What a screen reader is told is on the card, in order: what kind of
    /// thing each is ("text", "button" or "edit") and what is said for it.
    /// Read through the calls that VoiceOver's questions end up in.
    pub(crate) fn debug_spoken(&self) -> Vec<(String, String)> {
        self.spoken_things()
            .into_iter()
            .map(|(kind, words, _)| (kind, words))
            .collect()
    }

    /// Press the thing a screen reader calls `words`, the way VoiceOver
    /// does. False if nothing is called that or it cannot be pressed, or if
    /// it is not what the card says is at its own place on screen.
    pub(crate) fn debug_press_spoken(&self, words: &str) -> bool {
        let Some((_, _, thing)) = self
            .spoken_things()
            .into_iter()
            .find(|(kind, said, _)| kind == "button" && said == words)
        else {
            return false;
        };
        let view: &AnyObject = &self.0.view;
        // SAFETY: messages from the accessibility protocol, sent to objects
        // that answer it, with the types it declares.
        unsafe {
            // Find it again by where it is, as a screen reader following
            // the pointer would, and press what was found there.
            let frame: NSRect = msg_send![&*thing, accessibilityFrame];
            let middle = NSPoint::new(
                frame.origin.x + frame.size.width / 2.0,
                frame.origin.y + frame.size.height / 2.0,
            );
            let there: Option<Retained<AnyObject>> = msg_send![view, accessibilityHitTest: middle];
            match there {
                Some(there) if Retained::as_ptr(&there) == Retained::as_ptr(&thing) => {
                    msg_send![&*there, accessibilityPerformPress]
                }
                _ => false,
            }
        }
    }

    /// Whether a press is offered for every button on the card and for
    /// none of the words that are only read, with what was found. Each is
    /// asked the question AppKit asks it before telling a screen reader
    /// what can be done with it.
    pub(crate) fn debug_press_offered(&self) -> Option<(bool, String)> {
        let mut right = true;
        let mut found = Vec::new();
        for (kind, words, thing) in self.spoken_things() {
            // The text box is AppKit's own and answers for itself.
            let should = match kind.as_str() {
                "text" => false,
                "button" => true,
                _ => continue,
            };
            // SAFETY: a message from the accessibility protocol, sent to an
            // object that answers it, with the types it declares.
            let offered: bool = unsafe {
                msg_send![&*thing, isAccessibilitySelectorAllowed: sel!(accessibilityPerformPress)]
            };
            right &= offered == should;
            found.push(format!("{kind} {words:?} press={offered}"));
        }
        Some((right && !found.is_empty(), found.join(", ")))
    }

    /// Ask for the keyboard to go into the card's text box, the way a
    /// screen reader does. The call is the one such a request arrives as:
    /// AppKit passes it to the text field. False if there is no text box
    /// to ask.
    pub(crate) fn debug_focus_text_box(&self) -> bool {
        // Not held while the field is asked: what it does next may come
        // back to this panel.
        let field = self.0.text_field.borrow().clone();
        let Some(field) = field else {
            return false;
        };
        // SAFETY: a message from the accessibility protocol, sent to an
        // object that answers it, with the type it declares.
        let _: () = unsafe { msg_send![&*field, setAccessibilityFocused: true] };
        true
    }

    /// Each thing a screen reader finds in the card: its kind, what is said
    /// for it, and the thing itself.
    fn spoken_things(&self) -> Vec<(String, String, Retained<AnyObject>)> {
        let view: &AnyObject = &self.0.view;
        // SAFETY: messages from the accessibility protocol, sent to objects
        // that answer it, with the return types it declares.
        unsafe {
            let children: Option<Retained<NSArray<AnyObject>>> =
                msg_send![view, accessibilityChildren];
            let Some(children) = children else {
                return Vec::new();
            };
            children
                .iter()
                .map(|thing| {
                    let role: Option<Retained<NSString>> = msg_send![&*thing, accessibilityRole];
                    let kind = match role.map(|role| role.to_string()).as_deref() {
                        Some("AXStaticText") => "text".to_owned(),
                        Some("AXButton") => "button".to_owned(),
                        Some("AXTextField") => "edit".to_owned(),
                        other => other.unwrap_or("nothing").to_owned(),
                    };
                    // Words to be read are a text's value. Anything else is
                    // said by its label.
                    let words: Option<Retained<AnyObject>> = if kind == "text" {
                        msg_send![&*thing, accessibilityValue]
                    } else {
                        msg_send![&*thing, accessibilityLabel]
                    };
                    let words = words
                        .and_then(|words| words.downcast::<NSString>().ok())
                        .map(|words| words.to_string())
                        .unwrap_or_default();
                    (kind, words, thing)
                })
                .collect()
        }
    }

    /// Render the card's own pixels to a PNG. Needs no screen-recording
    /// permission because the view draws into an offscreen bitmap.
    pub(crate) fn debug_render_png(&self, path: &Path) -> io::Result<()> {
        let view = &self.0.view;
        let bounds = view.bounds();
        let rep = view
            .bitmapImageRepForCachingDisplayInRect(bounds)
            .ok_or_else(|| io::Error::other("no bitmap for the card view"))?;
        view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
        let properties = NSDictionary::<NSString, AnyObject>::new();
        // SAFETY: PNG takes no required properties; an empty dictionary is valid.
        let data = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
        }
        .ok_or_else(|| io::Error::other("could not encode the card as PNG"))?;
        std::fs::write(path, data.to_vec())
    }
}

fn rect4(r: NSRect) -> [f64; 4] {
    [r.origin.x, r.origin.y, r.size.width, r.size.height]
}
