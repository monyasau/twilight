//! On-disk settings.
//!
//! Twilight stores precisely three values in a plain text file, so it uses a
//! tiny `key = value` parser instead of a serialisation dependency. Missing or
//! unusable settings are treated identically: the caller is told there is no
//! configuration yet and falls back to the defaults.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// File name used inside `%APPDATA%\Twilight`.
pub const FILE_NAME: &str = "twilight.ini";

/// Seconds in a day, the upper bound on a time of day.
const SECS_PER_DAY: i64 = 86_400;

/// The default switch points: light mode at 07:00, dark mode at 19:00.
pub const DEFAULT_LIGHT_AT: i64 = 7 * 3600;
pub const DEFAULT_DARK_AT: i64 = 19 * 3600;

/// The complete set of persisted settings. Times are the number of seconds since
/// local midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// When light mode starts, 0..86400.
    pub light_at: i64,
    /// When dark mode starts, 0..86400.
    pub dark_at: i64,
    /// Whether automatic switching is on.
    pub enabled: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            light_at: DEFAULT_LIGHT_AT,
            dark_at: DEFAULT_DARK_AT,
            enabled: true,
        }
    }
}

/// Where settings live: `%APPDATA%\Twilight\twilight.ini`.
pub fn default_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("Twilight").join(FILE_NAME))
}

/// Reads settings, returning `None` when the file is missing or unusable.
pub fn load(path: &Path) -> Option<Config> {
    parse(&fs::read_to_string(path).ok()?)
}

/// Writes settings, creating the directory if needed.
pub fn save(path: &Path, config: &Config) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, render(config))
}

/// Parses the settings format. Returns `None` unless both switch points are
/// present, valid and distinct.
pub fn parse(text: &str) -> Option<Config> {
    let mut light_at = None;
    let mut dark_at = None;
    let mut enabled = true;

    for line in text.lines() {
        let line = line.split(['#', ';']).next().unwrap_or_default().trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();

        match key.trim().to_ascii_lowercase().as_str() {
            "light_at" => light_at = parse_time_of_day(value),
            "dark_at" => dark_at = parse_time_of_day(value),
            "enabled" => {
                if let Some(flag) = parse_bool(value) {
                    enabled = flag;
                }
            }
            _ => {}
        }
    }

    let light_at = light_at?;
    let dark_at = dark_at?;
    // Equal times would leave nothing to switch between, so the file counts as
    // unusable rather than flipping the theme twice at the same instant.
    if light_at == dark_at {
        return None;
    }

    Some(Config {
        light_at,
        dark_at,
        enabled,
    })
}

/// Renders settings in the format `parse` accepts.
pub fn render(config: &Config) -> String {
    let mut text = String::new();
    text.push_str("# Twilight settings. Times are local, in 24-hour HH:MM.\n");
    let _ = writeln!(text, "light_at = {}", format_time_of_day(config.light_at));
    let _ = writeln!(text, "dark_at = {}", format_time_of_day(config.dark_at));
    let _ = writeln!(text, "enabled = {}", config.enabled);
    text
}

/// Parses a `HH:MM` time of day into seconds since midnight. `7:00` is accepted
/// as well as `07:00`; hours outside `0..24` and minutes outside `0..60` are not.
pub fn parse_time_of_day(text: &str) -> Option<i64> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let hours = hours.trim().parse::<i64>().ok()?;
    let minutes = minutes.trim().parse::<i64>().ok()?;

    if !(0..24).contains(&hours) || !(0..60).contains(&minutes) {
        return None;
    }
    Some(hours * 3600 + minutes * 60)
}

/// The `HH:MM` form of a time of day, which is what both the settings file and
/// the tray tooltip show.
pub fn format_time_of_day(seconds: i64) -> String {
    let seconds = seconds.rem_euclid(SECS_PER_DAY);
    format!("{:02}:{:02}", seconds / 3600, seconds % 3600 / 60)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_documented_ones() {
        let config = Config::default();
        assert_eq!(format_time_of_day(config.light_at), "07:00");
        assert_eq!(format_time_of_day(config.dark_at), "19:00");
        assert!(config.enabled);
    }

    #[test]
    fn parses_a_complete_file() {
        let config = parse("light_at = 07:30\ndark_at = 21:15\nenabled = false\n").unwrap();

        assert_eq!(config.light_at, 7 * 3600 + 30 * 60);
        assert_eq!(config.dark_at, 21 * 3600 + 15 * 60);
        assert!(!config.enabled);
    }

    #[test]
    fn tolerates_comments_blanks_spacing_and_case() {
        let text = "# a comment\n\n  LIGHT_AT  =  06:45  ; a note\ndark_at=23:59\ngibberish\n";
        let config = parse(text).unwrap();

        assert_eq!(config.light_at, 6 * 3600 + 45 * 60);
        assert_eq!(config.dark_at, 23 * 3600 + 59 * 60);
        assert!(config.enabled, "enabled defaults to on");
    }

    #[test]
    fn enabled_accepts_common_spellings() {
        for (value, expected) in [
            ("true", true),
            ("TRUE", true),
            ("1", true),
            ("yes", true),
            ("on", true),
            ("false", false),
            ("0", false),
            ("no", false),
            ("off", false),
        ] {
            let text = format!("light_at = 07:00\ndark_at = 19:00\nenabled = {value}\n");
            assert_eq!(parse(&text).unwrap().enabled, expected, "for {value}");
        }
    }

    #[test]
    fn rejects_incomplete_files() {
        assert!(parse("").is_none());
        assert!(parse("light_at = 07:00\n").is_none());
        assert!(parse("dark_at = 19:00\n").is_none());
        assert!(parse("enabled = true\n").is_none());
    }

    #[test]
    fn rejects_invalid_or_equal_times() {
        let with = |light: &str, dark: &str| format!("light_at = {light}\ndark_at = {dark}\n");

        assert!(parse(&with("24:00", "19:00")).is_none());
        assert!(parse(&with("07:60", "19:00")).is_none());
        assert!(parse(&with("0700", "19:00")).is_none());
        assert!(parse(&with("", "19:00")).is_none());
        assert!(parse(&with("seven", "19:00")).is_none());
        assert!(
            parse(&with("07:00", "07:00")).is_none(),
            "nothing to switch between"
        );
    }

    #[test]
    fn a_file_from_the_coordinate_format_is_not_usable() {
        // Twilight used to store a latitude and longitude; such a file now simply
        // leaves the default switch points in place.
        assert!(parse("latitude = 51.507400\nlongitude = -0.127800\nenabled = true\n").is_none());
    }

    #[test]
    fn accepts_the_edges_of_the_day() {
        let config = parse("light_at = 00:00\ndark_at = 23:59\n").unwrap();
        assert_eq!(config.light_at, 0);
        assert_eq!(config.dark_at, 23 * 3600 + 59 * 60);
    }

    #[test]
    fn time_of_day_accepts_exactly_the_valid_range() {
        assert_eq!(parse_time_of_day("00:00"), Some(0));
        assert_eq!(parse_time_of_day("7:00"), Some(7 * 3600));
        assert_eq!(parse_time_of_day(" 19:05 "), Some(19 * 3600 + 5 * 60));
        assert_eq!(parse_time_of_day("23:59"), Some(86340));

        for invalid in [
            "24:00", "23:60", "-1:00", "07:00:00", "0700", "07", ":00", "07:", "",
        ] {
            assert_eq!(parse_time_of_day(invalid), None, "for {invalid:?}");
        }
    }

    #[test]
    fn time_of_day_rendering_round_trips() {
        for seconds in [0, 60, 7 * 3600, 19 * 3600 + 45 * 60, 86340] {
            let rendered = format_time_of_day(seconds);
            assert_eq!(rendered.len(), 5, "{rendered}");
            assert_eq!(parse_time_of_day(&rendered), Some(seconds), "{rendered}");
        }
    }

    #[test]
    fn rendering_round_trips() {
        let config = Config {
            light_at: 6 * 3600 + 5 * 60,
            dark_at: 22 * 3600 + 40 * 60,
            enabled: false,
        };
        let rendered = render(&config);

        assert_eq!(parse(&rendered).unwrap(), config);
        assert_eq!(render(&config), rendered, "rendering is stable");
    }

    #[test]
    fn rendering_produces_the_documented_format() {
        assert_eq!(
            render(&Config::default()),
            "# Twilight settings. Times are local, in 24-hour HH:MM.\n\
             light_at = 07:00\n\
             dark_at = 19:00\n\
             enabled = true\n"
        );
    }

    #[test]
    fn missing_files_load_as_none() {
        let path = std::env::temp_dir()
            .join("twilight-does-not-exist")
            .join(FILE_NAME);
        assert!(load(&path).is_none());
    }

    #[test]
    fn saving_creates_the_parent_directory() {
        let root = std::env::temp_dir().join("twilight-config-test");
        let _ = fs::remove_dir_all(&root);
        let path = root.join("nested").join(FILE_NAME);

        let config = Config {
            light_at: 8 * 3600 + 15 * 60,
            dark_at: 17 * 3600 + 45 * 60,
            enabled: true,
        };
        save(&path, &config).unwrap();
        assert_eq!(load(&path).unwrap(), config);

        let _ = fs::remove_dir_all(&root);
    }
}
