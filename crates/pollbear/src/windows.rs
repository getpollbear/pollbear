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
//! Drawing is plain GDI for now: it is the smallest thing that puts the card
//! on screen. The card draws its own hairline edge, because Windows only
//! rounds and shadows a window when it has a GPU to do it with.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::rc::{Rc, Weak};
use std::sync::Once;

use raw_window_handle::RawWindowHandle;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, ClientToScreen, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET, DT_CALCRECT,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_TOP, DT_VCENTER,
    DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, EndPaint, FW_NORMAL, FW_SEMIBOLD, FillRect,
    FrameRect, GetDC, GetStockObject, HDC, HFONT, InvalidateRect, LineTo, MoveToEx, NULL_PEN,
    PAINTSTRUCT, PS_SOLID, ReleaseDC, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CreateWindowExW, DefWindowProcW, DestroyWindow, EVENT_OBJECT_LOCATIONCHANGE,
    GA_ROOT, GWLP_USERDATA, GetAncestor, GetClientRect, GetWindowLongPtrW,
    GetWindowThreadProcessId, IDC_ARROW, IsWindow, KillTimer, LoadCursorW, MA_NOACTIVATE,
    OBJID_WINDOW, PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_NOZORDER, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WINEVENT_OUTOFCONTEXT, WM_APP, WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::Error;
use crate::controller::{Controller, Surface};
use crate::guard::guard;
use crate::layout::{self, Rect};
use crate::paint::{Align, FontRole, Painter};
use crate::theme::Rgba;

#[cfg(feature = "selftest")]
#[path = "windows_selftest.rs"]
mod selftest_hooks;

// From dwmapi.h. Asks Windows 11 to round the window's corners. It does so
// only when it is compositing with a GPU; otherwise the card stays square.
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;

// From winuser.h. The bindings file this under the common-controls feature,
// which is not worth enabling for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Private message: `lparam` is a leaked `Box<Box<dyn FnOnce() + Send>>` to
/// run on this thread. This is how other threads reach the UI thread.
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

            // Best effort; the result does not matter, because the card draws
            // its own edge either way.
            let preference = DWMWCP_ROUND;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const preference).cast::<c_void>(),
                size_of::<u32>() as u32,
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
            });

            // The window procedure finds its panel through this pointer. It
            // is cleared before the panel is freed (see Drop and WM_NCDESTROY).
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&inner) as isize);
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

    fn present(&self, width: f64, height: f64) {
        let inner = &self.0;
        let hwnd = inner.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        inner.size.set((width, height));
        inner.shown.set(true);
        inner.pin();
        // SAFETY: Win32 calls on our own window.
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            InvalidateRect(hwnd, null(), 0);
        }
    }

    fn dismiss(&self) {
        let inner = &self.0;
        inner.shown.set(false);
        let hwnd = inner.hwnd.get();
        if !hwnd.is_null() {
            // SAFETY: Win32 call on our own window.
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }

    fn redraw(&self) {
        self.0.invalidate();
    }

    fn after(&self, ms: u64, f: Box<dyn FnOnce()>) {
        let inner = &self.0;
        let hwnd = inner.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        let id = inner.next_timer.get();
        inner.next_timer.set(id + 1);
        inner.timers.borrow_mut().insert(id, f);
        // SAFETY: Win32 call on our own window; the timer is delivered as
        // WM_TIMER to `wndproc`.
        unsafe { SetTimer(hwnd, id, ms.min(u64::from(u32::MAX)) as u32, None) };
    }
}

impl Inner {
    fn controller(&self) -> Option<Rc<Controller>> {
        self.controller.borrow().upgrade()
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
        // SAFETY: Win32 call on our own window.
        unsafe {
            SetWindowPos(
                hwnd,
                null_mut(),
                corner.right - margin - width,
                corner.bottom - margin - height,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
        }
    }

    fn invalidate(&self) {
        let hwnd = self.hwnd.get();
        if !hwnd.is_null() {
            // SAFETY: Win32 call on our own window.
            unsafe { InvalidateRect(hwnd, null(), 0) };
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
                };
                controller.paint(self.dark.get(), &mut painter);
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
        // SAFETY: Win32 calls on handles this panel created.
        unsafe {
            let hook = self.hook.get();
            if !hook.is_null() {
                UnhookWinEvent(hook);
            }
            let hwnd = self.hwnd.get();
            if !hwnd.is_null() {
                // Clear the back-pointer first: DestroyWindow sends messages.
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DestroyWindow(hwnd);
            }
        }
        // The thread-local may already be gone during thread teardown.
        let _ = PANELS.try_with(|panels| panels.borrow_mut().retain(|p| p.strong_count() > 0));
    }
}

/// Runs closures on the UI thread, from any thread, by posting them to the
/// card's own window.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UiThread {
    /// The card's window, as an integer so this type is `Send`.
    hwnd: isize,
    thread: u32,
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
        let boxed = Box::into_raw(Box::new(f));
        // SAFETY: on success `wndproc` takes ownership of `boxed` when it
        // handles WM_APP_RUN.
        let posted = unsafe { PostMessageW(self.hwnd as HWND, WM_APP_RUN, 0, boxed as LPARAM) };
        if posted == 0 {
            // The window is gone, so there is no card left to act on.
            // SAFETY: the message was not queued, so we still own the box.
            drop(unsafe { Box::from_raw(boxed) });
        }
    }
}

/// Carries out the controller's drawing calls with GDI, scaling layout units
/// to pixels. GDI cannot blend, so translucent colours are flattened onto
/// the card's background.
struct GdiPainter {
    dc: HDC,
    scale: f64,
    background: Rgba,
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
            // Always draw the edge. Windows adds its own rounded border and
            // shadow only when it composites with a GPU, and without either
            // a white card on a white page has no visible boundary.
            let edge = CreateSolidBrush(colorref(border.over(background)));
            FrameRect(self.dc, &full, edge);
            DeleteObject(edge);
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
        // Take the closure whatever state the panel is in, so it is never
        // leaked. It finds its own controller, or does nothing.
        // SAFETY: `lparam` is the box leaked by `UiThread::run`, delivered
        // exactly once.
        let f = unsafe { Box::from_raw(lparam as *mut Box<dyn FnOnce() + Send>) };
        guard((), *f);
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
            WM_DPICHANGED | WM_SETTINGCHANGE => {
                // Scale or theme may have changed: measure and draw again.
                inner.dark.set(system_uses_dark());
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
                if let Some(controller) = inner.controller() {
                    controller.host_closed();
                }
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
                style: CS_DROPSHADOW,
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
    let face = wide("Segoe UI");
    let weight = if role.emphasized() {
        FW_SEMIBOLD
    } else {
        FW_NORMAL
    };
    // SAFETY: Win32 call; a negative height asks for character height.
    unsafe {
        CreateFontW(
            -((role.size() * scale).round() as i32),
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
