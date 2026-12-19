//! Distances around Melbourne, in one place so every part of the app measures the same way.
//! The city is small enough to treat as flat: a degree of latitude is the same length
//! anywhere in it, and a degree of longitude shrinks with the cosine of the latitude.

use crate::map::LatLon;

/// Metres in a degree of latitude at Melbourne's latitude.
pub const M_PER_DEG_LAT: f64 = 110_990.0;
/// Metres in a degree of longitude on the equator.
const M_PER_DEG_LON_AT_EQUATOR: f64 = 111_320.0;
/// The latitude the flat-earth grids are drawn for.
pub const MELBOURNE_LAT: f64 = -37.8;

/// Metres in a degree of longitude at `lat`.
pub fn m_per_deg_lon(lat: f64) -> f64 {
    M_PER_DEG_LON_AT_EQUATOR * lat.to_radians().cos()
}

/// A place as metres east and north of (0, 0), measured at Melbourne's latitude.
pub fn xy(p: LatLon) -> (f64, f64) {
    (p.lon * m_per_deg_lon(MELBOURNE_LAT), p.lat * M_PER_DEG_LAT)
}

/// Straight-line metres between two places, with a degree of longitude measured at their
/// own latitude (so it holds in Sydney and Auckland as well as Melbourne).
pub fn metres(a: LatLon, b: LatLon) -> f64 {
    let kx = m_per_deg_lon((a.lat + b.lat) / 2.0);
    ((a.lon - b.lon) * kx).hypot((a.lat - b.lat) * M_PER_DEG_LAT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kilometre_is_a_kilometre_both_ways() {
        let a = LatLon::new(-37.8, 144.96);
        // About 1 km north, and about 1 km east, as published distance tables give them.
        assert!((metres(a, LatLon::new(-37.8 + 0.009_01, 144.96)) - 1000.0).abs() < 2.0);
        assert!((metres(a, LatLon::new(-37.8, 144.96 + 0.011_37)) - 1000.0).abs() < 2.0);
        // In Auckland a degree of longitude is longer: 1 km east is 0.011 21 degrees.
        let akl = LatLon::new(-36.85, 174.76);
        assert!((metres(akl, LatLon::new(-36.85, 174.76 + 0.011_21)) - 1000.0).abs() < 2.0);
    }
}
