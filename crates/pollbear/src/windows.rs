//! Windows panel.
//!
//! An owned, non-activating popup window. Windows keeps an owned popup above
//! its owner, hides it while the owner is minimised and destroys it with the
//! owner, but it does not move it. A WinEvent hook re-pins the card whenever
//! the owner's rectangle changes; the hook is out-of-context, so the host's
//! own window procedure is never touched.
//!
//! Drawing is plain GDI for the spike: it is the smallest thing that puts the
//! card on screen. Direct2D and DirectWrite replace it in Phase 1.
//!
//! This file compiles on every target but has only been run where the
//! self-test report says so; see the README.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::mem::zeroed;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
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
    FrameRect, GetDC, GetMonitorInfoW, GetStockObject, HDC, HFONT, InvalidateRect, LineTo,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, MoveToEx, NULL_PEN, PAINTSTRUCT,
    PS_SOLID, ReleaseDC, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT,
    SendInput, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CreateWindowExW, DefWindowProcW, DestroyWindow, EVENT_OBJECT_LOCATIONCHANGE,
    GA_ROOT, GW_OWNER, GWLP_USERDATA, GetAncestor, GetClassNameW, GetClientRect,
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    IDC_ARROW, IsWindow, IsWindowVisible, KillTimer, LoadCursorW, MA_NOACTIVATE, OBJID_WINDOW,
    PostMessageW, RegisterClassW, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetCursorPos,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINEVENT_OUTOFCONTEXT, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY,
    WM_PAINT, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    WindowFromPoint,
};

use crate::layout::{self, Hit, Layout, Phase, Rect};
use crate::theme::{Rgba, Theme};
use crate::{Card, Error, Event, Snapshot};

/// How long the thank-you stays up before the card removes itself.
const THANKS_MS: u64 = 1200;

// From dwmapi.h. Rounded corners exist on Windows 11 and later; on Windows 10
// the call fails and the card stays square.
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;

// From winuser.h. The bindings file this under the common-controls feature,
// which is not worth enabling for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;

thread_local! {
    /// Panels living on this UI thread, so the WinEvent callback (which
    /// carries no user data) can find the one whose owner moved.
    static PANELS: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) };
}

struct State {
    card: Option<Card>,
    layout: Layout,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    on_event: Option<Box<dyn FnMut(Event)>>,
}

struct Inner {
    /// The card's own window. Null once Windows has destroyed it.
    hwnd: Cell<HWND>,
    /// The host's top-level window.
    owner: HWND,
    state: RefCell<State>,
    visible: Cell<bool>,
    /// Bumped on every show and hide, so a stale timer can tell it is stale.
    generation: Cell<u64>,
    hook: Cell<HWINEVENTHOOK>,
    timers: RefCell<HashMap<usize, Box<dyn FnOnce()>>>,
    next_timer: Cell<usize>,
    tracking_leave: Cell<bool>,
    /// Whether the system is rounding the window's corners for us.
    rounded: Cell<bool>,
    /// The DPI scale the current layout was measured at.
    measured_scale: Cell<f64>,
}

#[derive(Clone)]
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

            let preference = DWMWCP_ROUND;
            let result = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const preference).cast::<c_void>(),
                size_of::<u32>() as u32,
            );

            let inner = Rc::new(Inner {
                hwnd: Cell::new(hwnd),
                owner,
                state: RefCell::new(State {
                    card: None,
                    layout: Layout::default(),
                    hover: None,
                    pressed: None,
                    on_event: None,
                }),
                visible: Cell::new(false),
                generation: Cell::new(0),
                hook: Cell::new(null_mut()),
                timers: RefCell::new(HashMap::new()),
                next_timer: Cell::new(1),
                tracking_leave: Cell::new(false),
                rounded: Cell::new(result == 0),
                measured_scale: Cell::new(1.0),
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

    pub(crate) fn show(&self, card: Card, on_event: Box<dyn FnMut(Event)>) {
        self.0.show(card, on_event);
    }

    pub(crate) fn hide(&self) {
        self.0.hide();
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.0.visible.get()
    }

    /// Run `f` once on the UI thread after `ms` milliseconds.
    pub(crate) fn after(&self, ms: u64, f: Box<dyn FnOnce()>) {
        self.0.after(ms, f);
    }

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

    /// Click the card with real input: move the cursor over the control and
    /// send a button press through the system input queue, so activation
    /// rules apply exactly as they do for a person.
    ///
    /// If another window covers that point a real click would land on it
    /// instead, so the mouse messages are posted straight to the card. The
    /// same happens if the system refuses injected input. Returns a note on
    /// which path was taken.
    pub(crate) fn debug_click(&self, hit: Hit) -> Option<String> {
        let inner = &self.0;
        let hwnd = inner.hwnd.get();
        let rect = inner.state.borrow().layout.rect_of(hit)?;
        let scale = inner.scale();
        let (cx, cy) = rect.center();
        let (x, y) = ((cx * scale).round() as i32, (cy * scale).round() as i32);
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

impl Inner {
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

    fn measure(&self, card: &Card, phase: Phase) -> Layout {
        let scale = self.scale();
        self.measured_scale.set(scale);
        let hwnd = self.hwnd.get();
        layout::compute(card, phase, &|text, max_width| {
            // SAFETY: GDI calls on a DC we get and release here.
            unsafe {
                let dc = GetDC(hwnd);
                let font = make_font(layout::QUESTION_FONT * scale, FW_SEMIBOLD as i32);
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
        })
    }

    fn show(self: &Rc<Self>, card: Card, on_event: Box<dyn FnMut(Event)>) {
        self.generation.set(self.generation.get() + 1);
        let layout = self.measure(&card, Phase::Question);
        {
            let mut state = self.state.borrow_mut();
            state.card = Some(card);
            state.layout = layout;
            state.hover = None;
            state.pressed = None;
            state.on_event = Some(on_event);
        }
        self.present();
    }

    /// Size, place and draw the card without activating it.
    fn present(&self) {
        let hwnd = self.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        self.reposition();
        // SAFETY: Win32 calls on our own window.
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            InvalidateRect(hwnd, null(), 0);
        }
        self.visible.set(true);
    }

    /// Pin the card to the bottom-right corner of the owner's client area.
    fn reposition(&self) {
        let hwnd = self.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        let scale = self.scale();
        if (scale - self.measured_scale.get()).abs() > f64::EPSILON {
            // The owner moved to a monitor with a different scale.
            self.remeasure();
        }
        let (width, height) = {
            let state = self.state.borrow();
            (
                (state.layout.width * scale).round() as i32,
                (state.layout.height * scale).round() as i32,
            )
        };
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

    fn remeasure(&self) {
        let layout = {
            let state = self.state.borrow();
            state
                .card
                .as_ref()
                .map(|card| self.measure(card, state.layout.phase))
        };
        if let Some(layout) = layout {
            self.state.borrow_mut().layout = layout;
        }
    }

    /// Something about the screen changed (scale, theme): lay out and draw again.
    fn refresh(&self) {
        self.remeasure();
        if self.visible.get() {
            self.reposition();
            self.invalidate();
        }
    }

    fn invalidate(&self) {
        let hwnd = self.hwnd.get();
        if !hwnd.is_null() {
            // SAFETY: Win32 call on our own window.
            unsafe { InvalidateRect(hwnd, null(), 0) };
        }
    }

    fn hide(&self) {
        self.generation.set(self.generation.get() + 1);
        {
            let mut state = self.state.borrow_mut();
            state.hover = None;
            state.pressed = None;
        }
        if self.visible.replace(false) {
            let hwnd = self.hwnd.get();
            if !hwnd.is_null() {
                // SAFETY: Win32 call on our own window.
                unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        }
    }

    /// The person clicked something on the card.
    fn activate(self: &Rc<Self>, hit: Hit) {
        match hit {
            Hit::Close => {
                self.hide();
                self.emit(Event::Dismissed);
            }
            Hit::Option(index) => {
                let (label, thanks) = {
                    let state = self.state.borrow();
                    let Some(card) = state.card.as_ref() else {
                        return;
                    };
                    let Some(label) = card.options.get(index).cloned() else {
                        return;
                    };
                    (label, self.measure(card, Phase::Thanks))
                };
                {
                    let mut state = self.state.borrow_mut();
                    state.layout = thanks;
                    state.hover = None;
                    state.pressed = None;
                }
                self.present();

                // Schedule the hide before calling out, so a callback that
                // shows another card is not cut short by this timer.
                let generation = self.generation.get();
                let weak = Rc::downgrade(self);
                self.after(
                    THANKS_MS,
                    Box::new(move || {
                        if let Some(inner) = weak.upgrade()
                            && inner.generation.get() == generation
                        {
                            inner.hide();
                        }
                    }),
                );
                self.emit(Event::Answered { index, label });
            }
        }
    }

    /// Call the host's callback without holding a borrow, so it may call back
    /// into `show` or `hide`.
    fn emit(&self, event: Event) {
        let callback = self.state.borrow_mut().on_event.take();
        if let Some(mut callback) = callback {
            callback(event);
            let mut state = self.state.borrow_mut();
            if state.on_event.is_none() {
                state.on_event = Some(callback);
            }
        }
    }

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

    fn hit_at(&self, lparam: LPARAM) -> Option<Hit> {
        let x = f64::from((lparam & 0xFFFF) as u16 as i16);
        let y = f64::from(((lparam >> 16) & 0xFFFF) as u16 as i16);
        let scale = self.scale();
        self.state.borrow().layout.hit_test(x / scale, y / scale)
    }

    fn set_hover(&self, hover: Option<Hit>) {
        let changed = {
            let mut state = self.state.borrow_mut();
            let changed = state.hover != hover;
            state.hover = hover;
            changed
        };
        if changed {
            self.invalidate();
        }
    }

    fn on_mouse_move(&self, lparam: LPARAM) {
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
        self.set_hover(self.hit_at(lparam));
    }

    fn on_mouse_leave(&self) {
        self.tracking_leave.set(false);
        self.set_hover(None);
    }

    fn on_button_down(&self, lparam: LPARAM) {
        let hit = self.hit_at(lparam);
        self.state.borrow_mut().pressed = hit;
        self.invalidate();
    }

    fn on_button_up(self: &Rc<Self>, lparam: LPARAM) {
        let hit = self.hit_at(lparam);
        let pressed = self.state.borrow_mut().pressed.take();
        self.invalidate();
        // A click counts only if it ends on the control it started on.
        if let Some(hit) = hit.filter(|h| Some(*h) == pressed) {
            self.activate(hit);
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
            self.draw(buffer_dc, width, height);
            BitBlt(dc, 0, 0, width, height, buffer_dc, 0, 0, SRCCOPY);
            SelectObject(buffer_dc, previous);
            DeleteObject(bitmap);
            DeleteDC(buffer_dc);
            EndPaint(hwnd, &ps);
        }
    }

    /// Draw the card into `dc`.
    ///
    /// # Safety
    /// `dc` must be a valid device context.
    unsafe fn draw(&self, dc: HDC, width: i32, height: i32) {
        let state = self.state.borrow();
        let theme = Theme::for_dark(system_uses_dark());
        let scale = self.scale();
        let background = theme.background;
        let px = |v: f64| (v * scale).round() as i32;
        let to_rect = |r: Rect| RECT {
            left: px(r.x),
            top: px(r.y),
            right: px(r.x + r.w),
            bottom: px(r.y + r.h),
        };

        // SAFETY: GDI calls on a valid DC; every object created is deleted.
        unsafe {
            let full = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            fill_rect(dc, full, background);
            if !self.rounded.get() {
                // No system-drawn rounded border (Windows 10): draw a hairline.
                let brush = CreateSolidBrush(colorref(theme.border.over(background)));
                FrameRect(dc, &full, brush);
                DeleteObject(brush);
            }

            let Some(card) = state.card.as_ref() else {
                return;
            };
            let layout = &state.layout;
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, colorref(theme.text));

            let question_font = make_font(layout::QUESTION_FONT * scale, FW_SEMIBOLD as i32);
            let previous_font = SelectObject(dc, question_font);

            if layout.phase == Phase::Thanks {
                let mid = layout.thanks.y + layout.thanks.h / 2.0;
                let left = layout.thanks.x;
                let pen = CreatePen(PS_SOLID, px(1.8).max(1), colorref(theme.success));
                let previous_pen = SelectObject(dc, pen);
                MoveToEx(dc, px(left + 1.0), px(mid + 0.5), null_mut());
                LineTo(dc, px(left + 5.5), px(mid + 5.0));
                LineTo(dc, px(left + 13.5), px(mid - 4.5));
                SelectObject(dc, previous_pen);
                DeleteObject(pen);

                let mut rect = to_rect(Rect {
                    x: left + 23.0,
                    y: layout.thanks.y,
                    w: layout.thanks.w - 23.0,
                    h: layout.thanks.h,
                });
                let text = wide("Thanks");
                DrawTextW(
                    dc,
                    text.as_ptr(),
                    -1,
                    &mut rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                SelectObject(dc, previous_font);
                DeleteObject(question_font);
                return;
            }

            let mut rect = to_rect(layout.question);
            let text = wide(&card.question);
            DrawTextW(
                dc,
                text.as_ptr(),
                -1,
                &mut rect,
                DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX,
            );

            // Close button: a hover wash and a small cross.
            let close = layout.close;
            if state.pressed == Some(Hit::Close) {
                fill_round(
                    dc,
                    to_rect(close),
                    px(5.0),
                    theme.button_pressed.over(background),
                );
            } else if state.hover == Some(Hit::Close) {
                fill_round(
                    dc,
                    to_rect(close),
                    px(5.0),
                    theme.button_hover.over(background),
                );
            }
            let (cx, cy) = close.center();
            let pen = CreatePen(PS_SOLID, px(1.4).max(1), colorref(theme.muted));
            let previous_pen = SelectObject(dc, pen);
            // LineTo stops one pixel short of its end point, hence the +1.
            MoveToEx(dc, px(cx - 3.5), px(cy - 3.5), null_mut());
            LineTo(dc, px(cx + 3.5) + 1, px(cy + 3.5) + 1);
            MoveToEx(dc, px(cx + 3.5), px(cy - 3.5), null_mut());
            LineTo(dc, px(cx - 3.5) - 1, px(cy + 3.5) + 1);
            SelectObject(dc, previous_pen);
            DeleteObject(pen);

            let label_font = make_font(layout::LABEL_FONT * scale, FW_NORMAL as i32);
            SelectObject(dc, label_font);
            for (index, option) in layout.options.iter().enumerate() {
                let hit = Some(Hit::Option(index));
                let fill = if state.pressed == hit {
                    theme.button_pressed
                } else if state.hover == hit {
                    theme.button_hover
                } else {
                    theme.button
                };
                fill_round(
                    dc,
                    to_rect(*option),
                    px(layout::BUTTON_RADIUS),
                    fill.over(background),
                );
                if let Some(label) = card.options.get(index) {
                    let mut rect = to_rect(*option);
                    let text = wide(label);
                    DrawTextW(
                        dc,
                        text.as_ptr(),
                        -1,
                        &mut rect,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                    );
                }
            }

            SelectObject(dc, previous_font);
            DeleteObject(question_font);
            DeleteObject(label_font);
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
    // A panic must never unwind into the host's message loop.
    let handled = catch_unwind(AssertUnwindSafe(|| {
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
                inner.on_mouse_move(lparam);
                Some(0)
            }
            WM_MOUSELEAVE => {
                inner.on_mouse_leave();
                Some(0)
            }
            WM_LBUTTONDOWN => {
                inner.on_button_down(lparam);
                Some(0)
            }
            WM_LBUTTONUP => {
                inner.on_button_up(lparam);
                Some(0)
            }
            WM_TIMER => {
                inner.fire_timer(wparam);
                Some(0)
            }
            WM_DPICHANGED | WM_SETTINGCHANGE => {
                inner.refresh();
                None
            }
            WM_NCDESTROY => {
                // Windows destroyed the card (usually because the host
                // window closed). Forget the handle so nothing uses it again.
                inner.hwnd.set(null_mut());
                inner.visible.set(false);
                // SAFETY: Win32 call on the window being destroyed.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                None
            }
            _ => None,
        }
    }));
    match handled {
        Ok(Some(result)) => result,
        // SAFETY: the default procedure for our own window class.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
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
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let panels: Vec<Rc<Inner>> = PANELS
            .try_with(|panels| panels.borrow().iter().filter_map(Weak::upgrade).collect())
            .unwrap_or_default();
        for inner in panels {
            if inner.owner == hwnd && inner.visible.get() {
                inner.reposition();
            }
        }
    }));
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

/// The window class of `hwnd`, for diagnostics.
fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: Win32 call writing at most `buffer.len()` UTF-16 units.
    let length = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rect4(r: RECT) -> [f64; 4] {
    [
        f64::from(r.left),
        f64::from(r.top),
        f64::from(r.right - r.left),
        f64::from(r.bottom - r.top),
    ]
}

fn colorref(c: Rgba) -> COLORREF {
    let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    channel(c.0) | channel(c.1) << 8 | channel(c.2) << 16
}

/// Create a Segoe UI font `pixels` tall.
///
/// # Safety
/// The caller must delete the returned font.
unsafe fn make_font(pixels: f64, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    // SAFETY: Win32 call; a negative height asks for character height.
    unsafe {
        CreateFontW(
            -(pixels.round() as i32),
            0,
            0,
            0,
            weight,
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

/// # Safety
/// `dc` must be a valid device context.
unsafe fn fill_rect(dc: HDC, rect: RECT, color: Rgba) {
    // SAFETY: GDI calls on a valid DC; the brush is deleted.
    unsafe {
        let brush = CreateSolidBrush(colorref(color));
        FillRect(dc, &rect, brush);
        DeleteObject(brush);
    }
}

/// # Safety
/// `dc` must be a valid device context.
unsafe fn fill_round(dc: HDC, rect: RECT, radius: i32, color: Rgba) {
    // SAFETY: GDI calls on a valid DC; selections are restored and the brush
    // is deleted.
    unsafe {
        let brush = CreateSolidBrush(colorref(color));
        let previous_brush = SelectObject(dc, brush);
        let previous_pen = SelectObject(dc, GetStockObject(NULL_PEN));
        // With a null pen GDI stops one pixel short on the right and bottom.
        RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right + 1,
            rect.bottom + 1,
            radius * 2,
            radius * 2,
        );
        SelectObject(dc, previous_pen);
        SelectObject(dc, previous_brush);
        DeleteObject(brush);
    }
}
