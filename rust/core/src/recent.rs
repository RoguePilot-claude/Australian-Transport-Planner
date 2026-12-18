//! The last few stations planned from or to, offered as soon as a station box is tapped.
//! One a line: the name, then a tab and the feed's id once known.

use crate::names::StopRef;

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
}
