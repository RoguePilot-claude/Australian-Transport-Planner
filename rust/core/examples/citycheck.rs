//! A city's timetable and live feeds, checked the way the app uses them, for the Citycheck
//! workflow (the build machine can't reach the agencies; GitHub's can).
//!
//!   citycheck urls <city>
//!       Each timetable part ("part <file> <url>") and trip-updates feed ("live <n> <url>"),
//!       through the ATP server and directly ("direct ..."), for the workflow to download.
//!   citycheck plan <city> <dir> <YYYY-MM-DD> <HH:MM> <from> <to> [<unix now>]
//!       Reads the parts saved in <dir> (<file>.zip, or gtfs.zip for Victoria) and any
//!       live_<n>.pb, plans like the app, and prints every option, the first one's legs,
//!       and what's odd in the live feeds.

use std::path::{Path, PathBuf};
use trainplanner_core::city::{Access, City, Source, DEFAULT_SERVER};
use trainplanner_core::gtfs::PartFile;
use trainplanner_core::live::{read_feed_prefixed, LiveFeed};
use trainplanner_core::session::{OptionView, Session};
use trainplanner_core::{clock, parse_clock, Date, Feed};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let city = args.get(1).and_then(|c| City::from_id(c)).expect("give a city id");
    match args.first().map(String::as_str) {
        Some("urls") => urls(city),
        Some("plan") => plan(city, &args[2..]),
        _ => panic!("urls or plan"),
    }
}

fn urls(c: City) {
    let via = Access::Proxy(DEFAULT_SERVER);
    match c.source() {
        Source::Victorian(url) => {
            println!("part gtfs {}", c.fetch_url(url, via));
            println!("direct gtfs {url}");
        }
        Source::Parts(parts) => {
            for p in parts {
                println!("part {} {}", p.file, c.fetch_url(p.url, via));
                println!("direct {} {}", p.file, p.url);
            }
        }
    }
    for (n, f) in c.trip_updates().iter().enumerate() {
        println!("live {n} {}", c.fetch_url(f.url, via));
    }
}

fn show(v: &OptionView) -> String {
    format!(
        "{}{} {} -> {} ({} min, {} changes) live: {:?} {}",
        if v.fastest { "[Fastest] " } else { "" },
        v.label,
        clock(v.depart_at),
        clock(v.arrive_at),
        v.minutes,
        v.changes,
        v.live_level,
        v.live_summary
    )
}

fn legs(v: &OptionView) {
    for l in &v.legs {
        println!(
            "    {} {} {} -> {} {} [{}] live {:?} {:?} offset {:?} due {:?}",
            l.kind,
            l.from,
            clock(l.start),
            l.to,
            clock(l.end),
            l.what,
            l.live,
            l.live_level,
            l.live_offset,
            l.live_due.map(clock)
        );
        let stops: Vec<String> = l.stops.iter().map(|s| format!("{} {}", s.name, clock(s.at))).collect();
        if !stops.is_empty() {
            println!("      stops: {}", stops.join(", "));
        }
    }
}

fn plan(c: City, a: &[String]) {
    let dir = PathBuf::from(&a[0]);
    let date = Date::parse_iso(&a[1]).expect("date");
    let time = parse_clock(&a[2]).expect("time");
    let (from, to) = (&a[3], &a[4]);
    let now: i64 = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(0);
    let feed = match c.source() {
        Source::Victorian(_) => Feed::read_zip_file(&dir.join("gtfs.zip")).expect("read gtfs.zip"),
        Source::Parts(parts) => {
            let files: Vec<PartFile> = parts
                .iter()
                .map(|p| PartFile { mode: p.mode, prefix: p.prefix.to_string(), path: dir.join(format!("{}.zip", p.file)) })
                .filter(|f| f.path.is_file())
                .collect();
            Feed::read_part_files(&files, |_| {}).expect("read parts")
        }
    };
    println!("check: {} stops, {} trips, {} routes", feed.stops.len(), feed.trips.len(), feed.routes.len());
    println!("check: trips by mode (train, tram, bus, ferry): {:?}", feed.mode_counts());
    for r in feed.routes.iter().filter(|r| r.mode == trainplanner_core::gtfs::Mode::Bus).take(5) {
        println!("check:   bus route {} {:?} {:?}", r.id, r.short_name, r.long_name);
    }
    network_maps(&feed);
    if let Ok(v) = std::env::var("NETMAP_PROBE") {
        probe_shapes(&dir, &v);
    }
    let mut s = Session::default();
    s.set_links(c.links());
    s.set_feed(std::sync::Arc::new(feed));
    // As a person would: the first name station search offers for what they typed.
    let pick = |s: &mut Session, q: &str| s.search(date, q, 5).into_iter().next().unwrap_or_else(|| q.to_string());
    let (from, to) = (&pick(&mut s, from), &pick(&mut s, to));
    println!("check: from {from} to {to} on {date} after {}", clock(time));
    let rows = s.plan_trains(date, from, to, time, false, 3);
    match &rows {
        Ok(rows) => {
            println!("check: timetable, {} options", rows.len());
            for v in rows.iter().filter(|v| v.has_journey) {
                println!("  {}", show(v));
            }
            if let Some(v) = rows.iter().find(|v| v.has_journey) {
                legs(v);
            }
        }
        Err(e) => println!("check: timetable: {e}"),
    }
    // Live, as the app reads it.
    let local = i64::from(c.zone().local(now).1);
    let off = ((local - now.rem_euclid(86_400) + 43_200).rem_euclid(86_400) - 43_200) as i32;
    let mut live = LiveFeed { fetched_at: now, utc_offset: Some(off), ..Default::default() };
    let mut any = false;
    for (n, f) in c.trip_updates().iter().enumerate() {
        let path: &Path = &dir.join(format!("live_{n}.pb"));
        let Ok(bytes) = std::fs::read(path) else { continue };
        any = true;
        match read_feed_prefixed(&bytes, &mut live, f.prefixes) {
            Ok(()) => println!("check: live {n}: {} bytes read", bytes.len()),
            Err(e) => println!("check: live {n}: {e}"),
        }
    }
    if !any {
        return;
    }
    println!(
        "check: live: {} trips with delays, {} cancelled, {} with start dates, {} stale parts, {} with only clock times, {} with skipped stops",
        live.delays.len(),
        live.cancelled.len(),
        live.start_dates.len(),
        live.stale_parts,
        live.delays.values().filter(|d| d.by_stop.is_empty() && !d.clock.is_empty()).count(),
        live.delays.values().filter(|d| !d.skipped.is_empty()).count()
    );
    let mut delays: Vec<i32> = live.delays.values().filter_map(|d| d.next).collect();
    delays.sort();
    if !delays.is_empty() {
        let q = |p: usize| delays[(delays.len() - 1) * p / 100];
        println!("check: first delays (s): min {} p10 {} median {} p90 {} max {}", q(0), q(10), q(50), q(90), q(100));
    }
    let spread = live.delays.values().filter(|d| d.by_stop.values().max().zip(d.by_stop.values().min()).is_some_and(|(a, b)| a - b > 600)).count();
    println!("check: trips whose stop delays differ by over 10 min: {spread}");
    for (id, d) in live.delays.iter().filter(|(_, d)| d.by_stop.values().max().zip(d.by_stop.values().min()).is_some_and(|(a, b)| a - b > 600)).take(3) {
        let mut v: Vec<(&String, &i32)> = d.by_stop.iter().collect();
        v.sort();
        println!("check:   {id}: next {:?}, by stop {:?}", d.next, v.iter().take(30).collect::<Vec<_>>());
    }
    // The live timetable itself, against the day's: what changed, and whether the trip
    // can still be made on it.
    if let Some(feed) = s.feed() {
        let base = trainplanner_core::timetable::build(&feed, date, &c.links()).timetable;
        match trainplanner_core::live::with_live(&base, &live) {
            None => println!("check: live timetable: none (no delays or cancellations)"),
            Some(lt) => {
                let moved = base.connections.len().min(lt.connections.len());
                println!("check: live timetable: {} hops (day's {}), trips {}", lt.connections.len(), base.connections.len(), lt.trips.len());
                let (a, b) = (base.station_by_name(from), base.station_by_name(to));
                if let (Some(a), Some(b)) = (a, b) {
                    let p0 = trainplanner_core::Planner::new(&base).fastest(a, b, time).map(|j| (clock(j.departure()), clock(j.arrival())));
                    let p1 = trainplanner_core::Planner::new(&lt).fastest(a, b, time).map(|j| (clock(j.departure()), clock(j.arrival())));
                    println!("check: fastest on the day's timetable {p0:?}, on the live one {p1:?}");
                }
                let zero = lt.connections.iter().filter(|c| c.arrival <= c.departure).count();
                let back = lt.connections.iter().filter(|c| c.departure < 0).count();
                println!("check: live hops taking no time: {zero}, leaving before midnight: {back}, compared {moved}");
            }
        }
    }
    s.set_live(date, Some(&live));
    let mut rows = s.plan_trains(date, from, to, time, false, 3).unwrap_or_default();
    s.apply_live(&mut rows, Some(&live));
    println!("check: live, {} options", rows.len());
    for v in rows.iter().filter(|v| v.has_journey) {
        println!("  {}", show(v));
    }
    if let Some(v) = rows.iter().find(|v| v.has_journey) {
        legs(v);
    }
}

/// The Map tab's network map for each kind of line: how many routes, whether the feed's own
/// route colours are used, and with NETMAP_DIR set, each map drawn as the app would (a phone
/// screen fitted to the whole network) to network_<kind>.svg there, to look at.
fn network_maps(feed: &Feed) {
    use trainplanner_core::gtfs::Mode;
    use trainplanner_core::map::View;
    use trainplanner_core::routelines::{LineMap, NETWORK_COLOURS};
    let out = std::env::var_os("NETMAP_DIR").map(PathBuf::from);
    // NETMAP_PROBE="south,west,north,east": every merged line's segment through that box,
    // with its routes, to find where a line crosses land.
    let probe: Option<Vec<f64>> = std::env::var("NETMAP_PROBE").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect());
    if let Some(b) = probe.filter(|b| b.len() == 4) {
        for mode in [Mode::Train, Mode::Tram, Mode::Bus, Mode::Ferry] {
            let rl = feed.lines(mode);
            for l in &rl.lines {
                for w in l.points.windows(2) {
                    let (a, c) = (w[0], w[1]);
                    let inside = a.0.max(c.0) >= b[0] && a.0.min(c.0) <= b[2] && a.1.max(c.1) >= b[1] && a.1.min(c.1) <= b[3];
                    if inside {
                        let m = trainplanner_core::geo::metres(trainplanner_core::map::LatLon::new(a.0, a.1), trainplanner_core::map::LatLon::new(c.0, c.1));
                        let names: Vec<&str> = l.routes.iter().map(|&r| rl.names[r as usize].as_str()).collect();
                        println!("probe: {mode:?} {:.5},{:.5} -> {:.5},{:.5} {m:.0} m {names:?}", a.0, a.1, c.0, c.1);
                    }
                }
            }
        }
    }
    for (mode, name) in [(Mode::Train, "trains"), (Mode::Tram, "trams"), (Mode::Bus, "buses"), (Mode::Ferry, "ferries")] {
        let m = LineMap::from_feed(feed, mode);
        if m.is_empty() {
            continue;
        }
        let routes: Vec<u16> = (0..m.route_count() as u16).collect();
        let own = routes.iter().any(|&r| !NETWORK_COLOURS.contains(&m.colour(r)));
        println!("check: network map, {name}: {} routes, {}", routes.len(), if own { "the feed's own colours" } else { "ATP's network colours" });
        let (Some(dir), Some(b)) = (&out, m.bounds()) else { continue };
        let (w, h) = (412.0, 760.0);
        let mut view = View::new(w, h);
        view.fit(b, 12.0);
        draw_network(&m, &view, &dir.join(format!("network_{name}.svg")));
        // A closer look, where a busy network's routes show side by side.
        let close = trainplanner_core::routelines::network_side_by_side_below(mode);
        if close.is_finite() {
            view.centre_on(view.centre(), close * 0.9);
            draw_network(&m, &view, &dir.join(format!("network_{name}_close.svg")));
        }
    }
}

fn draw_network(m: &trainplanner_core::routelines::LineMap, view: &trainplanner_core::map::View, path: &Path) {
    {
        let (w, h) = (view.width, view.height);
        let mut svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><rect width='100%' height='100%' fill='#ffffff'/>");
        for p in m.network_paths(view, false) {
            let (a, r, g, bl) = (p.color >> 24, (p.color >> 16) & 255, (p.color >> 8) & 255, p.color & 255);
            svg += &format!(
                "<path d='{}' fill='none' stroke='rgb({r},{g},{bl})' stroke-opacity='{:.2}' stroke-width='{}' stroke-linejoin='round'/>",
                p.path,
                a as f64 / 255.0,
                p.width
            );
        }
        svg += "</svg>";
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, svg);
    }
}

/// The timetable's own shapes through the NETMAP_PROBE box: each step longer than 200 m
/// there, with its shape and how far apart that shape's points usually are, to tell a
/// shape's own straight jump from one the map made.
fn probe_shapes(dir: &Path, probe: &str) {
    use std::io::Read;
    let b: Vec<f64> = probe.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    if b.len() != 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "zip") {
            continue;
        }
        let Ok(f) = std::fs::File::open(&path) else { continue };
        let Ok(mut z) = zip::ZipArchive::new(f) else { continue };
        let Ok(mut entry) = z.by_name("shapes.txt") else { continue };
        let mut text = String::new();
        if entry.read_to_string(&mut text).is_err() {
            continue;
        }
        let mut lines = text.lines();
        let head: Vec<String> = lines.next().unwrap_or("").split(',').map(|h| h.trim().trim_start_matches('\u{feff}').trim_matches('"').to_string()).collect();
        let col = |n: &str| head.iter().position(|h| h == n);
        let (Some(id), Some(la), Some(lo), Some(sq)) = (col("shape_id"), col("shape_pt_lat"), col("shape_pt_lon"), col("shape_pt_sequence")) else { continue };
        let mut shapes: std::collections::HashMap<String, Vec<(i64, f64, f64)>> = Default::default();
        for l in lines {
            let c: Vec<&str> = l.split(',').map(|x| x.trim_matches('"')).collect();
            let (Some(i), Some(a), Some(o), Some(q)) = (c.get(id), c.get(la), c.get(lo), c.get(sq)) else { continue };
            let (Ok(a), Ok(o), Ok(q)) = (a.parse::<f64>(), o.parse::<f64>(), q.parse::<i64>()) else { continue };
            shapes.entry(i.to_string()).or_default().push((q, a, o));
        }
        for (sid, mut pts) in shapes {
            pts.sort_by_key(|p| p.0);
            let d: Vec<f64> = pts.windows(2).map(|w| trainplanner_core::geo::metres(trainplanner_core::map::LatLon::new(w[0].1, w[0].2), trainplanner_core::map::LatLon::new(w[1].1, w[1].2))).collect();
            let mut sorted = d.clone();
            sorted.sort_by(f64::total_cmp);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            for (k, w) in pts.windows(2).enumerate() {
                let (a, c) = ((w[0].1, w[0].2), (w[1].1, w[1].2));
                let inside = a.0.max(c.0) >= b[0] && a.0.min(c.0) <= b[2] && a.1.max(c.1) >= b[1] && a.1.min(c.1) <= b[3];
                if inside && d[k] > 200.0 {
                    println!("shape-probe: {} {sid} {:.5},{:.5} -> {:.5},{:.5} {:.0} m (median step {median:.0} m, {} points)", path.file_name().unwrap().to_string_lossy(), a.0, a.1, c.0, c.1, d[k], pts.len());
                }
            }
        }
    }
}
