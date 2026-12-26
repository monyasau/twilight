//! The settings window: the day as a dial, the two switch times, what each phase
//! applies, and the two everyday switches.
//!
//! Every pixel is drawn here rather than by stock controls, so the window can
//! follow the light/dark theme it is choosing and look the same on every DPI.
//! Keyboard use is kept whole: Tab walks the controls, Space or Enter presses the
//! focused one, Enter elsewhere saves, Escape cancels, and the arrow keys move a
//! switch time round the dial (with Shift, a minute at a time).

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromWindow, ScreenToClient, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, GetWindowRect, IsWindow, KillTimer, LoadCursorW, PostQuitMessage,
    RegisterClassW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, CREATESTRUCTW, GWLP_USERDATA, HTCLIENT, IDC_ARROW, IDC_HAND, MSG,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_POPUP, WS_SYSMENU,
};

use twilight::config::{Config, Theme};
use twilight::schedule::{self, SECS_PER_DAY};

use super::autostart;
use super::icon;
use super::theme;
use super::ui::{
    self, clock, clock_hour, countdown, meridiem, Align, Canvas, Font, Palette, Rect, BOLD, MEDIUM,
    REGULAR, SEMIBOLD, WM_MOUSELEAVE,
};
use super::win32::{self, to_wide};

const CLASS_NAME: &str = "TwilightSettings";
const WINDOW_TITLE: &str = "Twilight";
const WINDOW_STYLE: u32 = WS_POPUP | WS_CAPTION | WS_SYSMENU;

/// Refreshes the clock on the dial and the countdown in the status line.
const CLOCK_TIMER: usize = 1;
const CLOCK_TIMER_MS: u32 = 15_000;

/// How far the ± buttons and the arrow keys move a switch, with and without Shift.
const STEP: i64 = 15 * 60;
const FINE_STEP: i64 = 60;
/// Dragging round the dial lands on five-minute marks, or minutes with Shift.
const DRAG_SNAP: i64 = 5 * 60;

// ---------------------------------------------------------------------------
// Layout, in logical pixels
// ---------------------------------------------------------------------------

const WIDTH: f32 = 480.0;
const MARGIN: f32 = 24.0;
const INNER: f32 = WIDTH - 2.0 * MARGIN;

const HEADING: Rect = Rect::new(MARGIN, 18.0, INNER, 30.0);
const PILL_Y: f32 = 58.0;
const PILL_H: f32 = 30.0;

const DIAL: Rect = Rect::new(MARGIN, 104.0, 200.0, 200.0);
const DIAL_RADIUS: f32 = 80.0;
const RING_WIDTH: f32 = 16.0;
const HANDLE_RADIUS: f32 = 13.0;

const LIGHT_CARD: Rect = Rect::new(240.0, 104.0, 216.0, 92.0);
const DARK_CARD: Rect = Rect::new(240.0, 212.0, 216.0, 92.0);

const SECTION_LABEL: Rect = Rect::new(MARGIN, 324.0, INNER, 18.0);
const SEGMENT: Rect = Rect::new(MARGIN, 348.0, INNER, 40.0);
const TOGETHER: Rect = Rect::new(MARGIN + 4.0, 352.0, 210.0, 32.0);
const APART: Rect = Rect::new(MARGIN + 218.0, 352.0, 210.0, 32.0);

/// The app/Windows grid, shown only when the two are chosen apart.
const GRID_TOP: f32 = 400.0;
const GRID_HEIGHT: f32 = 102.0;
const GRID_LABEL_W: f32 = 146.0;
const CELL_W: f32 = 136.0;
const CELL_H: f32 = 32.0;
const APPS_X: f32 = MARGIN + GRID_LABEL_W + 6.0;
const WINDOWS_X: f32 = APPS_X + CELL_W + 8.0;

const SWITCHES_TOP: f32 = 408.0;
const SWITCH_ROW: f32 = 52.0;
const FOOTER_H: f32 = 68.0;

/// Everything that can be pointed at, pressed or given the keyboard focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Dial,
    LightEarlier,
    LightLater,
    DarkEarlier,
    DarkLater,
    Together,
    Apart,
    /// The app/Windows grid: light apps, light Windows, dark apps, dark Windows.
    Cell(usize),
    Automatic,
    Startup,
    Preview,
    Cancel,
    Save,
}

/// Where the parts that move with the optional grid sit.
#[derive(Clone, Copy)]
struct Layout {
    switches: Rect,
    footer_y: f32,
    height: f32,
}

impl Layout {
    fn new(split: bool) -> Layout {
        let shift = if split { GRID_HEIGHT } else { 0.0 };
        let switches = Rect::new(MARGIN, SWITCHES_TOP + shift, INNER, 2.0 * SWITCH_ROW + 1.0);
        let footer_y = switches.bottom() + 24.0;
        Layout {
            switches,
            footer_y,
            height: footer_y + FOOTER_H,
        }
    }

    fn switch_row(&self, index: usize) -> Rect {
        Rect::new(
            self.switches.x,
            self.switches.y + index as f32 * (SWITCH_ROW + 1.0),
            self.switches.w,
            SWITCH_ROW,
        )
    }

    fn save(&self) -> Rect {
        Rect::new(WIDTH - MARGIN - 84.0, self.footer_y + 14.0, 84.0, 40.0)
    }

    fn cancel(&self) -> Rect {
        let save = self.save();
        Rect::new(save.x - 8.0 - 88.0, save.y, 88.0, 40.0)
    }

    fn preview(&self, label_width: f32) -> Rect {
        Rect::new(
            MARGIN,
            self.footer_y + 14.0,
            14.0 + 16.0 + 8.0 + label_width + 16.0,
            40.0,
        )
    }
}

fn minus_button(card: Rect) -> Rect {
    Rect::new(
        card.right() - 14.0 - 30.0 - 4.0 - 30.0,
        card.y + 35.0,
        30.0,
        30.0,
    )
}

fn plus_button(card: Rect) -> Rect {
    Rect::new(card.right() - 14.0 - 30.0, card.y + 35.0, 30.0, 30.0)
}

fn cell(index: usize) -> Rect {
    let x = if index % 2 == 0 { APPS_X } else { WINDOWS_X };
    let y = GRID_TOP + 22.0 + (index / 2) as f32 * (CELL_H + 6.0);
    Rect::new(x, y, CELL_W, CELL_H)
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

struct State {
    /// The settings as they are being edited.
    config: Config,
    /// Whether apps and Windows are chosen apart.
    split: bool,
    autostart: bool,
    autostart_before: bool,
    /// The phase the preview is showing, if one is running.
    previewing: Option<bool>,
    /// The themes in force before the preview, to put back afterwards.
    before_preview: Option<(Theme, Theme)>,
    /// Whether the window itself is drawn dark, which follows the app theme.
    dark: bool,
    hover: Option<Target>,
    pressed: Option<Target>,
    focus: Target,
    /// Whether the focus has been moved from the keyboard, which is when the
    /// focus ring is worth showing.
    keyboard: bool,
    /// The switch the dial's arrow keys move: the light one when true.
    selected_light: bool,
    /// The switch being dragged round the dial, if any.
    dragging: Option<bool>,
    result: Option<Config>,
}

static REGISTERED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The settings window while it is open.
    static OPEN: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
}

/// Brings the settings window to the front, if it is open.
pub fn bring_to_front() -> bool {
    let window = OPEN.with(Cell::get);
    if window.is_null() {
        return false;
    }
    unsafe { SetForegroundWindow(window) };
    true
}

/// Shows the settings window and blocks until it closes, returning the new
/// settings if the user saved them. The "start with Windows" entry is updated
/// directly, since it is not part of the settings file.
pub fn edit(parent: HWND, current: Config) -> Option<Config> {
    register_class();

    let autostart = autostart::is_enabled();
    let state = Box::into_raw(Box::new(State {
        config: current,
        split: uses_split(&current),
        autostart,
        autostart_before: autostart,
        previewing: None,
        before_preview: None,
        dark: window_is_dark(),
        hover: None,
        pressed: None,
        focus: Target::Dial,
        keyboard: false,
        selected_light: true,
        dragging: None,
        result: None,
    }));

    let class = to_wide(CLASS_NAME);
    let title = to_wide(WINDOW_TITLE);
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WINDOW_STYLE,
            0,
            0,
            480,
            600,
            parent,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            state as *const c_void,
        )
    };
    if window.is_null() {
        unsafe { drop(Box::from_raw(state)) };
        return None;
    }

    OPEN.with(|open| open.set(window));

    // The size depends on the DPI of the monitor the window landed on, which is
    // only known once it exists.
    fit_window(window, true);
    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus(window);
        EnableWindow(parent, 0);
    }

    // A nested message loop, so the tray icon, the pending timer and power
    // notifications all keep working while the window is open.
    let mut quitting = false;
    while unsafe { IsWindow(window) } != 0 {
        let mut message: MSG = unsafe { std::mem::zeroed() };
        let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
        if result == 0 {
            quitting = true;
            break;
        }
        if result == -1 {
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    // A preview only lends the theme while the window is open.
    if let Some((apps, system)) = unsafe { (*state).before_preview } {
        let _ = theme::apply(apps, system);
    }

    unsafe {
        EnableWindow(parent, 1);
        SetForegroundWindow(parent);
    }
    if quitting {
        unsafe { PostQuitMessage(0) };
    }

    OPEN.with(|open| open.set(std::ptr::null_mut()));
    let state = unsafe { Box::from_raw(state) };
    // Like everything else in the window, the startup entry only changes on Save.
    if state.result.is_some() && state.autostart != state.autostart_before {
        if let Err(error) = autostart::set(state.autostart) {
            win32::warn(&format!(
                "Twilight could not update the startup entry.\n\n{error}"
            ));
        }
    }
    state.result
}

/// Whether the settings ask for a different theme in apps than in Windows.
fn uses_split(config: &Config) -> bool {
    config.light_apps != config.light_system || config.dark_apps != config.dark_system
}

fn window_is_dark() -> bool {
    matches!(theme::current(), Some((Theme::Dark, _)))
}

fn register_class() {
    if REGISTERED.load(Ordering::Relaxed) {
        return;
    }
    let class = to_wide(CLASS_NAME);
    let window_class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
        hIcon: icon::load(),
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

/// Sizes the window for its content at its current DPI, and on the first call
/// centres it on its monitor.
fn fit_window(window: HWND, centre: bool) {
    let Some(state) = state_of(window) else {
        return;
    };
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    let scale = dpi as f32 / 96.0;
    let mut area = RECT {
        left: 0,
        top: 0,
        right: (WIDTH * scale).round() as i32,
        bottom: (Layout::new(state.split).height * scale).round() as i32,
    };
    unsafe { AdjustWindowRectExForDpi(&mut area, WINDOW_STYLE, 0, 0, dpi) };
    let (width, height) = (area.right - area.left, area.bottom - area.top);

    if centre {
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
        };
        let work = info.rcWork;
        let x = work.left + (work.right - work.left - width) / 2;
        let y = work.top + ((work.bottom - work.top - height) / 3).max(0);
        unsafe {
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOZORDER,
            )
        };
    } else {
        // Growing keeps the top where it is, but not off the bottom of the screen.
        let mut frame: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetWindowRect(window, &mut frame) };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
        };
        let top = frame
            .top
            .min(info.rcWork.bottom - height)
            .max(info.rcWork.top);
        unsafe {
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                frame.left,
                top,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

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
            if let Some(state) = state_of(window) {
                ui::style_caption(window, &ui::palette(state.dark));
            }
            SetTimer(window, CLOCK_TIMER, CLOCK_TIMER_MS, None);
            0
        }
        WM_PAINT => {
            if let Some(state) = state_of(window) {
                let palette = ui::palette(state.dark);
                ui::paint(window, palette.bg, |canvas| draw(canvas, state, &palette));
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            invalidate(window);
            0
        }
        // A preview, the schedule or the user changed the theme: follow it.
        WM_SETTINGCHANGE => {
            if let Some(state) = state_of(window) {
                follow_theme(window, state);
            }
            0
        }
        WM_DPICHANGED => {
            let suggested = &*(lparam as *const RECT);
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            invalidate(window);
            0
        }
        WM_MOUSEMOVE => {
            on_mouse_move(window, lparam);
            0
        }
        WM_MOUSELEAVE => {
            if let Some(state) = state_of(window) {
                if state.hover.take().is_some() {
                    invalidate(window);
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            on_press(window, lparam);
            0
        }
        WM_LBUTTONUP => {
            on_release(window, lparam);
            0
        }
        WM_MOUSEWHEEL => {
            on_wheel(window, wparam, lparam);
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xffff) as u32 == HTCLIENT {
                let hand = state_of(window).and_then(|state| state.hover).is_some();
                let cursor = if hand { IDC_HAND } else { IDC_ARROW };
                SetCursor(LoadCursorW(std::ptr::null_mut(), cursor));
                return 1;
            }
            DefWindowProcW(window, message, wparam, lparam)
        }
        WM_KEYDOWN => {
            on_key(window, wparam as u32);
            0
        }
        WM_CLOSE => {
            DestroyWindow(window);
            0
        }
        WM_DESTROY => {
            KillTimer(window, CLOCK_TIMER);
            0
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

/// Everything that can be pressed, in tab order, with where it is.
fn targets(window: HWND, state: &State) -> Vec<(Target, Rect)> {
    let layout = Layout::new(state.split);
    let scale = ui::scale_of(window);
    let preview_width = ui::measure(&preview_label(state), Font::text(14.0, MEDIUM), scale);

    let mut list = vec![
        (Target::Dial, DIAL),
        (Target::LightEarlier, minus_button(LIGHT_CARD)),
        (Target::LightLater, plus_button(LIGHT_CARD)),
        (Target::DarkEarlier, minus_button(DARK_CARD)),
        (Target::DarkLater, plus_button(DARK_CARD)),
        (Target::Together, TOGETHER),
        (Target::Apart, APART),
    ];
    if state.split {
        for index in 0..4 {
            list.push((Target::Cell(index), cell(index)));
        }
    }
    list.extend([
        (Target::Automatic, layout.switch_row(0)),
        (Target::Startup, layout.switch_row(1)),
        (Target::Preview, layout.preview(preview_width)),
        (Target::Cancel, layout.cancel()),
        (Target::Save, layout.save()),
    ]);
    list
}

fn hit(window: HWND, state: &State, x: f32, y: f32) -> Option<Target> {
    targets(window, state)
        .into_iter()
        .find(|(target, rect)| {
            if *target == Target::Dial {
                on_ring(x, y)
            } else {
                rect.contains(x, y)
            }
        })
        .map(|(target, _)| target)
}

fn dial_centre() -> (f32, f32) {
    DIAL.centre()
}

/// Whether a point is close enough to the ring to mean the dial.
fn on_ring(x: f32, y: f32) -> bool {
    let (cx, cy) = dial_centre();
    let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    (DIAL_RADIUS - 24.0..=DIAL_RADIUS + 18.0).contains(&distance)
}

fn on_mouse_move(window: HWND, lparam: LPARAM) {
    let Some(state) = state_of(window) else {
        return;
    };
    let (x, y) = ui::pointer(lparam, ui::scale_of(window));
    if let Some(light) = state.dragging {
        drag_to(window, state, light, x, y);
        return;
    }
    let hover = hit(window, state, x, y);
    if hover != state.hover {
        state.hover = hover;
        ui::track_leave(window);
        invalidate(window);
    }
}

fn on_press(window: HWND, lparam: LPARAM) {
    let Some(state) = state_of(window) else {
        return;
    };
    let (x, y) = ui::pointer(lparam, ui::scale_of(window));
    let target = hit(window, state, x, y);
    state.pressed = target;
    state.keyboard = false;
    if let Some(target) = target {
        state.focus = target;
    }
    unsafe { SetCapture(window) };

    if target == Some(Target::Dial) {
        // Taking hold near a handle keeps it under the pointer; pressing further
        // round the ring brings the nearer switch to where the pointer went.
        let (lx, ly) = handle_position(state.config.light_at);
        let (dx, dy) = handle_position(state.config.dark_at);
        let light_distance = (x - lx).hypot(y - ly);
        let dark_distance = (x - dx).hypot(y - dy);
        let light = if light_distance.min(dark_distance) <= HANDLE_RADIUS + 6.0 {
            light_distance <= dark_distance
        } else {
            let at = time_at(x, y, 60);
            circular_distance(at, state.config.light_at)
                <= circular_distance(at, state.config.dark_at)
        };
        state.selected_light = light;
        state.dragging = Some(light);
        drag_to(window, state, light, x, y);
    }
    invalidate(window);
}

fn on_release(window: HWND, lparam: LPARAM) {
    unsafe { ReleaseCapture() };
    let Some(state) = state_of(window) else {
        return;
    };
    let (x, y) = ui::pointer(lparam, ui::scale_of(window));
    let pressed = state.pressed.take();
    if state.dragging.take().is_some() {
        invalidate(window);
        return;
    }
    if let Some(target) = pressed {
        if hit(window, state, x, y) == Some(target) {
            activate(window, target);
        }
    }
    invalidate(window);
}

fn on_wheel(window: HWND, wparam: WPARAM, lparam: LPARAM) {
    let Some(state) = state_of(window) else {
        return;
    };
    let mut point = POINT {
        x: (lparam & 0xffff) as i16 as i32,
        y: ((lparam >> 16) & 0xffff) as i16 as i32,
    };
    unsafe { ScreenToClient(window, &mut point) };
    let scale = ui::scale_of(window);
    let (x, y) = (point.x as f32 / scale, point.y as f32 / scale);

    let delta = ((wparam >> 16) & 0xffff) as i16;
    let step = if ui::shift_down() { FINE_STEP } else { STEP };
    let step = if delta > 0 { step } else { -step };

    let light = if LIGHT_CARD.contains(x, y) {
        true
    } else if DARK_CARD.contains(x, y) {
        false
    } else if on_ring(x, y) {
        state.selected_light
    } else {
        return;
    };
    nudge(window, state, light, step);
}

fn on_key(window: HWND, key: u32) {
    let Some(state) = state_of(window) else {
        return;
    };
    let shift = ui::shift_down();
    match key {
        k if k == VK_TAB as u32 => {
            let order: Vec<Target> = targets(window, state).into_iter().map(|(t, _)| t).collect();
            let index = order.iter().position(|t| *t == state.focus).unwrap_or(0);
            let next = if shift {
                (index + order.len() - 1) % order.len()
            } else {
                (index + 1) % order.len()
            };
            state.focus = order[next];
            state.keyboard = true;
            invalidate(window);
        }
        k if k == VK_ESCAPE as u32 => unsafe {
            DestroyWindow(window);
        },
        k if k == VK_SPACE as u32 => {
            if state.focus != Target::Dial {
                activate(window, state.focus);
            }
        }
        k if k == VK_RETURN as u32 => {
            let target = match state.focus {
                Target::Dial | Target::Automatic | Target::Startup => Target::Save,
                other => other,
            };
            activate(window, target);
        }
        k if k == VK_LEFT as u32 || k == VK_RIGHT as u32 => {
            state.keyboard = true;
            match state.focus {
                Target::Dial => {
                    let step = if shift { FINE_STEP } else { STEP };
                    let step = if k == VK_LEFT as u32 { -step } else { step };
                    let light = state.selected_light;
                    nudge(window, state, light, step);
                }
                Target::Together | Target::Apart => {
                    let target = if k == VK_LEFT as u32 {
                        Target::Together
                    } else {
                        Target::Apart
                    };
                    state.focus = target;
                    activate(window, target);
                }
                _ => {}
            }
        }
        k if k == VK_UP as u32 || k == VK_DOWN as u32 => {
            if state.focus == Target::Dial {
                state.selected_light = !state.selected_light;
                state.keyboard = true;
                invalidate(window);
            }
        }
        _ => {}
    }
}

/// Redraws the window in the app theme now in force, if that has changed.
fn follow_theme(window: HWND, state: &mut State) {
    let dark = window_is_dark();
    if dark != state.dark {
        state.dark = dark;
        ui::style_caption(window, &ui::palette(dark));
        invalidate(window);
    }
}

fn activate(window: HWND, target: Target) {
    let Some(state) = state_of(window) else {
        return;
    };
    let step = if ui::shift_down() { FINE_STEP } else { STEP };
    match target {
        Target::Dial => {}
        Target::LightEarlier => nudge(window, state, true, -step),
        Target::LightLater => nudge(window, state, true, step),
        Target::DarkEarlier => nudge(window, state, false, -step),
        Target::DarkLater => nudge(window, state, false, step),
        Target::Together | Target::Apart => {
            let split = target == Target::Apart;
            if split != state.split {
                state.split = split;
                fit_window(window, false);
                show_preview(state);
            }
        }
        Target::Cell(index) => {
            let slot = match index {
                0 => &mut state.config.light_apps,
                1 => &mut state.config.light_system,
                2 => &mut state.config.dark_apps,
                _ => &mut state.config.dark_system,
            };
            *slot = match *slot {
                Theme::Light => Theme::Dark,
                Theme::Dark => Theme::Light,
            };
            show_preview(state);
        }
        Target::Automatic => state.config.enabled = !state.config.enabled,
        Target::Startup => state.autostart = !state.autostart,
        Target::Preview => toggle_preview(state),
        Target::Cancel => unsafe {
            DestroyWindow(window);
            return;
        },
        Target::Save => {
            save(state);
            unsafe { DestroyWindow(window) };
            return;
        }
    }
    // A preview has just changed the theme: show it at once, rather than when
    // the rest of the desktop has been told.
    follow_theme(window, state);
    invalidate(window);
}

// ---------------------------------------------------------------------------
// Editing
// ---------------------------------------------------------------------------

/// Moves one switch by `step` seconds round the clock.
fn nudge(window: HWND, state: &mut State, light: bool, step: i64) {
    let current = if light {
        state.config.light_at
    } else {
        state.config.dark_at
    };
    set_time(state, light, current + step, step.signum());
    state.selected_light = light;
    invalidate(window);
}

fn drag_to(window: HWND, state: &mut State, light: bool, x: f32, y: f32) {
    let snap = if ui::shift_down() { 60 } else { DRAG_SNAP };
    let wanted = time_at(x, y, snap);
    let current = if light {
        state.config.light_at
    } else {
        state.config.dark_at
    };
    if wanted != current {
        set_time(state, light, wanted, 1);
        invalidate(window);
    }
}

/// Sets a switch time, nudged a minute further along when it would land on the
/// other one, since the two must differ.
fn set_time(state: &mut State, light: bool, wanted: i64, direction: i64) {
    let other = if light {
        state.config.dark_at
    } else {
        state.config.light_at
    };
    let settled = separate(wanted.rem_euclid(SECS_PER_DAY), other, direction);
    if light {
        state.config.light_at = settled;
    } else {
        state.config.dark_at = settled;
    }
}

fn separate(wanted: i64, other: i64, direction: i64) -> i64 {
    if wanted != other {
        return wanted;
    }
    let direction = if direction < 0 { -1 } else { 1 };
    (wanted + direction * 60).rem_euclid(SECS_PER_DAY)
}

/// The themes a phase applies, as the window currently describes them.
fn phase_themes(state: &State, light: bool) -> (Theme, Theme) {
    let config = &state.config;
    let (apps, system) = if light {
        (config.light_apps, config.light_system)
    } else {
        (config.dark_apps, config.dark_system)
    };
    if state.split {
        (apps, system)
    } else {
        (apps, apps)
    }
}

fn scheduled_light(config: &Config) -> bool {
    schedule::plan(
        win32::local_seconds_of_day(),
        config.light_at,
        config.dark_at,
    )
    .light
}

fn preview_label(state: &State) -> String {
    match state.previewing {
        Some(_) => "End preview".into(),
        None if scheduled_light(&state.config) => "Preview dark".into(),
        None => "Preview light".into(),
    }
}

/// Lends the other phase's theme to the desktop, or gives it back.
fn toggle_preview(state: &mut State) {
    if state.previewing.take().is_some() {
        if let Some((apps, system)) = state.before_preview.take() {
            let _ = theme::apply(apps, system);
        }
        return;
    }
    if state.before_preview.is_none() {
        state.before_preview = theme::current();
    }
    state.previewing = Some(!scheduled_light(&state.config));
    show_preview(state);
}

fn show_preview(state: &State) {
    if let Some(light) = state.previewing {
        let (apps, system) = phase_themes(state, light);
        let _ = theme::apply(apps, system);
    }
}

fn save(state: &mut State) {
    let mut config = state.config;
    if !state.split {
        config.light_system = config.light_apps;
        config.dark_system = config.dark_apps;
    }
    state.result = Some(config);
}

// ---------------------------------------------------------------------------
// The dial's geometry
// ---------------------------------------------------------------------------

/// Where on the dial a time of day sits, in degrees clockwise from three
/// o'clock. Midnight is at the bottom and noon at the top, so the morning climbs
/// the left side and the evening falls down the right, the way the sun goes.
fn angle_of(seconds: i64) -> f32 {
    seconds.rem_euclid(SECS_PER_DAY) as f32 / SECS_PER_DAY as f32 * 360.0 + 90.0
}

fn point_at(seconds: i64, radius: f32) -> (f32, f32) {
    let (cx, cy) = dial_centre();
    let radians = angle_of(seconds).to_radians();
    (cx + radius * radians.cos(), cy + radius * radians.sin())
}

fn handle_position(seconds: i64) -> (f32, f32) {
    point_at(seconds, DIAL_RADIUS)
}

/// The time of day a point on the dial stands for, snapped to `snap` seconds.
fn time_at(x: f32, y: f32, snap: i64) -> i64 {
    let (cx, cy) = dial_centre();
    let degrees = (y - cy).atan2(x - cx).to_degrees();
    let fraction = (degrees - 90.0).rem_euclid(360.0) / 360.0;
    let seconds = (fraction * SECS_PER_DAY as f32).round() as i64;
    let snapped = ((seconds + snap / 2).div_euclid(snap)) * snap;
    snapped.rem_euclid(SECS_PER_DAY)
}

fn circular_distance(a: i64, b: i64) -> i64 {
    let forward = (a - b).rem_euclid(SECS_PER_DAY);
    forward.min(SECS_PER_DAY - forward)
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn draw(canvas: &Canvas, state: &State, palette: &Palette) {
    let layout = Layout::new(state.split);

    canvas.text(
        HEADING,
        "Your day",
        Font::display(22.0, BOLD),
        palette.text,
        Align::Left,
    );
    draw_status(canvas, state, palette);
    draw_dial(canvas, state, palette);
    draw_time_card(canvas, state, palette, true);
    draw_time_card(canvas, state, palette, false);
    draw_what_switches(canvas, state, palette);
    draw_switches(canvas, state, palette, &layout);
    draw_footer(canvas, state, palette, &layout);
}

fn is_hover(state: &State, target: Target) -> bool {
    state.hover == Some(target)
}

fn is_pressed(state: &State, target: Target) -> bool {
    state.pressed == Some(target) && state.hover == Some(target)
}

fn has_focus_ring(state: &State, target: Target) -> bool {
    state.keyboard && state.focus == target
}

fn draw_status(canvas: &Canvas, state: &State, palette: &Palette) {
    let config = &state.config;
    let (dot, lead, rest) = if !config.enabled {
        (
            palette.muted,
            "Paused".to_string(),
            " · automatic switching is off".to_string(),
        )
    } else {
        let plan = schedule::plan(
            win32::local_seconds_of_day(),
            config.light_at,
            config.dark_at,
        );
        let (lead, next, dot) = if plan.light {
            ("Light now", "dark", palette.sun)
        } else {
            ("Dark now", "light", palette.moon)
        };
        (
            dot,
            lead.to_string(),
            format!(
                " · {next} at {}, in {}",
                clock(plan.next_transition),
                countdown(plan.delay_secs)
            ),
        )
    };

    let lead_font = Font::text(13.0, SEMIBOLD);
    let rest_font = Font::text(13.0, REGULAR);
    let lead_width = canvas.measure(&lead, lead_font);
    let rest_width = canvas.measure(&rest, rest_font);
    let width = (26.0 + lead_width + rest_width + 14.0).min(INNER);
    let pill = Rect::new(MARGIN, PILL_Y, width, PILL_H);

    canvas.card(pill, PILL_H / 2.0, palette.surface, palette.border);
    canvas.circle(pill.x + 14.0, pill.y + PILL_H / 2.0, 4.0, dot);
    canvas.text(
        Rect::new(pill.x + 26.0, pill.y, lead_width + 1.0, PILL_H),
        &lead,
        lead_font,
        palette.text,
        Align::Left,
    );
    canvas.text(
        Rect::new(
            pill.x + 26.0 + lead_width,
            pill.y,
            pill.w - 26.0 - lead_width - 12.0,
            PILL_H,
        ),
        &rest,
        rest_font,
        palette.muted,
        Align::Left,
    );
}

fn draw_dial(canvas: &Canvas, state: &State, palette: &Palette) {
    let (cx, cy) = dial_centre();
    let config = &state.config;

    // The ring: light from its switch round to the dark one, dark the rest.
    let light_span = (config.dark_at - config.light_at).rem_euclid(SECS_PER_DAY);
    let light_sweep = light_span as f32 / SECS_PER_DAY as f32 * 360.0;
    canvas.ring(cx, cy, DIAL_RADIUS, palette.track, RING_WIDTH);
    canvas.arc(
        cx,
        cy,
        DIAL_RADIUS,
        angle_of(config.light_at),
        light_sweep,
        palette.sun,
        RING_WIDTH,
    );
    canvas.arc(
        cx,
        cy,
        DIAL_RADIUS,
        angle_of(config.dark_at),
        360.0 - light_sweep,
        palette.moon,
        RING_WIDTH,
    );

    // The quarter marks, inside the ring.
    let mark = Font::text(10.5, MEDIUM);
    for (label, dx, dy) in [
        ("12 PM", 0.0, -54.0),
        ("12 AM", 0.0, 54.0),
        ("6 AM", -56.0, 0.0),
        ("6 PM", 56.0, 0.0),
    ] {
        canvas.text(
            Rect::new(cx + dx - 22.0, cy + dy - 8.0, 44.0, 16.0),
            label,
            mark,
            palette.muted,
            Align::Centre,
        );
    }

    // The time now, in the middle, and where it sits on the ring.
    let now = win32::local_seconds_of_day();
    let hour = now / 3600;
    canvas.text(
        Rect::new(cx - 50.0, cy - 24.0, 100.0, 30.0),
        &format!("{}:{:02}", clock_hour(hour), now % 3600 / 60),
        Font::display(24.0, BOLD),
        palette.text,
        Align::Centre,
    );
    canvas.text(
        Rect::new(cx - 50.0, cy + 6.0, 100.0, 16.0),
        &format!("{} · now", meridiem(hour)),
        Font::text(11.0, REGULAR),
        palette.muted,
        Align::Centre,
    );
    let (nx, ny) = point_at(now, DIAL_RADIUS);
    canvas.circle(nx, ny, 6.0, palette.bg);
    canvas.circle(nx, ny, 4.0, palette.text);

    // The handles, the one being moved drawn on top.
    let order = if state.selected_light {
        [false, true]
    } else {
        [true, false]
    };
    for light in order {
        let seconds = if light {
            config.light_at
        } else {
            config.dark_at
        };
        let (x, y) = handle_position(seconds);
        let active = state.dragging == Some(light);
        let radius = if active {
            HANDLE_RADIUS + 1.5
        } else {
            HANDLE_RADIUS
        };
        let accent = if light { palette.sun } else { palette.moon };
        canvas.circle(x, y, radius, palette.surface);
        canvas.ring(x, y, radius - 1.25, accent, 2.5);
        if light {
            canvas.sun(x, y, 14.0, palette.sun_glyph);
        } else {
            canvas.moon(x, y, 14.0, palette.moon, palette.surface);
        }
        if has_focus_ring(state, Target::Dial) && state.selected_light == light {
            canvas.ring(x, y, radius + 4.0, palette.focus, 2.0);
        }
    }
}

fn draw_time_card(canvas: &Canvas, state: &State, palette: &Palette, light: bool) {
    let (card, seconds, label, ink, earlier, later) = if light {
        (
            LIGHT_CARD,
            state.config.light_at,
            "Light from",
            palette.sun_ink,
            Target::LightEarlier,
            Target::LightLater,
        )
    } else {
        (
            DARK_CARD,
            state.config.dark_at,
            "Dark from",
            palette.moon_ink,
            Target::DarkEarlier,
            Target::DarkLater,
        )
    };

    canvas.card(card, 12.0, palette.surface, palette.border);
    if light {
        canvas.sun(card.x + 22.0, card.y + 21.0, 15.0, ink);
    } else {
        canvas.moon(card.x + 22.0, card.y + 21.0, 15.0, ink, palette.surface);
    }
    canvas.text(
        Rect::new(card.x + 36.0, card.y + 12.0, 140.0, 18.0),
        label,
        Font::text(13.0, SEMIBOLD),
        ink,
        Align::Left,
    );
    canvas.text(
        Rect::new(card.x + 14.0, card.y + 32.0, 110.0, 38.0),
        &format!("{:02}:{:02}", seconds / 3600, seconds % 3600 / 60),
        Font::display(28.0, BOLD),
        palette.text,
        Align::Left,
    );
    canvas.text(
        Rect::new(card.x + 14.0, card.y + 68.0, 120.0, 16.0),
        &clock(seconds),
        Font::text(12.0, REGULAR),
        palette.muted,
        Align::Left,
    );

    for (target, plus) in [(earlier, false), (later, true)] {
        let rect = if plus {
            plus_button(card)
        } else {
            minus_button(card)
        };
        let fill = if is_pressed(state, target) {
            palette.pressed
        } else if is_hover(state, target) {
            palette.hover
        } else {
            palette.bg
        };
        canvas.card(rect, 8.0, fill, palette.border);
        let (cx, cy) = rect.centre();
        if plus {
            canvas.plus(cx, cy, 10.0, palette.text);
        } else {
            canvas.minus(cx, cy, 10.0, palette.text);
        }
        if has_focus_ring(state, target) {
            canvas.focus_ring(rect, 8.0, palette);
        }
    }
}

fn draw_what_switches(canvas: &Canvas, state: &State, palette: &Palette) {
    canvas.text(
        SECTION_LABEL,
        "What switches",
        Font::text(13.0, SEMIBOLD),
        palette.muted,
        Align::Left,
    );
    canvas.round_rect(SEGMENT, 10.0, palette.track);
    for (target, rect, label, on) in [
        (
            Target::Together,
            TOGETHER,
            "Everything together",
            !state.split,
        ),
        (Target::Apart, APART, "Apps and Windows apart", state.split),
    ] {
        if on {
            canvas.round_rect(rect, 7.0, palette.segment_on);
            if !palette.dark {
                canvas.round_outline(rect, 7.0, palette.border, 1.0);
            }
        } else if is_hover(state, target) {
            canvas.round_rect(rect, 7.0, palette.pressed);
        }
        let colour = if on { palette.text } else { palette.muted };
        canvas.text(rect, label, Font::text(13.0, MEDIUM), colour, Align::Centre);
        if has_focus_ring(state, target) {
            canvas.focus_ring(rect, 7.0, palette);
        }
    }

    if !state.split {
        return;
    }
    let header = Font::text(12.0, REGULAR);
    for (x, label) in [(APPS_X, "Apps"), (WINDOWS_X, "Windows")] {
        canvas.text(
            Rect::new(x, GRID_TOP, CELL_W, 16.0),
            label,
            header,
            palette.muted,
            Align::Centre,
        );
    }
    for (row, label) in ["When light", "When dark"].into_iter().enumerate() {
        canvas.text(
            Rect::new(MARGIN, cell(row * 2).y, GRID_LABEL_W, CELL_H),
            label,
            Font::text(13.0, MEDIUM),
            palette.text,
            Align::Left,
        );
    }
    let values = [
        state.config.light_apps,
        state.config.light_system,
        state.config.dark_apps,
        state.config.dark_system,
    ];
    for (index, value) in values.into_iter().enumerate() {
        let rect = cell(index);
        let target = Target::Cell(index);
        let dark = value == Theme::Dark;
        let (fill, ink, edge) = if dark {
            palette.dark_cell
        } else {
            palette.light_cell
        };
        canvas.round_rect(rect, 8.0, fill);
        let edge = if is_hover(state, target) {
            palette.muted
        } else {
            edge
        };
        canvas.round_outline(rect, 8.0, edge, 1.0);

        let font = Font::text(13.0, MEDIUM);
        let label = if dark { "Dark" } else { "Light" };
        let width = canvas.measure(label, font);
        let (cx, cy) = rect.centre();
        let icon_x = cx - (width + 20.0) / 2.0 + 7.0;
        if dark {
            canvas.moon(icon_x, cy, 13.0, ink, fill);
        } else {
            canvas.sun(icon_x, cy, 13.0, ink);
        }
        canvas.text(
            Rect::new(icon_x + 13.0, rect.y, width + 2.0, rect.h),
            label,
            font,
            ink,
            Align::Left,
        );
        if has_focus_ring(state, target) {
            canvas.focus_ring(rect, 8.0, palette);
        }
    }
}

fn draw_switches(canvas: &Canvas, state: &State, palette: &Palette, layout: &Layout) {
    canvas.card(layout.switches, 12.0, palette.surface, palette.border);
    let rows = [
        (
            Target::Automatic,
            "Switch automatically",
            "Follow the schedule above",
            state.config.enabled,
        ),
        (
            Target::Startup,
            "Start with Windows",
            "Sits quietly in the notification area",
            state.autostart,
        ),
    ];
    for (index, (target, title, detail, on)) in rows.into_iter().enumerate() {
        let row = layout.switch_row(index);
        if index == 1 {
            canvas.fill(
                Rect::new(row.x + 16.0, row.y - 1.0, row.w - 32.0, 1.0),
                palette.border,
            );
        }
        canvas.text(
            Rect::new(row.x + 16.0, row.y + 8.0, row.w - 100.0, 20.0),
            title,
            Font::text(14.0, MEDIUM),
            palette.text,
            Align::Left,
        );
        canvas.text(
            Rect::new(row.x + 16.0, row.y + 28.0, row.w - 100.0, 16.0),
            detail,
            Font::text(12.0, REGULAR),
            palette.muted,
            Align::Left,
        );
        let switch = Rect::new(row.right() - 16.0 - 44.0, row.y + 14.0, 44.0, 24.0);
        canvas.switch(switch, on, is_hover(state, target), palette);
        if has_focus_ring(state, target) {
            canvas.focus_ring(switch, 12.0, palette);
        }
    }
}

fn draw_footer(canvas: &Canvas, state: &State, palette: &Palette, layout: &Layout) {
    canvas.fill(
        Rect::new(0.0, layout.footer_y, WIDTH, FOOTER_H + 2.0),
        palette.surface,
    );
    canvas.fill(Rect::new(0.0, layout.footer_y, WIDTH, 1.0), palette.border);

    let label = preview_label(state);
    let font = Font::text(14.0, MEDIUM);
    let preview = layout.preview(canvas.measure(&label, font));
    outline_button(canvas, state, palette, Target::Preview, preview);
    canvas.eye(preview.x + 22.0, preview.y + 20.0, 16.0, palette.text);
    canvas.text(
        Rect::new(preview.x + 38.0, preview.y, preview.w - 40.0, preview.h),
        &label,
        font,
        palette.text,
        Align::Left,
    );

    let cancel = layout.cancel();
    outline_button(canvas, state, palette, Target::Cancel, cancel);
    canvas.text(cancel, "Cancel", font, palette.text, Align::Centre);

    let save = layout.save();
    let fill = if is_hover(state, Target::Save) {
        palette.primary_hover
    } else {
        palette.primary
    };
    canvas.round_rect(save, 8.0, fill);
    canvas.text(
        save,
        "Save",
        Font::text(14.0, SEMIBOLD),
        palette.on_primary,
        Align::Centre,
    );
    if has_focus_ring(state, Target::Save) {
        canvas.focus_ring(save, 8.0, palette);
    }
}

fn outline_button(canvas: &Canvas, state: &State, palette: &Palette, target: Target, rect: Rect) {
    let fill = if is_pressed(state, target) {
        palette.pressed
    } else if is_hover(state, target) {
        palette.hover
    } else {
        palette.surface
    };
    canvas.card(rect, 8.0, fill, palette.border);
    if has_focus_ring(state, target) {
        canvas.focus_ring(rect, 8.0, palette);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noon_is_at_the_top_and_midnight_at_the_bottom() {
        let (cx, cy) = dial_centre();
        let (x, y) = point_at(12 * 3600, DIAL_RADIUS);
        assert!((x - cx).abs() < 0.01 && (y - (cy - DIAL_RADIUS)).abs() < 0.01);
        let (x, y) = point_at(0, DIAL_RADIUS);
        assert!((x - cx).abs() < 0.01 && (y - (cy + DIAL_RADIUS)).abs() < 0.01);
        // Morning climbs the left side.
        let (x, _) = point_at(6 * 3600, DIAL_RADIUS);
        assert!(x < cx);
    }

    #[test]
    fn a_point_on_the_dial_reads_back_as_its_time() {
        for hours in [0, 3, 7, 12, 19, 23] {
            let seconds = hours * 3600;
            let (x, y) = point_at(seconds, DIAL_RADIUS);
            assert_eq!(time_at(x, y, 60), seconds, "{hours}:00");
        }
    }

    #[test]
    fn a_switch_steps_past_the_other_rather_than_sharing_its_minute() {
        assert_eq!(separate(3600, 7200, 1), 3600);
        assert_eq!(separate(7200, 7200, 1), 7260);
        assert_eq!(separate(7200, 7200, -1), 7140);
        assert_eq!(separate(0, 0, -1), SECS_PER_DAY - 60);
    }

    #[test]
    fn the_nearer_switch_is_measured_round_the_clock() {
        assert_eq!(circular_distance(23 * 3600, 3600), 2 * 3600);
        assert_eq!(circular_distance(3600, 23 * 3600), 2 * 3600);
    }
}
