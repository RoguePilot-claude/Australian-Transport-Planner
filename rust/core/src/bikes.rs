//! Bike routes, ATP's own: planned offline on the city's street map (see [crate::streets]),
//! which since December 2026 carries a bike layer beside the walking map: for each stretch
//! of street or path, what it is to ride on (a bike path, a footpath, a road and how busy it
//! is), which way you may ride it, and whether it's rough; and for each junction, how high it
//! is and whether it has traffic lights.
//!
//! Three kinds of route, each from the same search with different costs:
//! - **Low stress** keeps off busy roads wherever another way exists, even a longer one, and
//!   crosses them at traffic lights where it can;
//! - **Quieter** prefers bike paths and quiet streets, but takes a busier road for a while
//!   when that saves a lot;
//! - **Fastest** goes the quickest way a bike may go.
//!
//! Each can avoid hills, and plan at an e-bike's speed. Where you may not ride (steps, a
//! footpath where the state doesn't allow riding on footpaths, a way marked no bikes, against
//! a one-way street) the route walks the bike, and says so.
//!
//! Map data © OpenStreetMap contributors, ODbL. Heights from the Copernicus DEM (GLO-30).

use crate::city::City;
use crate::geo;
use crate::map::{LatLon, MapLeg, MapLegKind};
use crate::streets::{Snap, Streets, NO_FOOT};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// The credit shown with bike routes.
pub const CREDIT: &str = "Bike routes: map data © OpenStreetMap contributors, ODbL; heights from the Copernicus DEM GLO-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018, provided under COPERNICUS by the European Union and ESA";

/// Edge byte: how busy the road is, 1 (no traffic to speak of) to 4 (a main road with no
/// room for bikes), stored as 0 to 3 in the two low bits.
pub const STRESS_MASK: u8 = 3;
/// Edge byte: what kind of way it is, in bits 2 to 4.
pub const KIND_SHIFT: u8 = 2;
/// A bike path or shared path (highway=cycleway, or a path marked for bikes).
pub const KIND_PATH: u8 = 0;
/// A footpath or path not marked for bikes: ridden where the state allows riding on
/// footpaths ([footpaths_allowed]), else walked.
pub const KIND_FOOTPATH: u8 = 1;
/// A street or road.
pub const KIND_ROAD: u8 = 2;
/// Somewhere you walk the bike: marked no bikes or dismount, a platform, a corridor.
pub const KIND_WALK: u8 = 3;
/// Steps: carry the bike.
pub const KIND_STEPS: u8 = 4;
/// Edge byte: unpaved (gravel, dirt, grass).
pub const ROUGH: u8 = 32;
/// Edge byte: bikes may only go from its first node to its second (a one-way street).
pub const ONLY_FORWARD: u8 = 64;
/// Edge byte: bikes may only go from its second node to its first.
pub const ONLY_BACKWARD: u8 = 128;

/// Node flag: traffic lights here or within a few metres.
pub const SIGNALS: u8 = 1;

/// A height not known (a junction only on a bridge or in a tunnel, before it's filled in).
pub const NO_HEIGHT: i16 = i16::MIN;

/// The edge byte for a stretch: `stress` 1 to 4, `kind` one of the KIND_ values, and
/// `oneway` 1 (first node to second only), -1 (second to first only) or 0.
pub fn edge_byte(stress: u8, kind: u8, rough: bool, oneway: i8) -> u8 {
    let mut b = (stress.clamp(1, 4) - 1) | (kind & 7) << KIND_SHIFT;
    if rough {
        b |= ROUGH;
    }
    match oneway {
        1 => b |= ONLY_FORWARD,
        -1 => b |= ONLY_BACKWARD,
        _ => {}
    }
    b
}

pub fn stress_of(b: u8) -> u8 {
    (b & STRESS_MASK) + 1
}

pub fn kind_of(b: u8) -> u8 {
    (b >> KIND_SHIFT) & 7
}

/// The same stretch's byte the other way round (its one-way bits swapped).
pub fn reversed(b: u8) -> u8 {
    (b & !(ONLY_FORWARD | ONLY_BACKWARD)) | if b & ONLY_FORWARD != 0 { ONLY_BACKWARD } else { 0 } | if b & ONLY_BACKWARD != 0 { ONLY_FORWARD } else { 0 }
}

/// Whether adults may ride on footpaths in `city`'s state: yes in Queensland, South Australia,
/// Western Australia, Tasmania and the ACT; not in Victoria or New South Wales (only riders
/// under 13 or 16 and the adults with them), nor in New Zealand.
pub fn footpaths_allowed(city: City) -> bool {
    matches!(city, City::Brisbane | City::Adelaide | City::Perth | City::Hobart | City::Canberra)
}

/// What a full-size bike may ride on in `city`, from each operator's own rules (December
/// 2026): trains everywhere they run but Hobart (whose rules weren't found, so its trips
/// park the bike), Sydney's and Canberra's light rail, and ferries where allowed. Not
/// trams in Melbourne or Brisbane's G:link, and not buses (folding bikes aside).
///
/// E-scooters (factory made, switched off): Melbourne's trains, Brisbane's trains and ferries,
/// Perth's trains and ferries, Canberra's light rail; not Adelaide's or Hobart's services,
/// and Auckland's rules weren't checked, so none there.
///
/// `trams_buses`: an e-scooter in Victoria may go on trams and buses too, by the user's own
/// choice (Settings > Trips), as people there do though the official rules say trains only.
pub fn on_board_modes(city: City, vehicle: Vehicle, trams_buses: bool) -> &'static [crate::gtfs::Mode] {
    use crate::gtfs::Mode::*;
    if vehicle == Vehicle::EScooter {
        return match city {
            City::Melbourne if trams_buses => &[Train, Tram, Bus],
            City::Melbourne => &[Train],
            City::Brisbane | City::Perth => &[Train, Ferry],
            City::Canberra => &[Tram],
            _ => &[],
        };
    }
    match city {
        City::Melbourne | City::Adelaide => &[Train],
        City::Sydney => &[Train, Tram, Ferry],
        City::Brisbane | City::Perth | City::Auckland => &[Train, Ferry],
        City::Canberra => &[Tram],
        City::Hobart => &[],
    }
}

/// Whether a bike may board `mode` at `secs` after midnight on `date` in `city`. Perth has no
/// bikes on trains going the busy way in the weekday peaks (7 to 9 am towards the city, 4:30
/// to 6:30 pm away from it); not knowing the way here, the whole peak is left out.
pub fn on_board_at(city: City, vehicle: Vehicle, trams_buses: bool, mode: crate::gtfs::Mode, date: crate::Date, secs: crate::Seconds) -> bool {
    if !on_board_modes(city, vehicle, trams_buses).contains(&mode) {
        return false;
    }
    let weekday = date.weekday() < 5;
    let t = secs.rem_euclid(86_400);
    if city == City::Perth && mode == crate::gtfs::Mode::Train && weekday {
        let am = (7 * 3600..9 * 3600).contains(&t);
        let pm = (16 * 3600 + 1800..18 * 3600 + 1800).contains(&t);
        return !(am || pm);
    }
    true
}

/// What to know before taking the bike on board in `city`, in a line.
pub fn on_board_note(city: City, vehicle: Vehicle, trams_buses: bool) -> &'static str {
    if vehicle == Vehicle::EScooter {
        return match city {
            City::Melbourne if trams_buses => "Trams and buses too, as you chose: the official rules allow factory-made e-scooters on trains only, switched off.",
            City::Melbourne => "Factory-made e-scooters go on trains switched off, not trams or buses. Converted ones are banned.",
            City::Brisbane => "E-scooters go on trains and CityCat ferries, not buses or the G:link.",
            City::Perth => "E-scooters go on trains and ferries, with the same peak rules as bikes.",
            City::Canberra => "Light rail takes e-scooters up to 25 kg.",
            _ => "",
        };
    }
    match city {
        City::Melbourne => "Bikes go on trains, not trams or buses. Keep clear of busy carriages in the peak.",
        City::Sydney => "Bikes ride free on trains, Metro, ferries and light rail, not buses. Best outside the peak.",
        City::Brisbane => "Board the first or last carriage, two bikes at most each. Not on buses or the G:link.",
        City::Adelaide => "Bikes go on trains only, in the wheelchair space. Weekdays before 9 am and 3 to 6 pm the bike needs a peak concession fare.",
        City::Perth => "No bikes on trains the busy way in the weekday peaks, nor into Perth, Perth Underground or Elizabeth Quay then. Not on buses.",
        City::Canberra => "Light rail has four bike racks a vehicle, through the middle doors.",
        City::Auckland => "Bikes ride free on trains and ferries, not buses.",
        City::Hobart => "",
    }
}

/// The bike layer of a street map: one byte per edge, and per node its height (decimetres;
/// empty when the map was made without heights) and flags.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BikeInfo {
    pub edge: Vec<u8>,
    pub elev_dm: Vec<i16>,
    pub node: Vec<u8>,
    /// Street and path names, for spoken directions (a third zip entry, `names.bin`, from
    /// December 2026's second map on): each edge's name as an index into `names` plus one,
    /// 0 for none. Both empty when the map has no names.
    pub names: Vec<String>,
    pub edge_name: Vec<u32>,
}

#[derive(Serialize, Deserialize, Default)]
struct NamesPacked {
    version: u32,
    names: Vec<String>,
    edge_name: Vec<u32>,
}

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Default)]
struct Packed {
    version: u32,
    edge: Vec<u8>,
    /// Heights as differences from the node before.
    elev_d: Vec<i32>,
    node: Vec<u8>,
}

fn options() -> impl bincode::Options {
    use bincode::Options;
    bincode::DefaultOptions::new().with_varint_encoding().with_limit(1 << 28)
}

impl BikeInfo {
    pub fn memory_bytes(&self) -> usize {
        self.edge.len() + self.elev_dm.len() * 2 + self.node.len() + self.edge_name.len() * 4 + self.names.iter().map(|n| n.len() + 24).sum::<usize>()
    }

    /// Edge `e`'s name, if it has one.
    pub fn name(&self, e: u32) -> Option<&str> {
        let k = *self.edge_name.get(e as usize)?;
        if k == 0 {
            return None;
        }
        self.names.get(k as usize - 1).map(|s| s.as_str())
    }

    /// The names entry for the file, edges in `order`; None when there are no names.
    pub(crate) fn packed_names(&self, order: &[usize]) -> Option<Result<Vec<u8>, String>> {
        use bincode::Options;
        if self.edge_name.is_empty() {
            return None;
        }
        let p = NamesPacked { version: VERSION, names: self.names.clone(), edge_name: order.iter().map(|&e| self.edge_name[e]).collect() };
        Some(options().serialize(&p).map_err(|e| e.to_string()))
    }

    /// Adds the names entry read from the file (edges in file order, as the map is read).
    pub(crate) fn add_names(&mut self, bytes: &[u8]) -> Result<(), String> {
        use bincode::Options;
        let p: NamesPacked = options().deserialize(bytes).map_err(|e| e.to_string())?;
        if p.version != VERSION || p.edge_name.len() != self.edge.len() || p.edge_name.iter().any(|&k| k as usize > p.names.len()) {
            return Err("names don't fit the street map".into());
        }
        self.names = p.names;
        self.edge_name = p.edge_name;
        Ok(())
    }

    pub fn has_heights(&self) -> bool {
        !self.elev_dm.is_empty()
    }

    /// For the file: edges in `order` (the street map file's order).
    pub(crate) fn packed(&self, order: &[usize]) -> Result<Vec<u8>, String> {
        use bincode::Options;
        let mut p = Packed { version: VERSION, node: self.node.clone(), ..Default::default() };
        p.edge = order.iter().map(|&e| self.edge[e]).collect();
        let mut last = 0i32;
        for &h in &self.elev_dm {
            p.elev_d.push(h as i32 - last);
            last = h as i32;
        }
        options().serialize(&p).map_err(|e| e.to_string())
    }

    /// From the file, for a street map of `nodes` nodes and `edges` edges.
    pub(crate) fn unpacked(bytes: &[u8], nodes: usize, edges: usize) -> Result<BikeInfo, String> {
        use bincode::Options;
        let p: Packed = options().deserialize(bytes).map_err(|e| e.to_string())?;
        if p.version != VERSION {
            return Err(format!("bike layer version {}", p.version));
        }
        if p.edge.len() != edges || p.node.len() != nodes || !(p.elev_d.is_empty() || p.elev_d.len() == nodes) {
            return Err("bike layer doesn't fit the street map".into());
        }
        let mut elev_dm = Vec::with_capacity(p.elev_d.len());
        let mut last = 0i32;
        for d in p.elev_d {
            last = last.wrapping_add(d);
            elev_dm.push(last.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
        }
        Ok(BikeInfo { edge: p.edge, elev_dm, node: p.node, ..Default::default() })
    }
}

/// Which kind of route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum Profile {
    LowStress,
    #[default]
    Quieter,
    Fastest,
    /// Few turns, few roads to cross and stop for, and few hills: a steady ride that keeps
    /// its speed (Rogue's idea), not the shortest.
    Efficient,
}

impl Profile {
    pub const ALL: [Profile; 4] = [Profile::LowStress, Profile::Quieter, Profile::Fastest, Profile::Efficient];

    pub fn name(self) -> &'static str {
        match self {
            Profile::LowStress => "Low stress",
            Profile::Quieter => "Quieter",
            Profile::Fastest => "Fastest",
            Profile::Efficient => "Efficient",
        }
    }

    /// Seconds a turn counts as (slowing down for it and getting going again), and a stop at
    /// traffic lights: only Efficient counts them.
    fn turn(self) -> f64 {
        if self == Profile::Efficient { 8.0 } else { 0.0 }
    }

    fn lights(self) -> f64 {
        if self == Profile::Efficient { 15.0 } else { 0.0 }
    }

    /// What a second on a road of each stress counts as, against a second on a bike path.
    fn road(self, stress: u8) -> f64 {
        let t: [f64; 4] = match self {
            Profile::LowStress => [1.0, 1.4, 4.0, 12.0],
            Profile::Quieter => [1.0, 1.15, 1.8, 3.5],
            Profile::Fastest => [1.0, 1.0, 1.05, 1.15],
            Profile::Efficient => [1.0, 1.05, 1.25, 1.6],
        };
        t[(stress.clamp(1, 4) - 1) as usize]
    }

    fn path(self) -> f64 {
        match self {
            Profile::Fastest | Profile::Efficient => 1.0,
            _ => 0.95,
        }
    }

    /// Riding a footpath, among people walking.
    fn footpath(self) -> f64 {
        match self {
            Profile::LowStress => 1.3,
            Profile::Quieter => 1.4,
            Profile::Fastest => 1.2,
            Profile::Efficient => 1.3,
        }
    }

    fn walk(self) -> f64 {
        match self {
            Profile::LowStress => 1.2,
            Profile::Quieter => 1.3,
            Profile::Fastest => 1.0,
            Profile::Efficient => 1.6,
        }
    }

    /// Seconds a crossing of a busy road without lights counts as.
    fn crossing(self) -> f64 {
        match self {
            Profile::LowStress => 60.0,
            Profile::Quieter => 20.0,
            Profile::Fastest => 0.0,
            Profile::Efficient => 25.0,
        }
    }
}

/// What you ride.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum Vehicle {
    #[default]
    Bike,
    EBike,
    EScooter,
}

impl Vehicle {
    pub const ALL: [Vehicle; 3] = [Vehicle::Bike, Vehicle::EBike, Vehicle::EScooter];

    pub fn key(self) -> &'static str {
        match self {
            Vehicle::Bike => "bike",
            Vehicle::EBike => "ebike",
            Vehicle::EScooter => "escooter",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Vehicle::EScooter => "Scooter",
            _ => "Bike",
        }
    }

    /// Whether a motor helps, so hills use up the battery's range.
    pub fn motor(self) -> bool {
        self != Vehicle::Bike
    }
}

/// Whether a private e-scooter may be ridden in public in `city`'s state. Not in New South
/// Wales, where they're kept to private property (hire scooters in trial areas aside).
pub fn scooters_allowed(city: City) -> bool {
    city != City::Sydney
}

/// Who's riding, and how: the kind of route, and what the state's rules let them ride on and
/// how fast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rider {
    pub profile: Profile,
    pub vehicle: Vehicle,
    pub avoid_hills: bool,
    /// Whether riding on footpaths is allowed ([footpaths_allowed], or the e-scooter rules).
    pub footpaths: bool,
    /// Riding speeds on the flat, metres a second: on roads, on bike paths, on footpaths.
    pub road_m_s: f64,
    pub path_m_s: f64,
    pub footpath_m_s: f64,
    /// The busiest road it may ride on (1 to 4); busier ones are walked.
    pub road_max_stress: u8,
}

impl Default for Rider {
    fn default() -> Self {
        Rider {
            profile: Profile::default(),
            vehicle: Vehicle::Bike,
            avoid_hills: false,
            footpaths: false,
            road_m_s: RIDE_M_PER_S,
            path_m_s: RIDE_M_PER_S,
            footpath_m_s: FOOTPATH_M_PER_S,
            road_max_stress: 4,
        }
    }
}

impl Rider {
    /// The rider in `city`. E-scooters follow each state's rules (December 2026, from WestCycle's
    /// state by state table and the NRMA): Victoria not on footpaths, roads up to 60 km/h, 20
    /// km/h; Queensland footpaths at 12 km/h, local roads up to 50 km/h; Western Australia
    /// footpaths at 10, roads up to 50; South Australia footpaths and shared paths at 10, roads
    /// up to 50; Tasmania and the ACT footpaths at 15, roads up to 50 (the ACT only where
    /// there's no path, so roads count as busier there). A road's speed isn't on the map, so
    /// "up to 50" is taken as the quiet streets (stress 1 and 2) and "up to 60" as not the
    /// main roads (stress up to 3); the rest is walked. Auckland's rules weren't checked: as
    /// Queensland's.
    pub fn for_city(city: City, profile: Profile, vehicle: Vehicle, avoid_hills: bool) -> Rider {
        let base = Rider { profile, vehicle, avoid_hills, footpaths: footpaths_allowed(city), ..Default::default() };
        match vehicle {
            Vehicle::Bike => base,
            Vehicle::EBike => Rider { road_m_s: EBIKE_M_PER_S, path_m_s: EBIKE_M_PER_S, ..base },
            Vehicle::EScooter => {
                let kmh = |k: f64| k / 3.6;
                let (footpath, path, road, max) = match city {
                    City::Melbourne => (None, 18.0, 18.0, 3),
                    City::Sydney => (None, 10.0, 18.0, 2),
                    City::Brisbane | City::Auckland => (Some(12.0), 22.0, 22.0, 2),
                    City::Perth => (Some(10.0), 22.0, 22.0, 2),
                    City::Adelaide => (Some(10.0), 10.0, 22.0, 2),
                    City::Hobart | City::Canberra => (Some(15.0), 22.0, 22.0, 2),
                };
                Rider {
                    footpaths: footpath.is_some(),
                    footpath_m_s: kmh(footpath.unwrap_or(10.0)),
                    path_m_s: kmh(path),
                    road_m_s: kmh(road),
                    road_max_stress: max,
                    ..base
                }
            }
        }
    }
}

/// What a part of a route is on, for its colour on the map and its summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Path,
    QuietStreet,
    BusyRoad,
    MainRoad,
    Footpath,
    Walk,
}

impl Part {
    pub const ALL: [Part; 6] = [Part::Path, Part::QuietStreet, Part::BusyRoad, Part::MainRoad, Part::Footpath, Part::Walk];

    /// 0xAARRGGBB.
    pub fn color(self) -> u32 {
        match self {
            Part::Path => 0xFF00_897B,
            Part::QuietStreet => 0xFF43_A047,
            Part::Footpath => 0xFF7C_B342,
            Part::BusyRoad => 0xFFF5_7C00,
            Part::MainRoad => 0xFFD3_2F2F,
            Part::Walk => crate::map::WALK_COLOR,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Part::Path => "Bike path",
            Part::QuietStreet => "Quiet street",
            Part::BusyRoad => "Busier road",
            Part::MainRoad => "Main road",
            Part::Footpath => "Footpath",
            Part::Walk => "Walk the bike",
        }
    }

    fn index(self) -> usize {
        Part::ALL.iter().position(|&p| p == self).unwrap_or(0)
    }

    fn busy(self) -> bool {
        matches!(self, Part::BusyRoad | Part::MainRoad)
    }
}

/// A route found.
#[derive(Clone, Debug, PartialEq)]
pub struct BikeRoute {
    pub rider: Rider,
    pub metres: f64,
    pub seconds: f64,
    /// Metres up and down along the way, when the map knows heights.
    pub climb_m: Option<f64>,
    pub descent_m: Option<f64>,
    /// Metres on each [Part], in [Part::ALL]'s order.
    pub by_part: [f64; 6],
    /// Metres unpaved (gravel, dirt, grass), whatever the part.
    pub unpaved_m: f64,
    /// The way, a piece per stretch of one [Part].
    pub pieces: Vec<(Part, Vec<LatLon>)>,
    /// The edges ridden, in order, for directions (see [crate::guidance]).
    pub path: Vec<Ridden>,
}

/// One edge of a route, or part of one at either end.
#[derive(Clone, Debug, PartialEq)]
pub struct Ridden {
    pub edge: u32,
    /// Ridden from the edge's first node toward its second.
    pub forward: bool,
    pub part: Part,
    pub metres: f64,
    /// The junction it ends at; None for the last part, which ends at the destination.
    pub end_node: Option<u32>,
}

impl BikeRoute {
    pub fn minutes(&self) -> i32 {
        ((self.seconds / 60.0).round() as i32).max(1)
    }

    pub fn metres_on(&self, p: Part) -> f64 {
        self.by_part[p.index()]
    }

    /// Minutes walking the bike, rounded up, 0 when none.
    pub fn walk_minutes(&self) -> i32 {
        let m = self.metres_on(Part::Walk);
        if m < 1.0 {
            0
        } else {
            ((m / WALK_M_PER_S / 60.0).ceil() as i32).max(1)
        }
    }

    /// Metres ridden (not walked).
    pub fn ridden_m(&self) -> f64 {
        self.metres - self.metres_on(Part::Walk)
    }

    /// How much of a battery's range the ride takes, as metres on the flat: the metres
    /// ridden, and with a motor each metre climbed as about 18 more (lifting rider and machine
    /// 10 m takes about what 180 m on the flat does). Without a motor, just the metres ridden.
    pub fn range_m(&self) -> f64 {
        let climb = if self.rider.vehicle.motor() { self.climb_m.unwrap_or(0.0) * 18.0 } else { 0.0 };
        self.ridden_m() + climb
    }

    /// The share of the way off busy roads (bike paths, quiet streets, footpaths, walking).
    pub fn calm_share(&self) -> f64 {
        if self.metres <= 0.0 {
            return 1.0;
        }
        1.0 - (self.metres_on(Part::BusyRoad) + self.metres_on(Part::MainRoad)) / self.metres
    }

    /// "6.1 km · 40 m climb".
    pub fn distance_text(&self) -> String {
        let km = format!("{:.1} km", self.metres / 1000.0);
        match self.climb_m {
            Some(c) if c >= 5.0 => format!("{km} · {:.0} m climb", (c / 5.0).round() * 5.0),
            Some(_) => format!("{km} · flat"),
            None => km,
        }
    }

    /// What it rides on, in one line: "Bike paths 3.2 km, quiet streets 2.1 km, busier roads
    /// 0.6 km, walk the bike 80 m".
    pub fn parts_text(&self) -> String {
        let mut out = Vec::new();
        for p in Part::ALL {
            let m = self.metres_on(p);
            if m < 20.0 {
                continue;
            }
            let name = match p {
                Part::Path => "bike paths",
                Part::QuietStreet => "quiet streets",
                Part::BusyRoad => "busier roads",
                Part::MainRoad => "main roads",
                Part::Footpath => "footpaths",
                Part::Walk => if self.rider.vehicle == Vehicle::EScooter { "walk the scooter" } else { "walk the bike" },
            };
            out.push(format!("{name} {}", length(m)));
        }
        if self.unpaved_m >= 50.0 {
            out.push(format!("{} of it unpaved", length(self.unpaved_m)));
        }
        let mut s = out.join(", ");
        if let Some(c) = s.get(..1) {
            s = c.to_uppercase() + &s[1..];
        }
        s
    }

    /// The pieces to draw, coloured by what they ride on; walking the bike dashed.
    pub fn map_legs(&self) -> Vec<MapLeg> {
        self.pieces
            .iter()
            .map(|(part, pts)| MapLeg {
                kind: if *part == Part::Walk { MapLegKind::Walk } else { MapLegKind::Bike },
                line: Some(part.label().to_string()),
                color: part.color(),
                points: pts.clone(),
            })
            .collect()
    }

    pub fn points(&self) -> Vec<LatLon> {
        let mut out: Vec<LatLon> = Vec::new();
        for (_, pts) in &self.pieces {
            for &p in pts {
                if out.last().is_none_or(|l| geo::metres(*l, p) > 0.3) {
                    out.push(p);
                }
            }
        }
        out
    }
}

/// "1.2 km" or "300 m".
fn length(m: f64) -> String {
    if m >= 950.0 {
        format!("{:.1} km", m / 1000.0)
    } else {
        format!("{:.0} m", (m / 10.0).round() * 10.0)
    }
}

/// Pushing a bike.
const WALK_M_PER_S: f64 = 1.1;
/// Carrying it up or down steps (along the steps' length).
const STEPS_M_PER_S: f64 = 0.35;
/// Riding on the flat: about 16 km/h, and 22 km/h with a motor helping.
const RIDE_M_PER_S: f64 = 4.4;
const EBIKE_M_PER_S: f64 = 6.2;
/// Riding a footpath: about 12 km/h at most.
const FOOTPATH_M_PER_S: f64 = 3.3;
/// No faster than this downhill.
const MAX_M_PER_S: f64 = 9.0;
/// The lowest of the cost factors, for the search's estimate.
const MIN_FACTOR: f64 = 0.95;
/// Snapping a place to the map: within this far.
pub const SNAP_M: f64 = 300.0;

/// What riding (or walking) one edge one way takes: seconds, what it counts as, and which
/// part it is. None where a bike can't go at all.
#[derive(Clone, Copy, Debug)]
struct Step {
    secs: f64,
    cost: f64,
    part: Part,
}

/// Bike searches over one street map's bike layer.
pub struct BikeMap<'a> {
    s: &'a Streets,
    info: &'a BikeInfo,
}

impl<'a> BikeMap<'a> {
    /// None when the street map has no bike layer (made before December 2026).
    pub fn new(s: &'a Streets) -> Option<BikeMap<'a>> {
        let info = s.bikes()?;
        Some(BikeMap { s, info })
    }

    pub fn has_heights(&self) -> bool {
        self.info.has_heights()
    }

    pub(crate) fn streets(&self) -> &'a Streets {
        self.s
    }

    pub(crate) fn info(&self) -> &'a BikeInfo {
        self.info
    }

    pub(crate) fn has_lights(&self, v: u32) -> bool {
        self.info.node.get(v as usize).is_some_and(|f| f & SIGNALS != 0)
    }

    fn height(&self, v: u32) -> Option<f64> {
        let h = *self.info.elev_dm.get(v as usize)?;
        (h != NO_HEIGHT).then_some(h as f64 / 10.0)
    }

    fn part(&self, e: u32, forward: bool, rider: &Rider) -> Part {
        let b = self.info.edge[e as usize];
        let against = (forward && b & ONLY_BACKWARD != 0) || (!forward && b & ONLY_FORWARD != 0);
        if against {
            return Part::Walk;
        }
        match kind_of(b) {
            KIND_PATH => Part::Path,
            KIND_FOOTPATH if rider.footpaths => Part::Footpath,
            KIND_ROAD if stress_of(b) > rider.road_max_stress => Part::Walk,
            KIND_ROAD => match stress_of(b) {
                1 | 2 => Part::QuietStreet,
                3 => Part::BusyRoad,
                _ => Part::MainRoad,
            },
            _ => Part::Walk,
        }
    }

    /// Riding (or walking) edge `e`, first node to second if `forward`, for `frac` of its
    /// length.
    fn step(&self, e: u32, forward: bool, frac: f64, rider: &Rider) -> Option<Step> {
        let s = self.s;
        let i = e as usize;
        let b = self.info.edge[i];
        let part = self.part(e, forward, rider);
        if part == Part::Walk && s.flags[i] & NO_FOOT != 0 {
            return None;
        }
        let len = s.len_dm[i] as f64 / 10.0;
        let (from, to) = if forward { (s.ea[i], s.eb[i]) } else { (s.eb[i], s.ea[i]) };
        let grade = match (self.height(from), self.height(to)) {
            (Some(a), Some(z)) if len >= 1.0 => ((z - a) / len).clamp(-0.25, 0.25),
            _ => 0.0,
        };
        let speed = if part == Part::Walk {
            let base = if kind_of(b) == KIND_STEPS { STEPS_M_PER_S } else { WALK_M_PER_S };
            base / (1.0 + 6.0 * grade.max(0.0))
        } else {
            let mut base = match part {
                Part::Path => rider.path_m_s,
                Part::Footpath => rider.footpath_m_s.min(rider.road_m_s),
                _ => rider.road_m_s,
            };
            if b & ROUGH != 0 {
                base *= if rider.vehicle == Vehicle::EScooter { 0.5 } else { 0.75 };
            }
            if grade > 0.0 {
                let slow = match rider.vehicle {
                    Vehicle::Bike => 14.0,
                    Vehicle::EBike => 4.0,
                    Vehicle::EScooter => 3.0,
                };
                base / (1.0 + slow * grade)
            } else {
                (base * (1.0 + (-grade * 5.0).min(0.35))).min(MAX_M_PER_S)
            }
        };
        let secs = len * frac / speed;
        let p = rider.profile;
        let mut factor = match part {
            Part::Path => p.path(),
            Part::Footpath => p.footpath(),
            Part::Walk => p.walk() * if kind_of(b) == KIND_STEPS { 2.0 } else { 1.0 },
            _ => p.road(stress_of(b)),
        };
        if rider.avoid_hills && grade > 0.02 {
            factor *= 1.0 + 25.0 * (grade - 0.02);
        } else if rider.profile == Profile::Efficient && grade > 0.02 {
            factor *= 1.0 + 12.0 * (grade - 0.02);
        }
        Some(Step { secs, cost: secs * factor, part })
    }

    /// Whether node `v` has a busy road meeting it other than edges `a` and `b`, with no
    /// traffic lights: going straight across it there is a hard crossing.
    fn hard_crossing(&self, v: u32, a: u32, b: u32) -> bool {
        if self.info.node.get(v as usize).is_some_and(|f| f & SIGNALS != 0) {
            return false;
        }
        let s = self.s;
        (s.adj_start[v as usize]..s.adj_start[v as usize + 1]).map(|k| s.adj[k as usize]).any(|e| {
            e != a && e != b && {
                let x = self.info.edge[e as usize];
                kind_of(x) == KIND_ROAD && stress_of(x) >= 3
            }
        })
    }

    fn other_end(&self, e: u32, v: u32) -> u32 {
        let i = e as usize;
        if self.s.ea[i] == v {
            self.s.eb[i]
        } else {
            self.s.ea[i]
        }
    }

    /// Where a place meets the bike map: the nearest street or path that isn't a main road
    /// or only for bikes (a stop beside a highway is reached from its footpath or side
    /// street), else the nearest of any kind.
    pub fn snap(&self, p: LatLon) -> Option<Snap> {
        let calm = |e: u32| {
            let b = self.info.edge[e as usize];
            self.s.flags[e as usize] & NO_FOOT == 0 && !(kind_of(b) == KIND_ROAD && stress_of(b) >= 4)
        };
        self.s.snap_any(p, 80.0, calm).or_else(|| self.s.snap_any(p, SNAP_M, |_| true))
    }

    /// The route from `a` to `b` for `rider`, or None when either is off the map or there's
    /// no way (or none within `limit_m` metres of riding).
    pub fn route(&self, a: LatLon, b: LatLon, rider: Rider, limit_m: f64) -> Option<BikeRoute> {
        let (sa, sb) = (self.snap(a)?, self.snap(b)?);
        let mut search = Search::new(self, rider, false);
        search.run(&[(sa, 0.0)], Some((sb, b)), limit_m);
        search.route_to(a, sa, sb, b)
    }

    /// Seconds (and routes) by bike from `a` to each of `to` within `limit_s`, by one
    /// search; None for those it can't reach.
    pub fn routes_to_many(&self, a: LatLon, to: &[LatLon], rider: Rider, limit_s: f64) -> Vec<Option<BikeRoute>> {
        let Some(sa) = self.snap(a) else { return vec![None; to.len()] };
        let mut search = Search::new(self, rider, false);
        search.limit_s = limit_s;
        search.run(&[(sa, 0.0)], None, f64::INFINITY);
        to.iter().map(|&p| self.snap(p).and_then(|sb| search.route_to(a, sa, sb, p)).filter(|r| r.seconds <= limit_s)).collect()
    }

    /// The same from each of `from` to `b` (a search backwards from `b`): for riding from
    /// stations to where you're going.
    pub fn routes_from_many(&self, from: &[LatLon], b: LatLon, rider: Rider, limit_s: f64) -> Vec<Option<BikeRoute>> {
        let Some(sb) = self.snap(b) else { return vec![None; from.len()] };
        let mut back = Search::new(self, rider, true);
        back.limit_s = limit_s;
        back.run(&[(sb, 0.0)], None, f64::INFINITY);
        // The search backwards gives how far; each route is then found forwards, which is
        // quick once its length is known.
        from.iter()
            .map(|&p| {
                let sa = self.snap(p)?;
                back.seconds_to(sa)?;
                let mut f = Search::new(self, rider, false);
                f.run(&[(sa, 0.0)], Some((sb, b)), f64::INFINITY);
                f.route_to(p, sa, sb, b).filter(|r| r.seconds <= limit_s)
            })
            .collect()
    }
}

const UNSEEN: u32 = u32::MAX;
const NONE: u32 = u32::MAX;

/// One search outward over the bike map (backwards, toward the start, if `reverse`).
struct Search<'m, 'a> {
    m: &'m BikeMap<'a>,
    rider: Rider,
    reverse: bool,
    /// Cost to each node, in tenths of a second, and seconds to it.
    cost: Vec<u32>,
    secs: Vec<f32>,
    prev: Vec<u32>,
    done: Vec<bool>,
    heap: BinaryHeap<Reverse<(u32, u32)>>,
    from: Vec<Snap>,
    /// Stop going further than this many seconds.
    limit_s: f64,
}

impl<'m, 'a> Search<'m, 'a> {
    fn new(m: &'m BikeMap<'a>, rider: Rider, reverse: bool) -> Self {
        let n = m.s.node_count();
        Search {
            m,
            rider,
            reverse,
            cost: vec![UNSEEN; n],
            secs: vec![0.0; n],
            prev: vec![NONE; n],
            done: vec![false; n],
            heap: BinaryHeap::new(),
            from: Vec::new(),
            limit_s: f64::INFINITY,
        }
    }

    /// The step along `e` reaching `to` (for a backwards search, the step from `to` along `e`).
    fn edge_step(&self, e: u32, to: u32, frac: f64) -> Option<Step> {
        let s = self.m.s;
        let reaches_b = s.eb[e as usize] == to;
        // Forwards, reaching b means riding a to b; backwards, the real ride leaves `to`.
        let forward = if self.reverse { !reaches_b } else { reaches_b };
        self.m.step(e, forward, frac, &self.rider)
    }

    fn reach(&mut self, v: u32, cost: f64, secs: f64, by: u32, h: f64) {
        let i = v as usize;
        let c = (cost * 10.0).round().min(u32::MAX as f64 - 1.0) as u32;
        if c < self.cost[i] && !self.done[i] && secs <= self.limit_s {
            self.cost[i] = c;
            self.secs[i] = secs as f32;
            self.prev[i] = by;
            let key = c.saturating_add((h * 10.0) as u32);
            self.heap.push(Reverse((key, v)));
        }
    }

    fn estimate(&self, v: u32, goal: Option<LatLon>) -> f64 {
        match goal {
            Some(g) => {
                let s = self.m.s;
                let p = LatLon::new(s.lat[v as usize] as f64 / 1e6, s.lon[v as usize] as f64 / 1e6);
                geo::metres(p, g) / MAX_M_PER_S * MIN_FACTOR
            }
            None => 0.0,
        }
    }

    /// Searches from `from` (snaps with a starting cost) until `goal`'s snap is settled, or
    /// out to the time limit, going no further than `limit_m` of straight line from the start.
    fn run(&mut self, from: &[(Snap, f64)], goal: Option<(Snap, LatLon)>, limit_m: f64) {
        let s = self.m.s;
        self.from = from.iter().map(|f| f.0).collect();
        let goal_at = goal.map(|g| g.1);
        let start_at = from.first().map(|f| f.0.position());
        for &(f, c0) in from {
            let e = f.edge;
            let len = s.len_dm[e as usize] as f64;
            let along = (f.along_dm as f64).min(len);
            let off = f.off_dm as f64 / 10.0 / WALK_M_PER_S;
            for (v, frac) in [(s.ea[e as usize], if len > 0.0 { along / len } else { 0.0 }), (s.eb[e as usize], if len > 0.0 { 1.0 - along / len } else { 0.0 })] {
                if let Some(st) = self.edge_step(e, v, frac) {
                    let h = self.estimate(v, goal_at);
                    self.reach(v, c0 + off + st.cost, off + st.secs, NONE, h);
                }
            }
        }
        let (ga, gb) = match goal {
            Some((g, _)) => (s.ea[g.edge as usize], s.eb[g.edge as usize]),
            None => (NONE, NONE),
        };
        let mut best_goal = u32::MAX;
        while let Some(Reverse((key, v))) = self.heap.pop() {
            let i = v as usize;
            if self.done[i] {
                continue;
            }
            if key >= best_goal {
                break;
            }
            self.done[i] = true;
            if v == ga || v == gb {
                if let Some((g, _)) = goal {
                    if let Some(c) = self.goal_cost(g) {
                        best_goal = best_goal.min((c * 10.0) as u32);
                    }
                }
            }
            if let (Some(a), Some(_)) = (start_at, goal_at) {
                let p = LatLon::new(s.lat[i] as f64 / 1e6, s.lon[i] as f64 / 1e6);
                if geo::metres(a, p) > limit_m {
                    continue;
                }
            }
            let came = self.prev[i];
            let base_cost = self.cost[i] as f64 / 10.0;
            let base_secs = self.secs[i] as f64;
            for k in s.adj_start[i]..s.adj_start[i + 1] {
                let e = s.adj[k as usize];
                let u = self.m.other_end(e, v);
                if u == v || self.done[u as usize] {
                    continue;
                }
                let Some(st) = self.edge_step(e, u, 1.0) else { continue };
                let mut extra = 0.0;
                if !self.reverse && came != NONE && self.rider.profile.turn() > 0.0 {
                    // Efficient: a turn, and a stop at lights where ways meet.
                    let p = self.m.other_end(came, v);
                    let at = |n: u32| (s.lat[n as usize] as f64 / 1e6, s.lon[n as usize] as f64 / 1e6);
                    let b = |a: (f64, f64), c: (f64, f64)| ((c.1 - a.1) * a.0.to_radians().cos()).atan2(c.0 - a.0).to_degrees();
                    let turn = (b(at(v), at(u)) - b(at(p), at(v))).rem_euclid(360.0);
                    let turn = if turn > 180.0 { 360.0 - turn } else { turn };
                    if turn > 45.0 {
                        extra += self.rider.profile.turn();
                    }
                    let ways = s.adj_start[i + 1] - s.adj_start[i];
                    if ways >= 3 && self.m.info.node.get(i).is_some_and(|f| f & SIGNALS != 0) {
                        extra += self.rider.profile.lights();
                    }
                }
                if !self.reverse && came != NONE && self.rider.profile.crossing() > 0.0 {
                    let came_part = self.m.part(came, s.eb[came as usize] == v, &self.rider);
                    if !came_part.busy() && !st.part.busy() && self.m.hard_crossing(v, came, e) {
                        extra += self.rider.profile.crossing();
                    } else if !came_part.busy() && st.part.busy() {
                        // Getting onto a busy road from a path or a quiet street: worth it for
                        // a long way, not to cut a few metres off and back (the line zig-zags
                        // from one side's path to the other's).
                        extra += self.rider.profile.crossing() / 2.0;
                    }
                }
                let h = self.estimate(u, goal_at);
                self.reach(u, base_cost + st.cost + extra, base_secs + st.secs, e, h);
            }
        }
    }

    /// The cost of reaching snap `g` after the search (forwards), by either end of its edge
    /// or along a start's own edge.
    fn goal_cost(&self, g: Snap) -> Option<f64> {
        self.best_end(g).map(|(c, _, _)| c)
    }

    /// (cost, seconds, how) for the way onto `g`: how 0 by the edge's first node, 1 by its
    /// second, 2 along the start's own edge.
    fn best_end(&self, g: Snap) -> Option<(f64, f64, u8)> {
        let s = self.m.s;
        let e = g.edge;
        let i = e as usize;
        let len = s.len_dm[i] as f64;
        let along = (g.along_dm as f64).min(len);
        let off = g.off_dm as f64 / 10.0 / WALK_M_PER_S;
        let mut best: Option<(f64, f64, u8)> = None;
        let mut offer = |c: f64, t: f64, how: u8| {
            if best.is_none_or(|b| c < b.0) {
                best = Some((c, t, how));
            }
        };
        let frac_a = if len > 0.0 { along / len } else { 0.0 };
        let (a, b) = (s.ea[i], s.eb[i]);
        if self.cost[a as usize] != UNSEEN {
            // From a toward b, part of the way.
            if let Some(st) = self.m.step(e, !self.reverse, frac_a, &self.rider) {
                offer(self.cost[a as usize] as f64 / 10.0 + st.cost + off, self.secs[a as usize] as f64 + st.secs + off, 0);
            }
        }
        if self.cost[b as usize] != UNSEEN {
            if let Some(st) = self.m.step(e, self.reverse, 1.0 - frac_a, &self.rider) {
                offer(self.cost[b as usize] as f64 / 10.0 + st.cost + off, self.secs[b as usize] as f64 + st.secs + off, 1);
            }
        }
        for f in &self.from {
            if f.edge == e {
                let d = (f.along_dm as f64 - along).abs() / len.max(1.0);
                let forward = (g.along_dm >= f.along_dm) != self.reverse;
                if let Some(st) = self.m.step(e, forward, d, &self.rider) {
                    let o = f.off_dm as f64 / 10.0 / WALK_M_PER_S + off;
                    offer(st.cost + o, st.secs + o, 2);
                }
            }
        }
        best
    }

    fn seconds_to(&self, g: Snap) -> Option<f64> {
        self.best_end(g).map(|b| b.1).filter(|&t| t <= self.limit_s)
    }

    /// The route found from `start` (snapped at `sa`) to `end` (snapped at `sb`), forwards.
    fn route_to(&self, start: LatLon, sa: Snap, sb: Snap, end: LatLon) -> Option<BikeRoute> {
        assert!(!self.reverse, "routes are read from a forward search");
        let m = self.m;
        let s = m.s;
        let (_, secs, how) = self.best_end(sb)?;
        let mut pieces: Vec<(Part, Vec<LatLon>)> = Vec::new();
        let mut by_part = [0.0f64; 6];
        let mut metres = 0.0;
        let rough = |e: u32| m.info.edge[e as usize] & ROUGH != 0;
        let mut unpaved_m = 0.0;
        let mut add = |part: Part, pts: Vec<LatLon>, dm: f64, pieces: &mut Vec<(Part, Vec<LatLon>)>| {
            by_part[part.index()] += dm / 10.0;
            metres += dm / 10.0;
            match pieces.last_mut() {
                Some((p, v)) if *p == part => v.extend(pts),
                _ => {
                    // Start where the last piece ended, so the line has no gap.
                    let mut v: Vec<LatLon> = pieces.last().and_then(|l| l.1.last().copied()).into_iter().collect();
                    v.extend(pts);
                    pieces.push((part, v));
                }
            }
        };
        let mut heights: Vec<f64> = Vec::new();
        let mut path: Vec<Ridden> = Vec::new();
        if how == 2 {
            let forward = sb.along_dm >= sa.along_dm;
            let part = m.part(sa.edge, forward, &self.rider);
            let dm = (sb.along_dm as f64 - sa.along_dm as f64).abs();
            path.push(Ridden { edge: sa.edge, forward, part, metres: dm / 10.0, end_node: None });
            if rough(sa.edge) {
                unpaved_m += dm / 10.0;
            }
            add(part, vec![start, sa.position()], 0.0, &mut pieces);
            add(part, s.edge_part(sa.edge, sa.along_dm, sb.along_dm), dm, &mut pieces);
        } else {
            let e = sb.edge;
            let last = if how == 0 { s.ea[e as usize] } else { s.eb[e as usize] };
            let mut chain: Vec<(u32, u32)> = Vec::new(); // (edge, node it reaches)
            let mut v = last;
            while self.prev[v as usize] != NONE {
                let pe = self.prev[v as usize];
                chain.push((pe, v));
                v = m.other_end(pe, v);
                if chain.len() > s.node_count() {
                    return None;
                }
            }
            // `v` is now an end of the start edge.
            let first_to = if s.ea[sa.edge as usize] == v { 0 } else { s.len_dm[sa.edge as usize] };
            let forward0 = first_to > sa.along_dm;
            let part0 = m.part(sa.edge, forward0, &self.rider);
            add(part0, vec![start, sa.position()], 0.0, &mut pieces);
            let dm0 = (first_to as f64 - sa.along_dm as f64).abs();
            path.push(Ridden { edge: sa.edge, forward: forward0, part: part0, metres: dm0 / 10.0, end_node: Some(v) });
            if rough(sa.edge) {
                unpaved_m += dm0 / 10.0;
            }
            add(part0, s.edge_part(sa.edge, sa.along_dm, first_to), dm0, &mut pieces);
            heights.extend(m.height(v));
            for &(pe, reached) in chain.iter().rev() {
                let len = s.len_dm[pe as usize];
                let forward = s.eb[pe as usize] == reached;
                let (a, b) = if forward { (0, len) } else { (len, 0) };
                if rough(pe) {
                    unpaved_m += len as f64 / 10.0;
                }
                path.push(Ridden { edge: pe, forward, part: m.part(pe, forward, &self.rider), metres: len as f64 / 10.0, end_node: Some(reached) });
                add(m.part(pe, forward, &self.rider), s.edge_part(pe, a, b), len as f64, &mut pieces);
                heights.extend(m.height(reached));
            }
            let from_end = if how == 0 { 0 } else { s.len_dm[e as usize] };
            let forward = how == 0;
            let dm1 = (sb.along_dm as f64 - from_end as f64).abs();
            path.push(Ridden { edge: e, forward, part: m.part(e, forward, &self.rider), metres: dm1 / 10.0, end_node: None });
            if rough(e) {
                unpaved_m += dm1 / 10.0;
            }
            add(m.part(e, forward, &self.rider), s.edge_part(e, from_end, sb.along_dm), dm1, &mut pieces);
        }
        if let Some((_, v)) = pieces.last_mut() {
            v.push(sb.position());
            v.push(end);
        }
        for (_, v) in &mut pieces {
            v.dedup_by(|a, b| geo::metres(*a, *b) < 0.3);
        }
        let (climb_m, descent_m) = if m.has_heights() && heights.len() >= 2 {
            // Counted only once a rise or fall passes a few metres, so the heights' own
            // wobble from junction to junction (and a bridge's deck) adds no climbing.
            const STEP: f64 = 3.0;
            let (mut up, mut down) = (0.0, 0.0);
            let mut base = heights[0];
            for &h in &heights[1..] {
                if h >= base + STEP {
                    up += h - base;
                    base = h;
                } else if h <= base - STEP {
                    down += base - h;
                    base = h;
                }
            }
            (Some(up), Some(down))
        } else {
            (None, None)
        };
        Some(BikeRoute { rider: self.rider, metres, seconds: secs, climb_m, descent_m, by_part, unpaved_m, pieces, path })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scooters_go_on_melbourne_trams_and_buses_only_when_chosen() {
        use crate::gtfs::Mode::*;
        assert_eq!(on_board_modes(City::Melbourne, Vehicle::EScooter, false), &[Train]);
        assert_eq!(on_board_modes(City::Melbourne, Vehicle::EScooter, true), &[Train, Tram, Bus]);
        // Bikes keep to trains, and other cities keep their own rules.
        assert_eq!(on_board_modes(City::Melbourne, Vehicle::Bike, true), &[Train]);
        assert_eq!(on_board_modes(City::Brisbane, Vehicle::EScooter, true), &[Train, Ferry]);
        assert!(on_board_note(City::Melbourne, Vehicle::EScooter, true).contains("as you chose"));
    }

    use super::*;
    use crate::streets::RawEdge;

    /// A small grid, 100 m between junctions (about 900 millionths of a degree of latitude,
    /// 1130 of longitude at Melbourne): a main road along the bottom row, quiet streets
    /// elsewhere.
    fn grid(heights: bool) -> Streets {
        let (lat0, lon0) = (-37_800_000, 144_960_000);
        let mut nodes = Vec::new();
        for r in 0..3 {
            for c in 0..5 {
                nodes.push((lat0 + r * 900, lon0 + c * 1130));
            }
        }
        let id = |r: i32, c: i32| (r * 5 + c) as u32;
        let mut edges = Vec::new();
        let mut bytes = Vec::new();
        for r in 0..3 {
            for c in 0..5 {
                if c < 4 {
                    edges.push(RawEdge { a: id(r, c), b: id(r, c + 1), len_dm: 1000, flags: crate::streets::ROAD, points: vec![] });
                    bytes.push(if r == 0 { edge_byte(4, KIND_ROAD, false, 0) } else { edge_byte(2, KIND_ROAD, false, 0) });
                }
                if r < 2 {
                    edges.push(RawEdge { a: id(r, c), b: id(r + 1, c), len_dm: 1000, flags: crate::streets::ROAD, points: vec![] });
                    bytes.push(edge_byte(2, KIND_ROAD, false, 0));
                }
            }
        }
        let mut s = Streets::from_parts("melbourne", "2026-12-01", &nodes, &edges);
        let elev = if heights { (0..15).map(|v| if v % 5 == 2 { 200 } else { 0 }).collect() } else { Vec::new() };
        s.set_bikes(BikeInfo { edge: bytes, elev_dm: elev, node: vec![0; 15], ..Default::default() });
        s
    }

    fn at(s: &Streets, v: usize) -> LatLon {
        LatLon::new(s.lat[v] as f64 / 1e6, s.lon[v] as f64 / 1e6)
    }

    /// Efficient takes the way with two turns over the one that jogs left and right twenty
    /// times, though that one is shorter; Fastest takes the shorter.
    #[test]
    fn efficient_keeps_to_fewer_turns() {
        let (lat0, lon0) = (-37_800_000, 144_960_000);
        let p = |n: f64, e: f64| (lat0 + (n * 9.0) as i32, lon0 + (e * 11.3) as i32);
        let mut nodes = vec![p(0.0, 0.0)];
        let mut edges = Vec::new();
        let quiet = edge_byte(1, KIND_ROAD, false, 0);
        let mut bytes = Vec::new();
        let mut add = |a: u32, b: u32, m: u32, edges: &mut Vec<RawEdge>| {
            edges.push(RawEdge { a, b, len_dm: m * 10, flags: crate::streets::ROAD, points: vec![] });
            bytes.push(quiet);
        };
        // The jogging way: 100 m east, 10 m north or south, ten times.
        let (mut x, mut y) = (0.0, 0.0);
        for _ in 0..10 {
            x += 100.0;
            nodes.push(p(y, x));
            let n = nodes.len() as u32;
            add(n - 2, n - 1, 100, &mut edges);
            y = if y == 0.0 { 10.0 } else { 0.0 };
            nodes.push(p(y, x));
            let n = nodes.len() as u32;
            add(n - 2, n - 1, 10, &mut edges);
        }
        let end = nodes.len() as u32 - 1;
        // The other way: 150 m north, 1000 m east, 150 m south.
        nodes.push(p(150.0, 0.0));
        nodes.push(p(150.0, 1000.0));
        let (n1, n2) = (end + 1, end + 2);
        add(0, n1, 150, &mut edges);
        add(n1, n2, 1000, &mut edges);
        add(n2, end, 150, &mut edges);
        let n = nodes.len();
        let mut s = Streets::from_parts("melbourne", "2026-12-01", &nodes, &edges);
        s.set_bikes(BikeInfo { edge: bytes, elev_dm: Vec::new(), node: vec![0; n], ..Default::default() });
        let m = BikeMap::new(&s).unwrap();
        let (a, b) = (at(&s, 0), at(&s, end as usize));
        let fast = m.route(a, b, Rider { profile: Profile::Fastest, ..Default::default() }, 10_000.0).unwrap();
        let steady = m.route(a, b, Rider { profile: Profile::Efficient, ..Default::default() }, 10_000.0).unwrap();
        assert!(fast.metres < 1200.0, "Fastest jogs: {}", fast.metres);
        assert!(steady.metres > 1250.0, "Efficient goes round: {}", steady.metres);
    }

    #[test]
    fn edge_bytes_round_trip() {
        let b = edge_byte(3, KIND_ROAD, true, 1);
        assert_eq!((stress_of(b), kind_of(b), b & ROUGH != 0, b & ONLY_FORWARD != 0), (3, KIND_ROAD, true, true));
        assert_eq!(reversed(b) & ONLY_BACKWARD, ONLY_BACKWARD);
        assert_eq!(reversed(reversed(b)), b);
    }

    #[test]
    fn low_stress_goes_round_the_main_road_and_fastest_takes_it() {
        let s = grid(false);
        let m = BikeMap::new(&s).unwrap();
        let (a, b) = (at(&s, 0), at(&s, 4));
        let low = m.route(a, b, Rider { profile: Profile::LowStress, ..Default::default() }, 10_000.0).unwrap();
        let fast = m.route(a, b, Rider { profile: Profile::Fastest, ..Default::default() }, 10_000.0).unwrap();
        assert!((fast.metres - 400.0).abs() < 5.0, "fastest along the main road: {}", fast.metres);
        assert!(fast.metres_on(Part::MainRoad) > 390.0);
        assert!(low.metres > 550.0, "low stress goes round: {}", low.metres);
        assert!(low.metres_on(Part::MainRoad) < 1.0);
        assert!(low.seconds > fast.seconds);
        assert!(!low.map_legs().is_empty());
    }

    #[test]
    fn one_way_streets_are_walked_the_wrong_way() {
        let mut s = grid(false);
        let mut info = s.bikes().unwrap().clone();
        // Every edge one way, first node to second (east and north).
        for b in &mut info.edge {
            *b = edge_byte(1, KIND_ROAD, false, 1);
        }
        s.set_bikes(info);
        let m = BikeMap::new(&s).unwrap();
        let r = Rider::default();
        let east = m.route(at(&s, 5), at(&s, 9), r, 10_000.0).unwrap();
        assert!(east.metres_on(Part::Walk) < 1.0);
        let west = m.route(at(&s, 9), at(&s, 5), r, 10_000.0).unwrap();
        assert!(west.metres_on(Part::Walk) > 300.0, "against the one-way, walked: {:?}", west.by_part);
    }

    #[test]
    fn hills_are_counted_and_can_be_avoided() {
        let s = grid(true);
        let m = BikeMap::new(&s).unwrap();
        let (a, b) = (at(&s, 5), at(&s, 9));
        let plain = m.route(a, b, Rider { profile: Profile::Fastest, ..Default::default() }, 10_000.0).unwrap();
        assert!(plain.climb_m.unwrap() >= 19.0, "over the 20 m hill: {:?}", plain.climb_m);
        assert!(plain.distance_text().contains("m climb"));
        // Every row has the hill in column 2, so avoiding it can't help here, but the route
        // still comes back.
        let avoid = m.route(a, b, Rider { profile: Profile::Fastest, avoid_hills: true, ..Default::default() }, 10_000.0).unwrap();
        assert!(avoid.metres >= plain.metres - 1.0);
        let ebike = m.route(a, b, Rider::for_city(City::Melbourne, Profile::Fastest, Vehicle::EBike, false), 10_000.0).unwrap();
        assert!(ebike.range_m() > ebike.ridden_m() + 300.0, "the climb counts against range");
        assert!(ebike.seconds < plain.seconds);
    }

    #[test]
    fn footpaths_are_ridden_only_where_allowed() {
        let mut s = grid(false);
        let mut info = s.bikes().unwrap().clone();
        for b in &mut info.edge {
            *b = edge_byte(1, KIND_FOOTPATH, false, 0);
        }
        s.set_bikes(info);
        let m = BikeMap::new(&s).unwrap();
        let vic = Rider::for_city(City::Melbourne, Profile::Quieter, Vehicle::Bike, false);
        let qld = Rider::for_city(City::Brisbane, Profile::Quieter, Vehicle::Bike, false);
        let a = m.route(at(&s, 5), at(&s, 9), vic, 10_000.0).unwrap();
        let b = m.route(at(&s, 5), at(&s, 9), qld, 10_000.0).unwrap();
        assert!(a.metres_on(Part::Walk) > 300.0);
        assert!(b.metres_on(Part::Footpath) > 300.0);
        assert!(b.seconds < a.seconds);
    }

    #[test]
    fn scooters_keep_off_roads_the_state_doesnt_allow() {
        let s = grid(false);
        let m = BikeMap::new(&s).unwrap();
        // Along the bottom row, the main road: a scooter in Perth walks it or goes round.
        let r = m.route(at(&s, 0), at(&s, 4), Rider::for_city(City::Perth, Profile::Fastest, Vehicle::EScooter, false), 10_000.0).unwrap();
        assert!(r.metres_on(Part::MainRoad) < 1.0, "{:?}", r.by_part);
        assert!(r.metres_on(Part::Walk) < 1.0, "it goes round on the quiet streets: {:?}", r.by_part);
        assert!(r.parts_text().to_lowercase().contains("quiet streets"));
    }

    #[test]
    fn the_layer_survives_the_file() {
        let s = grid(true);
        let dir = std::env::temp_dir().join(format!("atp-bikes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("streets.zip");
        s.write(&path).unwrap();
        let back = Streets::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let m = BikeMap::new(&back).unwrap();
        assert!(m.has_heights());
        let r = m.route(at(&back, 0), at(&back, 4), Rider { profile: Profile::LowStress, ..Default::default() }, 10_000.0).unwrap();
        assert!(r.metres_on(Part::MainRoad) < 1.0, "the main road is still the main road after reading: {:?}", r.by_part);
    }

    #[test]
    fn many_at_once_match_one_at_a_time() {
        let s = grid(false);
        let m = BikeMap::new(&s).unwrap();
        let r = Rider::default();
        let to = [at(&s, 4), at(&s, 14), at(&s, 10)];
        let many = m.routes_to_many(at(&s, 0), &to, r, 3600.0);
        for (k, &p) in to.iter().enumerate() {
            let one = m.route(at(&s, 0), p, r, 10_000.0).unwrap();
            assert!((many[k].as_ref().unwrap().seconds - one.seconds).abs() < 1.0);
        }
        let back = m.routes_from_many(&to, at(&s, 0), r, 3600.0);
        assert!(back.iter().all(|x| x.is_some()));
    }
}
