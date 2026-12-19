//! Makes one city's street map for walking (core/src/streets.rs) from an OpenStreetMap
//! extract of the city's area (.osm.pbf, cut by `osmium extract` in the workflow).
//!
//! Usage: make-streets <city id> <extract.osm.pbf> <osm date YYYY-MM-DD> <out streets.zip>
//!        [--bench N]  (also times street walks between N spread-out points, like stops)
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
use trainplanner_core::streets::{self, RawEdge, Streets, StreetWalks, Walker};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!("usage: make-streets <city id> <extract.osm.pbf> <osm date> <out.zip> [--bench N]");
        std::process::exit(2);
    }
    let (city, pbf, date, out) = (&args[1], &args[2], &args[3], &args[4]);
    let bench: Option<usize> = args.iter().position(|a| a == "--bench").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok());
    let t0 = Instant::now();
    let (nodes, edges) = match read(pbf) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{pbf}: {e}");
            std::process::exit(1);
        }
    };
    let read_s = t0.elapsed().as_secs_f64();
    let s = Streets::from_parts(city, date, &nodes, &edges);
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
    }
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

struct Way {
    refs: Vec<i64>,
    flags: u8,
}

/// Reads the walkable ways and makes junctions and edges.
fn read(path: &str) -> Result<(Vec<(i32, i32)>, Vec<RawEdge>), String> {
    // Pass 1: walkable ways.
    let mut ways: Vec<Way> = Vec::new();
    let mut used: HashMap<i64, u16> = HashMap::new();
    ElementReader::from_path(path)
        .map_err(|e| e.to_string())?
        .for_each(|el| {
            if let Element::Way(w) = el {
                let tags: HashMap<&str, &str> = w.tags().collect();
                if let Some(flags) = walk_flags(&tags) {
                    let refs: Vec<i64> = w.refs().collect();
                    if refs.len() >= 2 {
                        for (k, &r) in refs.iter().enumerate() {
                            // Ends count twice, so every end of a way is a junction.
                            let add = if k == 0 || k == refs.len() - 1 { 2 } else { 1 };
                            let c = used.entry(r).or_insert(0);
                            *c = c.saturating_add(add);
                        }
                        ways.push(Way { refs, flags });
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    // Pass 2: where those nodes are.
    let mut at: HashMap<i64, (i32, i32)> = HashMap::with_capacity(used.len());
    ElementReader::from_path(path)
        .map_err(|e| e.to_string())?
        .for_each(|el| {
            let (id, lat, lon) = match el {
                Element::Node(n) => (n.id(), n.lat(), n.lon()),
                Element::DenseNode(n) => (n.id(), n.lat(), n.lon()),
                _ => return,
            };
            if used.contains_key(&id) {
                at.insert(id, ((lat * 1e6).round() as i32, (lon * 1e6).round() as i32));
            }
        })
        .map_err(|e| e.to_string())?;

    // Junctions and the stretches between them.
    let mut junction: HashMap<i64, u32> = HashMap::new();
    let mut nodes: Vec<(i32, i32)> = Vec::new();
    let mut node_of = |id: i64, p: (i32, i32), nodes: &mut Vec<(i32, i32)>| -> u32 {
        *junction.entry(id).or_insert_with(|| {
            nodes.push(p);
            nodes.len() as u32 - 1
        })
    };
    let mut edges: Vec<RawEdge> = Vec::new();
    for w in &ways {
        // A node missing from the extract splits the way there.
        let mut run: Vec<(i64, (i32, i32))> = Vec::new();
        let flush = |run: &mut Vec<(i64, (i32, i32))>, edges: &mut Vec<RawEdge>, nodes: &mut Vec<(i32, i32)>, node_of: &mut dyn FnMut(i64, (i32, i32), &mut Vec<(i32, i32)>) -> u32| {
            if run.len() >= 2 {
                let mut start = 0;
                for k in 1..run.len() {
                    let last = k == run.len() - 1;
                    if last || used.get(&run[k].0).copied().unwrap_or(0) >= 2 {
                        let pts: Vec<(i32, i32)> = run[start..=k].iter().map(|r| r.1).collect();
                        let len_m: f64 = pts.windows(2).map(|p| metres(p[0], p[1])).sum();
                        if len_m > 0.0 {
                            let a = node_of(run[start].0, run[start].1, nodes);
                            let b = node_of(run[k].0, run[k].1, nodes);
                            let inner = simplify(&pts, 1.5);
                            edges.push(RawEdge { a, b, len_dm: (len_m * 10.0).round() as u32, flags: w.flags, points: inner });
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
    let (nodes, edges) = merge_through_nodes(nodes, edges);
    let (nodes, edges) = drop_small_pieces(nodes, edges, 300.0);
    Ok(sort_nodes(nodes, edges))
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
/// way, so the node goes and the graph is smaller.
fn merge_through_nodes(nodes: Vec<(i32, i32)>, mut edges: Vec<RawEdge>) -> (Vec<(i32, i32)>, Vec<RawEdge>) {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, e) in edges.iter().enumerate() {
        adj[e.a as usize].push(i);
        if e.b != e.a {
            adj[e.b as usize].push(i);
        }
    }
    let mut alive = vec![true; edges.len()];
    for v in 0..nodes.len() as u32 {
        let list = &adj[v as usize];
        if list.len() != 2 || list[0] == list[1] {
            continue;
        }
        let (e1, e2) = (list[0], list[1]);
        let (x1, x2) = (&edges[e1], &edges[e2]);
        if x1.flags != x2.flags || x1.a == x1.b || x2.a == x2.b {
            continue;
        }
        // e1 oriented to end at v, e2 to start at v.
        let mut first = edges[e1].clone();
        if first.a == v {
            std::mem::swap(&mut first.a, &mut first.b);
            first.points.reverse();
        }
        let mut second = edges[e2].clone();
        if second.b == v {
            std::mem::swap(&mut second.a, &mut second.b);
            second.points.reverse();
        }
        if first.a == second.b {
            continue; // would make a loop
        }
        let mut points = first.points;
        points.push(nodes[v as usize]);
        points.extend(second.points);
        edges[e1] = RawEdge { a: first.a, b: second.b, len_dm: first.len_dm + second.len_dm, flags: first.flags, points };
        alive[e2] = false;
        let y = second.b as usize;
        for k in adj[y].iter_mut() {
            if *k == e2 {
                *k = e1;
            }
        }
        adj[v as usize].clear();
    }
    let edges: Vec<RawEdge> = edges.into_iter().zip(alive).filter(|(_, a)| *a).map(|(e, _)| e).collect();
    (nodes, edges)
}

/// Leaves out pieces of path joined to nothing else with less than `min_m` metres in all.
fn drop_small_pieces(nodes: Vec<(i32, i32)>, edges: Vec<RawEdge>, min_m: f64) -> (Vec<(i32, i32)>, Vec<RawEdge>) {
    let mut parent: Vec<u32> = (0..nodes.len() as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for e in &edges {
        let (a, b) = (find(&mut parent, e.a), find(&mut parent, e.b));
        if a != b {
            parent[a as usize] = b;
        }
    }
    let mut total: HashMap<u32, u64> = HashMap::new();
    for e in &edges {
        *total.entry(find(&mut parent, e.a)).or_insert(0) += e.len_dm as u64;
    }
    let keep_edge: Vec<bool> = edges.iter().map(|e| total[&find(&mut parent, e.a)] as f64 / 10.0 >= min_m).collect();
    let edges: Vec<RawEdge> = edges.into_iter().zip(keep_edge).filter(|(_, k)| *k).map(|(e, _)| e).collect();
    renumber(nodes, edges)
}

/// Keeps only the nodes some edge uses, numbered afresh.
fn renumber(nodes: Vec<(i32, i32)>, mut edges: Vec<RawEdge>) -> (Vec<(i32, i32)>, Vec<RawEdge>) {
    let mut new_ix = vec![u32::MAX; nodes.len()];
    let mut out = Vec::new();
    for e in &mut edges {
        for v in [&mut e.a, &mut e.b] {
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
fn sort_nodes(nodes: Vec<(i32, i32)>, mut edges: Vec<RawEdge>) -> (Vec<(i32, i32)>, Vec<RawEdge>) {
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
        e.a = new_ix[e.a as usize];
        e.b = new_ix[e.b as usize];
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
        let e = |a, b, flags| RawEdge { a, b, len_dm: 100, flags, points: vec![] };
        let (_, merged) = merge_through_nodes(nodes.clone(), vec![e(0, 1, 0), e(1, 2, 0)]);
        assert_eq!(merged.len(), 1);
        assert_eq!((merged[0].a, merged[0].b, merged[0].len_dm), (0, 2, 200));
        assert_eq!(merged[0].points, vec![(0, 100)]);
        // Steps and a footpath stay apart, and so does a junction.
        assert_eq!(merge_through_nodes(nodes.clone(), vec![e(0, 1, 0), e(1, 2, streets::STEPS)]).1.len(), 2);
        assert_eq!(merge_through_nodes(nodes, vec![e(0, 1, 0), e(1, 2, 0), e(1, 3, 0)]).1.len(), 3);
    }
}
