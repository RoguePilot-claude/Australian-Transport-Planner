//! Saved trips: the two ends' names, and the feed's ids for them once known, kept as plain
//! text so they plan on any day's timetable. One "From<TAB>To" line each, or
//! "From<TAB>To<TAB>from id<TAB>to id" once the ids are known. Newest first.
//!
//! A trip saved from Ride or Both, or with a spot on the map or an address at an end, adds
//! three more: "<TAB>mode<TAB>from spot<TAB>to spot", the mode as [PlanMode::key] and each
//! spot as "lat,lon" (empty for a stop). A train trip between stops keeps the shorter line,
//! so a file written before is read the same, and every trip is saved the same way whatever
//! it uses.

use crate::map::LatLon;
use crate::names::StopRef;
use crate::settings::PlanMode;

#[derive(Clone, Debug, PartialEq)]
pub struct Favourite {
    pub from: String,
    pub to: String,
    /// The feed's ids for the two stops; empty until known.
    pub from_id: String,
    pub to_id: String,
    /// What it plans with: trains, a ride, or both.
    pub mode: PlanMode,
    /// A spot on the map or an address at that end, rather than a stop.
    pub from_at: Option<LatLon>,
    pub to_at: Option<LatLon>,
}

/// A spot as the file keeps it: degrees to a decimetre or so.
fn spot_text(p: Option<LatLon>) -> String {
    p.map(|p| format!("{:.6},{:.6}", p.lat, p.lon)).unwrap_or_default()
}

fn spot_of(text: &str) -> Option<LatLon> {
    let (a, b) = text.split_once(',')?;
    let (lat, lon) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
    (lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0).then(|| LatLon::new(lat, lon))
}

/// Two spots within about 20 m are the same place.
fn same_spot(a: Option<LatLon>, b: Option<LatLon>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => (a.lat - b.lat).abs() < 0.0002 && (a.lon - b.lon).abs() < 0.0002,
        _ => false,
    }
}

impl Favourite {
    pub fn new(from: &str, to: &str) -> Self {
        Favourite::of(&StopRef::named(from), &StopRef::named(to))
    }

    pub fn of(from: &StopRef, to: &StopRef) -> Self {
        let (from, to) = (StopRef::new(&from.name, &from.id), StopRef::new(&to.name, &to.id));
        Favourite { from: from.name, to: to.name, from_id: from.id, to_id: to.id, mode: PlanMode::Train, from_at: None, to_at: None }
    }

    /// The same trip planned with `mode`.
    pub fn with_mode(self, mode: PlanMode) -> Self {
        Favourite { mode, ..self }
    }

    /// The same trip with spots at its ends (None for a stop). A spot has no stop id.
    pub fn with_spots(self, from_at: Option<LatLon>, to_at: Option<LatLon>) -> Self {
        Favourite {
            from_id: if from_at.is_some() { String::new() } else { self.from_id },
            to_id: if to_at.is_some() { String::new() } else { self.to_id },
            from_at,
            to_at,
            ..self
        }
    }

    /// The way back: the same trip the other way round.
    pub fn reversed(&self) -> Self {
        Favourite {
            from: self.to.clone(),
            to: self.from.clone(),
            from_id: self.to_id.clone(),
            to_id: self.from_id.clone(),
            mode: self.mode,
            from_at: self.to_at,
            to_at: self.from_at,
        }
    }

    /// A trip by public transport between two stops: what the widget and the saved-trip
    /// alerts can follow.
    pub fn by_train(&self) -> bool {
        self.mode == PlanMode::Train && self.from_at.is_none() && self.to_at.is_none()
    }

    pub fn from_stop(&self) -> StopRef {
        StopRef { name: self.from.clone(), id: self.from_id.clone() }
    }

    pub fn to_stop(&self) -> StopRef {
        StopRef { name: self.to.clone(), id: self.to_id.clone() }
    }

    pub fn title(&self) -> String {
        format!("{} → {}", self.from, self.to)
    }

    /// What it uses, for its row: "" by train, else "Ride" or "Ride and train".
    pub fn mode_tag(&self) -> &'static str {
        self.mode.tag()
    }
    /// The same trip: the same ends (stops, or spots within a few metres) and the same mode.
    fn same(&self, o: &Favourite) -> bool {
        self.mode == o.mode
            && same_spot(self.from_at, o.from_at)
            && same_spot(self.to_at, o.to_at)
            && (self.from_at.is_some() || self.from_stop().same(&o.from_stop()))
            && (self.to_at.is_some() || self.to_stop().same(&o.to_stop()))
    }
}

pub fn decode(text: &str) -> Vec<Favourite> {
    let mut out: Vec<Favourite> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let f = match parts[..] {
            [a, b] => Favourite::new(a, b),
            [a, b, ia, ib] => Favourite::of(&StopRef::new(a, ia), &StopRef::new(b, ib)),
            // Lines written by later builds may carry more: what's known is read.
            [a, b, ia, ib, mode, fa, ta, ..] => Favourite::of(&StopRef::new(a, ia), &StopRef::new(b, ib))
                .with_mode(PlanMode::from_key(mode).unwrap_or_default())
                .with_spots(spot_of(fa), spot_of(ta)),
            _ => continue,
        };
        if !f.from.is_empty() && !f.to.is_empty() && !out.iter().any(|o| o.same(&f)) {
            out.push(f);
        }
    }
    out
}

pub fn encode(list: &[Favourite]) -> String {
    let lines = list.iter().map(|f| {
        let (mode, from_at, to_at) = (f.mode, f.from_at, f.to_at);
        let f = Favourite::of(&f.from_stop(), &f.to_stop()).with_spots(from_at, to_at);
        if mode != PlanMode::Train || from_at.is_some() || to_at.is_some() {
            format!("{}\t{}\t{}\t{}\t{}\t{}\t{}", f.from, f.to, f.from_id, f.to_id, mode.key(), spot_text(from_at), spot_text(to_at))
        } else if f.from_id.is_empty() && f.to_id.is_empty() {
            format!("{}\t{}", f.from, f.to)
        } else {
            format!("{}\t{}\t{}\t{}", f.from, f.to, f.from_id, f.to_id)
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Puts `f` at the top, removing an older copy of it.
pub fn add(list: &[Favourite], f: Favourite) -> Vec<Favourite> {
    let mut out = vec![f.clone()];
    out.extend(list.iter().filter(|x| !x.same(&f)).cloned());
    out
}

pub fn remove(list: &[Favourite], f: &Favourite) -> Vec<Favourite> {
    list.iter().filter(|x| !x.same(f)).cloned().collect()
}

/// Where the same trip as `f` is in `list`.
pub fn position(list: &[Favourite], f: &Favourite) -> Option<usize> {
    list.iter().position(|o| o.same(f))
}

pub fn contains(list: &[Favourite], f: &Favourite) -> bool {
    !f.from.is_empty() && !f.to.is_empty() && list.iter().any(|x| x.same(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_newest_first_no_repeats() {
        let mut list = add(&[], Favourite::new("Westall", "Upfield"));
        list = add(&list, Favourite::new("Upfield", "Westall"));
        list = add(&list, Favourite::new("westall station", "UPFIELD"));
        assert_eq!(list, vec![Favourite::new("westall station", "UPFIELD"), Favourite::new("Upfield", "Westall")]);
        assert_eq!(decode(&encode(&list)), list);
        assert!(contains(&list, &Favourite::new("Westall", "Upfield")));
        assert_eq!(remove(&list, &Favourite::new("Westall", "Upfield")), vec![Favourite::new("Upfield", "Westall")]);
        assert!(decode("junk\n\t\n").is_empty());
        assert_eq!(encode(&[Favourite::new("Westall", "Upfield")]), "Westall\tUpfield");
    }

    #[test]
    fn ids_are_kept_and_tell_stops_with_one_name_apart() {
        let a = StopRef::new("Raglan St/Albert St", "bus:1265");
        let b = StopRef::new("Raglan St/Albert St (Ballarat)", "bus:35257");
        let w = StopRef::new("Westall", "vic:rail:WTL");
        let list = vec![Favourite::of(&a, &w)];
        assert_eq!(encode(&list), "Raglan St/Albert St\tWestall\tbus:1265\tvic:rail:WTL");
        assert_eq!(decode(&encode(&list)), list);
        assert!(!contains(&list, &Favourite::of(&StopRef::new("Raglan St/Albert St", "bus:35257"), &w)));
        assert!(contains(&list, &Favourite::of(&a, &StopRef::named("westall"))));
        assert_eq!(add(&list, Favourite::of(&b, &w)).len(), 2);
    }

    #[test]
    fn rides_and_spots_save_the_same_way_and_old_lines_read_as_before() {
        let home = StopRef::new("Westall", "vic:rail:WTL");
        let spot = LatLon::new(-37.8136, 144.9631);
        // A ride from a stop to a spot, and a train trip between the same two names.
        let ride = Favourite::of(&home, &StopRef::named("Near Swanston St")).with_mode(PlanMode::Ride).with_spots(None, Some(spot));
        let train = Favourite::of(&home, &StopRef::named("Near Swanston St"));
        let list = add(&add(&[], train.clone()), ride.clone());
        assert_eq!(list.len(), 2, "a ride and a train trip between the same ends are two trips");
        let text = encode(&list);
        assert_eq!(text.lines().next().unwrap(), "Westall\tNear Swanston St\tvic:rail:WTL\t\tride\t\t-37.813600,144.963100");
        assert_eq!(text.lines().nth(1).unwrap(), "Westall\tNear Swanston St\tvic:rail:WTL\t");
        let back = decode(&text);
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].mode, PlanMode::Ride);
        assert!(back[0].to_at.is_some_and(|p| (p.lat - spot.lat).abs() < 1e-6));
        assert!(contains(&back, &ride) && contains(&back, &train));
        assert!(back[1].by_train() && !back[0].by_train());
        // A train-only trip between stops is the same two or four columns as ever.
        let t = Favourite::of(&home, &StopRef::new("Upfield", "vic:rail:UFD"));
        assert_eq!(encode(std::slice::from_ref(&t)), "Westall\tUpfield\tvic:rail:WTL\tvic:rail:UFD");
        // Both, between stops, and the way back keeps its mode and spots.
        let both = t.clone().with_mode(PlanMode::Both);
        assert_eq!(decode(&encode(std::slice::from_ref(&both))), vec![both.clone()]);
        assert_eq!(ride.reversed().from_at, Some(spot));
        assert_eq!(ride.reversed().mode, PlanMode::Ride);
        assert_eq!(ride.reversed().reversed(), ride);
        // A spot a few metres off is the same place; one across town isn't.
        let near = ride.clone().with_spots(None, Some(LatLon::new(-37.81365, 144.96315)));
        assert!(contains(&list, &near));
        let far = ride.clone().with_spots(None, Some(LatLon::new(-37.9, 145.1)));
        assert!(!contains(&list, &far));
        // Junk in the new columns falls back to a train trip between stops.
        assert_eq!(decode("A\tB\t\t\tboat\tx\t1,2,3"), vec![Favourite::new("A", "B")]);
        assert_eq!(ride.mode_tag(), "Ride");
        assert_eq!(t.mode_tag(), "");
    }
}
