//! Pinned interchanges, suggestions of where to change, and the side-by-side comparison.

use crate::router::Router;
use crate::timetable::{Journey, Leg, Timetable};
use crate::Seconds;
use std::collections::HashSet;

/// Where to change trains. Same station: `alight == board`. A walking link such as Town Hall
/// to Flinders Street: they differ. `board_line`, if set, is the line the next train must
/// be on ("change at Caulfield onto a Frankston train").
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Interchange {
    pub alight: u32,
    pub board: u32,
    pub board_line: Option<u16>,
}

impl Interchange {
    pub fn at(station: u32) -> Self {
        Interchange { alight: station, board: station, board_line: None }
    }
    pub fn walk(alight: u32, board: u32) -> Self {
        Interchange { alight, board, board_line: None }
    }
    pub fn onto(station: u32, line: u16) -> Self {
        Interchange { alight: station, board: station, board_line: Some(line) }
    }
    pub fn is_walk(&self) -> bool {
        self.alight != self.board
    }

    pub fn label(&self, tt: &Timetable) -> String {
        let mut s = format!("Change at {}", tt.station(self.alight).name);
        if self.is_walk() {
            s += &format!(", walk to {}", tt.station(self.board).name);
        }
        if let Some(l) = self.board_line {
            s += &format!(", {}", crate::timetable::vehicle_name(tt.line_name(l)));
        }
        s
    }
}

pub fn label_all(ics: &[Interchange], tt: &Timetable) -> String {
    ics.iter()
        .enumerate()
        .map(|(i, ic)| {
            let l = ic.label(tt);
            if i == 0 {
                l
            } else {
                let mut c = l.chars();
                c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(", then ")
}

/// One row of the comparison. `journey == None` means no service fits.
#[derive(Clone, Debug)]
pub struct RouteOption {
    pub label: String,
    pub interchanges: Vec<Interchange>,
    pub journey: Option<Journey>,
    pub same_as_fastest: bool,
}

pub struct Planner<'a> {
    tt: &'a Timetable,
    router: Router<'a>,
}

impl<'a> Planner<'a> {
    pub fn new(tt: &'a Timetable) -> Self {
        Planner { tt, router: Router::new(tt) }
    }

    pub fn fastest(&self, origin: u32, destination: u32, depart_after: Seconds) -> Option<Journey> {
        self.router.earliest_arrival(origin, destination, depart_after, None)
    }

    /// Fastest trip that changes at each of `interchanges` in order. Waiting is always
    /// allowed, so chaining the earliest arrival of each part is the earliest overall.
    pub fn via(&self, origin: u32, destination: u32, depart_after: Seconds, interchanges: &[Interchange]) -> Option<Journey> {
        let tt = self.tt;
        let mut legs: Vec<Leg> = Vec::new();
        let mut from = origin;
        let mut ready = depart_after;
        let mut line = None;
        if origin == destination {
            return None;
        }
        for ic in interchanges {
            if from == ic.alight {
                // Already there (a change pinned at the origin, or the same station twice): no
                // ride to route and no change time. "Change at the origin onto line X" just
                // means "board line X here". Same as Planner.via in Kotlin.
                if ic.is_walk() {
                    let secs = tt.walk_seconds(ic.alight, ic.board)?;
                    legs.push(Leg::Walk { from: ic.alight, to: ic.board, start: ready, end: ready + secs });
                    ready += secs;
                }
                from = ic.board;
                line = ic.board_line.or(line);
                continue;
            }
            let part = self.router.earliest_arrival(from, ic.alight, ready, line)?;
            let arr = part.arrival();
            legs.extend(part.legs);
            if ic.is_walk() {
                let secs = tt.walk_seconds(ic.alight, ic.board)?;
                legs.push(Leg::Walk { from: ic.alight, to: ic.board, start: arr, end: arr + secs });
                ready = arr + secs;
            } else {
                ready = arr + tt.min_change[ic.alight as usize];
            }
            from = ic.board;
            line = ic.board_line;
        }
        // A change pinned at the destination itself: the trip already ends there.
        if from == destination && !legs.is_empty() {
            return Some(Journey { legs });
        }
        let last = self.router.earliest_arrival(from, destination, ready, line)?;
        legs.extend(last.legs);
        Some(Journey { legs })
    }

    /// Changes worth offering: a station where a train from the origin meets a train to the
    /// destination; a walking link between such stations; and a station on the way where
    /// you can switch to a line you can't reach from the origin without changing.
    pub fn suggest_interchanges(&self, origin: u32, destination: u32) -> Vec<Interchange> {
        let tt = self.tt;
        let mut from_origin = tt.stations_sharing_a_trip_with(origin);
        from_origin.remove(&origin);
        from_origin.remove(&destination);
        let mut to_dest = tt.stations_sharing_a_trip_with(destination);
        to_dest.remove(&destination);

        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut add = |ic: Interchange| {
            if seen.insert(ic.clone()) {
                out.push(ic);
            }
        };
        for &s in &from_origin {
            if to_dest.contains(&s) {
                add(Interchange::at(s));
            }
        }
        for &s in &from_origin {
            for f in &tt.footpaths_from[s as usize] {
                if to_dest.contains(&f.to) {
                    add(Interchange::walk(s, f.to));
                }
            }
        }
        let origin_lines = tt.lines_without_changing_from(origin);
        for &s in &from_origin {
            for line in tt.lines_at(s) {
                // Replacement buses run instead of trains; the router still uses them.
                if !origin_lines.contains(&line) && !crate::timetable::is_replacement_bus(tt.line_name(line)) {
                    add(Interchange::onto(s, line));
                }
            }
        }
        out
    }

    /// Fastest first, then one row per suggested change sorted by arrival then changes.
    /// Identical rows are merged; a row identical to the fastest stays, flagged. Line-switch
    /// suggestions that find nothing or arrive more than `max_extra_minutes` late are dropped.
    pub fn compare(
        &self,
        origin: u32,
        destination: u32,
        depart_after: Seconds,
        interchanges: Option<Vec<Interchange>>,
        max_extra_minutes: i32,
    ) -> Vec<RouteOption> {
        let tt = self.tt;
        let best = self.fastest(origin, destination, depart_after);
        let limit = best.as_ref().map(|j| j.arrival() + max_extra_minutes * 60);
        let ics = interchanges.unwrap_or_else(|| self.suggest_interchanges(origin, destination));
        let mut rows: Vec<RouteOption> = ics
            .into_iter()
            .map(|ic| {
                let journey = self.via(origin, destination, depart_after, std::slice::from_ref(&ic));
                RouteOption { label: ic.label(tt), interchanges: vec![ic], journey, same_as_fastest: false }
            })
            .filter(|row| {
                row.interchanges[0].board_line.is_none()
                    || row.journey.as_ref().is_some_and(|j| limit.is_none_or(|l| j.arrival() <= l))
            })
            .collect();
        // Ties go by label, so the order never depends on hash iteration.
        rows.sort_by(|a, b| {
            let key = |r: &RouteOption| match &r.journey {
                Some(j) => (0, j.arrival(), j.changes()),
                None => (1, 0, 0),
            };
            key(a).cmp(&key(b)).then_with(|| a.label.cmp(&b.label))
        });
        let mut seen: HashSet<Vec<Leg>> = HashSet::new();
        let mut out = vec![RouteOption { label: "Fastest".into(), interchanges: vec![], journey: best.clone(), same_as_fastest: false }];
        for mut row in rows {
            if let Some(j) = &row.journey {
                if !seen.insert(j.legs.clone()) {
                    continue;
                }
                row.same_as_fastest = best.as_ref().is_some_and(|b| b.legs == j.legs);
            }
            out.push(row);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    //! Ports of the Kotlin WestallToUpfieldTest and PlannerTest, on the same made-up network.
    use super::*;
    use crate::timetable::{Connection, Station, TripInfo};

    const NAMES: [&str; 17] = [
        "Westall", "Clayton", "Caulfield", "Richmond", "Anzac", "Town Hall", "State Library", "Parkville", "Arden",
        "Parliament", "Melbourne Central", "Flagstaff", "Southern Cross", "Flinders Street", "North Melbourne",
        "Coburg", "Upfield",
    ];
    fn id(n: &str) -> u32 {
        NAMES.iter().position(|x| *x == n).unwrap_or_else(|| panic!("{n}")) as u32
    }
    fn hm(h: i32, m: i32) -> i32 {
        h * 3600 + m * 60
    }

    struct Net {
        trips: Vec<TripInfo>,
        conns: Vec<Connection>,
        lines: Vec<String>,
    }
    impl Net {
        fn line(&mut self, name: &str) -> u16 {
            if let Some(i) = self.lines.iter().position(|l| l == name) {
                return i as u16;
            }
            self.lines.push(name.into());
            self.lines.len() as u16 - 1
        }
        fn add(&mut self, line: &str, start: i32, stops: &[(&str, i32)]) {
            let l = self.line(line);
            let t = self.trips.len() as u32;
            self.trips.push(TripInfo { gtfs_id: format!("{line}-{start}"), line: l, headsign: stops.last().unwrap().0.into(), parts: vec![] });
            for w in stops.windows(2) {
                self.conns.push(Connection {
                    from: id(w[0].0),
                    to: id(w[1].0),
                    departure: start + w[0].1 * 60,
                    arrival: start + w[1].1 * 60,
                    trip: t,
                    line: l,
                });
            }
        }
    }

    fn westall_network() -> Timetable {
        let mut n = Net { trips: vec![], conns: vec![], lines: vec![] };
        let tunnel = [
            ("Westall", 0), ("Clayton", 3), ("Caulfield", 13), ("Anzac", 21), ("Town Hall", 27), ("State Library", 29),
            ("Parkville", 31), ("Arden", 33),
        ];
        for m in (0..=90).step_by(10) {
            n.add("Pakenham", hm(8, 0) + m * 60, &tunnel);
        }
        for m in (5..=95).step_by(10) {
            n.add("Cranbourne", hm(8, 0) + m * 60, &tunnel);
        }
        let frankston = [
            ("Caulfield", 0), ("Richmond", 8), ("Parliament", 11), ("Melbourne Central", 13), ("Flagstaff", 15),
            ("Southern Cross", 17), ("Flinders Street", 20),
        ];
        for m in (8..=98).step_by(10) {
            n.add("Frankston", hm(8, 0) + m * 60, &frankston);
        }
        let upfield = [
            ("Flinders Street", 0), ("Parliament", 3), ("Melbourne Central", 5), ("Flagstaff", 7),
            ("North Melbourne", 11), ("Coburg", 23), ("Upfield", 29),
        ];
        for m in [10, 30, 50, 70] {
            n.add("Upfield", hm(8, 0) + m * 60, &upfield);
        }
        let walks = [
            (id("State Library"), id("Melbourne Central"), 240),
            (id("Town Hall"), id("Flinders Street"), 240),
            (id("Arden"), id("North Melbourne"), 480),
        ];
        let stations = NAMES.iter().enumerate().map(|(i, s)| Station { gtfs_id: format!("s{i}"), name: s.to_string() }).collect();
        Timetable::new(stations, n.trips, n.lines, n.conns, &walks, None)
    }

    fn line_names(tt: &Timetable, j: &Journey) -> Vec<String> {
        j.rides()
            .map(|r| match r {
                Leg::Ride { trip, .. } => tt.line_name(tt.trips[*trip as usize].line).to_string(),
                _ => unreachable!(),
            })
            .collect()
    }

    fn small_network(build: impl FnOnce(&mut Net), walks: &[(&str, &str, i32)]) -> Timetable {
        let mut n = Net { trips: vec![], conns: vec![], lines: vec![] };
        build(&mut n);
        let walks: Vec<_> = walks.iter().map(|&(a, b, s)| (id(a), id(b), s)).collect();
        let stations = NAMES.iter().enumerate().map(|(i, s)| Station { gtfs_id: format!("s{i}"), name: s.to_string() }).collect();
        Timetable::new(stations, n.trips, n.lines, n.conns, &walks, None)
    }

    #[test]
    fn walking_in_can_beat_a_train_that_arrives_earlier_but_needs_a_change() {
        // A train reaches Flinders Street at 8:31 but, with the 3 minute change, is ready at 8:34.
        // Walking from Town Hall arrives at 8:33, in time for the 8:33 Upfield train.
        let tt = small_network(
            |n| {
                n.add("Sunbury", hm(8, 0), &[("Westall", 0), ("Town Hall", 29)]);
                n.add("Frankston", hm(8, 0), &[("Westall", 0), ("Flinders Street", 31)]);
                n.add("Upfield", hm(8, 33), &[("Flinders Street", 0), ("Upfield", 27)]);
                n.add("Upfield", hm(9, 0), &[("Flinders Street", 0), ("Upfield", 27)]);
            },
            &[("Town Hall", "Flinders Street", 240)],
        );
        let j = Planner::new(&tt).fastest(id("Westall"), id("Upfield"), hm(7, 58)).unwrap();
        assert_eq!(j.arrival(), hm(9, 0), "{}", j.describe(&tt));
        assert_eq!(line_names(&tt, &j), ["Sunbury", "Upfield"]);
    }

    #[test]
    fn fastest_uses_the_fewest_trains_among_equal_arrivals() {
        // Changing to a Williamstown train reaches North Melbourne first (8:42), but the walk from
        // Arden (8:45) catches the same 9:00 Upfield train with one train fewer.
        let tt = small_network(
            |n| {
                n.add("Pakenham", hm(8, 0), &[("Westall", 0), ("Town Hall", 30), ("Arden", 37)]);
                n.add("Williamstown", hm(8, 36), &[("Flinders Street", 0), ("North Melbourne", 6)]);
                n.add("Upfield", hm(9, 0), &[("North Melbourne", 0), ("Upfield", 30)]);
            },
            &[("Town Hall", "Flinders Street", 240), ("Arden", "North Melbourne", 480)],
        );
        let j = Planner::new(&tt).fastest(id("Westall"), id("Upfield"), hm(7, 58)).unwrap();
        assert_eq!(j.arrival(), hm(9, 30), "{}", j.describe(&tt));
        assert_eq!(line_names(&tt, &j), ["Pakenham", "Upfield"], "{}", j.describe(&tt));
    }

    #[test]
    fn suggestions_cover_tunnel_walks_and_caulfield_onto_frankston() {
        let tt = westall_network();
        let p = Planner::new(&tt);
        let ics = p.suggest_interchanges(id("Westall"), id("Upfield"));
        let frankston = tt.line_id("Frankston").unwrap();
        for want in [
            Interchange::walk(id("State Library"), id("Melbourne Central")),
            Interchange::walk(id("Town Hall"), id("Flinders Street")),
            Interchange::walk(id("Arden"), id("North Melbourne")),
            Interchange::onto(id("Caulfield"), frankston),
        ] {
            assert!(ics.contains(&want), "{}", want.label(&tt));
        }
    }

    #[test]
    fn fastest_prefers_one_change_when_arrivals_tie() {
        let tt = westall_network();
        let j = Planner::new(&tt).fastest(id("Westall"), id("Upfield"), hm(7, 58)).unwrap();
        assert_eq!(j.arrival(), hm(8, 59), "{}", j.describe(&tt));
        assert_eq!(j.changes(), 1, "{}", j.describe(&tt));
    }

    #[test]
    fn caulfield_onto_frankston_then_upfield() {
        let tt = westall_network();
        let ic = Interchange::onto(id("Caulfield"), tt.line_id("Frankston").unwrap());
        let j = Planner::new(&tt).via(id("Westall"), id("Upfield"), hm(7, 58), &[ic]).unwrap();
        assert_eq!(j.arrival(), hm(8, 59), "{}", j.describe(&tt));
        assert_eq!(j.changes(), 2);
        assert_eq!(line_names(&tt, &j), ["Pakenham", "Frankston", "Upfield"]);
    }

    #[test]
    fn town_hall_walk_misses_the_upfield_train() {
        let tt = westall_network();
        let ic = Interchange::walk(id("Town Hall"), id("Flinders Street"));
        let j = Planner::new(&tt).via(id("Westall"), id("Upfield"), hm(7, 58), &[ic]).unwrap();
        assert_eq!(j.arrival(), hm(9, 19), "{}", j.describe(&tt));
    }

    #[test]
    fn two_pinned_changes_in_order() {
        let tt = westall_network();
        let ics = [Interchange::onto(id("Caulfield"), tt.line_id("Frankston").unwrap()), Interchange::at(id("Flinders Street"))];
        let j = Planner::new(&tt).via(id("Westall"), id("Upfield"), hm(7, 58), &ics).unwrap();
        assert_eq!(j.interchanges(), [(id("Caulfield"), id("Caulfield")), (id("Flinders Street"), id("Flinders Street"))]);
        assert_eq!(j.arrival(), hm(9, 19), "{}", j.describe(&tt));
    }

    #[test]
    fn comparison_sorted_and_state_library_one_change() {
        let tt = westall_network();
        let rows = Planner::new(&tt).compare(id("Westall"), id("Upfield"), hm(7, 58), None, 45);
        assert_eq!(rows[0].label, "Fastest");
        let keys: Vec<_> = rows[1..].iter().filter_map(|r| r.journey.as_ref()).map(|j| (j.arrival(), j.changes())).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        let sl = rows
            .iter()
            .find(|r| r.interchanges == [Interchange::walk(id("State Library"), id("Melbourne Central"))])
            .and_then(|r| r.journey.clone())
            .unwrap();
        assert_eq!((sl.arrival(), sl.changes()), (hm(8, 59), 1));
    }

    #[test]
    fn pinned_line_cannot_be_skipped_by_walking_first() {
        // Before the fix, "change at Town Hall onto a Sunbury train" walked to Flinders
        // Street and never took a Sunbury train.
        let tt = westall_network();
        let upfield = tt.line_id("Upfield").unwrap();
        let r = Router::new(&tt);
        let j = r.earliest_arrival(id("Town Hall"), id("Upfield"), hm(8, 0), Some(upfield));
        assert!(j.is_none(), "no Upfield train leaves Town Hall, so no trip: {:?}", j);
    }

    #[test]
    fn staying_on_a_train_that_changes_line_is_not_a_change() {
        // One train: Cranbourne line to Town Hall, then carries on as Sunbury.
        let names = ["Westall", "Town Hall", "Arden"];
        let stations = names.iter().map(|s| Station { gtfs_id: s.to_string(), name: s.to_string() }).collect();
        let lines = vec!["Cranbourne".to_string(), "Sunbury".to_string()];
        let trips = vec![TripInfo { gtfs_id: "C+S".into(), line: 0, headsign: "Sunbury".into(), parts: vec![] }];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(8, 0), arrival: hm(8, 30), trip: 0, line: 0 },
            Connection { from: 1, to: 2, departure: hm(8, 31), arrival: hm(8, 37), trip: 0, line: 1 },
        ];
        let tt = Timetable::new(stations, trips, lines, conns, &[], None);
        let j = Planner::new(&tt).fastest(0, 2, hm(7, 55)).unwrap();
        assert_eq!(j.changes(), 0);
        assert!(j.describe(&tt).contains("becomes Sunbury at Town Hall"), "{}", j.describe(&tt));
        // Sunbury is reachable from Westall without changing, so it is not offered as a switch.
        assert!(Planner::new(&tt).suggest_interchanges(0, 2).iter().all(|ic| ic.board_line.is_none()));
    }

    #[test]
    fn minimum_change_time_is_respected() {
        let stations = ["A", "B", "C"].iter().map(|s| Station { gtfs_id: s.to_string(), name: s.to_string() }).collect();
        let lines = vec!["L1".to_string(), "L2".to_string()];
        let trips = vec![
            TripInfo { gtfs_id: "t0".into(), line: 0, headsign: "B".into(), parts: vec![] },
            TripInfo { gtfs_id: "t1".into(), line: 1, headsign: "C".into(), parts: vec![] },
            TripInfo { gtfs_id: "t2".into(), line: 1, headsign: "C".into(), parts: vec![] },
        ];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(8, 0), arrival: hm(8, 10), trip: 0, line: 0 },
            Connection { from: 1, to: 2, departure: hm(8, 11), arrival: hm(8, 20), trip: 1, line: 1 },
            Connection { from: 1, to: 2, departure: hm(8, 20), arrival: hm(8, 29), trip: 2, line: 1 },
        ];
        let tt = Timetable::new(stations, trips, lines, conns, &[], None);
        let j = Planner::new(&tt).fastest(0, 2, hm(7, 59)).unwrap();
        assert_eq!(j.arrival(), hm(8, 29));
        assert!(Planner::new(&tt).fastest(0, 2, hm(9, 0)).is_none());
    }

    #[test]
    fn names_match_without_station() {
        let tt = westall_network();
        assert_eq!(tt.station_by_name("flinders street railway station"), Some(id("Flinders Street")));
        assert_eq!(tt.station_by_name("Town Hall Station"), Some(id("Town Hall")));
        assert_eq!(crate::timetable::display_name("St Albans Railway Station (St Albans)"), "St Albans");
    }
}
