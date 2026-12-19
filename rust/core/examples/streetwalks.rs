//! What the street map changes for a city's timetable: how long working out the walks
//! between stops takes, how the street walks compare with the straight-line guesses, and how
//! much of the timetable says whether stops and trips are step-free.
//!
//!   cargo run --release -p trainplanner-core --example streetwalks -- <gtfs.zip|feed.cache> <streets.zip>

use std::path::Path;
use std::time::Instant;
use trainplanner_core::geo;
use trainplanner_core::gtfs::Mode;
use trainplanner_core::map::LatLon;
use trainplanner_core::streets::{StreetWalks, Streets};
use trainplanner_core::Feed;

fn main() {
    let mut args = std::env::args().skip(1);
    let src = args.next().expect("give a gtfs.zip or feed.cache, then a streets.zip");
    let streets_path = args.next().expect("give a streets.zip");
    let p = Path::new(&src);
    let feed = if p.extension().is_some_and(|e| e == "zip") { Feed::read_zip_file(p) } else { Feed::load_cache(p) }.expect("read");

    // Step-free data in the timetable.
    let mut stops = [0usize; 3];
    let mut stations = [0usize; 3];
    for (i, s) in feed.stops.iter().enumerate() {
        let a = feed.stop_access(i as u32) as usize;
        if s.parent.is_none() {
            stations[a] += 1;
        } else {
            stops[a] += 1;
        }
    }
    println!(
        "bench: wheelchair_boarding on stations and lone stops: {} step-free, {} not, {} not known; on platforms: {} step-free, {} not, {} not known",
        stations[1], stations[2], stations[0], stops[1], stops[2], stops[0]
    );
    for mode in Mode::ALL {
        let mut n = [0usize; 3];
        for (t, trip) in feed.trips.iter().enumerate() {
            if feed.routes[trip.route as usize].mode == mode {
                n[feed.trip_access(t as u32) as usize] += 1;
            }
        }
        if n.iter().sum::<usize>() > 0 {
            println!("bench: {} trips' wheelchair_accessible: {} step-free, {} not, {} not known", mode.word(), n[1], n[2], n[0]);
        }
    }

    let t = Instant::now();
    let streets = Streets::read(Path::new(&streets_path)).expect("street map");
    println!(
        "bench: street map opened in {:.2} s: {} junctions, {} stretches, about {:.0} MB in memory",
        t.elapsed().as_secs_f64(),
        streets.node_count(),
        streets.edge_count(),
        streets.memory_bytes() as f64 / 1_048_576.0
    );

    // The places the timetable plans between: stations, and stops with no station.
    let used: std::collections::HashSet<u32> = (0..feed.stop_times.len()).flat_map(|t| feed.stop_times.iter(t)).map(|st| feed.station_of(st.stop)).collect();
    let mut places: Vec<(u32, LatLon)> = used
        .iter()
        .map(|&s| (s, LatLon::new(feed.stops[s as usize].lat, feed.stops[s as usize].lon)))
        .filter(|p| !p.1.lat.is_nan())
        .collect();
    places.sort_by_key(|p| p.0);
    let t = Instant::now();
    let walks = StreetWalks::compute(&streets, &places, 400.0, 1000.0, "bench", |_| {});
    let secs = t.elapsed().as_secs_f64();
    println!("bench: street walks between {} stops: {} pairs in {secs:.1} s", places.len(), walks.len());

    // Against the guess the timetable used before: 1.3 times the straight line at 1.2 m/s.
    let (mut longer, mut shorter, mut dropped, mut free_longer, mut free_none, mut same) = (0, 0, 0, 0, 0, 0);
    let mut worst: Vec<(f64, f64, u32, u32)> = Vec::new();

    for (i, a) in places.iter().enumerate() {
        for b in &places[i + 1..] {
            let straight = geo::metres(a.1, b.1);
            if straight > 400.0 {
                continue;
            }
            let Some(m) = walks.metres(a.0, b.0, false) else { continue };
            let guess = 60.0 + straight * 1.3 / 1.2;
            match m {
                None => dropped += 1,
                Some(m) => {
                    let real = 60.0 + m / 1.2;
                    if real > guess + 120.0 {
                        longer += 1;
                        worst.push((m, straight, a.0, b.0));
                    } else if real < guess - 120.0 {
                        shorter += 1;
                    } else {
                        same += 1;
                    }
                    match walks.metres(a.0, b.0, true).unwrap() {
                        None => free_none += 1,
                        Some(f) if f > m + 1.0 => free_longer += 1,
                        _ => {}
                    }
                }
            }
        }
    }
    println!(
        "bench: against the straight-line guess: {same} within 2 min, {longer} over 2 min longer, {shorter} over 2 min shorter, \
         {dropped} more than 1 km by street (no longer offered as walks)"
    );
    println!("bench: step-free: {free_longer} walks longer to avoid steps, {free_none} with no step-free way within 1 km");
    worst.sort_by(|x, y| (y.0 - y.1).total_cmp(&(x.0 - x.1)));
    for (m, straight, a, b) in worst.iter().take(5) {
        let name = |s: &u32| feed.stops[*s as usize].name.as_str();
        println!("bench: e.g. {} to {}: {straight:.0} m apart, {m:.0} m by street", name(a), name(b));
    }
}
