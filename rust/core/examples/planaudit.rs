//! Looks for plans that make no sense on the real feed, the way the app shows them: the next
//! three trains for random pairs of train stations at busy, quiet and night-network times.
//!
//!   cargo run --release -p trainplanner-core --example planaudit -- <gtfs.zip|feed.cache> [pairs]
//!
//! Each option shown is checked for:
//!  - a walk straight after a walk;
//!  - a station reached twice (a detour: walk to Arden and back);
//!  - a name that doesn't list the changes the trip makes, at the stations it makes them;
//!  - "Fastest" on an option that isn't the quickest on its train;
//!  - a quicker or equal trip on the same train with fewer changes listed below it;
//!  - the same buses and trains shown twice (planned a minute apart);
//!  - a walk to the first train that leaves earlier than it has to.
//!
//! It prints how many of each it found, with the first few in full, and exits 1 if any.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use trainplanner_core::session::{OptionView, Session};
use trainplanner_core::{clock, links, timetable, Feed};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let src = Path::new(args.first().expect("give a gtfs.zip or feed.cache"));
    let pairs: usize = args.get(1).map(|p| p.parse().expect("pairs")).unwrap_or(150);
    let feed = if src.extension().is_some_and(|e| e == "zip") { Feed::read_zip_file(src) } else { Feed::load_cache(src) }
        .expect("read feed");
    let feed = Arc::new(feed);
    let (first, last) = feed.date_range().expect("the feed has dates");
    // A Friday, the Saturday after it (night network early on) and the Sunday, in the feed.
    let mut friday = first;
    while friday.weekday() != 4 && friday < last {
        friday = friday.add_days(1);
    }
    let days = [(friday, "Fri"), (friday.add_days(1), "Sat"), (friday.add_days(2), "Sun")];
    let tt = timetable::build(&feed, friday, &links::defaults()).timetable;
    let mut names: Vec<String> = (0..tt.stations.len() as u32)
        .filter(|&s| tt.is_train_station(s) && tt.station_by_name(&tt.station(s).name) == Some(s))
        .map(|s| tt.station(s).name.clone())
        .collect();
    names.sort();
    names.dedup();
    println!("{} train stations; days {friday} to {}", names.len(), friday.add_days(2));

    let mut s = Session::default();
    s.set_feed(feed.clone());
    // A small fixed random walk over pairs, the same every run.
    let mut seed: u64 = 0x5EED_1234;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as usize) % n
    };
    let mut found: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    let mut plans = 0;
    let mut options = 0;
    let started = Instant::now();
    let mut slowest = (0u128, String::new());
    let mut short = 0;
    let fixed = [("Westall", "Upfield"), ("Flinders Street", "Upfield"), ("Pakenham", "Sunbury"), ("Frankston", "Craigieburn")];
    for k in 0..pairs + fixed.len() {
        let (a, b) = match fixed.get(k) {
            Some(&(a, b)) => (a.to_string(), b.to_string()),
            None => {
                let a = names[next(names.len())].clone();
                let mut b = names[next(names.len())].clone();
                while b == a {
                    b = names[next(names.len())].clone();
                }
                (a, b)
            }
        };
        for &(day, dname) in &days {
            for (time, arrive_by) in [(3600 + 50 * 60, false), (8 * 3600, false), (17 * 3600 + 40 * 60, false), (18 * 3600 + 30 * 60, true)] {
                if dname != "Sat" && time < 5 * 3600 {
                    continue;
                }
                let t0 = Instant::now();
                let Ok(rows) = s.plan_trains(day, &a, &b, time, arrive_by, 3) else { continue };
                let ms = t0.elapsed().as_millis();
                let what = format!("{a} to {b}, {} {} {dname} {day}", if arrive_by { "arrive by" } else { "leave after" }, clock(time));
                if ms > slowest.0 {
                    slowest = (ms, what.clone());
                }
                plans += 1;
                options += rows.iter().filter(|r| r.has_journey).count();
                // Trains offered: distinct first rides among the options shown.
                let mut firsts: Vec<&String> = rows.iter().filter_map(|r| r.trip_ids.first()).collect();
                firsts.sort();
                firsts.dedup();
                short += usize::from(firsts.len() < 3);
                check(&rows, &what, &mut found);
            }
        }
    }
    println!("{short} plans offer fewer than 3 different trains (not counted as a problem)");
    println!(
        "{plans} plans, {options} options in {:.1}s; slowest {} ms ({})",
        started.elapsed().as_secs_f64(),
        slowest.0,
        slowest.1
    );
    let mut any = false;
    for (kind, list) in &found {
        any = true;
        println!("\n## {kind}: {}", list.len());
        for e in list.iter().take(6) {
            println!("{e}");
        }
    }
    if !any {
        println!("Nothing found.");
    }
    std::process::exit(i32::from(any));
}

fn show(r: &OptionView) -> String {
    let mut s = format!(
        "  [{}{}] {} -> {}, {} changes\n",
        r.label,
        if r.fastest && r.others > 0 { ", Fastest" } else { "" },
        clock(r.depart_at),
        clock(r.arrive_at),
        r.changes
    );
    for l in &r.legs {
        if l.kind == "walk" {
            s += &format!("    {} walk {} -> {} ({} min)\n", clock(l.start), l.from, l.to, (l.end - l.start) / 60);
        } else {
            s += &format!("    {} {} {} -> {} {}\n", clock(l.start), l.what, l.from, l.to, clock(l.end));
        }
    }
    s
}

/// The name the planner gives a trip that changes at `changes` (got off at, boarded at,
/// walked between).
fn expected_label(changes: &[(String, String, bool)]) -> String {
    if changes.is_empty() {
        return "Direct, no change".into();
    }
    changes
        .iter()
        .enumerate()
        .map(|(i, (a, b, walked))| {
            let mut p = format!("{} at {a}", if i == 0 { "Change" } else { "change" });
            if a != b {
                p += &format!(", walk to {b}");
            } else if *walked {
                p += ", walk to the other stop";
            }
            p
        })
        .collect::<Vec<_>>()
        .join(", then ")
}

/// The label with any ", Frankston train" style line after a change taken out.
fn without_lines(label: &str) -> String {
    label
        .split(", then ")
        .map(|part| part.split(", ").filter(|w| w.starts_with("Change at") || w.starts_with("change at") || w.starts_with("walk to")).collect::<Vec<_>>().join(", "))
        .collect::<Vec<_>>()
        .join(", then ")
}

fn check(rows: &[OptionView], what: &str, found: &mut BTreeMap<&'static str, Vec<String>>) {
    let mut add = |kind: &'static str, r: &OptionView, extra: &str| {
        found.entry(kind).or_default().push(format!("- {what}{extra}\n{}", show(r)));
    };
    for r in rows.iter().filter(|r| r.has_journey) {
        if r.legs.windows(2).any(|w| w[0].kind == "walk" && w[1].kind == "walk") {
            add("walk after a walk", r, "");
        }
        let mut seen = vec![r.legs[0].from.clone()];
        // A walk to the other stop with the same name (across the road) is no detour.
        if r.legs.iter().filter(|l| !(l.kind == "walk" && l.from == l.to)).any(|l| {
            let again = seen.contains(&l.to);
            seen.push(l.to.clone());
            again
        }) {
            add("station reached twice", r, "");
        }
        let rides: Vec<usize> = (0..r.legs.len()).filter(|&i| r.legs[i].kind != "walk").collect();
        let changes: Vec<(String, String, bool)> =
            rides.windows(2).map(|w| (r.legs[w[0]].to.clone(), r.legs[w[1]].from.clone(), w[1] > w[0] + 1)).collect();
        let want = expected_label(&changes);
        if without_lines(&r.label) != want && r.label != want {
            add("name doesn't match the changes", r, &format!(" (expected \"{want}\")"));
        }
    }
    let shown: Vec<&OptionView> = rows.iter().filter(|r| r.has_journey && !r.trip_ids.is_empty()).collect();
    for (i, a) in shown.iter().enumerate() {
        if shown[i + 1..].iter().any(|b| b.trip_ids == a.trip_ids) {
            add("the same trains shown twice", a, "");
        }
    }
    for r in rows.iter().filter(|r| r.has_journey && r.legs.len() > 1) {
        if r.legs[0].kind == "walk" && r.legs[1].kind != "walk" && r.legs[0].end < r.legs[1].start {
            add("walks to the first train earlier than it has to", r, "");
        }
    }
    // Per train: the first option is the quickest, and nothing below it is as quick with
    // fewer changes.
    let mut trains: BTreeMap<usize, Vec<&OptionView>> = BTreeMap::new();
    for r in rows.iter().filter(|r| r.has_journey) {
        trains.entry(r.train).or_default().push(r);
    }
    for g in trains.values() {
        let top = g[0];
        let ch = |r: &OptionView| r.changes.parse::<i32>().unwrap_or(0);
        if g.iter().any(|r| r.arrive_at < top.arrive_at) {
            add("Fastest isn't the quickest on its train", top, "");
        }
        if let Some(r) = g[1..].iter().find(|r| r.arrive_at <= top.arrive_at && ch(r) < ch(top)) {
            add("a trip as quick with fewer changes is listed below the top one", r, &format!(" (top: {})", top.label));
        }
        if g.iter().filter(|r| r.fastest).count() != 1 || !top.fastest {
            add("not exactly one Fastest on a train", top, "");
        }
    }
}
