//! How much memory the saved timetable takes: its trips, and its stop times, which are kept
//! by pattern (trips that call at the same stops with the same gaps share one list).
//!
//!   cargo run --release -p trainplanner-core --example feedstats -- <gtfs.zip|feed.cache>

use std::path::Path;
use trainplanner_core::gtfs::StopTime;
use trainplanner_core::Feed;

fn main() {
    let src = std::env::args().nth(1).expect("give a gtfs.zip or feed.cache");
    let p = Path::new(&src);
    let feed = if p.extension().is_some_and(|e| e == "zip") { Feed::read_zip_file(p) } else { Feed::load_cache(p) }.expect("read");
    let st = &feed.stop_times;
    // As one list per trip, the layout before patterns.
    let as_lists = st.count() * std::mem::size_of::<StopTime>() + st.len() * 24;
    let trip_bytes: usize = feed.trips.iter().map(|t| 64 + t.id.capacity() + t.headsign.capacity()).sum();
    let headsigns: std::collections::HashSet<&str> = feed.trips.iter().map(|t| t.headsign.as_str()).collect();
    println!(
        "bench: trips {}, stop times {} in {} patterns: {} MB (as lists, {} MB); trips {} MB ({} headsigns)",
        st.len(),
        st.count(),
        st.patterns(),
        st.bytes() >> 20,
        as_lists >> 20,
        trip_bytes >> 20,
        headsigns.len()
    );
}
