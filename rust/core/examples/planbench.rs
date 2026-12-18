//! Planner speed benchmark on the real feed: a fixed set of journeys (leave-after
//! comparisons, arrive-by comparisons and pinned changes), timed, plus a digest of every
//! result so a faster planner can be checked to give exactly the same answers.
//!
//!   cargo run --release -p trainplanner-core --example planbench -- <gtfs.zip|feed.cache> [reps] [--dump out.txt]
//!
//! Only planning is timed: reading the feed and building the day's timetable are not.
//! The time reported is the median of `reps` runs (default 5) of the whole set.

use std::path::Path;
use std::time::Instant;
use trainplanner_core::planner::{Planner, REASONABLE_EXTRA_MINUTES};
use trainplanner_core::{links, timetable, Date, Feed, Interchange};

/// Tuesday in the feed's normal week.
const DATE: &str = "2026-12-15";

/// Origin, destination: each is planned leaving after 07:30, 12:00 and 17:45, and
/// arriving by 09:00 and 18:30.
const PAIRS: &[(&str, &str)] = &[
    ("Flinders Street", "Frankston"),
    ("Lilydale", "Werribee"),
    ("Sunbury", "Pakenham"),
    ("Upfield", "Sandringham"),
    ("Belgrave", "Craigieburn"),
    ("Hurstbridge", "Williamstown"),
    ("Mernda", "Cranbourne"),
    ("Glen Waverley", "Alamein"),
    ("Box Hill", "Footscray"),
    ("Broadmeadows", "Dandenong"),
    ("Stony Point", "Mernda"),
    ("Camberwell", "Sunshine"),
    ("Werribee", "Ringwood"),
    ("Southern Cross", "Hurstbridge"),
];

/// Origin, destination, leave after, pinned changes in the CLI's --via form.
const PINNED: &[(&str, &str, &str, &str)] = &[
    ("Flinders Street", "Upfield", "08:00", "Caulfield:Frankston;Town Hall>Flinders Street"),
    ("Sandringham", "Upfield", "08:00", "Caulfield:Frankston"),
    ("Pakenham", "Upfield", "17:30", "Town Hall>Flinders Street"),
    ("Lilydale", "Werribee", "07:45", "Richmond;Southern Cross"),
    ("Frankston", "Craigieburn", "12:10", "Richmond;North Melbourne"),
    ("Glen Waverley", "Sunbury", "16:50", "Richmond;Footscray"),
    ("Belgrave", "Hurstbridge", "08:20", "Ringwood;Parliament"),
    ("Mernda", "Werribee", "07:10", "Flinders Street;Southern Cross"),
];

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let dump = args.iter().position(|a| a == "--dump").map(|i| {
        let f = args.remove(i + 1);
        args.remove(i);
        f
    });
    let src = Path::new(args.first().expect("give a gtfs.zip or feed.cache"));
    let reps: usize = args.get(1).map(|r| r.parse().expect("reps")).unwrap_or(5);
    let feed = if src.extension().is_some_and(|e| e == "zip") { Feed::read_zip_file(src) } else { Feed::load_cache(src) }
        .expect("read feed");
    let build = timetable::build(&feed, Date::parse_iso(DATE).unwrap(), &links::defaults());
    let tt = &build.timetable;
    let find = |n: &str| tt.station_by_name(n).unwrap_or_else(|| panic!("no station {n}"));
    let hm = |s: &str| trainplanner_core::parse_clock(s).unwrap();
    let pinned: Vec<(u32, u32, i32, Vec<Interchange>)> = PINNED
        .iter()
        .map(|&(a, b, t, spec)| {
            let ics = spec
                .split(';')
                .map(|part| {
                    let (stations, line) = match part.split_once(':') {
                        Some((s, l)) => (s, Some(l)),
                        None => (part, None),
                    };
                    let (x, y) = stations.split_once('>').unwrap_or((stations, stations));
                    let board_line = line.map(|l| tt.line_id(l).unwrap_or_else(|| panic!("no line {l}")));
                    Interchange { alight: find(x), board: find(y), board_line }
                })
                .collect();
            (find(a), find(b), hm(t), ics)
        })
        .collect();
    let pairs: Vec<(u32, u32)> = PAIRS.iter().map(|&(a, b)| (find(a), find(b))).collect();

    // Seconds spent on leave-after, arrive-by and pinned plans.
    let run = |out: &mut String, kinds: &mut [f64; 3]| {
        // A new planner for each plan, as the app makes one per plan.
        for &(a, b) in &pairs {
            for t in ["07:30", "12:00", "17:45"] {
                let t0 = Instant::now();
                *out += &format!("{a}>{b} after {t}: {:?}\n", Planner::new(tt).compare(a, b, hm(t), None, REASONABLE_EXTRA_MINUTES));
                kinds[0] += t0.elapsed().as_secs_f64();
            }
            for t in ["09:00", "18:30"] {
                let t0 = Instant::now();
                *out += &format!("{a}>{b} by {t}: {:?}\n", Planner::new(tt).compare_arrive_by(a, b, hm(t), None, REASONABLE_EXTRA_MINUTES));
                kinds[1] += t0.elapsed().as_secs_f64();
            }
        }
        for (a, b, t, ics) in &pinned {
            let t0 = Instant::now();
            *out += &format!("{a}>{b} via {ics:?}: {:?}\n", Planner::new(tt).via(*a, *b, *t, ics));
            kinds[2] += t0.elapsed().as_secs_f64();
        }
    };

    let mut times = Vec::new();
    let mut first = String::new();
    let mut kinds = [0.0; 3];
    for i in 0..reps {
        let mut out = String::new();
        let t0 = Instant::now();
        run(&mut out, &mut kinds);
        times.push(t0.elapsed().as_secs_f64());
        if i == 0 {
            first = out;
        } else {
            assert_eq!(out, first, "runs differ");
        }
    }
    times.sort_by(f64::total_cmp);
    // FNV-1a over the full results.
    let digest = first.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let journeys = pairs.len() * 5 + pinned.len();
    println!(
        "{journeys} plans on {DATE}: median {:.3}s of {reps} (min {:.3}s, max {:.3}s); results digest {digest:016x}",
        times[times.len() / 2],
        times[0],
        times[times.len() - 1]
    );
    println!(
        "Average per run: leave-after {:.3}s, arrive-by {:.3}s, pinned {:.3}s",
        kinds[0] / reps as f64,
        kinds[1] / reps as f64,
        kinds[2] / reps as f64
    );
    if let Some(f) = dump {
        std::fs::write(&f, &first).expect("write dump");
        println!("Wrote results to {f}");
    }
}
