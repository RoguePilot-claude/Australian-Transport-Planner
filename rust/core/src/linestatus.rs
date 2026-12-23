//! How each line is running right now, from the live feed, as AT Mobile and the PTV app show
//! it: good service, delays or alerts, or trains cancelled. Every train line is listed; trams,
//! buses and ferries only when there's news on them, since a city has hundreds.

use crate::gtfs::Mode;
use crate::live::{realtime_trip_ids, LiveFeed, LiveLevel};
use crate::timetable::{self, Timetable};
use std::collections::{BTreeSet, HashMap};

/// Delays shorter than this aren't news.
const LATE: i32 = 5 * 60;

#[derive(Clone, Debug, PartialEq)]
pub struct LineStatus {
    /// The line's name ("Cranbourne", "Tram 19").
    pub name: String,
    /// Its colour as 0xAARRGGBB.
    pub color: u32,
    pub mode: Mode,
    /// OnTime for good service, Late for delays or alerts, Problem for cancelled trains.
    pub level: LiveLevel,
    /// "Good service", "2 trains running 5+ min late", "1 train cancelled · 1 alert".
    pub summary: String,
    /// The alerts on it now: (headline, details).
    pub alerts: Vec<(String, String)>,
}

/// The lines of `tt` with the news in `feed`: train lines first, those with the worst news
/// at the top, then by name.
pub fn line_status(tt: &Timetable, feed: &LiveFeed) -> Vec<LineStatus> {
    // News about the runs in this timetable only (not tomorrow's), counted once each.
    let mut cancelled_runs: BTreeSet<(u16, String)> = BTreeSet::new();
    let mut late_runs: BTreeSet<(u16, String)> = BTreeSet::new();
    for (t, trip) in tt.trips.iter().enumerate() {
        if trip.gtfs_id.ends_with("@next") {
            continue;
        }
        for id in realtime_trip_ids(&trip.gtfs_id) {
            let Some(key) = feed.run_key(tt, t, id) else { continue };
            if feed.cancelled.contains(key.as_ref()) {
                cancelled_runs.insert((trip.line, key.into_owned()));
            } else if feed.delays.contains_key(key.as_ref()) && feed.delays_for(tt, t, id).is_some_and(|d| d.next.is_some_and(|s| s >= LATE)) {
                late_runs.insert((trip.line, key.into_owned()));
            }
        }
    }
    let count = |runs: &BTreeSet<(u16, String)>| {
        let mut n: HashMap<u16, usize> = HashMap::new();
        for (l, _) in runs {
            *n.entry(*l).or_default() += 1;
        }
        n
    };
    let (cancelled, late) = (count(&cancelled_runs), count(&late_runs));
    let mut alerts: HashMap<u16, Vec<(String, String)>> = HashMap::new();
    for a in feed.alerts.iter().filter(|a| a.active_at(feed.fetched_at) && !a.about_car_parks()) {
        let lines: BTreeSet<u16> = a.route_ids.iter().filter_map(|r| tt.route_line.get(r).copied()).collect();
        for l in lines {
            let list = alerts.entry(l).or_default();
            if !list.iter().any(|(h, _)| *h == a.header) {
                list.push((a.header.clone(), a.description.clone()));
            }
        }
    }

    let mut out = Vec::new();
    for (i, name) in tt.lines.iter().enumerate() {
        let l = i as u16;
        let mode = tt.line_mode(l);
        // Replacement buses run in the train feed under names of their own.
        if name.is_empty() || name.to_ascii_lowercase().contains("bus") && mode == Mode::Train {
            continue;
        }
        let (c, d, a) = (cancelled.get(&l).copied().unwrap_or(0), late.get(&l).copied().unwrap_or(0), alerts.remove(&l).unwrap_or_default());
        if mode != Mode::Train && c + d + a.len() == 0 {
            continue;
        }
        let what = match mode {
            Mode::Train => "train",
            Mode::Tram => "tram",
            Mode::Ferry => "ferry",
            _ => "bus",
        };
        let plural = |n: usize, w: &str| if n == 1 { format!("1 {w}") } else { format!("{n} {w}s") };
        let mut parts = Vec::new();
        if c > 0 {
            parts.push(format!("{} cancelled", plural(c, what)));
        }
        if d > 0 {
            parts.push(format!("{} running 5+ min late", plural(d, what)));
        }
        if !a.is_empty() {
            parts.push(plural(a.len(), "alert"));
        }
        let level = if c > 0 {
            LiveLevel::Problem
        } else if d > 0 || !a.is_empty() {
            LiveLevel::Late
        } else {
            LiveLevel::OnTime
        };
        let color = tt.line_colors.get(i).copied().flatten()
            .or_else(|| timetable::metro_line_color(name))
            .or_else(|| timetable::default_mode_color(mode))
            .unwrap_or(crate::map::DEFAULT_LINE_COLOR);
        out.push(LineStatus {
            name: name.clone(),
            color,
            mode,
            level,
            summary: if parts.is_empty() { "Good service".into() } else { parts.join(" · ") },
            alerts: a,
        });
    }
    let rank = |l: &LiveLevel| match l {
        LiveLevel::Problem => 0,
        LiveLevel::Late => 1,
        _ => 2,
    };
    out.sort_by(|x, y| ((x.mode != Mode::Train) as u8, rank(&x.level), &x.name).cmp(&((y.mode != Mode::Train) as u8, rank(&y.level), &y.name)));
    out.dedup_by(|a, b| a.name == b.name && a.mode == b.mode);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{LiveAlert, TripDelay};
    use crate::Date;

    #[test]
    fn each_train_line_with_its_news() {
        let mut s = crate::session::Session::default();
        s.set_feed(std::sync::Arc::new(crate::session::tests::feed()));
        let d = Date::from_ymd(2026, 12, 14);
        let tt = s.timetable_for(d).unwrap();
        let mut feed = LiveFeed::default();
        let quiet = line_status(&tt, &feed);
        assert!(!quiet.is_empty() && quiet.iter().all(|l| l.summary == "Good service" && l.level == LiveLevel::OnTime), "{quiet:?}");
        // A late train, a cancelled one, and an alert on a route.
        let trip_line = |id: &str| tt.trips.iter().find(|t| t.gtfs_id == id).map(|t| tt.line_name(t.line).to_string()).unwrap();
        feed.delays.insert("u1".into(), TripDelay { next: Some(6 * 60), ..Default::default() });
        let late_line = trip_line("u1");
        let route = tt.route_line.iter().find(|(_, &l)| tt.line_name(l) == late_line).map(|(r, _)| r.clone()).unwrap();
        feed.alerts.push(LiveAlert { header: "Buses replace trains".into(), description: "Works".into(), route_ids: [route].into_iter().collect(), ..Default::default() });
        let st = line_status(&tt, &feed);
        let l = st.iter().find(|l| l.name == late_line).unwrap();
        assert_eq!((l.level, l.summary.as_str()), (LiveLevel::Late, "1 train running 5+ min late · 1 alert"));
        assert_eq!(st[0].name, late_line, "the line with news comes first: {st:?}");
        feed.cancelled.insert("u1".into());
        let st = line_status(&tt, &feed);
        let l = st.iter().find(|l| l.name == late_line).unwrap();
        assert_eq!((l.level, l.summary.as_str()), (LiveLevel::Problem, "1 train cancelled · 1 alert"));
    }
}
