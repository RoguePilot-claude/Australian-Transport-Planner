//! The street map under the Map tab: which OpenStreetMap tiles cover the screen, where each
//! goes, and the web address and file name of each. Tiles are square pictures, 256 pixels a
//! side, in the Web Mercator projection; the app's map is flat (see [crate::map::View]), so
//! each tile is placed by projecting its corners, which across one tile differs by far less
//! than a pixel.
//!
//! OpenStreetMap's tile servers are free to use for an app like this one within their usage
//! policy: tiles fetched only as they're looked at (never downloaded ahead for offline use),
//! kept for at least a week, a User-Agent naming the app, and "© OpenStreetMap contributors"
//! on the map.

use crate::map::{LatLon, View};
use std::f64::consts::PI;

/// Where tiles come from.
pub const TILE_URL: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
/// Shown on the map whenever tiles are.
pub const ATTRIBUTION: &str = "© OpenStreetMap contributors";
/// Named in every request, as the tile policy asks.
pub const USER_AGENT: &str = "AustralianTransportPlanner/1 (Android app)";
/// A saved tile is used for a week before it's asked for again.
pub const KEEP_SECONDS: u64 = 7 * 24 * 3600;
/// How wide a tile is drawn, in screen pixels, about: a little under 256 so the street
/// names stay readable on a phone without the tiles looking blurry.
const TARGET_PX: f64 = 220.0;
const MAX_ZOOM: u8 = 19;
const MIN_ZOOM: u8 = 8;
const EARTH_M: f64 = 40_075_016.686;

/// A tile: zoom level, column and row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

impl TileKey {
    pub fn url(&self) -> String {
        TILE_URL.replace("{z}", &self.z.to_string()).replace("{x}", &self.x.to_string()).replace("{y}", &self.y.to_string())
    }

    /// Its file under the tile folder: "z/x/y.png".
    pub fn file(&self) -> String {
        format!("{}/{}/{}.png", self.z, self.x, self.y)
    }

    /// North-west and south-east corners.
    pub fn corners(&self) -> (LatLon, LatLon) {
        let n = (1u64 << self.z) as f64;
        let lon = |x: f64| x / n * 360.0 - 180.0;
        let lat = |y: f64| (PI * (1.0 - 2.0 * y / n)).sinh().atan().to_degrees();
        (LatLon::new(lat(self.y as f64), lon(self.x as f64)), LatLon::new(lat(self.y as f64 + 1.0), lon(self.x as f64 + 1.0)))
    }

    /// The tile `levels` zoom levels out that holds this one, and which part of it this one
    /// is: (x, y, size) in that tile's pixels.
    pub fn ancestor(&self, levels: u8) -> Option<(TileKey, f64, f64, f64)> {
        if levels == 0 || levels > self.z {
            return None;
        }
        let k = TileKey { z: self.z - levels, x: self.x >> levels, y: self.y >> levels };
        let size = 256.0 / (1u32 << levels) as f64;
        let ox = (self.x - (k.x << levels)) as f64 * size;
        let oy = (self.y - (k.y << levels)) as f64 * size;
        Some((k, ox, oy, size))
    }
}

/// The tile holding a point at zoom `z`.
pub fn tile_at(p: LatLon, z: u8) -> TileKey {
    let n = (1u64 << z) as f64;
    let x = ((p.lon + 180.0) / 360.0 * n).floor().clamp(0.0, n - 1.0);
    let lat = p.lat.to_radians();
    let y = ((1.0 - lat.tan().asinh() / PI) / 2.0 * n).floor().clamp(0.0, n - 1.0);
    TileKey { z, x: x as u32, y: y as u32 }
}

/// The zoom level whose tiles are drawn closest to [TARGET_PX] wide at this view.
pub fn zoom_for(view: &View) -> u8 {
    let lat = view.centre().lat.to_radians();
    let z = (EARTH_M * lat.cos() / (view.metres_per_pixel() * TARGET_PX)).log2().round();
    z.clamp(MIN_ZOOM as f64, MAX_ZOOM as f64) as u8
}

/// A tile and the screen rectangle it fills: (x, y, width, height).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TilePlace {
    pub key: TileKey,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The tiles covering the screen (and `margin` pixels round it) at `z`, from the middle out,
/// so the ones in the middle are fetched first.
pub fn tiles_for(view: &View, z: u8, margin: f64) -> Vec<TilePlace> {
    let nw = tile_at(view.unproject(-margin, -margin), z);
    let se = tile_at(view.unproject(view.width + margin, view.height + margin), z);
    let mut out = Vec::new();
    for x in nw.x..=se.x {
        for y in nw.y..=se.y {
            let key = TileKey { z, x, y };
            let (a, b) = key.corners();
            let (x0, y0) = view.project(a);
            let (x1, y1) = view.project(b);
            out.push(TilePlace { key, x: x0, y: y0, w: x1 - x0, h: y1 - y0 });
        }
    }
    let (cx, cy) = (view.width / 2.0, view.height / 2.0);
    out.sort_by(|a, b| {
        let d = |t: &TilePlace| (t.x + t.w / 2.0 - cx).hypot(t.y + t.h / 2.0 - cy);
        d(a).total_cmp(&d(b))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flinders_street_is_in_the_right_tile_and_inside_its_corners() {
        let p = LatLon::new(-37.8183, 144.9671);
        let t = tile_at(p, 15);
        assert_eq!((t.x, t.y), (29579, 20107));
        let (nw, se) = t.corners();
        assert!(nw.lat > p.lat && p.lat > se.lat && nw.lon < p.lon && p.lon < se.lon);
        assert_eq!(t.url(), "https://tile.openstreetmap.org/15/29579/20107.png");
        assert_eq!(t.file(), "15/29579/20107.png");
    }

    #[test]
    fn tiles_cover_the_screen_edge_to_edge_at_about_the_target_size() {
        let mut view = View::new(400.0, 700.0);
        view.centre_on(LatLon::new(-37.8183, 144.9671), 4.0);
        let z = zoom_for(&view);
        let tiles = tiles_for(&view, z, 0.0);
        for t in &tiles {
            assert!(t.w > TARGET_PX / 1.5 && t.w < TARGET_PX * 1.5, "tile {} px wide", t.w);
        }
        // Every corner of the screen is in some tile, and the middle one comes first.
        for (px, py) in [(0.0, 0.0), (400.0, 0.0), (0.0, 700.0), (400.0, 700.0)] {
            assert!(tiles.iter().any(|t| px >= t.x - 0.5 && px <= t.x + t.w + 0.5 && py >= t.y - 0.5 && py <= t.y + t.h + 0.5));
        }
        let first = tiles[0];
        assert!(first.x <= 200.0 && first.x + first.w >= 200.0 && first.y <= 350.0 && first.y + first.h >= 350.0);
        // Neighbours meet without gaps.
        let right = tiles.iter().find(|t| t.key.x == first.key.x + 1 && t.key.y == first.key.y).unwrap();
        assert!((first.x + first.w - right.x).abs() < 0.01);
    }

    #[test]
    fn a_missing_tile_can_be_drawn_from_part_of_a_bigger_one() {
        let t = TileKey { z: 15, x: 29579, y: 20107 };
        let (p, ox, oy, size) = t.ancestor(2).unwrap();
        assert_eq!(p, TileKey { z: 13, x: 7394, y: 5026 });
        assert_eq!((ox, oy, size), (192.0, 192.0, 64.0));
        assert!(t.ancestor(0).is_none());
    }
}
