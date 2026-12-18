//! Bus routes for the map. The bus timetable's shapes.txt gives each route's road path;
//! routes that run along the same road are merged into one line, which knows every route
//! on it, so the map can draw one clean line per road instead of a tangle of overlapping
//! routes. Built once when the timetable is read and kept in the timetable cache.
//!
//! How roads are merged: every shape is walked in steps of [STEP_M], and each step is
//! snapped to the nearest road point already made within [SNAP_M] (or makes a new one).
//! Two routes on the same road therefore pass the same points, and the bit of road between
//! two points is shared. Stretches between junctions with the same routes on them are then
//! joined into one line and simplified.

use crate::geo;
use crate::map::{simplify, LatLon, View};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Shapes closer than this to a road point already made are snapped onto it.
pub const SNAP_M: f64 = 15.0;
/// Shapes are walked in steps this long.
const STEP_M: f64 = 5.0;
/// Merged lines are simplified to this.
const SIMPLIFY_M: f64 = 4.0;

/// Every bus road, merged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BusLines {
    /// Route numbers ("200", "907"), in the order [BusLine::routes] counts them.
    pub names: Vec<String>,
    pub lines: Vec<BusLine>,
}

/// A stretch of road and the routes that run along it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BusLine {
    /// (lat, lon) pairs.
    pub points: Vec<(f64, f64)>,
    /// Indexes into [BusLines::names], sorted.
    pub routes: Vec<u16>,
}

impl BusLines {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Adds another feed part's bus lines (route numbers already here are reused).
    pub fn absorb(&mut self, other: BusLines) {
        if self.lines.is_empty() && self.names.is_empty() {
            *self = other;
            return;
        }
        let map: Vec<u16> = other.names.iter().map(|n| self.name_index(n)).collect();
        for mut l in other.lines {
            l.routes = l.routes.iter().map(|&r| map[r as usize]).collect();
            l.routes.sort_unstable();
            l.routes.dedup();
            self.lines.push(l);
        }
    }

    fn name_index(&mut self, name: &str) -> u16 {
        match self.names.iter().position(|n| n == name) {
            Some(i) => i as u16,
            None => {
                self.names.push(name.to_string());
                (self.names.len() - 1) as u16
            }
        }
    }

    /// How many points all the lines have, for stats.
    pub fn point_count(&self) -> usize {
        self.lines.iter().map(|l| l.points.len()).sum()
    }
}

/// A quick hasher for the builder's integer keys (the standard one is built to resist
/// attacks, which grid squares don't need, and is several times slower here).
#[derive(Default, Clone, Copy)]
struct Quick(u64);

impl std::hash::Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64);
    }
    fn write_i32(&mut self, n: i32) {
        self.write_u64(n as u32 as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7cc1_b727_220a_95);
    }
}

type QuickMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<Quick>>;

/// Builds [BusLines] from shapes, one at a time.
pub struct Builder {
    names: Vec<String>,
    name_ix: HashMap<String, u16>,
    /// Road points (metres), where they were made.
    nodes: Vec<(f64, f64)>,
    /// Sum of x, sum of y and how many shape steps landed on each, to draw it in the middle.
    sums: Vec<(f64, f64, u32)>,
    grid: QuickMap<(i32, i32), Vec<u32>>,
    /// Bits of road between two points (lower first) and the routes on them.
    edges: QuickMap<(u32, u32), Vec<u16>>,
    /// Shapes already added, per route, so copies are skipped.
    seen: std::collections::HashSet<(u16, u64)>,
}

impl Default for Builder {
    fn default() -> Self {
        Builder::new()
    }
}

impl Builder {
    pub fn new() -> Builder {
        Builder {
            names: Vec::new(),
            name_ix: HashMap::new(),
            nodes: Vec::new(),
            sums: Vec::new(),
            grid: QuickMap::default(),
            edges: QuickMap::default(),
            seen: Default::default(),
        }
    }

    fn cell(x: f64, y: f64) -> (i32, i32) {
        ((x / SNAP_M).floor() as i32, (y / SNAP_M).floor() as i32)
    }

    /// The road point for a shape step at (x, y): the nearest within [SNAP_M], or a new one.
    fn snap(&mut self, x: f64, y: f64) -> u32 {
        let (cx, cy) = Builder::cell(x, y);
        let mut best: Option<(u32, f64)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                let Some(v) = self.grid.get(&(cx + dx, cy + dy)) else { continue };
                for &i in v {
                    let (nx, ny) = self.nodes[i as usize];
                    let d = (nx - x).hypot(ny - y);
                    if d <= SNAP_M && best.is_none_or(|b| d < b.1) {
                        best = Some((i, d));
                    }
                }
            }
        }
        match best {
            Some((i, _)) => {
                let n = &mut self.sums[i as usize];
                n.0 += x;
                n.1 += y;
                n.2 += 1;
                i
            }
            None => {
                let i = self.nodes.len() as u32;
                self.nodes.push((x, y));
                self.sums.push((x, y, 1));
                self.grid.entry((cx, cy)).or_default().push(i);
                i
            }
        }
    }

    /// Adds one shape of the route numbered `route`. `points` are (lat, lon) in order.
    pub fn add_shape(&mut self, route: &str, points: &[(f64, f64)]) {
        if points.len() < 2 || route.is_empty() {
            return;
        }
        let r = match self.name_ix.get(route) {
            Some(&r) => r,
            None => {
                let r = self.names.len() as u16;
                self.names.push(route.to_string());
                self.name_ix.insert(route.to_string(), r);
                r
            }
        };
        {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for p in points {
                p.0.to_bits().hash(&mut h);
                p.1.to_bits().hash(&mut h);
            }
            if !self.seen.insert((r, h.finish())) {
                return;
            }
        }
        let xy: Vec<(f64, f64)> = points
            .iter()
            .filter(|p| p.0.is_finite() && p.1.is_finite())
            .map(|p| geo::xy(LatLon::new(p.0, p.1)))
            .collect();
        let mut prev: Option<u32> = None;
        for (k, w) in xy.windows(2).enumerate() {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            let len = (x1 - x0).hypot(y1 - y0);
            // A jump of more than 2 km is a gap in the shape, not a road.
            if len > 2000.0 {
                prev = None;
                continue;
            }
            let n = (len / STEP_M).ceil().max(1.0) as usize;
            let start = if k == 0 || prev.is_none() { 0 } else { 1 };
            for s in start..=n {
                let t = s as f64 / n as f64;
                let node = self.snap(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
                if let Some(p) = prev.filter(|&p| p != node) {
                    let key = if p < node { (p, node) } else { (node, p) };
                    let routes = self.edges.entry(key).or_default();
                    if !routes.contains(&r) {
                        routes.push(r);
                    }
                }
                prev = Some(node);
            }
        }
    }

    /// Joins the bits of road into lines: a line runs on through a point where exactly two
    /// bits meet and both have the same routes.
    pub fn finish(self) -> BusLines {
        let mut edges: Vec<((u32, u32), Vec<u16>)> = self
            .edges
            .into_iter()
            .map(|(k, mut v)| {
                v.sort_unstable();
                (k, v)
            })
            .collect();
        edges.sort_by(|a, b| a.0.cmp(&b.0));
        let mut at: Vec<Vec<u32>> = vec![Vec::new(); self.nodes.len()];
        for (i, ((a, b), _)) in edges.iter().enumerate() {
            at[*a as usize].push(i as u32);
            at[*b as usize].push(i as u32);
        }
        let nodes: Vec<(f64, f64)> = self.sums.iter().map(|n| (n.0 / n.2 as f64, n.1 / n.2 as f64)).collect();
        let passes = |node: u32, edge: u32| -> Option<u32> {
            let list = &at[node as usize];
            if list.len() != 2 {
                return None;
            }
            let other = if list[0] == edge { list[1] } else { list[0] };
            (edges[other as usize].1 == edges[edge as usize].1).then_some(other)
        };
        let other_end = |edge: u32, node: u32| -> u32 {
            let (a, b) = edges[edge as usize].0;
            if a == node {
                b
            } else {
                a
            }
        };
        let mut used = vec![false; edges.len()];
        let mut lines = Vec::new();
        let kx = geo::m_per_deg_lon(geo::MELBOURNE_LAT);
        let to_latlon = |n: u32| {
            let (x, y) = nodes[n as usize];
            (y / geo::M_PER_DEG_LAT, x / kx)
        };
        for start in 0..edges.len() as u32 {
            if used[start as usize] {
                continue;
            }
            used[start as usize] = true;
            let (a, b) = edges[start as usize].0;
            // Walk back from a, then forward from b.
            let walk = |used: &mut Vec<bool>, mut edge: u32, mut node: u32| -> Vec<u32> {
                let mut out = Vec::new();
                while let Some(next) = passes(node, edge) {
                    if used[next as usize] {
                        break;
                    }
                    used[next as usize] = true;
                    node = other_end(next, node);
                    out.push(node);
                    edge = next;
                }
                out
            };
            let mut back = walk(&mut used, start, a);
            back.reverse();
            let fwd = walk(&mut used, start, b);
            let seq: Vec<u32> = back.into_iter().chain([a, b]).chain(fwd).collect();
            let pts: Vec<(f64, f64)> = seq.into_iter().map(to_latlon).collect();
            lines.push(BusLine { points: simplify(&pts, SIMPLIFY_M), routes: edges[start as usize].1.clone() });
        }
        BusLines { names: self.names, lines }
    }
}

/// How bus lines look on the map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BusStyle {
    Off,
    /// Each route in its own shade of red; one dark red line where routes share a road.
    #[default]
    RouteShades,
    /// One line per road, darker and wider the more routes share it.
    BusierDarker,
    /// Only the routes of a tapped bus stop.
    TappedStop,
}

impl BusStyle {
    /// In the order the Settings tab lists them.
    pub const CHOICES: [BusStyle; 4] = [BusStyle::RouteShades, BusStyle::BusierDarker, BusStyle::TappedStop, BusStyle::Off];

    pub fn label(self) -> &'static str {
        match self {
            BusStyle::RouteShades => "Red shades, shared roads dark red",
            BusStyle::BusierDarker => "Darker red where more buses run",
            BusStyle::TappedStop => "Only the routes of a tapped stop",
            BusStyle::Off => "Off",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            BusStyle::RouteShades => "shades",
            BusStyle::BusierDarker => "busier",
            BusStyle::TappedStop => "tapped",
            BusStyle::Off => "off",
        }
    }

    pub fn from_key(k: &str) -> Option<BusStyle> {
        BusStyle::CHOICES.into_iter().find(|s| s.key() == k)
    }
}

/// Bus lines are drawn once a map pixel is under this many metres (about 10 km across a
/// phone); further out they would cover the map. A tapped stop's routes show at any zoom.
pub const LINES_BELOW_M_PER_PX: f64 = 30.0;

/// Single routes' shades of red, by route number.
pub const SHADES: [u32; 4] = [0xFFFF_6E6E, 0xFFE5_3935, 0xFFB7_1C1C, 0xFFFF_8A65];
/// Where routes share a road, in [BusStyle::RouteShades].
pub const SHARED: u32 = 0xFF7F_0000;
/// The tapped stop's routes, drawn over the rest on a white edge.
pub const PICKED: u32 = 0xFFD5_0000;

/// One path to draw: ARGB colour, width in pixels and SVG path data.
#[derive(Clone, Debug, PartialEq)]
pub struct BusPath {
    pub color: u32,
    pub width: f64,
    pub path: String,
}

const CELL_M: f64 = 1000.0;

/// Lines joined end to end where they look the same, for one style: far fewer, longer
/// paths than the stretches between junctions, so the map has less to draw.
struct Strokes {
    /// Points, colour and width.
    strokes: Vec<(Vec<LatLon>, u32, f64)>,
    grid: HashMap<(i64, i64), Vec<u32>>,
}

impl Strokes {
    fn new(lines: &[(Vec<LatLon>, Vec<u16>)], style: BusStyle) -> Strokes {
        let key = |i: usize| look(style, &lines[i].1);
        let end_key = |p: LatLon| ((p.lat * 1e7).round() as i64, (p.lon * 1e7).round() as i64);
        let mut at: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, (pts, _)) in lines.iter().enumerate() {
            if pts.len() < 2 {
                continue;
            }
            at.entry(end_key(pts[0])).or_default().push(i as u32);
            at.entry(end_key(*pts.last().unwrap())).or_default().push(i as u32);
        }
        let mut used = vec![false; lines.len()];
        let mut strokes = Vec::new();
        // Lines with fewer routes first, so shared roads are drawn on top.
        let mut order: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].0.len() >= 2).collect();
        order.sort_by_key(|&i| lines[i].1.len());
        for start in order {
            if used[start] {
                continue;
            }
            used[start] = true;
            let (color, width) = key(start);
            let mut pts: Vec<LatLon> = lines[start].0.clone();
            // Grow forward from the end, then (reversed) from the start.
            for _ in 0..2 {
                loop {
                    let end = *pts.last().unwrap();
                    let before = pts[pts.len() - 2];
                    let heading = (end.lat - before.lat).atan2(end.lon - before.lon);
                    let mut best: Option<(u32, bool, f64)> = None;
                    for &j in at.get(&end_key(end)).map(Vec::as_slice).unwrap_or(&[]) {
                        if used[j as usize] || key(j as usize) != (color, width) {
                            continue;
                        }
                        let l = &lines[j as usize].0;
                        let forward = end_key(l[0]) == end_key(end);
                        let next = if forward { l[1] } else { l[l.len() - 2] };
                        let turn = ((next.lat - end.lat).atan2(next.lon - end.lon) - heading).abs();
                        let turn = turn.min(std::f64::consts::TAU - turn);
                        if best.is_none_or(|b| turn < b.2) {
                            best = Some((j, forward, turn));
                        }
                    }
                    let Some((j, forward, _)) = best else { break };
                    used[j as usize] = true;
                    let l = &lines[j as usize].0;
                    if forward {
                        pts.extend_from_slice(&l[1..]);
                    } else {
                        pts.extend(l[..l.len() - 1].iter().rev());
                    }
                }
                pts.reverse();
            }
            strokes.push((pts, color, width));
        }
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, (pts, _, _)) in strokes.iter().enumerate() {
            for c in cells_along(pts) {
                grid.entry(c).or_default().push(i as u32);
            }
        }
        Strokes { strokes, grid }
    }
}

/// The grid squares a line passes through.
fn cells_along(pts: &[LatLon]) -> Vec<(i64, i64)> {
    let mut cells: Vec<(i64, i64)> = Vec::new();
    for w in pts.windows(2) {
        let n = (geo::metres(w[0], w[1]) / (CELL_M / 4.0)).ceil().max(1.0) as usize;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            cells.push(cell(LatLon::new(w[0].lat + (w[1].lat - w[0].lat) * t, w[0].lon + (w[1].lon - w[0].lon) * t)));
        }
    }
    if pts.len() == 1 {
        cells.push(cell(pts[0]));
    }
    cells.sort_unstable();
    cells.dedup();
    cells
}

/// The bus lines ready for the map: which are on screen, and which routes stop where.
pub struct BusMap {
    /// The stretches between junctions and their routes, for a tapped stop's routes.
    lines: Vec<(Vec<LatLon>, Vec<u16>)>,
    grid: HashMap<(i64, i64), Vec<u32>>,
    names: Vec<String>,
    shades: Strokes,
    busier: Strokes,
    /// Routes at each stop, by the feed's stop id.
    stop_routes: HashMap<String, Vec<u16>>,
}

impl BusMap {
    /// From the feed's bus lines, with the routes that call at each stop.
    pub fn from_feed(feed: &crate::Feed) -> BusMap {
        let b = &feed.bus_lines;
        let mut map = BusMap::new(b);
        if b.is_empty() {
            return map;
        }
        // Which route numbers call at each stop; route ids that share a number count once.
        let index: HashMap<&str, u16> = b.names.iter().enumerate().map(|(i, n)| (n.as_str(), i as u16)).collect();
        let route_no: Vec<Option<u16>> = feed
            .routes
            .iter()
            .map(|r| (r.mode == crate::gtfs::Mode::Bus).then(|| index.get(route_name(r)).copied()).flatten())
            .collect();
        let mut at: Vec<Vec<u16>> = vec![Vec::new(); feed.stops.len()];
        for (t, trip) in feed.trips.iter().enumerate() {
            let Some(r) = route_no[trip.route as usize] else { continue };
            for st in &feed.stop_times[t] {
                let v = &mut at[feed.station_of(st.stop) as usize];
                if !v.contains(&r) {
                    v.push(r);
                }
            }
        }
        for (i, mut v) in at.into_iter().enumerate() {
            if !v.is_empty() {
                v.sort_by(|&x, &y| route_order(&b.names[x as usize], &b.names[y as usize]));
                map.stop_routes.insert(feed.stops[i].id.clone(), v);
            }
        }
        map
    }

    pub fn new(b: &BusLines) -> BusMap {
        let lines: Vec<(Vec<LatLon>, Vec<u16>)> =
            b.lines.iter().map(|l| (l.points.iter().map(|p| LatLon::new(p.0, p.1)).collect(), l.routes.clone())).collect();
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, (pts, _)) in lines.iter().enumerate() {
            for c in cells_along(pts) {
                grid.entry(c).or_default().push(i as u32);
            }
        }
        let shades = Strokes::new(&lines, BusStyle::RouteShades);
        let busier = Strokes::new(&lines, BusStyle::BusierDarker);
        BusMap { lines, grid, names: b.names.clone(), shades, busier, stop_routes: HashMap::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The route numbers that call at the stop with the feed's id `stop`, lowest first.
    pub fn routes_at(&self, stop: &str) -> Vec<u16> {
        self.stop_routes.get(stop).cloned().unwrap_or_default()
    }

    pub fn name(&self, route: u16) -> &str {
        self.names.get(route as usize).map(String::as_str).unwrap_or("")
    }

    /// "Buses 200, 207 and 302" for a stop, or "" if none stop there.
    pub fn routes_text(&self, stop: &str) -> String {
        let names: Vec<&str> = self.routes_at(stop).iter().map(|&r| self.name(r)).collect();
        match names.len() {
            0 => String::new(),
            1 => format!("Bus {}", names[0]),
            n => format!("Buses {} and {}", names[..n - 1].join(", "), names[n - 1]),
        }
    }

    /// What to draw in `style`, with the routes in `picked` (a tapped stop's) on top.
    pub fn paths(&self, view: &View, style: BusStyle, picked: &[u16]) -> Vec<BusPath> {
        let margin = view.width.max(view.height) / 2.0;
        let close = view.metres_per_pixel() < LINES_BELOW_M_PER_PX;
        let strokes = match style {
            BusStyle::RouteShades if close => Some(&self.shades),
            BusStyle::BusierDarker if close => Some(&self.busier),
            _ => None,
        };
        let show_picked = style != BusStyle::Off && !picked.is_empty();
        // Paths by (colour, width), in drawing order.
        let mut groups: Vec<((u32, u32), String)> = Vec::new();
        let add = |groups: &mut Vec<((u32, u32), String)>, color: u32, width: f64, path: &str| {
            if path.is_empty() {
                return;
            }
            let key = (color, (width * 10.0) as u32);
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => {
                    g.1.push(' ');
                    g.1.push_str(path);
                }
                None => groups.push((key, path.to_string())),
            }
        };
        if let Some(s) = strokes {
            let step = if view.metres_per_pixel() > 12.0 { 2.0 } else { 1.5 };
            // With a stop tapped, the other lines fade so its routes stand out.
            let fade = |c: u32| if show_picked { (c & 0x00FF_FFFF) | 0x5500_0000 } else { c };
            for i in near(&s.grid, s.strokes.len(), view, margin) {
                let (pts, color, width) = &s.strokes[i as usize];
                add(&mut groups, fade(*color), *width, &view.path_within(pts, margin, step));
            }
        }
        if show_picked {
            let lines = if close { near(&self.grid, self.lines.len(), view, margin) } else { (0..self.lines.len() as u32).collect() };
            let paths: Vec<String> = lines
                .into_iter()
                .filter(|&i| self.lines[i as usize].1.iter().any(|r| picked.contains(r)))
                .map(|i| view.path_within(&self.lines[i as usize].0, margin, 1.0))
                .collect();
            for p in &paths {
                add(&mut groups, 0xFFFF_FFFF, 8.0, p);
            }
            for p in &paths {
                add(&mut groups, PICKED, 4.5, p);
            }
        }
        groups.into_iter().map(|((color, w), path)| BusPath { color, width: w as f64 / 10.0, path }).collect()
    }
}

/// Items of a grid near the screen, in the order they were made.
fn near(grid: &HashMap<(i64, i64), Vec<u32>>, count: usize, view: &View, margin: f64) -> Vec<u32> {
    let a = view.unproject(-margin, view.height + margin);
    let b = view.unproject(view.width + margin, -margin);
    let (c0, c1) = (cell(LatLon::new(a.lat, a.lon)), cell(LatLon::new(b.lat, b.lon)));
    if (c1.0 - c0.0 + 1) * (c1.1 - c0.1 + 1) > 40_000 {
        return (0..count as u32).collect();
    }
    let mut out: Vec<u32> = Vec::new();
    for x in c0.0..=c1.0 {
        for y in c0.1..=c1.1 {
            if let Some(v) = grid.get(&(x, y)) {
                out.extend_from_slice(v);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Route numbers in number order ("12" before "200"), then by text.
fn route_order(a: &str, b: &str) -> std::cmp::Ordering {
    let num = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok();
    match (num(a), num(b)) {
        (Some(x), Some(y)) if x != y => x.cmp(&y),
        _ => a.cmp(b),
    }
}

fn cell(p: LatLon) -> (i64, i64) {
    let (x, y) = geo::xy(p);
    ((x / CELL_M).floor() as i64, (y / CELL_M).floor() as i64)
}

/// The colour and width of a line with these routes.
fn look(style: BusStyle, routes: &[u16]) -> (u32, f64) {
    match style {
        BusStyle::BusierDarker => match routes.len() {
            0 | 1 => (0xFFF2_8B82, 3.0),
            2 => (0xFFE5_3935, 4.0),
            3 | 4 => (0xFFB7_1C1C, 5.0),
            _ => (0xFF6D_0000, 6.0),
        },
        _ => match routes {
            [r] => (SHADES[*r as usize % SHADES.len()], 3.5),
            _ => (SHARED, 5.0),
        },
    }
}

/// The number a route is known by: its short name, or its long name when it has none.
pub fn route_name(r: &crate::gtfs::Route) -> &str {
    if r.short_name.trim().is_empty() {
        r.long_name.trim()
    } else {
        r.short_name.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (lat, lon) that is `east` and `north` metres from a point in Melbourne.
    fn at(east: f64, north: f64) -> (f64, f64) {
        let kx = geo::m_per_deg_lon(geo::MELBOURNE_LAT);
        (-37.8 + north / geo::M_PER_DEG_LAT, 145.0 + east / kx)
    }

    #[test]
    fn routes_on_the_same_road_merge_into_one_line() {
        let mut b = Builder::new();
        // Route 200 runs east 1 km; route 207 runs the same road 4 m off (the other side),
        // then turns north at 600 m.
        b.add_shape("200", &[at(0.0, 0.0), at(1000.0, 0.0)]);
        b.add_shape("207", &[at(0.0, 4.0), at(600.0, 4.0), at(600.0, 800.0)]);
        // The way back on 200: the same road, reversed.
        b.add_shape("200", &[at(1000.0, -3.0), at(0.0, -3.0)]);
        let lines = b.finish();
        assert_eq!(lines.names, vec!["200", "207"]);
        // One shared stretch, 200 alone after the turn, 207 alone going north.
        let mut kinds: Vec<Vec<u16>> = lines.lines.iter().map(|l| l.routes.clone()).collect();
        kinds.sort();
        assert_eq!(kinds, vec![vec![0], vec![0, 1], vec![1]], "{lines:?}");
        let shared = lines.lines.iter().find(|l| l.routes == vec![0, 1]).unwrap();
        // Straight, so simplified to its two ends, about 600 m apart.
        assert_eq!(shared.points.len(), 2);
        let len = geo::metres(LatLon::new(shared.points[0].0, shared.points[0].1), LatLon::new(shared.points[1].0, shared.points[1].1));
        assert!((len - 600.0).abs() < 30.0, "{len}");
    }

    #[test]
    fn roads_apart_stay_apart_and_copies_count_once() {
        let mut b = Builder::new();
        b.add_shape("1", &[at(0.0, 0.0), at(500.0, 0.0)]);
        b.add_shape("1", &[at(0.0, 0.0), at(500.0, 0.0)]);
        b.add_shape("2", &[at(0.0, 100.0), at(500.0, 100.0)]);
        let lines = b.finish();
        assert_eq!(lines.lines.len(), 2);
        assert!(lines.lines.iter().all(|l| l.routes.len() == 1));
    }

    #[test]
    fn absorb_renumbers_routes() {
        let mut a = BusLines { names: vec!["5".into()], lines: vec![BusLine { points: vec![at(0.0, 0.0), at(10.0, 0.0)], routes: vec![0] }] };
        let b = BusLines {
            names: vec!["9".into(), "5".into()],
            lines: vec![BusLine { points: vec![at(0.0, 50.0), at(10.0, 50.0)], routes: vec![0, 1] }],
        };
        a.absorb(b);
        assert_eq!(a.names, vec!["5", "9"]);
        assert_eq!(a.lines[1].routes, vec![0, 1]);
    }

    #[test]
    fn paths_follow_the_style_and_zoom() {
        let mut b = Builder::new();
        b.add_shape("200", &[at(0.0, 0.0), at(1000.0, 0.0)]);
        b.add_shape("207", &[at(0.0, 0.0), at(600.0, 0.0), at(600.0, 800.0)]);
        let map = BusMap::new(&b.finish());
        let mut view = View::new(400.0, 800.0);
        let c = at(500.0, 200.0);
        view.centre_on(LatLon::new(c.0, c.1), 5.0);
        let shades = map.paths(&view, BusStyle::RouteShades, &[]);
        assert!(shades.iter().any(|p| p.color == SHARED));
        assert!(shades.iter().all(|p| !p.path.is_empty()));
        let busier = map.paths(&view, BusStyle::BusierDarker, &[]);
        assert!(busier.iter().any(|p| p.color == 0xFFE5_3935 && p.width == 4.0));
        assert!(map.paths(&view, BusStyle::Off, &[0]).is_empty());
        assert!(map.paths(&view, BusStyle::TappedStop, &[]).is_empty());
        // Only route 207 (index 1): a white edge and the red line over it.
        let picked = map.paths(&view, BusStyle::TappedStop, &[1]);
        assert_eq!(picked.iter().map(|p| p.color).collect::<Vec<_>>(), vec![0xFFFF_FFFF, PICKED]);
        // Zoomed far out, only a tapped stop's routes show.
        view.centre_on(LatLon::new(c.0, c.1), 80.0);
        assert!(map.paths(&view, BusStyle::RouteShades, &[]).is_empty());
        assert_eq!(map.paths(&view, BusStyle::RouteShades, &[0]).len(), 2);
    }

    #[test]
    fn route_numbers_read_in_order() {
        let mut v = vec!["302", "12", "200", "601A", "6"];
        v.sort_by(|a, b| route_order(a, b));
        assert_eq!(v, vec!["6", "12", "200", "302", "601A"]);
        assert_eq!(BusStyle::from_key("busier"), Some(BusStyle::BusierDarker));
    }
}
