//! Reading and writing the Windows light/dark preference.
//!
//! Windows keeps this in the current user's hive, so Twilight needs no
//! elevation: two `REG_DWORD` values under the shell's Personalize key, followed
//! by a broadcast that tells already-running applications to re-read them.

use std::io;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use twilight::config::Theme;

use super::registry::Key;
use super::win32::to_wide;

/// Where the shell keeps its light/dark preference.
const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// The preference for applications and for the shell itself.
const APPS_USE_LIGHT_THEME: &str = "AppsUseLightTheme";
const SYSTEM_USES_LIGHT_THEME: &str = "SystemUsesLightTheme";

/// The shell stores its theme as `1` for light and `0` for dark.
const LIGHT: u32 = 1;
const DARK: u32 = 0;

/// The message payload that asks applications to reload their theme colours.
const IMMERSIVE_COLOR_SET: &str = "ImmersiveColorSet";

/// Applies a theme to applications and to the shell.
///
/// The two are independent: Windows lets the app theme and the Windows theme
/// differ, and so does Twilight, so `apps` and `system` may be any combination.
/// Both are written together so the pair is never seen half-updated.
pub fn apply(apps: Theme, system: Theme) -> io::Result<()> {
    let personalize = Key::open(PERSONALIZE_KEY)?;
    personalize.set_u32(APPS_USE_LIGHT_THEME, value(apps))?;
    personalize.set_u32(SYSTEM_USES_LIGHT_THEME, value(system))?;
    drop(personalize);

    broadcast_settings_change();
    Ok(())
}

/// The app and Windows themes currently in force, if both can be read.
pub fn current() -> Option<(Theme, Theme)> {
    let personalize = Key::open(PERSONALIZE_KEY).ok()?;
    let apps = theme(personalize.get_u32(APPS_USE_LIGHT_THEME).ok()?);
    let system = theme(personalize.get_u32(SYSTEM_USES_LIGHT_THEME).ok()?);
    Some((apps, system))
}

fn value(theme: Theme) -> u32 {
    match theme {
        Theme::Light => LIGHT,
        Theme::Dark => DARK,
    }
}

fn theme(value: u32) -> Theme {
    if value == DARK {
        Theme::Dark
    } else {
        Theme::Light
    }
}

/// Tells every top-level window that the immersive colour set changed. Without
/// this, applications that are already running keep their old colours.
///
/// Every window is asked in turn and given up to a second to answer, which adds
/// up to a second or more on a busy desktop. That wait happens on a thread of
/// its own, so Twilight's windows keep responding while the rest of the desktop
/// catches up.
fn broadcast_settings_change() {
    std::thread::spawn(|| {
        let parameter = to_wide(IMMERSIVE_COLOR_SET);
        let mut result = 0usize;
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                parameter.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1_000,
                &mut result,
            );
        }
    });
}
