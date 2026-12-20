//! schedule.rs decides when the schedule of Automation > Schedule starts and
//! stops the sessions that follow it, and describes it in words. The times
//! and days live in `config::Schedule`; `app.rs` asks `due` at every tick
//! which events fell since its previous look, and acts on them.
//!
//! Times are local, read from Windows (`Moment::now`), and counted in
//! minutes since 1970-01-01 local time, so a moment is one number and the
//! minutes between two looks are easy to walk. A look may come late (a busy
//! or sleeping PC): events of the last `CATCH_UP` minutes are still due, and
//! older ones are dropped rather than starting sessions hours late.
//!
//! A stop time at or before the start time belongs to the next morning:
//! with 22:00 to 08:00 and only Friday ticked, the sessions start on Friday
//! at 22:00 and stop on Saturday at 08:00. The day ticked is always the day
//! the run starts, which is what the Schedule tab's days mean.

use crate::config::Schedule;

/// MINUTES_PER_DAY converts days to minutes in `Moment`.
const MINUTES_PER_DAY: i64 = 24 * 60;

/// CATCH_UP is how many minutes back a late look still finds events; older
/// ones are skipped, so a PC waking up hours later starts nothing.
const CATCH_UP: i64 = 10;

/// DAY_NAMES are the days in the order of `Schedule::days`, Monday first.
const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// Moment is a local date and time to the minute, as minutes since
/// 1970-01-01 00:00 local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(i64);

impl Moment {
    /// now reads Windows' local date and time.
    pub fn now() -> Self {
        // SAFETY: GetLocalTime only fills the returned structure.
        let time = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        Self::from_date(
            i64::from(time.wYear),
            i64::from(time.wMonth),
            i64::from(time.wDay),
            time.wHour * 60 + time.wMinute,
        )
    }

    /// from_date builds a moment from a calendar date (month and day
    /// counted from 1) and the minutes after midnight, with the "days from
    /// civil" formula of the proleptic Gregorian calendar.
    pub fn from_date(year: i64, month: i64, day: i64, minute: u16) -> Self {
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let month_index = (month + 9) % 12; // March = 0
        let day_of_year = (153 * month_index + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        let days = era * 146_097 + day_of_era - 719_468;
        Self(days * MINUTES_PER_DAY + i64::from(minute))
    }

    /// from_minutes is the moment `minutes` after 1970-01-01 00:00 local
    /// time, as saved in the settings (`config::Reminder::since`).
    pub fn from_minutes(minutes: i64) -> Self {
        Self(minutes)
    }

    /// minutes returns the moment as minutes after 1970-01-01 00:00 local
    /// time, the number `from_minutes` takes back.
    pub fn minutes(self) -> i64 {
        self.0
    }

    /// day returns the days since 1970-01-01.
    pub fn day(self) -> i64 {
        self.0.div_euclid(MINUTES_PER_DAY)
    }

    /// minute returns the minutes after midnight.
    pub fn minute(self) -> u16 {
        self.0.rem_euclid(MINUTES_PER_DAY) as u16
    }

    /// weekday returns the day of the week of `day` days since 1970, Monday
    /// = 0; 1970-01-01 was a Thursday (3).
    fn weekday(day: i64) -> usize {
        (day + 3).rem_euclid(7) as usize
    }
}

/// Event is what the schedule asks for at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Start, // turn the sessions that follow the schedule on
    Stop,  // turn them off
}

/// due returns the events that fall after `after` and up to `now`, oldest
/// first; `app.rs` passes the moment of its previous look as `after`. Only
/// the last `CATCH_UP` minutes are searched, and a clock that went back
/// gives nothing.
pub fn due(schedule: &Schedule, after: Moment, now: Moment) -> Vec<Event> {
    let first = (after.0 + 1).max(now.0 - CATCH_UP + 1);
    (first..=now.0)
        .flat_map(|minute| events_at(schedule, Moment(minute)))
        .collect()
}

/// events_at returns the events the schedule asks for at `moment` exactly.
fn events_at(schedule: &Schedule, moment: Moment) -> Vec<Event> {
    let mut events = Vec::new();
    let day = moment.day();
    if schedule.start_on && moment.minute() == schedule.start && schedule.days[Moment::weekday(day)]
    {
        events.push(Event::Start);
    }
    if schedule.stop_on
        && moment.minute() == schedule.stop
        && schedule.days[Moment::weekday(day - i64::from(overnight(schedule)))]
    {
        events.push(Event::Stop);
    }
    events
}

/// overnight reports whether the stop time is the next morning's: at or
/// before the start time.
fn overnight(schedule: &Schedule) -> bool {
    schedule.stop <= schedule.start
}

/// clock writes minutes after midnight as "22:05".
pub fn clock(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// summary describes the schedule in one line for the Schedule tab: what it
/// does on which days, then when it acts next, seen from `now`.
pub fn summary(schedule: &Schedule, now: Moment) -> String {
    if !schedule.start_on && !schedule.stop_on {
        return "Off: turn on a start or a stop time.".into();
    }
    if !schedule.days.contains(&true) {
        return "Tick at least one day.".into();
    }
    let days = if schedule.days.iter().all(|&on| on) {
        "Every day".to_owned()
    } else if schedule.days[..5].iter().all(|&on| on) && !schedule.days[5] && !schedule.days[6] {
        "Weekdays".to_owned()
    } else {
        DAY_NAMES
            .iter()
            .zip(schedule.days)
            .filter(|(_, on)| *on)
            .map(|(name, _)| &name[..3])
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    if schedule.start_on {
        parts.push(format!("on at {}", clock(schedule.start)));
    }
    if schedule.stop_on {
        let next_morning = schedule.start_on && overnight(schedule);
        parts.push(format!(
            "off at {}{}",
            clock(schedule.stop),
            if next_morning { " the next day" } else { "" }
        ));
    }
    let mut text = format!("{days}: {}.", parts.join(", "));
    if let Some((event, at)) = next(schedule, now) {
        let when = if at.day() == now.day() {
            "today".to_owned()
        } else if at.day() == now.day() + 1 {
            "tomorrow".to_owned()
        } else {
            DAY_NAMES[Moment::weekday(at.day())].to_owned()
        };
        let verb = match event {
            Event::Start => "starts",
            Event::Stop => "stops",
        };
        text.push_str(&format!(" Next: {verb} {when} at {}.", clock(at.minute())));
    }
    text
}

/// in_run reports whether `now` falls inside a run of the schedule: its
/// last start time came and its stop time hasn't yet. Queenbee opened by
/// Windows at sign-in asks this to start the sessions it would have started
/// had it been open then (a PC restarted at night). Without a stop time, a
/// run lasts a day from its start.
pub fn in_run(schedule: &Schedule, now: Moment) -> bool {
    // The latest event at or before `now`, within the last 8 days.
    let latest = (0..=8)
        .flat_map(|offset| {
            let day = now.day() - offset;
            [(Event::Start, schedule.start), (Event::Stop, schedule.stop)]
                .map(|(event, minute)| (event, Moment(day * MINUTES_PER_DAY + i64::from(minute))))
        })
        .filter(|(_, at)| *at <= now)
        .filter(|(event, at)| events_at(schedule, *at).contains(event))
        // A start and a stop at the same minute: the stop came last.
        .max_by_key(|(event, at)| (*at, *event == Event::Stop));
    match latest {
        Some((Event::Start, at)) => schedule.stop_on || now.0 - at.0 < MINUTES_PER_DAY,
        _ => false,
    }
}

/// next returns the first event after `now` within 8 days, and its moment.
fn next(schedule: &Schedule, now: Moment) -> Option<(Event, Moment)> {
    (0..=8)
        .flat_map(|offset| {
            let day = now.day() + offset;
            [(Event::Start, schedule.start), (Event::Stop, schedule.stop)]
                .map(|(event, minute)| (event, Moment(day * MINUTES_PER_DAY + i64::from(minute))))
        })
        .filter(|(_, at)| *at > now)
        .filter(|(event, at)| events_at(schedule, *at).contains(event))
        .min_by_key(|(_, at)| *at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// schedule builds a schedule from its times and days, both times on.
    fn schedule(start: u16, stop: u16, days: [bool; 7]) -> Schedule {
        Schedule {
            start_on: true,
            start,
            stop_on: true,
            stop,
            shutdown: false,
            days,
        }
    }

    /// dates_and_weekdays checks the calendar arithmetic on known dates:
    /// 1970-01-01 is day 0 and a Thursday, 2026-12-07 a Monday, and leap
    /// days count. A wrong weekday would run the schedule on the wrong days.
    #[test]
    fn dates_and_weekdays() {
        assert_eq!(Moment::from_date(1970, 1, 1, 0), Moment(0));
        let monday = Moment::from_date(2026, 12, 7, 0).day();
        assert_eq!(Moment::weekday(monday), 0);
        let march = Moment::from_date(2024, 3, 1, 0).day();
        let february = Moment::from_date(2024, 2, 28, 0).day();
        assert_eq!(march - february, 2, "2024-02-29 exists");
    }

    /// overnight_stop_follows_the_start_day runs 22:00 to 08:00 on Fridays
    /// only. It must start on Friday and stop on Saturday morning, and do
    /// nothing on Friday morning or Saturday evening.
    #[test]
    fn overnight_stop_follows_the_start_day() {
        let mut days = [false; 7];
        days[4] = true; // Friday
        let plan = schedule(22 * 60, 8 * 60, days);
        // 2026-12-11 is a Friday.
        let at = |day, hour: u16| Moment::from_date(2026, 12, day, hour * 60);
        let around = |moment: Moment| due(&plan, Moment(moment.0 - 1), moment);
        assert_eq!(around(at(11, 22)), vec![Event::Start]);
        assert_eq!(around(at(12, 8)), vec![Event::Stop]);
        assert!(around(at(11, 8)).is_empty());
        assert!(around(at(12, 22)).is_empty());
    }

    /// late_looks_catch_up_only_a_little checks `due` over gaps: a look 5
    /// minutes late still finds the start, one an hour late does not, and
    /// the same minute is never returned twice by back-to-back looks.
    #[test]
    fn late_looks_catch_up_only_a_little() {
        let plan = schedule(9 * 60, 17 * 60, [true; 7]);
        let nine = Moment::from_date(2026, 12, 7, 9 * 60);
        assert_eq!(
            due(&plan, Moment(nine.0 - 3), Moment(nine.0 + 2)),
            vec![Event::Start]
        );
        assert!(due(&plan, Moment(nine.0 - 1), Moment(nine.0 + 60)).is_empty());
        assert!(due(&plan, nine, Moment(nine.0 + 1)).is_empty());
    }

    /// in_run_follows_overnight_runs runs 22:00 to 08:00 on Fridays only: a
    /// PC that restarts at 03:00 on Saturday is inside the run, one that
    /// restarts at 09:00 on Saturday or at 03:00 on Friday is not, and the
    /// minutes of the start and of the stop count as inside and outside.
    #[test]
    fn in_run_follows_overnight_runs() {
        let mut days = [false; 7];
        days[4] = true; // Friday
        let plan = schedule(22 * 60, 8 * 60, days);
        // 2026-12-11 is a Friday.
        let at = |day, minute: u16| Moment::from_date(2026, 12, day, minute);
        assert!(in_run(&plan, at(12, 3 * 60)));
        assert!(in_run(&plan, at(11, 22 * 60)));
        assert!(!in_run(&plan, at(12, 8 * 60)));
        assert!(!in_run(&plan, at(12, 9 * 60)));
        assert!(!in_run(&plan, at(11, 3 * 60)));
        assert!(!in_run(&plan, at(11, 21 * 60 + 59)));
    }

    /// in_run_without_stop_lasts_a_day checks a schedule with only a start
    /// at 09:00 every day: inside right after it, and every later moment
    /// too, since each day's start begins a new run.
    #[test]
    fn in_run_without_stop_lasts_a_day() {
        let mut plan = schedule(9 * 60, 17 * 60, [true; 7]);
        plan.stop_on = false;
        let at = |minute: u16| Moment::from_date(2026, 12, 7, minute);
        assert!(in_run(&plan, at(9 * 60)));
        assert!(in_run(&plan, at(20 * 60)));
        assert!(in_run(&plan, at(8 * 60)), "yesterday's run");
        // Only Mondays: on Tuesday 10:00 the Monday run is over.
        plan.days = [true, false, false, false, false, false, false];
        assert!(!in_run(&plan, Moment::from_date(2026, 12, 8, 10 * 60)));
        let mut off = plan.clone();
        off.start_on = false;
        assert!(!in_run(&off, at(10 * 60)));
    }

    /// summary_names_days_and_the_next_event checks the line the Schedule
    /// tab shows for a weekday overnight schedule, seen on a Monday noon.
    #[test]
    fn summary_names_days_and_the_next_event() {
        let mut days = [true; 7];
        days[5] = false;
        days[6] = false;
        let plan = schedule(22 * 60, 8 * 60, days);
        let noon = Moment::from_date(2026, 12, 7, 12 * 60);
        assert_eq!(
            summary(&plan, noon),
            "Weekdays: on at 22:00, off at 08:00 the next day. Next: starts today at 22:00."
        );
    }
}
