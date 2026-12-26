//! The Windows side of Twilight: a hidden window that owns the tray icon, wakes
//! up exactly at the two switch points, and keeps the theme in step.
//!
//! The scheduling rules themselves live in the `twilight` library; this module
//! is only concerned with talking to Windows.

mod autostart;
mod flyout;
mod icon;
mod registry;
mod settings;
mod theme;
mod tray;
mod ui;
mod win32;

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostQuitMessage, RegisterClassW, SetTimer, TranslateMessage, WM_CLOSE, WM_DESTROY,
    WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_TIMECHANGE, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};

use twilight::config::{self, Config, Theme};
use twilight::schedule::{self, Plan, SECS_PER_DAY};

use self::flyout::{Action, Command, Model, WM_FLYOUT_COMMAND};
use self::tray::{Tray, WM_TRAY_ICON};
use self::ui::{clock, countdown};
use self::win32::to_wide;

/// The window class and title. The window is never shown; it exists to receive
/// the tray icon's messages, the timer and the system notifications.
const CLASS_NAME: &str = "TwilightWindow";
const WINDOW_TITLE: &str = "Twilight";
/// How the tray tooltip names the application.
const TOOLTIP_NAME: &str = "Twilight";

/// Identifier of the timer that fires at the next theme change.
const TIMER_ID: usize = 1;
/// Identifier of the timer that keeps the tooltip's countdown current.
const TOOLTIP_TIMER_ID: usize = 2;
const TOOLTIP_TIMER_MS: u32 = 60_000;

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
    /// A temporary override from the flyout, if one is running.
    hold: Option<Hold>,
    settings_open: bool,
    /// The last failure, shown in place of the status until it is resolved.
    error: Option<String>,
}

/// A phase kept in force regardless of the schedule, until a moment that is
/// counted on the tick clock (which keeps running while the machine sleeps).
#[derive(Clone, Copy, Debug)]
struct Hold {
    light: bool,
    until_tick: u64,
    /// The same moment as a time of day, for showing.
    until: i64,
}

/// Reports a problem that stopped Twilight from starting at all.
pub fn report_fatal(message: &str) {
    win32::fatal(message);
}

/// Runs Twilight until the user quits. Only returns on failure or shutdown.
pub fn run() -> Result<(), String> {
    win32::claim_single_instance()?;
    // Drawn at the real DPI of each monitor rather than stretched by Windows.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    ui::start();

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
    let tray = Tray::add(window, icon, TOOLTIP_NAME);
    // A missing or unusable settings file is not a problem: the defaults apply.
    let stored = config::default_path().as_deref().and_then(config::load);

    APP.with(|slot| {
        *slot.borrow_mut() = Some(App {
            window,
            config: stored.unwrap_or_default(),
            tray,
            applied: theme::current(),
            hold: None,
            settings_open: false,
            error: None,
        });
    });

    // The schedule is applied and the timer armed before anything can ask to
    // change the theme. `refresh` re-asserts the schedule whenever the settings
    // change, so on a first run this has to happen before the window opens, or
    // the first preview would be overwritten the moment it was applied.
    refresh();
    unsafe { SetTimer(window, TOOLTIP_TIMER_ID, TOOLTIP_TIMER_MS, None) };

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
        WM_TIMER if wparam == TOOLTIP_TIMER_ID => update_tooltip(),
        WM_TIMER => refresh(),
        WM_TRAY_ICON => on_tray_message(lparam as u32),
        WM_FLYOUT_COMMAND => {
            if let Some(command) = Command::from_id(wparam) {
                on_command(command);
            }
        }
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
        state(|app| app.hold = None);
        update_tooltip();
        return;
    }

    let plan = schedule::plan(
        win32::local_seconds_of_day(),
        config.light_at,
        config.dark_at,
    );

    // An override from the flyout wins until its moment comes, and then simply
    // lapses: the schedule takes over from wherever it has got to.
    let tick = unsafe { GetTickCount64() };
    let hold = state(|app| app.hold)
        .flatten()
        .filter(|hold| hold.until_tick > tick + 500);
    state(|app| app.hold = hold);
    let (light, wait_ms) = match hold {
        Some(hold) => (hold.light, hold.until_tick - tick),
        None => (
            plan.light,
            (plan.delay_secs.max(0) as u64).saturating_mul(1_000),
        ),
    };

    let themes = (config.apps(light), config.system(light));
    if state(|app| app.applied != Some(themes)).unwrap_or(false) {
        // The recorded themes are updated first, so the settings-changed message
        // that `apply` broadcasts cannot lead back here and loop.
        state(|app| app.applied = Some(themes));
        let failure = theme::apply(themes.0, themes.1).err();
        state(|app| app.error = failure.map(|error| error.to_string()));
    }

    schedule_timer(window, wait_ms);
    update_tooltip();
}

fn schedule_timer(window: HWND, milliseconds_from_now: u64) {
    let milliseconds = milliseconds_from_now.clamp(MIN_TIMER_MS, MAX_TIMER_MS) as u32;
    unsafe { SetTimer(window, TIMER_ID, milliseconds, None) };
}

fn update_tooltip() {
    if let Some(text) = state(|app| status_text(app)) {
        state(|app| app.tray.set_tooltip(&text));
    }
}

/// The line shown in the tray tooltip.
fn status_text(app: &App) -> String {
    let (title, detail) = status_lines(app);
    format!("{TOOLTIP_NAME} — {title}. {detail}")
}

/// Where the schedule stands at this moment, or `None` while switching is off.
///
/// Worked out afresh each time rather than kept from the last switch, so a
/// countdown read hours later is still right.
fn current_plan(config: &Config) -> Option<Plan> {
    config.enabled.then(|| {
        schedule::plan(
            win32::local_seconds_of_day(),
            config.light_at,
            config.dark_at,
        )
    })
}

/// What the theme is doing, as a title and a line of detail. The tooltip and
/// the flyout both say it this way.
fn status_lines(app: &App) -> (String, String) {
    if let Some(error) = &app.error {
        return ("Something went wrong".into(), error.clone());
    }
    if !app.config.enabled {
        return ("Paused".into(), "Automatic switching is off".into());
    }
    if let Some(hold) = app.hold {
        return (
            format!("{} for now", phase_name(hold.light)),
            format!("Back on schedule at {}", clock(hold.until)),
        );
    }
    let Some(plan) = current_plan(&app.config) else {
        return ("Waiting".into(), "Waiting for the next change".into());
    };
    (
        format!("{} mode", phase_name(plan.light)),
        format!(
            "{} at {}, in {}",
            phase_name(plan.next_light),
            clock(plan.next_transition),
            countdown(plan.delay_secs)
        ),
    )
}

fn phase_name(light: bool) -> &'static str {
    if light {
        "Light"
    } else {
        "Dark"
    }
}

/// How long the phase that starts at the next change will last.
fn next_phase_length(config: &Config, next_light: bool) -> i64 {
    if next_light {
        (config.dark_at - config.light_at).rem_euclid(SECS_PER_DAY)
    } else {
        (config.light_at - config.dark_at).rem_euclid(SECS_PER_DAY)
    }
}

/// What the flyout shows, worked out from the current state.
fn flyout_model(app: &App, autostart: bool) -> Model {
    let (title, detail) = status_lines(app);
    let config = &app.config;
    let plan = current_plan(config);
    let light_now = match (app.hold, plan) {
        (Some(hold), _) => hold.light,
        (None, Some(plan)) if config.enabled => plan.light,
        _ => !matches!(app.applied, Some((Theme::Dark, _))),
    };
    let dark = matches!(theme::current(), Some((_, Theme::Dark)));

    let off = |title: &str, detail: &str| Action {
        command: Command::Resume,
        title: title.into(),
        detail: detail.into(),
        enabled: false,
    };
    let actions = match (config.enabled, app.hold, plan) {
        (true, Some(hold), _) => [
            Action {
                command: Command::Resume,
                title: "Back to schedule".into(),
                detail: "Switch back now".into(),
                enabled: true,
            },
            off(
                "Skip next switch",
                &format!("Holding until {}", clock(hold.until)),
            ),
        ],
        (true, None, Some(plan)) => {
            let after = plan.next_transition + next_phase_length(config, plan.next_light);
            [
                Action {
                    command: Command::ForNow,
                    title: format!("{} for now", phase_name(!plan.light)),
                    detail: format!("Until {}", clock(plan.next_transition)),
                    enabled: true,
                },
                Action {
                    command: Command::SkipNext,
                    title: "Skip next switch".into(),
                    detail: format!(
                        "Stay {} until {}",
                        phase_name(plan.light).to_lowercase(),
                        clock(after)
                    ),
                    enabled: true,
                },
            ]
        }
        _ => [
            off("Light for now", "Switching is off"),
            off("Skip next switch", "Switching is off"),
        ],
    };

    Model {
        dark,
        light_now,
        title,
        detail,
        light_at: config.light_at,
        dark_at: config.dark_at,
        enabled: config.enabled,
        autostart,
        actions,
    }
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

    // The click that closed the flyout (by taking the focus away from it) is
    // also the click that arrives here, and should leave it closed.
    if flyout::is_open() || flyout::just_closed() {
        flyout::close();
        return;
    }

    let autostart = autostart::is_enabled();
    let Some((window, anchor, model, settings_open)) = state(|app| {
        (
            app.window,
            app.tray.rect(),
            flyout_model(app, autostart),
            app.settings_open,
        )
    }) else {
        return;
    };
    if settings_open {
        settings::bring_to_front();
        return;
    }
    flyout::show(window, anchor, model);
}

fn on_command(command: Command) {
    match command {
        Command::Toggle => {
            toggle();
            update_flyout();
        }
        Command::Settings => open_settings(),
        Command::ToggleAutostart => {
            toggle_autostart();
            update_flyout();
        }
        Command::Quit => quit(),
        Command::ForNow => hold(false),
        Command::SkipNext => hold(true),
        Command::Resume => {
            state(|app| app.hold = None);
            refresh();
        }
    }
}

/// Shows the current state in the flyout, if it is still open.
fn update_flyout() {
    if !flyout::is_open() {
        return;
    }
    let autostart = autostart::is_enabled();
    if let Some(model) = state(|app| flyout_model(app, autostart)) {
        flyout::update(model);
    }
}

/// Overrides the schedule: either switches to the other phase until the next
/// scheduled change, or keeps the current one through it.
fn hold(skip_next: bool) {
    let Some((config, Some(plan))) = state(|app| (app.config, current_plan(&app.config))) else {
        return;
    };
    if !config.enabled {
        return;
    }
    let (light, seconds) = if skip_next {
        (
            plan.light,
            plan.delay_secs + next_phase_length(&config, plan.next_light),
        )
    } else {
        (!plan.light, plan.delay_secs)
    };
    let tick = unsafe { GetTickCount64() };
    state(|app| {
        app.hold = Some(Hold {
            light,
            until_tick: tick + (seconds.max(0) as u64) * 1_000,
            until: plan.next_transition
                + if skip_next {
                    seconds - plan.delay_secs
                } else {
                    0
                },
        })
    });
    refresh();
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
