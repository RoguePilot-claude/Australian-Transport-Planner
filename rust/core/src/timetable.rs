//! The router's view of one service day, and the builder that makes it from a [Feed].

use crate::date::Date;
use crate::geo;
use crate::gtfs::{Feed, Mode};
use crate::links::WalkingLink;
use crate::map::LatLon;
use crate::{clock, Seconds};
use std::collections::{BTreeSet, BinaryHeap, HashMap, HashSet};
use std::cmp::Reverse;
use std::sync::OnceLock;

pub const DEFAULT_MIN_CHANGE: Seconds = 180;
/// Time to change at the same tram or bus stop.
pub const STOP_MIN_CHANGE: Seconds = 60;
/// Walks are added between a tram or bus stop and any stop or station this close.
pub const WALK_RADIUS_METRES: f64 = 400.0;
/// At most this many walks from one stop, the nearest first, so the city centre's crowd of
/// stops doesn't slow the router.
const MAX_WALKS_PER_STOP: usize = 30;
/// Walking pace for those walks: 1.2 m/s along a route 1.3 times the straight line, plus a
/// minute to find the stop.
fn walk_seconds_for(metres: f64) -> Seconds {
    60 + (metres * 1.3 / 1.2).round() as Seconds
}
const DAY: Seconds = 86_400;
const MAX_CHAIN: usize = 8;

#[derive(Clone, Debug)]
pub struct Station {
    pub gtfs_id: String,
    pub name: String,
    /// The suburb or area in brackets after the feed's name ("Port Melbourne" for "Raglan
    /// St/Albert St (Port Melbourne)"), or empty: tells apart stops that share a name.
    pub area: String,
    /// Position for the map; NaN when the feed has none.
    pub lat: f64,
    pub lon: f64,
}

impl Station {
    /// A station with no position (tests, or feeds without coordinates).
    pub fn new(gtfs_id: impl Into<String>, name: impl Into<String>) -> Station {
        Station { gtfs_id: gtfs_id.into(), name: name.into(), area: String::new(), lat: f64::NAN, lon: f64::NAN }
    }

    pub fn has_position(&self) -> bool {
        !self.lat.is_nan() && !self.lon.is_nan()
    }
}

#[derive(Clone, Debug)]
pub struct TripInfo {
    pub gtfs_id: String,
    /// Line of the first part, such as "Cranbourne".
    pub line: u16,
    pub headsign: String,
    /// For a train that carries on as another trip: (where each part starts, its headsign).
    /// Empty for an ordinary trip.
    pub parts: Vec<(Seconds, String)>,
}

/// One train hop between two consecutive stops, with the line it runs as on that hop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connection {
    pub from: u32,
    pub to: u32,
    pub departure: Seconds,
    pub arrival: Seconds,
    pub trip: u32,
    pub line: u16,
    /// Platform at each end, as indexes into [Timetable::platform_names]; 0 when not known.
    pub platforms: [u16; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Footpath {
    pub to: u32,
    pub seconds: Seconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Leg {
    Ride { from: u32, to: u32, start: Seconds, end: Seconds, trip: u32, stops: u32 },
    Walk { from: u32, to: u32, start: Seconds, end: Seconds },
}

impl Leg {
    pub fn from(&self) -> u32 {
        match *self {
            Leg::Ride { from, .. } | Leg::Walk { from, .. } => from,
        }
    }
    pub fn to(&self) -> u32 {
        match *self {
            Leg::Ride { to, .. } | Leg::Walk { to, .. } => to,
        }
    }
    pub fn start(&self) -> Seconds {
        match *self {
            Leg::Ride { start, .. } | Leg::Walk { start, .. } => start,
        }
    }
    pub fn end(&self) -> Seconds {
        match *self {
            Leg::Ride { end, .. } | Leg::Walk { end, .. } => end,
        }
    }
    pub fn is_ride(&self) -> bool {
        matches!(self, Leg::Ride { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Journey {
    pub legs: Vec<Leg>,
}

impl Journey {
    pub fn departure(&self) -> Seconds {
        self.legs[0].start()
    }
    pub fn arrival(&self) -> Seconds {
        self.legs.last().unwrap().end()
    }
    pub fn duration(&self) -> Seconds {
        self.arrival() - self.departure()
    }
    pub fn rides(&self) -> impl Iterator<Item = &Leg> {
        self.legs.iter().filter(|l| l.is_ride())
    }
    pub fn changes(&self) -> usize {
        self.rides().count().saturating_sub(1)
    }
    pub fn walk_seconds(&self) -> Seconds {
        self.legs.iter().filter(|l| !l.is_ride()).map(|l| l.end() - l.start()).sum()
    }
    /// Time standing on platforms between legs, not counting the wait for the first train.
    pub fn wait_seconds(&self) -> Seconds {
        self.legs.windows(2).map(|w| (w[1].start() - w[0].end()).max(0)).sum()
    }
    /// No walk straight after another, and no station reached twice: a trip that does
    /// either has a detour in it (North Melbourne to Arden and back) that staying put beats.
    pub fn is_sensible(&self) -> bool {
        let walks_twice = self.legs.windows(2).any(|w| !w[0].is_ride() && !w[1].is_ride());
        let mut seen: Vec<u32> = self.legs.first().map(|l| vec![l.from()]).unwrap_or_default();
        let revisits = self.legs.iter().any(|l| {
            let again = seen.contains(&l.to());
            seen.push(l.to());
            again
        });
        !walks_twice && !revisits
    }
    /// The same trip with the walk to the first train started as late as it can be, so the
    /// trip leaves when it has to and not when it was asked for. Two plans made a minute
    /// apart then give the same trip, not one that leaves a minute later and waits longer.
    pub fn leave_late(mut self) -> Journey {
        if let [Leg::Walk { start, end, .. }, next, ..] = self.legs.as_mut_slice() {
            if next.is_ride() && next.start() > *end {
                *start += next.start() - *end;
                *end = next.start();
            }
        }
        self
    }
    /// (got off at, boarded at) for each change of train.
    pub fn interchanges(&self) -> Vec<(u32, u32)> {
        let rides: Vec<&Leg> = self.rides().collect();
        rides.windows(2).map(|w| (w[0].to(), w[1].from())).collect()
    }

    /// Plain text, for the command-line check.
    pub fn describe(&self, tt: &Timetable) -> String {
        let mut s = String::new();
        for leg in &self.legs {
            match *leg {
                Leg::Ride { from, to, start, end, stops, .. } => {
                    let segs = tt.ride_segments(leg);
                    s += &format!(
                        "{} {} {} -> {} {} ({} stop{}",
                        clock(start),
                        vehicle_name(tt.line_name(segs[0].0)),
                        tt.station(from).name,
                        tt.station(to).name,
                        clock(end),
                        stops,
                        if stops == 1 { "" } else { "s" }
                    );
                    for &(line, at) in &segs[1..] {
                        s += &format!(", becomes {} at {}", tt.line_name(line), tt.station(at).name);
                    }
                    s += ")\n";
                }
                Leg::Walk { from, to, start, end } => {
                    s += &format!(
                        "{} walk {} -> {} ({} min)\n",
                        clock(start),
                        tt.station(from).name,
                        tt.station(to).name,
                        (end - start) / 60
                    );
                }
            }
        }
        s += &format!(
            "Arrive {}, {} min, {} change(s), {} min waiting, {} min walking",
            clock(self.arrival()),
            self.duration() / 60,
            self.changes(),
            self.wait_seconds() / 60,
            self.walk_seconds() / 60
        );
        s
    }
}

/// "Upfield" becomes "Upfield train"; a replacement bus, a tram ("Tram 19") or a bus
/// ("Bus 903") keeps its own name.
pub fn vehicle_name(line: &str) -> String {
    if line.to_ascii_lowercase().contains("bus") || line.starts_with("Tram ") {
        line.to_string()
    } else {
        format!("{line} train")
    }
}

/// Everything the router needs for one service day.
pub struct Timetable {
    pub stations: Vec<Station>,
    pub trips: Vec<TripInfo>,
    pub lines: Vec<String>,
    /// Map colour of each line (0xAARRGGBB), same index as [Timetable::lines]; None when
    /// routes.txt gives none.
    pub line_colors: Vec<Option<u32>>,
    /// Sorted by departure, then arrival.
    pub connections: Vec<Connection>,
    pub footpaths_from: Vec<Vec<Footpath>>,
    /// For each trip, indexes into [Timetable::connections] in travel order.
    pub trip_connections: Vec<Vec<u32>>,
    pub min_change: Vec<Seconds>,
    /// Every GTFS stop id (platforms and stations) to its station, and every route id to its
    /// line. Filled in by [build]; the live feeds name stops and routes by these ids.
    pub stop_station: HashMap<String, u32>,
    pub route_line: HashMap<String, u16>,
    /// Platform numbers the connections refer to; index 0 is "not known".
    pub platform_names: Vec<String>,
    /// What runs on each line, same index as [Timetable::lines].
    pub line_modes: Vec<Mode>,
    /// The day it's for, when made by [build]: its own trips are that day's, and those
    /// marked "@prev" are the day before's, still running after midnight.
    pub date: Option<Date>,
    by_name: HashMap<String, u32>,
    /// Trips that stop at each station, sorted.
    station_trips: Vec<Vec<u32>>,
    /// Lines whose services leave each station, sorted.
    station_lines: Vec<Vec<u16>>,
    /// Made the first time the router wants it; see [Timetable::least_times_to].
    ride_graph: OnceLock<Option<RideGraph>>,
}

/// Every ride between two stations next to each other on some trip, and every walk, with the
/// least time any of them takes, stored by where it ends.
struct RideGraph {
    /// Edges into station `v` are `edges[start[v]..start[v + 1]]`, as (from, seconds).
    start: Vec<u32>,
    edges: Vec<(u32, Seconds)>,
}

impl Timetable {
    /// `footpaths` are (from, to, seconds); a walk given one way is made symmetric.
    pub fn new(
        stations: Vec<Station>,
        trips: Vec<TripInfo>,
        lines: Vec<String>,
        mut connections: Vec<Connection>,
        footpaths: &[(u32, u32, Seconds)],
        min_change: Option<Vec<Seconds>>,
    ) -> Timetable {
        let n = stations.len();
        let min_change = min_change.unwrap_or_else(|| vec![DEFAULT_MIN_CHANGE; n]);
        assert_eq!(min_change.len(), n, "min_change needs one entry per station");
        connections.sort_by_key(|c| (c.departure, c.arrival));

        let mut paths: HashMap<(u32, u32), Seconds> = HashMap::new();
        // Given directions first, so a walk listed both ways keeps each direction's own time.
        for &(a, b, s) in footpaths.iter().filter(|f| f.0 != f.1) {
            paths.entry((a, b)).and_modify(|v| *v = (*v).min(s)).or_insert(s);
        }
        for &(a, b, s) in footpaths.iter().filter(|f| f.0 != f.1) {
            paths.entry((b, a)).or_insert(s);
        }
        let mut footpaths_from = vec![Vec::new(); n];
        let mut sorted: Vec<_> = paths.into_iter().collect();
        sorted.sort();
        for ((a, b), s) in sorted {
            footpaths_from[a as usize].push(Footpath { to: b, seconds: s });
        }

        let mut trip_connections = vec![Vec::new(); trips.len()];
        for (i, c) in connections.iter().enumerate() {
            trip_connections[c.trip as usize].push(i as u32);
        }
        for tc in &mut trip_connections {
            tc.sort_by_key(|&i| connections[i as usize].departure);
        }
        let by_name = stations
            .iter()
            .enumerate()
            .map(|(i, s)| (normalise_name(&s.name), i as u32))
            .rev() // first station wins on a clash
            .collect();
        let line_colors = vec![None; lines.len()];
        let line_modes = vec![Mode::Train; lines.len()];
        let mut station_trips: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut station_lines: Vec<Vec<u16>> = vec![Vec::new(); n];
        for c in &connections {
            station_trips[c.from as usize].push(c.trip);
            station_trips[c.to as usize].push(c.trip);
            station_lines[c.from as usize].push(c.line);
        }
        for v in &mut station_trips {
            v.sort_unstable();
            v.dedup();
        }
        for v in &mut station_lines {
            v.sort_unstable();
            v.dedup();
        }
        Timetable {
            stations,
            trips,
            lines,
            line_colors,
            connections,
            footpaths_from,
            trip_connections,
            min_change,
            stop_station: HashMap::new(),
            route_line: HashMap::new(),
            platform_names: vec![String::new()],
            line_modes,
            date: None,
            by_name,
            station_trips,
            station_lines,
            ride_graph: OnceLock::new(),
        }
    }

    /// For each station, the least time it could possibly take from there to `target`: riding
    /// and walking with no waits and no change time. Lets the router drop labels that can't
    /// reach the target in time. None if the timetable has a ride, a walk, a change or a stop
    /// that goes back in time, since then waiting less is no lower bound.
    pub fn least_times_to(&self, target: u32) -> Option<Vec<Seconds>> {
        let g = self.ride_graph.get_or_init(|| self.make_ride_graph()).as_ref()?;
        let mut best = vec![Seconds::MAX; self.stations.len()];
        let mut heap = BinaryHeap::new();
        best[target as usize] = 0;
        heap.push(Reverse((0, target)));
        while let Some(Reverse((d, v))) = heap.pop() {
            if d > best[v as usize] {
                continue;
            }
            for &(u, secs) in &g.edges[g.start[v as usize] as usize..g.start[v as usize + 1] as usize] {
                let du = d + secs;
                if du < best[u as usize] {
                    best[u as usize] = du;
                    heap.push(Reverse((du, u)));
                }
            }
        }
        Some(best)
    }

    fn make_ride_graph(&self) -> Option<RideGraph> {
        if self.min_change.iter().any(|&m| m < 0) || self.footpaths_from.iter().flatten().any(|f| f.seconds < 0) {
            return None;
        }
        for trip in &self.trip_connections {
            let mut ready = Seconds::MIN;
            for &ci in trip {
                let c = self.connections[ci as usize];
                if c.departure < ready || c.arrival < c.departure {
                    return None;
                }
                ready = c.arrival;
            }
        }
        // (to, from, seconds), least first.
        let mut all: Vec<(u32, u32, Seconds)> = self.connections.iter().map(|c| (c.to, c.from, c.arrival - c.departure)).collect();
        for (from, paths) in self.footpaths_from.iter().enumerate() {
            all.extend(paths.iter().map(|f| (f.to, from as u32, f.seconds)));
        }
        all.sort_unstable();
        all.dedup_by_key(|e| (e.0, e.1));
        let mut start = vec![0u32; self.stations.len() + 1];
        for e in &all {
            start[e.0 as usize + 1] += 1;
        }
        for v in 0..self.stations.len() {
            start[v + 1] += start[v];
        }
        Some(RideGraph { start, edges: all.into_iter().map(|(_, u, s)| (u, s)).collect() })
    }

    /// Copies what [build] fills in after [Timetable::new] (line colours and modes, the live
    /// feed's ids and platform names) from the timetable this one was made from.
    pub fn copy_extras_from(&mut self, tt: &Timetable) {
        self.line_colors = tt.line_colors.clone();
        self.line_modes = tt.line_modes.clone();
        self.stop_station = tt.stop_station.clone();
        self.route_line = tt.route_line.clone();
        self.platform_names = tt.platform_names.clone();
        self.date = tt.date;
    }

    /// The day trip `t` runs on, as the timetable counts it: yesterday's for a trip still
    /// running after midnight ("@prev"). None when the timetable's day isn't known.
    pub fn service_date(&self, t: usize) -> Option<Date> {
        let day = self.date?;
        Some(if self.trips.get(t)?.gtfs_id.ends_with("@prev") { day.add_days(-1) } else { day })
    }

    /// What runs on a line.
    pub fn line_mode(&self, line: u16) -> Mode {
        self.line_modes.get(line as usize).copied().unwrap_or_default()
    }

    /// Whether any service stops here.
    pub fn is_served(&self, station: u32) -> bool {
        !self.station_trips[station as usize].is_empty()
    }

    /// Whether a train (not a tram or bus) stops here.
    pub fn is_train_station(&self, station: u32) -> bool {
        self.station_trips[station as usize].iter().any(|&t| self.line_mode(self.trips[t as usize].line) == Mode::Train)
    }

    /// The platform you board and get off a ride at, where the timetable says.
    pub fn platforms(&self, ride: &Leg) -> (Option<&str>, Option<&str>) {
        let Leg::Ride { from, to, start, end, trip, .. } = *ride else { return (None, None) };
        let name = |i: u16| self.platform_names.get(i as usize).map(String::as_str).filter(|s| !s.is_empty());
        let (mut a, mut b) = (None, None);
        for &ci in &self.trip_connections[trip as usize] {
            let c = &self.connections[ci as usize];
            if c.from == from && c.departure == start {
                a = name(c.platforms[0]);
            }
            if c.to == to && c.arrival == end {
                b = name(c.platforms[1]);
            }
        }
        (a, b)
    }

    /// The first service after `after` that goes from station `from` to station `to`
    /// without a change: when it leaves and when it gets in, the earliest to leave (then the
    /// earliest in). The backup for a change: the next one if you miss yours.
    pub fn next_ride(&self, from: u32, to: u32, after: Seconds) -> Option<(Seconds, Seconds)> {
        let mut best: Option<(Seconds, Seconds)> = None;
        for &t in self.station_trips.get(from as usize)? {
            let mut dep = None;
            for &ci in &self.trip_connections[t as usize] {
                let c = &self.connections[ci as usize];
                if dep.is_none() && c.from == from && c.departure > after {
                    dep = Some(c.departure);
                }
                if let (Some(d), true) = (dep, c.to == to) {
                    if best.is_none_or(|b| (d, c.arrival) < b) {
                        best = Some((d, c.arrival));
                    }
                    break;
                }
            }
        }
        best
    }

    /// The trips that stop at `station`.
    pub fn station_trip_list(&self, station: u32) -> Option<&[u32]> {
        self.station_trips.get(station as usize).map(Vec::as_slice)
    }

    pub fn station(&self, i: u32) -> &Station {
        &self.stations[i as usize]
    }

    pub fn line_name(&self, line: u16) -> &str {
        &self.lines[line as usize]
    }

    pub fn line_id(&self, name: &str) -> Option<u16> {
        self.lines.iter().position(|l| l.eq_ignore_ascii_case(name)).map(|i| i as u16)
    }

    /// The station with the feed's id `id` (a parent station's or a stand-alone stop's).
    /// Looked through in full: it is needed a few times a plan, not in the search itself.
    pub fn station_by_id(&self, id: &str) -> Option<u32> {
        self.stations.iter().position(|s| s.gtfs_id == id).map(|i| i as u32)
    }

    /// Finds a station by name, ignoring case and words like "Station".
    pub fn station_by_name(&self, name: &str) -> Option<u32> {
        self.by_name.get(&normalise_name(name)).copied()
    }

    pub fn walk_seconds(&self, from: u32, to: u32) -> Option<Seconds> {
        self.footpaths_from[from as usize].iter().find(|f| f.to == to).map(|f| f.seconds)
    }

    /// Trips that stop at `station`, in order.
    pub fn trips_serving(&self, station: u32) -> &[u32] {
        &self.station_trips[station as usize]
    }

    /// Stations served by at least one trip that also serves `station`.
    pub fn stations_sharing_a_trip_with(&self, station: u32) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        for &t in self.trips_serving(station) {
            for &ci in &self.trip_connections[t as usize] {
                let c = &self.connections[ci as usize];
                out.insert(c.from);
                out.insert(c.to);
            }
        }
        out
    }

    /// Lines whose trains leave `station`, in order.
    pub fn lines_at(&self, station: u32) -> &[u16] {
        &self.station_lines[station as usize]
    }

    /// Every line you can be on without changing after boarding at `station`, including the
    /// line a train turns into further along (Cranbourne carrying on as Sunbury).
    pub fn lines_without_changing_from(&self, station: u32) -> BTreeSet<u16> {
        let mut out = BTreeSet::new();
        for &t in self.trips_serving(station) {
            for &ci in &self.trip_connections[t as usize] {
                out.insert(self.connections[ci as usize].line);
            }
        }
        out
    }

    /// Where the train is going, for the part of it this ride boards.
    pub fn headsign_for(&self, ride: &Leg) -> &str {
        let Leg::Ride { trip, start, .. } = *ride else { return "" };
        let t = &self.trips[trip as usize];
        t.parts.iter().rev().find(|p| p.0 <= start).map(|p| p.1.as_str()).unwrap_or(&t.headsign)
    }

    /// The stops a ride passes between where it's boarded and left, with when it gets to
    /// each (arrival time).
    pub fn stops_between(&self, ride: &Leg) -> Vec<(u32, Seconds)> {
        let Leg::Ride { trip, start, end, to, .. } = *ride else { return Vec::new() };
        self.trip_connections[trip as usize]
            .iter()
            .map(|&ci| &self.connections[ci as usize])
            .filter(|c| c.departure >= start && c.arrival <= end && c.to != to)
            .map(|c| (c.to, c.arrival))
            .collect()
    }

    /// The lines a ride is on, in order, each with the station where that part starts.
    pub fn ride_segments(&self, ride: &Leg) -> Vec<(u16, u32)> {
        let Leg::Ride { trip, start, end, from, .. } = *ride else { return Vec::new() };
        let mut out: Vec<(u16, u32)> = Vec::new();
        for &ci in &self.trip_connections[trip as usize] {
            let c = &self.connections[ci as usize];
            if c.departure < start || c.arrival > end {
                continue;
            }
            if out.last().map(|l| l.0) != Some(c.line) {
                out.push((c.line, c.from));
            }
        }
        if out.is_empty() {
            out.push((self.trips[trip as usize].line, from));
        }
        out
    }
}

/// Lowercase, without "Railway Station", bracketed parts and punctuation.
pub fn normalise_name(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut no_parens = String::with_capacity(lower.len());
    let mut depth = 0;
    for ch in lower.chars() {
        match ch {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => no_parens.push(ch),
            _ => {}
        }
    }
    let mut words: Vec<&str> = Vec::new();
    for w in no_parens.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()) {
        if w == "station" {
            if matches!(words.last(), Some(&"railway") | Some(&"train")) {
                words.pop();
            }
            continue;
        }
        words.push(w);
    }
    words.join(" ")
}

/// "Flinders Street Railway Station (Melbourne City)" becomes "Flinders Street".
pub fn display_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.ends_with(')') {
        if let Some(i) = s.rfind('(') {
            s.truncate(i);
            s = s.trim_end().to_string();
        }
    }
    for suffix in [" railway station", " train station", " station"] {
        if s.to_lowercase().ends_with(suffix) {
            s.truncate(s.len() - suffix.len());
            break;
        }
    }
    s.trim().to_string()
}

/// The bracketed part at the end of a feed name: "Port Melbourne" for "Raglan St/Albert St
/// (Port Melbourne)". Empty when there is none.
pub fn area_name(raw: &str) -> String {
    let s = raw.trim();
    match (s.ends_with(')'), s.rfind('(')) {
        (true, Some(i)) => s[i + 1..s.len() - 1].trim().to_string(),
        _ => String::new(),
    }
}

/// Where a walk from `from` to `to` goes, in words: the stop's name, or "the other stop"
/// between two stops with the same name (a bus stop on each side of the road), where the
/// name alone would read as walking to where you already are.
pub fn walk_target(tt: &Timetable, from: u32, to: u32) -> String {
    let (a, b) = (&tt.station(from).name, &tt.station(to).name);
    if a == b {
        "the other stop".into()
    } else {
        b.clone()
    }
}

/// True when this ride starts on a replacement bus rather than a train.
pub fn is_bus(tt: &Timetable, ride: &Leg) -> bool {
    tt.ride_segments(ride).first().is_some_and(|&(l, _)| is_replacement_bus(tt.line_name(l)))
}

/// The replacement buses a journey uses, by name ("Upfield replacement bus"), in order.
pub fn replacement_buses(tt: &Timetable, j: &Journey) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for leg in j.legs.iter().filter(|l| l.is_ride()) {
        for (l, _) in tt.ride_segments(leg) {
            let name = tt.line_name(l);
            if is_replacement_bus(name) && !out.iter().any(|o| o == name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Rail replacement buses are named "<line> replacement bus" by [route_line_name].
pub fn is_replacement_bus(line: &str) -> bool {
    line.to_ascii_lowercase().ends_with("replacement bus")
}

/// The name shown for a route of any mode: "Tram 19" and "Bus 903" for trams and buses,
/// and [route_line_name] for trains.
pub fn mode_line_name(mode: Mode, short: &str, long: &str, fallback: &str) -> String {
    let word = match mode {
        Mode::Train => return route_line_name(short, long, fallback),
        Mode::Tram => "Tram",
        Mode::Bus => "Bus",
        Mode::Ferry => "Ferry",
    };
    let short = short.trim();
    if !short.is_empty() {
        format!("{word} {short}")
    } else {
        format!("{word} {}", if long.trim().is_empty() { fallback } else { long.trim() })
    }
}

/// Melbourne's metro train line colours, by line group, for a timetable whose routes give
/// none. None for a line that isn't a metro train line.
pub fn metro_line_color(line: &str) -> Option<u32> {
    let c = match line.trim().to_ascii_lowercase().as_str() {
        "alamein" | "belgrave" | "glen waverley" | "lilydale" => 0xFF15_2C6B,
        "cranbourne" | "pakenham" => 0xFF27_9FD5,
        "craigieburn" | "sunbury" | "upfield" => 0xFFFF_BE00,
        "frankston" | "werribee" | "williamstown" | "stony point" => 0xFF02_8430,
        "hurstbridge" | "mernda" => 0xFFBE_1014,
        "sandringham" => 0xFFF1_78AF,
        "flemington racecourse" => 0xFF95_979A,
        _ => return None,
    };
    Some(c)
}

/// Map colour for a tram, bus or ferry line whose route gives none: tram green, bus orange,
/// ferry teal.
pub fn default_mode_color(mode: Mode) -> Option<u32> {
    match mode {
        Mode::Train => None,
        Mode::Tram => Some(0xFF78_BE20),
        Mode::Bus => Some(0xFFFF_8200),
        Mode::Ferry => Some(0xFF00_8C95),
    }
}

/// The name shown for a route; "Replacement Bus" routes become "Upfield replacement bus".
pub fn route_line_name(short: &str, long: &str, fallback: &str) -> String {
    let short = short.trim();
    let long = long.trim().trim_end_matches(" Line").trim();
    if short.eq_ignore_ascii_case("Replacement Bus") && !long.is_empty() {
        format!("{long} replacement bus")
    } else if !short.is_empty() {
        short.to_string()
    } else if !long.is_empty() {
        long.to_string()
    } else {
        fallback.to_string()
    }
}

pub struct TimetableBuild {
    pub timetable: Timetable,
    pub warnings: Vec<String>,
}

/// A station's place in metres east and north; see [geo::xy].
fn xy(s: &Station) -> (f64, f64) {
    geo::xy(LatLon::new(s.lat, s.lon))
}

/// Metres between two places from [xy]. [xy] measures longitude at Melbourne's latitude;
/// this puts it right for wherever the two places are.
fn apart(p: (f64, f64), q: (f64, f64)) -> f64 {
    let lat = (p.1 + q.1) / 2.0 / geo::M_PER_DEG_LAT;
    let fix = geo::m_per_deg_lon(lat) / geo::m_per_deg_lon(geo::MELBOURNE_LAT);
    ((p.0 - q.0) * fix).hypot(p.1 - q.1)
}

/// Walks between a tram or bus stop and every served stop or station within
/// [WALK_RADIUS_METRES], at most [MAX_WALKS_PER_STOP] from each, the nearest first. Walks
/// between two train stations come from transfers.txt, the walking links and
/// [nearby_station_walks].
/// `served` is (any service stops there, a train does) for each station.
fn nearby_walks(stations: &[Station], served: &[(bool, bool)]) -> Vec<(u32, u32, Seconds)> {
    let r = WALK_RADIUS_METRES;
    let cell = |(x, y): (f64, f64)| ((x / r).floor() as i64, (y / r).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
    let usable = |i: usize| served[i].0 && stations[i].has_position();
    for (i, s) in stations.iter().enumerate() {
        if usable(i) {
            grid.entry(cell(xy(s))).or_default().push(i as u32);
        }
    }
    let mut out = Vec::new();
    let mut near: Vec<(f64, u32)> = Vec::new();
    for (i, s) in stations.iter().enumerate() {
        if !usable(i) || served[i].1 {
            continue; // Only from tram and bus stops; walks are made both ways later.
        }
        let p = xy(s);
        let (cx, cy) = cell(p);
        near.clear();
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &j in grid.get(&(cx + dx, cy + dy)).map(Vec::as_slice).unwrap_or(&[]) {
                    if j as usize == i {
                        continue;
                    }
                    let d = apart(p, xy(&stations[j as usize]));
                    if d <= r {
                        near.push((d, j));
                    }
                }
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for &(d, j) in near.iter().take(MAX_WALKS_PER_STOP) {
            out.push((i as u32, j, walk_seconds_for(d)));
        }
    }
    out
}

/// Walks between two train stations within [WALK_RADIUS_METRES] of each other, estimated from
/// the distance like the walks to tram and bus stops, plus two minutes to get off one
/// platform and onto the other. The feed's own walks and the walking links are better
/// figures, so the caller keeps these only for pairs that have neither.
fn nearby_station_walks(stations: &[Station], served: &[(bool, bool)]) -> Vec<(u32, u32, Seconds)> {
    const PLATFORMS_S: Seconds = 120;
    let trains: Vec<u32> = (0..stations.len()).filter(|&i| served[i].1 && stations[i].has_position()).map(|i| i as u32).collect();
    let mut out = Vec::new();
    for (k, &a) in trains.iter().enumerate() {
        let p = xy(&stations[a as usize]);
        for &b in &trains[k + 1..] {
            let d = apart(p, xy(&stations[b as usize]));
            if d <= WALK_RADIUS_METRES {
                out.push((a, b, walk_seconds_for(d) + PLATFORMS_S));
            }
        }
    }
    out
}

/// Active service indexes for a day: calendar.txt plus calendar_dates.txt exceptions.
pub fn active_services(feed: &Feed, date: Date) -> HashSet<u32> {
    let bit = 1u8 << date.weekday();
    let mut active: HashSet<u32> =
        feed.calendars.iter().filter(|c| c.days & bit != 0 && c.start <= date && date <= c.end).map(|c| c.service).collect();
    for e in feed.calendar_dates.iter().filter(|e| e.date == date) {
        if e.added {
            active.insert(e.service);
        } else {
            active.remove(&e.service);
        }
    }
    active
}

/// Builds one day's timetable. Platforms are grouped into stations; trips from the day
/// before that run past midnight are included, shifted back 24 hours; trips joined by
/// in-seat transfers become one train; walks come from transfers.txt (type 2) and `links`.
pub fn build(feed: &Feed, date: Date, links: &[WalkingLink]) -> TimetableBuild {
    build_with(feed, date, links, &Mode::ALL)
}

/// [build], using only the trips of `modes`. Tram and bus stops get walks to every stop or
/// station within [WALK_RADIUS_METRES].
pub fn build_with(feed: &Feed, date: Date, links: &[WalkingLink], modes: &[Mode]) -> TimetableBuild {
    let mut warnings = Vec::new();
    let today = active_services(feed, date);
    let yesterday = active_services(feed, date.add_days(-1));

    // A station's position: its own, or the middle of its platforms if it has none.
    let mut platform_spots: HashMap<u32, (f64, f64, u32)> = HashMap::new();
    for s in &feed.stops {
        if let Some(p) = s.parent {
            if !s.lat.is_nan() && !s.lon.is_nan() {
                let e = platform_spots.entry(p).or_insert((0.0, 0.0, 0));
                e.0 += s.lat;
                e.1 += s.lon;
                e.2 += 1;
            }
        }
    }
    let position_of = |st: u32| -> (f64, f64) {
        let own = &feed.stops[st as usize];
        if !own.lat.is_nan() && !own.lon.is_nan() {
            return (own.lat, own.lon);
        }
        match platform_spots.get(&st) {
            Some(&(lat, lon, n)) if n > 0 => (lat / n as f64, lon / n as f64),
            _ => (f64::NAN, f64::NAN),
        }
    };

    let mut station_index: HashMap<u32, u32> = HashMap::new();
    let mut stations: Vec<Station> = Vec::new();
    let mut index_of = |stop: u32, stations: &mut Vec<Station>| -> u32 {
        let st = feed.station_of(stop);
        *station_index.entry(st).or_insert_with(|| {
            let s = &feed.stops[st as usize];
            let (lat, lon) = position_of(st);
            stations.push(Station { gtfs_id: s.id.clone(), name: display_name(&s.name), area: area_name(&s.name), lat, lon });
            stations.len() as u32 - 1
        })
    };

    let mut lines: Vec<String> = Vec::new();
    let mut line_ix: HashMap<String, u16> = HashMap::new();
    let mut line_colors: Vec<Option<u32>> = Vec::new();
    let mut line_modes: Vec<Mode> = Vec::new();
    let mut route_line: Vec<u16> = Vec::with_capacity(feed.routes.len());
    for r in &feed.routes {
        let name = mode_line_name(r.mode, &r.short_name, &r.long_name, &r.id);
        let id = *line_ix.entry(name.clone()).or_insert_with(|| {
            lines.push(name);
            line_colors.push(None);
            line_modes.push(r.mode);
            lines.len() as u16 - 1
        });
        // The first route of a line with a colour gives the line its colour.
        if line_colors[id as usize].is_none() {
            line_colors[id as usize] = r.color;
        }
        route_line.push(id);
    }
    for (c, &m) in line_colors.iter_mut().zip(&line_modes) {
        if c.is_none() {
            *c = default_mode_color(m);
        }
    }

    let mut continues_as: HashMap<u32, u32> = HashMap::new();
    for tr in feed.transfers.iter().filter(|t| t.is_in_seat()) {
        continues_as.entry(tr.from_trip.unwrap()).or_insert(tr.to_trip.unwrap());
    }

    let mut platform_names = vec![String::new()];
    let mut platform_ix: HashMap<&str, u16> = HashMap::new();
    let mut platform_of = |stop: u32| -> u16 {
        let p = feed.stops[stop as usize].platform.as_str();
        if p.is_empty() {
            return 0;
        }
        *platform_ix.entry(p).or_insert_with(|| {
            platform_names.push(p.to_string());
            (platform_names.len() - 1).min(u16::MAX as usize) as u16
        })
    };

    let mut trips = Vec::new();
    let mut connections = Vec::new();
    for (offset, services) in [(0, &today), (-DAY, &yesterday)] {
        let active = |t: u32| {
            let trip = &feed.trips[t as usize];
            services.contains(&trip.service) && modes.contains(&feed.routes[trip.route as usize].mode)
        };
        let continued: HashSet<u32> =
            continues_as.iter().filter(|(&a, &b)| active(a) && active(b)).map(|(_, &b)| b).collect();
        for head in 0..feed.trips.len() as u32 {
            if !active(head) || continued.contains(&head) {
                continue;
            }
            let mut chain = vec![head];
            while chain.len() < MAX_CHAIN {
                match continues_as.get(chain.last().unwrap()) {
                    Some(&next) if active(next) && !chain.contains(&next) => chain.push(next),
                    _ => break,
                }
            }
            // (from stop time, to stop time, line)
            let mut hops = Vec::new();
            let mut parts = Vec::new();
            let mut prev_last: Option<crate::gtfs::StopTime> = None;
            for &part in &chain {
                let times = feed.stop_times.get(part as usize);
                if times.is_empty() {
                    continue;
                }
                let line = route_line[feed.trips[part as usize].route as usize];
                parts.push((times[0].departure + offset, feed.trips[part as usize].headsign.clone()));
                if let Some(p) = prev_last {
                    if feed.station_of(p.stop) != feed.station_of(times[0].stop) {
                        hops.push((p, times[0], line));
                    }
                }
                for w in times.windows(2) {
                    hops.push((w[0], w[1], line));
                }
                prev_last = Some(*times.last().unwrap());
            }
            hops.retain(|(a, b, _)| a.departure + offset >= 0 && b.arrival >= a.departure);
            if hops.is_empty() {
                continue;
            }
            let t = trips.len() as u32;
            let head_trip = &feed.trips[head as usize];
            let is_train = feed.routes[head_trip.route as usize].mode == Mode::Train;
            let id = chain.iter().map(|&c| feed.trips[c as usize].id.as_str()).collect::<Vec<_>>().join("+");
            trips.push(TripInfo {
                gtfs_id: if offset == 0 { id } else { format!("{id}@prev") },
                line: route_line[head_trip.route as usize],
                headsign: head_trip.headsign.clone(),
                parts: if parts.len() > 1 { parts } else { Vec::new() },
            });
            for (a, b, line) in hops {
                connections.push(Connection {
                    from: index_of(a.stop, &mut stations),
                    to: index_of(b.stop, &mut stations),
                    departure: a.departure + offset,
                    arrival: b.arrival + offset,
                    trip: t,
                    line,
                    // Platform numbers are for trains: tram and bus stop codes aren't platforms.
                    platforms: if is_train { [platform_of(a.stop), platform_of(b.stop)] } else { [0, 0] },
                });
            }
        }
    }

    let mut footpaths = Vec::new();
    let mut min_change: HashMap<u32, Seconds> = HashMap::new();
    // Station-wide rows only: one for two given trips, or one saying a transfer is not
    // possible (3) or in-seat (4, 5), says nothing about changing between other trains.
    for tr in feed.transfers.iter().filter(|t| t.from_trip.is_none() && t.to_trip.is_none() && t.kind <= 2) {
        let a = index_of(tr.from_stop, &mut stations);
        let b = index_of(tr.to_stop, &mut stations);
        let Some(secs) = tr.min_seconds else { continue };
        if a == b {
            let e = min_change.entry(a).or_insert(secs);
            *e = (*e).max(secs);
        } else if tr.kind == 2 {
            footpaths.push((a, b, secs));
        }
    }

    let mut by_name: HashMap<String, u32> = HashMap::new();
    for (i, s) in stations.iter().enumerate() {
        by_name.entry(normalise_name(&s.name)).or_insert(i as u32);
    }
    // A walking link replaces the feed's own walk between the same two stations, so its
    // platform to platform time is the one used.
    let linked: Vec<(u32, u32)> = links
        .iter()
        .filter_map(|l| Some((*by_name.get(&normalise_name(&l.station_a))?, *by_name.get(&normalise_name(&l.station_b))?)))
        .collect();
    footpaths.retain(|&(a, b, _)| !linked.iter().any(|&(x, y)| (a, b) == (x, y) || (a, b) == (y, x)));
    for link in links {
        let a = by_name.get(&normalise_name(&link.station_a));
        let b = by_name.get(&normalise_name(&link.station_b));
        match (a, b) {
            (Some(&a), Some(&b)) => footpaths.push((a, b, link.seconds)),
            _ => {
                let mut missing = Vec::new();
                if a.is_none() {
                    missing.push(link.station_a.as_str());
                }
                if b.is_none() {
                    missing.push(link.station_b.as_str());
                }
                warnings.push(format!(
                    "Walking link {} to {} skipped: no station named {}",
                    link.station_a,
                    link.station_b,
                    missing.join(" or ")
                ));
            }
        }
    }

    // Which stations trains, trams and buses stop at.
    let n = stations.len();
    let mut served = vec![(false, false); n]; // (any service, a train)
    for c in &connections {
        let train = line_modes[c.line as usize] == Mode::Train;
        for s in [c.from, c.to] {
            let e = &mut served[s as usize];
            e.0 = true;
            e.1 |= train;
        }
    }
    // Walks between nearby train stations the feed and the links leave out, so a change on
    // foot is found anywhere, not only where someone wrote it down.
    let known: HashSet<(u32, u32)> = footpaths.iter().flat_map(|&(a, b, _)| [(a, b), (b, a)]).collect();
    footpaths.extend(nearby_station_walks(&stations, &served).into_iter().filter(|&(a, b, _)| !known.contains(&(a, b))));
    footpaths.extend(nearby_walks(&stations, &served));

    let changes = (0..n as u32)
        .map(|i| {
            let default = if served[i as usize].0 && !served[i as usize].1 { STOP_MIN_CHANGE } else { DEFAULT_MIN_CHANGE };
            *min_change.get(&i).unwrap_or(&default)
        })
        .collect();
    let mut timetable = Timetable::new(stations, trips, lines, connections, &footpaths, Some(changes));
    timetable.line_colors = line_colors;
    timetable.line_modes = line_modes;
    timetable.platform_names = platform_names;
    timetable.date = Some(date);
    timetable.stop_station = (0..feed.stops.len() as u32)
        .filter_map(|i| station_index.get(&feed.station_of(i)).map(|&s| (feed.stops[i as usize].id.clone(), s)))
        .collect();
    timetable.route_line = feed.routes.iter().zip(&route_line).map(|(r, &l)| (r.id.clone(), l)).collect();
    TimetableBuild { timetable, warnings }
}

#[cfg(test)]
mod tests {
    #[test]
    fn metro_lines_have_their_group_colours() {
        use super::metro_line_color;
        assert_eq!(metro_line_color("Upfield"), Some(0xFFFF_BE00));
        assert_eq!(metro_line_color(" pakenham "), metro_line_color("Cranbourne"));
        assert_eq!(metro_line_color("Tram 19"), None);
    }

    use super::*;
    use std::io::{Cursor, Write};

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    /// Any two train stations close together get a walk, estimated from the distance, unless
    /// the feed or a walking link gives one.
    #[test]
    fn nearby_train_stations_get_a_walk_anywhere() {
        // Alpha and Beta are about 220 m apart on different lines; Gamma is 2 km away.
        let feed = Feed::read_zip(Cursor::new(zip_of(&[
            ("stops.txt", "stop_id,stop_name,stop_lat,stop_lon\nA,Alpha,-37.900,145.000\nB,Beta,-37.902,145.000\nC,Gamma,-37.918,145.000\nD,Delta,-37.950,145.000\n"),
            ("routes.txt", "route_id,route_short_name,route_long_name,route_type\nR1,One,One Line,2\nR2,Two,Two Line,2\n"),
            ("trips.txt", "route_id,service_id,trip_id\nR1,S,T1\nR2,S,T2\n"),
            (
                "stop_times.txt",
                "trip_id,stop_id,arrival_time,departure_time,stop_sequence\n\
T1,A,08:00:00,08:00:00,1\nT1,C,08:05:00,08:05:00,2\nT2,B,08:10:00,08:10:00,1\nT2,D,08:20:00,08:20:00,2\n",
            ),
            ("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nS,1,1,1,1,1,1,1,20261201,20261231\n"),
        ])))
        .unwrap();
        let date = Date::from_ymd(2026, 12, 14);
        let tt = build(&feed, date, &[]).timetable;
        let id = |n: &str| tt.station_by_name(n).unwrap();
        let walk = tt.walk_seconds(id("Alpha"), id("Beta")).expect("a walk between Alpha and Beta");
        assert!((300..=480).contains(&walk), "{walk}");
        assert_eq!(tt.walk_seconds(id("Beta"), id("Alpha")), Some(walk));
        assert_eq!(tt.walk_seconds(id("Alpha"), id("Gamma")), None);
        // A walking link's own time wins over the estimate.
        let link = WalkingLink { station_a: "Alpha".into(), station_b: "Beta".into(), seconds: 900, note: String::new() };
        let tt = build(&feed, date, &[link]).timetable;
        assert_eq!(tt.walk_seconds(tt.station_by_name("Alpha").unwrap(), tt.station_by_name("Beta").unwrap()), Some(900));
    }

    #[test]
    fn a_walk_given_both_ways_keeps_each_directions_time() {
        let st = vec![Station::new("a", "A"), Station::new("b", "B")];
        let tt = Timetable::new(st, vec![], vec![], vec![], &[(0, 1, 60), (1, 0, 300)], None);
        assert_eq!(tt.walk_seconds(0, 1), Some(60));
        assert_eq!(tt.walk_seconds(1, 0), Some(300));
    }

    /// Only a station-wide transfer row sets a station's change time. A row for two given
    /// trips, or one saying a transfer is not possible, says nothing about other trains.
    #[test]
    fn only_station_wide_transfers_set_the_change_time() {
        let feed = Feed::read_zip(Cursor::new(zip_of(&[
            ("stops.txt", "stop_id,stop_name,stop_lat,stop_lon\nA,Alpha,-37.900,145.000\nB,Beta,-37.950,145.000\n"),
            ("routes.txt", "route_id,route_short_name,route_long_name,route_type\nR1,One,One Line,2\n"),
            ("trips.txt", "route_id,service_id,trip_id\nR1,S,T1\nR1,S,T2\n"),
            (
                "stop_times.txt",
                "trip_id,stop_id,arrival_time,departure_time,stop_sequence\n\
T1,A,08:00:00,08:00:00,1\nT1,B,08:10:00,08:10:00,2\nT2,B,08:20:00,08:20:00,1\nT2,A,08:30:00,08:30:00,2\n",
            ),
            ("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nS,1,1,1,1,1,1,1,20261201,20261231\n"),
            (
                "transfers.txt",
                "from_stop_id,to_stop_id,transfer_type,min_transfer_time,from_trip_id,to_trip_id\n\
B,B,2,600,T1,T2\nA,A,3,900,,\nB,B,2,240,,\n",
            ),
        ])))
        .unwrap();
        let tt = build(&feed, Date::from_ymd(2026, 12, 14), &[]).timetable;
        let id = |n: &str| tt.station_by_name(n).unwrap() as usize;
        assert_eq!(tt.min_change[id("Alpha")], DEFAULT_MIN_CHANGE, "not-possible row");
        assert_eq!(tt.min_change[id("Beta")], 240, "trip-to-trip row");
    }
}
