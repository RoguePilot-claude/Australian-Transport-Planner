//! Planning by bike (the Ride tab, or the Bike chip on the Trip tab): bike routes from From
//! to To, each a stop or a spot on the map (an address, a tapped spot, where you are), of each
//! kind (Low stress, Quieter, Fastest), and bike and train trips: riding to a station and
//! parking there, or taking the bike on board where the city allows (see
//! [crate::bikes::on_board_modes]) and riding the rest of the way. Each comes as an
//! [OptionView] like any trip, so the results list, the map and sharing show it the same way.

use crate::bikes::{self, BikeMap, BikeRoute, Part, Profile, Rider, Vehicle};
use crate::city::City;
use crate::geo;
use crate::map::{JourneyMap, LatLon, MapLeg, MapLegKind, MapStop, MapStopRole, TrackShapes, WALK_COLOR};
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

/// A ride shorter than this to or from a station isn't shown as a leg.
const MIN_LEG_M: f64 = 30.0;
/// Riding to a station this close isn't worth the bike: it's a walk.
const MIN_PARK_RIDE_M: f64 = 250.0;

/// A spot this close to a station is walked from there when the train ends nearer it.
const WALK_ON_M: f64 = 1200.0;

/// Where a ride starts or ends: a stop, or a spot on the map.
#[derive(Clone, Debug, PartialEq)]
pub struct End {
    /// The stop's station in the timetable, or None for a spot.
    pub station: Option<u32>,
    pub name: String,
    pub at: LatLon,
}

impl End {
    /// Station `s`, where the timetable says it is.
    pub fn station(tt: &Timetable, s: u32) -> Option<End> {
        Some(End { station: Some(s), name: tt.station(s).name.clone(), at: position(tt, s)? })
    }

    pub fn spot(name: &str, at: LatLon) -> End {
        End { station: None, name: name.to_string(), at }
    }

    /// The station for the map's markers (none for a spot).
    fn id(&self) -> u32 {
        self.station.unwrap_or(u32::MAX)
    }
}

/// What to plan from.
pub struct Input<'a> {
    pub tt: &'a Timetable,
    pub shapes: Option<&'a TrackShapes>,
    pub streets: &'a Streets,
    pub from: End,
    pub to: End,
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
    let limit = max_ride_m(inp);
    let (pa, pb) = (inp.from.at, inp.to.at);
    let straight = geo::metres(pa, pb);
    if straight < 20.0 {
        return Err("From and To are the same place.".into());
    }
    let mut out: Vec<OptionView> = Vec::new();
    let mut found: Vec<BikeRoute> = Vec::new();
    for p in Profile::ALL {
        let Some(r) = bm.route(pa, pb, rider(inp, p), straight * 2.5 + 5000.0) else { continue };
        // Two kinds that find the same way show once, under the first.
        if found.iter().any(|f| same_way(f, &r)) {
            continue;
        }
        // Riding a little and walking the bike the rest isn't a ride.
        if r.metres_on(Part::Walk) > 0.5 * r.metres {
            continue;
        }
        found.push(r.clone());
        if r.range_m() > limit {
            out.push(too_far(inp, &r));
            continue;
        }
        let start = if inp.arrive_by { inp.time - r.seconds.round() as Seconds } else { inp.time };
        out.push(bike_only(inp, &r, start, pa, pb));
    }
    if !inp.arrive_by {
        out.extend(transit_only(inp));
        out.extend(park_and_ride(inp, &bm, pa));
        out.extend(on_board(inp, &bm, pa, pb));
    }
    // A route over the longest ride is no trip: said only when nothing else fits.
    let over: Vec<OptionView> = out.iter().filter(|v| !v.has_journey).cloned().collect();
    out.retain(|v| v.has_journey);
    if out.is_empty() {
        if let Some(v) = over.first() {
            return Err(format!("{}, and no trip with a train fits.", v.label));
        }
        return Err("No bike route was found between these places on the street map.".into());
    }
    // A trip with a train much slower than the best way is no help (a 54 minute trip with
    // two trains and a walk when riding takes 25): left out. Riding all the way always shows.
    if let Some(best) = out.iter().map(|v| v.arrive_at).min() {
        let slack = SLOWER_S.max((best - inp.time) / 4);
        out.retain(|v| v.legs.iter().all(|l| l.kind == "bike") || v.arrive_at <= best + slack);
    }
    // Soonest there first (the order "Soonest" shows them in).
    out.sort_by_key(|v| (v.arrive_at, v.depart_at));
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

/// How much later than the best way a trip with a train may get in and still be listed
/// (or a quarter of the best trip's time, if more).
const SLOWER_S: Seconds = 10 * 60;

/// Whole minutes, rounded, at least one: the same as each leg's own minutes.
fn mins(seconds: Seconds) -> Seconds {
    ((seconds + 30) / 60).max(1)
}

/// Whether two routes go the same way: nearly all of each one's riding on the other's
/// streets.
fn same_way(a: &BikeRoute, b: &BikeRoute) -> bool {
    let shared = |x: &BikeRoute, y: &BikeRoute| {
        let edges: std::collections::HashSet<u32> = y.path.iter().map(|r| r.edge).collect();
        let total: f64 = x.path.iter().map(|r| r.metres).sum();
        let on: f64 = x.path.iter().filter(|r| edges.contains(&r.edge)).map(|r| r.metres).sum();
        total <= 0.0 || on / total >= 0.95
    };
    (a.metres - b.metres).abs() < 15.0 || (shared(a, b) && shared(b, a))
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
    let (from, to) = (inp.from.name.clone(), inp.to.name.clone());
    let leg = bike_leg(inp, r, start, &from, &to, "");
    let end = leg.end;
    OptionView {
        label: label_of(inp, r),
        arrive: clock(end),
        minutes: mins(end - start).to_string(),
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
                MapStop { station: inp.from.id(), name: from, at: pa, role: MapStopRole::Start },
                MapStop { station: inp.to.id(), name: to, at: pb, role: MapStopRole::End },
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
    let from_name = inp.from.name.clone();
    let first = j.legs[0].from();
    let first_name = tt.station(first).name.clone();
    let (r0, start0, ending) = before;
    // A ride of a few metres (starting at the station) isn't a leg of its own.
    let mut legs = if r0.metres >= MIN_LEG_M { vec![bike_leg(inp, r0, start0, &from_name, &first_name, ending)] } else { Vec::new() };
    legs.extend(j.legs.iter().map(|l| leg_view(tt, l)));
    let mut end = j.arrival();
    let mut map = map_with_walks(j, tt, inp.shapes, Some(inp.streets), false);
    let mut bike_legs = r0.map_legs();
    for s in &mut map.stops {
        if s.role == MapStopRole::Start {
            s.role = MapStopRole::Change;
        }
    }
    map.stops.insert(0, MapStop { station: inp.from.id(), name: from_name.clone(), at: pa, role: MapStopRole::Start });
    let mut walk_mins = r0.walk_minutes();
    let thing = noun(inp).to_lowercase();
    let at_first = if after.is_some() {
        format!("You're at {first_name}. Take the {thing} on board.")
    } else {
        format!("You're at {first_name}. Park the {thing} there.")
    };
    let mut rides = if r0.metres >= MIN_LEG_M { vec![(r0.clone(), at_first)] } else { Vec::new() };
    if let (Some((r1, start1)), Some(pb)) = (after, pb) {
        let last = j.legs.last().unwrap().to();
        let to_name = inp.to.name.clone();
        if r1.metres >= MIN_LEG_M {
            legs.push(bike_leg(inp, r1, start1, &tt.station(last).name, &to_name, ""));
        }
        if let Some(first) = legs.first_mut().filter(|l| l.kind == "bike") {
            first.note.push_str(&format!(". Riding {:.1} km in all", (r0.ridden_m() + r1.ridden_m()) / 1000.0));
        }
        end = start1 + r1.seconds.round() as Seconds;
        for s in &mut map.stops {
            if s.role == MapStopRole::End {
                s.role = MapStopRole::Change;
            }
        }
        map.stops.push(MapStop { station: inp.to.id(), name: to_name, at: pb, role: MapStopRole::End });
        walk_mins += r1.walk_minutes();
        rides.push((r1.clone(), format!("You've arrived at {}.", inp.to.name)));
        map.legs.extend(r1.map_legs());
    }
    bike_legs.extend(std::mem::take(&mut map.legs));
    map.legs = bike_legs;
    let trip_ids: Vec<String> = j
        .legs
        .iter()
        .filter_map(|l| match *l {
            crate::timetable::Leg::Ride { trip, .. } => Some(tt.trips[trip as usize].gtfs_id.clone()),
            _ => None,
        })
        .collect();
    let train_part = Some(crate::session::train_part(tt, j, first_name.clone()));
    // When it sets off: the ride's start, or with no ride to the station (starting at it),
    // when the train leaves, as the time shown with the option and its countdown both say.
    let leaves = legs.first().map_or(start0, |l| l.start);
    // The city's rules for taking it on board go with the ride, not in the replacement bus
    // warning (which showed on every bike on board trip).
    if !note.is_empty() {
        if let Some(l) = legs.iter_mut().find(|l| l.kind == "bike") {
            if !l.note.is_empty() {
                l.note.push_str(". ");
            }
            l.note.push_str(note);
        }
    }
    OptionView {
        trip_ids,
        train_part,
        label,
        arrive: clock(end),
        minutes: mins(end - leaves).to_string(),
        changes: j.changes().to_string(),
        wait: (j.wait_seconds() / 60).to_string(),
        walk: (j.walk_seconds() / 60 + walk_mins).to_string(),
        has_journey: true,
        depart_at: leaves,
        arrive_at: end,
        platform: legs.iter().find(|l| l.kind != "walk" && l.kind != "bike").map(|l| l.platform.clone()).unwrap_or_default(),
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
    let near = stations_near(tt, pa, modes, inp.from.id(), 30);
    if near.is_empty() {
        return Vec::new();
    }
    let r = rider(inp, inp.settings.bike_profile);
    let rides = bm.routes_to_many(pa, &near.iter().map(|n| n.1).collect::<Vec<_>>(), r, STATION_RIDE_S);
    let limit = max_ride_m(inp);
    let mut tried: Vec<(u32, BikeRoute)> = near.iter().zip(rides).filter_map(|(n, r)| r.map(|r| (n.0, r))).filter(|(_, r)| r.range_m() <= limit).collect();
    tried.sort_by(|a, b| a.1.seconds.total_cmp(&b.1.seconds));
    tried.truncate(6);
    // Parked: on by train, tram or ferry (not a bus, and not a replacement bus).
    let rail = rail_timetable(tt);
    let tt = &rail;
    let router = Router::new(tt);
    let ends = train_ends(inp);
    if ends.is_empty() {
        return Vec::new();
    }
    let walk_s = |w: &Option<crate::streets::Walk>| w.as_ref().map_or(0, |w| w.minutes() * 60);
    let mut found: Vec<(Seconds, OptionView)> = Vec::new();
    for (s, route) in &tried {
        if ends.iter().any(|e| e.0 == *s) && inp.to.station.is_some() {
            continue;
        }
        let ready = inp.time + route.seconds.round() as Seconds + PARK_S;
        // Without the station parked at; the answers come back in this order.
        let onward: Vec<_> = ends.iter().filter(|e| e.0 != *s).collect();
        let targets: Vec<(u32, Seconds)> = onward.iter().map(|e| (e.0, Seconds::MAX)).collect();
        if targets.is_empty() {
            continue;
        }
        let journeys = router.earliest_arrivals_by(*s, &targets, ready, None, None, Ends::ANY);
        let best = journeys
            .into_iter()
            .zip(&onward)
            .filter_map(|(j, e)| j.map(|j| (j.arrival() + walk_s(&e.1), j, e)))
            // Not parking at one station to walk to another: ride to that one instead.
            .filter(|x| starts_on_board(&x.1))
            .min_by_key(|x| x.0);
        let Some((done, j, (_, walk))) = best else { continue };
        if backtracks(tt, &j, pa) || route.metres < MIN_PARK_RIDE_M || on_replacement_bus(tt, &j) {
            continue;
        }
        let label = format!("Ride to {} and park", tt.station(*s).name);
        let ending = format!(", park the {}", noun(inp).to_lowercase());
        let mut v = with_train(inp, tt, &j, label, (route, inp.time, &ending), None, pa, None, "");
        if let Some(w) = walk {
            walk_on(inp, &mut v, tt.station(j.legs.last().unwrap().to()).name.clone(), w, j.arrival());
        }
        found.push((done, v));
    }
    found.sort_by_key(|f| f.0);
    found.truncate(2);
    found.into_iter().map(|f| f.1).collect()
}

/// The walk from the last stop to a spot, at the end of a trip.
/// The day's timetable without buses: what's taken after parking the bike, and from a stop
/// when Ride is all that shows.
fn rail_timetable(tt: &Timetable) -> Timetable {
    use crate::gtfs::Mode;
    let connections: Vec<_> = tt
        .connections
        .iter()
        .filter(|c| matches!(tt.line_mode(c.line), Mode::Train | Mode::Tram | Mode::Ferry) && !is_replacement_bus(tt.line_name(c.line)))
        .copied()
        .collect();
    let footpaths: Vec<(u32, u32, Seconds)> =
        tt.footpaths_from.iter().enumerate().flat_map(|(a, fs)| fs.iter().map(move |f| (a as u32, f.to, f.seconds))).collect();
    let mut out = Timetable::new(tt.stations.clone(), tt.trips.clone(), tt.lines.clone(), connections, &footpaths, Some(tt.min_change.clone()));
    out.copy_extras_from(tt);
    out
}

/// Where trains can take you for `inp.to`: to a stop, that stop; to a spot, the stops near
/// it, each with the walk from it.
fn train_ends(inp: &Input) -> Vec<(u32, Option<crate::streets::Walk>)> {
    match inp.to.station {
        Some(t) => vec![(t, None)],
        None => ends_near(inp.tt, inp.to.at)
            .into_iter()
            .filter(|(_, p)| geo::metres(*p, inp.to.at) <= WALK_ON_M)
            .filter_map(|(t, p)| Some((t, Some(crate::streets::walk_between(inp.streets, p, inp.to.at, 2.0 * WALK_ON_M, inp.settings.step_free)?))))
            .collect(),
    }
}

/// The stops near a spot to finish from: the nearest few of any kind, and the nearest few
/// with trains, trams or ferries, so a street of bus stops doesn't hide the station.
fn ends_near(tt: &Timetable, at: LatLon) -> Vec<(u32, LatLon)> {
    use crate::gtfs::Mode::*;
    let mut out = stations_near(tt, at, &crate::gtfs::Mode::ALL, u32::MAX, 8);
    for s in stations_near(tt, at, &[Train, Tram, Ferry], u32::MAX, 4) {
        if !out.iter().any(|o| o.0 == s.0) {
            out.push(s);
        }
    }
    out
}

/// Whether journey `j` gets on straight away, with no walk to another stop first.
fn starts_on_board(j: &Journey) -> bool {
    j.legs.first().is_some_and(|l| l.is_ride())
}

/// Whether journey `j` takes a replacement bus (no place for a bike, and a slow way to go).
fn on_replacement_bus(tt: &Timetable, j: &Journey) -> bool {
    j.rides().any(|l| match *l {
        crate::timetable::Leg::Ride { trip, .. } => is_replacement_bus(tt.line_name(tt.trips[trip as usize].line)),
        _ => false,
    })
}

/// Whether journey `j` rides back past where the trip starts (`start`): ridden away from it
/// to get on, then carried back through a stop near it. Not when it got on near the start.
fn backtracks(tt: &Timetable, j: &Journey, start: LatLon) -> bool {
    const NEAR_M: f64 = 600.0;
    let Some(on) = j.legs.first().and_then(|l| position(tt, l.from())) else { return false };
    if geo::metres(on, start) <= NEAR_M {
        return false;
    }
    j.legs
        .iter()
        .filter(|l| matches!(l, crate::timetable::Leg::Ride { .. }))
        .flat_map(|l| crate::map::ride_connections(tt, l))
        .any(|c| position(tt, c.to).is_some_and(|p| geo::metres(p, start) <= NEAR_M))
}

/// From a stop: public transport from it, as a trip like any other (the ride isn't needed).
fn transit_only(inp: &Input) -> Option<OptionView> {
    let s = inp.from.station?;
    // Bikes only: trains, trams and ferries, no buses.
    let rail;
    let tt = if inp.settings.sections == crate::settings::Sections::Bikes {
        rail = rail_timetable(inp.tt);
        &rail
    } else {
        inp.tt
    };
    let ends: Vec<_> = train_ends(inp).into_iter().filter(|e| e.0 != s).collect();
    if ends.is_empty() {
        return None;
    }
    let targets: Vec<(u32, Seconds)> = ends.iter().map(|e| (e.0, Seconds::MAX)).collect();
    let journeys = Router::new(tt).earliest_arrivals_by(s, &targets, inp.time, None, None, Ends::ANY);
    let walk_s = |w: &Option<crate::streets::Walk>| w.as_ref().map_or(0, |w| w.minutes() * 60);
    // A walk alone (Town Hall to Flinders Street through the tunnel) is no train from here.
    let (_, j, (_, walk)) = journeys
        .into_iter()
        .zip(&ends)
        .filter_map(|(j, e)| j.filter(|j| j.rides().next().is_some()).map(|j| (j.arrival() + walk_s(&e.1), j, e)))
        .min_by_key(|x| x.0)?;
    let mode = j.rides().next().map(|l| match *l {
        crate::timetable::Leg::Ride { trip, .. } => tt.line_mode(tt.trips[trip as usize].line),
        _ => crate::gtfs::Mode::Train,
    });
    let what = match mode {
        Some(crate::gtfs::Mode::Tram) => "Tram",
        Some(crate::gtfs::Mode::Bus) => "Bus",
        Some(crate::gtfs::Mode::Ferry) => "Ferry",
        _ => "Train",
    };
    let legs: Vec<LegView> = j.legs.iter().map(|l| leg_view(tt, l)).collect();
    let mut map = map_with_walks(&j, tt, inp.shapes, Some(inp.streets), inp.settings.step_free);
    let trip_ids = j
        .rides()
        .filter_map(|l| match *l {
            crate::timetable::Leg::Ride { trip, .. } => Some(tt.trips[trip as usize].gtfs_id.clone()),
            _ => None,
        })
        .collect();
    if map.stops.is_empty() {
        map.stops.push(MapStop { station: s, name: inp.from.name.clone(), at: inp.from.at, role: MapStopRole::Start });
    }
    let mut v = OptionView {
        label: format!("{what} from {}", inp.from.name),
        arrive: clock(j.arrival()),
        minutes: ((j.arrival() - j.departure()) / 60).max(1).to_string(),
        changes: j.changes().to_string(),
        wait: (j.wait_seconds() / 60).to_string(),
        walk: (j.walk_seconds() / 60).to_string(),
        has_journey: true,
        depart_at: j.departure(),
        arrive_at: j.arrival(),
        platform: legs.iter().find(|l| l.kind != "walk").map(|l| l.platform.clone()).unwrap_or_default(),
        legs,
        map: Some(map),
        trip_ids,
        train_part: Some(crate::session::train_part(tt, &j, inp.from.name.clone())),
        ..Default::default()
    };
    if let Some(w) = walk {
        let off = tt.station(j.legs.last().unwrap().to()).name.clone();
        walk_on(inp, &mut v, off, w, j.arrival());
    }
    Some(v)
}

fn walk_on(inp: &Input, v: &mut OptionView, from: String, w: &crate::streets::Walk, start: Seconds) {
    let end = start + w.minutes() * 60;
    let to = inp.to.name.clone();
    v.legs.push(LegView {
        kind: "walk",
        title: format!("{}  Walk to {to}", clock(start)),
        detail: format!("{from} → {to}, {} min", w.minutes()),
        what: format!("Walk {} min to {to}", w.minutes()),
        from,
        to: to.clone(),
        start,
        end,
        ..Default::default()
    });
    if let Some(map) = v.map.as_mut() {
        for st in &mut map.stops {
            if st.role == MapStopRole::End {
                st.role = MapStopRole::Change;
            }
        }
        map.legs.push(MapLeg { kind: MapLegKind::Walk, line: None, color: WALK_COLOR, points: w.points.clone() });
        map.stops.push(MapStop { station: u32::MAX, name: to, at: inp.to.at, role: MapStopRole::End });
    }
    v.arrive_at = end;
    v.arrive = clock(end);
    v.minutes = mins(end - v.depart_at).to_string();
    v.walk = (v.walk.parse::<i32>().unwrap_or(0) + w.minutes()).to_string();
}

/// The day's timetable with only what a bike may board (see [bikes::on_board_at]).
/// Rail replacement buses only where buses are allowed (an e-scooter on buses, by choice).
fn bike_timetable(tt: &Timetable, city: City, vehicle: Vehicle, trams_buses: bool, date: Date) -> Timetable {
    let buses = bikes::on_board_modes(city, vehicle, trams_buses).contains(&crate::gtfs::Mode::Bus);
    let connections: Vec<_> = tt
        .connections
        .iter()
        .filter(|c| (buses || !is_replacement_bus(tt.line_name(c.line))) && bikes::on_board_at(city, vehicle, trams_buses, tt.line_mode(c.line), date, c.departure))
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
    let modes = bikes::on_board_modes(inp.city, inp.settings.vehicle, inp.settings.scooter_trams_buses);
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
    let btt = bike_timetable(tt, inp.city, inp.settings.vehicle, inp.settings.scooter_trams_buses, inp.date);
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
            // Riding to one station to walk the bike to another (riding past Flinders Street
            // to Town Hall and walking back), or walking it off at the end: ride there instead.
            if backtracks(&btt, &j, pa) || !starts_on_board(&j) || !j.legs.last().is_some_and(|l| l.is_ride()) {
                continue;
            }
            if route_in.range_m() + route_out.range_m() > limit {
                continue;
            }
            let off = j.arrival() + BOARD_S;
            let total = off + route_out.seconds.round() as Seconds;
            let label = format!("{} on board from {}", noun(inp), btt.station(*s).name);
            let v = with_train(inp, &btt, &j, label, (route_in, inp.time, ""), Some((route_out, off)), pa, Some(pb), bikes::on_board_note(inp.city, inp.settings.vehicle, inp.settings.scooter_trams_buses));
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
        let conns = vec![Connection { from: 1, to: 2, departure: 8 * 3600 + 600, arrival: 8 * 3600 + 900, trip: 0, line: 0, platforms: [0, 0], bans: 0 }];
        // A long walk from T to B, so parking at S and walking on is a trip too.
        let tt = Timetable::new(stations, trips, vec!["Line".into()], conns, &[(2, 3, 480)], None);
        (tt, s)
    }

    #[test]
    fn bike_routes_and_bike_and_train_trips() {
        let (tt, s) = world();
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 0).unwrap(), to: End::station(&tt, 3).unwrap(), time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        let labels: Vec<&str> = views.iter().map(|v| v.label.as_str()).collect();
        // One bike route (the only street), riding to S and parking, and the bike on board.
        assert!(labels.iter().any(|l| l.starts_with("Bike, ")), "{labels:?}");
        // Soonest there first.
        assert!(views.windows(2).all(|w| w[0].arrive_at <= w[1].arrive_at), "{labels:?}");
        assert!(labels.iter().any(|l| l.starts_with("Ride to S")), "{labels:?}");
        let board = views.iter().find(|v| v.label.starts_with("Bike on board from S")).expect("bike on board");
        assert_eq!(board.legs.first().unwrap().kind, "bike");
        assert_eq!(board.legs.last().unwrap().kind, "bike");
        // 1 km at 4.4 m/s, a minute to board, the train at 08:10 to 08:15, a minute off, 1 km.
        assert!(board.arrive_at < 8 * 3600 + 20 * 60, "{}", clock(board.arrive_at));
        let only = views.iter().find(|v| v.label.starts_with("Bike, ")).unwrap();
        assert!(board.arrive_at < only.arrive_at, "the train is quicker than riding 10 km");
        assert!(board.fastest);
        assert!(board.map.as_ref().unwrap().legs.len() >= 3);
        // The city's rules for bikes on board go with the ride, not as a replacement bus.
        assert_eq!(board.bus_note, "");
        assert!(board.legs[0].note.contains("Bikes go on trains"), "{}", board.legs[0].note);
        // Pinned, its train is found again by what Plan calls it, from S to T.
        let part = board.train_part.as_ref().unwrap();
        assert_eq!((part.on_id.as_str(), part.off_id.as_str(), part.label.as_str()), ("S", "T", crate::planner::DIRECT));
    }

    #[test]
    fn trips_with_a_train_much_slower_than_the_best_are_left_out() {
        let (tt0, s) = world();
        // The walk on from T takes 40 minutes: parking at S and walking on gets in long after
        // taking the bike on board, so it isn't listed; riding all the way still is.
        let tt = Timetable::new(tt0.stations.clone(), tt0.trips.clone(), vec!["Line".into()], tt0.connections.clone(), &[(2, 3, 2400)], None);
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 0).unwrap(), to: End::station(&tt, 3).unwrap(), time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        let labels: Vec<&str> = views.iter().map(|v| v.label.as_str()).collect();
        assert!(!labels.iter().any(|l| l.starts_with("Ride to S")), "{labels:?}");
        assert!(labels.iter().any(|l| l.starts_with("Bike on board")), "{labels:?}");
        assert!(labels.iter().any(|l| l.starts_with("Bike, ")), "{labels:?}");
    }

    #[test]
    fn a_walk_between_stations_is_no_train() {
        let (tt, s) = world();
        // From T to B there's only the walk: no "Train from T" that walks, and no riding to a
        // station to walk the bike from there.
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 2).unwrap(), to: End::station(&tt, 3).unwrap(), time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        for v in &views {
            assert!(v.legs.iter().any(|l| l.kind == "bike" || l.kind == "ride"), "{}: {:?}", v.label, v.legs.iter().map(|l| l.kind).collect::<Vec<_>>());
        }
    }

    #[test]
    fn from_a_stop_the_train_from_it_and_no_riding_back_past_it() {
        let (tt0, s) = world();
        // A second train starts at A, west of S (away from B), and runs back through S.
        let mut conns = tt0.connections.clone();
        conns.push(Connection { from: 0, to: 1, departure: 8 * 3600 + 300, arrival: 8 * 3600 + 480, trip: 1, line: 0, platforms: [0, 0], bans: 0 });
        conns.push(Connection { from: 1, to: 2, departure: 8 * 3600 + 480, arrival: 8 * 3600 + 780, trip: 1, line: 0, platforms: [0, 0], bans: 0 });
        let mut trips = tt0.trips.clone();
        trips.push(TripInfo { gtfs_id: "t2".into(), line: 0, headsign: "T".into(), parts: vec![] });
        let tt = Timetable::new(tt0.stations.clone(), trips, vec!["Line".into()], conns, &[(2, 3, 480)], None);
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 1).unwrap(), to: End::station(&tt, 3).unwrap(), time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        let labels: Vec<&str> = views.iter().map(|v| v.label.as_str()).collect();
        let train = views.iter().find(|v| v.label == "Train from S").unwrap_or_else(|| panic!("{labels:?}"));
        assert!(train.legs.iter().all(|l| l.kind != "bike"));
        assert_eq!(train.train_part.as_ref().map(|t| t.on.as_str()), Some("S"));
        // No ride of a few metres shown as a leg (getting on at S, where the trip starts).
        for v in &views {
            for l in v.legs.iter().filter(|l| l.kind == "bike") {
                assert!(!l.detail.contains(" 0 m") && !l.detail.contains("0.0 km"), "{}: {}", v.label, l.detail);
            }
        }
        // Riding back to A to get on a train through S isn't offered.
        assert!(!labels.iter().any(|l| l.contains("from A") || l.starts_with("Ride to A")), "{labels:?}");
    }

    #[test]
    fn to_a_spot_on_the_map() {
        let (tt, s) = world();
        // A spot 9.5 km along: a ride all the way, or ride to S, park, train to T, walk on.
        let at = LatLon::new(-37.8, 144.9 + 9.5 * 1000.0 / geo::m_per_deg_lon(-37.8));
        let to = End::spot("12 Smith Street", at);
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 0).unwrap(), to, time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Hobart, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        let only = views.iter().find(|v| v.label.starts_with("Bike, ")).unwrap();
        assert_eq!(only.legs[0].to, "12 Smith Street");
        assert_eq!(only.rides[0].1, "You've arrived at 12 Smith Street.");
        let park = views.iter().find(|v| v.label.starts_with("Ride to S")).expect("ride, park and walk");
        let last = park.legs.last().unwrap();
        assert_eq!((last.kind, last.to.as_str()), ("walk", "12 Smith Street"));
        assert!(park.arrive_at > last.start);
        let map = park.map.as_ref().unwrap();
        assert_eq!(map.stops.last().unwrap().name, "12 Smith Street");
        // A spot right by the start isn't a trip.
        let here = Input { to: End::spot("Here", inp.from.at), ..inp };
        assert!(plan(&here).is_err());
    }

    #[test]
    fn no_bikes_on_board_in_hobart_or_perth_peak() {
        let (tt, s) = world();
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 0).unwrap(), to: End::station(&tt, 3).unwrap(), time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Hobart, settings: Settings::default() };
        assert!(!plan(&inp).unwrap().iter().any(|v| v.label.starts_with("Bike on board")));
        // Monday 21 December 2026, 08:10 in Perth: the peak.
        let perth = Input { city: City::Perth, ..inp };
        assert!(!plan(&perth).unwrap().iter().any(|v| v.label.starts_with("Bike on board")));
        assert!(bikes::on_board_at(City::Perth, Vehicle::Bike, false, crate::gtfs::Mode::Train, Date::from_ymd(2026, 12, 19), 8 * 3600), "Saturday is fine");
    }

    #[test]
    fn a_scooter_with_20_km_of_range() {
        let (tt, s) = world();
        let mut settings = Settings { vehicle: Vehicle::EScooter, max_ride_km: 5, ..Settings::default() };
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 0).unwrap(), to: End::station(&tt, 3).unwrap(), time: 8 * 3600, arrive_by: false, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings };
        let views = plan(&inp).unwrap();
        // Riding all 10 km is over 5 km: not listed; riding 1 km each end and taking the
        // scooter on the train fits.
        assert!(views.iter().all(|v| v.has_journey && !v.label.starts_with("Scooter, ")), "{:?}", views.iter().map(|v| &v.label).collect::<Vec<_>>());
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
        let inp = Input { tt: &tt, shapes: None, streets: &s, from: End::station(&tt, 0).unwrap(), to: End::station(&tt, 3).unwrap(), time: 9 * 3600, arrive_by: true, date: Date::from_ymd(2026, 12, 21), city: City::Melbourne, settings: Settings::default() };
        let views = plan(&inp).unwrap();
        assert!(views.iter().all(|v| v.arrive_at <= 9 * 3600 + 1));
    }

    #[test]
    fn bus_stops_near_a_spot_do_not_hide_the_station() {
        let at = |m: f64| LatLon::new(-37.8, 144.9 + m / geo::m_per_deg_lon(-37.8));
        let st = |id: String, m: f64| Station { gtfs_id: id.clone(), name: id, area: String::new(), lat: at(m).lat, lon: at(m).lon };
        // Ten bus stops closer to the spot than the station.
        let mut stations: Vec<Station> = (0..10).map(|i| st(format!("bus{i}"), 10.0 * i as f64)).collect();
        stations.push(st("rail".into(), 500.0));
        stations.push(st("far".into(), 9000.0));
        let ride = |from, to, trip, line| Connection { from, to, departure: 0, arrival: 60, trip, line, platforms: [0, 0], bans: 0 };
        let mut conns: Vec<Connection> = (0..10).map(|i| ride(i, 11, 0, 0)).collect();
        conns.push(ride(11, 10, 1, 1));
        let trips = vec![TripInfo { gtfs_id: "b".into(), line: 0, headsign: "x".into(), parts: vec![] }, TripInfo { gtfs_id: "t".into(), line: 1, headsign: "x".into(), parts: vec![] }];
        let mut tt = Timetable::new(stations, trips, vec!["Bus".into(), "Train".into()], conns, &[], None);
        tt.line_modes = vec![crate::gtfs::Mode::Bus, crate::gtfs::Mode::Train];
        assert!(ends_near(&tt, at(0.0)).iter().any(|e| e.0 == 10));
    }
}
