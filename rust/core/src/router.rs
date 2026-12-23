//! Earliest-arrival Connection Scan Algorithm (Dibbelt et al.), with fewest trains as the
//! tie-break.
//!
//! One pass over the day's connections, sorted by departure, finds the earliest time you
//! can reach the target. Staying on the same train needs no change time; switching trains
//! at a station needs that station's minimum change time; walks are footpaths whose time
//! already allows for the change.
//!
//! Two details matter on the real timetable:
//!  - Labels are kept per number of trains ridden ("rounds", as in RAPTOR), so among the
//!    journeys that arrive earliest the one with the fewest trains is returned.
//!  - Within a round, a station's label is ranked by when you are *ready to board* there,
//!    not by when you arrive: a train arriving at 14:57 with a 3 minute change is ready at
//!    15:00, which is worse than walking in at 14:59. Ranking by arrival lost such walks and
//!    with them earlier trains. The target is ranked by arrival.
//!  - Equal times go to the label with less walking, so a tie never picks a pointless walk
//!    (State Library to Melbourne Central and back) over staying on a train.

use crate::timetable::{Journey, Leg, Timetable};
use crate::Seconds;
use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many searches have run, for timing the planner (the command-line bench reads it).
pub static SEARCHES: AtomicUsize = AtomicUsize::new(0);

const INF: Seconds = Seconds::MAX;
const NONE: u32 = u32::MAX;
/// Most trains in one journey. Melbourne metro trips need four or five at most.
const MAX_RIDES: usize = 10;

/// How a label was reached: a ride (boarded at `board`, alighted at `alight`, boarded from a
/// label in round `from_round`), optionally followed by a walk from the alighting station.
/// `alight == NONE` means a walk straight from the origin. `walked` is all walking so far.
#[derive(Clone, Copy)]
struct Label {
    time: Seconds,
    walked: Seconds,
    alight: u32,
    board: u32,
    from_round: u8,
    walk_from: u32,
    walk_secs: Seconds,
}

const EMPTY: Label = Label { time: INF, walked: 0, alight: NONE, board: NONE, from_round: 0, walk_from: NONE, walk_secs: 0 };

/// Earlier wins; at equal times, less walking.
fn better(a: &Label, b: &Label) -> bool {
    a.time < b.time || (a.time == b.time && a.walked < b.walked)
}

pub struct Router<'a> {
    tt: &'a Timetable,
    scratch: RefCell<Scratch>,
}

/// Working space kept between searches: on the real timetable the labels are megabytes, and
/// setting them all up for every search cost more than the search. Only what a search
/// touched is cleared for the next.
struct Scratch {
    /// ready[s * ROUNDS + r]: earliest time you can board at s having ridden exactly r
    /// trains. One station's rounds sit together, so finding the first that is ready is one
    /// short run of memory.
    ready: Vec<Label>,
    /// The earliest of a station's ready times over all rounds: most connections leave a
    /// station nobody has reached yet, and this rules them out with one look.
    soonest: Vec<Seconds>,
    /// Stations with a label, to clear after the search.
    stations: Vec<u32>,
    boarded_at: Vec<u32>,
    /// Trains ridden, this one included, and walking done, when the trip was boarded.
    trip_rides: Vec<usize>,
    trip_walked: Vec<Seconds>,
    /// Trips boarded, to clear after the search.
    trips: Vec<u32>,
    /// Each station's place in the search's targets, or NONE.
    slot_of: Vec<u32>,
}

/// One target of a search: its best arrival per number of trains, and its journey once its
/// own search would have stopped.
struct Slot {
    target: u32,
    deadline: Seconds,
    /// arrive[r]: earliest arrival at the target with exactly r trains.
    arrive: [Label; ROUNDS],
    best: Seconds,
    done: bool,
    journey: Option<Journey>,
}

impl Slot {
    /// A search for this target alone stops at the first train leaving at or after this.
    fn stop(&self) -> Seconds {
        self.best.min(self.deadline.saturating_add(1))
    }
}

const ROUNDS: usize = MAX_RIDES + 1;

/// Whether a search may start or end with a walk. A part of a trip that changes somewhere
/// is searched without them: "change at Arden" means getting off a train at Arden, not walking
/// in from North Melbourne, and after a change the next thing is a train, not another walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ends {
    /// Walk off to another station before the first train.
    pub walk_off: bool,
    /// Walk into the target after the last train.
    pub walk_in: bool,
}

impl Ends {
    /// Walks allowed at both ends: a whole trip.
    pub const ANY: Ends = Ends { walk_off: true, walk_in: true };
}

/// "Can't make it" in [LatestTimes].
const NO: Seconds = Seconds::MIN;

/// From [Router::latest_times]: guesses at the latest time you can be ready at a station and
/// still reach the target by the deadline.
pub struct LatestTimes {
    target: u32,
    deadline: Seconds,
    board: Vec<Seconds>,
    lines: Vec<(u32, u16, Seconds)>,
}

impl LatestTimes {
    /// The guess for `origin`, with `first_line` as in [Router::earliest_arrival] (only for
    /// a (station, line) pair the scan was asked for). None if it can't make it, or the scan
    /// stopped before finding out.
    pub fn from(&self, tt: &Timetable, origin: u32, first_line: Option<u16>) -> Option<Seconds> {
        if origin == self.target {
            return None;
        }
        let best = match first_line {
            Some(l) => self.lines.iter().find(|x| x.0 == origin && x.1 == l)?.2,
            None => {
                let mut best = self.board[origin as usize];
                for f in &tt.footpaths_from[origin as usize] {
                    let on = if f.to == self.target { self.deadline } else { self.board[f.to as usize] };
                    if on != NO {
                        best = best.max(on - f.seconds);
                    }
                }
                best
            }
        };
        (best != NO).then_some(best)
    }

    /// The guess for boarding a train at `s` itself, walking nowhere first.
    pub fn boarding(&self, s: u32) -> Option<Seconds> {
        let b = self.board[s as usize];
        (s != self.target && b != NO).then_some(b)
    }
}

/// What searches can skip when only trips that reach `target` by `deadline` matter, worked
/// out once for many searches: those to the target itself, and those for a part of a trip on
/// to it (see [Router::earliest_arrival_by]).
pub struct Pruning {
    deadline: Seconds,
    /// [Timetable::least_times_to] the target.
    least: Vec<Seconds>,
    /// Searches starting before this use all the connections.
    from: Seconds,
    /// The connections from `from` on, in order, that could still get you to the target by
    /// the deadline with no waiting at all. A trip's later stops come no sooner, so once one
    /// connection of a trip is left out so is the rest of it, and the trip's state is never
    /// wanted again.
    keep: Vec<u32>,
}

impl Pruning {
    /// For searches starting from `from` on. None when the timetable gives no lower bounds.
    pub fn new(tt: &Timetable, target: u32, from: Seconds, deadline: Seconds) -> Option<Pruning> {
        let least = tt.least_times_to(target)?;
        let conns = &tt.connections;
        let (a, b) = (conns.partition_point(|c| c.departure < from), conns.partition_point(|c| c.departure <= deadline));
        let keep: Vec<u32> = (a as u32..b.max(a) as u32)
            .filter(|&i| {
                let c = &tt.connections[i as usize];
                c.arrival.saturating_add(least[c.to as usize]) <= deadline
            })
            .collect();
        Some(Pruning { deadline, from, least, keep })
    }

    /// The least time from station `s` to the target, riding and walking without waiting.
    pub fn least_time(&self, s: u32) -> Seconds {
        self.least[s as usize]
    }
}

impl Scratch {
    fn new(stations: usize, trips: usize) -> Self {
        Scratch {
            ready: vec![EMPTY; ROUNDS * stations],
            soonest: vec![INF; stations],
            stations: Vec::new(),
            boarded_at: vec![NONE; trips],
            trip_rides: vec![usize::MAX; trips],
            trip_walked: vec![0; trips],
            trips: Vec::new(),
            slot_of: vec![NONE; stations],
        }
    }

    /// Sets the label for station `s` in round `r` if `l` beats it.
    #[inline]
    fn offer(&mut self, s: usize, r: usize, l: Label) {
        let x = &mut self.ready[s * ROUNDS + r];
        if better(&l, x) {
            *x = l;
            if self.soonest[s] == INF {
                self.stations.push(s as u32);
            }
            self.soonest[s] = self.soonest[s].min(l.time);
        }
    }

    fn clear(&mut self) {
        for s in self.stations.drain(..) {
            let s = s as usize;
            self.soonest[s] = INF;
            self.ready[s * ROUNDS..(s + 1) * ROUNDS].fill(EMPTY);
        }
        for t in self.trips.drain(..) {
            let t = t as usize;
            self.boarded_at[t] = NONE;
            self.trip_rides[t] = usize::MAX;
            self.trip_walked[t] = 0;
        }
    }
}

impl<'a> Router<'a> {
    pub fn new(tt: &'a Timetable) -> Self {
        Router { tt, scratch: RefCell::new(Scratch::new(tt.stations.len(), tt.trips.len())) }
    }

    /// Earliest arrival at `target` when you can board at `origin` from `ready_at`, using as
    /// few trains as that arrival allows. With `first_line` set, the first train must be on
    /// that line (and you may not walk off to another station first).
    pub fn earliest_arrival(&self, origin: u32, target: u32, ready_at: Seconds, first_line: Option<u16>) -> Option<Journey> {
        self.earliest_arrival_by(origin, target, ready_at, first_line, INF, None, Ends::ANY)
    }

    /// [Router::earliest_arrival] when only a trip arriving by `deadline` is any use: gives
    /// the same trip if it arrives by then, and otherwise None, sooner. A [Pruning] lets it
    /// skip what can't arrive in time: one for `target` by `deadline`, or for a station the
    /// trip goes on to, by a time it can't reach from `target` sooner than `deadline` allows.
    /// `ends` says whether the trip may start or end with a walk.
    #[allow(clippy::too_many_arguments)]
    pub fn earliest_arrival_by(
        &self,
        origin: u32,
        target: u32,
        ready_at: Seconds,
        first_line: Option<u16>,
        deadline: Seconds,
        pruning: Option<&Pruning>,
        ends: Ends,
    ) -> Option<Journey> {
        // Then a trip to `target` by `deadline` can still go on to arrive in time, so nothing
        // the pruning drops is on it.
        assert!(
            pruning.is_none_or(|p| deadline.saturating_add(p.least[target as usize]) <= p.deadline),
            "pruning for a deadline this search can't meet"
        );
        if origin == target {
            return None;
        }
        let mut slots = [Slot { target, deadline, arrive: [EMPTY; ROUNDS], best: INF, done: false, journey: None }];
        let mut guard = self.scratch.borrow_mut();
        let sc = &mut *guard;
        self.search(sc, &mut slots, origin, ready_at, first_line, pruning, ends);
        sc.clear();
        let [slot] = slots;
        slot.journey
    }

    /// [Router::earliest_arrival_by] to each of `targets` (target, deadline), in one scan. A
    /// search depends on its target only through where it stops, and later trains can't
    /// change the labels its journey is rebuilt from, so each target's journey is taken where
    /// its own search would have stopped, and is the very same journey. Targets must differ.
    pub fn earliest_arrivals_by(
        &self,
        origin: u32,
        targets: &[(u32, Seconds)],
        ready_at: Seconds,
        first_line: Option<u16>,
        pruning: Option<&Pruning>,
        ends: Ends,
    ) -> Vec<Option<Journey>> {
        let mut guard = self.scratch.borrow_mut();
        let sc = &mut *guard;
        let mut slots: Vec<Slot> = Vec::with_capacity(targets.len());
        for &(target, deadline) in targets {
            // Then a trip to `target` by `deadline` can still go on to arrive in time, so
            // nothing the pruning drops is on it.
            assert!(
                pruning.is_none_or(|p| deadline.saturating_add(p.least[target as usize]) <= p.deadline),
                "pruning for a deadline this search can't meet"
            );
            assert!(sc.slot_of[target as usize] == NONE, "the same target twice");
            let done = target == origin;
            if !done {
                sc.slot_of[target as usize] = slots.len() as u32;
            }
            slots.push(Slot { target, deadline, arrive: [EMPTY; ROUNDS], best: INF, done, journey: None });
        }
        if slots.iter().any(|s| !s.done) {
            self.search(sc, &mut slots, origin, ready_at, first_line, pruning, ends);
        }
        for slot in &slots {
            sc.slot_of[slot.target as usize] = NONE;
        }
        sc.clear();
        slots.into_iter().map(|s| s.journey).collect()
    }

    /// Guesses at the latest time you can be ready at each station and still reach `target` by
    /// `deadline`, for times from `not_before` on; see [LatestTimes]. With `origin`, it stops
    /// once the guess for that station (walking off at the start allowed) can't get later.
    /// `lines` are (station, line) pairs to also find the latest for when the first train
    /// from that station must be on that line. One scan backwards in time, so much cheaper
    /// than searching with [Router::earliest_arrival]; but it doesn't count trains or follow
    /// every tie the forward scan does, so callers check what it gives. With `walk_in` false
    /// the trip must ride into the target, as [Ends::walk_in].
    pub fn latest_times(
        &self,
        target: u32,
        deadline: Seconds,
        not_before: Seconds,
        origin: Option<u32>,
        lines: &[(u32, u16)],
        walk_in: bool,
    ) -> LatestTimes {
        let tt = self.tt;
        let n = tt.stations.len();
        // board[s]: latest departure from s that still makes it. alight[s]: latest time you
        // can get off a train at s and still make it: by changing there, by walking on to a
        // train, or by being at (or walking into) the target.
        let mut out = LatestTimes { target, deadline, board: vec![NO; n], lines: lines.iter().map(|&(s, l)| (s, l, NO)).collect() };
        let mut alight = vec![NO; n];
        let mut on_trip = vec![false; tt.trips.len()];
        let mut has_line = vec![false; if lines.is_empty() { 0 } else { n }];
        for &(s, _) in lines {
            has_line[s as usize] = true;
        }
        alight[target as usize] = deadline;
        for f in tt.footpaths_from[target as usize].iter().filter(|f| walk_in && !tt.is_blocked(f.to)) {
            if let Some(secs) = tt.walk_seconds(f.to, target) {
                alight[f.to as usize] = alight[f.to as usize].max(deadline - secs);
            }
        }
        let mut stop = origin.map_or(NO, |o| out.from(tt, o, None).unwrap_or(NO)).max(not_before);
        let conns = &tt.connections;
        let mut i = conns.partition_point(|c| c.departure <= deadline);
        while i > 0 {
            i -= 1;
            let c = conns[i];
            if c.departure < stop {
                break;
            }
            let trip = c.trip as usize;
            if !(on_trip[trip] || (c.can_alight() && c.arrival <= alight[c.to as usize])) {
                continue;
            }
            on_trip[trip] = true;
            let from = c.from as usize;
            if !has_line.is_empty() && has_line[from] {
                for x in out.lines.iter_mut().filter(|x| x.0 == c.from && x.1 == c.line && x.2 == NO) {
                    x.2 = c.departure;
                }
            }
            if c.can_board() && out.board[from] == NO && (Some(c.from) == origin || !tt.is_blocked(c.from)) {
                // Scanning backwards, the first departure that works is the latest.
                out.board[from] = c.departure;
                alight[from] = alight[from].max(c.departure - tt.min_change[from]);
                for f in tt.footpaths_from[from].iter().filter(|f| !tt.is_blocked(f.to)) {
                    if let Some(secs) = tt.walk_seconds(f.to, c.from) {
                        alight[f.to as usize] = alight[f.to as usize].max(c.departure - secs);
                    }
                }
                if let Some(o) = origin {
                    if c.from == o || tt.footpaths_from[o as usize].iter().any(|f| f.to == c.from) {
                        stop = stop.max(out.from(tt, o, None).unwrap_or(NO));
                    }
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn search(
        &self,
        sc: &mut Scratch,
        slots: &mut [Slot],
        origin: u32,
        ready_at: Seconds,
        first_line: Option<u16>,
        pruning: Option<&Pruning>,
        ends: Ends,
    ) {
        SEARCHES.fetch_add(1, Ordering::Relaxed);
        let tt = self.tt;
        let least_times = pruning.map(|p| p.least.as_slice());
        // Pruning by `least_times` to the pruning's target. Every label on the trip returned
        // reaches that target by `cap`: by the pruning's deadline, and once the best arrival
        // here is known, by it plus the least time on. A label that can't is never on the trip
        // returned, and can't displace one that is (it would have to be at least as early, so it
        // could make `cap` too). Nor can a train boarded from it: everything after boarding
        // arrives later still. So such labels are simply not made. With several targets `cap`
        // stays at the pruning's deadline, which holds for them all.
        let mut cap = pruning.map_or(INF, |p| p.deadline);
        let one = slots.len() == 1;
        let on_from_target = least_times.map_or(0, |lt| lt[slots[0].target as usize]);
        // Which slot station `s` is the target of, if any: with one target, without a lookup.
        let t0 = slots[0].target as usize;
        let slot_at = |slot_of: &[u32], s: usize| -> usize {
            if one {
                if s == t0 { 0 } else { usize::MAX }
            } else {
                slot_of[s] as usize
            }
        };
        let hopeless = |time: Seconds, s: usize, cap: Seconds| least_times.is_some_and(|lt| time.saturating_add(lt[s]) > cap);
        let k = MAX_RIDES;
        let o = origin as usize;
        // The soonest any open target's search stops.
        let mut next = slots.iter().filter(|s| !s.done).map(Slot::stop).min().unwrap_or(INF);

        sc.offer(o, 0, Label { time: ready_at, ..EMPTY });
        if first_line.is_none() && ends.walk_off {
            for f in &tt.footpaths_from[o] {
                let t = ready_at + f.seconds;
                let walk = Label { time: t, walked: f.seconds, walk_from: origin, walk_secs: f.seconds, ..EMPTY };
                sc.offer(f.to as usize, 0, walk);
                if let Some(slot) = slots.get_mut(slot_at(&sc.slot_of, f.to as usize)).filter(|_| ends.walk_in) {
                    if better(&walk, &slot.arrive[0]) {
                        slot.arrive[0] = walk;
                        slot.best = slot.best.min(t);
                        next = next.min(slot.stop());
                    }
                }
            }
        }

        let conns = &tt.connections;
        // The connections to look at, in order: all of them, or only those the pruning keeps.
        let keep = pruning.filter(|p| ready_at >= p.from).map(|p| p.keep.as_slice());
        let (mut pos, end) = match keep {
            Some(k) => (k.partition_point(|&i| conns[i as usize].departure < ready_at), k.len()),
            None => (conns.partition_point(|c| c.departure < ready_at), conns.len()),
        };
        while pos < end {
            let i = keep.map_or(pos, |k| k[pos] as usize);
            pos += 1;
            let c = conns[i];
            // A target's search stops at its best arrival, or past its deadline (a train
            // leaving after it can't arrive by it; while the best arrival is by the deadline,
            // that stops it first, so the trip is unchanged).
            if c.departure >= next {
                for slot in slots.iter_mut().filter(|s| !s.done && c.departure >= s.stop()) {
                    slot.done = true;
                    slot.journey = self.rebuild(sc, slot, origin);
                }
                next = slots.iter().filter(|s| !s.done).map(Slot::stop).min().unwrap_or(INF);
                if next == INF && slots.iter().all(|s| s.done) {
                    return;
                }
            }
            let (from, to, trip) = (c.from as usize, c.to as usize, c.trip as usize);
            // A step-free plan doesn't get on at a station marked not step-free (but may start
            // there, and stays on through one).
            if c.can_board() && sc.soonest[from] <= c.departure && (c.from == origin || !tt.is_blocked(c.from)) {
                let line_ok = first_line.is_none() || c.from != origin || Some(c.line) == first_line;
                if line_ok {
                    // Board, or re-board the same train further along if that needs fewer
                    // trains. Among equal trains, board where less walking came before.
                    let rounds = &sc.ready[from * ROUNDS..from * ROUNDS + k];
                    if let Some(r) = rounds.iter().position(|l| l.time <= c.departure) {
                        let walked = rounds[r].walked;
                        let rides = sc.trip_rides[trip];
                        if r + 1 < rides || (r + 1 == rides && walked < sc.trip_walked[trip]) {
                            if rides == usize::MAX {
                                sc.trips.push(trip as u32);
                            }
                            sc.trip_rides[trip] = r + 1;
                            sc.trip_walked[trip] = walked;
                            sc.boarded_at[trip] = i as u32;
                        }
                    }
                }
            }
            // A set-down-only stop can be passed through but not got off at, here or for a change.
            if sc.boarded_at[trip] != NONE && c.can_alight() {
                let q = sc.trip_rides[trip];
                let ride = Label {
                    time: c.arrival,
                    walked: sc.trip_walked[trip],
                    alight: i as u32,
                    board: sc.boarded_at[trip],
                    from_round: (q - 1) as u8,
                    ..EMPTY
                };
                if let Some(slot) = slots.get_mut(slot_at(&sc.slot_of, to)) {
                    if !slot.done && better(&ride, &slot.arrive[q]) {
                        slot.arrive[q] = ride;
                        slot.best = slot.best.min(c.arrival);
                        next = next.min(slot.stop());
                        if one {
                            cap = cap.min(slot.best.saturating_add(on_from_target));
                        }
                    }
                }
                // Nor does it get off at one, unless it's where the trip ends.
                if tt.is_blocked(c.to) {
                    continue;
                }
                // Nothing from here can make it: not the change, nor a walk (its time to the
                // target is at least the walk), nor staying on (later stops come later still).
                if hopeless(c.arrival, to, cap) {
                    continue;
                }
                let after_change = c.arrival + tt.min_change[to];
                if !hopeless(after_change, to, cap) {
                    sc.offer(to, q, Label { time: after_change, ..ride });
                }
                for f in &tt.footpaths_from[to] {
                    let t = c.arrival + f.seconds;
                    let walk = Label { time: t, walked: ride.walked + f.seconds, walk_from: c.to, walk_secs: f.seconds, ..ride };
                    if let Some(slot) = slots.get_mut(slot_at(&sc.slot_of, f.to as usize)).filter(|_| ends.walk_in) {
                        if !slot.done && better(&walk, &slot.arrive[q]) {
                            slot.arrive[q] = walk;
                            slot.best = slot.best.min(t);
                            next = next.min(slot.stop());
                            if one {
                                cap = cap.min(slot.best.saturating_add(on_from_target));
                            }
                        }
                    }
                    if !hopeless(t, f.to as usize, cap) {
                        sc.offer(f.to as usize, q, walk);
                    }
                }
            }
        }
        for slot in slots.iter_mut().filter(|s| !s.done) {
            slot.done = true;
            slot.journey = self.rebuild(sc, slot, origin);
        }
    }

    /// A target's journey from the labels as they stand: from the fewest trains that reach it
    /// at its best arrival. Each step back goes to a lower round, so this ends after at most
    /// MAX_RIDES steps.
    fn rebuild(&self, sc: &Scratch, slot: &Slot, origin: u32) -> Option<Journey> {
        let (tt, best) = (self.tt, slot.best);
        if best == INF || best > slot.deadline {
            return None;
        }
        let conns = &tt.connections;
        let mut label = *slot.arrive.iter().find(|l| l.time == best).expect("best arrival has a round");
        let mut legs = Vec::new();
        let mut at = slot.target;
        loop {
            if label.walk_from != NONE {
                legs.push(Leg::Walk { from: label.walk_from, to: at, start: label.time - label.walk_secs, end: label.time });
                at = label.walk_from;
            }
            if label.alight == NONE {
                break;
            }
            let (ca, cb) = (conns[label.alight as usize], conns[label.board as usize]);
            let stops = tt.trip_connections[ca.trip as usize]
                .iter()
                .filter(|&&ci| ci >= label.board && ci <= label.alight)
                .count() as u32;
            legs.push(Leg::Ride { from: cb.from, to: at, start: cb.departure, end: ca.arrival, trip: ca.trip, stops });
            at = cb.from;
            if at == origin {
                break;
            }
            label = sc.ready[at as usize * ROUNDS + label.from_round as usize];
        }
        legs.reverse();
        Some(Journey { legs })
    }
}
