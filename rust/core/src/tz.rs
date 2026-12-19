//! Each city's own clock. Timetables are written in the city's local time, so the app
//! plans by the city's clock, not the phone's: someone in Melbourne looking at Auckland
//! trips sees Auckland times. The rules are written out here (standard offset, and when
//! summer time starts and ends) so the core needs no time zone database.

use crate::date::Date;

/// A Sunday picked by its place in a month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sunday {
    First,
    Last,
}

/// When summer time starts or ends: a Sunday of a month, at 2:00 standard time (which is
/// 3:00 summer time when it ends).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub month: u32,
    pub sunday: Sunday,
}

/// A time zone in the southern hemisphere: summer time runs from `starts` in the spring
/// to `ends` the next autumn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zone {
    pub name: &'static str,
    /// Minutes ahead of UTC in winter.
    pub standard_minutes: i32,
    /// Summer time, an hour ahead of standard, if the zone has it.
    pub summer: Option<(Change, Change)>,
}

/// Victoria, New South Wales and the ACT: UTC+10, summer time from the first Sunday in
/// October to the first Sunday in April.
pub const AUSTRALIA_EAST: Zone = Zone {
    name: "Australia/Sydney",
    standard_minutes: 600,
    summer: Some((Change { month: 10, sunday: Sunday::First }, Change { month: 4, sunday: Sunday::First })),
};

/// New Zealand: UTC+12, summer time from the last Sunday in September to the first Sunday
/// in April.
pub const NEW_ZEALAND: Zone = Zone {
    name: "Pacific/Auckland",
    standard_minutes: 720,
    summer: Some((Change { month: 9, sunday: Sunday::Last }, Change { month: 4, sunday: Sunday::First })),
};

/// Queensland: UTC+10 all year.
pub const QUEENSLAND: Zone = Zone { name: "Australia/Brisbane", standard_minutes: 600, summer: None };

/// South Australia: UTC+9:30, summer time on the same days as Victoria and New South Wales.
pub const SOUTH_AUSTRALIA: Zone = Zone {
    name: "Australia/Adelaide",
    standard_minutes: 570,
    summer: Some((Change { month: 10, sunday: Sunday::First }, Change { month: 4, sunday: Sunday::First })),
};

/// Western Australia: UTC+8 all year.
pub const WESTERN_AUSTRALIA: Zone = Zone { name: "Australia/Perth", standard_minutes: 480, summer: None };

const DAY: i64 = 86_400;

/// Days since 1970-01-01 of a calendar date.
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    Date::from_ymd(y, m, d).0 as i64
}

/// The calendar date of a day number from [days_from_civil].
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    Date(z as i32).ymd()
}

/// Monday 0 ... Sunday 6.
fn weekday(days: i64) -> i64 {
    (days + 3).rem_euclid(7)
}

/// The day number of the chosen Sunday of a month.
fn sunday_of(year: i32, month: u32, which: Sunday) -> i64 {
    match which {
        Sunday::First => {
            let first = days_from_civil(year, month, 1);
            first + (6 - weekday(first)).rem_euclid(7)
        }
        Sunday::Last => {
            let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
            let last = days_from_civil(ny, nm, 1) - 1;
            last - (weekday(last) + 1).rem_euclid(7)
        }
    }
}

impl Zone {
    /// The UTC moment (epoch seconds) of a change in `year`: 2:00 standard time that Sunday.
    fn change_at(&self, year: i32, c: Change) -> i64 {
        sunday_of(year, c.month, c.sunday) * DAY + 2 * 3600 - self.standard_minutes as i64 * 60
    }

    /// Minutes ahead of UTC at `t` (epoch seconds).
    pub fn offset_minutes(&self, t: i64) -> i32 {
        let Some((starts, ends)) = self.summer else { return self.standard_minutes };
        let (year, _, _) = civil_from_days((t + self.standard_minutes as i64 * 60).div_euclid(DAY));
        // Southern hemisphere: summer from the spring change to the end of the year, and from
        // the new year to the autumn change.
        let summer = t >= self.change_at(year, starts) || t < self.change_at(year, ends);
        self.standard_minutes + if summer { 60 } else { 0 }
    }

    /// The epoch seconds of `secs` after midnight on local `date` (secs may run past
    /// midnight, as timetable times do).
    pub fn epoch(&self, date: Date, secs: i32) -> i64 {
        let local = date.0 as i64 * DAY + secs as i64;
        let first = local - self.offset_minutes(local - self.standard_minutes as i64 * 60) as i64 * 60;
        // Near a change the first guess can sit on the wrong side of it: check once more.
        local - self.offset_minutes(first) as i64 * 60
    }

    /// The local date and seconds after midnight at `t` (epoch seconds).
    pub fn local(&self, t: i64) -> (Date, i32) {
        let local = t + self.offset_minutes(t) as i64 * 60;
        (Date(local.div_euclid(DAY) as i32), local.rem_euclid(DAY) as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i32, m: u32, d: u32, h: i64, min: i64) -> i64 {
        days_from_civil(y, m, d) * DAY + h * 3600 + min * 60
    }

    #[test]
    fn epoch_is_local_turned_back() {
        for t in [utc(2026, 12, 19, 3, 0), utc(2026, 6, 1, 23, 30), utc(2026, 4, 4, 14, 30), utc(2026, 10, 3, 16, 30)] {
            for z in [AUSTRALIA_EAST, NEW_ZEALAND, QUEENSLAND, SOUTH_AUSTRALIA, WESTERN_AUSTRALIA] {
                let (d, s) = z.local(t);
                assert_eq!(z.epoch(d, s), t, "{}", z.name);
            }
        }
    }

    fn hm(z: &Zone, t: i64) -> (String, i32) {
        let (d, s) = z.local(t);
        (d.to_string(), s / 60)
    }

    #[test]
    fn days_go_both_ways() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 12, 19), 20_806);
        for n in [-1000, 0, 59, 60, 20_806, 30_000] {
            let (y, m, d) = civil_from_days(n);
            assert_eq!(days_from_civil(y, m, d), n);
        }
        assert_eq!(weekday(days_from_civil(2026, 12, 19)), 5); // a Saturday
    }

    #[test]
    fn melbourne_and_sydney_summer_time() {
        let z = AUSTRALIA_EAST;
        // 19 December 2026 is summer: UTC+11.
        assert_eq!(hm(&z, utc(2026, 12, 19, 0, 42)), ("2026-12-19".into(), 11 * 60 + 42));
        // Winter: UTC+10.
        assert_eq!(z.offset_minutes(utc(2026, 7, 1, 0, 0)), 600);
        // 2026: summer time ends Sunday 5 April at 3:00 summer time (16:00 UTC Saturday) and
        // starts Sunday 4 October at 2:00 standard time (16:00 UTC Saturday).
        assert_eq!(z.offset_minutes(utc(2026, 4, 4, 15, 59)), 660);
        assert_eq!(z.offset_minutes(utc(2026, 4, 4, 16, 0)), 600);
        assert_eq!(z.offset_minutes(utc(2026, 10, 3, 15, 59)), 600);
        assert_eq!(z.offset_minutes(utc(2026, 10, 3, 16, 0)), 660);
        assert_eq!(hm(&z, utc(2026, 10, 3, 16, 0)), ("2026-10-04".into(), 3 * 60));
    }

    #[test]
    fn brisbane_adelaide_and_perth() {
        let t = utc(2026, 12, 19, 0, 42);
        assert_eq!(hm(&QUEENSLAND, t).1, 10 * 60 + 42);
        assert_eq!(hm(&SOUTH_AUSTRALIA, t).1, 11 * 60 + 12);
        assert_eq!(hm(&WESTERN_AUSTRALIA, t).1, 8 * 60 + 42);
        assert_eq!(SOUTH_AUSTRALIA.offset_minutes(utc(2026, 7, 1, 0, 0)), 570);
    }

    #[test]
    fn auckland_summer_time() {
        let z = NEW_ZEALAND;
        // 2026: ends Sunday 5 April at 3:00 (14:00 UTC Saturday), starts Sunday 27 September
        // at 2:00 (14:00 UTC Saturday).
        assert_eq!(z.offset_minutes(utc(2026, 4, 4, 13, 59)), 780);
        assert_eq!(z.offset_minutes(utc(2026, 4, 4, 14, 0)), 720);
        assert_eq!(z.offset_minutes(utc(2026, 9, 26, 13, 59)), 720);
        assert_eq!(z.offset_minutes(utc(2026, 9, 26, 14, 0)), 780);
        // 00:42 UTC on 19 December is 13:42 in Auckland.
        assert_eq!(hm(&z, utc(2026, 12, 19, 0, 42)), ("2026-12-19".into(), 13 * 60 + 42));
        // And late in the UTC evening it is already tomorrow there.
        assert_eq!(hm(&z, utc(2026, 12, 19, 23, 0)).0, "2026-12-20");
    }
}
