//! What the app screen needs, with no UI toolkit in sight: station search, the dates the
//! timetable covers, and planning results as display strings. The Android crate maps these
//! onto Slint; tests drive them directly.

use crate::favourites::Favourite;
use crate::links::WalkingLink;
use crate::live::{realtime_trip_ids, with_live, LiveFeed, LiveLevel, TrainPick};
use crate::map::{journey_map, JourneyMap, LatLon, TrackShapes};
use crate::names::{search_key, Labels, SearchQuery, StopRef};
use crate::planner::Planner;
use crate::settings::SortBy;
use crate::settings::{self, Settings};
use crate::timetable::{self, is_bus, replacement_buses, vehicle_name, Journey, Leg, Timetable};
use crate::streets::{StreetWalks, Streets};
use crate::{clock, links, Date, Feed, Seconds};
use std::sync::Arc;

/// An option this far from the time asked about is only listed when there's none nearer.
const FAR_OFF: Seconds = 18 * 3600;

/// A stop a leg passes on the way, with when it gets there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StopView {
    pub at: Seconds,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LegView {
    /// "ride" (a train), "bus" (a replacement bus), "tram", "busroute" (an ordinary bus),
    /// "ferry" or "walk".
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
    pub note: String,
    /// What the live feed says about this leg ("Running about 4 min late"), if anything.
    pub live: String,
    pub live_level: LiveLevel,
    /// The live feed's word on the departure against the timetable, as some apps print it
    /// beside the time: "+3" (late), "-1" (early), "+0" (on time); empty when not known.
    pub live_offset: String,
    /// When the live feed says the leg now reaches the stop you get off at (seconds after
    /// midnight); None when it says nothing.
    pub live_due: Option<Seconds>,
    /// When the live feed says the leg leaves the stop you board at, as `live_due`. A train
    /// can leave on time and lose time on the way, so it isn't worked out from `live_due`.
    pub live_leaves: Option<Seconds>,
    /// How full each carriage is as it leaves (OccupancyStatus numbers, front first), when
    /// the live feed says per carriage (Sydney Trains); and the whole train otherwise.
    pub cars: Vec<u8>,
    pub full: Option<u8>,
    /// The platform this train leaves from ("1", "2A"), empty when not known or not a train.
    pub platform: String,
    /// For a ride you change onto: the next one if you miss it, in one short line ("Next
    /// train 15 min later · arrives 09:25"); empty otherwise.
    pub backup: String,
    /// "Cranbourne train to Sunbury via Metro Tunnel", or "Walk 4 min".
    pub what: String,
    /// Where the leg starts and ends, when, and the platform it arrives at.
    pub from: String,
    pub to: String,
    pub start: Seconds,
    pub end: Seconds,
    pub to_platform: String,
    /// The stops in between, in order (none for a walk).
    pub stops: Vec<StopView>,
    /// The line's short name for a coloured label: "Cranbourne", "Tram 19", "Bus 903" or
    /// "Replacement bus"; empty for a walk.
    pub line: String,
    /// The line's colour as 0xAARRGGBB: the timetable's own, else Melbourne's line colours;
    /// 0 for a walk.
    pub color: u32,
}

/// One end of a trip by bike: a stop, by the name in its box, or a spot on the map (an
/// address, a tapped spot, or where you are) with the name to show for it.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanEnd {
    Stop(String),
    Spot(String, LatLon),
}

impl PlanEnd {
    /// What its box shows.
    pub fn text(&self) -> &str {
        match self {
            PlanEnd::Stop(t) | PlanEnd::Spot(t, _) => t,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OptionView {
    pub label: String,
    pub arrive: String,
    pub minutes: String,
    pub changes: String,
    pub wait: String,
    pub walk: String,
    /// The one option, of all the trains listed, that takes the least time door to door.
    pub fastest: bool,
    pub has_journey: bool,
    /// When the first leg leaves, as seconds after midnight (for "leaves in 5 min").
    pub depart_at: Seconds,
    /// When the last leg arrives, as seconds after midnight.
    pub arrive_at: Seconds,
    /// The platform the first train leaves from, empty when not known.
    pub platform: String,
    /// "Uses a replacement bus" style warning, empty when the trip is all trains.
    pub bus_note: String,
    /// For a step-free plan: where the timetable doesn't say whether it's step-free, or
    /// where the trip starts or ends at a stop it marks as not; empty otherwise.
    pub step_free_note: String,
    /// The same without what live alerts say about lifts, which [lay_live] adds.
    pub step_free_plain: String,
    pub live_summary: String,
    pub live_level: LiveLevel,
    /// Service alerts for this option: (headline, details).
    pub alerts: Vec<(String, String)>,
    pub legs: Vec<LegView>,
    /// What to draw on the map for this option, if it has a journey.
    pub map: Option<JourneyMap>,
    /// The timetable's id for each train ridden, in order.
    pub trip_ids: Vec<String>,
    /// A ride and train trip's train part, as a trip of its own to pin: the station got on
    /// at, the one got off at, and when the train leaves and gets in.
    pub train_part: Option<TrainPart>,
    /// From [Session::plan_trains]: which of the trains this option leaves on (0 for the
    /// first), whether it's that train's quickest way (shown first, the rest nested under
    /// it), and on that quickest way, how many other ways there are on the same train.
    pub train: usize,
    pub first_of_train: bool,
    pub others: usize,
    /// Where [Session::plan_trains] put it, so [Session::sort_plan] can go back to that order.
    pub plan_order: usize,
    /// For a bike or scooter option: each ride, with what's said on arriving, for spoken
    /// directions ([crate::guidance]).
    pub rides: Vec<(crate::bikes::BikeRoute, String)>,
}

impl LegView {
    /// How long after its time on this view the live feed says the leg gets in, in seconds.
    pub fn late(&self) -> Seconds {
        self.live_due.map_or(0, |d| (d - self.end).max(0))
    }

    /// How long after its time on this view the live feed says the leg leaves, in seconds.
    pub fn late_leaving(&self) -> Seconds {
        self.live_leaves.map_or(0, |d| (d - self.start).max(0))
    }
}

impl OptionView {
    /// Each leg's lateness: a train's own, and for a walk or ride after it, the train's.
    pub fn leg_delays(&self) -> Vec<Seconds> {
        let mut late = 0;
        self.legs
            .iter()
            .map(|l| {
                if l.kind != "walk" && l.kind != "bike" {
                    late = l.late();
                }
                late
            })
            .collect()
    }

    /// When each leg now leaves: a train by its own lateness there, and a walk or ride after
    /// a train as late as the train got in.
    pub fn leg_starts(&self) -> Vec<Seconds> {
        let delays = self.leg_delays();
        self.legs
            .iter()
            .enumerate()
            .map(|(i, l)| l.start + if l.kind != "walk" && l.kind != "bike" { l.late_leaving() } else { delays[i] })
            .collect()
    }

    /// When the trip now leaves: later than its time when it starts with a late train.
    pub fn due_departure(&self) -> Seconds {
        self.depart_at + self.legs.first().map_or(0, |l| if l.kind != "walk" && l.kind != "bike" { l.late_leaving() } else { 0 })
    }

    /// How late the first train, tram, bus or ferry leaves.
    pub fn first_ride_late(&self) -> Seconds {
        self.legs.iter().find(|l| l.kind != "walk" && l.kind != "bike").map_or(0, LegView::late_leaving)
    }

    /// When the trip is now due to get in: its arrival plus how late its last train runs.
    pub fn due_arrival(&self) -> Seconds {
        self.arrive_at + self.leg_delays().last().copied().unwrap_or(0)
    }
}

/// The part of a ride and train trip found in the timetable again once pinned: where it gets
/// on and off (names and the feed's ids), when, and what Plan would call it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrainPart {
    pub on: String,
    pub off: String,
    pub on_id: String,
    pub off_id: String,
    pub leaves: Seconds,
    pub gets_in: Seconds,
    pub label: String,
}

/// The [TrainPart] of journey `j` on `tt`, getting on with the name `on`.
pub fn train_part(tt: &Timetable, j: &Journey, on: String) -> TrainPart {
    let (a, b) = (j.legs[0].from(), j.legs.last().map_or(0, |l| l.to()));
    TrainPart {
        on,
        off: tt.station(b).name.clone(),
        on_id: tt.station(a).gtfs_id.clone(),
        off_id: tt.station(b).gtfs_id.clone(),
        leaves: j.departure(),
        gets_in: j.arrival(),
        label: crate::planner::journey_label(j, tt),
    }
}

/// What the map says about a live train that was tapped.
#[derive(Clone, Debug, PartialEq)]
pub struct TrainInfo {
    /// Such as "Upfield train to Upfield".
    pub title: String,
    /// How it's running and its next stop.
    pub detail: String,
    /// Where it's going, such as "to East Pakenham"; empty when the timetable doesn't say.
    pub to: String,
    /// The line it runs as now ("Pakenham"), and that line's colour (ARGB).
    pub line: String,
    pub color: u32,
    /// Short: "8 min late", "2 min early", "On time", or empty with no live times.
    pub status: String,
    /// 0 no live times, 1 on time, 2 late or early.
    pub level: u8,
    /// Where it ends and when, and how many stops it has left, such as
    /// "Arrives East Pakenham 01:42, 14 stops". Empty once its run has ended.
    pub facts: String,
    /// The stops it has still to make, first the next one: the name to show, the exact name
    /// to plan with, when it leaves (arrives, for the last), and its platform there (empty
    /// when the timetable doesn't say).
    pub stops: Vec<(String, String, Seconds, String)>,
}

#[derive(Clone)]
pub struct Session {
    feed: Option<Arc<Feed>>,
    shapes: Option<Arc<TrackShapes>>,
    links: Vec<WalkingLink>,
    built: Option<(Date, Arc<Timetable>, Vec<String>)>,
    /// The day's timetable with live delays and cancellations applied, used to plan that day
    /// while `live_on`. Kept when live times are turned off, and built again only for a new
    /// feed (`live_id`): it's a copy of the whole day's timetable, slow to make.
    live_tt: Option<(Date, Arc<Timetable>)>,
    live_on: bool,
    live_id: Option<(Date, i64, u64, usize, usize)>,
    /// Midnight (epoch seconds) of the planned day, for alerts in force while each trip runs
    /// (see [crate::live::journey_live_on]); None goes by the alerts in force now.
    alerts_day_start: Option<i64>,
    /// The journeys behind the last plan, so live news can be laid over them later, and
    /// whether they were planned on live times.
    last_plan: Option<(Date, Vec<Option<Journey>>, bool)>,
    settings: Settings,
    /// The planning timetable with the extra change time and walking pace applied, for the
    /// day and whether it was built from live times.
    tuned: Option<(Date, bool, Arc<Timetable>)>,
    /// Stop names for search and for telling stops apart, and the timetable they were made
    /// from.
    names: Option<(Arc<Timetable>, Arc<StopNames>)>,
    /// The city's street map, for drawing walks along the streets, and the walks between
    /// stops worked out on it for this timetable.
    streets: Option<Arc<Streets>>,
    walks: Option<Arc<StreetWalks>>,
}

/// What [Session::build] gives: the options' views, the journeys behind them, and whether
/// they were planned on live times.
type Planned = (Vec<OptionView>, Vec<Option<Journey>>, bool);

const NO_TIMETABLE: &str = "Load a timetable first";

/// What the app calls each stop, made once per timetable.
struct StopNames {
    labels: Labels,
    /// Every served station's label once: (not a train station, label, label in lower case,
    /// label as search compares it), train stations first. Search runs on each key typed.
    search: Vec<(bool, String, String, String)>,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            feed: None,
            shapes: None,
            links: links::defaults(),
            built: None,
            live_tt: None,
            live_on: false,
            live_id: None,
            alerts_day_start: None,
            last_plan: None,
            settings: Settings::default(),
            tuned: None,
            names: None,
            streets: None,
            walks: None,
        }
    }
}

impl Session {
    /// The walking links written for the city (see [crate::city::City::links]).
    pub fn set_links(&mut self, links: Vec<WalkingLink>) {
        self.links = links;
        self.built = None;
        self.drop_live();
        self.tuned = None;
    }

    /// The city's street map, for drawing walks along the streets.
    pub fn set_streets(&mut self, streets: Option<Arc<Streets>>) {
        self.streets = streets;
    }

    pub fn streets(&self) -> Option<Arc<Streets>> {
        self.streets.clone()
    }

    /// Walks between stops timed along the street map; None goes back to the straight-line
    /// guesses. The timetable is built again with them.
    pub fn set_walks(&mut self, walks: Option<Arc<StreetWalks>>) {
        let same = match (&self.walks, &walks) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.walks = walks;
        self.built = None;
        self.drop_live();
        self.tuned = None;
    }

    pub fn has_walks(&self) -> bool {
        self.walks.is_some()
    }

    /// The timetable in use, if one is loaded.
    pub fn feed(&self) -> Option<Arc<Feed>> {
        self.feed.clone()
    }

    pub fn set_feed(&mut self, feed: Arc<Feed>) {
        // Walks between stops are by the old timetable's stops.
        if !self.feed.as_ref().is_some_and(|f| Arc::ptr_eq(f, &feed)) {
            self.walks = None;
        }
        self.shapes = Some(Arc::new(TrackShapes::new(&feed.shapes)));
        self.feed = Some(feed);
        self.built = None;
        self.drop_live();
        self.tuned = None;
    }

    /// Takes the plan (and the timetables built for it) from `other`, a copy of this session
    /// that planned away from the screen, with whether it planned on live times.
    pub fn adopt_plan(&mut self, other: Session) {
        self.adopt_caches(&other);
        if self.live_id == other.live_id {
            self.live_on = other.live_on;
        }
        self.last_plan = other.last_plan;
    }

    /// Takes the timetables `other` (a copy of this session that worked away from the screen)
    /// built: another day's, or today's with newer live times. Only if nothing they were built
    /// from has changed here since the copy was made.
    pub fn adopt_caches(&mut self, other: &Session) {
        let same_feed = match (&self.feed, &other.feed) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        let same_walks = match (&self.walks, &other.walks) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_feed || !same_walks || self.settings != other.settings || other.built.is_none() {
            return;
        }
        if self.built.as_ref().map(|b| b.0) != other.built.as_ref().map(|b| b.0) {
            // Another day: its timetable, and the live times and tuning made from it.
            self.built = other.built.clone();
            self.live_tt = other.live_tt.clone();
            self.live_on = other.live_on;
            self.live_id = other.live_id;
            self.tuned = other.tuned.clone();
        } else if other.live_id.is_some() && other.live_id != self.live_id {
            // Newer live times for the same day.
            self.live_tt = other.live_tt.clone();
            self.live_id = other.live_id;
            self.tuned = other.tuned.clone();
        } else if self.tuned.is_none() && self.live_id == other.live_id {
            self.tuned = other.tuned.clone();
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// New settings apply from the next plan.
    pub fn set_settings(&mut self, s: Settings) {
        if s.extra_change_minutes != self.settings.extra_change_minutes || s.walk_percent != self.settings.walk_percent {
            self.tuned = None;
        }
        if s.modes != self.settings.modes || s.step_free != self.settings.step_free {
            self.built = None;
            self.drop_live();
            self.tuned = None;
        }
        self.settings = s;
    }

    /// Plans for `date` from now on use the live feed's times: late trains moved, cancelled
    /// ones left out. None goes back to the timetable.
    pub fn set_live(&mut self, date: Date, feed: Option<&LiveFeed>) {
        let Some(feed) = feed else {
            self.live_on = false;
            return;
        };
        let id = (date, feed.fetched_at, feed.serial, feed.delays.len(), feed.cancelled.len());
        if self.live_id == Some(id) && self.built.as_ref().is_some_and(|b| b.0 == date) {
            self.live_on = self.live_tt.is_some();
            return;
        }
        self.drop_live();
        if self.ensure(date).is_none() {
            return;
        }
        let tt = &self.built.as_ref().unwrap().1;
        self.live_tt = with_live(tt, feed).map(|t| (date, Arc::new(t)));
        self.live_on = self.live_tt.is_some();
        self.live_id = Some(id);
    }

    /// Forgets the live timetable (and the planning copy made from it).
    fn drop_live(&mut self) {
        self.live_tt = None;
        self.live_on = false;
        self.live_id = None;
        if matches!(self.tuned, Some((_, true, _))) {
            self.tuned = None;
        }
    }

    /// Whether the last plan used live times.
    /// Puts the options of the last plan, `views` (as [Session::plan_trains] gave them), in
    /// the order `by` asks for: each train's ways to change best first, and the trains by
    /// their best. Keeps the live info's journeys in step.
    pub fn sort_plan(&mut self, views: &mut Vec<OptionView>, by: SortBy) {
        let walk = |v: &OptionView| v.legs.iter().filter(|l| l.kind == "walk").map(|l| l.end - l.start).sum::<Seconds>();
        let changes = |v: &OptionView| v.changes.parse::<i32>().unwrap_or(0);
        let key = |v: &OptionView| -> (i64, i64, i64) {
            let none = if v.has_journey { 0 } else { 1 };
            match by {
                SortBy::Soonest => (v.plan_order as i64, 0, 0),
                SortBy::Fastest => (none, (v.arrive_at - v.depart_at) as i64, v.arrive_at as i64),
                SortBy::FewerChanges => (none, changes(v) as i64, v.arrive_at as i64),
                SortBy::LessWalking => (none, walk(v) as i64, v.arrive_at as i64),
            }
        };
        let mut order: Vec<usize> = (0..views.len()).collect();
        // Each train's ways, best first.
        order.sort_by_key(|&i| (views[i].train, key(&views[i]), views[i].plan_order));
        // The trains by their best way.
        let mut trains: Vec<usize> = Vec::new();
        for &i in &order {
            if !trains.contains(&views[i].train) {
                trains.push(views[i].train);
            }
        }
        let best = |t: usize| order.iter().copied().find(|&i| views[i].train == t).map(|i| key(&views[i])).unwrap_or_default();
        trains.sort_by_key(|&t| (best(t), t));
        let train_of: Vec<usize> = views.iter().map(|v| v.train).collect();
        let order: Vec<usize> = trains.iter().flat_map(|&t| order.iter().copied().filter(|&i| train_of[i] == t).collect::<Vec<_>>()).collect();

        let old = std::mem::take(views);
        let mut journeys = self.last_plan.as_mut().map(|p| std::mem::take(&mut p.1));
        let mut new_j = Vec::new();
        let mut slots: Vec<Option<OptionView>> = old.into_iter().map(Some).collect();
        for (n, &i) in order.iter().enumerate() {
            let mut v = slots[i].take().unwrap();
            v.first_of_train = n == 0 || views.last().is_none_or(|p: &OptionView| p.train != v.train);
            views.push(v);
            if let Some(j) = journeys.as_mut() {
                new_j.push(j.get_mut(i).and_then(|x| x.take()));
            }
        }
        // The count of other ways sits on each train's first.
        let counts: Vec<usize> = views.iter().map(|v| views.iter().filter(|o| o.train == v.train).count() - 1).collect();
        for (v, c) in views.iter_mut().zip(counts) {
            v.others = if v.first_of_train { c } else { 0 };
        }
        if let (Some(p), Some(_)) = (self.last_plan.as_mut(), journeys) {
            p.1 = new_j;
        }
    }

    pub fn planned_live(&self) -> bool {
        self.last_plan.as_ref().is_some_and(|p| p.2)
    }

    /// The timetable to plan `date` with (live if set for it), and whether it is live.
    fn plan_tt(&self, date: Date) -> Option<(&Timetable, bool)> {
        if let (true, Some((d, t))) = (self.live_on, &self.live_tt) {
            if *d == date {
                return Some((&**t, true));
            }
        }
        self.built.as_ref().filter(|b| b.0 == date).map(|b| (&*b.1, false))
    }

    /// The railway track of the whole network, for the map (empty if the feed had no shapes).
    pub fn track(&self) -> Option<Arc<TrackShapes>> {
        self.shapes.clone()
    }

    pub fn has_feed(&self) -> bool {
        self.feed.is_some()
    }

    /// First and last day the loaded timetable has trains for.
    pub fn date_range(&self) -> Option<(Date, Date)> {
        self.feed.as_ref()?.date_range()
    }

    /// The timetable for `date` (built if need be), without the live times laid over it.
    pub fn timetable_for(&mut self, date: Date) -> Option<Arc<Timetable>> {
        self.ensure(date)?;
        self.built.as_ref().filter(|b| b.0 == date).map(|b| b.1.clone())
    }

    /// The next `max` services from the stop with the feed's id `stop_id` (its station, so
    /// every platform) from `now` on `date`: the station's name and the services. None when
    /// the timetable for that day doesn't know the stop (or leaves its kind out).
    pub fn departures_at(&mut self, date: Date, stop_id: &str, now: Seconds, max: usize, feed: Option<&LiveFeed>) -> Option<(String, Vec<crate::departures::Departure>)> {
        let tt = self.timetable_for(date)?;
        let st = *tt.stop_station.get(stop_id)?;
        Some((tt.station(st).name.clone(), crate::departures::departures(&tt, st, now, max, feed)))
    }

    /// How each line runs on `date` by the live `feed` (see [crate::linestatus]).
    pub fn line_status(&mut self, date: Date, feed: &LiveFeed) -> Vec<crate::linestatus::LineStatus> {
        self.timetable_for(date).map(|tt| crate::linestatus::line_status(&tt, feed)).unwrap_or_default()
    }

    /// Builds (or reuses) the timetable for `date`. Returns its warnings.
    pub fn ensure(&mut self, date: Date) -> Option<&[String]> {
        let feed = self.feed.as_ref()?;
        if self.built.as_ref().map(|b| b.0) != Some(date) {
            let opts = timetable::BuildOptions { walks: self.walks.as_deref(), step_free: self.settings.step_free };
            let b = timetable::build_full(feed, date, &self.links, self.settings.modes.list(), opts);
            self.built = Some((date, Arc::new(b.timetable), b.warnings));
        }
        self.built.as_ref().map(|b| &b.2[..])
    }

    /// Stations whose name matches `query`: the one named exactly first, then names starting
    /// with it, then names with a later word starting with it, then names containing it.
    /// Punctuation and short words don't matter ("Perth Stat" finds "Perth Stn", "Manly
    /// Wharf" finds "Manly, Wharf 1"; see [crate::names::search_key]). Empty when the query
    /// is blank, or when the only match is the station it already names exactly.
    pub fn search(&mut self, date: Date, query: &str, max: usize) -> Vec<String> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let Some(names) = self.names(date) else {
            return Vec::new();
        };
        let words = SearchQuery::new(&q);
        let mut found: Vec<(u8, usize)> = names
            .search
            .iter()
            .enumerate()
            .filter_map(|(k, n)| {
                let rank = if n.2 == q {
                    0
                } else if n.2.starts_with(&q) {
                    1
                } else {
                    match words.rank(&n.3) {
                        Some(r) => 1 + r,
                        None if n.2.contains(&q) => 3,
                        None => return None,
                    }
                };
                Some((rank, k))
            })
            .collect();
        // Stable: train stations first among equals, as the list is kept.
        found.sort_by_key(|f| f.0);
        if found.len() == 1 && found[0].0 == 0 {
            return Vec::new();
        }
        found.into_iter().take(max).map(|(_, k)| names.search[k].1.clone()).collect()
    }

    /// Makes the names [Session::search] looks through, from the timetable already built, so
    /// the first key typed needn't wait for them.
    pub fn prepare_search(&mut self) {
        if let Some(date) = self.built.as_ref().map(|b| b.0) {
            self.names(date);
        }
    }

    /// The stops' names for the timetable built, made once per timetable. Any day's
    /// timetable will do for search, so picking another day doesn't build that day's before
    /// a name can be typed; planning builds its own day first.
    fn names(&mut self, date: Date) -> Option<Arc<StopNames>> {
        if self.built.is_none() {
            self.ensure(date);
        }
        let (_, tt, _) = self.built.as_ref()?;
        if let Some((t, names)) = &self.names {
            if Arc::ptr_eq(t, tt) {
                return Some(names.clone());
            }
        }
        let labels = Labels::new(tt);
        let mut search: Vec<(bool, String, String, String)> = (0..tt.stations.len() as u32)
            .filter(|&i| tt.is_served(i))
            .map(|i| {
                let label = labels.of(i).to_string();
                let key = search_key(&label);
                (!tt.is_train_station(i), label.clone(), label.to_lowercase(), key)
            })
            .collect();
        search.sort_unstable();
        let mut seen = std::collections::HashSet::new();
        search.retain(|n| seen.insert(n.1.clone()));
        let names = Arc::new(StopNames { labels, search });
        self.names = Some((tt.clone(), names.clone()));
        Some(names)
    }

    /// The feed's id of the stop that `text` plans from: the stop a label names, or the
    /// first stop with that name. None when nothing is called that.
    fn stop_id(&mut self, date: Date, text: &str) -> Option<String> {
        let names = self.names(date)?;
        let tt = &self.built.as_ref()?.1;
        let i = names
            .labels
            .find(text)
            .or_else(|| tt.station_by_name(text.trim()))?;
        Some(tt.station(i).gtfs_id.clone())
    }

    /// The station or stop `text` names, as planning finds it, for Settings' home and work.
    /// [Session::search] can't be used to check a name: it lists nothing for a name that's
    /// exact and like no other, which is what picking from the list often gives.
    pub fn station_named(&mut self, date: Date, text: &str) -> Option<String> {
        self.stop(date, text).map(|r| r.name)
    }

    /// The stop `text` names, with its id, to save: None when nothing is called that.
    pub fn stop(&mut self, date: Date, text: &str) -> Option<StopRef> {
        let id = self.stop_id(date, text)?;
        let name = self.label_for_id(&id)?;
        Some(StopRef { name, id })
    }

    /// What the app calls the stop with the feed's id `id` today, if the timetable built
    /// has it.
    pub fn label_for_id(&mut self, id: &str) -> Option<String> {
        let date = self.built.as_ref()?.0;
        let names = self.names(date)?;
        let tt = &self.built.as_ref()?.1;
        tt.station_by_id(id).map(|i| names.labels.of(i).to_string())
    }

    /// Brings a saved stop up to date with the timetable built: its id is filled in from
    /// its name when it has none, and its name is what the app calls that stop now. True
    /// when either changed. A stop the timetable doesn't know is left as it is.
    pub fn refresh_stop(&mut self, r: &mut StopRef) -> bool {
        let Some(date) = self.built.as_ref().map(|b| b.0) else {
            return false;
        };
        let found = match self.label_for_id(&r.id) {
            Some(name) if !r.id.is_empty() => Some(StopRef {
                name,
                id: r.id.clone(),
            }),
            _ => self.stop(date, &r.name),
        };
        match found {
            Some(f) if f != *r => {
                *r = f;
                true
            }
            _ => false,
        }
    }

    /// Brings a saved trip's stops up to date as [Self::refresh_stop] does. Only their
    /// names and ids: how it plans, and any spot on the map at an end, stay as saved.
    pub fn refresh_ends(&mut self, f: &mut Favourite) -> bool {
        let (mut from, mut to) = (f.from_stop(), f.to_stop());
        let from_new = f.from_at.is_none() && self.refresh_stop(&mut from);
        let to_new = f.to_at.is_none() && self.refresh_stop(&mut to);
        if from_new {
            (f.from, f.from_id) = (from.name, from.id);
        }
        if to_new {
            (f.to, f.to_id) = (to.name, to.id);
        }
        from_new || to_new
    }

    /// Plans from `from` to `to` leaving after `time`: the fastest trip, then every place to
    /// change that gets there within the Settings cut-off (normally
    /// [`crate::planner::REASONABLE_EXTRA_MINUTES`]) of it.
    pub fn plan(&mut self, date: Date, from: &str, to: &str, time: Seconds) -> Result<Vec<OptionView>, String> {
        self.plan_by(date, from, to, time, false)
    }

    /// [Session::plan], or with `arrive_by` the trips that leave latest and still arrive by
    /// `time`, latest first.
    pub fn plan_by(&mut self, date: Date, from: &str, to: &str, time: Seconds, arrive_by: bool) -> Result<Vec<OptionView>, String> {
        let cutoff = self.settings.cutoff_minutes;
        let (views, journeys, times_live) = self.build(date, from, to, time, arrive_by, cutoff, true)?;
        self.last_plan = Some((date, journeys, times_live));
        Ok(views)
    }

    /// The next `trains` trains for the trip, each with its ways to change: options grouped
    /// by the train (or tram or bus) they leave on, the quickest way first in each, trains in
    /// the order they leave (the latest first with `arrive_by`). Plans again from just after
    /// the last train found until there are enough. Live news and the map work on these as on
    /// [Session::plan_by]'s, in this order.
    pub fn plan_trains(&mut self, date: Date, from: &str, to: &str, time: Seconds, arrive_by: bool, trains: usize) -> Result<Vec<OptionView>, String> {
        let cutoff = self.settings.cutoff_minutes;
        let (views, journeys, times_live) = self.build(date, from, to, time, arrive_by, cutoff, false)?;
        let mut groups: Vec<Vec<(OptionView, Option<Journey>)>> = Vec::new();
        let mut round: Vec<(OptionView, Option<Journey>)> = views.into_iter().zip(journeys).collect();
        if !round.iter().any(|(v, _)| v.has_journey) {
            // Nothing fits: show the options as they are, each saying so.
            let (views, journeys): (Vec<_>, Vec<_>) = round.into_iter().unzip();
            self.last_plan = Some((date, journeys, times_live));
            return Ok(views);
        }
        // A train is the first one ridden: its timetable id where there is one.
        let key = |v: &OptionView| match v.trip_ids.first() {
            Some(id) => (0, id.clone()),
            None => (v.depart_at, v.legs.iter().find(|l| l.kind != "walk").map(|l| l.what.clone()).unwrap_or_default()),
        };
        // The same trains as one already found: the same trip, however it was planned.
        let same = |a: &OptionView, b: &OptionView| a.label == b.label || (!a.trip_ids.is_empty() && a.trip_ids == b.trip_ids);
        let mut last = time;
        for _ in 0..2 * trains + 3 {
            // How far this search has looked: every train up to the first one it found (the
            // last, going back from an arrive-by time). Ways that start much later don't
            // count, or the trains between would be stepped over.
            let found = round.iter().filter(|(v, _)| v.has_journey);
            let reached = if arrive_by { found.map(|(v, _)| v.arrive_at).max() } else { found.map(|(v, _)| v.depart_at).min() };
            let Some(reached) = reached else { break };
            for (v, j) in round.drain(..).filter(|(v, _)| v.has_journey) {
                match groups.iter_mut().find(|g| key(&g[0].0) == key(&v)) {
                    Some(g) if g.iter().any(|(o, _)| same(o, &v)) => {}
                    Some(g) => g.push((v, j)),
                    None => groups.push(vec![(v, j)]),
                }
            }
            let covered = groups.iter().filter(|g| g.iter().any(|(v, _)| if arrive_by { v.arrive_at >= reached } else { v.depart_at <= reached })).count();
            if covered >= trains {
                break;
            }
            // Plan again from just past the first train found, until enough turn up or the
            // search stops moving.
            let next = if arrive_by { reached - 60 } else { reached + 60 };
            if !(-timetable::EARLIER..48 * 3600).contains(&next) || next == last {
                break;
            }
            last = next;
            match self.build(date, from, to, next, arrive_by, cutoff, false) {
                Ok((v, j, _)) => round = v.into_iter().zip(j).collect(),
                Err(_) => break,
            }
        }
        if arrive_by {
            groups.sort_by_key(|g| std::cmp::Reverse(g[0].0.depart_at));
        } else {
            groups.sort_by_key(|g| g[0].0.depart_at);
        }
        // Tomorrow's trips are there for when today's have run out, not to pad a list that
        // has nearer ones with the same time a day later.
        let near = |g: &Vec<(OptionView, Option<Journey>)>| {
            let v = &g[0].0;
            if arrive_by { time - v.arrive_at < FAR_OFF } else { v.depart_at - time < FAR_OFF }
        };
        if groups.iter().any(near) {
            groups.retain(near);
        }
        groups.truncate(trains);
        let changes = |v: &OptionView| v.changes.parse::<i32>().unwrap_or(0);
        for g in &mut groups {
            g.sort_by_key(|(v, _)| (v.arrive_at, changes(v)));
        }
        // In the order they get in, so two that get in together show the one with fewer
        // changes first; for trains that don't overtake, that's the order they leave.
        if arrive_by {
            groups.sort_by_key(|g| (std::cmp::Reverse(g[0].0.arrive_at), changes(&g[0].0), std::cmp::Reverse(g[0].0.depart_at)));
        } else {
            groups.sort_by_key(|g| (g[0].0.arrive_at, changes(&g[0].0), g[0].0.depart_at));
        }
        let mut views = Vec::new();
        let mut journeys = Vec::new();
        for (t, g) in groups.into_iter().enumerate() {
            let others = g.len() - 1;
            for (i, (mut v, j)) in g.into_iter().enumerate() {
                v.train = t;
                v.first_of_train = i == 0;
                v.others = if i == 0 { others } else { 0 };
                v.plan_order = views.len();
                views.push(v);
                journeys.push(j);
            }
        }
        // "Fastest": the one trip that takes the least time door to door, of all the trains
        // listed (then fewer changes, then in sooner); not each train's quickest way.
        let quickest = views
            .iter()
            .enumerate()
            .filter(|(_, v)| v.has_journey)
            .min_by_key(|(_, v)| (v.arrive_at - v.depart_at, changes(v), v.arrive_at))
            .map(|(i, _)| i);
        for (i, v) in views.iter_mut().enumerate() {
            v.fastest = Some(i) == quickest;
        }
        // Maps only for the options shown: drawing one for each found along the way, most
        // of them dropped, was a good part of the time a plan took.
        if let Some((tt, _)) = self.plan_tt(date) {
            for (v, j) in views.iter_mut().zip(&journeys) {
                if let Some(j) = j {
                    v.map = Some(map_with_walks(j, tt, self.shapes.as_deref(), self.streets.as_deref(), self.settings.step_free));
                }
            }
        }
        self.last_plan = Some((date, journeys, times_live));
        Ok(views)
    }

    /// Bike routes, and bike and train trips, from `from` to `to` (the Bike chip; see
    /// [crate::bikeplan]). They aren't laid over live times or kept for live news.
    pub fn plan_bikes(&mut self, date: Date, from: &PlanEnd, to: &PlanEnd, time: Seconds, arrive_by: bool, city: crate::city::City) -> Result<Vec<OptionView>, String> {
        let streets = self.streets.clone().ok_or(crate::bikeplan::NO_STREET_MAP)?;
        self.ensure(date).ok_or(NO_TIMETABLE)?;
        let ids = [from, to].map(|e| match e {
            PlanEnd::Stop(text) => self.stop_id(date, text),
            PlanEnd::Spot(..) => None,
        });
        let (tt, _) = self.plan_tt(date).ok_or(NO_TIMETABLE)?;
        let end = |e: &PlanEnd, id: &Option<String>| -> Result<crate::bikeplan::End, String> {
            match e {
                PlanEnd::Spot(name, at) => Ok(crate::bikeplan::End::spot(name, *at)),
                PlanEnd::Stop(text) => {
                    let s = id.as_ref().and_then(|id| tt.station_by_id(id)).ok_or_else(|| format!("No station called \"{text}\""))?;
                    crate::bikeplan::End::station(tt, s).ok_or_else(|| format!("The timetable doesn't say where {text} is, so there's no bike route."))
                }
            }
        };
        let (a, b) = (end(from, &ids[0])?, end(to, &ids[1])?);
        if a.station.is_some() && a.station == b.station {
            return Err("From and To are the same station".into());
        }
        let input = crate::bikeplan::Input {
            tt,
            shapes: self.shapes.as_deref(),
            streets: &streets,
            from: a,
            to: b,
            time,
            arrive_by,
            date,
            city,
            settings: self.settings,
        };
        let views = crate::bikeplan::plan(&input)?;
        self.last_plan = Some((date, vec![None; views.len()], false));
        Ok(views)
    }

    /// For "Earlier trains" with [Session::plan_trains]: the time to leave after to see the
    /// `trains` trains before those that get in at `arrive_before`, or None.
    pub fn leave_for_earlier_trains(&mut self, date: Date, from: &str, to: &str, arrive_before: Seconds, trains: usize) -> Option<Seconds> {
        let kept = self.last_plan.take();
        let views = self.plan_trains(date, from, to, arrive_before - 60, true, trains);
        self.last_plan = kept;
        views.ok()?.iter().filter(|v| v.has_journey).map(|v| v.depart_at).min()
    }

    /// For "Later trains" when arriving by a time, with [Session::plan_trains]: when the last
    /// of the next `trains` trains leaving at `leave_after` or later gets in, or None.
    pub fn arrive_for_later_trains(&mut self, date: Date, from: &str, to: &str, leave_after: Seconds, trains: usize) -> Option<Seconds> {
        let kept = self.last_plan.take();
        let views = self.plan_trains(date, from, to, leave_after, false, trains);
        self.last_plan = kept;
        views.ok()?.iter().filter(|v| v.has_journey && v.first_of_train).map(|v| v.arrive_at).max()
    }

    /// The option called `label` among the trips leaving from `depart_at` (a trip planned
    /// before, such as the one pinned), with live news laid over it when `feed` is given, and
    /// which live trains go on its map. Leaves the last plan alone.
    pub fn trip_and_trains(&mut self, date: Date, from: &str, to: &str, depart_at: Seconds, label: &str, feed: Option<&LiveFeed>) -> Option<(OptionView, Option<TrainPick>)> {
        self.trip_and_trains_on(date, from, to, depart_at, label, &[], feed)
    }

    /// [Session::trip_and_trains], or the option on the trains `trips` whatever it's called.
    #[allow(clippy::too_many_arguments)]
    fn trip_and_trains_on(&mut self, date: Date, from: &str, to: &str, depart_at: Seconds, label: &str, trips: &[String], feed: Option<&LiveFeed>) -> Option<(OptionView, Option<TrainPick>)> {
        // Every option, however slow, so the one wanted isn't cut.
        let (views, journeys, times_live) = self.build(date, from, to, depart_at, false, 24 * 60, false).ok()?;
        let i = views
            .iter()
            .position(|v| v.has_journey && v.label == label)
            .or_else(|| views.iter().position(|v| v.has_journey && names_change(&v.label, label)))
            .or_else(|| views.iter().position(|v| v.has_journey && !trips.is_empty() && v.trip_ids == trips))?;
        let mut v = views.into_iter().nth(i)?;
        let car_parks = self.settings.car_park_alerts;
        let (tt, _) = self.plan_tt(date)?;
        let j = journeys.get(i).cloned().flatten();
        if let (Some(feed), Some(j)) = (feed, &j) {
            lay_live(&mut v, j, tt, feed, times_live, car_parks, None);
        }
        if let Some(j) = &j {
            v.map = Some(map_with_walks(j, tt, self.shapes.as_deref(), self.streets.as_deref(), self.settings.step_free));
        }
        let pick = j.map(|j| TrainPick::new(&j, tt));
        Some((v, pick))
    }

    /// The pinned trip, with `feed`'s news laid over it: its trains as timetabled first, so a
    /// cancelled one shows as cancelled; else as planned on live times, for a trip pinned
    /// from a plan on live times (its first train running late, or a way round a cancelled
    /// one). With `trips`, the timetable's ids of the trains pinned, it is the trip on those
    /// very trains, however late they run; else (a pin from before the ids were kept, or a
    /// new timetable with new ids) the train with its name timetabled latest at or before the
    /// time it was pinned at. Never a train timetabled to leave after the pinned time.
    /// The session is left without live times.
    #[allow(clippy::too_many_arguments)]
    pub fn find_pinned(&mut self, date: Date, from: &str, to: &str, depart_at: Seconds, label: &str, trips: &[String], feed: Option<&LiveFeed>) -> Option<OptionView> {
        self.find_pinned_with_trains(date, from, to, depart_at, label, trips, feed).map(|t| t.0)
    }

    /// The pinned trip `trip` found again: a ride alone as it was pinned, else its trains (as
    /// [Session::find_pinned_with_trains]) with any bike or scooter legs around them.
    pub fn find_pinned_trip(&mut self, trip: &crate::current::CurrentTrip, feed: Option<&LiveFeed>) -> Option<(OptionView, Option<TrainPick>)> {
        if trip.ride_only {
            return Some((ride_view(trip, Vec::new()), None));
        }
        let (mut v, pick) = self.find_pinned_with_trains(trip.date, &trip.from, &trip.to, trip.depart_at, &trip.label, &trip.trips, feed)?;
        if trip.rides.is_empty() {
            v.label = trip.shown_label().to_string();
            return Some((v, pick));
        }
        Some((ride_view(trip, vec![v]), pick))
    }

    /// [Session::find_pinned], with which live trains go on its map.
    #[allow(clippy::too_many_arguments)]
    pub fn find_pinned_with_trains(
        &mut self,
        date: Date,
        from: &str,
        to: &str,
        depart_at: Seconds,
        label: &str,
        trips: &[String],
        feed: Option<&LiveFeed>,
    ) -> Option<(OptionView, Option<TrainPick>)> {
        type Found = Option<(OptionView, Option<TrainPick>)>;
        const SAME: Seconds = 60;
        let near = |t: &Found| t.as_ref().is_some_and(|t| (t.0.depart_at - depart_at).abs() <= SAME);
        let all_trains = |t: &Found| !trips.is_empty() && t.as_ref().is_some_and(|t| t.0.trip_ids == trips);
        let first_train = |t: &Found| !trips.is_empty() && t.as_ref().is_some_and(|t| t.0.trip_ids.first() == trips.first());
        let fits = |t: &Found| if trips.is_empty() { near(t) } else { all_trains(t) };
        self.set_live(date, None);
        let timetabled = self.trip_and_trains_on(date, from, to, depart_at, label, trips, feed);
        if fits(&timetabled) {
            return timetabled;
        }
        if let Some(f) = feed {
            self.set_live(date, Some(f));
            let live = self.trip_and_trains_on(date, from, to, depart_at, label, trips, feed);
            self.set_live(date, None);
            if fits(&live) {
                return live;
            }
        }
        if !trips.is_empty() {
            // Step through the trains with its name around the pinned time for the one on
            // the trains pinned: all of them, else the same first train.
            let mut same_first = None;
            let mut start = depart_at - 30 * 60;
            for _ in 0..16 {
                let t = self.trip_and_trains_on(date, from, to, start, label, trips, feed);
                let Some(dep) = t.as_ref().map(|t| t.0.depart_at).filter(|d| *d <= depart_at + 30 * 60) else { break };
                if all_trains(&t) {
                    return t;
                }
                if same_first.is_none() && first_train(&t) {
                    same_first = t;
                }
                start = dep.max(start) + 60;
            }
            if same_first.is_some() {
                return same_first;
            }
            if near(&timetabled) {
                return timetabled;
            }
        }
        // Up to 20 minutes late: step through the trains with its name timetabled from 20
        // minutes before the pinned time, one after another, and keep the last that leaves
        // by then. A single search from 20 minutes before finds the first of them, not the
        // one pinned, so the closest train after the pinned time used to win instead.
        let mut found = None;
        let mut start = depart_at - 20 * 60;
        for _ in 0..12 {
            match self.trip_and_trains_on(date, from, to, start, label, trips, feed) {
                Some(t) if t.0.depart_at <= depart_at + SAME => {
                    start = t.0.depart_at.max(start) + 60;
                    found = Some(t);
                }
                _ => break,
            }
        }
        found
    }

    /// Plans and makes the options' views.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &mut self,
        date: Date,
        from: &str,
        to: &str,
        time: Seconds,
        arrive_by: bool,
        cutoff: i32,
        maps: bool,
    ) -> Result<Planned, String> {
        let shapes = self.shapes.clone();
        let streets = self.streets.clone();
        let step_free = self.settings.step_free;
        self.ensure(date).ok_or(NO_TIMETABLE)?;
        let ids = (self.stop_id(date, from), self.stop_id(date, to));
        let times_live = self.plan_tt(date).ok_or(NO_TIMETABLE)?.1;
        let tune = self.settings.changes_timetable();
        if tune && !matches!(&self.tuned, Some((d, l, _)) if *d == date && *l == times_live) {
            let (base, _) = self.plan_tt(date).ok_or(NO_TIMETABLE)?;
            let t = settings::tuned(base, &self.settings).expect("settings change the timetable");
            self.tuned = Some((date, times_live, Arc::new(t)));
        }
        let tt = match &self.tuned {
            Some((_, _, t)) if tune => &**t,
            _ => self.plan_tt(date).ok_or(NO_TIMETABLE)?.0,
        };
        let find = |id: Option<String>, text: &str| {
            id.and_then(|id| tt.station_by_id(&id))
                .ok_or_else(|| format!("No station called \"{text}\""))
        };
        let (a, b) = (find(ids.0, from)?, find(ids.1, to)?);
        if a == b {
            return Err("From and To are the same station".into());
        }
        let planner = Planner::new(tt);
        let rows = if arrive_by {
            planner.compare_arrive_by(a, b, time, None, cutoff)
        } else {
            planner.compare(a, b, time, None, cutoff)
        };
        let views = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let mut v = OptionView {
                    label: r.label.clone(),
                    fastest: i == 0,
                    has_journey: r.journey.is_some(),
                    ..Default::default()
                };
                if let Some(j) = &r.journey {
                    v.arrive = clock(j.arrival());
                    v.minutes = (j.duration() / 60).to_string();
                    v.changes = j.changes().to_string();
                    v.wait = (j.wait_seconds() / 60).to_string();
                    v.walk = (j.walk_seconds() / 60).to_string();
                    v.legs = j.legs.iter().map(|l| leg_view(tt, l)).collect();
                    // After a change: the next one if you miss it.
                    for (k, l) in j.legs.iter().enumerate() {
                        if let (Leg::Ride { from, to, start, .. }, true) = (*l, j.legs[..k].iter().any(|p| p.is_ride())) {
                            if let Some((dep, arr)) = tt.next_ride(from, to, start) {
                                let noun = match v.legs[k].kind {
                                    "tram" => "tram",
                                    "bus" | "busroute" => "bus",
                                    "ferry" => "ferry",
                                    _ => "train",
                                };
                                v.legs[k].backup = format!("Next {noun} {} min later · arrives {}", (dep - start) / 60, clock(arr));
                            }
                        }
                    }
                    v.platform = v.legs.iter().find(|l| l.kind != "walk").map(|l| l.platform.clone()).unwrap_or_default();
                    v.depart_at = j.departure();
                    v.arrive_at = j.arrival();
                    let buses = replacement_buses(tt, j);
                    if !buses.is_empty() {
                        let names: Vec<&str> = buses.iter().map(|b| b.strip_suffix(" replacement bus").unwrap_or(b)).collect();
                        v.bus_note = format!("Replacement bus: {}", names.join(", "));
                    }
                    if step_free {
                        v.step_free_plain = step_free_note(tt, j);
                        v.step_free_note = v.step_free_plain.clone();
                    }
                    if maps {
                        v.map = Some(map_with_walks(j, tt, shapes.as_deref(), streets.as_deref(), step_free));
                    }
                    v.trip_ids = j.rides().filter_map(|l| match *l {
                        Leg::Ride { trip, .. } => Some(tt.trips[trip as usize].gtfs_id.clone()),
                        _ => None,
                    }).collect();
                } else {
                    v.arrive = "-".into();
                }
                v
            })
            .collect();
        Ok((views, rows.into_iter().map(|r| r.journey).collect(), times_live))
    }

    /// Which live trains go on the map of option `option` of the last plan.
    pub fn train_pick(&self, option: usize) -> Option<TrainPick> {
        let (date, journeys, _) = self.last_plan.as_ref()?;
        let j = journeys.get(option)?.as_ref()?;
        let (tt, _) = self.plan_tt(*date)?;
        Some(TrainPick::new(j, tt))
    }

    /// About the live train running trip `trip_id` (an id from the positions feed) on
    /// `date`, as of `now`: what it is, how it's running and the stops it has left to make.
    pub fn train_info(&mut self, date: Date, trip_id: &str, now: Seconds, feed: Option<&LiveFeed>) -> Option<TrainInfo> {
        self.ensure(date)?;
        let (tt, _) = self.plan_tt(date)?;
        // A trip id can be on two runs: last night's train still running after midnight and
        // tonight's. The one the feed means started on the day it says; else the one running
        // nearest to now.
        let span = |t: usize| {
            let cs = &tt.trip_connections[t];
            let (a, b) = (cs.first().map(|&c| tt.connections[c as usize].departure), cs.last().map(|&c| tt.connections[c as usize].arrival));
            match (a, b) {
                (Some(a), Some(_)) if now < a => a - now,
                (Some(_), Some(b)) if now > b => now - b,
                (Some(_), Some(_)) => 0,
                _ => Seconds::MAX,
            }
        };
        let t = (0..tt.trips.len())
            .filter(|&t| realtime_trip_ids(&tt.trips[t].gtfs_id).any(|id| id == trip_id))
            .min_by_key(|&t| (feed.is_some_and(|f| !f.about_run(tt, t, trip_id) && f.start_dates.contains_key(trip_id)), span(t)))?;
        let trip = &tt.trips[t];
        let rides: Vec<_> = tt.trip_connections[t].iter().map(|&i| tt.connections[i as usize]).collect();
        let last = *rides.last()?;
        // Each stop still to leave, then the last stop if it's still to come, with the
        // platform at each.
        let platform = |i: u16| tt.platform_names.get(i as usize).cloned().unwrap_or_default();
        let mut stops: Vec<(u32, Seconds, String)> = Vec::new();
        for c in rides.iter().filter(|c| c.departure >= now) {
            if stops.last().is_none_or(|s| s.0 != c.from) {
                stops.push((c.from, c.departure, platform(c.platforms[0])));
            }
        }
        if last.arrival >= now {
            stops.push((last.to, last.arrival, platform(last.platforms[1])));
        }
        let line = rides.iter().find(|c| c.arrival >= now).unwrap_or(&last).line;
        let at = stops.first().map_or(last.arrival, |s| s.1);
        let headsign = trip.parts.iter().rev().find(|p| p.0 <= at).map_or(trip.headsign.as_str(), |p| p.1.as_str());
        let kind = vehicle_name(tt.line_name(line));
        let to = if headsign.is_empty() { String::new() } else { format!("to {}", timetable::display_name(headsign)) };
        let title = if to.is_empty() { kind } else { format!("{kind} {to}") };
        let name = |s: u32| timetable::display_name(&tt.stations[s as usize].name);
        let mut detail = Vec::new();
        let (status, level) = match feed.and_then(|f| f.delays_for(tt, t, trip_id)).and_then(|d| d.next) {
            Some(d) if d >= 60 => (format!("{} min late", (d + 30) / 60), 2),
            Some(d) if d <= -60 => (format!("{} min early", (30 - d) / 60), 2),
            Some(_) => ("On time".to_string(), 1),
            None => (String::new(), 0),
        };
        if !status.is_empty() {
            detail.push(format!("Running {}", status.to_lowercase()));
        }
        match stops.first() {
            None => detail.push(format!("Its run ended at {}", name(last.to))),
            Some(&(s, time, _)) => detail.push(format!("Next stop {} at {}", name(s), clock(time))),
        }
        let facts = match stops.len() {
            0 => String::new(),
            1 => "Its last stop is next".to_string(),
            n => {
                let &(end, at, _) = stops.last().unwrap();
                format!("Arrives {} {}, {} stops", name(end), clock(at), n)
            }
        };
        let (line_name, color) = line_label(tt, line, "ride");
        let stops: Vec<(String, u32, String, Seconds, String)> = stops
            .into_iter()
            .map(|(s, time, p)| (name(s), s, tt.stations[s as usize].gtfs_id.clone(), time, p))
            .collect();
        let exact: Vec<String> = stops.iter().map(|s| tt.stations[s.1 as usize].name.clone()).collect();
        let mut info = TrainInfo {
            title,
            detail: detail.join(". "),
            to,
            line: line_name,
            color,
            status,
            level,
            facts,
            stops: Vec::new(),
        };
        // Planned from by the name that says which one, where stops far apart share it.
        info.stops = stops
            .into_iter()
            .zip(exact)
            .map(|((shown, _, id, time, p), exact)| (shown, self.label_for_id(&id).unwrap_or(exact), time, p))
            .collect();
        Some(info)
    }

    /// Lays live news over the options of the last plan (same order as [Session::plan]
    /// returned them). Clears it when `feed` is None.
    /// See `alerts_day_start`: set before [Session::apply_live] to show planned works.
    pub fn set_alerts_day(&mut self, day_start: Option<i64>) {
        self.alerts_day_start = day_start;
    }

    pub fn apply_live(&mut self, views: &mut [OptionView], feed: Option<&LiveFeed>) {
        let Some(date) = self.last_plan.as_ref().map(|p| p.0) else { return };
        if self.ensure(date).is_none() {
            return;
        }
        let car_parks = self.settings.car_park_alerts;
        let (Some((_, journeys, times_live)), Some((tt, _))) = (&self.last_plan, self.plan_tt(date)) else { return };
        let times_live = *times_live;
        for (v, j) in views.iter_mut().zip(journeys) {
            v.live_summary.clear();
            v.live_level = LiveLevel::None;
            v.alerts.clear();
            for l in &mut v.legs {
                l.live.clear();
                l.live_level = LiveLevel::None;
                l.live_offset.clear();
                l.live_due = None;
                l.live_leaves = None;
                l.cars.clear();
                l.full = None;
            }
            let (Some(feed), Some(j)) = (feed, j) else { continue };
            lay_live(v, j, tt, feed, times_live, car_parks, self.alerts_day_start);
        }
    }
}

/// Live news for one option's journey, on its view.
fn lay_live(v: &mut OptionView, j: &Journey, tt: &Timetable, feed: &LiveFeed, times_live: bool, car_parks: bool, day_start: Option<i64>) {
    let live = crate::live::journey_live_on(j, tt, feed, times_live, car_parks, day_start);
    v.live_summary = live.summary;
    v.live_level = live.level;
    v.alerts = live.alerts.into_iter().map(|a| (a.header, a.description)).collect();
    // A step-free plan says which of its alerts are about lifts or escalators (Melbourne's
    // lift outages come in the service alerts).
    if !tt.blocked.is_empty() {
        v.step_free_note = with_lift_alerts(&v.step_free_plain, &v.alerts);
    }
    for (l, ll) in v.legs.iter_mut().zip(live.legs) {
        l.live = ll.note;
        l.live_level = ll.level;
        l.cars = ll.cars;
        l.full = ll.full;
        l.live_offset = ll.offset.map(|m| if m < 0 { format!("{m}") } else { format!("+{m}") }).unwrap_or_default();
        l.live_due = ll.due;
        l.live_leaves = ll.leaves;
    }
}

pub(crate) fn leg_view(tt: &Timetable, leg: &Leg) -> LegView {
    match *leg {
        Leg::Ride { from, to, start, end, stops, .. } => {
            let segs = tt.ride_segments(leg);
            let platforms = tt.platforms(leg);
            let note = segs[1..]
                .iter()
                .map(|&(line, at)| {
                    let name = tt.line_name(line);
                    let article = if name.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
                    format!("Becomes {article} {name} train at {}: stay on board", tt.station(at).name)
                })
                .collect::<Vec<_>>()
                .join("\n");
            let kind = match tt.line_mode(segs[0].0) {
                crate::gtfs::Mode::Tram => "tram",
                crate::gtfs::Mode::Bus => "busroute",
                crate::gtfs::Mode::Ferry => "ferry",
                crate::gtfs::Mode::Train if is_bus(tt, leg) => "bus",
                crate::gtfs::Mode::Train => "ride",
            };
            let (line, color) = line_label(tt, segs[0].0, kind);
            LegView {
                kind,
                line,
                color,
                title: format!(
                    "{}  {} to {}",
                    clock(start),
                    vehicle_name(tt.line_name(segs[0].0)),
                    tt.headsign_for(leg)
                ),
                detail: format!(
                    "{} → {}, arrive {} ({} stop{})",
                    // The boarding platform is shown on its own, beside the title.
                    tt.station(from).name,
                    with_platform(&tt.station(to).name, platforms.1),
                    clock(end),
                    stops,
                    if stops == 1 { "" } else { "s" }
                ),
                note,
                platform: platforms.0.unwrap_or_default().to_string(),
                what: format!("{} to {}", vehicle_name(tt.line_name(segs[0].0)), tt.headsign_for(leg)),
                from: tt.station(from).name.clone(),
                to: tt.station(to).name.clone(),
                start,
                end,
                to_platform: platforms.1.unwrap_or_default().to_string(),
                stops: tt
                    .stops_between(leg)
                    .into_iter()
                    .map(|(station, at)| StopView { at, name: tt.station(station).name.clone() })
                    .collect(),
                ..Default::default()
            }
        }
        Leg::Walk { from, to, start, end } => LegView {
            kind: "walk",
            title: format!("{}  Walk to {}", clock(start), walk_place(tt, from, to)),
            detail: format!("{} → {}, {} min", tt.station(from).name, walk_place(tt, from, to), (end - start) / 60),
            what: format!("Walk {} min to {}", ((end - start) / 60).max(1), walk_place(tt, from, to)),
            from: tt.station(from).name.clone(),
            to: tt.station(to).name.clone(),
            start,
            end,
            ..Default::default()
        },
    }
}

/// A pinned ride's option: its bike or scooter legs, around the train part `trains` (none
/// for a ride alone).
fn ride_view(trip: &crate::current::CurrentTrip, trains: Vec<OptionView>) -> OptionView {
    let leg = |r: &crate::current::PinnedRide| LegView {
        kind: "bike",
        line: r.line.clone(),
        color: crate::bikes::Part::Path.color(),
        title: r.title.clone(),
        detail: r.detail.clone(),
        what: r.what.clone(),
        from: r.from.clone(),
        to: r.to.clone(),
        start: r.start,
        end: r.end,
        ..Default::default()
    };
    let mut v = trains.into_iter().next().unwrap_or_default();
    let train_arrive = v.arrive_at;
    let before: Vec<LegView> = trip.rides.iter().filter(|r| !r.after).map(leg).collect();
    let after: Vec<LegView> = trip.rides.iter().filter(|r| r.after).map(leg).collect();
    let mut legs = before;
    legs.append(&mut v.legs);
    legs.extend(after);
    v.legs = legs;
    v.label = trip.shown_label().to_string();
    v.has_journey = true;
    v.depart_at = v.legs.first().map_or(trip.depart_at, |l| l.start);
    v.arrive_at = v.legs.last().map_or(trip.arrive_at, |l| l.end);
    v.arrive = clock(v.arrive_at);
    v.minutes = (((v.arrive_at - v.depart_at) + 30) / 60).max(1).to_string();
    // "Arrives about 16:34" is the train's: with a ride after it, when the ride gets in.
    if trip.rides.iter().any(|r| r.after) {
        if let Some(i) = v.live_summary.find("Arrives about ") {
            let at = i + "Arrives about ".len();
            let hm = v.live_summary.get(at..at + 5).unwrap_or("");
            let parsed = hm.split_once(':').and_then(|(h, m)| Some(h.parse::<Seconds>().ok()? * 3600 + m.parse::<Seconds>().ok()? * 60));
            if let Some(t) = parsed {
                // The train's time is on the clock: put it on the trip's day as the plan has it.
                let t = t + (train_arrive.div_euclid(86_400)) * 86_400;
                let late = t - train_arrive;
                v.live_summary.replace_range(at..at + 5, &clock(v.arrive_at + late.max(0)));
            }
        }
    }
    if v.changes.is_empty() {
        v.changes = "0".into();
    }
    v
}

/// The journey's map, with its walks drawn along the streets when there's a street map.
pub(crate) fn map_with_walks(j: &Journey, tt: &Timetable, shapes: Option<&TrackShapes>, streets: Option<&Streets>, step_free: bool) -> JourneyMap {
    let mut map = journey_map(j, tt, shapes);
    if let Some(s) = streets {
        crate::map::walks_along_streets(&mut map, s, step_free);
    }
    map
}

/// What a step-free plan should say about trip `j`: where it starts or ends at a stop the
/// timetable marks as not step-free, and the stops and services it doesn't say about. Empty
/// when the timetable says every part is step-free.
pub fn step_free_note(tt: &Timetable, j: &Journey) -> String {
    let mut not = Vec::new();
    let mut unknown_stops: Vec<String> = Vec::new();
    let mut unknown_rides: Vec<String> = Vec::new();
    let push = |v: &mut Vec<String>, s: String| {
        if !v.contains(&s) {
            v.push(s);
        }
    };
    let (first, last) = (j.legs[0].from(), j.legs.last().unwrap().to());
    for leg in &j.legs {
        if let Leg::Ride { from, to, trip, .. } = *leg {
            for st in [from, to] {
                match tt.station_access(st) {
                    2 if st == first || st == last => push(&mut not, tt.station(st).name.clone()),
                    0 => push(&mut unknown_stops, tt.station(st).name.clone()),
                    _ => {}
                }
            }
            if tt.trip_access(trip) == 0 {
                let line = tt.trips[trip as usize].line;
                push(&mut unknown_rides, vehicle_name(tt.line_name(line)));
            }
        }
    }
    let mut parts = Vec::new();
    if !not.is_empty() {
        parts.push(format!("The timetable marks {} as not step-free.", and_list(&not)));
    }
    if tt.station_access.is_empty() && tt.trip_access.is_empty() {
        parts.push("This city's timetable doesn't say which stops and services are step-free.".to_string());
    } else {
        if !unknown_stops.is_empty() {
            parts.push(format!("Step-free access not known at {}.", and_list(&unknown_stops)));
        }
        if !unknown_rides.is_empty() {
            parts.push(format!("Not known if the {} is step-free.", and_list(&unknown_rides)));
        }
    }
    parts.join(" ")
}

/// `note` with a sentence for each alert that's about a lift, ramp or escalator.
pub fn with_lift_alerts(note: &str, alerts: &[(String, String)]) -> String {
    let mut out = note.to_string();
    for (header, details) in alerts {
        let text = format!("{header} {details}").to_lowercase();
        if ["lift", "elevator", "escalator", "ramp"].iter().any(|w| text.split(|c: char| !c.is_alphanumeric()).any(|t| t == *w || t == format!("{w}s"))) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&format!("Live alert: {}.", header.trim_end_matches('.')));
        }
    }
    out
}

/// "A", "A and B", "A, B and C".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Where a walk leg goes: the stop's name, or "the other X stop" when it has the same name
/// as the stop the walk starts from.
fn walk_place(tt: &Timetable, from: u32, to: u32) -> String {
    let name = &tt.station(to).name;
    if tt.station(from).name == *name {
        format!("the other {name} stop")
    } else {
        name.clone()
    }
}

/// True when `label`, the name of a trip, names the change `change` among others: before
/// build 52 a trip that changed again further on was named only by the change it was
/// planned for, and a trip pinned then still goes by that name.
fn names_change(label: &str, change: &str) -> bool {
    let lower = |s: &str| {
        let mut c = s.chars();
        c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
    };
    !change.is_empty() && label.split(", then ").any(|part| part == change || lower(part) == lower(change))
}

/// A ride's line as a short name and colour, for the coloured labels of the newer looks.
fn line_label(tt: &Timetable, line: u16, kind: &str) -> (String, u32) {
    let name = tt.line_name(line);
    if kind == "bus" {
        return ("Replacement bus".into(), crate::map::BUS_COLOR);
    }
    let own = tt.line_colors.get(line as usize).copied().flatten();
    let color = own
        .or_else(|| timetable::metro_line_color(name))
        .or_else(|| timetable::default_mode_color(tt.line_mode(line)))
        .unwrap_or(crate::map::DEFAULT_LINE_COLOR);
    (name.to_string(), color)
}

/// "Westall (platform 1)", or just the name when the platform isn't known.
fn with_platform(name: &str, platform: Option<&str>) -> String {
    match platform {
        Some(p) => format!("{name} (platform {p})"),
        None => name.to_string(),
    }
}

/// "5 min" or "1 h 5 min", rounded up to the minute.
fn minutes_text(secs: Seconds) -> String {
    let m = (secs.max(0) + 59) / 60;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

/// What to do next on trip `v` at `now` (seconds after midnight of its day), in one line:
/// where and when to board, where to get off and the next stop on the way, or where to walk
/// and when the next one leaves. Empty once the trip is over.
pub fn next_step(v: &OptionView, now: Seconds) -> String {
    let platform = |p: &str| if p.is_empty() { String::new() } else { format!(", platform {p}") };
    // A late train is still the one you're on: times are as each leg is now due.
    let (starts, delays) = (v.leg_starts(), v.leg_delays());
    for (i, l) in v.legs.iter().enumerate() {
        let (start, end) = (starts[i], l.end + delays[i]);
        if now >= end {
            continue;
        }
        if l.kind == "walk" {
            return match v.legs.get(i + 1) {
                Some(n) if n.kind == "bike" => format!("{}, then ride to {} at {}", l.what, n.to, clock(n.start)),
                Some(n) => format!("{}, then board at {} for {}{}", l.what, clock(n.start), n.what, platform(&n.platform)),
                None => l.what.clone(),
            };
        }
        // A bike or scooter leg of a ride: riding, not boarding and getting off.
        if l.kind == "bike" {
            return if now < start {
                format!("Set off in {}: ride to {}", minutes_text(start - now), l.to)
            } else {
                format!("Riding to {}, there in {}", l.to, minutes_text(end - now))
            };
        }
        if now < start {
            return format!("Board at {}{} in {}: {}", l.from, platform(&l.platform), minutes_text(start - now), l.what);
        }
        let off = format!("Get off at {} in {}", l.to, minutes_text(end - now));
        return match l.stops.iter().find(|s| s.at + delays[i] > now) {
            Some(s) => format!("{off}. Next stop {}", s.name),
            None => format!("{off}. It's the next stop"),
        };
    }
    String::new()
}

/// Where and when trip `v` first boards, for a trip on another day: "Board at Westall,
/// platform 1 at 08:00: Cranbourne train to …". Empty for a trip that's all walking.
pub fn first_board(v: &OptionView) -> String {
    v.legs
        .iter()
        .find(|l| l.kind != "walk")
        .map(|l| {
            if l.kind == "bike" {
                return format!("Set off at {}: ride to {}", clock(l.start), l.to);
            }
            let platform = if l.platform.is_empty() { String::new() } else { format!(", platform {}", l.platform) };
            format!("Board at {}{} at {}: {}", l.from, platform, clock(l.start), l.what)
        })
        .unwrap_or_default()
}

/// The leg of trip `v` you're riding at `now`, if any (not a walk).
pub fn riding_leg(v: &OptionView, now: Seconds) -> Option<usize> {
    let (starts, delays) = (v.leg_starts(), v.leg_delays());
    (0..v.legs.len()).find(|&i| {
        let l = &v.legs[i];
        l.kind != "walk" && starts[i] <= now && now < l.end + delays[i]
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_step_free_plan_never_changes_at_a_station_marked_not_step_free() {
        let stop = |id: &str| Stop { id: id.into(), name: id.into(), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let route = |id: &str| Route { id: id.into(), short_name: id.into(), long_name: id.into(), color: None, mode: Mode::Train };
        let trip = |id: &str, route: u32| Trip { id: id.into(), route, service: 0, headsign: "Sage".into() };
        let st = |stop: u32, m: i32| StopTime { stop, arrival: 8 * 3600 + m * 60, departure: 8 * 3600 + m * 60 };
        let feed = Feed {
            stops: vec![stop("Pear"), stop("Quince"), stop("Sage")],
            routes: vec![route("One"), route("Two"), route("Four")],
            trips: vec![trip("t1", 0), trip("t2", 1), trip("t4", 2)],
            stop_times: vec![vec![st(0, 0), st(1, 10)], vec![st(1, 15), st(2, 30)], vec![st(0, 5), st(2, 50)]].into(),
            services: vec!["S".into()],
            calendars: vec![Calendar { service: 0, days: 0x7f, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            stop_access: vec![1, 2, 1],
            ..Default::default()
        };
        let mut s = Session::default();
        s.set_settings(Settings { step_free: true, ..Settings::default() });
        s.set_feed(std::sync::Arc::new(feed));
        let rows = s.plan_trains(Date::from_ymd(2026, 12, 14), "Pear", "Sage", 7 * 3600, false, 3).unwrap();
        let labels: Vec<&str> = rows.iter().filter(|v| v.has_journey).map(|v| v.label.as_str()).collect();
        assert!(!labels.is_empty() && labels.iter().all(|l| !l.contains("Quince")), "{labels:?}");
    }

    #[test]
    fn a_way_leaving_much_later_does_not_hide_the_trains_before_it() {
        let stop = |id: &str| Stop { id: id.into(), name: id.into(), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let route = |id: &str| Route { id: id.into(), short_name: id.into(), long_name: id.into(), color: None, mode: Mode::Train };
        let trip = |id: String, route: u32| Trip { id, route, service: 0, headsign: "Date".into() };
        let st = |stop: u32, m: i32| StopTime { stop, arrival: 8 * 3600 + m * 60, departure: 8 * 3600 + m * 60 };
        // Direct every ten minutes, and one way by changing that leaves at 08:35.
        let mut trips: Vec<Trip> = (0..7).map(|i| trip(format!("a{i}"), 0)).collect();
        let mut times: Vec<Vec<StopTime>> = (0..7).map(|i| vec![st(0, i * 10), st(2, 30 + i * 10)]).collect();
        trips.extend([trip("b".into(), 1), trip("c".into(), 2)]);
        times.extend([vec![st(0, 35), st(1, 40)], vec![st(1, 45), st(2, 55)]]);
        let feed = Feed {
            stops: vec![stop("Oak"), stop("Mint"), stop("Date")],
            routes: vec![route("Alpha"), route("Beta"), route("Gamma")],
            trips,
            stop_times: times.into(),
            services: vec!["S".into()],
            calendars: vec![Calendar { service: 0, days: 0x7f, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            ..Default::default()
        };
        let mut s = Session::default();
        s.set_feed(std::sync::Arc::new(feed));
        let rows = s.plan_trains(Date::from_ymd(2026, 12, 14), "Oak", "Date", 7 * 3600 + 59 * 60, false, 3).unwrap();
        let firsts: Vec<Seconds> = rows.iter().filter(|v| v.first_of_train).map(|v| v.depart_at).collect();
        assert_eq!(firsts, vec![8 * 3600, 8 * 3600 + 600, 8 * 3600 + 1200]);
    }

    #[test]
    fn a_ride_says_ride_not_board_and_get_off() {
        let bike = LegView { kind: "bike", from: "Home".into(), to: "Richmond".into(), start: 100, end: 700, ..Default::default() };
        let v = OptionView { legs: vec![bike], has_journey: true, ..Default::default() };
        assert_eq!(next_step(&v, 40), "Set off in 1 min: ride to Richmond");
        assert_eq!(next_step(&v, 200), "Riding to Richmond, there in 9 min");
        assert!(first_board(&v).starts_with("Set off at "));
    }
    use crate::gtfs::*;
    use crate::settings::PlanMode;

    /// A tiny feed with a Metro Tunnel style in-seat transfer at Town Hall.
    pub(crate) fn feed() -> Feed {
        let stop = |id: &str, name: &str| Stop { id: id.into(), name: format!("{name} Railway Station"), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let st = |stop: u32, t: i32| StopTime { stop, arrival: t, departure: t };
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        Feed {
            stops: vec![stop("W", "Westall"), stop("T", "Town Hall"), stop("A", "Arden"), stop("N", "North Melbourne"), stop("U", "Upfield")],
            routes: vec![
                Route { id: "CBE".into(), short_name: "Cranbourne".into(), long_name: "Cranbourne Line".into(), color: None, mode: Mode::Train },
                Route { id: "SUY".into(), short_name: "Sunbury".into(), long_name: "Sunbury Line".into(), color: None, mode: Mode::Train },
                Route { id: "UFD".into(), short_name: "Upfield".into(), long_name: "Upfield Line".into(), color: None, mode: Mode::Train },
            ],
            trips: vec![
                Trip { id: "c1".into(), route: 0, service: 0, headsign: "West Footscray via Metro Tunnel".into() },
                Trip { id: "s1".into(), route: 1, service: 0, headsign: "West Footscray".into() },
                Trip { id: "u1".into(), route: 2, service: 0, headsign: "Upfield".into() },
            ],
            stop_times: vec![
                vec![st(0, hm(8, 0)), st(1, hm(8, 30))],
                vec![st(1, hm(8, 30)), st(2, hm(8, 37))],
                vec![st(3, hm(8, 57)), st(4, hm(9, 26))],
            ].into(),
            services: vec!["WD".into()],
            calendars: vec![Calendar { service: 0, days: 0b11111, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            calendar_dates: vec![],
            transfers: vec![Transfer { from_stop: 1, to_stop: 1, kind: 4, min_seconds: None, from_trip: Some(0), to_trip: Some(1) }],
            shapes: vec![],
            bus_lines: Default::default(),
            tram_lines: Default::default(),
            train_lines: Default::default(),
            ferry_lines: Default::default(),
            stop_access: Vec::new(),
            trip_access: Vec::new(),
            bans: Vec::new(),
        }
    }

    #[test]
    fn searches_reach_across_midnight() {
        let stop = |id: &str| Stop { id: id.into(), name: id.into(), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let st = |stop: u32, t: i32| StopTime { stop, arrival: t, departure: t };
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        let trip = |id: &str| Trip { id: id.into(), route: 0, service: 0, headsign: "Sage".into() };
        let feed = Feed {
            stops: vec![stop("Pear"), stop("Sage")],
            routes: vec![Route { id: "L".into(), short_name: "L".into(), long_name: "L".into(), color: None, mode: Mode::Train }],
            trips: vec![trip("early"), trip("late")],
            stop_times: vec![vec![st(0, hm(5, 0)), st(1, hm(5, 30))], vec![st(0, hm(23, 30)), st(1, hm(24, 10))]].into(),
            services: vec!["S".into()],
            calendars: vec![Calendar { service: 0, days: 0x7f, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            ..Default::default()
        };
        let mut s = Session::default();
        s.set_feed(std::sync::Arc::new(feed));
        let d = Date::from_ymd(2026, 12, 14);
        let mut first = |time: Seconds, arrive_by: bool| {
            let rows = s.plan_trains(d, "Pear", "Sage", time, arrive_by, 1).unwrap();
            rows.iter().find(|v| v.has_journey).map(|v| (v.depart_at, v.arrive_at))
        };
        // In by 00:15: last night's 23:30. After the last one tonight: tomorrow's 05:00.
        assert_eq!(first(hm(0, 15), true), Some((hm(-1, 30), hm(0, 10))));
        assert_eq!(first(hm(23, 45), false), Some((hm(29, 0), hm(29, 30))));

        // With a change, and only the first train of it still to run tonight: set out in
        // the morning rather than sleep at Mint.
        let trip = |id: &str, route: u32| Trip { id: id.into(), route, service: 0, headsign: "Sage".into() };
        let route = |id: &str| Route { id: id.into(), short_name: id.into(), long_name: id.into(), color: None, mode: Mode::Train };
        s.set_feed(std::sync::Arc::new(Feed {
            stops: vec![stop("Pear"), stop("Mint"), stop("Sage")],
            routes: vec![route("A"), route("B")],
            trips: vec![trip("a1", 0), trip("a2", 0), trip("b1", 1)],
            stop_times: vec![vec![st(0, hm(5, 0)), st(1, hm(5, 20))], vec![st(0, hm(23, 50)), st(1, hm(24, 10))], vec![st(1, hm(5, 30)), st(2, hm(5, 50))]].into(),
            services: vec!["S".into()],
            calendars: vec![Calendar { service: 0, days: 0x7f, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            ..Default::default()
        }));
        let rows = s.plan_trains(d, "Pear", "Sage", hm(23, 45), false, 1).unwrap();
        let departs: Vec<Seconds> = rows.iter().filter(|v| v.has_journey).map(|v| v.depart_at).collect();
        assert_eq!(departs, vec![hm(29, 0)]);
    }

    #[test]
    fn a_saved_ride_to_a_spot_stays_one_when_its_stop_is_renamed() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed()));
        s.station_named(Date::from_ymd(2026, 12, 14), "Arden").unwrap();
        let spot = crate::map::LatLon::new(-37.8, 144.9);
        let mut f = Favourite::of(&StopRef::new("Old name", "W"), &StopRef::named("12 Smith St"))
            .with_mode(PlanMode::Ride)
            .with_spots(None, Some(spot));
        assert!(s.refresh_ends(&mut f));
        assert_eq!((f.from.as_str(), f.to.as_str(), f.mode, f.to_at), ("Westall", "12 Smith St", PlanMode::Ride, Some(spot)));
        assert!(!s.refresh_ends(&mut f));
    }

    #[test]
    fn a_tapped_train_says_where_it_goes_and_its_stops_left() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed()));
        let d = Date::from_ymd(2026, 12, 14);
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        // The Cranbourne train runs on as the Sunbury one; either id finds it.
        let i = s.train_info(d, "c1", hm(8, 10), None).unwrap();
        assert!(i.title.contains(" to "), "{}", i.title);
        assert_eq!(i.stops.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["Town Hall", "Arden"]);
        assert_eq!(i.stops[0].2, hm(8, 30));
        assert_eq!(s.station_named(d, &i.stops[0].1).as_deref(), Some("Town Hall"));
        assert!(i.detail.contains("Next stop Town Hall at"), "{}", i.detail);
        assert!(s.train_info(d, "s1", hm(8, 10), None).is_some());
        let mut live = LiveFeed::default();
        live.delays.insert("u1".into(), crate::live::TripDelay { next: Some(180), ..Default::default() });
        let u = s.train_info(d, "u1", hm(8, 50), Some(&live)).unwrap();
        assert_eq!((u.title.as_str(), u.to.as_str()), ("Upfield train to Upfield", "to Upfield"));
        assert!(u.detail.starts_with("Running 3 min late"), "{}", u.detail);
        assert_eq!((u.status.as_str(), u.level, u.line.as_str()), ("3 min late", 2, "Upfield"));
        assert_eq!(u.stops.len(), 2);
        assert!(u.facts.starts_with("Arrives Upfield ") && u.facts.ends_with(", 2 stops"), "{}", u.facts);
        assert_eq!((i.status.as_str(), i.level), ("", 0));
        assert!(s.train_info(d, "nope", hm(8, 50), None).is_none());
    }

    #[test]
    fn in_seat_transfer_plans_as_one_train_and_search_works() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed()));
        let d = Date::from_ymd(2026, 12, 14);
        assert_eq!(s.search(d, "nor", 6), vec!["North Melbourne"]);
        assert_eq!(s.search(d, "town", 6), vec!["Town Hall"]);
        assert!(s.search(d, "Upfield", 6).is_empty(), "exact name needs no suggestions");
        // Picked from the list, the exact name has no suggestions but still names a station.
        assert_eq!(s.station_named(d, "Upfield").as_deref(), Some("Upfield"));
        assert_eq!(s.station_named(d, " North Melbourne ").as_deref(), Some("North Melbourne"));
        assert_eq!(s.station_named(d, "Nowhere"), None);
        let rows = s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap();
        assert_eq!(rows[0].arrive, "09:26");
        assert_eq!(rows[0].changes, "1");
        assert!(rows[0].legs[0].note.contains("Becomes a Sunbury train at Town Hall"), "{:?}", rows[0].legs[0]);
        assert!(rows[0].legs[0].title.ends_with("to West Footscray via Metro Tunnel"), "{:?}", rows[0].legs[0]);
        // No colours in this feed's routes: Melbourne's own line colours stand in.
        assert_eq!((rows[0].legs[0].line.as_str(), rows[0].legs[0].color), ("Cranbourne", 0xFF27_9FD5));
        // Every option with a journey comes with its map: here the stations have no position,
        // so there is nothing to place, but the map is still there (and empty).
        assert!(rows.iter().all(|r| r.map.is_some() == r.has_journey));
        // Boarding the same train at Town Hall shows the Sunbury part's headsign.
        let rows = s.plan(d, "Town Hall", "Arden", 8 * 3600).unwrap();
        assert!(rows[0].legs[0].title.ends_with("Sunbury train to West Footscray"), "{:?}", rows[0].legs[0]);
        // Every option shown is a trip that works: no empty rows.
        let rows = s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap();
        assert!(rows.iter().all(|r| r.has_journey), "{rows:?}");
        assert_eq!(rows[0].label, "Change at Arden, walk to North Melbourne", "{rows:?}");
        assert!(rows[0].fastest && rows.iter().filter(|r| r.fastest).count() == 1);
        assert_eq!(rows[0].depart_at, 8 * 3600);
        assert_eq!(rows[0].bus_note, "", "all trains");
        // Live news: the joined Cranbourne/Sunbury train is 2 min late (its second part's id
        // counts too) and the Upfield train is cancelled.
        let mut rows = rows;
        let mut feed = crate::live::LiveFeed::default();
        feed.delays.insert("s1".into(), crate::live::TripDelay { next: Some(120), ..Default::default() });
        feed.cancelled.insert("u1".into());
        s.apply_live(&mut rows, Some(&feed));
        assert_eq!(rows[0].legs[0].live, "Running about 2 min late");
        assert_eq!(rows[0].legs.last().unwrap().live, "Cancelled");
        assert_eq!(rows[0].live_summary, "A service on this trip is cancelled");
        assert_eq!(rows[0].live_level, LiveLevel::Problem);
        s.apply_live(&mut rows, None);
        assert_eq!(rows[0].live_summary, "");
        assert!(rows[0].legs.iter().all(|l| l.live.is_empty()));
        assert_eq!(s.date_range(), Some((Date::from_ymd(2026, 12, 1), Date::from_ymd(2026, 12, 31))));
        // Saturday: weekday service doesn't run.
        let sat = Date::from_ymd(2026, 12, 19);
        let rows = s.plan(sat, "Westall", "Upfield", 8 * 3600).unwrap_or_default();
        assert!(rows.is_empty() || !rows[0].has_journey);
    }

    #[test]
    fn saved_stops_keep_their_ids() {
        use crate::names::StopRef;
        let mut s = Session::default();
        s.set_feed(Arc::new(feed()));
        let d = Date::from_ymd(2026, 12, 14);
        assert_eq!(
            s.stop(d, "westall station"),
            Some(StopRef::new("Westall", "W"))
        );
        assert_eq!(s.stop(d, "Nowhere"), None);
        // Saved before ids were kept: the id is filled in from the name.
        let mut old = StopRef::named("town hall");
        assert!(s.refresh_stop(&mut old));
        assert_eq!(old, StopRef::new("Town Hall", "T"));
        assert!(!s.refresh_stop(&mut old));
        // Renamed in the feed: found by its id, shown by its new name.
        let mut renamed = StopRef::new("Arden Street", "A");
        assert!(s.refresh_stop(&mut renamed));
        assert_eq!(renamed, StopRef::new("Arden", "A"));
        // Not in the timetable: left as saved.
        let mut gone = StopRef::new("Nowhere", "Z");
        assert!(!s.refresh_stop(&mut gone));
    }

    /// [feed] with the same three trips every 15 minutes, four times.
    fn feed_every_15_min() -> Feed {
        let mut f = feed();
        let (trips, times) = (f.trips.clone(), f.stop_times.lists().collect::<Vec<_>>());
        for k in 1..4 {
            let base = f.trips.len() as u32;
            for (t, st) in trips.iter().zip(&times) {
                f.trips.push(Trip { id: format!("{}-{k}", t.id), ..t.clone() });
                f.stop_times.push(&st.iter().map(|x| StopTime { arrival: x.arrival + k * 900, departure: x.departure + k * 900, ..*x }).collect::<Vec<_>>());
            }
            f.transfers.push(Transfer { from_stop: 1, to_stop: 1, kind: 4, min_seconds: None, from_trip: Some(base), to_trip: Some(base + 1) });
        }
        f
    }

    #[test]
    fn a_pinned_train_running_late_is_never_swapped_for_the_next_one() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed_every_15_min()));
        let d = Date::from_ymd(2026, 12, 14);
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        let rows = s.plan_trains(d, "Westall", "Upfield", hm(8, 10), false, 1).unwrap();
        let pinned = rows[0].clone();
        assert_eq!(pinned.depart_at, hm(8, 15));
        // Pinned at its timetabled time, or at a late time from live news since changed.
        for late in [0, 2, 4, 9, 12] {
            let v = s.find_pinned(d, "Westall", "Upfield", hm(8, 15) + late * 60, &pinned.label, &[], None).unwrap();
            assert_eq!(v.depart_at, hm(8, 15), "pinned {late} min late");
        }
        // Gone from the timetable: nothing, rather than the next train.
        let gone = s.find_pinned(d, "Westall", "Upfield", hm(9, 10), &pinned.label, &[], None);
        assert!(gone.is_none(), "{gone:?}");
    }

    #[test]
    fn a_pin_with_its_trains_stays_on_them_however_late() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed_every_15_min()));
        let d = Date::from_ymd(2026, 12, 14);
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        let rows = s.plan_trains(d, "Westall", "Upfield", hm(8, 10), false, 1).unwrap();
        let pinned = rows[0].clone();
        assert_eq!(pinned.depart_at, hm(8, 15));
        assert!(!pinned.trip_ids.is_empty());
        // Saved at a late time, even later than the next train: still its own trains.
        for late in [0, 3, 12, 16, 25] {
            let v = s.find_pinned(d, "Westall", "Upfield", hm(8, 15) + late * 60, &pinned.label, &pinned.trip_ids, None).unwrap();
            assert_eq!((v.depart_at, &v.trip_ids), (hm(8, 15), &pinned.trip_ids), "pinned {late} min late");
        }
        // Ids from another timetable: found by its time, as before.
        let other = vec!["gone".to_string()];
        let v = s.find_pinned(d, "Westall", "Upfield", hm(8, 19), &pinned.label, &other, None).unwrap();
        assert_eq!(v.depart_at, hm(8, 15));
    }

    #[test]
    fn a_plan_made_on_a_copy_is_taken_back() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed_every_15_min()));
        let d = Date::from_ymd(2026, 12, 14);
        let mut copy = s.clone();
        let rows = copy.plan_trains(d, "Westall", "Upfield", 7 * 3600 + 55 * 60, false, 3).unwrap();
        assert!(s.train_pick(0).is_none());
        s.adopt_plan(copy);
        assert!(s.train_pick(rows.len() - 1).is_some());
        assert_eq!(s.last_plan.as_ref().unwrap().1.len(), rows.len());
    }

    #[test]
    fn the_next_three_trains_each_with_their_ways_to_change() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed_every_15_min()));
        let d = Date::from_ymd(2026, 12, 14);
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        let rows = s.plan_trains(d, "Westall", "Upfield", hm(7, 55), false, 3).unwrap();
        // One train after another, each with its quickest way first and the rest under it.
        let firsts: Vec<OptionView> = rows.iter().filter(|r| r.first_of_train).cloned().collect();
        assert_eq!(firsts.iter().map(|r| r.depart_at).collect::<Vec<_>>(), vec![hm(8, 0), hm(8, 15), hm(8, 30)], "{rows:?}");
        assert!(rows.windows(2).all(|w| w[0].train <= w[1].train));
        for r in &rows {
            let first = &firsts[r.train];
            assert_eq!(r.depart_at, first.depart_at);
            assert!(r.arrive_at >= first.arrive_at);
        }
        // One "Fastest": the trip that takes least time, whichever train it's on.
        let quick: Vec<&OptionView> = rows.iter().filter(|r| r.fastest).collect();
        assert_eq!(quick.len(), 1, "{rows:?}");
        assert!(rows.iter().filter(|r| r.has_journey).all(|r| r.arrive_at - r.depart_at >= quick[0].arrive_at - quick[0].depart_at));
        assert!(firsts.iter().all(|f| f.others == rows.iter().filter(|r| r.train == f.train).count() - 1));
        // Live news and the maps line up with these rows.
        assert_eq!(s.last_plan.as_ref().unwrap().1.len(), rows.len());
        let mut rows = rows;
        s.apply_live(&mut rows, Some(&crate::live::LiveFeed::default()));
        assert!(s.train_pick(rows.len() - 1).is_some());
        // After each change, the next one if you miss it (none on the first train).
        for r in &rows {
            let first = r.legs.iter().position(|l| l.kind != "walk");
            assert!(first.is_none_or(|f| r.legs[f].backup.is_empty()), "{r:?}");
        }
        let backups: Vec<&str> = rows.iter().flat_map(|r| r.legs.iter().map(|l| l.backup.as_str())).filter(|b| !b.is_empty()).collect();
        assert!(!backups.is_empty() && backups.iter().all(|b| b.starts_with("Next train ") && b.contains(" min later · arrives ")), "{backups:?}");
        // Sorted by changes: each train's ways with the fewest first, and back again.
        let planned = rows.clone();
        let ch = |v: &OptionView| v.changes.parse::<i32>().unwrap_or(0);
        s.sort_plan(&mut rows, SortBy::FewerChanges);
        assert_eq!(rows.len(), planned.len());
        for w in rows.windows(2).filter(|w| w[0].train == w[1].train) {
            assert!(ch(&w[0]) <= ch(&w[1]), "{rows:?}");
        }
        let tops: Vec<OptionView> = rows.iter().filter(|r| r.first_of_train).cloned().collect();
        assert!(tops.windows(2).all(|w| ch(&w[0]) <= ch(&w[1])));
        assert!(tops.iter().all(|f| f.others == rows.iter().filter(|r| r.train == f.train).count() - 1));
        assert_eq!(s.last_plan.as_ref().unwrap().1.len(), rows.len());
        // The journeys moved with them: live news still lines up.
        s.apply_live(&mut rows, Some(&crate::live::LiveFeed::default()));
        s.sort_plan(&mut rows, SortBy::Soonest);
        assert_eq!(rows.iter().map(|r| r.label.clone()).collect::<Vec<_>>(), planned.iter().map(|r| r.label.clone()).collect::<Vec<_>>());
        assert_eq!(rows.iter().map(|r| r.first_of_train).collect::<Vec<_>>(), planned.iter().map(|r| r.first_of_train).collect::<Vec<_>>());
        // Arriving by: the three latest that make it, latest first.
        let by = s.plan_trains(d, "Westall", "Upfield", firsts[2].arrive_at, true, 3).unwrap();
        let deps: Vec<i32> = by.iter().filter(|r| r.first_of_train).map(|r| r.depart_at).collect();
        assert_eq!(deps, vec![hm(8, 30), hm(8, 15), hm(8, 0)], "{by:?}");
        // Earlier: three trains back; later when arriving by: the third train after.
        assert_eq!(s.leave_for_earlier_trains(d, "Westall", "Upfield", firsts[2].arrive_at, 3), Some(hm(8, 0)));
        let later = s.arrive_for_later_trains(d, "Westall", "Upfield", hm(8, 1), 3).unwrap();
        assert!(later > firsts[2].arrive_at, "{later}");
        // Those two leave the plan on screen alone.
        assert_eq!(s.last_plan.as_ref().unwrap().1.len(), by.len());
    }

    #[test]
    fn arrive_by_stops_on_legs_and_a_pinned_trip_found_again() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed()));
        let d = Date::from_ymd(2026, 12, 14);
        let leave = s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap();
        let top = leave[0].clone();
        // Each ride lists the stops between, in order and in time.
        let ride = &top.legs[0];
        assert_eq!((ride.from.as_str(), ride.start), ("Westall", top.depart_at));
        assert!(!ride.stops.is_empty() && ride.stops.windows(2).all(|w| w[0].at <= w[1].at), "{:?}", ride.stops);
        assert!(ride.stops.iter().all(|st| st.name != ride.from && st.name != ride.to && st.at > ride.start && st.at < ride.end));
        assert!(!ride.what.is_empty() && !ride.what.contains(':'), "{}", ride.what);
        // Arriving by the top trip's arrival finds a trip that makes it, leaving no earlier.
        let by = s.plan_by(d, "Westall", "Upfield", top.arrive_at, true).unwrap();
        assert!(!by.is_empty() && by[0].fastest);
        assert!(by.iter().all(|v| v.arrive_at <= top.arrive_at));
        assert!(by[0].depart_at >= top.depart_at);
        // Too early for any train: nothing.
        assert!(s.plan_by(d, "Westall", "Upfield", 6 * 3600, true).unwrap().is_empty());
        // The pinned trip is found again by its name and leave time, without touching the plan.
        let again = s.trip_and_trains(d, "Westall", "Upfield", top.depart_at, &top.label, None).unwrap().0;
        assert_eq!((again.label.as_str(), again.depart_at, again.arrive_at), (top.label.as_str(), top.depart_at, top.arrive_at));
        assert!(s.trip_and_trains(d, "Westall", "Upfield", top.depart_at, "No such option", None).is_none());
        // What to do next, before, on and after the first leg.
        let before = next_step(&top, top.depart_at - 300);
        assert!(before.starts_with("Board at Westall") && before.contains(" in 5 min: "), "{before}");
        let first = &top.legs[0];
        let on = next_step(&top, first.start + 60);
        assert!(on.starts_with(&format!("Get off at {} in ", first.to)) && on.contains("Next stop "), "{on}");
        assert_eq!(riding_leg(&top, first.start + 60), Some(0));
        assert_eq!(riding_leg(&top, top.depart_at - 1), None);
        assert_eq!(next_step(&top, top.arrive_at), "");
        assert!(first_board(&top).starts_with("Board at Westall"), "{}", first_board(&top));
        assert!(first_board(&top).contains(&format!(" at {}: ", clock(top.depart_at))), "{}", first_board(&top));
    }

    #[test]
    fn platforms_show_on_legs_and_live_times_replan() {
        let mut f = feed();
        f.stops[0].platform = "2".into();
        let mut s = Session::default();
        s.set_feed(Arc::new(f));
        let d = Date::from_ymd(2026, 12, 14);
        let rows = s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap();
        assert!(rows[0].legs[0].detail.starts_with("Westall → Arden, arrive"), "{:?}", rows[0].legs[0]);
        assert_eq!(rows[0].legs[0].platform, "2");
        assert_eq!(rows[0].platform, "2");
        assert!(!s.planned_live());
        // The Upfield train cancelled: planned on live times, no trip gets there.
        let mut live = crate::live::LiveFeed::default();
        live.cancelled.insert("u1".into());
        s.set_live(d, Some(&live));
        let rows = s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap_or_default();
        assert!(rows.iter().all(|r| !r.has_journey), "{rows:?}");
        assert!(rows.is_empty() || s.planned_live());
        // Live times off again: back to the timetable.
        s.set_live(d, None);
        let rows = s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap();
        assert_eq!(rows[0].arrive, "09:26");
        assert!(!s.planned_live());
        // The same feed again: its live timetable, kept, is used again.
        s.set_live(d, Some(&live));
        assert!(s.live_tt.is_some() && s.live_on);
        assert!(s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap_or_default().iter().all(|r| !r.has_journey));
        // A newer feed with nothing cancelled: made again.
        let newer = crate::live::LiveFeed { fetched_at: 5, ..Default::default() };
        s.set_live(d, Some(&newer));
        assert_eq!(s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap()[0].arrive, "09:26");
        s.set_live(d, None);
        // Live trains on the map: the trip's own train and others on its lines.
        let mut pos = crate::live::LiveFeed::default();
        let v = |t: &str, r: &str| crate::live::Vehicle { trip_id: t.into(), route_id: r.into(), lat: -37.7, lon: 144.9, ..Default::default() };
        pos.vehicles = vec![v("u1", "UFD"), v("u9", "UFD"), v("x", "PKM")];
        let pick = s.train_pick(0).unwrap();
        let live = pick.live(&pos);
        let shown: Vec<(&str, bool)> = live.iter().map(|t| (t.trip_id.as_str(), t.own)).collect();
        assert_eq!(shown, vec![("u1", true), ("u9", false)]);
        // With when yours was seen.
        pos.vehicles[0].timestamp = 1000;
        assert_eq!(pick.own_seen_at(&pos), Some(1000));
    }

    /// [feed] with a tram from a stop 150 m from Upfield station to a stop in Coburg, and a
    /// bus stop 2 km away that nothing walks to.
    fn feed_with_tram() -> Feed {
        let mut f = feed();
        f.stops[4].lat = -37.6660;
        f.stops[4].lon = 144.9460;
        let mut tram = Feed {
            stops: vec![
                Stop { id: "1".into(), name: "Upfield Station/Railway Pde".into(), parent: None, location_type: 0, lat: -37.6674, lon: 144.9460, platform: String::new() },
                Stop { id: "2".into(), name: "Bell St/Sydney Rd".into(), parent: None, location_type: 0, lat: -37.7440, lon: 144.9630, platform: String::new() },
            ],
            routes: vec![Route { id: "19".into(), short_name: "19".into(), long_name: "North Coburg - Flinders St".into(), color: None, mode: Mode::Tram }],
            trips: vec![Trip { id: "t1".into(), route: 0, service: 0, headsign: "Flinders Street".into() }],
            stop_times: vec![vec![
                StopTime { stop: 0, arrival: 9 * 3600 + 40 * 60, departure: 9 * 3600 + 40 * 60 },
                StopTime { stop: 1, arrival: 10 * 3600, departure: 10 * 3600 },
            ]].into(),
            services: vec!["WD".into()],
            calendars: vec![Calendar { service: 0, days: 0b11111, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            ..Default::default()
        };
        tram.stops.push(Stop { id: "3".into(), name: "Far Away".into(), parent: None, location_type: 0, lat: -37.70, lon: 144.90, platform: String::new() });
        f.absorb(tram, Mode::Tram.id_prefix());
        f
    }

    #[test]
    fn trams_plan_with_a_walk_from_the_station_and_can_be_left_out() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed_with_tram()));
        let d = Date::from_ymd(2026, 12, 14);
        // Train stations come first in the search, then stops.
        assert_eq!(s.search(d, "upf", 6), vec!["Upfield", "Upfield Station/Railway Pde"]);
        // A name typed in full still lists the others that start with it, itself first.
        assert_eq!(s.search(d, "Upfield", 6), vec!["Upfield", "Upfield Station/Railway Pde"]);
        // Punctuation and short words: "Pde" is Parade, "/" a break between words.
        assert_eq!(s.search(d, "upfield station railway parade", 6), vec!["Upfield Station/Railway Pde"]);
        assert_eq!(s.search(d, "bell street sydney", 6), vec!["Bell St/Sydney Rd"]);
        let rows = s.plan(d, "Westall", "Bell St/Sydney Rd", 7 * 3600 + 55 * 60).unwrap();
        let legs = &rows[0].legs;
        assert_eq!(rows[0].arrive, "10:00", "{rows:?}");
        assert_eq!(legs.last().unwrap().kind, "tram");
        assert!(legs.last().unwrap().title.contains("Tram 19 to Flinders Street"), "{legs:?}");
        assert!(legs.iter().any(|l| l.kind == "walk" && l.title.contains("Walk to Upfield Station/Railway Pde")), "{legs:?}");
        // The map draws the tram stop to stop, in tram green.
        let map = rows[0].map.as_ref().unwrap();
        let tram = map.legs.iter().find(|l| l.kind == crate::map::MapLegKind::Tram).unwrap();
        assert_eq!(tram.color, 0xFF78_BE20);
        // Trains only: no way to get there.
        s.set_settings(Settings { modes: crate::settings::Modes::TrainsOnly, ..Settings::default() });
        assert!(s.plan(d, "Westall", "Bell St/Sydney Rd", 7 * 3600 + 55 * 60).is_err());
        assert_eq!(s.plan(d, "Westall", "Upfield", 7 * 3600 + 55 * 60).unwrap()[0].arrive, "09:26");
    }

    #[test]
    fn settings_slow_the_walks_and_keep_the_cutoff() {
        let mut s = Session::default();
        s.set_feed(Arc::new(feed()));
        let d = Date::from_ymd(2026, 12, 14);
        let t = 7 * 3600 + 55 * 60;
        let walk = |s: &mut Session| s.plan(d, "Westall", "Upfield", t).unwrap()[0].walk.parse::<i32>().unwrap();
        let normal = walk(&mut s);
        assert!(normal > 0);
        s.set_settings(Settings { walk_percent: 150, extra_change_minutes: 5, cutoff_minutes: 15, ..Settings::default() });
        let slow = walk(&mut s);
        assert!(slow > normal, "{slow} should be more than {normal}");
        // Still the same train: there is time to spare at Arden.
        assert_eq!(s.plan(d, "Westall", "Upfield", t).unwrap()[0].arrive, "09:26");
        s.set_settings(Settings::default());
        assert_eq!(walk(&mut s), normal);
    }

    /// Build 51 at night: the tunnel train ends at Town Hall, a Craigieburn train runs from
    /// Flinders Street to North Melbourne, and the Upfield train starts at North Melbourne.
    fn night_feed() -> Feed {
        let stop = |id: &str, name: &str| Stop { id: id.into(), name: format!("{name} Railway Station"), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let st = |stop: u32, t: i32| StopTime { stop, arrival: t, departure: t };
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        let route = |id: &str, name: &str| Route { id: id.into(), short_name: name.into(), long_name: format!("{name} Line"), color: None, mode: Mode::Train };
        let trip = |id: &str, route: u32, to: &str| Trip { id: id.into(), route, service: 0, headsign: to.into() };
        Feed {
            stops: vec![stop("W", "Westall"), stop("T", "Town Hall"), stop("F", "Flinders Street"), stop("N", "North Melbourne"), stop("A", "Arden"), stop("U", "Upfield")],
            routes: vec![route("PKM", "Pakenham"), route("CGB", "Craigieburn"), route("UFD", "Upfield")],
            trips: vec![trip("p1", 0, "Sunbury via Metro Tunnel"), trip("p2", 0, "Sunbury via Metro Tunnel"), trip("c1", 1, "Craigieburn"), trip("u1", 2, "Upfield")],
            stop_times: vec![
                vec![st(0, hm(1, 54)), st(1, hm(2, 25))],
                vec![st(0, hm(3, 30)), st(1, hm(4, 1)), st(4, hm(4, 7))],
                vec![st(2, hm(2, 42)), st(3, hm(2, 49))],
                vec![st(3, hm(3, 19)), st(5, hm(3, 47))],
            ].into(),
            services: vec!["SAT".into()],
            calendars: vec![Calendar { service: 0, days: 0b1111111, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            calendar_dates: vec![],
            transfers: vec![],
            shapes: vec![],
            bus_lines: Default::default(),
            tram_lines: Default::default(),
            train_lines: Default::default(),
            ferry_lines: Default::default(),
            stop_access: Vec::new(),
            trip_access: Vec::new(),
            bans: Vec::new(),
        }
    }

    #[test]
    fn the_night_train_changes_at_north_melbourne_without_walking_to_arden() {
        let mut s = Session::default();
        s.set_feed(Arc::new(night_feed()));
        let d = Date::from_ymd(2026, 12, 19);
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        let rows = s.plan_trains(d, "Westall", "Upfield", hm(1, 50), false, 3).unwrap();
        let top = rows.iter().find(|r| r.depart_at == hm(1, 54)).expect("the 01:54 train is offered");
        assert_eq!(top.label, "Change at Town Hall, walk to Flinders Street, then change at North Melbourne", "{rows:?}");
        assert_eq!(top.arrive_at, hm(3, 47));
        for r in &rows {
            assert!(!r.legs.windows(2).any(|w| w[0].kind == "walk" && w[1].kind == "walk"), "{r:?}");
            assert!(!r.label.contains("Arden"), "{r:?}");
        }
        // A trip pinned on build 51 by the change it was planned for is still found.
        let found = s.trip_and_trains(d, "Westall", "Upfield", hm(1, 50), "Change at Town Hall, walk to Flinders Street", None);
        assert_eq!(found.map(|f| f.0.label), Some(top.label.clone()));
    }

    /// Westall to Upfield at night by Bus 630: walk to the bus stop, bus to Huntingdale,
    /// walk to the station, train on. Two buses, half an hour apart.
    fn bus_first_feed() -> Feed {
        let stop = |id: &str, name: &str| Stop { id: id.into(), name: name.into(), parent: None, location_type: 0, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let st = |stop: u32, t: i32| StopTime { stop, arrival: t, departure: t };
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        let walk = |from_stop: u32, to_stop: u32, s: i32| Transfer { from_stop, to_stop, kind: 2, min_seconds: Some(s), from_trip: None, to_trip: None };
        Feed {
            stops: vec![
                stop("W", "Westall Railway Station"),
                stop("B", "Best St/North Rd"),
                stop("H", "Huntingdale Station/Haughton Rd"),
                stop("D", "Huntingdale Railway Station"),
                stop("U", "Upfield Railway Station"),
            ],
            routes: vec![
                Route { id: "630".into(), short_name: "630".into(), long_name: "Elwood - Monash".into(), color: None, mode: Mode::Bus },
                Route { id: "PKM".into(), short_name: "Pakenham".into(), long_name: "Pakenham Line".into(), color: None, mode: Mode::Train },
            ],
            trips: vec![
                Trip { id: "b1".into(), route: 0, service: 0, headsign: "Monash".into() },
                Trip { id: "b2".into(), route: 0, service: 0, headsign: "Monash".into() },
                Trip { id: "t1".into(), route: 1, service: 0, headsign: "Upfield".into() },
                Trip { id: "t2".into(), route: 1, service: 0, headsign: "Upfield".into() },
            ],
            stop_times: vec![
                vec![st(1, hm(1, 49)), st(2, hm(1, 52))],
                vec![st(1, hm(2, 19)), st(2, hm(2, 22))],
                vec![st(3, hm(2, 0)), st(4, hm(2, 40))],
                vec![st(3, hm(2, 30)), st(4, hm(3, 10))],
            ].into(),
            services: vec!["SAT".into()],
            calendars: vec![Calendar { service: 0, days: 0b1111111, start: Date::from_ymd(2026, 12, 1), end: Date::from_ymd(2026, 12, 31) }],
            calendar_dates: vec![],
            transfers: vec![walk(0, 1, 180), walk(2, 3, 120)],
            shapes: vec![],
            bus_lines: Default::default(),
            tram_lines: Default::default(),
            train_lines: Default::default(),
            ferry_lines: Default::default(),
            stop_access: Vec::new(),
            trip_access: Vec::new(),
            bans: Vec::new(),
        }
    }

    #[test]
    fn a_trip_planned_a_minute_later_is_the_same_trip_not_another_option() {
        let mut s = Session::default();
        s.set_feed(Arc::new(bus_first_feed()));
        let d = Date::from_ymd(2026, 12, 19);
        let hm = |h: i32, m: i32| h * 3600 + m * 60;
        for asked in [hm(1, 37), hm(1, 39), hm(1, 46)] {
            let rows = s.plan_trains(d, "Westall", "Upfield", asked, false, 3).unwrap();
            let firsts: Vec<&OptionView> = rows.iter().filter(|r| r.first_of_train).collect();
            // It leaves to walk to the 01:49 bus at 01:46, not when it was asked for, and
            // waits only for the train at Huntingdale.
            assert_eq!(firsts[0].depart_at, hm(1, 46), "{rows:?}");
            assert_eq!(firsts[0].wait, "6", "{rows:?}");
            // Each option rides other buses and trains: the next one is the 02:19 bus.
            assert_eq!(firsts.len(), 2, "{rows:?}");
            assert_eq!(firsts[1].depart_at, hm(2, 16), "{rows:?}");
            for (i, a) in rows.iter().enumerate() {
                assert!(rows[i + 1..].iter().all(|b| b.trip_ids != a.trip_ids), "{rows:?}");
            }
        }
    }

    #[test]
    fn a_change_is_found_among_the_changes_a_name_lists() {
        let label = "Change at Caulfield, Frankston train, then change at Parliament";
        assert!(names_change(label, "Change at Caulfield, Frankston train"));
        assert!(names_change(label, "Change at Parliament"));
        assert!(!names_change(label, "Change at Caulfield"));
        assert!(!names_change(label, ""));
    }
}

/// A whole network in one plain GTFS zip, as Auckland Transport publishes it: each route's
/// route_type says what runs on it, and ferries are planned like the rest.
#[cfg(test)]
mod city_tests {
    use super::*;
    use crate::gtfs::{Mode, PartFile};
    use std::io::Write;

    fn zip_file(path: &std::path::Path, files: &[(&str, &str)]) {
        let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, text) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn a_mixed_network_plans_a_train_then_a_walk_then_a_ferry() {
        let dir = std::env::temp_dir().join(format!("city-net-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("auckland.zip");
        zip_file(
            &path,
            &[
                (
                    "stops.txt",
                    "stop_id,stop_name,stop_lat,stop_lon,location_type,parent_station\n\
                     NM,Newmarket Train Station,-36.8698,174.7781,0,\n\
                     BM,Britomart Train Station,-36.8443,174.7676,0,\n\
                     DT,Downtown Ferry Terminal Pier 1,-36.8426,174.7672,0,\n\
                     DV,Devonport Wharf,-36.8333,174.7953,0,\n\
                     B1,Queen Street 1,-36.8470,174.7660,0,\n",
                ),
                (
                    "routes.txt",
                    "route_id,route_short_name,route_long_name,route_type,route_color\n\
                     WEST,WEST,Western Line,2,\n\
                     DEV,DEV,Devonport Ferry,4,\n\
                     70,70,Botany to Britomart,3,\n",
                ),
                ("trips.txt", "route_id,service_id,trip_id,trip_headsign\nWEST,S,t1,Britomart\nDEV,S,f1,Devonport\n70,S,b1,Botany\n"),
                (
                    "stop_times.txt",
                    "trip_id,stop_id,arrival_time,departure_time,stop_sequence\n\
                     t1,NM,08:00:00,08:00:00,1\nt1,BM,08:08:00,08:08:00,2\n\
                     f1,DT,08:20:00,08:20:00,1\nf1,DV,08:32:00,08:32:00,2\n\
                     b1,B1,09:00:00,09:00:00,1\nb1,BM,09:05:00,09:05:00,2\n",
                ),
                (
                    "calendar.txt",
                    "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nS,1,1,1,1,1,1,1,20261201,20261231\n",
                ),
            ],
        );
        let feed = Feed::read_part_files(&[PartFile { mode: None, prefix: String::new(), path: path.clone() }], |_| {}).unwrap();
        assert_eq!(feed.mode_counts(), (1, 0, 1, 1));
        let ix = crate::stops::StopIndex::from_feed(&feed);
        let kind = |id: &str| ix.get(ix.find_id(id).unwrap()).mode;
        assert_eq!((kind("BM"), kind("DV"), kind("B1")), (Mode::Train, Mode::Ferry, Mode::Bus));
        assert!(feed.lines(Mode::Ferry).is_empty(), "no shapes in this feed");

        let mut s = Session::default();
        s.set_links(crate::city::City::Auckland.links());
        s.set_feed(Arc::new(feed));
        let d = Date::from_ymd(2026, 12, 14);
        let rows = s.plan(d, "Newmarket", "Devonport Wharf", 7 * 3600 + 55 * 60).unwrap();
        assert_eq!(rows[0].arrive, "08:32", "{rows:?}");
        let legs = &rows[0].legs;
        assert_eq!(legs.last().unwrap().kind, "ferry", "{legs:?}");
        assert!(legs.last().unwrap().title.contains("Ferry Devonport to Devonport"), "{legs:?}");
        assert!(legs.iter().any(|l| l.kind == "walk"), "{legs:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
