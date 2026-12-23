//! Every train station and tram and bus stop, for the map: which are on screen, which is
//! under a finger, which are near a spot, and which match a search. Built from the feed's
//! own stops, so it shows every stop whatever the Settings say to plan with.

use crate::geo;
use crate::gtfs::{Feed, Mode};
use crate::map::{LatLon, View};
use crate::timetable::{area_name, display_name, normalise_name};
use std::collections::HashMap;

/// One stop on the map.
#[derive(Clone, Debug, PartialEq)]
pub struct StopPoint {
    /// The feed's id for the stop, which the timetable knows it by.
    pub id: String,
    /// The stop's own name. The Trip tab shows [crate::names::Labels]' name for it, which
    /// adds the suburb when stops far apart share a name.
    pub name: String,
    /// The suburb or area after the feed's name, if any.
    pub area: String,
    pub at: LatLon,
    pub mode: Mode,
}

/// Trams are drawn once a map pixel is under this many metres, buses under this many.
/// Train stations always are.
pub const TRAM_STOPS_BELOW_M_PER_PX: f64 = 16.0;
pub const BUS_STOPS_BELOW_M_PER_PX: f64 = 7.0;
/// At most this many stops are drawn at once, trains first.
pub const MAX_ON_SCREEN: usize = 500;

const CELL_M: f64 = 500.0;

/// How far the nearest tram stop can be and still be suggested near a spot.
const TRAM_REACH_M: f64 = 2000.0;
/// How far from you a stop's departures are listed under "Leaving near you": about a 20
/// minute walk.
pub const NEARBY_REACH_M: f64 = 1500.0;

pub struct StopIndex {
    stops: Vec<StopPoint>,
    kx: f64,
    grid: HashMap<(i64, i64), Vec<u32>>,
    ids: HashMap<String, u32>,
}

/// What a stop id starts with in the feed decides its kind (see [crate::gtfs::Mode::of_id]).
fn mode_of_id(id: &str) -> Mode {
    Mode::of_id(id)
}

impl StopIndex {
    /// The feed's stations and stand-alone stops (not their platforms or entrances), each at
    /// its own position or, when it has none, the middle of its platforms.
    pub fn from_feed(feed: &Feed) -> StopIndex {
        let mut spots: HashMap<u32, (f64, f64, u32)> = HashMap::new();
        for s in &feed.stops {
            if let Some(p) = s.parent {
                if s.lat.is_finite() && s.lon.is_finite() && s.location_type == 0 {
                    let e = spots.entry(p).or_insert((0.0, 0.0, 0));
                    e.0 += s.lat;
                    e.1 += s.lon;
                    e.2 += 1;
                }
            }
        }
        // What calls at each station decides its kind (the first of train, tram, ferry, bus);
        // a stop nothing calls at goes by its id's prefix.
        let rank = |m: Mode| match m {
            Mode::Train => 0,
            Mode::Tram => 1,
            Mode::Ferry => 2,
            Mode::Bus => 3,
        };
        let mut served: HashMap<u32, Mode> = HashMap::new();
        for (i, t) in feed.trips.iter().enumerate() {
            let m = feed.routes[t.route as usize].mode;
            for st in feed.stop_times.iter(i) {
                let e = served.entry(feed.station_of(st.stop)).or_insert(m);
                if rank(m) < rank(*e) {
                    *e = m;
                }
            }
        }
        // In one zip with every mode, ids have no prefix, so one nothing calls at could be
        // anything: it isn't shown, rather than shown as a train station.
        let mixed = served.iter().any(|(&s, &m)| m != Mode::Train && mode_of_id(&feed.stops[s as usize].id) == Mode::Train);
        let mut stops = Vec::new();
        for (i, s) in feed.stops.iter().enumerate() {
            if s.parent.is_some() || s.location_type > 1 {
                continue;
            }
            if mixed && !served.contains_key(&(i as u32)) && mode_of_id(&s.id) == Mode::Train {
                continue;
            }
            let (lat, lon) = if s.lat.is_finite() && s.lon.is_finite() {
                (s.lat, s.lon)
            } else {
                match spots.get(&(i as u32)) {
                    Some(&(a, b, n)) if n > 0 => (a / n as f64, b / n as f64),
                    _ => continue,
                }
            };
            let (id, name, area) = (s.id.clone(), display_name(&s.name), area_name(&s.name));
            let mode = served.get(&(i as u32)).copied().unwrap_or_else(|| mode_of_id(&s.id));
            stops.push(StopPoint { id, name, area, at: LatLon::new(lat, lon), mode });
        }
        StopIndex::new(stops)
    }

    pub fn new(stops: Vec<StopPoint>) -> StopIndex {
        let kx = geo::m_per_deg_lon(geo::MELBOURNE_LAT);
        let mut index = StopIndex { stops, kx, grid: HashMap::new(), ids: HashMap::new() };
        for (i, s) in index.stops.iter().enumerate() {
            let c = index.cell(s.at);
            index.grid.entry(c).or_default().push(i as u32);
            index.ids.entry(s.id.clone()).or_insert(i as u32);
        }
        index
    }

    pub fn len(&self) -> usize {
        self.stops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stops.is_empty()
    }

    pub fn get(&self, i: u32) -> &StopPoint {
        &self.stops[i as usize]
    }

    /// The stop with the feed's id `id`.
    pub fn find_id(&self, id: &str) -> Option<u32> {
        self.ids.get(id).copied()
    }

    fn cell(&self, p: LatLon) -> (i64, i64) {
        let (x, y) = geo::xy(p);
        ((x / CELL_M).floor() as i64, (y / CELL_M).floor() as i64)
    }

    /// Metres between two points; see [geo::metres].
    pub fn metres(&self, a: LatLon, b: LatLon) -> f64 {
        geo::metres(a, b)
    }

    /// Stops in the cells that overlap the box (south, west, north, east).
    fn in_box(&self, s: f64, w: f64, n: f64, e: f64) -> impl Iterator<Item = u32> + '_ {
        let (c0, c1) = (self.cell(LatLon::new(s, w)), self.cell(LatLon::new(n, e)));
        (c0.0..=c1.0).flat_map(move |x| (c0.1..=c1.1).map(move |y| (x, y))).filter_map(|c| self.grid.get(&c)).flatten().copied()
    }

    /// Whether this kind of stop is drawn at the view's zoom.
    pub fn shown_at(mode: Mode, view: &View) -> bool {
        let mpp = view.metres_per_pixel();
        match mode {
            Mode::Train => true,
            Mode::Tram => mpp < TRAM_STOPS_BELOW_M_PER_PX,
            Mode::Bus => mpp < BUS_STOPS_BELOW_M_PER_PX,
            Mode::Ferry => mpp < TRAM_STOPS_BELOW_M_PER_PX,
        }
    }

    /// The stops to draw: on screen (or within `margin` pixels of it), of a kind shown at
    /// this zoom, trains then trams then buses, at most [MAX_ON_SCREEN]. Each with its
    /// screen position.
    pub fn on_screen(&self, view: &View, margin: f64) -> Vec<(u32, f64, f64)> {
        let a = view.unproject(-margin, view.height + margin);
        let b = view.unproject(view.width + margin, -margin);
        let mut out: Vec<(u32, f64, f64)> = self
            .in_box(a.lat, a.lon, b.lat, b.lon)
            .filter(|&i| StopIndex::shown_at(self.get(i).mode, view))
            .filter_map(|i| {
                let (x, y) = view.project(self.get(i).at);
                let inside = x >= -margin && y >= -margin && x <= view.width + margin && y <= view.height + margin;
                inside.then_some((i, x, y))
            })
            .collect();
        out.sort_by_key(|&(i, _, _)| (mode_rank(self.get(i).mode), i));
        out.truncate(MAX_ON_SCREEN);
        out
    }

    /// The drawn stop nearest the screen point (x, y), if one is within `reach` pixels.
    pub fn at_point(&self, view: &View, x: f64, y: f64, reach: f64) -> Option<u32> {
        self.on_screen(view, reach)
            .into_iter()
            .map(|(i, sx, sy)| (i, (sx - x).hypot(sy - y)))
            .filter(|&(_, d)| d <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// The drawn stop nearest the screen point (x, y) among `among`, whatever the zoom, if
    /// one is within `reach` pixels: for the stops on a tapped stop's lines.
    pub fn at_point_among(&self, view: &View, x: f64, y: f64, reach: f64, among: &[u32]) -> Option<u32> {
        among
            .iter()
            .filter(|&&i| (i as usize) < self.stops.len())
            .map(|&i| {
                let (sx, sy) = view.project(self.get(i).at);
                (i, (sx - x).hypot(sy - y))
            })
            .filter(|&(_, d)| d <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Stops within `radius` metres of `at`, nearest first, at most `max`.
    pub fn near(&self, at: LatLon, radius: f64, max: usize) -> Vec<(u32, f64)> {
        let dlat = radius / geo::M_PER_DEG_LAT;
        let dlon = radius / self.kx;
        let mut out: Vec<(u32, f64)> = self
            .in_box(at.lat - dlat, at.lon - dlon, at.lat + dlat, at.lon + dlon)
            .map(|i| (i, self.metres(at, self.get(i).at)))
            .filter(|&(_, d)| d <= radius)
            .collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out.truncate(max);
        out
    }

    /// The stops to suggest near an address or near you, nearest first: only kinds planning
    /// uses (`modes`), within 1.5 km, or 5 km when none is that close, and one stop per name
    /// (a road's two sides are one choice), at most `max`. The nearest train station is always
    /// among them, however far, and so is the nearest tram stop unless it's over 2 km away.
    pub fn suggest_near(&self, at: LatLon, modes: &[Mode], max: usize) -> Vec<(u32, f64)> {
        let mut found: Vec<(u32, f64)> = Vec::new();
        for radius in [1500.0, 5000.0] {
            let mut seen = std::collections::HashSet::new();
            found = self
                .near(at, radius, usize::MAX)
                .into_iter()
                .filter(|&(i, _)| modes.contains(&self.get(i).mode) && seen.insert(self.get(i).name.clone()))
                .take(max)
                .collect();
            if !found.is_empty() {
                break;
            }
        }
        let must: Vec<(u32, f64)> = [(Mode::Train, f64::INFINITY), (Mode::Tram, TRAM_REACH_M)]
            .into_iter()
            .filter(|(m, _)| modes.contains(m))
            .filter_map(|(m, within)| self.nearest_of(at, m).filter(|n| n.1 <= within))
            .collect();
        // Room for them: the farthest others go.
        found.retain(|f| !must.iter().any(|n| self.get(n.0).name == self.get(f.0).name));
        found.truncate(max.saturating_sub(must.len()));
        found.extend(must);
        found.sort_by(|a, b| a.1.total_cmp(&b.1));
        found
    }

    /// The stops to list departures from near you ("Leaving near you"): as [StopIndex::suggest_near]
    /// but only those within [NEARBY_REACH_M], so a far station never shows (nor a whole
    /// city when the phone's position is wrong). Empty when no stop is that close.
    pub fn nearby(&self, at: LatLon, modes: &[Mode], max: usize) -> Vec<(u32, f64)> {
        let mut found = self.suggest_near(at, modes, max);
        found.retain(|f| f.1 <= NEARBY_REACH_M);
        found
    }

    /// The nearest stop of one kind, and how far it is, however far.
    fn nearest_of(&self, at: LatLon, mode: Mode) -> Option<(u32, f64)> {
        self.stops
            .iter()
            .enumerate()
            .filter(|(_, s)| s.mode == mode)
            .map(|(i, s)| (i as u32, geo::metres(at, s.at)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Stops whose name matches `query`: names starting with it first, then names with a
    /// word starting with it, then names containing it; train stations first among equals.
    /// A name shared by several stops in one suburb (two sides of a road) is listed once, the
    /// first found; stops with the same name in different suburbs are each listed.
    pub fn search(&self, query: &str, max: usize) -> Vec<u32> {
        let q = normalise_name(query);
        if q.is_empty() {
            return Vec::new();
        }
        // Punctuation and short words don't matter: "Perth Stat" finds "Perth Stn".
        let words = crate::names::SearchQuery::new(query);
        let mut found: Vec<(u8, u8, &str, &str, u32)> = Vec::new();
        for (i, s) in self.stops.iter().enumerate() {
            let n = normalise_name(&s.name);
            let rank = if n.starts_with(&q) {
                0
            } else if n.split(' ').any(|w| w.starts_with(&q)) || n.contains(&format!(" {q}")) {
                1
            } else if n.contains(&q) {
                2
            } else if let Some(r) = words.rank(&crate::names::search_key(&s.name)) {
                r
            } else {
                continue;
            };
            found.push((rank, mode_rank(s.mode), s.name.as_str(), s.area.as_str(), i as u32));
        }
        found.sort();
        let mut seen = std::collections::HashSet::new();
        found.into_iter().filter(|f| seen.insert((f.2, f.3))).take(max).map(|f| f.4).collect()
    }
}

fn mode_rank(m: Mode) -> u8 {
    match m {
        Mode::Train => 0,
        Mode::Tram => 1,
        Mode::Bus => 2,
        Mode::Ferry => 3,
    }
}

/// "Train station", "Tram stop" or "Bus stop".
/// "350 m" or "1.2 km".
pub fn distance_label(metres: f64) -> String {
    if metres < 1000.0 {
        format!("{:.0} m", (metres / 10.0).round() * 10.0)
    } else {
        format!("{:.1} km", metres / 1000.0)
    }
}

pub fn kind_label(m: Mode) -> &'static str {
    match m {
        Mode::Train => "Train station",
        Mode::Tram => "Tram stop",
        Mode::Bus => "Bus stop",
        Mode::Ferry => "Ferry wharf",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(name: &str, lat: f64, lon: f64, mode: Mode) -> StopPoint {
        StopPoint { id: name.into(), name: name.into(), area: String::new(), at: LatLon::new(lat, lon), mode }
    }

    fn index() -> StopIndex {
        StopIndex::new(vec![
            stop("Flinders Street", -37.8183, 144.9671, Mode::Train),
            stop("13-Federation Square/Swanston St", -37.8173, 144.9675, Mode::Tram),
            stop("Flinders St/Elizabeth St", -37.8179, 144.9644, Mode::Bus),
            stop("Westall", -37.9383, 145.1386, Mode::Train),
            stop("Westall Station/Westall Rd", -37.9386, 145.1390, Mode::Bus),
            stop("Westall Station/Westall Rd", -37.9380, 145.1391, Mode::Bus),
        ])
    }

    #[test]
    fn an_unused_stop_in_a_one_zip_city_is_no_train_station() {
        use crate::gtfs::{Route, Stop, StopTime, Trip};
        let stop = |id: &str| Stop { id: id.into(), name: id.into(), parent: None, location_type: 0, lat: -27.47, lon: 153.02, platform: String::new() };
        let st = |stop: u32| StopTime { stop, arrival: 0, departure: 0 };
        let feed = Feed {
            stops: vec![stop("600"), stop("601"), stop("602")],
            routes: vec![Route { id: "B".into(), short_name: "B".into(), long_name: "B".into(), color: None, mode: Mode::Bus }],
            trips: vec![Trip { id: "t".into(), route: 0, service: 0, headsign: "x".into() }],
            stop_times: vec![vec![st(0), st(1)]].into(),
            ..Default::default()
        };
        let ix = StopIndex::from_feed(&feed);
        assert_eq!(ix.len(), 2);
    }

    #[test]
    fn suggests_planned_kinds_near_a_spot_once_per_name() {
        let ix = index();
        let names = |v: Vec<(u32, f64)>| v.iter().map(|n| ix.get(n.0).name.clone()).collect::<Vec<_>>();
        // Trains only: the station, not the tram or bus stops beside it.
        assert_eq!(names(ix.suggest_near(LatLon::new(-37.8180, 144.9670), &[Mode::Train], 6)), vec!["Flinders Street"]);
        // Buses too: the road's two sides are one choice.
        let w = names(ix.suggest_near(LatLon::new(-37.9384, 145.1388), &[Mode::Train, Mode::Bus], 6));
        assert_eq!(w, vec!["Westall", "Westall Station/Westall Rd"]);
        // Nothing within 1.5 km: looks out to 5 km.
        assert_eq!(names(ix.suggest_near(LatLon::new(-37.9100, 145.1386), &[Mode::Train], 6)), vec!["Westall"]);
        // The nearest station always, however far; a tram stop only within 2 km.
        assert_eq!(names(ix.suggest_near(LatLon::new(-38.3, 145.3), &[Mode::Train, Mode::Tram], 6)), vec!["Westall"]);
        let bus_side = LatLon::new(-37.9386, 145.1500);
        assert_eq!(names(ix.suggest_near(bus_side, &[Mode::Bus], 6)), vec!["Westall Station/Westall Rd"]);
        assert_eq!(names(ix.suggest_near(bus_side, &[Mode::Train, Mode::Bus], 1)), vec!["Westall"]);
        let city = LatLon::new(-37.8100, 144.9640);
        assert_eq!(names(ix.suggest_near(city, &[Mode::Train, Mode::Tram], 6)), vec!["13-Federation Square/Swanston St", "Flinders Street"]);
        assert_eq!(distance_label(347.0), "350 m");
        assert_eq!(distance_label(1234.0), "1.2 km");
    }

    #[test]
    fn stops_are_found_near_a_point_nearest_first() {
        let ix = index();
        let near = ix.near(LatLon::new(-37.8180, 144.9670), 400.0, 10);
        let names: Vec<&str> = near.iter().map(|n| ix.get(n.0).name.as_str()).collect();
        assert_eq!(names, vec!["Flinders Street", "13-Federation Square/Swanston St", "Flinders St/Elizabeth St"]);
        assert!(ix.near(LatLon::new(-37.8180, 144.9670), 100.0, 10).len() < 3);
    }

    #[test]
    fn buses_and_trams_only_show_when_zoomed_in() {
        let ix = index();
        let mut view = View::new(400.0, 600.0);
        view.centre_on(LatLon::new(-37.8180, 144.9665), 60.0);
        let far: Vec<Mode> = ix.on_screen(&view, 0.0).iter().map(|s| ix.get(s.0).mode).collect();
        assert_eq!(far, vec![Mode::Train]);
        view.centre_on(LatLon::new(-37.8180, 144.9665), 3.0);
        let close: Vec<Mode> = ix.on_screen(&view, 0.0).iter().map(|s| ix.get(s.0).mode).collect();
        assert_eq!(close, vec![Mode::Train, Mode::Tram, Mode::Bus]);
    }

    #[test]
    fn a_tap_picks_the_nearest_drawn_stop() {
        let ix = index();
        let mut view = View::new(400.0, 600.0);
        view.centre_on(LatLon::new(-37.8180, 144.9665), 3.0);
        let (x, y) = view.project(LatLon::new(-37.8173, 144.9675));
        let hit = ix.at_point(&view, x + 5.0, y - 4.0, 24.0).unwrap();
        assert_eq!(ix.get(hit).name, "13-Federation Square/Swanston St");
        assert_eq!(ix.at_point(&view, 5.0, 5.0, 24.0), None);
    }

    #[test]
    fn nearby_lists_only_stops_close_by() {
        let ix = index();
        let modes = [Mode::Train, Mode::Tram, Mode::Bus];
        let near = ix.nearby(LatLon::new(-37.8180, 144.9665), &modes, 6);
        assert!(!near.is_empty() && near.iter().all(|n| n.1 <= NEARBY_REACH_M), "{near:?}");
        assert!(near.iter().all(|n| ix.get(n.0).name != "Westall"));
        // Far from every stop (an emulator's default position, say): nothing, although
        // suggest_near still offers the nearest station.
        let far = LatLon::new(37.422, -122.084);
        assert!(ix.nearby(far, &modes, 6).is_empty());
        assert!(!ix.suggest_near(far, &modes, 6).is_empty());
    }

    #[test]
    fn search_puts_name_starts_and_trains_first_and_lists_a_name_once() {
        let ix = index();
        let names: Vec<&str> = ix.search("westall", 10).iter().map(|&i| ix.get(i).name.as_str()).collect();
        assert_eq!(names, vec!["Westall", "Westall Station/Westall Rd"]);
        let names: Vec<&str> = ix.search("swanston", 10).iter().map(|&i| ix.get(i).name.as_str()).collect();
        assert_eq!(names, vec!["13-Federation Square/Swanston St"]);
        let names: Vec<&str> = ix.search("Swanston Street", 10).iter().map(|&i| ix.get(i).name.as_str()).collect();
        assert_eq!(names, vec!["13-Federation Square/Swanston St"]);
        assert!(ix.search("  ", 10).is_empty());
    }
}
