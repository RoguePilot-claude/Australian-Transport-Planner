//! Home and work: the two stations the app is set up around. Settings keeps them; the widget,
//! the home screen's next trains, the Trip tab's Home trip button and the trip the app opens
//! with all use them, going the way back from the hour Settings says. Any two stations or
//! stops work the same: where to change, the walks and the platforms all come from the
//! timetable, not from these names.

use crate::favourites::Favourite;
use crate::names::StopRef;
use crate::settings::Settings;
use crate::timetable::normalise_name;
use crate::Seconds;

/// The two stations, as the app names them, and the feed's ids for them once known. Both
/// names empty when not set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HomeWork {
    pub home: String,
    pub work: String,
    pub home_id: String,
    pub work_id: String,
}

/// What `widget_trip.txt` holds when the widget shows home and work.
pub const WIDGET_HOME: &str = "home";

impl HomeWork {
    pub fn new(home: &str, work: &str) -> Self {
        HomeWork::of(&StopRef::named(home), &StopRef::named(work))
    }

    pub fn of(home: &StopRef, work: &StopRef) -> Self {
        let (h, w) = (StopRef::new(&home.name, &home.id), StopRef::new(&work.name, &work.id));
        HomeWork { home: h.name, work: w.name, home_id: h.id, work_id: w.id }
    }

    pub fn home_stop(&self) -> StopRef {
        StopRef { name: self.home.clone(), id: self.home_id.clone() }
    }

    pub fn work_stop(&self) -> StopRef {
        StopRef { name: self.work.clone(), id: self.work_id.clone() }
    }

    /// Both stations are set and differ.
    pub fn is_set(&self) -> bool {
        !self.home.is_empty() && !self.work.is_empty() && normalise_name(&self.home) != normalise_name(&self.work)
    }

    /// "home=…" and "work=…" lines, then "home_id=…" and "work_id=…" once the ids are known.
    pub fn encode(&self) -> String {
        let mut s = format!("home={}\nwork={}\n", self.home, self.work);
        for (key, id) in [("home_id", &self.home_id), ("work_id", &self.work_id)] {
            if !id.is_empty() {
                s += &format!("{key}={id}\n");
            }
        }
        s
    }

    pub fn decode(text: &str) -> HomeWork {
        let mut h = HomeWork::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("home", v)) => h.home = v.trim().to_string(),
                Some(("work", v)) => h.work = v.trim().to_string(),
                Some(("home_id", v)) => h.home_id = v.trim().to_string(),
                Some(("work_id", v)) => h.work_id = v.trim().to_string(),
                _ => {}
            }
        }
        h
    }

    /// Home to work as a saved trip.
    pub fn trip(&self) -> Favourite {
        Favourite::of(&self.home_stop(), &self.work_stop())
    }

    /// Whether `from` to `to` is home to work or work to home.
    pub fn matches(&self, from: &str, to: &str) -> bool {
        let (f, t, h, w) =
            (normalise_name(from), normalise_name(to), normalise_name(&self.home), normalise_name(&self.work));
        self.is_set() && ((f == h && t == w) || (f == w && t == h))
    }

    /// The way to go at `now`: home to work, or work to home from Settings' "way back" hour.
    pub fn way_at(&self, settings: &Settings, now: Seconds) -> (String, String) {
        if settings.way_back_at(now) {
            (self.work.clone(), self.home.clone())
        } else {
            (self.home.clone(), self.work.clone())
        }
    }

    /// For the Trip tab's Home trip button: the way to go at `now`, or the other way when
    /// From and To already show it.
    pub fn next_way(&self, settings: &Settings, now: Seconds, from: &str, to: &str) -> (String, String) {
        let (f, t) = self.way_at(settings, now);
        if normalise_name(from) == normalise_name(&f) && normalise_name(to) == normalise_name(&t) {
            (t, f)
        } else {
            (f, t)
        }
    }
}

/// What the widget shows, from `widget_trip.txt`: the saved trips to pass to
/// [crate::widget::widget_view] and which of them. "home" (or nothing at all, once home and
/// work are set) is home to work; a number is that saved trip. Once home and work are set the
/// widget always shows them.
pub fn widget_trip(favs: &[Favourite], home: &HomeWork, choice: &str) -> (Vec<Favourite>, usize) {
    // Home and work always win once set: Settings no longer picks a trip for the widget.
    let choice = choice.trim();
    if home.is_set() {
        return (vec![home.trip()], 0);
    }
    (favs.to_vec(), choice.parse().unwrap_or(0))
}

/// `widget_trip.txt` keeps the chosen saved trip by its place in the list, so when the list
/// changes from `old` to `new` this is what to write for the same trip to stay chosen. None
/// to leave it: not a number, or that trip is gone.
pub fn widget_choice_after(old: &[Favourite], new: &[Favourite], choice: &str) -> Option<String> {
    let chosen = old.get(choice.trim().parse::<usize>().ok()?)?;
    crate::favourites::position(new, chosen).map(|i| i.to_string())
}

/// The Settings tab's list of trips for the widget, and which is chosen: "Home → Work" first
/// when home and work are set, then the saved trips.
pub fn widget_choices(favs: &[Favourite], home: &HomeWork, choice: &str) -> (Vec<String>, usize) {
    let mut list = Vec::new();
    if home.is_set() {
        list.push(format!("Home and work ({} → {})", home.home, home.work));
    }
    let offset = list.len();
    list.extend(favs.iter().map(Favourite::title));
    let choice = choice.trim();
    let index = if home.is_set() && (choice == WIDGET_HOME || choice.is_empty()) {
        0
    } else {
        choice.parse::<usize>().unwrap_or(0).min(favs.len().saturating_sub(1)) + offset
    };
    let last = list.len().saturating_sub(1);
    (list, index.min(last))
}

/// What to write to `widget_trip.txt` for entry `index` of [widget_choices].
pub fn widget_choice_text(home: &HomeWork, index: usize) -> String {
    match (home.is_set(), index) {
        (true, 0) => WIDGET_HOME.to_string(),
        (true, i) => (i - 1).to_string(),
        (false, i) => i.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hw() -> HomeWork {
        HomeWork::new("Sunshine", "Box Hill")
    }

    #[test]
    fn keeps_and_reads_back() {
        assert_eq!(HomeWork::decode(&hw().encode()), hw());
        assert_eq!(hw().encode(), "home=Sunshine\nwork=Box Hill\n");
        let ids = HomeWork::of(&StopRef::new("Sunshine", "vic:rail:SUN"), &StopRef::new("Box Hill", "vic:rail:BOX"));
        assert_eq!(ids.encode(), "home=Sunshine\nwork=Box Hill\nhome_id=vic:rail:SUN\nwork_id=vic:rail:BOX\n");
        assert_eq!(HomeWork::decode(&ids.encode()), ids);
        assert_eq!(ids.trip().from_id, "vic:rail:SUN");
        assert!(!HomeWork::decode("").is_set());
        assert!(!HomeWork::new("Box Hill", "box hill").is_set());
    }

    #[test]
    fn goes_the_way_back_from_the_hour_set() {
        let mut s = Settings::default();
        assert_eq!(hw().way_at(&s, 15 * 3600), ("Sunshine".into(), "Box Hill".into()));
        s.way_back_from = 12;
        assert_eq!(hw().way_at(&s, 11 * 3600), ("Sunshine".into(), "Box Hill".into()));
        assert_eq!(hw().way_at(&s, 13 * 3600), ("Box Hill".into(), "Sunshine".into()));
        // The button turns it round when it already shows that way.
        assert_eq!(hw().next_way(&s, 13 * 3600, "Box Hill", "Sunshine"), ("Sunshine".into(), "Box Hill".into()));
        assert_eq!(hw().next_way(&s, 13 * 3600, "Flinders Street", ""), ("Box Hill".into(), "Sunshine".into()));
        assert!(hw().matches("box hill", "Sunshine"));
        assert!(!hw().matches("Box Hill", "Flinders Street"));
    }

    #[test]
    fn saving_or_removing_another_trip_leaves_the_widgets_one_chosen() {
        let (a, b, c) = (Favourite::new("Westall", "Upfield"), Favourite::new("Frankston", "Richmond"), Favourite::new("Sunshine", "Box Hill"));
        let old = vec![a.clone(), b.clone()];
        assert_eq!(widget_choice_after(&old, &[c, a.clone(), b.clone()], "1").as_deref(), Some("2"));
        assert_eq!(widget_choice_after(&old, std::slice::from_ref(&b), "1").as_deref(), Some("0"));
        assert_eq!(widget_choice_after(&old, &[a], "1"), None);
        assert_eq!(widget_choice_after(&old, &old, WIDGET_HOME), None);
    }

    #[test]
    fn widget_shows_home_and_work_or_a_saved_trip() {
        let favs = vec![Favourite::new("Westall", "Upfield"), Favourite::new("Frankston", "Richmond")];
        // Not set: the number as before.
        let (list, i) = widget_trip(&favs, &HomeWork::default(), "1");
        assert_eq!((list.len(), i), (2, 1));
        // Set: always home and work, even if a saved trip was picked before.
        let (list, i) = widget_trip(&favs, &hw(), "");
        assert_eq!((list[i].from.as_str(), list[i].to.as_str()), ("Sunshine", "Box Hill"));
        let (list, i) = widget_trip(&favs, &hw(), "1");
        assert_eq!(list[i].from, "Sunshine");
        // The Settings list puts home and work first.
        let (choices, i) = widget_choices(&favs, &hw(), "home");
        assert_eq!((choices.len(), i), (3, 0));
        assert_eq!(widget_choices(&favs, &hw(), "1").1, 2);
        assert_eq!(widget_choice_text(&hw(), 2), "1");
        assert_eq!(widget_choice_text(&hw(), 0), "home");
        assert_eq!(widget_choice_text(&HomeWork::default(), 0), "0");
    }
}
