//! Reading and writing the Windows light/dark preference.
//!
//! Windows keeps this in the current user's hive, so Twilight needs no
//! elevation: two `REG_DWORD` values under the shell's Personalize key, followed
//! by a broadcast that tells already-running applications to re-read them.

use std::io;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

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

/// Applies a theme to both applications and the shell.
pub fn apply(light: bool) -> io::Result<()> {
    let value = if light { LIGHT } else { DARK };

    // Both values are written together: the shell uses one and applications use
    // the other, and letting them disagree looks like a broken theme.
    let personalize = Key::open(PERSONALIZE_KEY)?;
    personalize.set_u32(APPS_USE_LIGHT_THEME, value)?;
    personalize.set_u32(SYSTEM_USES_LIGHT_THEME, value)?;
    drop(personalize);

    broadcast_settings_change();
    Ok(())
}

/// The theme applications are currently set to, if the setting can be read.
pub fn current() -> Option<bool> {
    let personalize = Key::open(PERSONALIZE_KEY).ok()?;
    personalize
        .get_u32(APPS_USE_LIGHT_THEME)
        .ok()
        .map(|value| value != DARK)
}

/// Tells every top-level window that the immersive colour set changed. Without
/// this, applications that are already running keep their old colours.
fn broadcast_settings_change() {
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
}
