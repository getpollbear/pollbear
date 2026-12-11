//! Self-test hooks for the Windows panel: reading window state, moving the
//! host about, and clicking the card. Only built with the `selftest` feature.

use std::io;
use std::mem::zeroed;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CLR_INVALID, COMPLEXREGION,
    ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, CreateRectRgn, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, GetPixel, GetWindowRgn, HDC,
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
    BM_CLICK, GA_ROOT, GW_CHILD, GW_HWNDNEXT, GW_OWNER, GetAncestor, GetClassNameW, GetClientRect,
    GetForegroundWindow, GetWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsChild, IsWindowVisible, PW_RENDERFULLCONTENT, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE,
    SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursorPos,
    SetWindowPos, ShowWindow, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WindowFromPoint,
};

use super::{Panel, rgb};
use crate::theme::Theme;
use crate::{Snapshot, frame, layout};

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

    /// Whether the card's rounded edge and shadow are up around it, with
    /// what was found. This looks at the screen itself, so it is only right
    /// while nothing covers the card.
    pub(crate) fn debug_edge_and_shadow(&self) -> (bool, String) {
        let inner = &self.0;
        let (card, frame) = (inner.hwnd.get(), inner.frame.get());
        if card.is_null() || frame.is_null() {
            return (false, "there is no frame around the card".to_owned());
        }
        // SAFETY: Win32 queries on our own windows and on the screen, with
        // a region and a DC that are made and released here.
        unsafe {
            let (mut card_rect, mut frame_rect): (RECT, RECT) = (zeroed(), zeroed());
            GetWindowRect(card, &mut card_rect);
            GetWindowRect(frame, &mut frame_rect);
            let (width, height) = (
                card_rect.right - card_rect.left,
                card_rect.bottom - card_rect.top,
            );
            let shape = frame::Shape::of_card(width, height, layout::RADIUS, inner.scale());
            let margin = shape.margin();
            let around = frame_rect.left == card_rect.left - margin
                && frame_rect.top == card_rect.top - margin
                && frame_rect.right == card_rect.right + margin
                && frame_rect.bottom == card_rect.bottom + margin;
            let visible = IsWindowVisible(frame) != 0;

            // The card's own window is cut to a rounded shape.
            let region = CreateRectRgn(0, 0, 0, 0);
            let cut = GetWindowRgn(card, region) == COMPLEXREGION;
            DeleteObject(region);

            // On screen, the middle of the card's top edge is the hairline,
            // and the corner of its box is not: the corner is rounded off.
            let theme = Theme::for_dark(inner.dark.get());
            let [red, green, blue] = rgb(theme.border.over(theme.background));
            let hairline = u32::from(red) | u32::from(green) << 8 | u32::from(blue) << 16;
            let screen = GetDC(null_mut());
            let edge = GetPixel(screen, card_rect.left + width / 2, card_rect.top);
            let corner = GetPixel(screen, card_rect.left, card_rect.top);
            ReleaseDC(null_mut(), screen);
            let edged = edge == hairline;
            let rounded = corner != hairline && corner != CLR_INVALID;

            (
                visible && around && cut && edged && rounded,
                format!(
                    "visible={visible} around={around} cut={cut} edged={edged} rounded={rounded} \
                     hairline={hairline:06x} edge={edge:06x} corner={corner:06x} margin={margin} \
                     card={:?} frame={:?}",
                    rect4(card_rect),
                    rect4(frame_rect),
                ),
            )
        }
    }

    /// What a screen reader is told is on the card, in order: what kind of
    /// thing each is ("text", "button" or "edit") and what is said for it.
    /// These are the card's own child windows, front to back, which is what
    /// Windows builds its description of the card from.
    pub(crate) fn debug_spoken(&self) -> Vec<(String, String)> {
        let mut spoken: Vec<(String, String)> = Vec::new();
        for child in self.children() {
            let kind = match class_name(child).to_ascii_lowercase().as_str() {
                "static" => "text".to_owned(),
                "button" => "button".to_owned(),
                "edit" => "edit".to_owned(),
                other => other.to_owned(),
            };
            let words = match kind.as_str() {
                // Windows names a text box after the text before it.
                "edit" => match spoken.last() {
                    Some((before, words)) if before == "text" => words.clone(),
                    _ => String::new(),
                },
                // On a button "&&" is how "&" is written.
                "button" => window_text(child).replace("&&", "&"),
                _ => window_text(child),
            };
            spoken.push((kind, words));
        }
        spoken
    }

    /// Press the button a screen reader calls `words`, with the message a
    /// screen reader's press ends up as. False if no button is called that.
    pub(crate) fn debug_press_spoken(&self, words: &str) -> bool {
        let button = self.children().into_iter().find(|child| {
            class_name(*child).eq_ignore_ascii_case("button")
                && window_text(*child).replace("&&", "&") == words
        });
        match button {
            Some(button) => {
                // SAFETY: Win32 call on a control of this panel's.
                unsafe { SendMessageW(button, BM_CLICK, 0, 0) };
                true
            }
            None => false,
        }
    }

    /// Whether a press is offered for the buttons only. Not asked here:
    /// the things on this card are Windows' own controls, and Windows says
    /// what each can do.
    pub(crate) fn debug_press_offered(&self) -> Option<(bool, String)> {
        None
    }

    /// Ask for the keyboard to go into the text box the way a screen reader
    /// does. Not asked from in here, so always false: this card is asked
    /// from outside the app, by `tools/screen-reader-probe`.
    pub(crate) fn debug_focus_text_box(&self) -> bool {
        false
    }

    /// The card's child windows, front to back.
    fn children(&self) -> Vec<HWND> {
        let mut children = Vec::new();
        // SAFETY: Win32 queries; a dead handle just makes them return null.
        unsafe {
            let mut child = GetWindow(self.0.hwnd.get(), GW_CHILD);
            while !child.is_null() && children.len() < 64 {
                children.push(child);
                child = GetWindow(child, GW_HWNDNEXT);
            }
        }
        children
    }

    /// Save a picture of the card. With its frame up, that is what is on
    /// screen where the two are: the card with its edge and shadow, over
    /// whatever is behind them. Without, it is the card's own window.
    pub(crate) fn debug_render_png(&self, path: &Path) -> io::Result<()> {
        let inner = &self.0;
        let (hwnd, frame) = (inner.hwnd.get(), inner.frame.get());
        if hwnd.is_null() {
            return Err(io::Error::other("the card's window is gone"));
        }
        // SAFETY: Win32 calls on our own windows and on DCs that are
        // released here.
        unsafe {
            if !frame.is_null() && IsWindowVisible(frame) != 0 {
                let mut rect: RECT = zeroed();
                GetWindowRect(frame, &mut rect);
                let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
                let screen = GetDC(null_mut());
                let saved = save_picture(path, width, height, screen, |memory| {
                    // CAPTUREBLT: include windows that are partly
                    // see-through, which the frame is.
                    BitBlt(
                        memory,
                        0,
                        0,
                        width,
                        height,
                        screen,
                        rect.left,
                        rect.top,
                        SRCCOPY | CAPTUREBLT,
                    );
                });
                ReleaseDC(null_mut(), screen);
                return saved;
            }

            let mut client: RECT = zeroed();
            GetClientRect(hwnd, &mut client);
            let (width, height) = (client.right, client.bottom);
            let window_dc = GetDC(hwnd);
            let saved = save_picture(path, width, height, window_dc, |memory| {
                // Ask for the window as Windows composes it, the text box
                // inside it included, whether or not something covers it.
                // If that is refused, copy what is on screen.
                if PrintWindow(hwnd, memory, PW_CLIENTONLY | PW_RENDERFULLCONTENT) == 0 {
                    BitBlt(memory, 0, 0, width, height, window_dc, 0, 0, SRCCOPY);
                }
            });
            ReleaseDC(hwnd, window_dc);
            saved
        }
    }
}

/// Make a bitmap of `width` by `height` pixels like those of `reference`,
/// let `draw` fill it, and save it as a PNG.
///
/// # Safety
/// `reference` must be a live DC.
unsafe fn save_picture(
    path: &Path,
    width: i32,
    height: i32,
    reference: HDC,
    draw: impl FnOnce(HDC),
) -> io::Result<()> {
    if width <= 0 || height <= 0 {
        return Err(io::Error::other("there is nothing to take a picture of"));
    }
    // SAFETY: GDI calls on a DC and a bitmap that are made and released
    // here, with a buffer of the size the bitmap needs.
    let pixels = unsafe {
        let memory = CreateCompatibleDC(reference);
        let bitmap = CreateCompatibleBitmap(reference, width, height);
        let previous = SelectObject(memory, bitmap);
        draw(memory);
        SelectObject(memory, previous);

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
            memory,
            bitmap,
            0,
            height as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bitmap);
        DeleteDC(memory);
        if rows == 0 {
            return Err(io::Error::other("the pixels could not be read"));
        }
        pixels
    };
    // Windows hands the pixels over as blue, green, red and a spare.
    let rgb: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
        .collect();
    std::fs::write(
        path,
        crate::png::encode_rgb(width as u32, height as u32, &rgb),
    )
}

/// The text of `hwnd`: what a button or a static says.
fn window_text(hwnd: HWND) -> String {
    let mut buffer = [0u16; 512];
    // SAFETY: Win32 call writing at most `buffer.len()` UTF-16 units.
    let length = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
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
