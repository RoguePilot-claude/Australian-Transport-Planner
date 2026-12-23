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

/// Words written short in stop names, and the whole word each stands for. Both sides of a
/// search are put in the long form, so "Perth Stat" finds "Perth Stn" and "Smith Street"
/// finds "Smith St". ("St" is also Saint: "St Kilda" becomes "street kilda" on both sides,
/// so it still matches.)
const SHORT_WORDS: &[(&str, &str)] = &[
    ("stn", "station"),
    ("st", "street"),
    ("rd", "road"),
    ("ave", "avenue"),
    ("av", "avenue"),
    ("hwy", "highway"),
    ("pde", "parade"),
    ("cres", "crescent"),
    ("cr", "crescent"),
    ("dr", "drive"),
    ("pl", "place"),
    ("ct", "court"),
    ("sq", "square"),
    ("tce", "terrace"),
    ("blvd", "boulevard"),
    ("esp", "esplanade"),
    ("gr", "grove"),
    ("ln", "lane"),
    ("hts", "heights"),
    ("mt", "mount"),
    ("nth", "north"),
    ("sth", "south"),
    ("ctr", "centre"),
];

/// The short form of a whole word, if it has one ("station" -> "stn").
fn short_of(word: &str) -> Option<&'static str> {
    SHORT_WORDS.iter().find(|(_, long)| *long == word).map(|(short, _)| *short)
}

/// The long form of a word ("stn" -> "station"), or the word itself.
fn long_of(word: &str) -> &str {
    SHORT_WORDS.iter().find(|(short, _)| *short == word).map_or(word, |(_, long)| long)
}

/// A name as station search compares it: lower case, accents off, apostrophes dropped, any
/// other punctuation a break between words, and short words written out ("Manly, Wharf 1"
/// -> "manly wharf 1", "Perth Stn" -> "perth station").
pub fn search_key(name: &str) -> String {
    search_words(name).iter().map(|w| long_of(w)).collect::<Vec<_>>().join(" ")
}

fn search_words(text: &str) -> Vec<String> {
    let mut plain = String::with_capacity(text.len());
    for ch in text.chars().flat_map(char::to_lowercase) {
        match ch {
            '\'' | '’' | '‘' => {}
            'à' | 'á' | 'â' | 'ä' | 'ā' | 'ã' | 'å' => plain.push('a'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' => plain.push('e'),
            'ì' | 'í' | 'î' | 'ï' | 'ī' => plain.push('i'),
            'ò' | 'ó' | 'ô' | 'ö' | 'ō' | 'õ' => plain.push('o'),
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => plain.push('u'),
            'ç' => plain.push('c'),
            'ñ' => plain.push('n'),
            c if c.is_alphanumeric() => plain.push(c),
            _ => plain.push(' '),
        }
    }
    plain.split_whitespace().map(str::to_string).collect()
}

/// What was typed into a station box, ready to compare with [search_key]s. Every word but
/// the last is whole; the last may be half typed.
pub struct SearchQuery {
    whole: Vec<String>,
    last: String,
}

impl SearchQuery {
    pub fn new(text: &str) -> SearchQuery {
        let mut words = search_words(text);
        let last = words.pop().unwrap_or_default();
        SearchQuery { whole: words.iter().map(|w| long_of(w).to_string()).collect(), last }
    }

    pub fn is_empty(&self) -> bool {
        self.last.is_empty()
    }

    /// Where in a name (its [search_key]) the words typed are found, in order and side by
    /// side: 0 when the name starts with them, 1 when a later word does, None when they
    /// aren't there.
    pub fn rank(&self, key: &str) -> Option<u8> {
        if self.is_empty() {
            return None;
        }
        let words: Vec<&str> = key.split(' ').collect();
        let n = self.whole.len();
        (0..words.len().saturating_sub(n))
            .find(|&i| {
                self.whole.iter().zip(&words[i..]).all(|(q, w)| q == w) && self.last_matches(words[i + n])
            })
            .map(|i| if i == 0 { 0 } else { 1 })
    }

    /// The half-typed last word: the start of a name's word, of that word written short
    /// ("stn" for "station"), or the short form of the word ("rd" typed, "road" in the name).
    fn last_matches(&self, word: &str) -> bool {
        word.starts_with(&self.last) || short_of(word).is_some_and(|s| s.starts_with(&self.last)) || long_of(&self.last) == word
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
        let conns = vec![Connection { from: 0, to: 2, departure: 0, arrival: 60, trip: 0, line: 0, platforms: [0, 0], bans: 0 }];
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
    fn search_skips_punctuation_and_short_words() {
        let rank = |typed: &str, name: &str| SearchQuery::new(typed).rank(&search_key(name));
        assert_eq!(search_key("Manly, Wharf 1"), "manly wharf 1");
        assert_eq!(search_key("Perth Stn"), "perth station");
        assert_eq!(rank("Perth Stat", "Perth Stn"), Some(0));
        assert_eq!(rank("perth stn", "Perth Station"), Some(0));
        assert_eq!(rank("Manly Wharf", "Manly, Wharf 1"), Some(0));
        assert_eq!(rank("smith street", "Smith St/Gertrude St"), Some(0));
        assert_eq!(rank("gertrude st", "Smith St/Gertrude St"), Some(1));
        assert_eq!(rank("dandenong rd", "Dandenong Road/Chapel St"), Some(0));
        assert_eq!(rank("st kil", "St Kilda Rd/Toorak Rd"), Some(0));
        assert_eq!(rank("o'connor", "OConnor St"), Some(0));
        assert_eq!(rank("mangere", "Māngere Bridge"), Some(0));
        // Words must come in order and side by side.
        assert_eq!(rank("wharf manly", "Manly, Wharf 1"), None);
        assert_eq!(rank("perth x", "Perth Stn"), None);
        assert_eq!(rank("  ", "Perth Stn"), None);
    }

    #[test]
    fn saved_stops_match_by_id_or_name() {
        assert!(StopRef::new("Westall", "vic:rail:WTL").same(&StopRef::named("westall station")));
        assert!(StopRef::new("Westall", "x").same(&StopRef::new("Other", "x")));
        assert!(!StopRef::new("Albert St", "1").same(&StopRef::new("Albert St", "2")));
        assert_eq!(StopRef::new(" A\tB ", "c\n"), StopRef { name: "A B".into(), id: "c".into() });
    }
}
