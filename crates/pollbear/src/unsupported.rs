//! Stand-in for platforms without a panel yet. `attach` always fails, so the
//! other methods are never reached.

#[cfg(feature = "selftest")]
use std::io;
#[cfg(feature = "selftest")]
use std::path::Path;
use std::rc::Weak;

use raw_window_handle::RawWindowHandle;

use crate::Error;
#[cfg(feature = "selftest")]
use crate::Snapshot;
use crate::controller::{Controller, Surface};
use crate::paint::FontRole;

pub(crate) struct Panel;

impl Panel {
    pub(crate) fn attach(_raw: RawWindowHandle) -> Result<Self, Error> {
        Err(Error::UnsupportedPlatform)
    }

    pub(crate) fn connect(&self, _controller: Weak<Controller>) {}

    pub(crate) fn ui_thread(&self) -> UiThread {
        UiThread
    }
}

#[cfg(feature = "selftest")]
impl Panel {
    pub(crate) fn snapshot(&self) -> Snapshot {
        Snapshot::default()
    }

    pub(crate) fn debug_place_host(&self, _width: f64, _height: f64) {}

    pub(crate) fn debug_resize_host(&self, _dw: f64, _dh: f64) {}

    pub(crate) fn debug_move_host(&self, _dx: f64, _dy: f64) {}

    pub(crate) fn debug_set_zoomed(&self, _on: bool) {}

    pub(crate) fn debug_set_minimized(&self, _on: bool) {}

    pub(crate) fn debug_click_at(&self, _x: f64, _y: f64) -> Option<String> {
        None
    }

    pub(crate) fn debug_type(&self, _text: &str) {}

    pub(crate) fn debug_edge_and_shadow(&self) -> (bool, String) {
        (false, "unsupported platform".to_owned())
    }

    pub(crate) fn debug_spoken(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    pub(crate) fn debug_press_spoken(&self, _words: &str) -> bool {
        false
    }

    pub(crate) fn debug_press_offered(&self) -> Option<(bool, String)> {
        None
    }

    pub(crate) fn debug_focus_text_box(&self) -> bool {
        false
    }

    pub(crate) fn debug_render_png(&self, _path: &Path) -> io::Result<()> {
        Err(io::Error::other("unsupported platform"))
    }
}

impl Surface for Panel {
    fn text_height(&self, _text: &str, _font: FontRole, _max_width: f64) -> f64 {
        0.0
    }

    fn text_width(&self, _text: &str, _font: FontRole) -> f64 {
        0.0
    }

    fn present(&self, _width: f64, _height: f64) {}

    fn dismiss(&self) {}

    fn redraw(&self) {}

    fn after(&self, _ms: u64, _f: Box<dyn FnOnce()>) {}
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UiThread;

impl UiThread {
    pub(crate) fn run(&self, f: Box<dyn FnOnce() + Send>) {
        f();
    }
}
