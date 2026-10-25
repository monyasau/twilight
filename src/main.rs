//! Twilight: switches Windows between light and dark mode at two times of day.
//!
//! The binary is a thin shell around the `twilight` library; it owns the tray
//! icon and the message loop, and nothing else.

#![windows_subsystem = "windows"]

mod platform;

fn main() {
    if let Err(message) = platform::run() {
        platform::report_fatal(&message);
    }
}
