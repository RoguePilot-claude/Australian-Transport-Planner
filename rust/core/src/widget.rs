//! The home-screen widget: the trip you've pinned, step by step, or else the next trains for
//! one saved trip, as plain lines. The Android crate fills these into the widget's views.

use crate::current::{CurrentTrip, KEEP_AFTER_ARRIVAL};
use crate::favourites::Favourite;
use crate::live::{LiveFeed, LiveLevel};
use crate::session::Session;
use crate::{clock, Date, Seconds};

/// Trains shown at most.
pub const ROWS: usize = 3;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WidgetView {
    pub title: String,
    /// One entry per train ("08:00 → 09:26  in 5 min · platform 1 · on time" and the
    /// option's name on a second line), or a single message when there are no trains to show.
    pub rows: Vec<String>,
    pub footer: String,
    /// Whether the way-back button makes sense (a saved trip is shown).
    pub can_flip: bool,
    /// A warning that the timetable is out of date, or empty.
    pub warning: String,
    /// Seconds until the widget should be worked out again (0: leave it to Android's own
    /// half-hourly update). Set while a pinned trip is close or under way.
    pub refresh_in: Seconds,
}

impl WidgetView {
    fn message(title: String, text: &str, can_flip: bool) -> WidgetView {
        WidgetView { title, rows: vec![text.to_string()], can_flip, ..Default::default() }
    }

    /// The view as one string for the trip across to the widget's Java code: title, footer,
    /// "1" or "0" for the way-back button, the warning, the seconds until the next redraw,
    /// then the rows, split by U+001E.
    pub fn encode(&self) -> String {
        let mut parts = vec![
            self.title.clone(),
            self.footer.clone(),
            if self.can_flip { "1" } else { "0" }.to_string(),
            self.warning.clone(),
            self.refresh_in.max(0).to_string(),
        ];
        parts.extend(self.rows.iter().cloned());
        parts.join("\u{1e}")
    }
}

/// Live info for the widget.
#[derive(Clone, Copy, Debug)]
pub enum LiveState<'a> {
    /// No API key set.
    Off,
    /// A key is set but the feeds didn't load.
    Failed,
    Loaded(&'a LiveFeed),
}

/// The next trains for `favs[choice]` (or the first saved trip), the way back when
/// `reverse`, leaving after `now` on `date`. `session` must already have the timetable.
pub fn widget_view(
    session: &mut Session,
    favs: &[Favourite],
    choice: usize,
    reverse: bool,
    date: Date,
    now: Seconds,
    live_state: LiveState,
) -> WidgetView {
    let live = match live_state {
        LiveState::Loaded(f) => Some(f),
        _ => None,
    };
    let Some(fav) = favs.get(choice).or(favs.first()) else {
        return WidgetView::message(
            "Trains (Rust)".into(),
            "Save a trip on the app's Saved tab to see its next trains here.",
            false,
        );
    };
    let (from, to) = if reverse { (&fav.to, &fav.from) } else { (&fav.from, &fav.to) };
    let title = format!("{from} → {to}");
    if !session.has_feed() {
        return WidgetView::message(title, "Open Trains (Rust) and download the timetable first.", true);
    }
    session.set_live(date, live);
    let mut views = match session.plan(date, from, to, now) {
        Ok(v) => v,
        Err(e) => return WidgetView::message(title, &format!("{e} in today's timetable."), true),
    };
    session.apply_live(&mut views, live);
    let times_live = session.planned_live();
    let mut trains: Vec<_> = views.into_iter().filter(|v| v.has_journey).collect();
    trains.sort_by_key(|v| v.depart_at);
    trains.truncate(ROWS);
    if trains.is_empty() {
        return WidgetView::message(title, "No more trains today in the timetable.", true);
    }
    let rows = trains
        .iter()
        .map(|v| {
            let mins = (v.depart_at - now) / 60;
            let leaves = match mins {
                m if m <= 0 => "leaves now".to_string(),
                m if m < 60 => format!("in {m} min"),
                m => format!("in {} h {} min", m / 60, m % 60),
            };
            let news = match v.live_level {
                LiveLevel::None => String::new(),
                _ if v.live_summary.contains("cancelled") => " · cancelled".into(),
                LiveLevel::OnTime => " · on time".into(),
                _ => format!(" · {}", v.live_summary.split(". ").next().unwrap_or_default()),
            };
            let platform = if v.platform.is_empty() { String::new() } else { format!(" · platform {}", v.platform) };
            format!("{} → {}  {leaves}{platform}{news}\n{}", clock(v.depart_at), v.arrive, v.label)
        })
        .collect();
    let live_text = match live_state {
        LiveState::Off => "",
        LiveState::Failed => ", live info didn't load",
        LiveState::Loaded(_) if times_live => ", with live times",
        LiveState::Loaded(_) => ", live",
    };
    WidgetView { title, rows, footer: format!("Worked out at {}{live_text}", clock(now)), can_flip: true, ..Default::default() }
}

/// The trip you've pinned, `trip`, at `now` on `today`: what to do next, when it leaves or
/// gets in, and where you change after that. `session` must already have the timetable.
pub fn pinned_view(session: &mut Session, trip: &CurrentTrip, today: Date, now: Seconds, live_state: LiveState) -> WidgetView {
    let title = format!("Pinned: {} → {}", trip.from, trip.to);
    if !session.has_feed() {
        return WidgetView::message(title, "Open Trains (Rust) and download the timetable first.", false);
    }
    // Seconds after midnight of the trip's day, for a trip from yesterday past midnight too.
    let now_on = match today.0 - trip.date.0 {
        0 => Some(now),
        1 => Some(now + 24 * 3600),
        _ => None,
    };
    let live = match live_state {
        LiveState::Loaded(f) if now_on.is_some() => Some(f),
        _ => None,
    };
    session.set_live(trip.date, live);
    let Some(v) = session.trip(trip.date, &trip.from, &trip.to, trip.depart_at, &trip.label, live) else {
        let mut w = WidgetView::message(
            title,
            &format!("{} isn't in the timetable any more. Open the app to plan it again.", trip.summary()),
            false,
        );
        w.footer = format!("Worked out at {}", clock(now));
        return w;
    };

    let platform = |p: &str| if p.is_empty() { String::new() } else { format!(", platform {p}") };
    // The leg you're on or waiting for, and what to do there, with times on the clock so it
    // stays right between redraws.
    let n = now_on.unwrap_or(Seconds::MIN);
    let current = v.legs.iter().position(|l| n < l.end);
    let step = match current.map(|i| (i, &v.legs[i])) {
        None if now_on.is_some() => format!("You've arrived at {}.", v.legs.last().map(|l| l.to.as_str()).unwrap_or(&trip.to)),
        None => String::new(),
        Some((i, l)) if l.kind == "walk" => match v.legs.get(i + 1) {
            Some(next) => format!("{}, then board at {} for {}{}", l.what, clock(next.start), next.what, platform(&next.platform)),
            None => format!("{}, arriving {}", l.what, clock(l.end)),
        },
        Some((_, l)) if n < l.start => format!("Board at {}{} at {}: {}", l.from, platform(&l.platform), clock(l.start), l.what),
        Some((_, l)) => {
            let off = format!("Get off at {}{} at {}", l.to, platform(&l.to_platform), clock(l.end));
            match l.stops.iter().find(|s| s.at > n) {
                Some(s) => format!("{off}. Next stop {}", s.name),
                None => format!("{off}. It's the next stop"),
            }
        }
    };

    let status = match now_on {
        None => match trip.date.0 - today.0 {
            1 => "Tomorrow".to_string(),
            _ => format!("{} {}", trip.date.weekday_name(), trip.date),
        },
        Some(n) if n >= v.arrive_at => "Arrived".to_string(),
        Some(n) if n >= v.depart_at => format!("Arrives in {}", minutes(v.arrive_at - n)),
        Some(n) => format!("Leaves in {}", minutes(v.depart_at - n)),
    };
    let news = match v.live_level {
        LiveLevel::None => String::new(),
        LiveLevel::OnTime => " · on time".into(),
        _ => format!(" · {}", v.live_summary.split(". ").next().unwrap_or_default()),
    };
    let mut rows = Vec::new();
    if !step.is_empty() {
        rows.push(step);
    }
    rows.push(format!("{status} · {} → {}{news}\n{}", clock(v.depart_at), clock(v.arrive_at), v.label));
    // The trains, trams and buses after the one you're on or waiting for.
    let later: Vec<String> = v
        .legs
        .iter()
        .skip(current.map_or(v.legs.len(), |i| i + 1))
        .filter(|l| l.kind != "walk")
        .skip(usize::from(current.is_some_and(|i| v.legs[i].kind == "walk")))
        .map(|l| format!("{} at {}{}", l.from, clock(l.start), platform(&l.platform)))
        .collect();
    if !later.is_empty() {
        rows.push(format!("Then change at {}", later.join(", then ")));
    }

    let refresh_in = match now_on {
        None => 0,
        Some(n) if n < v.depart_at - 30 * 60 => v.depart_at - 30 * 60 - n,
        Some(n) if n < v.arrive_at => 60,
        Some(n) => (v.arrive_at + KEEP_AFTER_ARRIVAL - n).max(0) + 60,
    };
    let live_text = match live_state {
        _ if now_on.is_none() => "",
        LiveState::Off => "",
        LiveState::Failed => ", live info didn't load",
        LiveState::Loaded(_) => ", live",
    };
    WidgetView { title, rows, footer: format!("Worked out at {}{live_text}", clock(now)), can_flip: false, warning: String::new(), refresh_in }
}

/// "5 min" or "1 h 5 min", rounded up to the minute.
fn minutes(secs: Seconds) -> String {
    let m = (secs.max(0) + 59) / 60;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn widget_lists_next_trains_and_flips() {
        let favs = vec![Favourite::new("Westall", "Upfield")];
        let d = Date::from_ymd(2026, 12, 14);
        let mut s = Session::default();
        let empty = widget_view(&mut s, &[], 0, false, d, 0, LiveState::Off);
        assert!(!empty.can_flip && empty.rows[0].starts_with("Save a trip"));
        let no_feed = widget_view(&mut s, &favs, 0, false, d, 0, LiveState::Off);
        assert_eq!(no_feed.title, "Westall → Upfield");
        assert!(no_feed.rows[0].contains("download the timetable"));

        s.set_feed(Arc::new(crate::session::tests::feed()));
        let w = widget_view(&mut s, &favs, 5, false, d, 7 * 3600 + 55 * 60, LiveState::Off);
        assert_eq!(w.rows[0], "08:00 → 09:26  in 5 min\nChange at Arden, walk to North Melbourne", "{w:?}");
        assert_eq!(w.footer, "Worked out at 07:55");
        assert!(w.can_flip);
        assert_eq!(w.encode().split('\u{1e}').count(), 5 + w.rows.len());

        // Live news: the Upfield train is 3 min late.
        let mut feed = LiveFeed::default();
        feed.delays.insert("u1".into(), crate::live::TripDelay { next: Some(180), ..Default::default() });
        let w = widget_view(&mut s, &favs, 0, false, d, 7 * 3600 + 55 * 60, LiveState::Loaded(&feed));
        assert!(w.rows[0].starts_with("08:00 → ") && w.rows[0].contains(" · "), "{w:?}");
        assert!(w.footer.starts_with("Worked out at 07:55, "), "{w:?}");
        // A cancelled train is left out of live plans.
        feed.cancelled.insert("u1".into());
        let w = widget_view(&mut s, &favs, 0, false, d, 7 * 3600 + 55 * 60, LiveState::Loaded(&feed));
        assert_eq!(w.rows, vec!["No more trains today in the timetable."]);

        // The way back has no trains in this tiny timetable.
        let back = widget_view(&mut s, &favs, 0, true, d, 7 * 3600, LiveState::Failed);
        assert_eq!(back.title, "Upfield → Westall");
        assert_eq!(back.rows.len(), 1);
    }

    #[test]
    fn widget_follows_the_pinned_trip() {
        let d = Date::from_ymd(2026, 12, 14);
        let mut s = Session::default();
        let trip = CurrentTrip {
            from: "Westall".into(),
            to: "Upfield".into(),
            time: 7 * 3600 + 55 * 60,
            date: d,
            label: "Change at Arden, walk to North Melbourne".into(),
            depart_at: 8 * 3600,
            arrive_at: 9 * 3600 + 26 * 60,
        };
        let no_feed = pinned_view(&mut s, &trip, d, 0, LiveState::Off);
        assert_eq!(no_feed.title, "Pinned: Westall → Upfield");
        assert!(!no_feed.can_flip && no_feed.rows[0].contains("download the timetable"));

        s.set_feed(Arc::new(crate::session::tests::feed()));
        let show = |s: &mut Session, today: Date, now: Seconds| {
            let w = pinned_view(s, &trip, today, now, LiveState::Off);
            println!("{now}: {w:#?}");
            w
        };
        // Before it leaves: where to board, and a redraw half an hour before.
        let w = show(&mut s, d, 7 * 3600);
        assert!(w.rows[0].starts_with("Board at Westall") && w.rows[0].contains("at 08:00"), "{w:?}");
        assert!(w.rows[1].starts_with("Leaves in 1 h 0 min · 08:00 → 09:26\nChange at Arden"), "{w:?}");
        assert_eq!(w.refresh_in, 30 * 60);
        assert!(!w.can_flip);
        assert_eq!(w.encode().split('\u{1e}').count(), 5 + w.rows.len());
        // On the train: where to get off and the next stop, redrawn every minute.
        let w = show(&mut s, d, 8 * 3600 + 60);
        assert!(w.rows[0].starts_with("Get off at ") && w.rows[0].contains("Next stop"), "{w:?}");
        assert!(w.rows[1].starts_with("Arrives in "), "{w:?}");
        assert_eq!(w.refresh_in, 60);
        // Arrived, then dropped half an hour later.
        let w = show(&mut s, d, 9 * 3600 + 30 * 60);
        assert_eq!(w.rows[0], "You've arrived at Upfield.");
        assert!(w.rows[1].starts_with("Arrived"));
        assert!(w.refresh_in > 25 * 60 && w.refresh_in < 30 * 60, "{w:?}");
        // The day before: the date, and where to board first.
        let w = show(&mut s, d.add_days(-1), 20 * 3600);
        assert!(w.rows[0].starts_with("Board at Westall"), "{w:?}");
        assert!(w.rows[1].starts_with("Tomorrow · 08:00 → 09:26"), "{w:?}");
        assert_eq!(w.refresh_in, 0);
        // A trip the timetable no longer has.
        let gone = CurrentTrip { label: "Nope".into(), ..trip.clone() };
        let w = pinned_view(&mut s, &gone, d, 7 * 3600, LiveState::Off);
        assert!(w.rows[0].contains("isn't in the timetable"), "{w:?}");
    }
}