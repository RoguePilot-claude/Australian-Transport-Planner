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
        let n = tt.stations.len();
        let k = MAX_RIDES;
        // ready[r * n + s]: earliest time you can board at s having ridden exactly r trains.
        let mut ready = vec![EMPTY; (k + 1) * n];
        // arrive[r]: earliest arrival at the target with exactly r trains.
        let mut arrive = vec![EMPTY; k + 1];
        let mut boarded_at = vec![NONE; tt.trips.len()];
        // Trains ridden, this one included, and walking done, when the trip was boarded.
        let mut trip_rides = vec![usize::MAX; tt.trips.len()];
        let mut trip_walked = vec![0; tt.trips.len()];
        let (o, tg) = (origin as usize, target as usize);
        let mut best = INF;

        ready[o].time = ready_at;
        if first_line.is_none() {
            for f in &tt.footpaths_from[o] {
                let t = ready_at + f.seconds;
                let walk = Label { time: t, walked: f.seconds, walk_from: origin, walk_secs: f.seconds, ..EMPTY };
                if better(&walk, &ready[f.to as usize]) {
                    ready[f.to as usize] = walk;
                }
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
                if let Some(r) = (0..k).find(|&r| ready[r * n + from].time <= c.departure) {
                    let walked = ready[r * n + from].walked;
                    if r + 1 < trip_rides[trip] || (r + 1 == trip_rides[trip] && walked < trip_walked[trip]) {
                        trip_rides[trip] = r + 1;
                        trip_walked[trip] = walked;
                        boarded_at[trip] = i as u32;
                    }
                }
            }
            if boarded_at[trip] != NONE {
                let q = trip_rides[trip];
                let ride = Label {
                    time: c.arrival,
                    walked: trip_walked[trip],
                    alight: i as u32,
                    board: boarded_at[trip],
                    from_round: (q - 1) as u8,
                    ..EMPTY
                };
                if to == tg && better(&ride, &arrive[q]) {
                    arrive[q] = ride;
                    best = best.min(c.arrival);
                }
                let x = q * n + to;
                let after_change = Label { time: c.arrival + tt.min_change[to], ..ride };
                if better(&after_change, &ready[x]) {
                    ready[x] = after_change;
                }
                for f in &tt.footpaths_from[to] {
                    let t = c.arrival + f.seconds;
                    let walk = Label { time: t, walked: ride.walked + f.seconds, walk_from: c.to, walk_secs: f.seconds, ..ride };
                    let y = q * n + f.to as usize;
                    if better(&walk, &ready[y]) {
                        ready[y] = walk;
                    }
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
        let mut at = target;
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
            label = ready[label.from_round as usize * n + at as usize];
        }
        legs.reverse();
        Some(Journey { legs })
    }
}
