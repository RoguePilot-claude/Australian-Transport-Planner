//! What leaves a stop next, for nearby departures: open the app and see the next few
//! services from the stops around you, as AT Mobile, Opal Travel and Translink show them.

use crate::gtfs::Mode;
use crate::live::{realtime_trip_ids, LiveFeed, MAX_DELAY};
use crate::timetable::{self, Timetable};
use crate::Seconds;

#[derive(Clone, Debug, PartialEq)]
pub struct Departure {
    /// When it leaves, with the live feed's delay when there is one.
    pub at: Seconds,
    /// When the timetable says it leaves.
    pub scheduled: Seconds,
    pub line: String,
    /// The line's colour as 0xAARRGGBB.
    pub color: u32,
    pub mode: Mode,
    /// Where it's going.
    pub headsign: String,
    pub platform: String,
    /// Minutes against the timetable from the live feed (+3 late, -1 early, 0 on time).
    pub offset: Option<i32>,
    pub cancelled: bool,
}

/// The line's colour: the timetable's own, else the city's line colours, else its mode's.
pub fn line_color(tt: &Timetable, line: u16) -> u32 {
    tt.line_colors
        .get(line as usize)
        .copied()
        .flatten()
        .or_else(|| timetable::metro_line_color(tt.line_name(line)))
        .or_else(|| timetable::default_mode_color(tt.line_mode(line)))
        .unwrap_or(crate::map::DEFAULT_LINE_COLOR)
}

/// The next `max` services leaving `station` from `now` (seconds after midnight), soonest
/// first, with `feed`'s delays and cancellations when given. A cancelled service is listed
/// (so you know), at its timetabled time.
pub fn departures(tt: &Timetable, station: u32, now: Seconds, max: usize, feed: Option<&LiveFeed>) -> Vec<Departure> {
    let mut out: Vec<Departure> = Vec::new();
    let Some(trips) = tt.station_trip_list(station) else { return out };
    for &t in trips {
        let info = &tt.trips[t as usize];
        // Every stop here that may still be to come (a loop can stop twice), however late
        // it's running.
        let visits = tt.trip_connections[t as usize]
            .iter()
            .map(|&ci| &tt.connections[ci as usize])
            .filter(|c| c.from == station && c.can_board() && c.departure + MAX_DELAY >= now);
        for c in visits {
            let ids: Vec<&str> = realtime_trip_ids(&info.gtfs_id).collect();
            // The part of a through train that leaves here, and this run of it (not last
            // night's, still running after midnight, or tonight's).
            let part = info.parts.iter().rposition(|p| p.0 <= c.departure).unwrap_or(0).min(ids.len().saturating_sub(1));
            let id = ids.get(part).copied().unwrap_or_default();
            let t = t as usize;
            let cancelled = feed.is_some_and(|f| f.cancelled_run(tt, t, id) || f.skipped_for(tt, t, id).contains(&station));
            let delay = feed.and_then(|f| {
                let d = f.delays_for(tt, t, id)?;
                d.by_stop.iter().find(|(stop, _)| tt.stop_station.get(*stop) == Some(&station)).map(|(_, &v)| v).or(d.next)
            });
            let at = c.departure + if cancelled { 0 } else { delay.unwrap_or(0) };
            if at < now {
                continue;
            }
            let headsign = info.parts.iter().rev().find(|p| p.0 <= c.departure).map(|p| p.1.clone()).unwrap_or_else(|| info.headsign.clone());
            out.push(Departure {
                at,
                scheduled: c.departure,
                line: tt.line_name(c.line).to_string(),
                color: line_color(tt, c.line),
                mode: tt.line_mode(c.line),
                headsign,
                platform: tt.platform_names.get(c.platforms[0] as usize).cloned().unwrap_or_default(),
                offset: if cancelled { None } else { delay.map(|d| if d.abs() < 60 { 0 } else { d.signum() * (d.abs() + 30) / 60 }) },
                cancelled,
            });
        }
    }
    out.sort_by_key(|d| (d.at, d.scheduled));
    // One per line and way among the first few, so a busy stop shows variety.
    let mut seen = std::collections::HashSet::new();
    let mut first: Vec<Departure> = Vec::new();
    let mut rest: Vec<Departure> = Vec::new();
    for d in out {
        if seen.insert((d.line.clone(), d.headsign.clone())) {
            first.push(d);
        } else {
            rest.push(d);
        }
    }
    first.extend(rest);
    first.truncate(max);
    first.sort_by_key(|d| (d.at, d.scheduled));
    first
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::TripDelay;
    use crate::gtfs::{Calendar, Feed, Route, Stop, StopTime, Trip};
    use crate::Date;

    #[test]
    fn the_next_services_from_a_stop_with_live_news() {
        let mut s = crate::session::Session::default();
        s.set_feed(std::sync::Arc::new(crate::session::tests::feed()));
        let tt = s.timetable_for(Date::from_ymd(2026, 12, 14)).unwrap();
        let westall = tt.stations.iter().position(|x| x.name == "Westall").unwrap() as u32;
        let deps = departures(&tt, westall, 7 * 3600 + 50 * 60, 3, None);
        assert!(!deps.is_empty(), "{deps:?}");
        assert!(deps.windows(2).all(|w| w[0].at <= w[1].at));
        assert!(deps.iter().all(|d| d.at >= 7 * 3600 + 50 * 60 && d.offset.is_none() && !d.headsign.is_empty()));
        // Running late: later, with the minutes beside it; cancelled: listed as such.
        let first = deps[0].clone();
        let t = (0..tt.trips.len())
            .find(|&t| tt.trip_connections[t].iter().any(|&ci| tt.connections[ci as usize].from == westall && tt.connections[ci as usize].departure == first.scheduled))
            .unwrap();
        let id = realtime_trip_ids(&tt.trips[t].gtfs_id).next().unwrap().to_string();
        let mut feed = LiveFeed::default();
        feed.delays.insert(id.clone(), TripDelay { next: Some(4 * 60), ..Default::default() });
        let late = departures(&tt, westall, 7 * 3600 + 50 * 60, 3, Some(&feed));
        let d = late.iter().find(|d| d.scheduled == first.scheduled).unwrap();
        assert_eq!((d.at, d.offset), (first.scheduled + 240, Some(4)));
        feed.cancelled.insert(id);
        let gone = departures(&tt, westall, 7 * 3600 + 50 * 60, 3, Some(&feed));
        assert!(gone.iter().any(|d| d.scheduled == first.scheduled && d.cancelled));
    }

    #[test]
    fn a_very_late_train_and_a_loops_second_visit_are_listed() {
        let mut s = crate::session::Session::default();
        s.set_feed(std::sync::Arc::new(crate::session::tests::feed()));
        let tt = s.timetable_for(Date::from_ymd(2026, 12, 14)).unwrap();
        let westall = tt.stations.iter().position(|x| x.name == "Westall").unwrap() as u32;
        let mut feed = LiveFeed::default();
        feed.delays.insert("c1".into(), TripDelay { next: Some(50 * 60), ..Default::default() });
        // Due at 08:00, so gone on the timetable at 08:45, but not yet in.
        let late = departures(&tt, westall, 8 * 3600 + 45 * 60, 3, Some(&feed));
        assert!(late.iter().any(|d| d.scheduled == 8 * 3600 && d.at == 8 * 3600 + 50 * 60), "{late:?}");

        let stop = |id: &str| Stop { id: id.into(), name: id.into(), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let st = |stop: u32, m: i32| StopTime { stop, arrival: 8 * 3600 + m * 60, departure: 8 * 3600 + m * 60 };
        let around = Feed {
            stops: vec![stop("Hub"), stop("Out")],
            routes: vec![Route { id: "L".into(), short_name: "L".into(), long_name: "Loop".into(), color: None, mode: Mode::Bus }],
            trips: vec![Trip { id: "l".into(), route: 0, service: 0, headsign: "Loop".into() }],
            stop_times: vec![vec![st(0, 0), st(1, 10), st(0, 20), st(1, 30)]].into(),
            services: vec!["S".into()],
            calendars: vec![Calendar { service: 0, days: 0x7f, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            ..Default::default()
        };
        s.set_feed(std::sync::Arc::new(around));
        let tt = s.timetable_for(Date::from_ymd(2026, 12, 14)).unwrap();
        let hub = tt.stations.iter().position(|x| x.name == "Hub").unwrap() as u32;
        let times: Vec<Seconds> = departures(&tt, hub, 7 * 3600, 3, None).iter().map(|d| d.scheduled).collect();
        assert_eq!(times, vec![8 * 3600, 8 * 3600 + 20 * 60]);
    }
}
