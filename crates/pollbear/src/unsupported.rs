//! Stand-in for platforms without a panel yet. `attach` always fails, so the
//! other methods are never reached.

use std::io;
use std::path::Path;

use raw_window_handle::RawWindowHandle;

use crate::layout::Hit;
use crate::{Card, Error, Event, Snapshot};

#[derive(Clone)]
pub(crate) struct Panel;

impl Panel {
    pub(crate) fn attach(_raw: RawWindowHandle) -> Result<Self, Error> {
        Err(Error::UnsupportedPlatform)
    }

    pub(crate) fn show(&self, _card: Card, _on_event: Box<dyn FnMut(Event)>) {}

    pub(crate) fn hide(&self) {}

    pub(crate) fn is_visible(&self) -> bool {
        false
    }

    pub(crate) fn after(&self, _ms: u64, _f: Box<dyn FnOnce()>) {}

    pub(crate) fn snapshot(&self) -> Snapshot {
        Snapshot::default()
    }

    pub(crate) fn debug_resize_host(&self, _dw: f64, _dh: f64) {}

    pub(crate) fn debug_move_host(&self, _dx: f64, _dy: f64) {}

    pub(crate) fn debug_set_zoomed(&self, _on: bool) {}

    pub(crate) fn debug_set_minimized(&self, _on: bool) {}

    pub(crate) fn debug_place_host(&self, _width: f64, _height: f64) {}

    pub(crate) fn debug_click(&self, _hit: Hit) -> Option<String> {
        None
    }

    pub(crate) fn debug_render_png(&self, _path: &Path) -> io::Result<()> {
        Err(io::Error::other("unsupported platform"))
    }
}
