//! The notification area icon and its context menu.

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
    TrackPopupMenu, HICON, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

use super::win32::to_wide;

/// The message the shell posts to the window when the icon is clicked.
pub const WM_TRAY_ICON: u32 = WM_APP + 1;

/// Identifies the icon within its window.
const ICON_ID: u32 = 1;

/// `szTip` holds 128 wide characters including the terminator.
const MAX_TOOLTIP: usize = 127;

/// Something the user picked from the tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Turn automatic switching on or off.
    Toggle,
    /// Open the settings window.
    Settings,
    /// Add or remove the "start with Windows" entry.
    ToggleAutostart,
    /// Exit.
    Quit,
}

impl Command {
    fn id(self) -> usize {
        match self {
            Command::Toggle => 1,
            Command::Settings => 2,
            Command::ToggleAutostart => 3,
            Command::Quit => 4,
        }
    }

    fn from_id(id: i32) -> Option<Command> {
        match id as usize {
            1 => Some(Command::Toggle),
            2 => Some(Command::Settings),
            3 => Some(Command::ToggleAutostart),
            4 => Some(Command::Quit),
            _ => None,
        }
    }
}

/// The icon in the notification area.
pub struct Tray {
    window: HWND,
    visible: bool,
}

impl Tray {
    /// Adds the icon. It is removed again when the value is dropped.
    pub fn add(window: HWND, icon: HICON, tooltip: &str) -> Tray {
        let mut tray = Tray {
            window,
            visible: false,
        };
        tray.visible = tray.notify(NIM_ADD, NIF_MESSAGE | NIF_ICON | NIF_TIP, |data| {
            data.hIcon = icon;
            set_tooltip(data, tooltip);
        });
        tray
    }

    /// Replaces the text shown when the pointer rests on the icon.
    pub fn set_tooltip(&self, tooltip: &str) {
        if self.visible {
            self.notify(NIM_MODIFY, NIF_TIP, |data| set_tooltip(data, tooltip));
        }
    }

    /// Removes the icon, so it disappears immediately on exit rather than when
    /// the user next hovers over it.
    pub fn remove(&mut self) {
        if self.visible {
            self.notify(NIM_DELETE, 0, |_| {});
            self.visible = false;
        }
    }

    fn notify(&self, message: u32, flags: u32, fill: impl FnOnce(&mut NOTIFYICONDATAW)) -> bool {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.window;
        data.uID = ICON_ID;
        data.uFlags = flags;
        data.uCallbackMessage = WM_TRAY_ICON;
        fill(&mut data);

        unsafe { Shell_NotifyIconW(message, &data) != 0 }
    }
}

fn set_tooltip(data: &mut NOTIFYICONDATAW, tooltip: &str) {
    let characters = tooltip.encode_utf16().take(MAX_TOOLTIP);
    for (slot, character) in data.szTip.iter_mut().zip(characters) {
        *slot = character;
    }
}

/// Shows the context menu at the pointer and returns what was chosen.
pub fn show_menu(window: HWND, status: &str, enabled: bool, autostart: bool) -> Option<Command> {
    let status = to_wide(&truncate(status));
    let automatic = to_wide("Automatic switching");
    let settings = to_wide("Settings...");
    let start_with_windows = to_wide("Start with Windows");
    let quit = to_wide("Quit");

    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return None;
    }

    let checked = |is_checked: bool| if is_checked { MF_CHECKED } else { MF_UNCHECKED };
    unsafe {
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, status.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(
            menu,
            MF_STRING | checked(enabled),
            Command::Toggle.id(),
            automatic.as_ptr(),
        );
        AppendMenuW(menu, MF_STRING, Command::Settings.id(), settings.as_ptr());
        AppendMenuW(
            menu,
            MF_STRING | checked(autostart),
            Command::ToggleAutostart.id(),
            start_with_windows.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, Command::Quit.id(), quit.as_ptr());
    }

    let mut pointer = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pointer) } == 0 {
        unsafe { DestroyMenu(menu) };
        return None;
    }

    // A menu belonging to a tray icon only closes when the user clicks elsewhere
    // if its owner is in the foreground.
    unsafe { SetForegroundWindow(window) };
    let chosen = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pointer.x,
            pointer.y,
            0,
            window,
            std::ptr::null(),
        )
    };
    unsafe {
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }

    Command::from_id(chosen)
}

fn truncate(text: &str) -> String {
    text.chars().take(MAX_TOOLTIP).collect()
}
