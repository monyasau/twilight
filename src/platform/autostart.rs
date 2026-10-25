//! "Start with Windows", implemented with the per-user startup key so that
//! Twilight never needs administrator rights.

use std::env;
use std::io;
use std::path::Path;

use super::registry::Key;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Twilight";

/// Whether Twilight is registered to start with Windows.
pub fn is_enabled() -> bool {
    Key::open(RUN_KEY)
        .map(|run| run.exists(VALUE_NAME))
        .unwrap_or(false)
}

/// Registers or unregisters Twilight to start with Windows.
pub fn set(enabled: bool) -> io::Result<()> {
    let run = Key::open(RUN_KEY)?;
    if enabled {
        run.set_string(VALUE_NAME, &command_line(&env::current_exe()?))
    } else {
        run.remove(VALUE_NAME)
    }
}

/// The startup key stores command lines, so a path containing spaces has to be
/// quoted.
fn command_line(executable: &Path) -> String {
    format!("\"{}\"", executable.display())
}
