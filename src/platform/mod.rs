//! The Windows side of Twilight: a hidden window that owns the tray icon, wakes
//! up exactly at the two switch points, and keeps the theme in step.
//!
//! The scheduling rules themselves live in the `twilight` library; this module
//! is only concerned with talking to Windows.

mod autostart;
mod icon;
mod registry;
mod settings;
mod theme;
mod timeline;
mod tray;
mod win32;

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostQuitMessage, RegisterClassW, SetTimer, TranslateMessage, WM_CLOSE, WM_DESTROY,
    WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_TIMECHANGE, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};

use twilight::config::{self, Config, Theme};
use twilight::schedule::{self, Plan};

use self::tray::{Command, Tray, WM_TRAY_ICON};
use self::win32::to_wide;

/// The window class and title. The window is never shown; it exists to receive
/// the tray icon's messages, the timer and the system notifications.
const CLASS_NAME: &str = "TwilightWindow";
const WINDOW_TITLE: &str = "Twilight";

/// Identifier of the single timer, which fires at the next theme change.
const TIMER_ID: usize = 1;

/// Bounds for the timer interval. The lower bound keeps a plan that is somehow
/// already due from spinning; the upper bound is the most `SetTimer` accepts.
const MIN_TIMER_MS: u64 = 1_000;
const MAX_TIMER_MS: u64 = i32::MAX as u64;

/// `WM_POWERBROADCAST` notifications that mean the machine has just woken up.
const PBT_APMRESUMESUSPEND: u32 = 0x0007;
const PBT_APMRESUMEAUTOMATIC: u32 = 0x0012;

thread_local! {
    /// All state lives on the thread that runs the message loop, so a plain
    /// `RefCell` is enough. Borrows are always short and are never held across a
    /// call that can pump messages (a menu, a message box, the settings window),
    /// because such a call would re-enter the window procedure.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct App {
    window: HWND,
    config: Config,
    tray: Tray,
    /// The app and Windows themes currently applied, or `None` before the first
    /// attempt.
    applied: Option<(Theme, Theme)>,
    plan: Option<Plan>,
    settings_open: bool,
    /// The last failure, shown in place of the status until it is resolved.
    error: Option<String>,
}

/// Reports a problem that stopped Twilight from starting at all.
pub fn report_fatal(message: &str) {
    win32::fatal(message);
}

/// Runs Twilight until the user quits. Only returns on failure or shutdown.
pub fn run() -> Result<(), String> {
    win32::claim_single_instance()?;

    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    if instance.is_null() {
        return Err("Twilight could not find its own module handle.".into());
    }
    let icon = icon::load();
    let class_name = to_wide(CLASS_NAME);

    let window_class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: icon,
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    if unsafe { RegisterClassW(&window_class) } == 0 {
        return Err(format!(
            "Twilight could not register its window class (error {}).",
            win32::last_error()
        ));
    }

    let title = to_wide(WINDOW_TITLE);
    let window = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return Err(format!(
            "Twilight could not create its window (error {}).",
            win32::last_error()
        ));
    }

    // The tray icon is created before the state is published, so that the window
    // procedure only ever sees a fully initialised application.
    let tray = Tray::add(window, icon, WINDOW_TITLE);
    // A missing or unusable settings file is not a problem: the defaults apply.
    let stored = config::default_path().as_deref().and_then(config::load);

    APP.with(|slot| {
        *slot.borrow_mut() = Some(App {
            window,
            config: stored.unwrap_or_default(),
            tray,
            applied: theme::current(),
            plan: None,
            settings_open: false,
            error: None,
        });
    });

    // The schedule is applied and the timer armed before anything can ask to
    // change the theme. `refresh` re-asserts the schedule whenever the settings
    // change, so on a first run this has to happen before the window opens, or
    // the first preview would be overwritten the moment it was applied.
    refresh();

    // On a first run the settings window opens once, with the defaults filled in,
    // so the switch points can be adjusted straight away.
    if stored.is_none() {
        open_settings();
    }

    message_loop()
}

fn message_loop() -> Result<(), String> {
    let mut message = unsafe { std::mem::zeroed() };
    loop {
        let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
        if result == 0 {
            return Ok(());
        }
        if result == -1 {
            return Err(format!(
                "Twilight stopped: its message loop failed (error {}).",
                win32::last_error()
            ));
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => refresh(),
        WM_TRAY_ICON => on_tray_message(lparam as u32),
        WM_POWERBROADCAST => {
            let notification = wparam as u32;
            if notification == PBT_APMRESUMEAUTOMATIC || notification == PBT_APMRESUMESUSPEND {
                // The timer does not fire while the machine is asleep, so work
                // out where we are again now that it has woken.
                refresh();
            }
        }
        // The clock moved, or the time zone or daylight saving rules changed, so
        // the time of day the timer was armed against is no longer trustworthy.
        WM_TIMECHANGE | WM_SETTINGCHANGE => refresh(),
        WM_CLOSE => {
            DestroyWindow(window);
        }
        WM_DESTROY => {
            state(|app| app.tray.remove());
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    0
}

/// Works out the current theme, applies it, and arms the timer for the next change.
fn refresh() {
    let Some((window, config)) = state(|app| (app.window, app.config)) else {
        return;
    };

    // Nothing to schedule while automatic switching is off.
    if !config.enabled {
        unsafe { KillTimer(window, TIMER_ID) };
        state(|app| app.plan = None);
        update_tooltip();
        return;
    }

    let plan = schedule::plan(
        win32::local_seconds_of_day(),
        config.light_at,
        config.dark_at,
    );

    let themes = (config.apps(plan.light), config.system(plan.light));
    if state(|app| app.applied != Some(themes)).unwrap_or(false) {
        // The recorded themes are updated first, so the settings-changed message
        // that `apply` broadcasts cannot lead back here and loop.
        state(|app| app.applied = Some(themes));
        let failure = theme::apply(themes.0, themes.1).err();
        state(|app| app.error = failure.map(|error| error.to_string()));
    }

    state(|app| app.plan = Some(plan));
    schedule_timer(window, plan.delay_secs);
    update_tooltip();
}

fn schedule_timer(window: HWND, seconds_from_now: i64) {
    let milliseconds = (seconds_from_now.max(0) as u64)
        .saturating_mul(1_000)
        .clamp(MIN_TIMER_MS, MAX_TIMER_MS) as u32;
    unsafe { SetTimer(window, TIMER_ID, milliseconds, None) };
}

fn update_tooltip() {
    if let Some(text) = state(|app| status_text(app)) {
        state(|app| app.tray.set_tooltip(&text));
    }
}

/// The line shown in the tray tooltip and at the top of the menu.
fn status_text(app: &App) -> String {
    if let Some(error) = &app.error {
        return format!("Twilight — {error}");
    }
    if !app.config.enabled {
        return "Twilight — automatic switching is off".into();
    }

    let Some(plan) = app.plan else {
        return "Twilight — waiting for the next change".into();
    };
    let theme = if plan.light {
        "Light mode"
    } else {
        "Dark mode"
    };

    format!(
        "Twilight — {theme} until {}",
        config::format_time_of_day(plan.next_transition)
    )
}

fn on_tray_message(notification: u32) {
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_CONTEXTMENU: u32 = 0x007B;

    if notification != WM_LBUTTONUP
        && notification != WM_RBUTTONUP
        && notification != WM_CONTEXTMENU
    {
        return;
    }

    // Everything the menu needs is copied out first: showing the menu enters a
    // nested message loop, and the state must not be borrowed while it runs.
    let Some((window, status, enabled, settings_open)) = state(|app| {
        (
            app.window,
            status_text(app),
            app.config.enabled,
            app.settings_open,
        )
    }) else {
        return;
    };
    if settings_open {
        return;
    }
    let autostart = autostart::is_enabled();

    if let Some(command) = tray::show_menu(window, &status, enabled, autostart) {
        match command {
            Command::Toggle => toggle(),
            Command::Settings => open_settings(),
            Command::ToggleAutostart => toggle_autostart(),
            Command::Quit => quit(),
        }
    }
}

fn toggle() {
    let Some(config) = state(|app| app.config) else {
        return;
    };

    let config = Config {
        enabled: !config.enabled,
        ..config
    };
    save_config(&config);
    state(|app| app.config = config);
    refresh();
}

fn toggle_autostart() {
    if let Err(error) = autostart::set(!autostart::is_enabled()) {
        win32::warn(&format!(
            "Twilight could not update the startup entry.\n\n{error}"
        ));
    }
}

fn open_settings() {
    let Some((window, config)) = state(|app| (app.window, app.config)) else {
        return;
    };

    state(|app| app.settings_open = true);
    // Cancelling keeps whatever the window opened with, which on a first run is
    // the default schedule.
    let updated = settings::edit(window, config).unwrap_or(config);
    state(|app| app.settings_open = false);

    if updated != config {
        save_config(&updated);
        state(|app| app.config = updated);
        refresh();
    }
}

fn quit() {
    if let Some(window) = state(|app| app.window) {
        unsafe { DestroyWindow(window) };
    }
}

fn save_config(config: &Config) {
    let Some(path) = config::default_path() else {
        return;
    };
    if let Err(error) = config::save(&path, config) {
        state(|app| app.error = Some(format!("could not save settings: {error}")));
    }
}

/// Borrows the application state for the duration of `inspect`.
fn state<R>(inspect: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|slot| slot.borrow_mut().as_mut().map(inspect))
}
