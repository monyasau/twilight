//! The notification area icon. Clicking it opens the flyout (see `flyout`).

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HICON, WM_APP};

/// The message the shell posts to the window when the icon is clicked.
pub const WM_TRAY_ICON: u32 = WM_APP + 1;

/// Identifies the icon within its window.
const ICON_ID: u32 = 1;

/// `szTip` holds 128 wide characters including the terminator.
const MAX_TOOLTIP: usize = 127;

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

    /// Where the icon is on screen, for placing the flyout beside it.
    pub fn rect(&self) -> Option<RECT> {
        if !self.visible {
            return None;
        }
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            guidItem: unsafe { std::mem::zeroed() },
        };
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        let result = unsafe { Shell_NotifyIconGetRect(&identifier, &mut rect) };
        (result >= 0).then_some(rect)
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
