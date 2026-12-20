//! The last few stations planned from or to, offered as soon as a station box is tapped.
//! One a line: the name, then a tab and the feed's id once known.
//!
//! Places (an address found, or a spot tapped on the map) planned from or to are kept too,
//! in their own short list ("name<TAB>lat,lon" a line), and a tapped box offers Here, Home
//! and Work first, then the recent stations, then the places ([offers]).

use crate::map::LatLon;
use crate::names::StopRef;

/// Places remembered.
pub const KEEP_PLACES: usize = 4;

/// The first line under a tapped From or To box: where you are now.
pub const HERE: &str = "Here (where I am)";
/// The lines for home and work, before the stop's name.
pub const HOME: &str = "Home · ";
pub const WORK: &str = "Work · ";

/// A place planned from or to that isn't a stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub at: LatLon,
}

/// `place` put at the front of `list`, without another of the same name, at most [KEEP_PLACES].
pub fn push_place(list: &[Place], place: Place) -> Vec<Place> {
    let mut out = vec![place.clone()];
    out.extend(list.iter().filter(|p| !p.name.eq_ignore_ascii_case(&place.name)).cloned());
    out.retain(|p| !p.name.trim().is_empty());
    out.truncate(KEEP_PLACES);
    out
}

pub fn encode_places(list: &[Place]) -> String {
    list.iter().map(|p| format!("{}\t{:.6},{:.6}\n", p.name, p.at.lat, p.at.lon)).collect()
}

pub fn decode_places(text: &str) -> Vec<Place> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((name, at)) = line.split_once('\t') else { continue };
        let Some((a, b)) = at.split_once(',') else { continue };
        if let (Ok(lat), Ok(lon)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
            out = push_place_last(out, Place { name: name.to_string(), at: LatLon::new(lat, lon) });
        }
    }
    out
}

fn push_place_last(mut list: Vec<Place>, p: Place) -> Vec<Place> {
    if list.len() < KEEP_PLACES && !p.name.trim().is_empty() && !list.iter().any(|o| o.name.eq_ignore_ascii_case(&p.name)) {
        list.push(p);
    }
    list
}

/// What a line under a tapped box stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum Offer {
    Here,
    /// Home's or work's stop, by name.
    Home(String),
    Work(String),
    /// A place kept in the recent places.
    Place(Place),
    /// A stop's name, or anything else: it goes in the box as it is.
    Name(String),
}

/// The lines under a tapped From or To box holding `typed`: Here, then home and work when
/// they're set, then the recent stations and places other than what's in the box.
pub fn offers(home_work: Option<(&str, &str)>, stops: &[StopRef], places: &[Place], typed: &str) -> Vec<String> {
    let mut out = vec![HERE.to_string()];
    if let Some((h, w)) = home_work {
        out.push(format!("{HOME}{h}"));
        out.push(format!("{WORK}{w}"));
    }
    out.extend(suggestions(stops, typed));
    out.extend(places.iter().filter(|p| !p.name.eq_ignore_ascii_case(typed.trim())).map(|p| p.name.clone()));
    out
}

/// What the line `line` under a box stands for (see [offers]).
pub fn offer_of(line: &str, places: &[Place]) -> Offer {
    if line == HERE {
        return Offer::Here;
    }
    if let Some(h) = line.strip_prefix(HOME) {
        return Offer::Home(h.to_string());
    }
    if let Some(w) = line.strip_prefix(WORK) {
        return Offer::Work(w.to_string());
    }
    match places.iter().find(|p| p.name == line) {
        Some(p) => Offer::Place(p.clone()),
        None => Offer::Name(line.to_string()),
    }
}

/// Stations remembered.
pub const KEEP: usize = 6;

/// `stops` put at the front of `list`, newest first, without repeats, at most [KEEP].
pub fn push(list: &[StopRef], stops: &[StopRef]) -> Vec<StopRef> {
    let mut out: Vec<StopRef> = Vec::with_capacity(KEEP);
    for s in stops.iter().chain(list) {
        let s = StopRef::new(&s.name, &s.id);
        if !s.name.is_empty() && !out.iter().any(|o| o.same(&s) || o.name.eq_ignore_ascii_case(&s.name)) {
            out.push(s);
        }
    }
    out.truncate(KEEP);
    out
}

pub fn encode(list: &[StopRef]) -> String {
    list.iter()
        .map(|s| if s.id.is_empty() { format!("{}\n", s.name) } else { format!("{}\t{}\n", s.name, s.id) })
        .collect()
}

pub fn decode(text: &str) -> Vec<StopRef> {
    let stops: Vec<StopRef> = text
        .lines()
        .map(|l| match l.split_once('\t') {
            Some((name, id)) => StopRef::new(name, id),
            None => StopRef::named(l),
        })
        .collect();
    push(&[], &stops)
}

/// What to suggest in a box that holds `typed`: the remembered stations other than the one
/// already in the box.
pub fn suggestions(list: &[StopRef], typed: &str) -> Vec<String> {
    list.iter().filter(|s| !s.name.eq_ignore_ascii_case(typed.trim())).map(|s| s.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(names: &[&str]) -> Vec<StopRef> {
        names.iter().map(|n| StopRef::named(n)).collect()
    }

    #[test]
    fn newest_first_without_repeats() {
        let list = push(&[], &named(&["Westall", "Upfield"]));
        assert_eq!(list, named(&["Westall", "Upfield"]));
        let list = push(&list, &named(&["Flinders Street", "westall"]));
        assert_eq!(list, named(&["Flinders Street", "westall", "Upfield"]));
        let many: Vec<StopRef> = (0..10).map(|i| StopRef::named(&format!("S{i}"))).collect();
        assert_eq!(push(&many, &named(&["A"])).len(), KEEP);
        assert_eq!(decode(&encode(&list)), list);
        assert_eq!(suggestions(&list, " Upfield "), vec!["Flinders Street", "westall"]);
    }

    #[test]
    fn keeps_ids_and_reads_lists_saved_without_them() {
        let list = vec![StopRef::new("Westall", "vic:rail:WTL"), StopRef::named("Upfield")];
        assert_eq!(encode(&list), "Westall\tvic:rail:WTL\nUpfield\n");
        assert_eq!(decode(&encode(&list)), list);
        assert_eq!(decode("Westall\nUpfield\n"), named(&["Westall", "Upfield"]));
        // The same stop, now with its id, replaces the one saved without.
        assert_eq!(push(&named(&["Westall"]), &[StopRef::new("Westall", "x")]), vec![StopRef::new("Westall", "x")]);
    }

    #[test]
    fn a_tapped_box_offers_here_home_work_then_recent_stops_and_places() {
        let stops = named(&["Westall", "Upfield"]);
        let spot = Place { name: "Near Swanston St".into(), at: LatLon::new(-37.8136, 144.9631) };
        let places = push_place(&[], spot.clone());
        assert_eq!(
            offers(Some(("Westall", "Flinders Street")), &stops, &places, "Upfield"),
            vec![HERE, "Home · Westall", "Work · Flinders Street", "Westall", "Near Swanston St"]
        );
        assert_eq!(offers(None, &[], &[], ""), vec![HERE]);
        assert_eq!(offer_of(HERE, &places), Offer::Here);
        assert_eq!(offer_of("Home · Westall", &places), Offer::Home("Westall".into()));
        assert_eq!(offer_of("Work · Flinders Street", &places), Offer::Work("Flinders Street".into()));
        assert_eq!(offer_of("Near Swanston St", &places), Offer::Place(spot.clone()));
        assert_eq!(offer_of("Upfield", &places), Offer::Name("Upfield".into()));
        // Places: newest first, no repeats by name, at most KEEP_PLACES, and saved and read back.
        let mut list = places.clone();
        for i in 0..6 {
            list = push_place(&list, Place { name: format!("P{i}"), at: LatLon::new(-37.0, 145.0 + i as f64 / 100.0) });
        }
        list = push_place(&list, Place { name: "p5".into(), at: LatLon::new(-37.5, 145.5) });
        assert_eq!(list.len(), KEEP_PLACES);
        assert_eq!(list[0].name, "p5");
        assert_eq!(list.iter().filter(|p| p.name.eq_ignore_ascii_case("p5")).count(), 1);
        let back = decode_places(&encode_places(&list));
        assert_eq!(back.len(), list.len());
        assert_eq!(back[0].name, "p5");
        assert!((back[0].at.lat + 37.5).abs() < 1e-6);
        assert!(decode_places("junk\nname\tnot,a number\n").is_empty());
    }
}
