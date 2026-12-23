//! The journey map: which track to draw for each part of a journey, in which colour, and
//! where the stations go, and [View], which turns positions into screen points for the
//! Slint app (which has no map widget, so it draws the track itself as paths over the whole
//! network in grey). Trams and buses are drawn stop to stop.

use crate::geo::M_PER_DEG_LAT;
use crate::gtfs::Mode;
use crate::timetable::{is_replacement_bus, Connection, Leg, Timetable};
use std::collections::HashMap;
use std::sync::Mutex;

/// A point on the map, in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}

impl LatLon {
    pub fn new(lat: f64, lon: f64) -> LatLon {
        LatLon { lat, lon }
    }
}

/// How far a station may be from its track. Big stations sit a little away from the rails.
pub const NEAR_METRES: f64 = 250.0;
const MAX_DETOUR: f64 = 2.5;
const MAX_EXTRA_METRES: f64 = 1500.0;
/// Tracks are simplified to this when read; a 4,000 point shape becomes about 100.
pub const SIMPLIFY_METRES: f64 = 10.0;

pub const WALK_COLOR: u32 = 0xFF5F_6368;
/// Replacement buses are always this orange, whatever line they replace, so they stand out.
pub const BUS_COLOR: u32 = 0xFFEF_6C00;
pub const DEFAULT_LINE_COLOR: u32 = 0xFF00_72CE;

fn kx_at(lat: f64) -> f64 {
    crate::geo::m_per_deg_lon(lat)
}

/// Douglas-Peucker: drops points that are within `tolerance_metres` of the line through
/// their neighbours. Points are (lat, lon).
pub fn simplify(points: &[(f64, f64)], tolerance_metres: f64) -> Vec<(f64, f64)> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let kx = kx_at(points[0].0);
    let x: Vec<f64> = points.iter().map(|p| p.1 * kx).collect();
    let y: Vec<f64> = points.iter().map(|p| p.0 * M_PER_DEG_LAT).collect();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    let tol2 = tolerance_metres * tolerance_metres;
    while let Some((a, b)) = stack.pop() {
        let dx = x[b] - x[a];
        let dy = y[b] - y[a];
        let len2 = dx * dx + dy * dy;
        let mut far = 0usize;
        let mut far_dist2 = tol2;
        for i in a + 1..b {
            let t = if len2 == 0.0 { 0.0 } else { (((x[i] - x[a]) * dx + (y[i] - y[a]) * dy) / len2).clamp(0.0, 1.0) };
            let ex = x[i] - x[a] - t * dx;
            let ey = y[i] - y[a] - t * dy;
            let d2 = ex * ex + ey * ey;
            if d2 > far_dist2 {
                far_dist2 = d2;
                far = i;
            }
        }
        if far > 0 {
            keep[far] = true;
            stack.push((a, far));
            stack.push((far, b));
        }
    }
    points.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// A key that is the same for two shapes that follow the same track (to about 50 m).
pub fn track_signature(points: &[(f64, f64)]) -> String {
    points
        .iter()
        .map(|p| format!("{},{}", (p.0 * 2000.0) as i64, (p.1 * 2000.0) as i64))
        .collect::<Vec<_>>()
        .join(";")
}

struct Near {
    along: f64,
    dist: f64,
}

/// The railway track, from the feed's shapes. Finds the piece of track between two
/// stations, so a journey can be drawn along the real line (round the City Loop, through
/// the Metro Tunnel) instead of straight from station to station.
pub struct TrackShapes {
    shapes: Vec<Vec<LatLon>>,
    kx: f64,
    xs: Vec<Vec<f64>>,
    ys: Vec<Vec<f64>>,
    /// Distance along each shape at each point, in metres.
    along: Vec<Vec<f64>>,
    boxes: Vec<[f64; 4]>,
    cache: Mutex<HashMap<HopKey, Option<Vec<LatLon>>>>,
}

/// The two ends of a hop, as the bits of their coordinates.
type HopKey = (u64, u64, u64, u64);

impl TrackShapes {
    /// `shapes` are (lat, lon) lists, as in [crate::Feed::shapes].
    pub fn new(shapes: &[Vec<(f64, f64)>]) -> TrackShapes {
        let shapes: Vec<Vec<LatLon>> =
            shapes.iter().filter(|s| s.len() >= 2).map(|s| s.iter().map(|p| LatLon::new(p.0, p.1)).collect()).collect();
        let count: usize = shapes.iter().map(Vec::len).sum();
        let lat0 = if count == 0 { -37.8 } else { shapes.iter().flatten().map(|p| p.lat).sum::<f64>() / count as f64 };
        let kx = kx_at(lat0);
        let xs: Vec<Vec<f64>> = shapes.iter().map(|s| s.iter().map(|p| p.lon * kx).collect()).collect();
        let ys: Vec<Vec<f64>> = shapes.iter().map(|s| s.iter().map(|p| p.lat * M_PER_DEG_LAT).collect()).collect();
        let along = xs
            .iter()
            .zip(&ys)
            .map(|(x, y)| {
                let mut d = vec![0.0; x.len()];
                for k in 1..x.len() {
                    d[k] = d[k - 1] + (x[k] - x[k - 1]).hypot(y[k] - y[k - 1]);
                }
                d
            })
            .collect();
        let boxes = xs
            .iter()
            .zip(&ys)
            .map(|(x, y)| {
                [
                    x.iter().cloned().fold(f64::MAX, f64::min),
                    y.iter().cloned().fold(f64::MAX, f64::min),
                    x.iter().cloned().fold(f64::MIN, f64::max),
                    y.iter().cloned().fold(f64::MIN, f64::max),
                ]
            })
            .collect();
        TrackShapes { shapes, kx, xs, ys, along, boxes, cache: Mutex::new(HashMap::new()) }
    }

    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// Every track, for drawing the network behind a journey.
    pub fn all(&self) -> &[Vec<LatLon>] {
        &self.shapes
    }

    /// The track from `a` to `b`, or None if no shape passes near both in that order with a
    /// sensible length (then draw a straight line). Of all shapes that do, the shortest piece
    /// wins, so a hop between neighbouring stations never goes the long way round a loop.
    pub fn between(&self, a: LatLon, b: LatLon) -> Option<Vec<LatLon>> {
        let key = (a.lat.to_bits(), a.lon.to_bits(), b.lat.to_bits(), b.lon.to_bits());
        if let Some(hit) = self.cache.lock().unwrap().get(&key) {
            return hit.clone();
        }
        let found = self.find(a, b);
        self.cache.lock().unwrap().insert(key, found.clone());
        found
    }

    fn find(&self, a: LatLon, b: LatLon) -> Option<Vec<LatLon>> {
        let (ax, ay) = (a.lon * self.kx, a.lat * M_PER_DEG_LAT);
        let (bx, by) = (b.lon * self.kx, b.lat * M_PER_DEG_LAT);
        let straight = (bx - ax).hypot(by - ay);
        let mut best: Option<(usize, f64, f64)> = None;
        let mut best_cost = f64::MAX;
        for s in 0..self.shapes.len() {
            let bx_ = &self.boxes[s];
            if !in_box(bx_, ax, ay) || !in_box(bx_, bx, by) {
                continue;
            }
            let near_a = self.near_points(s, ax, ay);
            if near_a.is_empty() {
                continue;
            }
            let near_b = self.near_points(s, bx, by);
            for pa in &near_a {
                for pb in &near_b {
                    if pb.along <= pa.along {
                        continue;
                    }
                    let cost = (pb.along - pa.along) + pa.dist + pb.dist;
                    if cost < best_cost {
                        best_cost = cost;
                        best = Some((s, pa.along, pb.along));
                    }
                }
            }
        }
        let (s, from, to) = best?;
        if to - from > (MAX_DETOUR * straight).max(straight + MAX_EXTRA_METRES) {
            return None;
        }
        Some(self.slice(s, from, to))
    }

    /// Where the shape passes within [NEAR_METRES] of a point: the closest spot of each pass.
    fn near_points(&self, s: usize, px: f64, py: f64) -> Vec<Near> {
        let (x, y, d) = (&self.xs[s], &self.ys[s], &self.along[s]);
        let mut out = Vec::with_capacity(2);
        let mut cur: Option<Near> = None;
        for k in 0..x.len() - 1 {
            let dx = x[k + 1] - x[k];
            let dy = y[k + 1] - y[k];
            let len2 = dx * dx + dy * dy;
            let t = if len2 == 0.0 { 0.0 } else { (((px - x[k]) * dx + (py - y[k]) * dy) / len2).clamp(0.0, 1.0) };
            let dist = (px - (x[k] + t * dx)).hypot(py - (y[k] + t * dy));
            if dist < NEAR_METRES {
                let here = Near { along: d[k] + t * (d[k + 1] - d[k]), dist };
                if cur.as_ref().is_none_or(|c| dist < c.dist) {
                    cur = Some(here);
                }
            } else if let Some(c) = cur.take() {
                out.push(c);
            }
        }
        if let Some(c) = cur {
            out.push(c);
        }
        out
    }

    fn slice(&self, s: usize, from: f64, to: f64) -> Vec<LatLon> {
        let (x, y, d) = (&self.xs[s], &self.ys[s], &self.along[s]);
        let mut out = vec![self.point_at(s, from)];
        for k in 0..x.len() {
            if d[k] > from && d[k] < to {
                out.push(LatLon::new(y[k] / M_PER_DEG_LAT, x[k] / self.kx));
            }
        }
        out.push(self.point_at(s, to));
        out
    }

    fn point_at(&self, s: usize, at: f64) -> LatLon {
        let (x, y, d) = (&self.xs[s], &self.ys[s], &self.along[s]);
        let mut k = match d.binary_search_by(|v| v.partial_cmp(&at).unwrap()) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
        .min(x.len() - 2);
        while k < x.len() - 2 && d[k + 1] < at {
            k += 1;
        }
        let seg = d[k + 1] - d[k];
        let t = if seg == 0.0 { 0.0 } else { ((at - d[k]) / seg).clamp(0.0, 1.0) };
        LatLon::new((y[k] + t * (y[k + 1] - y[k])) / M_PER_DEG_LAT, (x[k] + t * (x[k + 1] - x[k])) / self.kx)
    }
}

fn in_box(b: &[f64; 4], x: f64, y: f64) -> bool {
    x >= b[0] - NEAR_METRES && x <= b[2] + NEAR_METRES && y >= b[1] - NEAR_METRES && y <= b[3] + NEAR_METRES
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapLegKind {
    Train,
    /// A rail replacement bus.
    Bus,
    Walk,
    Tram,
    /// An ordinary bus route.
    RouteBus,
    Ferry,
    /// Riding a bike (see [crate::bikes]): coloured by what it rides on.
    Bike,
}

/// One line to draw: a train or bus on one line, or a walk. `color` is 0xAARRGGBB.
#[derive(Clone, Debug, PartialEq)]
pub struct MapLeg {
    pub kind: MapLegKind,
    pub line: Option<String>,
    pub color: u32,
    pub points: Vec<LatLon>,
}

/// Ordered so that a station that is both gets the more important role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MapStopRole {
    Start,
    End,
    Change,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MapStop {
    pub station: u32,
    pub name: String,
    pub at: LatLon,
    pub role: MapStopRole,
}

/// Everything needed to draw one journey on a map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JourneyMap {
    pub legs: Vec<MapLeg>,
    pub stops: Vec<MapStop>,
}

impl JourneyMap {
    pub fn is_empty(&self) -> bool {
        self.legs.is_empty() && self.stops.is_empty()
    }

    /// (south, west, north, east), or None for an empty map.
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let mut it = self.legs.iter().flat_map(|l| l.points.iter()).chain(self.stops.iter().map(|s| &s.at)).peekable();
        it.peek()?;
        let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in it {
            b = (b.0.min(p.lat), b.1.min(p.lon), b.2.max(p.lat), b.3.max(p.lon));
        }
        Some(b)
    }
}

impl JourneyMap {
    /// GeoJSON: one LineString per leg, one Point per station marker.
    pub fn to_geojson(&self) -> String {
        let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        let coord = |p: &LatLon| format!("[{:.6},{:.6}]", p.lon, p.lat);
        let mut parts: Vec<String> = self
            .legs
            .iter()
            .map(|l| {
                let kind = match l.kind {
                    MapLegKind::Train => "train",
                    MapLegKind::Bus => "bus",
                    MapLegKind::Walk => "walk",
                    MapLegKind::Tram => "tram",
                    MapLegKind::RouteBus => "route bus",
                    MapLegKind::Ferry => "ferry",
                    MapLegKind::Bike => "bike",
                };
                format!(
                    "{{\"type\":\"Feature\",\"properties\":{{\"kind\":{},\"line\":{},\"color\":{}}},\"geometry\":{{\"type\":\"LineString\",\"coordinates\":[{}]}}}}",
                    q(kind),
                    q(l.line.as_deref().unwrap_or("")),
                    q(&format!("#{:06X}", l.color & 0xFF_FFFF)),
                    l.points.iter().map(coord).collect::<Vec<_>>().join(",")
                )
            })
            .collect();
        parts.extend(self.stops.iter().map(|s| {
            let role = match s.role {
                MapStopRole::Start => "start",
                MapStopRole::End => "end",
                MapStopRole::Change => "change",
                MapStopRole::Stop => "stop",
            };
            format!(
                "{{\"type\":\"Feature\",\"properties\":{{\"name\":{},\"role\":{}}},\"geometry\":{{\"type\":\"Point\",\"coordinates\":{}}}}}",
                q(&s.name),
                q(role),
                coord(&s.at)
            )
        }));
        format!("{{\"type\":\"FeatureCollection\",\"features\":[{}]}}", parts.join(","))
    }
}

/// Redraws the journey's walks along the streets, where the street map finds a way within
/// 2 km (step-free if asked); a walk it can't place stays a straight line.
pub fn walks_along_streets(map: &mut JourneyMap, streets: &crate::streets::Streets, step_free: bool) {
    for leg in map.legs.iter_mut().filter(|l| l.kind == MapLegKind::Walk && l.points.len() == 2) {
        if let Some(w) = crate::streets::walk_between(streets, leg.points[0], leg.points[1], 2000.0, step_free) {
            leg.points = w.points;
        }
    }
}

/// The train hops of a ride, in order.
pub fn ride_connections<'a>(tt: &'a Timetable, ride: &Leg) -> Vec<&'a Connection> {
    let Leg::Ride { trip, start, end, .. } = *ride else { return Vec::new() };
    tt.trip_connections[trip as usize]
        .iter()
        .map(|&i| &tt.connections[i as usize])
        .filter(|c| c.departure >= start && c.arrival <= end)
        .collect()
}

/// Turns a journey into lines and station markers. Each train leg follows the track (if
/// `shapes` has it) and changes colour where the train carries on as another line; walks are
/// straight lines. Stations without coordinates are left out.
pub fn journey_map(journey: &crate::Journey, tt: &Timetable, shapes: Option<&TrackShapes>) -> JourneyMap {
    let mut out: Vec<MapLeg> = Vec::new();
    // Insertion order kept.
    let mut roles: Vec<(u32, MapStopRole)> = Vec::new();
    let mut mark = |station: u32, role: MapStopRole| match roles.iter_mut().find(|r| r.0 == station) {
        Some(r) => {
            if role < r.1 {
                r.1 = role;
            }
        }
        None => roles.push((station, role)),
    };
    let at = |station: u32| -> Option<LatLon> {
        let s = tt.station(station);
        s.has_position().then(|| LatLon::new(s.lat, s.lon))
    };
    let color_of = |line: u16| tt.line_colors.get(line as usize).copied().flatten().unwrap_or(DEFAULT_LINE_COLOR);

    let n = journey.legs.len();
    for (i, leg) in journey.legs.iter().enumerate() {
        if i > 0 {
            mark(leg.from(), MapStopRole::Change);
        }
        match *leg {
            Leg::Walk { from, to, .. } => {
                if let (Some(a), Some(b)) = (at(from), at(to)) {
                    out.push(MapLeg { kind: MapLegKind::Walk, line: None, color: WALK_COLOR, points: vec![a, b] });
                }
            }
            Leg::Ride { .. } => {
                let mut line: Option<u16> = None;
                let mut points: Vec<LatLon> = Vec::new();
                let flush = |line: Option<u16>, points: &[LatLon], out: &mut Vec<MapLeg>| {
                    let Some(l) = line else { return };
                    if points.len() >= 2 {
                        let name = tt.line_name(l).to_string();
                        let kind = match tt.line_mode(l) {
                            Mode::Tram => MapLegKind::Tram,
                            Mode::Bus => MapLegKind::RouteBus,
                            Mode::Ferry => MapLegKind::Ferry,
                            Mode::Train if is_replacement_bus(&name) => MapLegKind::Bus,
                            Mode::Train => MapLegKind::Train,
                        };
                        let color = if kind == MapLegKind::Bus { BUS_COLOR } else { color_of(l) };
                        out.push(MapLeg { kind, line: Some(name), color, points: points.to_vec() });
                    }
                };
                for c in ride_connections(tt, leg) {
                    mark(c.to, MapStopRole::Stop);
                    let (Some(a), Some(b)) = (at(c.from), at(c.to)) else { continue };
                    if Some(c.line) != line {
                        flush(line, &points, &mut out);
                        let last = points.last().copied();
                        line = Some(c.line);
                        points.clear();
                        points.extend(last);
                    }
                    // Only trains follow the railway's track; trams and buses go stop to stop.
                    let on_rail = tt.line_mode(c.line) == Mode::Train;
                    let track = shapes.filter(|_| on_rail).and_then(|s| s.between(a, b)).unwrap_or_else(|| vec![a, b]);
                    if points.is_empty() {
                        points.extend(track);
                    } else {
                        points.extend(track.into_iter().skip(1));
                    }
                }
                flush(line, &points, &mut out);
            }
        }
        if i + 1 < n {
            mark(leg.to(), MapStopRole::Change);
        }
    }
    if let (Some(first), Some(last)) = (journey.legs.first(), journey.legs.last()) {
        mark(first.from(), MapStopRole::Start);
        mark(last.to(), MapStopRole::End);
    }
    let mut stops: Vec<MapStop> = roles
        .into_iter()
        .filter_map(|(station, role)| at(station).map(|p| MapStop { station, name: tt.station(station).name.clone(), at: p, role }))
        .collect();
    // Markers for changes and ends draw on top.
    stops.sort_by_key(|s| std::cmp::Reverse(s.role));
    JourneyMap { legs: out, stops }
}

/// What part of the map is on screen: a centre and a scale, in local metres. Screen points
/// are logical pixels with y downwards, origin at the top left of the map area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub width: f64,
    pub height: f64,
    kx: f64,
    /// Centre, in local metres.
    cx: f64,
    cy: f64,
    /// Pixels per metre.
    scale: f64,
}

/// Closest and furthest zoom: 0.2 m and 200 m per pixel. Fitting a journey stops at 3 m per
/// pixel, so a short trip still shows the streets around it.
const MAX_SCALE: f64 = 1.0 / 0.2;
const MIN_SCALE: f64 = 1.0 / 200.0;
const FIT_MAX_SCALE: f64 = 1.0 / 3.0;

impl View {
    /// A view of Melbourne, before anything is fitted.
    pub fn new(width: f64, height: f64) -> View {
        let kx = kx_at(-37.8);
        View { width, height, kx, cx: 144.96 * kx, cy: -37.81 * M_PER_DEG_LAT, scale: 1.0 / 60.0 }
    }

    pub fn resize(&mut self, width: f64, height: f64) {
        self.width = width;
        self.height = height;
    }

    /// A new size at the same zoom, with the top edge where it was: the map gets shorter
    /// when a card opens under it, and what's on screen shouldn't move.
    pub fn resize_keep_top(&mut self, width: f64, height: f64) {
        if self.height > 0.0 {
            self.cy += (self.height - height) / (2.0 * self.scale);
        }
        self.width = width;
        self.height = height;
    }

    /// Shows (south, west, north, east) with `padding` pixels to spare on each side.
    pub fn fit(&mut self, bounds: (f64, f64, f64, f64), padding: f64) {
        let (s, w, n, e) = bounds;
        let (x0, x1) = (w * self.kx, e * self.kx);
        let (y0, y1) = (s * M_PER_DEG_LAT, n * M_PER_DEG_LAT);
        self.cx = (x0 + x1) / 2.0;
        self.cy = (y0 + y1) / 2.0;
        let room_x = (self.width - 2.0 * padding).max(10.0);
        let room_y = (self.height - 2.0 * padding).max(10.0);
        let span_x = (x1 - x0).max(1.0);
        let span_y = (y1 - y0).max(1.0);
        self.scale = (room_x / span_x).min(room_y / span_y).clamp(MIN_SCALE, FIT_MAX_SCALE);
    }

    /// Moves the map with a finger drag of (dx, dy) pixels.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.cx -= dx / self.scale;
        self.cy += dy / self.scale;
    }

    /// Zooms by `factor` (2 = closer), keeping the screen point (px, py) still.
    pub fn zoom(&mut self, factor: f64, px: f64, py: f64) {
        let before = self.unproject_m(px, py);
        self.scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        let after = self.unproject_m(px, py);
        self.cx += before.0 - after.0;
        self.cy += before.1 - after.1;
    }

    fn unproject_m(&self, px: f64, py: f64) -> (f64, f64) {
        (self.cx + (px - self.width / 2.0) / self.scale, self.cy - (py - self.height / 2.0) / self.scale)
    }

    /// The point at screen position (px, py).
    pub fn unproject(&self, px: f64, py: f64) -> LatLon {
        let (x, y) = self.unproject_m(px, py);
        LatLon::new(y / M_PER_DEG_LAT, x / self.kx)
    }

    /// The point in the middle of the map.
    pub fn centre(&self) -> LatLon {
        LatLon::new(self.cy / M_PER_DEG_LAT, self.cx / self.kx)
    }

    /// Puts `p` in the middle of the map at `metres_per_pixel` (kept within the zoom limits).
    pub fn centre_on(&mut self, p: LatLon, metres_per_pixel: f64) {
        self.cx = p.lon * self.kx;
        self.cy = p.lat * M_PER_DEG_LAT;
        self.scale = (1.0 / metres_per_pixel.max(1e-6)).clamp(MIN_SCALE, MAX_SCALE);
    }

    /// Screen position of a point.
    pub fn project(&self, p: LatLon) -> (f64, f64) {
        (
            self.width / 2.0 + (p.lon * self.kx - self.cx) * self.scale,
            self.height / 2.0 - (p.lat * M_PER_DEG_LAT - self.cy) * self.scale,
        )
    }

    /// Metres per pixel, for a scale bar or tests.
    pub fn metres_per_pixel(&self) -> f64 {
        1.0 / self.scale
    }

    fn visible(&self, x: f64, y: f64, margin: f64) -> bool {
        x >= -margin && y >= -margin && x <= self.width + margin && y <= self.height + margin
    }

    /// SVG path data ("M x y L x y ...") for a line through `points`, keeping parts within
    /// `margin` pixels of the screen (so a big network stays quick to draw when zoomed in, and
    /// a map can be moved a little before it is drawn again), and leaving out points closer than
    /// `min_step` pixels to the last one kept, since they change nothing on screen but make
    /// the path slower to draw. A line's last point is always kept.
    pub fn path_within(&self, points: &[LatLon], margin: f64, min_step: f64) -> String {
        let mut s = String::new();
        let pts: Vec<(f64, f64)> = points.iter().map(|p| self.project(*p)).collect();
        let mut pen_down = false;
        let mut last = (f64::NAN, f64::NAN);
        for i in 0..pts.len() {
            let (x, y) = pts[i];
            // Keep a point if it, or a neighbour, is near the screen, so lines crossing the edge stay whole.
            let near = self.visible(x, y, margin)
                || (i > 0 && self.segment_near(pts[i - 1], pts[i], margin))
                || (i + 1 < pts.len() && self.segment_near(pts[i], pts[i + 1], margin));
            if !near {
                pen_down = false;
                continue;
            }
            let end_of_run = i + 1 == pts.len();
            if pen_down && !end_of_run && (x - last.0).hypot(y - last.1) < min_step {
                continue;
            }
            s += if pen_down { " L " } else { " M " };
            s += &format!("{x:.1} {y:.1}");
            pen_down = true;
            last = (x, y);
        }
        s.trim_start().to_string()
    }

    /// The SVG view box (x, y, width, height) that makes paths drawn for `drawn` appear as
    /// this view would draw them: for moving and zooming a map smoothly before it is drawn
    /// again.
    pub fn viewbox_from(&self, drawn: &View) -> (f64, f64, f64, f64) {
        let k = self.scale / drawn.scale;
        let tx = self.width / 2.0 * (1.0 - k) + (drawn.cx - self.cx) * self.scale;
        let ty = self.height / 2.0 * (1.0 - k) - (drawn.cy - self.cy) * self.scale;
        (-tx / k, -ty / k, self.width / k, self.height / k)
    }

    /// Like [View::path], but as dashes of `dash` pixels with `gap` pixels between, for
    /// walks and replacement buses (Slint paths have no dash style).
    pub fn dashed_path(&self, points: &[LatLon], dash: f64, gap: f64) -> String {
        let pts: Vec<(f64, f64)> = points.iter().map(|p| self.project(*p)).collect();
        let mut s = String::new();
        let period = dash + gap;
        let mut phase = 0.0; // distance into the current dash+gap period
        for w in pts.windows(2) {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            let len = (x1 - x0).hypot(y1 - y0);
            if len == 0.0 {
                continue;
            }
            if !self.segment_near(w[0], w[1], 40.0) {
                phase = (phase + len) % period;
                continue;
            }
            let mut t = 0.0;
            while t < len {
                let in_dash = phase < dash;
                let step = if in_dash { dash - phase } else { period - phase }.min(len - t);
                if in_dash {
                    let (ax, ay) = (x0 + (x1 - x0) * t / len, y0 + (y1 - y0) * t / len);
                    let (bx, by) = (x0 + (x1 - x0) * (t + step) / len, y0 + (y1 - y0) * (t + step) / len);
                    s += &format!(" M {ax:.1} {ay:.1} L {bx:.1} {by:.1}");
                }
                t += step;
                phase = (phase + step) % period;
            }
        }
        s.trim_start().to_string()
    }

    fn segment_near(&self, a: (f64, f64), b: (f64, f64), margin: f64) -> bool {
        let (lx, hx) = (a.0.min(b.0), a.0.max(b.0));
        let (ly, hy) = (a.1.min(b.1), a.1.max(b.1));
        hx >= -margin && lx <= self.width + margin && hy >= -margin && ly <= self.height + margin
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timetable::{Connection, Station, TripInfo};
    use crate::{Journey, Timetable};

    // About 1 km per 0.01 degree around Melbourne.
    fn p(lat: f64, lon: f64) -> LatLon {
        LatLon::new(-37.8 + lat, 144.9 + lon)
    }
    fn raw(points: &[LatLon]) -> Vec<(f64, f64)> {
        points.iter().map(|p| (p.lat, p.lon)).collect()
    }
    /// A loop: east along the bottom, up, west along the top, down again (like the City Loop).
    fn loop_shape() -> Vec<LatLon> {
        vec![p(0.0, 0.0), p(0.0, 0.02), p(0.02, 0.02), p(0.02, 0.0), p(0.0, 0.0)]
    }

    #[test]
    fn the_shortest_piece_of_track_between_two_stations_is_chosen() {
        let shapes = TrackShapes::new(&[raw(&loop_shape())]);
        // Two stations near the bottom side, in travel order: the direct piece, not round the loop.
        let track = shapes.between(p(0.0005, 0.005), p(0.0005, 0.015)).expect("track");
        assert!(track.iter().all(|q| q.lat < -37.8 + 0.001), "stays on the bottom side: {track:?}");
        // Against the direction of travel it has to go the long way round, which is too far: straight line.
        assert!(shapes.between(p(0.0005, 0.015), p(0.0005, 0.005)).is_none());
    }

    #[test]
    fn a_station_far_from_every_track_gets_a_straight_line() {
        assert!(TrackShapes::new(&[raw(&loop_shape())]).between(p(0.0, 0.005), p(0.1, 0.1)).is_none());
    }

    #[test]
    fn simplify_keeps_corners_and_drops_points_on_straight_track() {
        let mut wiggly: Vec<LatLon> = (0..=100).map(|i| p(0.0, i as f64 * 0.0002)).collect();
        wiggly.extend((1..=100).map(|i| p(i as f64 * 0.0002, 0.02)));
        let simple = simplify(&raw(&wiggly), 10.0);
        assert_eq!(simple, raw(&[wiggly[0], p(0.0, 0.02), *wiggly.last().unwrap()]));
    }

    fn westall_journey() -> (Timetable, Journey) {
        // Westall -> Town Hall (Cranbourne, carries on as Sunbury) -> Arden, walk to North Melbourne, Upfield train.
        let names = ["Westall", "Town Hall", "Arden", "North Melbourne", "Upfield"];
        let stations = names
            .iter()
            .enumerate()
            .map(|(i, n)| Station { gtfs_id: format!("s{i}"), name: n.to_string(), area: String::new(), lat: -37.8 - 0.01 * (4 - i) as f64, lon: 144.95 })
            .collect();
        let lines = vec!["Cranbourne".to_string(), "Sunbury".to_string(), "Upfield".to_string()];
        let trip = |line: u16, h: &str| TripInfo { gtfs_id: h.into(), line, headsign: h.into(), parts: vec![] };
        let trips = vec![trip(0, "West Footscray"), trip(2, "Upfield")];
        let c = |from, to, departure, arrival, trip, line| Connection { from, to, departure, arrival, trip, line, platforms: [0, 0], bans: 0 };
        let conns = vec![c(0, 1, 100, 200, 0, 0), c(1, 2, 200, 300, 0, 1), c(3, 4, 500, 600, 1, 2)];
        let mut tt = Timetable::new(stations, trips, lines, conns, &[(2, 3, 120)], None);
        tt.line_colors = vec![Some(0xFF34_ACE1), None, Some(0xFFFF_BE00)];
        let j = Journey {
            legs: vec![
                Leg::Ride { from: 0, to: 2, start: 100, end: 300, trip: 0, stops: 2 },
                Leg::Walk { from: 2, to: 3, start: 300, end: 420 },
                Leg::Ride { from: 3, to: 4, start: 500, end: 600, trip: 1, stops: 1 },
            ],
        };
        (tt, j)
    }

    #[test]
    fn a_journey_is_drawn_per_line_with_changes_walks_and_line_colours() {
        let (tt, j) = westall_journey();
        let map = journey_map(&j, &tt, None);
        let lines: Vec<Option<&str>> = map.legs.iter().map(|l| l.line.as_deref()).collect();
        assert_eq!(lines, vec![Some("Cranbourne"), Some("Sunbury"), None, Some("Upfield")]);
        let kinds: Vec<MapLegKind> = map.legs.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, vec![MapLegKind::Train, MapLegKind::Train, MapLegKind::Walk, MapLegKind::Train]);
        assert_eq!(map.legs[0].color, 0xFF34_ACE1);
        assert_eq!(map.legs[1].color, DEFAULT_LINE_COLOR, "no colour in the feed for Sunbury");
        // The Sunbury part starts where the Cranbourne part ends, so the line is unbroken.
        assert_eq!(map.legs[0].points.last(), map.legs[1].points.first());
        let mut roles: Vec<(String, MapStopRole)> = map.stops.iter().map(|s| (s.name.clone(), s.role)).collect();
        roles.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            roles,
            vec![
                ("Arden".to_string(), MapStopRole::Change),
                ("North Melbourne".to_string(), MapStopRole::Change),
                ("Town Hall".to_string(), MapStopRole::Stop),
                ("Upfield".to_string(), MapStopRole::End),
                ("Westall".to_string(), MapStopRole::Start),
            ]
        );
        // Changes and ends are drawn last, on top of plain stops.
        assert_eq!(map.stops[0].role, MapStopRole::Stop);
    }

    #[test]
    fn train_legs_follow_the_track_when_there_is_one() {
        let (tt, j) = westall_journey();
        // A track west of the stations, bending out between Westall and Town Hall.
        let lon = 144.95;
        let bend = vec![(-37.84, lon), (-37.835, lon - 0.003), (-37.83, lon)];
        let shapes = TrackShapes::new(&[bend]);
        let map = journey_map(&j, &tt, Some(&shapes));
        assert!(map.legs[0].points.iter().any(|q| q.lon < lon - 0.002), "bends with the track: {:?}", map.legs[0].points);
        // No track for the Upfield hop: a straight line between the two stations.
        assert_eq!(map.legs[3].points.len(), 2);
    }

    #[test]
    fn stations_without_a_position_are_left_off() {
        let (mut tt, j) = westall_journey();
        tt.stations[3].lat = f64::NAN;
        let map = journey_map(&j, &tt, None);
        assert!(map.stops.iter().all(|s| s.name != "North Melbourne"));
        assert!(map.legs.iter().all(|l| l.kind != MapLegKind::Walk), "a walk needs both ends");
    }

    #[test]
    fn geojson_has_a_line_per_leg_and_a_point_per_station() {
        let (tt, j) = westall_journey();
        let g = journey_map(&j, &tt, None).to_geojson();
        assert_eq!(g.matches("\"LineString\"").count(), 4);
        assert_eq!(g.matches("\"Point\"").count(), 5);
        assert!(g.contains("\"color\":\"#34ACE1\""), "{g}");
        assert!(g.contains("\"name\":\"North Melbourne\",\"role\":\"change\""), "{g}");
        assert!(g.contains("[144.950000,-37.840000]"), "lon first: {g}");
    }

    #[test]
    fn gtfs_colours_are_parsed() {
        use crate::gtfs::parse_gtfs_color;
        assert_eq!(parse_gtfs_color("34ACE1"), Some(0xFF34_ACE1));
        assert_eq!(parse_gtfs_color(""), None);
        assert_eq!(parse_gtfs_color("blue"), None);
    }

    #[test]
    fn the_view_fits_a_journey_and_keeps_the_zoom_point_still() {
        let (tt, j) = westall_journey();
        let map = journey_map(&j, &tt, None);
        let mut v = View::new(400.0, 300.0);
        v.fit(map.bounds().unwrap(), 30.0);
        for s in &map.stops {
            let (x, y) = v.project(s.at);
            assert!((29.0..=371.0).contains(&x) && (29.0..=271.0).contains(&y), "{} at {x},{y}", s.name);
        }
        // North is up: Upfield (furthest north) is nearest the top.
        let top = map.stops.iter().min_by(|a, b| v.project(a.at).1.partial_cmp(&v.project(b.at).1).unwrap()).unwrap();
        assert_eq!(top.name, "Upfield");
        let p0 = map.stops[0].at;
        let before = v.project(p0);
        v.zoom(2.0, before.0, before.1);
        let after = v.project(p0);
        assert!((before.0 - after.0).abs() < 1e-6 && (before.1 - after.1).abs() < 1e-6);
        v.pan(10.0, -5.0);
        let moved = v.project(p0);
        assert!((moved.0 - after.0 - 10.0).abs() < 1e-6 && (moved.1 - after.1 + 5.0).abs() < 1e-6);
    }

    #[test]
    fn a_shorter_map_keeps_its_top_edge_and_zoom() {
        let mut v = View::new(400.0, 600.0);
        v.centre_on(p(0.0, 0.0), 2.0);
        let top = v.unproject(200.0, 0.0);
        let mid = p(0.0, 0.0);
        let before = v.project(mid);
        v.resize_keep_top(400.0, 450.0);
        let after = v.unproject(200.0, 0.0);
        assert!((top.lat - after.lat).abs() < 1e-9 && (top.lon - after.lon).abs() < 1e-9);
        assert!((v.metres_per_pixel() - 2.0).abs() < 1e-9);
        let moved = v.project(mid);
        assert!((moved.0 - before.0).abs() < 1e-6 && (moved.1 - before.1).abs() < 1e-6);
    }

    #[test]
    fn zoom_goes_close_enough_for_streets_but_fitting_stays_wider() {
        let mut v = View::new(400.0, 600.0);
        for _ in 0..40 {
            v.zoom(2.0, 200.0, 300.0);
        }
        assert!((v.metres_per_pixel() - 0.2).abs() < 1e-9, "{}", v.metres_per_pixel());
        v.centre_on(p(0.0, 0.0), 0.5);
        assert!((v.metres_per_pixel() - 0.5).abs() < 1e-9);
        // A trip 20 m long is fitted at 3 m per pixel, not as close as the map goes.
        v.fit((-37.8, 144.9, -37.8002, 144.9002), 20.0);
        assert!((v.metres_per_pixel() - 3.0).abs() < 1e-9, "{}", v.metres_per_pixel());
    }

    #[test]
    fn paths_are_svg_and_dashes_have_gaps() {
        let mut v = View::new(200.0, 200.0);
        let line = [p(0.0, 0.0), p(0.0, 0.01)];
        v.fit((line[0].lat - 0.001, line[0].lon, line[0].lat + 0.001, line[1].lon), 20.0);
        let solid = v.path_within(&line, 40.0, 0.0);
        assert!(solid.starts_with("M ") && solid.matches(" L ").count() == 1, "{solid}");
        let dashed = v.dashed_path(&line, 8.0, 6.0);
        // 160 px of line in 14 px periods: 12 dashes (the last one cut short).
        assert_eq!(dashed.matches('M').count(), 12, "{dashed}");
        // Off screen: nothing to draw.
        v.pan(5000.0, 0.0);
        assert_eq!(v.path_within(&line, 40.0, 0.0), "");
        assert_eq!(v.dashed_path(&line, 8.0, 6.0), "");
    }

    #[test]
    fn view_box_moves_drawn_paths_like_a_redraw() {
        let mut v = View::new(400.0, 600.0);
        let drawn = v;
        let p = LatLon::new(-37.85, 145.0);
        v.pan(30.0, -12.0);
        v.zoom(1.7, 120.0, 250.0);
        let (bx, by, bw, bh) = v.viewbox_from(&drawn);
        let (ox, oy) = drawn.project(p);
        // Where the view box puts the point drawn for the old view...
        let (sx, sy) = ((ox - bx) * v.width / bw, (oy - by) * v.height / bh);
        // ...is where the new view draws it.
        let (nx, ny) = v.project(p);
        assert!((sx - nx).abs() < 1e-6 && (sy - ny).abs() < 1e-6, "{sx},{sy} vs {nx},{ny}");
    }

    #[test]
    fn path_within_skips_points_on_the_same_pixel() {
        let v = View::new(400.0, 600.0);
        let pts: Vec<LatLon> = (0..50).map(|i| LatLon::new(-37.81, 144.96 + i as f64 * 1e-6)).collect();
        let full = v.path_within(&pts, 40.0, 0.0);
        let thin = v.path_within(&pts, 40.0, 2.0);
        assert_eq!(full.matches('L').count(), 49);
        assert_eq!(thin.matches('L').count(), 1, "{thin}");
        assert!(thin.ends_with(&full[full.rfind('L').unwrap() + 2..]), "the last point stays");
    }
}
