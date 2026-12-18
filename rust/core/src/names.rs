//! Telling stops apart. The timetable finds a stop by its feed id; people pick one by name.
//! Most names belong to one stop, or to the two sides of one road, which are the same
//! choice. A few are shared by stops far apart: a "Raglan St/Albert St" in Port Melbourne and
//! another in Ballarat. Those show their suburb too ("Raglan St/Albert St (Ballarat)"), so
//! every name the app shows plans from the stop it was picked for.
//!
//! What the app saves (trips, home and work, recent stops) keeps each stop's id beside its
//! name, so the same stop is found again even if the feed renames it or another stop takes
//! its name.

use crate::geo;
use crate::map::LatLon;
use crate::timetable::{normalise_name, Timetable};
use std::collections::HashMap;

/// Stops sharing a name within this distance of the one the name plans from are taken as the
/// same place (the two sides of a road, a station's bus bays), and show the plain name.
pub const SAME_PLACE_METRES: f64 = 400.0;

/// The name shown for each of a timetable's stations, and the station each name plans from.
pub struct Labels {
    of: Vec<String>,
    by_lower: HashMap<String, u32>,
}

impl Labels {
    /// A station's label is its name unless a station with the same name, the one
    /// [Timetable::station_by_name] finds, is more than [SAME_PLACE_METRES] away; then its
    /// suburb is added. A label shared by more than one station plans from the first.
    pub fn new(tt: &Timetable) -> Labels {
        let at = |i: u32| LatLon::new(tt.station(i).lat, tt.station(i).lon);
        let of: Vec<String> = (0..tt.stations.len() as u32)
            .map(|i| {
                let s = tt.station(i);
                let Some(first) = tt.station_by_name(&s.name).filter(|&f| f != i) else {
                    return s.name.clone();
                };
                let far = tt.station(first).has_position()
                    && s.has_position()
                    && geo::metres(at(first), at(i)) > SAME_PLACE_METRES;
                if far && !s.area.is_empty() && normalise_name(&s.area) != normalise_name(&s.name) {
                    format!("{} ({})", s.name, s.area)
                } else {
                    s.name.clone()
                }
            })
            .collect();
        let mut by_lower = HashMap::new();
        for (i, l) in of.iter().enumerate() {
            by_lower.entry(l.to_lowercase()).or_insert(i as u32);
        }
        Labels { of, by_lower }
    }

    pub fn of(&self, station: u32) -> &str {
        &self.of[station as usize]
    }

    /// The station a label names exactly, ignoring case.
    pub fn find(&self, text: &str) -> Option<u32> {
        self.by_lower.get(&text.trim().to_lowercase()).copied()
    }
}

/// A stop as the app keeps it: the name shown, and the feed's id for it (empty for one saved
/// before ids were kept, or typed and not found).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StopRef {
    pub name: String,
    pub id: String,
}

impl StopRef {
    pub fn new(name: &str, id: &str) -> StopRef {
        StopRef { name: clean(name), id: clean(id) }
    }

    /// Only a name, as saved before ids were kept.
    pub fn named(name: &str) -> StopRef {
        StopRef::new(name, "")
    }

    /// Whether both name the same stop: by id when both have one, else by name.
    pub fn same(&self, o: &StopRef) -> bool {
        if !self.id.is_empty() && !o.id.is_empty() {
            self.id == o.id
        } else {
            normalise_name(&self.name) == normalise_name(&o.name)
        }
    }
}

/// One line, no tabs: names and ids are kept in tab-separated lines.
fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timetable::{Connection, Station, TripInfo};

    #[test]
    fn far_apart_stops_sharing_a_name_show_their_suburb() {
        let st = |id: &str, name: &str, area: &str, lat: f64| Station {
            gtfs_id: id.into(),
            name: name.into(),
            area: area.into(),
            lat,
            lon: 144.9,
        };
        // Two sides of one road in Port Melbourne, and a stop with the same name far away.
        let stations = vec![
            st("a", "Raglan St/Albert St", "Port Melbourne", -37.840),
            st("b", "Raglan St/Albert St", "Port Melbourne", -37.8402),
            st("c", "Raglan St/Albert St", "Ballarat", -37.56),
            st("d", "Port Melbourne", "", -37.85),
        ];
        let trips = vec![TripInfo { gtfs_id: "t".into(), line: 0, headsign: "x".into(), parts: vec![] }];
        let conns = vec![Connection { from: 0, to: 2, departure: 0, arrival: 60, trip: 0, line: 0, platforms: [0, 0] }];
        let tt = Timetable::new(stations, trips, vec!["L".into()], conns, &[], None);
        let l = Labels::new(&tt);
        assert_eq!(
            (l.of(0), l.of(1), l.of(2), l.of(3)),
            ("Raglan St/Albert St", "Raglan St/Albert St", "Raglan St/Albert St (Ballarat)", "Port Melbourne")
        );
        assert_eq!(l.find("raglan st/albert st"), Some(0));
        assert_eq!(l.find(" Raglan St/Albert St (Ballarat) "), Some(2));
        assert_eq!(l.find("Raglan St"), None);
        assert_eq!(tt.station_by_id("c"), Some(2));
    }

    #[test]
    fn saved_stops_match_by_id_or_name() {
        assert!(StopRef::new("Westall", "vic:rail:WTL").same(&StopRef::named("westall station")));
        assert!(StopRef::new("Westall", "x").same(&StopRef::new("Other", "x")));
        assert!(!StopRef::new("Albert St", "1").same(&StopRef::new("Albert St", "2")));
        assert_eq!(StopRef::new(" A\tB ", "c\n"), StopRef { name: "A B".into(), id: "c".into() });
    }
}
