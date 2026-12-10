//! Self-test hooks for the Windows panel: reading window state, moving the
//! host about, and clicking the card. Only built with the `selftest` feature.

use std::io;
use std::mem::zeroed;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT,
    SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GW_OWNER, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetCursorPos, SetWindowPos, ShowWindow,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WindowFromPoint,
};

use super::Panel;
use crate::{Snapshot, layout};

impl Panel {
    pub(crate) fn snapshot(&self) -> Snapshot {
        let inner = &self.0;
        let hwnd = inner.hwnd.get();
        // SAFETY: Win32 queries; a dead handle just makes them fail.
        unsafe {
            let host = inner.owner_corner_rect();
            let mut panel: RECT = zeroed();
            GetWindowRect(hwnd, &mut panel);
            let margin = (layout::MARGIN * inner.scale()).round() as i32;
            let pinned = (panel.right - (host.right - margin)).abs() <= 1
                && (panel.bottom - (host.bottom - margin)).abs() <= 1;

            let foreground = GetForegroundWindow();
            let mut foreground_pid = 0u32;
            if !foreground.is_null() {
                GetWindowThreadProcessId(foreground, &mut foreground_pid);
            }

            Snapshot {
                host: rect4(host),
                panel: rect4(panel),
                panel_visible: !hwnd.is_null() && IsWindowVisible(hwnd) != 0,
                pinned,
                attached: !hwnd.is_null() && GetWindow(hwnd, GW_OWNER) == inner.owner,
                host_has_focus: foreground == inner.owner,
                panel_has_focus: !hwnd.is_null() && (foreground == hwnd || GetFocus() == hwnd),
                app_active: foreground_pid == GetCurrentProcessId(),
            }
        }
    }

    /// Put the host fully inside its monitor's work area (clear of the
    /// taskbar) at about the given size.
    pub(crate) fn debug_place_host(&self, width: f64, height: f64) {
        let inner = &self.0;
        let scale = inner.scale();
        // SAFETY: Win32 calls with a fully initialised MONITORINFO.
        unsafe {
            let monitor = MonitorFromWindow(inner.owner, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return;
            }
            let work = info.rcWork;
            let pad = (40.0 * scale).round() as i32;
            let width = ((width * scale).round() as i32).min(work.right - work.left - 2 * pad);
            let height = ((height * scale).round() as i32).min(work.bottom - work.top - 2 * pad);
            SetWindowPos(
                inner.owner,
                null_mut(),
                work.left + pad,
                work.top + pad,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub(crate) fn debug_resize_host(&self, dw: f64, dh: f64) {
        let inner = &self.0;
        let scale = inner.scale();
        // SAFETY: Win32 calls on the owner window.
        unsafe {
            let mut rect: RECT = zeroed();
            GetWindowRect(inner.owner, &mut rect);
            SetWindowPos(
                inner.owner,
                null_mut(),
                0,
                0,
                rect.right - rect.left + (dw * scale).round() as i32,
                rect.bottom - rect.top + (dh * scale).round() as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub(crate) fn debug_move_host(&self, dx: f64, dy: f64) {
        let inner = &self.0;
        let scale = inner.scale();
        // SAFETY: Win32 calls on the owner window.
        unsafe {
            let mut rect: RECT = zeroed();
            GetWindowRect(inner.owner, &mut rect);
            SetWindowPos(
                inner.owner,
                null_mut(),
                rect.left + (dx * scale).round() as i32,
                rect.top + (dy * scale).round() as i32,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// Maximise or restore the host. Windows has no native fullscreen.
    pub(crate) fn debug_set_zoomed(&self, on: bool) {
        // SAFETY: Win32 call on the owner window.
        unsafe { ShowWindow(self.0.owner, if on { SW_MAXIMIZE } else { SW_RESTORE }) };
    }

    pub(crate) fn debug_set_minimized(&self, on: bool) {
        // SAFETY: Win32 call on the owner window.
        unsafe { ShowWindow(self.0.owner, if on { SW_MINIMIZE } else { SW_RESTORE }) };
    }

    /// Click a point on the card (layout units, top-left origin) with real
    /// input: move the cursor there and send a button press through the
    /// system input queue, so activation rules apply exactly as they do for a
    /// person.
    ///
    /// If another window covers that point a real click would land on it
    /// instead, so the mouse messages are posted straight to the card. The
    /// same happens if the system refuses injected input. Returns a note on
    /// which path was taken.
    pub(crate) fn debug_click_at(&self, x: f64, y: f64) -> Option<String> {
        let inner = &self.0;
        let hwnd = inner.hwnd.get();
        let scale = inner.scale();
        let (x, y) = ((x * scale).round() as i32, (y * scale).round() as i32);
        let lparam = ((y as u32 & 0xFFFF) << 16 | (x as u32 & 0xFFFF)) as LPARAM;

        // SAFETY: Win32 calls; INPUT is plain data.
        unsafe {
            let mut screen = POINT { x, y };
            ClientToScreen(hwnd, &mut screen);

            let top = WindowFromPoint(screen);
            if top != hwnd {
                PostMessageW(hwnd, WM_LBUTTONDOWN, 1, lparam);
                PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam);
                return Some(format!(
                    "posted messages: screen point {},{} is covered by a '{}' window",
                    screen.x,
                    screen.y,
                    class_name(top)
                ));
            }

            SetCursorPos(screen.x, screen.y);
            let button = |flags| INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let inputs = [button(MOUSEEVENTF_LEFTDOWN), button(MOUSEEVENTF_LEFTUP)];
            let sent = SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                size_of::<INPUT>() as i32,
            );
            if sent != inputs.len() as u32 {
                PostMessageW(hwnd, WM_LBUTTONDOWN, 1, lparam);
                PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam);
                return Some("posted messages: the system refused injected input".to_owned());
            }
            Some(format!(
                "real input at screen point {},{}",
                screen.x, screen.y
            ))
        }
    }

    pub(crate) fn debug_render_png(&self, _path: &Path) -> io::Result<()> {
        Err(io::Error::other(
            "card pictures are not implemented on Windows yet",
        ))
    }
}

/// The window class of `hwnd`, for diagnostics.
fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: Win32 call writing at most `buffer.len()` UTF-16 units.
    let length = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

fn rect4(r: RECT) -> [f64; 4] {
    [
        f64::from(r.left),
        f64::from(r.top),
        f64::from(r.right - r.left),
        f64::from(r.bottom - r.top),
    ]
}
