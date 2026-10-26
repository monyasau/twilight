//! The day at a glance: a strip showing when light mode runs and when dark mode
//! does, with each switch time as a grip that can be dragged.
//!
//! This is the one part of Twilight that is not a stock control, so it is a small
//! window class of its own rather than a drawing routine folded into the settings
//! window. The strip owns the two times and tells its parent when either moves;
//! the parent is what keeps the text fields in step.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, GetSysColor, GetSysColorBrush,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, COLOR_HIGHLIGHT, COLOR_WINDOW,
    COLOR_WINDOWTEXT, DT_CENTER, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HDC, HFONT,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_LEFT, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetDlgCtrlID, GetParent, GetWindowLongPtrW,
    LoadCursorW, RegisterClassW, SendMessageW, SetWindowLongPtrW, DLGC_WANTARROWS, GWLP_USERDATA,
    IDC_ARROW, WM_COMMAND, WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFOCUS, WM_SETFONT,
    WM_USER, WNDCLASSW, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
};

use twilight::config::{DEFAULT_DARK_AT, DEFAULT_LIGHT_AT};
use twilight::schedule::SECS_PER_DAY;

use super::win32::{local_seconds_of_day, to_wide};

/// The window class the strip is created from.
pub const CLASS_NAME: &str = "TwilightTimeline";

/// The height the strip needs, which the settings window's layout uses.
pub const HEIGHT: i32 = LABEL_BAND + BAR_HEIGHT + TICKS_BAND;

/// Sent to the parent through `WM_COMMAND` when a switch time moves. It arrives
/// in the high word, with the strip's control id in the low word.
pub const CHANGED: u32 = 1;

/// Both times, as the two ends of a day from local midnight.
const SECS_PER_MINUTE: i64 = 60;
const MINUTES_PER_DAY: i64 = 24 * 60;
/// The latest a switch can sit at, so there is always a minute to spare.
const LAST_MINUTE: i64 = SECS_PER_DAY - SECS_PER_MINUTE;

/// The bands the strip is drawn in, from the top of its client area.
const LABEL_BAND: i32 = 16;
const BAR_HEIGHT: i32 = 34;
const TICKS_BAND: i32 = 14;

/// How close a press has to land to a grip to take hold of it, rather than
/// bringing that switch to where the pointer went.
const GRAB_SLACK: i32 = 12;

/// The arrow keys, widened to the type `WM_KEYDOWN` delivers.
const KEY_LEFT: u32 = VK_LEFT as u32;
const KEY_RIGHT: u32 = VK_RIGHT as u32;
const KEY_UP: u32 = VK_UP as u32;
const KEY_DOWN: u32 = VK_DOWN as u32;

/// How far the arrow keys move a switch, with and without shift.
const STEP: i64 = 15 * SECS_PER_MINUTE;
const FINE_STEP: i64 = SECS_PER_MINUTE;

/// The two halves of the day, drawn in colours that stand for themselves.
const LIGHT_FILL: u32 = 0x00EEF6FB;
const DARK_FILL: u32 = 0x002A2224;
const OUTLINE: u32 = 0x00C5C0BA;
/// The marker for the current time, which has to read against both halves.
const NOW_MARK: u32 = 0x006A2FA0;

/// Sets both times: the light time in `wparam`, the dark time in `lparam`.
const SET_TIMES: u32 = WM_USER + 1;
/// Copies both times into the `[i64; 2]` pointed at by `wparam`.
const GET_TIMES: u32 = WM_USER + 2;

static REGISTERED: AtomicBool = AtomicBool::new(false);

struct Timeline {
    light_at: i64,
    dark_at: i64,
    /// The switch the keyboard moves: the light one when true.
    selected_light: bool,
    /// The switch being dragged, if any.
    dragging: Option<bool>,
    /// How far along the grip it was grabbed, so it does not jump.
    grab: i32,
    focused: bool,
    font: HFONT,
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline {
            light_at: DEFAULT_LIGHT_AT,
            dark_at: DEFAULT_DARK_AT,
            selected_light: true,
            dragging: None,
            grab: 0,
            focused: false,
            font: std::ptr::null_mut(),
        }
    }
}

/// Registers the strip's window class. Safe to call more than once.
pub fn register() {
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
        hIcon: std::ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        // The strip paints every pixel of itself, so it asks for no background
        // brush at all.
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };

    if unsafe { RegisterClassW(&window_class) } != 0 {
        REGISTERED.store(true, Ordering::Relaxed);
    }
}

/// Creates a strip as a child of `parent`. `register` must have run first.
pub fn create(parent: HWND, id: i32) -> HWND {
    let class = to_wide(CLASS_NAME);
    unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            0,
            0,
            0,
            HEIGHT,
            parent,
            id as usize as *mut c_void,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    }
}

/// Replaces both switch times.
pub fn set_times(control: HWND, light_at: i64, dark_at: i64) {
    if control.is_null() {
        return;
    }
    unsafe { SendMessageW(control, SET_TIMES, light_at as usize, dark_at as isize) };
}

/// Both switch times, or `None` when the strip has gone.
pub fn times(control: HWND) -> Option<(i64, i64)> {
    if control.is_null() {
        return None;
    }
    let mut slot = [0i64; 2];
    let found = unsafe { SendMessageW(control, GET_TIMES, slot.as_mut_ptr() as usize, 0) };
    (found != 0).then_some((slot[0], slot[1]))
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCCREATE => {
            let state = Box::into_raw(Box::new(Timeline::default()));
            SetWindowLongPtrW(window, GWLP_USERDATA, state as isize);
            1
        }
        WM_NCDESTROY => {
            if let Some(state) = state_of(window) {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                drop(Box::from_raw(state));
            }
            0
        }
        WM_PAINT => {
            paint(window);
            0
        }
        // The strip paints every pixel of itself, so erasing first would only
        // flicker while it is being dragged.
        WM_ERASEBKGND => 1,
        WM_SETFONT => {
            if let Some(state) = state_of(window) {
                (*state).font = wparam as HFONT;
                invalidate(window);
            }
            0
        }
        WM_LBUTTONDOWN => {
            grab(window, lparam);
            0
        }
        WM_MOUSEMOVE => {
            drag(window, lparam);
            0
        }
        WM_LBUTTONUP => {
            if let Some(state) = state_of(window) {
                (*state).dragging = None;
            }
            ReleaseCapture();
            0
        }
        WM_KEYDOWN => {
            key(window, wparam as u32);
            0
        }
        // Without this the dialog manager would take the arrow keys for moving
        // between controls and the strip would never see them.
        WM_GETDLGCODE => DLGC_WANTARROWS as LRESULT,
        WM_SETFOCUS => {
            if let Some(state) = state_of(window) {
                (*state).focused = true;
            }
            invalidate(window);
            0
        }
        WM_KILLFOCUS => {
            if let Some(state) = state_of(window) {
                (*state).focused = false;
                (*state).dragging = None;
            }
            invalidate(window);
            0
        }
        SET_TIMES => {
            if let Some(state) = state_of(window) {
                let (light_at, dark_at) = (wparam as i64, lparam as i64);
                // The settings window echoes every keystroke back here, so a
                // repaint is only worth asking for when something really moved.
                if (*state).light_at != light_at || (*state).dark_at != dark_at {
                    (*state).light_at = light_at;
                    (*state).dark_at = dark_at;
                    invalidate(window);
                }
            }
            0
        }
        GET_TIMES => match state_of(window) {
            Some(state) => {
                let slot = wparam as *mut i64;
                *slot = (*state).light_at;
                *slot.add(1) = (*state).dark_at;
                1
            }
            None => 0,
        },
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

fn state_of(window: HWND) -> Option<*mut Timeline> {
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *mut Timeline;
    (!state.is_null()).then_some(state)
}

fn invalidate(window: HWND) {
    unsafe { InvalidateRect(window, std::ptr::null(), 0) };
}

/// The x a time of day falls on.
fn x_at(width: i32, seconds: i64) -> i32 {
    if width <= 0 {
        return 0;
    }
    ((seconds * width as i64 + SECS_PER_DAY / 2) / SECS_PER_DAY) as i32
}

/// The time of day an x falls on, to the minute.
fn time_at(width: i32, x: i32) -> i64 {
    if width <= 0 {
        return 0;
    }
    let minutes = (x as i64 * MINUTES_PER_DAY + width as i64 / 2) / width as i64;
    minutes.clamp(0, MINUTES_PER_DAY - 1) * SECS_PER_MINUTE
}

/// A time of day as a clock face would show it: `7:00 AM`, `12:30 PM`.
///
/// The strip is the one place a switch time is read rather than typed, so it uses
/// the form that reads at a glance. The settings file, and the fields below the
/// strip, keep to 24-hour `HH:MM`.
fn clock(seconds: i64) -> String {
    let seconds = seconds.rem_euclid(SECS_PER_DAY);
    let hour = seconds / 3600;
    let minute = seconds % 3600 / SECS_PER_MINUTE;
    format!("{}:{minute:02} {}", clock_hour(hour), meridiem(hour))
}

/// An hour mark for the scale under the strip: `6 AM`, `12 PM`.
fn hour_label(hour: i64) -> String {
    format!("{} {}", clock_hour(hour), meridiem(hour))
}

/// The hour as a clock face shows it, where midnight and noon are both twelve.
fn clock_hour(hour: i64) -> i64 {
    match hour.rem_euclid(12) {
        0 => 12,
        other => other,
    }
}

fn meridiem(hour: i64) -> &'static str {
    if hour.rem_euclid(24) < 12 {
        "AM"
    } else {
        "PM"
    }
}

/// The spans of the strip that are in light mode. Light runs from its own switch
/// forward to the dark one, so it wraps around midnight when it has to.
fn light_spans(light_at: i64, dark_at: i64, width: i32) -> [(i32, i32); 2] {
    let light = x_at(width, light_at);
    let dark = x_at(width, dark_at);
    if light_at < dark_at {
        [(light, dark), (0, 0)]
    } else {
        [(light, width), (0, dark)]
    }
}

fn bar_rect(width: i32) -> RECT {
    RECT {
        left: 0,
        top: LABEL_BAND,
        right: width,
        bottom: LABEL_BAND + BAR_HEIGHT,
    }
}

fn paint(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let mut paint: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let window_dc = unsafe { BeginPaint(window, &mut paint) };

    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(window, &mut client) };

    // Drawn off-screen first: the strip repaints on every mouse move while it is
    // being dragged, and painting straight to the window would flicker.
    let memory_dc = unsafe { CreateCompatibleDC(window_dc) };
    let bitmap = unsafe { CreateCompatibleBitmap(window_dc, client.right, client.bottom) };
    let previous = unsafe { SelectObject(memory_dc, bitmap as _) };

    draw(memory_dc, unsafe { &*state }, &client);

    unsafe {
        BitBlt(
            window_dc,
            0,
            0,
            client.right,
            client.bottom,
            memory_dc,
            0,
            0,
            SRCCOPY,
        );
        SelectObject(memory_dc, previous);
        DeleteObject(bitmap as _);
        DeleteDC(memory_dc);
        EndPaint(window, &paint);
    }
}

fn draw(hdc: HDC, state: &Timeline, client: &RECT) {
    let width = client.right;
    let bar = bar_rect(width);

    fill(hdc, client, unsafe { GetSysColorBrush(COLOR_WINDOW) });

    // The dark half is the whole strip, and the light half is painted over it.
    fill_brush(hdc, &bar, DARK_FILL);
    for (from, to) in light_spans(state.light_at, state.dark_at, width) {
        let span = RECT {
            left: from,
            top: bar.top,
            right: to,
            bottom: bar.bottom,
        };
        if from < to {
            fill_brush(hdc, &span, LIGHT_FILL);
        }
    }
    frame(hdc, &bar, OUTLINE);

    let middle = (bar.top + bar.bottom) / 2;

    // Where the day has got to.
    let now = x_at(width, local_seconds_of_day());
    let mark = RECT {
        left: now - 1,
        top: bar.top,
        right: now + 1,
        bottom: bar.bottom,
    };
    fill_brush(hdc, &mark, NOW_MARK);

    draw_handle(hdc, state, width, state.light_at, true, middle);
    draw_handle(hdc, state, width, state.dark_at, false, middle);
    draw_ticks(hdc, state, width, client);
}

fn draw_handle(hdc: HDC, state: &Timeline, width: i32, seconds: i64, light: bool, middle: i32) {
    let x = x_at(width, seconds);
    let accent = unsafe { GetSysColor(COLOR_HIGHLIGHT) };

    let stem = RECT {
        left: x - 1,
        top: LABEL_BAND,
        right: x + 1,
        bottom: LABEL_BAND + BAR_HEIGHT,
    };
    fill_brush(hdc, &stem, accent);

    let grip = RECT {
        left: x - 4,
        top: middle - 9,
        right: x + 5,
        bottom: middle + 9,
    };
    fill_brush(hdc, &grip, accent);
    if state.focused && state.selected_light == light {
        frame(hdc, &grip, unsafe { GetSysColor(COLOR_WINDOWTEXT) });
    }

    // The time itself, above the strip and kept inside the control.
    let mut area = RECT {
        left: x - 34,
        top: 0,
        right: x + 34,
        bottom: LABEL_BAND,
    };
    if area.left < 0 {
        area.right -= area.left;
        area.left = 0;
    }
    if area.right > width {
        area.left -= area.right - width;
        area.right = width;
    }
    text(
        hdc,
        state.font,
        &clock(seconds),
        &mut area,
        unsafe { GetSysColor(COLOR_WINDOWTEXT) },
        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );
}

fn draw_ticks(hdc: HDC, state: &Timeline, width: i32, client: &RECT) {
    let colour = unsafe { GetSysColor(COLOR_WINDOWTEXT) };
    let top = LABEL_BAND + BAR_HEIGHT;

    // Every six hours, plus the ends of the day. The switch times carry their own
    // labels on the strip, so these are only a scale. The day begins and ends at
    // midnight, which a clock face calls twelve both times.
    for hour in [6, 12, 18] {
        let x = x_at(width, hour * 3600);
        let mut area = RECT {
            left: x - 24,
            top,
            right: x + 24,
            bottom: client.bottom,
        };
        text(
            hdc,
            state.font,
            &hour_label(hour),
            &mut area,
            colour,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    let mut left = RECT {
        right: 44,
        top,
        ..*client
    };
    text(
        hdc,
        state.font,
        &hour_label(0),
        &mut left,
        colour,
        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );

    let mut right = RECT {
        left: width - 44,
        top,
        ..*client
    };
    text(
        hdc,
        state.font,
        &hour_label(24),
        &mut right,
        colour,
        DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );
}

fn fill(hdc: HDC, rect: &RECT, brush: windows_sys::Win32::Graphics::Gdi::HBRUSH) {
    unsafe { FillRect(hdc, rect, brush) };
}

fn fill_brush(hdc: HDC, rect: &RECT, colour: u32) {
    let brush = unsafe { CreateSolidBrush(colour) };
    unsafe {
        FillRect(hdc, rect, brush);
        DeleteObject(brush as _);
    }
}

fn frame(hdc: HDC, rect: &RECT, colour: u32) {
    let brush = unsafe { CreateSolidBrush(colour) };
    unsafe {
        FrameRect(hdc, rect, brush);
        DeleteObject(brush as _);
    }
}

fn text(hdc: HDC, font: HFONT, content: &str, area: &mut RECT, colour: u32, flags: u32) {
    if font.is_null() {
        return;
    }
    let content = to_wide(content);
    unsafe {
        let previous = SelectObject(hdc, font as _);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, colour);
        // The count excludes the terminator that `to_wide` adds.
        DrawTextW(hdc, content.as_ptr(), content.len() as i32 - 1, area, flags);
        SelectObject(hdc, previous);
    }
}

/// Decides which switch a press means, and starts moving it.
fn grab(window: HWND, lparam: LPARAM) {
    let Some(state) = state_of(window) else {
        return;
    };
    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(window, &mut client) };

    let x = (lparam & 0xffff) as i16 as i32;
    let y = ((lparam >> 16) & 0xffff) as i16 as i32;
    let bar = bar_rect(client.right);
    if y < bar.top || y >= bar.bottom {
        return;
    }

    let light_x = x_at(client.right, unsafe { (*state).light_at });
    let dark_x = x_at(client.right, unsafe { (*state).dark_at });
    let light = (x - light_x).abs() <= (x - dark_x).abs();
    let handle_x = if light { light_x } else { dark_x };

    unsafe {
        (*state).selected_light = light;
        (*state).dragging = Some(light);
        // Taking hold of a grip keeps it under the pointer. Pressing further
        // away brings the nearer switch to where the pointer went.
        (*state).grab = if (x - handle_x).abs() <= GRAB_SLACK {
            x - handle_x
        } else {
            0
        };
        SetCapture(window);
        SetFocus(window);
    }
    move_switch(window, x);
}

/// Follows the pointer while a switch is being dragged.
fn drag(window: HWND, lparam: LPARAM) {
    let Some(state) = state_of(window) else {
        return;
    };
    if unsafe { (*state).dragging }.is_none() {
        return;
    }
    let x = (lparam & 0xffff) as i16 as i32;
    move_switch(window, x - unsafe { (*state).grab });
}

/// Moves whichever switch is being dragged to the given x.
fn move_switch(window: HWND, x: i32) {
    let Some(state) = state_of(window) else {
        return;
    };
    let Some(light) = (unsafe { (*state).dragging }) else {
        return;
    };
    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(window, &mut client) };

    apply(window, light, time_at(client.right, x));
}

/// Moves one switch to `wanted`, keeping the two apart so that there is always
/// something to switch between.
fn apply(window: HWND, light: bool, wanted: i64) {
    let Some(state) = state_of(window) else {
        return;
    };
    let wanted = wanted.clamp(0, LAST_MINUTE);

    unsafe {
        let other = if light {
            (*state).dark_at
        } else {
            (*state).light_at
        };
        let settled = separate(wanted, other, wanted < other);
        if light {
            (*state).light_at = settled;
        } else {
            (*state).dark_at = settled;
        }
    }
    invalidate(window);
    notify_parent(window);
}

/// `wanted`, nudged off `other` when the two would land on the same minute.
///
/// The two times have to differ, and this is what keeps them so without the
/// settings window having to say anything about it.
fn separate(wanted: i64, other: i64, below: bool) -> i64 {
    if wanted != other {
        return wanted;
    }
    // Give way in the direction the switch came from, unless that would take it
    // out of the day, in which case the only room left is the other way.
    let away = if below { other - 60 } else { other + 60 };
    if (0..=LAST_MINUTE).contains(&away) {
        away
    } else if below {
        other + 60
    } else {
        other - 60
    }
}

/// Moves the selected switch from the keyboard.
fn key(window: HWND, key: u32) {
    let Some(state) = state_of(window) else {
        return;
    };
    match key {
        KEY_LEFT | KEY_RIGHT => {
            let fine = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
            let step = if fine { FINE_STEP } else { STEP };
            let light = unsafe { (*state).selected_light };
            let current = unsafe {
                if light {
                    (*state).light_at
                } else {
                    (*state).dark_at
                }
            };
            let wanted = if key == KEY_LEFT {
                current - step
            } else {
                current + step
            };
            apply(window, light, wanted);
        }
        // Up and down move between the two switches, since left and right are
        // busy moving the one that is selected.
        KEY_UP | KEY_DOWN => {
            unsafe { (*state).selected_light = !(*state).selected_light };
            invalidate(window);
        }
        _ => {}
    }
}

fn notify_parent(window: HWND) {
    let parent = unsafe { GetParent(window) };
    if parent.is_null() {
        return;
    }
    let id = unsafe { GetDlgCtrlID(window) } as u32 & 0xffff;
    unsafe {
        SendMessageW(
            parent,
            WM_COMMAND,
            (CHANGED << 16 | id) as usize,
            window as isize,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_and_a_time_agree() {
        for width in [120, 360, 1000] {
            for seconds in [0, 3600, 7 * 3600, 12 * 3600, 19 * 3600, 86340] {
                let back = time_at(width, x_at(width, seconds));
                // A minute is the finest the strip can express, so a time can
                // only come back as close as that.
                assert!(
                    (back - seconds).abs() <= 60,
                    "{width}px put {seconds}s at {back}s"
                );
            }
        }
    }

    #[test]
    fn positions_are_held_inside_the_day() {
        assert_eq!(x_at(360, 0), 0);
        assert_eq!(x_at(360, SECS_PER_DAY), 360);
        assert_eq!(time_at(360, -40), 0);
        assert_eq!(time_at(360, 9000), LAST_MINUTE);
        assert_eq!(time_at(0, 100), 0, "a strip with no width has no times");
    }

    #[test]
    fn light_runs_from_its_own_switch_to_the_dark_one() {
        // Light during the day: one span, left to right, and no second one.
        assert_eq!(light_spans(7 * 3600, 19 * 3600, 240), [(70, 190), (0, 0)]);

        // Light overnight: the span wraps past midnight, so there are two.
        assert_eq!(light_spans(19 * 3600, 7 * 3600, 240), [(190, 240), (0, 70)]);
    }

    #[test]
    fn a_switch_gives_way_rather_than_sharing_a_minute() {
        // A time that is not in the way is left where it is.
        assert_eq!(separate(3600, 7200, true), 3600);

        // Landing on the other switch is nudged back the way it came.
        assert_eq!(separate(7200, 7200, true), 7140);
        assert_eq!(separate(7200, 7200, false), 7260);

        // At the ends of the day there is only one way to go, and the two still
        // come out different.
        assert_eq!(separate(0, 0, true), 60);
        assert_eq!(separate(LAST_MINUTE, LAST_MINUTE, false), LAST_MINUTE - 60);
    }

    #[test]
    fn a_time_reads_as_a_clock_face() {
        assert_eq!(clock(0), "12:00 AM");
        assert_eq!(clock(7 * 3600), "7:00 AM");
        assert_eq!(clock(11 * 3600 + 59 * SECS_PER_MINUTE), "11:59 AM");
        assert_eq!(clock(12 * 3600), "12:00 PM");
        assert_eq!(clock(12 * 3600 + 30 * SECS_PER_MINUTE), "12:30 PM");
        assert_eq!(clock(19 * 3600), "7:00 PM");
        assert_eq!(clock(23 * 3600 + 59 * SECS_PER_MINUTE), "11:59 PM");

        // The day ends where it began, and a clock face calls both of those
        // twelve, so the last minute of the axis reads as the first.
        assert_eq!(clock(SECS_PER_DAY), "12:00 AM");
    }

    #[test]
    fn hour_marks_read_as_a_clock_face() {
        assert_eq!(hour_label(0), "12 AM");
        assert_eq!(hour_label(6), "6 AM");
        assert_eq!(hour_label(12), "12 PM");
        assert_eq!(hour_label(18), "6 PM");
        assert_eq!(hour_label(24), "12 AM");
    }
}
