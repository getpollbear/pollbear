//! Windows panel.
//!
//! An owned, non-activating popup window. Windows keeps an owned popup above
//! its owner, hides it while the owner is minimised and destroys it with the
//! owner, but it does not move it. A WinEvent hook re-pins the card whenever
//! the owner's rectangle changes; the hook is out-of-context, so the host's
//! own window procedure is never touched.
//!
//! The window paints what the controller tells it to and reports the pointer
//! back. Nothing here decides how the card behaves: that is `controller.rs`.
//!
//! The card never takes the keyboard, with one exception: a follow-up puts
//! an `EDIT` control inside it, and a click into that control brings the
//! card forward until the follow-up is sent, skipped or closed. The control
//! gets a window procedure of ours in front of its own, to hear Return and
//! Escape and to draw the grey words an empty box shows.
//!
//! Drawing is plain GDI: it is the smallest thing that puts the card on
//! screen. GDI cannot draw a smooth curve or a shadow, and Windows rounds and
//! shadows a window by itself only on some versions and only with a GPU. So
//! the card's window is cut to a plain rounded shape, and a second window
//! around it, the frame, shows a picture of the smooth corners, the hairline
//! edge and the shadow (see `frame.rs`). The frame is see-through where the
//! card is and lets every click through, so it does not matter which of the
//! two is in front. If the frame cannot be made, the card is a rectangle with
//! a hairline edge, as it was before there was a frame.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Once};

use raw_window_handle::RawWindowHandle;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint,
    BitBlt, CLEARTYPE_QUALITY, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW,
    EndPaint, ExcludeClipRect, FW_NORMAL, FW_SEMIBOLD, FillRect, FrameRect, GetDC, GetStockObject,
    GetTextMetricsW, HBRUSH, HDC, HFONT, InvalidateRect, LineTo, MoveToEx, NULL_PEN, PAINTSTRUCT,
    PS_SOLID, RDW_INVALIDATE, RDW_NOCHILDREN, RedrawWindow, ReleaseDC, RoundRect, SRCCOPY,
    ScreenToClient, SelectObject, SetBkColor, SetBkMode, SetTextColor, SetWindowRgn, TEXTMETRICW,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, SetActiveWindow, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, EN_CHANGE,
    ES_AUTOHSCROLL, EVENT_OBJECT_LOCATIONCHANGE, GA_ROOT, GWLP_USERDATA, GWLP_WNDPROC, GetAncestor,
    GetClientRect, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, HTTRANSPARENT, HideCaret, IDC_ARROW, IsChild, IsWindow, KillTimer,
    LoadCursorW, MA_ACTIVATE, MA_NOACTIVATE, OBJID_WINDOW, PostMessageW, RegisterClassW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowCaret, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WINEVENT_OUTOFCONTEXT, WM_APP, WM_CHAR,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST,
    WM_PAINT, WM_SETFOCUS, WM_SETFONT, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WNDPROC, WS_CHILD,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

use crate::Error;
use crate::controller::{Controller, MAX_TEXT, Surface};
use crate::frame;
use crate::guard::guard;
use crate::inbox::Inbox;
use crate::layout::{self, Rect};
use crate::paint::{Align, FontRole, Painter};
use crate::theme::{Rgba, Theme};

#[path = "windows_access.rs"]
mod access;
#[cfg(feature = "selftest")]
#[path = "windows_selftest.rs"]
mod selftest_hooks;

// From dwmapi.h: whether Windows 11 rounds the window's corners by itself.
// With the frame around the card it must not, because the frame draws them.
// Without the frame it is asked to, which it does only when it has a GPU.
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_DONOTROUND: u32 = 1;
const DWMWCP_ROUND: u32 = 2;

/// How dark the card's shadow is where it meets the card, on a light theme
/// and on a dark one, where less of it shows.
const SHADOW_LIGHT: f64 = 0.20;
const SHADOW_DARK: f64 = 0.45;

// From winuser.h. The bindings file this under the common-controls feature,
// which is not worth enabling for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;

// From winuser.h, filed under the same feature: the most characters an edit
// control takes, and the rectangle it sets its text in.
const EM_LIMITTEXT: u32 = 0x00C5;
const EM_GETRECT: u32 = 0x00B2;

/// Private message: another thread has left something in the panel's inbox
/// to run on this thread. This is how other threads reach the UI thread.
///
/// The message carries nothing, and nothing in it is read. Any program on
/// the same desktop can post it to the card, and all that does is look in
/// the inbox (see `inbox.rs`).
const WM_APP_RUN: u32 = WM_APP + 1;

thread_local! {
    /// Panels living on this UI thread, so the WinEvent callback (which
    /// carries no user data) can find the one whose owner moved.
    static PANELS: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) };
}

struct Inner {
    /// The card's own window. Null once Windows has destroyed it.
    hwnd: Cell<HWND>,
    /// The host's top-level window.
    owner: HWND,
    /// Where pointer events and paint requests go. Empty until `connect`.
    controller: RefCell<Weak<Controller>>,
    hook: Cell<HWINEVENTHOOK>,
    timers: RefCell<HashMap<usize, Box<dyn FnOnce()>>>,
    next_timer: Cell<usize>,
    tracking_leave: Cell<bool>,
    /// The card's current size in layout units, for re-pinning.
    size: Cell<(f64, f64)>,
    shown: Cell<bool>,
    /// The screen scale the card was last measured at.
    measured_scale: Cell<f64>,
    /// Whether Windows is set to dark mode for apps. Refreshed when the
    /// system says settings changed.
    dark: Cell<bool>,
    /// The follow-up's text box, an edit control inside the card, while one
    /// is up. Null otherwise.
    edit: Cell<HWND>,
    /// The edit control's own window procedure, which ours stands in front
    /// of.
    edit_proc: Cell<isize>,
    /// The font and the background brush lent to the text box. Ours to
    /// delete.
    edit_font: Cell<HFONT>,
    edit_brush: Cell<HBRUSH>,
    /// The screen scale `edit_font` was made for.
    edit_scale: Cell<f64>,
    /// The grey words an empty text box shows, as Windows wants them, and
    /// whether they are on screen now. Drawn here, because the control only
    /// does it for hosts that load version 6 of the common controls.
    placeholder: RefCell<Vec<u16>>,
    placeholder_drawn: Cell<bool>,
    /// The host's window that had the keyboard before the text box took it.
    focus_before: Cell<HWND>,
    /// The window around the card that shows its rounded edge and shadow.
    /// Null if it could not be made, or once Windows has destroyed it.
    frame: Cell<HWND>,
    /// What the frame's picture was last drawn for: the card's size in
    /// pixels, the screen's scale, and dark or light.
    frame_for: Cell<Option<(i32, i32, u64, bool)>>,
    /// The controls put on the card for a screen reader to find, in reading
    /// order. See `windows_access.rs`.
    ghosts: RefCell<Vec<access::Ghost>>,
    /// What other threads have asked this one to run. Shared with every
    /// `UiThread` made for this panel, and closed when the card's window
    /// goes.
    inbox: Arc<Inbox>,
}

pub(crate) struct Panel(Rc<Inner>);

impl Panel {
    pub(crate) fn attach(raw: RawWindowHandle) -> Result<Self, Error> {
        let RawWindowHandle::Win32(handle) = raw else {
            return Err(Error::UnsupportedWindowHandle);
        };
        let given = handle.hwnd.get() as HWND;

        // SAFETY: plain Win32 calls on a handle the caller promises is live;
        // every result is checked.
        unsafe {
            if IsWindow(given) == 0 {
                return Err(Error::NoHostWindow);
            }
            // The handle may be a child control. Own the top-level window.
            let root = GetAncestor(given, GA_ROOT);
            let owner = if root.is_null() { given } else { root };

            let owner_thread = GetWindowThreadProcessId(owner, null_mut());
            if owner_thread != GetCurrentThreadId() {
                return Err(Error::NotOnUiThread);
            }

            let class = register_class();
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                null(),
                // Not WS_CLIPCHILDREN: the controls put on the card for a
                // screen reader draw nothing, so the card has to draw under
                // them. It keeps clear of the text box by itself.
                WS_POPUP,
                0,
                0,
                10,
                10,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return Err(Error::Platform(format!(
                    "CreateWindowExW failed: {}",
                    io::Error::last_os_error()
                )));
            }

            // The frame is made here and stays hidden until there is a
            // card to go around. The card works without it.
            let frame = make_frame(owner);
            set_corner_preference(
                hwnd,
                if frame.is_null() {
                    DWMWCP_ROUND
                } else {
                    DWMWCP_DONOTROUND
                },
            );

            let inner = Rc::new(Inner {
                hwnd: Cell::new(hwnd),
                owner,
                controller: RefCell::new(Weak::new()),
                hook: Cell::new(null_mut()),
                timers: RefCell::new(HashMap::new()),
                next_timer: Cell::new(1),
                tracking_leave: Cell::new(false),
                size: Cell::new((layout::WIDTH, 80.0)),
                shown: Cell::new(false),
                measured_scale: Cell::new(1.0),
                dark: Cell::new(system_uses_dark()),
                edit: Cell::new(null_mut()),
                edit_proc: Cell::new(0),
                edit_font: Cell::new(null_mut()),
                edit_brush: Cell::new(null_mut()),
                edit_scale: Cell::new(1.0),
                placeholder: RefCell::new(Vec::new()),
                placeholder_drawn: Cell::new(false),
                focus_before: Cell::new(null_mut()),
                frame: Cell::new(frame),
                frame_for: Cell::new(None),
                ghosts: RefCell::new(Vec::new()),
                inbox: Arc::new(Inbox::new()),
            });

            // The window procedures find their panel through this pointer.
            // It is cleared before the panel is freed (see Drop and
            // WM_NCDESTROY).
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&inner) as isize);
            if !frame.is_null() {
                SetWindowLongPtrW(frame, GWLP_USERDATA, Rc::as_ptr(&inner) as isize);
            }
            PANELS.with(|panels| panels.borrow_mut().push(Rc::downgrade(&inner)));

            let hook = SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                null_mut(),
                Some(win_event),
                GetCurrentProcessId(),
                owner_thread,
                WINEVENT_OUTOFCONTEXT,
            );
            inner.hook.set(hook);

            Ok(Panel(inner))
        }
    }

    /// Tell the panel which controller its events go to.
    pub(crate) fn connect(&self, controller: Weak<Controller>) {
        *self.0.controller.borrow_mut() = controller;
    }

    pub(crate) fn ui_thread(&self) -> UiThread {
        UiThread {
            hwnd: self.0.hwnd.get() as isize,
            // SAFETY: Win32 query. `attach` runs on the UI thread.
            thread: unsafe { GetCurrentThreadId() },
            inbox: self.0.inbox.clone(),
        }
    }
}

impl Surface for Panel {
    fn text_height(&self, text: &str, font: FontRole, max_width: f64) -> f64 {
        let inner = &self.0;
        let scale = inner.scale();
        inner.measured_scale.set(scale);
        let hwnd = inner.hwnd.get();
        // SAFETY: GDI calls on a DC we get and release here.
        unsafe {
            let dc = GetDC(hwnd);
            let font = make_font(font, scale);
            let previous = SelectObject(dc, font);
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: (max_width * scale).round() as i32,
                bottom: 0,
            };
            let text = wide(text);
            DrawTextW(
                dc,
                text.as_ptr(),
                -1,
                &mut rect,
                DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
            DeleteObject(font);
            ReleaseDC(hwnd, dc);
            f64::from(rect.bottom) / scale
        }
    }

    fn text_width(&self, text: &str, font: FontRole) -> f64 {
        let inner = &self.0;
        let scale = inner.scale();
        let hwnd = inner.hwnd.get();
        // SAFETY: GDI calls on a DC we get and release here.
        unsafe {
            let dc = GetDC(hwnd);
            let font = make_font(font, scale);
            let previous = SelectObject(dc, font);
            let mut rect: RECT = zeroed();
            let text = wide(text);
            // Measured the way `text_line` draws: on one line. The
            // rectangle comes back as wide as the text is.
            DrawTextW(
                dc,
                text.as_ptr(),
                -1,
                &mut rect,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
            DeleteObject(font);
            ReleaseDC(hwnd, dc);
            f64::from(rect.right) / scale
        }
    }

    fn present(&self, width: f64, height: f64) {
        let inner = &self.0;
        let hwnd = inner.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        inner.size.set((width, height));
        inner.shown.set(true);
        inner.pin();
        inner.invalidate();
        // SAFETY: Win32 calls on our own windows.
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let frame = inner.frame.get();
            if !frame.is_null() {
                // Shown without being activated, straight under the card.
                SetWindowPos(
                    frame,
                    hwnd,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
                );
            }
        }
    }

    fn dismiss(&self) {
        let inner = &self.0;
        inner.shown.set(false);
        // SAFETY: Win32 calls on our own windows.
        unsafe {
            let frame = inner.frame.get();
            if !frame.is_null() {
                ShowWindow(frame, SW_HIDE);
            }
            let hwnd = inner.hwnd.get();
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    fn redraw(&self) {
        self.0.invalidate();
    }

    fn after(&self, ms: u64, f: Box<dyn FnOnce()>) {
        self.0.after(ms, f);
    }

    fn show_text_box(&self, rect: Rect, placeholder: &str) {
        let inner = &self.0;
        let hwnd = inner.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        let scale = inner.scale();
        // SAFETY: Win32 calls on windows this panel owns; results are
        // checked where they matter.
        unsafe {
            let existing = inner.edit.get();
            if !existing.is_null() {
                // The card moved, perhaps to a screen with another scale.
                // What has been typed stays.
                if (scale - inner.edit_scale.get()).abs() > f64::EPSILON {
                    let font = make_text_font(scale);
                    SendMessageW(existing, WM_SETFONT, font as WPARAM, 1);
                    let old = inner.edit_font.replace(font);
                    if !old.is_null() {
                        DeleteObject(old);
                    }
                    inner.edit_scale.set(scale);
                }
                let (x, y, width, height) = inner.edit_frame(rect, inner.edit_font.get());
                SetWindowPos(
                    existing,
                    null_mut(),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                return;
            }

            let font = make_text_font(scale);
            let (x, y, width, height) = inner.edit_frame(rect, font);
            let class = wide("EDIT");
            let edit = CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                // One line, scrolling sideways when the text is longer. No
                // border: the card draws the box around it.
                WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
                x,
                y,
                width,
                height,
                hwnd,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if edit.is_null() {
                DeleteObject(font);
                return;
            }
            SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
            SendMessageW(edit, EM_LIMITTEXT, MAX_TEXT, 0);
            *inner.placeholder.borrow_mut() = wide(placeholder);
            inner.placeholder_drawn.set(false);
            inner.edit_font.set(font);
            inner.edit_scale.set(scale);
            // Our procedure goes in front of the control's own, to hear
            // Return, Escape, and the keyboard coming and going. It finds
            // this panel through the control's user data.
            SetWindowLongPtrW(edit, GWLP_USERDATA, Rc::as_ptr(inner) as isize);
            let before = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize);
            inner.edit_proc.set(before);
            inner.edit.set(edit);
        }
    }

    fn hide_text_box(&self) {
        self.0.remove_text_box(true);
    }

    fn content_changed(&self) {
        self.0.rebuild_ghosts();
    }

    fn announce(&self, _text: &str) {
        // What is said is the card's name, which `content_changed` has just
        // set to what the card is asking.
        self.0.alert();
    }

    fn text_box_text(&self) -> String {
        let edit = self.0.edit.get();
        if edit.is_null() {
            return String::new();
        }
        // SAFETY: Win32 calls on our own control, with a buffer of the
        // length it asked for.
        unsafe {
            let length = GetWindowTextLengthW(edit).max(0) as usize;
            let mut buffer = vec![0u16; length + 1];
            let copied = GetWindowTextW(edit, buffer.as_mut_ptr(), buffer.len() as i32);
            String::from_utf16_lossy(&buffer[..(copied.max(0) as usize).min(length)])
        }
    }
}

impl Inner {
    fn controller(&self) -> Option<Rc<Controller>> {
        self.controller.borrow().upgrade()
    }

    /// Run `f` once on this thread after `ms` milliseconds.
    fn after(&self, ms: u64, f: Box<dyn FnOnce()>) {
        let hwnd = self.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        let id = self.next_timer.get();
        self.next_timer.set(id + 1);
        self.timers.borrow_mut().insert(id, f);
        // SAFETY: Win32 call on our own window; the timer is delivered as
        // WM_TIMER to `wndproc`.
        unsafe { SetTimer(hwnd, id, ms.min(u64::from(u32::MAX)) as u32, None) };
    }

    /// Tell the controller on a later turn of the message loop. What it does
    /// next destroys the text box, which must not happen while the box is
    /// still in the middle of a message of its own.
    fn soon(&self, f: impl FnOnce(&Rc<Controller>) + 'static) {
        let controller = self.controller.borrow().clone();
        self.after(
            0,
            Box::new(move || {
                if let Some(controller) = controller.upgrade() {
                    f(&controller);
                }
            }),
        );
    }

    /// Take the text box away. If it had the keyboard and `give_back` is
    /// set, the host gets the keyboard back.
    fn remove_text_box(&self, give_back: bool) {
        let edit = self.edit.replace(null_mut());
        if edit.is_null() {
            return;
        }
        // SAFETY: Win32 calls on a control this panel made.
        unsafe {
            let had_keyboard = GetFocus() == edit;
            // The control's own procedure goes back first, so that nothing
            // it is sent from here on comes near this panel.
            SetWindowLongPtrW(edit, GWLP_WNDPROC, self.edit_proc.replace(0));
            SetWindowLongPtrW(edit, GWLP_USERDATA, 0);
            if had_keyboard && give_back {
                // While the control still exists: Windows hands the keyboard
                // of a window it destroys to that window's parent, the card.
                self.return_keyboard();
            }
            DestroyWindow(edit);
        }
        self.free_text_box_things();
    }

    /// Delete what was made for the text box, once the control is gone.
    fn free_text_box_things(&self) {
        for object in [
            self.edit_font.replace(null_mut()),
            self.edit_brush.replace(null_mut()),
        ] {
            if !object.is_null() {
                // SAFETY: a font or brush this panel made, no longer in use.
                unsafe { DeleteObject(object) };
            }
        }
        self.placeholder.borrow_mut().clear();
        self.placeholder_drawn.set(false);
    }

    /// Remember `window` as where the keyboard goes back to, if it is the
    /// host's: its top-level window or anything inside that.
    fn note_focus_before(&self, window: HWND) {
        // SAFETY: Win32 query; a dead handle just makes it say no.
        let hosts = !window.is_null()
            && (window == self.owner || unsafe { IsChild(self.owner, window) } != 0);
        if hosts {
            self.focus_before.set(window);
        }
    }

    /// Give the keyboard back to the host: to whichever of its windows had
    /// it before the text box did, or else to its top-level window.
    fn return_keyboard(&self) {
        let before = self.focus_before.replace(null_mut());
        // SAFETY: Win32 calls on handles that are checked first.
        unsafe {
            let target = if !before.is_null() && IsWindow(before) != 0 {
                before
            } else {
                self.owner
            };
            // Setting the focus also makes that window's top-level window
            // the active one again.
            SetFocus(target);
            if target != self.owner && GetFocus() != target {
                SetFocus(self.owner);
            }
        }
    }

    /// Where the text box's control goes for a box the card draws at `rect`:
    /// inside its edge, one line of `font` high, in the middle. In pixels.
    fn edit_frame(&self, rect: Rect, font: HFONT) -> (i32, i32, i32, i32) {
        let scale = self.scale();
        let px = |v: f64| (v * scale).round() as i32;
        let hwnd = self.hwnd.get();
        // SAFETY: GDI calls on a DC we get and release here.
        let line = unsafe {
            let dc = GetDC(hwnd);
            let previous = SelectObject(dc, font);
            let mut metrics: TEXTMETRICW = zeroed();
            GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, previous);
            ReleaseDC(hwnd, dc);
            metrics.tmHeight
        };
        let (top, bottom) = (px(rect.y), px(rect.y + rect.h));
        // Never over the box's own edge.
        let height = line.clamp(1, (bottom - top - 2).max(1));
        let left = px(rect.x + layout::TEXT_BOX_INSET);
        let right = px(rect.x + rect.w - layout::TEXT_BOX_INSET);
        (
            left,
            top + (bottom - top - height) / 2,
            (right - left).max(1),
            height,
        )
    }

    /// Draw the grey words an empty text box shows, over what the control
    /// has just painted.
    fn draw_placeholder(&self, edit: HWND) {
        let placeholder = self.placeholder.borrow();
        // One element is only the terminator.
        if placeholder.len() < 2 {
            return;
        }
        let theme = Theme::for_dark(self.dark.get());
        // SAFETY: GDI calls on a DC we get and release here; the caret is
        // put back as it was.
        unsafe {
            // Where the control sets its own text, so the words line up
            // with what gets typed over them.
            let mut rect: RECT = zeroed();
            SendMessageW(edit, EM_GETRECT, 0, (&raw mut rect) as LPARAM);
            if rect.right <= rect.left || rect.bottom <= rect.top {
                GetClientRect(edit, &mut rect);
            }
            // The caret is drawn by inverting what is under it. Drawing
            // while it shows would leave a mark behind.
            let hidden = HideCaret(edit) != 0;
            let dc = GetDC(edit);
            let previous = SelectObject(dc, self.edit_font.get());
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, colorref(theme.muted));
            DrawTextW(
                dc,
                placeholder.as_ptr(),
                -1,
                &mut rect,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
            ReleaseDC(edit, dc);
            if hidden {
                ShowCaret(edit);
            }
        }
        self.placeholder_drawn.set(true);
    }

    /// Pixels per layout unit, taken from the owner because that is the
    /// monitor the card appears on.
    fn scale(&self) -> f64 {
        // SAFETY: Win32 query; returns 0 for a dead handle.
        let dpi = unsafe { GetDpiForWindow(self.owner) };
        if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
    }

    /// The owner's client area in screen pixels. The card pins to its
    /// bottom-right corner.
    fn owner_corner_rect(&self) -> RECT {
        // SAFETY: Win32 queries with valid out-pointers.
        unsafe {
            let mut client: RECT = zeroed();
            GetClientRect(self.owner, &mut client);
            let mut top_left = POINT { x: 0, y: 0 };
            ClientToScreen(self.owner, &mut top_left);
            RECT {
                left: top_left.x,
                top: top_left.y,
                right: top_left.x + client.right,
                bottom: top_left.y + client.bottom,
            }
        }
    }

    /// The owner moved or resized. If it also changed screen scale the card
    /// has to be measured again, which ends in a fresh `present`; otherwise
    /// just pin it.
    fn owner_moved(&self) {
        if !self.shown.get() {
            return;
        }
        if (self.scale() - self.measured_scale.get()).abs() > f64::EPSILON
            && let Some(controller) = self.controller()
        {
            controller.relayout();
            return;
        }
        self.pin();
    }

    /// Pin the card to the bottom-right corner of the owner's client area.
    fn pin(&self) {
        let hwnd = self.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        let scale = self.scale();
        let (width, height) = self.size.get();
        let (width, height) = (
            (width * scale).round() as i32,
            (height * scale).round() as i32,
        );
        let margin = (layout::MARGIN * scale).round() as i32;
        let corner = self.owner_corner_rect();
        let (x, y) = (
            corner.right - margin - width,
            corner.bottom - margin - height,
        );
        self.place_frame(x, y, width, height, scale);
        // SAFETY: Win32 call on our own window.
        unsafe {
            SetWindowPos(
                hwnd,
                null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
        }
    }

    /// Put the frame around a card that is `width` by `height` pixels at
    /// `x`, `y` on screen. Its picture is drawn again only if the card's
    /// size, the screen's scale or the theme has changed; then the card's
    /// own window is also cut to the rounded shape the frame leaves for it.
    fn place_frame(&self, x: i32, y: i32, width: i32, height: i32, scale: f64) {
        let frame = self.frame.get();
        if frame.is_null() {
            return;
        }
        let shape = frame::Shape::of_card(width, height, layout::RADIUS, scale);
        let margin = shape.margin();
        let dark = self.dark.get();
        let drawn_for = (width, height, scale.to_bits(), dark);
        if self.frame_for.get() == Some(drawn_for) {
            // The same picture as before: only move it.
            // SAFETY: Win32 call on our own window.
            unsafe {
                SetWindowPos(
                    frame,
                    null_mut(),
                    x - margin,
                    y - margin,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                );
            }
            return;
        }

        let theme = Theme::for_dark(dark);
        let look = frame::Look {
            background: rgb(theme.background),
            border: rgb(theme.border.over(theme.background)),
            shadow: if dark { SHADOW_DARK } else { SHADOW_LIGHT },
        };
        let picture = frame::render(&shape, &look);
        // SAFETY: Win32 calls on our own windows.
        unsafe {
            if !show_picture(frame, x - margin, y - margin, &picture) {
                // No picture, no frame: go back to a plain rectangle.
                self.drop_frame();
                return;
            }
            self.frame_for.set(Some(drawn_for));
            // The card's own window keeps clear of the hairline, which the
            // frame draws. Windows owns the region once it has taken it.
            let inset = shape.inset();
            let diameter = ((shape.radius - f64::from(inset)).max(0.0) * 2.0).round() as i32;
            let region = CreateRoundRectRgn(
                inset,
                inset,
                // One more than the last pixel, and one more again, because
                // a rounded region stops a pixel short.
                width - inset + 1,
                height - inset + 1,
                diameter,
                diameter,
            );
            if SetWindowRgn(self.hwnd.get(), region, 1) == 0 && !region.is_null() {
                DeleteObject(region);
            }
        }
    }

    /// Do without the frame from here on: the card becomes a plain
    /// rectangle that draws its own hairline edge.
    fn drop_frame(&self) {
        let frame = self.frame.replace(null_mut());
        self.frame_for.set(None);
        let hwnd = self.hwnd.get();
        // SAFETY: Win32 calls on our own windows.
        unsafe {
            if !frame.is_null() {
                // Clear the back-pointer first: DestroyWindow sends messages.
                SetWindowLongPtrW(frame, GWLP_USERDATA, 0);
                DestroyWindow(frame);
            }
            if !hwnd.is_null() {
                SetWindowRgn(hwnd, null_mut(), 1);
                set_corner_preference(hwnd, DWMWCP_ROUND);
            }
        }
        self.invalidate();
    }

    fn invalidate(&self) {
        let hwnd = self.hwnd.get();
        if !hwnd.is_null() {
            // The card only, not the controls on it: the text box draws
            // itself and would flicker if it were told to each time.
            // SAFETY: Win32 call on our own window.
            unsafe { RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_NOCHILDREN) };
        }
    }

    fn fire_timer(&self, id: usize) {
        let hwnd = self.hwnd.get();
        if !hwnd.is_null() {
            // SAFETY: Win32 call on our own window. Timers here are one-shot.
            unsafe { KillTimer(hwnd, id) };
        }
        let callback = self.timers.borrow_mut().remove(&id);
        if let Some(callback) = callback {
            callback();
        }
    }

    /// The pointer position carried by a mouse message, in layout units.
    fn point(&self, lparam: LPARAM) -> (f64, f64) {
        let x = f64::from((lparam & 0xFFFF) as u16 as i16);
        let y = f64::from(((lparam >> 16) & 0xFFFF) as u16 as i16);
        let scale = self.scale();
        (x / scale, y / scale)
    }

    fn track_leave(&self) {
        if !self.tracking_leave.replace(true) {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd.get(),
                dwHoverTime: 0,
            };
            // SAFETY: Win32 call with a fully initialised struct.
            unsafe { TrackMouseEvent(&mut track) };
        }
    }

    fn paint(&self) {
        let hwnd = self.hwnd.get();
        // SAFETY: the standard BeginPaint/EndPaint pairing with an offscreen
        // bitmap, every GDI object released before returning.
        unsafe {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client: RECT = zeroed();
            GetClientRect(hwnd, &mut client);
            let (width, height) = (client.right.max(1), client.bottom.max(1));

            let buffer_dc = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, width, height);
            let previous = SelectObject(buffer_dc, bitmap);
            SetBkMode(buffer_dc, TRANSPARENT as i32);

            if let Some(controller) = self.controller() {
                let mut painter = GdiPainter {
                    dc: buffer_dc,
                    scale: self.scale(),
                    background: Rgba(1.0, 1.0, 1.0, 1.0),
                    framed: !self.frame.get().is_null(),
                };
                controller.paint(self.dark.get(), &mut painter);
            }

            // The text box draws itself. Keep off it.
            let edit = self.edit.get();
            if !edit.is_null() {
                let mut rect: RECT = zeroed();
                GetWindowRect(edit, &mut rect);
                let (mut top_left, mut bottom_right) = (
                    POINT {
                        x: rect.left,
                        y: rect.top,
                    },
                    POINT {
                        x: rect.right,
                        y: rect.bottom,
                    },
                );
                ScreenToClient(hwnd, &mut top_left);
                ScreenToClient(hwnd, &mut bottom_right);
                ExcludeClipRect(dc, top_left.x, top_left.y, bottom_right.x, bottom_right.y);
            }
            BitBlt(dc, 0, 0, width, height, buffer_dc, 0, 0, SRCCOPY);
            SelectObject(buffer_dc, previous);
            DeleteObject(bitmap);
            DeleteDC(buffer_dc);
            EndPaint(hwnd, &ps);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Before the window goes, so that no other thread posts to a handle
        // Windows may by then have given to some other window.
        let unrun = self.inbox.close();
        // SAFETY: Win32 calls on handles this panel created.
        unsafe {
            let hook = self.hook.get();
            if !hook.is_null() {
                UnhookWinEvent(hook);
            }
            let hwnd = self.hwnd.get();
            if !hwnd.is_null() {
                // Clear the back-pointer first: destroying a window sends
                // messages, and this panel is past being found by them.
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            // The text box clears its own back-pointer before it goes, and
            // so do the controls put up for a screen reader.
            self.remove_text_box(false);
            self.remove_ghosts();
            let frame = self.frame.replace(null_mut());
            if !frame.is_null() {
                SetWindowLongPtrW(frame, GWLP_USERDATA, 0);
                DestroyWindow(frame);
            }
            if !hwnd.is_null() {
                DestroyWindow(hwnd);
            }
        }
        // The thread-local may already be gone during thread teardown.
        let _ = PANELS.try_with(|panels| panels.borrow_mut().retain(|p| p.strong_count() > 0));
        // Last, with the panel taken apart: what is let go of here may hold
        // a handle to another card, and take that one away in turn.
        drop(unrun);
    }
}

/// Runs closures on the UI thread, from any thread, by leaving them in the
/// panel's inbox and posting a wake-up to the card's own window.
#[derive(Clone)]
pub(crate) struct UiThread {
    /// The card's window, as an integer so this type is `Send`.
    hwnd: isize,
    thread: u32,
    inbox: Arc<Inbox>,
}

impl UiThread {
    /// Run `f` on the UI thread: at once if already there, otherwise when
    /// the host's message loop reaches it.
    pub(crate) fn run(&self, f: Box<dyn FnOnce() + Send>) {
        // SAFETY: Win32 query.
        if unsafe { GetCurrentThreadId() } == self.thread {
            f();
            return;
        }
        let hwnd = self.hwnd as HWND;
        let unrun = self.inbox.leave(f, || {
            // SAFETY: Win32 call. The inbox is open, so the card's window
            // is still there: the inbox is closed before Windows has done
            // destroying it, and cannot be closed while this runs. Posting
            // waits for no one and calls nothing of ours.
            unsafe { PostMessageW(hwnd, WM_APP_RUN, 0, 0) != 0 }
        });
        // If it came back, the window is gone (or its queue is full), so
        // there is no card left to act on. Dropped out here, not in the
        // inbox: it may hold a handle whose own drop comes back this way.
        drop(unrun);
    }
}

/// Carries out the controller's drawing calls with GDI, scaling layout units
/// to pixels. GDI cannot blend, so translucent colours are flattened onto
/// the card's background.
struct GdiPainter {
    dc: HDC,
    scale: f64,
    background: Rgba,
    /// The frame draws the card's edge, so this painter leaves it out.
    framed: bool,
}

impl GdiPainter {
    fn px(&self, v: f64) -> i32 {
        (v * self.scale).round() as i32
    }

    fn rect(&self, r: Rect) -> RECT {
        RECT {
            left: self.px(r.x),
            top: self.px(r.y),
            right: self.px(r.x + r.w),
            bottom: self.px(r.y + r.h),
        }
    }

    fn draw_text(&mut self, text: &str, rect: Rect, font: FontRole, color: Rgba, format: u32) {
        let mut rect = self.rect(rect);
        let text = wide(text);
        // SAFETY: GDI calls on a valid DC; the font is deselected and
        // deleted before returning.
        unsafe {
            let font = make_font(font, self.scale);
            let previous = SelectObject(self.dc, font);
            SetTextColor(self.dc, colorref(color.over(self.background)));
            DrawTextW(self.dc, text.as_ptr(), -1, &mut rect, format | DT_NOPREFIX);
            SelectObject(self.dc, previous);
            DeleteObject(font);
        }
    }
}

impl Painter for GdiPainter {
    fn card(&mut self, width: f64, height: f64, _radius: f64, background: Rgba, border: Rgba) {
        self.background = background;
        let full = RECT {
            left: 0,
            top: 0,
            right: self.px(width),
            bottom: self.px(height),
        };
        // SAFETY: GDI calls on a valid DC; brushes are deleted.
        unsafe {
            let fill = CreateSolidBrush(colorref(background));
            FillRect(self.dc, &full, fill);
            DeleteObject(fill);
            if !self.framed {
                // Without the frame the card has to show where it ends by
                // itself: a white card on a white page has no boundary.
                let edge = CreateSolidBrush(colorref(border.over(background)));
                FrameRect(self.dc, &full, edge);
                DeleteObject(edge);
            }
        }
    }

    fn fill_round_rect(&mut self, rect: Rect, radius: f64, color: Rgba) {
        let r = self.rect(rect);
        let diameter = self.px(radius) * 2;
        // SAFETY: GDI calls on a valid DC; selections are restored and the
        // brush is deleted.
        unsafe {
            let brush = CreateSolidBrush(colorref(color.over(self.background)));
            let previous_brush = SelectObject(self.dc, brush);
            let previous_pen = SelectObject(self.dc, GetStockObject(NULL_PEN));
            // With a null pen GDI stops one pixel short on the right and bottom.
            RoundRect(
                self.dc,
                r.left,
                r.top,
                r.right + 1,
                r.bottom + 1,
                diameter,
                diameter,
            );
            SelectObject(self.dc, previous_pen);
            SelectObject(self.dc, previous_brush);
            DeleteObject(brush);
        }
    }

    fn polyline(&mut self, points: &[(f64, f64)], width: f64, color: Rgba) {
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        // SAFETY: GDI calls on a valid DC; the pen is deselected and deleted.
        unsafe {
            let pen = CreatePen(
                PS_SOLID,
                self.px(width).max(1),
                colorref(color.over(self.background)),
            );
            let previous = SelectObject(self.dc, pen);
            MoveToEx(self.dc, self.px(first.0), self.px(first.1), null_mut());
            let mut from = *first;
            for (index, point) in rest.iter().enumerate() {
                let (mut x, mut y) = (self.px(point.0), self.px(point.1));
                if index == rest.len() - 1 {
                    // LineTo leaves out its end point. Carry the last segment
                    // one pixel further so the line reaches where it should.
                    x += (point.0 - from.0).signum() as i32;
                    y += (point.1 - from.1).signum() as i32;
                }
                LineTo(self.dc, x, y);
                from = *point;
            }
            SelectObject(self.dc, previous);
            DeleteObject(pen);
        }
    }

    fn text(&mut self, text: &str, rect: Rect, font: FontRole, color: Rgba, align: Align) {
        self.draw_text(
            text,
            rect,
            font,
            color,
            horizontal(align) | DT_TOP | DT_WORDBREAK,
        );
    }

    fn text_line(&mut self, text: &str, rect: Rect, font: FontRole, color: Rgba, align: Align) {
        self.draw_text(
            text,
            rect,
            font,
            color,
            horizontal(align) | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
    }
}

fn horizontal(align: Align) -> u32 {
    match align {
        Align::Left => DT_LEFT,
        Align::Center => DT_CENTER,
        Align::Right => DT_RIGHT,
    }
}

/// Take a temporary strong reference to the panel behind `hwnd`, if any.
///
/// # Safety
/// Must be called on the thread that owns `hwnd`.
unsafe fn panel_for(hwnd: HWND) -> Option<Rc<Inner>> {
    // SAFETY: GWLP_USERDATA is either null or a pointer from `Rc::as_ptr`
    // whose Rc is still alive; Drop and WM_NCDESTROY clear it before that
    // stops being true.
    unsafe {
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Inner;
        if pointer.is_null() {
            return None;
        }
        Rc::increment_strong_count(pointer);
        Some(Rc::from_raw(pointer))
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_APP_RUN {
        // Nothing the message carries is read: whoever sent it, all it does
        // is run what this panel's own threads left in its inbox. With no
        // panel behind the window any more, the inbox has been closed and
        // emptied already.
        // SAFETY: called by Windows on the window's own thread.
        let inbox = unsafe { panel_for(hwnd) }.map(|inner| inner.inbox.clone());
        // Only the inbox is held on to while they run, not the panel: one
        // of them may be what takes the card away. Each finds its own
        // controller, or does nothing, and a panic in one must not unwind
        // into the host's message loop or keep the rest from running.
        while let Some(task) = inbox.as_ref().and_then(|inbox| inbox.take()) {
            guard((), task);
        }
        return 0;
    }

    // A panic must never unwind into the host's message loop.
    let handled = guard(None, || {
        // SAFETY: called by Windows on the window's own thread.
        let inner = unsafe { panel_for(hwnd) }?;
        match message {
            WM_PAINT => {
                inner.paint();
                Some(0)
            }
            // The whole client area is painted in WM_PAINT.
            WM_ERASEBKGND => Some(1),
            // Never take activation from the host when clicked.
            WM_MOUSEACTIVATE => Some(MA_NOACTIVATE as LRESULT),
            WM_SETFOCUS => {
                // The card itself never keeps the keyboard. It passes it on
                // to its text box if one is up, and straight back if not.
                inner.note_focus_before(wparam as HWND);
                let edit = inner.edit.get();
                if edit.is_null() {
                    inner.return_keyboard();
                } else {
                    // SAFETY: Win32 call on our own control.
                    unsafe { SetFocus(edit) };
                }
                Some(0)
            }
            WM_COMMAND => {
                // What is in the text box changed. The control redraws only
                // the part that did, which would leave the grey words of an
                // empty box half painted over, or not put them back.
                let edit = inner.edit.get();
                let code = ((wparam >> 16) & 0xFFFF) as u32;
                if !edit.is_null() && lparam as HWND == edit && code == EN_CHANGE {
                    // SAFETY: Win32 calls on our own control.
                    unsafe {
                        if GetWindowTextLengthW(edit) == 0 || inner.placeholder_drawn.get() {
                            InvalidateRect(edit, null(), 1);
                        }
                    }
                } else if code == BN_CLICKED
                    && let Some(hit) = inner.ghost_hit(lparam as HWND)
                {
                    // One of the ways a screen reader presses a button: by
                    // telling the button's parent that it was clicked.
                    inner.soon(move |controller| {
                        controller.press(hit);
                    });
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                inner.track_leave();
                let (x, y) = inner.point(lparam);
                if let Some(controller) = inner.controller() {
                    controller.pointer_moved(x, y);
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                inner.tracking_leave.set(false);
                if let Some(controller) = inner.controller() {
                    controller.pointer_left();
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = inner.point(lparam);
                if let Some(controller) = inner.controller() {
                    controller.pointer_down(x, y);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = inner.point(lparam);
                if let Some(controller) = inner.controller() {
                    controller.pointer_up(x, y);
                }
                Some(0)
            }
            WM_TIMER => {
                inner.fire_timer(wparam);
                Some(0)
            }
            WM_CTLCOLOREDIT => {
                // The text box asks what colours to draw itself in.
                let theme = Theme::for_dark(inner.dark.get());
                let field = theme.field.over(theme.background);
                // SAFETY: GDI calls on the DC Windows handed over. The brush
                // is kept until the box goes or the theme changes.
                unsafe {
                    let dc = wparam as HDC;
                    SetTextColor(dc, colorref(theme.text));
                    SetBkColor(dc, colorref(field));
                    let mut brush = inner.edit_brush.get();
                    if brush.is_null() {
                        brush = CreateSolidBrush(colorref(field));
                        inner.edit_brush.set(brush);
                    }
                    Some(brush as LRESULT)
                }
            }
            WM_DPICHANGED | WM_SETTINGCHANGE => {
                // Scale or theme may have changed: measure and draw again.
                inner.dark.set(system_uses_dark());
                // The text box's brush is in the old theme's colour.
                let brush = inner.edit_brush.replace(null_mut());
                let edit = inner.edit.get();
                // SAFETY: a brush this panel made, and its own control.
                unsafe {
                    if !brush.is_null() {
                        DeleteObject(brush);
                    }
                    if !edit.is_null() {
                        InvalidateRect(edit, null(), 1);
                    }
                }
                if let Some(controller) = inner.controller() {
                    controller.relayout();
                }
                inner.invalidate();
                None
            }
            WM_NCDESTROY => {
                // Windows destroyed the card (usually because the host
                // window closed). Forget the handle so nothing uses it again.
                inner.hwnd.set(null_mut());
                inner.shown.set(false);
                // SAFETY: Win32 call on the window being destroyed.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                // No other thread can reach this one through the window
                // from here on, so none is left to try. What they asked for
                // and nobody got to is not run: there is no card to act on.
                let unrun = inner.inbox.close();
                if let Some(controller) = inner.controller() {
                    controller.host_closed();
                }
                // Let go of last. One of these may hold the last handle to
                // this card, and dropping that takes the controller away.
                drop(unrun);
                None
            }
            _ => None,
        }
    });
    match handled {
        Some(result) => result,
        // SAFETY: the default procedure for our own window class.
        None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// The text box's window procedure, standing in front of the edit control's
/// own. It is installed by `show_text_box` and taken out again before the
/// control is destroyed.
unsafe extern "system" fn edit_proc(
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
    // SAFETY: the value SetWindowLongPtrW gave back for GWLP_WNDPROC is a
    // window procedure or nothing, which is what WNDPROC holds.
    let before = unsafe { std::mem::transmute::<isize, WNDPROC>(inner.edit_proc.get()) };

    // A panic must never unwind into the host's message loop.
    let handled = guard(None, || match message {
        WM_KEYDOWN if wparam == usize::from(VK_RETURN) => {
            inner.soon(|controller| controller.text_submitted());
            Some(0)
        }
        WM_KEYDOWN if wparam == usize::from(VK_ESCAPE) => {
            inner.soon(|controller| controller.text_cancelled());
            Some(0)
        }
        // Tab moves on to the buttons, as it would in a dialog.
        WM_KEYDOWN if wparam == usize::from(VK_TAB) => {
            // SAFETY: Win32 query. A negative state means held down.
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
            inner.focus_step(hwnd, !shift);
            Some(0)
        }
        // The control beeps if it is handed Return, Escape or Tab as a
        // character.
        WM_CHAR if wparam == 0x0D || wparam == 0x1B || wparam == 0x09 => Some(0),
        // A click in the box is the one click that may take the keyboard.
        WM_MOUSEACTIVATE => Some(MA_ACTIVATE as LRESULT),
        WM_LBUTTONDOWN => {
            // SAFETY: Win32 calls on our own windows.
            unsafe {
                let focus = GetFocus();
                if focus != hwnd {
                    inner.note_focus_before(focus);
                    // The card's window is made never to come forward when
                    // clicked, so this click has to ask for it. Windows
                    // allows that of whoever got the last click.
                    let card = inner.hwnd.get();
                    if SetForegroundWindow(card) == 0 {
                        SetActiveWindow(card);
                    }
                    SetFocus(hwnd);
                }
            }
            None
        }
        WM_SETFOCUS => {
            inner.note_focus_before(wparam as HWND);
            if let Some(controller) = inner.controller() {
                controller.text_focus_changed(true);
            }
            None
        }
        WM_KILLFOCUS => {
            if let Some(controller) = inner.controller() {
                controller.text_focus_changed(false);
            }
            None
        }
        WM_PAINT => {
            // SAFETY: Win32 calls on our own control, and its own procedure.
            unsafe {
                let empty = GetWindowTextLengthW(hwnd) == 0;
                if !empty && inner.placeholder_drawn.replace(false) {
                    // The grey words have to go entirely, not only where
                    // the first letters landed.
                    InvalidateRect(hwnd, null(), 1);
                }
                let result = CallWindowProcW(before, hwnd, message, wparam, lparam);
                if empty {
                    inner.draw_placeholder(hwnd);
                }
                Some(result)
            }
        }
        WM_NCDESTROY => {
            // Windows is destroying the card, and this control with it.
            // SAFETY: the control's own procedure, saved when ours went in.
            let result = unsafe { CallWindowProcW(before, hwnd, message, wparam, lparam) };
            inner.edit.set(null_mut());
            inner.edit_proc.set(0);
            inner.free_text_box_things();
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

/// Called (on this thread, from the message loop) whenever a window in this
/// process changes its rectangle.
unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_null() || id_object != OBJID_WINDOW {
        return;
    }
    guard((), || {
        let panels: Vec<Rc<Inner>> = PANELS
            .try_with(|panels| panels.borrow().iter().filter_map(Weak::upgrade).collect())
            .unwrap_or_default();
        for inner in panels {
            if inner.owner == hwnd {
                inner.owner_moved();
            }
        }
    });
}

/// Register the card's window class once and return its name. The name
/// carries the address of this copy's window procedure, so two copies of the
/// crate in one process can never share a class.
fn register_class() -> Vec<u16> {
    let name = wide(&format!("PollBearCard-{:x}", wndproc as *const () as usize));
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        // SAFETY: Win32 class registration with a fully initialised struct.
        unsafe {
            let class = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(null()),
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: name.as_ptr(),
            };
            RegisterClassW(&class);
        }
    });
    name
}

/// The frame's window procedure. The frame is only there to be looked at.
unsafe extern "system" fn frame_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // A click on the frame belongs to whatever is under it.
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_NCDESTROY => {
            // Windows destroyed the frame, with the host. Forget it.
            guard((), || {
                // SAFETY: called by Windows on the window's own thread.
                if let Some(inner) = unsafe { panel_for(hwnd) } {
                    inner.frame.set(null_mut());
                    inner.frame_for.set(None);
                }
                // SAFETY: Win32 call on the window being destroyed.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            });
        }
        _ => {}
    }
    // SAFETY: the default procedure for our own window class.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Register the frame's window class once and return its name. Named like
/// the card's, after this copy's own window procedure.
fn register_frame_class() -> Vec<u16> {
    let name = wide(&format!(
        "PollBearFrame-{:x}",
        frame_proc as *const () as usize
    ));
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        // SAFETY: Win32 class registration with a fully initialised struct.
        unsafe {
            let class = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(frame_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(null()),
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: name.as_ptr(),
            };
            RegisterClassW(&class);
        }
    });
    name
}

/// Make the window that goes around the card, hidden and owned by the host
/// like the card itself. Null if Windows will not make it.
///
/// # Safety
/// `owner` must be a live window of this thread.
unsafe fn make_frame(owner: HWND) -> HWND {
    let class = register_frame_class();
    // SAFETY: Win32 call with a registered class; the result is checked by
    // the caller.
    unsafe {
        CreateWindowExW(
            // Layered, so that its picture can be partly see-through. It
            // lets the pointer through, is never activated, and stays out
            // of the taskbar.
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            owner,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    }
}

/// Give a layered window its picture and put it at `x`, `y` on screen.
/// False if Windows would not take it.
///
/// # Safety
/// `window` must be a live layered window of this thread.
unsafe fn show_picture(window: HWND, x: i32, y: i32, picture: &frame::Frame) -> bool {
    // SAFETY: GDI calls on DCs and a bitmap that are made and released
    // here. The bitmap has four bytes for every pixel of the picture.
    unsafe {
        let screen = GetDC(null_mut());
        let memory = CreateCompatibleDC(screen);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = picture.width;
        // A negative height puts the first row at the top.
        info.bmiHeader.biHeight = -picture.height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(memory, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);

        let mut shown = false;
        let expected = picture.width as usize * picture.height as usize * 4;
        if !bitmap.is_null() && !bits.is_null() && picture.pixels.len() == expected {
            std::ptr::copy_nonoverlapping(picture.pixels.as_ptr(), bits.cast::<u8>(), expected);
            let previous = SelectObject(memory, bitmap);
            let position = POINT { x, y };
            let size = SIZE {
                cx: picture.width,
                cy: picture.height,
            };
            let origin = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            shown = UpdateLayeredWindow(
                window, screen, &position, &size, memory, &origin, 0, &blend, ULW_ALPHA,
            ) != 0;
            SelectObject(memory, previous);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(memory);
        ReleaseDC(null_mut(), screen);
        shown
    }
}

/// Say whether Windows 11 should round this window's corners by itself.
/// Best effort: older versions do not know the question.
///
/// # Safety
/// `hwnd` must be a live window.
unsafe fn set_corner_preference(hwnd: HWND, preference: u32) {
    // SAFETY: Win32 call with a pointer to a value of the size given.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const preference).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
    }
}

/// A colour as red, green and blue bytes, rounded the way `colorref` does,
/// so that the frame and the card agree to the last bit.
fn rgb(c: Rgba) -> [u8; 3] {
    let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [channel(c.0), channel(c.1), channel(c.2)]
}

/// Whether Windows is set to dark mode for apps.
fn system_uses_dark() -> bool {
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value = wide("AppsUseLightTheme");
    let mut data = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: Win32 registry read into a correctly sized buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut data).cast::<c_void>(),
            &mut size,
        )
    };
    status == 0 && data == 0
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn colorref(c: Rgba) -> COLORREF {
    let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    channel(c.0) | channel(c.1) << 8 | channel(c.2) << 16
}

/// Create the Segoe UI font for a role at a screen scale.
///
/// # Safety
/// The caller must delete the returned font.
unsafe fn make_font(role: FontRole, scale: f64) -> HFONT {
    let weight = if role.emphasized() {
        FW_SEMIBOLD
    } else {
        FW_NORMAL
    };
    // SAFETY: the caller deletes the font.
    unsafe { make_font_of(role.size(), weight, scale) }
}

/// Create the font that typed words are set in: the question's size, at
/// ordinary weight.
///
/// # Safety
/// The caller must delete the returned font.
unsafe fn make_text_font(scale: f64) -> HFONT {
    // SAFETY: the caller deletes the font.
    unsafe { make_font_of(layout::QUESTION_FONT, FW_NORMAL, scale) }
}

/// # Safety
/// The caller must delete the returned font.
unsafe fn make_font_of(size: f64, weight: u32, scale: f64) -> HFONT {
    let face = wide("Segoe UI");
    // SAFETY: Win32 call; a negative height asks for character height.
    unsafe {
        CreateFontW(
            -((size * scale).round() as i32),
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

#[cfg(test)]
mod tests {
    //! These make a real card on a real, hidden window, and stand in for
    //! the host's message loop themselves.

    use std::num::NonZeroIsize;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use raw_window_handle::Win32WindowHandle;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };

    use super::*;

    /// A window for a card to belong to, as a host's would be. Never shown,
    /// and destroyed when dropped.
    struct Host(HWND);

    impl Host {
        fn new() -> Self {
            // One of the system's own classes, so there is none to register.
            let class = wide("STATIC");
            // SAFETY: plain Win32 calls; the result is checked.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    400,
                    300,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                )
            };
            assert!(
                !hwnd.is_null(),
                "could not make a window: {}",
                io::Error::last_os_error()
            );
            Self(hwnd)
        }

        fn card(&self) -> Panel {
            let handle = Win32WindowHandle::new(NonZeroIsize::new(self.0 as isize).unwrap());
            Panel::attach(RawWindowHandle::Win32(handle)).expect("a card for the test's window")
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            // SAFETY: a window this test made, on the thread that made it.
            unsafe { DestroyWindow(self.0) };
        }
    }

    /// Hand this thread's messages to their windows, as a host's loop
    /// would, until `done` or until it has plainly taken too long.
    fn pump_until(done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // SAFETY: the usual loop, over this thread's own messages.
            unsafe {
                let mut message: MSG = zeroed();
                while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if done() {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Sets its flag when dropped, to tell a closure that was let go of
    /// from one that is still being held somewhere.
    struct Marker(Arc<AtomicBool>);

    impl Drop for Marker {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_wake_up_nobody_here_sent_runs_nothing() {
        let host = Host::new();
        let panel = host.card();
        let card = panel.0.hwnd.get();

        // What any program on the same desktop can do: send the card its
        // private message, with whatever it likes in it. Each of these was
        // once read as the address of something to run.
        for forged in [0isize, 1, -1, 0x1234_5678] {
            // SAFETY: Win32 calls on the card's own window.
            unsafe {
                assert_eq!(SendMessageW(card, WM_APP_RUN, 0, forged), 0);
                assert_ne!(PostMessageW(card, WM_APP_RUN, forged as usize, forged), 0);
            }
        }
        assert!(pump_until(|| true));

        // And the card still does what its own threads ask of it.
        let ran = Arc::new(AtomicBool::new(false));
        let (ui, flag) = (panel.ui_thread(), ran.clone());
        thread::spawn(move || ui.run(Box::new(move || flag.store(true, Ordering::SeqCst))));
        assert!(
            pump_until(|| ran.load(Ordering::SeqCst)),
            "what another thread asked for should still be run"
        );
    }

    #[test]
    fn what_other_threads_ask_for_runs_here_in_order() {
        let host = Host::new();
        let panel = host.card();
        let ui = panel.ui_thread();
        let here = thread::current().id();
        let seen = Arc::new(Mutex::new(Vec::new()));

        let log = seen.clone();
        thread::spawn(move || {
            for n in 0..20 {
                let log = log.clone();
                ui.run(Box::new(move || {
                    log.lock().unwrap().push((n, thread::current().id()));
                }));
            }
        });

        assert!(
            pump_until(|| seen.lock().unwrap().len() == 20),
            "only {} of 20 were run",
            seen.lock().unwrap().len()
        );
        let seen = seen.lock().unwrap();
        assert!(
            seen.iter().map(|(n, _)| *n).eq(0..20),
            "in the order they were asked for: {seen:?}"
        );
        assert!(
            seen.iter().all(|(_, thread)| *thread == here),
            "and on the UI thread"
        );
    }

    /// Ask for something from another thread once the card is gone, and
    /// say whether it was run and whether it was let go of.
    fn ask_after(ui: UiThread) -> (bool, bool) {
        let ran = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let (flag, marker) = (ran.clone(), Marker(dropped.clone()));
        thread::spawn(move || {
            ui.run(Box::new(move || {
                let _held = &marker;
                flag.store(true, Ordering::SeqCst);
            }));
        })
        .join()
        .unwrap();
        pump_until(|| true);
        (ran.load(Ordering::SeqCst), dropped.load(Ordering::SeqCst))
    }

    #[test]
    fn nothing_is_run_for_a_card_that_has_been_taken_away() {
        let host = Host::new();
        let panel = host.card();
        let ui = panel.ui_thread();
        drop(panel);
        assert_eq!(ask_after(ui), (false, true), "(run, let go of)");
    }

    #[test]
    fn nothing_is_run_once_the_host_window_has_closed() {
        let host = Host::new();
        let panel = host.card();
        let ui = panel.ui_thread();
        // Windows destroys the card along with the window that owns it.
        drop(host);
        assert!(panel.0.hwnd.get().is_null(), "the card should be gone");
        assert_eq!(ask_after(ui), (false, true), "(run, let go of)");
    }

    #[test]
    fn what_was_waiting_when_the_window_closed_is_let_go_of() {
        let host = Host::new();
        let panel = host.card();
        let ui = panel.ui_thread();
        let ran = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let (flag, marker) = (ran.clone(), Marker(dropped.clone()));
        // Asked for, but the window closes before the loop gets to it.
        thread::spawn(move || {
            ui.run(Box::new(move || {
                let _held = &marker;
                flag.store(true, Ordering::SeqCst);
            }));
        })
        .join()
        .unwrap();
        drop(host);
        pump_until(|| true);
        assert!(!ran.load(Ordering::SeqCst), "there is no card to act on");
        assert!(
            dropped.load(Ordering::SeqCst),
            "and it is not kept for ever"
        );
    }
}
