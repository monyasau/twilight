//! Working out which theme should be active now, and when the next change is due.
//!
//! The rule is deliberately trivial: light mode from the light time until the
//! dark time, dark mode for the rest of the day. Everything here is expressed as
//! seconds since local midnight, so this module needs no calendar, no time zone
//! and no clock — the caller supplies the current local time of day.

/// The cycle the two daily times repeat on.
pub const SECS_PER_DAY: i64 = 86_400;

/// What Twilight should do now, and what it should do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Whether light mode should be active at `now`.
    pub light: bool,
    /// Seconds since local midnight at which the theme next changes.
    pub next_transition: i64,
    /// The theme to apply at `next_transition`.
    pub next_light: bool,
    /// Seconds from `now` until `next_transition`.
    pub delay_secs: i64,
}

/// Builds the plan for a local time of day.
///
/// `now`, `light_at` and `dark_at` are seconds since local midnight within
/// `0..SECS_PER_DAY`, and the two switch points must differ.
pub fn plan(now: i64, light_at: i64, dark_at: i64) -> Plan {
    // Whichever switch point comes first in the day opens the light period, so
    // the two may be given in either order. Light from 19:00 to 07:00, for
    // example, is a perfectly sensible arrangement.
    let (first, second) = if light_at < dark_at {
        (light_at, dark_at)
    } else {
        (dark_at, light_at)
    };

    // The next change strictly after `now`, wrapping round to tomorrow.
    let (next_transition, next_light) = if now < first {
        (first, first == light_at)
    } else if now < second {
        (second, second == light_at)
    } else {
        (first, first == light_at)
    };

    // The theme in effect is the one set by the switch point we passed last,
    // which is the other one.
    let light = if next_transition == first {
        second == light_at
    } else {
        first == light_at
    };

    Plan {
        light,
        next_transition,
        next_light,
        delay_secs: (next_transition - now).rem_euclid(SECS_PER_DAY),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default schedule: light at 07:00, dark at 19:00.
    const LIGHT: i64 = 7 * 3600;
    const DARK: i64 = 19 * 3600;

    fn at(hour: i64, minute: i64) -> i64 {
        hour * 3600 + minute * 60
    }

    #[test]
    fn daytime_is_light_and_the_dark_time_is_next() {
        let outcome = plan(at(12, 0), LIGHT, DARK);

        assert!(outcome.light);
        assert!(!outcome.next_light);
        assert_eq!(outcome.next_transition, DARK);
        assert_eq!(outcome.delay_secs, 7 * 3600);
    }

    #[test]
    fn overnight_is_dark_and_the_light_time_is_next() {
        let before_dawn = plan(at(5, 0), LIGHT, DARK);
        assert!(!before_dawn.light);
        assert!(before_dawn.next_light);
        assert_eq!(before_dawn.next_transition, LIGHT);
        assert_eq!(before_dawn.delay_secs, 2 * 3600);

        // Late at night the next change is tomorrow morning.
        let after_dusk = plan(at(23, 30), LIGHT, DARK);
        assert!(!after_dusk.light);
        assert!(after_dusk.next_light);
        assert_eq!(after_dusk.next_transition, LIGHT);
        assert_eq!(after_dusk.delay_secs, at(7, 30));
    }

    #[test]
    fn each_switch_point_applies_its_own_theme() {
        let morning = plan(LIGHT, LIGHT, DARK);
        assert!(morning.light, "the light time switches to light");
        assert_eq!(morning.next_transition, DARK);

        let evening = plan(DARK, LIGHT, DARK);
        assert!(!evening.light, "the dark time switches to dark");
        assert_eq!(evening.next_transition, LIGHT);
        assert!(evening.delay_secs > 0, "and then waits for tomorrow");
    }

    #[test]
    fn the_switch_points_may_be_given_in_either_order() {
        // Light in the evening, dark in the morning: light from 19:00 to 07:00.
        let night = plan(at(22, 0), DARK, LIGHT);
        assert!(night.light);
        assert!(!night.next_light);
        assert_eq!(night.next_transition, LIGHT);
        assert_eq!(night.delay_secs, 9 * 3600);

        let day = plan(at(12, 0), DARK, LIGHT);
        assert!(!day.light);
        assert!(day.next_light);
        assert_eq!(day.next_transition, DARK);
        assert_eq!(day.delay_secs, 7 * 3600);
    }

    #[test]
    fn the_theme_only_changes_at_the_switch_points() {
        for minute in 0..1440 {
            let now = minute * 60;
            let expected = (LIGHT..DARK).contains(&now);
            assert_eq!(plan(now, LIGHT, DARK).light, expected, "at minute {minute}");
        }
    }

    #[test]
    fn every_minute_of_the_day_plans_forward_to_its_own_theme() {
        let schedules = [
            (LIGHT, DARK),
            (DARK, LIGHT),
            (0, at(12, 0)),
            (at(23, 59), at(23, 58)),
            (at(6, 30), at(6, 31)),
        ];

        for (light_at, dark_at) in schedules {
            for minute in 0..1440 {
                let now = minute * 60;
                let outcome = plan(now, light_at, dark_at);
                let problem = format!("light {light_at} dark {dark_at} at minute {minute}");

                assert!(outcome.delay_secs > 0, "no delay: {problem}");
                assert!(outcome.delay_secs <= SECS_PER_DAY, "late: {problem}");
                assert_eq!(
                    (now + outcome.delay_secs).rem_euclid(SECS_PER_DAY),
                    outcome.next_transition,
                    "delay does not land on the transition: {problem}"
                );

                // Planning again at the transition must settle on the theme that
                // was promised, otherwise the timer would flip back and forth.
                let settled = plan(outcome.next_transition, light_at, dark_at);
                assert_eq!(
                    settled.light, outcome.next_light,
                    "the transition did not apply: {problem}"
                );
            }
        }
    }

    #[test]
    fn switch_points_a_minute_apart_still_advance() {
        let outcome = plan(at(6, 30), at(6, 30), at(6, 31));

        assert!(outcome.light);
        assert!(!outcome.next_light);
        assert_eq!(outcome.delay_secs, 60);
    }
}
