//! Checks the router against a slow but simple reference search on random trips.
//!
//!   cargo run --release -p trainplanner-core --example routercheck -- google_transit.zip 2026-12-14 2026-12-20
//!
//! For each day it plans 4000 random trips (some with a pinned first line) and reports any
//! whose arrival time differs from the reference, any journey whose legs don't chain, and
//! how often a route passes through a station twice. Run it after changing the router.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use trainplanner_core::date::Date;
use trainplanner_core::gtfs::Feed;
use trainplanner_core::router::Router;
use trainplanner_core::timetable::{self, Journey, Timetable};

const INF: i32 = i32::MAX;

/// A route that passes through the same station twice (got off, then came back).
fn revisits(j: &Journey) -> bool {
    let mut seen = vec![j.legs[0].from()];
    j.legs.iter().any(|l| {
        let dup = seen.contains(&l.to());
        seen.push(l.to());
        dup
    })
}

/// Dijkstra on "ready to board" time. From each station, ride every later train to every
/// later stop. Only the earliest boarding point of each trip is ridden.
fn reference(
    tt: &Timetable,
    from_idx: &[Vec<u32>],
    pos: &[u32],
    o: u32,
    tg: u32,
    ready_at: i32,
    line: Option<u16>,
) -> i32 {
    let n = tt.stations.len();
    let mut ready = vec![INF; n];
    let mut done = vec![false; n];
    let mut first_pos = vec![u32::MAX; tt.trips.len()];
    let mut best = INF;
    let mut heap = BinaryHeap::new();
    ready[o as usize] = ready_at;
    heap.push(Reverse((ready_at, o)));
    if line.is_none() {
        for f in &tt.footpaths_from[o as usize] {
            let t = ready_at + f.seconds;
            if f.to == tg {
                best = best.min(t);
            }
            if t < ready[f.to as usize] {
                ready[f.to as usize] = t;
                heap.push(Reverse((t, f.to)));
            }
        }
    }
    while let Some(Reverse((t, s))) = heap.pop() {
        if done[s as usize] || t > ready[s as usize] {
            continue;
        }
        done[s as usize] = true;
        if t >= best {
            break;
        }
        for &ci in &from_idx[s as usize] {
            let c = tt.connections[ci as usize];
            if c.departure < t || c.departure >= best {
                continue;
            }
            if s == o && line.is_some() && Some(c.line) != line {
                continue;
            }
            let p = pos[ci as usize];
            let stop_at = first_pos[c.trip as usize];
            if p >= stop_at {
                continue;
            }
            first_pos[c.trip as usize] = p;
            let seq = &tt.trip_connections[c.trip as usize];
            for &cj in &seq[p as usize..(stop_at as usize).min(seq.len())] {
                let d = tt.connections[cj as usize];
                if d.to == tg {
                    best = best.min(d.arrival);
                }
                let r = d.arrival + tt.min_change[d.to as usize];
                if r < ready[d.to as usize] {
                    ready[d.to as usize] = r;
                    heap.push(Reverse((r, d.to)));
                }
                for f in &tt.footpaths_from[d.to as usize] {
                    let w = d.arrival + f.seconds;
                    if f.to == tg {
                        best = best.min(w);
                    }
                    if w < ready[f.to as usize] {
                        ready[f.to as usize] = w;
                        heap.push(Reverse((w, f.to)));
                    }
                }
            }
        }
    }
    best
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let feed = Feed::read_zip_file(std::path::Path::new(&args[1])).expect("feed");
    let links = trainplanner_core::links::defaults();
    let mut seed: u64 = 12345;
    let mut rnd = |m: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % m
    };
    let (mut total, mut wrong, mut invalid, mut loops, mut loops_unpinned) = (0, 0, 0, 0, 0);
    for day in &args[2..] {
        let tt = timetable::build(&feed, Date::parse_iso(day).unwrap(), &links).timetable;
        let mut from_idx = vec![Vec::new(); tt.stations.len()];
        for (i, c) in tt.connections.iter().enumerate() {
            from_idx[c.from as usize].push(i as u32);
        }
        let mut pos = vec![0u32; tt.connections.len()];
        for seq in &tt.trip_connections {
            for (p, &ci) in seq.iter().enumerate() {
                pos[ci as usize] = p as u32;
            }
        }
        let n = tt.stations.len() as u64;
        let router = Router::new(&tt);
        for _ in 0..4000 {
            let (o, d) = (rnd(n) as u32, rnd(n) as u32);
            let t = (4 * 3600 + rnd(21 * 3600)) as i32;
            let line = if rnd(5) == 0 { tt.lines_at(o).first().copied() } else { None };
            if o == d {
                continue;
            }
            total += 1;
            let want = reference(&tt, &from_idx, &pos, o, d, t, line);
            let got = router.earliest_arrival(o, d, t, line);
            let got_t = got.as_ref().map_or(INF, |j| j.legs.last().unwrap().end());
            if got_t != want {
                wrong += 1;
                if wrong <= 3 {
                    eprintln!("{day} {o}->{d} at {t} line {line:?}: reference {want}, router {got_t}");
                }
            }
            if let Some(j) = &got {
                // Legs must chain: each starts at or after the previous one ends, at the same station.
                let ok = j.legs.windows(2).all(|w| w[1].start() >= w[0].end() && w[1].from() == w[0].to())
                    && j.legs[0].from() == o
                    && j.legs.last().unwrap().to() == d
                    && j.legs[0].start() >= t;
                if !ok {
                    invalid += 1;
                    if invalid <= 3 {
                        eprintln!("INVALID {day} {o}->{d}:\n{}", j.describe(&tt));
                    }
                }
            }
            if let Some(j) = &got {
                if revisits(j) {
                    loops += 1;
                    if line.is_none() {
                        loops_unpinned += 1;
                        eprintln!("REVISIT WITHOUT A PINNED LINE {day} {o}->{d}:\n{}", j.describe(&tt));
                    }
                }
            }
        }
    }
    println!("{total} trips: {wrong} differ from the reference, {invalid} invalid journeys");
    println!("{loops} pass a station twice ({loops_unpinned} without a pinned first line)");
}
