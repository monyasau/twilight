//! The tray icon, loaded from the icon embedded in the executable.

use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, LoadIconW, HICON, IDI_APPLICATION, LR_DEFAULTCOLOR,
};

/// The icon compiled in by `build.rs`.
const ICON: &[u8] = include_bytes!("../../assets/twilight.ico");

/// The resource format version of an `.ico` image (`0x00030000`).
const ICON_VERSION: u32 = 0x0003_0000;

/// Creates the tray icon, falling back to the generic application icon.
pub fn load() -> HICON {
    largest_image(ICON)
        .map(create_icon)
        .filter(|icon| !icon.is_null())
        .unwrap_or_else(fallback)
}

fn create_icon(image: &[u8]) -> HICON {
    unsafe {
        CreateIconFromResourceEx(
            image.as_ptr(),
            image.len() as u32,
            1, // the bits describe an icon rather than a cursor
            ICON_VERSION,
            0,
            0, // use the size stored in the image
            LR_DEFAULTCOLOR,
        )
    }
}

/// The largest image in an `.ico` file. Each directory entry points at a self
/// contained image (header, pixels and mask), which is exactly the layout
/// `CreateIconFromResourceEx` expects. Windows scales down from the largest
/// image for the notification area, which looks better than scaling up from the
/// smallest.
fn largest_image(icon: &[u8]) -> Option<&[u8]> {
    let count = u16::from_le_bytes([*icon.get(4)?, *icon.get(5)?]) as usize;
    let mut best: Option<(u32, &[u8])> = None;

    for index in 0..count {
        let entry = icon.get(6 + index * 16..6 + index * 16 + 16)?;
        let width = if entry[0] == 0 { 256 } else { entry[0] as u32 };
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let image = icon.get(offset..offset + size)?;

        if best.is_none_or(|(best_width, _)| width > best_width) {
            best = Some((width, image));
        }
    }
    best.map(|(_, image)| image)
}

fn fallback() -> HICON {
    unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) }
}
