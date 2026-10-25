//! Twilight's platform-independent core: the settings file and the schedule that
//! switches the theme twice a day.
//!
//! Everything in this crate is pure Rust with no Windows dependencies, which is
//! what makes the scheduling rules straightforward to unit test.

pub mod config;
pub mod schedule;
