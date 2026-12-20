//! The Settings tab: how much slower a change option may be than the fastest, extra time to
//! change trains, walking pace, whether live info updates by itself, which kinds of transport
//! to plan with, whether the timetable updates by itself and whether to look for new builds. Kept as plain "key=value" lines.

use crate::routelines::LineStyle;
use crate::gtfs::Mode;
use crate::timetable::Timetable;
use crate::Seconds;

/// Change options shown: up to this many minutes slower than the fastest trip.
pub const CUTOFF_CHOICES: [i32; 4] = [15, 30, 45, 60];
/// Extra minutes added to every station's minimum change time.
pub const EXTRA_CHANGE_CHOICES: [i32; 3] = [0, 2, 5];
/// Walking pace as a percentage of the timetable's walking times (125 = a quarter slower).
pub const WALK_CHOICES: [i32; 3] = [100, 125, 150];
/// Minutes before each stop you get off at that the get-off alert comes (0 = no alert), in
/// the order the Settings tab lists them.
pub const GET_OFF_CHOICES: [i32; 4] = [2, 3, 5, 0];

/// What to plan with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Modes {
    #[default]
    All,
    TrainsAndTrams,
    TrainsOnly,
}

impl Modes {
    /// In the order the Settings tab lists them.
    pub const CHOICES: [Modes; 3] = [Modes::All, Modes::TrainsAndTrams, Modes::TrainsOnly];

    pub fn list(self) -> &'static [Mode] {
        match self {
            Modes::All => &Mode::ALL,
            Modes::TrainsAndTrams => &[Mode::Train, Mode::Tram],
            Modes::TrainsOnly => &[Mode::Train],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Modes::All => "Trains, trams, buses and ferries",
            Modes::TrainsAndTrams => "Trains and trams",
            Modes::TrainsOnly => "Trains only",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Modes::All => "all",
            Modes::TrainsAndTrams => "trams",
            Modes::TrainsOnly => "trains",
        }
    }
}

/// The order a plan's trains are listed in, picked above the results and kept for next time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    /// As planned: the soonest to get in first (latest to leave when arriving by a time).
    #[default]
    Soonest,
    /// The shortest trip first.
    Fastest,
    /// The fewest changes first.
    FewerChanges,
    /// The least walking first.
    LessWalking,
}

impl SortBy {
    /// In the order the Trip tab lists them.
    pub const CHOICES: [SortBy; 4] = [SortBy::Soonest, SortBy::Fastest, SortBy::FewerChanges, SortBy::LessWalking];

    pub fn label(self) -> &'static str {
        match self {
            SortBy::Soonest => "Soonest",
            SortBy::Fastest => "Fastest",
            SortBy::FewerChanges => "Fewer changes",
            SortBy::LessWalking => "Less walking",
        }
    }

    fn key(self) -> &'static str {
        match self {
            SortBy::Soonest => "soonest",
            SortBy::Fastest => "fastest",
            SortBy::FewerChanges => "changes",
            SortBy::LessWalking => "walking",
        }
    }
}

/// Dark colours for the looks that are light (Settings > Look and icon > Dark mode). The
/// looks that are always dark (Departure Board, Aurora, Rusty Robot) stay dark either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DarkMode {
    /// Light colours, whatever the phone is set to (as the PTV app does).
    #[default]
    Off,
    /// Dark colours all the time.
    On,
    /// Dark colours while the phone is in dark mode.
    FollowPhone,
}

impl DarkMode {
    /// In the order Settings lists them.
    pub const CHOICES: [DarkMode; 3] = [DarkMode::Off, DarkMode::On, DarkMode::FollowPhone];

    pub fn label(self) -> &'static str {
        match self {
            DarkMode::Off => "Off",
            DarkMode::On => "On",
            DarkMode::FollowPhone => "Follow the phone",
        }
    }

    fn key(self) -> &'static str {
        match self {
            DarkMode::Off => "off",
            DarkMode::On => "on",
            DarkMode::FollowPhone => "phone",
        }
    }

    /// Whether the dark colours are on, with the phone in dark mode or not.
    pub fn dark(self, phone_dark: bool) -> bool {
        match self {
            DarkMode::Off => false,
            DarkMode::On => true,
            DarkMode::FollowPhone => phone_dark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub cutoff_minutes: i32,
    pub extra_change_minutes: i32,
    pub walk_percent: i32,
    /// Refresh live info every two minutes for an hour after planning.
    pub live_auto: bool,
    pub modes: Modes,
    /// Download a new timetable by itself about once a week, on Wi-Fi.
    pub auto_update: bool,
    /// Draw OpenStreetMap's street map under the Map tab and let its search find places.
    pub street_map: bool,
    /// Show service alerts that are only about car parks.
    pub car_park_alerts: bool,
    /// From this hour (0 = never) the widget and the trip the app opens with go the way
    /// back: home to work shows work to home in the afternoon, and so does the widget's saved trip.
    pub way_back_from: i32,
    /// Look on GitHub about once a day for a newer test build of the app.
    pub app_update_check: bool,
    /// How train, tram and bus routes are drawn on the map.
    pub line_style: LineStyle,
    /// Which of them the map shows (the buttons at its side).
    pub map_trains: bool,
    pub map_trams: bool,
    pub map_buses: bool,
    pub map_ferries: bool,
    /// Get timetables and live info through an ATP server (its address is kept beside the
    /// settings, [crate::city::DEFAULT_SERVER] until another is saved) instead of from the
    /// agencies with your own API key. On unless "my own API key" is chosen in Settings.
    pub use_server: bool,
    /// Minutes before each stop you get off at on the pinned trip that a notification says
    /// so (0 = no get-off alerts). One of [GET_OFF_CHOICES].
    pub get_off_minutes: i32,
    /// The order a plan's trains are listed in.
    pub sort_by: SortBy,
    /// When saved trips are watched for news (Settings > Alerts for saved trips).
    pub saved_watch: crate::savedwatch::SavedWatch,
    /// Plan step-free trips: no stops or trips the timetable marks as not step-free, and
    /// walks that avoid steps (Settings > Trips, and the switch on the Trip tab).
    pub step_free: bool,
    /// Dark colours for the light looks (Settings > Look and icon).
    pub dark_mode: DarkMode,
    /// Plan by bike: the Bike chip on the Trip tab gives bike routes, and bike and train
    /// trips, in place of the usual trips (see [crate::bikeplan]).
    pub bike: bool,
    /// What you ride: a bike, an e-bike or an e-scooter (Settings > Trips).
    pub vehicle: crate::bikes::Vehicle,
    /// The longest ride in one trip, km (0 = no limit): for a battery's range. Counts hills
    /// with a motor (see [crate::bikes::BikeRoute::range_m]).
    pub max_ride_km: i32,
    /// Keep bike routes off hills where another way isn't much longer (Settings > Trips).
    pub avoid_hills: bool,
    /// The kind of route ridden to and from stations in bike and train trips.
    pub bike_profile: crate::bikes::Profile,
    /// Which sections show: Plan and Ride, public transport only, or bikes only.
    pub sections: Sections,
    /// Take an e-scooter on trams and buses too, in Victoria, where people do though the
    /// official rules allow trains only (Settings > Trips; off unless chosen).
    pub scooter_trams_buses: bool,
    /// What the Plan tab plans: trains (public transport), rides, or both (rides, with trains
    /// where they help). Kept between visits; [Settings::plan_mode_shown] fits it to the
    /// sections shown.
    pub plan_mode: PlanMode,
    /// The map's Bikes button: bike paths drawn as a layer, like the train, tram and bus lines.
    pub map_bikes: bool,
}

/// What the Plan tab plans (its Train, Ride and Both choice), and what a saved trip uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanMode {
    /// Trains, trams, buses and ferries.
    #[default]
    Train,
    /// Riding all the way.
    Ride,
    /// Rides with trains where they help: ride and park, the bike on board, and the train
    /// from a stop.
    Both,
}

impl PlanMode {
    pub const ALL: [PlanMode; 3] = [PlanMode::Train, PlanMode::Ride, PlanMode::Both];

    pub fn key(self) -> &'static str {
        match self {
            PlanMode::Train => "train",
            PlanMode::Ride => "ride",
            PlanMode::Both => "both",
        }
    }

    pub fn from_key(k: &str) -> Option<PlanMode> {
        PlanMode::ALL.into_iter().find(|m| m.key() == k)
    }

    /// Its place in the Plan tab's choice (0 Train, 1 Ride, 2 Both).
    pub fn index(self) -> i32 {
        PlanMode::ALL.iter().position(|&m| m == self).unwrap_or(0) as i32
    }

    /// Plans by bike or scooter (Ride or Both) rather than by public transport alone.
    pub fn rides(self) -> bool {
        self != PlanMode::Train
    }

    /// The word on a saved trip that doesn't go by train.
    pub fn tag(self) -> &'static str {
        match self {
            PlanMode::Train => "",
            PlanMode::Ride => "Ride",
            PlanMode::Both => "Ride and train",
        }
    }
}

/// Which of the app's planning sections show (Settings > Trips, and the first-open question).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sections {
    /// Plan (public transport) and Ride (bike or scooter, with trains where they help).
    #[default]
    Both,
    /// Plan only: no Ride tab, no Bike chip.
    PublicTransport,
    /// Ride only: no Plan or Current tab. Ride still offers trains where they help.
    Bikes,
}

impl Sections {
    pub const ALL: [Sections; 3] = [Sections::Both, Sections::PublicTransport, Sections::Bikes];

    pub fn key(self) -> &'static str {
        match self {
            Sections::Both => "both",
            Sections::PublicTransport => "public_transport",
            Sections::Bikes => "bikes",
        }
    }

    /// Ride shows.
    pub fn ride(self) -> bool {
        self != Sections::PublicTransport
    }

    /// Plan shows.
    pub fn plan(self) -> bool {
        self != Sections::Bikes
    }

    /// The Plan tab's Train, Ride and Both choices these sections offer.
    pub fn plan_modes(self) -> &'static [PlanMode] {
        match self {
            Sections::Both => &PlanMode::ALL,
            Sections::PublicTransport => &[PlanMode::Train],
            Sections::Bikes => &[PlanMode::Ride, PlanMode::Both],
        }
    }
}

/// Choices for [Settings::max_ride_km].
pub const MAX_RIDE_CHOICES: [i32; 9] = [0, 5, 8, 10, 15, 20, 25, 30, 40];

/// The kinds of bike route in Settings > Trips, in the order listed, with their keys.
pub const BIKE_PROFILE_KEYS: [(crate::bikes::Profile, &str); 4] = [
    (crate::bikes::Profile::LowStress, "low_stress"),
    (crate::bikes::Profile::Quieter, "quieter"),
    (crate::bikes::Profile::Fastest, "fastest"),
    (crate::bikes::Profile::Efficient, "efficient"),
];

/// Hours [Settings::way_back_from] can take (0 = never).
pub const WAY_BACK_CHOICES: [i32; 6] = [0, 11, 12, 13, 14, 15];

impl Default for Settings {
    fn default() -> Self {
        Settings { cutoff_minutes: 30, extra_change_minutes: 0, walk_percent: 100, live_auto: true, modes: Modes::All, auto_update: true, street_map: true, car_park_alerts: true, way_back_from: 0, app_update_check: true, line_style: LineStyle::default(), map_trains: true, map_trams: true, map_buses: true, map_ferries: true, use_server: true, get_off_minutes: 2, sort_by: SortBy::Soonest, saved_watch: crate::savedwatch::SavedWatch::Weekdays, step_free: false, dark_mode: DarkMode::Off, bike: false, vehicle: crate::bikes::Vehicle::Bike, max_ride_km: 0, avoid_hills: false, bike_profile: crate::bikes::Profile::Quieter, sections: Sections::Both, scooter_trams_buses: false, plan_mode: PlanMode::Train, map_bikes: false }
    }
}

impl Settings {
    /// Whether planning needs a changed copy of the timetable.
    /// Whether saved trips go the way back at `now` (seconds after midnight).
    pub fn way_back_at(&self, now: Seconds) -> bool {
        self.way_back_from > 0 && now.rem_euclid(24 * 3600) >= self.way_back_from * 3600
    }

    /// When the way the saved trips go last switched (seconds after midnight): midnight, or
    /// [Settings::way_back_from] once it's past.
    pub fn way_switched_at(&self, now: Seconds) -> Seconds {
        if self.way_back_at(now) {
            self.way_back_from * 3600
        } else {
            0
        }
    }

    /// What the Plan tab plans now: the mode chosen, if the sections shown offer it; trains
    /// with public transport only; and Both, rides with trains where they help, for bikes
    /// only when Train was chosen.
    pub fn plan_mode_shown(&self) -> PlanMode {
        let offered = self.sections.plan_modes();
        if offered.contains(&self.plan_mode) {
            self.plan_mode
        } else {
            *offered.last().unwrap_or(&PlanMode::Train)
        }
    }

    pub fn changes_timetable(&self) -> bool {
        self.extra_change_minutes != 0 || self.walk_percent != 100
    }

    pub fn encode(&self) -> String {
        format!(
            "cutoff_minutes={}\nextra_change_minutes={}\nwalk_percent={}\nlive_auto={}\nmodes={}\nauto_update={}\nstreet_map={}\ncar_park_alerts={}\nway_back_from={}\napp_update_check={}\nline_style={}\nmap_trains={}\nmap_trams={}\nmap_buses={}\nmap_ferries={}\nfeed_source={}\nget_off_minutes={}\nsort_by={}\nsaved_watch={}\nstep_free={}\ndark_mode={}\nbike={}\nvehicle={}\nmax_ride_km={}\navoid_hills={}\nbike_profile={}\nsections={}\nscooter_trams_buses={}\nplan_mode={}\nmap_bikes={}\n",
            self.cutoff_minutes,
            self.extra_change_minutes,
            self.walk_percent,
            self.live_auto,
            self.modes.key(),
            self.auto_update,
            self.street_map,
            self.car_park_alerts,
            self.way_back_from,
            self.app_update_check,
            self.line_style.key(),
            self.map_trains,
            self.map_trams,
            self.map_buses,
            self.map_ferries,
            if self.use_server { "server" } else { "own_key" },
            self.get_off_minutes,
            self.sort_by.key(),
            self.saved_watch.key(),
            self.step_free,
            self.dark_mode.key(),
            self.bike,
            self.vehicle.key(),
            self.max_ride_km,
            self.avoid_hills,
            BIKE_PROFILE_KEYS.iter().find(|(p, _)| *p == self.bike_profile).map_or("quieter", |(_, k)| k),
            self.sections.key(),
            self.scooter_trams_buses,
            self.plan_mode.key(),
            self.map_bikes
        )
    }

    /// Reads what [Settings::encode] wrote. Unknown keys and values that aren't one of the
    /// choices are ignored, leaving the default.
    pub fn decode(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            let n = v.parse::<i32>().ok();
            match (k.trim(), n) {
                ("cutoff_minutes", Some(n)) if CUTOFF_CHOICES.contains(&n) => s.cutoff_minutes = n,
                ("extra_change_minutes", Some(n)) if EXTRA_CHANGE_CHOICES.contains(&n) => s.extra_change_minutes = n,
                ("walk_percent", Some(n)) if WALK_CHOICES.contains(&n) => s.walk_percent = n,
                ("live_auto", _) if v == "true" || v == "false" => s.live_auto = v == "true",
                ("auto_update", _) if v == "true" || v == "false" => s.auto_update = v == "true",
                ("street_map", _) if v == "true" || v == "false" => s.street_map = v == "true",
                ("way_back_from", Some(n)) if WAY_BACK_CHOICES.contains(&n) => s.way_back_from = n,
                ("car_park_alerts", _) if v == "true" || v == "false" => s.car_park_alerts = v == "true",
                ("app_update_check", _) if v == "true" || v == "false" => s.app_update_check = v == "true",
                // "bus_lines" is what build 56 called it.
                ("line_style" | "bus_lines", _) => {
                    if let Some(b) = LineStyle::from_key(v) {
                        s.line_style = b;
                    }
                }
                ("map_trains", _) if v == "true" || v == "false" => s.map_trains = v == "true",
                ("map_trams", _) if v == "true" || v == "false" => s.map_trams = v == "true",
                ("map_buses", _) if v == "true" || v == "false" => s.map_buses = v == "true",
                ("map_ferries", _) if v == "true" || v == "false" => s.map_ferries = v == "true",
                ("feed_source", _) if v == "server" || v == "own_key" => s.use_server = v == "server",
                ("step_free", _) if v == "true" || v == "false" => s.step_free = v == "true",
                ("bike", _) if v == "true" || v == "false" => s.bike = v == "true",
                ("vehicle", _) => {
                    if let Some(x) = crate::bikes::Vehicle::ALL.into_iter().find(|x| x.key() == v) {
                        s.vehicle = x;
                    }
                }
                ("max_ride_km", Some(n)) if MAX_RIDE_CHOICES.contains(&n) => s.max_ride_km = n,
                ("avoid_hills", _) if v == "true" || v == "false" => s.avoid_hills = v == "true",
                ("scooter_trams_buses", _) if v == "true" || v == "false" => s.scooter_trams_buses = v == "true",
                ("map_bikes", _) if v == "true" || v == "false" => s.map_bikes = v == "true",
                ("plan_mode", _) => {
                    if let Some(m) = PlanMode::from_key(v) {
                        s.plan_mode = m;
                    }
                }
                ("sections", _) => {
                    if let Some(x) = Sections::ALL.into_iter().find(|x| x.key() == v) {
                        s.sections = x;
                    }
                }
                ("bike_profile", _) => {
                    if let Some((p, _)) = BIKE_PROFILE_KEYS.iter().find(|(_, k)| *k == v) {
                        s.bike_profile = *p;
                    }
                }
                ("get_off_minutes", Some(n)) if GET_OFF_CHOICES.contains(&n) => s.get_off_minutes = n,
                ("saved_watch", _) => {
                    if let Some(w) = crate::savedwatch::SavedWatch::from_key(v) {
                        s.saved_watch = w;
                    }
                }
                ("dark_mode", _) => {
                    if let Some(d) = DarkMode::CHOICES.into_iter().find(|d| d.key() == v) {
                        s.dark_mode = d;
                    }
                }
                ("sort_by", _) => {
                    if let Some(b) = SortBy::CHOICES.into_iter().find(|b| b.key() == v) {
                        s.sort_by = b;
                    }
                }
                // Builds 66 and 67 wrote use_server=false whether or not anyone chose their own
                // key, so only a true is kept; the rest move to the ATP server, now the default.
                ("use_server", _) if v == "true" => s.use_server = true,
                ("modes", _) => {
                    if let Some(m) = Modes::CHOICES.into_iter().find(|m| m.key() == v) {
                        s.modes = m;
                    }
                }
                _ => {}
            }
        }
        s
    }
}

/// A copy of `tt` with the extra change time and walking pace applied, or None when the
/// settings leave the timetable as it is. Trips, stations and the order of connections stay
/// the same, so journeys planned on the copy can be shown with the original.
pub fn tuned(tt: &Timetable, s: &Settings) -> Option<Timetable> {
    if !s.changes_timetable() {
        return None;
    }
    let extra: Seconds = s.extra_change_minutes * 60;
    let walk = |secs: Seconds| ((secs as i64 * s.walk_percent as i64 + 99) / 100) as Seconds;
    let footpaths: Vec<(u32, u32, Seconds)> = tt
        .footpaths_from
        .iter()
        .enumerate()
        .flat_map(|(a, fs)| fs.iter().map(move |f| (a as u32, f.to, walk(f.seconds))))
        .collect();
    let mut out = Timetable::new(
        tt.stations.clone(),
        tt.trips.clone(),
        tt.lines.clone(),
        tt.connections.clone(),
        &footpaths,
        Some(tt.min_change.iter().map(|m| m + extra).collect()),
    );
    out.copy_extras_from(tt);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timetable::Station;

    #[test]
    fn settings_round_trip_and_ignore_odd_values() {
        let s = Settings {
            cutoff_minutes: 45,
            extra_change_minutes: 5,
            walk_percent: 125,
            live_auto: false,
            modes: Modes::TrainsAndTrams,
            auto_update: false,
            street_map: false,
            car_park_alerts: false,
            way_back_from: 12,
            app_update_check: false,
            line_style: LineStyle::BusierDarker,
            map_trains: false,
            map_trams: true,
            map_buses: false,
            map_ferries: false,
            use_server: true,
            get_off_minutes: 5,
            sort_by: SortBy::LessWalking,
            saved_watch: crate::savedwatch::SavedWatch::Evenings,
            step_free: true,
            dark_mode: DarkMode::FollowPhone,
            bike: true,
            vehicle: crate::bikes::Vehicle::EScooter,
            max_ride_km: 20,
            avoid_hills: true,
            bike_profile: crate::bikes::Profile::LowStress,
            sections: Sections::Bikes,
            scooter_trams_buses: true,
            plan_mode: PlanMode::Ride,
            map_bikes: true,
        };
        assert_eq!(Settings::decode(&s.encode()), s);
        // The Plan tab's choice fits the sections shown.
        assert_eq!(s.plan_mode_shown(), PlanMode::Ride);
        assert_eq!(Settings { plan_mode: PlanMode::Train, ..s }.plan_mode_shown(), PlanMode::Both);
        assert_eq!(Settings { sections: Sections::PublicTransport, ..s }.plan_mode_shown(), PlanMode::Train);
        assert_eq!(Settings::default().plan_mode_shown(), PlanMode::Train);
        assert_eq!(Settings::decode("plan_mode=both\nmap_bikes=true").plan_mode, PlanMode::Both);
        assert_eq!(Settings::decode("plan_mode=boat").plan_mode, PlanMode::Train);
        assert!(!Settings::default().map_bikes);
        assert!(!s.way_back_at(11 * 3600 + 59 * 60) && s.way_back_at(12 * 3600) && s.way_back_at(23 * 3600));
        assert_eq!((s.way_switched_at(9 * 3600), s.way_switched_at(15 * 3600)), (0, 12 * 3600));
        assert!(!Settings::default().way_back_at(20 * 3600));
        assert_eq!(Settings::decode(""), Settings::default());
        assert_eq!(Settings::decode("get_off_minutes=0").get_off_minutes, 0);
        // Dark mode is off until chosen, and follows the phone only when asked to.
        assert_eq!(Settings::default().dark_mode, DarkMode::Off);
        assert_eq!(Settings::decode("dark_mode=on").dark_mode, DarkMode::On);
        assert_eq!(Settings::decode("dark_mode=dusk").dark_mode, DarkMode::Off);
        assert!(!DarkMode::Off.dark(true) && DarkMode::On.dark(false));
        assert!(DarkMode::FollowPhone.dark(true) && !DarkMode::FollowPhone.dark(false));
        assert_eq!(Settings::decode("get_off_minutes=4").get_off_minutes, 2);
        assert_eq!(Settings::decode("bus_lines=tapped").line_style, LineStyle::TappedStop);
        assert_eq!(Settings::decode("bus_lines=off").line_style, LineStyle::RouteShades);
        let odd = Settings::decode("cutoff_minutes=7\nwalk_percent=abc\nlive_auto=maybe\nother=1\nextra_change_minutes=2\nmodes=boats");
        assert_eq!(odd, Settings { extra_change_minutes: 2, ..Settings::default() });
        // The ATP server is the default; your own key stays chosen once picked.
        assert!(Settings::default().use_server);
        let own = Settings { use_server: false, ..Settings::default() };
        assert_eq!(Settings::decode(&own.encode()), own);
        assert!(Settings::decode("use_server=false\nlive_auto=true").use_server);
        assert!(Settings::decode("use_server=true").use_server);
        assert!(!Settings::decode("use_server=true\nfeed_source=own_key").use_server);
    }

    #[test]
    fn tuned_adds_change_time_and_slows_walks() {
        let tt = Timetable::new(
            vec![Station::new("A", "Alpha"), Station::new("B", "Beta")],
            vec![],
            vec![],
            vec![],
            &[(0, 1, 240)],
            Some(vec![180, 120]),
        );
        assert!(tuned(&tt, &Settings::default()).is_none());
        let s = Settings { extra_change_minutes: 2, walk_percent: 150, ..Settings::default() };
        let t = tuned(&tt, &s).unwrap();
        assert_eq!(t.min_change, vec![300, 240]);
        assert_eq!(t.walk_seconds(0, 1), Some(360));
        assert_eq!(t.walk_seconds(1, 0), Some(360));
        assert_eq!(t.station_by_name("Beta"), Some(1));
    }
}
