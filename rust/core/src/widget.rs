//! The home-screen widget: the trip you've pinned, step by step, or else the next trains for
//! one saved trip, as plain fields. The Android crate fills these into the widget's views.

use crate::current::{CurrentTrip, KEEP_AFTER_ARRIVAL};
use crate::favourites::Favourite;
use crate::live::{self, LiveFeed, LiveLevel};
use crate::session::{OptionView, Session};
use crate::{clock, Date, Seconds};

/// Trains each home-screen widget shows at most: the small Next train widget (the next one
/// big and the one after), Next trains, and the Departure board.
pub const ROWS_SMALL: usize = 2;
pub const ROWS: usize = 3;
pub const ROWS_BOARD: usize = 6;

/// How a badge or line is coloured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    /// On time, per the live feed.
    Good,
    /// Running late.
    Late,
    /// Cancelled, or another problem.
    Bad,
}

impl Tone {
    fn code(self) -> &'static str {
        match self {
            Tone::Plain => "",
            Tone::Good => "good",
            Tone::Late => "late",
            Tone::Bad => "bad",
        }
    }
}

/// One train on a saved trip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrainRow {
    /// "08:00" and "09:26".
    pub depart: String,
    pub arrive: String,
    /// When it leaves: "5 min", "now", "1 h 5 min".
    pub badge: String,
    /// The option's name ("Change at Arden, walk to North Melbourne").
    pub label: String,
    /// "Platform 1 · 1 change · on time".
    pub detail: String,
    pub tone: Tone,
}

/// The pinned trip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PinnedCard {
    /// "Leaves in 5 min", "Arrives in 20 min", "Arrived", "Tomorrow".
    pub badge: String,
    /// "08:00 → 09:10 · 70 min · 1 change".
    pub times: String,
    /// What to do next.
    pub step: String,
    /// "Then change at Flinders Street at 08:34, platform 5", or empty.
    pub then: String,
    /// The option's name, with live news when there is some.
    pub label: String,
    pub tone: Tone,
    /// Why the trip no longer works ("The 08:00 Cranbourne train from Westall is
    /// cancelled"), or empty while it does.
    pub broken: String,
}

/// Where a pinned trip that no longer works can be planned again from.
#[derive(Clone, Debug, PartialEq)]
pub struct Trouble {
    /// What's wrong, in a sentence.
    pub what: String,
    /// The station to plan from: where the cancelled train or the change you'd miss leaves.
    pub from: String,
    /// Seconds after midnight of the trip's day when you'll be there: now, or when the leg
    /// before gets you there.
    pub at: Seconds,
}

/// The first train still to come, or under way, on `v` that's cancelled or that delays make
/// you miss, at `now_on` (seconds after midnight of the trip's day).
pub fn trouble(v: &OptionView, now_on: Seconds) -> Option<Trouble> {
    let delays = v.leg_delays();
    let i = (0..v.legs.len()).find(|&i| {
        let l = &v.legs[i];
        l.kind != "walk" && now_on < l.end + delays[i] && l.live_level == LiveLevel::Problem
    })?;
    let l = &v.legs[i];
    let what = if l.live == "Cancelled" {
        format!("The {} {} from {} is cancelled", clock(l.start), l.what, l.from)
    } else {
        format!("You may miss the {} {} from {}: the one before is late", clock(l.start), l.what, l.from)
    };
    // The next one on the same way, if there is one: you may only lose a few minutes.
    let what = if l.backup.is_empty() { what } else { format!("{what}. {}", l.backup) };
    // You get to that station on the leg before it, if you're not past it yet.
    let reach = v.legs[..i].iter().rev().find(|p| p.kind != "walk").map_or(Seconds::MIN, |p| p.end);
    // A walk to it is part of the new plan, so plan from where the walk starts.
    let (from, reach) = match i.checked_sub(1).map(|j| &v.legs[j]) {
        Some(w) if w.kind == "walk" && now_on < w.start => (w.from.clone(), w.start),
        _ => (l.from.clone(), reach),
    };
    Some(Trouble { what, from, at: now_on.max(reach) })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    /// One line of text, such as how to get started.
    Message(String),
    Trains(Vec<TrainRow>),
    Pinned(PinnedCard),
}

impl Default for Body {
    fn default() -> Self {
        Body::Message(String::new())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WidgetView {
    pub title: String,
    pub body: Body,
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
        WidgetView { title, body: Body::Message(text.to_string()), can_flip, ..Default::default() }
    }

    /// The view as one string for the trip across to the widget's Java code, split by
    /// U+001E: title, footer, "1" or "0" for the way-back button, the warning, the seconds
    /// until the next redraw, the kind ("message", "trains" or "pinned"), then one part per
    /// item: the message; each train as depart, arrive, badge, label, detail, tone; or the
    /// pinned trip as badge, times, step, then, label, tone. An item's fields are split by
    /// U+001F, and tones are "", "good", "late" or "bad".
    pub fn encode(&self) -> String {
        let clean = |s: &str| s.replace(['\u{1e}', '\u{1f}'], " ");
        let mut parts = vec![
            clean(&self.title),
            clean(&self.footer),
            if self.can_flip { "1" } else { "0" }.to_string(),
            clean(&self.warning),
            self.refresh_in.max(0).to_string(),
        ];
        let fields = |f: &[&str]| f.iter().map(|x| clean(x)).collect::<Vec<_>>().join("\u{1f}");
        match &self.body {
            Body::Message(m) => {
                parts.push("message".into());
                parts.push(clean(m));
            }
            Body::Trains(rows) => {
                parts.push("trains".into());
                for r in rows {
                    parts.push(fields(&[&r.depart, &r.arrive, &r.badge, &r.label, &r.detail, r.tone.code()]));
                }
            }
            Body::Pinned(c) => {
                parts.push("pinned".into());
                parts.push(fields(&[&c.badge, &c.times, &c.step, &c.then, &c.label, c.tone.code(), &c.broken]));
            }
        }
        parts.join("\u{1e}")
    }
}

/// The live news on option `v` in a few words ("on time", "3 min late", "cancelled"), and
/// its tone.
fn news(v: &OptionView) -> (String, Tone) {
    // Alerts on a trip running on time (or with no live news of its trains): said, in the
    // alert's tone, as the trip's own news is fine.
    if matches!(v.live_level, LiveLevel::None | LiveLevel::OnTime) && !v.alerts.is_empty() {
        let said: Vec<String> = v.live_summary.split(". ").map(first_sentence).filter(|p| !p.is_empty()).collect();
        return (said.join(", "), Tone::Late);
    }
    match v.live_level {
        LiveLevel::None => (String::new(), Tone::Plain),
        _ if v.live_summary.contains("cancelled") => ("cancelled".into(), Tone::Bad),
        LiveLevel::OnTime => ("on time".into(), Tone::Good),
        LiveLevel::Late => (first_sentence(&v.live_summary), Tone::Late),
        LiveLevel::Problem => (first_sentence(&v.live_summary), Tone::Bad),
    }
}

fn first_sentence(s: &str) -> String {
    let first = s.split(". ").next().unwrap_or_default().trim_end_matches('.');
    let mut c = first.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

fn changes(v: &OptionView) -> String {
    match v.changes.as_str() {
        "0" => "direct".to_string(),
        "1" => "1 change".to_string(),
        n => format!("{n} changes"),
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

/// The next `rows` trains for `favs[choice]` (or the first saved trip), the way back when
/// `reverse`, leaving after `now` on `date`. `session` must already have the timetable.
#[allow(clippy::too_many_arguments)]
pub fn widget_view(
    session: &mut Session,
    favs: &[Favourite],
    choice: usize,
    reverse: bool,
    rows: usize,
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
            "ATP".into(),
            "Set home and work in the app's Settings, or save a trip, to see its next departures here.",
            false,
        );
    };
    let (from, to) = if reverse { (&fav.to, &fav.from) } else { (&fav.from, &fav.to) };
    let title = format!("{from} → {to}");
    if !session.has_feed() {
        return WidgetView::message(title, "Open ATP and download the timetable first.", true);
    }
    session.set_live(date, live);
    // One row per departure, with its quickest way there; planning again from just after the
    // last one found until there are enough.
    let mut trains: Vec<OptionView> = Vec::new();
    let mut times_live = false;
    let mut from_time = now;
    let wanted = rows.max(1);
    for round in 0..wanted + 1 {
        let mut views = match session.plan(date, from, to, from_time) {
            Ok(v) => v,
            Err(e) if round == 0 => return WidgetView::message(title, &format!("{e} in today's timetable."), true),
            Err(_) => break,
        };
        session.apply_live(&mut views, live);
        times_live |= session.planned_live();
        let before = trains.len();
        for v in views.into_iter().filter(|v| v.has_journey) {
            match trains.iter_mut().find(|t| t.depart_at == v.depart_at) {
                Some(t) if v.arrive_at < t.arrive_at => *t = v,
                Some(_) => {}
                None => trains.push(v),
            }
        }
        trains.sort_by_key(|v| v.depart_at);
        let Some(last) = trains.last() else { break };
        if trains.len() >= wanted || trains.len() == before {
            break;
        }
        from_time = last.depart_at + 60;
    }
    trains.truncate(wanted);
    if trains.is_empty() {
        return WidgetView::message(title, "No more services today in the timetable.", true);
    }
    let shown = trains
        .iter()
        .map(|v| {
            let (news, tone) = news(v);
            let mut detail = Vec::new();
            if !v.platform.is_empty() {
                detail.push(format!("Platform {}", v.platform));
            }
            detail.push(changes(v));
            if !news.is_empty() {
                detail.push(news);
            }
            TrainRow {
                depart: clock(v.depart_at),
                arrive: v.arrive.clone(),
                badge: if v.depart_at <= now { "now".into() } else { minutes(v.depart_at - now) },
                label: v.label.clone(),
                detail: detail.join(" · "),
                tone,
            }
        })
        .collect();
    let live_text = match live_state {
        LiveState::Off => "",
        LiveState::Failed => ", live info didn't load",
        LiveState::Loaded(_) if times_live => ", with live times",
        LiveState::Loaded(_) => ", live",
    };
    WidgetView {
        title,
        body: Body::Trains(shown),
        footer: format!("Worked out at {}{live_text}", clock(now)),
        can_flip: true,
        refresh_in: trains_refresh_in(trains[0].depart_at - now),
        ..Default::default()
    }
}

/// When to redraw a list of trains whose first leaves in `wait` seconds: every minute in
/// the last half hour, so its countdown stays true and it goes once it's left.
fn trains_refresh_in(wait: Seconds) -> Seconds {
    if wait > 30 * 60 {
        wait - 30 * 60
    } else {
        60
    }
}

/// The trip you've pinned, `trip`, at `now` on `today`: what to do next, when it leaves or
/// gets in, and where you change after that. `session` must already have the timetable.
pub fn pinned_view(session: &mut Session, trip: &CurrentTrip, today: Date, now: Seconds, live_state: LiveState) -> WidgetView {
    let (from, to) = trip.ends();
    let title = format!("{from} → {to}");
    if !session.has_feed() && !trip.ride_only {
        return WidgetView::message(title, "Open ATP and download the timetable first.", false);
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
    // The trip as timetabled with the live news laid over it, so a cancelled train shows as
    // cancelled rather than the trip going missing.
    let Some((v, _)) = session.find_pinned_trip(trip, live) else {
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
    // Each leg as it's now due: a late train is still the one you're on.
    let delays = v.leg_delays();
    let arrives = v.due_arrival();
    let current = (0..v.legs.len()).find(|&i| n < v.legs[i].end + delays[i]);
    let step = match current.map(|i| (i, &v.legs[i])) {
        None if now_on.is_some() => format!("You've arrived at {}.", v.legs.last().map(|l| l.to.as_str()).unwrap_or(&trip.to)),
        None => String::new(),
        Some((i, l)) if l.kind == "walk" => match v.legs.get(i + 1) {
            Some(next) if next.kind == "bike" => format!("{}, then ride to {} at {}", l.what, next.to, clock(next.start)),
            Some(next) => format!("{}, then board at {} for {}{}", l.what, clock(next.start), next.what, platform(&next.platform)),
            None => format!("{}, arriving {}", l.what, clock(l.end)),
        },
        // A bike or scooter leg: riding, not boarding and getting off.
        Some((_, l)) if l.kind == "bike" && n < l.start => format!("Set off at {}: ride to {}", clock(l.start), l.to),
        Some((_, l)) if l.kind == "bike" => format!("Riding to {}, there at {}", l.to, clock(l.end)),
        Some((i, l)) if n < l.start + delays[i] => format!("Board at {}{} at {}: {}", l.from, platform(&l.platform), clock(l.start), l.what),
        Some((i, l)) => {
            let off = format!("Get off at {}{} at {}", l.to, platform(&l.to_platform), clock(l.end + delays[i]));
            match l.stops.iter().find(|s| s.at + delays[i] > n) {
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
        Some(n) if n >= arrives => "Arrived".to_string(),
        Some(n) if n >= v.depart_at + delays.first().copied().unwrap_or(0) => format!("Arrives in {}", minutes(arrives - n)),
        Some(n) => format!("Leaves in {}", minutes(v.depart_at - n)),
    };
    let (news, tone) = news(&v);
    // The trains, trams and buses after the one you're on or waiting for.
    // A ride's bike or scooter legs: "ride to ..." in their place among them.
    let mut later: Vec<String> = Vec::new();
    let mut ride_after = String::new();
    for l in v
        .legs
        .iter()
        .skip(current.map_or(v.legs.len(), |i| i + 1))
        .filter(|l| l.kind != "walk")
        .skip(usize::from(current.is_some_and(|i| v.legs[i].kind == "walk")))
    {
        if l.kind == "bike" {
            ride_after = format!("ride to {}", l.to);
        } else {
            later.push(format!("{} at {}{}", l.from, clock(l.start), platform(&l.platform)));
        }
    }
    let then = match (later.is_empty(), ride_after.is_empty()) {
        (true, true) => String::new(),
        (true, false) => format!("Then {ride_after}"),
        (false, true) => format!("Then change at {}", later.join(", then ")),
        (false, false) => format!("Then change at {}, then {ride_after}", later.join(", then ")),
    };
    let card = PinnedCard {
        badge: status,
        times: format!("{} → {} · {} min · {}", clock(v.depart_at), clock(v.arrive_at), v.minutes, changes(&v)),
        step,
        then,
        label: if news.is_empty() { v.label.clone() } else { format!("{} · {news}", v.label) },
        tone,
        broken: now_on.and_then(|n| trouble(&v, n)).map(|t| t.what).unwrap_or_default(),
    };

    let refresh_in = match now_on {
        None => 0,
        Some(n) if n < v.depart_at - 30 * 60 => v.depart_at - 30 * 60 - n,
        Some(n) if n < arrives => 60,
        Some(n) => (arrives + KEEP_AFTER_ARRIVAL - n).max(0) + 60,
    };
    let live_text = match live_state {
        _ if now_on.is_none() => "",
        LiveState::Off => "",
        LiveState::Failed => ", live info didn't load",
        LiveState::Loaded(_) => ", live",
    };
    WidgetView {
        title,
        body: Body::Pinned(card),
        footer: format!("Worked out at {}{live_text}", clock(now)),
        can_flip: false,
        warning: String::new(),
        refresh_in,
    }
}

/// What a notification about the pinned trip should say: live news on its own trains and
/// lines only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PinNews {
    /// What the news is about, so a notification makes a sound only when this changes (not
    /// when a delay goes from 6 to 7 minutes). Empty when there's nothing to tell.
    pub key: String,
    pub title: String,
    pub text: String,
    /// Seconds until it's worth looking again, 0 once the trip is over.
    pub refresh_in: Seconds,
}

/// Delays shorter than this aren't worth a notification.
pub const NOTIFY_LATE_MIN: i32 = 3;
/// Live news is watched from this long before the trip leaves until it arrives.
pub const WATCH_BEFORE: Seconds = 60 * 60;
/// How long past its expected arrival the live feed is still asked about a trip.
const ARRIVAL_GRACE: Seconds = 3 * 60;
/// How often to look while watching.
pub const WATCH_EVERY: Seconds = 2 * 60;

/// Live news on the pinned `trip` at `now` on `today`, with `feed`: cancelled trains,
/// changes you may miss, delays of [NOTIFY_LATE_MIN] minutes or more and service alerts on
/// its lines and stations. Nothing outside the hour before it leaves until it arrives.
pub fn pinned_news(session: &mut Session, trip: &CurrentTrip, today: Date, now: Seconds, feed: Option<&LiveFeed>) -> PinNews {
    const DAY: Seconds = 24 * 3600;
    // Seconds after midnight of the trip's day; negative for a day ahead.
    let now_on = now + (today.0 - trip.date.0) * DAY;
    // Arrived: no news, but look once more when the pin is due to come off, so it's cleared
    // even with the app closed.
    let arrived = |at: Seconds| {
        let off = at + KEEP_AFTER_ARRIVAL - now_on;
        PinNews { refresh_in: if off >= 0 { off + 60 } else { 0 }, ..Default::default() }
    };
    // When it was last known to get in. The feed is looked at for a few minutes past that too,
    // in case the train has lost more time since.
    let expected = trip.arrive_at + trip.late_by;
    if now_on >= expected + if trip.ride_only { 0 } else { ARRIVAL_GRACE } {
        return arrived(expected);
    }
    let watch_from = trip.depart_at - WATCH_BEFORE;
    if now_on < watch_from {
        return PinNews { refresh_in: watch_from - now_on, ..Default::default() };
    }
    let mut news = PinNews { refresh_in: WATCH_EVERY, ..Default::default() };
    let Some(feed) = feed else { return news };
    let over = now_on >= expected;
    if !session.has_feed() || !(0..=1).contains(&(today.0 - trip.date.0)) {
        return if over { arrived(expected) } else { news };
    }
    // The trip as timetabled, with the live news laid over it: planning on live times would
    // leave out a cancelled train, and the trip with it.
    // A ride alone has no trains to have news about.
    if trip.ride_only {
        return news;
    }
    let Some(v) = session.find_pinned(trip.date, &trip.from, &trip.to, trip.depart_at, &trip.label, &trip.trips, Some(feed)) else {
        return if over { arrived(expected) } else { news };
    };
    if now_on >= v.due_arrival() {
        return arrived(v.due_arrival());
    }
    let delays = v.leg_delays();
    // Each train still to come or under way, with its news.
    let mut lines = Vec::new();
    let mut key = Vec::new();
    let mut worst = "";
    for (i, l) in v.legs.iter().enumerate() {
        if l.kind == "walk" || now_on >= l.end + delays[i] {
            continue;
        }
        let late_min: i32 = l.live.split_whitespace().find_map(|w| w.parse().ok()).unwrap_or(0);
        let early = l.live.contains("early");
        let tell = match l.live_level {
            LiveLevel::Problem => {
                worst = if l.live == "Cancelled" { "train cancelled" } else { "you may miss a change" };
                true
            }
            LiveLevel::Late if late_min >= NOTIFY_LATE_MIN => {
                if worst.is_empty() {
                    worst = if early { "leaving early" } else { "running late" };
                }
                key.push(format!("{i}:{}{}", if early { "early" } else { "late" }, late_min / 5));
                true
            }
            _ => false,
        };
        if tell {
            if l.live_level == LiveLevel::Problem {
                key.push(format!("{i}:{}", l.live));
            }
            let backup = if l.live_level == LiveLevel::Problem && !l.backup.is_empty() { format!(" {}.", l.backup) } else { String::new() };
            lines.push(format!("{} from {} at {}: {}{backup}", l.what, l.from, clock(l.start), first_sentence(&l.live)));
        }
    }
    if !lines.is_empty() {
        if let Some(a) = v.live_summary.split(". ").find(|p| p.starts_with("Arrives about")) {
            lines.push(format!("{a}."));
        }
    }
    for (header, _) in &v.alerts {
        key.push(format!("alert:{header}"));
        lines.push(format!("Alert: {header}"));
        if worst.is_empty() {
            worst = "service alert";
        }
    }
    if lines.is_empty() {
        return news;
    }
    news.key = key.join("|");
    news.title = if v.live_level == LiveLevel::Problem && trouble(&v, now_on).is_some() {
        format!("{} → {} needs a new plan: {worst}", trip.ends().0, trip.ends().1)
    } else {
        format!("{} → {}: {worst}", trip.ends().0, trip.ends().1)
    };
    news.text = lines.join("\n");
    news
}

/// How late the pinned `trip` is now due to get in, by `feed`: None when the feed doesn't
/// say, so what was last known stands. Kept in [CurrentTrip::late_by].
pub fn pinned_late(session: &mut Session, trip: &CurrentTrip, today: Date, feed: &LiveFeed) -> Option<Seconds> {
    if trip.ride_only || !session.has_feed() || !(0..=1).contains(&(today.0 - trip.date.0)) {
        return None;
    }
    let (v, _) = session.find_pinned_trip(trip, Some(feed))?;
    let told = v.legs.iter().rev().find(|l| l.kind != "walk" && l.kind != "bike")?.live_due.is_some();
    told.then(|| (v.due_arrival() - v.arrive_at).clamp(0, live::MAX_DELAY))
}

/// The get-off alert for the pinned trip: a notification a few minutes before each stop
/// where you get off (to change, or at the end), as the cities' own apps give.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetOff {
    /// Which stop it's about ("getoff:2"); empty when none is due now.
    pub key: String,
    pub title: String,
    pub text: String,
    /// Seconds until it's worth looking again for the next one (0: no more to come).
    pub next_in: Seconds,
}

/// How long after a train is due at the stop the get-off alert stays up.
const GET_OFF_AFTER: Seconds = 90;

/// The get-off alert for the pinned `trip` at `now` on `today`, `before` seconds ahead of
/// each stop you get off at. Uses the live feed's word on how late each train runs, when
/// there is one; the timetable otherwise.
pub fn get_off(session: &mut Session, trip: &CurrentTrip, today: Date, now: Seconds, feed: Option<&LiveFeed>, before: Seconds) -> GetOff {
    const DAY: Seconds = 24 * 3600;
    let now_on = now + (today.0 - trip.date.0) * DAY;
    let out = GetOff::default();
    // The last train may run late, so look on past the timetabled arrival; [get_off_in]
    // goes by when each train is now due.
    if before <= 0 || trip.ride_only || now_on >= trip.arrive_at + GET_OFF_AFTER + live::MAX_DELAY || !session.has_feed() {
        return out;
    }
    let Some(mut v) = session.find_pinned(trip.date, &trip.from, &trip.to, trip.depart_at, &trip.label, &trip.trips, feed) else {
        return out;
    };
    if feed.is_none() && trip.late_by > 0 {
        if let Some(l) = v.legs.iter_mut().rfind(|l| l.kind != "walk" && l.kind != "bike") {
            l.live_due = Some(l.end + trip.late_by);
        }
    }
    get_off_in(&v, now_on, before)
}

/// [get_off] for the pinned trip's view `v`, `now_on` seconds after midnight of its day.
pub fn get_off_in(v: &OptionView, now_on: Seconds, before: Seconds) -> GetOff {
    let mut out = GetOff::default();
    // The trains, trams, buses and ferries: a bike or scooter leg has no stop to get off at.
    let rides: Vec<usize> = (0..v.legs.len()).filter(|&i| v.legs[i].kind != "walk" && v.legs[i].kind != "bike").collect();
    for (n, &i) in rides.iter().enumerate() {
        let l = &v.legs[i];
        // The live feed's word on when it reaches the stop (already the leg's own time when
        // the trip was planned on live times), else the timetable.
        let due = l.live_due.unwrap_or(l.end);
        let from = due - before;
        if now_on >= due + GET_OFF_AFTER {
            continue;
        }
        if now_on < from {
            out.next_in = from - now_on;
            return out;
        }
        let last = n + 1 == rides.len();
        let then = match v.legs.get(i + 1) {
            Some(next) if !last || next.kind == "walk" || next.kind == "bike" => format!(" Then {}.", lower_first(&next.what)),
            _ => String::new(),
        };
        let platform = if l.to_platform.is_empty() { String::new() } else { format!(", platform {}", l.to_platform) };
        let soon = if now_on >= due { "now".to_string() } else { format!("in about {}", minutes(due - now_on)) };
        out.key = format!("getoff:{i}");
        out.title = if last { format!("Your stop is next: {}", l.to) } else { format!("Get off at {} to change", l.to) };
        out.text = format!("{}: get off at {}{platform} {soon}, at {}.{then}", l.what, l.to, clock(due));
        out.next_in = due + GET_OFF_AFTER - now_on + 1;
        return out;
    }
    out
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

impl PinNews {
    /// As one string for the notification's Java code, split by U+001E: the seconds until the
    /// next look, the key, the title and the text.
    pub fn encode(&self) -> String {
        [self.refresh_in.max(0).to_string(), self.key.clone(), self.title.clone(), self.text.clone()]
            .map(|s| s.replace('\u{1e}', " "))
            .join("\u{1e}")
    }

    /// [PinNews::encode] with the get-off alert after it: its key, title and text, and the
    /// next look brought forward to when the next one is due; last, "1" when that next look
    /// is for a get-off alert (worth an exact alarm, where the phone allows one) and "0" when
    /// it's an ordinary look, which can wait a little to save battery.
    pub fn encode_with(&self, g: &GetOff) -> String {
        let mut n = self.clone();
        let exact = g.next_in > 0 && (n.refresh_in <= 0 || g.next_in < n.refresh_in);
        if exact {
            n.refresh_in = g.next_in;
        }
        let head = n.encode();
        let tail = [g.key.clone(), g.title.clone(), g.text.clone()].map(|s| s.replace('\u{1e}', " ")).join("\u{1e}");
        format!("{head}\u{1e}{tail}\u{1e}{}", if exact { "1" } else { "0" })
    }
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

    fn message(w: &WidgetView) -> &str {
        match &w.body {
            Body::Message(m) => m,
            b => panic!("not a message: {b:?}"),
        }
    }

    fn trains(w: &WidgetView) -> &[TrainRow] {
        match &w.body {
            Body::Trains(r) => r,
            b => panic!("not trains: {b:?}"),
        }
    }

    fn card(w: &WidgetView) -> &PinnedCard {
        match &w.body {
            Body::Pinned(c) => c,
            b => panic!("not a pinned trip: {b:?}"),
        }
    }

    #[test]
    fn widget_lists_next_trains_and_flips() {
        let favs = vec![Favourite::new("Westall", "Upfield")];
        let d = Date::from_ymd(2026, 12, 14);
        let mut s = Session::default();
        let empty = widget_view(&mut s, &[], 0, false, ROWS, d, 0, LiveState::Off);
        assert!(!empty.can_flip && message(&empty).starts_with("Set home and work"));
        assert_eq!(empty.encode().split('\u{1e}').nth(5), Some("message"));
        let no_feed = widget_view(&mut s, &favs, 0, false, ROWS, d, 0, LiveState::Off);
        assert_eq!(no_feed.title, "Westall → Upfield");
        assert!(message(&no_feed).contains("download the timetable"));

        s.set_feed(Arc::new(crate::session::tests::feed()));
        let w = widget_view(&mut s, &favs, 5, false, ROWS, d, 7 * 3600 + 55 * 60, LiveState::Off);
        let r = &trains(&w)[0];
        assert_eq!((r.depart.as_str(), r.arrive.as_str(), r.badge.as_str()), ("08:00", "09:26", "5 min"), "{w:?}");
        assert_eq!(r.label, "Change at Arden, walk to North Melbourne");
        assert_eq!(r.tone, Tone::Plain);
        assert!(r.detail.contains("change"), "{r:?}");
        assert_eq!(w.footer, "Worked out at 07:55");
        assert!(w.can_flip);
        let enc = w.encode();
        let parts: Vec<&str> = enc.split('\u{1e}').collect();
        assert_eq!(parts[5], "trains");
        assert_eq!(parts.len(), 6 + trains(&w).len());
        assert_eq!(parts[6].split('\u{1f}').count(), 6);
        // Each widget size asks for as many trains as it has room for, and gets no more.
        let one = widget_view(&mut s, &favs, 0, false, 1, d, 7 * 3600 + 55 * 60, LiveState::Off);
        assert_eq!(trains(&one).len(), 1);
        assert_eq!(trains(&one)[0], trains(&w)[0]);
        let board = widget_view(&mut s, &favs, 0, false, ROWS_BOARD, d, 7 * 3600 + 55 * 60, LiveState::Off);
        assert!((trains(&w).len()..=ROWS_BOARD).contains(&trains(&board).len()), "{board:?}");

        // Live news: the Upfield train is 3 min late.
        let mut feed = LiveFeed::default();
        feed.delays.insert("u1".into(), crate::live::TripDelay { next: Some(180), ..Default::default() });
        let w = widget_view(&mut s, &favs, 0, false, ROWS, d, 7 * 3600 + 55 * 60, LiveState::Loaded(&feed));
        let r = &trains(&w)[0];
        assert!(r.depart == "08:00" && r.tone != Tone::Plain, "{w:?}");
        assert!(w.footer.starts_with("Worked out at 07:55, "), "{w:?}");
        // A cancelled train is left out of live plans.
        feed.cancelled.insert("u1".into());
        let w = widget_view(&mut s, &favs, 0, false, ROWS, d, 7 * 3600 + 55 * 60, LiveState::Loaded(&feed));
        assert_eq!(message(&w), "No more services today in the timetable.");

        // The way back has no trains in this tiny timetable.
        let back = widget_view(&mut s, &favs, 0, true, ROWS, d, 7 * 3600, LiveState::Failed);
        assert_eq!(back.title, "Upfield → Westall");
        message(&back);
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
            trips: Vec::new(),
            rides: Vec::new(),
            ride_only: false,
            ride_label: String::new(),
            late_by: 0,
        };
        let no_feed = pinned_view(&mut s, &trip, d, 0, LiveState::Off);
        assert_eq!(no_feed.title, "Westall → Upfield");
        assert!(!no_feed.can_flip && message(&no_feed).contains("download the timetable"));

        s.set_feed(Arc::new(crate::session::tests::feed()));
        let show = |s: &mut Session, today: Date, now: Seconds| {
            let w = pinned_view(s, &trip, today, now, LiveState::Off);
            println!("{now}: {w:#?}");
            w
        };
        // Before it leaves: where to board, and a redraw half an hour before.
        let w = show(&mut s, d, 7 * 3600);
        let c = card(&w);
        assert!(c.step.starts_with("Board at Westall") && c.step.contains("at 08:00"), "{w:?}");
        assert_eq!(c.badge, "Leaves in 1 h 0 min");
        assert!(c.times.starts_with("08:00 → 09:26 · "), "{w:?}");
        assert_eq!(c.label, "Change at Arden, walk to North Melbourne");
        assert!(c.then.starts_with("Then change at North Melbourne"), "{w:?}");
        assert_eq!(w.refresh_in, 30 * 60);
        assert!(!w.can_flip);
        let enc = w.encode();
        let parts: Vec<&str> = enc.split('\u{1e}').collect();
        assert_eq!((parts[5], parts.len()), ("pinned", 7));
        assert_eq!(parts[6].split('\u{1f}').count(), 7);
        assert_eq!(c.broken, "");
        // On the train: where to get off and the next stop, redrawn every minute.
        let w = show(&mut s, d, 8 * 3600 + 60);
        let c = card(&w);
        assert!(c.step.starts_with("Get off at ") && c.step.contains("Next stop"), "{w:?}");
        assert!(c.badge.starts_with("Arrives in "), "{w:?}");
        assert_eq!(w.refresh_in, 60);
        // Arrived, then dropped half an hour later.
        let w = show(&mut s, d, 9 * 3600 + 30 * 60);
        let c = card(&w);
        assert_eq!(c.step, "You've arrived at Upfield.");
        assert_eq!(c.badge, "Arrived");
        assert!(c.then.is_empty());
        assert!(w.refresh_in > 25 * 60 && w.refresh_in < 30 * 60, "{w:?}");
        // The day before: the date, and where to board first.
        let w = show(&mut s, d.add_days(-1), 20 * 3600);
        let c = card(&w);
        assert!(c.step.starts_with("Board at Westall"), "{w:?}");
        assert_eq!(c.badge, "Tomorrow");
        assert_eq!(w.refresh_in, 0);
        // Pinned from a plan on live times, its first train running 4 minutes late: the
        // widget still finds that train, not the next one or none.
        let late = CurrentTrip { depart_at: 8 * 3600 + 4 * 60, ..trip.clone() };
        let w = pinned_view(&mut s, &late, d, 7 * 3600, LiveState::Off);
        assert!(card(&w).times.starts_with("08:00 → 09:26 · "), "{w:?}");
        // A trip the timetable no longer has.
        let gone = CurrentTrip { label: "Nope".into(), ..trip.clone() };
        let w = pinned_view(&mut s, &gone, d, 7 * 3600, LiveState::Off);
        assert!(message(&w).contains("isn't in the timetable"), "{w:?}");
    }

    #[test]
    fn pinned_news_only_for_the_trip_and_only_when_worth_it() {
        let d = Date::from_ymd(2026, 12, 14);
        let mut s = Session::default();
        s.set_feed(Arc::new(crate::session::tests::feed()));
        let trip = CurrentTrip {
            from: "Westall".into(),
            to: "Upfield".into(),
            time: 7 * 3600 + 55 * 60,
            date: d,
            label: "Change at Arden, walk to North Melbourne".into(),
            depart_at: 8 * 3600,
            arrive_at: 9 * 3600 + 26 * 60,
            trips: Vec::new(),
            rides: Vec::new(),
            ride_only: false,
            ride_label: String::new(),
            late_by: 0,
        };
        // Too early: look again an hour before it leaves. The day before too.
        let n = pinned_news(&mut s, &trip, d, 6 * 3600, None);
        assert_eq!((n.key.as_str(), n.refresh_in), ("", 3600));
        assert_eq!(pinned_news(&mut s, &trip, d.add_days(-1), 23 * 3600, None).refresh_in, 8 * 3600);
        // Over: stop looking.
        assert_eq!(pinned_news(&mut s, &trip, d, 10 * 3600, None), PinNews::default());
        // Arrived: quiet, and back when the pin comes off half an hour later.
        assert_eq!(pinned_news(&mut s, &trip, d, 9 * 3600 + 30 * 60, None).refresh_in, 26 * 60 + 60);
        // Watching, nothing to tell without live info or when on time.
        let mut feed = LiveFeed::default();
        let n = pinned_news(&mut s, &trip, d, 7 * 3600 + 30 * 60, Some(&feed));
        assert_eq!((n.key.as_str(), n.refresh_in), ("", WATCH_EVERY), "{n:?}");
        // A small delay isn't worth it; a bigger one is.
        feed.delays.insert("u1".into(), crate::live::TripDelay { next: Some(120), ..Default::default() });
        assert_eq!(pinned_news(&mut s, &trip, d, 7 * 3600 + 30 * 60, Some(&feed)).key, "");
        feed.delays.insert("u1".into(), crate::live::TripDelay { next: Some(6 * 60), ..Default::default() });
        let late = pinned_news(&mut s, &trip, d, 7 * 3600 + 30 * 60, Some(&feed));
        println!("{late:#?}");
        assert!(!late.key.is_empty() && late.title == "Westall → Upfield: running late", "{late:?}");
        assert!(late.text.contains("6 min late"), "{late:?}");
        // A minute more is the same news (no new sound); cancelled is new.
        feed.delays.insert("u1".into(), crate::live::TripDelay { next: Some(7 * 60), ..Default::default() });
        assert_eq!(pinned_news(&mut s, &trip, d, 7 * 3600 + 30 * 60, Some(&feed)).key, late.key);
        feed.cancelled.insert("u1".into());
        let gone = pinned_news(&mut s, &trip, d, 7 * 3600 + 30 * 60, Some(&feed));
        assert!(gone.key != late.key && gone.title == "Westall → Upfield needs a new plan: train cancelled", "{gone:?}");
        // The widget says so, and the new plan starts from Arden, where the walk to the
        // cancelled train starts, once you get there.
        let w = pinned_view(&mut s, &trip, d, 7 * 3600 + 30 * 60, LiveState::Loaded(&feed));
        assert!(card(&w).broken.ends_with("is cancelled"), "{w:?}");
        s.set_live(d, None);
        let v = s.trip_and_trains(d, "Westall", "Upfield", 8 * 3600, &trip.label, Some(&feed)).unwrap().0;
        let t = trouble(&v, 7 * 3600 + 30 * 60).unwrap();
        assert!(t.from == "Arden" && t.at > 8 * 3600, "{t:?}");
        assert_eq!(gone.encode().split('\u{1e}').count(), 4);
    }

    #[test]
    fn get_off_alerts_come_before_each_stop_you_leave_the_train_at() {
        use crate::session::LegView;
        let ride = |what: &str, to: &str, start: Seconds, end: Seconds, plat: &str| LegView {
            kind: "ride",
            what: what.into(),
            to: to.into(),
            start,
            end,
            to_platform: plat.into(),
            ..Default::default()
        };
        let walk = LegView { kind: "walk", what: "Walk 4 min to North Melbourne".into(), start: 8 * 3600 + 20 * 60, end: 8 * 3600 + 24 * 60, ..Default::default() };
        let v = OptionView {
            legs: vec![
                ride("Pakenham train to Sunbury", "Arden", 8 * 3600, 8 * 3600 + 20 * 60, "2"),
                walk,
                ride("Upfield train to Upfield", "Upfield", 8 * 3600 + 30 * 60, 9 * 3600, ""),
            ],
            ..Default::default()
        };
        // Before: nothing yet, look again when the first alert is due.
        let g = get_off_in(&v, 8 * 3600, 120);
        assert_eq!((g.key.as_str(), g.next_in), ("", 18 * 60));
        // Two minutes out: get off to change, with the platform and the walk next.
        let g = get_off_in(&v, 8 * 3600 + 18 * 60, 120);
        assert_eq!(g.key, "getoff:0");
        assert_eq!(g.title, "Get off at Arden to change");
        assert_eq!(g.text, "Pakenham train to Sunbury: get off at Arden, platform 2 in about 2 min, at 08:20. Then walk 4 min to North Melbourne.");
        // After the change, the last stop.
        let g = get_off_in(&v, 8 * 3600 + 58 * 60, 120);
        assert_eq!((g.key.as_str(), g.title.as_str()), ("getoff:2", "Your stop is next: Upfield"));
        // Running 3 min late: the alert waits for the train.
        let mut late = v.clone();
        late.legs[2].live_offset = "+3".into();
        late.legs[2].live_due = Some(late.legs[2].end + 3 * 60);
        assert_eq!(get_off_in(&late, 8 * 3600 + 58 * 60, 120).next_in, 3 * 60);
        // The offset alone (how late it left) doesn't move it: the due time does, so a
        // trip planned on live times, whose end is already late, isn't counted twice.
        let mut live_planned = v.clone();
        live_planned.legs[2].live_offset = "+3".into();
        live_planned.legs[2].live_due = Some(live_planned.legs[2].end);
        assert_eq!(get_off_in(&live_planned, 8 * 3600 + 58 * 60, 120).key, "getoff:2");
        // Over.
        assert_eq!(get_off_in(&v, 9 * 3600 + 2 * 60, 120), GetOff::default());
        // The next look comes when the alert is due, sooner than the pin's own.
        let news = PinNews { refresh_in: 3600, ..Default::default() };
        let text = news.encode_with(&get_off_in(&v, 8 * 3600, 120));
        assert!(text.starts_with(&format!("{}\u{1e}", 18 * 60)) && text.split('\u{1e}').count() == 8, "{text:?}");
        // The get-off alert brought the look forward, so it wants an exact alarm.
        assert!(text.ends_with("\u{1e}1"), "{text:?}");
        assert!(PinNews { refresh_in: 120, ..Default::default() }.encode_with(&GetOff::default()).ends_with("\u{1e}0"));
    }

    #[test]
    fn a_late_train_keeps_its_alerts_and_widget_until_it_gets_in() {
        let d = Date::from_ymd(2026, 12, 14);
        let mut s = Session::default();
        s.set_feed(std::sync::Arc::new(crate::session::tests::feed()));
        let mut trip = CurrentTrip {
            from: "Westall".into(),
            to: "Upfield".into(),
            time: 7 * 3600 + 55 * 60,
            date: d,
            label: "Change at Arden, walk to North Melbourne".into(),
            depart_at: 8 * 3600,
            arrive_at: 9 * 3600 + 26 * 60,
            trips: Vec::new(),
            rides: Vec::new(),
            ride_only: false,
            ride_label: String::new(),
            late_by: 0,
        };
        let mut feed = LiveFeed::default();
        feed.delays.insert("u1".into(), crate::live::TripDelay { next: Some(10 * 60), ..Default::default() });
        let at = |h: i32, m: i32| h * 3600 + m * 60;

        // Past the timetabled arrival the live feed is still looked at, and no alert says "now".
        let n = at(9, 27);
        assert_eq!(pinned_news(&mut s, &trip, d, n, None).refresh_in, WATCH_EVERY);
        assert!(pinned_news(&mut s, &trip, d, n, Some(&feed)).key.contains("late"));
        assert_eq!(get_off(&mut s, &trip, d, n, Some(&feed), 120).key, "");
        let g = get_off(&mut s, &trip, d, at(9, 34), Some(&feed), 120);
        assert!(g.text.contains("in about 2 min, at 09:36"), "{}", g.text);

        let w = pinned_view(&mut s, &trip, d, at(9, 29), LiveState::Loaded(&feed));
        let Body::Pinned(card) = w.body else { panic!("{:?}", w.body) };
        assert_eq!(card.badge, "Arrives in 7 min");
        assert!(card.step.starts_with("Get off at Upfield at 09:36"), "{}", card.step);

        // What's learnt is kept with the pin, and used when the feed won't load.
        assert_eq!(pinned_late(&mut s, &trip, d, &feed), Some(10 * 60));
        trip.late_by = 10 * 60;
        let g = get_off(&mut s, &trip, d, at(9, 34), None, 120);
        assert!(g.text.contains("at 09:36"), "{}", g.text);
        // Once it's really in, the news stops until the pin comes off.
        let done = pinned_news(&mut s, &trip, d, at(9, 37), Some(&feed));
        assert_eq!((done.key.as_str(), done.refresh_in), ("", at(10, 6) - at(9, 37) + 60));
    }

    #[test]
    fn a_saved_trips_widget_asks_to_be_redrawn() {
        let d = Date::from_ymd(2026, 12, 14);
        let mut s = Session::default();
        s.set_feed(std::sync::Arc::new(crate::session::tests::feed()));
        let trips = [Favourite::new("Westall", "Upfield")];
        let at = |h: i32, m: i32| h * 3600 + m * 60;
        let w = widget_view(&mut s, &trips, 0, false, ROWS, d, at(7, 55), LiveState::Off);
        assert_eq!(w.refresh_in, 60);
        let w = widget_view(&mut s, &trips, 0, false, ROWS, d, at(6, 0), LiveState::Off);
        assert_eq!(w.refresh_in, at(1, 30));
    }
}
