//! Train, tram and bus routes for the map. Each part of the timetable's shapes.txt gives
//! its routes' paths; routes that run along the same track or road are merged into one
//! line, which knows every route on it, so the map can draw one clean line per road instead
//! of a tangle of overlapping routes. Built once when the timetable is read and kept in the
//! timetable cache.
//!
//! How roads are merged: every shape is walked in steps of [STEP_M], and each step is
//! snapped to the nearest road point already made within [SNAP_M] (or makes a new one).
//! Two routes on the same road therefore pass the same points, and the bit of road between
//! two points is shared. Stretches between junctions with the same routes on them are then
//! joined into one line and simplified.

use crate::geo;
use crate::gtfs::Mode;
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
pub struct RouteLines {
    /// Route numbers ("200", "907"), in the order [RouteLine::routes] counts them.
    pub names: Vec<String>,
    pub lines: Vec<RouteLine>,
}

/// A stretch of road and the routes that run along it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteLine {
    /// (lat, lon) pairs.
    pub points: Vec<(f64, f64)>,
    /// Indexes into [RouteLines::names], sorted.
    pub routes: Vec<u16>,
}

impl RouteLines {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Adds another feed part's bus lines (route numbers already here are reused).
    pub fn absorb(&mut self, other: RouteLines) {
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

/// A ferry shape's long straight step kept back: route, from (x, y), to (x, y).
type HeldStep = (u16, (f64, f64), (f64, f64));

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
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

type QuickMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<Quick>>;

/// Builds [RouteLines] from shapes, one at a time.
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
    /// A jump between two shape points longer than this is a gap in the shape, not a road.
    max_jump_m: f64,
    /// Ferries: a long straight step in a shape is kept back, and dropped at the end if other
    /// shapes already give a way between its ends that's at most twice as long. Some
    /// timetables' ferry shapes cut a headland in one straight step where others go round it.
    prefer_detailed: bool,
    /// Those steps kept back: route, from (x, y), to (x, y).
    held: Vec<HeldStep>,
}

/// A step longer than this in a ferry shape is checked against the other shapes.
const LONG_STEP_M: f64 = 250.0;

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
            max_jump_m: 2000.0,
            prefer_detailed: false,
            held: Vec::new(),
        }
    }

    /// For ferries: see [Builder::prefer_detailed].
    pub fn prefer_detailed(mut self) -> Builder {
        self.prefer_detailed = true;
        self
    }

    /// For trains and ferries: country railways and open water run straight for many
    /// kilometres between shape points, so only a jump of more than 30 km is a gap.
    pub fn long_straights(mut self) -> Builder {
        self.max_jump_m = 30_000.0;
        self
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
        for w in xy.windows(2) {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            let len = (x1 - x0).hypot(y1 - y0);
            // A long jump is a gap in the shape, not a road (2 km; 30 km for trains and ferries).
            if len > self.max_jump_m {
                prev = None;
                continue;
            }
            if self.prefer_detailed && len > LONG_STEP_M {
                self.held.push((r, (x0, y0), (x1, y1)));
                prev = None;
                continue;
            }
            prev = Some(self.add_step(r, (x0, y0), (x1, y1), prev));
        }
    }

    /// Walks one step of a shape onto the road points, from `prev` (the point its last step
    /// ended on, if any). The point it ends on.
    fn add_step(&mut self, r: u16, (x0, y0): (f64, f64), (x1, y1): (f64, f64), mut prev: Option<u32>) -> u32 {
        let len = (x1 - x0).hypot(y1 - y0);
        let n = (len / STEP_M).ceil().max(1.0) as usize;
        let start = if prev.is_none() { 0 } else { 1 };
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
        prev.unwrap_or(0)
    }

    /// The road point within [SNAP_M] of (x, y), without making one.
    fn find(&self, x: f64, y: f64) -> Option<u32> {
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
        best.map(|b| b.0)
    }

    /// Adds the long steps held back, except those the other shapes already go round.
    fn settle_held(&mut self) {
        let held = std::mem::take(&mut self.held);
        if held.is_empty() {
            return;
        }
        let mut adj: Vec<Vec<(u32, f64)>> = vec![Vec::new(); self.nodes.len()];
        for &(a, b) in self.edges.keys() {
            let (pa, pb) = (self.nodes[a as usize], self.nodes[b as usize]);
            let d = (pa.0 - pb.0).hypot(pa.1 - pb.1);
            adj[a as usize].push((b, d));
            adj[b as usize].push((a, d));
        }
        for (r, a, b) in held {
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            let way = match (self.find(a.0, a.1), self.find(b.0, b.1)) {
                (Some(from), Some(to)) => within(&adj, from, to, 2.0 * len + 100.0),
                _ => None,
            };
            match way {
                // The route runs that way round, with the others.
                Some(path) => {
                    for w in path.windows(2) {
                        let key = if w[0] < w[1] { (w[0], w[1]) } else { (w[1], w[0]) };
                        let routes = self.edges.entry(key).or_default();
                        if !routes.contains(&r) {
                            routes.push(r);
                        }
                    }
                }
                None => {
                    let from = self.find(a.0, a.1);
                    self.add_step(r, a, b, from);
                }
            }
        }
    }

    /// Joins the bits of road into lines: a line runs on through a point where exactly two
    /// bits meet and both have the same routes.
    pub fn finish(mut self) -> RouteLines {
        self.settle_held();
        let mut edges: Vec<((u32, u32), Vec<u16>)> = self
            .edges
            .into_iter()
            .map(|(k, mut v)| {
                v.sort_unstable();
                (k, v)
            })
            .collect();
        edges.sort_by_key(|e| e.0);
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
            lines.push(RouteLine { points: simplify(&pts, SIMPLIFY_M), routes: edges[start as usize].1.clone() });
        }
        RouteLines { names: self.names, lines }
    }
}

/// The shortest way from `from` to `to` along `adj` (its points in order), if there's one of
/// at most `limit` metres.
fn within(adj: &[Vec<(u32, f64)>], from: u32, to: u32, limit: f64) -> Option<Vec<u32>> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut best: HashMap<u32, f64> = HashMap::new();
    let mut came: HashMap<u32, u32> = HashMap::new();
    let mut heap = BinaryHeap::new();
    heap.push(Reverse(((0.0f64 * 1000.0) as u64, from)));
    best.insert(from, 0.0);
    while let Some(Reverse((dmm, n))) = heap.pop() {
        let d = dmm as f64 / 1000.0;
        if n == to {
            let mut path = vec![to];
            while let Some(&p) = came.get(path.last().unwrap()) {
                path.push(p);
            }
            path.reverse();
            return Some(path);
        }
        if d > best.get(&n).copied().unwrap_or(f64::INFINITY) + 1e-6 {
            continue;
        }
        // Points made after `adj` was (by steps added since) have no ways yet.
        for &(m, w) in adj.get(n as usize).map(Vec::as_slice).unwrap_or(&[]) {
            let nd = d + w;
            if nd <= limit && nd < best.get(&m).copied().unwrap_or(f64::INFINITY) {
                best.insert(m, nd);
                came.insert(m, n);
                heap.push(Reverse(((nd * 1000.0) as u64, m)));
            }
        }
    }
    None
}

/// How route lines look on the map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineStyle {
    /// Each route in its own shade of the mode's colour; a deeper line where routes share.
    #[default]
    RouteShades,
    /// One line per road or track, deeper and a little wider the more routes share it.
    BusierDarker,
    /// Only the routes of a tapped stop.
    TappedStop,
}

impl LineStyle {
    /// In the order the Settings tab lists them.
    pub const CHOICES: [LineStyle; 3] = [LineStyle::RouteShades, LineStyle::BusierDarker, LineStyle::TappedStop];

    pub fn label(self) -> &'static str {
        match self {
            LineStyle::RouteShades => "A shade for each route",
            LineStyle::BusierDarker => "Deeper where more routes run",
            LineStyle::TappedStop => "Only the routes of a tapped stop",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            LineStyle::RouteShades => "shades",
            LineStyle::BusierDarker => "busier",
            LineStyle::TappedStop => "tapped",
        }
    }

    pub fn from_key(k: &str) -> Option<LineStyle> {
        LineStyle::CHOICES.into_iter().find(|s| s.key() == k)
    }
}

/// A mode's colours on the map: light, thin lines in the colour of its stops (trains blue,
/// trams green, buses red), so they show where routes go without covering the street map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Single routes' shades, by route number.
    pub shades: [u32; 4],
    /// Where routes share, in [LineStyle::RouteShades].
    pub shared: u32,
    /// One route, two, three or four, five or more, in [LineStyle::BusierDarker].
    pub busier: [u32; 4],
    /// A tapped stop's routes, drawn over the rest on a white edge.
    pub picked: u32,
    /// Lines show once a map pixel is under this many metres: when the mode's stops do.
    pub below_m_per_px: f64,
}

impl Palette {
    pub fn of(mode: Mode) -> Palette {
        match mode {
            Mode::Train => Palette {
                shades: [0xFF8F_B9E6, 0xFF74_A6DE, 0xFFA6_C6EC, 0xFF80_AEE2],
                shared: 0xFF56_8FD2,
                busier: [0xFFA6_C6EC, 0xFF80_AEE2, 0xFF5E_95D6, 0xFF3F_7AC0],
                picked: 0xFF0D_47A1,
                below_m_per_px: f64::INFINITY,
            },
            Mode::Tram => Palette {
                shades: [0xFFA5_D488, 0xFF8C_C56C, 0xFFB7_DC9E, 0xFF97_CB78],
                shared: 0xFF72_B048,
                busier: [0xFFB7_DC9E, 0xFF97_CB78, 0xFF7A_B556, 0xFF5E_9C38],
                picked: 0xFF2E_7D32,
                below_m_per_px: crate::stops::TRAM_STOPS_BELOW_M_PER_PX,
            },
            Mode::Bus => Palette {
                shades: [0xFFF6_A5A5, 0xFFF2_8B82, 0xFFF8_B4A6, 0xFFEE_9090],
                shared: 0xFFE5_7373,
                busier: [0xFFF8_B4B4, 0xFFF2_8B82, 0xFFE5_6B6B, 0xFFD0_4E4E],
                picked: 0xFFD5_0000,
                below_m_per_px: crate::stops::BUS_STOPS_BELOW_M_PER_PX,
            },
            // Ferry routes are few and far apart, so they show at any zoom, like trains.
            Mode::Ferry => Palette {
                shades: [0xFF7F_CFCB, 0xFF5F_C1BC, 0xFF96_D8D4, 0xFF6C_C7C2],
                shared: 0xFF3A_ACA6,
                busier: [0xFF96_D8D4, 0xFF6C_C7C2, 0xFF3A_ACA6, 0xFF1E_8C86],
                picked: 0xFF00_6D68,
                below_m_per_px: f64::INFINITY,
            },
        }
    }
}

/// One path to draw: ARGB colour, width in pixels and SVG path data.
#[derive(Clone, Debug, PartialEq)]
pub struct LinePath {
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
    fn new(lines: &[(Vec<LatLon>, Vec<u16>)], style: LineStyle, pal: &Palette) -> Strokes {
        let key = |i: usize| look(style, pal, &lines[i].1);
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

/// One mode's lines ready for the map: which are on screen, and which routes stop where.
pub struct LineMap {
    mode: Mode,
    palette: Palette,
    /// The stretches between junctions and their routes, for a tapped stop's routes.
    lines: Vec<(Vec<LatLon>, Vec<u16>)>,
    grid: HashMap<(i64, i64), Vec<u32>>,
    names: Vec<String>,
    shades: Strokes,
    busier: Strokes,
    /// Routes at each stop, by the feed's stop id.
    stop_routes: HashMap<String, Vec<u16>>,
    /// The stops each route calls at, by the feed's stop id.
    route_stops: Vec<Vec<String>>,
    /// Each route's colour on the network map (ARGB): the feed's own route colours when it
    /// gives the mode's routes different ones, otherwise one from [NETWORK_COLOURS] each.
    colours: Vec<u32>,
}

/// Colours for a network map's routes when the timetable gives them all the same colour (or
/// none): distinct from each other, and dark enough to see on a light page and light enough
/// on a dark one.
pub const NETWORK_COLOURS: [u32; 12] = [
    0xFFE6_194B, 0xFF2E_9E44, 0xFF43_63D8, 0xFFF5_8231, 0xFF91_1EB4, 0xFF0F_A3B1,
    0xFFD6_338A, 0xFF9A_6324, 0xFF46_9990, 0xFF8B_8B00, 0xFF6A_5ACD, 0xFFC0_392B,
];

/// More routes than this on one stretch draw as one wide grey band on the network map, not a
/// line each.
pub const NETWORK_MAX_SIDE_BY_SIDE: usize = 5;

/// The network map shows each route in its own colour, side by side, once a map pixel is
/// under this many metres; further out each road shows once, by how many routes run on it.
/// Buses: about 4 km across a phone, where a suburb's routes can still be told apart.
pub fn network_side_by_side_below(mode: Mode) -> f64 {
    match mode {
        Mode::Bus => 10.0,
        Mode::Tram => 40.0,
        Mode::Train | Mode::Ferry => f64::INFINITY,
    }
}

/// Grey for a stretch with more routes than [NETWORK_MAX_SIDE_BY_SIDE].
pub const NETWORK_MANY: u32 = 0xFF80_8890;

/// Colours for `names` from the feed's route colours (`given`, by name), or from
/// [NETWORK_COLOURS] when the feed doesn't tell the routes apart by colour.
pub fn network_colours(names: &[String], given: &HashMap<String, u32>) -> Vec<u32> {
    let usable = |c: u32| {
        // Too pale (white, cream) or too dark (black) to read on one of the pages.
        let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        let l = (r * 299 + g * 587 + b * 114) / 1000;
        (35..=215).contains(&l)
    };
    let mut distinct: Vec<u32> = names.iter().filter_map(|n| given.get(n).copied()).filter(|&c| usable(c)).collect();
    distinct.sort_unstable();
    distinct.dedup();
    let own = distinct.len() >= 2;
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by(|&x, &y| route_order(&names[x], &names[y]));
    let mut out = vec![0u32; names.len()];
    for (k, &i) in order.iter().enumerate() {
        out[i] = match given.get(&names[i]) {
            Some(&c) if own && usable(c) => c | 0xFF00_0000,
            _ => NETWORK_COLOURS[k % NETWORK_COLOURS.len()],
        };
    }
    out
}

impl LineMap {
    /// From the feed's lines for `mode`, with the routes that call at each stop.
    pub fn from_feed(feed: &crate::Feed, mode: Mode) -> LineMap {
        let b = feed.lines(mode);
        let mut map = LineMap::new(b, mode);
        if b.is_empty() {
            return map;
        }
        // Which route numbers call at each stop; route ids that share a number count once.
        let index: HashMap<&str, u16> = b.names.iter().enumerate().map(|(i, n)| (n.as_str(), i as u16)).collect();
        let mut given: HashMap<String, u32> = HashMap::new();
        for r in feed.routes.iter().filter(|r| r.mode == mode) {
            if let Some(c) = r.color {
                given.entry(route_name(r).to_string()).or_insert(c);
            }
        }
        map.colours = network_colours(&b.names, &given);
        let route_no: Vec<Option<u16>> = feed
            .routes
            .iter()
            .map(|r| (r.mode == mode).then(|| index.get(route_name(r)).copied()).flatten())
            .collect();
        let mut at: Vec<Vec<u16>> = vec![Vec::new(); feed.stops.len()];
        for (t, trip) in feed.trips.iter().enumerate() {
            let Some(r) = route_no[trip.route as usize] else { continue };
            for st in feed.stop_times.iter(t) {
                let v = &mut at[feed.station_of(st.stop) as usize];
                if !v.contains(&r) {
                    v.push(r);
                }
            }
        }
        for (i, mut v) in at.into_iter().enumerate() {
            if !v.is_empty() {
                v.sort_by(|&x, &y| route_order(&b.names[x as usize], &b.names[y as usize]));
                for &r in &v {
                    map.route_stops[r as usize].push(feed.stops[i].id.clone());
                }
                map.stop_routes.insert(feed.stops[i].id.clone(), v);
            }
        }
        map
    }

    pub fn new(b: &RouteLines, mode: Mode) -> LineMap {
        let palette = Palette::of(mode);
        let lines: Vec<(Vec<LatLon>, Vec<u16>)> =
            b.lines.iter().map(|l| (l.points.iter().map(|p| LatLon::new(p.0, p.1)).collect(), l.routes.clone())).collect();
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, (pts, _)) in lines.iter().enumerate() {
            for c in cells_along(pts) {
                grid.entry(c).or_default().push(i as u32);
            }
        }
        let shades = Strokes::new(&lines, LineStyle::RouteShades, &palette);
        let busier = Strokes::new(&lines, LineStyle::BusierDarker, &palette);
        let route_stops = vec![Vec::new(); b.names.len()];
        let colours = network_colours(&b.names, &HashMap::new());
        LineMap { mode, palette, lines, grid, names: b.names.clone(), shades, busier, stop_routes: HashMap::new(), route_stops, colours }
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

    /// Every stop (the feed's id) that any of `routes` calls at.
    pub fn stops_on(&self, routes: &[u16]) -> Vec<&str> {
        let mut out: Vec<&str> = routes.iter().filter_map(|&r| self.route_stops.get(r as usize)).flatten().map(String::as_str).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Route names, like [LineMap::routes_text] gives them, for a list of routes.
    pub fn names_text(&self, routes: &[u16]) -> String {
        let mut sorted = routes.to_vec();
        sorted.sort_by(|&x, &y| route_order(self.name(x), self.name(y)));
        self.words(&sorted.iter().map(|&r| self.name(r)).collect::<Vec<_>>())
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// How many routes (by number) the mode has.
    pub fn route_count(&self) -> usize {
        self.names.len()
    }

    /// A route's colour on the network map.
    pub fn colour(&self, route: u16) -> u32 {
        self.colours.get(route as usize).copied().unwrap_or(NETWORK_MANY)
    }

    /// (south, west, north, east) to fit the network map to: around the middle of the
    /// network, where most routes run, wide enough for nine tenths of it. A state's long
    /// country lines (Sydney's reach Brisbane) would otherwise shrink the city to a dot.
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        // Each line's points, counted once for every route on it: busy track weighs more.
        let pts: Vec<(LatLon, f64)> = self.lines.iter().flat_map(|(pts, r)| pts.iter().map(move |p| (*p, r.len().max(1) as f64))).collect();
        if pts.is_empty() {
            return None;
        }
        let total: f64 = pts.iter().map(|p| p.1).sum();
        let weighted = |mut v: Vec<(f64, f64)>, q: f64| {
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut acc = 0.0;
            for (x, w) in &v {
                acc += w;
                if acc >= total * q {
                    return *x;
                }
            }
            v.last().map(|x| x.0).unwrap_or(0.0)
        };
        let lat = weighted(pts.iter().map(|(p, w)| (p.lat, *w)).collect(), 0.5);
        let lon = weighted(pts.iter().map(|(p, w)| (p.lon, *w)).collect(), 0.5);
        let mid = LatLon::new(lat, lon);
        let r = weighted(pts.iter().map(|(p, w)| (geo::metres(mid, *p), *w)).collect(), 0.9).max(500.0);
        let (dlat, dlon) = (r / geo::M_PER_DEG_LAT, r / geo::m_per_deg_lon(lat));
        Some((lat - dlat, lon - dlon, lat + dlat, lon + dlon))
    }

    /// The network map: every route in its own colour, side by side where routes share a
    /// track or road (up to [NETWORK_MAX_SIDE_BY_SIDE]; more show as one wide grey band).
    /// With `faded`, lighter, for a tapped stop's routes drawn over them.
    pub fn network_paths(&self, view: &View, faded: bool) -> Vec<LinePath> {
        let margin = view.width.max(view.height) / 2.0;
        let width = match self.mode {
            Mode::Train => 3.5,
            Mode::Tram | Mode::Ferry => 3.0,
            Mode::Bus => 2.5,
        };
        let step = if view.metres_per_pixel() > 30.0 { 3.0 } else { 1.5 };
        let fade = |c: u32| if faded { (c & 0x00FF_FFFF) | 0x5500_0000 } else { c };
        // Further out than this, a busy network's routes side by side are a tangle: each road
        // shows once, deeper and wider the more routes run on it, until a closer look.
        if view.metres_per_pixel() > network_side_by_side_below(self.mode) {
            return near(&self.busier.grid, self.busier.strokes.len(), view, margin)
                .into_iter()
                .map(|i| {
                    let (pts, color, w) = &self.busier.strokes[i as usize];
                    LinePath { color: fade(*color), width: *w, path: view.path_within(pts, margin, step) }
                })
                .filter(|p| !p.path.is_empty())
                .collect();
        }
        let mut groups: Vec<(u32, u32, String)> = Vec::new();
        let mut add = |color: u32, w: f64, path: String| {
            if path.is_empty() {
                return;
            }
            let key = (w * 10.0) as u32;
            match groups.iter_mut().find(|g| g.0 == color && g.1 == key) {
                Some(g) => {
                    g.2.push(' ');
                    g.2.push_str(&path);
                }
                None => groups.push((color, key, path)),
            }
        };
        for i in near(&self.grid, self.lines.len(), view, margin) {
            let (pts, routes) = &self.lines[i as usize];
            if pts.len() < 2 {
                continue;
            }
            if routes.len() > NETWORK_MAX_SIDE_BY_SIDE {
                add(fade(NETWORK_MANY), width * 2.2, view.path_within(pts, margin, step));
                continue;
            }
            let k = routes.len().max(1) as f64;
            for (j, &r) in routes.iter().enumerate() {
                let off = (j as f64 - (k - 1.0) / 2.0) * width;
                add(fade(self.colour(r)), width, offset_path(view, pts, off, margin, step));
            }
        }
        groups.into_iter().map(|(color, w, path)| LinePath { color, width: w as f64 / 10.0, path }).collect()
    }

    /// "Buses 200, 207 and 302", "Tram 19" or "Craigieburn and Upfield lines" for a stop, or
    /// "" if none stop there.
    pub fn routes_text(&self, stop: &str) -> String {
        let names: Vec<&str> = self.routes_at(stop).iter().map(|&r| self.name(r)).collect();
        self.words(&names)
    }

    fn words(&self, names: &[&str]) -> String {
        let list = match names.len() {
            0 => return String::new(),
            1 => names[0].to_string(),
            n => format!("{} and {}", names[..n - 1].join(", "), names[n - 1]),
        };
        let many = names.len() > 1;
        match self.mode {
            Mode::Bus => format!("{} {list}", if many { "Buses" } else { "Bus" }),
            Mode::Tram => format!("{} {list}", if many { "Trams" } else { "Tram" }),
            Mode::Ferry => format!("{} {list}", if many { "Ferries" } else { "Ferry" }),
            Mode::Train => format!("{list} {}", if many { "lines" } else { "line" }),
        }
    }

    /// What to draw in `style`, with the routes in `picked` (a tapped stop's) on top.
    pub fn paths(&self, view: &View, style: LineStyle, picked: &[u16]) -> Vec<LinePath> {
        let margin = view.width.max(view.height) / 2.0;
        let close = view.metres_per_pixel() < self.palette.below_m_per_px;
        let strokes = match style {
            LineStyle::RouteShades if close => Some(&self.shades),
            LineStyle::BusierDarker if close => Some(&self.busier),
            _ => None,
        };
        let show_picked = !picked.is_empty();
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
            let fade = |c: u32| if show_picked { (c & 0x00FF_FFFF) | 0x6600_0000 } else { c };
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
                add(&mut groups, 0xFFFF_FFFF, 6.0, p);
            }
            for p in &paths {
                add(&mut groups, self.palette.picked, 3.0, p);
            }
        }
        groups.into_iter().map(|((color, w), path)| LinePath { color, width: w as f64 / 10.0, path }).collect()
    }
}

/// SVG path data for `points` moved `offset` pixels to the right of the way they run (left
/// when negative), so routes sharing a track draw side by side. Parts far off the screen are
/// left out, and points closer than `min_step` pixels to the last one kept.
fn offset_path(view: &View, points: &[LatLon], offset: f64, margin: f64, min_step: f64) -> String {
    let pts: Vec<(f64, f64)> = points.iter().map(|p| view.project(*p)).collect();
    let n = pts.len();
    let inside = |p: (f64, f64)| p.0 >= -margin && p.1 >= -margin && p.0 <= view.width + margin && p.1 <= view.height + margin;
    // The unit normal of each segment (pointing right of the direction of travel, y down).
    let normal = |a: (f64, f64), b: (f64, f64)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx.hypot(dy);
        if len < 1e-9 { (0.0, 0.0) } else { (-dy / len, dx / len) }
    };
    let mut s = String::new();
    let mut pen_down = false;
    let mut last = (f64::NAN, f64::NAN);
    for i in 0..n {
        // Kept if it or a segment from it comes near the screen, so a long straight stretch
        // across the screen stays whole.
        let seg = |p: (f64, f64), q: (f64, f64)| {
            p.0.max(q.0) >= -margin && p.0.min(q.0) <= view.width + margin && p.1.max(q.1) >= -margin && p.1.min(q.1) <= view.height + margin
        };
        let near = inside(pts[i]) || (i > 0 && seg(pts[i - 1], pts[i])) || (i + 1 < n && seg(pts[i], pts[i + 1]));
        if !near {
            pen_down = false;
            continue;
        }
        let a = if i > 0 { normal(pts[i - 1], pts[i]) } else { normal(pts[i], pts[i + 1]) };
        let b = if i + 1 < n { normal(pts[i], pts[i + 1]) } else { a };
        // The corner's offset along the mean of the two normals, kept from spiking on sharp turns.
        let (mx, my) = (a.0 + b.0, a.1 + b.1);
        let ml = mx.hypot(my);
        let (ox, oy) = if ml < 1e-9 {
            (a.0 * offset, a.1 * offset)
        } else {
            let cos = ((mx / ml) * a.0 + (my / ml) * a.1).max(0.5);
            (mx / ml * offset / cos, my / ml * offset / cos)
        };
        let (x, y) = (pts[i].0 + ox, pts[i].1 + oy);
        if pen_down && i + 1 < n && (x - last.0).hypot(y - last.1) < min_step {
            continue;
        }
        s += if pen_down { " L " } else { " M " };
        s += &format!("{x:.1} {y:.1}");
        pen_down = true;
        last = (x, y);
    }
    s.trim_start().to_string()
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
fn look(style: LineStyle, pal: &Palette, routes: &[u16]) -> (u32, f64) {
    match style {
        LineStyle::BusierDarker => match routes.len() {
            0 | 1 => (pal.busier[0], 1.8),
            2 => (pal.busier[1], 2.2),
            3 | 4 => (pal.busier[2], 2.6),
            _ => (pal.busier[3], 3.0),
        },
        _ => match routes {
            [r] => (pal.shades[*r as usize % pal.shades.len()], 2.0),
            _ => (pal.shared, 2.8),
        },
    }
}

/// The number a route is known by: its short name, or its long name when it has none.
pub fn route_name(r: &crate::gtfs::Route) -> &str {
    if r.short_name.trim().is_empty() {
        r.long_name.trim().trim_end_matches(" Line").trim()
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
    fn a_ferry_shape_cutting_a_headland_follows_the_detailed_one() {
        // One shape goes round a headland in small steps; another cuts straight across it in
        // one 600 m step. A third crosses open water in one 600 m step, with nothing else there.
        let round: Vec<(f64, f64)> = (0..=30).map(|k| {
            let t = k as f64 / 30.0 * std::f64::consts::PI;
            at(300.0 - 300.0 * t.cos(), 250.0 * t.sin())
        }).collect();
        let mut b = Builder::new().long_straights().prefer_detailed();
        b.add_shape("F3", &round);
        b.add_shape("F7", &[at(-100.0, 0.0), at(0.0, 0.0), at(600.0, 0.0), at(700.0, 0.0)]);
        b.add_shape("F1", &[at(0.0, 2000.0), at(600.0, 2000.0)]);
        let lines = b.finish();
        let f7 = lines.names.iter().position(|n| n == "F7").unwrap() as u16;
        let f1 = lines.names.iter().position(|n| n == "F1").unwrap() as u16;
        // F7 runs round the headland with F3 (up its arc), with no long straight step across.
        let seg = |w: &[(f64, f64)]| geo::metres(LatLon::new(w[0].0, w[0].1), LatLon::new(w[1].0, w[1].1));
        let of = |r: u16| lines.lines.iter().filter(move |l| l.routes.contains(&r));
        assert!(of(f7).all(|l| l.points.windows(2).all(|w| seg(w) < 400.0)), "{lines:?}");
        assert!(of(f7).any(|l| l.points.iter().any(|p| p.0 > at(0.0, 150.0).0)), "{lines:?}");
        // The open-water crossing stays.
        assert!(lines.lines.iter().any(|l| l.routes == vec![f1]));
        // Long steps that only meet each other: points made while settling them are new.
        let mut b = Builder::new().long_straights().prefer_detailed();
        b.add_shape("A", &[at(0.0, 0.0), at(600.0, 0.0)]);
        b.add_shape("B", &[at(300.0, 0.0), at(300.0, 600.0)]);
        b.add_shape("C", &[at(300.0, 600.0), at(300.0, 0.0), at(900.0, 0.0)]);
        assert_eq!(b.finish().names.len(), 3);
    }

    #[test]
    fn long_straight_railways_stay_whole() {
        // A country railway with 5 km between shape points: a gap for a bus road, track for trains.
        let shape = [at(0.0, 0.0), at(5000.0, 0.0), at(10_000.0, 0.0)];
        let mut bus = Builder::new();
        bus.add_shape("1", &shape);
        assert!(bus.finish().lines.is_empty());
        let mut train = Builder::new().long_straights();
        train.add_shape("Ballarat", &shape);
        let lines = train.finish();
        let len: f64 = lines.lines.iter().flat_map(|l| l.points.windows(2)).map(|w| geo::metres(LatLon::new(w[0].0, w[0].1), LatLon::new(w[1].0, w[1].1))).sum();
        assert!((len - 10_000.0).abs() < 100.0, "{len}");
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
        let mut a = RouteLines { names: vec!["5".into()], lines: vec![RouteLine { points: vec![at(0.0, 0.0), at(10.0, 0.0)], routes: vec![0] }] };
        let b = RouteLines {
            names: vec!["9".into(), "5".into()],
            lines: vec![RouteLine { points: vec![at(0.0, 50.0), at(10.0, 50.0)], routes: vec![0, 1] }],
        };
        a.absorb(b);
        assert_eq!(a.names, vec!["5", "9"]);
        assert_eq!(a.lines[1].routes, vec![0, 1]);
    }

    #[test]
    fn network_map_draws_each_route_in_its_colour_side_by_side() {
        let mut b = Builder::new();
        b.add_shape("200", &[at(0.0, 0.0), at(1000.0, 0.0)]);
        b.add_shape("207", &[at(0.0, 0.0), at(600.0, 0.0), at(600.0, 800.0)]);
        let lines = b.finish();
        let map = LineMap::new(&lines, Mode::Bus);
        // No colours in the feed: one of the network colours each, different.
        assert_ne!(map.colour(0), map.colour(1));
        assert!(NETWORK_COLOURS.contains(&map.colour(0)) && NETWORK_COLOURS.contains(&map.colour(1)));
        let mut view = View::new(400.0, 800.0);
        let c = at(500.0, 200.0);
        view.centre_on(LatLon::new(c.0, c.1), 5.0);
        let paths = map.network_paths(&view, false);
        let of = |colour: u32| paths.iter().find(|p| p.color == colour).map(|p| p.path.clone()).unwrap_or_default();
        let (p200, p207) = (of(map.colour(0)), of(map.colour(1)));
        assert!(!p200.is_empty() && !p207.is_empty(), "{paths:?}");
        // Along the shared road the two routes are a line's width apart, not on top of each other.
        let first_y = |p: &str| p.split_whitespace().nth(2).and_then(|v| v.parse::<f64>().ok()).unwrap();
        assert!((first_y(&p200) - first_y(&p207)).abs() > 2.0, "{p200} / {p207}");
        // Further out, the buses' roads show once each, in the bus shades by how busy.
        let mut far = view;
        far.centre_on(LatLon::new(c.0, c.1), 50.0);
        let pal = Palette::of(Mode::Bus);
        let overview = map.network_paths(&far, false);
        assert!(!overview.is_empty() && overview.iter().all(|p| pal.busier.contains(&p.color)), "{overview:?}");
        // Faded for a tapped stop's routes on top.
        assert!(map.network_paths(&view, true).iter().all(|p| p.color >> 24 < 0xFF));
        // The map fits around every line.
        let (s0, w0, n0, e0) = map.bounds().unwrap();
        assert!(s0 < c.0 && n0 > c.0 && w0 < c.1 && e0 > c.1);
    }

    #[test]
    fn network_colours_are_the_feeds_when_it_tells_routes_apart() {
        let names: Vec<String> = ["Belgrave", "Lilydale", "Frankston"].iter().map(|s| s.to_string()).collect();
        let own: HashMap<String, u32> =
            [("Belgrave", 0xFF15_2C6B), ("Lilydale", 0xFF15_2C6B), ("Frankston", 0xFF02_8430)].iter().map(|(n, c)| (n.to_string(), *c)).collect();
        assert_eq!(network_colours(&names, &own), vec![0xFF15_2C6B, 0xFF15_2C6B, 0xFF02_8430]);
        // Every route the same colour (or white): the network colours instead, in route order.
        let same: HashMap<String, u32> = names.iter().map(|n| (n.clone(), 0xFFFF_8200)).collect();
        let c = network_colours(&names, &same);
        assert!(c.iter().all(|c| NETWORK_COLOURS.contains(c)));
        assert_eq!(c[0], NETWORK_COLOURS[0], "Belgrave first by name");
        let white: HashMap<String, u32> = [("Belgrave", 0xFFFF_FFFF), ("Frankston", 0xFFFF_FFFE)].iter().map(|(n, c)| (n.to_string(), *c)).collect();
        assert!(network_colours(&names, &white).iter().all(|c| NETWORK_COLOURS.contains(c)));
    }

    #[test]
    fn paths_follow_the_style_and_zoom() {
        let mut b = Builder::new();
        b.add_shape("200", &[at(0.0, 0.0), at(1000.0, 0.0)]);
        b.add_shape("207", &[at(0.0, 0.0), at(600.0, 0.0), at(600.0, 800.0)]);
        let lines = b.finish();
        let map = LineMap::new(&lines, Mode::Bus);
        let pal = Palette::of(Mode::Bus);
        let mut view = View::new(400.0, 800.0);
        let c = at(500.0, 200.0);
        view.centre_on(LatLon::new(c.0, c.1), 5.0);
        let shades = map.paths(&view, LineStyle::RouteShades, &[]);
        assert!(shades.iter().any(|p| p.color == pal.shared));
        assert!(shades.iter().all(|p| !p.path.is_empty() && p.width <= 3.0));
        let busier = map.paths(&view, LineStyle::BusierDarker, &[]);
        assert!(busier.iter().any(|p| p.color == pal.busier[1] && p.width == 2.2));
        assert!(map.paths(&view, LineStyle::TappedStop, &[]).is_empty());
        // Only route 207 (index 1): a white edge and the line over it.
        let picked = map.paths(&view, LineStyle::TappedStop, &[1]);
        assert_eq!(picked.iter().map(|p| p.color).collect::<Vec<_>>(), vec![0xFFFF_FFFF, pal.picked]);
        // Bus lines go once the bus stops do (zoomed out past 7 m a pixel), but a tapped
        // stop's routes stay.
        view.centre_on(LatLon::new(c.0, c.1), 10.0);
        assert!(map.paths(&view, LineStyle::RouteShades, &[]).is_empty());
        assert_eq!(map.paths(&view, LineStyle::RouteShades, &[0]).len(), 2);
        // Trains show at every zoom, as their stations do.
        let trains = LineMap::new(&lines, Mode::Train);
        view.centre_on(LatLon::new(c.0, c.1), 150.0);
        assert!(!trains.paths(&view, LineStyle::RouteShades, &[]).is_empty());
    }

    #[test]
    fn stops_know_their_routes_and_routes_their_stops() {
        use crate::gtfs::{Route, Stop, StopTime, Trip};
        let stop = |id: &str| Stop { id: id.into(), name: id.into(), parent: None, location_type: 0, lat: -37.8, lon: 145.0, platform: String::new() };
        let route = |id: &str, short: &str| Route { id: id.into(), short_name: short.into(), long_name: String::new(), color: None, mode: Mode::Bus };
        let trip = |route: u32| Trip { id: format!("t{route}"), route, service: 0, headsign: String::new() };
        let st = |stop: u32| StopTime { stop, arrival: 0, departure: 0 };
        let mut b = Builder::new();
        b.add_shape("200", &[at(0.0, 0.0), at(500.0, 0.0)]);
        b.add_shape("907", &[at(0.0, 300.0), at(500.0, 300.0)]);
        let feed = crate::Feed {
            stops: vec![stop("bus:a"), stop("bus:b"), stop("bus:c")],
            // Two route ids share the number 200.
            routes: vec![route("r1", "200"), route("r2", "907"), route("r3", "200")],
            trips: vec![trip(0), trip(1), trip(2)],
            stop_times: vec![vec![st(0), st(1)], vec![st(1), st(2)], vec![st(0), st(1)]].into(),
            bus_lines: b.finish(),
            ..Default::default()
        };
        let map = LineMap::from_feed(&feed, Mode::Bus);
        assert_eq!(map.routes_text("bus:b"), "Buses 200 and 907");
        assert_eq!(map.routes_text("bus:a"), "Bus 200");
        assert_eq!(map.routes_text("nowhere"), "");
        let at_a = map.routes_at("bus:a");
        assert_eq!(map.stops_on(&at_a), vec!["bus:a", "bus:b"]);
        assert_eq!(map.stops_on(&map.routes_at("bus:b")), vec!["bus:a", "bus:b", "bus:c"]);
        assert_eq!(map.names_text(&map.routes_at("bus:c")), "Bus 907");
        // The tram and train maps of a bus-only feed have nothing.
        assert!(LineMap::from_feed(&feed, Mode::Tram).routes_at("bus:a").is_empty());
    }

    #[test]
    fn route_numbers_read_in_order() {
        let mut v = vec!["302", "12", "200", "601A", "6"];
        v.sort_by(|a, b| route_order(a, b));
        assert_eq!(v, vec!["6", "12", "200", "302", "601A"]);
        assert_eq!(LineStyle::from_key("busier"), Some(LineStyle::BusierDarker));
        assert_eq!(LineStyle::from_key("off"), None);
    }
}
