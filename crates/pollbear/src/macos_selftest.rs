//! Self-test hooks for the macOS panel: reading window state, moving the
//! host about, and clicking the card. Only built with the `selftest` feature.

use std::io;
use std::path::Path;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSEvent, NSEventModifierFlags, NSEventType,
    NSWindowStyleMask,
};
use objc2_foundation::{NSDictionary, NSPoint, NSProcessInfo, NSRect, NSSize, NSString};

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
