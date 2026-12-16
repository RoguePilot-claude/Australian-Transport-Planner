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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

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
}

impl<'a> Router<'a> {
    pub fn new(tt: &'a Timetable) -> Self {
        Router { tt }
    }

    /// Earliest arrival at `target` when you can board at `origin` from `ready_at`, using as
    /// few trains as that arrival allows. With `first_line` set, the first train must be on
    /// that line (and you may not walk off to another station first).
    pub fn earliest_arrival(&self, origin: u32, target: u32, ready_at: Seconds, first_line: Option<u16>) -> Option<Journey> {
        if origin == target {
            return None;
        }
        SEARCHES.fetch_add(1, Ordering::Relaxed);
        let tt = self.tt;
        // Working memory is kept between searches: a plan runs dozens of them, and clearing
        // memory for every station and trip of the day, each time, was much of their cost.
        let mut w = Scratch::take(tt.stations.len(), tt.trips.len());
        let journey = self.scan(&mut w, origin, target, ready_at, first_line);
        w.clear();
        Scratch::give_back(w);
        journey
    }

    fn scan(&self, w: &mut Scratch, origin: u32, target: u32, ready_at: Seconds, first_line: Option<u16>) -> Option<Journey> {
        let tt = self.tt;
        let k = MAX_RIDES;
        // w.ready[at(r, s)]: earliest time you can board at s having ridden exactly r trains.
        // arrive[r]: earliest arrival at the target with exactly r trains.
        let mut arrive = [EMPTY; MAX_RIDES + 1];
        let (o, tg) = (origin as usize, target as usize);
        let mut best = INF;

        w.set(at(0, o), Label { time: ready_at, ..EMPTY });
        if first_line.is_none() {
            for f in &tt.footpaths_from[o] {
                let t = ready_at + f.seconds;
                let walk = Label { time: t, walked: f.seconds, walk_from: origin, walk_secs: f.seconds, ..EMPTY };
                w.offer(at(0, f.to as usize), walk);
                if f.to == target && better(&walk, &arrive[0]) {
                    arrive[0] = walk;
                    best = best.min(t);
                }
            }
        }

        let conns = &tt.connections;
        let mut i = conns.partition_point(|c| c.departure < ready_at);
        while i < conns.len() {
            let c = conns[i];
            if c.departure >= best {
                break;
            }
            let (from, to, trip) = (c.from as usize, c.to as usize, c.trip as usize);
            let line_ok = first_line.is_none() || c.from != origin || Some(c.line) == first_line;
            if line_ok {
                // Board, or re-board the same train further along if that needs fewer trains.
                // Among equal trains, board where less walking came before.
                let here = &w.ready[at(0, from)..at(0, from) + k];
                if let Some(r) = here.iter().position(|l| l.time <= c.departure) {
                    let walked = here[r].walked;
                    let rides = w.trip_rides[trip];
                    if r + 1 < rides || (r + 1 == rides && walked < w.trip_walked[trip]) {
                        if rides == usize::MAX {
                            w.trips_touched.push(trip as u32);
                        }
                        w.trip_rides[trip] = r + 1;
                        w.trip_walked[trip] = walked;
                        w.boarded_at[trip] = i as u32;
                    }
                }
            }
            if w.boarded_at[trip] != NONE {
                let q = w.trip_rides[trip];
                let ride = Label {
                    time: c.arrival,
                    walked: w.trip_walked[trip],
                    alight: i as u32,
                    board: w.boarded_at[trip],
                    from_round: (q - 1) as u8,
                    ..EMPTY
                };
                if to == tg && better(&ride, &arrive[q]) {
                    arrive[q] = ride;
                    best = best.min(c.arrival);
                }
                w.offer(at(q, to), Label { time: c.arrival + tt.min_change[to], ..ride });
                for f in &tt.footpaths_from[to] {
                    let t = c.arrival + f.seconds;
                    let walk = Label { time: t, walked: ride.walked + f.seconds, walk_from: c.to, walk_secs: f.seconds, ..ride };
                    w.offer(at(q, f.to as usize), walk);
                    if f.to == target && better(&walk, &arrive[q]) {
                        arrive[q] = walk;
                        best = best.min(t);
                    }
                }
            }
            i += 1;
        }
        if best == INF {
            return None;
        }

        // Rebuild from the fewest trains that reach the target at `best`. Each step back goes
        // to a lower round, so this ends after at most MAX_RIDES steps.
        let mut label = *arrive.iter().find(|l| l.time == best).expect("best arrival has a round");
        let mut legs = Vec::new();
        let mut at_station = target;
        loop {
            if label.walk_from != NONE {
                legs.push(Leg::Walk { from: label.walk_from, to: at_station, start: label.time - label.walk_secs, end: label.time });
                at_station = label.walk_from;
            }
            if label.alight == NONE {
                break;
            }
            let (ca, cb) = (conns[label.alight as usize], conns[label.board as usize]);
            let stops = tt.trip_connections[ca.trip as usize]
                .iter()
                .filter(|&&ci| ci >= label.board && ci <= label.alight)
                .count() as u32;
            legs.push(Leg::Ride { from: cb.from, to: at_station, start: cb.departure, end: ca.arrival, trip: ca.trip, stops });
            at_station = cb.from;
            if at_station == origin {
                break;
            }
            label = w.ready[at(label.from_round as usize, at_station as usize)];
        }
        legs.reverse();
        Some(Journey { legs })
    }
}

/// Labels per station are kept together, one per round, so checking whether a station can
/// be boarded from reads one stretch of memory.
const ROUNDS: usize = MAX_RIDES + 1;

fn at(round: usize, station: usize) -> usize {
    station * ROUNDS + round
}

/// A search's working memory, all at its empty state between searches: each search puts back
/// only what it changed.
struct Scratch {
    ready: Vec<Label>,
    touched: Vec<u32>,
    boarded_at: Vec<u32>,
    /// Trains ridden, this one included, and walking done, when the trip was boarded.
    trip_rides: Vec<usize>,
    trip_walked: Vec<Seconds>,
    trips_touched: Vec<u32>,
}

static POOL: Mutex<Vec<Scratch>> = Mutex::new(Vec::new());

impl Scratch {
    /// One from the pool (searches run side by side, each needs its own), sized for a
    /// timetable with `stations` and `trips`.
    fn take(stations: usize, trips: usize) -> Scratch {
        let mut w = POOL.lock().ok().and_then(|mut p| p.pop()).unwrap_or(Scratch {
            ready: Vec::new(),
            touched: Vec::new(),
            boarded_at: Vec::new(),
            trip_rides: Vec::new(),
            trip_walked: Vec::new(),
            trips_touched: Vec::new(),
        });
        if w.ready.len() < stations * ROUNDS {
            w.ready.resize(stations * ROUNDS, EMPTY);
        }
        if w.trip_rides.len() < trips {
            w.boarded_at.resize(trips, NONE);
            w.trip_rides.resize(trips, usize::MAX);
            w.trip_walked.resize(trips, 0);
        }
        w
    }

    fn give_back(w: Scratch) {
        if let Ok(mut p) = POOL.lock() {
            // As many as searches ever ran at once; more would only hold memory.
            if p.len() < 16 {
                p.push(w);
            }
        }
    }

    fn set(&mut self, x: usize, l: Label) {
        if self.ready[x].time == INF {
            self.touched.push(x as u32);
        }
        self.ready[x] = l;
    }

    /// Keeps `l` at `x` if it beats what's there.
    fn offer(&mut self, x: usize, l: Label) {
        if better(&l, &self.ready[x]) {
            if self.ready[x].time == INF {
                self.touched.push(x as u32);
            }
            self.ready[x] = l;
        }
    }

    fn clear(&mut self) {
        for &x in &self.touched {
            self.ready[x as usize] = EMPTY;
        }
        self.touched.clear();
        for &t in &self.trips_touched {
            let t = t as usize;
            self.boarded_at[t] = NONE;
            self.trip_rides[t] = usize::MAX;
            self.trip_walked[t] = 0;
        }
        self.trips_touched.clear();
    }
}
