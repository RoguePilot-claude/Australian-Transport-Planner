//! The cities the app plans in, and what differs between them: where the timetable comes
//! from, the live feeds and how their API key is sent, the city's clock, where the map
//! starts, and the walking links written for the city. Everything else (reading GTFS, routing, the map) is the same
//! code for every city.
//!
//! Each city keeps its own saved timetable, trips, home and work and API key. Melbourne's
//! are where the app always kept them (the app's own folder), so people who used the app
//! before there were cities lose nothing; any other city's are in `cities/<id>/` inside it.
//! The city in use is saved in [CITY_FILE].

use crate::gtfs::Mode;
use crate::links::{self, WalkingLink};
use crate::map::LatLon;
use crate::tz::{self, Zone};
use std::path::{Path, PathBuf};

/// In the app's own folder: the id of the city in use. Missing means Melbourne.
pub const CITY_FILE: &str = "city.txt";

/// How the app reaches the transport agencies, chosen in Settings. By default each person
/// brings their own free API key and the phone asks the agency itself. An ATP server (a
/// small server of our own, such as one on a home Linux box) can hold the keys instead,
/// fetch each city's feeds every 15 to 30 seconds and answer every phone: every timetable
/// and live address then goes through it and no key is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access<'a> {
    /// The phone asks the agency, with the person's own key.
    Direct,
    /// The phone asks the server at this base address ("https://atp.example.net"), as
    /// `<base>/<city id>/<agency host>/<path>`.
    Proxy(&'a str),
}

/// In the app's own folder: the ATP server's address, when one is set in Settings.
pub const SERVER_FILE: &str = "feed_server.txt";

/// The ATP server the app uses until another address is saved in Settings.
pub const DEFAULT_SERVER: &str = "https://atp-feeds.rogue-api.workers.dev";

/// The server address to use, from what [SERVER_FILE] holds: the saved one, or
/// [DEFAULT_SERVER] when none is saved.
pub fn saved_server(text: &str) -> String {
    match text.trim() {
        "" => DEFAULT_SERVER.to_string(),
        t => t.to_string(),
    }
}

/// Whether `text` is a usable server address: https, or http to a phone-local test server.
pub fn server_address(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches('/');
    let ok = (t.starts_with("https://") && t.len() > 8) || (t.starts_with("http://") && t.len() > 7);
    (ok && !t.contains(char::is_whitespace)).then(|| t.to_string())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum City {
    #[default]
    Melbourne,
    Sydney,
    /// Brisbane and South East Queensland (Translink), the Gold Coast included.
    Brisbane,
    Adelaide,
    Perth,
    Canberra,
    /// Hobart, with the rest of Tasmania in the same timetable.
    Hobart,
    Auckland,
}

/// One plain GTFS zip of a city's network, downloaded on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// What runs on it, or None for a whole network whose routes say (route_type).
    pub mode: Option<Mode>,
    /// Put in front of its stop, trip and route ids so they can't clash with another part's
    /// (see [Mode::of_id]). Empty for the main train part, whose ids the live feeds use as is.
    pub prefix: &'static str,
    /// The file it's saved as while it's read.
    pub file: &'static str,
    pub url: &'static str,
}

/// Where a city's timetable comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Transport Victoria's one big zip, with each mode in a numbered folder.
    Victorian(&'static str),
    /// A plain GTFS zip for each part of the network, each its own download.
    Parts(&'static [Part]),
}

/// One live feed and the prefixes its ids get, to match the parts they're about. An alerts
/// feed for several parts names routes and stops of any of them, so each id is kept once for
/// each prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveUrl {
    pub url: &'static str,
    pub prefixes: &'static [&'static str],
}

const fn live(url: &'static str, prefixes: &'static [&'static str]) -> LiveUrl {
    LiveUrl { url, prefixes }
}

const VIC_GTFS_URL: &str = "https://opendata.transport.vic.gov.au/dataset/3f4e292e-7f8a-4ffe-831f-1953be0fe448/\
resource/8af7737c-5c9e-4022-aa98-911aa04370a7/download/gtfs.zip";

/// Metro trains only.
const VIC_TRIPS: [LiveUrl; 1] =
    [live("https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/trip-updates", &[""])];
const VIC_ALERTS: [LiveUrl; 1] =
    [live("https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/service-alerts", &[""])];
const VIC_POSITIONS: [LiveUrl; 1] =
    [live("https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/vehicle-positions", &[""])];

/// The prefixes of Sydney's parts. Light rail is three networks, each its own download.
const SYD_METRO: &str = "train-metro:";
const SYD_LR_INNER_WEST: &str = "tram-iw:";
const SYD_LR_CBD: &str = "tram-cse:";
const SYD_LR_PARRAMATTA: &str = "tram-par:";
const SYD_BUS: &str = "bus:";
const SYD_FERRY: &str = "ferry:";

/// Transport for NSW's "Timetables For Realtime" downloads: the bundles whose ids the
/// realtime feeds use. Sydney Metro is on version 2 of the API, the rest on version 1.
const SYD_PARTS: [Part; 7] = [
    Part { mode: Some(Mode::Train), prefix: "", file: "sydneytrains", url: "https://api.transport.nsw.gov.au/v1/gtfs/schedule/sydneytrains" },
    Part { mode: Some(Mode::Train), prefix: SYD_METRO, file: "metro", url: "https://api.transport.nsw.gov.au/v2/gtfs/schedule/metro" },
    Part {
        mode: Some(Mode::Tram),
        prefix: SYD_LR_INNER_WEST,
        file: "lightrail-innerwest",
        url: "https://api.transport.nsw.gov.au/v1/gtfs/schedule/lightrail/innerwest",
    },
    Part {
        mode: Some(Mode::Tram),
        prefix: SYD_LR_CBD,
        file: "lightrail-cbdandsoutheast",
        url: "https://api.transport.nsw.gov.au/v1/gtfs/schedule/lightrail/cbdandsoutheast",
    },
    Part {
        mode: Some(Mode::Tram),
        prefix: SYD_LR_PARRAMATTA,
        file: "lightrail-parramatta",
        url: "https://api.transport.nsw.gov.au/v1/gtfs/schedule/lightrail/parramatta",
    },
    Part { mode: Some(Mode::Ferry), prefix: SYD_FERRY, file: "sydneyferries", url: "https://api.transport.nsw.gov.au/v1/gtfs/schedule/ferries/sydneyferries" },
    Part { mode: Some(Mode::Bus), prefix: SYD_BUS, file: "buses", url: "https://api.transport.nsw.gov.au/v1/gtfs/schedule/buses" },
];

const LR: &[&str] = &[SYD_LR_INNER_WEST, SYD_LR_CBD, SYD_LR_PARRAMATTA];

/// Delays and cancellations. Buses are left out: their feed is many megabytes, too much to
/// fetch every two minutes on a phone.
const SYD_TRIPS: [LiveUrl; 6] = [
    live("https://api.transport.nsw.gov.au/v2/gtfs/realtime/sydneytrains", &[""]),
    live("https://api.transport.nsw.gov.au/v2/gtfs/realtime/metro", &[SYD_METRO]),
    live("https://api.transport.nsw.gov.au/v2/gtfs/realtime/lightrail/innerwest", &[SYD_LR_INNER_WEST]),
    live("https://api.transport.nsw.gov.au/v1/gtfs/realtime/lightrail/cbdandsoutheast", &[SYD_LR_CBD]),
    live("https://api.transport.nsw.gov.au/v1/gtfs/realtime/lightrail/parramatta", &[SYD_LR_PARRAMATTA]),
    live("https://api.transport.nsw.gov.au/v1/gtfs/realtime/ferries/sydneyferries", &[SYD_FERRY]),
];
const SYD_ALERTS: [LiveUrl; 4] = [
    live("https://api.transport.nsw.gov.au/v2/gtfs/alerts/sydneytrains", &[""]),
    live("https://api.transport.nsw.gov.au/v2/gtfs/alerts/metro", &[SYD_METRO]),
    live("https://api.transport.nsw.gov.au/v2/gtfs/alerts/lightrail", LR),
    live("https://api.transport.nsw.gov.au/v2/gtfs/alerts/ferries", &[SYD_FERRY]),
];
const SYD_POSITIONS: [LiveUrl; 6] = [
    live("https://api.transport.nsw.gov.au/v2/gtfs/vehiclepos/sydneytrains", &[""]),
    live("https://api.transport.nsw.gov.au/v2/gtfs/vehiclepos/metro", &[SYD_METRO]),
    live("https://api.transport.nsw.gov.au/v2/gtfs/vehiclepos/lightrail/innerwest", &[SYD_LR_INNER_WEST]),
    live("https://api.transport.nsw.gov.au/v1/gtfs/vehiclepos/lightrail/cbdandsoutheast", &[SYD_LR_CBD]),
    live("https://api.transport.nsw.gov.au/v1/gtfs/vehiclepos/lightrail/parramatta", &[SYD_LR_PARRAMATTA]),
    live("https://api.transport.nsw.gov.au/v1/gtfs/vehiclepos/ferries/sydneyferries", &[SYD_FERRY]),
];

/// Auckland Transport: one open GTFS zip for trains, buses and ferries, and one live feed of
/// each kind for the whole network.
const AKL_PARTS: [Part; 1] = [Part { mode: None, prefix: "", file: "auckland", url: "https://gtfs.at.govt.nz/gtfs.zip" }];
const AKL_TRIPS: [LiveUrl; 1] = [live("https://api.at.govt.nz/realtime/legacy/tripupdates", &[""])];
const AKL_ALERTS: [LiveUrl; 1] = [live("https://api.at.govt.nz/realtime/legacy/servicealerts", &[""])];
const AKL_POSITIONS: [LiveUrl; 1] = [live("https://api.at.govt.nz/realtime/legacy/vehiclelocations", &[""])];

/// Translink (South East Queensland): one open zip for trains, the Gold Coast light rail,
/// buses and ferries; open live feeds per mode, buses left out as in Sydney.
const SEQ_PARTS: [Part; 1] = [Part { mode: None, prefix: "", file: "seq", url: "https://gtfsrt.api.translink.com.au/GTFS/SEQ_GTFS.zip" }];
const SEQ_TRIPS: [LiveUrl; 3] = [
    live("https://gtfsrt.api.translink.com.au/api/realtime/SEQ/TripUpdates/Rail", &[""]),
    live("https://gtfsrt.api.translink.com.au/api/realtime/SEQ/TripUpdates/Tram", &[""]),
    live("https://gtfsrt.api.translink.com.au/api/realtime/SEQ/TripUpdates/Ferry", &[""]),
];
const SEQ_ALERTS: [LiveUrl; 1] = [live("https://gtfsrt.api.translink.com.au/api/realtime/SEQ/alerts", &[""])];
const SEQ_POSITIONS: [LiveUrl; 3] = [
    live("https://gtfsrt.api.translink.com.au/api/realtime/SEQ/VehiclePositions/Rail", &[""]),
    live("https://gtfsrt.api.translink.com.au/api/realtime/SEQ/VehiclePositions/Tram", &[""]),
    live("https://gtfsrt.api.translink.com.au/api/realtime/SEQ/VehiclePositions/Ferry", &[""]),
];

/// Adelaide Metro: one open zip (trains, trams, buses) and open live feeds for everything.
const ADL_PARTS: [Part; 1] =
    [Part { mode: None, prefix: "", file: "adelaide", url: "https://gtfs.adelaidemetro.com.au/v1/static/latest/google_transit.zip" }];
const ADL_TRIPS: [LiveUrl; 1] = [live("https://gtfs.adelaidemetro.com.au/v1/realtime/trip_updates", &[""])];
const ADL_ALERTS: [LiveUrl; 1] = [live("https://gtfs.adelaidemetro.com.au/v1/realtime/service_alerts", &[""])];
const ADL_POSITIONS: [LiveUrl; 1] = [live("https://gtfs.adelaidemetro.com.au/v1/realtime/vehicle_positions", &[""])];

/// Perth: the Public Transport Authority's open zip (trains, buses, ferries). No open live data.
const PER_PARTS: [Part; 1] = [Part {
    mode: None,
    prefix: "",
    file: "perth",
    url: "https://www.transperth.wa.gov.au/TimetablePDFs/GoogleTransit/Production/google_transit.zip",
}];

/// Canberra: Transport Canberra's zip (buses, light rail) needs a client id and secret. Its
/// live feeds' addresses weren't published where we looked, so none yet.
const CBR_PARTS: [Part; 1] =
    [Part { mode: None, prefix: "", file: "canberra", url: "https://transport.api.act.gov.au/gtfs/data/gtfs/v2/google_transit.zip" }];

/// Tasmania's one open zip (Metro Tasmania and the other operators). No live data.
const TAS_PARTS: [Part; 1] =
    [Part { mode: None, prefix: "", file: "tasmania", url: "https://www.transport.tas.gov.au/__data/assets/file/0011/557615/tas_gtfs.zip" }];

impl City {
    /// In the order Settings lists them. Canberra is left out for now: its current
    /// timetable needs developer access that Transport Canberra gives to businesses, and the
    /// open zips it still publishes are an old bus timetable (it ran to July 2025) and the
    /// light rail alone. A Canberra saved from build 67 opens as Melbourne.
    pub const ALL: [City; 7] = [City::Melbourne, City::Sydney, City::Brisbane, City::Adelaide, City::Perth, City::Hobart, City::Auckland];

    /// The id saved in [CITY_FILE] and used for its folder.
    pub fn id(self) -> &'static str {
        match self {
            City::Melbourne => "melbourne",
            City::Sydney => "sydney",
            City::Brisbane => "brisbane",
            City::Adelaide => "adelaide",
            City::Perth => "perth",
            City::Canberra => "canberra",
            City::Hobart => "hobart",
            City::Auckland => "auckland",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            City::Melbourne => "Melbourne",
            City::Sydney => "Sydney",
            City::Brisbane => "Brisbane and South East Queensland",
            City::Adelaide => "Adelaide",
            City::Perth => "Perth",
            City::Canberra => "Canberra",
            City::Hobart => "Hobart and Tasmania",
            City::Auckland => "Auckland",
        }
    }

    pub fn from_id(id: &str) -> Option<City> {
        City::ALL.into_iter().find(|c| c.id() == id.trim())
    }

    /// The city saved in `base`'s [CITY_FILE], Melbourne when there is none.
    pub fn saved(base: &Path) -> City {
        std::fs::read_to_string(base.join(CITY_FILE)).ok().and_then(|t| City::from_id(&t)).unwrap_or_default()
    }

    /// The folder its timetable, trips and key are kept in: `base` itself for Melbourne.
    pub fn dir(self, base: &Path) -> PathBuf {
        match self {
            City::Melbourne => base.to_path_buf(),
            c => base.join("cities").join(c.id()),
        }
    }

    /// The folder for the city saved in `base`, made if it's missing.
    pub fn saved_dir(base: &Path) -> PathBuf {
        let dir = City::saved(base).dir(base);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// Who publishes the timetable and live feeds.
    pub fn agency(self) -> &'static str {
        match self {
            City::Melbourne => "Transport Victoria",
            City::Sydney => "Transport for NSW",
            City::Brisbane => "Translink",
            City::Adelaide => "Adelaide Metro",
            // The licence asks to say the data is free from www.transperth.wa.gov.au, and not
            // to use the Transperth name or marks with it.
            City::Perth => "the Public Transport Authority of WA (free from www.transperth.wa.gov.au)",
            City::Canberra => "Transport Canberra",
            City::Hobart => "the Tasmanian Government (Transport Tasmania)",
            City::Auckland => "Auckland Transport",
        }
    }

    /// Where to make the free account for the API key.
    pub fn key_site(self) -> &'static str {
        match self {
            City::Melbourne => "https://opendata.transport.vic.gov.au",
            City::Sydney => "https://opendata.transport.nsw.gov.au",
            City::Brisbane => "https://translink.com.au/about-translink/open-data",
            City::Adelaide => "https://www.adelaidemetro.com.au/developer-info",
            City::Perth => "https://www.transperth.wa.gov.au/About/Spatial-Data-Access",
            City::Canberra => "https://www.transport.act.gov.au/contact-us/information-for-developers",
            City::Hobart => "https://www.transport.tas.gov.au/public_transport/gtfs-data",
            City::Auckland => "https://dev-portal.at.govt.nz",
        }
    }

    /// How to get the key, in a line or two for Settings.
    pub fn key_steps(self) -> &'static str {
        match self {
            City::Melbourne => "Make a free account on Transport Victoria's open data portal, then My Account, Profile, API tokens.",
            City::Sydney => "Make a free account on Transport for NSW's Open Data Hub, add an application and copy its API key.",
            City::Auckland => "Make a free account on Auckland Transport's developer portal, subscribe to the Realtime API and copy your subscription key.",
            City::Brisbane | City::Adelaide => "No key needed: these live feeds are open to everyone.",
            City::Perth | City::Hobart => "No key needed, and there's no open live data for this city yet, so plans use the timetable.",
            City::Canberra => "Ask for access to the GTFS API on Transport Canberra's developer portal (approval takes a business day or two), then paste your client ID and client secret as id:secret. The timetable download needs it too.",
        }
    }

    pub fn source(self) -> Source {
        match self {
            City::Melbourne => Source::Victorian(VIC_GTFS_URL),
            City::Sydney => Source::Parts(&SYD_PARTS),
            City::Auckland => Source::Parts(&AKL_PARTS),
            City::Brisbane => Source::Parts(&SEQ_PARTS),
            City::Adelaide => Source::Parts(&ADL_PARTS),
            City::Perth => Source::Parts(&PER_PARTS),
            City::Canberra => Source::Parts(&CBR_PARTS),
            City::Hobart => Source::Parts(&TAS_PARTS),
        }
    }

    /// Whether downloading the timetable needs the API key too (Transport for NSW asks for
    /// it on every download; Transport Victoria's and Auckland Transport's are open).
    pub fn timetable_needs_key(self) -> bool {
        matches!(self, City::Sydney | City::Canberra)
    }

    /// Whether the city has live feeds at all.
    pub fn has_live(self) -> bool {
        !self.trip_updates().is_empty()
    }

    /// Whether its live feeds need an API key (Translink's and Adelaide Metro's are open).
    pub fn live_needs_key(self) -> bool {
        !matches!(self, City::Brisbane | City::Adelaide)
    }

    /// About how big the download is, for the button that starts it.
    pub fn download_size(self) -> &'static str {
        match self {
            City::Melbourne => "about 300 MB",
            City::Brisbane => "about 40 MB",
            _ => "a large download",
        }
    }

    /// The modes its timetable has.
    pub fn modes(self) -> &'static [Mode] {
        match self {
            City::Melbourne => &Mode::VICTORIAN,
            _ => &Mode::ALL,
        }
    }

    /// The live feeds: delays and cancellations, alerts, and where trains are.
    pub fn trip_updates(self) -> &'static [LiveUrl] {
        match self {
            City::Melbourne => &VIC_TRIPS,
            City::Sydney => &SYD_TRIPS,
            City::Auckland => &AKL_TRIPS,
            City::Brisbane => &SEQ_TRIPS,
            City::Adelaide => &ADL_TRIPS,
            City::Perth | City::Canberra | City::Hobart => &[],
        }
    }

    pub fn alerts(self) -> &'static [LiveUrl] {
        match self {
            City::Melbourne => &VIC_ALERTS,
            City::Sydney => &SYD_ALERTS,
            City::Auckland => &AKL_ALERTS,
            City::Brisbane => &SEQ_ALERTS,
            City::Adelaide => &ADL_ALERTS,
            City::Perth | City::Canberra | City::Hobart => &[],
        }
    }

    pub fn positions(self) -> &'static [LiveUrl] {
        match self {
            City::Melbourne => &VIC_POSITIONS,
            City::Sydney => &SYD_POSITIONS,
            City::Auckland => &AKL_POSITIONS,
            City::Brisbane => &SEQ_POSITIONS,
            City::Adelaide => &ADL_POSITIONS,
            City::Perth | City::Canberra | City::Hobart => &[],
        }
    }

    /// The address to fetch for one of the city's timetable or live `url`s under `access`.
    pub fn fetch_url(self, url: &str, access: Access) -> String {
        match access {
            Access::Direct => url.to_string(),
            Access::Proxy(base) => {
                let rest = url.split_once("://").map_or(url, |(_, r)| r);
                format!("{}/{}/{rest}", base.trim_end_matches('/'), self.id())
            }
        }
    }

    /// Whether the person needs a key of their own for live info (and Sydney's timetable).
    pub fn needs_own_key(access: Access) -> bool {
        access == Access::Direct
    }

    /// The headers for a request under `access`: with a server, none (it holds the keys).
    pub fn headers(self, key: &str, access: Access) -> Vec<(&'static str, String)> {
        match access {
            Access::Direct => self.live_headers(key),
            // Auckland's feeds still need asking for Protocol Buffers.
            Access::Proxy(_) => self.live_headers(key).into_iter().filter(|(h, _)| *h == "Accept").collect(),
        }
    }

    /// The headers for a live (or keyed timetable) request, the API key among them.
    /// Transport Victoria's page names KeyID and its OpenAPI files the other, so both are
    /// sent; Transport for NSW wants "apikey <key>"; Auckland Transport answers in JSON unless
    /// asked for Protocol Buffers.
    pub fn live_headers(self, key: &str) -> Vec<(&'static str, String)> {
        let key = key.trim().to_string();
        match self {
            City::Melbourne => vec![("KeyID", key.clone()), ("Ocp-Apim-Subscription-Key", key)],
            City::Sydney => vec![("Authorization", format!("apikey {key}"))],
            City::Auckland => vec![("Ocp-Apim-Subscription-Key", key), ("Accept", "application/x-protobuf".to_string())],
            // HTTP Basic: the client id and secret, typed as "id:secret".
            City::Canberra => vec![("Authorization", format!("Basic {}", base64(key.as_bytes())))],
            City::Brisbane | City::Adelaide | City::Perth | City::Hobart => Vec::new(),
        }
    }

    /// Pause between one live request and the next. Transport for NSW allows 5 a second.
    pub fn live_gap_ms(self) -> u64 {
        match self {
            City::Sydney => 250,
            _ => 0,
        }
    }

    /// Seconds between asking for train positions alone: while a train is tapped on the
    /// map (`picked`), and while you ride. Sydney's positions are six feeds, and Auckland
    /// Transport allows 35,000 calls a week and updates its feed every 30 s, so both ask
    /// less often than Melbourne.
    pub fn positions_every_secs(self, picked: bool) -> u64 {
        match (self, picked) {
            (City::Melbourne, true) => 3,
            (City::Melbourne, false) => 20,
            (City::Sydney, true) => 10,
            (City::Sydney, false) => 30,
            (City::Auckland, true) => 30,
            (City::Auckland, false) => 60,
            (City::Brisbane, true) => 10,
            (City::Adelaide, true) => 15,
            (_, true) => 15,
            (_, false) => 30,
        }
    }

    /// Where the map starts, before anything is planned.
    pub fn centre(self) -> LatLon {
        match self {
            City::Melbourne => LatLon::new(-37.81, 144.96),
            City::Sydney => LatLon::new(-33.8688, 151.2093),
            City::Auckland => LatLon::new(-36.8485, 174.7633),
            City::Brisbane => LatLon::new(-27.4698, 153.0251),
            City::Adelaide => LatLon::new(-34.9285, 138.6007),
            City::Perth => LatLon::new(-31.9523, 115.8613),
            City::Canberra => LatLon::new(-35.2809, 149.1300),
            City::Hobart => LatLon::new(-42.8821, 147.3272),
        }
    }

    /// The area place searches prefer: west, north, east, south.
    pub fn viewbox(self) -> &'static str {
        match self {
            City::Melbourne => "144.3,-37.3,145.7,-38.6",
            City::Sydney => "150.5,-33.4,151.4,-34.2",
            City::Auckland => "174.4,-36.4,175.3,-37.3",
            City::Brisbane => "152.6,-26.3,153.6,-28.2",
            City::Adelaide => "138.3,-34.5,139.0,-35.4",
            City::Perth => "115.5,-31.4,116.3,-32.6",
            City::Canberra => "148.9,-35.1,149.3,-35.6",
            City::Hobart => "146.9,-42.6,147.7,-43.2",
        }
    }

    /// The city's clock: the timetable's times are in it, whatever zone the phone is in.
    pub fn zone(self) -> Zone {
        match self {
            City::Melbourne | City::Sydney | City::Canberra | City::Hobart => tz::AUSTRALIA_EAST,
            City::Brisbane => tz::QUEENSLAND,
            City::Adelaide => tz::SOUTH_AUSTRALIA,
            City::Perth => tz::WESTERN_AUSTRALIA,
            City::Auckland => tz::NEW_ZEALAND,
        }
    }

    /// Walking links written by hand (Melbourne's Metro Tunnel changes). Elsewhere the
    /// timetable's own walks and the walks worked out between nearby stations are used.
    pub fn links(self) -> Vec<WalkingLink> {
        match self {
            City::Melbourne => links::defaults(),
            _ => Vec::new(),
        }
    }

    /// The country, as place searches name it.
    pub fn country(self) -> &'static str {
        match self {
            City::Auckland => "nz",
            _ => "au",
        }
    }

    /// The address that searches for a place in and around the city.
    pub fn place_search_url(self, query: &str) -> String {
        crate::places::search_url_in(query, self.country(), self.viewbox())
    }

    /// A sample trip for the empty Trip tab.
    pub fn example_trip(self) -> (&'static str, &'static str) {
        match self {
            City::Melbourne => ("Westall", "Upfield"),
            City::Sydney => ("Parramatta", "Manly Wharf"),
            City::Auckland => ("Britomart", "Devonport"),
            City::Brisbane => ("Central", "Fortitude Valley"),
            City::Adelaide => ("Adelaide", "Glenelg"),
            City::Perth => ("Perth", "Fremantle"),
            City::Canberra => ("Gungahlin Place", "Alinga Street"),
            City::Hobart => ("Hobart", "Glenorchy"),
        }
    }
}

/// Standard base64, for HTTP Basic sign-ins.
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn melbourne_stays_where_it_was_and_other_cities_get_a_folder() {
        let base = std::env::temp_dir().join(format!("city-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        assert_eq!(City::saved(&base), City::Melbourne);
        assert_eq!(City::saved_dir(&base), base);
        std::fs::write(base.join(CITY_FILE), "sydney\n").unwrap();
        assert_eq!(City::saved(&base), City::Sydney);
        assert_eq!(City::saved_dir(&base), base.join("cities").join("sydney"));
        assert!(base.join("cities/sydney").is_dir());
        std::fs::write(base.join(CITY_FILE), "atlantis").unwrap();
        assert_eq!(City::saved(&base), City::Melbourne);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn each_part_and_feed_has_a_prefix_of_its_own_mode() {
        let Source::Parts(parts) = City::Sydney.source() else { panic!() };
        let mut seen = std::collections::HashSet::new();
        for p in parts {
            assert!(seen.insert(p.prefix), "{} twice", p.prefix);
            assert_eq!(Some(Mode::of_id(&format!("{}123", p.prefix))), p.mode, "{}", p.file);
        }
        // Every live feed's prefix is one of the parts'.
        for f in City::Sydney.trip_updates().iter().chain(City::Sydney.alerts()).chain(City::Sydney.positions()) {
            for pre in f.prefixes {
                assert!(parts.iter().any(|p| p.prefix == *pre), "{}", f.url);
            }
        }
        assert_eq!(City::Sydney.live_headers(" k1 "), vec![("Authorization", "apikey k1".to_string())]);
        assert_eq!(City::Melbourne.live_headers("k").len(), 2);
        assert!(City::Auckland.live_headers("k").contains(&("Accept", "application/x-protobuf".to_string())));
        for c in City::ALL {
            assert_eq!(City::from_id(c.id()), Some(c));
            // A city with live feeds has all three kinds; one without has none.
            assert_eq!(c.trip_updates().is_empty(), c.positions().is_empty(), "{}", c.id());
            if !c.live_needs_key() {
                assert!(c.live_headers("anything").is_empty(), "{}", c.id());
            }
        }
        assert_eq!(base64(b"id:secret"), "aWQ6c2VjcmV0");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(City::Canberra.live_headers("id:secret"), vec![("Authorization", "Basic aWQ6c2VjcmV0".to_string())]);
        assert!(City::Brisbane.has_live() && !City::Perth.has_live() && !City::Brisbane.live_needs_key());
        assert!(!City::ALL.contains(&City::Canberra) && City::from_id("canberra").is_none());
        assert!(City::Sydney.links().is_empty() && !City::Melbourne.links().is_empty());
        // Through a server of our own: same paths, no key.
        let via = Access::Proxy("https://feeds.example.com/");
        assert_eq!(
            City::Sydney.fetch_url("https://api.transport.nsw.gov.au/v2/gtfs/realtime/metro", via),
            "https://feeds.example.com/sydney/api.transport.nsw.gov.au/v2/gtfs/realtime/metro"
        );
        assert_eq!(City::Sydney.fetch_url("https://a.b/c", Access::Direct), "https://a.b/c");
        assert!(City::Sydney.headers("k", via).is_empty());
        assert_eq!(City::Auckland.headers("k", via), vec![("Accept", "application/x-protobuf".to_string())]);
        assert!(!City::needs_own_key(via) && City::needs_own_key(Access::Direct));
        assert_eq!(server_address(" https://atp.example.net/ "), Some("https://atp.example.net".to_string()));
        assert_eq!(server_address("atp.example.net"), None);
        assert_eq!(saved_server(" \n"), DEFAULT_SERVER);
        assert_eq!(server_address(&saved_server("")).as_deref(), Some(DEFAULT_SERVER));
        assert_eq!(saved_server("https://atp.example.net\n"), "https://atp.example.net");
    }
}
