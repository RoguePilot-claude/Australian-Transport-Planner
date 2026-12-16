//! Desktop check of the Rust planner against the real timetable, no phone needed.
//!
//!   trainplanner <gtfs.zip|feed.cache> <from> <to> [HH:MM] [YYYY-MM-DD]
//!       [--via 'Caulfield:Frankston;Town Hall>Flinders Street'] [--links walking_links.txt]
//!       [--save-cache feed.cache] [--map journey.geojson]

use std::path::Path;
use std::process::exit;
use std::time::Instant;
use trainplanner_core::map::{journey_map, LatLon, TrackShapes};
use trainplanner_core::planner::label_all;
use trainplanner_core::{clock, links, parse_clock, timetable, Date, Feed, Interchange, Planner, RouteOption};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut option = |name: &str| -> Option<String> {
        let i = args.iter().position(|a| a == name)?;
        if i + 1 >= args.len() {
            return None;
        }
        let v = args.remove(i + 1);
        args.remove(i);
        Some(v)
    };
    let via = option("--via");
    let links_file = option("--links");
    let save_cache = option("--save-cache");
    let map_file = option("--map");
    let bench = args.iter().position(|a| a == "--bench").map(|i| args.remove(i)).is_some();
    if args.len() < 3 {
        eprintln!("Usage: <gtfs.zip|feed.cache> <from> <to> [HH:MM] [YYYY-MM-DD] [--via 'Station:Line;A>B'] [--links file] [--save-cache file] [--map out.geojson]");
        exit(2);
    }
    let time = args.get(3).map(|t| parse_clock(t).unwrap_or_else(|| die(&format!("Bad time {t}")))).unwrap_or(8 * 3600);
    let date = args
        .get(4)
        .map(|d| Date::parse_iso(d).unwrap_or_else(|| die(&format!("Bad date {d}"))))
        .unwrap_or_else(|| die("Give a date, YYYY-MM-DD"));
    let links = match links_file {
        Some(f) => links::parse(&std::fs::read_to_string(f).unwrap_or_else(|e| die(&e.to_string()))),
        None => links::defaults(),
    };

    let started = Instant::now();
    let src = Path::new(&args[0]);
    let feed = if src.extension().is_some_and(|e| e == "zip") { Feed::read_zip_file(src) } else { Feed::load_cache(src) }
        .unwrap_or_else(|e| die(&e.to_string()));
    println!(
        "Read {} stops, {} trips, {} stop times in {:.1}s",
        feed.stops.len(),
        feed.trips.len(),
        feed.stop_time_count(),
        started.elapsed().as_secs_f64()
    );
    if let Some(c) = save_cache {
        feed.save_cache(Path::new(&c)).unwrap_or_else(|e| die(&e.to_string()));
        println!("Saved cache to {c}");
    }

    if bench {
        run_bench(feed, date, time);
        return;
    }

    let t0 = Instant::now();
    let build = timetable::build(&feed, date, &links);
    let tt = &build.timetable;
    for w in &build.warnings {
        println!("Warning: {w}");
    }
    println!(
        "{date}: {} trips, {} connections, {} stations (built in {} ms)",
        tt.trips.len(),
        tt.connections.len(),
        tt.stations.len(),
        t0.elapsed().as_millis()
    );

    let find = |name: &str| -> u32 {
        tt.station_by_name(name).unwrap_or_else(|| {
            let close: Vec<_> =
                tt.stations.iter().filter(|s| s.name.to_lowercase().contains(&name.to_lowercase())).map(|s| s.name.as_str()).take(10).collect();
            die(&format!("No station called \"{name}\". Close matches: {close:?}"))
        })
    };
    let from = find(&args[1]);
    let to = find(&args[2]);
    let planner = Planner::new(tt);
    let t1 = Instant::now();
    let rows: Vec<RouteOption> = match via {
        None => planner.compare(from, to, time, None, trainplanner_core::planner::REASONABLE_EXTRA_MINUTES),
        Some(spec) => {
            let pinned: Vec<Interchange> = spec
                .split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|part| {
                    let (stations, line) = match part.split_once(':') {
                        Some((s, l)) => (s, Some(l.trim())),
                        None => (part, None),
                    };
                    let (a, b) = stations.split_once('>').unwrap_or((stations, stations));
                    let board_line = line.filter(|l| !l.is_empty()).map(|l| tt.line_id(l).unwrap_or_else(|| die(&format!("No line called {l}"))));
                    Interchange { alight: find(a.trim()), board: find(b.trim()), board_line }
                })
                .collect();
            vec![
                RouteOption { label: "Fastest".into(), interchanges: vec![], journey: planner.fastest(from, to, time), fastest: true },
                RouteOption {
                    label: label_all(&pinned, tt),
                    journey: planner.via(from, to, time, &pinned),
                    interchanges: pinned,
                    fastest: false,
                },
            ]
        }
    };
    let planned_ms = t1.elapsed().as_millis();
    println!("\n{} to {}, leaving after {} on {date}\n", tt.station(from).name, tt.station(to).name, clock(time));
    for r in &rows {
        println!("== {}{}", r.label, if r.fastest && r.label != "Fastest" { "  (fastest)" } else { "" });
        match &r.journey {
            None => println!("   no service"),
            Some(j) => println!("{}", j.describe(tt).lines().map(|l| format!("   {l}")).collect::<Vec<_>>().join("\n")),
        }
        println!();
    }
    if let Some(j) = rows.first().and_then(|r| r.journey.as_ref()) {
        println!("Fastest arrives {}", clock(j.arrival()));
    }
    eprintln!("(planned {} options in {planned_ms} ms)", rows.len());

    if let Some(path) = map_file {
        // How much of the network the map can draw along the real track, as a check on the shapes.
        let t2 = Instant::now();
        let shapes = TrackShapes::new(&feed.shapes);
        let mut hops: Vec<(u32, u32)> = tt.connections.iter().map(|c| (c.from, c.to)).collect();
        hops.sort_unstable();
        hops.dedup();
        let metres = |p: LatLon, q: LatLon| ((q.lat - p.lat) * 110_540.0).hypot((q.lon - p.lon) * 88_000.0);
        let mut straight = 0;
        let mut detours: Vec<(f64, String)> = Vec::new();
        for &(a, b) in &hops {
            let (sa, sb) = (tt.station(a), tt.station(b));
            let (pa, pb) = (LatLon::new(sa.lat, sa.lon), LatLon::new(sb.lat, sb.lon));
            match shapes.between(pa, pb) {
                None => {
                    straight += 1;
                    if straight <= 15 {
                        println!("Straight line: {} -> {}", sa.name, sb.name);
                    }
                }
                Some(track) => {
                    let along: f64 = track.windows(2).map(|w| metres(w[0], w[1])).sum();
                    let apart = metres(pa, pb);
                    detours.push((along / apart.max(1.0), format!("{} -> {}: {along:.0} m of track, {apart:.0} m apart", sa.name, sb.name)));
                }
            }
        }
        detours.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        for d in detours.iter().take(8) {
            println!("Longest detour: {}", d.1);
        }
        println!(
            "Map: {} track shapes; {} of {} hops follow the track ({} ms)",
            shapes.len(),
            hops.len() - straight,
            hops.len(),
            t2.elapsed().as_millis()
        );
        if let Some(j) = rows.first().and_then(|r| r.journey.as_ref()) {
            std::fs::write(&path, journey_map(j, tt, Some(&shapes)).to_geojson()).unwrap_or_else(|e| die(&e.to_string()));
            println!("Wrote the first option's map to {path}");
        }
    }
}

/// Times what the app does most, as the app does it (a Session with the default settings),
/// so a change to the planner can be measured on the real timetable.
fn run_bench(feed: Feed, date: Date, time: i32) {
    use std::sync::atomic::Ordering;
    use trainplanner_core::router::SEARCHES;
    use trainplanner_core::session::Session;
    check_arrive_by(&feed, date, "Upfield", "Westall");
    let mut session = Session::default();
    session.set_feed(std::sync::Arc::new(feed));
    let t = Instant::now();
    session.ensure(date);
    println!("bench: day's timetable built in {} ms", t.elapsed().as_millis());
    let trips = [("Westall", "Upfield"), ("Upfield", "Westall"), ("Southern Cross", "Westall"), ("Flinders Street", "Frankston")];
    for (from, to) in trips {
        for arrive_by in [false, true] {
            let at = if arrive_by { time + 3600 } else { time };
            for round in 0..2 {
                SEARCHES.store(0, Ordering::Relaxed);
                let t = Instant::now();
                let r = session.plan_trains(date, from, to, at, arrive_by, 3);
                let ms = t.elapsed().as_millis();
                let first = r.as_ref().ok().and_then(|v| v.first()).map(|v| format!("{} {} -> {}", v.label, clock(v.depart_at), v.arrive)).unwrap_or_else(|| format!("{:?}", r.as_ref().err()));
                // A fingerprint of every option, to check a faster planner finds the same trips.
                let mut h = std::collections::hash_map::DefaultHasher::new();
                if let Ok(v) = &r {
                    use std::hash::Hash;
                    for o in v {
                        (&o.label, o.depart_at, o.arrive_at, o.train, o.first_of_train).hash(&mut h);
                    }
                }
                let digest = std::hash::Hasher::finish(&h) % 1_000_000;
                println!(
                    "bench: {from} to {to} {} {}{}: {ms} ms, {} searches, {} options [{digest:06}]; first {first}",
                    if arrive_by { "arrive by" } else { "leave after" },
                    clock(at),
                    if round == 0 { "" } else { " (again)" },
                    SEARCHES.load(Ordering::Relaxed),
                    r.as_ref().map(|v| v.len()).unwrap_or(0)
                );
            }
        }
    }
    for q in ["w", "we", "wes", "westa", "flin"] {
        let t = Instant::now();
        let found = session.search(date, q, 6);
        println!("bench: search \"{q}\": {} us, {:?}", t.elapsed().as_micros(), found);
    }
}

/// For each place to change, the latest trip that makes it by each of a run of arrive-by
/// times, found the planner's way and by trying every second, which must agree.
fn check_arrive_by(feed: &Feed, date: Date, from: &str, to: &str) {
    let build = timetable::build_with(feed, date, &links::defaults(), &trainplanner_core::gtfs::Mode::ALL);
    let tt = &build.timetable;
    let (Some(a), Some(b)) = (tt.station_by_name(from), tt.station_by_name(to)) else { return };
    let p = Planner::new(tt);
    let ics = p.suggest_interchanges(a, b);
    let slow = |by: i32, earliest: i32, find: &dyn Fn(i32) -> Option<trainplanner_core::Journey>| {
        let ok = |t: i32| find(t).filter(|j| j.arrival() <= by);
        let first = ok(earliest)?;
        let mut lo = first.departure().max(earliest);
        let mut hi = by + 1;
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            match ok(mid) {
                Some(j) => lo = j.departure().max(mid),
                None => hi = mid,
            }
        }
        ok(lo).or(Some(first))
    };
    let mut differ = 0;
    for by in (17 * 3600 + 1800..=18 * 3600 + 3000).step_by(300) {
        let rows = p.compare_arrive_by(a, b, by, None, 30);
        let floor = rows.first().and_then(|r| r.journey.as_ref()).map(|j| j.departure() - 1800).unwrap_or(0);
        for ic in &ics {
            let one = std::slice::from_ref(ic);
            let old = slow(by, floor, &|t| p.via(a, b, t, one));
            let new = p.compare_arrive_by(a, b, by, Some(vec![ic.clone()]), 30)
                .into_iter()
                .find(|r| r.interchanges.as_slice() == one || (r.interchanges.is_empty() && old.as_ref().is_some_and(|j| j.changes() == 0)))
                .and_then(|r| r.journey);
            let show = |j: &Option<trainplanner_core::Journey>| j.as_ref().map(|j| format!("{}->{} {}", clock(j.departure()), clock(j.arrival()), if j.legs[0].is_ride() { "ride" } else { "walk" })).unwrap_or("none".into());
            if show(&old) != show(&new) {
                differ += 1;
                if differ <= 25 {
                    println!("bench: check by {}: {}: slow {} new {}", clock(by), ic.label(tt), show(&old), show(&new));
                }
            }
        }
    }
    println!("bench: check {from} to {to} arrive by: {differ} differences");
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    exit(1)
}
