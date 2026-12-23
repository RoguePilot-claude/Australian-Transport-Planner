//! Pinned interchanges, suggestions of where to change, and the side-by-side comparison.

use crate::router::{Ends, LatestTimes, Pruning, Router};
use crate::timetable::{EARLIER, Journey, Leg, Timetable};
use crate::Seconds;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Where to change trains. Same station: `alight == board`. A walking link such as Town Hall
/// to Flinders Street: they differ. `board_line`, if set, is the line the next train must
/// be on ("change at Caulfield onto a Frankston train").
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Interchange {
    pub alight: u32,
    pub board: u32,
    pub board_line: Option<u16>,
}

impl Interchange {
    pub fn at(station: u32) -> Self {
        Interchange { alight: station, board: station, board_line: None }
    }
    pub fn walk(alight: u32, board: u32) -> Self {
        Interchange { alight, board, board_line: None }
    }
    pub fn onto(station: u32, line: u16) -> Self {
        Interchange { alight: station, board: station, board_line: Some(line) }
    }
    pub fn is_walk(&self) -> bool {
        self.alight != self.board
    }

    pub fn label(&self, tt: &Timetable) -> String {
        let mut s = format!("Change at {}", tt.station(self.alight).name);
        if self.is_walk() {
            s += &format!(", walk to {}", crate::timetable::walk_target(tt, self.alight, self.board));
        }
        if let Some(l) = self.board_line {
            s += &format!(", {}", crate::timetable::vehicle_name(tt.line_name(l)));
        }
        s
    }
}

/// What the comparison would call journey `j`: "Direct, no change", or each change it makes.
pub fn journey_label(j: &Journey, tt: &Timetable) -> String {
    if j.changes() == 0 {
        return DIRECT.into();
    }
    let ics: Vec<Interchange> = j.interchanges().into_iter().map(|(a, b)| Interchange::walk(a, b)).collect();
    label_all(&ics, tt)
}

pub fn label_all(ics: &[Interchange], tt: &Timetable) -> String {
    ics.iter()
        .enumerate()
        .map(|(i, ic)| {
            let l = ic.label(tt);
            if i == 0 {
                l
            } else {
                let mut c = l.chars();
                c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(", then ")
}

/// One row of the comparison. `journey == None` means no service fits (only for a route
/// forced with `via`; the comparison leaves those out).
#[derive(Clone, Debug)]
pub struct RouteOption {
    pub label: String,
    pub interchanges: Vec<Interchange>,
    pub journey: Option<Journey>,
    /// The quickest option: the top row of a comparison.
    pub fastest: bool,
}

/// How much later than the fastest trip a change option may arrive and still be shown.
pub const REASONABLE_EXTRA_MINUTES: i32 = 30;

/// Most places to change that one plan tries. Trams and buses can offer hundreds; the ones
/// at train stations come first.
pub const MAX_SUGGESTIONS: usize = 40;

/// The label of a trip with no change of train.
pub const DIRECT: &str = "Direct, no change";

/// A search: (from, to, ready at, first line, walks allowed at its ends).
type SearchKey = (u32, u32, Seconds, Option<u16>, Ends);

pub struct Planner<'a> {
    tt: &'a Timetable,
    router: Router<'a>,
    /// Searches already made. One plan asks the same question many times: every change at
    /// a station starts with the same ride there.
    known: RefCell<HashMap<SearchKey, Known>>,
    /// Pruning for each (destination, deadline) searched with bounds.
    pruning: RefCell<HashMap<(u32, Seconds), PruningFor>>,
}

type PruningFor = Option<Rc<Pruning>>;

#[derive(Clone)]
enum Known {
    /// The router's answer.
    Trip(Option<Journey>),
    /// No trip arrives by this time (the search stopped there).
    NoneBy(Seconds),
}

impl<'a> Planner<'a> {
    pub fn new(tt: &'a Timetable) -> Self {
        Planner { tt, router: Router::new(tt), known: RefCell::new(HashMap::new()), pruning: RefCell::new(HashMap::new()) }
    }

    pub fn fastest(&self, origin: u32, destination: u32, depart_after: Seconds) -> Option<Journey> {
        self.route(origin, destination, depart_after, None, Seconds::MAX, None, Ends::ANY)
    }

    /// Pruning for searches to `destination` by `deadline` starting from `from` on, made once
    /// a plan. It costs a few milliseconds, so it's for plans that search many times.
    fn pruning(&self, destination: u32, from: Seconds, deadline: Seconds) -> Option<Rc<Pruning>> {
        if deadline == Seconds::MAX {
            return None;
        }
        self.pruning
            .borrow_mut()
            .entry((destination, deadline))
            .or_insert_with(|| Pruning::new(self.tt, destination, from, deadline).map(Rc::new))
            .clone()
    }

    /// The router's earliest arrival, if it is by `deadline`, remembering each answer.
    #[allow(clippy::too_many_arguments)]
    fn route(
        &self,
        from: u32,
        to: u32,
        ready: Seconds,
        line: Option<u16>,
        deadline: Seconds,
        pruning: Option<&Pruning>,
        ends: Ends,
    ) -> Option<Journey> {
        let key = (from, to, ready, line, ends);
        match self.known.borrow().get(&key) {
            Some(Known::Trip(j)) => return j.clone().filter(|j| j.arrival() <= deadline),
            Some(Known::NoneBy(d)) if deadline <= *d => return None,
            _ => {}
        }
        let found = self.router.earliest_arrival_by(from, to, ready, line, deadline, pruning, ends);
        self.remember(key, &found, deadline);
        found
    }

    fn remember(&self, key: SearchKey, found: &Option<Journey>, deadline: Seconds) {
        // A trip found is the router's answer whatever the deadline; finding none only says
        // nothing arrives by the deadline (or at all, with none).
        let known = if found.is_some() || deadline == Seconds::MAX { Known::Trip(found.clone()) } else { Known::NoneBy(deadline) };
        self.known.borrow_mut().insert(key, known);
    }

    /// The deadline [Planner::via_by] gives the ride to `ic`, with `pruning` for the
    /// destination by `deadline`: in time for the change, or walk, and the least time on.
    fn part_deadline(&self, ic: &Interchange, deadline: Seconds, pruning: &Pruning) -> Option<Seconds> {
        let then = if ic.is_walk() { self.tt.walk_seconds(ic.alight, ic.board)? } else { self.tt.min_change[ic.alight as usize] };
        Some(deadline.saturating_sub(then).saturating_sub(pruning.least_time(ic.board)))
    }

    /// The ends of a part of a trip that changes: it rides into the station where you change,
    /// and only the part from the origin may walk off first.
    fn part_ends(first: bool) -> Ends {
        Ends { walk_off: first, walk_in: false }
    }

    /// Finds the first ride of each of `ics` as a change from `origin` (leaving at `ready`, as
    /// [Planner::via_by] would search for it), all in one scan, and remembers them.
    fn first_rides(&self, origin: u32, destination: u32, ready: Seconds, ics: &[Interchange], deadline: Seconds, pruning: Option<&Pruning>) {
        let mut by_target: HashMap<u32, Seconds> = HashMap::new();
        for ic in ics.iter().filter(|ic| ic.alight != origin && ic.board != destination) {
            let Some(d) = pruning.map_or(Some(deadline), |p| self.part_deadline(ic, deadline, p)) else { continue };
            let d = by_target.get(&ic.alight).map_or(d, |&e| e.max(d));
            by_target.insert(ic.alight, d);
        }
        let known = self.known.borrow();
        let ends = Self::part_ends(true);
        let mut targets: Vec<(u32, Seconds)> =
            by_target.into_iter().filter(|&(t, _)| !known.contains_key(&(origin, t, ready, None, ends))).collect();
        drop(known);
        if targets.len() < 2 {
            return;
        }
        targets.sort_unstable();
        let found = self.router.earliest_arrivals_by(origin, &targets, ready, None, pruning, ends);
        for ((t, d), j) in targets.into_iter().zip(found) {
            self.remember((origin, t, ready, None, ends), &j, d);
        }
    }

    /// Fastest trip that changes at each of `interchanges` in order. Waiting is always
    /// allowed, so chaining the earliest arrival of each part is the earliest overall.
    pub fn via(&self, origin: u32, destination: u32, depart_after: Seconds, interchanges: &[Interchange]) -> Option<Journey> {
        self.via_by(origin, destination, depart_after, interchanges, Seconds::MAX, None)
    }

    /// [Planner::via], giving up on trips that can't arrive by `deadline`: the same trip
    /// when it arrives by then. With `pruning` (for the destination by `deadline`), each part
    /// up to a change also gets a deadline of its own: in time for the change, or walk, and
    /// the least time on from there.
    fn via_by(
        &self,
        origin: u32,
        destination: u32,
        depart_after: Seconds,
        interchanges: &[Interchange],
        deadline: Seconds,
        pruning: Option<&Pruning>,
    ) -> Option<Journey> {
        let tt = self.tt;
        // A trip that ends with a change at the destination itself has no change time or
        // ride after it, so its parts get no deadline of their own.
        let part_bounds = pruning.filter(|_| interchanges.last().is_none_or(|ic| ic.board != destination));
        let mut legs: Vec<Leg> = Vec::new();
        let mut from = origin;
        let mut ready = depart_after;
        let mut line = None;
        if origin == destination {
            return None;
        }
        for ic in interchanges {
            // Step-free: no changing at a station marked not step-free. Splitting the trip
            // there would otherwise get round the router, which lets a search end or start
            // at one.
            if (ic.alight != origin && tt.is_blocked(ic.alight)) || (ic.board != destination && ic.board != origin && tt.is_blocked(ic.board)) {
                return None;
            }
            if from == ic.alight {
                // Already there (a change pinned at the origin, or the same station twice): no
                // ride to route and no change time. "Change at the origin onto line X" just
                // means "board line X here".
                if ic.is_walk() {
                    let secs = tt.walk_seconds(ic.alight, ic.board)?;
                    legs.push(Leg::Walk { from: ic.alight, to: ic.board, start: ready, end: ready + secs });
                    ready += secs;
                }
                from = ic.board;
                line = ic.board_line.or(line);
                continue;
            }
            let part_deadline = match part_bounds {
                Some(p) => self.part_deadline(ic, deadline, p)?,
                None => deadline,
            };
            let part = self.route(from, ic.alight, ready, line, part_deadline, part_bounds, Self::part_ends(legs.is_empty() && from == origin))?;
            let arr = part.arrival();
            legs.extend(part.legs);
            if ic.is_walk() {
                let secs = tt.walk_seconds(ic.alight, ic.board)?;
                legs.push(Leg::Walk { from: ic.alight, to: ic.board, start: arr, end: arr + secs });
                ready = arr + secs;
            } else {
                ready = arr + tt.min_change[ic.alight as usize];
            }
            from = ic.board;
            line = ic.board_line;
        }
        // A change pinned at the destination itself: the trip already ends there.
        if from == destination && !legs.is_empty() {
            return Some(Journey { legs: join_same_train(legs) }).filter(|j| j.is_sensible());
        }
        let ends = Ends { walk_off: interchanges.is_empty(), walk_in: true };
        let last = self.route(from, destination, ready, line, deadline, pruning, ends)?;
        legs.extend(last.legs);
        // A trip that comes back to where it has been, or walks twice in a row, is a detour
        // (walk to Arden and back) that a change where you already were beats.
        Some(Journey { legs: join_same_train(legs) }).filter(|j| j.is_sensible())
    }

    /// Changes worth offering: a station where a train from the origin meets a train to the
    /// destination; a walking link between such stations; and a station on the way where
    /// you can switch to a line you can't reach from the origin without changing.
    pub fn suggest_interchanges(&self, origin: u32, destination: u32) -> Vec<Interchange> {
        let tt = self.tt;
        let mut from_origin = tt.stations_sharing_a_trip_with(origin);
        from_origin.remove(&origin);
        from_origin.remove(&destination);
        let mut to_dest = tt.stations_sharing_a_trip_with(destination);
        to_dest.remove(&destination);

        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut add = |ic: Interchange| {
            if !tt.is_blocked(ic.alight) && !tt.is_blocked(ic.board) && seen.insert(ic.clone()) {
                out.push(ic);
            }
        };
        for &s in &from_origin {
            if to_dest.contains(&s) {
                add(Interchange::at(s));
            }
        }
        for &s in &from_origin {
            for f in &tt.footpaths_from[s as usize] {
                if to_dest.contains(&f.to) {
                    add(Interchange::walk(s, f.to));
                }
            }
        }
        let origin_lines = tt.lines_without_changing_from(origin);
        for &s in &from_origin {
            for &line in tt.lines_at(s) {
                // Replacement buses run instead of trains; the router still uses them. Trams
                // and buses are found by the changes above.
                let name = tt.line_name(line);
                if !origin_lines.contains(&line)
                    && tt.line_mode(line) == crate::gtfs::Mode::Train
                    && !crate::timetable::is_replacement_bus(name)
                {
                    add(Interchange::onto(s, line));
                }
            }
        }
        // Changes at train stations first, then the rest in the order found; keep the first
        // MAX_SUGGESTIONS.
        let train = |ic: &Interchange| tt.is_train_station(ic.alight) && tt.is_train_station(ic.board);
        let (mut keep, rest): (Vec<_>, Vec<_>) = out.into_iter().partition(train);
        keep.extend(rest);
        keep.truncate(MAX_SUGGESTIONS);
        keep
    }

    /// One row per place to change that works, quickest first, with the first row marked
    /// `fastest`. The overall fastest trip is always in the list: as the row for the change
    /// it makes, or as a row of its own when no suggested change matches it (a direct
    /// train, say). A change that finds no trip, or arrives more than `max_extra_minutes`
    /// after the fastest, is left out, and rows that turn out to be the same trip are merged.
    /// Ties are broken by fewer changes, then the router's own fastest pick, then less
    /// walking, then the label, so the order never depends on hash iteration.
    pub fn compare(
        &self,
        origin: u32,
        destination: u32,
        depart_after: Seconds,
        interchanges: Option<Vec<Interchange>>,
        max_extra_minutes: i32,
    ) -> Vec<RouteOption> {
        let tt = self.tt;
        let mut best = self.fastest(origin, destination, depart_after);
        // Riding part of the way tonight to wait there until morning is no way to go: set
        // out in the morning, if that gets in as soon.
        if let Some(b) = best.as_ref().filter(|b| stranded(b)) {
            let resume = b.legs.windows(2).find(|w| w[1].start() - w[0].end() >= STRANDED).map(|w| w[1].start());
            let later = resume.and_then(|r| self.fastest(origin, destination, (r - 2 * 3600).max(depart_after)));
            if let Some(l) = later.filter(|l| !stranded(l) && l.arrival() <= b.arrival()) {
                best = Some(l);
            }
        }
        let limit = best.as_ref().map(|j| j.arrival() + max_extra_minutes * 60);
        let ics = interchanges.unwrap_or_else(|| self.suggest_interchanges(origin, destination));
        // Rows arriving after `limit` are left out, so don't look past it.
        let deadline = limit.unwrap_or(Seconds::MAX);
        let pruning = self.pruning(destination, depart_after, deadline);
        let pruning = pruning.as_deref();
        self.first_rides(origin, destination, depart_after, &ics, deadline, pruning);
        let mut rows: Vec<RouteOption> = ics
            .into_iter()
            .filter_map(|ic| {
                let journey = self.via_by(origin, destination, depart_after, std::slice::from_ref(&ic), deadline, pruning)?;
                Some(change_row(ic, journey, tt))
            })
            .filter(|row| row.journey.as_ref().is_some_and(|j| limit.is_none_or(|l| j.arrival() <= l)))
            .collect();
        if let Some(b) = &best {
            add_best_row(&mut rows, b, tt);
        }
        let is_best = |r: &RouteOption| best.as_ref().is_some_and(|b| r.journey.as_ref().is_some_and(|j| j.legs == b.legs));
        rows.sort_by(|a, b| {
            let key = |r: &RouteOption| {
                let j = r.journey.as_ref().expect("rows without a trip were dropped");
                (j.arrival(), j.changes(), !is_best(r), j.walk_seconds())
            };
            key(a).cmp(&key(b)).then_with(|| a.label.cmp(&b.label))
        });
        drop_stranded(&mut rows);
        merge_same_trips(rows)
    }
}

/// Waiting this long part way through a trip is being stuck there overnight.
const STRANDED: Seconds = 4 * 3600;

fn stranded(j: &Journey) -> bool {
    j.wait_seconds() >= STRANDED
}

/// Leaves out ways that are stuck somewhere overnight, when there's one that isn't.
fn drop_stranded(rows: &mut Vec<RouteOption>) {
    let fine = |r: &RouteOption| r.journey.as_ref().is_some_and(|j| !stranded(j));
    if rows.iter().any(fine) {
        rows.retain(fine);
    }
}

/// The row for the trip found changing at `ic`. A trip that stays on board through the
/// "change" station is really a direct train, and is shown as one.
/// It is named by every change it makes, the one asked for with its line, so a trip that
/// changes again further on says so ("Change at Town Hall, walk to Flinders Street, then
/// change at North Melbourne").
fn change_row(ic: Interchange, journey: Journey, tt: &Timetable) -> RouteOption {
    if journey.changes() == 0 {
        return RouteOption { label: DIRECT.into(), interchanges: vec![], journey: Some(journey), fastest: false };
    }
    let all: Vec<Interchange> = journey
        .interchanges()
        .into_iter()
        .map(|(alight, board)| if (alight, board) == (ic.alight, ic.board) { ic.clone() } else { Interchange::walk(alight, board) })
        .collect();
    RouteOption { label: label_all(&all, tt), interchanges: vec![ic], journey: Some(journey), fastest: false }
}

/// Adds the overall best trip as a row of its own, named by the changes it makes, unless a
/// row already is that trip.
fn add_best_row(rows: &mut Vec<RouteOption>, best: &Journey, tt: &Timetable) {
    if rows.iter().any(|r| r.journey.as_ref().is_some_and(|j| j.legs == best.legs)) {
        return;
    }
    let ics: Vec<Interchange> = best.interchanges().into_iter().map(|(alight, board)| Interchange::walk(alight, board)).collect();
    let label = if ics.is_empty() { DIRECT.to_string() } else { label_all(&ics, tt) };
    rows.push(RouteOption { label, interchanges: ics, journey: Some(best.clone()), fastest: false });
}

/// Keeps the first of the sorted rows that are the same trip, and marks the top row fastest.
fn merge_same_trips(rows: Vec<RouteOption>) -> Vec<RouteOption> {
    fn legs(r: &RouteOption) -> &[Leg] {
        r.journey.as_ref().map_or(&[], |j| &j.legs)
    }
    let mut kept: Vec<RouteOption> = Vec::with_capacity(rows.len());
    for mut r in rows {
        r.journey = r.journey.map(Journey::leave_late);
        if !kept.iter().any(|k| legs(k) == legs(&r)) {
            kept.push(r);
        }
    }
    if let Some(first) = kept.first_mut() {
        first.fastest = true;
    }
    kept
}

/// How far before an arrive-by time a trip may leave and still be looked for.
pub const ARRIVE_BY_WINDOW: Seconds = 4 * 3600;

impl<'a> Planner<'a> {
    /// The trip from `find` that leaves latest and still arrives by `arrive_by`, trying
    /// departures from `earliest` on. `find(t)` must give the earliest-arriving trip that
    /// leaves at `t` or later, so its arrival only grows with `t`: a binary search on the
    /// leave time finds the latest one that still makes it.
    ///
    /// That leave time is the one `t` that makes it when `t + 1` doesn't, so any way of
    /// finding it gives the same trip. `guess` (from [Router::latest_times]) is tried
    /// first: when it is right, two searches confirm it instead of a dozen to find it.
    fn latest_by(
        &self,
        arrive_by: Seconds,
        earliest: Seconds,
        guess: Option<Seconds>,
        find: impl Fn(Seconds) -> Option<Journey>,
    ) -> Option<Journey> {
        let ok = |t: Seconds| find(t).filter(|j| j.arrival() <= arrive_by);
        // `lo` always makes it; leaving at `hi` never does.
        let mut hi = arrive_by + 1;
        // Leaving later never arrives sooner, so if the guess makes it so does `earliest`.
        let mut lo = None;
        let guess = guess.filter(|&g| g >= earliest && g < hi);
        if let Some(g) = guess {
            match ok(g) {
                Some(j) => lo = Some(j.departure().max(g)),
                None => hi = g,
            }
        }
        let mut lo = match lo {
            Some(lo) => lo,
            None => ok(earliest)?.departure().max(earliest),
        };
        if guess.is_some() && hi - lo > 1 {
            match ok(lo + 1) {
                Some(j) => lo = j.departure().max(lo + 1),
                None => hi = lo + 1,
            }
        }
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            match ok(mid) {
                Some(j) => lo = j.departure().max(mid),
                None => hi = mid,
            }
        }
        ok(lo).or_else(|| ok(earliest))
    }

    /// Like [Planner::compare], for arriving by `arrive_by`: each place to change with the
    /// trip that leaves latest and still gets there in time, latest first, with the first
    /// row marked `fastest`. Rows leaving more than `max_extra_minutes` before the latest
    /// are left out.
    pub fn compare_arrive_by(
        &self,
        origin: u32,
        destination: u32,
        arrive_by: Seconds,
        interchanges: Option<Vec<Interchange>>,
        max_extra_minutes: i32,
    ) -> Vec<RouteOption> {
        let tt = self.tt;
        let start = (arrive_by - ARRIVE_BY_WINDOW).max(-EARLIER);
        // Every search here is by `arrive_by` and starts at `start` or later, less the 30 minutes
        // allowed before the latest trip; those starting earlier just don't use the pruning.
        let pruning = self.pruning(destination, start - 1800, arrive_by);
        let pruning = pruning.as_deref();
        let ics = interchanges.unwrap_or_else(|| self.suggest_interchanges(origin, destination));
        // One scan back from the destination guesses the latest leave time from the origin and
        // from every place to change.
        let lines: Vec<(u32, u16)> = ics.iter().filter_map(|ic| Some((ic.board, ic.board_line?))).collect();
        let latest = self.router.latest_times(destination, arrive_by, start - 1800, None, &lines, true);
        let guess = latest.from(tt, origin, None).filter(|&g| g >= start);
        let best = self.latest_by(arrive_by, start, guess, |t| self.route(origin, destination, t, None, arrive_by, pruning, Ends::ANY));
        let Some(best) = best else { return Vec::new() };
        let floor = (best.departure() - max_extra_minutes * 60).max(-EARLIER);
        let mut rows: Vec<RouteOption> = ics
            .into_iter()
            .filter_map(|ic| {
                let ics = std::slice::from_ref(&ic);
                let journey = self.latest_by(arrive_by, floor, self.latest_via(origin, destination, &latest, &ic, floor), |t| {
                    self.via_by(origin, destination, t, ics, arrive_by, pruning)
                })?;
                Some(change_row(ic, journey, tt))
            })
            .collect();
        add_best_row(&mut rows, &best, tt);
        rows.sort_by(|a, b| {
            let key = |r: &RouteOption| {
                let j = r.journey.as_ref().expect("rows without a trip were dropped");
                (std::cmp::Reverse(j.departure()), j.changes(), j.legs != best.legs, j.walk_seconds(), j.arrival())
            };
            key(a).cmp(&key(b)).then_with(|| a.label.cmp(&b.label))
        });
        drop_stranded(&mut rows);
        merge_same_trips(rows)
    }
}

impl<'a> Planner<'a> {
    /// A guess at the latest time to leave `origin` and change at `ic` to reach `destination`
    /// by `arrive_by`: the latest you can be ready to board after the change, then the latest
    /// you can leave and get there in time for it. None for the cases [Planner::via] treats
    /// specially (a change at either end).
    fn latest_via(&self, origin: u32, destination: u32, latest: &LatestTimes, ic: &Interchange, not_before: Seconds) -> Option<Seconds> {
        if origin == ic.alight || ic.board == destination {
            return None;
        }
        // After the change the next thing is a train from `ic.board` itself, and the ride to the
        // change gets off a train at `ic.alight` (see [Planner::part_ends]).
        let ready = match ic.board_line {
            Some(_) => latest.from(self.tt, ic.board, ic.board_line)?,
            None => latest.boarding(ic.board)?,
        };
        let then = if ic.is_walk() { self.tt.walk_seconds(ic.alight, ic.board)? } else { self.tt.min_change[ic.alight as usize] };
        self.router.latest_times(ic.alight, ready - then, not_before, Some(origin), &[], false).from(self.tt, origin, None).filter(|&g| g >= not_before)
    }
}

/// A pinned change where the next ride is the very train you got off (Sunbury trains run on
/// as Pakenham trains at Town Hall): you don't change at all, so show it as one ride.
fn join_same_train(legs: Vec<Leg>) -> Vec<Leg> {
    let mut out: Vec<Leg> = Vec::with_capacity(legs.len());
    for leg in legs {
        if let (Some(Leg::Ride { to, end, trip, stops, .. }), Leg::Ride { from: f2, to: t2, end: e2, trip: tr2, stops: s2, .. }) = (out.last_mut(), leg) {
            if *trip == tr2 && *to == f2 {
                (*to, *end, *stops) = (t2, e2, *stops + s2);
                continue;
            }
        }
        out.push(leg);
    }
    out
}

#[cfg(test)]
mod tests {
    //! Westall to Upfield and other planner checks, on a small made-up network.
    use super::*;
    use crate::timetable::{Connection, Station, TripInfo};
    use crate::clock;

    const NAMES: [&str; 17] = [
        "Westall", "Clayton", "Caulfield", "Richmond", "Anzac", "Town Hall", "State Library", "Parkville", "Arden",
        "Parliament", "Melbourne Central", "Flagstaff", "Southern Cross", "Flinders Street", "North Melbourne",
        "Coburg", "Upfield",
    ];
    fn id(n: &str) -> u32 {
        NAMES.iter().position(|x| *x == n).unwrap_or_else(|| panic!("{n}")) as u32
    }
    fn hm(h: i32, m: i32) -> i32 {
        h * 3600 + m * 60
    }

    struct Net {
        trips: Vec<TripInfo>,
        conns: Vec<Connection>,
        lines: Vec<String>,
    }
    impl Net {
        fn line(&mut self, name: &str) -> u16 {
            if let Some(i) = self.lines.iter().position(|l| l == name) {
                return i as u16;
            }
            self.lines.push(name.into());
            self.lines.len() as u16 - 1
        }
        fn add(&mut self, line: &str, start: i32, stops: &[(&str, i32)]) {
            let l = self.line(line);
            let t = self.trips.len() as u32;
            self.trips.push(TripInfo { gtfs_id: format!("{line}-{start}"), line: l, headsign: stops.last().unwrap().0.into(), parts: vec![] });
            for w in stops.windows(2) {
                self.conns.push(Connection {
                    from: id(w[0].0),
                    to: id(w[1].0),
                    departure: start + w[0].1 * 60,
                    arrival: start + w[1].1 * 60,
                    trip: t,
                    line: l,
                    platforms: [0, 0],
                    bans: 0,
                });
            }
        }
    }

    fn westall_network() -> Timetable {
        let mut n = Net { trips: vec![], conns: vec![], lines: vec![] };
        let tunnel = [
            ("Westall", 0), ("Clayton", 3), ("Caulfield", 13), ("Anzac", 21), ("Town Hall", 27), ("State Library", 29),
            ("Parkville", 31), ("Arden", 33),
        ];
        for m in (0..=90).step_by(10) {
            n.add("Pakenham", hm(8, 0) + m * 60, &tunnel);
        }
        for m in (5..=95).step_by(10) {
            n.add("Cranbourne", hm(8, 0) + m * 60, &tunnel);
        }
        let frankston = [
            ("Caulfield", 0), ("Richmond", 8), ("Parliament", 11), ("Melbourne Central", 13), ("Flagstaff", 15),
            ("Southern Cross", 17), ("Flinders Street", 20),
        ];
        for m in (8..=98).step_by(10) {
            n.add("Frankston", hm(8, 0) + m * 60, &frankston);
        }
        let upfield = [
            ("Flinders Street", 0), ("Parliament", 3), ("Melbourne Central", 5), ("Flagstaff", 7),
            ("North Melbourne", 11), ("Coburg", 23), ("Upfield", 29),
        ];
        for m in [10, 30, 50, 70] {
            n.add("Upfield", hm(8, 0) + m * 60, &upfield);
        }
        let walks = [
            (id("State Library"), id("Melbourne Central"), 240),
            (id("Town Hall"), id("Flinders Street"), 240),
            (id("Arden"), id("North Melbourne"), 480),
        ];
        let stations = NAMES.iter().enumerate().map(|(i, s)| Station::new(format!("s{i}"), *s)).collect();
        Timetable::new(stations, n.trips, n.lines, n.conns, &walks, None)
    }

    fn line_names(tt: &Timetable, j: &Journey) -> Vec<String> {
        j.rides()
            .map(|r| match r {
                Leg::Ride { trip, .. } => tt.line_name(tt.trips[*trip as usize].line).to_string(),
                _ => unreachable!(),
            })
            .collect()
    }

    fn small_network(build: impl FnOnce(&mut Net), walks: &[(&str, &str, i32)]) -> Timetable {
        let mut n = Net { trips: vec![], conns: vec![], lines: vec![] };
        build(&mut n);
        let walks: Vec<_> = walks.iter().map(|&(a, b, s)| (id(a), id(b), s)).collect();
        let stations = NAMES.iter().enumerate().map(|(i, s)| Station::new(format!("s{i}"), *s)).collect();
        Timetable::new(stations, n.trips, n.lines, n.conns, &walks, None)
    }

    #[test]
    fn walking_in_can_beat_a_train_that_arrives_earlier_but_needs_a_change() {
        // A train reaches Flinders Street at 8:31 but, with the 3 minute change, is ready at 8:34.
        // Walking from Town Hall arrives at 8:33, in time for the 8:33 Upfield train.
        let tt = small_network(
            |n| {
                n.add("Sunbury", hm(8, 0), &[("Westall", 0), ("Town Hall", 29)]);
                n.add("Frankston", hm(8, 0), &[("Westall", 0), ("Flinders Street", 31)]);
                n.add("Upfield", hm(8, 33), &[("Flinders Street", 0), ("Upfield", 27)]);
                n.add("Upfield", hm(9, 0), &[("Flinders Street", 0), ("Upfield", 27)]);
            },
            &[("Town Hall", "Flinders Street", 240)],
        );
        let j = Planner::new(&tt).fastest(id("Westall"), id("Upfield"), hm(7, 58)).unwrap();
        assert_eq!(j.arrival(), hm(9, 0), "{}", j.describe(&tt));
        assert_eq!(line_names(&tt, &j), ["Sunbury", "Upfield"]);
    }

    #[test]
    fn fastest_uses_the_fewest_trains_among_equal_arrivals() {
        // Changing to a Williamstown train reaches North Melbourne first (8:42), but the walk from
        // Arden (8:45) catches the same 9:00 Upfield train with one train fewer.
        let tt = small_network(
            |n| {
                n.add("Pakenham", hm(8, 0), &[("Westall", 0), ("Town Hall", 30), ("Arden", 37)]);
                n.add("Williamstown", hm(8, 36), &[("Flinders Street", 0), ("North Melbourne", 6)]);
                n.add("Upfield", hm(9, 0), &[("North Melbourne", 0), ("Upfield", 30)]);
            },
            &[("Town Hall", "Flinders Street", 240), ("Arden", "North Melbourne", 480)],
        );
        let j = Planner::new(&tt).fastest(id("Westall"), id("Upfield"), hm(7, 58)).unwrap();
        assert_eq!(j.arrival(), hm(9, 30), "{}", j.describe(&tt));
        assert_eq!(line_names(&tt, &j), ["Pakenham", "Upfield"], "{}", j.describe(&tt));
    }

    #[test]
    fn suggestions_cover_tunnel_walks_and_caulfield_onto_frankston() {
        let tt = westall_network();
        let p = Planner::new(&tt);
        let ics = p.suggest_interchanges(id("Westall"), id("Upfield"));
        let frankston = tt.line_id("Frankston").unwrap();
        for want in [
            Interchange::walk(id("State Library"), id("Melbourne Central")),
            Interchange::walk(id("Town Hall"), id("Flinders Street")),
            Interchange::walk(id("Arden"), id("North Melbourne")),
            Interchange::onto(id("Caulfield"), frankston),
        ] {
            assert!(ics.contains(&want), "{}", want.label(&tt));
        }
    }

    #[test]
    fn fastest_prefers_one_change_when_arrivals_tie() {
        let tt = westall_network();
        let j = Planner::new(&tt).fastest(id("Westall"), id("Upfield"), hm(7, 58)).unwrap();
        assert_eq!(j.arrival(), hm(8, 59), "{}", j.describe(&tt));
        assert_eq!(j.changes(), 1, "{}", j.describe(&tt));
    }

    #[test]
    fn caulfield_onto_frankston_then_upfield() {
        let tt = westall_network();
        let ic = Interchange::onto(id("Caulfield"), tt.line_id("Frankston").unwrap());
        let j = Planner::new(&tt).via(id("Westall"), id("Upfield"), hm(7, 58), &[ic]).unwrap();
        assert_eq!(j.arrival(), hm(8, 59), "{}", j.describe(&tt));
        assert_eq!(j.changes(), 2);
        assert_eq!(line_names(&tt, &j), ["Pakenham", "Frankston", "Upfield"]);
    }

    #[test]
    fn town_hall_walk_misses_the_upfield_train() {
        let tt = westall_network();
        let ic = Interchange::walk(id("Town Hall"), id("Flinders Street"));
        let j = Planner::new(&tt).via(id("Westall"), id("Upfield"), hm(7, 58), &[ic]).unwrap();
        assert_eq!(j.arrival(), hm(9, 19), "{}", j.describe(&tt));
    }

    #[test]
    fn two_pinned_changes_in_order() {
        let tt = westall_network();
        let ics = [Interchange::onto(id("Caulfield"), tt.line_id("Frankston").unwrap()), Interchange::at(id("Flinders Street"))];
        let j = Planner::new(&tt).via(id("Westall"), id("Upfield"), hm(7, 58), &ics).unwrap();
        assert_eq!(j.interchanges(), [(id("Caulfield"), id("Caulfield")), (id("Flinders Street"), id("Flinders Street"))]);
        assert_eq!(j.arrival(), hm(9, 19), "{}", j.describe(&tt));
    }

    #[test]
    fn comparison_sorted_and_state_library_one_change() {
        let tt = westall_network();
        let rows = Planner::new(&tt).compare(id("Westall"), id("Upfield"), hm(7, 58), None, 45);
        assert!(rows[0].fastest && rows[1..].iter().all(|r| !r.fastest));
        assert!(rows.iter().all(|r| r.label != "Fastest"), "no separate Fastest row");
        let keys: Vec<_> = rows.iter().filter_map(|r| r.journey.as_ref()).map(|j| (j.arrival(), j.changes())).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        let sl = rows
            .iter()
            .find(|r| r.interchanges == [Interchange::walk(id("State Library"), id("Melbourne Central"))])
            .and_then(|r| r.journey.clone())
            .unwrap();
        assert_eq!((sl.arrival(), sl.changes()), (hm(8, 59), 1));
    }

    #[test]
    fn arrive_by_finds_the_latest_trip_for_each_change() {
        let tt = westall_network();
        let p = Planner::new(&tt);
        let (a, b) = (id("Westall"), id("Upfield"));
        for by in [hm(9, 0), hm(9, 20), hm(8, 59)] {
            let rows = p.compare_arrive_by(a, b, by, None, 60);
            assert!(!rows.is_empty(), "something arrives by {by}");
            assert!(rows[0].fastest && rows[1..].iter().all(|r| !r.fastest));
            let deps: Vec<_> = rows.iter().map(|r| r.journey.as_ref().unwrap().departure()).collect();
            assert!(deps.windows(2).all(|w| w[0] >= w[1]), "latest first: {deps:?}");
            for r in &rows {
                let j = r.journey.as_ref().unwrap();
                assert!(j.arrival() <= by);
                // No later departure, minute by minute, makes it with the same change.
                if !r.interchanges.is_empty() {
                    for t in (j.departure() + 60..=by).step_by(60) {
                        let later = p.via(a, b, t, &r.interchanges);
                        assert!(later.is_none_or(|l| l.arrival() > by || l.departure() <= j.departure()), "{} leaves later at {t}", r.label);
                    }
                }
            }
            // The top row leaves no earlier than the plain fastest search allows.
            for t in (rows[0].journey.as_ref().unwrap().departure() + 60..=by).step_by(60) {
                assert!(p.fastest(a, b, t).is_none_or(|j| j.arrival() > by));
            }
        }
        // Nothing arrives by 5 am.
        assert!(p.compare_arrive_by(a, b, hm(5, 0), None, 60).is_empty());
    }

    #[test]
    fn arrive_by_gives_the_same_trip_whatever_the_guess() {
        let tt = westall_network();
        let p = Planner::new(&tt);
        let (a, b) = (id("Westall"), id("Upfield"));
        let (by, start) = (hm(9, 0), hm(5, 0));
        let find = |t| p.fastest(a, b, t);
        let want = p.latest_by(by, start, None, find).expect("something arrives by 9");
        let dep = want.departure();
        // The backwards scan's guess is the right one here.
        assert_eq!(p.router.latest_times(b, by, start, None, &[], true).from(&tt, a, None), Some(dep));
        for g in [start, hm(6, 30), dep - 1, dep, dep + 1, by - 60, by] {
            assert_eq!(p.latest_by(by, start, Some(g), find).as_ref(), Some(&want), "guess {g}");
        }
    }

    #[test]
    fn pruning_never_changes_the_trip() {
        let tt = westall_network();
        let r = Router::new(&tt);
        let (a, b) = (id("Westall"), id("Upfield"));
        for t in (hm(6, 0)..hm(10, 0)).step_by(240) {
            let want = r.earliest_arrival(a, b, t, None);
            for deadline in [hm(8, 30), hm(9, 0), hm(11, 0)] {
                let pruning = Pruning::new(&tt, b, hm(5, 0), deadline).expect("times only go forward");
                let got = r.earliest_arrival_by(a, b, t, None, deadline, Some(&pruning), Ends::ANY);
                assert_eq!(got, want.clone().filter(|j| j.arrival() <= deadline), "leaving {t}, by {deadline}");
            }
        }
    }

    #[test]
    fn one_scan_to_many_targets_finds_what_each_search_would() {
        let tt = westall_network();
        let r = Router::new(&tt);
        let a = id("Westall");
        let targets: Vec<(u32, Seconds)> = (0..tt.stations.len() as u32)
            .map(|s| (s, if s % 3 == 0 { hm(8, 40) } else { Seconds::MAX }))
            .collect();
        let ends = [Ends::ANY, Ends { walk_off: true, walk_in: false }, Ends { walk_off: false, walk_in: false }];
        for t in (hm(6, 0)..hm(10, 0)).step_by(300) {
            for e in ends {
                let all = r.earliest_arrivals_by(a, &targets, t, None, None, e);
                for (&(s, d), got) in targets.iter().zip(all) {
                    assert_eq!(got, r.earliest_arrival_by(a, s, t, None, d, None, e), "to {s} leaving {t}, {e:?}");
                }
            }
        }
    }

    #[test]
    fn comparison_only_lists_changes_that_arrive_in_reasonable_time() {
        let tt = westall_network();
        let p = Planner::new(&tt);
        let labels = |limit| -> Vec<String> {
            let rows = p.compare(id("Westall"), id("Upfield"), hm(7, 58), None, limit);
            assert!(rows.iter().all(|r| r.journey.is_some()), "every row is a trip that works");
            rows.into_iter().map(|r| r.label).collect()
        };
        // The fastest arrives 08:59; the Town Hall walk catches a later Upfield train (09:19).
        let town_hall = "Change at Town Hall, walk to Flinders Street".to_string();
        assert!(labels(REASONABLE_EXTRA_MINUTES).contains(&town_hall));
        assert!(!labels(15).contains(&town_hall), "20 minutes later is past a 15 minute limit");
        // That trip changes again at Parliament, and its label says so.
        assert!(labels(15).contains(&"Change at Caulfield, Frankston train, then change at Parliament".to_string()), "{:?}", labels(15));
    }

    #[test]
    fn the_fastest_trip_is_the_top_row_not_a_copy() {
        let tt = westall_network();
        let p = Planner::new(&tt);
        let best = p.fastest(id("Westall"), id("Upfield"), hm(7, 58)).unwrap();
        let rows = p.compare(id("Westall"), id("Upfield"), hm(7, 58), None, REASONABLE_EXTRA_MINUTES);
        assert_eq!(rows[0].journey.as_ref().unwrap().legs, best.legs, "the router's pick wins a tie on arrival");
        assert!(rows[0].label.starts_with("Change at"), "{}", rows[0].label);
        let copies = rows.iter().filter(|r| r.journey.as_ref().unwrap().legs == best.legs).count();
        assert_eq!(copies, 1, "the fastest trip is listed once");
    }

    #[test]
    fn a_direct_train_gets_its_own_row_at_the_top() {
        // From Westall to Town Hall the Cranbourne train goes straight there: no change
        // suggestion matches that, so it is added as its own row.
        let tt = westall_network();
        let rows = Planner::new(&tt).compare(id("Westall"), id("Town Hall"), hm(7, 58), None, REASONABLE_EXTRA_MINUTES);
        assert_eq!(rows[0].label, "Direct, no change");
        assert!(rows[0].fastest);
        assert_eq!(rows[0].journey.as_ref().unwrap().changes(), 0);
    }

    #[test]
    fn pinned_line_cannot_be_skipped_by_walking_first() {
        // Before the fix, "change at Town Hall onto a Sunbury train" walked to Flinders
        // Street and never took a Sunbury train.
        let tt = westall_network();
        let upfield = tt.line_id("Upfield").unwrap();
        let r = Router::new(&tt);
        let j = r.earliest_arrival(id("Town Hall"), id("Upfield"), hm(8, 0), Some(upfield));
        assert!(j.is_none(), "no Upfield train leaves Town Hall, so no trip: {:?}", j);
    }

    #[test]
    fn staying_on_a_train_that_changes_line_is_not_a_change() {
        // One train: Cranbourne line to Town Hall, then carries on as Sunbury.
        let names = ["Westall", "Town Hall", "Arden"];
        let stations = names.iter().map(|s| Station::new(*s, *s)).collect();
        let lines = vec!["Cranbourne".to_string(), "Sunbury".to_string()];
        let trips = vec![TripInfo { gtfs_id: "C+S".into(), line: 0, headsign: "Sunbury".into(), parts: vec![] }];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(8, 0), arrival: hm(8, 30), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 1, to: 2, departure: hm(8, 31), arrival: hm(8, 37), trip: 0, line: 1, platforms: [0, 0], bans: 0 },
        ];
        let tt = Timetable::new(stations, trips, lines, conns, &[], None);
        let j = Planner::new(&tt).fastest(0, 2, hm(7, 55)).unwrap();
        assert_eq!(j.changes(), 0);
        assert!(j.describe(&tt).contains("becomes Sunbury at Town Hall"), "{}", j.describe(&tt));
        // Sunbury is reachable from Westall without changing, so it is not offered as a switch.
        assert!(Planner::new(&tt).suggest_interchanges(0, 2).iter().all(|ic| ic.board_line.is_none()));
    }

    #[test]
    fn minimum_change_time_is_respected() {
        let stations = ["A", "B", "C"].iter().map(|s| Station::new(*s, *s)).collect();
        let lines = vec!["L1".to_string(), "L2".to_string()];
        let trips = vec![
            TripInfo { gtfs_id: "t0".into(), line: 0, headsign: "B".into(), parts: vec![] },
            TripInfo { gtfs_id: "t1".into(), line: 1, headsign: "C".into(), parts: vec![] },
            TripInfo { gtfs_id: "t2".into(), line: 1, headsign: "C".into(), parts: vec![] },
        ];
        let conns = vec![
            Connection { from: 0, to: 1, departure: hm(8, 0), arrival: hm(8, 10), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 1, to: 2, departure: hm(8, 11), arrival: hm(8, 20), trip: 1, line: 1, platforms: [0, 0], bans: 0 },
            Connection { from: 1, to: 2, departure: hm(8, 20), arrival: hm(8, 29), trip: 2, line: 1, platforms: [0, 0], bans: 0 },
        ];
        let tt = Timetable::new(stations, trips, lines, conns, &[], None);
        let j = Planner::new(&tt).fastest(0, 2, hm(7, 59)).unwrap();
        assert_eq!(j.arrival(), hm(8, 29));
        assert!(Planner::new(&tt).fastest(0, 2, hm(9, 0)).is_none());
    }

    #[test]
    fn names_match_without_station() {
        let tt = westall_network();
        assert_eq!(tt.station_by_name("flinders street railway station"), Some(id("Flinders Street")));
        assert_eq!(tt.station_by_name("Town Hall Station"), Some(id("Town Hall")));
        assert_eq!(crate::timetable::display_name("St Albans Railway Station (St Albans)"), "St Albans");
    }

    /// Build 51, Westall to Upfield just before 2 am: the tunnel train ends at Town Hall, so
    /// the quickest way to Arden was the Craigieburn train to North Melbourne and a walk back
    /// to Arden. "Change at Arden, walk to North Melbourne" then walked to Arden and straight
    /// back again.
    fn night_network() -> Timetable {
        small_network(
            |n| {
                n.add("Pakenham", hm(1, 54), &[("Westall", 0), ("Caulfield", 13), ("Anzac", 25), ("Town Hall", 31)]);
                n.add("Pakenham", hm(3, 30), &[("Westall", 0), ("Caulfield", 13), ("Anzac", 25), ("Town Hall", 31), ("Arden", 37)]);
                n.add("Craigieburn", hm(2, 42), &[("Flinders Street", 0), ("North Melbourne", 7)]);
                n.add("Upfield", hm(3, 19), &[("North Melbourne", 0), ("Coburg", 16), ("Upfield", 28)]);
            },
            &[("Town Hall", "Flinders Street", 480), ("Arden", "North Melbourne", 480)],
        )
    }

    #[test]
    fn no_walk_to_arden_and_back() {
        let tt = night_network();
        let p = Planner::new(&tt);
        let rows = p.compare(id("Westall"), id("Upfield"), hm(1, 50), None, REASONABLE_EXTRA_MINUTES);
        let top = rows[0].journey.as_ref().unwrap();
        assert!(top.is_sensible(), "{}", top.describe(&tt));
        assert_eq!(top.arrival(), hm(3, 47));
        assert_eq!(rows[0].label, "Change at Town Hall, walk to Flinders Street, then change at North Melbourne");
        assert_eq!(top.interchanges().last(), Some(&(id("North Melbourne"), id("North Melbourne"))), "a platform change, no walk");
        for r in &rows {
            let j = r.journey.as_ref().unwrap();
            assert!(j.is_sensible(), "{}: {}", r.label, j.describe(&tt));
            assert!(!r.label.contains("Arden"), "{}: {}", r.label, j.describe(&tt));
        }
        // Pinned, the change at Arden gets off a train at Arden; none gets to Upfield from it.
        let ic = Interchange::walk(id("Arden"), id("North Melbourne"));
        assert_eq!(p.via(id("Westall"), id("Upfield"), hm(1, 50), &[ic]), None);
    }

    #[test]
    fn a_change_rides_in_and_the_next_part_starts_on_a_train() {
        // The change at Flinders Street must be made getting off a train there, not by walking
        // in from Town Hall; after the walk the next part starts on a train, not another walk.
        let tt = night_network();
        let p = Planner::new(&tt);
        let at_fss = p.via(id("Westall"), id("Upfield"), hm(1, 50), &[Interchange::at(id("Flinders Street"))]);
        assert_eq!(at_fss, None, "no train from Westall gets off at Flinders Street");
        let j = p.via(id("Westall"), id("Upfield"), hm(1, 50), &[Interchange::walk(id("Town Hall"), id("Flinders Street"))]).unwrap();
        assert!(j.is_sensible(), "{}", j.describe(&tt));
        assert_eq!(j.walk_seconds(), 480, "{}", j.describe(&tt));
    }

    /// The checks every row of a plan passes: no walk after a walk, no station twice, and a
    /// label naming every change the trip makes.
    fn check_rows(tt: &Timetable, rows: &[RouteOption], what: &str) {
        for r in rows {
            let j = r.journey.as_ref().unwrap();
            assert!(j.is_sensible(), "{what}: {}: {}", r.label, j.describe(tt));
            let changes = j.interchanges();
            if changes.is_empty() {
                assert_eq!(r.label, DIRECT, "{what}");
                continue;
            }
            let plain: Vec<Interchange> = changes.iter().map(|&(a, b)| Interchange::walk(a, b)).collect();
            let named = label_all(&plain, tt);
            // An "onto a line" change adds the line after its station.
            let without_lines = r.label.split(", then ").map(|part| {
                part.split(", ").filter(|w| !w.ends_with(" train") && !w.ends_with(" tram") && !w.ends_with(" bus")).collect::<Vec<_>>().join(", ")
            });
            assert_eq!(without_lines.collect::<Vec<_>>().join(", then "), named, "{what}: {}", j.describe(tt));
        }
        assert!(rows.iter().filter(|r| r.fastest).count() <= 1, "{what}");
    }

    #[test]
    fn every_row_is_sensible_and_named_by_its_changes() {
        for tt in [westall_network(), night_network()] {
            let p = Planner::new(&tt);
            for a in 0..NAMES.len() as u32 {
                for b in 0..NAMES.len() as u32 {
                    if a == b {
                        continue;
                    }
                    for t in [hm(1, 40), hm(7, 50), hm(8, 20)] {
                        let rows = p.compare(a, b, t, None, REASONABLE_EXTRA_MINUTES);
                        check_rows(&tt, &rows, &format!("{} to {} after {}", NAMES[a as usize], NAMES[b as usize], clock(t)));
                    }
                    let rows = p.compare_arrive_by(a, b, hm(9, 30), None, REASONABLE_EXTRA_MINUTES);
                    check_rows(&tt, &rows, &format!("{} to {} by 09:30", NAMES[a as usize], NAMES[b as usize]));
                }
            }
        }
    }

    #[test]
    fn a_walk_between_two_stops_with_one_name_says_the_other_stop() {
        // Bus stops on each side of the road share a name; "walk to Station St/Burwood Hwy"
        // from Station St/Burwood Hwy read as walking to where you already are.
        let name = "Station St/Burwood Hwy";
        let stations = vec![Station::new("a", name), Station::new("b", name), Station::new("w", "Westall"), Station::new("u", "Upfield")];
        let lines = vec!["Bus 767".to_string(), "Bus 732".to_string()];
        let trips = vec![
            TripInfo { gtfs_id: "t0".into(), line: 0, headsign: "x".into(), parts: vec![] },
            TripInfo { gtfs_id: "t1".into(), line: 1, headsign: "y".into(), parts: vec![] },
        ];
        let conns = vec![
            Connection { from: 2, to: 0, departure: hm(8, 0), arrival: hm(8, 10), trip: 0, line: 0, platforms: [0, 0], bans: 0 },
            Connection { from: 1, to: 3, departure: hm(8, 15), arrival: hm(8, 30), trip: 1, line: 1, platforms: [0, 0], bans: 0 },
        ];
        let tt = Timetable::new(stations, trips, lines, conns, &[(0, 1, 60)], None);
        let rows = Planner::new(&tt).compare(2, 3, hm(7, 55), None, REASONABLE_EXTRA_MINUTES);
        assert_eq!(rows[0].label, "Change at Station St/Burwood Hwy, walk to the other stop");
    }
}
