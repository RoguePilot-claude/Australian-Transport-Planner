//! Trips that leave late, and trips either side of midnight, as the Pinned tab, the widget,
//! the alerts and Earlier trains see them.

use std::sync::Arc;
use trainplanner_core::current::CurrentTrip;
use trainplanner_core::favourites::Favourite;
use trainplanner_core::gtfs::*;
use trainplanner_core::live::{LiveFeed, TripDelay};
use trainplanner_core::savedwatch::saved_news;
use trainplanner_core::session::{next_step, riding_leg, OptionView, Session};
use trainplanner_core::widget::{pinned_late, pinned_news, pinned_view, Body, LiveState, PinnedCard, WidgetView};
use trainplanner_core::{Date, Seconds};

fn hm(h: i32, m: i32) -> Seconds {
    h * 3600 + m * 60
}

fn dec(day: u32) -> Date {
    Date::from_ymd(2026, 12, day)
}

/// A train every day: its id, its route and the (stop, time)s it calls at.
type Train<'a> = (&'a str, u32, &'a [(u32, Seconds)]);

fn session(stops: &[&str], trains: &[Train]) -> Session {
    let stop = |id: &&str| Stop { id: id.to_string(), name: id.to_string(), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
    let route = |id: &str| Route { id: id.into(), short_name: id.into(), long_name: id.into(), color: None, mode: Mode::Train };
    let times: Vec<Vec<StopTime>> = trains.iter().map(|t| t.2.iter().map(|&(stop, at)| StopTime { stop, arrival: at, departure: at }).collect()).collect();
    let mut s = Session::default();
    s.set_feed(Arc::new(Feed {
        stops: stops.iter().map(stop).collect(),
        routes: vec![route("A"), route("B")],
        trips: trains.iter().map(|t| Trip { id: t.0.into(), route: t.1, service: 0, headsign: "Sage".into() }).collect(),
        stop_times: times.into(),
        services: vec!["S".into()],
        calendars: vec![Calendar { service: 0, days: 0x7f, start: dec(1), end: dec(31) }],
        ..Default::default()
    }));
    s
}

fn first(s: &mut Session, date: Date, time: Seconds, arrive_by: bool) -> OptionView {
    s.plan_trains(date, "Pear", "Sage", time, arrive_by, 1).unwrap().remove(0)
}

fn pin(v: &OptionView, date: Date, time: Seconds) -> CurrentTrip {
    CurrentTrip {
        from: "Pear".into(),
        to: "Sage".into(),
        time,
        date,
        label: v.label.clone(),
        depart_at: v.depart_at,
        arrive_at: v.arrive_at,
        trips: v.trip_ids.clone(),
        rides: vec![],
        ride_only: false,
        ride_label: String::new(),
        late_by: 0,
    }
}

fn card(w: WidgetView) -> PinnedCard {
    match w.body {
        Body::Pinned(c) => c,
        b => panic!("{b:?}"),
    }
}

const NIGHT: &[Train] = &[("early", 0, &[(0, 5 * 3600), (1, 5 * 3600 + 1800)]), ("late", 0, &[(0, 23 * 3600 + 1800), (1, 24 * 3600 + 600)])];

#[test]
fn a_pin_for_just_after_midnight_is_followed_from_the_evening_before() {
    let mut s = session(&["Pear", "Sage"], NIGHT);
    // In by 00:15 on the 15th: the 23:30 on the 14th.
    let v = first(&mut s, dec(15), hm(0, 15), true);
    let trip = pin(&v, dec(15), hm(0, 15));
    assert_eq!((trip.depart_at, trip.leaves_on()), (hm(-1, 30), dec(14)));
    let mut feed = LiveFeed::default();
    feed.cancelled.insert("late".into());
    feed.start_dates.insert("late".into(), dec(14));
    let c = card(pinned_view(&mut s, &trip, dec(14), hm(23, 15), LiveState::Loaded(&feed)));
    assert_eq!(c.badge, "Leaves in 15 min");
    assert!(c.broken.contains("cancelled"), "{c:?}");
    assert!(pinned_news(&mut s, &trip, dec(14), hm(23, 15), Some(&feed)).key.contains("Cancelled"));
    // Not looked at live until an hour before, and over half an hour after it gets in.
    assert_eq!(pinned_news(&mut s, &trip, dec(14), hm(20, 0), None).refresh_in, hm(2, 30));
    assert!(trip.is_current(dec(15), hm(0, 40)) && !trip.is_current(dec(15), hm(0, 41)));
}

#[test]
fn a_pin_leaving_soon_after_midnight_gets_its_news_before_it() {
    let mut s = session(&["Pear", "Sage"], &[("x", 0, &[(0, 600), (1, 1800)])]);
    let trip = pin(&first(&mut s, dec(15), 300, false), dec(15), 300);
    let mut feed = LiveFeed::default();
    feed.cancelled.insert("x".into());
    feed.start_dates.insert("x".into(), dec(15));
    assert!(pinned_news(&mut s, &trip, dec(14), hm(23, 30), Some(&feed)).key.contains("Cancelled"));
    // The rest of the day before it's simply tomorrow's trip.
    assert_eq!(trip.now_on(dec(14), hm(12, 0)), None);
    assert_eq!(card(pinned_view(&mut s, &trip, dec(14), hm(12, 0), LiveState::Off)).badge, "Tomorrow");
}

#[test]
fn a_pin_for_the_first_train_after_tonight_says_tomorrow() {
    let mut s = session(&["Pear", "Sage"], NIGHT);
    let trip = pin(&first(&mut s, dec(14), hm(23, 45), false), dec(14), hm(23, 45));
    assert_eq!((trip.depart_at, trip.leaves_on()), (hm(29, 0), dec(15)));
    assert_eq!(card(pinned_view(&mut s, &trip, dec(13), hm(12, 0), LiveState::Off)).badge, "Tue 2026-12-15");
}

#[test]
fn earlier_trains_go_back_past_midnight() {
    let mut s = session(&["Pear", "Sage"], &[("l1", 0, &[(0, 23 * 3600 + 1800), (1, 24 * 3600 + 600)]), ("l2", 0, &[(0, 24 * 3600 + 1200), (1, 24 * 3600 + 3000)])]);
    let shown = first(&mut s, dec(15), hm(0, 15), false);
    assert_eq!(shown.depart_at, hm(0, 20));
    // Below 0: the app plans the day before from there.
    assert_eq!(s.leave_for_earlier_trains(dec(15), "Pear", "Sage", shown.arrive_at, 1), Some(hm(-1, 30)));
    assert_eq!(first(&mut s, dec(14), hm(23, 30), false).depart_at, hm(23, 30));
}

#[test]
fn a_late_train_still_to_leave_is_waited_for() {
    let mut s = session(&["Pear", "Sage"], &[("x", 0, &[(0, 8 * 3600), (1, 8 * 3600 + 1800)])]);
    let trip = pin(&first(&mut s, dec(14), hm(7, 55), false), dec(14), hm(7, 55));
    let mut feed = LiveFeed::default();
    feed.delays.insert("x".into(), TripDelay { next: Some(600), ..Default::default() });
    let c = card(pinned_view(&mut s, &trip, dec(14), hm(8, 5), LiveState::Loaded(&feed)));
    assert_eq!(c.badge, "Leaves in 5 min");
    assert!(c.step.starts_with("Board at Pear at 08:10"), "{}", c.step);
    let (v, _) = s.find_pinned_trip(&trip, Some(&feed)).unwrap();
    assert_eq!((v.due_departure(), v.due_arrival()), (hm(8, 10), hm(8, 40)));
    assert!(next_step(&v, hm(8, 5)).starts_with("Board at Pear in 5 min"));
}

#[test]
fn a_train_late_only_further_on_still_leaves_on_time() {
    let mut s = session(&["Pear", "Sage"], &[("x", 0, &[(0, 8 * 3600), (1, 8 * 3600 + 1800)])]);
    let trip = pin(&first(&mut s, dec(14), hm(7, 55), false), dec(14), hm(7, 55));
    let mut feed = LiveFeed::default();
    let by_stop = [("Pear".to_string(), 0), ("Sage".to_string(), 600)].into_iter().collect();
    feed.delays.insert("x".into(), TripDelay { by_stop, next: Some(0), ..Default::default() });
    let (v, _) = s.find_pinned_trip(&trip, Some(&feed)).unwrap();
    assert_eq!((v.due_departure(), v.due_arrival()), (hm(8, 0), hm(8, 40)));
    assert!(next_step(&v, hm(7, 55)).starts_with("Board at Pear in 5 min"));
    assert_eq!(riding_leg(&v, hm(8, 1)), Some(0));
    assert_eq!(card(pinned_view(&mut s, &trip, dec(14), hm(8, 1), LiveState::Loaded(&feed))).badge, "Arrives in 39 min");
    assert_eq!(pinned_late(&mut s, &trip, dec(14), hm(8, 1), &feed), Some(600));
}

#[test]
fn a_saved_trips_alert_is_not_about_a_train_that_has_gone() {
    let (a1, a2): (&[_], &[_]) = (&[(0, 28_800), (1, 30_000)], &[(0, 30_000), (1, 31_200)]);
    let (b1, b2): (&[_], &[_]) = (&[(1, 30_600), (2, 31_800)], &[(1, 31_800), (2, 33_000)]);
    let mut s = session(&["Pear", "Mint", "Sage"], &[("a1", 0, a1), ("a2", 0, a2), ("b1", 1, b1), ("b2", 1, b2)]);
    let mut feed = LiveFeed::default();
    feed.delays.insert("a1".into(), TripDelay { next: Some(0), ..Default::default() });
    feed.delays.insert("b1".into(), TripDelay { next: Some(900), ..Default::default() });
    let trips = [Favourite::new("Pear", "Sage")];
    // The 08:00 left on time; its connection being late is no news for someone leaving now.
    let n = saved_news(&mut s, &trips, false, dec(14), hm(8, 10), &feed);
    assert!(!n.text.contains("the 08:00"), "{n:?}");
    // The first train itself late and still to leave is.
    feed.delays.insert("a1".into(), TripDelay { next: Some(900), ..Default::default() });
    let n = saved_news(&mut s, &trips, false, dec(14), hm(8, 10), &feed);
    assert!(n.text.contains("the 08:00"), "{n:?}");
}
