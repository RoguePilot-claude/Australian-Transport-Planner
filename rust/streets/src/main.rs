//! Makes one city's street map for walking (core/src/streets.rs) from an OpenStreetMap
//! extract of the city's area (.osm.pbf, cut by `osmium extract` in the workflow).
//!
//! Usage: make-streets <city id> <extract.osm.pbf> <osm date YYYY-MM-DD> <out streets.zip>
//!        [--bench N]  (also times street walks between N spread-out points, like stops)
//!        [--dem heights.bil]  (heights for bike routes: an ESRI .bil grid with its .hdr,
//!                              made from the Copernicus DEM by the workflow)
//!
//! Beside the walking map it makes the bike layer (core/src/bikes.rs): the ways a bike may
//! use too (bike paths, and roads without footpaths, marked [streets::NO_FOOT] so walks keep
//! off them), what each is to ride (path, footpath, road and how busy, one way or not,
//! rough), and each junction's height and whether it has traffic lights. A stretch over a
//! hill gets a junction at the top, so the climb isn't lost between two junctions.
//!
//! Keeps the ways a person can walk on: footpaths, paths, steps, pedestrian streets and the
//! ordinary streets (most have footpaths that OpenStreetMap doesn't draw separately), not
//! motorways, and not ways marked foot=no or private. Junctions become the graph's nodes;
//! the stretch between two is one edge, with its full length and its shape simplified to
//! 1.5 m for drawing. Stretches joined end to end with nothing else meeting them are merged,
//! and small pieces cut off from everything else (under 300 m of path in all) are dropped.

use osmpbf::{Element, ElementReader};
use std::collections::HashMap;
use std::time::Instant;
use trainplanner_core::geo;
use trainplanner_core::map::LatLon;
use trainplanner_core::bikes::{self, BikeInfo, BikeMap, Profile, Rider};
use trainplanner_core::streets::{self, RawEdge, Streets, StreetWalks, Walker};

mod dem;
use dem::Dem;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!("usage: make-streets <city id> <extract.osm.pbf> <osm date> <out.zip> [--bench N]");
        std::process::exit(2);
    }
    let (city, pbf, date, out) = (&args[1], &args[2], &args[3], &args[4]);
    let bench: Option<usize> = args.iter().position(|a| a == "--bench").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok());
    let dem: Option<Dem> = args.iter().position(|a| a == "--dem").and_then(|i| args.get(i + 1)).and_then(|p| match Dem::open(p) {
        Ok(d) => Some(d),
        Err(e) => {
            eprintln!("{p}: {e} (making the map without heights)");
            None
        }
    });
    let t0 = Instant::now();
    let (nodes, edges, info) = match read(pbf, dem.as_ref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{pbf}: {e}");
            std::process::exit(1);
        }
    };
    let read_s = t0.elapsed().as_secs_f64();
    let mut s = Streets::from_parts(city, date, &nodes, &edges);
    s.set_bikes(info.clone());
    if let Err(e) = s.write(std::path::Path::new(out)) {
        eprintln!("{out}: {e}");
        std::process::exit(1);
    }
    let size = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    let points: usize = edges.iter().map(|e| e.points.len()).sum();
    let km: f64 = edges.iter().map(|e| e.len_dm as f64 / 10_000.0).sum();
    let steps = edges.iter().filter(|e| e.flags & streets::STEPS != 0).count();
    let no_wc = edges.iter().filter(|e| e.flags & streets::NO_WHEELCHAIR != 0).count();
    let yes_wc = edges.iter().filter(|e| e.flags & streets::WHEELCHAIR_YES != 0).count();
    let bike_only = edges.iter().filter(|e| e.flags & streets::NO_FOOT != 0).count();
    let km_kind = |k: u8| -> f64 { edges.iter().zip(&info.edge).filter(|(_, &b)| bikes::kind_of(b) == k).map(|(e, _)| e.len_dm as f64 / 10_000.0).sum() };
    let km_road = |st: u8| -> f64 {
        edges.iter().zip(&info.edge).filter(|(_, &b)| bikes::kind_of(b) == bikes::KIND_ROAD && bikes::stress_of(b) == st).map(|(e, _)| e.len_dm as f64 / 10_000.0).sum()
    };
    let named = info.edge_name.iter().filter(|&&k| k != 0).count();
    println!("bench: {city} names: {} names on {named} of {} stretches", info.names.len(), edges.len());
    let signals = info.node.iter().filter(|&&f| f & bikes::SIGNALS != 0).count();
    let heights = info.elev_dm.iter().filter(|&&h| h != bikes::NO_HEIGHT).count();
    println!(
        "bench: {city} bike layer: {:.0} km bike paths, {:.0} km footpaths, {:.0} km walk the bike, roads by stress 1-4: {:.0}/{:.0}/{:.0}/{:.0} km, \
         {bike_only} stretches for bikes only, {signals} junctions with lights, heights for {heights} of {} junctions",
        km_kind(bikes::KIND_PATH),
        km_kind(bikes::KIND_FOOTPATH),
        km_kind(bikes::KIND_WALK) + km_kind(bikes::KIND_STEPS),
        km_road(1),
        km_road(2),
        km_road(3),
        km_road(4),
        nodes.len()
    );
    println!(
        "bench: {city} streets file {:.1} MB, {} junctions, {} stretches, {} drawing points, {:.0} km of walkable way, \
         {steps} stretches of steps, {no_wc} marked not for wheelchairs, {yes_wc} marked for wheelchairs, made in {read_s:.0} s",
        size as f64 / 1_048_576.0,
        nodes.len(),
        edges.len(),
        points,
        km
    );
    // How long the phone takes to open it, and how much memory it takes.
    let t = Instant::now();
    let back = Streets::read(std::path::Path::new(out)).expect("read back");
    println!(
        "bench: {city} opening the file takes {:.2} s here, about {:.0} MB in memory",
        t.elapsed().as_secs_f64(),
        back.memory_bytes() as f64 / 1_048_576.0
    );
    if let Some(n) = bench {
        bench_walks(&back, &nodes, n);
        bench_bikes(&back, &nodes);
    }
}

/// Times bike routes between points 2 to 15 km apart, each kind, the way the app plans them.
fn bench_bikes(s: &Streets, nodes: &[(i32, i32)]) {
    let Some(m) = BikeMap::new(s) else {
        println!("bench: no bike layer read back");
        return;
    };
    let at = |v: usize| LatLon::new(nodes[v].0 as f64 / 1e6, nodes[v].1 as f64 / 1e6);
    let n = nodes.len();
    let mut tried = 0;
    let mut total_ms = 0.0;
    let mut worst_ms: f64 = 0.0;
    let mut said = false;
    for k in 0..12usize {
        let (a, b) = (at((k * 7919 * 104_729) % n), at((k * 15_485_863 + 31) % n));
        let d = geo::metres(a, b);
        if !(2000.0..=15_000.0).contains(&d) {
            continue;
        }
        for p in Profile::ALL {
            let t = Instant::now();
            let r = m.route(a, b, Rider { profile: p, ..Default::default() }, d * 3.0 + 3000.0);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            total_ms += ms;
            worst_ms = worst_ms.max(ms);
            tried += 1;
            if let (Some(r), true) = (&r, !said && p == Profile::Quieter) {
                // What the spoken directions say on a real route, to read in the log.
                said = true;
                let g = trainplanner_core::guidance::Guide::new(&m, r, "You've arrived.");
                println!("bench: directions, {} things to say:", g.maneuvers.len());
                for mv in g.maneuvers.iter().take(15) {
                    println!("bench:   {:.0} m: {}", mv.along_m, g.words(mv, None));
                }
            }
            if let Some(r) = r {
                println!(
                    "bench: bike {:.1} km apart, {}: {} min, {}, {} ({:.0}% off busy roads), {ms:.0} ms",
                    d / 1000.0,
                    p.name(),
                    r.minutes(),
                    r.distance_text(),
                    r.parts_text(),
                    r.calm_share() * 100.0
                );
            } else {
                println!("bench: bike {:.1} km apart, {}: no route, {ms:.0} ms", d / 1000.0, p.name());
            }
        }
    }
    println!("bench: bike routes: {tried} planned, {:.0} ms each on average, {worst_ms:.0} ms at worst", total_ms / tried.max(1) as f64);
}

/// Times street walks between `n` points spread over the map's junctions, about as many as a
/// city has stops, the way the app does it once per timetable.
fn bench_walks(s: &Streets, nodes: &[(i32, i32)], n: usize) {
    let step = (nodes.len() / n.max(1)).max(1);
    let stops: Vec<(u32, LatLon)> = nodes
        .iter()
        .step_by(step)
        .enumerate()
        .map(|(i, &(la, lo))| (i as u32, LatLon::new(la as f64 / 1e6 + 0.0001, lo as f64 / 1e6 + 0.0001)))
        .collect();
    let t = Instant::now();
    let walks = StreetWalks::compute(s, &stops, 400.0, 1000.0, "bench", |_| {});
    let secs = t.elapsed().as_secs_f64();
    let mut longer = Vec::new();
    for (i, a) in stops.iter().enumerate() {
        for b in stops.iter().skip(i + 1).take(50) {
            if let Some(Some(m)) = walks.metres(a.0, b.0, false) {
                let straight = geo::metres(a.1, b.1);
                if straight > 50.0 {
                    longer.push(m / straight);
                }
            }
        }
    }
    longer.sort_by(f64::total_cmp);
    let median = longer.get(longer.len() / 2).copied().unwrap_or(0.0);
    println!(
        "bench: walks between {} points: {} pairs in {secs:.1} s; street way is {median:.2} times the straight line (median)",
        stops.len(),
        walks.len()
    );
    let t = Instant::now();
    let mut w = Walker::new(s);
    let mut found = 0;
    for a in stops.iter().take(500) {
        if let Some(snap) = s.snap(a.1, 300.0, false) {
            w.search(snap, 2000.0, false);
            found += 1;
        }
    }
    println!("bench: one 2 km search from a place takes {:.1} ms ({found} tried)", t.elapsed().as_secs_f64() * 1000.0 / found.max(1) as f64);
}

/// Flags for a way, or None if it isn't walkable.
fn walk_flags(tags: &HashMap<&str, &str>) -> Option<u8> {
    let get = |k: &str| tags.get(k).copied().unwrap_or("");
    let foot = get("foot");
    let foot_yes = matches!(foot, "yes" | "designated" | "permissive");
    if matches!(foot, "no" | "private" | "use_sidepath") {
        return None;
    }
    if matches!(get("access"), "no" | "private") && !foot_yes {
        return None;
    }
    let highway = get("highway");
    // Driveways and farm tracks: nobody walks to a stop along them, and there are hundreds of
    // thousands (a third of Melbourne's map was driveways and tracks).
    if get("service") == "driveway" && !foot_yes {
        return None;
    }
    if matches!(highway, "track" | "bridleway") && !foot_yes {
        return None;
    }
    let platform = get("railway") == "platform" || get("public_transport") == "platform";
    let ok = match highway {
        "footway" | "path" | "pedestrian" | "steps" | "living_street" | "residential" | "service" | "unclassified" | "tertiary"
        | "tertiary_link" | "secondary" | "secondary_link" | "primary" | "primary_link" | "track" | "cycleway" | "bridleway"
        | "corridor" | "platform" | "road" | "elevator" => true,
        "trunk" | "trunk_link" => foot_yes || matches!(get("sidewalk"), "both" | "left" | "right" | "yes"),
        "motorway" | "motorway_link" => foot_yes,
        "" => platform,
        _ => false,
    };
    if !ok {
        return None;
    }
    let mut f = 0u8;
    if matches!(
        highway,
        "living_street" | "residential" | "service" | "unclassified" | "tertiary" | "tertiary_link" | "secondary" | "secondary_link"
            | "primary" | "primary_link" | "trunk" | "trunk_link" | "motorway" | "motorway_link" | "road"
    ) {
        f |= streets::ROAD;
    }
    if highway == "steps" {
        f |= streets::STEPS;
    }
    match get("wheelchair") {
        "no" => f |= streets::NO_WHEELCHAIR,
        "yes" | "designated" => f |= streets::WHEELCHAIR_YES,
        _ => {}
    }
    if matches!(
        get("surface"),
        "gravel" | "dirt" | "earth" | "ground" | "grass" | "sand" | "mud" | "unpaved" | "pebblestone" | "rock" | "woodchips"
    ) {
        f |= streets::ROUGH;
    }
    let incline = get("incline").trim_end_matches('%').trim_start_matches(['-', '+']);
    if incline.parse::<f64>().is_ok_and(|p| p > 8.0) {
        f |= streets::STEEP;
    }
    Some(f)
}

/// Walk flags for a way a bike may use but a person may not walk (a bike path marked
/// foot=no, a road with no footpath), or None if bikes can't use it either.
fn bike_only_flags(tags: &HashMap<&str, &str>) -> Option<u8> {
    let get = |k: &str| tags.get(k).copied().unwrap_or("");
    let bike_yes = matches!(get("bicycle"), "yes" | "designated" | "permissive" | "official");
    if matches!(get("bicycle"), "no" | "private" | "use_sidepath" | "dismount") {
        return None;
    }
    if matches!(get("access"), "no" | "private") && !bike_yes {
        return None;
    }
    if get("service") == "driveway" && !bike_yes {
        return None;
    }
    let ok = match get("highway") {
        "cycleway" | "path" | "footway" | "track" | "bridleway" => bike_yes || get("highway") == "cycleway",
        "trunk" | "trunk_link" | "primary" | "primary_link" | "secondary" | "secondary_link" | "tertiary" | "tertiary_link"
        | "unclassified" | "residential" | "service" | "road" | "living_street" => true,
        "motorway" | "motorway_link" => bike_yes,
        _ => false,
    };
    ok.then_some(streets::NO_FOOT | if is_road(get("highway")) { streets::ROAD } else { 0 })
}

fn is_road(highway: &str) -> bool {
    matches!(
        highway,
        "living_street" | "residential" | "service" | "unclassified" | "tertiary" | "tertiary_link" | "secondary" | "secondary_link"
            | "primary" | "primary_link" | "trunk" | "trunk_link" | "motorway" | "motorway_link" | "road"
    )
}

/// A speed limit in km/h from maxspeed ("50", "50 km/h", "AU:urban", "30 mph").
fn speed_kmh(v: &str) -> Option<f64> {
    let v = v.trim();
    match v {
        "AU:urban" | "NZ:urban" | "urban" => return Some(50.0),
        "AU:rural" | "NZ:rural" | "rural" => return Some(100.0),
        "walk" => return Some(10.0),
        _ => {}
    }
    let num: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let n: f64 = num.parse().ok()?;
    Some(if v.contains("mph") { n * 1.609 } else { n })
}

/// The bike layer's byte for a way that's on the map (`walkable` if people can walk it):
/// what it is to ride, how busy, which way, and rough or not (see core/src/bikes.rs). The
/// stress levels follow the usual "level of traffic stress" idea: how fast and how many
/// lanes of traffic, and whether there's a bike lane or a separated track.
fn bike_byte(tags: &HashMap<&str, &str>, walkable: bool) -> u8 {
    let get = |k: &str| tags.get(k).copied().unwrap_or("");
    let highway = get("highway");
    let bicycle = get("bicycle");
    let bike_yes = matches!(bicycle, "yes" | "designated" | "permissive" | "official");
    let rough = matches!(
        get("surface"),
        "gravel" | "dirt" | "earth" | "ground" | "grass" | "sand" | "mud" | "unpaved" | "pebblestone" | "rock" | "woodchips" | "fine_gravel" | "compacted"
    ) || matches!(get("tracktype"), "grade3" | "grade4" | "grade5")
        || matches!(get("smoothness"), "bad" | "very_bad" | "horrible" | "very_horrible" | "impassable");
    let any_cycleway = |val: &str| -> bool {
        ["cycleway", "cycleway:both", "cycleway:left", "cycleway:right"].iter().any(|k| get(k) == val)
    };
    let cycleway_starts = |pre: &str| -> bool {
        ["cycleway", "cycleway:both", "cycleway:left", "cycleway:right"].iter().any(|k| get(k).starts_with(pre))
    };
    // Which way bikes may go.
    let mut oneway: i8 = match get("oneway") {
        "yes" | "1" | "true" => 1,
        "-1" | "reverse" => -1,
        _ => 0,
    };
    if oneway == 0 && get("oneway") != "no" && (matches!(get("junction"), "roundabout" | "circular") || matches!(highway, "motorway" | "motorway_link")) {
        oneway = 1;
    }
    match get("oneway:bicycle") {
        "no" => oneway = 0,
        "yes" | "1" => oneway = 1,
        "-1" => oneway = -1,
        _ => {}
    }
    if cycleway_starts("opposite") || any_cycleway("contraflow") {
        oneway = 0;
    }
    let walk_kind = |k: u8| bikes::edge_byte(1, k, rough, 0);
    if highway == "steps" {
        return walk_kind(bikes::KIND_STEPS);
    }
    if matches!(bicycle, "no" | "dismount" | "private") || (matches!(get("access"), "no" | "private") && !bike_yes) {
        return walk_kind(bikes::KIND_WALK);
    }
    if highway == "cycleway" || (matches!(highway, "path" | "footway" | "pedestrian" | "bridleway" | "track") && bike_yes) {
        return bikes::edge_byte(1, bikes::KIND_PATH, rough, oneway);
    }
    if matches!(highway, "footway" | "path" | "pedestrian") {
        return walk_kind(bikes::KIND_FOOTPATH);
    }
    if !is_road(highway) {
        // Platforms, corridors, lifts and the like.
        let _ = walkable;
        return walk_kind(bikes::KIND_WALK);
    }
    let speed = get("maxspeed").pipe_speed().unwrap_or(match highway {
        "living_street" => 10.0,
        "service" => 30.0,
        "residential" | "unclassified" | "road" => 50.0,
        "tertiary" | "tertiary_link" | "secondary" | "secondary_link" => 60.0,
        "primary" | "primary_link" => 60.0,
        "trunk" | "trunk_link" => 80.0,
        _ => 100.0,
    });
    let lanes: u32 = get("lanes").parse().unwrap_or(if matches!(highway, "primary" | "trunk") { 4 } else { 2 });
    let per_dir = if oneway != 0 { lanes } else { lanes.div_ceil(2) };
    let track = any_cycleway("track") || get("cycleway") == "track" || get("bicycle_road") == "yes" || get("cyclestreet") == "yes";
    let lane = any_cycleway("lane") || cycleway_starts("lane") || any_cycleway("buffered_lane");
    let stress = if track || highway == "living_street" || speed <= 20.0 || get("service") == "parking_aisle" {
        1
    } else {
        match highway {
            "residential" | "unclassified" | "road" | "service" => {
                if speed <= 40.0 && per_dir <= 1 {
                    1
                } else if (speed <= 50.0 && per_dir <= 1) || (lane && speed <= 60.0) {
                    2
                } else {
                    3
                }
            }
            "tertiary" | "tertiary_link" => {
                if (lane && speed <= 60.0 && per_dir <= 1) || (speed <= 40.0 && per_dir <= 1) {
                    2
                } else if lane || (speed <= 50.0 && per_dir <= 1) {
                    3
                } else {
                    4
                }
            }
            "secondary" | "secondary_link" | "primary" | "primary_link" => {
                if speed <= 40.0 && per_dir <= 1 {
                    2
                } else if lane && speed <= 60.0 {
                    3
                } else {
                    4
                }
            }
            _ => 4,
        }
    };
    bikes::edge_byte(stress, bikes::KIND_ROAD, rough, oneway)
}

/// A road on a signed bike route: one step calmer, but a main road (stress 4) stays one.
fn calmer(b: u8) -> u8 {
    let st = bikes::stress_of(b);
    if bikes::kind_of(b) == bikes::KIND_ROAD && (2..=3).contains(&st) {
        (b & !bikes::STRESS_MASK) | (st - 2)
    } else {
        b
    }
}

trait PipeSpeed {
    fn pipe_speed(self) -> Option<f64>;
}
impl PipeSpeed for &str {
    fn pipe_speed(self) -> Option<f64> {
        speed_kmh(self)
    }
}

/// Whether a way is off the ground (a bridge, a tunnel): its middle's heights from the
/// terrain would be the river or the hill, not the way.
fn off_ground(tags: &HashMap<&str, &str>) -> bool {
    let get = |k: &str| tags.get(k).copied().unwrap_or("");
    !matches!(get("bridge"), "" | "no") || !matches!(get("tunnel"), "" | "no") || get("covered") == "yes" || matches!(get("layer"), "-1" | "-2" | "-3" | "-4" | "-5")
}

struct Way {
    refs: Vec<i64>,
    flags: u8,
    bike: u8,
    ground: bool,
    /// Index into the names plus one, 0 for none.
    name: u32,
}

/// A stretch with its bike byte (for its first node to its second).
#[derive(Clone, Debug, PartialEq)]
struct Edge {
    raw: RawEdge,
    bike: u8,
    name: u32,
}

impl Edge {
    /// The same stretch the other way round.
    fn flipped(mut self) -> Edge {
        std::mem::swap(&mut self.raw.a, &mut self.raw.b);
        self.raw.points.reverse();
        self.bike = bikes::reversed(self.bike);
        self
    }
}

/// Junctions, stretches and the bike layer.
type Graph = (Vec<(i32, i32)>, Vec<RawEdge>, BikeInfo);
/// Gives the node for an OSM node id, adding it at its position if new.
type NodeOf<'a> = dyn FnMut(i64, (i32, i32), &mut Vec<(i32, i32)>) -> u32 + 'a;

/// Reads the walkable (and rideable) ways and makes junctions and edges, with the bike layer.
fn read(path: &str, dem: Option<&Dem>) -> Result<Graph, String> {
    // Pass 0: ways on signed bike routes (route=bicycle relations), which count as a step
    // calmer: councils sign them along quieter streets.
    // Their names, too, for spoken directions on paths that have none of their own ("the
    // Capital City Trail").
    let mut signed: HashMap<i64, String> = HashMap::new();
    ElementReader::from_path(path)
        .map_err(|e| e.to_string())?
        .for_each(|el| {
            if let Element::Relation(r) = el {
                if r.tags().any(|(k, v)| k == "route" && (v == "bicycle" || v == "mtb")) {
                    let name = r.tags().find(|(k, _)| *k == "name").map(|(_, v)| v.to_string()).unwrap_or_default();
                    for m in r.members() {
                        if m.member_type == osmpbf::RelMemberType::Way {
                            let e = signed.entry(m.member_id).or_default();
                            if e.is_empty() {
                                e.clone_from(&name);
                            }
                        }
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let mut name_ix: HashMap<String, u32> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    // Pass 1: walkable and rideable ways.
    let mut ways: Vec<Way> = Vec::new();
    let mut used: HashMap<i64, u16> = HashMap::new();
    ElementReader::from_path(path)
        .map_err(|e| e.to_string())?
        .for_each(|el| {
            if let Element::Way(w) = el {
                let tags: HashMap<&str, &str> = w.tags().collect();
                let walk = walk_flags(&tags);
                if let Some(flags) = walk.or_else(|| bike_only_flags(&tags)) {
                    let mut bike = bike_byte(&tags, walk.is_some());
                    let route = signed.get(&w.id());
                    if route.is_some() {
                        bike = calmer(bike);
                    }
                    let own = tags.get("name").copied().unwrap_or("").trim();
                    let label = if own.is_empty() { route.map(|r| r.trim()).unwrap_or("") } else { own };
                    let name = if label.is_empty() {
                        0
                    } else {
                        *name_ix.entry(label.to_string()).or_insert_with(|| {
                            names.push(label.to_string());
                            names.len() as u32
                        })
                    };
                    let ground = !off_ground(&tags);
                    let refs: Vec<i64> = w.refs().collect();
                    if refs.len() >= 2 {
                        for (k, &r) in refs.iter().enumerate() {
                            // Ends count twice, so every end of a way is a junction.
                            let add = if k == 0 || k == refs.len() - 1 { 2 } else { 1 };
                            let c = used.entry(r).or_insert(0);
                            *c = c.saturating_add(add);
                        }
                        ways.push(Way { refs, flags, bike, ground, name });
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    // Pass 2: where those nodes are, and which have traffic lights.
    let mut at: HashMap<i64, (i32, i32)> = HashMap::with_capacity(used.len());
    let mut lights: Vec<(i32, i32)> = Vec::new();
    let is_lights = |k: &str, v: &str| (k == "highway" && v == "traffic_signals") || (k == "crossing" && matches!(v, "traffic_signals" | "signals"));
    ElementReader::from_path(path)
        .map_err(|e| e.to_string())?
        .for_each(|el| {
            let (id, lat, lon, signals) = match el {
                Element::Node(n) => (n.id(), n.lat(), n.lon(), n.tags().any(|(k, v)| is_lights(k, v))),
                Element::DenseNode(n) => (n.id(), n.lat(), n.lon(), n.tags().any(|(k, v)| is_lights(k, v))),
                _ => return,
            };
            if used.contains_key(&id) {
                let p = ((lat * 1e6).round() as i32, (lon * 1e6).round() as i32);
                at.insert(id, p);
                if signals {
                    lights.push(p);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    // Nodes on the ground (on some way that isn't a bridge or tunnel): their heights come
    // from the terrain; the others' are filled in from their neighbours.
    let mut on_ground: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
    for w in ways.iter().filter(|w| w.ground) {
        for r in &w.refs {
            if let Some(&p) = at.get(r) {
                on_ground.insert(p);
            }
        }
    }
    let height = |p: (i32, i32)| dem.and_then(|d| d.height(p.0 as f64 / 1e6, p.1 as f64 / 1e6));
    // Junctions kept at the top and bottom of hills, so merging doesn't lose the climb.
    let mut keep_ids: std::collections::HashSet<i64> = std::collections::HashSet::new();

    // Junctions and the stretches between them.
    let mut junction: HashMap<i64, u32> = HashMap::new();
    let mut nodes: Vec<(i32, i32)> = Vec::new();
    let mut node_of = |id: i64, p: (i32, i32), nodes: &mut Vec<(i32, i32)>| -> u32 {
        *junction.entry(id).or_insert_with(|| {
            nodes.push(p);
            nodes.len() as u32 - 1
        })
    };
    let mut edges: Vec<Edge> = Vec::new();
    for w in &ways {
        // A node missing from the extract splits the way there.
        let mut run: Vec<(i64, (i32, i32))> = Vec::new();
        let mut flush = |run: &mut Vec<(i64, (i32, i32))>, edges: &mut Vec<Edge>, nodes: &mut Vec<(i32, i32)>, node_of: &mut NodeOf| {
            if run.len() >= 2 {
                // Where the way tops a hill or bottoms out between junctions.
                let hills: Vec<usize> = if w.ground && dem.is_some() { hill_points(&run.iter().map(|r| r.1).collect::<Vec<_>>(), &height, 3.0) } else { Vec::new() };
                for &k in &hills {
                    keep_ids.insert(run[k].0);
                }
                let mut start = 0;
                for k in 1..run.len() {
                    let last = k == run.len() - 1;
                    if last || used.get(&run[k].0).copied().unwrap_or(0) >= 2 || hills.contains(&k) {
                        let pts: Vec<(i32, i32)> = run[start..=k].iter().map(|r| r.1).collect();
                        let len_m: f64 = pts.windows(2).map(|p| metres(p[0], p[1])).sum();
                        if len_m > 0.0 {
                            let a = node_of(run[start].0, run[start].1, nodes);
                            let b = node_of(run[k].0, run[k].1, nodes);
                            let inner = simplify(&pts, 1.5);
                            edges.push(Edge { raw: RawEdge { a, b, len_dm: (len_m * 10.0).round() as u32, flags: w.flags, points: inner }, bike: w.bike, name: w.name });
                        }
                        start = k;
                    }
                }
            }
            run.clear();
        };
        for &r in &w.refs {
            match at.get(&r) {
                Some(&p) => run.push((r, p)),
                None => flush(&mut run, &mut edges, &mut nodes, &mut node_of),
            }
        }
        flush(&mut run, &mut edges, &mut nodes, &mut node_of);
    }
    let kept: Vec<bool> = {
        let mut k = vec![false; nodes.len()];
        for id in &keep_ids {
            if let Some(&v) = junction.get(id) {
                k[v as usize] = true;
            }
        }
        k
    };
    let (nodes, edges) = merge_through_nodes(nodes, edges, &kept);
    let (nodes, edges) = drop_small_pieces(nodes, edges, 300.0);
    let (nodes, edges) = sort_nodes(nodes, edges);
    let mut info = bike_info(&nodes, &edges, &on_ground, &lights, dem.is_some().then_some(&height));
    info.edge_name = edges.iter().map(|e| e.name).collect();
    info.names = names;
    Ok((nodes, edges.into_iter().map(|e| e.raw).collect(), info))
}

/// The points of a way (by index, ends left out) where it turns from climbing to falling or
/// back by more than `tol` metres: the ends of each stretch then carry the hill's height.
/// Douglas-Peucker on the way's height against distance along it.
fn hill_points(pts: &[(i32, i32)], height: &dyn Fn((i32, i32)) -> Option<f64>, tol: f64) -> Vec<usize> {
    if pts.len() < 3 {
        return Vec::new();
    }
    let mut along = vec![0.0];
    for w in pts.windows(2) {
        along.push(along.last().unwrap() + metres(w[0], w[1]));
    }
    let h: Vec<Option<f64>> = pts.iter().map(|&p| height(p)).collect();
    let mut out = Vec::new();
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((i, j)) = stack.pop() {
        if j <= i + 1 {
            continue;
        }
        let (Some(hi), Some(hj)) = (h[i], h[j]) else { continue };
        let span = (along[j] - along[i]).max(1e-6);
        let mut worst = (0.0, i);
        for k in i + 1..j {
            if let Some(hk) = h[k] {
                let line = hi + (hj - hi) * (along[k] - along[i]) / span;
                let d = (hk - line).abs();
                if d > worst.0 {
                    worst = (d, k);
                }
            }
        }
        if worst.0 > tol {
            out.push(worst.1);
            stack.push((i, worst.1));
            stack.push((worst.1, j));
        }
    }
    out.sort_unstable();
    out
}

/// The bike layer for the finished graph: edge bytes, heights (from the terrain for nodes on
/// the ground, from their neighbours for the rest), and traffic lights at or within 25 m of
/// each junction.
fn bike_info(
    nodes: &[(i32, i32)],
    edges: &[Edge],
    on_ground: &std::collections::HashSet<(i32, i32)>,
    lights: &[(i32, i32)],
    height: Option<&dyn Fn((i32, i32)) -> Option<f64>>,
) -> BikeInfo {
    let n = nodes.len();
    let mut node = vec![0u8; n];
    // Lights: a grid of the junctions, about 110 m cells.
    let cell = |p: (i32, i32)| (p.0.div_euclid(1000), p.1.div_euclid(1000));
    let mut grid: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    for (v, &p) in nodes.iter().enumerate() {
        grid.entry(cell(p)).or_default().push(v as u32);
    }
    for &l in lights {
        let c = cell(l);
        for dy in -1..=1 {
            for dx in -1..=1 {
                if let Some(vs) = grid.get(&(c.0 + dy, c.1 + dx)) {
                    for &v in vs {
                        if metres(nodes[v as usize], l) <= 25.0 {
                            node[v as usize] |= bikes::SIGNALS;
                        }
                    }
                }
            }
        }
    }
    let mut elev_dm: Vec<i16> = Vec::new();
    if let Some(height) = height {
        elev_dm = nodes
            .iter()
            .map(|&p| if on_ground.contains(&p) { height(p).map_or(bikes::NO_HEIGHT, |h| (h * 10.0).round().clamp(-30_000.0, 30_000.0) as i16) } else { bikes::NO_HEIGHT })
            .collect();
        // Fill the rest from their neighbours, a few rounds.
        let mut adj: Vec<Vec<(u32, f64)>> = vec![Vec::new(); n];
        for e in edges {
            let len = (e.raw.len_dm as f64).max(1.0);
            adj[e.raw.a as usize].push((e.raw.b, len));
            adj[e.raw.b as usize].push((e.raw.a, len));
        }
        for _ in 0..30 {
            let mut changed = false;
            let snapshot = elev_dm.clone();
            for v in 0..n {
                if snapshot[v] != bikes::NO_HEIGHT {
                    continue;
                }
                let (mut sum, mut w) = (0.0, 0.0);
                for &(u, len) in &adj[v] {
                    let h = snapshot[u as usize];
                    if h != bikes::NO_HEIGHT {
                        sum += h as f64 / len;
                        w += 1.0 / len;
                    }
                }
                if w > 0.0 {
                    elev_dm[v] = (sum / w).round() as i16;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        // Any left (a piece all bridge): sea level is better than nothing known.
        for h in &mut elev_dm {
            if *h == bikes::NO_HEIGHT {
                *h = 0;
            }
        }
    }
    BikeInfo { edge: edges.iter().map(|e| e.bike).collect(), elev_dm, node, ..Default::default() }
}

fn metres(a: (i32, i32), b: (i32, i32)) -> f64 {
    geo::metres(LatLon::new(a.0 as f64 / 1e6, a.1 as f64 / 1e6), LatLon::new(b.0 as f64 / 1e6, b.1 as f64 / 1e6))
}

/// The points of `pts` (ends included) that a line within `tol` metres needs, without the
/// two ends.
fn simplify(pts: &[(i32, i32)], tol: f64) -> Vec<(i32, i32)> {
    if pts.len() <= 2 {
        return Vec::new();
    }
    let lat = pts[0].0 as f64 / 1e6;
    let kx = geo::m_per_deg_lon(lat) / 1e6;
    let ky = geo::M_PER_DEG_LAT / 1e6;
    let xy = |p: (i32, i32)| ((p.1 - pts[0].1) as f64 * kx, (p.0 - pts[0].0) as f64 * ky);
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((i, j)) = stack.pop() {
        if j <= i + 1 {
            continue;
        }
        let (ax, ay) = xy(pts[i]);
        let (bx, by) = xy(pts[j]);
        let (dx, dy) = (bx - ax, by - ay);
        let len = dx.hypot(dy);
        let mut worst = (0.0, i);
        for (k, &p) in pts.iter().enumerate().take(j).skip(i + 1) {
            let (px, py) = xy(p);
            let d = if len > 0.0 { ((px - ax) * dy - (py - ay) * dx).abs() / len } else { (px - ax).hypot(py - ay) };
            if d > worst.0 {
                worst = (d, k);
            }
        }
        if worst.0 > tol {
            keep[worst.1] = true;
            stack.push((i, worst.1));
            stack.push((worst.1, j));
        }
    }
    (1..pts.len() - 1).filter(|&k| keep[k]).map(|k| pts[k]).collect()
}

/// Joins two stretches that meet at a node nothing else meets, when they're the same kind of
/// way (for walking and for bikes, the same way round) and the node isn't one to keep (the
/// top of a hill), so the node goes and the graph is smaller.
fn merge_through_nodes(nodes: Vec<(i32, i32)>, mut edges: Vec<Edge>, keep: &[bool]) -> (Vec<(i32, i32)>, Vec<Edge>) {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, e) in edges.iter().enumerate() {
        adj[e.raw.a as usize].push(i);
        if e.raw.b != e.raw.a {
            adj[e.raw.b as usize].push(i);
        }
    }
    let mut alive = vec![true; edges.len()];
    for v in 0..nodes.len() as u32 {
        let list = &adj[v as usize];
        if list.len() != 2 || list[0] == list[1] || keep.get(v as usize).copied().unwrap_or(false) {
            continue;
        }
        let (e1, e2) = (list[0], list[1]);
        let (x1, x2) = (&edges[e1].raw, &edges[e2].raw);
        if x1.flags != x2.flags || x1.a == x1.b || x2.a == x2.b {
            continue;
        }
        // e1 oriented to end at v, e2 to start at v.
        let mut first = edges[e1].clone();
        if first.raw.a == v {
            first = first.flipped();
        }
        let mut second = edges[e2].clone();
        if second.raw.b == v {
            second = second.flipped();
        }
        if first.raw.a == second.raw.b || first.bike != second.bike || first.name != second.name {
            continue; // a loop, or different for bikes or by name
        }
        let mut points = first.raw.points;
        points.push(nodes[v as usize]);
        points.extend(second.raw.points);
        edges[e1] = Edge {
            raw: RawEdge { a: first.raw.a, b: second.raw.b, len_dm: first.raw.len_dm + second.raw.len_dm, flags: first.raw.flags, points },
            bike: first.bike,
            name: first.name,
        };
        alive[e2] = false;
        let y = second.raw.b as usize;
        for k in adj[y].iter_mut() {
            if *k == e2 {
                *k = e1;
            }
        }
        adj[v as usize].clear();
    }
    let edges: Vec<Edge> = edges.into_iter().zip(alive).filter(|(_, a)| *a).map(|(e, _)| e).collect();
    (nodes, edges)
}

/// Leaves out pieces of path joined to nothing else with less than `min_m` metres in all.
fn drop_small_pieces(nodes: Vec<(i32, i32)>, edges: Vec<Edge>, min_m: f64) -> (Vec<(i32, i32)>, Vec<Edge>) {
    let mut parent: Vec<u32> = (0..nodes.len() as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for e in &edges {
        let (a, b) = (find(&mut parent, e.raw.a), find(&mut parent, e.raw.b));
        if a != b {
            parent[a as usize] = b;
        }
    }
    let mut total: HashMap<u32, u64> = HashMap::new();
    for e in &edges {
        *total.entry(find(&mut parent, e.raw.a)).or_insert(0) += e.raw.len_dm as u64;
    }
    let keep_edge: Vec<bool> = edges.iter().map(|e| total[&find(&mut parent, e.raw.a)] as f64 / 10.0 >= min_m).collect();
    let edges: Vec<Edge> = edges.into_iter().zip(keep_edge).filter(|(_, k)| *k).map(|(e, _)| e).collect();
    renumber(nodes, edges)
}

/// Keeps only the nodes some edge uses, numbered afresh.
fn renumber(nodes: Vec<(i32, i32)>, mut edges: Vec<Edge>) -> (Vec<(i32, i32)>, Vec<Edge>) {
    let mut new_ix = vec![u32::MAX; nodes.len()];
    let mut out = Vec::new();
    for e in &mut edges {
        for v in [&mut e.raw.a, &mut e.raw.b] {
            if new_ix[*v as usize] == u32::MAX {
                new_ix[*v as usize] = out.len() as u32;
                out.push(nodes[*v as usize]);
            }
            *v = new_ix[*v as usize];
        }
    }
    (out, edges)
}

/// Puts nodes close on the map close in the list (by a Z-order curve), which keeps searches
/// in the phone's cache and the file's differences small.
fn sort_nodes(nodes: Vec<(i32, i32)>, mut edges: Vec<Edge>) -> (Vec<(i32, i32)>, Vec<Edge>) {
    let key = |p: (i32, i32)| {
        // About 1 m steps.
        let y = ((p.0 as i64 + 90_000_000) / 10) as u64;
        let x = ((p.1 as i64 + 180_000_000) / 10) as u64;
        let mut z = 0u64;
        for bit in 0..26 {
            z |= ((x >> bit) & 1) << (2 * bit);
            z |= ((y >> bit) & 1) << (2 * bit + 1);
        }
        z
    };
    let mut order: Vec<u32> = (0..nodes.len() as u32).collect();
    order.sort_by_key(|&v| key(nodes[v as usize]));
    let mut new_ix = vec![0u32; nodes.len()];
    for (k, &v) in order.iter().enumerate() {
        new_ix[v as usize] = k as u32;
    }
    let sorted = order.iter().map(|&v| nodes[v as usize]).collect();
    for e in &mut edges {
        e.raw.a = new_ix[e.raw.a as usize];
        e.raw.b = new_ix[e.raw.b as usize];
    }
    (sorted, edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walkable_ways() {
        let t = |pairs: &[(&'static str, &'static str)]| -> HashMap<&'static str, &'static str> { pairs.iter().copied().collect() };
        assert_eq!(walk_flags(&t(&[("highway", "footway")])), Some(0));
        assert_eq!(walk_flags(&t(&[("highway", "steps")])), Some(streets::STEPS));
        assert_eq!(walk_flags(&t(&[("highway", "motorway")])), None);
        assert_eq!(walk_flags(&t(&[("highway", "residential"), ("foot", "no")])), None);
        assert_eq!(walk_flags(&t(&[("highway", "service"), ("access", "private")])), None);
        assert_eq!(walk_flags(&t(&[("highway", "service"), ("access", "private"), ("foot", "yes")])), Some(streets::ROAD));
        assert_eq!(walk_flags(&t(&[("highway", "path"), ("wheelchair", "no")])), Some(streets::NO_WHEELCHAIR));
        assert_eq!(walk_flags(&t(&[("highway", "trunk")])), None);
        assert_eq!(walk_flags(&t(&[("highway", "trunk"), ("sidewalk", "both")])), Some(streets::ROAD));
        assert_eq!(walk_flags(&t(&[("railway", "platform")])), Some(0));
        assert_eq!(walk_flags(&t(&[("highway", "service"), ("service", "driveway")])), None);
        assert_eq!(walk_flags(&t(&[("highway", "service"), ("service", "parking_aisle")])), Some(streets::ROAD));
        assert_eq!(walk_flags(&t(&[("highway", "track")])), None);
        assert_eq!(walk_flags(&t(&[("highway", "track"), ("foot", "designated")])), Some(0));
        assert_eq!(walk_flags(&t(&[("highway", "path"), ("incline", "-12%")])), Some(streets::STEEP));
    }

    #[test]
    fn bike_layer_bytes() {
        let t = |pairs: &[(&'static str, &'static str)]| -> HashMap<&'static str, &'static str> { pairs.iter().copied().collect() };
        let b = |pairs: &[(&'static str, &'static str)]| bike_byte(&t(pairs), true);
        assert_eq!(bikes::kind_of(b(&[("highway", "cycleway")])), bikes::KIND_PATH);
        assert_eq!(bikes::kind_of(b(&[("highway", "footway")])), bikes::KIND_FOOTPATH);
        assert_eq!(bikes::kind_of(b(&[("highway", "footway"), ("bicycle", "designated")])), bikes::KIND_PATH);
        assert_eq!(bikes::kind_of(b(&[("highway", "footway"), ("bicycle", "no")])), bikes::KIND_WALK);
        assert_eq!(bikes::kind_of(b(&[("highway", "steps")])), bikes::KIND_STEPS);
        assert_eq!(bikes::stress_of(b(&[("highway", "residential")])), 2);
        assert_eq!(bikes::stress_of(b(&[("highway", "residential"), ("maxspeed", "40")])), 1);
        assert_eq!(bikes::stress_of(b(&[("highway", "primary"), ("maxspeed", "60"), ("lanes", "4")])), 4);
        assert_eq!(bikes::stress_of(b(&[("highway", "primary"), ("maxspeed", "60"), ("cycleway:left", "lane")])), 3);
        assert_eq!(bikes::stress_of(b(&[("highway", "secondary"), ("cycleway:both", "track")])), 1);
        assert_eq!(bikes::stress_of(b(&[("highway", "living_street")])), 1);
        assert_eq!(bikes::stress_of(b(&[("highway", "tertiary"), ("maxspeed", "AU:urban")])), 3);
        assert_ne!(b(&[("highway", "residential"), ("oneway", "yes")]) & bikes::ONLY_FORWARD, 0);
        assert_eq!(b(&[("highway", "residential"), ("oneway", "yes"), ("oneway:bicycle", "no")]) & (bikes::ONLY_FORWARD | bikes::ONLY_BACKWARD), 0);
        assert_ne!(b(&[("highway", "residential"), ("junction", "roundabout")]) & bikes::ONLY_FORWARD, 0);
        assert_ne!(b(&[("highway", "cycleway"), ("surface", "gravel")]) & bikes::ROUGH, 0);
        // A signed bike route along a residential street is calmer; a main road isn't.
        assert_eq!(bikes::stress_of(calmer(b(&[("highway", "residential")]))), 1);
        assert_eq!(bikes::stress_of(calmer(b(&[("highway", "primary"), ("lanes", "4")]))), 4);
        // On the map for bikes only.
        assert_eq!(bike_only_flags(&t(&[("highway", "cycleway"), ("foot", "no")])), Some(streets::NO_FOOT));
        assert_eq!(bike_only_flags(&t(&[("highway", "trunk")])), Some(streets::NO_FOOT | streets::ROAD));
        assert_eq!(bike_only_flags(&t(&[("highway", "motorway")])), None);
        assert_eq!(bike_only_flags(&t(&[("highway", "motorway"), ("bicycle", "yes")])), Some(streets::NO_FOOT | streets::ROAD));
        assert_eq!(bike_only_flags(&t(&[("highway", "trunk"), ("bicycle", "no")])), None);
    }

    #[test]
    fn hilltops_split_a_way() {
        // A way 400 m long, evenly up a 10 m hill and down again.
        let pts: Vec<(i32, i32)> = (0..5).map(|k| (-37_800_000, 144_960_000 + k * 1130)).collect();
        let h = |p: (i32, i32)| Some(10.0 - ((p.1 - 144_960_000) / 1130 - 2).abs() as f64 * 5.0);
        assert_eq!(hill_points(&pts, &h, 3.0), vec![2]);
        let flat = |_: (i32, i32)| Some(0.0);
        assert!(hill_points(&pts, &flat, 3.0).is_empty());
    }

    #[test]
    fn simplify_keeps_bends_and_drops_straight_points() {
        let p = |n: i32, e: i32| (-37_800_000 + n, 144_960_000 + e);
        // Straight east, 10 m steps (about 113 millionths of a degree of longitude).
        let line: Vec<(i32, i32)> = (0..5).map(|k| p(0, k * 113)).collect();
        assert!(simplify(&line, 1.5).is_empty());
        // A right angle keeps its corner.
        let corner = vec![p(0, 0), p(0, 565), p(-450, 565)];
        assert_eq!(simplify(&corner, 1.5), vec![p(0, 565)]);
    }

    #[test]
    fn two_stretches_through_a_plain_node_become_one() {
        let nodes = vec![(0, 0), (0, 100), (0, 200), (100, 100)];
        let e = |a, b, flags| Edge { raw: RawEdge { a, b, len_dm: 100, flags, points: vec![] }, bike: 0, name: 0 };
        let (_, merged) = merge_through_nodes(nodes.clone(), vec![e(0, 1, 0), e(1, 2, 0)], &[]);
        assert_eq!(merged.len(), 1);
        assert_eq!((merged[0].raw.a, merged[0].raw.b, merged[0].raw.len_dm), (0, 2, 200));
        assert_eq!(merged[0].raw.points, vec![(0, 100)]);
        // Steps and a footpath stay apart, and so does a junction.
        assert_eq!(merge_through_nodes(nodes.clone(), vec![e(0, 1, 0), e(1, 2, streets::STEPS)], &[]).1.len(), 2);
        assert_eq!(merge_through_nodes(nodes.clone(), vec![e(0, 1, 0), e(1, 2, 0), e(1, 3, 0)], &[]).1.len(), 3);
        // A hilltop stays.
        assert_eq!(merge_through_nodes(nodes.clone(), vec![e(0, 1, 0), e(1, 2, 0)], &[false, true]).1.len(), 2);
        // A one-way street on both sides of the node, the same way, joins; met head on, it doesn't.
        let ow = |a, b, way: i8| Edge { raw: RawEdge { a, b, len_dm: 100, flags: 0, points: vec![] }, bike: bikes::edge_byte(2, bikes::KIND_ROAD, false, way), name: 0 };
        let joined = merge_through_nodes(nodes.clone(), vec![ow(0, 1, 1), ow(2, 1, -1)], &[]).1;
        assert_eq!(joined.len(), 1);
        let j = &joined[0];
        let forward_from_0 = if j.raw.a == 0 { j.bike & bikes::ONLY_FORWARD != 0 } else { j.bike & bikes::ONLY_BACKWARD != 0 };
        assert!(forward_from_0, "still one way from 0 to 2");
        assert_eq!(merge_through_nodes(nodes, vec![ow(0, 1, 1), ow(2, 1, 1)], &[]).1.len(), 2);
    }
}
