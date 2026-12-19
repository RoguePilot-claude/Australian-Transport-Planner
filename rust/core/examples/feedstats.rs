//! How much memory the saved timetable takes, and how much a compact layout would save:
//! trips that call at the same stops with the same gaps between them share one "pattern",
//! so each trip would need only its pattern and its start time.
//!
//!   cargo run --release -p trainplanner-core --example feedstats -- <gtfs.zip|feed.cache>

use std::collections::HashMap;
use std::path::Path;
use trainplanner_core::Feed;

fn main() {
    let src = std::env::args().nth(1).expect("give a gtfs.zip or feed.cache");
    let p = Path::new(&src);
    let feed = if p.extension().is_some_and(|e| e == "zip") { Feed::read_zip_file(p) } else { Feed::load_cache(p) }.expect("read");
    let times: usize = feed.stop_times.iter().map(Vec::len).sum();
    let stop_time_bytes = times * std::mem::size_of::<trainplanner_core::gtfs::StopTime>() + feed.stop_times.len() * 24;
    let trip_bytes: usize = feed.trips.iter().map(|t| 64 + t.id.capacity() + t.headsign.capacity()).sum();
    let headsigns: std::collections::HashSet<&str> = feed.trips.iter().map(|t| t.headsign.as_str()).collect();
    // Patterns: the stops, and each stop's arrival and departure after the first departure.
    let mut patterns: HashMap<Vec<(u32, i32, i32)>, u32> = HashMap::new();
    for st in &feed.stop_times {
        let Some(first) = st.first() else { continue };
        let key: Vec<(u32, i32, i32)> = st.iter().map(|s| (s.stop, s.arrival - first.departure, s.departure - first.departure)).collect();
        *patterns.entry(key).or_default() += 1;
    }
    let pattern_times: usize = patterns.keys().map(Vec::len).sum();
    let compact = pattern_times * 12 + patterns.len() * 24 + feed.trips.len() * 8;
    println!("bench: trips {}, stop times {}, {} MB in stop times, {} MB in trips ({} headsigns)", feed.trips.len(), times, stop_time_bytes >> 20, trip_bytes >> 20, headsigns.len());
    println!(
        "bench: {} patterns ({} stop times): stop times would take {} MB as patterns plus a start time per trip",
        patterns.len(),
        pattern_times,
        compact >> 20
    );
}
