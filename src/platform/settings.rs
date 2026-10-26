//! The one and only window the user ever sees: the two daily switch times.
//!
//! This is plain Win32 rather than a dialog resource, so the executable stays a
//! single file with no resource script to maintain.
//!
//! The window leads with the day itself: a strip showing when each theme runs,
//! with the two switch times as grips that can be dragged. The times are repeated
//! as text fields below, because a field is what makes them exact and reachable
//! from the keyboard.
//!
//! Everything else is optional. Wanting a different theme in applications than in
//! Windows is the exception rather than the rule, so that choice hides behind a
//! checkbox; ticking it grows the window by one row per phase.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT, HGDIOBJ};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowTextW, IsDialogMessageW, IsWindow,
    LoadCursorW, MessageBoxW, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, BM_GETCHECK,
    BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, CBN_SELCHANGE, CBS_DROPDOWNLIST, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, CREATESTRUCTW, EN_CHANGE, ES_AUTOHSCROLL, GWLP_USERDATA, HWND_TOP,
    IDCANCEL, IDC_ARROW, IDOK, MB_ICONWARNING, MB_OK, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, WM_CLOSE, WM_COMMAND,
    WM_CREATE, WM_SETFOCUS, WM_SETFONT, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE,
    WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use twilight::config::{self, Config, Theme};
use twilight::schedule;

use super::theme;
use super::timeline;
use super::win32;
use super::win32::to_wide;

const CLASS_NAME: &str = "TwilightSettings";
const WINDOW_TITLE: &str = "Twilight";
const WINDOW_STYLE: u32 = WS_POPUP | WS_CAPTION | WS_SYSMENU;
const WINDOW_EXTENDED_STYLE: u32 = WS_EX_DLGMODALFRAME;

/// The client width, in pixels at the default dots per inch. The height depends
/// on whether the optional rows are on show.
const CLIENT_WIDTH: i32 = 400;

/// The layout, in client coordinates.
const MARGIN: i32 = 20;
const LABEL_WIDTH: i32 = 90;
const INPUT_HEIGHT: i32 = 24;
/// The dropped-down extent of a theme combo. The closed control is a single row
/// high, so this only decides how far the list unfolds.
const COMBO_HEIGHT: i32 = 120;
const BUTTON_WIDTH: i32 = 88;
const BUTTON_HEIGHT: i32 = 30;
/// Where the strip sits, above the switch times it stands for.
const STRIP_Y: i32 = 18;
/// Room for the explanatory text, which gains a line when the optional rows are
/// showing and have to be explained.
const HINT_HEIGHT: i32 = 20;
const HINT_HEIGHT_ADVANCED: i32 = 38;
/// The vertical space one phase's optional "Apps"/"System" row takes up.
const OPTION_ROW: i32 = 29;
/// The distance from one row of controls to the next.
const ROW_GAP: i32 = 30;
/// Where the checkbox sits, between the strip and the first switch time.
const ADVANCED_Y: i32 = STRIP_Y + timeline::HEIGHT + 14;

/// Saving and cancelling use the standard identifiers, which is what gives the
/// window Enter and Escape handling through `IsDialogMessage`.
const ID_LIGHT_LABEL: i32 = 100;
const ID_LIGHT: i32 = 101;
const ID_DARK_LABEL: i32 = 102;
const ID_DARK: i32 = 103;
const ID_HINT: i32 = 104;
const ID_LIGHT_APPS_LABEL: i32 = 105;
const ID_LIGHT_APPS: i32 = 106;
const ID_LIGHT_SYSTEM_LABEL: i32 = 107;
const ID_LIGHT_SYSTEM: i32 = 108;
const ID_DARK_APPS_LABEL: i32 = 109;
const ID_DARK_APPS: i32 = 110;
const ID_DARK_SYSTEM_LABEL: i32 = 111;
const ID_DARK_SYSTEM: i32 = 112;
const ID_ADVANCED: i32 = 113;
const ID_PREVIEW: i32 = 114;
const ID_TIMELINE: i32 = 115;

/// The combo box items, in the order `select_theme` and `read_theme` assume.
const THEMES: [(Theme, &str); 2] = [(Theme::Light, "Light"), (Theme::Dark, "Dark")];

/// `BST_CHECKED`: what a checkbox reports through `BM_GETCHECK`. It is declared
/// in the Controls header, which Twilight does not otherwise use, so it is
/// spelled out here rather than pulling in another `windows-sys` feature.
const BST_CHECKED: usize = 1;

/// How the dialog manager asks a window which button Enter should press, and the
/// marker in the reply that says there is one.
const DM_GETDEFID: u32 = 0x0400;
const DC_HASDEFID: isize = 0x534B;

/// Every control in the window, kept so the layout can be applied again when the
/// optional rows appear or disappear.
struct Fields {
    timeline: HWND,
    advanced: HWND,
    light_label: HWND,
    light_time: HWND,
    light_apps_label: HWND,
    light_apps: HWND,
    light_system_label: HWND,
    light_system: HWND,
    dark_label: HWND,
    dark_time: HWND,
    dark_apps_label: HWND,
    dark_apps: HWND,
    dark_system_label: HWND,
    dark_system: HWND,
    hint: HWND,
    preview: HWND,
    save: HWND,
    cancel: HWND,
}

/// Shared with the window procedure while the window exists.
struct State {
    /// Carried through untouched, since the window has no control for it.
    enabled: bool,
    /// The settings the window was opened with. The schedule they describe says
    /// which phase a preview should show first.
    original: Config,
    /// Whether the optional app and Windows rows are on show.
    advanced: bool,
    /// The phase the preview is showing, if one is running.
    previewing: Option<bool>,
    /// The themes in force before the first preview, to put back on close.
    before_preview: Option<(Theme, Theme)>,
    fields: Fields,
    result: Option<Config>,
}

/// Where every control sits, in client coordinates, for one level of detail.
#[derive(Clone, Copy)]
struct Layout {
    strip_y: i32,
    light_label_y: i32,
    light_input_y: i32,
    light_option_label_y: i32,
    light_option_y: i32,
    dark_label_y: i32,
    dark_input_y: i32,
    dark_option_label_y: i32,
    dark_option_y: i32,
    hint_y: i32,
    hint_height: i32,
    button_y: i32,
    client_height: i32,
}

impl Layout {
    fn new(advanced: bool) -> Layout {
        // The strip comes first, then the checkbox, then the switch times. The
        // checkbox keeps its place while the optional rows grow the window, so
        // the times are what move.
        let mut y = ADVANCED_Y + 20 + 10;
        let light_label_y = y;
        let light_input_y = y - 3;
        y += ROW_GAP;

        let (light_option_label_y, light_option_y) = if advanced { (y, y - 3) } else { (0, 0) };
        if advanced {
            y += OPTION_ROW;
        }

        let dark_label_y = y;
        let dark_input_y = y - 3;
        y += ROW_GAP;

        let (dark_option_label_y, dark_option_y) = if advanced { (y, y - 3) } else { (0, 0) };
        if advanced {
            y += OPTION_ROW;
        }

        let hint_y = y + 9;
        let hint_height = if advanced {
            HINT_HEIGHT_ADVANCED
        } else {
            HINT_HEIGHT
        };
        let button_y = hint_y + hint_height + 12;

        Layout {
            strip_y: STRIP_Y,
            light_label_y,
            light_input_y,
            light_option_label_y,
            light_option_y,
            dark_label_y,
            dark_input_y,
            dark_option_label_y,
            dark_option_y,
            hint_y,
            hint_height,
            button_y,
            client_height: button_y + BUTTON_HEIGHT + MARGIN,
        }
    }
}

static REGISTERED: AtomicBool = AtomicBool::new(false);

/// Shows the settings window and blocks until it closes, returning the new
/// settings if the user saved them.
pub fn edit(parent: HWND, current: Config) -> Option<Config> {
    register_class();

    let advanced = uses_split(&current);
    let state = Box::into_raw(Box::new(State {
        enabled: current.enabled,
        original: current,
        advanced,
        previewing: None,
        before_preview: None,
        fields: unsafe { std::mem::zeroed() },
        result: None,
    }));

    let (width, height) = outer_size(Layout::new(advanced).client_height);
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

    let fields = unsafe { &(*state).fields };
    set_text(
        fields.light_time,
        &config::format_time_of_day(current.light_at),
    );
    set_text(
        fields.dark_time,
        &config::format_time_of_day(current.dark_at),
    );
    select_theme(fields.light_apps, current.light_apps);
    select_theme(fields.light_system, current.light_system);
    select_theme(fields.dark_apps, current.dark_apps);
    select_theme(fields.dark_system, current.dark_system);
    timeline::set_times(fields.timeline, current.light_at, current.dark_at);

    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus(fields.light_time);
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

    // A preview only lends the theme while the window is open, so what was in
    // force before it goes back now, whether the user saved or not.
    if let Some((apps, system)) = unsafe { (*state).before_preview } {
        let _ = theme::apply(apps, system);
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

/// Whether the settings ask for a different theme in apps than in Windows, which
/// is the only reason the optional rows are worth showing.
fn uses_split(config: &Config) -> bool {
    config.light_apps != config.light_system || config.dark_apps != config.dark_system
}

fn register_class() {
    if REGISTERED.load(Ordering::Relaxed) {
        return;
    }
    timeline::register();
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
            let id = (wparam & 0xffff) as i32;
            let notification = (wparam >> 16) as u32;
            match id {
                IDOK => save(window),
                IDCANCEL => {
                    DestroyWindow(window);
                }
                ID_PREVIEW => preview(window),
                ID_ADVANCED => set_advanced(window),
                // Dragging a grip on the strip.
                ID_TIMELINE if notification == timeline::CHANGED => sync_from_timeline(window),
                // Typing a time into one of the fields.
                ID_LIGHT | ID_DARK if notification == EN_CHANGE => push_to_timeline(window),
                // While a preview is up, choosing another theme shows it at once.
                ID_LIGHT_APPS | ID_LIGHT_SYSTEM | ID_DARK_APPS | ID_DARK_SYSTEM
                    if notification == CBN_SELCHANGE =>
                {
                    show_preview(window)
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
                unsafe { SetFocus((*state).fields.light_time) };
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

    // Every control is created at nothing and placed by `place_controls`, so
    // there is one description of the layout rather than two that can drift.
    let fields = unsafe { &mut (*state).fields };
    fields.timeline = timeline::create(window, ID_TIMELINE);
    if !fields.timeline.is_null() {
        let font: HGDIOBJ = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
        unsafe { SendMessageW(fields.timeline, WM_SETFONT, font as usize, 1) };
    }
    fields.advanced = control(
        window,
        "BUTTON",
        "Choose app and Windows themes separately",
        WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        0,
        ID_ADVANCED,
    );
    fields.light_label = control(window, "STATIC", "Light mode at", 0, 0, ID_LIGHT_LABEL);
    fields.light_time = control(
        window,
        "EDIT",
        "",
        WS_TABSTOP | ES_AUTOHSCROLL as u32,
        WS_EX_CLIENTEDGE,
        ID_LIGHT,
    );
    fields.light_apps_label = control(window, "STATIC", "Apps", 0, 0, ID_LIGHT_APPS_LABEL);
    fields.light_apps = theme_combo(window, ID_LIGHT_APPS);
    fields.light_system_label = control(window, "STATIC", "System", 0, 0, ID_LIGHT_SYSTEM_LABEL);
    fields.light_system = theme_combo(window, ID_LIGHT_SYSTEM);
    fields.dark_label = control(window, "STATIC", "Dark mode at", 0, 0, ID_DARK_LABEL);
    fields.dark_time = control(
        window,
        "EDIT",
        "",
        WS_TABSTOP | ES_AUTOHSCROLL as u32,
        WS_EX_CLIENTEDGE,
        ID_DARK,
    );
    fields.dark_apps_label = control(window, "STATIC", "Apps", 0, 0, ID_DARK_APPS_LABEL);
    fields.dark_apps = theme_combo(window, ID_DARK_APPS);
    fields.dark_system_label = control(window, "STATIC", "System", 0, 0, ID_DARK_SYSTEM_LABEL);
    fields.dark_system = theme_combo(window, ID_DARK_SYSTEM);
    fields.hint = control(window, "STATIC", "", 0, 0, ID_HINT);
    fields.preview = control(window, "BUTTON", "Preview", WS_TABSTOP, 0, ID_PREVIEW);
    fields.save = control(
        window,
        "BUTTON",
        "Save",
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        0,
        IDOK,
    );
    fields.cancel = control(window, "BUTTON", "Cancel", WS_TABSTOP, 0, IDCANCEL);

    if unsafe { (*state).advanced } {
        check(fields.advanced, true);
    }
    place_controls(window);
    set_tab_order(fields);
}

/// Puts the controls in the order the tab key should walk them.
///
/// `IsDialogMessage` follows the z-order, and a control created later sits above
/// one created earlier, so the order has to be stated rather than left to fall
/// out of the order things happen to be created in.
fn set_tab_order(fields: &Fields) {
    let order = [
        fields.timeline,
        fields.advanced,
        fields.light_time,
        fields.light_apps,
        fields.light_system,
        fields.dark_time,
        fields.dark_apps,
        fields.dark_system,
        fields.preview,
        fields.save,
        fields.cancel,
    ];

    // Each control is placed directly below the one before it, which puts the
    // first at the top of the z-order and so first in the tab order.
    let mut above = HWND_TOP;
    for control in order {
        if control.is_null() {
            continue;
        }
        unsafe {
            SetWindowPos(
                control,
                above,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        above = control;
    }
}

/// Puts every control where the current level of detail wants it, and shows or
/// hides the rows the checkbox governs.
fn place_controls(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let advanced = unsafe { (*state).advanced };
    let layout = Layout::new(advanced);
    let fields = unsafe { &(*state).fields };

    let input_x = MARGIN + LABEL_WIDTH + 8;
    let input_width = CLIENT_WIDTH - MARGIN - input_x;
    let option_x = MARGIN + 16;
    let option_label_width = 44;
    let option_combo_x = option_x + option_label_width + 8;
    let option_combo_width = 96;
    let system_x = 198;
    let system_label_width = 56;
    let system_combo_x = system_x + system_label_width + 8;
    let system_combo_width = CLIENT_WIDTH - MARGIN - system_combo_x;
    let full_width = CLIENT_WIDTH - 2 * MARGIN;
    let save_x = CLIENT_WIDTH - 2 * MARGIN - 2 * BUTTON_WIDTH - 8;
    let cancel_x = CLIENT_WIDTH - MARGIN - BUTTON_WIDTH;

    place(
        fields.timeline,
        MARGIN,
        layout.strip_y,
        full_width,
        timeline::HEIGHT,
    );
    place(fields.advanced, MARGIN, ADVANCED_Y, full_width, 20);
    place(
        fields.light_label,
        MARGIN,
        layout.light_label_y,
        LABEL_WIDTH,
        20,
    );
    place(
        fields.light_time,
        input_x,
        layout.light_input_y,
        input_width,
        INPUT_HEIGHT,
    );
    place(
        fields.light_apps_label,
        option_x,
        layout.light_option_label_y,
        option_label_width,
        20,
    );
    place(
        fields.light_apps,
        option_combo_x,
        layout.light_option_y,
        option_combo_width,
        COMBO_HEIGHT,
    );
    place(
        fields.light_system_label,
        system_x,
        layout.light_option_label_y,
        system_label_width,
        20,
    );
    place(
        fields.light_system,
        system_combo_x,
        layout.light_option_y,
        system_combo_width,
        COMBO_HEIGHT,
    );
    place(
        fields.dark_label,
        MARGIN,
        layout.dark_label_y,
        LABEL_WIDTH,
        20,
    );
    place(
        fields.dark_time,
        input_x,
        layout.dark_input_y,
        input_width,
        INPUT_HEIGHT,
    );
    place(
        fields.dark_apps_label,
        option_x,
        layout.dark_option_label_y,
        option_label_width,
        20,
    );
    place(
        fields.dark_apps,
        option_combo_x,
        layout.dark_option_y,
        option_combo_width,
        COMBO_HEIGHT,
    );
    place(
        fields.dark_system_label,
        system_x,
        layout.dark_option_label_y,
        system_label_width,
        20,
    );
    place(
        fields.dark_system,
        system_combo_x,
        layout.dark_option_y,
        system_combo_width,
        COMBO_HEIGHT,
    );
    place(
        fields.hint,
        MARGIN,
        layout.hint_y,
        full_width,
        layout.hint_height,
    );
    place(
        fields.preview,
        MARGIN,
        layout.button_y,
        BUTTON_WIDTH,
        BUTTON_HEIGHT,
    );
    place(
        fields.save,
        save_x,
        layout.button_y,
        BUTTON_WIDTH,
        BUTTON_HEIGHT,
    );
    place(
        fields.cancel,
        cancel_x,
        layout.button_y,
        BUTTON_WIDTH,
        BUTTON_HEIGHT,
    );

    for optional in [
        fields.light_apps_label,
        fields.light_apps,
        fields.light_system_label,
        fields.light_system,
        fields.dark_apps_label,
        fields.dark_apps,
        fields.dark_system_label,
        fields.dark_system,
    ] {
        unsafe { ShowWindow(optional, if advanced { SW_SHOW } else { SW_HIDE }) };
    }

    update_hint(window);
}

/// Grows or shrinks the window to fit the current level of detail.
fn resize_window(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let advanced = unsafe { (*state).advanced };
    let (width, height) = outer_size(Layout::new(advanced).client_height);
    unsafe {
        SetWindowPos(
            window,
            std::ptr::null_mut(),
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

fn place(control: HWND, x: i32, y: i32, width: i32, height: i32) {
    if control.is_null() {
        return;
    }
    unsafe {
        SetWindowPos(
            control,
            std::ptr::null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

/// Shows or hides the rows that only matter when the two themes differ.
fn set_advanced(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let checkbox = unsafe { (*state).fields.advanced };
    let checked = unsafe { SendMessageW(checkbox, BM_GETCHECK, 0, 0) } == BST_CHECKED as isize;
    unsafe { (*state).advanced = checked };

    place_controls(window);
    resize_window(window);
}

/// Lends the theme to the desktop so the times can be judged before saving.
///
/// Repeated presses alternate between the two phases, starting with whichever
/// one the schedule is not showing at the moment.
fn preview(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };

    // What is in force now is what closing the window puts back, so it is only
    // worth taking once.
    if unsafe { (*state).before_preview }.is_none() {
        unsafe { (*state).before_preview = theme::current() };
    }

    let showing = match unsafe { (*state).previewing } {
        Some(light) => !light,
        None => !scheduled_light(unsafe { &(*state).original }),
    };
    unsafe { (*state).previewing = Some(showing) };
    show_preview(window);
}

/// Applies the phase the preview is showing, if one is running.
fn show_preview(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let Some(light) = (unsafe { (*state).previewing }) else {
        return;
    };

    let fields = unsafe { &(*state).fields };
    let (apps, system) = if light {
        (
            read_theme(fields.light_apps),
            read_theme(fields.light_system),
        )
    } else {
        (read_theme(fields.dark_apps), read_theme(fields.dark_system))
    };
    let _ = theme::apply(apps, system);
    update_hint(window);
}

/// Which phase the schedule calls for at this moment.
fn scheduled_light(config: &Config) -> bool {
    schedule::plan(
        win32::local_seconds_of_day(),
        config.light_at,
        config.dark_at,
    )
    .light
}

/// Copies the strip's times into the text fields after a grip has been moved.
///
/// Both sides report every change, so each only writes when the value it holds is
/// genuinely different. That is what keeps the pair from passing the same time
/// back and forth for ever.
fn sync_from_timeline(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let fields = unsafe { &(*state).fields };
    let Some((light_at, dark_at)) = timeline::times(fields.timeline) else {
        return;
    };

    let light = config::format_time_of_day(light_at);
    let dark = config::format_time_of_day(dark_at);
    if read_text(fields.light_time) != light {
        set_text(fields.light_time, &light);
    }
    if read_text(fields.dark_time) != dark {
        set_text(fields.dark_time, &dark);
    }

    if unsafe { (*state).previewing }.is_some() {
        show_preview(window);
    }
}

/// Carries a typed time over to the strip.
///
/// Both fields have to name a real time before either is taken, so a half typed
/// time leaves the strip where it is rather than making it jump.
fn push_to_timeline(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let fields = unsafe { &(*state).fields };
    let light = config::parse_time_of_day(&read_text(fields.light_time));
    let dark = config::parse_time_of_day(&read_text(fields.dark_time));

    if let (Some(light_at), Some(dark_at)) = (light, dark) {
        if light_at != dark_at {
            timeline::set_times(fields.timeline, light_at, dark_at);
        }
    }
}

fn update_hint(window: HWND) {
    let Some(state) = state_of(window) else {
        return;
    };
    let advanced = unsafe { (*state).advanced };
    let previewing = unsafe { (*state).previewing };
    let hint = unsafe { (*state).fields.hint };
    set_text(hint, &hint_text(advanced, previewing));
}

fn hint_text(advanced: bool, previewing: Option<bool>) -> String {
    let mut text = String::from("Times are local, in 24-hour HH:MM.");
    if let Some(light) = previewing {
        let mode = if light { "light" } else { "dark" };
        let _ = write!(text, "\nPreviewing {mode} mode. Nothing is saved yet.");
    } else if advanced {
        text.push_str("\nApps is the app theme; System is the Windows theme.");
    }
    text
}

/// Creates a theme combo box, already filled with both themes.
fn theme_combo(parent: HWND, id: i32) -> HWND {
    let combo = control(
        parent,
        "COMBOBOX",
        "",
        CBS_DROPDOWNLIST as u32 | WS_TABSTOP | WS_VSCROLL,
        0,
        id,
    );

    for (_, label) in THEMES {
        let label = to_wide(label);
        unsafe { SendMessageW(combo, CB_ADDSTRING, 0, label.as_ptr() as isize) };
    }
    combo
}

/// Selects the combo box item that stands for `theme`.
fn select_theme(combo: HWND, theme: Theme) {
    let index = THEMES
        .iter()
        .position(|(item, _)| *item == theme)
        .unwrap_or_default();
    unsafe { SendMessageW(combo, CB_SETCURSEL, index, 0) };
}

/// The theme selected in a combo box, which always has one.
fn read_theme(combo: HWND) -> Theme {
    let index = unsafe { SendMessageW(combo, CB_GETCURSEL, 0, 0) };
    THEMES
        .get(index as usize)
        .map(|(theme, _)| *theme)
        .unwrap_or(THEMES[0].0)
}

fn check(checkbox: HWND, checked: bool) {
    let state = if checked { BST_CHECKED } else { 0 };
    unsafe { SendMessageW(checkbox, BM_SETCHECK, state, 0) };
}

fn control(
    parent: HWND,
    class: &str,
    text: &str,
    styles: u32,
    extended_styles: u32,
    id: i32,
) -> HWND {
    let class = to_wide(class);
    let text = to_wide(text);
    let control = unsafe {
        CreateWindowExW(
            extended_styles,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | styles,
            0,
            0,
            0,
            0,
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
    let fields = unsafe { &(*state).fields };

    let light = read_text(fields.light_time);
    let dark = read_text(fields.dark_time);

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
            light_apps: read_theme(fields.light_apps),
            light_system: read_theme(fields.light_system),
            dark_apps: read_theme(fields.dark_apps),
            dark_system: read_theme(fields.dark_system),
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
    if control.is_null() {
        return;
    }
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

/// The full window size for a given client height, caption and border included.
fn outer_size(client_height: i32) -> (i32, i32) {
    let mut area = RECT {
        left: 0,
        top: 0,
        right: CLIENT_WIDTH,
        bottom: client_height,
    };
    unsafe { AdjustWindowRectEx(&mut area, WINDOW_STYLE, 0, WINDOW_EXTENDED_STYLE) };
    (area.right - area.left, area.bottom - area.top)
}

fn centred(width: i32, height: i32) -> (i32, i32) {
    let screen_width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    ((screen_width - width) / 2, (screen_height - height) / 3)
}
