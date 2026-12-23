//! Reading GTFS into a compact [Feed], and saving it as a small cache file.
//!
//! Accepts the full Transport Victoria "GTFS Schedule" zip, where each mode sits in a
//! numbered folder holding its own zip (folder "2" is metropolitan train), or a plain GTFS
//! zip with stops.txt and friends at the top level.

use crate::date::Date;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, Write};
use std::path::Path;
use zip::ZipArchive;

pub const METRO_TRAIN_FOLDER: &str = "2";

/// What runs on a route. Taken from the folder of the Victorian download it came from, so a
/// rail replacement bus in the train timetable counts as part of the trains.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Train,
    Tram,
    Bus,
    /// Added after the others, so the codes saved in older caches keep their meaning.
    Ferry,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Train, Mode::Tram, Mode::Bus, Mode::Ferry];
    /// The parts of the Victorian download the app reads, each in its numbered folder.
    pub const VICTORIAN: [Mode; 3] = [Mode::Train, Mode::Tram, Mode::Bus];

    /// The folder in the Victorian download: 2 metro train, 3 metro tram, 4 metro bus. The
    /// download has no ferries, so their folder matches nothing.
    pub fn folder(self) -> &'static str {
        match self {
            Mode::Train => METRO_TRAIN_FOLDER,
            Mode::Tram => "3",
            Mode::Bus => "4",
            Mode::Ferry => "-",
        }
    }

    /// The mode a stop or trip id says it is by its prefix (see [Mode::id_prefix]): "tram:",
    /// "bus:" and "ferry:", or a prefix that starts with one of those words and names a part
    /// of the network ("tram-innerwest:"). Anything else is a train.
    pub fn of_id(id: &str) -> Mode {
        let Some((head, _)) = id.split_once(':') else { return Mode::Train };
        let word = head.split('-').next().unwrap_or(head);
        match word {
            "tram" => Mode::Tram,
            "bus" => Mode::Bus,
            "ferry" => Mode::Ferry,
            _ => Mode::Train,
        }
    }

    /// Put in front of tram and bus ids, which can repeat ids from the train timetable.
    /// Train ids stay as they are, because the live feeds name trains by them.
    pub fn id_prefix(self) -> &'static str {
        match self {
            Mode::Train => "",
            Mode::Tram => "tram:",
            Mode::Bus => "bus:",
            Mode::Ferry => "ferry:",
        }
    }

    /// The word for one of them: "train", "tram", "bus" or "ferry".
    pub fn word(self) -> &'static str {
        match self {
            Mode::Train => "train",
            Mode::Tram => "tram",
            Mode::Bus => "bus",
            Mode::Ferry => "ferry",
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    fn from_code(c: u8) -> Mode {
        match c {
            1 => Mode::Tram,
            2 => Mode::Bus,
            3 => Mode::Ferry,
            _ => Mode::Train,
        }
    }

    /// A plain GTFS zip says what runs by route_type: 0 tram (light rail), 3 bus, 4 ferry,
    /// anything else train. The extended types count by their hundreds: 900s tram, 700s and
    /// 200s bus, 1000s and 1200 ferry. A rail replacement bus stays with the trains.
    pub fn from_route_type(route_type: &str, short_name: &str) -> Mode {
        let t: u32 = route_type.trim().parse().unwrap_or(2);
        let replacement = short_name.trim().eq_ignore_ascii_case("Replacement Bus");
        match t {
            0 | 5 | 900..=999 => Mode::Tram,
            3 | 11 | 200..=299 | 700..=799 if !replacement => Mode::Bus,
            4 | 1000..=1099 | 1200 => Mode::Ferry,
            _ => Mode::Train,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stop {
    pub id: String,
    pub name: String,
    /// Index of the parent station in [Feed::stops], if any.
    pub parent: Option<u32>,
    pub location_type: u8,
    /// Position for the map; NaN when the feed has none.
    pub lat: f64,
    pub lon: f64,
    /// The platform number riders see ("1", "2A"), empty if none. Kept after the main cache
    /// record (see [Feed::save_cache]) so caches from before it still load.
    #[serde(skip)]
    pub platform: String,
}

/// The platform number riders see: `platform_code` if given, else "Platform N" in the name.
pub fn platform_from_name(name: &str, platform_code: &str) -> String {
    let code = platform_code.trim();
    if !code.is_empty() {
        return code.to_string();
    }
    let lower = name.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("platform") {
        let start = from + at;
        let before_ok = start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric();
        let rest = &name[start + "platform".len()..];
        let trimmed = rest.trim_start();
        if before_ok && trimmed.len() < rest.len() {
            let word: String = trimmed.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if !word.is_empty() {
                return word;
            }
        }
        from = start + "platform".len();
    }
    String::new()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Route {
    pub id: String,
    pub short_name: String,
    pub long_name: String,
    /// route_color as 0xAARRGGBB, if the feed gives one.
    pub color: Option<u32>,
    /// Kept after the main cache record, like platforms, so older caches still load (as
    /// trains).
    #[serde(skip)]
    pub mode: Mode,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trip {
    pub id: String,
    pub route: u32,
    pub service: u32,
    pub headsign: String,
}

/// One timed stop of a trip; a trip's stop times are kept in stop_sequence order.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct StopTime {
    pub stop: u32,
    pub arrival: i32,
    pub departure: i32,
}

/// Every trip's stop times, kept by pattern: trips that call at the same stops with the same
/// gaps between them share one list of times (counted from the first departure), and each
/// trip keeps only its pattern and when it leaves. Melbourne's 20.7 million stop times come
/// to about 23,000 patterns: 17 MB instead of 249 MB, in memory and in the saved file.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct StopTimes {
    /// Every pattern's times, one after another, from 0 at its first departure.
    times: Vec<StopTime>,
    /// Pattern p is `times[starts[p]..starts[p + 1]]`.
    starts: Vec<u32>,
    /// Each trip's pattern and first departure.
    trips: Vec<(u32, i32)>,
}

impl StopTimes {
    /// From each trip's stop times in order, sharing patterns.
    pub fn from_lists(lists: impl IntoIterator<Item = Vec<StopTime>>) -> StopTimes {
        let mut out = StopTimes { starts: vec![0], ..Default::default() };
        let mut seen: HashMap<Vec<StopTime>, u32> = HashMap::new();
        for list in lists {
            let first = list.first().map_or(0, |s| s.departure);
            let rel: Vec<StopTime> = list.iter().map(|s| StopTime { stop: s.stop, arrival: s.arrival - first, departure: s.departure - first }).collect();
            let p = match seen.get(&rel) {
                Some(&p) => p,
                None => {
                    let p = out.starts.len() as u32 - 1;
                    out.times.extend_from_slice(&rel);
                    out.starts.push(out.times.len() as u32);
                    seen.insert(rel, p);
                    p
                }
            };
            out.trips.push((p, first));
        }
        out
    }

    /// The number of trips.
    pub fn len(&self) -> usize {
        self.trips.len()
    }

    pub fn is_empty(&self) -> bool {
        self.trips.is_empty()
    }

    /// The number of patterns.
    pub fn patterns(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }

    /// Trip `t`'s stop times, in order.
    pub fn iter(&self, t: usize) -> impl ExactSizeIterator<Item = StopTime> + Clone + '_ {
        let (p, first) = self.trips[t];
        let (a, b) = (self.starts[p as usize] as usize, self.starts[p as usize + 1] as usize);
        self.times[a..b].iter().map(move |s| StopTime { stop: s.stop, arrival: s.arrival + first, departure: s.departure + first })
    }

    /// Trip `t`'s stop times, in order, as a list.
    pub fn get(&self, t: usize) -> Vec<StopTime> {
        self.iter(t).collect()
    }

    /// Every trip's stop times, in trip order.
    pub fn lists(&self) -> impl Iterator<Item = Vec<StopTime>> + '_ {
        (0..self.len()).map(|t| self.get(t))
    }

    /// About how much memory these take.
    pub fn bytes(&self) -> usize {
        self.times.capacity() * std::mem::size_of::<StopTime>() + self.starts.capacity() * 4 + self.trips.capacity() * 8
    }

    /// How many stop times there are over all trips.
    pub fn count(&self) -> usize {
        self.trips.iter().map(|&(p, _)| (self.starts[p as usize + 1] - self.starts[p as usize]) as usize).sum()
    }

    /// Adds a trip's stop times as a pattern of its own.
    pub fn push(&mut self, list: &[StopTime]) {
        if self.starts.is_empty() {
            self.starts.push(0);
        }
        let first = list.first().map_or(0, |s| s.departure);
        let p = self.starts.len() as u32 - 1;
        self.times.extend(list.iter().map(|s| StopTime { stop: s.stop, arrival: s.arrival - first, departure: s.departure - first }));
        self.starts.push(self.times.len() as u32);
        self.trips.push((p, first));
    }

    /// Adds `other`'s trips after these, their stops moved on by `stops0`.
    fn absorb(&mut self, other: StopTimes, stops0: u32) {
        if self.starts.is_empty() {
            self.starts.push(0);
        }
        let (p0, t0) = (self.starts.len() as u32 - 1, self.times.len() as u32);
        self.times.extend(other.times.into_iter().map(|s| StopTime { stop: s.stop + stops0, ..s }));
        self.starts.extend(other.starts.iter().skip(1).map(|&s| s + t0));
        self.trips.extend(other.trips.into_iter().map(|(p, f)| (p + p0, f)));
    }
}

impl From<Vec<Vec<StopTime>>> for StopTimes {
    fn from(lists: Vec<Vec<StopTime>>) -> StopTimes {
        StopTimes::from_lists(lists)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Calendar {
    pub service: u32,
    /// Bit 0 = Monday ... bit 6 = Sunday.
    pub days: u8,
    pub start: Date,
    pub end: Date,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalendarDate {
    pub service: u32,
    pub date: Date,
    pub added: bool,
}

/// transfers.txt. Type 4 with trip ids means "stay in your seat": the same train carries on
/// as another trip, as Metro Tunnel trains do at Town Hall.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transfer {
    pub from_stop: u32,
    pub to_stop: u32,
    pub kind: u8,
    pub min_seconds: Option<i32>,
    pub from_trip: Option<u32>,
    pub to_trip: Option<u32>,
}

impl Transfer {
    pub const IN_SEAT: u8 = 4;
    pub fn is_in_seat(&self) -> bool {
        self.kind == Self::IN_SEAT && self.from_trip.is_some() && self.to_trip.is_some()
    }
}

/// One downloaded part of a city's network (see [crate::city::Part]): what runs on it (None
/// to go by each route's route_type), the prefix its ids get, and where it was saved.
#[derive(Clone, Debug, PartialEq)]
pub struct PartFile {
    pub mode: Option<Mode>,
    pub prefix: String,
    pub path: std::path::PathBuf,
}

/// The parts of a GTFS feed the planner needs, with ids turned into indexes.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Feed {
    pub stops: Vec<Stop>,
    pub routes: Vec<Route>,
    pub trips: Vec<Trip>,
    /// Stop times per trip, same index as [Feed::trips], kept by pattern.
    pub stop_times: StopTimes,
    pub services: Vec<String>,
    pub calendars: Vec<Calendar>,
    pub calendar_dates: Vec<CalendarDate>,
    pub transfers: Vec<Transfer>,
    /// The railway track from shapes.txt, for the map: each shape simplified to 10 m, and
    /// shapes that follow the same track as an earlier one left out. (lat, lon) pairs.
    pub shapes: Vec<Vec<(f64, f64)>>,
    /// Bus routes' roads for the map, merged where routes share a road. Kept after the main
    /// cache record, so older caches still load (with none).
    #[serde(skip)]
    pub bus_lines: crate::routelines::RouteLines,
    /// The same for trams and trains, kept after the bus lines.
    #[serde(skip)]
    pub tram_lines: crate::routelines::RouteLines,
    #[serde(skip)]
    pub train_lines: crate::routelines::RouteLines,
    /// Ferry routes, kept after the train lines.
    #[serde(skip)]
    pub ferry_lines: crate::routelines::RouteLines,
    /// Each stop's wheelchair_boarding (0 not known, 1 step-free, 2 not), same index as
    /// [Feed::stops], and each trip's wheelchair_accessible, same index as [Feed::trips].
    /// Kept after the ferry lines; older caches have none, and every stop and trip reads as
    /// not known.
    #[serde(skip)]
    pub stop_access: Vec<u8>,
    #[serde(skip)]
    pub trip_access: Vec<u8>,
    /// Where a trip only sets down or only picks up: (trip, which of its stop times, the
    /// [crate::timetable::NO_BOARD] and [crate::timetable::NO_ALIGHT] bits), in order.
    /// Kept after the step-free access; older caches have none.
    #[serde(skip)]
    pub bans: Vec<(u32, u32, u8)>,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Zip(zip::result::ZipError),
    Csv(csv::Error),
    Cache(bincode::Error),
    Missing(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Zip(e) => write!(f, "zip: {e}"),
            Error::Csv(e) => write!(f, "csv: {e}"),
            Error::Cache(e) => write!(f, "cache: {e}"),
            Error::Missing(s) => write!(f, "{s}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
impl From<zip::result::ZipError> for Error {
    fn from(e: zip::result::ZipError) -> Self {
        Error::Zip(e)
    }
}
impl From<csv::Error> for Error {
    fn from(e: csv::Error) -> Self {
        Error::Csv(e)
    }
}
impl From<bincode::Error> for Error {
    fn from(e: bincode::Error) -> Self {
        Error::Cache(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Parses GTFS "HH:MM:SS" (hours may pass 24) into seconds after midnight.
pub fn parse_gtfs_time(s: &str) -> Option<i32> {
    let mut it = s.trim().split(':');
    let h: i32 = it.next()?.parse().ok()?;
    let m: i32 = it.next()?.parse().ok()?;
    let sec: i32 = it.next()?.parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some(h * 3600 + m * 60 + sec)
}

impl Feed {
    /// Reads a zip file from disk: the full Victorian download or a plain GTFS zip.
    pub fn read_zip_file(path: &Path) -> Result<Feed> {
        Self::read_zip(BufReader::new(File::open(path)?))
    }

    /// Reads a plain GTFS zip, or the Victorian download with metro trains, trams and buses
    /// each in its own numbered folder. The trains must be there; trams and buses are added
    /// when their folders are.
    pub fn read_zip<R: Read + Seek>(reader: R) -> Result<Feed> {
        let mut outer = ZipArchive::new(reader)?;
        if outer.index_for_name("stops.txt").is_some() {
            return Self::read_archive(&mut outer, None, true);
        }
        let names: Vec<String> = outer.file_names().map(str::to_string).collect();
        let inner_name = |mode: Mode| {
            names.iter().find(|n| {
                let n = n.replace('\\', "/");
                let dir = n.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                n.to_ascii_lowercase().ends_with(".zip") && dir.rsplit('/').next() == Some(mode.folder())
            })
        };
        if inner_name(Mode::Train).is_none() {
            return Err(Error::Missing("No stops.txt and no metro train folder (2/) in this zip".into()));
        }
        let mut feed = Feed::default();
        for mode in Mode::VICTORIAN {
            let Some(name) = inner_name(mode) else { continue };
            let mut bytes = Vec::new();
            outer.by_name(name)?.read_to_end(&mut bytes)?;
            let part = Self::read_archive(&mut ZipArchive::new(Cursor::new(bytes))?, Some(mode), mode == Mode::Train)?;
            feed.absorb(part, mode.id_prefix());
        }
        Ok(feed)
    }

    /// Reads the parts that [Feed::extract_parts_from_stream] saved: trains first, then
    /// trams and buses. Each part is a plain GTFS zip. `reading` is told each part's mode as
    /// it starts.
    pub fn read_parts(parts: &[(Mode, std::path::PathBuf)], mut reading: impl FnMut(Mode)) -> Result<Feed> {
        let files: Vec<PartFile> =
            parts.iter().map(|(m, p)| PartFile { mode: Some(*m), prefix: m.id_prefix().to_string(), path: p.clone() }).collect();
        Self::read_part_files(&files, |m| reading(m.unwrap_or_default()))
    }

    /// Reads a city's parts, each a plain GTFS zip with its own id prefix: trains first,
    /// then the rest. A part with no mode is a whole network, its modes taken from
    /// route_type. `reading` is told each part's mode as it starts.
    pub fn read_part_files(parts: &[PartFile], mut reading: impl FnMut(Option<Mode>)) -> Result<Feed> {
        let mut feed = Feed::default();
        let mut sorted: Vec<&PartFile> = parts.iter().collect();
        sorted.sort_by_key(|p| p.mode.map_or(0, |m| m.code()));
        for p in sorted {
            reading(p.mode);
            let mut zip = ZipArchive::new(BufReader::new(File::open(&p.path)?))?;
            let part = Self::read_archive(&mut zip, p.mode, p.mode.is_none_or(|m| m == Mode::Train))?;
            feed.absorb(part, &p.prefix);
        }
        Ok(feed)
    }

    /// Copies the metro train, tram and bus zips out of the full Victorian download while it
    /// streams in, into `dir` as train.zip, tram.zip and bus.zip, and stops reading once it
    /// has all three, so the 300 MB file is never saved. Returns the parts found, which is
    /// empty when the stream is a plain GTFS zip. The download has sizes in its local
    /// headers, which streaming needs; Import zip still reads any layout.
    pub fn extract_parts_from_stream<R: Read>(mut reader: R, dir: &Path) -> Result<Vec<(Mode, std::path::PathBuf)>> {
        let mut found = Vec::new();
        while let Some(mut entry) = zip::read::read_zipfile_from_stream(&mut reader)? {
            let name = entry.name().replace('\\', "/");
            let name = name.trim_start_matches("./");
            let mode = Mode::VICTORIAN.into_iter().find(|m| name == format!("{}/google_transit.zip", m.folder()));
            if let Some(mode) = mode {
                if !found.iter().any(|(m, _)| *m == mode) {
                    let path = dir.join(format!("{}.zip", part_name(mode)));
                    let mut out = BufWriter::new(File::create(&path)?);
                    io::copy(&mut entry, &mut out)?;
                    out.flush()?;
                    found.push((mode, path));
                    if found.len() == Mode::VICTORIAN.len() {
                        break;
                    }
                }
            }
            // Dropping the entry reads past it to the next one.
        }
        Ok(found)
    }

    /// Copies the train, tram and bus parts out of a full Victorian download on disk, like
    /// [Feed::extract_parts_from_stream]. Empty when `src` is already a plain GTFS zip.
    pub fn extract_parts(src: &Path, dir: &Path) -> Result<Vec<(Mode, std::path::PathBuf)>> {
        let mut outer = ZipArchive::new(BufReader::new(File::open(src)?))?;
        if outer.index_for_name("stops.txt").is_some() {
            return Ok(Vec::new());
        }
        let names: Vec<String> = outer.file_names().map(str::to_string).collect();
        let mut found = Vec::new();
        for mode in Mode::VICTORIAN {
            let want = format!("{}/google_transit.zip", mode.folder());
            let Some(name) = names.iter().find(|n| n.replace('\\', "/").trim_start_matches("./") == want) else { continue };
            let path = dir.join(format!("{}.zip", part_name(mode)));
            let mut out = BufWriter::new(File::create(&path)?);
            io::copy(&mut outer.by_name(name)?, &mut out)?;
            out.flush()?;
            found.push((mode, path));
        }
        Ok(found)
    }

    /// Adds another part of the network: its ids get `prefix`, and its indexes move past
    /// this feed's. Track shapes are kept only from the trains, for the map's railway.
    pub fn absorb(&mut self, other: Feed, prefix: &str) {
        let (stops0, routes0, trips0, services0) =
            (self.stops.len() as u32, self.routes.len() as u32, self.trips.len() as u32, self.services.len() as u32);
        let id = |s: String| if prefix.is_empty() { s } else { format!("{prefix}{s}") };
        self.stops.extend(other.stops.into_iter().map(|s| Stop { id: id(s.id), parent: s.parent.map(|p| p + stops0), ..s }));
        self.routes.extend(other.routes.into_iter().map(|r| Route { id: id(r.id), ..r }));
        self.trips.extend(
            other.trips.into_iter().map(|t| Trip { id: id(t.id), route: t.route + routes0, service: t.service + services0, ..t }),
        );
        self.stop_times.absorb(other.stop_times, stops0);
        self.services.extend(other.services.into_iter().map(id));
        self.calendars.extend(other.calendars.into_iter().map(|c| Calendar { service: c.service + services0, ..c }));
        self.calendar_dates.extend(other.calendar_dates.into_iter().map(|c| CalendarDate { service: c.service + services0, ..c }));
        self.transfers.extend(other.transfers.into_iter().map(|t| Transfer {
            from_stop: t.from_stop + stops0,
            to_stop: t.to_stop + stops0,
            from_trip: t.from_trip.map(|x| x + trips0),
            to_trip: t.to_trip.map(|x| x + trips0),
            ..t
        }));
        // Each train part's track (a city can have more than one, such as Sydney's trains
        // and metro).
        self.shapes.extend(other.shapes);
        self.bus_lines.absorb(other.bus_lines);
        self.tram_lines.absorb(other.tram_lines);
        self.train_lines.absorb(other.train_lines);
        self.ferry_lines.absorb(other.ferry_lines);
        // Step-free access, padded with "not known" where a part has none.
        self.stop_access.resize(stops0 as usize, 0);
        self.stop_access.extend(other.stop_access);
        self.stop_access.resize(self.stops.len(), 0);
        self.trip_access.resize(trips0 as usize, 0);
        self.trip_access.extend(other.trip_access);
        self.trip_access.resize(self.trips.len(), 0);
        self.bans.extend(other.bans.into_iter().map(|(t, i, b)| (t + trips0, i, b)));
    }

    /// The bans at stop time `i` of `trip`.
    pub fn stop_bans(&self, trip: u32, i: usize) -> u8 {
        self.bans.binary_search_by_key(&(trip, i as u32), |b| (b.0, b.1)).map_or(0, |at| self.bans[at].2)
    }

    /// A stop's wheelchair_boarding: 0 not known, 1 step-free, 2 not.
    pub fn stop_access(&self, stop: u32) -> u8 {
        self.stop_access.get(stop as usize).copied().unwrap_or(0)
    }

    /// A trip's wheelchair_accessible: 0 not known, 1 step-free, 2 not.
    pub fn trip_access(&self, trip: u32) -> u8 {
        self.trip_access.get(trip as usize).copied().unwrap_or(0)
    }

    /// How many trips of each mode: (trains, trams, buses, ferries).
    pub fn mode_counts(&self) -> (usize, usize, usize, usize) {
        let mut n = (0, 0, 0, 0);
        for t in &self.trips {
            match self.routes[t.route as usize].mode {
                Mode::Train => n.0 += 1,
                Mode::Tram => n.1 += 1,
                Mode::Bus => n.2 += 1,
                Mode::Ferry => n.3 += 1,
            }
        }
        n
    }

    /// One plain GTFS zip. `mode` is what runs on every route, or None to go by route_type.
    fn read_archive<R: Read + Seek>(zip: &mut ZipArchive<R>, mode: Option<Mode>, with_shapes: bool) -> Result<Feed> {
        let mut feed = Feed::default();
        let mut stop_ix: HashMap<String, u32> = HashMap::new();
        let mut parents: Vec<Option<String>> = Vec::new();
        read_csv(zip, "stops.txt", true, |h, r| {
            let id = h.get(r, "stop_id").to_string();
            stop_ix.insert(id.clone(), feed.stops.len() as u32);
            parents.push(Some(h.get(r, "parent_station").to_string()).filter(|s| !s.is_empty()));
            let name = h.get(r, "stop_name").to_string();
            feed.stop_access.push(access_code(h.get(r, "wheelchair_boarding")));
            feed.stops.push(Stop {
                id,
                platform: platform_from_name(&name, h.get(r, "platform_code")),
                name,
                parent: None,
                location_type: h.get(r, "location_type").parse().unwrap_or(0),
                lat: h.get(r, "stop_lat").parse().unwrap_or(f64::NAN),
                lon: h.get(r, "stop_lon").parse().unwrap_or(f64::NAN),
            });
        })?;
        for (i, p) in parents.into_iter().enumerate() {
            feed.stops[i].parent = p.and_then(|p| stop_ix.get(&p).copied());
        }

        let mut route_ix: HashMap<String, u32> = HashMap::new();
        // Routes on the road (route_type 3 or 7xx), so replacement buses in the train feed
        // aren't drawn as railway lines.
        let mut on_road: Vec<bool> = Vec::new();
        read_csv(zip, "routes.txt", true, |h, r| {
            let rt = h.get(r, "route_type");
            let replacement = h.get(r, "route_short_name").eq_ignore_ascii_case("Replacement Bus");
            on_road.push(replacement || rt == "3" || (rt.len() == 3 && rt.starts_with('7')));
            let id = h.get(r, "route_id").to_string();
            route_ix.insert(id.clone(), feed.routes.len() as u32);
            let short = h.get(r, "route_short_name");
            feed.routes.push(Route {
                id,
                mode: mode.unwrap_or_else(|| Mode::from_route_type(h.get(r, "route_type"), short)),
                short_name: short.to_string(),
                long_name: h.get(r, "route_long_name").to_string(),
                color: parse_gtfs_color(h.get(r, "route_color")),
            });
        })?;

        let mut service_ix: HashMap<String, u32> = HashMap::new();
        let mut services: Vec<String> = Vec::new();
        let mut service = |id: &str| -> u32 {
            if let Some(&i) = service_ix.get(id) {
                return i;
            }
            services.push(id.to_string());
            service_ix.insert(id.to_string(), services.len() as u32 - 1);
            services.len() as u32 - 1
        };

        const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
        read_csv(zip, "calendar.txt", false, |h, r| {
            let mut days = 0u8;
            for (i, d) in DAYS.iter().enumerate() {
                if h.get(r, d) == "1" {
                    days |= 1 << i;
                }
            }
            if let (Some(start), Some(end)) = (Date::parse_compact(h.get(r, "start_date")), Date::parse_compact(h.get(r, "end_date"))) {
                feed.calendars.push(Calendar { service: service(h.get(r, "service_id")), days, start, end });
            }
        })?;
        read_csv(zip, "calendar_dates.txt", false, |h, r| {
            if let Some(date) = Date::parse_compact(h.get(r, "date")) {
                feed.calendar_dates.push(CalendarDate {
                    service: service(h.get(r, "service_id")),
                    date,
                    added: h.get(r, "exception_type") == "1",
                });
            }
        })?;

        let mut trip_ix: HashMap<String, u32> = HashMap::new();
        // Routes' shapes, for the map's route lines: shape id to route.
        let mut route_shapes: HashMap<String, u32> = HashMap::new();
        read_csv(zip, "trips.txt", true, |h, r| {
            let Some(&route) = route_ix.get(h.get(r, "route_id")) else { return };
            let road_in_rail = feed.routes[route as usize].mode == Mode::Train && on_road[route as usize];
            let shape = h.get(r, "shape_id");
            if !road_in_rail && !shape.is_empty() && !route_shapes.contains_key(shape) {
                route_shapes.insert(shape.to_string(), route);
            }
            let id = h.get(r, "trip_id").to_string();
            trip_ix.insert(id.clone(), feed.trips.len() as u32);
            feed.trip_access.push(access_code(h.get(r, "wheelchair_accessible")));
            feed.trips.push(Trip { id, route, service: service(h.get(r, "service_id")), headsign: h.get(r, "trip_headsign").to_string() });
        })?;
        feed.services = services;

        // Each row with its sequence, times (absent at an untimed stop) and bans.
        let mut times: Vec<Vec<StopRow>> = vec![Vec::new(); feed.trips.len()];
        read_csv(zip, "stop_times.txt", true, |h, r| {
            let (Some(&t), Some(&stop)) = (trip_ix.get(h.get(r, "trip_id")), stop_ix.get(h.get(r, "stop_id"))) else { return };
            let arr = parse_gtfs_time(h.get(r, "arrival_time"));
            let dep = parse_gtfs_time(h.get(r, "departure_time"));
            let seq: u32 = h.get(r, "stop_sequence").parse().unwrap_or(0);
            let mut bans = 0;
            if h.get(r, "pickup_type") == "1" {
                bans |= crate::timetable::NO_BOARD;
            }
            if h.get(r, "drop_off_type") == "1" {
                bans |= crate::timetable::NO_ALIGHT;
            }
            times[t as usize].push(StopRow { seq, stop, times: arr.or(dep).zip(dep.or(arr)), bans });
        })?;
        let mut bans = Vec::new();
        feed.stop_times = StopTimes::from_lists(times.into_iter().enumerate().map(|(t, mut v)| {
            v.sort_by_key(|row| row.seq);
            let list = timed_stops(&v);
            let last = list.len().saturating_sub(1);
            for (i, &(_, b)) in list.iter().enumerate() {
                // Getting off where a trip starts, or on where it ends, means nothing.
                let b = b & if i == 0 { !crate::timetable::NO_ALIGHT } else { !0 } & if i == last { !crate::timetable::NO_BOARD } else { !0 };
                if b != 0 {
                    bans.push((t as u32, i as u32, b));
                }
            }
            list.into_iter().map(|(st, _)| st).collect()
        }));
        feed.bans = bans;

        read_csv(zip, "transfers.txt", false, |h, r| {
            let (Some(&from_stop), Some(&to_stop)) = (stop_ix.get(h.get(r, "from_stop_id")), stop_ix.get(h.get(r, "to_stop_id"))) else { return };
            feed.transfers.push(Transfer {
                from_stop,
                to_stop,
                kind: h.get(r, "transfer_type").parse().unwrap_or(0),
                min_seconds: h.get(r, "min_transfer_time").parse().ok(),
                from_trip: trip_ix.get(h.get(r, "from_trip_id")).copied(),
                to_trip: trip_ix.get(h.get(r, "to_trip_id")).copied(),
            });
        })?;
        if with_shapes || !route_shapes.is_empty() {
            let mut track = TrackReader::default();
            // One builder per mode, by Mode::code.
            let mut builders: [crate::routelines::Builder; 4] = std::array::from_fn(|m| match Mode::from_code(m as u8) {
                Mode::Train => crate::routelines::Builder::new().long_straights(),
                Mode::Ferry => crate::routelines::Builder::new().long_straights().prefer_detailed(),
                _ => crate::routelines::Builder::new(),
            });
            let mut used = [false; 4];
            read_shape_rows(zip, |id, pts| {
                // A part of one mode gives its whole track; a mixed zip leaves out the shapes
                // of its trams, buses and ferries.
                let rail = match (mode, route_shapes.get(id)) {
                    (None, Some(&route)) => feed.routes[route as usize].mode == Mode::Train,
                    _ => true,
                };
                if with_shapes && rail {
                    track.add(pts);
                }
                if let Some(&route) = route_shapes.get(id) {
                    let r = &feed.routes[route as usize];
                    let line: Vec<(f64, f64)> = pts.iter().map(|p| (p.1, p.2)).collect();
                    let m = r.mode.code() as usize;
                    builders[m].add_shape(crate::routelines::route_name(r), &line);
                    used[m] = true;
                }
            })?;
            feed.shapes = track.out;
            for (m, b) in builders.into_iter().enumerate() {
                if used[m] {
                    *feed.lines_mut(Mode::from_code(m as u8)) = b.finish();
                }
            }
        }
        Ok(feed)
    }

    /// The map's merged route lines for `mode`.
    pub fn lines(&self, mode: Mode) -> &crate::routelines::RouteLines {
        match mode {
            Mode::Train => &self.train_lines,
            Mode::Tram => &self.tram_lines,
            Mode::Bus => &self.bus_lines,
            Mode::Ferry => &self.ferry_lines,
        }
    }

    fn lines_mut(&mut self, mode: Mode) -> &mut crate::routelines::RouteLines {
        match mode {
            Mode::Train => &mut self.train_lines,
            Mode::Tram => &mut self.tram_lines,
            Mode::Bus => &mut self.bus_lines,
            Mode::Ferry => &mut self.ferry_lines,
        }
    }

    pub fn stop_time_count(&self) -> usize {
        self.stop_times.count()
    }

    /// The first and last day any service is listed for, from calendar.txt and the days
    /// calendar_dates.txt adds (a feed may list its days there only).
    pub fn date_range(&self) -> Option<(Date, Date)> {
        let added = self.calendar_dates.iter().filter(|c| c.added).map(|c| c.date);
        let start = self.calendars.iter().map(|c| c.start).chain(added.clone()).min()?;
        let end = self.calendars.iter().map(|c| c.end).chain(added).max()?;
        Some((start, end))
    }

    /// The last day the timetable still has most of its service: the last day with at
    /// least a quarter of the trips of its busiest day. A calendar row can run on long
    /// after the rest (Transport for NSW's bundles list a few services to the next
    /// October), so the last day anything is listed says little about when the timetable
    /// runs out.
    pub fn service_until(&self) -> Option<Date> {
        let (first, last) = self.date_range()?;
        // A bound on the days looked at, against a row dated a lifetime out. Wide, because
        // one old row left in a calendar can start years before the rest.
        let last = last.min(first.add_days(20 * 366));
        let mut per_service = vec![0u32; self.services.len()];
        for t in &self.trips {
            if let Some(n) = per_service.get_mut(t.service as usize) {
                *n += 1;
            }
        }
        let mut changes: HashMap<Date, Vec<(u32, bool)>> = HashMap::new();
        for c in &self.calendar_dates {
            changes.entry(c.date).or_default().push((c.service, c.added));
        }
        let mut on = vec![false; self.services.len()];
        let mut daily = Vec::new();
        let mut d = first;
        while d <= last {
            on.iter_mut().for_each(|x| *x = false);
            let bit = 1u8 << d.weekday();
            for c in self.calendars.iter().filter(|c| c.days & bit != 0 && c.start <= d && d <= c.end) {
                on[c.service as usize] = true;
            }
            for &(s, added) in changes.get(&d).map(Vec::as_slice).unwrap_or(&[]) {
                on[s as usize] = added;
            }
            daily.push(on.iter().zip(&per_service).filter(|(o, _)| **o).map(|(_, n)| *n as u64).sum::<u64>());
            d = d.add_days(1);
        }
        let busiest = daily.iter().copied().max().unwrap_or(0);
        if busiest == 0 {
            return Some(last);
        }
        let i = daily.iter().rposition(|&n| n * 4 >= busiest)?;
        Some(first.add_days(i as i32))
    }

    /// Station (parent) of a stop, or the stop itself.
    pub fn station_of(&self, stop: u32) -> u32 {
        self.stops[stop as usize].parent.unwrap_or(stop)
    }

    pub fn save_cache(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("tmp");
        self.write_cache(&tmp)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    fn write_cache(&self, tmp: &Path) -> Result<()> {
        {
            let mut w = BufWriter::new(File::create(tmp)?);
            w.write_all_magic()?;
            bincode::serialize_into(&mut w, self)?;
            // Platform numbers, one per stop, after the feed: an older cache simply ends
            // before them.
            let platforms: Vec<&str> = self.stops.iter().map(|s| s.platform.as_str()).collect();
            bincode::serialize_into(&mut w, &platforms)?;
            // Then what runs on each route; older caches end before it and load as trains.
            let modes: Vec<u8> = self.routes.iter().map(|r| r.mode.code()).collect();
            bincode::serialize_into(&mut w, &modes)?;
            // Then the route lines for the map; older caches end before them and have none.
            bincode::serialize_into(&mut w, &self.bus_lines)?;
            bincode::serialize_into(&mut w, &self.tram_lines)?;
            bincode::serialize_into(&mut w, &self.train_lines)?;
            bincode::serialize_into(&mut w, &self.ferry_lines)?;
            // Then step-free access; older caches end before it and read as not known.
            bincode::serialize_into(&mut w, &self.stop_access)?;
            bincode::serialize_into(&mut w, &self.trip_access)?;
            // Then set-down and pick-up only stops; older caches end before them.
            bincode::serialize_into(&mut w, &self.bans)?;
            w.flush()?;
        }
        Ok(())
    }

    pub fn load_cache(path: &Path) -> Result<Feed> {
        let file = File::open(path)?;
        let stamp = file.metadata().and_then(|m| m.modified()).ok();
        let mut r = BufReader::new(file);
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic)?;
        let old = &magic == OLD_CACHE_MAGIC;
        if &magic != CACHE_MAGIC && !old {
            return Err(Error::Missing("Timetable cache is from another version; import again".into()));
        }
        // A cache saved before patterns: read as it was, then shared out into patterns. It's
        // saved again in the new layout once it's all read (below).
        let mut feed: Feed = if old { bincode::deserialize_from::<_, FeedV2>(&mut r)?.into() } else { bincode::deserialize_from(&mut r)? };
        let platforms: Vec<String> = bincode::deserialize_from(&mut r).unwrap_or_default();
        if platforms.len() == feed.stops.len() {
            for (s, p) in feed.stops.iter_mut().zip(platforms) {
                s.platform = p;
            }
        }
        let modes: Vec<u8> = bincode::deserialize_from(&mut r).unwrap_or_default();
        if modes.len() == feed.routes.len() {
            for (route, m) in feed.routes.iter_mut().zip(modes) {
                route.mode = Mode::from_code(m);
            }
        }
        feed.bus_lines = bincode::deserialize_from(&mut r).unwrap_or_default();
        feed.tram_lines = bincode::deserialize_from(&mut r).unwrap_or_default();
        feed.train_lines = bincode::deserialize_from(&mut r).unwrap_or_default();
        feed.ferry_lines = bincode::deserialize_from(&mut r).unwrap_or_default();
        feed.stop_access = bincode::deserialize_from(&mut r).unwrap_or_default();
        feed.trip_access = bincode::deserialize_from(&mut r).unwrap_or_default();
        feed.bans = bincode::deserialize_from(&mut r).unwrap_or_default();
        if feed.stop_access.len() != feed.stops.len() {
            feed.stop_access = Vec::new();
        }
        if feed.trip_access.len() != feed.trips.len() {
            feed.trip_access = Vec::new();
        }
        if old {
            // Smaller and quicker to read next time. Written beside it under its own name,
            // and put in its place only if nothing (such as the weekly update) has saved a
            // newer timetable meanwhile; if it can't be saved, the old one still loads.
            drop(r);
            let tmp = path.with_extension("v3tmp");
            let same = || std::fs::metadata(path).and_then(|m| m.modified()).ok() == stamp;
            if feed.write_cache(&tmp).is_ok() && stamp.is_some() && same() {
                let _ = std::fs::rename(&tmp, path);
            }
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(feed)
    }
}

/// A stop_times row as read.
#[derive(Clone)]
struct StopRow {
    seq: u32,
    stop: u32,
    /// Arrival and departure; None where the feed leaves them blank.
    times: Option<(i32, i32)>,
    bans: u8,
}

/// A trip's rows, in order, as stop times with their bans. A blank time between two given
/// ones is shared out evenly between them, as GTFS asks; one with no time before or after it
/// is left out.
fn timed_stops(rows: &[StopRow]) -> Vec<(StopTime, u8)> {
    let mut out: Vec<(StopTime, u8)> = Vec::with_capacity(rows.len());
    let mut blank: Vec<&StopRow> = Vec::new();
    for row in rows {
        let Some((arrival, departure)) = row.times else {
            if !out.is_empty() {
                blank.push(row);
            }
            continue;
        };
        if let Some(&(prev, _)) = out.last() {
            let (from, span, n) = (i64::from(prev.departure), i64::from((arrival - prev.departure).max(0)), blank.len() as i64 + 1);
            for (k, b) in blank.drain(..).enumerate() {
                let at = (from + span * (k as i64 + 1) / n) as i32;
                out.push((StopTime { stop: b.stop, arrival: at, departure: at }, b.bans));
            }
        }
        out.push((StopTime { stop: row.stop, arrival, departure }, row.bans));
    }
    out
}

/// File name of a part copied out of the download.
fn part_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Train => "train",
        Mode::Tram => "tram",
        Mode::Bus => "bus",
        Mode::Ferry => "ferry",
    }
}

// Version 2 added stop positions, line colours and the track shapes for the map. Version 3
// keeps stop times by pattern ([StopTimes]); version 2 caches still load.
const CACHE_MAGIC: &[u8; 8] = b"ATPFEED3";
const OLD_CACHE_MAGIC: &[u8; 8] = b"MTPFEED2";

/// [Feed] as version 2 caches saved it: each trip's stop times as a list.
#[derive(Deserialize)]
struct FeedV2 {
    stops: Vec<Stop>,
    routes: Vec<Route>,
    trips: Vec<Trip>,
    stop_times: Vec<Vec<StopTime>>,
    services: Vec<String>,
    calendars: Vec<Calendar>,
    calendar_dates: Vec<CalendarDate>,
    transfers: Vec<Transfer>,
    shapes: Vec<Vec<(f64, f64)>>,
}

impl From<FeedV2> for Feed {
    fn from(f: FeedV2) -> Feed {
        Feed {
            stops: f.stops,
            routes: f.routes,
            trips: f.trips,
            stop_times: StopTimes::from_lists(f.stop_times),
            services: f.services,
            calendars: f.calendars,
            calendar_dates: f.calendar_dates,
            transfers: f.transfers,
            shapes: f.shapes,
            ..Default::default()
        }
    }
}

trait WriteMagic {
    fn write_all_magic(&mut self) -> io::Result<()>;
}
impl<W: io::Write> WriteMagic for W {
    fn write_all_magic(&mut self) -> io::Result<()> {
        self.write_all(CACHE_MAGIC)
    }
}

/// wheelchair_boarding or wheelchair_accessible as 0 (empty or not known), 1 or 2.
fn access_code(v: &str) -> u8 {
    match v.trim() {
        "1" => 1,
        "2" => 2,
        _ => 0,
    }
}

/// Parses a GTFS colour such as "34ACE1" into 0xAARRGGBB, or None.
pub fn parse_gtfs_color(hex: &str) -> Option<u32> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    u32::from_str_radix(h, 16).ok().map(|c| 0xFF00_0000 | c)
}

/// Turns shapes.txt's shapes into simplified, de-duplicated railway tracks: exact copies
/// are skipped before simplifying, and shapes that simplify to the same track as an earlier
/// one after it. (shapes.txt is the biggest file in the metro feed: about 1.3 million points
/// in 2,000 shapes, most of them the same tracks again.)
#[derive(Default)]
struct TrackReader {
    out: Vec<Vec<(f64, f64)>>,
    seen_raw: std::collections::HashSet<u64>,
    seen_track: std::collections::HashSet<u64>,
}

impl TrackReader {
    fn add(&mut self, pts: &[(u32, f64, f64)]) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut raw = DefaultHasher::new();
        for p in pts.iter() {
            p.1.to_bits().hash(&mut raw);
            p.2.to_bits().hash(&mut raw);
        }
        if self.seen_raw.insert(raw.finish()) {
            let line: Vec<(f64, f64)> = pts.iter().map(|p| (p.1, p.2)).collect();
            let simple = crate::map::simplify(&line, crate::map::SIMPLIFY_METRES);
            let mut sig = DefaultHasher::new();
            crate::map::track_signature(&simple).hash(&mut sig);
            if self.seen_track.insert(sig.finish()) {
                self.out.push(simple);
            }
        }
    }
}

/// Reads shapes.txt and hands each shape with at least two points to `shape`, with its id
/// and its (sequence, lat, lon) points in shape_pt_sequence order. Rows of one shape are
/// expected together, as feeds write them.
fn read_shape_rows<R: Read + Seek>(zip: &mut ZipArchive<R>, mut shape: impl FnMut(&str, &[(u32, f64, f64)])) -> Result<()> {
    let mut id = String::new();
    let mut pts: Vec<(u32, f64, f64)> = Vec::new();
    let mut flush = |id: &str, pts: &mut Vec<(u32, f64, f64)>| {
        if pts.len() >= 2 {
            pts.sort_by_key(|p| p.0);
            shape(id, pts);
        }
        pts.clear();
    };
    read_csv(zip, "shapes.txt", false, |h, r| {
        let (Ok(lat), Ok(lon)) = (h.get(r, "shape_pt_lat").parse::<f64>(), h.get(r, "shape_pt_lon").parse::<f64>()) else { return };
        let this = h.get(r, "shape_id");
        if this != id {
            flush(&id, &mut pts);
            id.clear();
            id.push_str(this);
        }
        pts.push((h.get(r, "shape_pt_sequence").parse().unwrap_or(pts.len() as u32), lat, lon));
    })?;
    flush(&id, &mut pts);
    Ok(())
}

/// Column lookup by header name.
struct Header(HashMap<String, usize>);

impl Header {
    fn get<'a>(&self, r: &'a csv::StringRecord, name: &str) -> &'a str {
        self.0.get(name).and_then(|&i| r.get(i)).map(str::trim).unwrap_or("")
    }
}

fn read_csv<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    required: bool,
    mut row: impl FnMut(&Header, &csv::StringRecord),
) -> Result<()> {
    let Some(index) = zip.index_for_name(name) else {
        return if required { Err(Error::Missing(format!("{name} missing from the GTFS zip"))) } else { Ok(()) };
    };
    let file = zip.by_index(index)?;
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(BufReader::with_capacity(1 << 16, file));
    let header = Header(
        rdr.headers()?
            .iter()
            .enumerate()
            .map(|(i, h)| (h.trim_start_matches('\u{feff}').trim().to_string(), i))
            .collect(),
    );
    let mut rec = csv::StringRecord::new();
    while rdr.read_record(&mut rec)? {
        row(&header, &rec);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            w.start_file(*name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            w.write_all(bytes).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn part(stop: &str, name: &str, route_type: &str) -> Vec<u8> {
        let stops = format!("stop_id,stop_name,stop_lat,stop_lon\n{stop},{name},-37.8,144.9\n");
        let routes = format!("route_id,route_short_name,route_long_name,route_type\nR,{name},{name} Line,{route_type}\n");
        let trips = "route_id,service_id,trip_id\nR,S,T\n";
        let times = format!("trip_id,stop_id,arrival_time,departure_time,stop_sequence\nT,{stop},08:00:00,08:00:00,1\n");
        let cal = "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nS,1,1,1,1,1,0,0,20261201,20261231\n";
        zip_of(&[
            ("stops.txt", stops.as_bytes()),
            ("routes.txt", routes.as_bytes()),
            ("trips.txt", trips.as_bytes()),
            ("stop_times.txt", times.as_bytes()),
            ("calendar.txt", cal.as_bytes()),
        ])
    }

    #[test]
    fn service_until_skips_a_few_services_listed_far_ahead() {
        let d = |m: u32, day: u32, y: i32| Date::from_ymd(y, m, day);
        let mut f = Feed { services: vec!["main".into(), "stray".into(), "extra".into()], ..Default::default() };
        for i in 0..40 {
            f.trips.push(Trip { id: format!("m{i}"), route: 0, service: 0, headsign: String::new() });
        }
        f.trips.push(Trip { id: "s".into(), route: 0, service: 1, headsign: String::new() });
        f.trips.push(Trip { id: "x".into(), route: 0, service: 2, headsign: String::new() });
        // The timetable to the end of January; one school service listed to next October.
        f.calendars.push(Calendar { service: 0, days: 0x7f, start: d(12, 1, 2026), end: d(1, 31, 2027) });
        f.calendars.push(Calendar { service: 1, days: 0x1f, start: d(12, 1, 2026), end: d(10, 15, 2027) });
        // A day added only in calendar_dates still counts toward the range.
        f.calendar_dates.push(CalendarDate { service: 2, date: d(11, 20, 2027), added: true });
        assert_eq!(f.date_range(), Some((d(12, 1, 2026), d(11, 20, 2027))));
        assert_eq!(f.service_until(), Some(d(1, 31, 2027)));
        // Taking the main service off its last days moves the end back.
        f.calendar_dates.push(CalendarDate { service: 0, date: d(1, 31, 2027), added: false });
        assert_eq!(f.service_until(), Some(d(1, 30, 2027)));
        // One row left over from years ago doesn't stop the search short of now.
        f.calendars.push(Calendar { service: 1, days: 0x1f, start: d(1, 1, 2023), end: d(1, 31, 2023) });
        assert_eq!(f.service_until(), Some(d(1, 30, 2027)));
    }

    #[test]
    fn trains_trams_and_buses_are_copied_out_of_a_streamed_download() {
        let train = part("1", "Westall", "2");
        let tram = part("1", "Swanston St", "0");
        let bus = part("1", "Centre Rd", "3");
        let regional = part("9", "Geelong", "2");
        let outer = zip_of(&[
            ("1/google_transit.zip", &regional),
            ("2/google_transit.zip", &train),
            ("3/google_transit.zip", &tram),
            ("4/google_transit.zip", &bus),
        ]);
        let dir = std::env::temp_dir().join(format!("mtp-parts-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let parts = Feed::extract_parts_from_stream(Cursor::new(&outer), &dir).unwrap();
        assert_eq!(parts.iter().map(|p| p.0).collect::<Vec<_>>(), vec![Mode::Train, Mode::Tram, Mode::Bus]);
        assert_eq!(std::fs::read(&parts[1].1).unwrap(), tram);
        let feed = Feed::read_parts(&parts, |_| {}).unwrap();
        // The same stop id "1" in each part stays three different stops.
        let ids: Vec<&str> = feed.stops.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["1", "tram:1", "bus:1"]);
        assert_eq!(feed.routes.iter().map(|r| r.mode).collect::<Vec<_>>(), vec![Mode::Train, Mode::Tram, Mode::Bus]);
        assert_eq!(feed.stop_times.get(2)[0].stop, 2);
        assert_eq!(feed.trips[2].service, 2);
        assert_eq!(feed.services, vec!["S", "tram:S", "bus:S"]);
        assert_eq!(feed.mode_counts(), (1, 1, 1, 0));
        // Reading the whole download at once gives the same, and the modes survive the cache.
        let whole = Feed::read_zip(Cursor::new(&outer)).unwrap();
        assert_eq!(whole.stops.len(), 3);
        let path = dir.join("feed.cache");
        whole.save_cache(&path).unwrap();
        let back = Feed::load_cache(&path).unwrap();
        assert_eq!(back.routes.iter().map(|r| r.mode).collect::<Vec<_>>(), vec![Mode::Train, Mode::Tram, Mode::Bus]);
        // A plain zip goes by route_type, and has no parts to copy out.
        let plain = Feed::read_zip(Cursor::new(&tram)).unwrap();
        assert_eq!(plain.routes[0].mode, Mode::Tram);
        assert!(Feed::extract_parts_from_stream(Cursor::new(&train), &dir).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trips_with_the_same_stops_and_gaps_share_a_pattern() {
        let st = |stop, t| StopTime { stop, arrival: t, departure: t + 30 };
        let lists = vec![
            vec![st(0, 100), st(1, 400)],
            vec![st(0, 1000), st(1, 1300)], // same gaps, later
            vec![st(0, 2000), st(1, 2400)], // slower
            vec![],
            vec![st(2, 50)],
        ];
        let mut times = StopTimes::from_lists(lists.clone());
        assert_eq!(times.len(), 5);
        assert_eq!(times.patterns(), 4);
        assert_eq!(times.count(), 7);
        assert_eq!(times.lists().collect::<Vec<_>>(), lists);
        assert_eq!(times.iter(1).len(), 2);
        // A part added after keeps its own stops, moved on, and its own patterns.
        times.absorb(StopTimes::from_lists(vec![vec![st(0, 10), st(1, 310)]]), 10);
        assert_eq!(times.get(5), vec![st(10, 10), st(11, 310)]);
        assert_eq!(times.get(1), lists[1]);
        times.push(&[st(3, 5)]);
        assert_eq!(times.get(6), vec![st(3, 5)]);
    }

    #[test]
    fn a_cache_from_before_patterns_still_loads_and_is_saved_anew() {
        #[derive(Serialize)]
        struct OldFeed<'a> {
            stops: &'a Vec<Stop>,
            routes: &'a Vec<Route>,
            trips: &'a Vec<Trip>,
            stop_times: Vec<Vec<StopTime>>,
            services: &'a Vec<String>,
            calendars: &'a Vec<Calendar>,
            calendar_dates: &'a Vec<CalendarDate>,
            transfers: &'a Vec<Transfer>,
            shapes: &'a Vec<Vec<(f64, f64)>>,
        }
        let mut f = Feed::default();
        f.trips.push(Trip { id: "t1".into(), route: 0, service: 0, headsign: "B".into() });
        f.trips.push(Trip { id: "t2".into(), route: 0, service: 0, headsign: "B".into() });
        let lists = vec![
            vec![StopTime { stop: 0, arrival: 60, departure: 60 }, StopTime { stop: 1, arrival: 360, departure: 360 }],
            vec![StopTime { stop: 0, arrival: 960, departure: 960 }, StopTime { stop: 1, arrival: 1260, departure: 1260 }],
        ];
        let dir = std::env::temp_dir().join(format!("atp-v2-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("feed.cache");
        {
            let mut w = BufWriter::new(File::create(&path).unwrap());
            w.write_all(OLD_CACHE_MAGIC).unwrap();
            let old = OldFeed {
                stops: &f.stops,
                routes: &f.routes,
                trips: &f.trips,
                stop_times: lists.clone(),
                services: &f.services,
                calendars: &f.calendars,
                calendar_dates: &f.calendar_dates,
                transfers: &f.transfers,
                shapes: &f.shapes,
            };
            bincode::serialize_into(&mut w, &old).unwrap();
        }
        let back = Feed::load_cache(&path).unwrap();
        assert_eq!(back.stop_times.lists().collect::<Vec<_>>(), lists);
        assert_eq!(back.stop_times.patterns(), 1);
        assert_eq!(back.trips.len(), 2);
        // Saved again in the new layout, which loads the same.
        let mut magic = [0u8; 8];
        File::open(&path).unwrap().read_exact(&mut magic).unwrap();
        assert_eq!(&magic, CACHE_MAGIC);
        assert_eq!(Feed::load_cache(&path).unwrap().stop_times, back.stop_times);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn untimed_stops_are_timed_and_set_down_only_stops_are_marked() {
        let files: &[(&str, &[u8])] = &[
            ("stops.txt", b"stop_id,stop_name\nA,Alpha\nB,Bravo\nC,Charlie\n"),
            ("routes.txt", b"route_id,route_short_name,route_long_name,route_type\nR,R,R Line,2\n"),
            ("trips.txt", b"route_id,service_id,trip_id\nR,S,T\n"),
            ("stop_times.txt", b"trip_id,stop_id,arrival_time,departure_time,stop_sequence,pickup_type,drop_off_type\nT,A,08:00:00,08:00:00,1,0,1\nT,B,,,2,1,0\nT,C,08:20:00,08:20:00,3,1,0\n"),
        ];
        let feed = Feed::read_zip(Cursor::new(zip_of(files))).unwrap();
        assert_eq!(feed.stop_times.get(0).iter().map(|s| s.arrival).collect::<Vec<_>>(), vec![28_800, 29_400, 30_000]);
        // Only the middle stop's ban means anything.
        assert_eq!(feed.bans, vec![(0, 1, crate::timetable::NO_BOARD)]);
        let dir = std::env::temp_dir().join(format!("atp-bans-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("feed.cache");
        feed.save_cache(&path).unwrap();
        assert_eq!(Feed::load_cache(&path).unwrap().bans, feed.bans);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replacement_buses_stay_with_the_trains() {
        assert_eq!(Mode::from_route_type("3", "Replacement Bus"), Mode::Train);
        assert_eq!(Mode::from_route_type("3", "903"), Mode::Bus);
        assert_eq!(Mode::from_route_type("", "Upfield"), Mode::Train);
    }

    #[test]
    fn route_lines_leave_out_replacement_buses_and_are_cached() {
        let files: &[(&str, &[u8])] = &[
            ("stops.txt", b"stop_id,stop_name,stop_lat,stop_lon\nA,Alpha,-37.8,144.9\n"),
            ("routes.txt", b"route_id,route_short_name,route_long_name,route_type\nCBE,Cranbourne,Cranbourne Line,2\nRB,Replacement Bus,Upfield,714\nRB2,Replacement Bus,Upfield,2\nB9,903,Altona - Mordialloc,3\n"),
            ("trips.txt", b"route_id,service_id,trip_id,shape_id\nCBE,S,t1,a\nRB,S,t2,b\nRB2,S,t3,b\nB9,S,t4,c\n"),
            ("stop_times.txt", b"trip_id,stop_id,arrival_time,departure_time,stop_sequence\n"),
            ("shapes.txt", b"shape_id,shape_pt_lat,shape_pt_lon,shape_pt_sequence\n\
a,-37.80,144.90,1\na,-37.80,144.92,2\n\
b,-37.85,144.90,1\nb,-37.85,144.92,2\n\
c,-37.90,144.90,1\nc,-37.90,144.92,2\n"),
        ];
        let feed = Feed::read_zip(Cursor::new(zip_of(files))).unwrap();
        assert_eq!(feed.train_lines.names, vec!["Cranbourne"]);
        assert_eq!(feed.bus_lines.names, vec!["903"]);
        assert!(feed.tram_lines.is_empty());
        let dir = std::env::temp_dir().join(format!("route-lines-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("feed.cache");
        feed.save_cache(&path).unwrap();
        let back = Feed::load_cache(&path).unwrap();
        assert_eq!((back.train_lines.clone(), back.bus_lines.clone()), (feed.train_lines.clone(), feed.bus_lines.clone()));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn positions_colours_and_track_are_read_for_the_map() {
        let files: &[(&str, &[u8])] = &[
            ("stops.txt", b"stop_id,stop_name,stop_lat,stop_lon,location_type,parent_station\nW,Westall,-37.938,145.139,1,\nW1,Westall Platform 1,-37.938,145.139,0,W\nX,Nowhere,,,1,\n"),
            ("routes.txt", b"route_id,route_short_name,route_long_name,route_color\nCBE,Cranbourne,Cranbourne Line,279FD5\nUFD,Upfield,Upfield Line,\n"),
            ("trips.txt", b"route_id,service_id,trip_id\n"),
            ("stop_times.txt", b"trip_id,stop_id,arrival_time,departure_time,stop_sequence\n"),
            // Shape b is a copy of a; shape c is a's track with a point on the straight bit (simplifies to the same).
            ("shapes.txt", b"shape_id,shape_pt_lat,shape_pt_lon,shape_pt_sequence\n\
a,-37.80,144.90,1\na,-37.80,144.92,2\na,-37.82,144.92,3\n\
b,-37.80,144.90,1\nb,-37.80,144.92,2\nb,-37.82,144.92,3\n\
c,-37.80,144.90,1\nc,-37.80,144.91,2\nc,-37.80,144.92,3\nc,-37.82,144.92,4\n\
d,-37.90,145.00,2\nd,-37.90,145.10,1\n"),
        ];
        let feed = Feed::read_zip(Cursor::new(zip_of(files))).unwrap();
        assert_eq!((feed.stops[0].lat, feed.stops[0].lon), (-37.938, 145.139));
        assert!(feed.stops[2].lat.is_nan(), "no position given");
        assert_eq!(feed.routes[0].color, Some(0xFF27_9FD5));
        assert_eq!(feed.routes[1].color, None);
        assert_eq!(feed.shapes.len(), 2, "copies left out: {:?}", feed.shapes);
        assert_eq!(feed.shapes[0], vec![(-37.80, 144.90), (-37.80, 144.92), (-37.82, 144.92)]);
        // Points come in shape_pt_sequence order.
        assert_eq!(feed.shapes[1], vec![(-37.90, 145.10), (-37.90, 145.00)]);

        // The cache keeps them.
        let dir = std::env::temp_dir().join(format!("mtp-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("feed.cache");
        feed.save_cache(&path).unwrap();
        let back = Feed::load_cache(&path).unwrap();
        assert_eq!(back.shapes, feed.shapes);
        assert_eq!(back.routes[0].color, Some(0xFF27_9FD5));
        // Platform numbers come back too, and a cache from before them still loads, without them.
        assert_eq!(feed.stops[1].platform, "1");
        assert_eq!(back.stops[1].platform, "1");
        let old = dir.join("old.cache");
        {
            let mut w = std::fs::File::create(&old).unwrap();
            w.write_all(CACHE_MAGIC).unwrap();
            bincode::serialize_into(&mut w, &feed).unwrap();
        }
        let back = Feed::load_cache(&old).unwrap();
        assert_eq!(back.stops.len(), 3);
        assert_eq!(back.stops[1].platform, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn platform_numbers_from_platform_code_or_the_name() {
        assert_eq!(platform_from_name("Westall", " 2 "), "2");
        assert_eq!(platform_from_name("Southern Cross platform 2A", ""), "2A");
        assert_eq!(platform_from_name("Southern Cross Platform 2A", "7"), "7");
        assert_eq!(platform_from_name("Flinders Street Station", ""), "");
        assert_eq!(platform_from_name("Replatform 3", ""), "");
        assert_eq!(platform_from_name("Platform", ""), "");
    }
}
