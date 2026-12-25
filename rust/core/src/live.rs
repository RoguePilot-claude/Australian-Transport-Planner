//! Live delays, cancellations and service alerts from a city's GTFS Realtime feeds
//! (Transport Victoria's, Transport for NSW's, Auckland Transport's), and what they mean for
//! a planned trip. The feeds are Protocol Buffers; the few
//! fields used here are read by a small decoder, so the core needs no extra crates.

use crate::gtfs::Mode;
use crate::timetable::{Connection, Journey, Leg, Timetable};
use crate::{clock, Date, Seconds};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The Metro Train feeds. The API key goes in a request header (see [KEY_HEADERS]).
pub const TRIP_UPDATES_URL: &str =
    "https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/trip-updates";
pub const SERVICE_ALERTS_URL: &str =
    "https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/service-alerts";
pub const VEHICLE_POSITIONS_URL: &str =
    "https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/vehicle-positions";
/// The portal's page names the header KeyID and its OpenAPI files name the second, so both are sent.
pub const KEY_HEADERS: [&str; 2] = ["KeyID", "Ocp-Apim-Subscription-Key"];

/// How late one trip is running. Positive is late, in seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TripDelay {
    /// The delay at each stop the feed gave one for, by GTFS stop id.
    pub by_stop: HashMap<String, i32>,
    /// The first delay the feed gave (the next stop, as passed stops drop off).
    pub next: Option<i32>,
    /// Stops the feed gave a clock time for and no delay (some agencies send only times),
    /// as seconds after the city's midnight; turned into delays against the timetable by
    /// [LiveFeed::delays_for].
    pub clock: HashMap<String, i32>,
    /// Stops the trip now runs through without stopping (SKIPPED), by GTFS stop id.
    pub skipped: HashSet<String>,
}

/// A disruption notice. Active periods are (start, end) in epoch seconds; 0 means open-ended,
/// and no periods at all means always active.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveAlert {
    pub header: String,
    pub description: String,
    pub route_ids: HashSet<String>,
    pub stop_ids: HashSet<String>,
    pub periods: Vec<(u64, u64)>,
}

impl LiveAlert {
    /// Whether the alert is about car parks (a car park closed or full, fewer car spaces,
    /// parking works): its headline says so, or its text does and the headline says nothing
    /// about the trains, trams or buses themselves.
    pub fn about_car_parks(&self) -> bool {
        const PARKING: [&str; 7] = ["car park", "carpark", "car-park", "car space", "parking", "car bay", "car spot"];
        const SERVICE: [&str; 10] = ["train", "tram", "bus", "replace", "delay", "cancel", "disruption", "line", "platform", "station closed"];
        let words = |t: &str| t.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let (h, d) = (words(&self.header), words(&self.description));
        let says = |t: &str| PARKING.iter().any(|w| t.contains(w));
        says(&h) || (says(&d) && !SERVICE.iter().any(|w| h.contains(w)))
    }

    /// Whether the alert is in force at any time from `start` to `end` (epoch seconds).
    pub fn active_between(&self, start: i64, end: i64) -> bool {
        let (s0, e0) = (start.max(0) as u64, end.max(start).max(0) as u64);
        self.periods.is_empty() || self.periods.iter().any(|&(s, e)| (s == 0 || e0 >= s) && (e == 0 || s0 <= e))
    }

    pub fn active_at(&self, now: i64) -> bool {
        let now = now.max(0) as u64;
        // An alert can list several periods (works over two weekends): any of them counts.
        self.periods.is_empty() || self.periods.iter().any(|&(s, e)| (s == 0 || now >= s) && (e == 0 || now <= e))
    }
}

/// What the live feeds said, read at `fetched_at` (epoch seconds). Trips by GTFS trip id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveFeed {
    pub fetched_at: i64,
    /// Whether some trip id came with two start days: see [LiveFeed::run_key].
    pub two_days: bool,
    /// Set anew each time a feed is read into it, so two downloads never look the same.
    pub serial: u64,
    /// Trip-update feeds left out because the agency's own time on them (the feed header)
    /// was more than [STALE_AFTER] before `fetched_at`: a frozen feed's old delays are worse
    /// than none.
    pub stale_parts: u32,
    /// The city's offset from UTC when it was fetched, in seconds, so clock times in the feed
    /// can be read as the city's own; None leaves clock-only stops out.
    pub utc_offset: Option<i32>,
    /// The day each trip's run started on, where the feed says (TripDescriptor start_date):
    /// last night's train still running after midnight and tonight's run of the same trip
    /// share an id.
    pub start_dates: HashMap<String, Date>,
    pub delays: HashMap<String, TripDelay>,
    pub cancelled: HashSet<String>,
    pub alerts: Vec<LiveAlert>,
    pub vehicles: Vec<Vehicle>,
    /// How full each trip is, where the feed says: Sydney Trains predicts it for each
    /// carriage at each stop (trip updates), others give the whole train (vehicle positions).
    pub crowding: HashMap<String, Crowding>,
}

impl LiveFeed {
    /// Whether the feed's word on GTFS trip `id` is about router trip `t` of `tt`: the same
    /// run, by the day it started, where both the feed and the timetable say.
    pub fn about_run(&self, tt: &Timetable, t: usize, id: &str) -> bool {
        self.run_key(tt, t, id).is_some()
    }

    /// The key this run of GTFS trip `id` (router trip `t`) is kept under in the maps here:
    /// the id itself, or the id with its day when the feed spoke of two days' runs of it.
    /// None when what the feed says is about another day's run.
    pub fn run_key<'a>(&self, tt: &Timetable, t: usize, id: &'a str) -> Option<Cow<'a, str>> {
        let day = tt.service_date(t);
        if let (true, Some(s)) = (self.two_days, day) {
            let dated = dated_key(id, s);
            if self.start_dates.contains_key(&dated) {
                return Some(Cow::Owned(dated));
            }
        }
        match (self.start_dates.get(id), day) {
            (Some(d), Some(s)) if *d != s => None,
            // News with no day on it is about today's run, not tomorrow morning's.
            (None, _) if is_tomorrows(tt, t) => None,
            _ => Some(Cow::Borrowed(id)),
        }
    }

    /// Whether this run of GTFS trip `id` (router trip `t`) is cancelled.
    pub fn cancelled_run(&self, tt: &Timetable, t: usize, id: &str) -> bool {
        self.run_key(tt, t, id).is_some_and(|k| self.cancelled.contains(k.as_ref()))
    }

    /// The delays for this run of GTFS trip `id` (router trip `t`), with clock times turned
    /// into delays against the timetable and the first delay along the trip filled in.
    pub fn delays_for(&self, tt: &Timetable, t: usize, id: &str) -> Option<Cow<'_, TripDelay>> {
        let d = self.delays.get(self.run_key(tt, t, id)?.as_ref())?;
        if d.clock.is_empty() {
            return Some(Cow::Borrowed(d));
        }
        // Measured against the timetable: on live times the delay is already in `tt`'s own.
        let rides: Vec<Connection> = match tt.scheduled.get(&(t as u32)) {
            Some(r) => r.clone(),
            None => timetabled_hops(tt, t),
        };
        let mut out = d.clone();
        for (stop, &local) in &d.clock {
            if out.by_stop.contains_key(stop) {
                continue;
            }
            let Some(&st) = tt.stop_station.get(stop) else { continue };
            let due = rides.iter().find_map(|c| if c.from == st { Some(c.departure) } else if c.to == st { Some(c.arrival) } else { None });
            // Times of day wrap at midnight; a delay is never more than [MAX_DELAY].
            if let Some(due) = due {
                let late = (local - due + 43_200).rem_euclid(86_400) - 43_200;
                if late.abs() <= MAX_DELAY {
                    out.by_stop.insert(stop.clone(), late);
                }
            }
        }
        if out.next.is_none() {
            let at = |st: u32| out.by_stop.iter().find(|(s, _)| tt.stop_station.get(*s) == Some(&st)).map(|(_, &v)| v);
            out.next = rides.iter().find_map(|c| at(c.from).or_else(|| at(c.to)));
        }
        Some(Cow::Owned(out))
    }

    /// The stations this run of GTFS trip `id` (router trip `t`) now goes through without
    /// stopping.
    pub fn skipped_for(&self, tt: &Timetable, t: usize, id: &str) -> HashSet<u32> {
        self.run_key(tt, t, id)
            .and_then(|k| self.delays.get(k.as_ref()))
            .map(|d| d.skipped.iter().filter_map(|s| tt.stop_station.get(s).copied()).collect())
            .unwrap_or_default()
    }
}

fn is_tomorrows(tt: &Timetable, t: usize) -> bool {
    tt.trips.get(t).is_some_and(|x| x.gtfs_id.ends_with("@next"))
}

/// A second day's run of trip `id` in [LiveFeed]'s maps.
fn dated_key(id: &str, day: Date) -> String {
    format!("{id}\u{1}{day}")
}

fn timetabled_hops(tt: &Timetable, t: usize) -> Vec<Connection> {
    tt.trip_connections.get(t).map(|cs| cs.iter().map(|&ci| tt.connections[ci as usize]).collect()).unwrap_or_default()
}

/// How full a trip is, as GTFS Realtime's OccupancyStatus numbers (0 empty, 1 many seats,
/// 2 few seats, 3 standing room, 4 crushed, 5 full, 6 not taking passengers).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Crowding {
    /// Each carriage, front first, as the train leaves each stop (by GTFS stop id).
    pub by_stop: HashMap<String, Vec<u8>>,
    /// Each carriage now, front first, from the train's position.
    pub cars: Vec<u8>,
    /// The whole train now.
    pub train: Option<u8>,
}

/// Words for an OccupancyStatus number, None for "no data".
pub fn crowding_words(level: u8) -> Option<&'static str> {
    match level {
        0 | 1 => Some("Plenty of seats"),
        2 => Some("Few seats left"),
        3 => Some("Standing room only"),
        4 | 5 => Some("Very full"),
        6 => Some("Not taking passengers"),
        _ => None,
    }
}

/// Where a train is now, from the Vehicle Positions feed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vehicle {
    pub trip_id: String,
    pub route_id: String,
    pub lat: f64,
    pub lon: f64,
    /// Degrees clockwise from north, if given.
    pub bearing: Option<f32>,
    /// The train's own label, such as its car numbers, if given.
    pub label: String,
    /// When the position was taken (epoch seconds), 0 if not given.
    pub timestamp: u64,
    /// How full the whole train is (OccupancyStatus), if given.
    pub occupancy: Option<u8>,
    /// How full each carriage is, front first (TfNSW's consist extension), if given.
    pub cars: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum LiveLevel {
    #[default]
    None,
    OnTime,
    Late,
    Problem,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LegLive {
    pub note: String,
    pub level: LiveLevel,
    /// How full each carriage is as it leaves the stop you board at, front first; empty
    /// when the feed doesn't say per carriage.
    pub cars: Vec<u8>,
    /// How full the whole train is, when that's all the feed says.
    pub full: Option<u8>,
    /// How far the leg's departure is from the timetable, in whole minutes (+3 late, -1
    /// early, 0 on time); None when the feed says nothing about it or it's cancelled.
    pub offset: Option<i32>,
    /// When the leg now leaves the stop you board at (the leg's own time when the journey was
    /// planned on live times); None as for `due`.
    pub leaves: Option<Seconds>,
    /// When the leg is now due at the stop you get off at (seconds after midnight, the
    /// leg's own arrival when the journey was planned on live times); None when the feed
    /// says nothing about it or it's cancelled.
    pub due: Option<Seconds>,
}

/// Live news for one option: a note for each leg, a one-line summary and any alerts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OptionLive {
    pub legs: Vec<LegLive>,
    pub summary: String,
    pub level: LiveLevel,
    pub cancelled: bool,
    pub missed_change: bool,
    pub live_arrival: Option<Seconds>,
    pub alerts: Vec<LiveAlert>,
}

/// The GTFS trip ids behind a router trip ("a+b" for a train that carries on, "@prev" for
/// yesterday's, "@next" for tomorrow's).
pub fn realtime_trip_ids(gtfs_id: &str) -> std::str::Split<'_, char> {
    gtfs_id.strip_suffix("@prev").or_else(|| gtfs_id.strip_suffix("@next")).unwrap_or(gtfs_id).split('+')
}

fn minutes(seconds: i32) -> i32 {
    (seconds.abs() + 30) / 60
}

fn leg(note: &str, level: LiveLevel) -> LegLive {
    LegLive { note: note.to_string(), level, offset: None, leaves: None, due: None, cars: Vec::new(), full: None }
}

/// A delay in seconds as whole minutes against the timetable, keeping its sign.
fn offset(seconds: i32) -> i32 {
    seconds.signum() * minutes(seconds)
}

/// One trip's delays by station, and its first delay.
type StationDelays = (HashMap<u32, i32>, Option<i32>);

/// The timetable with the live feed applied: cancelled trains taken out and every hop of a
/// late train moved by its delay, so the planner routes around them. A delay holds from the
/// stop it was given for until the next one given; a train doesn't leave before its timetable
/// time, and a hop never leaves before the one before it arrives. None when the feed has no
/// delays or cancellations, so the timetable itself can be used.
pub fn with_live(tt: &Timetable, feed: &LiveFeed) -> Option<Timetable> {
    if feed.delays.is_empty() && feed.cancelled.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(tt.connections.len());
    for (t, trip) in tt.trips.iter().enumerate() {
        let ids: Vec<&str> = realtime_trip_ids(&trip.gtfs_id).collect();
        let skipped: Vec<HashSet<u32>> = ids.iter().map(|id| feed.skipped_for(tt, t, id)).collect();
        let hops = hop_delays(tt, feed, t);
        let mut last_arrival = Seconds::MIN;
        // A hop into a stop the train now runs through, waiting to be joined to the next.
        let mut through: Option<Connection> = None;
        for (k, &ci) in tt.trip_connections[t].iter().enumerate() {
            let c = tt.connections[ci as usize];
            let part = trip.parts.iter().rposition(|p| p.0 <= c.departure).unwrap_or(0).min(ids.len() - 1);
            if feed.cancelled_run(tt, t, ids[part]) {
                through = None;
                continue;
            }
            let (d_dep, d_arr) = hops[k];
            let dep = (c.departure + d_dep.unwrap_or(0).max(0)).max(last_arrival);
            let arr = (c.arrival + d_arr.unwrap_or(0)).max(dep);
            last_arrival = arr;
            let hop = Connection { departure: dep, arrival: arr, ..c };
            // Skipped stops: nobody gets on or off there, so the hops either side become one.
            let hop = match through.take() {
                Some(p) => Connection {
                    from: p.from,
                    departure: p.departure,
                    platforms: [p.platforms[0], hop.platforms[1]],
                    bans: (p.bans & crate::timetable::NO_BOARD) | (hop.bans & crate::timetable::NO_ALIGHT),
                    ..hop
                },
                None if skipped[part].contains(&c.from) => continue,
                None => hop,
            };
            if skipped[part].contains(&hop.to) {
                through = Some(hop);
            } else {
                out.push(hop);
            }
        }
    }
    let footpaths: Vec<(u32, u32, Seconds)> = tt
        .footpaths_from
        .iter()
        .enumerate()
        .flat_map(|(a, fs)| fs.iter().map(move |f| (a as u32, f.to, f.seconds)))
        .collect();
    let mut live = Timetable::new(
        tt.stations.clone(),
        tt.trips.clone(),
        tt.lines.clone(),
        out,
        &footpaths,
        Some(tt.min_change.clone()),
    );
    live.copy_extras_from(tt);
    live.scheduled = Arc::new(
        (0..tt.trips.len())
            .filter(|&t| realtime_trip_ids(&tt.trips[t].gtfs_id).any(|id| feed.run_key(tt, t, id).is_some_and(|k| feed.delays.get(k.as_ref()).is_some_and(|d| !d.clock.is_empty()))))
            .map(|t| (t as u32, timetabled_hops(tt, t)))
            .collect(),
    );
    Some(live)
}

/// How much time a late train is believed to make up between two stops. A feed's delay
/// that drops by more than this in one hop (an old figure, or a 0 put in for no prediction)
/// is taken as only this much less, so the hops after it don't pile up at one time.
pub const RECOVER_PER_HOP: Seconds = 3 * 60;

/// The live delay leaving and reaching each hop of router trip `t` (in the order of
/// `tt.trip_connections[t]`), None where the feed says nothing about its part: the feed's
/// own figure for a stop where it gives one, else the last one given before it on the trip,
/// never dropping by more than [RECOVER_PER_HOP] a hop.
pub fn hop_delays(tt: &Timetable, feed: &LiveFeed, t: usize) -> Vec<(Option<i32>, Option<i32>)> {
    let trip = &tt.trips[t];
    let ids: Vec<&str> = realtime_trip_ids(&trip.gtfs_id).collect();
    // Station to delay, and the first delay, for each part of the train.
    let at_station: Vec<Option<StationDelays>> = ids
        .iter()
        .map(|id| {
            feed.delays_for(tt, t, id).map(|d| {
                let m = d.by_stop.iter().filter_map(|(s, &v)| tt.stop_station.get(s).map(|&st| (st, v))).collect();
                (m, d.next)
            })
        })
        .collect();
    let limit = |given: i32, current: Option<i32>| match current {
        Some(p) => given.max(p - RECOVER_PER_HOP),
        None => given,
    };
    let mut current: Option<i32> = None;
    let mut part_seen = usize::MAX;
    let mut prev_to: Option<u32> = None;
    let mut out = Vec::with_capacity(tt.trip_connections[t].len());
    for &ci in &tt.trip_connections[t] {
        let c = tt.connections[ci as usize];
        let part = trip.parts.iter().rposition(|p| p.0 <= c.departure).unwrap_or(0).min(ids.len().saturating_sub(1));
        // A part the feed says nothing about takes another part's word: it's the same train.
        let info = at_station.get(part).and_then(Option::as_ref).or_else(|| at_station.iter().flatten().next());
        if part != part_seen {
            part_seen = part;
            current = info.and_then(|i| i.1);
        }
        // A stop's figure counts once: arriving there, or leaving from the first stop.
        if prev_to != Some(c.from) {
            if let Some(&d) = info.and_then(|i| i.0.get(&c.from)) {
                current = Some(limit(d, current));
            }
        }
        let dep = current;
        if let Some(&d) = info.and_then(|i| i.0.get(&c.to)) {
            current = Some(limit(d, current));
        }
        prev_to = Some(c.to);
        out.push((dep, current));
    }
    out
}

/// Applies the live feed to a journey: each train's delay where you board and get off,
/// cancelled trains, changes the delays make you miss, and alerts about its lines and stations,
/// leaving out alerts about car parks unless `car_park_alerts`. For a journey planned on
/// [with_live] times (`times_are_live`) its times already include the delays, so they aren't
/// added again, and the planner has already left out changes that no longer work.
/// How a trip's live summary starts when a train, tram, bus or ferry on it is cancelled.
pub const CANCELLED: &str = "A service on this trip is cancelled";

pub fn journey_live(j: &Journey, tt: &Timetable, feed: &LiveFeed, times_are_live: bool, car_park_alerts: bool) -> OptionLive {
    journey_live_on(j, tt, feed, times_are_live, car_park_alerts, None)
}

/// As [journey_live], with `day_start`, the epoch seconds of midnight on the day planned:
/// then the alerts are the ones in force while the trip runs, not just now, so planned
/// works (buses replacing trains tonight, a line closed on Saturday) show on the trips
/// they touch, and the summary says "Planned works" for one that hasn't started yet.
pub fn journey_live_on(j: &Journey, tt: &Timetable, feed: &LiveFeed, times_are_live: bool, car_park_alerts: bool, day_start: Option<i64>) -> OptionLive {
    let mut legs = Vec::new();
    let (mut cancelled, mut missed, mut known) = (false, false, false);
    let mut ready_at: Option<Seconds> = None;
    let mut had_ride = false;
    let mut last_arr_delay: Option<i32> = None;
    let mut lines: HashSet<u16> = HashSet::new();
    let mut stations: HashSet<u32> = HashSet::new();

    // The delay leaving (or, `arriving`, reaching) `station` at `at` on router trip `t`: the
    // feed's own for that stop, else the last one given before it on the trip, as
    // [with_live] carries them along.
    // The delay leaving (or, `arriving`, reaching) `station` at `at` on router trip `t`, as
    // [hop_delays] has it, so the journey and [with_live] agree.
    let delay_at = |t: usize, ids: &[&str], part: usize, station: u32, at: Seconds, arriving: bool| -> Option<i32> {
        let d = ids.get(part).and_then(|id| feed.delays_for(tt, t, id)).or_else(|| ids.iter().find_map(|id| feed.delays_for(tt, t, id)))?;
        let hops = hop_delays(tt, feed, t);
        let found = tt.trip_connections.get(t).map(Vec::as_slice).unwrap_or(&[]).iter().zip(&hops).find_map(|(&ci, &(dep, arr))| {
            let c = tt.connections[ci as usize];
            match arriving {
                false if c.from == station && c.departure == at => Some(dep),
                true if c.to == station && c.arrival == at => Some(arr),
                _ => None,
            }
        });
        match found {
            Some(v) => v,
            None => d.by_stop.iter().find(|(stop, _)| tt.stop_station.get(*stop) == Some(&station)).map(|(_, &v)| v).or(d.next),
        }
    };

    for (i, l) in j.legs.iter().enumerate() {
        stations.insert(l.from());
        stations.insert(l.to());
        match *l {
            Leg::Walk { start, end, .. } => {
                ready_at = Some(ready_at.unwrap_or(start).max(start) + (end - start));
                legs.push(LegLive::default());
            }
            Leg::Ride { from, to, start, end, trip, .. } => {
                lines.extend(tt.ride_segments(l).iter().map(|s| s.0));
                let t = &tt.trips[trip as usize];
                let ids: Vec<&str> = realtime_trip_ids(&t.gtfs_id).collect();
                let part = t.parts.iter().rposition(|p| p.0 <= start).unwrap_or(0);
                let arr_part = t.parts.iter().rposition(|p| p.0 < end).unwrap_or(0).max(part);
                // Only the parts of a through train you ride: a later part being cancelled
                // doesn't stop yours.
                let last = ids.len().saturating_sub(1);
                let is_cancelled = ids[part.min(last)..=arr_part.min(last)].iter().any(|id| feed.cancelled_run(tt, trip as usize, id));
                // Planned on the timetable, a stop it now runs through can't be got on or off at.
                let passes = |part: usize, station: u32| ids.get(part.min(last)).is_some_and(|id| feed.skipped_for(tt, trip as usize, id).contains(&station));
                let skips = !times_are_live && !is_cancelled && (passes(part, from) || passes(arr_part, to));
                let dep = delay_at(trip as usize, &ids, part, from, start, false);
                let arr = delay_at(trip as usize, &ids, arr_part, to, end, true).or(dep);
                let departs = start + if times_are_live { 0 } else { dep.unwrap_or(0).max(0) };
                let change = if i > 0 && j.legs[i - 1].is_ride() { tt.min_change[from as usize] } else { 0 };
                let miss = !times_are_live && !is_cancelled && had_ride && ready_at.is_some_and(|r| r + change > departs);
                let mut news = match dep {
                    _ if is_cancelled => leg("Cancelled", LiveLevel::Problem),
                    _ if skips => {
                        let at = if passes(part, from) { from } else { to };
                        leg(&format!("Not stopping at {} now", tt.station(at).name), LiveLevel::Problem)
                    }
                    _ if miss => leg("You may miss this one: the one before is running late", LiveLevel::Problem),
                    None => LegLive::default(),
                    Some(d) if d >= 60 => leg(&format!("Running about {} min late", minutes(d)), LiveLevel::Late),
                    Some(d) if d <= -60 => leg(&format!("Running about {} min early", minutes(d)), LiveLevel::Late),
                    Some(_) => leg("On time", LiveLevel::OnTime),
                };
                if !is_cancelled {
                    news.offset = dep.map(|d| if d.abs() < 60 { 0 } else { offset(d) });
                    news.leaves = dep.map(|d| start + if times_are_live { 0 } else { d });
                    news.due = arr.map(|d| end + if times_are_live { 0 } else { d });
                    if let Some(c) = ids.iter().find_map(|id| feed.crowding.get(*id)) {
                        let at = c.by_stop.iter().find(|(stop, _)| tt.stop_station.get(*stop) == Some(&from)).map(|(_, cars)| cars.clone());
                        news.cars = at.unwrap_or_else(|| c.cars.clone());
                        news.full = c.train.filter(|_| news.cars.is_empty());
                    }
                }
                legs.push(news);
                known |= is_cancelled || skips || dep.is_some();
                cancelled |= is_cancelled || skips;
                missed |= miss;
                ready_at = Some(end + if times_are_live { 0 } else { arr.unwrap_or(0) });
                last_arr_delay = arr;
                had_ride = true;
            }
        }
    }

    let alerts: Vec<LiveAlert> = {
        let mut seen = HashSet::new();
        feed.alerts
            .iter()
            .filter(|a| match day_start {
                Some(d) => a.active_between(d + j.departure() as i64, d + j.arrival() as i64),
                None => a.active_at(feed.fetched_at),
            })
            .filter(|a| car_park_alerts || !a.about_car_parks())
            .filter(|a| {
                a.route_ids.iter().any(|r| tt.route_line.get(r).is_some_and(|l| lines.contains(l)))
                    || a.stop_ids.iter().any(|s| tt.stop_station.get(s).is_some_and(|st| stations.contains(st)))
            })
            .filter(|a| seen.insert(a.header.clone()))
            .cloned()
            .collect()
    };

    let live_arrival = if known { ready_at } else { None };
    let late = if times_are_live {
        last_arr_delay.unwrap_or(0)
    } else {
        live_arrival.map(|a| a - j.arrival()).unwrap_or(0)
    };
    let level = if cancelled || missed {
        LiveLevel::Problem
    } else if late >= 60 {
        // Alerts alone don't make a trip late: they're listed as alerts, and a card saying
        // "Running late" over "Running on time" inside reads as a mistake.
        LiveLevel::Late
    } else if known {
        LiveLevel::OnTime
    } else {
        LiveLevel::None
    };
    let mut parts = Vec::new();
    if cancelled {
        parts.push(CANCELLED.to_string());
    } else if missed {
        parts.push("Delays may make you miss a change".to_string());
    } else if let Some(a) = live_arrival.filter(|_| late >= 60) {
        parts.push(format!("Arrives about {}, {} min late", clock(a), minutes(late)));
    } else if known {
        parts.push("Running on time".to_string());
    }
    // Works that haven't started when the feed was read, but will be on while the trip runs.
    let planned = alerts.iter().filter(|a| !a.active_at(feed.fetched_at)).count();
    let now = alerts.len() - planned;
    if planned > 0 {
        parts.push(if planned == 1 { "Planned works on this trip".to_string() } else { format!("{planned} planned works on this trip") });
    }
    match now {
        0 => {}
        1 => parts.push("1 service alert".to_string()),
        n => parts.push(format!("{n} service alerts")),
    }
    OptionLive { legs, summary: parts.join(". "), level, cancelled, missed_change: missed, live_arrival, alerts }
}

/// How long after a ride is due at its stop it still counts as the train you're on.
const CURRENT_GRACE: Seconds = 3 * 60;

/// Which live trains go on a journey's map: its own trips, and other trains on its lines.
/// Kept apart from the journey so newer positions can be picked without planning again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrainPick {
    own: HashSet<String>,
    /// The trips you ride, in order, each with when you get off it.
    rides: Vec<(Vec<String>, Seconds)>,
    /// Route ids of the journey's lines, and what runs on each.
    routes: HashMap<String, Mode>,
}

/// A live vehicle to draw: which trip it runs, where it is, whether you ride it, what it is
/// and which way it faces (degrees clockwise from north, if the feed says).
#[derive(Clone, Debug, PartialEq)]
pub struct LiveTrain {
    pub trip_id: String,
    pub lat: f64,
    pub lon: f64,
    pub own: bool,
    pub mode: Mode,
    pub bearing: Option<f32>,
}

impl TrainPick {
    pub fn new(j: &Journey, tt: &Timetable) -> TrainPick {
        let mut own = HashSet::new();
        let mut rides = Vec::new();
        let mut lines: HashSet<u16> = HashSet::new();
        for l in j.rides() {
            if let Leg::Ride { trip, end, .. } = *l {
                let ids: Vec<String> = realtime_trip_ids(&tt.trips[trip as usize].gtfs_id).map(str::to_string).collect();
                own.extend(ids.iter().cloned());
                rides.push((ids, end));
                lines.extend(tt.ride_segments(l).iter().map(|s| s.0));
            }
        }
        let routes = tt.route_line.iter().filter(|(_, l)| lines.contains(l)).map(|(r, &l)| (r.clone(), tt.line_mode(l))).collect();
        TrainPick { own, rides, routes }
    }

    /// Of the trains you ride that are on the map, the one you're on or boarding next at
    /// `now` (seconds into the day of the trip): the first not yet due where you get off, a
    /// few minutes' grace allowed for running late. Once all are due, the last one shown.
    pub fn current<'a>(&self, shown: &'a [LiveTrain], now: Seconds) -> Option<&'a LiveTrain> {
        let on_map = |ids: &Vec<String>| shown.iter().find(|t| t.own && ids.contains(&t.trip_id));
        self.rides
            .iter()
            .filter(|(_, end)| now <= end + CURRENT_GRACE)
            .find_map(|(ids, _)| on_map(ids))
            .or_else(|| self.rides.iter().rev().find_map(|(ids, _)| on_map(ids)))
    }

    /// The feed's vehicles to show: those you ride on and others on the same lines.
    pub fn live(&self, feed: &LiveFeed) -> Vec<LiveTrain> {
        feed.vehicles
            .iter()
            .filter_map(|v| {
                let own = self.own.contains(&v.trip_id);
                let mode = self.routes.get(&v.route_id).copied();
                if !own && mode.is_none() {
                    return None;
                }
                Some(LiveTrain {
                    trip_id: v.trip_id.clone(),
                    lat: v.lat,
                    lon: v.lon,
                    own,
                    mode: mode.unwrap_or_default(),
                    bearing: v.bearing,
                })
            })
            .collect()
    }

    /// When the newest position of a train you ride on was taken (epoch seconds), if known.
    pub fn own_seen_at(&self, feed: &LiveFeed) -> Option<u64> {
        feed.vehicles.iter().filter(|v| self.own.contains(&v.trip_id) && v.timestamp > 0).map(|v| v.timestamp).max()
    }
}

// ---- Protocol Buffers: just enough of gtfs-realtime.proto ----

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    /// A fixed32 value (floats such as a position), as its raw bits.
    Fixed32(u32),
    Other,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Reader { b, i: 0 }
    }

    fn varint(&mut self) -> Result<u64, String> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.b.get(self.i).ok_or("live feed: cut off")?;
            self.i += 1;
            v |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("live feed: bad number".into())
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.i.checked_add(n).filter(|&e| e <= self.b.len()).ok_or("live feed: cut off")?;
        let s = &self.b[self.i..end];
        self.i = end;
        Ok(s)
    }

    /// The next (field number, value), or None at the end.
    fn next(&mut self) -> Result<Option<(u64, Field<'a>)>, String> {
        if self.i >= self.b.len() {
            return Ok(None);
        }
        let key = self.varint()?;
        let field = match key & 7 {
            0 => Field::Varint(self.varint()?),
            1 => {
                self.take(8)?;
                Field::Other
            }
            2 => {
                let n = self.varint()? as usize;
                Field::Bytes(self.take(n)?)
            }
            5 => {
                let b = self.take(4)?;
                Field::Fixed32(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            _ => return Err("live feed: not a GTFS Realtime feed".into()),
        };
        Ok(Some((key >> 3, field)))
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// TranslatedString: the English (or untagged) translation, else the first.
fn translated(b: &[u8]) -> Result<String, String> {
    let mut first = None;
    let mut r = Reader::new(b);
    while let Some((f, v)) = r.next()? {
        if let (1, Field::Bytes(t)) = (f, v) {
            let (mut s, mut lang) = (String::new(), String::new());
            let mut tr = Reader::new(t);
            while let Some((f, v)) = tr.next()? {
                match (f, v) {
                    (1, Field::Bytes(x)) => s = text(x),
                    (2, Field::Bytes(x)) => lang = text(x),
                    _ => {}
                }
            }
            if lang.is_empty() || lang.starts_with("en") {
                return Ok(s);
            }
            first.get_or_insert(s);
        }
    }
    Ok(first.unwrap_or_default())
}

/// A delay from the feed (an int32 sent as a varint) in seconds, or None when it's more than
/// [MAX_DELAY] either way: no train runs that late, and adding it to a time could overflow.
fn sane_delay(x: u64) -> Option<i32> {
    let d = x as i64;
    (d.abs() <= MAX_DELAY as i64).then_some(d as i32)
}

/// The largest delay believed, either way.
pub const MAX_DELAY: Seconds = 6 * 3600;

/// A trip-update feed whose own time is this much older than when it was fetched is frozen.
pub const STALE_AFTER: i64 = 15 * 60;

fn trip_update(b: &[u8], feed: &mut LiveFeed) -> Result<(), String> {
    let (mut trip_id, mut cancelled, mut delay) = (String::new(), false, TripDelay::default());
    let mut trip_level: Option<i32> = None;
    let mut start_date: Option<Date> = None;
    let mut r = Reader::new(b);
    while let Some((f, v)) = r.next()? {
        match (f, v) {
            (1, Field::Bytes(t)) => {
                let mut tr = Reader::new(t);
                while let Some((f, v)) = tr.next()? {
                    match (f, v) {
                        (1, Field::Bytes(x)) => trip_id = text(x),
                        (3, Field::Bytes(x)) => start_date = Date::parse_compact(&text(x)),
                        (4, Field::Varint(3)) => cancelled = true, // CANCELED
                        _ => {}
                    }
                }
            }
            (2, Field::Bytes(u)) => {
                let (mut stop, mut d, mut skipped) = (String::new(), None, false);
                let mut time: Option<i64> = None;
                let mut cars: Vec<(u64, u8)> = Vec::new();
                let mut ur = Reader::new(u);
                while let Some((f, v)) = ur.next()? {
                    match (f, v) {
                        // Departure delay wins over arrival delay at the same stop.
                        (2 | 3, Field::Bytes(ev)) => {
                            let mut er = Reader::new(ev);
                            while let Some((f, v)) = er.next()? {
                                match (f, v) {
                                    (1, Field::Varint(x)) => d = sane_delay(x),
                                    (2, Field::Varint(x)) => time = Some(x as i64),
                                    _ => {}
                                }
                            }
                        }
                        (4, Field::Bytes(x)) => stop = text(x),
                        (5, Field::Varint(1)) => skipped = true,
                        // TfNSW's predicted occupancy for each carriage (an extension).
                        (1000..=1999, Field::Bytes(c)) => cars.extend(carriage(c)?),
                        _ => {}
                    }
                }
                if !cars.is_empty() && !stop.is_empty() && !trip_id.is_empty() {
                    cars.sort();
                    feed.crowding.entry(trip_id.clone()).or_default().by_stop.insert(stop.clone(), cars.into_iter().map(|c| c.1).collect());
                }
                if skipped {
                    if !stop.is_empty() {
                        delay.skipped.insert(stop);
                    }
                } else if let Some(d) = d {
                    delay.next.get_or_insert(d);
                    if !stop.is_empty() {
                        delay.by_stop.insert(stop, d);
                    }
                } else if let (Some(t), Some(off), false) = (time, feed.utc_offset, stop.is_empty()) {
                    // Only a clock time: kept as the city's time of day, read against the
                    // timetable once the trip is known (LiveFeed::delays_for).
                    delay.clock.insert(stop, (t + i64::from(off)).rem_euclid(86_400) as i32);
                }
            }
            (5, Field::Varint(x)) => trip_level = sane_delay(x),
            _ => {}
        }
    }
    if trip_id.is_empty() {
        return Ok(());
    }
    if delay.next.is_none() {
        delay.next = trip_level;
    }
    // Today's run and tomorrow's (or last night's) can both be in one feed under one id:
    // the second is kept under the id and its day, so neither is taken for the other.
    let trip_id = match (start_date, feed.start_dates.get(&trip_id)) {
        (Some(d), Some(&other)) if d != other => {
            feed.two_days = true;
            dated_key(&trip_id, d)
        }
        _ => trip_id,
    };
    if let Some(d) = start_date {
        feed.start_dates.insert(trip_id.clone(), d);
    }
    if cancelled {
        feed.cancelled.insert(trip_id.clone());
    }
    if delay.next.is_some() || !delay.clock.is_empty() || !delay.skipped.is_empty() {
        feed.delays.insert(trip_id, delay);
    }
    Ok(())
}

fn alert(b: &[u8]) -> Result<LiveAlert, String> {
    let mut a = LiveAlert::default();
    let mut r = Reader::new(b);
    while let Some((f, v)) = r.next()? {
        match (f, v) {
            (1, Field::Bytes(p)) => {
                let (mut start, mut end) = (0, 0);
                let mut pr = Reader::new(p);
                while let Some((f, v)) = pr.next()? {
                    match (f, v) {
                        (1, Field::Varint(x)) => start = x,
                        (2, Field::Varint(x)) => end = x,
                        _ => {}
                    }
                }
                a.periods.push((start, end));
            }
            (5, Field::Bytes(e)) => {
                let mut er = Reader::new(e);
                while let Some((f, v)) = er.next()? {
                    match (f, v) {
                        (2, Field::Bytes(x)) => {
                            a.route_ids.insert(text(x));
                        }
                        (5, Field::Bytes(x)) => {
                            a.stop_ids.insert(text(x));
                        }
                        _ => {}
                    }
                }
            }
            (10, Field::Bytes(t)) => a.header = translated(t)?,
            (11, Field::Bytes(t)) => a.description = translated(t)?,
            _ => {}
        }
    }
    Ok(a)
}

/// One carriage (TfNSW's CarriageDescriptor): its place from the front and how full it is.
fn carriage(b: &[u8]) -> Result<Option<(u64, u8)>, String> {
    let (mut pos, mut occ) = (None, None);
    let mut r = Reader::new(b);
    while let Some((f, v)) = r.next()? {
        match (f, v) {
            (2, Field::Varint(p)) => pos = Some(p),
            (3, Field::Varint(o)) => occ = Some(o.min(255) as u8),
            _ => {}
        }
    }
    Ok(pos.zip(occ))
}

/// VehiclePosition: the trip, where the train is, and its label. None without a position.
fn vehicle(b: &[u8]) -> Result<Option<Vehicle>, String> {
    let mut v = Vehicle::default();
    let (mut lat, mut lon) = (None, None);
    let mut cars: Vec<(u64, u8)> = Vec::new();
    let mut r = Reader::new(b);
    while let Some((f, x)) = r.next()? {
        match (f, x) {
            (1, Field::Bytes(trip)) => {
                let mut tr = Reader::new(trip);
                while let Some((tf, tx)) = tr.next()? {
                    match (tf, tx) {
                        (1, Field::Bytes(t)) => v.trip_id = text(t),
                        (5, Field::Bytes(t)) => v.route_id = text(t),
                        _ => {}
                    }
                }
            }
            (2, Field::Bytes(pos)) => {
                let mut pr = Reader::new(pos);
                while let Some((pf, px)) = pr.next()? {
                    if let Field::Fixed32(bits) = px {
                        let x = f32::from_bits(bits);
                        match pf {
                            1 => lat = Some(f64::from(x)),
                            2 => lon = Some(f64::from(x)),
                            3 => v.bearing = Some(x),
                            _ => {}
                        }
                    }
                }
            }
            (5, Field::Varint(t)) => v.timestamp = t,
            (9, Field::Varint(o)) => v.occupancy = Some(o.min(255) as u8),
            (1000..=1999, Field::Bytes(c)) => {
                if let Some(c) = carriage(c)? {
                    cars.push(c);
                }
            }
            (8, Field::Bytes(desc)) => {
                let mut dr = Reader::new(desc);
                while let Some((df, dx)) = dr.next()? {
                    match (df, dx) {
                        (2, Field::Bytes(t)) => v.label = text(t),
                        (1, Field::Bytes(t)) if v.label.is_empty() => v.label = text(t),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    cars.sort();
    v.cars = cars.into_iter().map(|c| c.1).collect();
    match (lat, lon) {
        (Some(a), Some(o)) if a != 0.0 || o != 0.0 => {
            v.lat = a;
            v.lon = o;
            Ok(Some(v))
        }
        _ => Ok(None),
    }
}

/// Reads one GTFS Realtime feed (trip updates, alerts, vehicle positions or all) into `feed`.
pub fn read_feed(bytes: &[u8], feed: &mut LiveFeed) -> Result<(), String> {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    feed.serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut r = Reader::new(bytes);
    let mut stale = false;
    let mut counted = false;
    while let Some((f, v)) = r.next()? {
        // The header (field 1) comes first; its timestamp (field 3) is the agency's own time.
        if let (1, Field::Bytes(h)) = (f, &v) {
            let mut hr = Reader::new(h);
            while let Some((f, v)) = hr.next()? {
                if let (3, Field::Varint(t)) = (f, v) {
                    stale = feed.fetched_at > 0 && t > 0 && feed.fetched_at - (t.min(i64::MAX as u64) as i64) > STALE_AFTER;
                }
            }
            continue;
        }
        let (2, Field::Bytes(entity)) = (f, v) else { continue };
        let mut er = Reader::new(entity);
        while let Some((f, v)) = er.next()? {
            match (f, v) {
                (3, Field::Bytes(_)) if stale => {
                    if !counted {
                        feed.stale_parts += 1;
                        counted = true;
                    }
                }
                (3, Field::Bytes(tu)) => trip_update(tu, feed)?,
                (4, Field::Bytes(vp)) => {
                    if let Some(v) = vehicle(vp)? {
                        if !v.trip_id.is_empty() && (v.occupancy.is_some_and(|o| o < 7) || !v.cars.is_empty()) {
                            let c = feed.crowding.entry(v.trip_id.clone()).or_default();
                            c.train = v.occupancy.filter(|&o| o < 7);
                            c.cars = v.cars.clone();
                        }
                        feed.vehicles.push(v);
                    }
                }
                (5, Field::Bytes(al)) => {
                    let a = alert(al)?;
                    if !a.header.is_empty() {
                        feed.alerts.push(a);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Reads a feed about one part of a city's network, whose timetable ids got `prefixes` (see
/// [crate::city::LiveUrl]): its trip, route and stop ids get the same, so they match. An id
/// for more than one prefix is kept once for each.
pub fn read_feed_prefixed(bytes: &[u8], feed: &mut LiveFeed, prefixes: &[&str]) -> Result<(), String> {
    if prefixes.iter().all(|p| p.is_empty()) {
        return read_feed(bytes, feed);
    }
    let mut part = LiveFeed { fetched_at: feed.fetched_at, utc_offset: feed.utc_offset, ..Default::default() };
    read_feed(bytes, &mut part)?;
    feed.serial = part.serial;
    feed.two_days |= part.two_days;
    feed.stale_parts += part.stale_parts;
    let all = |id: &str| prefixes.iter().map(|p| format!("{p}{id}")).collect::<Vec<_>>();
    for (trip, d) in part.delays {
        let by_stop: HashMap<String, i32> = d.by_stop.iter().flat_map(|(s, &v)| all(s).into_iter().map(move |s| (s, v))).collect();
        let clock: HashMap<String, i32> = d.clock.iter().flat_map(|(s, &v)| all(s).into_iter().map(move |s| (s, v))).collect();
        let skipped: HashSet<String> = d.skipped.iter().flat_map(|s| all(s)).collect();
        for t in all(&trip) {
            feed.delays.insert(t, TripDelay { by_stop: by_stop.clone(), next: d.next, clock: clock.clone(), skipped: skipped.clone() });
        }
    }
    for (trip, d) in part.start_dates {
        for t in all(&trip) {
            feed.start_dates.insert(t, d);
        }
    }
    for trip in part.cancelled {
        feed.cancelled.extend(all(&trip));
    }
    for (trip, c) in part.crowding {
        let by_stop: HashMap<String, Vec<u8>> = c.by_stop.iter().flat_map(|(s, v)| all(s).into_iter().map(move |s| (s, v.clone()))).collect();
        // Merged, as the unprefixed reader does: trip updates give each carriage at each
        // stop, positions the train now, and neither should wipe out the other.
        for t in all(&trip) {
            let e = feed.crowding.entry(t).or_default();
            e.by_stop.extend(by_stop.iter().map(|(k, v)| (k.clone(), v.clone())));
            if !c.cars.is_empty() {
                e.cars = c.cars.clone();
            }
            if c.train.is_some() {
                e.train = c.train;
            }
        }
    }
    for a in part.alerts {
        feed.alerts.push(LiveAlert {
            route_ids: a.route_ids.iter().flat_map(|r| all(r)).collect(),
            stop_ids: a.stop_ids.iter().flat_map(|s| all(s)).collect(),
            ..a
        });
    }
    for v in part.vehicles {
        // A position is one vehicle, so it takes the first prefix only.
        let p = prefixes[0];
        feed.vehicles.push(Vehicle { trip_id: format!("{p}{}", v.trip_id), route_id: format!("{p}{}", v.route_id), ..v });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::timetable::{Connection, Station, TripInfo};

    // A tiny protobuf writer, to build feeds the way the portal sends them.
    pub fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }
    pub fn int(field: u64, v: i64) -> Vec<u8> {
        let mut o = Vec::new();
        varint(field << 3, &mut o);
        varint(v as u64, &mut o);
        o
    }
    pub fn msg(field: u64, body: &[u8]) -> Vec<u8> {
        let mut o = Vec::new();
        varint((field << 3) | 2, &mut o);
        varint(body.len() as u64, &mut o);
        o.extend_from_slice(body);
        o
    }
    pub fn s(field: u64, t: &str) -> Vec<u8> {
        msg(field, t.as_bytes())
    }
    fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.concat()
    }

    fn hm(h: i32, m: i32) -> i32 {
        h * 3600 + m * 60
    }

    #[test]
    fn the_train_button_finds_the_train_you_are_on_or_boarding_next() {
        let pick = TrainPick {
            own: ["a", "b"].iter().map(|s| s.to_string()).collect(),
            rides: vec![(vec!["a".into()], hm(10, 0)), (vec!["b".into()], hm(10, 30))],
            routes: HashMap::new(),
        };
        let train = |id: &str| LiveTrain { trip_id: id.into(), lat: 0.0, lon: 0.0, own: true, mode: Mode::Train, bearing: None };
        let both = [train("b"), train("a")];
        let on = |now| pick.current(&both, now).map(|t| t.trip_id.as_str());
        assert_eq!(on(hm(9, 50)), Some("a"));
        // A few minutes late into the change, still on the first train.
        assert_eq!(on(hm(10, 2)), Some("a"));
        assert_eq!(on(hm(10, 10)), Some("b"));
        // Both due: the last one.
        assert_eq!(on(hm(11, 0)), Some("b"));
        // The first not on the map yet: the next one that is.
        assert_eq!(pick.current(&[train("b")], hm(9, 50)).map(|t| t.trip_id.as_str()), Some("b"));
    }

    // Westall -(Cranbourne)-> Town Hall, walk 4 min to Flinders Street, Upfield train on.
    fn network(bus: bool) -> (Timetable, Journey) {
        let stations = vec![
            Station::new("WTL", "Westall"),
            Station::new("THL", "Town Hall"),
            Station::new("FSS", "Flinders Street"),
            Station::new("UFD", "Upfield"),
        ];
        let lines = vec!["Cranbourne".to_string(), if bus { "Upfield replacement bus" } else { "Upfield" }.to_string()];
        let trips = vec![
            TripInfo { gtfs_id: "cbe1".into(), line: 0, headsign: "Town Hall".into(), parts: vec![] },
            TripInfo { gtfs_id: "ufd1".into(), line: 1, headsign: "Upfield".into(), parts: vec![] },
        ];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(8, 0), arrival: hm(8, 30), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 2, to: 3, departure: hm(8, 40), arrival: hm(9, 10), trip: 1, line: 1, platforms: [0, 0], bans: 0 },
        ];
        let mut tt = Timetable::new(stations, trips, lines, conns, &[(1, 2, 240)], None);
        tt.stop_station =
            [("WTL", 0), ("THL", 1), ("THL-P1", 1), ("FSS", 2), ("FSS-P5", 2), ("UFD", 3)].iter().map(|&(k, v)| (k.to_string(), v)).collect();
        tt.route_line = [("r-cbe", 0u16), ("r-ufd", 1)].iter().map(|&(k, v)| (k.to_string(), v)).collect();
        let j = Journey {
            legs: vec![
                Leg::Ride { from: 0, to: 1, start: hm(8, 0), end: hm(8, 30), trip: 0, stops: 1 },
                Leg::Walk { from: 1, to: 2, start: hm(8, 30), end: hm(8, 34) },
                Leg::Ride { from: 2, to: 3, start: hm(8, 40), end: hm(9, 10), trip: 1, stops: 1 },
            ],
        };
        (tt, j)
    }

    fn delays(list: &[(&str, i32)]) -> LiveFeed {
        LiveFeed {
            delays: list.iter().map(|&(id, d)| (id.to_string(), TripDelay { by_stop: HashMap::new(), next: Some(d), ..Default::default() })).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_live_means_nothing_to_say() {
        let (tt, j) = network(false);
        let l = journey_live(&j, &tt, &LiveFeed::default(), false, true);
        assert_eq!(l.summary, "");
        assert_eq!(l.level, LiveLevel::None);
        assert_eq!(l.live_arrival, None);
        assert_eq!(l.legs.len(), 3);
    }

    #[test]
    fn on_time_late_and_missed_changes() {
        let (tt, j) = network(false);
        let l = journey_live(&j, &tt, &delays(&[("cbe1", 20), ("ufd1", 0)]), false, true);
        assert_eq!((l.legs[0].note.as_str(), l.summary.as_str()), ("On time", "Running on time"));
        assert_eq!(l.live_arrival, Some(hm(9, 10)));
        // The walk between says nothing; the trains are +0 against the timetable.
        assert_eq!(l.legs.iter().map(|x| x.offset).collect::<Vec<_>>(), vec![Some(0), None, Some(0)]);

        let mut f = LiveFeed::default();
        f.delays.insert(
            "ufd1".into(),
            TripDelay { by_stop: [("FSS-P5".to_string(), 420), ("UFD".to_string(), 420)].into_iter().collect(), next: Some(120), ..Default::default() },
        );
        let l = journey_live(&j, &tt, &f, false, true);
        assert_eq!(l.legs[2].note, "Running about 7 min late");
        assert_eq!(l.legs[2].offset, Some(7));
        assert_eq!(l.summary, "Arrives about 09:17, 7 min late");
        assert_eq!(l.level, LiveLevel::Late);

        // 8 min late into Town Hall misses the 08:40 after the 4 min walk; 4 min late doesn't.
        let l = journey_live(&j, &tt, &delays(&[("cbe1", 480), ("ufd1", 0)]), false, true);
        assert!(l.missed_change && l.legs[2].note.starts_with("You may miss this one"), "{l:?}");
        assert_eq!(l.level, LiveLevel::Problem);
        assert!(!journey_live(&j, &tt, &delays(&[("cbe1", 240)]), false, true).missed_change);
    }

    #[test]
    fn cancelled_trains_and_alerts() {
        let (tt, j) = network(false);
        let mut f = LiveFeed { fetched_at: 1000, ..Default::default() };
        f.cancelled.insert("ufd1".into());
        let a = |h: &str, r: &[&str], s: &[&str], start: u64, end: u64| LiveAlert {
            header: h.into(),
            description: String::new(),
            route_ids: r.iter().map(|x| x.to_string()).collect(),
            stop_ids: s.iter().map(|x| x.to_string()).collect(),
            periods: vec![(start, end)],
        };
        f.alerts = vec![
            a("Buses replace Upfield trains", &["r-ufd"], &[], 0, 0),
            a("Lift out of order at Town Hall", &[], &["THL-P1"], 0, 0),
            a("Sunbury line works", &["r-sun"], &[], 0, 0),
            a("Old notice", &["r-cbe"], &[], 1, 999),
        ];
        let l = journey_live(&j, &tt, &f, false, true);
        assert!(l.cancelled);
        assert_eq!(l.legs[2].note, "Cancelled");
        assert_eq!(l.summary, "A service on this trip is cancelled. 2 service alerts");
        assert_eq!(
            l.alerts.iter().map(|a| a.header.as_str()).collect::<Vec<_>>(),
            ["Buses replace Upfield trains", "Lift out of order at Town Hall"]
        );
        assert_eq!(realtime_trip_ids("a+b@prev").collect::<Vec<_>>(), ["a", "b"]);

        // Car park alerts show unless the setting hides them.
        f.alerts.push(a("Town Hall: Car park closed for works", &[], &["THL-P1"], 0, 0));
        assert_eq!(journey_live(&j, &tt, &f, false, true).alerts.len(), 3);
        let hidden = journey_live(&j, &tt, &f, false, false);
        assert_eq!(hidden.alerts.len(), 2);
        assert_eq!(hidden.summary, "A service on this trip is cancelled. 2 service alerts");
        assert!(!f.alerts[0].about_car_parks() && f.alerts[4].about_car_parks());
        let says = |h: &str, d: &str| LiveAlert { header: h.into(), description: d.into(), ..Default::default() }.about_car_parks();
        assert!(says("Reduced car spaces at Westall", ""));
        assert!(says("Westall Station:  Car  Spaces unavailable", ""));
        assert!(says("Works at Cheltenham Station", "About 40 car spaces will be closed."));
        assert!(!says("Buses replace trains on the Upfield line", "Car spaces at Coburg stay open."));
        assert!(!says("Lift out of order at Town Hall", ""));
    }

    #[test]
    fn planned_works_show_on_the_trips_they_touch() {
        let (tt, j) = network(false);
        let day = 2_000_000i64; // midnight of the planned day
        let (dep, arr) = (day + j.departure() as i64, day + j.arrival() as i64);
        let a = |h: &str, r: &str, start: i64, end: i64| LiveAlert {
            header: h.into(),
            route_ids: [r.to_string()].into(),
            periods: vec![(start as u64, end as u64)],
            ..Default::default()
        };
        let f = LiveFeed {
            fetched_at: day - 86_400,
            alerts: vec![
                // Starts during the trip, the day after the feed was read.
                a("Buses replace Upfield trains from 9:30", "r-ufd", arr - 60, arr + 7200),
                // Over before the trip leaves.
                a("Cranbourne line works this morning", "r-cbe", day, dep - 600),
                // Going on now, and still while the trip runs.
                a("Cranbourne line: reduced service", "r-cbe", day - 90_000, 0),
            ],
            ..Default::default()
        };
        // By the time read, only the alert in force now shows.
        assert_eq!(journey_live(&j, &tt, &f, false, true).alerts.len(), 1);
        // On the planned day: the works that will be on while the trip runs, named as such.
        let l = journey_live_on(&j, &tt, &f, false, true, Some(day));
        assert_eq!(
            l.alerts.iter().map(|a| a.header.as_str()).collect::<Vec<_>>(),
            ["Buses replace Upfield trains from 9:30", "Cranbourne line: reduced service"]
        );
        assert_eq!(l.summary, "Planned works on this trip. 1 service alert");
        // Nothing known about the trains themselves: not "late", whatever the alerts.
        assert_eq!(l.level, LiveLevel::None);
    }

    #[test]
    fn replacement_buses_are_named() {
        let (tt, j) = network(true);
        assert_eq!(crate::timetable::replacement_buses(&tt, &j), ["Upfield replacement bus"]);
        assert!(crate::timetable::is_bus(&tt, &j.legs[2]) && !crate::timetable::is_bus(&tt, &j.legs[0]));
        let (tt, j) = network(false);
        assert!(crate::timetable::replacement_buses(&tt, &j).is_empty());
    }

    #[test]
    fn reads_trip_updates_and_alerts() {
        // trip ufd1: 3 min late at FSS-P5 (departure), arrival -30 s earlier stop, then cancelled cbe1.
        let stu = |stop: &str, arr: Option<i64>, dep: Option<i64>| {
            let mut b = s(4, stop);
            if let Some(a) = arr {
                b.extend(msg(2, &int(1, a)));
            }
            if let Some(d) = dep {
                b.extend(msg(3, &int(1, d)));
            }
            msg(2, &b)
        };
        let tu1 = msg(3, &cat(&[msg(1, &s(1, "ufd1")), stu("FSS-P5", Some(120), Some(180)), stu("UFD", Some(-30), None)]));
        let tu2 = msg(3, &cat(&[msg(1, &cat(&[s(1, "cbe1"), int(4, 3)]))]));
        let tu3 = msg(3, &cat(&[msg(1, &s(1, "x9")), int(5, 60)]));
        let translation = |t: &str, lang: &str| msg(1, &cat(&[s(1, t), s(2, lang)]));
        let al = msg(
            5,
            &cat(&[
                msg(1, &cat(&[int(1, 100), int(2, 200)])),
                msg(1, &cat(&[int(1, 500), int(2, 600)])),
                msg(5, &s(2, "r-ufd")),
                msg(5, &s(5, "FSS")),
                msg(10, &cat(&[translation("Bonjour", "fr"), translation("Buses replace trains", "en")])),
                msg(11, &translation("Between Upfield and Coburg", "")),
            ]),
        );
        let body = cat(&[msg(1, &s(1, "2.0")), msg(2, &cat(&[s(1, "e1"), tu1])), msg(2, &tu2), msg(2, &tu3), msg(2, &al)]);
        let mut f = LiveFeed::default();
        read_feed(&body, &mut f).unwrap();
        let d = &f.delays["ufd1"];
        assert_eq!(d.next, Some(180));
        assert_eq!(d.by_stop["FSS-P5"], 180);
        assert_eq!(d.by_stop["UFD"], -30);
        assert_eq!(f.delays["x9"].next, Some(60));
        assert!(f.cancelled.contains("cbe1") && !f.delays.contains_key("cbe1"));
        assert_eq!(f.alerts.len(), 1);
        let a = &f.alerts[0];
        assert_eq!((a.header.as_str(), a.description.as_str()), ("Buses replace trains", "Between Upfield and Coburg"));
        assert!(a.route_ids.contains("r-ufd") && a.stop_ids.contains("FSS"));
        assert_eq!(a.periods, vec![(100, 200), (500, 600)]);
        // Each period counts, not just the last one read.
        assert!(a.active_at(150) && a.active_at(550) && !a.active_at(300) && !a.active_at(700));
        assert!(read_feed(&[0x0A, 0x05, 1], &mut f).is_err(), "cut off feed");
    }

    #[test]
    fn live_times_move_late_trains_and_drop_cancelled_ones() {
        let (base, _) = network(false);
        // A second Upfield train at 08:50, so a late Cranbourne train still has a way on.
        let mut trips = base.trips.clone();
        trips.push(TripInfo { gtfs_id: "ufd2".into(), line: 1, headsign: "Upfield".into(), parts: vec![] });
        let mut conns = base.connections.clone();
        conns[0].platforms = [1, 2];
        conns.push(Connection { from: 2, to: 3, departure: hm(8, 50), arrival: hm(9, 20), trip: 2, line: 1, platforms: [0, 0], bans: 0 });
        let mut tt = Timetable::new(base.stations.clone(), trips, base.lines.clone(), conns, &[(1, 2, 240)], None);
        tt.stop_station = base.stop_station.clone();
        tt.platform_names = vec![String::new(), "1".into(), "3".into()];
        let fastest = |t: &Timetable| crate::planner::Planner::new(t).fastest(0, 3, hm(7, 55)).unwrap();
        assert_eq!(fastest(&tt).arrival(), hm(9, 10));

        // Cranbourne train 8 min late: the 08:40 can't be made, so the planner takes the 08:50.
        let late = delays(&[("cbe1", 480)]);
        let live = with_live(&tt, &late).unwrap();
        let j = fastest(&live);
        assert_eq!(j.arrival(), hm(9, 20));
        assert_eq!((j.legs[0].start(), j.legs[0].end()), (hm(8, 8), hm(8, 38)));
        assert_eq!(live.platforms(&j.legs[0]), (Some("1"), Some("3")));
        let l = journey_live(&j, &live, &late, true, true);
        assert!(!l.missed_change);
        assert_eq!(l.live_arrival, Some(hm(9, 20)));
        assert_eq!(l.legs[0].note, "Running about 8 min late");

        // The 08:40 cancelled instead: gone from the live timetable.
        let mut gone = LiveFeed::default();
        gone.cancelled.insert("ufd1".into());
        let g = with_live(&tt, &gone).unwrap();
        assert_eq!(g.connections.len(), 2);
        assert_eq!(fastest(&g).arrival(), hm(9, 20));

        // A delay given at one stop holds from there; a train running early doesn't leave early.
        let mut f = LiveFeed::default();
        f.delays.insert("ufd1".into(), TripDelay { by_stop: [("UFD".to_string(), 300)].into_iter().collect(), next: Some(-120), ..Default::default() });
        let e = with_live(&tt, &f).unwrap();
        let c = e.connections.iter().find(|c| c.trip == 1).unwrap();
        assert_eq!((c.departure, c.arrival), (hm(8, 40), hm(9, 15)));

        assert!(with_live(&tt, &LiveFeed::default()).is_none());
    }

    #[test]
    fn a_part_feed_gets_its_part_prefix() {
        let tu = msg(3, &cat(&[msg(1, &s(1, "T9")), msg(2, &cat(&[msg(2, &int(1, 120)), s(4, "S1")]))]));
        let al = msg(5, &cat(&[msg(5, &cat(&[s(2, "L1"), s(5, "S1")])), msg(10, &msg(1, &s(1, "Works")))]));
        let bytes = cat(&[msg(2, &cat(&[s(1, "e1"), tu])), msg(2, &cat(&[s(1, "e2"), al]))]);
        let mut f = LiveFeed::default();
        read_feed_prefixed(&bytes, &mut f, &["tram-iw:", "tram-cse:"]).unwrap();
        assert_eq!(f.delays["tram-iw:T9"].by_stop["tram-iw:S1"], 120);
        assert!(f.delays.contains_key("tram-cse:T9"));
        let a = &f.alerts[0];
        assert!(a.route_ids.contains("tram-iw:L1") && a.route_ids.contains("tram-cse:L1") && a.stop_ids.contains("tram-cse:S1"));
        let mut plain = LiveFeed::default();
        read_feed_prefixed(&bytes, &mut plain, &[""]).unwrap();
        assert!(plain.delays.contains_key("T9"));
    }

    #[test]
    fn reads_how_full_each_carriage_and_each_train_is() {
        let f32f = |field: u64, v: f32| {
            let mut o = Vec::new();
            varint((field << 3) | 5, &mut o);
            o.extend_from_slice(&v.to_bits().to_le_bytes());
            o
        };
        let car = |pos: i64, occ: i64| cat(&[int(2, pos), int(3, occ)]);
        // Sydney Trains: a trip update predicting each carriage at Flinders Street (sent out
        // of order), and a stop with no carriages.
        let stu = msg(2, &cat(&[s(4, "FSS-P5"), msg(1007, &car(2, 3)), msg(1007, &car(1, 1)), msg(1007, &car(3, 5))]));
        let tu = msg(3, &cat(&[msg(1, &s(1, "ufd1")), stu, msg(2, &s(4, "UFD"))]));
        // Melbourne: a train's position saying how full it is.
        let vp = msg(4, &cat(&[msg(1, &s(1, "cbe1")), msg(2, &cat(&[f32f(1, -37.9), f32f(2, 145.1)])), int(9, 2)]));
        let body = cat(&[msg(2, &cat(&[s(1, "e1"), tu])), msg(2, &cat(&[s(1, "e2"), vp]))]);
        let mut f = LiveFeed::default();
        read_feed(&body, &mut f).unwrap();
        assert_eq!(f.crowding["ufd1"].by_stop["FSS-P5"], vec![1, 3, 5]);
        assert_eq!(f.crowding["cbe1"].train, Some(2));
        // On the trip: the Upfield train's carriages as it leaves Flinders Street, the
        // Cranbourne train as a whole.
        let (tt, j) = network(false);
        let l = journey_live(&j, &tt, &f, false, true);
        assert_eq!((l.legs[0].cars.clone(), l.legs[0].full), (vec![], Some(2)));
        assert_eq!((l.legs[2].cars.clone(), l.legs[2].full), (vec![1, 3, 5], None));
        assert_eq!(crowding_words(2), Some("Few seats left"));
        assert_eq!(crowding_words(7), None);
        // A prefixed part keeps them, under its prefix.
        let mut g = LiveFeed::default();
        read_feed_prefixed(&body, &mut g, &["sy:"]).unwrap();
        assert_eq!(g.crowding["sy:ufd1"].by_stop["sy:FSS-P5"], vec![1, 3, 5]);
    }

    #[test]
    fn reads_train_positions() {
        let f32f = |field: u64, v: f32| {
            let mut o = Vec::new();
            varint((field << 3) | 5, &mut o);
            o.extend_from_slice(&v.to_bits().to_le_bytes());
            o
        };
        let v1 = msg(
            4,
            &cat(&[
                msg(1, &cat(&[s(1, "ufd1"), s(5, "r-ufd")])),
                msg(2, &cat(&[f32f(1, -37.75), f32f(2, 144.95), f32f(3, 180.0)])),
                int(5, 1_700_000_000),
                msg(8, &cat(&[s(1, "veh9"), s(2, "123M-456M")])),
            ]),
        );
        let no_position = msg(4, &msg(1, &s(1, "x")));
        let body = cat(&[msg(2, &cat(&[s(1, "e1"), v1])), msg(2, &no_position)]);
        let mut f = LiveFeed::default();
        read_feed(&body, &mut f).unwrap();
        assert_eq!(f.vehicles.len(), 1);
        let v = &f.vehicles[0];
        assert_eq!((v.trip_id.as_str(), v.route_id.as_str(), v.label.as_str()), ("ufd1", "r-ufd", "123M-456M"));
        assert!((v.lat + 37.75).abs() < 1e-5 && (v.lon - 144.95).abs() < 1e-4);
        assert_eq!((v.bearing, v.timestamp), (Some(180.0), 1_700_000_000));

        // On the map of a Westall to Upfield trip: the Upfield train is yours, other
        // Upfield-line trains are shown too, trains on other lines aren't.
        let (tt, j) = network(false);
        let mut feed = LiveFeed::default();
        let at = |trip: &str, route: &str| Vehicle { trip_id: trip.into(), route_id: route.into(), lat: -37.8, lon: 145.0, ..Default::default() };
        feed.vehicles = vec![at("ufd1", "r-ufd"), at("ufd7", "r-ufd"), at("sun3", "r-sun"), at("cbe1", "")];
        let live = TrainPick::new(&j, &tt).live(&feed);
        let shown: Vec<(&str, bool)> = live.iter().map(|t| (t.trip_id.as_str(), t.own)).collect();
        assert_eq!(shown, vec![("ufd1", true), ("ufd7", false), ("cbe1", true)]);
    }
    fn header(ts: i64) -> Vec<u8> {
        msg(1, &cat(&[s(1, "2.0"), int(3, ts)]))
    }
    fn delayed_trip(id: &str, delay: i64) -> Vec<u8> {
        // entity { trip_update { trip { trip_id } stop_time_update { departure { delay } stop_id } } }
        let stu = cat(&[msg(3, &int(1, delay)), s(4, "WTL")]);
        msg(2, &msg(3, &cat(&[msg(1, &s(1, id)), msg(2, &stu)])))
    }

    #[test]
    fn a_frozen_feed_says_nothing_about_delays() {
        let body = cat(&[header(10_000), delayed_trip("cbe1", 300)]);
        // Fresh: read.
        let mut f = LiveFeed { fetched_at: 10_000 + 60, ..Default::default() };
        read_feed(&body, &mut f).unwrap();
        assert_eq!(f.delays.get("cbe1").and_then(|d| d.next), Some(300));
        assert_eq!(f.stale_parts, 0);
        // The agency's own time an hour behind when it came: its delays are left out.
        let mut f = LiveFeed { fetched_at: 10_000 + 3600, ..Default::default() };
        read_feed(&body, &mut f).unwrap();
        assert!(f.delays.is_empty());
        assert_eq!(f.stale_parts, 1);
        // Same through a prefixed read, which counts it on the whole feed.
        let mut f = LiveFeed { fetched_at: 10_000 + 3600, ..Default::default() };
        read_feed_prefixed(&body, &mut f, &["tram:"]).unwrap();
        assert!(f.delays.is_empty());
        assert_eq!(f.stale_parts, 1);
        // Each read is told apart, so a session never mistakes one download for another.
        let (mut a, mut b) = (LiveFeed::default(), LiveFeed::default());
        read_feed(&body, &mut a).unwrap();
        read_feed(&body, &mut b).unwrap();
        assert_ne!(a.serial, b.serial);
    }

    #[test]
    fn silly_delays_are_left_out() {
        for d in [i64::from(i32::MAX), i64::from(i32::MIN), 7 * 3600, -7 * 3600] {
            let mut f = LiveFeed::default();
            read_feed(&delayed_trip("cbe1", d), &mut f).unwrap();
            assert!(f.delays.is_empty(), "{d}");
        }
        let mut f = LiveFeed::default();
        read_feed(&delayed_trip("cbe1", -120), &mut f).unwrap();
        assert_eq!(f.delays.get("cbe1").and_then(|d| d.next), Some(-120));
    }

    #[test]
    fn a_later_part_of_a_through_train_being_cancelled_leaves_yours_alone() {
        // One train, Westall to Town Hall as "a", then on to Upfield as "b".
        let stations = vec![Station::new("WTL", "Westall"), Station::new("THL", "Town Hall"), Station::new("UFD", "Upfield")];
        let trips = vec![TripInfo { gtfs_id: "a+b".into(), line: 0, headsign: "Upfield".into(), parts: vec![(hm(8, 0), "Town Hall".into()), (hm(8, 30), "Upfield".into())] }];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(8, 0), arrival: hm(8, 30), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 1, to: 2, departure: hm(8, 30), arrival: hm(9, 0), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
        ];
        let tt = Timetable::new(stations, trips, vec!["Cranbourne".into()], conns, &[], None);
        let j = Journey { legs: vec![Leg::Ride { from: 0, to: 1, start: hm(8, 0), end: hm(8, 30), trip: 0, stops: 1 }] };
        let mut f = LiveFeed::default();
        f.cancelled.insert("b".into());
        let l = journey_live(&j, &tt, &f, false, true);
        assert!(!l.cancelled, "{l:?}");
        f.cancelled.insert("a".into());
        assert!(journey_live(&j, &tt, &f, false, true).cancelled);
    }

    #[test]
    fn a_delay_holds_from_the_last_stop_given_before_yours() {
        let (tt, j) = network(false);
        // The feed gives the Upfield train +2 to start with and +5 at Upfield. You board at
        // Flinders Street, which it doesn't name: the +2 holds there.
        let mut f = LiveFeed::default();
        f.delays.insert("ufd1".into(), TripDelay { by_stop: [("UFD".to_string(), 300)].into_iter().collect(), next: Some(120), ..Default::default() });
        let l = journey_live(&j, &tt, &f, false, true);
        assert_eq!(l.legs[2].offset, Some(2));
        // And the get-off time follows the delay given at your stop.
        assert_eq!(l.legs[2].due, Some(hm(9, 15)));
        // Planned on live times, the leg's own end is already the live one.
        assert_eq!(journey_live(&j, &tt, &f, true, true).legs[2].due, Some(hm(9, 10)));
    }

    #[test]
    fn crowding_from_two_prefixed_feeds_is_merged() {
        // Sydney's trip updates (each carriage at each stop), then its positions (the train
        // now): the second mustn't wipe out the first.
        let mut f = LiveFeed::default();
        let car = |pos: i64, occ: i64| msg(1007, &cat(&[int(2, pos), int(3, occ)]));
        let stu = cat(&[s(4, "S1"), car(1, 1), car(2, 3)]);
        let trip_updates = msg(2, &msg(3, &cat(&[msg(1, &s(1, "t1")), msg(2, &stu)])));
        let f32_field = |field: u64, x: f32| {
            let mut o = Vec::new();
            varint((field << 3) | 5, &mut o);
            o.extend_from_slice(&x.to_le_bytes());
            o
        };
        let position = msg(2, &cat(&[f32_field(1, -33.87), f32_field(2, 151.2)]));
        let vehicle = msg(2, &msg(4, &cat(&[msg(1, &s(1, "t1")), position, int(9, 2)])));
        read_feed_prefixed(&trip_updates, &mut f, &["syd:"]).unwrap();
        read_feed_prefixed(&vehicle, &mut f, &["syd:"]).unwrap();
        let c = f.crowding.get("syd:t1").expect("crowding kept");
        assert_eq!(c.by_stop.get("syd:S1"), Some(&vec![1, 3]), "{c:?}");
        assert_eq!(c.train, Some(2));
    }
    #[test]
    fn last_nights_train_and_tonights_run_of_the_same_trip_are_told_apart() {
        let day = crate::Date::from_ymd(2026, 12, 20);
        let stations = vec![Station::new("A", "Alpha"), Station::new("B", "Beta")];
        let trips = vec![
            TripInfo { gtfs_id: "x".into(), line: 0, headsign: "Beta".into(), parts: vec![] },
            TripInfo { gtfs_id: "x@prev".into(), line: 0, headsign: "Beta".into(), parts: vec![] },
        ];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(23, 50), arrival: hm(24, 20), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 0, to: 1, departure: hm(-1, 50), arrival: hm(0, 20), trip: 1, line: 0, platforms: [0, 0], bans: 0 },
        ];
        let mut tt = Timetable::new(stations, trips, vec!["Upfield".into()], conns, &[], None);
        tt.stop_station = [("A", 0), ("B", 1)].iter().map(|&(k, v)| (k.to_string(), v)).collect();
        tt.date = Some(day);
        // The feed: x, which started yesterday, is 5 min late and tonight's isn't running yet.
        let mut f = delays(&[("x", 300)]);
        f.start_dates.insert("x".into(), day.add_days(-1));
        assert!(f.about_run(&tt, 1, "x") && !f.about_run(&tt, 0, "x"));
        let live = with_live(&tt, &f).unwrap();
        let dep = |t: u32| live.connections.iter().find(|c| c.trip == t).map(|c| c.departure);
        assert_eq!((dep(0), dep(1)), (Some(hm(23, 50)), Some(hm(-1, 55))));
        // Cancelled last night: tonight's still runs.
        let mut f = LiveFeed::default();
        f.cancelled.insert("x".into());
        f.start_dates.insert("x".into(), day.add_days(-1));
        let live = with_live(&tt, &f).unwrap();
        assert_eq!(live.connections.iter().map(|c| c.trip).collect::<Vec<_>>(), vec![0]);
        // A feed that doesn't say which day still counts for both, as before.
        assert!(LiveFeed::default().about_run(&tt, 0, "x"));
    }

    #[test]
    fn a_feed_with_only_clock_times_still_gives_delays() {
        let (tt, j) = network(false);
        // The Upfield train is due at Upfield 09:10 and the feed says 09:15, as a clock time
        // (seconds since 1970) in a city 11 hours ahead of UTC.
        let off = 11 * 3600;
        let t = 20_000 * 86_400 + hm(9, 15) as i64 - off as i64;
        let stu = cat(&[msg(2, &int(2, t)), s(4, "UFD")]);
        let body = msg(2, &msg(3, &cat(&[msg(1, &s(1, "ufd1")), msg(2, &stu)])));
        let mut f = LiveFeed { utc_offset: Some(off), ..Default::default() };
        read_feed(&body, &mut f).unwrap();
        let l = journey_live(&j, &tt, &f, false, true);
        assert_eq!(l.legs[2].due, Some(hm(9, 15)), "{l:?}");
        assert_eq!(l.legs[2].note, "Running about 5 min late");
        // Planned again on live times, the train still says it's late, not on time.
        let live = with_live(&tt, &f).unwrap();
        let t = tt.trips.iter().position(|t| t.gtfs_id == "ufd1").unwrap();
        assert_eq!(f.delays_for(&live, t, "ufd1").and_then(|d| d.next), Some(5 * 60));
        // Without knowing the city's clock, it's left out rather than guessed.
        let mut f = LiveFeed::default();
        read_feed(&body, &mut f).unwrap();
        assert_eq!(journey_live(&j, &tt, &f, false, true).legs[2].due, None);
    }

    #[test]
    fn two_days_of_one_trip_in_a_feed_stay_apart() {
        let (mut tt, _) = network(false);
        tt.date = Some(Date::from_ymd(2026, 12, 23));
        let t = tt.trips.iter().position(|t| t.gtfs_id == "ufd1").unwrap();
        let run = |day: &str, cancelled: bool, late: i64| {
            let trip = cat(&[s(1, "ufd1"), s(3, day), if cancelled { int(4, 3) } else { Vec::new() }]);
            let stu = cat(&[msg(2, &int(1, late)), s(4, "UFD")]);
            msg(2, &msg(3, &cat(&[msg(1, &trip), if cancelled { Vec::new() } else { msg(2, &stu) }])))
        };
        for body in [cat(&[run("20261223", false, 300), run("20261224", true, 0)]), cat(&[run("20261224", true, 0), run("20261223", false, 300)])] {
            let mut f = LiveFeed::default();
            read_feed(&body, &mut f).unwrap();
            assert!(!f.cancelled_run(&tt, t, "ufd1"), "tomorrow's cancellation isn't today's");
            assert_eq!(f.delays_for(&tt, t, "ufd1").and_then(|d| d.next), Some(300));
            let mut tomorrow = network(false).0;
            tomorrow.date = Some(Date::from_ymd(2026, 12, 24));
            assert!(f.cancelled_run(&tomorrow, t, "ufd1"));
        }
    }

    #[test]
    fn a_stop_the_train_now_runs_through_is_no_place_to_get_on() {
        let stations = vec![Station::new("WTL", "Westall"), Station::new("THL", "Town Hall"), Station::new("FSS", "Flinders Street")];
        let trips = vec![TripInfo { gtfs_id: "a".into(), line: 0, headsign: "Flinders Street".into(), parts: vec![] }];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(8, 0), arrival: hm(8, 10), trip: 0, line: 0, platforms: [1, 2], bans: 0 },
            Connection { from: 1, to: 2, departure: hm(8, 10), arrival: hm(8, 20), trip: 0, line: 0, platforms: [3, 4], bans: 0 },
        ];
        let mut tt = Timetable::new(stations, trips, vec!["Cranbourne".into()], conns, &[], None);
        tt.stop_station = [("WTL", 0), ("THL", 1), ("FSS", 2)].iter().map(|&(k, v)| (k.to_string(), v)).collect();
        // The feed: it runs express through Town Hall.
        let stu = cat(&[s(4, "THL"), int(5, 1)]);
        let body = msg(2, &msg(3, &cat(&[msg(1, &s(1, "a")), msg(2, &stu)])));
        let mut f = LiveFeed::default();
        read_feed(&body, &mut f).unwrap();
        // Planning on live times: one hop from Westall to Flinders Street, none at Town Hall.
        let live = with_live(&tt, &f).unwrap();
        assert_eq!(live.connections.len(), 1);
        let c = live.connections[0];
        assert_eq!((c.from, c.to, c.departure, c.arrival, c.platforms), (0, 2, hm(8, 0), hm(8, 20), [1, 4]));
        // A trip planned on the timetable from Town Hall is told.
        let j = Journey { legs: vec![Leg::Ride { from: 1, to: 2, start: hm(8, 10), end: hm(8, 20), trip: 0, stops: 1 }] };
        let l = journey_live(&j, &tt, &f, false, true);
        assert_eq!((l.legs[0].note.as_str(), l.level), ("Not stopping at Town Hall now", LiveLevel::Problem));
        // From Westall to Flinders Street it's fine.
        let j = Journey { legs: vec![Leg::Ride { from: 0, to: 2, start: hm(8, 0), end: hm(8, 20), trip: 0, stops: 2 }] };
        assert_ne!(journey_live(&j, &tt, &f, false, true).level, LiveLevel::Problem);
    }
    #[test]
    fn a_big_delay_at_one_stop_and_none_after_does_not_pile_the_train_up() {
        // A train 40 min late at its first stop, and "0" at the stops after (Brisbane's feed
        // can say this): the hops after mustn't all happen at once.
        let stations = vec![Station::new("A", "A"), Station::new("B", "B"), Station::new("C", "C"), Station::new("D", "D")];
        let trips = vec![TripInfo { gtfs_id: "q".into(), line: 0, headsign: "D".into(), parts: vec![] }];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(16, 0), arrival: hm(16, 5), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 1, to: 2, departure: hm(16, 5), arrival: hm(16, 10), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 2, to: 3, departure: hm(16, 10), arrival: hm(16, 15), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
        ];
        let mut tt = Timetable::new(stations, trips, vec!["Ipswich".into()], conns, &[], None);
        tt.stop_station = [("A", 0), ("B", 1), ("C", 2), ("D", 3)].iter().map(|&(k, v)| (k.to_string(), v)).collect();
        let mut f = LiveFeed::default();
        f.delays.insert(
            "q".into(),
            TripDelay { by_stop: [("A".to_string(), 2400), ("B".to_string(), 0), ("C".to_string(), 0), ("D".to_string(), 0)].into_iter().collect(), next: Some(2400), ..Default::default() },
        );
        let live = with_live(&tt, &f).unwrap();
        for c in &live.connections {
            assert!(c.arrival - c.departure >= 60, "{c:?}");
        }
        // The ride from B to C takes time, and the journey says so consistently.
        let j = Journey { legs: vec![Leg::Ride { from: 1, to: 2, start: hm(16, 5), end: hm(16, 10), trip: 0, stops: 1 }] };
        let l = journey_live(&j, &tt, &f, false, true);
        let (dep, due) = (l.legs[0].offset.unwrap() * 60, l.legs[0].due.unwrap());
        assert!(due - (hm(16, 5) + dep) >= 60, "{l:?}");
        assert_eq!(hop_delays(&tt, &f, 0), vec![(Some(2400), Some(2220)), (Some(2220), Some(2040)), (Some(2040), Some(1860))]);
    }
}
