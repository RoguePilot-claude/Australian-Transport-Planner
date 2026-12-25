//! The trip you're on: the last option picked, saved so it can be opened again after the app
//! closes. Kept as "key=value" lines.

use crate::{clock, Date, Seconds};

/// Offered from when it's picked until this long after it arrives.
pub const KEEP_AFTER_ARRIVAL: Seconds = 30 * 60;
const DAY: Seconds = 24 * 3600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentTrip {
    pub from: String,
    pub to: String,
    /// The leave-after time that was planned with.
    pub time: Seconds,
    pub date: Date,
    /// The option's name ("Change at Arden, walk to North Melbourne"), to find it again.
    pub label: String,
    /// When its first leg leaves and its last arrives, as seconds after midnight of `date`
    /// (past 24:00 for a trip that runs past midnight).
    pub depart_at: Seconds,
    pub arrive_at: Seconds,
    /// The timetable's id for each train ridden, in order, so the pin stays on those trains
    /// however late they run. Empty for a pin saved before these were kept.
    pub trips: Vec<String>,
    /// The bike or scooter legs of a ride (Ride tab), before and after the trains, as shown
    /// when it was pinned. With trains, `from` and `to` are the stations of the train part.
    pub rides: Vec<PinnedRide>,
    /// A ride with no train: nothing to find in the timetable, the legs are the trip.
    pub ride_only: bool,
    /// A trip pinned from Ride: the option's name there ("Bike on board from Richmond"),
    /// while `label` is what Plan calls its trains, to find them again by. Empty otherwise.
    pub ride_label: String,
    /// How late the live feed last said it gets in, in seconds (0 on time or not known), so
    /// a late train's pin, alerts and widget last as long as the train does.
    pub late_by: Seconds,
}

/// One bike or scooter leg of a pinned ride.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinnedRide {
    /// After the trains (the ride from the station got off at).
    pub after: bool,
    pub start: Seconds,
    pub end: Seconds,
    pub from: String,
    pub to: String,
    /// "Bike" or "Scooter".
    pub line: String,
    pub title: String,
    pub what: String,
    pub detail: String,
}

impl PinnedRide {
    fn encode(&self) -> String {
        let f = |s: &str| one_line(s).replace('|', "/");
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}",
            if self.after { 1 } else { 0 },
            self.start,
            self.end,
            f(&self.from),
            f(&self.to),
            f(&self.line),
            f(&self.title),
            f(&self.what),
            f(&self.detail)
        )
    }

    fn decode(s: &str) -> Option<PinnedRide> {
        let p: Vec<&str> = s.splitn(9, '|').collect();
        if p.len() < 9 {
            return None;
        }
        Some(PinnedRide {
            after: p[0] == "1",
            start: p[1].parse().ok()?,
            end: p[2].parse().ok()?,
            from: p[3].into(),
            to: p[4].into(),
            line: p[5].into(),
            title: p[6].into(),
            what: p[7].into(),
            detail: p[8].into(),
        })
    }
}

impl CurrentTrip {
    pub fn encode(&self) -> String {
        let mut s = format!(
            "from={}\nto={}\ntime={}\ndate={}\nlabel={}\ndepart={}\narrive={}\ntrips={}\n",
            one_line(&self.from),
            one_line(&self.to),
            self.time,
            self.date,
            one_line(&self.label),
            self.depart_at,
            self.arrive_at,
            self.trips.iter().map(|t| one_line(t).replace('|', " ")).collect::<Vec<_>>().join("|")
        );
        for r in &self.rides {
            s += &format!("ride={}\n", r.encode());
        }
        if self.ride_only {
            s += "ride_only=1\n";
        }
        if !self.ride_label.is_empty() {
            s += &format!("ride_label={}\n", one_line(&self.ride_label));
        }
        if self.late_by > 0 {
            s += &format!("late={}\n", self.late_by);
        }
        s
    }

    pub fn decode(text: &str) -> Option<CurrentTrip> {
        let get = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v.trim()));
        let trip = CurrentTrip {
            from: get("from")?.to_string(),
            to: get("to")?.to_string(),
            time: get("time")?.parse().ok()?,
            date: Date::parse_iso(get("date")?)?,
            label: get("label")?.to_string(),
            depart_at: get("depart")?.parse().ok()?,
            arrive_at: get("arrive")?.parse().ok()?,
            trips: get("trips").map(|t| t.split('|').filter(|t| !t.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
            rides: text.lines().filter_map(|l| l.strip_prefix("ride=")).filter_map(PinnedRide::decode).collect(),
            ride_only: get("ride_only") == Some("1"),
            ride_label: get("ride_label").unwrap_or_default().to_string(),
            late_by: get("late").and_then(|v| v.parse().ok()).filter(|v| (0..=crate::live::MAX_DELAY).contains(v)).unwrap_or(0),
        };
        (!trip.from.is_empty() && !trip.to.is_empty()).then_some(trip)
    }

    /// `now` on `today` as seconds after midnight of the trip's day, on the days it can be
    /// under way: its own, the next for a trip that runs past midnight, and the one before
    /// for a trip that leaves before midnight to get in just after it (its times start below
    /// 0) or that leaves within the hour. None on any other day.
    pub fn now_on(&self, today: Date, now: Seconds) -> Option<Seconds> {
        let t = now + (today.0 - self.date.0) * DAY;
        match today.0 - self.date.0 {
            0 | 1 => Some(t),
            -1 if self.depart_at < 0 || t >= self.depart_at - crate::widget::WATCH_BEFORE => Some(t),
            _ => None,
        }
    }

    /// The day it leaves on: not `date` for a trip planned for just after midnight that
    /// leaves before it, or for tonight that leaves in the morning.
    pub fn leaves_on(&self) -> Date {
        self.date.add_days(self.depart_at.div_euclid(DAY))
    }

    /// Whether to keep it at `now` (seconds after midnight) on `today`: from when it's
    /// pinned, for any day ahead, until half an hour after it arrives, including a trip from
    /// yesterday that runs past midnight.
    pub fn is_current(&self, today: Date, now: Seconds) -> bool {
        if today.0 - self.date.0 > 1 {
            return false;
        }
        now + (today.0 - self.date.0) * DAY <= self.arrive_at + self.late_by + KEEP_AFTER_ARRIVAL
    }

    /// "07:58 Westall to Upfield, arrive 08:59" for the Trip tab.
    pub fn summary(&self) -> String {
        let (from, to) = self.ends();
        format!("{} {} to {}, arrive {}", clock(self.depart_at), from, to, clock(self.arrive_at))
    }

    /// Where the whole trip starts and ends: a ride's own ends around its trains.
    pub fn ends(&self) -> (&str, &str) {
        let from = self.rides.iter().find(|r| !r.after).map_or(self.from.as_str(), |r| r.from.as_str());
        let to = self.rides.iter().rev().find(|r| r.after).map_or(self.to.as_str(), |r| r.to.as_str());
        (from, to)
    }

    /// The trip's name as its plan showed it.
    pub fn shown_label(&self) -> &str {
        if self.ride_label.is_empty() {
            &self.label
        } else {
            &self.ride_label
        }
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trip(date: Date) -> CurrentTrip {
        CurrentTrip {
            from: "Westall".into(),
            to: "Upfield".into(),
            time: 7 * 3600 + 55 * 60,
            date,
            label: "Change at Arden, walk to North Melbourne".into(),
            depart_at: 7 * 3600 + 58 * 60,
            arrive_at: 8 * 3600 + 59 * 60,
            trips: vec!["1.T2.2-PKM-vpt-1.1.R".into(), "2.T2.2-UFD-vpt-1.4.R".into()],
            rides: Vec::new(),
            ride_only: false,
            ride_label: String::new(),
            late_by: 0,
        }
    }

    #[test]
    fn a_pinned_ride_round_trips() {
        let mut t = trip(Date::from_ymd(2026, 12, 14));
        t.rides = vec![PinnedRide { after: false, start: 100, end: 400, from: "12 Smith St".into(), to: "Westall".into(), line: "Scooter".into(), title: "00:01  Ride to Westall".into(), what: "Ride 5 min | 1.2 km".into(), detail: "a → b".into() }];
        t.ride_only = true;
        let back = CurrentTrip::decode(&t.encode()).unwrap();
        assert_eq!(back.rides.len(), 1);
        assert_eq!(back.rides[0].what, "Ride 5 min / 1.2 km");
        assert!(back.ride_only);
        // A ride and train trip: its trains go by Plan's name, it shows by Ride's, from the
        // ride's own start to the ride's own end.
        t.ride_only = false;
        t.ride_label = "Bike on board from Westall".into();
        t.rides.push(PinnedRide { after: true, start: 900, end: 1200, from: "Upfield".into(), to: "3 Park Rd".into(), line: "Scooter".into(), title: String::new(), what: String::new(), detail: String::new() });
        let back = CurrentTrip::decode(&t.encode()).unwrap();
        assert_eq!(back.shown_label(), "Bike on board from Westall");
        assert_eq!(back.ends(), ("12 Smith St", "3 Park Rd"));
        assert!(back.summary().contains("12 Smith St to 3 Park Rd"));
    }

    #[test]
    fn round_trips_and_is_offered_until_after_it_arrives() {
        let d = Date::from_ymd(2026, 12, 14);
        let t = trip(d);
        assert_eq!(CurrentTrip::decode(&t.encode()), Some(t.clone()));
        assert_eq!(CurrentTrip::decode("junk"), None);
        // A pin saved before trip ids were kept still opens, with none.
        let old = "from=Westall\nto=Upfield\ntime=1\ndate=2026-12-14\nlabel=Direct\ndepart=2\narrive=3\n";
        assert_eq!(CurrentTrip::decode(old).map(|t| t.trips), Some(vec![]));
        assert_eq!(t.summary(), "07:58 Westall to Upfield, arrive 08:59");
        assert!(t.is_current(d, 6 * 3600));
        assert!(t.is_current(d, 9 * 3600 + 29 * 60));
        assert!(!t.is_current(d, 9 * 3600 + 31 * 60));
        assert!(!t.is_current(d.add_days(1), 60));
        // A trip pinned for tomorrow, or later, is kept until then.
        assert!(t.is_current(d.add_days(-1), 23 * 3600));
        assert!(t.is_current(d.add_days(-5), 8 * 3600));
        assert!(!t.is_current(d.add_days(2), 60));
        // A trip that runs past midnight is still offered just after it.
        let late = CurrentTrip { depart_at: 23 * 3600 + 50 * 60, arrive_at: 24 * 3600 + 40 * 60, ..t };
        assert!(late.is_current(d.add_days(1), 30 * 60));
        // A train running 20 minutes late keeps its pin 20 minutes longer.
        let delayed = CurrentTrip { late_by: 20 * 60, ..late.clone() };
        assert_eq!(CurrentTrip::decode(&delayed.encode()), Some(delayed.clone()));
        assert!(delayed.is_current(d.add_days(1), 85 * 60));
        assert!(!late.is_current(d.add_days(1), 85 * 60));
        assert!(!late.is_current(d.add_days(1), 2 * 3600));
    }
}
