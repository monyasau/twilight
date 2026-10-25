//! The one and only window the user ever sees: the two daily switch times.
//!
//! This is plain Win32 rather than a dialog resource, so the executable stays a
//! single file with no resource script to maintain.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT, HGDIOBJ};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowTextW, IsDialogMessageW, IsWindow,
    LoadCursorW, MessageBoxW, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, BS_DEFPUSHBUTTON,
    CREATESTRUCTW, ES_AUTOHSCROLL, GWLP_USERDATA, IDCANCEL, IDC_ARROW, IDOK, MB_ICONWARNING, MB_OK,
    MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_SETFOCUS,
    WM_SETFONT, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_POPUP,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use twilight::config::{self, Config};

use super::win32::to_wide;

const CLASS_NAME: &str = "TwilightSettings";
const WINDOW_TITLE: &str = "Twilight";
const WINDOW_STYLE: u32 = WS_POPUP | WS_CAPTION | WS_SYSMENU;
const WINDOW_EXTENDED_STYLE: u32 = WS_EX_DLGMODALFRAME;

/// The client area, in pixels at the default dots per inch.
const CLIENT_WIDTH: i32 = 340;
const CLIENT_HEIGHT: i32 = 190;

/// The layout, in client coordinates.
const MARGIN: i32 = 16;
const LABEL_WIDTH: i32 = 90;
const INPUT_HEIGHT: i32 = 24;
const BUTTON_WIDTH: i32 = 88;
const BUTTON_HEIGHT: i32 = 30;
const HINT_HEIGHT: i32 = 34;

/// Saving and cancelling use the standard identifiers, which is what gives the
/// window Enter and Escape handling through `IsDialogMessage`.
const ID_LIGHT_LABEL: i32 = 100;
const ID_LIGHT: i32 = 101;
const ID_DARK_LABEL: i32 = 102;
const ID_DARK: i32 = 103;
const ID_HINT: i32 = 104;

/// How the dialog manager asks a window which button Enter should press, and the
/// marker in the reply that says there is one.
const DM_GETDEFID: u32 = 0x0400;
const DC_HASDEFID: isize = 0x534B;

/// Shared with the window procedure while the window exists.
struct State {
    /// Carried through untouched, since this window only edits the times.
    enabled: bool,
    light: HWND,
    dark: HWND,
    result: Option<Config>,
}

static REGISTERED: AtomicBool = AtomicBool::new(false);

/// Shows the settings window and blocks until it closes, returning the new
/// settings if the user saved them.
pub fn edit(parent: HWND, current: Config) -> Option<Config> {
    register_class();

    let state = Box::into_raw(Box::new(State {
        enabled: current.enabled,
        light: std::ptr::null_mut(),
        dark: std::ptr::null_mut(),
        result: None,
    }));

    let (width, height) = outer_size();
    let (x, y) = centred(width, height);
    let class = to_wide(CLASS_NAME);
    let title = to_wide(WINDOW_TITLE);
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EXTENDED_STYLE,
            class.as_ptr(),
            title.as_ptr(),
            WINDOW_STYLE,
            x,
            y,
            width,
            height,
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

    set_text(
        unsafe { (*state).light },
        &config::format_time_of_day(current.light_at),
    );
    set_text(
        unsafe { (*state).dark },
        &config::format_time_of_day(current.dark_at),
    );

    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus((*state).light);
        // Modal in the classic sense: the rest of the application waits.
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
        if unsafe { IsDialogMessageW(window, &message) } == 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    unsafe {
        EnableWindow(parent, 1);
        SetForegroundWindow(parent);
    }
    if quitting {
        // That quit message was consumed above; put it back for the main loop.
        unsafe { PostQuitMessage(0) };
    }

    let result = unsafe { (*state).result };
    unsafe { drop(Box::from_raw(state)) };
    result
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
        hIcon: std::ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        // `COLOR_WINDOW + 1` is how a window asks to be filled with the system
        // window colour.
        hbrBackground: 6 as *mut c_void,
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };

    if unsafe { RegisterClassW(&window_class) } != 0 {
        REGISTERED.store(true, Ordering::Relaxed);
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => {
            create_controls(window, lparam);
            0
        }
        WM_COMMAND => {
            match (wparam & 0xffff) as i32 {
                IDOK => save(window),
                IDCANCEL => {
                    DestroyWindow(window);
                }
                _ => {}
            }
            0
        }
        // A plain window has no default button, so `IsDialogMessage` would never
        // turn Enter into anything. Answering this message, which is how the
        // dialog manager asks, gives Enter the effect of pressing Save.
        DM_GETDEFID => (DC_HASDEFID << 16) | IDOK as isize,
        // Behave like a dialog when the window is activated again.
        WM_SETFOCUS => {
            if let Some(state) = state_of(window) {
                unsafe { SetFocus((*state).light) };
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(window);
            0
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

fn create_controls(window: HWND, lparam: LPARAM) {
    let state = unsafe {
        let create = lparam as *const CREATESTRUCTW;
        if create.is_null() {
            return;
        }
        let state = (*create).lpCreateParams as *mut State;
        if state.is_null() {
            return;
        }
        SetWindowLongPtrW(window, GWLP_USERDATA, state as isize);
        state
    };

    let input_x = MARGIN + LABEL_WIDTH + 8;
    let input_width = CLIENT_WIDTH - MARGIN - input_x;
    let button_y = CLIENT_HEIGHT - MARGIN - BUTTON_HEIGHT;

    control(
        window,
        "STATIC",
        "Light mode at",
        0,
        0,
        ID_LIGHT_LABEL,
        MARGIN,
        21,
        LABEL_WIDTH,
        20,
    );
    let light_input = control(
        window,
        "EDIT",
        "",
        WS_TABSTOP | ES_AUTOHSCROLL as u32,
        WS_EX_CLIENTEDGE,
        ID_LIGHT,
        input_x,
        18,
        input_width,
        INPUT_HEIGHT,
    );
    control(
        window,
        "STATIC",
        "Dark mode at",
        0,
        0,
        ID_DARK_LABEL,
        MARGIN,
        57,
        LABEL_WIDTH,
        20,
    );
    let dark_input = control(
        window,
        "EDIT",
        "",
        WS_TABSTOP | ES_AUTOHSCROLL as u32,
        WS_EX_CLIENTEDGE,
        ID_DARK,
        input_x,
        54,
        input_width,
        INPUT_HEIGHT,
    );
    control(
        window,
        "STATIC",
        "These are local times, in 24-hour HH:MM.",
        0,
        0,
        ID_HINT,
        MARGIN,
        92,
        CLIENT_WIDTH - 2 * MARGIN,
        HINT_HEIGHT,
    );
    control(
        window,
        "BUTTON",
        "Save",
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        0,
        IDOK,
        CLIENT_WIDTH - 2 * MARGIN - 2 * BUTTON_WIDTH - 8,
        button_y,
        BUTTON_WIDTH,
        BUTTON_HEIGHT,
    );
    control(
        window,
        "BUTTON",
        "Cancel",
        WS_TABSTOP,
        0,
        IDCANCEL,
        CLIENT_WIDTH - MARGIN - BUTTON_WIDTH,
        button_y,
        BUTTON_WIDTH,
        BUTTON_HEIGHT,
    );

    unsafe {
        (*state).light = light_input;
        (*state).dark = dark_input;
    }
}

#[allow(clippy::too_many_arguments)]
fn control(
    parent: HWND,
    class: &str,
    text: &str,
    styles: u32,
    extended_styles: u32,
    id: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> HWND {
    let class = to_wide(class);
    let text = to_wide(text);
    let control = unsafe {
        CreateWindowExW(
            extended_styles,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | styles,
            x,
            y,
            width,
            height,
            parent,
            id as usize as *mut c_void,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };

    if !control.is_null() {
        let font: HGDIOBJ = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
        unsafe { SendMessageW(control, WM_SETFONT, font as usize, 1) };
    }
    control
}

fn save(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };

    let light = read_text(unsafe { (*state).light });
    let dark = read_text(unsafe { (*state).dark });

    // Both fields are validated before either is accepted, so a typo in the
    // second does not silently discard the first.
    let light_at = match parse_time(&light, "The light mode time") {
        Ok(value) => value,
        Err(message) => return warn(window, &message),
    };
    let dark_at = match parse_time(&dark, "The dark mode time") {
        Ok(value) => value,
        Err(message) => return warn(window, &message),
    };
    if light_at == dark_at {
        return warn(window, "The two times must be different.");
    }

    unsafe {
        (*state).result = Some(Config {
            light_at,
            dark_at,
            enabled: (*state).enabled,
        });
        DestroyWindow(window);
    }
}

/// Parses a time field, applying exactly the rules the settings file uses.
fn parse_time(text: &str, label: &str) -> Result<i64, String> {
    config::parse_time_of_day(text)
        .ok_or_else(|| format!("{label} must be a time of day, such as 07:00."))
}

fn state_of(window: HWND) -> Option<*mut State> {
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *mut State;
    (!state.is_null()).then_some(state)
}

fn read_text(control: HWND) -> String {
    let mut buffer = [0u16; 64];
    let length = unsafe { GetWindowTextW(control, buffer.as_mut_ptr(), buffer.len() as i32) };
    let length = length.clamp(0, buffer.len() as i32) as usize;
    String::from_utf16_lossy(&buffer[..length])
}

fn set_text(control: HWND, text: &str) {
    let text = to_wide(text);
    unsafe { SetWindowTextW(control, text.as_ptr()) };
}

fn warn(window: HWND, message: &str) {
    let message = to_wide(message);
    let title = to_wide(WINDOW_TITLE);
    unsafe {
        MessageBoxW(
            window,
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING,
        )
    };
}

/// The full window size, caption and border included.
fn outer_size() -> (i32, i32) {
    let mut area = RECT {
        left: 0,
        top: 0,
        right: CLIENT_WIDTH,
        bottom: CLIENT_HEIGHT,
    };
    unsafe { AdjustWindowRectEx(&mut area, WINDOW_STYLE, 0, WINDOW_EXTENDED_STYLE) };
    (area.right - area.left, area.bottom - area.top)
}

fn centred(width: i32, height: i32) -> (i32, i32) {
    let screen_width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    ((screen_width - width) / 2, (screen_height - height) / 3)
}
