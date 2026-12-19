//! The walking map on the phone: downloading the city's street map (made from OpenStreetMap
//! each month, see core/src/streets.rs), reading it, and working out the walks between stops
//! on it once per timetable (kept in walks.cache), so plans time and draw walks along the
//! streets. Until it's ready, walks are the straight-line guesses they always were.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use trainplanner_core::city::City;
use trainplanner_core::map::LatLon;
use trainplanner_core::streets::{self, StreetWalks, Streets};
use trainplanner_core::Feed;

/// The walks between stops worked out on the street map, beside it in the city's folder.
const WALKS_FILE: &str = "walks.cache";

pub fn map_path(dir: &Path) -> PathBuf {
    dir.join(streets::FILE_NAME)
}

/// Days since the street map file was saved, if there is one.
pub fn age_days(dir: &Path) -> Option<i64> {
    let saved = std::fs::metadata(map_path(dir)).and_then(|m| m.modified()).ok()?;
    let secs = std::time::SystemTime::now().duration_since(saved).map(|d| d.as_secs()).unwrap_or(0);
    Some(secs as i64 / 86_400)
}

/// Whether to download the street map (again): none yet, or older than a month.
pub fn wanted(dir: &Path) -> bool {
    age_days(dir).is_none_or(|d| d >= streets::REFRESH_DAYS)
}

/// Downloads `city`'s street map into `dir`, checked to read whole before it replaces the
/// one there. `progress` gets a line to show and how far through (-1 when not known).
pub fn download(dir: &Path, city: City, progress: &dyn Fn(String, f32)) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .user_agent("Australian-Transport-Planner-app")
        .build();
    let resp = agent.get(&streets::download_url(city.id())).call().map_err(|e| match e {
        ureq::Error::Status(404, _) => format!("There's no walking map for {} yet.", city.name()),
        ureq::Error::Status(code, _) => format!("The walking map didn't download (GitHub answered {code}). Try again later."),
        ureq::Error::Transport(_) => "The walking map didn't download. Check the connection and try again.".to_string(),
    })?;
    let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let part = dir.join("streets.part");
    let mut out = std::fs::File::create(&part).map_err(|e| format!("Couldn't save the walking map ({e})."))?;
    let mut reader = resp.into_reader();
    let (mut buf, mut done) = (vec![0u8; 64 * 1024], 0u64);
    let mut shown = std::time::Instant::now();
    let copied = loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(_) => break Err("The walking map's download stopped. Check the connection and try again.".to_string()),
        };
        if let Err(e) = out.write_all(&buf[..n]) {
            break Err(format!("Couldn't save the walking map ({e})."));
        }
        done += n as u64;
        if shown.elapsed() > Duration::from_millis(250) {
            shown = std::time::Instant::now();
            let frac = total.filter(|&t| t > 0).map_or(-1.0, |t| done as f32 / t as f32);
            progress(format!("Downloading the walking map… {:.1} MB", done as f64 / 1_048_576.0), frac);
        }
    };
    let finished = copied
        .and_then(|_| out.sync_all().map_err(|e| format!("Couldn't save the walking map ({e}).")))
        .and_then(|_| Streets::read(&part).map(|_| ()).map_err(|_| "The walking map didn't come through whole. Try again.".to_string()))
        .and_then(|_| std::fs::rename(&part, map_path(dir)).map_err(|e| format!("Couldn't save the walking map ({e}).")));
    if finished.is_err() {
        let _ = std::fs::remove_file(&part);
    } else {
        // Walks worked out on the old map go.
        let _ = std::fs::remove_file(dir.join(WALKS_FILE));
    }
    finished
}

/// What the walks were made from: the timetable file's size and time, and the street map's
/// city and day.
fn made_from(dir: &Path, map: &Streets) -> String {
    let feed = std::fs::metadata(dir.join(super::CACHE_FILE)).ok();
    let stamp = feed.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    format!("{} {} {} {}", feed.map_or(0, |m| m.len()), stamp, map.city, map.osm_date)
}

/// The street map and the walks between `feed`'s stops on it: read from the files, or the
/// walks worked out (a few seconds) and saved. None when there's no street map, or it's for
/// another city.
pub fn prepare(dir: &Path, city: City, feed: &Feed, progress: &dyn Fn(u32)) -> Option<(Arc<Streets>, Arc<StreetWalks>)> {
    let map = Streets::read(&map_path(dir)).map_err(|e| log::warn!("walking map: {e}")).ok()?;
    if map.city != city.id() {
        return None;
    }
    let key = made_from(dir, &map);
    let walks_path = dir.join(WALKS_FILE);
    if let Some(w) = StreetWalks::load(&walks_path).filter(|w| w.made_from == key) {
        return Some((Arc::new(map), Arc::new(w)));
    }
    let t = std::time::Instant::now();
    let used: std::collections::HashSet<u32> = (0..feed.stop_times.len()).flat_map(|t| feed.stop_times.iter(t)).map(|st| feed.station_of(st.stop)).collect();
    let mut places: Vec<(u32, LatLon)> = used
        .into_iter()
        .map(|s| (s, LatLon::new(feed.stops[s as usize].lat, feed.stops[s as usize].lon)))
        .filter(|p| !p.1.lat.is_nan())
        .collect();
    places.sort_by_key(|p| p.0);
    let walks = StreetWalks::compute(&map, &places, streets::WALK_RADIUS_M, streets::WALK_LIMIT_M, &key, progress);
    log::info!("walking map: {} walks between {} stops in {:.1} s", walks.len(), places.len(), t.elapsed().as_secs_f64());
    if let Err(e) = walks.save(&walks_path) {
        log::warn!("walking map: couldn't keep the walks ({e})");
    }
    Some((Arc::new(map), Arc::new(walks)))
}

/// The line under Settings > Map about the walking map.
pub fn note(dir: &Path, map: Option<&Streets>, busy: &str) -> String {
    if !busy.is_empty() {
        return busy.to_string();
    }
    match (map, age_days(dir)) {
        (Some(m), _) => format!(
            "Walks are timed and drawn along the streets, from OpenStreetMap of {}. {} {}",
            m.osm_date,
            streets::CREDIT.trim_start_matches("Walking routes: "),
            if m.bikes().is_some() {
                trainplanner_core::bikes::CREDIT.replace("Bike routes: map data © OpenStreetMap contributors, ODbL; heights", "Bike routes too: heights")
            } else {
                "This map has no bike routes yet: Download gets the newer one.".to_string()
            }
        ),
        (None, Some(_)) => "The walking map is saved but couldn't be read. Download it again.".to_string(),
        (None, None) => "No walking map yet: walks are straight-line guesses. It downloads with the timetable, or tap Download.".to_string(),
    }
}
