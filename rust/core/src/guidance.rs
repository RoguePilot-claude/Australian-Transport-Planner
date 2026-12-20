//! Spoken directions for a bike or scooter route (see [crate::bikes]): the turns and
//! crossings along it, said in time as you ride.
//!
//! A [Guide] reads the route's junctions on the street map: which way the route turns, the
//! names of the streets and paths, and whether it goes across a road on the way. Australia
//! and New Zealand keep left, so going straight over a road, or turning right, takes you
//! across the roads between where you came from and where you go, sweeping clockwise; those
//! that are roads (not paths) are crossed. A crossing is said first, on its own words, when
//! you're on a path or footpath, or going straight across a road that isn't a lane: "Cross
//! Sydney Road at the lights, then turn left onto the Upfield bike path". A crossing a few
//! metres before a turn joins the turn's words, so it comes before them, not after.
//!
//! A [Navigator] follows the ride, fix by fix: where on the route you are, the next turn's
//! words once ahead of it (timed by your speed, earlier for a crossing) and again just before
//! it, how far to the next turn after a long stretch, when you're off the route (so the app
//! can plan again from where you are), and when you've arrived.

use crate::bikes::{kind_of, stress_of, BikeMap, BikeRoute, Part, Rider, Vehicle, KIND_PATH, KIND_ROAD};
use crate::geo;
use crate::map::LatLon;

/// How a route turns at a junction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Straight,
    SlightLeft,
    Left,
    SharpLeft,
    SlightRight,
    Right,
    SharpRight,
    UTurn,
}

impl Turn {
    /// A number for the riding screen's arrow: 0 straight on, 1 bear left, 2 left, 3 sharp
    /// left, 4 bear right, 5 right, 6 sharp right, 7 turn back.
    pub fn code(self) -> i32 {
        match self {
            Turn::Straight => 0,
            Turn::SlightLeft => 1,
            Turn::Left => 2,
            Turn::SharpLeft => 3,
            Turn::SlightRight => 4,
            Turn::Right => 5,
            Turn::SharpRight => 6,
            Turn::UTurn => 7,
        }
    }

    /// From the change of heading, degrees, positive to the right.
    fn from_angle(a: f64) -> Turn {
        let m = a.abs();
        let right = a > 0.0;
        match m {
            m if m < 20.0 => Turn::Straight,
            m if m < 45.0 => if right { Turn::SlightRight } else { Turn::SlightLeft },
            m if m < 125.0 => if right { Turn::Right } else { Turn::Left },
            m if m < 165.0 => if right { Turn::SharpRight } else { Turn::SharpLeft },
            _ => Turn::UTurn,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Turn::Straight => "go straight on",
            Turn::SlightLeft => "bear left",
            Turn::Left => "turn left",
            Turn::SharpLeft => "turn sharp left",
            Turn::SlightRight => "bear right",
            Turn::Right => "turn right",
            Turn::SharpRight => "turn sharp right",
            Turn::UTurn => "turn back",
        }
    }
}

/// A road crossed at a junction.
#[derive(Clone, Debug, PartialEq)]
pub struct Crossing {
    /// The road's name, if the map has one.
    pub name: Option<String>,
    pub lights: bool,
    /// How busy (1 to 4).
    pub stress: u8,
}

impl Crossing {
    fn words(&self) -> String {
        let road = match &self.name {
            Some(n) => n.clone(),
            None if self.stress >= 3 => "the main road".to_string(),
            None => "the road".to_string(),
        };
        if self.lights {
            format!("cross {road} at the lights")
        } else {
            format!("cross {road}")
        }
    }
}

/// What happens at one point of the route.
#[derive(Clone, Debug, PartialEq)]
pub struct Maneuver {
    pub at: LatLon,
    /// Metres along the route's line.
    pub along_m: f64,
    pub turn: Turn,
    /// A road to cross first.
    pub cross: Option<Crossing>,
    /// The name of the way after it, and what it is.
    pub onto: Option<String>,
    pub onto_part: Part,
    /// Getting off to walk (with the metres walked), or back on.
    pub walk_from_here: Option<f64>,
    pub ride_on: bool,
    /// Getting on for the first time: the ride started by walking the bike.
    pub first_on: bool,
    /// At traffic lights (for a turn on the road).
    pub lights: bool,
}

/// One junction the route turns or crosses at, before junctions close together are joined.
struct Raw {
    at: LatLon,
    along: f64,
    b_in: f64,
    b_out: f64,
    choice: bool,
    /// Another way here goes straighter on, or close to the way you take.
    straighter: bool,
    cross: Option<Crossing>,
    name_in: Option<String>,
    name_out: Option<String>,
    part_in: Part,
    part_out: Part,
    lights: bool,
}

/// A route's directions, and its line for following it.
#[derive(Clone, Debug, PartialEq)]
pub struct Guide {
    pub points: Vec<LatLon>,
    /// Metres along the line to each point.
    pub cum: Vec<f64>,
    pub maneuvers: Vec<Maneuver>,
    /// The first way's name and what it is, and the heading at the start.
    pub first_name: Option<String>,
    pub first_part: Part,
    pub heading: f64,
    /// Said on arriving: "You've arrived at Clifton Hill" or "Park the bike at Clifton Hill".
    pub end_text: String,
    pub vehicle: Vehicle,
    /// What the ride takes of a battery's range, metres, with a motor; and the route's metres.
    pub range_m: f64,
    pub metres: f64,
}

/// A street's name as it's said: the first of a list ("A Trail;B Trail"), capitals where the
/// map has none, a last word written short said in full ("Smith St" as "Smith Street"), and
/// nothing for a name that's only a number or a code.
pub fn tidy_name(raw: &str) -> Option<String> {
    let first = raw.split(';').next().unwrap_or("").trim();
    if first.is_empty() || !first.chars().any(|c| c.is_alphabetic()) {
        return None;
    }
    // A station's platform ("Platform 6") is no way to name: the train may well leave from
    // another, and saying one would send you to it.
    if first.to_ascii_lowercase().starts_with("platform") {
        return None;
    }
    let mut words: Vec<String> = first.split_whitespace().map(str::to_string).collect();
    if first.chars().all(|c| !c.is_uppercase()) {
        for w in &mut words {
            let mut c = w.chars();
            if let Some(f) = c.next() {
                *w = f.to_uppercase().collect::<String>() + c.as_str();
            }
        }
    }
    const SHORT: [(&str, &str); 18] = [
        ("St", "Street"), ("Rd", "Road"), ("Ave", "Avenue"), ("Av", "Avenue"), ("Hwy", "Highway"), ("Pde", "Parade"),
        ("Cres", "Crescent"), ("Ct", "Court"), ("Dr", "Drive"), ("Pl", "Place"), ("Tce", "Terrace"), ("Gr", "Grove"),
        ("Bvd", "Boulevard"), ("Blvd", "Boulevard"), ("Cl", "Close"), ("Ln", "Lane"), ("Hwy.", "Highway"), ("St.", "Street"),
    ];
    if words.len() > 1 {
        if let Some(last) = words.last_mut() {
            if let Some((_, full)) = SHORT.iter().find(|(s, _)| s == last) {
                *last = full.to_string();
            }
        }
    }
    Some(words.join(" "))
}

/// Degrees clockwise from north, from `a` to `b`.
fn bearing(a: LatLon, b: LatLon) -> f64 {
    let dx = (b.lon - a.lon) * geo::m_per_deg_lon(a.lat);
    let dy = (b.lat - a.lat) * geo::M_PER_DEG_LAT;
    dx.atan2(dy).to_degrees().rem_euclid(360.0)
}

/// Clockwise degrees from `a` to `b`, 0 to 360.
fn cw(a: f64, b: f64) -> f64 {
    (b - a).rem_euclid(360.0)
}

fn compass(h: f64) -> &'static str {
    const NAMES: [&str; 8] = ["north", "north-east", "east", "south-east", "south", "south-west", "west", "north-west"];
    NAMES[(((h + 22.5).rem_euclid(360.0)) / 45.0) as usize % 8]
}

/// Metres said aloud: "60 metres", "250 metres", "1.2 kilometres".
pub fn spoken_distance(m: f64) -> String {
    if m >= 950.0 {
        let km = (m / 100.0).round() / 10.0;
        if (km - km.round()).abs() < 0.05 {
            format!("{} kilometre{}", km.round(), if km.round() == 1.0 { "" } else { "s" })
        } else {
            format!("{km:.1} kilometres")
        }
    } else {
        let step = if m < 100.0 { 10.0 } else if m < 300.0 { 50.0 } else { 100.0 };
        format!("{} metres", ((m / step).round() * step).max(step) as i64)
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

impl Guide {
    /// The directions for `route` (as planned on `bm`), ending with `end_text`.
    pub fn new(bm: &BikeMap, route: &BikeRoute, end_text: &str) -> Guide {
        let s = bm.streets();
        let info = bm.info();
        let rider: Rider = route.rider;
        let node_at = |v: u32| LatLon::new(s.lat[v as usize] as f64 / 1e6, s.lon[v as usize] as f64 / 1e6);
        // The line to follow, edge by edge, so each junction's place along it is exact.
        let mut points: Vec<LatLon> = Vec::new();
        let mut ends: Vec<usize> = Vec::new(); // index in points where each ridden part ends
        let one_edge = route.path.len() == 1;
        if one_edge || route.path.is_empty() {
            points = route.points();
        } else {
            points.extend(route.pieces.first().and_then(|p| p.1.first().copied()));
            for r in &route.path {
                let len = s.len_dm[r.edge as usize];
                let dm = ((r.metres * 10.0).round() as u32).min(len);
                let (a, b) = match (r.end_node.is_some(), r.forward) {
                    (true, true) => (len - dm, len),
                    (true, false) => (dm, 0),
                    (false, true) => (0, dm),
                    (false, false) => (len, len - dm),
                };
                points.extend(s.edge_part(r.edge, a, b));
                ends.push(points.len().saturating_sub(1));
            }
            points.extend(route.pieces.last().and_then(|p| p.1.last().copied()));
        }
        // Points closer than half a metre to the one before go, keeping each end's index.
        let mut kept: Vec<LatLon> = Vec::new();
        let mut map_ix: Vec<usize> = Vec::with_capacity(points.len());
        for &p in &points {
            if kept.last().is_none_or(|l| geo::metres(*l, p) > 0.5) {
                kept.push(p);
            }
            map_ix.push(kept.len().saturating_sub(1));
        }
        let points = kept;
        let mut cum = vec![0.0];
        for w in points.windows(2) {
            cum.push(cum.last().unwrap() + geo::metres(w[0], w[1]));
        }
        // The heading leaving node v along edge e, over its first 15 m or so.
        let leave = |e: u32, v: u32| -> f64 {
            let len = s.len_dm[e as usize];
            let reach = len.min(150);
            let pts = if s.ea[e as usize] == v { s.edge_part(e, 0, reach) } else { s.edge_part(e, len, len - reach) };
            match (pts.first(), pts.last()) {
                (Some(&a), Some(&b)) if geo::metres(a, b) > 0.5 => bearing(a, b),
                _ => 0.0,
            }
        };
        let name = |e: u32| info.name(e).and_then(tidy_name);
        let off_road = |p: Part| matches!(p, Part::Path | Part::Footpath | Part::Walk);
        let road_stress = |e: u32| {
            let b = info.edge[e as usize];
            if kind_of(b) == KIND_ROAD { stress_of(b) } else { 0 }
        };
        // Traffic lights here: the map marks junctions within 25 m of a signal, so a lane
        // beside a signalled corner is marked too. Said only at a real intersection: four
        // ways or more, or three roads that aren't lanes.
        let lights_at = |v: u32| {
            if !bm.has_lights(v) {
                return false;
            }
            let ways: Vec<u32> = (s.adj_start[v as usize]..s.adj_start[v as usize + 1]).map(|k| s.adj[k as usize]).collect();
            ways.len() >= 4 || (ways.len() == 3 && ways.iter().all(|&e| road_stress(e) >= 2))
        };
        let mut raw: Vec<Raw> = Vec::new();
        for i in 0..route.path.len() {
            let Some(v) = route.path[i].end_node else { continue };
            let Some(next) = route.path.get(i + 1) else { continue };
            let (e_in, e_out) = (route.path[i].edge, next.edge);
            if e_in == e_out {
                continue;
            }
            let along = ends.get(i).and_then(|&k| map_ix.get(k)).and_then(|&k| cum.get(k)).copied().unwrap_or(0.0);
            let b_in = (leave(e_in, v) + 180.0).rem_euclid(360.0);
            let b_out = leave(e_out, v);
            let from = (b_in + 180.0).rem_euclid(360.0);
            let sweep = cw(from, b_out);
            let others: Vec<u32> =
                (s.adj_start[v as usize]..s.adj_start[v as usize + 1]).map(|k| s.adj[k as usize]).filter(|&e| e != e_in && e != e_out).collect();
            // Ways you could take instead: paths and roads, or more of what you turn onto.
            // A footpath beside a road isn't a choice to name.
            let kind_out = kind_of(info.edge[e_out as usize]);
            let ways: Vec<u32> = others
                .iter()
                .copied()
                .filter(|&e| {
                    let k = kind_of(info.edge[e as usize]);
                    k == KIND_PATH || k == KIND_ROAD || k == kind_out
                })
                .collect();
            let signed = |b: f64| {
                let a = cw(b_in, b);
                if a > 180.0 { a - 360.0 } else { a }
            };
            let ours = signed(b_out);
            let straighter = ways.iter().any(|&e| {
                let a = signed(leave(e, v));
                a.abs() < ours.abs() || (a - ours).abs() < 25.0
            });
            let (name_in, name_out) = (name(e_in), name(e_out));
            let (part_in, part_out) = (route.path[i].part, next.part);
            // Roads crossed: those between where you came from and where you go, clockwise,
            // not the one you're on.
            let crossed = others.iter().copied().filter(|&e| {
                let c = cw(from, leave(e, v));
                c > 5.0 && c < sweep - 5.0 && kind_of(info.edge[e as usize]) == KIND_ROAD && {
                    let n = name(e);
                    n.is_none() || (n != name_in && n != name_out)
                }
            });
            let busiest = crossed.max_by_key(|&e| road_stress(e));
            let riding_stress = road_stress(e_in).max(road_stress(e_out));
            let cross = busiest.and_then(|e| {
                let st = road_stress(e);
                // Off the road, every road crossed; on it, only one busier than yours.
                let wanted = off_road(part_in) || off_road(part_out) || st > riding_stress || st >= 3;
                wanted.then(|| Crossing { name: name(e), lights: lights_at(v), stress: st })
            });
            raw.push(Raw {
                at: node_at(v),
                along,
                b_in,
                b_out,
                choice: !ways.is_empty(),
                straighter,
                cross,
                name_in,
                name_out,
                part_in,
                part_out,
                lights: lights_at(v),
            });
        }
        // Junctions within 20 m of each other (a roundabout, the islands of a big
        // intersection, a path's dog-leg across a road) are one thing to do.
        let mut groups: Vec<Raw> = Vec::new();
        for r in raw {
            match groups.last_mut() {
                Some(g) if r.along - g.along < 30.0 => {
                    g.b_out = r.b_out;
                    g.choice |= r.choice;
                    g.straighter |= r.straighter;
                    if r.cross.as_ref().map_or(0, |c| c.stress) > g.cross.as_ref().map_or(0, |c| c.stress) {
                        g.cross = r.cross;
                    }
                    g.name_out = r.name_out;
                    g.part_out = r.part_out;
                    g.lights |= r.lights;
                }
                _ => groups.push(r),
            }
        }
        let mut out: Vec<Maneuver> = Vec::new();
        let mut walked_from: Option<usize> = None;
        for mut g in groups {
            let mut angle = cw(g.b_in, g.b_out);
            if angle > 180.0 {
                angle -= 360.0;
            }
            let turn = Turn::from_angle(angle);
            let walk_start = g.part_in != Part::Walk && g.part_out == Part::Walk;
            let walk_end = g.part_in == Part::Walk && g.part_out != Part::Walk;
            let renamed = g.name_out.is_some() && g.name_out != g.name_in;
            // A real turn is said; a gentle bend only where it's the way to tell apart from
            // another, or the name changes.
            let turns = g.choice && (angle.abs() >= 45.0 || (angle.abs() >= 15.0 && (renamed || g.straighter)));
            let joins = g.choice && renamed;
            // A crossing on its own is said for a busy road, or at lights. Side streets along
            // a path go unsaid.
            if !(turns || joins || walk_start || walk_end) {
                g.cross = g.cross.filter(|c| c.lights || c.stress >= 3);
            }
            if !(g.cross.is_some() || turns || joins || walk_start || walk_end) {
                continue;
            }
            // Turning back in the first few metres is where the route met the street just past
            // a corner, not something to do.
            if turns && turn == Turn::UTurn && g.along < 25.0 && g.cross.is_none() && !walk_start && !walk_end {
                continue;
            }
            if walk_start {
                walked_from = Some(out.len());
            }
            out.push(Maneuver {
                at: g.at,
                along_m: g.along,
                turn: if turns { turn } else { Turn::Straight },
                cross: g.cross,
                onto: if renamed { g.name_out } else { None },
                onto_part: g.part_out,
                walk_from_here: walk_start.then_some(0.0),
                ride_on: walk_end,
                first_on: walk_end && walked_from.is_none(),
                lights: g.lights,
            });
            if walk_end {
                if let Some(k) = walked_from.take() {
                    out[k].walk_from_here = Some(g.along - out[k].along_m);
                }
            }
        }
        let total = cum.last().copied().unwrap_or(0.0);
        if let Some(k) = walked_from {
            // Walking to the end.
            out[k].walk_from_here = Some(total - out[k].along_m);
        }
        // A crossing just before a turn goes with the turn.
        let mut k = 0;
        while k + 1 < out.len() {
            let close = out[k + 1].along_m - out[k].along_m < 40.0;
            if close && out[k].cross.is_some() && out[k].turn == Turn::Straight && out[k + 1].cross.is_none() && out[k].walk_from_here.is_none() && !out[k].ride_on {
                out[k + 1].cross = out[k].cross.take();
                out.remove(k);
            } else {
                k += 1;
            }
        }
        let heading = match (points.first(), points.iter().find(|&&p| geo::metres(points[0], p) > 15.0)) {
            (Some(&a), Some(&b)) => bearing(a, b),
            _ => 0.0,
        };
        let first = route.path.first();
        Guide {
            points,
            cum,
            maneuvers: out,
            first_name: first.and_then(|r| name(r.edge)),
            first_part: first.map_or(Part::QuietStreet, |r| r.part),
            heading,
            end_text: end_text.to_string(),
            vehicle: rider.vehicle,
            range_m: route.range_m(),
            metres: route.metres,
        }
    }

    pub fn total_m(&self) -> f64 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    fn thing(&self) -> &'static str {
        if self.vehicle == Vehicle::EScooter {
            "scooter"
        } else {
            "bike"
        }
    }

    fn way_words(name: &Option<String>, part: Part) -> String {
        match (name, part) {
            (Some(n), _) => n.clone(),
            (None, Part::Path) => "the bike path".into(),
            (None, Part::Footpath) => "the footpath".into(),
            (None, Part::Walk) => "the path".into(),
            (None, _) => "the street".into(),
        }
    }

    /// The words for maneuver `m`, with "In 200 metres, " ahead when `dist` is given.
    pub fn words(&self, m: &Maneuver, dist: Option<f64>) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(c) = &m.cross {
            parts.push(c.words());
        }
        if let Some(w) = m.walk_from_here {
            let how = if w >= 15.0 { format!(" for {}", spoken_distance(w)) } else { String::new() };
            parts.push(format!("get off and walk your {}{how}", self.thing()));
        }
        if m.ride_on {
            parts.push(if m.first_on { "get on and ride".into() } else { "get back on and ride".into() });
        }
        let turned = m.turn != Turn::Straight;
        if turned || m.onto.is_some() || parts.is_empty() {
            let mut t = if turned { m.turn.words().to_string() } else if m.cross.is_some() { "carry on".to_string() } else { "continue".to_string() };
            if turned && m.lights && m.cross.is_none() {
                t = format!("at the lights, {t}");
            }
            if m.onto.is_some() || m.onto_part == Part::Path || m.onto_part == Part::Footpath {
                t.push_str(&format!(" onto {}", Self::way_words(&m.onto, m.onto_part)));
            }
            parts.push(t);
        }
        let body = parts.join(", then ");
        match dist {
            Some(d) => format!("In {}, {body}.", spoken_distance(d)),
            None => format!("{}.", capital(&body)),
        }
    }

    /// Said on starting: which way to head, on what, and how far it is.
    pub fn start_words(&self, max_ride_m: Option<f64>) -> String {
        // Starting on a way that can't be ridden: walking first.
        let head = if self.first_part == Part::Walk { format!("Walk your {}", self.thing()) } else { "Head".to_string() };
        let mut s = format!(
            "{head} {} on {}. The ride is {}",
            compass(self.heading),
            Self::way_words(&self.first_name, self.first_part),
            spoken_distance(self.metres)
        );
        match max_ride_m {
            Some(max) if self.vehicle.motor() => {
                s.push_str(&format!(", about {} of your {} range.", spoken_distance(self.range_m), spoken_distance(max)));
            }
            _ => s.push('.'),
        }
        s
    }
}

/// Where `p` meets the line, looking at segments from index `from` whose distance along is
/// between `lo` and `hi`: (metres along, segment index). Falls back to the whole line.
fn project(points: &[LatLon], cum: &[f64], p: LatLon, from: usize, lo: f64, hi: f64) -> (f64, usize) {
    let mut best: Option<(f64, f64, usize)> = None;
    let kx = geo::m_per_deg_lon(p.lat);
    let ky = geo::M_PER_DEG_LAT;
    let look = |range: std::ops::Range<usize>, best: &mut Option<(f64, f64, usize)>| {
        for j in range {
            if j + 1 >= points.len() {
                break;
            }
            if cum[j + 1] < lo || cum[j] > hi {
                continue;
            }
            let (ax, ay) = ((points[j].lon - p.lon) * kx, (points[j].lat - p.lat) * ky);
            let (bx, by) = ((points[j + 1].lon - p.lon) * kx, (points[j + 1].lat - p.lat) * ky);
            let (dx, dy) = (bx - ax, by - ay);
            let seg = dx.hypot(dy);
            let t = if seg > 0.0 { (-(ax * dx + ay * dy) / (seg * seg)).clamp(0.0, 1.0) } else { 0.0 };
            let d = (ax + t * dx).hypot(ay + t * dy);
            if best.is_none_or(|b| d < b.0) {
                *best = Some((d, cum[j] + t * seg, j));
            }
        }
    };
    look(from..points.len(), &mut best);
    if best.is_none() {
        look(0..points.len(), &mut best);
    }
    best.map_or((0.0, 0), |b| (b.1, b.2))
}

/// A position from the phone.
#[derive(Clone, Copy, Debug)]
pub struct Fix {
    pub at: LatLon,
    pub accuracy_m: f64,
    /// Metres a second, when the phone says.
    pub speed_m_s: Option<f64>,
}

/// What a fix gives: words to say, a line to show, and whether you're off the route or there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Update {
    pub speak: Vec<String>,
    pub banner: String,
    pub off_route: bool,
    pub arrived: bool,
}

/// What the riding screen shows: the next thing to do, where you are and what's left.
#[derive(Clone, Debug, PartialEq)]
pub struct NavView {
    /// The next turn (None at the end).
    pub turn: Option<Turn>,
    /// A road to cross first, at the next thing.
    pub cross: bool,
    /// Getting off to walk at the next thing.
    pub walk: bool,
    /// The words for it, without the distance: "Cross Main Road at the lights, then turn left
    /// onto Quiet Street".
    pub text: String,
    /// Metres to it (to the end when no turn is left).
    pub to_next_m: f64,
    /// The way you're on.
    pub street: String,
    /// Metres of the ride left.
    pub left_m: f64,
    /// Range the rest takes with a motor, metres.
    pub range_left_m: f64,
    /// Which way the route goes here, degrees clockwise from north.
    pub heading: f64,
    /// Where you are on the route.
    pub at: LatLon,
}

/// Follows a ride along a [Guide].
#[derive(Clone, Debug)]
pub struct Navigator {
    pub guide: Guide,
    progress: f64,
    off: u32,
    far: Vec<bool>,
    near: Vec<bool>,
    told_on: Vec<bool>,
    arrived: bool,
    seen: bool,
}

impl Navigator {
    pub fn new(guide: Guide) -> Navigator {
        let n = guide.maneuvers.len();
        Navigator { guide, progress: 0.0, off: 0, far: vec![false; n], near: vec![false; n], told_on: vec![false; n + 1], arrived: false, seen: false }
    }

    /// Metres ridden along the route so far.
    pub fn progress(&self) -> f64 {
        self.progress
    }

    pub fn arrived(&self) -> bool {
        self.arrived
    }

    /// The next maneuver, as (index, metres to it).
    pub fn next(&self) -> Option<(usize, f64)> {
        self.guide.maneuvers.iter().enumerate().find(|(_, m)| m.along_m > self.progress + 3.0).map(|(i, m)| (i, m.along_m - self.progress))
    }

    /// The words for the start, and for the first turn if it's close.
    pub fn start(&mut self, max_ride_m: Option<f64>) -> Vec<String> {
        let mut out = vec![self.guide.start_words(max_ride_m)];
        if let Some((i, d)) = self.next() {
            out.push(self.guide.words(&self.guide.maneuvers[i], Some(d)));
            self.far[i] = true;
        }
        out
    }

    /// What the riding screen shows now.
    pub fn view(&self) -> NavView {
        let g = &self.guide;
        let total = g.total_m();
        let left = (total - self.progress).max(0.0);
        let at = point_at(&g.points, &g.cum, self.progress);
        let ahead = point_at(&g.points, &g.cum, (self.progress + 20.0).min(total));
        let heading = if geo::metres(at, ahead) > 1.0 { bearing(at, ahead) } else { g.heading };
        let passed = g.maneuvers.iter().rfind(|m| m.along_m <= self.progress + 3.0);
        // The way's name, or what it is when it has none ("Bike path").
        let shown = |name: &Option<String>, part: Part| match (name, part) {
            (Some(n), _) => n.clone(),
            (None, Part::Path) => "Bike path".to_string(),
            (None, Part::Footpath) => "Footpath".to_string(),
            (None, Part::Walk) => format!("Walking the {}", g.thing()),
            (None, Part::QuietStreet) => "Quiet street".to_string(),
            (None, _) => "Road".to_string(),
        };
        let street = match passed {
            // A turn onto a way with no new name stays on the name before it.
            Some(m) if m.onto.is_some() => shown(&m.onto, m.onto_part),
            Some(m) => g.maneuvers.iter().filter(|x| x.along_m <= m.along_m).rev().find_map(|x| x.onto.clone()).unwrap_or_else(|| shown(&g.first_name, m.onto_part)),
            None => shown(&g.first_name, g.first_part),
        };
        let (turn, cross, walk, text, to_next_m) = match self.next() {
            Some((i, d)) => {
                let m = &g.maneuvers[i];
                (Some(m.turn), m.cross.is_some(), m.walk_from_here.is_some(), g.words(m, None).trim_end_matches('.').to_string(), d)
            }
            None => (None, false, false, g.end_text.trim_end_matches('.').to_string(), left),
        };
        let range_left_m = if total > 0.0 { g.range_m * left / total } else { 0.0 };
        NavView { turn, cross, walk, text, to_next_m, street, left_m: left, range_left_m, heading, at }
    }

    fn banner(&self) -> String {
        match self.next() {
            Some((i, d)) => {
                let w = self.guide.words(&self.guide.maneuvers[i], None);
                let short = if d >= 950.0 { format!("{:.1} km", d / 1000.0) } else { format!("{} m", ((d / 10.0).round() * 10.0) as i64) };
                format!("{short} · {}", w.trim_end_matches('.'))
            }
            None => format!("{} m · {}", ((self.guide.total_m() - self.progress).max(0.0) / 10.0).round() as i64 * 10, self.guide.end_text),
        }
    }

    /// Takes a new position.
    pub fn update(&mut self, fix: &Fix) -> Update {
        let mut up = Update::default();
        if self.arrived {
            up.arrived = true;
            up.banner = self.guide.end_text.clone();
            return up;
        }
        let g = &self.guide;
        let (along, _) = project(&g.points, &g.cum, fix.at, 0, self.progress - 40.0, self.progress + 400.0);
        // How far the fix is from the line at that point.
        let on_line = point_at(&g.points, &g.cum, along);
        let away = geo::metres(on_line, fix.at);
        let limit = 30.0 + fix.accuracy_m.min(30.0);
        if away > limit {
            if fix.accuracy_m <= 40.0 {
                self.off += 1;
            }
            // Before the route has found you, being away from it is just getting to it.
            if self.off >= 3 && self.seen {
                up.off_route = true;
                up.banner = "Off the route".into();
                return up;
            }
            up.banner = self.banner();
            return up;
        }
        self.off = 0;
        self.seen = true;
        self.progress = self.progress.max(along);
        let total = self.guide.total_m();
        if total - self.progress < 20.0 {
            self.arrived = true;
            up.arrived = true;
            up.speak.push(self.guide.end_text.clone());
            up.banner = self.guide.end_text.clone();
            return up;
        }
        let speed = fix.speed_m_s.filter(|v| *v > 0.5).unwrap_or(4.0).clamp(1.0, 12.0);
        // After a turn, how far to the next, if it's a long way.
        let passed = self.guide.maneuvers.iter().filter(|m| m.along_m <= self.progress + 3.0).count();
        if passed > 0 && !self.told_on[passed] {
            self.told_on[passed] = true;
            let to_next = self.next().map_or(total - self.progress, |n| n.1);
            if to_next > 600.0 {
                let on = match self.guide.maneuvers.get(passed - 1) {
                    Some(m) => format!(" on {}", Guide::way_words(&m.onto, m.onto_part)),
                    None => String::new(),
                };
                up.speak.push(format!("Continue{on} for {}.", spoken_distance(to_next)));
            }
        }
        if let Some((i, d)) = self.next() {
            let m = &self.guide.maneuvers[i];
            let early = if m.cross.is_some() || m.walk_from_here.is_some() { speed * 3.0 + 10.0 } else { 0.0 };
            let near_at = (speed * 6.0).max(25.0) + early;
            let far_at = (speed * 20.0).clamp(120.0, 400.0);
            if !self.near[i] && d <= near_at {
                self.near[i] = true;
                self.far[i] = true;
                up.speak.push(self.guide.words(m, None));
                // The next thing close behind this one: no "In 50 metres" for it straight after.
                if let Some(n) = self.guide.maneuvers.get(i + 1) {
                    if n.along_m - m.along_m < 80.0 {
                        self.far[i + 1] = true;
                    }
                }
            } else if !self.far[i] && d <= far_at && d > near_at + 30.0 {
                self.far[i] = true;
                up.speak.push(self.guide.words(m, Some(d)));
            }
        }
        up.banner = self.banner();
        up
    }
}

/// The point `along` metres along the line.
fn point_at(points: &[LatLon], cum: &[f64], along: f64) -> LatLon {
    if points.is_empty() {
        return LatLon::new(f64::NAN, f64::NAN);
    }
    let j = cum.partition_point(|&c| c <= along).saturating_sub(1).min(points.len().saturating_sub(2));
    if points.len() < 2 {
        return points[0];
    }
    let seg = cum[j + 1] - cum[j];
    let t = if seg > 0.0 { ((along - cum[j]) / seg).clamp(0.0, 1.0) } else { 0.0 };
    LatLon::new(points[j].lat + (points[j + 1].lat - points[j].lat) * t, points[j].lon + (points[j + 1].lon - points[j].lon) * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bikes::{edge_byte, BikeInfo, Profile};
    use crate::city::City;
    use crate::streets::{RawEdge, Streets, ROAD};

    const LAT: f64 = -37.8;
    const LON: f64 = 144.95;

    /// Millionths of a degree for a point `n` metres north and `e` east of the corner.
    fn pt(n: f64, e: f64) -> (i32, i32) {
        (((LAT + n / geo::M_PER_DEG_LAT) * 1e6).round() as i32, ((LON + e / geo::m_per_deg_lon(LAT)) * 1e6).round() as i32)
    }

    fn ll(p: (i32, i32)) -> LatLon {
        LatLon::new(p.0 as f64 / 1e6, p.1 as f64 / 1e6)
    }

    /// Main Road runs west to east (W, X, E). A bike path comes up from the south (S) to X,
    /// crosses Main Road, and goes on north to N, 30 m past it, where Quiet Street goes west to
    /// Q and east to R.
    fn world() -> (Streets, Vec<(i32, i32)>) {
        let nodes = vec![
            pt(0.0, 0.0),     // 0 W
            pt(0.0, 300.0),   // 1 X
            pt(0.0, 600.0),   // 2 E
            pt(-300.0, 300.0), // 3 S
            pt(30.0, 300.0),  // 4 N
            pt(30.0, 0.0),    // 5 Q
            pt(30.0, 600.0),  // 6 R
        ];
        let e = |a: u32, b: u32, m: u32, flags: u8| RawEdge { a, b, len_dm: m * 10, flags, points: vec![] };
        let edges = vec![e(0, 1, 300, ROAD), e(1, 2, 300, ROAD), e(3, 1, 300, 0), e(1, 4, 30, 0), e(4, 5, 300, ROAD), e(4, 6, 300, ROAD)];
        let main = edge_byte(4, KIND_ROAD, false, 0);
        let path = edge_byte(1, KIND_PATH, false, 0);
        let quiet = edge_byte(2, KIND_ROAD, false, 0);
        let mut s = Streets::from_parts("melbourne", "2026-12-01", &nodes, &edges);
        s.set_bikes(BikeInfo {
            edge: vec![main, main, path, path, quiet, quiet],
            elev_dm: Vec::new(),
            node: vec![0, 1, 0, 0, 0, 0, 0], // lights at X
            names: vec!["Main Road".into(), "Merri Creek Trail".into(), "Quiet Street".into()],
            edge_name: vec![1, 1, 2, 2, 3, 3],
        });
        (s, nodes)
    }

    fn guide() -> (Guide, Vec<(i32, i32)>) {
        let (s, nodes) = world();
        let s: &'static Streets = Box::leak(Box::new(s));
        let bm = BikeMap::new(s).unwrap();
        let rider = Rider::for_city(City::Melbourne, Profile::Quieter, Vehicle::Bike, false);
        let r = bm.route(ll(nodes[3]), ll(nodes[5]), rider, 10_000.0).unwrap();
        (Guide::new(&bm, &r, "You've arrived."), nodes)
    }

    #[test]
    fn a_crossing_comes_before_the_turn() {
        let (g, _) = guide();
        assert_eq!(g.maneuvers.len(), 1, "{:#?}", g.maneuvers);
        let m = &g.maneuvers[0];
        assert_eq!(m.turn, Turn::Left);
        assert_eq!(m.cross.as_ref().unwrap().name.as_deref(), Some("Main Road"));
        assert_eq!(g.words(m, None), "Cross Main Road at the lights, then turn left onto Quiet Street.");
        assert_eq!(g.words(m, Some(212.0)), "In 200 metres, cross Main Road at the lights, then turn left onto Quiet Street.");
        assert!(g.start_words(None).starts_with("Head north on Merri Creek Trail. The ride is 600 metres"), "{}", g.start_words(None));
    }

    #[test]
    fn names_are_said_tidily() {
        assert_eq!(tidy_name("Capital City Trail;Main Yarra Trail").as_deref(), Some("Capital City Trail"));
        assert_eq!(tidy_name("smith st").as_deref(), Some("Smith Street"));
        assert_eq!(tidy_name("Hoddle Hwy").as_deref(), Some("Hoddle Highway"));
        assert_eq!(tidy_name("St Kilda Road").as_deref(), Some("St Kilda Road"));
        assert_eq!(tidy_name("123").as_deref(), None);
        assert_eq!(tidy_name(" ").as_deref(), None);
        assert_eq!(tidy_name("Platform 6").as_deref(), None);
    }

    #[test]
    fn the_riding_screen_shows_the_next_thing_and_whats_left() {
        let (g, _) = guide();
        let total = g.total_m();
        let mut nav = Navigator::new(g);
        nav.start(None);
        let v = nav.view();
        assert_eq!(v.turn, Some(Turn::Left));
        assert!(v.cross);
        assert_eq!(v.street, "Merri Creek Trail");
        assert!(v.text.starts_with("Cross Main Road at the lights, then turn left"), "{}", v.text);
        assert!((300.0..=331.0).contains(&v.to_next_m), "{}", v.to_next_m);
        assert!((v.heading - 0.0).abs() < 5.0 || (v.heading - 360.0).abs() < 5.0, "north: {}", v.heading);
        // Past the turn: on Quiet Street, heading west, the end next.
        let p = point_at(&nav.guide.points, &nav.guide.cum, 400.0);
        nav.update(&Fix { at: p, accuracy_m: 5.0, speed_m_s: Some(5.0) });
        let v = nav.view();
        assert_eq!(v.street, "Quiet Street");
        assert_eq!(v.turn, None);
        assert!((v.left_m - (total - 400.0)).abs() < 10.0, "{}", v.left_m);
        assert!((v.heading - 270.0).abs() < 5.0, "west: {}", v.heading);
    }

    #[test]
    fn riding_along_says_each_thing_once_and_in_time() {
        let (g, _) = guide();
        let total = g.total_m();
        let mut nav = Navigator::new(g);
        let mut said = nav.start(None);
        let mut d = 0.0;
        while d <= total + 5.0 {
            let p = point_at(&nav.guide.points, &nav.guide.cum, d);
            let up = nav.update(&Fix { at: p, accuracy_m: 5.0, speed_m_s: Some(5.0) });
            assert!(!up.off_route);
            said.extend(up.speak);
            d += 5.0;
        }
        assert!(nav.arrived());
        let crossings = said.iter().filter(|s| s.contains("ross Main Road")).count();
        assert_eq!(crossings, 2, "once ahead and once at it: {said:?}");
        assert!(said.iter().any(|s| s.starts_with("Cross Main Road at the lights, then turn left")), "{said:?}");
        assert_eq!(said.last().unwrap(), "You've arrived.");
    }

    #[test]
    fn going_the_wrong_way_is_noticed() {
        let (g, nodes) = guide();
        let mut nav = Navigator::new(g);
        nav.start(None);
        // On the route, then three fixes far off to the east.
        let up = nav.update(&Fix { at: ll(nodes[3]), accuracy_m: 5.0, speed_m_s: Some(4.0) });
        assert!(!up.off_route);
        let away = ll(pt(-300.0, 500.0));
        let ups: Vec<Update> = (0..3).map(|_| nav.update(&Fix { at: away, accuracy_m: 5.0, speed_m_s: Some(4.0) })).collect();
        assert!(!ups[1].off_route && ups[2].off_route);
    }

    #[test]
    fn distances_are_said_roundly() {
        assert_eq!(spoken_distance(63.0), "60 metres");
        assert_eq!(spoken_distance(212.0), "200 metres");
        assert_eq!(spoken_distance(640.0), "600 metres");
        assert_eq!(spoken_distance(1000.0), "1 kilometre");
        assert_eq!(spoken_distance(1260.0), "1.3 kilometres");
        assert_eq!(spoken_distance(4.0), "10 metres");
    }
}
