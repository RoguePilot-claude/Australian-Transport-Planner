//! Live trains glide on the map: the positions feed only says where each train was every
//! so often, so a train moves in a straight line from where it's drawn now to its newest
//! position over as long as its last position took to come, instead of jumping. A train new to the map, or one that
//! moved too far to be the same run (a new trip with the same id), appears at once.

use crate::map::LatLon;
use std::collections::HashMap;

/// How long a train takes to glide to its first new position: about one positions update.
/// After that, as long as the last new position took to come, within the limits below.
pub const GLIDE_SECONDS: f64 = 20.0;
const GLIDE_MIN: f64 = 2.0;
const GLIDE_MAX: f64 = 30.0;
/// Further than this between two positions and the train jumps rather than glides.
const JUMP_METRES: f64 = 5000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    from: LatLon,
    to: LatLon,
    start: f64,
    /// How long the glide takes.
    secs: f64,
    /// Whether the train has moved since it first showed.
    moved: bool,
    /// Which way it last moved, degrees clockwise from north.
    heading: Option<f64>,
}

/// Where each live train on the map is drawn, by its trip id.
#[derive(Clone, Debug, Default)]
pub struct Motion {
    glides: HashMap<String, Glide>,
}

impl Motion {
    /// Takes the newest positions at time `now` (seconds, any clock that only goes forward).
    /// A train whose position hasn't changed carries on as it was; trains not listed are
    /// forgotten.
    pub fn update<'a>(&mut self, trains: impl IntoIterator<Item = (&'a str, LatLon)>, now: f64) {
        let mut next = HashMap::new();
        for (id, at) in trains {
            let glide = match self.glides.get(id) {
                Some(g) if g.to == at => *g,
                Some(g) if metres(g.to, at) <= JUMP_METRES => {
                    let from = self.position(g, now);
                    let heading = if metres(g.to, at) > 5.0 { Some(bearing(g.to, at)) } else { g.heading };
                    let secs = if g.moved { (now - g.start).clamp(GLIDE_MIN, GLIDE_MAX) } else { GLIDE_SECONDS };
                    Glide { from, to: at, start: now, secs, moved: true, heading }
                }
                _ => Glide { from: at, to: at, start: now, secs: GLIDE_SECONDS, moved: false, heading: None },
            };
            next.insert(id.to_string(), glide);
        }
        self.glides = next;
    }

    /// Where train `id` is drawn at `now`.
    pub fn at(&self, id: &str, now: f64) -> Option<LatLon> {
        self.glides.get(id).map(|g| self.position(g, now))
    }

    /// Which way train `id` last moved (degrees clockwise from north), once it has moved.
    pub fn heading(&self, id: &str) -> Option<f64> {
        self.glides.get(id)?.heading
    }

    /// Whether any train is still on its way, so the map needs drawing again.
    pub fn moving(&self, now: f64) -> bool {
        self.glides.values().any(|g| g.from != g.to && now - g.start < g.secs)
    }

    fn position(&self, g: &Glide, now: f64) -> LatLon {
        let t = ((now - g.start) / g.secs).clamp(0.0, 1.0);
        LatLon::new(g.from.lat + (g.to.lat - g.from.lat) * t, g.from.lon + (g.to.lon - g.from.lon) * t)
    }
}

/// Degrees clockwise from north to go from `a` to `b`.
pub fn bearing(a: LatLon, b: LatLon) -> f64 {
    let kx = a.lat.to_radians().cos();
    let (dx, dy) = ((b.lon - a.lon) * kx, b.lat - a.lat);
    dx.atan2(dy).to_degrees().rem_euclid(360.0)
}

/// Straight-line metres between two points (good enough at a city's scale).
fn metres(a: LatLon, b: LatLon) -> f64 {
    let kx = 111_320.0 * a.lat.to_radians().cos();
    ((a.lat - b.lat) * 110_540.0).hypot((a.lon - b.lon) * kx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trains_glide_to_new_positions_and_jump_when_far() {
        let a = LatLon::new(-37.80, 144.90);
        let b = LatLon::new(-37.81, 144.90);
        let mut m = Motion::default();
        m.update([("t1", a)], 0.0);
        assert_eq!(m.at("t1", 5.0), Some(a));
        assert!(!m.moving(5.0));
        assert_eq!(m.heading("t1"), None);
        // A new position: halfway there after half the glide, there at the end.
        m.update([("t1", b)], 10.0);
        let half = m.at("t1", 20.0).unwrap();
        assert!((half.lat - -37.805).abs() < 1e-9);
        assert!(m.moving(20.0) && !m.moving(31.0));
        assert_eq!(m.at("t1", 40.0), Some(b));
        // Going south.
        assert!((m.heading("t1").unwrap() - 180.0).abs() < 0.01);
        assert!((bearing(a, LatLon::new(-37.80, 144.91)) - 90.0).abs() < 0.01);
        // The same position again changes nothing.
        m.update([("t1", b)], 12.0);
        assert!((m.at("t1", 20.0).unwrap().lat - -37.805).abs() < 1e-9);
        // Moved mid-glide: starts from where it's drawn.
        let c = LatLon::new(-37.82, 144.90);
        m.update([("t1", c)], 20.0);
        assert!((m.at("t1", 20.0).unwrap().lat - -37.805).abs() < 1e-9);
        // After that, a glide takes as long as the last position took to come: 10 s here.
        let d = LatLon::new(-37.83, 144.90);
        m.update([("t1", d)], 30.0);
        assert!((m.at("t1", 35.0).unwrap().lat - -37.825).abs() < 1e-9);
        assert!(!m.moving(40.5));
        // Far away: jumps. Gone from the feed: forgotten.
        let far = LatLon::new(-38.2, 145.3);
        m.update([("t1", far), ("t2", a)], 45.0);
        assert_eq!(m.at("t1", 45.0), Some(far));
        m.update([("t2", a)], 50.0);
        assert_eq!(m.at("t1", 50.0), None);
    }
}
