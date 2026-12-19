//! Passing a planned trip on: as a text message to send (Share), or as an event for the
//! phone's calendar (Calendar), as AT Mobile and the Translink app offer.

use crate::session::OptionView;
use crate::tz::{days_from_civil, Zone};
use crate::{clock, Date, Seconds};

/// The trip `v` from `from` to `to` on `date` as a short message: the day, each train or
/// walk with its time and where to get off, and when it gets in.
pub fn share_text(v: &OptionView, from: &str, to: &str, date: Date) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (_, m, d) = date.ymd();
    let mut lines = vec![format!("{from} to {to}, {} {d} {}", date.weekday_name(), MONTHS[(m as usize + 11) % 12])];
    for l in &v.legs {
        if l.kind == "walk" {
            lines.push(format!("{} {}", clock(l.start), l.what));
        } else {
            let plat = if l.platform.is_empty() { String::new() } else { format!(" (platform {})", l.platform) };
            lines.push(format!("{} {} from {}{plat}, get off at {} {}", clock(l.start), l.what, l.from, l.to, clock(l.end)));
        }
    }
    lines.push(format!("Arrive {} at {to}.", clock(v.arrive_at)));
    lines.join("\n")
}

/// The trip `v` as a calendar event: its title, the steps as its description, where it
/// starts, and when it starts and ends (milliseconds since 1970, UTC), with the trip's times
/// read in the city's time zone `zone`.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarEvent {
    pub title: String,
    pub description: String,
    pub place: String,
    pub begin_ms: i64,
    pub end_ms: i64,
}

pub fn calendar_event(v: &OptionView, from: &str, to: &str, date: Date, zone: &Zone) -> CalendarEvent {
    CalendarEvent {
        title: format!("{from} to {to}"),
        description: share_text(v, from, to, date),
        place: v.legs.first().map(|l| l.from.clone()).unwrap_or_else(|| from.to_string()),
        begin_ms: utc_ms(date, v.depart_at, zone),
        end_ms: utc_ms(date, v.arrive_at, zone),
    }
}

impl CalendarEvent {
    /// For the app's Java code, split by U+001F: title, description, place, begin, end.
    pub fn encode(&self) -> String {
        [self.title.clone(), self.description.clone(), self.place.clone(), self.begin_ms.to_string(), self.end_ms.to_string()]
            .map(|s| s.replace('\u{1f}', " "))
            .join("\u{1f}")
    }
}

/// `secs` after midnight of `date` in `zone`, as milliseconds since 1970 UTC.
fn utc_ms(date: Date, secs: Seconds, zone: &Zone) -> i64 {
    let (y, m, d) = date.ymd();
    let local = days_from_civil(y, m, d) * 86_400 + secs as i64;
    // The offset at about that moment (taking it at the guess is right except within an
    // hour of a clock change).
    let guess = local - zone.offset_minutes(local) as i64 * 60;
    let utc = local - zone.offset_minutes(guess) as i64 * 60;
    utc * 1000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::LegView;

    fn trip() -> OptionView {
        OptionView {
            depart_at: 8 * 3600,
            arrive_at: 9 * 3600,
            has_journey: true,
            legs: vec![
                LegView { kind: "ride", what: "Pakenham train to Sunbury".into(), from: "Westall".into(), to: "Arden".into(), platform: "2".into(), start: 8 * 3600, end: 8 * 3600 + 20 * 60, ..Default::default() },
                LegView { kind: "walk", what: "Walk 4 min to North Melbourne".into(), start: 8 * 3600 + 20 * 60, end: 8 * 3600 + 24 * 60, ..Default::default() },
                LegView { kind: "ride", what: "Upfield train to Upfield".into(), from: "North Melbourne".into(), to: "Upfield".into(), start: 8 * 3600 + 30 * 60, end: 9 * 3600, ..Default::default() },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn a_trip_as_a_message() {
        let t = share_text(&trip(), "Westall", "Upfield", Date::from_ymd(2026, 12, 19));
        assert_eq!(
            t,
            "Westall to Upfield, Sat 19 Dec\n\
             08:00 Pakenham train to Sunbury from Westall (platform 2), get off at Arden 08:20\n\
             08:20 Walk 4 min to North Melbourne\n\
             08:30 Upfield train to Upfield from North Melbourne, get off at Upfield 09:00\n\
             Arrive 09:00 at Upfield."
        );
    }

    #[test]
    fn a_trip_in_the_calendar_in_the_city_time() {
        // Melbourne in December is 11 hours ahead of UTC: 08:00 there is 21:00 UTC the day before.
        let zone = crate::city::City::Melbourne.zone();
        let e = calendar_event(&trip(), "Westall", "Upfield", Date::from_ymd(2026, 12, 19), &zone);
        let start = (days_from_civil(2026, 12, 18) * 86_400 + 21 * 3600) * 1000;
        assert_eq!((e.begin_ms, e.end_ms), (start, start + 3600 * 1000));
        assert_eq!((e.title.as_str(), e.place.as_str()), ("Westall to Upfield", "Westall"));
        assert_eq!(e.encode().split('\u{1f}').count(), 5);
    }
}
