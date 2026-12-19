//! Planning by bike (the Bike chip on the Trip tab): bike routes from From to To of each
//! kind (Low stress, Quieter, Fastest), and bike and train trips: riding to a station and
//! parking there, or taking the bike on board where the city allows (see
//! [crate::bikes::on_board_modes]) and riding the rest of the way. Each comes as an
//! [OptionView] like any trip, so the results list, the map and sharing show it the same way.

use crate::bikes::{self, BikeMap, BikeRoute, Part, Profile, Rider, Vehicle};
use crate::city::City;
use crate::geo;
use crate::map::{JourneyMap, LatLon, MapStop, MapStopRole, TrackShapes};
use crate::router::{Ends, Router};
use crate::session::{leg_view, map_with_walks, LegView, OptionView};
use crate::settings::Settings;
use crate::streets::Streets;
use crate::timetable::{is_replacement_bus, Journey, Timetable};
use crate::{clock, Date, Seconds};

/// Said when the street map is from before bikes.
pub const NO_BIKE_LAYER: &str = "This street map has no bike routes yet. Download it again in Settings > Map (Download walking map).";
pub const NO_STREET_MAP: &str = "Bike routes need the street map: Settings > Map, Download walking map.";

/// Stations this far from the start (or end), in a straight line, are tried for riding to.
const STATION_RADIUS_M: f64 = 8000.0;
/// At most this many minutes riding to or from a station.
const STATION_RIDE_S: f64 = 40.0 * 60.0;
/// Locking the bike up, or getting it onto the platform.
const PARK_S: Seconds = 120;
const BOARD_S: Seconds = 60;

/// What to plan from.
pub struct Input<'a> {
    pub tt: &'a Timetable,
    pub shapes: Option<&'a TrackShapes>,
    pub streets: &'a Streets,
    pub from: u32,
    pub to: u32,
    pub time: Seconds,
    pub arrive_by: bool,
    pub date: Date,
    pub city: City,
    pub settings: Settings,
}

fn position(tt: &Timetable, s: u32) -> Option<LatLon> {
    let st = tt.station(s);
    st.has_position().then(|| LatLon::new(st.lat, st.lon))
}

fn rider(inp: &Input, p: Profile) -> Rider {
    Rider::for_city(inp.city, p, inp.settings.vehicle, inp.settings.avoid_hills)
}

/// The longest ride allowed in one trip, as range (see [BikeRoute::range_m]).
fn max_ride_m(inp: &Input) -> f64 {
    if inp.settings.max_ride_km > 0 {
        inp.settings.max_ride_km as f64 * 1000.0
    } else {
        f64::INFINITY
    }
}

fn noun(inp: &Input) -> &'static str {
    inp.settings.vehicle.noun()
}

/// Bike routes and bike and train trips from `inp.from` to `inp.to`.
pub fn plan(inp: &Input) -> Result<Vec<OptionView>, String> {
    let bm = BikeMap::new(inp.streets).ok_or(NO_BIKE_LAYER)?;
    if inp.settings.vehicle == Vehicle::EScooter && !bikes::scooters_allowed(inp.city) {
        return Err("Private e-scooters may only be ridden on private property in New South Wales, so there are no scooter routes here.".into());
    }
    let tt = inp.tt;
    let limit = max_ride_m(inp);
    let (Some(pa), Some(pb)) = (position(tt, inp.from), position(tt, inp.to)) else {
        return Err("The timetable doesn't say where these stops are, so there's no bike route.".into());
    };
    let straight = geo::metres(pa, pb);
    let mut out: Vec<OptionView> = Vec::new();
    let mut lengths: Vec<f64> = Vec::new();
    for p in Profile::ALL {
        let Some(r) = bm.route(pa, pb, rider(inp, p), straight * 2.5 + 5000.0) else { continue };
        // Two kinds that find the same way show once, under the first.
        if lengths.iter().any(|m| (m - r.metres).abs() < 15.0) {
            continue;
        }
        lengths.push(r.metres);
        if r.range_m() > limit {
            out.push(too_far(inp, &r));
            continue;
        }
        let start = if inp.arrive_by { inp.time - r.seconds.round() as Seconds } else { inp.time };
        out.push(bike_only(inp, &r, start, pa, pb));
    }
    if !inp.arrive_by {
        out.extend(park_and_ride(inp, &bm, pa));
        out.extend(on_board(inp, &bm, pa, pb));
    }
    if out.is_empty() {
        return Err("No bike route was found between these stops on the street map.".into());
    }
    // Those over the limit last.
    out.sort_by_key(|v| !v.has_journey);
    let quickest = out.iter().enumerate().filter(|(_, v)| v.has_journey).min_by_key(|(_, v)| (v.arrive_at - v.depart_at, v.arrive_at)).map(|(i, _)| i);
    for (i, v) in out.iter_mut().enumerate() {
        v.fastest = Some(i) == quickest;
        v.train = i;
        v.first_of_train = true;
        v.others = 0;
        v.plan_order = i;
    }
    Ok(out)
}

/// A route over the longest ride allowed: listed, saying so, with no times.
fn too_far(inp: &Input, r: &BikeRoute) -> OptionView {
    let range = if inp.settings.vehicle.motor() && r.climb_m.unwrap_or(0.0) >= 5.0 {
        format!(" (about {:.0} km of range with the hills)", r.range_m() / 1000.0)
    } else {
        String::new()
    };
    OptionView {
        label: format!("{}: {:.1} km{range}, over your {} km limit", label_of(inp, r), r.ridden_m() / 1000.0, inp.settings.max_ride_km),
        arrive: "-".into(),
        minutes: "-".into(),
        changes: "-".into(),
        wait: "-".into(),
        walk: "-".into(),
        ..Default::default()
    }
}

/// The bike leg of a trip.
fn bike_leg(inp: &Input, r: &BikeRoute, start: Seconds, from: &str, to: &str, ending: &str) -> LegView {
    let end = start + r.seconds.round() as Seconds;
    let walk = r.walk_minutes();
    let thing = noun(inp).to_lowercase();
    let mut note = r.parts_text();
    if walk > 0 {
        note.push_str(&format!(". Walk the {thing} about {walk} min where riding isn't allowed"));
    }
    if inp.settings.vehicle.motor() {
        note.push_str(&format!(". Uses about {:.1} km of range", r.range_m() / 1000.0));
    }
    LegView {
        kind: "bike",
        line: noun(inp).into(),
        color: Part::Path.color(),
        title: format!("{}  Ride to {to}{ending}", clock(start)),
        detail: format!("{from} → {to}, {}, arrive {}", r.distance_text(), clock(end)),
        what: format!("Ride {} min · {}{ending}", r.minutes(), r.distance_text()),
        note,
        from: from.to_string(),
        to: to.to_string(),
        start,
        end,
        ..Default::default()
    }
}

fn label_of(inp: &Input, r: &BikeRoute) -> String {
    format!("{}, {}", noun(inp), r.rider.profile.name().to_lowercase())
}

fn bike_only(inp: &Input, r: &BikeRoute, start: Seconds, pa: LatLon, pb: LatLon) -> OptionView {
    let tt = inp.tt;
    let (from, to) = (tt.station(inp.from).name.clone(), tt.station(inp.to).name.clone());
    let leg = bike_leg(inp, r, start, &from, &to, "");
    let end = leg.end;
    OptionView {
        label: label_of(inp, r),
        arrive: clock(end),
        minutes: ((end - start) / 60).max(1).to_string(),
        changes: "0".into(),
        wait: "0".into(),
        walk: r.walk_minutes().to_string(),
        has_journey: true,
        depart_at: start,
        arrive_at: end,
        legs: vec![leg],
        rides: vec![(r.clone(), format!("You've arrived at {to}."))],
        map: Some(JourneyMap {
            legs: r.map_legs(),
            stops: vec![
                MapStop { station: inp.from, name: from, at: pa, role: MapStopRole::Start },
                MapStop { station: inp.to, name: to, at: pb, role: MapStopRole::End },
            ],
        }),
        ..Default::default()
    }
}

/// Stations near `at` that trains (or ferries, or light rail) leave from, nearest first:
/// those with a line in `modes` (replacement buses left out), within the radius.
fn stations_near(tt: &Timetable, at: LatLon, modes: &[crate::gtfs::Mode], skip: u32, max: usize) -> Vec<(u32, LatLon)> {
    // Served by those modes, getting on or off.
    let mut served = vec![false; tt.stations.len()];
    for c in &tt.connections {
        if modes.contains(&tt.line_mode(c.line)) && !is_replacement_bus(tt.line_name(c.line)) {
            served[c.from as usize] = true;
            served[c.to as usize] = true;
        }
    }
    let mut v: Vec<(f64, u32, LatLon)> = Vec::new();
    for s in 0..tt.stations.len() as u32 {
        if s == skip {
            continue;
        }
        let Some(p) = position(tt, s) else { continue };
        let d = geo::metres(at, p);
        if d > STATION_RADIUS_M {
            continue;
        }
        if served[s as usize] {
            v.push((d, s, p));
        }
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.into_iter().take(max).map(|(_, s, p)| (s, p)).collect()
}

/// The train part's legs, map and facts, with bike legs before (and after) it.
#[allow(clippy::too_many_arguments)]
fn with_train(
    inp: &Input,
    tt: &Timetable,
    j: &Journey,
    label: String,
    before: (&BikeRoute, Seconds, &str),
    after: Option<(&BikeRoute, Seconds)>,
    pa: LatLon,
    pb: Option<LatLon>,
    note: &str,
) -> OptionView {
    let from_name = tt.station(inp.from).name.clone();
    let first = j.legs[0].from();
    let first_name = tt.station(first).name.clone();
    let (r0, start0, ending) = before;
    let mut legs = vec![bike_leg(inp, r0, start0, &from_name, &first_name, ending)];
    legs.extend(j.legs.iter().map(|l| leg_view(tt, l)));
    let mut end = j.arrival();
    let mut map = map_with_walks(j, tt, inp.shapes, Some(inp.streets), false);
    let mut bike_legs = r0.map_legs();
    for s in &mut map.stops {
        if s.role == MapStopRole::Start {
            s.role = MapStopRole::Change;
        }
    }
    map.stops.insert(0, MapStop { station: inp.from, name: from_name.clone(), at: pa, role: MapStopRole::Start });
    let mut walk_mins = r0.walk_minutes();
    let thing = noun(inp).to_lowercase();
    let at_first = if after.is_some() {
        format!("You're at {first_name}. Take the {thing} on board.")
    } else {
        format!("You're at {first_name}. Park the {thing} there.")
    };
    let mut rides = vec![(r0.clone(), at_first)];
    if let (Some((r1, start1)), Some(pb)) = (after, pb) {
        let last = j.legs.last().unwrap().to();
        let to_name = tt.station(inp.to).name.clone();
        legs.push(bike_leg(inp, r1, start1, &tt.station(last).name, &to_name, ""));
        if let Some(first) = legs.first_mut() {
            first.note.push_str(&format!(". Riding {:.1} km in all", (r0.ridden_m() + r1.ridden_m()) / 1000.0));
        }
        end = start1 + r1.seconds.round() as Seconds;
        for s in &mut map.stops {
            if s.role == MapStopRole::End {
                s.role = MapStopRole::Change;
            }
        }
        map.stops.push(MapStop { station: inp.to, name: to_name, at: pb, role: MapStopRole::End });
        walk_mins += r1.walk_minutes();
        rides.push((r1.clone(), format!("You've arrived at {}.", tt.station(inp.to).name)));
        map.legs.extend(r1.map_legs());
    }
    bike_legs.extend(std::mem::take(&mut map.legs));
    map.legs = bike_legs;
    OptionView {
        label,
        arrive: clock(end),
        minutes: ((end - start0) / 60).max(1).to_string(),
        changes: j.changes().to_string(),
        wait: (j.wait_seconds() / 60).to_string(),
        walk: (j.walk_seconds() / 60 + walk_mins).to_string(),
        has_journey: true,
        depart_at: start0,
        arrive_at: end,
        platform: legs.iter().find(|l| l.kind != "walk" && l.kind != "bike").map(|l| l.platform.clone()).unwrap_or_default(),
        bus_note: note.to_string(),
        rides,
        legs,
        map: Some(map),
        ..Default::default()
    }
}

/// Ride to a station, park the bike, and go on by train (or whatever's quickest from there).
/// The two that get in soonest, if they beat riding all the way.
fn park_and_ride(inp: &Input, bm: &BikeMap, pa: LatLon) -> Vec<OptionView> {
    use crate::gtfs::Mode::*;
    let tt = inp.tt;
    let modes: &[crate::gtfs::Mode] = &[Train, Ferry];
    let near = stations_near(tt, pa, modes, inp.from, 30);
    if near.is_empty() {
        return Vec::new();
    }
    let r = rider(inp, inp.settings.bike_profile);
    let rides = bm.routes_to_many(pa, &near.iter().map(|n| n.1).collect::<Vec<_>>(), r, STATION_RIDE_S);
    let limit = max_ride_m(inp);
    let mut tried: Vec<(u32, BikeRoute)> = near.iter().zip(rides).filter_map(|(n, r)| r.map(|r| (n.0, r))).filter(|(_, r)| r.range_m() <= limit).collect();
    tried.sort_by(|a, b| a.1.seconds.total_cmp(&b.1.seconds));
    tried.truncate(6);
    let router = Router::new(tt);
    let mut found: Vec<(Seconds, OptionView)> = Vec::new();
    for (s, route) in &tried {
        if *s == inp.to {
            continue;
        }
        let ready = inp.time + route.seconds.round() as Seconds + PARK_S;
        let Some(j) = router.earliest_arrival(*s, inp.to, ready, None) else { continue };
        let label = format!("Ride to {} and park", tt.station(*s).name);
        let ending = format!(", park the {}", noun(inp).to_lowercase());
        let v = with_train(inp, tt, &j, label, (route, inp.time, &ending), None, pa, None, "");
        found.push((j.arrival(), v));
    }
    found.sort_by_key(|f| f.0);
    found.truncate(2);
    found.into_iter().map(|f| f.1).collect()
}

/// The day's timetable with only what a bike may board (see [bikes::on_board_at]).
fn bike_timetable(tt: &Timetable, city: City, vehicle: Vehicle, date: Date) -> Timetable {
    let connections: Vec<_> = tt
        .connections
        .iter()
        .filter(|c| !is_replacement_bus(tt.line_name(c.line)) && bikes::on_board_at(city, vehicle, tt.line_mode(c.line), date, c.departure))
        .copied()
        .collect();
    let footpaths: Vec<(u32, u32, Seconds)> =
        tt.footpaths_from.iter().enumerate().flat_map(|(a, fs)| fs.iter().map(move |f| (a as u32, f.to, f.seconds))).collect();
    let mut out = Timetable::new(tt.stations.clone(), tt.trips.clone(), tt.lines.clone(), connections, &footpaths, Some(tt.min_change.clone()));
    out.copy_extras_from(tt);
    out
}

/// Ride to a station, take the bike on board, and ride from the station you get off at.
fn on_board(inp: &Input, bm: &BikeMap, pa: LatLon, pb: LatLon) -> Vec<OptionView> {
    let modes = bikes::on_board_modes(inp.city, inp.settings.vehicle);
    if modes.is_empty() {
        return Vec::new();
    }
    let tt = inp.tt;
    let r = rider(inp, inp.settings.bike_profile);
    let starts = stations_near(tt, pa, modes, u32::MAX, 20);
    let ends = stations_near(tt, pb, modes, u32::MAX, 10);
    if starts.is_empty() || ends.is_empty() {
        return Vec::new();
    }
    let rides_in = bm.routes_to_many(pa, &starts.iter().map(|n| n.1).collect::<Vec<_>>(), r, STATION_RIDE_S);
    let mut ins: Vec<(u32, BikeRoute)> = starts.iter().zip(rides_in).filter_map(|(n, r)| r.map(|r| (n.0, r))).collect();
    ins.sort_by(|a, b| a.1.seconds.total_cmp(&b.1.seconds));
    ins.truncate(5);
    let rides_out = bm.routes_from_many(&ends.iter().map(|n| n.1).collect::<Vec<_>>(), pb, r, STATION_RIDE_S);
    let outs: Vec<(u32, BikeRoute)> = ends.iter().zip(rides_out).filter_map(|(n, r)| r.map(|r| (n.0, r))).collect();
    if ins.is_empty() || outs.is_empty() {
        return Vec::new();
    }
    let btt = bike_timetable(tt, inp.city, inp.settings.vehicle, inp.date);
    let limit = max_ride_m(inp);
    let router = Router::new(&btt);
    let mut found: Vec<(Seconds, OptionView)> = Vec::new();
    for (s, route_in) in &ins {
        let ready = inp.time + route_in.seconds.round() as Seconds + BOARD_S;
        let targets: Vec<(u32, Seconds)> = outs.iter().filter(|o| o.0 != *s).map(|o| (o.0, Seconds::MAX)).collect();
        if targets.is_empty() {
            continue;
        }
        let journeys = router.earliest_arrivals_by(*s, &targets, ready, None, None, Ends::ANY);
        for (j, (t, _)) in journeys.into_iter().zip(&targets) {
            let Some(j) = j else { continue };
            let Some((_, route_out)) = outs.iter().find(|o| o.0 == *t) else { continue };
            if route_in.range_m() + route_out.range_m() > limit {
                continue;
            }
            let off = j.arrival() + BOARD_S;
            let total = off + route_out.seconds.round() as Seconds;
            let label = format!("{} on board from {}", noun(inp), btt.station(*s).name);
            let v = with_train(inp, &btt, &j, label, (route_in, inp.time, ""), Some((route_out, off)), pa, Some(pb), bikes::on_board_note(inp.city, inp.settings.vehicle));
            found.push((total, v));
        }
    }
    found.sort_by_key(|f| f.0);
    // Two, from different stations.
    let mut out: Vec<OptionView> = Vec::new();
    for (_, v) in found {
        if out.len() < 2 && !out.iter().any(|o| o.label == v.label) {
            out.push(v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bikes::{edge_byte, BikeInfo, KIND_ROAD};
    use crate::streets::RawEdge;
    use crate::timetable::{Connection, Station, TripInfo};

    /// A street 10 km long, east-west, with junctions every km, and three stations along it:
    /// A at 0 km, S at 1 km and T at 9 km, B at 10 km; a train runs S to T.
    fn world() -> (Timetable, Streets) {
        let lat = -37.8;
        let step = 1000.0 / geo::m_per_deg_lon(lat);
        let at = |k: f64| LatLon::new(lat, 144.9 + k * step);
        let nodes: Vec<(i32, i32)> = (0..=10).map(|k| ((lat * 1e6) as i32, ((144.9 + k as f64 * step) * 1e6).round() as i32)).collect();
        let edges: Vec<RawEdge> = (0..10).map(|k| RawEdge { a: k, b: k + 1, len_dm: 10_000, flags: crate::streets::ROAD, points: vec![] }).collect();
        let mut s = Streets::from_parts("melbourne", "2026-12-01", &nodes, &edges);
        s.set_bikes(BikeInfo { edge: vec![edge_byte(2, KIND_ROAD, false, 0); 10], elev_dm: Vec::new(), node: vec![0; 11], ..Default::default() });
        let st = |id: &str, k: f64| {
            let p = at(k);
            Station { gtfs_id: id.into(), name: id.into(), area: String::new(), lat: p.lat, lon: p.lon }
        };
        let stations = vec![st("A", 0.0), st("S", 1.0), st("T", 9.0), st("B", 10.0)];
        let trips = vec![TripInfo { gtfs_id: "t".into(), line: 0, headsign: "T".into(), parts: vec![] }];
        let conns = vec![Connection { from: 1, to: 2, departure: 8 * 3600 + 600, arrival: 8 * 3600 + 900, trip: 0, line: 0, platforms: [0, 0] }];
        // A long walk from T to B, so parking at S and walking on is a trip too.
        let tt = Timetable::new(stations, trips, vec!["Line".into()], conns, &[(2, 3, 900)], None);
        (tt, s)
    }

    #[test]
    fn bike_routes_and_bike_and_train_trips() {
        let (tt, s) = world();
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: 0, to: 3, time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        let labels: Vec<&str> = views.iter().map(|v| v.label.as_str()).collect();
        // One bike route (the only street), riding to S and parking, and the bike on board.
        assert!(labels[0].starts_with("Bike, "), "{labels:?}");
        assert!(labels.iter().any(|l| l.starts_with("Ride to S")), "{labels:?}");
        let board = views.iter().find(|v| v.label.starts_with("Bike on board from S")).expect("bike on board");
        assert_eq!(board.legs.first().unwrap().kind, "bike");
        assert_eq!(board.legs.last().unwrap().kind, "bike");
        // 1 km at 4.4 m/s, a minute to board, the train at 08:10 to 08:15, a minute off, 1 km.
        assert!(board.arrive_at < 8 * 3600 + 20 * 60, "{}", clock(board.arrive_at));
        let only = &views[0];
        assert!(board.arrive_at < only.arrive_at, "the train is quicker than riding 10 km");
        assert!(board.fastest);
        assert!(board.map.as_ref().unwrap().legs.len() >= 3);
    }

    #[test]
    fn no_bikes_on_board_in_hobart_or_perth_peak() {
        let (tt, s) = world();
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: 0, to: 3, time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Hobart, settings: Settings::default() };
        assert!(!plan(&inp).unwrap().iter().any(|v| v.label.starts_with("Bike on board")));
        // Monday 21 December 2026, 08:10 in Perth: the peak.
        let perth = Input { city: City::Perth, ..inp };
        assert!(!plan(&perth).unwrap().iter().any(|v| v.label.starts_with("Bike on board")));
        assert!(bikes::on_board_at(City::Perth, Vehicle::Bike, crate::gtfs::Mode::Train, Date::from_ymd(2026, 12, 19), 8 * 3600), "Saturday is fine");
    }

    #[test]
    fn a_scooter_with_20_km_of_range() {
        let (tt, s) = world();
        let mut settings = Settings { vehicle: Vehicle::EScooter, max_ride_km: 5, ..Settings::default() };
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: 0, to: 3, time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings };
        let views = plan(&inp).unwrap();
        // Riding all 10 km is over 5 km: listed last, saying so; riding 1 km each end and
        // taking the scooter on the train fits.
        let last = views.last().unwrap();
        assert!(!last.has_journey && last.label.contains("over your 5 km limit"), "{:?}", views.iter().map(|v| &v.label).collect::<Vec<_>>());
        let board = views.iter().find(|v| v.label.starts_with("Scooter on board from S")).expect("scooter on board");
        assert!(board.legs[0].note.contains("km of range"));
        assert!(board.fastest);
        // No private scooters in Sydney.
        settings.max_ride_km = 0;
        assert!(plan(&Input { city: City::Sydney, settings, ..inp }).is_err());
    }

    #[test]
    fn arriving_by_a_time_leaves_in_time() {
        let (tt, s) = world();
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: 0, to: 3, time: 9 * 3600, arrive_by: true, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        assert!(views.iter().all(|v| v.arrive_at <= 9 * 3600 + 1));
    }
}
