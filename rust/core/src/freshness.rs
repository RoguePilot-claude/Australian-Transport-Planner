//! How old the saved timetable is: a small note saved beside it, when to fetch a new one by
//! itself, and the warning the Trip tab and the widget show when it's out of date.

use crate::{Date, Feed};

/// Fetch a new timetable by itself once the saved one is this old. Transport Victoria
/// publishes a new one about weekly.
pub const UPDATE_AFTER_DAYS: i64 = 7;
/// Warn once the saved timetable is this old (a missed weekly update or two).
pub const WARN_AFTER_DAYS: i64 = 14;
/// Warn when the timetable has trains for fewer days ahead than this.
pub const WARN_DAYS_LEFT: i32 = 3;
const DAY_SECS: i64 = 86_400;
/// Bumped when a new version of the app needs a new download (2: trams and buses).
pub const FORMAT: u32 = 2;

/// Saved beside the timetable as timetable_info.txt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimetableInfo {
    /// When it was downloaded, in seconds since 1970.
    pub saved: i64,
    pub first: Date,
    pub last: Date,
    pub format: u32,
    /// Whether it has trams and buses as well as trains.
    pub has_trams_and_buses: bool,
}

impl TimetableInfo {
    pub fn of(feed: &Feed, saved: i64) -> Option<TimetableInfo> {
        let (first, last) = feed.date_range()?;
        let (_, trams, buses, _) = feed.mode_counts();
        Some(TimetableInfo { saved, first, last, format: FORMAT, has_trams_and_buses: trams > 0 && buses > 0 })
    }

    pub fn encode(&self) -> String {
        format!(
            "saved={}\nfirst={}\nlast={}\nformat={}\ntrams_and_buses={}\n",
            self.saved, self.first, self.last, self.format, self.has_trams_and_buses
        )
    }

    pub fn decode(text: &str) -> Option<TimetableInfo> {
        let get = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()));
        Some(TimetableInfo {
            saved: get("saved")?.parse().ok()?,
            first: Date::parse_iso(get("first")?)?,
            last: Date::parse_iso(get("last")?)?,
            format: get("format")?.parse().ok()?,
            has_trams_and_buses: get("trams_and_buses") == Some("true"),
        })
    }

    fn age_days(&self, now: i64) -> i64 {
        (now - self.saved).max(0) / DAY_SECS
    }
}

/// Whether to fetch a new timetable: none saved, saved by an older version of the app, or a
/// week old. Updating by itself never waits for the timetable to run out.
pub fn needs_update(info: Option<&TimetableInfo>, now: i64) -> bool {
    match info {
        None => true,
        Some(i) => i.format < FORMAT || now - i.saved >= UPDATE_AFTER_DAYS * DAY_SECS,
    }
}

/// The warning to show, or None when the timetable is fine. `place` says where to update
/// it ("on the Settings tab", "in the app's Settings").
pub fn warning(info: Option<&TimetableInfo>, today: Date, now: i64, place: &str) -> Option<String> {
    let Some(i) = info else { return Some(format!("No timetable yet. Download it {place}.")) };
    if today > i.last {
        return Some(format!("The timetable ran out on {}. Update it {place}.", i.last.short_text()));
    }
    if i.last.0 - today.0 < WARN_DAYS_LEFT {
        return Some(format!("The timetable runs out after {}. Update it {place}.", i.last.short_text()));
    }
    let age = i.age_days(now);
    if age >= WARN_AFTER_DAYS {
        return Some(format!("The timetable is {age} days old and may miss recent changes. Update it {place}."));
    }
    if i.format < FORMAT || !i.has_trams_and_buses {
        return Some(format!("This timetable has trains only. Update it {place} to plan with trams and buses."));
    }
    None
}

/// "Downloaded 12 Dec, has services to 10 Jan" for the Settings tab.
pub fn describe(info: &TimetableInfo, saved_on: Date) -> String {
    let what = if info.has_trams_and_buses { "Trains, trams and buses" } else { "Trains only" };
    format!("{what}. Downloaded {}, runs to {}.", saved_on.short_text(), info.last.short_text())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_000_000;

    fn info(days_old: i64, last: Date) -> TimetableInfo {
        TimetableInfo {
            saved: NOW - days_old * DAY_SECS,
            first: Date::from_ymd(2026, 12, 1),
            last,
            format: FORMAT,
            has_trams_and_buses: true,
        }
    }

    #[test]
    fn round_trips_and_odd_text_is_none() {
        let i = info(2, Date::from_ymd(2027, 1, 10));
        assert_eq!(TimetableInfo::decode(&i.encode()), Some(i));
        assert_eq!(TimetableInfo::decode("saved=abc"), None);
        assert_eq!(TimetableInfo::decode(""), None);
    }

    #[test]
    fn updates_weekly_and_after_a_new_format() {
        let last = Date::from_ymd(2027, 1, 10);
        assert!(needs_update(None, NOW));
        assert!(!needs_update(Some(&info(6, last)), NOW));
        assert!(needs_update(Some(&info(7, last)), NOW));
        assert!(needs_update(Some(&TimetableInfo { format: 1, ..info(0, last) }), NOW));
    }

    #[test]
    fn warns_when_out_of_date() {
        let today = Date::from_ymd(2026, 12, 12);
        let place = "on the Settings tab";
        assert_eq!(warning(Some(&info(2, Date::from_ymd(2027, 1, 10))), today, NOW, place), None);
        assert_eq!(warning(None, today, NOW, place).unwrap(), "No timetable yet. Download it on the Settings tab.");
        assert_eq!(
            warning(Some(&info(2, Date::from_ymd(2026, 12, 11))), today, NOW, place).unwrap(),
            "The timetable ran out on 11 Dec. Update it on the Settings tab."
        );
        assert_eq!(
            warning(Some(&info(2, Date::from_ymd(2026, 12, 13))), today, NOW, place).unwrap(),
            "The timetable runs out after 13 Dec. Update it on the Settings tab."
        );
        assert!(warning(Some(&info(15, Date::from_ymd(2027, 1, 10))), today, NOW, place).unwrap().contains("15 days old"));
        let trains = TimetableInfo { has_trams_and_buses: false, ..info(1, Date::from_ymd(2027, 1, 10)) };
        assert!(warning(Some(&trains), today, NOW, place).unwrap().starts_with("This timetable has trains only"));
        assert_eq!(describe(&trains, today), "Trains only. Downloaded 12 Dec, runs to 10 Jan.");
    }
}
