//! The street map for walking: footpaths, streets, steps and paths from OpenStreetMap, made
//! into a small graph for one city (see `rust/streets` for how it is made), downloaded once
//! and kept on the phone. Walks between stops, and from a place to a stop, are timed along it
//! and drawn on the map along the way you'd actually walk, not as straight lines.
//!
//! The graph's nodes are junctions; each edge is the stretch of footpath or street between
//! two of them, with its length, what it is (steps, marked not for wheelchairs, ...) and the
//! points in between for drawing. Positions are kept as millionths of a degree (about 0.1 m).
//!
//! Map data © OpenStreetMap contributors, under the Open Database Licence (ODbL).

use crate::geo;
use crate::map::LatLon;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::io::{Read, Write};
use std::path::Path;

/// The city's street map in its folder.
pub const FILE_NAME: &str = "streets.zip";
/// The credit the app shows wherever it uses the street map.
pub const CREDIT: &str = "Walking routes: map data © OpenStreetMap contributors, ODbL";

/// Where each city's street map is published (by .github/workflows/streets.yml).
pub const RELEASE_BASE: &str = "https://github.com/RoguePilot-claude/Australian-Transport-Planner/releases/download/streets";

/// The address of `city_id`'s street map.
pub fn download_url(city_id: &str) -> String {
    format!("{RELEASE_BASE}/{city_id}.streets.zip")
}

/// A street map this old (days) is downloaded again when the timetable is; the workflow
/// makes new ones each month.
pub const REFRESH_DAYS: i64 = 35;

/// Walks between stops are worked out for stops at most this far apart in a straight line
/// (as the timetable's own walks), and kept when the street way is at most [WALK_LIMIT_M].
pub const WALK_RADIUS_M: f64 = 400.0;
pub const WALK_LIMIT_M: f64 = 1000.0;

/// Two points this close are taken to be across a road from each other (two stops either side,
/// often staggered along it,
/// a stop and a place opposite): you can cross straight over, though the map, drawing the
/// footpaths either side, only joins them at a corner far off. Their walk is never longer than
/// the straight-line guess (1.3 times the straight line).
pub const CROSS_M: f64 = 100.0;

/// The walk between two points `straight` metres apart that the street map makes `street`
/// metres: no longer than crossing straight over when they're across a road (see [CROSS_M]).
pub fn with_crossing(street: f64, straight: f64) -> f64 {
    if straight <= CROSS_M {
        street.min(straight * 1.3)
    } else {
        street
    }
}

/// Edge flags.
/// Steps (highway=steps).
pub const STEPS: u8 = 1;
/// Marked as not usable in a wheelchair (wheelchair=no), or a kerb, ramp or path too steep.
pub const NO_WHEELCHAIR: u8 = 2;
/// Marked as usable in a wheelchair (wheelchair=yes or designated).
pub const WHEELCHAIR_YES: u8 = 4;
/// Unpaved: gravel, dirt, grass, sand.
pub const ROUGH: u8 = 8;
/// Marked with an incline over 8%.
pub const STEEP: u8 = 16;
/// A street with traffic (a road, not a footpath or path): where a footpath beside it and
/// the road meet the same point, the road joins the two sides.
pub const ROAD: u8 = 32;
/// Not for walking (foot=no, or a road with no footpath): on the map only for bikes
/// (see [crate::bikes]). Walks never use it; street maps made before bikes have none.
pub const NO_FOOT: u8 = 64;
/// Flags a step-free walk avoids.
pub const NOT_STEP_FREE: u8 = STEPS | NO_WHEELCHAIR;

/// Walking pace along the streets, as for the timetable's own walks.
pub const WALK_M_PER_S: f64 = 1.2;

const VERSION: u32 = 1;
const ENTRY: &str = "streets.bin";
/// The bike layer, beside the walking map in the same zip (see [crate::bikes]); apps made
/// before it read only [ENTRY] and never see it.
const BIKE_ENTRY: &str = "bikes.bin";
/// Street and path names for spoken directions, beside the bike layer.
const NAME_ENTRY: &str = "names.bin";
const NONE: u32 = u32::MAX;
/// Grid cells for finding the street nearest a point: about 220 m north to south.
const CELL_DEG: f64 = 0.002;

/// One stretch of street as the maker hands it over: between junctions `a` and `b` (indexes
/// into the nodes), its length in decimetres along every point OpenStreetMap has, its flags,
/// and the points in between, simplified for drawing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawEdge {
    pub a: u32,
    pub b: u32,
    pub len_dm: u32,
    pub flags: u8,
    pub points: Vec<(i32, i32)>,
}

/// How the file stores it: each list as differences from the one before, which the varint
/// encoding writes in a byte or two, then the whole lot deflated in a zip.
#[derive(Serialize, Deserialize, Default)]
struct Packed {
    version: u32,
    city: String,
    osm_date: String,
    node_dlat: Vec<i32>,
    node_dlon: Vec<i32>,
    edge_da: Vec<u32>,
    edge_db: Vec<i32>,
    edge_len_dm: Vec<u32>,
    edge_flags: Vec<u8>,
    geom_count: Vec<u32>,
    geom_d: Vec<i32>,
}

fn options() -> impl bincode::Options {
    use bincode::Options;
    bincode::DefaultOptions::new().with_varint_encoding().with_limit(1 << 30)
}

/// A city's street map, ready to walk on.
#[derive(Clone, Debug, Default)]
pub struct Streets {
    /// The city id it was made for.
    pub city: String,
    /// The day of the OpenStreetMap data it was made from, YYYY-MM-DD.
    pub osm_date: String,
    pub(crate) lat: Vec<i32>,
    pub(crate) lon: Vec<i32>,
    pub(crate) ea: Vec<u32>,
    pub(crate) eb: Vec<u32>,
    pub(crate) len_dm: Vec<u32>,
    pub(crate) flags: Vec<u8>,
    /// Points of edge e are geom[geom_start[e]..geom_start[e + 1]].
    geom_start: Vec<u32>,
    geom: Vec<(i32, i32)>,
    /// Edges at node v are adj[adj_start[v]..adj_start[v + 1]].
    pub(crate) adj_start: Vec<u32>,
    pub(crate) adj: Vec<u32>,
    /// Edges passing through each grid cell: the cells' keys in order, and cell k's edges
    /// are grid_edges[grid_start[k]..grid_start[k + 1]].
    grid_keys: Vec<u64>,
    grid_start: Vec<u32>,
    grid_edges: Vec<u32>,
    /// The bike layer, when the file has one.
    pub(crate) bikes: Option<crate::bikes::BikeInfo>,
}

fn to_deg(v: i32) -> f64 {
    v as f64 / 1e6
}

/// Metres between two points given in millionths of a degree.
fn apart(a: (i32, i32), b: (i32, i32)) -> f64 {
    geo::metres(LatLon::new(to_deg(a.0), to_deg(a.1)), LatLon::new(to_deg(b.0), to_deg(b.1)))
}

fn cell_key(c: (i32, i32)) -> u64 {
    ((c.0 as u32 as u64) << 32) | c.1 as u32 as u64
}

fn cell_of(p: (i32, i32)) -> (i32, i32) {
    ((to_deg(p.0) / CELL_DEG).floor() as i32, (to_deg(p.1) / CELL_DEG).floor() as i32)
}

impl Streets {
    /// Made from the maker's junctions (lat, lon in millionths of a degree) and edges.
    pub fn from_parts(city: &str, osm_date: &str, nodes: &[(i32, i32)], edges: &[RawEdge]) -> Streets {
        let mut s = Streets { city: city.to_string(), osm_date: osm_date.to_string(), ..Default::default() };
        s.lat = nodes.iter().map(|n| n.0).collect();
        s.lon = nodes.iter().map(|n| n.1).collect();
        s.geom_start.push(0);
        for e in edges {
            s.ea.push(e.a);
            s.eb.push(e.b);
            s.len_dm.push(e.len_dm.max(1));
            s.flags.push(e.flags);
            s.geom.extend_from_slice(&e.points);
            s.geom_start.push(s.geom.len() as u32);
        }
        s.index();
        s
    }

    /// The adjacency lists and the grid, made after loading.
    fn index(&mut self) {
        let n = self.lat.len();
        let mut count = vec![0u32; n + 1];
        for e in 0..self.ea.len() {
            count[self.ea[e] as usize] += 1;
            count[self.eb[e] as usize] += 1;
        }
        let mut start = vec![0u32; n + 1];
        for v in 0..n {
            start[v + 1] = start[v] + count[v];
        }
        let mut fill = start.clone();
        let mut adj = vec![0u32; start[n] as usize];
        for e in 0..self.ea.len() {
            for v in [self.ea[e], self.eb[e]] {
                adj[fill[v as usize] as usize] = e as u32;
                fill[v as usize] += 1;
            }
        }
        self.adj_start = start;
        self.adj = adj;
        let mut grid: Vec<(u64, u32)> = Vec::new();
        for e in 0..self.ea.len() {
            let pts = self.edge_points(e as u32);
            let (mut lo, mut hi) = (cell_of(pts[0]), cell_of(pts[0]));
            for &p in &pts[1..] {
                let c = cell_of(p);
                lo = (lo.0.min(c.0), lo.1.min(c.1));
                hi = (hi.0.max(c.0), hi.1.max(c.1));
            }
            // A long straight edge across many cells is rare; it goes in each.
            for y in lo.0..=hi.0 {
                for x in lo.1..=hi.1 {
                    grid.push((cell_key((y, x)), e as u32));
                }
            }
        }
        grid.sort_unstable();
        self.grid_keys.clear();
        self.grid_start.clear();
        self.grid_edges = Vec::with_capacity(grid.len());
        for (k, e) in grid {
            if self.grid_keys.last() != Some(&k) {
                self.grid_keys.push(k);
                self.grid_start.push(self.grid_edges.len() as u32);
            }
            self.grid_edges.push(e);
        }
        self.grid_start.push(self.grid_edges.len() as u32);
    }

    fn cell_edges(&self, c: (i32, i32)) -> &[u32] {
        match self.grid_keys.binary_search(&cell_key(c)) {
            Ok(k) => &self.grid_edges[self.grid_start[k] as usize..self.grid_start[k + 1] as usize],
            Err(_) => &[],
        }
    }

    pub fn node_count(&self) -> usize {
        self.lat.len()
    }

    pub fn edge_count(&self) -> usize {
        self.ea.len()
    }

    /// Bytes it takes in memory, roughly.
    pub fn memory_bytes(&self) -> usize {
        self.lat.len() * 8
            + self.ea.len() * 17
            + self.geom_start.len() * 4
            + self.geom.len() * 8
            + self.adj_start.len() * 4
            + self.adj.len() * 4
            + self.grid_keys.len() * 12
            + self.grid_edges.len() * 4
            + self.bikes.as_ref().map_or(0, |b| b.memory_bytes())
    }

    /// The bike layer, if this street map has one (maps made from December 2026 on).
    pub fn bikes(&self) -> Option<&crate::bikes::BikeInfo> {
        self.bikes.as_ref()
    }

    /// Gives the map its bike layer (the maker's): one byte per edge in this map's order, and
    /// per node its height and flags.
    pub fn set_bikes(&mut self, b: crate::bikes::BikeInfo) {
        assert_eq!(b.edge.len(), self.ea.len(), "a bike byte for each edge");
        assert!(b.elev_dm.is_empty() || b.elev_dm.len() == self.lat.len(), "a height for each node, or none");
        assert_eq!(b.node.len(), self.lat.len(), "flags for each node");
        assert!(b.edge_name.is_empty() || b.edge_name.len() == self.ea.len(), "a name for each edge, or none");
        self.bikes = Some(b);
    }

    /// Its points, a to b.
    pub(crate) fn edge_points(&self, e: u32) -> Vec<(i32, i32)> {
        let e = e as usize;
        let mut v = Vec::with_capacity(2 + (self.geom_start[e + 1] - self.geom_start[e]) as usize);
        v.push((self.lat[self.ea[e] as usize], self.lon[self.ea[e] as usize]));
        v.extend_from_slice(&self.geom[self.geom_start[e] as usize..self.geom_start[e + 1] as usize]);
        v.push((self.lat[self.eb[e] as usize], self.lon[self.eb[e] as usize]));
        v
    }

    /// The bike paths (ways made for riding: separated tracks and shared paths) passing
    /// through the box from `south_west` to `north_east`, each as its points, for the map's
    /// Bikes layer. None when the map has no bike layer, or when the box covers more than
    /// `max_cells` cells of the street grid (about 220 m each): too far out to draw them all.
    pub fn bike_paths_in(&self, south_west: LatLon, north_east: LatLon, max_cells: usize) -> Option<Vec<Vec<LatLon>>> {
        let bikes = self.bikes.as_ref()?;
        let micro = |p: LatLon| ((p.lat * 1e6).round() as i32, (p.lon * 1e6).round() as i32);
        let (lo, hi) = (cell_of(micro(south_west)), cell_of(micro(north_east)));
        let rows = (hi.0 - lo.0 + 1).max(0) as usize;
        let cols = (hi.1 - lo.1 + 1).max(0) as usize;
        if rows.saturating_mul(cols) > max_cells {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for y in lo.0..=hi.0 {
            for x in lo.1..=hi.1 {
                for &e in self.cell_edges((y, x)) {
                    let path = bikes.edge.get(e as usize).is_some_and(|&b| crate::bikes::kind_of(b) == crate::bikes::KIND_PATH);
                    if path && seen.insert(e) {
                        out.push(self.edge_points(e).into_iter().map(|(a, b)| LatLon::new(to_deg(a), to_deg(b))).collect());
                    }
                }
            }
        }
        Some(out)
    }

    pub fn edge_flags(&self, e: u32) -> u8 {
        self.flags[e as usize]
    }

    /// Writes it as a zip holding one deflated file.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        use bincode::Options;
        let mut p = Packed { version: VERSION, city: self.city.clone(), osm_date: self.osm_date.clone(), ..Default::default() };
        let (mut la, mut lo) = (0i32, 0i32);
        for v in 0..self.lat.len() {
            p.node_dlat.push(self.lat[v] - la);
            p.node_dlon.push(self.lon[v] - lo);
            la = self.lat[v];
            lo = self.lon[v];
        }
        // Edges sorted by their first node, so it is stored as a difference.
        let mut order: Vec<usize> = (0..self.ea.len()).collect();
        order.sort_by_key(|&e| (self.ea[e], self.eb[e]));
        let mut prev_a = 0u32;
        for &e in &order {
            p.edge_da.push(self.ea[e] - prev_a);
            prev_a = self.ea[e];
            p.edge_db.push(self.eb[e] as i32 - self.ea[e] as i32);
            p.edge_len_dm.push(self.len_dm[e]);
            p.edge_flags.push(self.flags[e]);
            let pts = &self.geom[self.geom_start[e] as usize..self.geom_start[e + 1] as usize];
            p.geom_count.push(pts.len() as u32);
            let mut last = (self.lat[self.ea[e] as usize], self.lon[self.ea[e] as usize]);
            for &q in pts {
                p.geom_d.push(q.0 - last.0);
                p.geom_d.push(q.1 - last.1);
                last = q;
            }
        }
        let bytes = options().serialize(&p).map_err(std::io::Error::other)?;
        // The bike layer's edges in the same order as the file's.
        let bike_bytes = match &self.bikes {
            Some(b) => Some(b.packed(&order).map_err(std::io::Error::other)?),
            None => None,
        };
        let name_bytes = match self.bikes.as_ref().and_then(|b| b.packed_names(&order)) {
            Some(r) => Some(r.map_err(std::io::Error::other)?),
            None => None,
        };
        let tmp = path.with_extension("tmp");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&tmp)?);
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            zip.start_file(ENTRY, opts).map_err(std::io::Error::other)?;
            zip.write_all(&bytes)?;
            if let Some(bb) = bike_bytes {
                zip.start_file(BIKE_ENTRY, opts).map_err(std::io::Error::other)?;
                zip.write_all(&bb)?;
            }
            if let Some(nb) = name_bytes {
                zip.start_file(NAME_ENTRY, opts).map_err(std::io::Error::other)?;
                zip.write_all(&nb)?;
            }
            zip.finish().map_err(std::io::Error::other)?;
        }
        std::fs::rename(tmp, path)
    }

    /// Reads a street map file.
    pub fn read(path: &Path) -> Result<Streets, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        Streets::read_from(file)
    }

    pub fn read_from<R: Read + std::io::Seek>(reader: R) -> Result<Streets, String> {
        use bincode::Options;
        let mut zip = zip::ZipArchive::new(reader).map_err(|e| format!("not a street map: {e}"))?;
        let mut bytes = Vec::new();
        {
            let mut entry = zip.by_name(ENTRY).map_err(|e| format!("not a street map: {e}"))?;
            bytes.reserve(entry.size() as usize);
            entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        }
        // The bike layer: a damaged or newer one leaves walking as it is.
        let mut entry = |name: &str| -> Option<Vec<u8>> {
            zip.by_name(name).ok().and_then(|mut e| {
                let mut b = Vec::with_capacity(e.size() as usize);
                e.read_to_end(&mut b).ok().map(|_| b)
            })
        };
        let bike_bytes = entry(BIKE_ENTRY);
        let name_bytes = entry(NAME_ENTRY);
        let p: Packed = options().deserialize(&bytes).map_err(|e| format!("street map: {e}"))?;
        if p.version != VERSION {
            return Err(format!("street map version {} (this app reads {VERSION})", p.version));
        }
        let n = p.node_dlat.len();
        let m = p.edge_da.len();
        let lengths_ok = p.node_dlon.len() == n
            && p.edge_db.len() == m
            && p.edge_len_dm.len() == m
            && p.edge_flags.len() == m
            && p.geom_count.len() == m
            && p.geom_d.len() == 2 * p.geom_count.iter().map(|&c| c as usize).sum::<usize>();
        if !lengths_ok {
            return Err("street map is damaged".into());
        }
        let mut s = Streets { city: p.city, osm_date: p.osm_date, ..Default::default() };
        let (mut la, mut lo) = (0i32, 0i32);
        s.lat.reserve(n);
        s.lon.reserve(n);
        for v in 0..n {
            la = la.wrapping_add(p.node_dlat[v]);
            lo = lo.wrapping_add(p.node_dlon[v]);
            s.lat.push(la);
            s.lon.push(lo);
        }
        let mut a = 0u32;
        let mut g = 0usize;
        s.geom_start.push(0);
        for e in 0..m {
            a = a.wrapping_add(p.edge_da[e]);
            let b = a as i64 + p.edge_db[e] as i64;
            if a as usize >= n || b < 0 || b as usize >= n {
                return Err("street map is damaged".into());
            }
            s.ea.push(a);
            s.eb.push(b as u32);
            s.len_dm.push(p.edge_len_dm[e].max(1));
            s.flags.push(p.edge_flags[e]);
            let mut last = (s.lat[a as usize], s.lon[a as usize]);
            for _ in 0..p.geom_count[e] {
                last = (last.0.wrapping_add(p.geom_d[g]), last.1.wrapping_add(p.geom_d[g + 1]));
                g += 2;
                s.geom.push(last);
            }
            s.geom_start.push(s.geom.len() as u32);
        }
        s.index();
        s.bikes = bike_bytes.and_then(|b| crate::bikes::BikeInfo::unpacked(&b, n, m).ok());
        if let (Some(b), Some(nb)) = (s.bikes.as_mut(), name_bytes) {
            // Names that don't fit are left out; routes work without them.
            let _ = b.add_names(&nb);
        }
        Ok(s)
    }

    /// The street nearest `p`, within `max_m` metres: for a step-free walk, one a wheelchair
    /// can use.
    pub fn snap(&self, p: LatLon, max_m: f64, step_free: bool) -> Option<Snap> {
        self.snap_where(p, max_m, |f| f & NO_FOOT == 0 && !(step_free && f & NOT_STEP_FREE != 0))
    }

    /// The nearest edge of any kind within `max_m`, bike-only ones too.
    /// The name of the nearest named street or path within `max_m` of `p`, for a spot tapped
    /// on the map ("Near Smith Street").
    pub fn name_near(&self, p: LatLon, max_m: f64) -> Option<String> {
        let info = self.bikes.as_ref()?;
        let snap = self.snap_any(p, max_m, |e| info.name(e).is_some())?;
        info.name(snap.edge).and_then(crate::guidance::tidy_name)
    }

    pub(crate) fn snap_any(&self, p: LatLon, max_m: f64, keep: impl Fn(u32) -> bool) -> Option<Snap> {
        self.snap_edge_where(p, max_m, keep)
    }

    /// Where `p` meets the street map: the nearest street or path within `max_m`, and, when
    /// that's a footpath beside a road, the road itself too. Two stops on either side of a
    /// road often sit on footpaths OpenStreetMap only joins at a corner far off; the road
    /// between them joins them, and a search from both finds the way across.
    pub fn snaps(&self, p: LatLon, max_m: f64, step_free: bool) -> Vec<Snap> {
        let ok = |f: u8| f & NO_FOOT == 0 && !(step_free && f & NOT_STEP_FREE != 0);
        let Some(near) = self.snap_where(p, max_m, ok) else { return Vec::new() };
        let mut out = vec![near];
        if self.flags[near.edge as usize] & ROAD == 0 {
            let reach = (near.off_dm as f64 / 10.0 + 40.0).min(max_m);
            if let Some(road) = self.snap_where(p, reach, |f| ok(f) && f & ROAD != 0) {
                out.push(road);
            }
        }
        out
    }

    fn snap_where(&self, p: LatLon, max_m: f64, keep: impl Fn(u8) -> bool) -> Option<Snap> {
        self.snap_edge_where(p, max_m, |e| keep(self.flags[e as usize]))
    }

    fn snap_edge_where(&self, p: LatLon, max_m: f64, keep: impl Fn(u32) -> bool) -> Option<Snap> {
        if self.ea.is_empty() || p.lat.is_nan() || p.lon.is_nan() {
            return None;
        }
        let q = ((p.lat * 1e6).round() as i32, (p.lon * 1e6).round() as i32);
        let kx = geo::m_per_deg_lon(p.lat) / 1e6;
        let ky = geo::M_PER_DEG_LAT / 1e6;
        let reach_y = (max_m / geo::M_PER_DEG_LAT / CELL_DEG).ceil() as i32;
        let reach_x = (max_m / geo::m_per_deg_lon(p.lat) / CELL_DEG).ceil() as i32;
        let c = cell_of(q);
        let mut best: Option<(f64, u32, f64)> = None; // (distance, edge, along in metres of polyline)
        let mut seen: Vec<u32> = Vec::new();
        for y in c.0 - reach_y..=c.0 + reach_y {
            for x in c.1 - reach_x..=c.1 + reach_x {
                for &e in self.cell_edges((y, x)) {
                    if !keep(e) || seen.contains(&e) {
                        continue;
                    }
                    seen.push(e);
                    let pts = self.edge_points(e);
                    let mut walked = 0.0;
                    for w in pts.windows(2) {
                        // Flat metres around q.
                        let (ax, ay) = ((w[0].1 - q.1) as f64 * kx, (w[0].0 - q.0) as f64 * ky);
                        let (bx, by) = ((w[1].1 - q.1) as f64 * kx, (w[1].0 - q.0) as f64 * ky);
                        let (dx, dy) = (bx - ax, by - ay);
                        let seg = dx.hypot(dy);
                        let t = if seg > 0.0 { (-(ax * dx + ay * dy) / (seg * seg)).clamp(0.0, 1.0) } else { 0.0 };
                        let d = (ax + t * dx).hypot(ay + t * dy);
                        if d <= max_m && best.is_none_or(|b| d < b.0) {
                            best = Some((d, e, walked + t * seg));
                        }
                        walked += seg;
                    }
                }
            }
        }
        let (d, e, along) = best?;
        // Along the drawn points, scaled to the edge's real length.
        let drawn = self.drawn_length(e);
        let len = self.len_dm[e as usize];
        let along_dm = if drawn > 0.0 { ((along / drawn) * len as f64).round() as u32 } else { 0 }.min(len);
        // Where on the edge: for drawing.
        let at = self.edge_part(e, 0, along_dm).last().map_or(q, |l| ((l.lat * 1e6).round() as i32, (l.lon * 1e6).round() as i32));
        Some(Snap { edge: e, along_dm, off_dm: (d * 10.0).round() as u32, at })
    }

    fn drawn_length(&self, e: u32) -> f64 {
        self.edge_points(e).windows(2).map(|w| apart(w[0], w[1])).sum()
    }

    /// The points of edge `e` from `from_dm` to `to_dm` along it (either way round).
    pub(crate) fn edge_part(&self, e: u32, from_dm: u32, to_dm: u32) -> Vec<LatLon> {
        let pts = self.edge_points(e);
        // The edge's real length in metres; its drawn points can be a little shorter or longer.
        let len = self.len_dm[e as usize] as f64 / 10.0;
        let drawn = self.drawn_length(e);
        let scale = if len > 0.0 { drawn / len } else { 0.0 };
        let (lo, hi) = (from_dm.min(to_dm) as f64 * scale / 10.0, from_dm.max(to_dm) as f64 * scale / 10.0);
        let mut out = Vec::new();
        let mut walked = 0.0;
        let at = |w: &[(i32, i32)], t: f64| {
            LatLon::new(to_deg(w[0].0) + (to_deg(w[1].0) - to_deg(w[0].0)) * t, to_deg(w[0].1) + (to_deg(w[1].1) - to_deg(w[0].1)) * t)
        };
        for w in pts.windows(2) {
            let seg = apart(w[0], w[1]);
            let (s0, s1) = (walked, walked + seg);
            if s1 >= lo && s0 <= hi {
                let t0 = if seg > 0.0 { ((lo - s0) / seg).clamp(0.0, 1.0) } else { 0.0 };
                let t1 = if seg > 0.0 { ((hi - s0) / seg).clamp(0.0, 1.0) } else { 1.0 };
                if out.is_empty() {
                    out.push(at(w, t0));
                }
                out.push(at(w, t1));
            }
            walked = s1;
        }
        if from_dm > to_dm {
            out.reverse();
        }
        out
    }
}

/// Where a point meets the street map: on edge `edge`, `along_dm` decimetres from its first
/// node, `off_dm` decimetres from the point itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snap {
    pub edge: u32,
    pub along_dm: u32,
    pub off_dm: u32,
    pub(crate) at: (i32, i32),
}

impl Snap {
    pub fn position(&self) -> LatLon {
        LatLon::new(to_deg(self.at.0), to_deg(self.at.1))
    }
}

/// A walk found on the street map.
#[derive(Clone, Debug, PartialEq)]
pub struct Walk {
    pub metres: f64,
    /// The way, from the start point to the end point.
    pub points: Vec<LatLon>,
    /// Whether any part of it is steps or marked not for wheelchairs.
    pub has_steps: bool,
}

impl Walk {
    /// Minutes at the walking pace, at least one.
    pub fn minutes(&self) -> i32 {
        ((self.metres / WALK_M_PER_S / 60.0).ceil() as i32).max(1)
    }
}

/// Searches outward over the street map from one point. Its lists are kept between searches,
/// so searching from every stop in turn costs only what each search touches.
pub struct Walker<'a> {
    s: &'a Streets,
    /// Decimetres from the start point to each junction: the step onto the street and the walk
    /// along it.
    dist: Vec<u32>,
    /// The edge each node was reached by, NONE for those reached from the start's own edge.
    prev: Vec<u32>,
    /// Whether the way to each node so far uses steps or a part not for wheelchairs.
    rough: Vec<bool>,
    touched: Vec<u32>,
    heap: BinaryHeap<Reverse<(u32, u32)>>,
    from: Vec<Snap>,
    limit_dm: u32,
}

/// A finished walker's lists, kept for the next one on the same thread: making them for a
/// city's whole street map each time took longer than a short search.
type Lists = (Vec<u32>, Vec<u32>, Vec<bool>);
thread_local! {
    static SPARE: std::cell::RefCell<Option<Lists>> = const { std::cell::RefCell::new(None) };
}

impl Drop for Walker<'_> {
    fn drop(&mut self) {
        self.reset();
        let lists = (std::mem::take(&mut self.dist), std::mem::take(&mut self.prev), std::mem::take(&mut self.rough));
        SPARE.with(|c| *c.borrow_mut() = Some(lists));
    }
}

/// The best way found to a target: decimetres in all, which of the target's snaps it ends
/// at, and how it gets onto that snap's edge.
#[derive(Clone, Copy, Debug)]
struct Best {
    dm: u32,
    to: usize,
    end: End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// By the edge's first node.
    A,
    /// By its second node.
    B,
    /// Along the same edge as start snap number .0.
    Same(usize),
}

impl<'a> Walker<'a> {
    pub fn new(s: &'a Streets) -> Walker<'a> {
        let n = s.node_count();
        let (dist, prev, rough) = SPARE
            .with(|c| c.borrow_mut().take())
            .filter(|l| l.0.len() == n)
            .unwrap_or_else(|| (vec![u32::MAX; n], vec![NONE; n], vec![false; n]));
        Walker { s, dist, prev, rough, touched: Vec::new(), heap: BinaryHeap::new(), from: Vec::new(), limit_dm: 0 }
    }

    fn reset(&mut self) {
        for &v in &self.touched {
            self.dist[v as usize] = u32::MAX;
            self.prev[v as usize] = NONE;
            self.rough[v as usize] = false;
        }
        self.touched.clear();
        self.heap.clear();
    }

    fn reach(&mut self, v: u32, d: u32, by: u32, rough: bool) {
        let i = v as usize;
        if d < self.dist[i] {
            if self.dist[i] == u32::MAX {
                self.touched.push(v);
            }
            self.dist[i] = d;
            self.prev[i] = by;
            self.rough[i] = rough;
            self.heap.push(Reverse((d, v)));
        }
    }

    /// Every junction within `limit_m` metres of walking from `from`; a step-free search
    /// leaves out steps and parts marked not for wheelchairs.
    pub fn search(&mut self, from: Snap, limit_m: f64, step_free: bool) {
        self.search_for(&[from], limit_m, step_free, &[]);
    }

    /// [Walker::search] from any of `from` (the snaps of one point), stopping early once the
    /// ends of every edge in `targets` are settled (their walks are then known); an empty
    /// list searches out to the limit.
    pub fn search_for(&mut self, from: &[Snap], limit_m: f64, step_free: bool, targets: &[Snap]) {
        self.reset();
        self.from = from.to_vec();
        let s = self.s;
        let mut waiting: Vec<u32> = targets.iter().flat_map(|t| [s.ea[t.edge as usize], s.eb[t.edge as usize]]).collect();
        waiting.sort_unstable();
        waiting.dedup();
        let early = !waiting.is_empty();
        for f in from {
            let e = f.edge as usize;
            let rough0 = s.flags[e] & NOT_STEP_FREE != 0;
            let along = f.along_dm.min(s.len_dm[e]);
            self.reach(s.ea[e], f.off_dm + along, NONE, rough0);
            self.reach(s.eb[e], f.off_dm + s.len_dm[e] - along, NONE, rough0);
        }
        let limit = (limit_m * 10.0) as u32;
        self.limit_dm = limit;
        while let Some(Reverse((d, v))) = self.heap.pop() {
            if d > self.dist[v as usize] {
                continue;
            }
            if early {
                if let Ok(k) = waiting.binary_search(&v) {
                    waiting.remove(k);
                    if waiting.is_empty() {
                        break;
                    }
                }
            }
            let rough = self.rough[v as usize];
            let (lo, hi) = (s.adj_start[v as usize] as usize, s.adj_start[v as usize + 1] as usize);
            for k in lo..hi {
                let e = s.adj[k];
                let f = s.flags[e as usize];
                if f & NO_FOOT != 0 || (step_free && f & NOT_STEP_FREE != 0) {
                    continue;
                }
                let nd = d + s.len_dm[e as usize];
                if nd > limit {
                    continue;
                }
                let u = if s.ea[e as usize] == v { s.eb[e as usize] } else { s.ea[e as usize] };
                self.reach(u, nd, e, rough || f & NOT_STEP_FREE != 0);
            }
        }
    }

    /// The best way to any of `to` (one point's snaps) after a search, within its limit.
    fn best_to(&self, to: &[Snap]) -> Option<Best> {
        let s = self.s;
        let mut best: Option<Best> = None;
        let mut offer = |route: u32, t: &Snap, k: usize, end: End| {
            if route <= self.limit_dm + t.off_dm && best.is_none_or(|b| route + t.off_dm < b.dm) {
                best = Some(Best { dm: route + t.off_dm, to: k, end });
            }
        };
        for (k, t) in to.iter().enumerate() {
            let e = t.edge as usize;
            for (fi, f) in self.from.iter().enumerate().filter(|(_, f)| f.edge == t.edge) {
                offer(f.off_dm + f.along_dm.abs_diff(t.along_dm), t, k, End::Same(fi));
            }
            let da = self.dist[s.ea[e] as usize];
            if da != u32::MAX {
                offer(da + t.along_dm, t, k, End::A);
            }
            let db = self.dist[s.eb[e] as usize];
            if db != u32::MAX {
                offer(db + (s.len_dm[e] - t.along_dm.min(s.len_dm[e])), t, k, End::B);
            }
        }
        best
    }

    /// Metres from the start point to `to`'s point (any of its snaps) after a search: the step
    /// onto the street at each end and the walk along it. None if it's beyond the limit.
    pub fn metres_to(&self, to: &[Snap]) -> Option<f64> {
        Some(self.best_to(to)?.dm as f64 / 10.0)
    }

    /// Whether the way found to `to` uses steps or a part marked not for wheelchairs.
    pub fn has_steps_to(&self, to: &[Snap]) -> bool {
        let s = self.s;
        let Some(b) = self.best_to(to) else { return false };
        let t = &to[b.to];
        let te = t.edge as usize;
        let to_rough = s.flags[te] & NOT_STEP_FREE != 0;
        match b.end {
            End::Same(_) => to_rough,
            End::A => self.rough[s.ea[te] as usize] || to_rough,
            End::B => self.rough[s.eb[te] as usize] || to_rough,
        }
    }

    /// The walk to `to` after a search, with its points: from the start point onto its
    /// street, along the streets, and off to `to`'s point.
    pub fn walk_to(&self, start: LatLon, to: &[Snap], end: LatLon) -> Option<Walk> {
        let s = self.s;
        let b = self.best_to(to)?;
        let has_steps = self.has_steps_to(to);
        let t = to[b.to];
        let mut pts = vec![start];
        match b.end {
            End::Same(fi) => {
                let f = self.from[fi];
                pts.push(f.position());
                pts.extend(s.edge_part(f.edge, f.along_dm, t.along_dm));
            }
            End::A | End::B => {
                let last = if b.end == End::A { s.ea[t.edge as usize] } else { s.eb[t.edge as usize] };
                // Back from `last` to a node on a start edge.
                let mut chain: Vec<(u32, u32)> = Vec::new(); // (edge, node it reaches)
                let mut v = last;
                while self.prev[v as usize] != NONE {
                    let e = self.prev[v as usize];
                    chain.push((e, v));
                    v = if s.ea[e as usize] == v { s.eb[e as usize] } else { s.ea[e as usize] };
                    if chain.len() > s.node_count() {
                        return None;
                    }
                }
                // The start snap that reached v.
                let along_to = |f: &Snap| -> Option<u32> {
                    let e = f.edge as usize;
                    let along = f.along_dm.min(s.len_dm[e]);
                    if s.ea[e] == v {
                        Some(f.off_dm + along)
                    } else if s.eb[e] == v {
                        Some(f.off_dm + s.len_dm[e] - along)
                    } else {
                        None
                    }
                };
                let f = *self.from.iter().filter(|f| along_to(f).is_some()).min_by_key(|f| along_to(f).unwrap())?;
                let fe = f.edge as usize;
                pts.push(f.position());
                let first_to = if s.ea[fe] == v { 0 } else { s.len_dm[fe] };
                pts.extend(s.edge_part(f.edge, f.along_dm, first_to));
                for &(e, reached) in chain.iter().rev() {
                    let len = s.len_dm[e as usize];
                    let (a, b) = if s.eb[e as usize] == reached { (0, len) } else { (len, 0) };
                    pts.extend(s.edge_part(e, a, b));
                }
                let te = t.edge as usize;
                let from_end = if b.end == End::A { 0 } else { s.len_dm[te] };
                pts.extend(s.edge_part(t.edge, from_end, t.along_dm));
            }
        }
        pts.push(t.position());
        pts.push(end);
        pts.dedup_by(|a, b| geo::metres(*a, *b) < 0.5);
        Some(Walk { metres: b.dm as f64 / 10.0, points: pts, has_steps })
    }
}

/// The walk between two points on the street map, if both are within `snap_m` of a street
/// and it's at most `limit_m` long. One search; to walk from one point to many, use a
/// [Walker].
pub fn walk_between(s: &Streets, a: LatLon, b: LatLon, limit_m: f64, step_free: bool) -> Option<Walk> {
    const SNAP_M: f64 = 250.0;
    let straight = geo::metres(a, b);
    let across = || Some(Walk { metres: straight * 1.3, points: vec![a, b], has_steps: false });
    // "Straight over" is for crossing a road, never for getting past stairs.
    let stairs = step_free && straight <= CROSS_M && walk_between(s, a, b, limit_m, false).is_some_and(|w| w.has_steps);
    let cross_m = if stairs { -1.0 } else { CROSS_M };
    let (sa, sb) = (s.snaps(a, SNAP_M, step_free), s.snaps(b, SNAP_M, step_free));
    if sa.is_empty() || sb.is_empty() {
        return if straight <= cross_m { across() } else { None };
    }
    let mut w = Walker::new(s);
    w.search_for(&sa, limit_m, step_free, &sb);
    match w.walk_to(a, &sb, b) {
        // Across the road: straight over (see [CROSS_M]).
        Some(walk) if straight <= cross_m && walk.metres > straight * 1.3 => across(),
        None if straight <= cross_m => across(),
        other => other,
    }
}

/// Metres along the streets from `from` to each of `to`, by one search out to `limit_m`; None
/// for those it can't reach (or that are too far from a street).
pub fn walk_metres_to_many(s: &Streets, from: LatLon, to: &[LatLon], limit_m: f64, step_free: bool) -> Vec<Option<f64>> {
    const SNAP_M: f64 = 250.0;
    let start = s.snaps(from, SNAP_M, step_free);
    let snaps: Vec<Vec<Snap>> = to.iter().map(|&p| s.snaps(p, SNAP_M, step_free)).collect();
    let mut w = Walker::new(s);
    if !start.is_empty() {
        let targets: Vec<Snap> = snaps.iter().flatten().copied().collect();
        w.search_for(&start, limit_m, step_free, &targets);
    }
    snaps
        .iter()
        .zip(to)
        .map(|(t, &p)| {
            // Stairs between them: only the walk found, no "straight over".
            if step_free && geo::metres(from, p) <= CROSS_M && walk_between(s, from, p, limit_m, false).is_some_and(|w| w.has_steps) {
                return walk_between(s, from, p, limit_m, true).map(|w| w.metres);
            }
            let street = if start.is_empty() || t.is_empty() { None } else { w.metres_to(t) };
            let straight = geo::metres(from, p);
            match street {
                Some(m) => Some(with_crossing(m, straight)),
                None if straight <= CROSS_M => Some(straight * 1.3),
                None => None,
            }
        })
        .collect()
}

/// Street walks between stops close together, worked out once for a timetable and a street
/// map and kept: metres for each pair of feed stops (stations), by the shortest way and by
/// the shortest step-free way.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct StreetWalks {
    /// What it was made from: the timetable's and the street map's names, so a new one of
    /// either is noticed.
    pub made_from: String,
    /// (stop a, stop b) with a < b, by feed stop index.
    pairs: HashMap<(u32, u32), (u16, u16)>,
}

/// Metres too far for the u16 store: a pair this far apart by street isn't a walk.
const FAR: u16 = u16::MAX;

impl StreetWalks {
    /// Metres from feed stop `a` to `b` along the streets (step-free if asked), Some(None) if
    /// the street map has the pair but no walk within the limit it was made with, and None if
    /// it doesn't have the pair.
    pub fn metres(&self, a: u32, b: u32, step_free: bool) -> Option<Option<f64>> {
        let key = if a < b { (a, b) } else { (b, a) };
        let &(plain, free) = self.pairs.get(&key)?;
        let m = if step_free { free } else { plain };
        Some((m != FAR).then_some(m as f64))
    }

    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// Works out the walk between every two of `stops` (feed stop index and position) at most
    /// `radius_m` apart in a straight line, along the streets up to `limit_m` metres.
    /// `progress` is told how far through it is, 0 to 100.
    pub fn compute(
        streets: &Streets,
        stops: &[(u32, LatLon)],
        radius_m: f64,
        limit_m: f64,
        made_from: &str,
        mut progress: impl FnMut(u32),
    ) -> StreetWalks {
        const SNAP_M: f64 = 200.0;
        let xy = |p: LatLon| geo::xy(p);
        let cell = |(x, y): (f64, f64)| ((x / radius_m).floor() as i64, (y / radius_m).floor() as i64);
        let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, s) in stops.iter().enumerate() {
            if !s.1.lat.is_nan() {
                grid.entry(cell(xy(s.1))).or_default().push(i);
            }
        }
        let snaps: Vec<Vec<Snap>> = stops.iter().map(|s| streets.snaps(s.1, SNAP_M, false)).collect();
        let free_snaps: Vec<Vec<Snap>> = stops
            .iter()
            .zip(&snaps)
            .map(|(s, plain)| {
                if plain.iter().all(|p| streets.flags[p.edge as usize] & NOT_STEP_FREE == 0) {
                    plain.clone()
                } else {
                    streets.snaps(s.1, SNAP_M, true)
                }
            })
            .collect();
        let mut pairs = HashMap::new();
        let mut walker = Walker::new(streets);
        let mut near: Vec<usize> = Vec::new();
        let mut last_pct = 0;
        let to_u16 = |m: Option<f64>| m.filter(|&m| m <= limit_m).map_or(FAR, |m| m.round().min(FAR as f64 - 1.0) as u16);
        for (i, s) in stops.iter().enumerate() {
            let pct = (i * 100 / stops.len().max(1)) as u32;
            if pct != last_pct {
                last_pct = pct;
                progress(pct);
            }
            if s.1.lat.is_nan() {
                continue;
            }
            let p = xy(s.1);
            let (cx, cy) = cell(p);
            near.clear();
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for &j in grid.get(&(cx + dx, cy + dy)).map(Vec::as_slice).unwrap_or(&[]) {
                        if j > i && stops[j].0 != s.0 && geo::metres(s.1, stops[j].1) <= radius_m {
                            near.push(j);
                        }
                    }
                }
            }
            if near.is_empty() {
                continue;
            }
            // Pairs that can't both reach a street are left out (the straight estimate stays).
            if snaps[i].is_empty() {
                continue;
            }
            let targets: Vec<Snap> = near.iter().flat_map(|&j| snaps[j].iter().copied()).collect();
            walker.search_for(&snaps[i], limit_m, false, &targets);
            let mut need_free = false;
            let mut found: Vec<(usize, Option<f64>)> = Vec::new();
            let mut walker_steps: Vec<usize> = Vec::new();
            for &j in &near {
                if snaps[j].is_empty() {
                    continue;
                }
                let m = walker.metres_to(&snaps[j]);
                if m.is_some() && walker.has_steps_to(&snaps[j]) {
                    need_free = true;
                    walker_steps.push(j);
                }
                found.push((j, m));
            }
            let mut free: HashMap<usize, Option<f64>> = HashMap::new();
            if need_free && !free_snaps[i].is_empty() {
                let targets: Vec<Snap> = found.iter().flat_map(|&(j, _)| free_snaps[j].iter().copied()).collect();
                walker.search_for(&free_snaps[i], limit_m, true, &targets);
                for &(j, _) in &found {
                    if !free_snaps[j].is_empty() {
                        free.insert(j, walker.metres_to(&free_snaps[j]));
                    }
                }
            }
            for (j, m) in found {
                let f = if need_free { free.get(&j).copied().flatten() } else { m };
                // Two stops across the road from each other: straight over.
                let straight = geo::metres(s.1, stops[j].1);
                let cross = |m: Option<f64>| match m {
                    Some(m) => Some(with_crossing(m, straight)),
                    None if straight <= CROSS_M => Some(straight * 1.3),
                    None => None,
                };
                // Stairs the shortest way: no "straight over" for the step-free one.
                let (m, f) = (cross(m), if need_free && walker_steps.contains(&j) { f } else { cross(f) });
                let (a, b) = (s.0.min(stops[j].0), s.0.max(stops[j].0));
                pairs.insert((a, b), (to_u16(m), to_u16(f)));
            }
        }
        progress(100);
        StreetWalks { made_from: made_from.to_string(), pairs }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = bincode::serialize(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }

    pub fn load(path: &Path) -> Option<StreetWalks> {
        bincode::deserialize(&std::fs::read(path).ok()?).ok()
    }
}

/// Seconds for a street walk of `metres`, at the walking pace, plus a minute to find the way
/// (as the straight estimate has).
pub fn walk_seconds(metres: f64) -> i32 {
    60 + (metres / WALK_M_PER_S).round() as i32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small grid of streets around (-37.8, 144.96): a square block 100 m a side, with a
    /// staircase as a short cut across it.
    ///
    /// ```text
    /// 0 ---- 1
    /// |  \s  |       s: steps from 0 to 3
    /// 3 ---- 2
    /// ```
    pub(crate) fn block() -> Streets {
        let base = (-37_800_000, 144_960_000);
        let dlat = (100.0 / geo::M_PER_DEG_LAT * 1e6).round() as i32;
        let dlon = (100.0 / geo::m_per_deg_lon(-37.8) * 1e6).round() as i32;
        let nodes = [base, (base.0, base.1 + dlon), (base.0 - dlat, base.1 + dlon), (base.0 - dlat, base.1)];
        let edge = |a: u32, b: u32, flags: u8, len_m: f64| RawEdge { a, b, len_dm: (len_m * 10.0) as u32, flags, points: vec![] };
        let edges = [
            edge(0, 1, 0, 100.0),
            edge(1, 2, 0, 100.0),
            edge(2, 3, 0, 100.0),
            edge(3, 0, 0, 100.0),
            // The diagonal, with a bend in the middle to draw.
            RawEdge { a: 0, b: 2, len_dm: 1420, flags: STEPS, points: vec![(base.0 - dlat / 2, base.1 + dlon / 2)] },
        ];
        Streets::from_parts("test", "2026-12-19", &nodes, &edges)
    }

    fn at(s: &Streets, v: usize) -> LatLon {
        LatLon::new(to_deg(s.lat[v]), to_deg(s.lon[v]))
    }

    #[test]
    fn bike_paths_in_a_box_for_the_map_layer() {
        let mut s = block();
        let corner = LatLon::new(-37.8015, 144.9595);
        let far = LatLon::new(-37.7985, 144.9625);
        // No bike layer, no paths.
        assert!(s.bike_paths_in(corner, far, 100).is_none());
        let n = s.edge_count();
        let path = crate::bikes::edge_byte(1, crate::bikes::KIND_PATH, false, 0);
        let road = crate::bikes::edge_byte(3, crate::bikes::KIND_ROAD, false, 0);
        let mut edge = vec![road; n];
        edge[0] = path;
        s.set_bikes(crate::bikes::BikeInfo { edge, node: vec![0; s.node_count()], ..Default::default() });
        let found = s.bike_paths_in(corner, far, 100).expect("a bike layer");
        assert_eq!(found.len(), 1, "only the bike path, once though it crosses several cells");
        assert!(found[0].len() >= 2);
        // Somewhere else, nothing; too far out to draw, None.
        assert!(s.bike_paths_in(LatLon::new(-33.9, 151.2), LatLon::new(-33.89, 151.21), 100).unwrap().is_empty());
        assert!(s.bike_paths_in(LatLon::new(-38.5, 144.0), LatLon::new(-37.0, 146.0), 100).is_none());
    }

    #[test]
    fn snaps_to_the_nearest_street() {
        let s = block();
        // 10 m north of the middle of edge 0.
        let p = LatLon::new(-37.8 + 10.0 / geo::M_PER_DEG_LAT, 144.96 + 50.0 / geo::m_per_deg_lon(-37.8));
        let snap = s.snap(p, 50.0, false).unwrap();
        assert_eq!(snap.edge, 0);
        assert!((snap.along_dm as i32 - 500).abs() <= 5, "{snap:?}");
        assert!((snap.off_dm as i32 - 100).abs() <= 2, "{snap:?}");
        assert!(s.snap(p, 5.0, false).is_none());
    }

    #[test]
    fn part_of_an_edge_reaches_as_far_as_asked() {
        let s = block();
        let e = (0..s.len_dm.len() as u32).find(|&e| s.len_dm[e as usize] == 1000).unwrap();
        let (a, b) = (at(&s, s.ea[e as usize] as usize), at(&s, s.eb[e as usize] as usize));
        let whole = s.edge_part(e, 0, 1000);
        assert!(geo::metres(*whole.first().unwrap(), a) < 0.5 && geo::metres(*whole.last().unwrap(), b) < 0.5, "{whole:?}");
        let half = s.edge_part(e, 1000, 500);
        assert!(geo::metres(*half.first().unwrap(), b) < 0.5, "{half:?}");
        assert!((geo::metres(*half.last().unwrap(), a) - 50.0).abs() < 1.0, "{half:?}");
        // The snapped point sits where the snap says, not part way.
        let p = LatLon::new(-37.8 + 10.0 / geo::M_PER_DEG_LAT, 144.96 + 70.0 / geo::m_per_deg_lon(-37.8));
        let snap = s.snap(p, 50.0, false).unwrap();
        assert!((geo::metres(snap.position(), p) - 10.0).abs() < 1.0, "{snap:?}");
    }

    #[test]
    fn walks_the_short_way_unless_step_free() {
        let s = block();
        let (a, c) = (at(&s, 0), at(&s, 2));
        let w = walk_between(&s, a, c, 1000.0, false).unwrap();
        assert!((w.metres - 142.0).abs() < 1.0, "{w:?}");
        assert!(w.has_steps);
        // The drawn way bends through the middle point.
        assert!(w.points.len() >= 3, "{w:?}");
        let f = walk_between(&s, a, c, 1000.0, true).unwrap();
        assert!((f.metres - 200.0).abs() < 1.0, "{f:?}");
        assert!(!f.has_steps);
        // Too short a limit finds nothing.
        assert!(walk_between(&s, a, c, 100.0, true).is_none());
    }

    #[test]
    fn a_step_free_walk_goes_round_stairs_not_across_them() {
        // Stairs 20 m long between two streets that otherwise meet 100 m away.
        let base = (-37_800_000, 144_960_000);
        let dlat = (20.0 / geo::M_PER_DEG_LAT * 1e6).round() as i32;
        let dlon = (100.0 / geo::m_per_deg_lon(-37.8) * 1e6).round() as i32;
        let nodes = [base, (base.0 - dlat, base.1), (base.0, base.1 + dlon), (base.0 - dlat, base.1 + dlon)];
        let edge = |a: u32, b: u32, flags: u8, m: u32| RawEdge { a, b, len_dm: m * 10, flags, points: vec![] };
        let s = Streets::from_parts("test", "2026-12-19", &nodes, &[edge(0, 1, STEPS, 20), edge(0, 2, 0, 100), edge(2, 3, 0, 20), edge(3, 1, 0, 100)]);
        let (a, b) = (at(&s, 0), at(&s, 1));
        let free = walk_between(&s, a, b, 1000.0, true).unwrap();
        assert!((free.metres - 220.0).abs() < 2.0, "{free:?}");
        assert!(walk_between(&s, a, b, 100.0, true).is_none());
        assert!(walk_metres_to_many(&s, a, &[b], 1000.0, true)[0].is_some_and(|m| m > 200.0));
    }

    #[test]
    fn a_walk_along_one_street_stays_on_it() {
        let s = block();
        let east = |m: f64| LatLon::new(-37.8, 144.96 + m / geo::m_per_deg_lon(-37.8));
        let w = walk_between(&s, east(20.0), east(70.0), 1000.0, false).unwrap();
        assert!((w.metres - 50.0).abs() < 1.0, "{w:?}");
        assert_eq!(w.minutes(), 1);
    }

    #[test]
    fn two_points_across_the_road_cross_straight_over() {
        assert_eq!(with_crossing(900.0, 20.0), 26.0);
        assert_eq!(with_crossing(900.0, 200.0), 900.0);
        assert_eq!(with_crossing(10.0, 20.0), 10.0);
        // Two stops 30 m apart either side of the block's north street, only joined by it at
        // the corners when you can't cross: straight over.
        let s = block();
        let north = |m: f64| LatLon::new(-37.8 + m / geo::M_PER_DEG_LAT, 144.96 + 50.0 / geo::m_per_deg_lon(-37.8));
        let w = walk_between(&s, north(15.0), north(-15.0), 1000.0, false).unwrap();
        assert!(w.metres <= 39.1, "{w:?}");
    }

    /// Footpaths either side of a road, joined to it only at its ends 400 m apart: a stop on
    /// each side crosses by the road, not round by the ends.
    #[test]
    fn the_road_joins_its_two_footpaths() {
        let lat = |m: f64| (-37_800_000.0 + m / geo::M_PER_DEG_LAT * 1e6).round() as i32;
        let lon = |m: f64| (144_960_000.0 + m / geo::m_per_deg_lon(-37.8) * 1e6).round() as i32;
        let nodes = [(lat(0.0), lon(0.0)), (lat(0.0), lon(400.0)), (lat(15.0), lon(0.0)), (lat(15.0), lon(400.0)), (lat(-15.0), lon(0.0)), (lat(-15.0), lon(400.0))];
        let e = |a, b, m: f64, flags| RawEdge { a, b, len_dm: (m * 10.0) as u32, flags, points: vec![] };
        let edges = [e(0, 1, 400.0, ROAD), e(2, 3, 400.0, 0), e(4, 5, 400.0, 0), e(0, 2, 15.0, 0), e(1, 3, 15.0, 0), e(0, 4, 15.0, 0), e(1, 5, 15.0, 0)];
        let s = Streets::from_parts("t", "d", &nodes, &edges);
        let at = |y: f64, x: f64| LatLon::new(to_deg(lat(y)), to_deg(lon(x)));
        let (a, b) = (at(18.0, 100.0), at(-18.0, 250.0));
        let w = walk_between(&s, a, b, 2000.0, false).unwrap();
        // 18 m to the road, 150 m along it, 18 m off it: not round by a corner (over 380 m).
        assert!((w.metres - 186.0).abs() < 2.0, "{w:?}");
    }

    #[test]
    fn saves_and_reads_the_same_map() {
        let s = block();
        let path = std::env::temp_dir().join(format!("streets-test-{}.zip", std::process::id()));
        s.write(&path).unwrap();
        let back = Streets::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((back.city.as_str(), back.osm_date.as_str()), ("test", "2026-12-19"));
        assert_eq!(back.lat, s.lat);
        assert_eq!(back.lon, s.lon);
        assert_eq!(back.edge_count(), s.edge_count());
        let w = walk_between(&back, at(&back, 0), at(&back, 2), 1000.0, true).unwrap();
        assert!((w.metres - 200.0).abs() < 1.0);
        assert!(Streets::read_from(std::io::Cursor::new(b"not a zip".to_vec())).is_err());
    }

    #[test]
    fn stop_walks_keep_both_ways() {
        let s = block();
        let stops = vec![(10, at(&s, 0)), (20, at(&s, 2)), (30, at(&s, 1))];
        let walks = StreetWalks::compute(&s, &stops, 400.0, 1000.0, "t", |_| {});
        let m = walks.metres(10, 20, false).unwrap().unwrap();
        assert!((m - 142.0).abs() < 1.0, "{m}");
        let f = walks.metres(20, 10, true).unwrap().unwrap();
        assert!((f - 200.0).abs() < 1.0, "{f}");
        assert_eq!(walks.metres(10, 30, true).unwrap(), Some(100.0));
        assert_eq!(walks.metres(10, 99, false), None);
        // A limit shorter than the step-free way leaves that pair with no step-free walk.
        let short = StreetWalks::compute(&s, &stops, 400.0, 150.0, "t", |_| {});
        assert_eq!(short.metres(10, 20, true), Some(None));
        assert!(short.metres(10, 20, false).unwrap().is_some());
    }
}
