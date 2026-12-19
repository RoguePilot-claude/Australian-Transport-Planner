//! Bus lines on the real feed: how long merging the bus routes' roads takes, how big the
//! result is, and how long the map takes to make its paths at the zoom where bus lines
//! first show.
//!
//!   cargo run --release -p trainplanner-core --example routelines -- <gtfs.zip> [--dump shapes.zip]
//!
//! --dump writes every bus route's shapes (simplified to 1 m) to a small zip, to try the
//! merging on elsewhere without the full download:
//!
//!   cargo run --release -p trainplanner-core --example routelines -- shapes.bin [--draw out.txt lat lon m_per_px style]
//!
//! reads that dump's shapes.bin, and --draw writes the map's bus paths for a 412 by 700
//! view there (one "colour width path" line each) to look at.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Instant;
use trainplanner_core::routelines::{LineMap, LineStyle, Builder};
use trainplanner_core::gtfs::Mode;
use trainplanner_core::map::{simplify, LatLon, View};
use trainplanner_core::Feed;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let src = Path::new(args.get(1).expect("usage: routelines <gtfs.zip> [--dump out.zip]"));
    let dump = args.iter().position(|a| a == "--dump").and_then(|i| args.get(i + 1));
    if src.extension().is_some_and(|e| e == "bin") {
        return from_dump(src, &args);
    }
    let dir = std::env::temp_dir().join("routelines-parts");
    std::fs::create_dir_all(&dir).unwrap();
    let parts = Feed::extract_parts(src, &dir).expect("extract");
    let bus = parts.iter().find(|p| p.0 == Mode::Bus).map(|p| p.1.clone()).expect("no bus part");

    // The bus part alone: shapes by route, read the plain way, to time the merge by itself.
    let shapes = bus_shapes(&bus);
    println!("bench: bus shapes {} (unique per route), points {}", shapes.len(), shapes.iter().map(|s| s.1.len()).sum::<usize>());
    let t = Instant::now();
    let mut b = Builder::new();
    for (route, pts) in &shapes {
        b.add_shape(route, pts);
    }
    let lines = b.finish();
    println!(
        "bench: merge {:.0} ms: {} routes, {} lines, {} points",
        t.elapsed().as_secs_f64() * 1000.0,
        lines.names.len(),
        lines.lines.len(),
        lines.point_count()
    );
    let shared = lines.lines.iter().filter(|l| l.routes.len() > 1).count();
    println!("bench: lines with more than one route: {shared}");
    let bytes = bincode::serialize(&lines).unwrap();
    println!("bench: cache size {} KB", bytes.len() / 1024);

    // The whole timetable as the app reads it, then the map's view of it.
    let t = Instant::now();
    let feed = Feed::read_parts(&parts, |_| {}).expect("read");
    println!("bench: read all parts {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    for mode in [Mode::Train, Mode::Tram] {
        let l = feed.lines(mode);
        println!("bench: {mode:?} lines: {} routes, {} lines, {} points", l.names.len(), l.lines.len(), l.point_count());
        println!("bench: {mode:?} names: {}", l.names.join(", "));
        let map = LineMap::from_feed(&feed, mode);
        let mut view = View::new(412.0, 700.0);
        view.centre_on(LatLon::new(-37.8136, 144.9631), if mode == Mode::Train { 60.0 } else { 15.0 });
        let t = Instant::now();
        let paths = map.paths(&view, LineStyle::RouteShades, &[]);
        let len: usize = paths.iter().map(|p| p.path.len()).sum();
        println!("bench: {mode:?} paths in the city: {:.1} ms, {} KB", t.elapsed().as_secs_f64() * 1000.0, len / 1024);
    }
    let t = Instant::now();
    let map = LineMap::from_feed(&feed, Mode::Bus);
    println!("bench: LineMap::from_feed {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    for (name, lat, lon) in [("Box Hill", -37.8193, 145.1218), ("Dandenong", -37.9900, 145.2100), ("City", -37.8136, 144.9631)] {
        for mpp in [6.5, 3.0] {
            let mut view = View::new(412.0, 700.0);
            view.centre_on(LatLon::new(lat, lon), mpp);
            let t = Instant::now();
            let paths = map.paths(&view, LineStyle::RouteShades, &[]);
            let len: usize = paths.iter().map(|p| p.path.len()).sum();
            println!("bench: paths at {name} {mpp} m/px: {:.1} ms, {} groups, {} KB", t.elapsed().as_secs_f64() * 1000.0, paths.len(), len / 1024);
        }
    }
    if let Some(stop) = feed.stops.iter().find(|s| s.id.starts_with("bus:") && !map.routes_at(&s.id).is_empty()) {
        println!("bench: {} has {}", stop.name, map.routes_text(&stop.id));
    }

    if let Some(out) = dump {
        let mut w = zip::ZipWriter::new(std::fs::File::create(out).unwrap());
        w.start_file("shapes.bin", zip::write::SimpleFileOptions::default()).unwrap();
        let small: Vec<(String, Vec<(f32, f32)>)> =
            shapes.iter().map(|(r, p)| (r.clone(), p.iter().map(|q| (q.0 as f32, q.1 as f32)).collect())).collect();
        w.write_all(&bincode::serialize(&small).unwrap()).unwrap();
        w.finish().unwrap();
    }
}

fn from_dump(src: &Path, args: &[String]) {
    let small: Vec<(String, Vec<(f32, f32)>)> = bincode::deserialize(&std::fs::read(src).unwrap()).unwrap();
    let shapes: Vec<(String, Vec<(f64, f64)>)> = small.into_iter().map(|(r, p)| (r, p.into_iter().map(|q| (q.0 as f64, q.1 as f64)).collect())).collect();
    let t = Instant::now();
    let mut b = Builder::new();
    for (route, pts) in &shapes {
        b.add_shape(route, pts);
    }
    let lines = b.finish();
    println!(
        "merge {:.0} ms: {} routes, {} lines ({} shared), {} points, cache {} KB",
        t.elapsed().as_secs_f64() * 1000.0,
        lines.names.len(),
        lines.lines.len(),
        lines.lines.iter().filter(|l| l.routes.len() > 1).count(),
        lines.point_count(),
        bincode::serialize(&lines).unwrap().len() / 1024
    );
    let map = LineMap::new(&lines, Mode::Bus);
    for (name, lat, lon) in [("Box Hill", -37.8193, 145.1218), ("City", -37.8136, 144.9631)] {
        let mut view = View::new(412.0, 700.0);
        view.centre_on(LatLon::new(lat, lon), 6.5);
        let t = Instant::now();
        let paths = map.paths(&view, LineStyle::RouteShades, &[]);
        let len: usize = paths.iter().map(|p| p.path.len()).sum();
        println!("paths at {name} 6.5 m/px: {:.1} ms, {} KB", t.elapsed().as_secs_f64() * 1000.0, len / 1024);
    }
    if let Some(i) = args.iter().position(|a| a == "--draw") {
        let f = |k: usize| args[i + k].parse::<f64>().unwrap();
        let mut view = View::new(412.0, 700.0);
        view.centre_on(LatLon::new(f(2), f(3)), f(4));
        let style = LineStyle::from_key(&args[i + 5]).unwrap();
        let picked: Vec<u16> = args.get(i + 6).map(|n| n.split(',').filter_map(|n| lines.names.iter().position(|x| x == n)).map(|x| x as u16).collect()).unwrap_or_default();
        let mut out = String::new();
        for p in map.paths(&view, style, &picked) {
            out += &format!("{:08X} {} {}\n", p.color, p.width, p.path);
        }
        std::fs::write(&args[i + 1], out).unwrap();
    }
}

/// Every bus route's shapes, copies left out, simplified to 1 m.
fn bus_shapes(path: &Path) -> Vec<(String, Vec<(f64, f64)>)> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut read = |name: &str| -> String {
        let mut s = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    };
    let table = |text: &str| -> (Vec<String>, Vec<Vec<String>>) {
        let mut r = csv::ReaderBuilder::new().flexible(true).from_reader(text.as_bytes());
        let h = r.headers().unwrap().iter().map(|s| s.trim_start_matches('\u{feff}').trim().to_string()).collect();
        (h, r.records().map(|x| x.unwrap().iter().map(|s| s.trim().to_string()).collect()).collect())
    };
    let col = |h: &[String], n: &str| h.iter().position(|x| x == n).unwrap();
    let (rh, routes) = table(&read("routes.txt"));
    let names: std::collections::HashMap<String, String> = routes
        .iter()
        .map(|r| {
            let short = &r[col(&rh, "route_short_name")];
            (r[col(&rh, "route_id")].clone(), if short.is_empty() { r[col(&rh, "route_long_name")].clone() } else { short.clone() })
        })
        .collect();
    let (th, trips) = table(&read("trips.txt"));
    let mut shape_route: std::collections::HashMap<String, String> = Default::default();
    for t in &trips {
        let s = t[col(&th, "shape_id")].clone();
        if !s.is_empty() {
            shape_route.entry(s).or_insert_with(|| names.get(&t[col(&th, "route_id")]).cloned().unwrap_or_default());
        }
    }
    let (sh, rows) = table(&read("shapes.txt"));
    let (ci, cla, clo, cs) = (col(&sh, "shape_id"), col(&sh, "shape_pt_lat"), col(&sh, "shape_pt_lon"), col(&sh, "shape_pt_sequence"));
    let mut by: std::collections::HashMap<String, Vec<(u32, f64, f64)>> = Default::default();
    for r in rows {
        by.entry(r[ci].clone()).or_default().push((r[cs].parse().unwrap_or(0), r[cla].parse().unwrap(), r[clo].parse().unwrap()));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut ids: Vec<&String> = by.keys().collect();
    ids.sort();
    for id in ids {
        let Some(route) = shape_route.get(id) else { continue };
        let mut pts = by[id].clone();
        pts.sort_by_key(|p| p.0);
        let line: Vec<(f64, f64)> = pts.iter().map(|p| (p.1, p.2)).collect();
        let key = format!("{route}|{line:?}");
        if seen.insert(key) {
            out.push((route.clone(), simplify(&line, 1.0)));
        }
    }
    out
}
