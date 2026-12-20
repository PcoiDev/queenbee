//! reminders.rs decides when the reminders of Automation > Reminders ring and
//! describes them. A reminder (`config::Reminder`) rings at its first time
//! (`since`) and then every `every` minutes, forever, like a boost to use
//! every 15 minutes or a Mondo Chick every hour from 14:00. `app.rs` asks
//! `rings` at every tick which ones fell since its previous look, and sends
//! them where each one says (`config::ReminderTarget`).
//!
//! Times are `schedule::Moment` minutes, local time, so they follow the same
//! rules as the schedule: a look that comes late (a busy or sleeping PC)
//! still rings for the last `CATCH_UP` minutes, and older rings are dropped
//! instead of piling up.

use crate::config::{Reminder, ReminderTarget};
use crate::schedule::{self, Moment};

/// CATCH_UP is how many minutes back a late look still rings.
const CATCH_UP: i64 = 10;

/// MAX_EVERY is the longest gap between two rings, in minutes: a week.
pub const MAX_EVERY: u32 = 7 * 24 * 60;

/// Preset is a ready-made reminder of Automation > Reminders, added in one click.
pub struct Preset {
    pub label: &'static str, // the button's text
    pub name: &'static str,  // the reminder's name
    pub every: u32,          // minutes between two rings
    pub in_hours: bool,      // shown in hours
    pub at_minute: u16,      // minute after midnight of a ring: the rings fall on it
}

/// PRESETS are the reminders Bee Swarm players set most, in button order:
/// the Mondo Chick at every o'clock, Puffshrooms at :15 and :45.
pub const PRESETS: [Preset; 2] = [
    Preset {
        label: "Mondo Chick · every hour at :00",
        name: "Mondo Chick",
        every: 60,
        in_hours: true,
        at_minute: 0,
    },
    Preset {
        label: "Puffshroom · every 30 min at :15",
        name: "Puffshroom",
        every: 30,
        in_hours: false,
        at_minute: 15,
    },
];

/// from_preset makes the reminder of `preset`, its rings counted from
/// today at the preset's minute, so they fall on the same times every day.
pub fn from_preset(preset: &Preset, now: Moment) -> Reminder {
    Reminder {
        name: preset.name.to_owned(),
        every: preset.every,
        in_hours: preset.in_hours,
        since: today_at(now, preset.at_minute).minutes(),
        on: true,
        to: ReminderTarget::default(),
    }
}

/// rings reports whether `reminder` rings after `after` and up to `now`
/// (`app.rs` passes the moment of its previous look as `after`). A reminder
/// turned off never rings, and one ring stands for several missed ones.
pub fn rings(reminder: &Reminder, after: Moment, now: Moment) -> bool {
    if !reminder.on {
        return false;
    }
    let first = (after.minutes() + 1).max(now.minutes() - CATCH_UP + 1);
    first <= now.minutes() && ring_from(reminder, first) <= now.minutes()
}

/// next returns the first ring after `now`.
pub fn next(reminder: &Reminder, now: Moment) -> Moment {
    Moment::from_minutes(ring_from(reminder, now.minutes() + 1))
}

/// ring_from returns the first ring at or after `minute`.
fn ring_from(reminder: &Reminder, minute: i64) -> i64 {
    let every = i64::from(reminder.every.max(1));
    if minute <= reminder.since {
        return reminder.since;
    }
    // Rings passed since the first one, rounded up.
    let count = (minute - reminder.since + every - 1) / every;
    reminder.since + count * every
}

/// today_at returns `minute_of_day` (minutes after midnight) on the day of
/// `now`: the first ring set from the time picker. Earlier than `now`, the
/// reminder simply rings at its next step.
pub fn today_at(now: Moment, minute_of_day: u16) -> Moment {
    Moment::from_minutes(now.day() * 24 * 60 + i64::from(minute_of_day.min(24 * 60 - 1)))
}

/// every_text writes the gap between two rings: "Every 15 min",
/// "Every hour", "Every 2 h", "Every 90 min".
pub fn every_text(reminder: &Reminder) -> String {
    let every = reminder.every.max(1);
    if reminder.in_hours && every.is_multiple_of(60) {
        match every / 60 {
            1 => "Every hour".to_owned(),
            hours => format!("Every {hours} h"),
        }
    } else {
        format!("Every {every} min")
    }
}

/// summary describes `reminder` in one line for its card, seen from `now`:
/// "Every 15 min from 14:05 · next at 14:35, in 12 min".
pub fn summary(reminder: &Reminder, now: Moment) -> String {
    let since = Moment::from_minutes(reminder.since);
    let mut text = format!(
        "{} from {}",
        every_text(reminder),
        schedule::clock(since.minute())
    );
    if !reminder.on {
        text.push_str(" · off");
        return text;
    }
    let next = next(reminder, now);
    let wait = next.minutes() - now.minutes();
    let day = if next.day() == now.day() {
        String::new()
    } else if next.day() == now.day() + 1 {
        "tomorrow ".to_owned()
    } else {
        format!("in {} days, ", next.day() - now.day())
    };
    text.push_str(&format!(
        " · next {day}at {}, in {}",
        schedule::clock(next.minute()),
        wait_text(wait)
    ));
    text
}

/// wait_text writes a number of minutes as "12 min", "1 h" or "2 h 05".
pub fn wait_text(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// every_15 is a reminder every 15 minutes from 2026-12-09 14:05.
    fn every_15() -> Reminder {
        Reminder {
            name: "Boost".into(),
            every: 15,
            in_hours: false,
            since: at(14 * 60 + 5).minutes(),
            on: true,
            to: ReminderTarget::default(),
        }
    }

    /// at is a minute of 2026-12-09.
    fn at(minute: u16) -> Moment {
        Moment::from_date(2026, 12, 9, minute)
    }

    /// rings_on_its_steps_only checks a reminder every 15 minutes from
    /// 14:05: it rings at 14:05 and 14:20, not at 14:06 nor before its
    /// first time, and back-to-back looks never ring the same minute twice.
    #[test]
    fn rings_on_its_steps_only() {
        let reminder = every_15();
        let look = |minute: u16| rings(&reminder, at(minute - 1), at(minute));
        assert!(look(14 * 60 + 5));
        assert!(look(14 * 60 + 20));
        assert!(!look(14 * 60 + 6));
        assert!(!look(13 * 60 + 50), "before its first time");
        assert!(!rings(&reminder, at(14 * 60 + 20), at(14 * 60 + 20)));
    }

    /// late_looks_catch_up_only_a_little checks gaps: a look 5 minutes late
    /// still rings, one an hour late rings only for the last 10 minutes,
    /// and a reminder turned off never rings.
    #[test]
    fn late_looks_catch_up_only_a_little() {
        let mut reminder = every_15();
        assert!(rings(&reminder, at(14 * 60 + 18), at(14 * 60 + 23)));
        // 15:00 to 16:04: the last ring, 15:50, is 14 minutes old.
        assert!(!rings(&reminder, at(15 * 60), at(16 * 60 + 4)));
        assert!(rings(&reminder, at(15 * 60), at(16 * 60 + 5)));
        reminder.on = false;
        assert!(!rings(&reminder, at(14 * 60 + 4), at(14 * 60 + 5)));
    }

    /// next_and_summary checks the next ring and the card's line: from
    /// 14:23 the next ring is 14:35, and an hourly reminder seen at 23:30
    /// rings tomorrow.
    #[test]
    fn next_and_summary() {
        let reminder = every_15();
        assert_eq!(next(&reminder, at(14 * 60 + 23)), at(14 * 60 + 35));
        assert_eq!(next(&reminder, at(14 * 60 + 35)), at(14 * 60 + 50));
        assert_eq!(
            summary(&reminder, at(14 * 60 + 23)),
            "Every 15 min from 14:05 · next at 14:35, in 12 min"
        );
        let hourly = Reminder {
            every: 60,
            in_hours: true,
            since: at(0).minutes(),
            ..every_15()
        };
        assert_eq!(
            summary(&hourly, at(23 * 60 + 30)),
            "Every hour from 00:00 · next tomorrow at 00:00, in 30 min"
        );
        assert_eq!(
            summary(
                &Reminder {
                    every: 150,
                    ..hourly.clone()
                },
                at(60)
            ),
            "Every 150 min from 00:00 · next at 02:30, in 1 h 30"
        );
    }

    /// presets_ring_on_their_minutes checks the two presets seen at 14:23:
    /// the Mondo Chick next rings at 15:00, the Puffshroom at 14:45 then 15:15.
    #[test]
    fn presets_ring_on_their_minutes() {
        let now = at(14 * 60 + 23);
        let mondo = from_preset(&PRESETS[0], now);
        assert_eq!(next(&mondo, now), at(15 * 60));
        let puff = from_preset(&PRESETS[1], now);
        assert_eq!(next(&puff, now), at(14 * 60 + 45));
        assert_eq!(next(&puff, at(14 * 60 + 45)), at(15 * 60 + 15));
    }

    /// today_at_keeps_the_day sets a first time from the picker: the same
    /// day as `now`, earlier or later.
    #[test]
    fn today_at_keeps_the_day() {
        assert_eq!(today_at(at(14 * 60), 9 * 60), at(9 * 60));
        assert_eq!(today_at(at(14 * 60), 22 * 60), at(22 * 60));
    }
}
