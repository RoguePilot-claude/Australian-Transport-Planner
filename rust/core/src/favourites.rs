//! Saved trips: the two stops' names, and the feed's ids for them once known, kept as plain
//! text so they plan on any day's timetable. One "From<TAB>To" line each, or
//! "From<TAB>To<TAB>from id<TAB>to id" once the ids are known. Newest first.

use crate::names::StopRef;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Favourite {
    pub from: String,
    pub to: String,
    /// The feed's ids for the two stops; empty until known.
    pub from_id: String,
    pub to_id: String,
}

impl Favourite {
    pub fn new(from: &str, to: &str) -> Self {
        Favourite::of(&StopRef::named(from), &StopRef::named(to))
    }

    pub fn of(from: &StopRef, to: &StopRef) -> Self {
        let (from, to) = (StopRef::new(&from.name, &from.id), StopRef::new(&to.name, &to.id));
        Favourite { from: from.name, to: to.name, from_id: from.id, to_id: to.id }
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
    fn same(&self, o: &Favourite) -> bool {
        self.from_stop().same(&o.from_stop()) && self.to_stop().same(&o.to_stop())
    }
}

pub fn decode(text: &str) -> Vec<Favourite> {
    let mut out: Vec<Favourite> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let f = match parts[..] {
            [a, b] => Favourite::new(a, b),
            [a, b, ia, ib] => Favourite::of(&StopRef::new(a, ia), &StopRef::new(b, ib)),
            _ => continue,
        };
        if !f.from.is_empty() && !f.to.is_empty() && !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

pub fn encode(list: &[Favourite]) -> String {
    let lines = list.iter().map(|f| {
        let f = Favourite::of(&f.from_stop(), &f.to_stop());
        if f.from_id.is_empty() && f.to_id.is_empty() {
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
}
