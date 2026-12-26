//! The flyout that opens from the tray icon: what the theme is doing, the day at
//! a glance, two quick overrides, and the everyday switches.
//!
//! It is a borderless popup that closes the moment it loses the foreground, the
//! way the notification area's own flyouts do. Choosing something tells the
//! main window through a posted message, so the flyout never touches Twilight's
//! state itself.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromRect, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON,
    VK_RBUTTON, VK_RETURN, VK_SPACE, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, KillTimer, LoadCursorW, PostMessageW, RegisterClassW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    CREATESTRUCTW, CS_DROPSHADOW, GWLP_USERDATA, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    SWP_NOACTIVATE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CREATE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT,
    WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use twilight::schedule::SECS_PER_DAY;

use super::ui::{self, Align, Canvas, Font, Palette, Rect, BOLD, REGULAR, SEMIBOLD, WM_MOUSELEAVE};
use super::win32::{self, to_wide};

const CLASS_NAME: &str = "TwilightFlyout";

/// Posted to the owner when something is chosen, with the `Command` in `wparam`.
pub const WM_FLYOUT_COMMAND: u32 = WM_APP + 2;

/// A click on the tray icon that lands this soon after the flyout closed is the
/// same click that closed it, and should not open it again.
const REOPEN_GUARD_MS: u64 = 300;

/// How often the flyout checks for a click elsewhere while it does not have
/// the focus (see `watch`).
const WATCH_TIMER: usize = 1;
const WATCH_MS: u32 = 50;

/// The gap between the flyout and the taskbar.
const GAP: i32 = 12;

const WIDTH: f32 = 360.0;
const HEIGHT: f32 = 411.0;
const PAD: f32 = 16.0;

/// Something chosen in the flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Turn automatic switching on or off.
    Toggle,
    /// Add or remove the "start with Windows" entry.
    ToggleAutostart,
    /// Open the settings window.
    Settings,
    /// Exit.
    Quit,
    /// Switch to the other phase until the next scheduled change.
    ForNow,
    /// Keep the current phase through the next scheduled change.
    SkipNext,
    /// Drop an override and go back to the schedule.
    Resume,
}

impl Command {
    fn id(self) -> usize {
        match self {
            Command::Toggle => 1,
            Command::ToggleAutostart => 2,
            Command::Settings => 3,
            Command::Quit => 4,
            Command::ForNow => 5,
            Command::SkipNext => 6,
            Command::Resume => 7,
        }
    }

    pub fn from_id(id: usize) -> Option<Command> {
        Some(match id {
            1 => Command::Toggle,
            2 => Command::ToggleAutostart,
            3 => Command::Settings,
            4 => Command::Quit,
            5 => Command::ForNow,
            6 => Command::SkipNext,
            7 => Command::Resume,
            _ => return None,
        })
    }
}

/// One of the two quick actions.
#[derive(Clone, Debug)]
pub struct Action {
    pub command: Command,
    pub title: String,
    pub detail: String,
    pub enabled: bool,
}

/// Everything the flyout shows, worked out by the main window.
#[derive(Clone, Debug)]
pub struct Model {
    /// Drawn dark, which follows the Windows (taskbar) theme.
    pub dark: bool,
    /// Whether light mode is what is in force.
    pub light_now: bool,
    pub title: String,
    pub detail: String,
    pub light_at: i64,
    pub dark_at: i64,
    pub enabled: bool,
    pub autostart: bool,
    pub actions: [Action; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Settings,
    Action(usize),
    Automatic,
    Startup,
    OpenSettings,
    Quit,
}

struct State {
    owner: HWND,
    model: Model,
    hover: Option<Target>,
    pressed: Option<Target>,
    focus: Option<Target>,
}

static REGISTERED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static OPEN: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    static CLOSED_AT: Cell<u64> = const { Cell::new(0) };
}

/// Whether the flyout has only just closed, so a click on the icon should leave
/// it closed rather than open it again.
pub fn just_closed() -> bool {
    let closed = CLOSED_AT.with(Cell::get);
    closed != 0 && unsafe { GetTickCount64() }.saturating_sub(closed) < REOPEN_GUARD_MS
}

pub fn is_open() -> bool {
    !OPEN.with(Cell::get).is_null()
}

pub fn close() {
    let open = OPEN.with(Cell::get);
    if !open.is_null() {
        unsafe { DestroyWindow(open) };
    }
}

/// Replaces what an open flyout shows, after something in it was changed.
pub fn update(model: Model) {
    let open = OPEN.with(Cell::get);
    if let Some(state) = state_of(open) {
        state.model = model;
        invalidate(open);
    }
}

/// Opens the flyout next to `anchor`, the tray icon's rectangle on screen.
pub fn show(owner: HWND, anchor: Option<RECT>, model: Model) {
    close();
    register_class();

    let state = Box::into_raw(Box::new(State {
        owner,
        model,
        hover: None,
        pressed: None,
        focus: None,
    }));

    // Created at the anchor first, so it takes that monitor's DPI before it is
    // given its real size and place.
    let anchor = anchor.unwrap_or_else(cursor_rect);
    let class = to_wide(CLASS_NAME);
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            anchor.left,
            anchor.top,
            1,
            1,
            owner,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            state as *const c_void,
        )
    };
    if window.is_null() {
        unsafe { drop(Box::from_raw(state)) };
        return;
    }
    OPEN.with(|open| open.set(window));

    let scale = unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0;
    let width = (WIDTH * scale).round() as i32;
    let height = (HEIGHT * scale).round() as i32;
    let (x, y) = place(&anchor, width, height);

    ui::round_corners(window);
    unsafe {
        SetWindowPos(window, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus(window);
    }
}

/// Closes the flyout when the user clicks somewhere else.
///
/// Losing the focus does that on its own, but Windows does not always hand the
/// focus over when the flyout opens, and then there is no focus to lose. So
/// until the flyout has it, a press of any mouse button outside the flyout is
/// taken as the same thing.
fn watch(window: HWND) {
    if unsafe { GetForegroundWindow() } == window {
        return;
    }
    let pressed = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        .any(|&button| unsafe { GetAsyncKeyState(button as i32) } < 0);
    if !pressed {
        return;
    }
    let mut point = POINT { x: 0, y: 0 };
    let mut frame: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        GetCursorPos(&mut point);
        GetWindowRect(window, &mut frame);
    }
    let inside = point.x >= frame.left
        && point.x < frame.right
        && point.y >= frame.top
        && point.y < frame.bottom;
    if !inside {
        unsafe { DestroyWindow(window) };
    }
}

fn cursor_rect() -> RECT {
    let mut point = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut point) };
    RECT {
        left: point.x,
        top: point.y,
        right: point.x + 1,
        bottom: point.y + 1,
    }
}

/// Where a flyout of the given size goes: beside the taskbar, as close to the
/// icon as the work area allows, whichever edge the taskbar is on.
fn place(anchor: &RECT, width: i32, height: i32) -> (i32, i32) {
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let monitor = unsafe { MonitorFromRect(anchor, MONITOR_DEFAULTTONEAREST) };
    let monitor = if monitor.is_null() {
        unsafe {
            MonitorFromPoint(
                POINT {
                    x: anchor.left,
                    y: anchor.top,
                },
                MONITOR_DEFAULTTONEAREST,
            )
        }
    } else {
        monitor
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) };
    position(anchor, &info.rcWork, width, height)
}

fn position(anchor: &RECT, work: &RECT, width: i32, height: i32) -> (i32, i32) {
    let centre_x = (anchor.left + anchor.right) / 2;
    let centre_y = (anchor.top + anchor.bottom) / 2;
    let clamp_x = |x: i32| x.clamp(work.left + GAP, (work.right - width - GAP).max(work.left));
    let clamp_y = |y: i32| y.clamp(work.top + GAP, (work.bottom - height - GAP).max(work.top));

    if anchor.top >= work.bottom - 1 {
        // Taskbar along the bottom, the usual case.
        (clamp_x(centre_x - width / 2), work.bottom - height - GAP)
    } else if anchor.bottom <= work.top + 1 {
        (clamp_x(centre_x - width / 2), work.top + GAP)
    } else if anchor.left >= work.right - 1 {
        (work.right - width - GAP, clamp_y(centre_y - height / 2))
    } else if anchor.right <= work.left + 1 {
        (work.left + GAP, clamp_y(centre_y - height / 2))
    } else {
        // The icon is inside the work area (an overflow panel, say): open just
        // above it.
        (
            clamp_x(centre_x - width / 2),
            clamp_y(anchor.top - height - GAP),
        )
    }
}

fn register_class() {
    if REGISTERED.load(Ordering::Relaxed) {
        return;
    }
    let class = to_wide(CLASS_NAME);
    let window_class = WNDCLASSW {
        style: CS_DROPSHADOW,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
        hIcon: std::ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    if unsafe { RegisterClassW(&window_class) } != 0 {
        REGISTERED.store(true, Ordering::Relaxed);
    }
}

fn state_of(window: HWND) -> Option<&'static mut State> {
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *mut State;
    unsafe { state.as_mut() }
}

fn invalidate(window: HWND) {
    unsafe { InvalidateRect(window, std::ptr::null(), 0) };
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => {
            let create = lparam as *const CREATESTRUCTW;
            if !create.is_null() {
                SetWindowLongPtrW(window, GWLP_USERDATA, (*create).lpCreateParams as isize);
            }
            SetTimer(window, WATCH_TIMER, WATCH_MS, None);
            0
        }
        WM_TIMER => {
            watch(window);
            0
        }
        WM_PAINT => {
            if let Some(state) = state_of(window) {
                let palette = ui::palette(state.model.dark);
                ui::paint(window, palette.surface, |canvas| {
                    draw(canvas, state, &palette)
                });
            }
            0
        }
        WM_ERASEBKGND => 1,
        // Like the shell's own flyouts, it goes as soon as anything else is used.
        WM_ACTIVATE => {
            if (wparam & 0xffff) as u32 == WA_INACTIVE {
                DestroyWindow(window);
            }
            0
        }
        WM_MOUSEMOVE => {
            if let Some(state) = state_of(window) {
                let (x, y) = ui::pointer(lparam, ui::scale_of(window));
                let hover = hit(state, x, y);
                if hover != state.hover {
                    state.hover = hover;
                    ui::track_leave(window);
                    invalidate(window);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if let Some(state) = state_of(window) {
                state.hover = None;
                invalidate(window);
            }
            0
        }
        WM_LBUTTONDOWN => {
            if let Some(state) = state_of(window) {
                let (x, y) = ui::pointer(lparam, ui::scale_of(window));
                state.pressed = hit(state, x, y);
                state.focus = None;
                SetCapture(window);
                invalidate(window);
            }
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            if let Some(state) = state_of(window) {
                let (x, y) = ui::pointer(lparam, ui::scale_of(window));
                let pressed = state.pressed.take();
                invalidate(window);
                if let Some(target) = pressed {
                    if hit(state, x, y) == Some(target) {
                        activate(window, target);
                    }
                }
            }
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xffff) as u32 == HTCLIENT {
                let hand = state_of(window).and_then(|state| state.hover).is_some();
                SetCursor(LoadCursorW(
                    std::ptr::null_mut(),
                    if hand { IDC_HAND } else { IDC_ARROW },
                ));
                return 1;
            }
            DefWindowProcW(window, message, wparam, lparam)
        }
        WM_KEYDOWN => {
            on_key(window, wparam as u32);
            0
        }
        WM_DESTROY => {
            KillTimer(window, WATCH_TIMER);
            OPEN.with(|open| {
                if open.get() == window {
                    open.set(std::ptr::null_mut());
                }
            });
            CLOSED_AT.with(|closed| closed.set(GetTickCount64()));
            0
        }
        WM_NCDESTROY => {
            let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut State;
            if !state.is_null() {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                drop(Box::from_raw(state));
            }
            DefWindowProcW(window, message, wparam, lparam)
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

// ---------------------------------------------------------------------------
// Layout and input
// ---------------------------------------------------------------------------

const SETTINGS_BUTTON: Rect = Rect::new(WIDTH - PAD - 32.0, 16.0, 32.0, 32.0);
const BAR: Rect = Rect::new(PAD, 124.0, WIDTH - 2.0 * PAD, 8.0);
const ACTION_Y: f32 = 166.0;
const ACTION_H: f32 = 56.0;
const ACTION_W: f32 = (WIDTH - 2.0 * PAD - 8.0) / 2.0;
const DIVIDER_Y: f32 = 234.0;
const ROWS_Y: f32 = 243.0;
const ROW_H: f32 = 40.0;

fn action_rect(index: usize) -> Rect {
    Rect::new(
        PAD + index as f32 * (ACTION_W + 8.0),
        ACTION_Y,
        ACTION_W,
        ACTION_H,
    )
}

fn row_rect(index: usize) -> Rect {
    Rect::new(8.0, ROWS_Y + index as f32 * ROW_H, WIDTH - 16.0, ROW_H)
}

fn targets(state: &State) -> Vec<(Target, Rect)> {
    let mut list = vec![(Target::Settings, SETTINGS_BUTTON)];
    for (index, action) in state.model.actions.iter().enumerate() {
        if action.enabled {
            list.push((Target::Action(index), action_rect(index)));
        }
    }
    list.extend([
        (Target::Automatic, row_rect(0)),
        (Target::Startup, row_rect(1)),
        (Target::OpenSettings, row_rect(2)),
        (Target::Quit, row_rect(3)),
    ]);
    list
}

fn hit(state: &State, x: f32, y: f32) -> Option<Target> {
    targets(state)
        .into_iter()
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(target, _)| target)
}

fn on_key(window: HWND, key: u32) {
    let Some(state) = state_of(window) else {
        return;
    };
    match key {
        k if k == VK_ESCAPE as u32 => unsafe {
            DestroyWindow(window);
        },
        k if k == VK_TAB as u32 => {
            let order: Vec<Target> = targets(state).into_iter().map(|(t, _)| t).collect();
            let index = state
                .focus
                .and_then(|focus| order.iter().position(|t| *t == focus));
            let next = match (index, ui::shift_down()) {
                (None, false) => 0,
                (None, true) => order.len() - 1,
                (Some(i), false) => (i + 1) % order.len(),
                (Some(i), true) => (i + order.len() - 1) % order.len(),
            };
            state.focus = Some(order[next]);
            invalidate(window);
        }
        k if k == VK_SPACE as u32 || k == VK_RETURN as u32 => {
            if let Some(target) = state.focus {
                activate(window, target);
            }
        }
        _ => {}
    }
}

fn activate(window: HWND, target: Target) {
    let Some(state) = state_of(window) else {
        return;
    };
    let owner = state.owner;
    let post = |command: Command| unsafe {
        PostMessageW(owner, WM_FLYOUT_COMMAND, command.id(), 0);
    };
    match target {
        // The switches flip where they are, so the flyout can stay open and
        // show the change.
        Target::Automatic => {
            state.model.enabled = !state.model.enabled;
            for action in &mut state.model.actions {
                action.enabled = false;
            }
            post(Command::Toggle);
            invalidate(window);
        }
        Target::Startup => {
            state.model.autostart = !state.model.autostart;
            post(Command::ToggleAutostart);
            invalidate(window);
        }
        Target::Settings | Target::OpenSettings => {
            post(Command::Settings);
            unsafe { DestroyWindow(window) };
        }
        Target::Quit => {
            post(Command::Quit);
            unsafe { DestroyWindow(window) };
        }
        Target::Action(index) => {
            post(state.model.actions[index].command);
            unsafe { DestroyWindow(window) };
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn draw(canvas: &Canvas, state: &State, palette: &Palette) {
    let model = &state.model;
    let hover = |target: Target| state.hover == Some(target);
    let focused = |target: Target| state.focus == Some(target);

    // Header.
    canvas.logo(PAD + 8.0, 32.0, 8.0, palette);
    canvas.text(
        Rect::new(PAD + 24.0, 16.0, 200.0, 32.0),
        "Twilight",
        Font::text(13.0, SEMIBOLD),
        palette.text,
        Align::Left,
    );
    if hover(Target::Settings) {
        canvas.round_rect(SETTINGS_BUTTON, 8.0, palette.hover);
    }
    let (gx, gy) = SETTINGS_BUTTON.centre();
    let behind = if hover(Target::Settings) {
        palette.hover
    } else {
        palette.surface
    };
    canvas.gear(gx, gy, 16.0, palette.muted, behind);
    if focused(Target::Settings) {
        canvas.focus_ring(SETTINGS_BUTTON, 8.0, palette);
    }

    // What is happening now.
    let tile = Rect::new(PAD, 60.0, 44.0, 44.0);
    let (tile_fill, tile_ink, _) = if model.light_now {
        palette.light_cell
    } else {
        palette.dark_cell
    };
    canvas.round_rect(tile, 12.0, tile_fill);
    let (tx, ty) = tile.centre();
    if model.light_now {
        canvas.sun(tx, ty, 22.0, tile_ink);
    } else {
        canvas.moon(tx, ty, 22.0, tile_ink, tile_fill);
    }
    canvas.text(
        Rect::new(PAD + 56.0, 60.0, WIDTH - PAD * 2.0 - 56.0, 26.0),
        &model.title,
        Font::display(20.0, BOLD),
        palette.text,
        Align::Left,
    );
    canvas.text(
        Rect::new(PAD + 56.0, 86.0, WIDTH - PAD * 2.0 - 56.0, 18.0),
        &model.detail,
        Font::text(13.0, REGULAR),
        palette.muted,
        Align::Left,
    );

    draw_day(canvas, model, palette);

    // The two quick actions.
    for (index, action) in model.actions.iter().enumerate() {
        let rect = action_rect(index);
        let target = Target::Action(index);
        let fill = if action.enabled && hover(target) {
            palette.pressed
        } else {
            palette.hover
        };
        canvas.card(rect, 10.0, fill, palette.border);
        let (title_colour, detail_colour) = if action.enabled {
            (palette.text, palette.muted)
        } else {
            (palette.faint, palette.faint)
        };
        canvas.text(
            Rect::new(rect.x + 12.0, rect.y + 10.0, rect.w - 24.0, 18.0),
            &action.title,
            Font::text(13.0, SEMIBOLD),
            title_colour,
            Align::Left,
        );
        canvas.text(
            Rect::new(rect.x + 12.0, rect.y + 29.0, rect.w - 24.0, 16.0),
            &action.detail,
            Font::text(12.0, REGULAR),
            detail_colour,
            Align::Left,
        );
        if focused(target) {
            canvas.focus_ring(rect, 10.0, palette);
        }
    }

    canvas.fill(
        Rect::new(PAD, DIVIDER_Y, WIDTH - 2.0 * PAD, 1.0),
        palette.border,
    );

    // The list.
    let rows = [
        (
            Target::Automatic,
            "Switch automatically",
            Some(model.enabled),
        ),
        (Target::Startup, "Start with Windows", Some(model.autostart)),
        (Target::OpenSettings, "Settings…", None),
        (Target::Quit, "Quit Twilight", None),
    ];
    for (index, (target, label, switch)) in rows.into_iter().enumerate() {
        let row = row_rect(index);
        if hover(target) {
            canvas.round_rect(row, 8.0, palette.hover);
        }
        canvas.text(
            Rect::new(row.x + 12.0, row.y, row.w - 80.0, row.h),
            label,
            Font::text(14.0, REGULAR),
            palette.text,
            Align::Left,
        );
        if let Some(on) = switch {
            let rect = Rect::new(row.right() - 12.0 - 40.0, row.y + 9.0, 40.0, 22.0);
            canvas.switch(rect, on, hover(target), palette);
        }
        if focused(target) {
            canvas.focus_ring(row.inset(2.0, 2.0), 6.0, palette);
        }
    }
}

/// The day as a bar: light and dark, where the day has got to, and a scale.
fn draw_day(canvas: &Canvas, model: &Model, palette: &Palette) {
    let fraction = |seconds: i64| seconds.rem_euclid(SECS_PER_DAY) as f32 / SECS_PER_DAY as f32;
    let x_at = |seconds: i64| BAR.x + BAR.w * fraction(seconds);

    // Whichever phase runs through midnight is the bar; the other is laid on it,
    // so the rounded ends always belong to one colour.
    let (base, span_colour, from, to) = if model.light_at < model.dark_at {
        (palette.moon, palette.sun, model.light_at, model.dark_at)
    } else {
        (palette.sun, palette.moon, model.dark_at, model.light_at)
    };
    canvas.round_rect(BAR, BAR.h / 2.0, base);
    canvas.fill(
        Rect::new(x_at(from), BAR.y, x_at(to) - x_at(from), BAR.h),
        span_colour,
    );

    let now = x_at(win32::local_seconds_of_day());
    canvas.round_rect(
        Rect::new(now - 4.0, BAR.y - 7.0, 8.0, 22.0),
        4.0,
        palette.surface,
    );
    canvas.round_rect(
        Rect::new(now - 2.0, BAR.y - 5.0, 4.0, 18.0),
        2.0,
        palette.text,
    );

    let font = Font::text(10.5, REGULAR);
    let marks = [
        (0.0, "12 AM", Align::Left),
        (0.25, "6 AM", Align::Centre),
        (0.5, "12 PM", Align::Centre),
        (0.75, "6 PM", Align::Centre),
        (1.0, "12 AM", Align::Right),
    ];
    for (at, label, align) in marks {
        let x = BAR.x + BAR.w * at;
        let rect = match align {
            Align::Left => Rect::new(x, BAR.bottom() + 6.0, 50.0, 14.0),
            Align::Right => Rect::new(x - 50.0, BAR.bottom() + 6.0, 50.0, 14.0),
            Align::Centre => Rect::new(x - 25.0, BAR.bottom() + 6.0, 50.0, 14.0),
        };
        canvas.text(rect, label, font, palette.muted, align);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };

    #[test]
    fn it_opens_above_a_bottom_taskbar_and_stays_on_screen() {
        let icon = RECT {
            left: 1800,
            top: 1040,
            right: 1824,
            bottom: 1064,
        };
        let (x, y) = position(&icon, &WORK, 360, 411);
        assert_eq!(y, 1032 - 411 - GAP);
        assert_eq!(x, 1920 - 360 - GAP, "pushed in from the right edge");
    }

    #[test]
    fn it_follows_a_taskbar_on_the_left() {
        let work = RECT { left: 48, ..WORK };
        let icon = RECT {
            left: 12,
            top: 900,
            right: 36,
            bottom: 924,
        };
        let (x, _) = position(&icon, &work, 360, 411);
        assert_eq!(x, 48 + GAP);
    }

    #[test]
    fn commands_survive_the_trip_through_a_message() {
        for command in [
            Command::Toggle,
            Command::ToggleAutostart,
            Command::Settings,
            Command::Quit,
            Command::ForNow,
            Command::SkipNext,
            Command::Resume,
        ] {
            assert_eq!(Command::from_id(command.id()), Some(command));
        }
    }
}
