//! Self-test hooks for the Windows panel: reading window state, moving the
//! host about, and clicking the card. Only built with the `selftest` feature.

use std::io;
use std::mem::zeroed;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC, SRCCOPY, ScreenToClient,
    SelectObject,
};
use windows_sys::Win32::Storage::Xps::{PW_CLIENTONLY, PrintWindow};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, SendInput, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GW_OWNER, GetAncestor, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindow,
    GetWindowRect, GetWindowThreadProcessId, IsChild, IsWindowVisible, PW_RENDERFULLCONTENT,
    PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetCursorPos, SetWindowPos, ShowWindow, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WindowFromPoint,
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
                // The card has the keyboard if it is in front, or if it or
                // its text box is where typing goes.
                panel_has_focus: !hwnd.is_null() && {
                    let focus = GetFocus();
                    foreground == hwnd || focus == hwnd || IsChild(hwnd, focus) != 0
                },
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

            // Where the messages go if they have to be posted: the text box
            // when the point is in it, since that is a window of its own
            // inside the card, and the card otherwise.
            let (target, lparam) = {
                let edit = inner.edit.get();
                let mut edit_rect: RECT = zeroed();
                let in_edit = !edit.is_null()
                    && GetWindowRect(edit, &mut edit_rect) != 0
                    && (edit_rect.left..edit_rect.right).contains(&screen.x)
                    && (edit_rect.top..edit_rect.bottom).contains(&screen.y);
                if in_edit {
                    let mut local = screen;
                    ScreenToClient(edit, &mut local);
                    let packed = (local.y as u32 & 0xFFFF) << 16 | (local.x as u32 & 0xFFFF);
                    (edit, packed as LPARAM)
                } else {
                    (hwnd, lparam)
                }
            };

            let top = WindowFromPoint(screen);
            let ours = top == hwnd || (!top.is_null() && GetAncestor(top, GA_ROOT) == hwnd);
            if !ours {
                PostMessageW(target, WM_LBUTTONDOWN, 1, lparam);
                PostMessageW(target, WM_LBUTTONUP, 0, lparam);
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
                PostMessageW(target, WM_LBUTTONDOWN, 1, lparam);
                PostMessageW(target, WM_LBUTTONUP, 0, lparam);
                return Some("posted messages: the system refused injected input".to_owned());
            }
            Some(format!(
                "real input at screen point {},{}",
                screen.x, screen.y
            ))
        }
    }

    /// Type `text` with real keyboard input, which Windows gives to
    /// whichever window has the keyboard. If it refuses injected input, the
    /// characters are posted to that window instead. A carriage return is
    /// the Return key.
    pub(crate) fn debug_type(&self, text: &str) {
        let key = |flags, virtual_key, scan| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: virtual_key,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        for unit in text.encode_utf16() {
            let is_return = unit == 0x0D;
            let inputs = if is_return {
                [key(0, VK_RETURN, 0), key(KEYEVENTF_KEYUP, VK_RETURN, 0)]
            } else {
                [
                    key(KEYEVENTF_UNICODE, 0, unit),
                    key(KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, 0, unit),
                ]
            };
            // SAFETY: Win32 calls; INPUT is plain data.
            unsafe {
                let sent = SendInput(
                    inputs.len() as u32,
                    inputs.as_ptr(),
                    size_of::<INPUT>() as i32,
                );
                if sent != inputs.len() as u32 {
                    let focus = GetFocus();
                    if is_return {
                        PostMessageW(focus, WM_KEYDOWN, usize::from(VK_RETURN), 0);
                    } else {
                        PostMessageW(focus, WM_CHAR, usize::from(unit), 0);
                    }
                }
            }
        }
    }

    /// Save the card as it is on screen, text box included.
    pub(crate) fn debug_render_png(&self, path: &Path) -> io::Result<()> {
        let hwnd = self.0.hwnd.get();
        if hwnd.is_null() {
            return Err(io::Error::other("the card's window is gone"));
        }
        // SAFETY: GDI calls on DCs and a bitmap that are made and released
        // here, with a buffer of the size the bitmap needs.
        let (width, height, pixels) = unsafe {
            let mut client: RECT = zeroed();
            GetClientRect(hwnd, &mut client);
            let (width, height) = (client.right, client.bottom);
            if width <= 0 || height <= 0 {
                return Err(io::Error::other("the card has no size"));
            }
            let window_dc = GetDC(hwnd);
            let memory_dc = CreateCompatibleDC(window_dc);
            let bitmap = CreateCompatibleBitmap(window_dc, width, height);
            let previous = SelectObject(memory_dc, bitmap);
            // Ask for the window as Windows composes it, the text box
            // inside it included, whether or not something covers it. If
            // that is refused, copy what is on screen.
            if PrintWindow(hwnd, memory_dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT) == 0 {
                BitBlt(memory_dc, 0, 0, width, height, window_dc, 0, 0, SRCCOPY);
            }
            SelectObject(memory_dc, previous);

            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            // A negative height asks for the rows from the top.
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            let rows = GetDIBits(
                memory_dc,
                bitmap,
                0,
                height as u32,
                pixels.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            );
            DeleteObject(bitmap);
            DeleteDC(memory_dc);
            ReleaseDC(hwnd, window_dc);
            if rows == 0 {
                return Err(io::Error::other("the card's pixels could not be read"));
            }
            (width as u32, height as u32, pixels)
        };
        // Windows hands the pixels over as blue, green, red and a spare.
        let rgb: Vec<u8> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
            .collect();
        std::fs::write(path, crate::png::encode_rgb(width, height, &rgb))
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
