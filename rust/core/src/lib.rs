//! Australian Transport Planner (ATP) core, in Rust.
//!
//! Read the Transport Victoria GTFS zip (metro trains, trams and buses), build one day's
//! timetable (platforms grouped into stations, Metro Tunnel trains that carry on as another
//! line kept as one train, walks between nearby stops), route with the Connection Scan
//! Algorithm, and compare where to change.

pub mod appupdate;
pub mod bikeplan;
pub mod bikes;
pub mod city;
pub mod routelines;
pub mod current;
pub mod date;
pub mod freshness;
pub mod geo;
pub mod guidance;
pub mod gtfs;
pub mod home;
pub mod departures;
pub mod favourites;
pub mod links;
pub mod linestatus;
pub mod live;
pub mod look;
pub mod map;
pub mod motion;
pub mod names;
pub mod places;
pub mod planner;
pub mod recent;
pub mod savedwatch;
pub mod router;
pub mod session;
pub mod settings;
pub mod share;
pub mod stops;
pub mod streets;
pub mod tiles;
pub mod timetable;
pub mod tz;
pub mod widget;

pub use date::Date;
pub use gtfs::Feed;
pub use links::WalkingLink;
pub use planner::{Interchange, Planner, RouteOption};
pub use timetable::{Journey, Leg, Timetable};

/// Seconds after midnight of the service day. Values past 86 400 are trains after midnight.
pub type Seconds = i32;

/// Formats seconds after midnight as a 24 hour clock, wrapping past midnight.
pub fn clock(t: Seconds) -> String {
    let total = t.rem_euclid(86_400);
    format!("{:02}:{:02}", total / 3600, (total % 3600) / 60)
}

/// Tidies what is in the leave-time box after each edit: digits only, at most four, with
/// the colon added once the two hour digits are in ("8" becomes "08:", "083" becomes
/// "08:3"). A first digit of 3 to 9 can only be an hour like 09, so it is padded; digits
/// that can't start a valid time (hour 24 or more, minutes 60 or more) are ignored. When
/// the text got shorter the user is deleting, so nothing is added back: deleting the colon
/// after "08" leaves "08", and the next delete leaves "0".
pub fn time_entry(previous: &str, input: &str) -> String {
    let deleting = input.chars().count() < previous.chars().count();
    let mut d: Vec<char> = Vec::with_capacity(4);
    for c in input.chars().filter(char::is_ascii_digit) {
        match d.len() {
            0 if c > '2' => d.extend(['0', c]),
            1 if d[0] == '2' && c > '3' => {}
            2 if c > '5' => {}
            0..=3 => d.push(c),
            _ => break,
        }
    }
    let digits: String = d.into_iter().collect();
    match digits.len() {
        0 | 1 => digits,
        2 if deleting && !input.trim_end().ends_with(':') => digits,
        2 => format!("{digits}:"),
        _ => format!("{}:{}", &digits[..2], &digits[2..]),
    }
}

/// The time in a finished leave-time box ("08:30"), or None while it is still being typed.
pub fn entered_time(s: &str) -> Option<Seconds> {
    let b = s.as_bytes();
    if b.len() == 5 && b[2] == b':' && b.iter().enumerate().all(|(i, c)| i == 2 || c.is_ascii_digit()) {
        parse_clock(s).filter(|&t| t < 86_400)
    } else {
        None
    }
}

/// Parses "HH:MM" or "HH:MM:SS" into seconds after midnight.
pub fn parse_clock(s: &str) -> Option<Seconds> {
    let mut it = s.trim().split(':');
    let h: i32 = it.next()?.trim().parse().ok()?;
    let m: i32 = it.next()?.trim().parse().ok()?;
    let sec: i32 = it.next().map(|x| x.trim().parse().ok()).unwrap_or(Some(0))?;
    if it.next().is_some() || !(0..60).contains(&m) || !(0..60).contains(&sec) || h < 0 {
        return None;
    }
    Some(h * 3600 + m * 60 + sec)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types `keys` one at a time into an empty box, tidying after each, like the app does.
    fn type_in(keys: &str) -> String {
        keys.chars().fold(String::new(), |prev, k| {
            let input = format!("{prev}{k}");
            time_entry(&prev, &input)
        })
    }

    #[test]
    fn time_box_takes_digits_and_adds_the_colon() {
        assert_eq!(type_in("0"), "0");
        assert_eq!(type_in("08"), "08:");
        assert_eq!(type_in("0830"), "08:30");
        assert_eq!(type_in("08305"), "08:30", "a fifth digit is ignored");
        assert_eq!(type_in("1a7:4b5"), "17:45", "letters and the user's own colon are dropped");
        assert_eq!(type_in("9"), "09:", "9 can only mean 09");
        assert_eq!(type_in("2415"), "21:5", "24 isn't an hour, so the 4 is ignored");
        assert_eq!(type_in("1275"), "12:5", "minutes can't start with 7");
        assert_eq!(time_entry("", "8:30"), "08:30", "pasted time");
    }

    #[test]
    fn deleting_in_the_time_box_does_not_put_the_colon_back() {
        assert_eq!(time_entry("08:", "08"), "08");
        assert_eq!(time_entry("08", "0"), "0");
        assert_eq!(time_entry("08:30", "08:3"), "08:3");
        assert_eq!(time_entry("08:3", "08:"), "08:");
        assert_eq!(time_entry("08:", "08"), "08");
    }

    #[test]
    fn only_a_finished_time_counts() {
        assert_eq!(entered_time("08:30"), Some(8 * 3600 + 30 * 60));
        assert_eq!(entered_time("08:3"), None);
        assert_eq!(entered_time("08:"), None);
        assert_eq!(entered_time("8:30"), None);
        assert_eq!(entered_time("24:00"), None);
        assert_eq!(entered_time("23:59"), Some(86_340));
    }
}
