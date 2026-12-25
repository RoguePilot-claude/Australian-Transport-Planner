//! Australian Transport Planner (ATP) for Android, all in Rust: the routing core plus a
//! Slint UI. It plans in one city at a time (Settings, City; see core/src/city.rs). Each
//! city keeps its timetable, trips, home and work and API key in its own folder (Melbourne's
//! in the app's own folder, as before there were cities); the look, the settings and the
//! map tiles are shared. Switching city restarts the app.
//!
//! Timetable flow (update.rs): for Melbourne the official Transport Victoria zip (about
//! 300 MB) is streamed and only its metro train, tram and bus parts are kept; other cities
//! download each part of their network on its own. Either way the result is read and saved
//! as a cache that loads in a second or two on later starts. A background job fetches a new one
//! about weekly on Wi-Fi; Settings has "Update now" and "Import zip", which takes the newest
//! .zip in the app's external files folder (Android/data/au.roguesoftware.atp/files). The
//! Trip tab only shows a warning when the timetable is missing or out of date.
//!
//! Live delays come from the city's GTFS Realtime feeds, which need the user's own free API
//! key (Sydney's timetable download needs it too). They type it into the app; it's kept in the app's private storage
//! only, never in the code or the APK.

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trainplanner_core::favourites::{self, Favourite};
use trainplanner_core::city::City;
use trainplanner_core::live::{read_feed_prefixed, LiveTrain, LiveFeed};
use trainplanner_core::routelines::{LineMap, LineStyle};
use trainplanner_core::gtfs::Mode;
use trainplanner_core::map::{JourneyMap, LatLon, MapLegKind, MapStopRole, TrackShapes, View};
use trainplanner_core::places::{self, Place};
use trainplanner_core::stops::{self, StopIndex};
use trainplanner_core::tiles::{self, TileKey};
use trainplanner_core::current::CurrentTrip;
use trainplanner_core::freshness::{self, TimetableInfo};
use trainplanner_core::home::{self, HomeWork};
use trainplanner_core::look::LOOKS;
use trainplanner_core::names::StopRef;
use trainplanner_core::recent;
use trainplanner_core::savedwatch::SavedWatch;
use trainplanner_core::settings::{DarkMode, Modes, PlanMode, Sections, Settings, SortBy, BIKE_PROFILE_KEYS, CUTOFF_CHOICES, MAX_RIDE_CHOICES, EXTRA_CHANGE_CHOICES, GET_OFF_CHOICES, WALK_CHOICES, WAY_BACK_CHOICES};
use trainplanner_core::motion::Motion;
use trainplanner_core::session::{OptionView, PlanEnd, Session, TrainInfo};
use trainplanner_core::{clock, entered_time, parse_clock, time_entry, Date as Day, Feed};
use std::collections::HashSet;

slint::include_modules!();

mod access;
mod appcheck;
mod location;
mod ride;
mod tiles_store;
mod update;
mod walking;
mod widget;
// The iPhone app's entry point and its versions of the Java classes.
#[cfg(target_os = "ios")]
mod ios;

// APP_ICONS: the app icons' ids from icons/icons.txt (build.rs).
include!(concat!(env!("OUT_DIR"), "/app_icons.rs"));

use location::{Fix, Permission};
use tiles_store::TileStore;

// Files in the city's own folder (see [City::dir]): the timetable, saved trips, home and
// work, the pinned trip and the API key.
const CACHE_FILE: &str = "feed.cache";
const FAVOURITES_FILE: &str = "favourites.txt";
const LAST_TRIP_FILE: &str = "last_trip.txt";
const LIVE_KEY_FILE: &str = "live_key.txt";
/// In the app's own folder, shared by every city, like the look, the app icon, location and
/// the map tiles.
const SETTINGS_FILE: &str = "settings.txt";
/// The last few stations planned from or to, offered when a station box is tapped.
const RECENT_FILE: &str = "recent_stations.txt";
/// Addresses and spots on the map planned from or to, offered under a tapped From or To box.
const RECENT_PLACES_FILE: &str = "recent_places.txt";
/// The trip pinned on the Current tab, to follow it after the app closes.
const CURRENT_FILE: &str = "current_trip.txt";
/// Left by OpenPinned.java when the widget or a notification was tapped for the pinned trip.
const OPEN_PINNED_FILE: &str = "open_pinned";
/// Stands for the pinned trip where open legs are keyed by option name.
const PIN: &str = "\u{1}pinned";
/// Whether the app has asked for location ("asked") and whether "Not now" was tapped ("later").
const LOCATION_FILE: &str = "location.txt";
/// Which saved trip the home-screen widget shows (its place in the list).
const WIDGET_TRIP_FILE: &str = "widget_trip.txt";
/// Home and work, as Settings has them ("home=…" and "work=…").
const HOME_FILE: &str = "home_work.txt";
/// Written when "Later" is tapped on the first-open home and work question, so it isn't
/// asked again for this city (Settings still has the boxes).
const HOME_LATER_FILE: &str = "home_later.txt";
/// Which layout was tried before there were looks: 0 tabs on top, 1 tabs at the bottom, 2 map
/// first, 3 one home screen. Read once to carry the choice over to [LOOK_FILE].
const LAYOUT_FILE: &str = "layout.txt";
/// The look chosen in Settings, by its name in [LOOKS]. The home-screen widgets take its
/// colours too (see widget.rs).
const LOOK_FILE: &str = "look.txt";
/// The app icon chosen in Settings, by its id in [APP_ICONS]; AppIcons.java reads it too.
const APP_ICON_FILE: &str = "app_icon.txt";
/// How many trains a plan shows, each with its ways to change.
const TRAINS_SHOWN: usize = 3;
/// Live info is refreshed this often while today's options are on screen...
const LIVE_EVERY: Duration = Duration::from_secs(120);
/// ...for this long after planning, to save data when the app is left open.
const LIVE_FOR: Duration = Duration::from_secs(60 * 60);
/// How long a widget or notification spends on live feeds before it goes with what it has.
const BACKGROUND_LIVE_FOR: Duration = Duration::from_secs(30);
/// Live delays older than this aren't used to plan.
const LIVE_PLAN_FOR: Duration = Duration::from_secs(10 * 60);

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("trainplanner"));
    let data = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
    let external = app.external_data_path();
    widget::set_java(app.vm_as_ptr(), app.activity_as_ptr());
    // Android may start the activity again in the same process (most changes it can't take
    // in place are listed in the manifest's configChanges, but not every one): Slint's
    // platform is set once per process, so a second start can't draw. The process also
    // outlives the app's closing while something else in it runs, such as spoken directions.
    // Start again in a new process, rather than show an empty screen.
    if let Err(e) = slint::android::init_with_event_listener(app, on_android_event) {
        log::error!("Slint Android init failed, starting again: {e}");
        if let Err(e) = widget::call_static("au.trainplanner.rust.Restart", "now", None) {
            log::error!("couldn't start again: {e}");
        }
        return;
    }
    if let Err(e) = run(data, external) {
        log::error!("app stopped: {e}");
    }
    ride::app_closed();
    // The activity is gone: background threads must not reach Java through it any more.
    widget::set_java(std::ptr::null_mut(), std::ptr::null_mut());
}

thread_local! {
    /// The app's repeating timers (see [every]), stopped while the app is in the background.
    static TIMERS: std::cell::RefCell<Vec<std::rc::Weak<slint::Timer>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The room across an option card for its line pills, in logical pixels, and the writing's
/// size, so `pill_rows` can wrap a long trip onto a second row. Set from the window.
static PILL_ROOM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(320);
static PILL_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

/// Set while the app is out of sight, from Android's pause until its resume.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set when the app comes back into sight, so what may have changed meanwhile in Android's
/// settings (exact alarms) is looked at again.
static RESUMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set when following the phone's location was stopped for the pause, so it's started again.
static LOCATION_DROPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Android's own events, on the UI thread: out of sight, the timers stop (no live info, no
/// train positions, no location, no redraws), and start again when the app comes back.
#[cfg(target_os = "android")]
fn on_android_event(e: &slint::android::android_activity::PollEvent<'_>) {
    use slint::android::android_activity::{MainEvent, PollEvent};
    use std::sync::atomic::Ordering;
    let PollEvent::Main(m) = e else { return };
    match m {
        MainEvent::Pause => {
            if !PAUSED.swap(true, Ordering::Relaxed) {
                for_each_timer(|t| t.stop());
                location::follow(false);
                LOCATION_DROPPED.store(true, Ordering::Relaxed);
            }
        }
        MainEvent::Resume { .. } => {
            if PAUSED.swap(false, Ordering::Relaxed) {
                for_each_timer(|t| t.restart());
            }
            RESUMED.store(true, Ordering::Relaxed);
        }
        // The phone's dark mode (among other things) changed while the app shows.
        MainEvent::ConfigChanged { .. } => RESUMED.store(true, Ordering::Relaxed),
        _ => {}
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn for_each_timer(f: impl Fn(&slint::Timer)) {
    TIMERS.with(|ts| {
        ts.borrow_mut().retain(|t| match t.upgrade() {
            Some(t) => {
                f(&t);
                true
            }
            None => false,
        })
    });
}

/// The city in use, as its place in [City::ALL]. Set from city.txt as the app, a widget,
/// a notification or the timetable job starts (see [use_city]).
static CITY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn city() -> City {
    City::ALL.get(CITY.load(std::sync::atomic::Ordering::Relaxed)).copied().unwrap_or_default()
}

/// The built-in ATP server, which holds the agencies' keys.
fn server() -> &'static str {
    trainplanner_core::city::DEFAULT_SERVER
}

/// Whether live info can be fetched: the city has live feeds (through the ATP server, or
/// with the person's own key).
fn live_on() -> bool {
    city().has_live()
}

/// What Settings says about live info when it isn't on (a city with no live feeds; every
/// other city gets it through the ATP server, key or no key).
fn live_off_text(c: City) -> String {
    format!("Timetable only, not live: {} publishes no open live data, so times are as timetabled.", c.name())
}

/// Asks for one of the city's timetable or live addresses. With an API key of the person's
/// own: from the agency with that key, then the ATP server if the agency doesn't answer.
/// Without one: from the ATP server, then the agency itself if the request needs no key.
/// `keyed` is whether the agency wants the key on this request.
#[allow(clippy::result_large_err)] // ureq's own error, matched on by every caller
fn fetch(url: &str, key: &str, keyed: bool, timeout: Option<Duration>) -> Result<ureq::Response, ureq::Error> {
    use trainplanner_core::city::Access;
    let c = city();
    // A big download has no overall limit, but a connection that stops sending for a minute
    // is given up on, so it can't hold the timetable lock for good.
    let mut b = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(60));
    if let Some(t) = timeout {
        b = b.timeout(t);
    }
    let agent = b.build();
    let get = |access: Access| {
        let mut req = agent.get(&c.fetch_url(url, access));
        if keyed || access != Access::Direct {
            for (h, v) in c.headers(key, access) {
                req = req.set(h, &v);
            }
        }
        req.call()
    };
    if !key.trim().is_empty() {
        return match get(Access::Direct) {
            Ok(r) => Ok(r),
            Err(e) => {
                log::warn!("{}: {e}; asking the ATP server", c.agency());
                get(Access::Proxy(server())).or(Err(e))
            }
        };
    }
    match get(Access::Proxy(server())) {
        Ok(r) => Ok(r),
        // An open download can go straight to the agency; a keyed one needs a key.
        Err(e) if !keyed => {
            log::warn!("ATP server: {e}; asking {} directly", c.agency());
            get(Access::Direct)
        }
        Err(e) => Err(e),
    }
}

/// Reads which city is in use from the app's own folder `base`, makes it the one the clock
/// and the live feeds go by, and returns its folder.
fn use_city(base: &Path) -> PathBuf {
    let c = City::saved(base);
    CITY.store(City::ALL.iter().position(|&x| x == c).unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
    City::saved_dir(base)
}

/// The date and time now in the city (whatever zone the phone is in), to the minute.
fn local_now() -> (Day, i32) {
    local_at(unsafe { libc::time(std::ptr::null_mut()) })
}

/// The city's day and seconds after midnight (to the minute) at unix time `t`.
fn local_at(t: libc::time_t) -> (Day, i32) {
    let (date, secs) = city().zone().local(t);
    (date, secs - secs % 60)
}

struct App {
    session: Session,
    /// Counts plans started, so only the newest one's result goes on screen.
    plan_generation: u64,
    /// The generation of the plan asked for and not yet on screen, so new live info doesn't
    /// plan the old trip over it; and that new live info came while it was being planned.
    planning: Option<u64>,
    replan_wanted: bool,
    /// The stops the plan on screen was made between: the boxes can hold an address or
    /// "Where I am", which a pinned trip couldn't be found by again.
    last_stops: Option<(String, String)>,
    /// Counts pinned-trip lookups started, the same way.
    pin_generation: u64,
    /// And the home screen's next trains.
    home_generation: u64,
    /// The city's folder: its timetable, trips, home and work, pinned trip and API key.
    data_dir: PathBuf,
    /// The app's own folder: settings, the look, location and map tiles, shared by every city.
    base_dir: PathBuf,
    external_dir: Option<PathBuf>,
    /// The leave-time box as it was after the last edit, to tell typing from deleting.
    time_text: String,
    /// The time box holds a time set by hand (typed, picked, or a step to earlier or later
    /// trains); otherwise it follows the clock (see [follow_clock]).
    time_by_hand: bool,
    /// The map of each option in the last plan, and which one is shown.
    maps: Vec<MapEntry>,
    selected: usize,
    view: View,
    /// Set until the map has a size, so the journey is fitted once it does.
    fit_pending: bool,
    /// The view the map's paths were last drawn for, and the live trains drawn then. While a
    /// finger moves the map, those paths are moved with a view box instead of drawn again.
    drawn: Option<View>,
    /// The live trains on the map now, where each glides to, and the clock their glides go by.
    drawn_trains: Vec<LiveTrain>,
    motion: Motion,
    motion_clock: Instant,
    /// Whether trains were still gliding at the last frame, so the last frame gets drawn.
    gliding: bool,
    /// The live train tapped on the map, and what its card says.
    picked_train: Option<String>,
    /// The live train the map keeps in the middle, until the map is dragged.
    follow: Option<String>,
    /// Of the trains you ride, the one you're on or boarding next, as last drawn.
    my_train: Option<String>,
    train_info: Option<TrainInfo>,
    /// The options on screen, the date they're for and when they were planned.
    views: Vec<OptionView>,
    plan_date: Option<Day>,
    planned_at: Option<Instant>,
    favourites: Vec<Favourite>,
    /// The saved trip last removed with ×, and where it was, for Undo.
    removed_favourite: Option<(usize, Favourite)>,
    /// The riding screen was started from the Pinned card, so Unpin ends its directions too.
    ride_from_pin: bool,
    live_key: String,
    live: Option<LiveFeed>,
    live_busy: bool,
    /// Why the last try at live info failed, until one works.
    live_error: Option<String>,
    live_at: Option<Instant>,
    /// When the live info on hand was received.
    live_got: Option<Instant>,
    /// When train positions alone last came in.
    positions_got: Option<Instant>,
    /// The last trip planned (from, to, leave time, date), to plan again on new live info.
    last_request: Option<(String, String, i32, Day)>,
    recent: Vec<StopRef>,
    recent_places: Vec<recent::Place>,
    /// The trip pinned on the Current tab, that trip found in the timetable (with live news
    /// when today), and whether the Map tab shows it rather than the selected option.
    current: Option<CurrentTrip>,
    pinned: Option<OptionView>,
    /// Live trains on the pinned trip's lines (lat, lon, whether it's the trip's own), from
    /// the last live info.
    pin_pick: Option<trainplanner_core::live::TrainPick>,
    /// When train positions alone were last asked for, for the map while you ride.
    positions_at: Option<Instant>,
    /// A positions download is under way; after a failed one, ask less often until then.
    positions_busy: bool,
    positions_slow_until: Option<Instant>,
    /// The last two times the tapped train's position was taken (epoch seconds), to show
    /// how often it really changes.
    picked_stamps: (u64, u64),
    map_pinned: bool,
    /// The selected option is kept off the map: it was the trip just unpinned, so the map
    /// shouldn't go on showing it. Choosing an option or planning again brings it back.
    route_hidden: bool,
    /// The legs whose stops are opened: (option name, or PIN for the pinned trip; leg).
    open_legs: HashSet<(String, usize)>,
    /// The trains whose other ways to change are open under their quickest way.
    open_trains: HashSet<usize>,
    /// Set when the trip pinned had already finished, so it isn't dropped straight away.
    keep_pin: bool,
    // The leg of the pinned trip last opened by itself because you were riding it, so it opens
    // once and you can close it again.
    pin_auto_open: Option<usize>,
    /// The best new way for a pinned trip that no longer works: what was wrong (so it's
    /// found again only when that changes), the station and time to plan from, and the line
    /// shown for it.
    fix: Option<(String, String, i32, String)>,
    /// Whether the last plan was to arrive by its time rather than leave after it.
    arrive_by: bool,
    /// The note on the timetable in use, and the saved file's time when it was loaded, to
    /// notice when the background job saves a new one.
    timetable: Option<TimetableInfo>,
    cache_stamp: Option<std::time::SystemTime>,
    /// Set while a timetable is being loaded, downloaded or imported.
    loading: bool,
    /// The last failed load, download or import's message, while it's on screen, so it
    /// can be taken off when it no longer holds (see [timetable_error_done]).
    load_error: Option<String>,
    /// The busy line says the background job is downloading the timetable (see
    /// [show_timetable]), so it's taken off when the job is done.
    background_busy: bool,
    /// Every stop, for the map, and the one tapped there.
    stops: Option<Arc<StopIndex>>,
    /// Bus, tram and train routes' lines for the map (in that order, trains drawn on top),
    /// and which routes call at each stop.
    route_maps: Option<Arc<Vec<LineMap>>>,
    /// The Map tab's network map: one kind's whole network, each route in its own colour,
    /// in place of the street map's lines (None: the street map).
    network: Option<Mode>,
    picked: Option<u32>,
    /// A second stop tapped on the first one's lines: (the first, the second). It counts only
    /// while the first is still `picked`.
    pair: Option<(u32, u32)>,
    /// A place found by the map's search, or a spot tapped on the map, marked on the map.
    place: Option<(LatLon, String)>,
    /// A spot (an address, a tapped spot, where you are) in the From box (0) or To box (1),
    /// with the name the box shows: it counts while the box still says that.
    box_spot: [Option<(LatLon, String)>; 2],
    /// Whether the plan on screen is a ride (Ride tab, or the Bike chip), and so on Ride.
    plan_ride: bool,
    /// Navigate here was tapped before the phone knew where it was: go once it does.
    navigate_pending: bool,
    /// The route being ridden with directions, shown on the map while they're on.
    ride_map: Option<JourneyMap>,
    /// The ride being navigated: its title and line under it, for the map while it shows.
    ride_entry: Option<(String, String)>,
    /// For a ride with a train: when each ride of it was planned to end, and when the whole
    /// trip gets in, for the riding screen's arrival time.
    ride_times: Option<(Vec<i32>, i32)>,
    /// Ride's Where I am was tapped by From (1) or To (2) before the phone knew where it was.
    here_pending: Option<i32>,
    /// Where the phone was when last asked, and whether it's being asked now (and the map
    /// should move there when it answers).
    me: Option<LatLon>,
    /// How far off `me` may be, in metres.
    me_acc: f64,
    /// Whether the phone is keeping the position fresh (while the Map tab is open).
    following: bool,
    /// The location card: whether Android has been asked, "Not now" tapped, and until when
    /// to keep the card hidden after Allow (while Android's question comes up).
    loc_asked: bool,
    loc_later: bool,
    loc_quiet_until: Option<Instant>,
    locating: bool,
    locate_centre: bool,
    /// Where to move the map once it has a size (it has none until the Map tab opens).
    centre_pending: Option<(LatLon, f64)>,
    /// The lines under the map's search box.
    finds: Vec<Find>,
    /// Street map tiles.
    tiles: Option<Arc<TileStore>>,
    /// Place searches answered so far, one running now, and when the last one ended.
    place_cache: std::collections::HashMap<String, Vec<Place>>,
    place_busy: bool,
    place_at: Option<Instant>,
    /// Nearest was tapped: suggest the stop nearest to you once the phone says where you are.
    suggest_near: bool,
    /// Nearest was tapped with TalkBack on, for this box (1 From, 2 To): the nearest stops are
    /// listed under it once the position comes.
    near_list: Option<i32>,
    /// When a line under a trip box was last picked (see [box_focused]).
    picked_at: Option<Instant>,
    /// The walking map: what it's doing now (empty when idle) or what went wrong, and a count
    /// so only the newest preparation is kept.
    walk_status: String,
    walk_working: bool,
    walk_generation: u64,
    /// The walk along the streets from the place found (or you) to the stop tapped, drawn on
    /// the map while no trip is: (the stop, the way).
    walk_to_stop: Option<(u32, Vec<LatLon>)>,
}

type Shared = Arc<Mutex<App>>;

/// What the Map tab shows for one option: its title, a line under it, and the drawing.
#[derive(Clone)]
struct MapEntry {
    title: String,
    subtitle: String,
    map: Option<JourneyMap>,
}

pub fn run(base_dir: PathBuf, external_dir: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    let _ = std::fs::create_dir_all(&base_dir);
    if let Some(d) = &external_dir {
        let _ = std::fs::create_dir_all(d);
    }
    let data_dir = use_city(&base_dir);
    let ui = AppWindow::new()?;
    #[cfg(target_os = "ios")]
    ios::dress(&ui);
    let (_, now) = local_now();
    ui.set_time_text(clock(now).into());
    ui.set_day_offset(0);
    let read = |name: &str| std::fs::read_to_string(data_dir.join(name)).unwrap_or_default();
    let read_base = |name: &str| std::fs::read_to_string(base_dir.join(name)).unwrap_or_default();
    let favs = favourites::decode(&read(FAVOURITES_FILE));
    let live_key = read(LIVE_KEY_FILE).trim().to_string();
    let settings = Settings::decode(&read_base(SETTINGS_FILE));
    let recent_stations = recent::decode(&read(RECENT_FILE));
    let recent_places = recent::decode_places(&read(RECENT_PLACES_FILE));
    let current = CurrentTrip::decode(&read(CURRENT_FILE));
    let location_note = read_base(LOCATION_FILE);
    // Writing grows with the phone's font size, up to 1.4 times, so screens still fit.
    let font_scale = widget::call_static_string("au.trainplanner.rust.Accessibility", "fontScale")
        .ok()
        .and_then(|s| s.trim().parse::<f32>().ok())
        .unwrap_or(1.0);
    ui.global::<Type>().set_scale(font_scale.clamp(0.85, 1.4));
    PILL_SCALE.store((font_scale.clamp(0.85, 1.4) * 100.0) as u32, std::sync::atomic::Ordering::Relaxed);
    ui.set_look(trainplanner_core::look::look_from(&read_base(LOOK_FILE), &read_base(LAYOUT_FILE)) as i32);
    apply_dark_mode(&ui, Settings::decode(&read_base(SETTINGS_FILE)).dark_mode);
    // The phone's status bar and bottom buttons: light icons over dark colours.
    let weak = ui.as_weak();
    ui.on_system_bars_changed(move || {
        if let Some(ui) = weak.upgrade() {
            system_bars(&ui);
        }
    });
    system_bars(&ui);
    ui.set_app_icon(app_icon_index(&read_base(APP_ICON_FILE)) as i32);
    show_city(&ui, city());
    if ui.get_layout() == 3 {
        ui.set_tab(5);
    }
    let home_work = HomeWork::decode(&read(HOME_FILE));
    show_home_work(&ui, &home_work, "");
    // Not set yet: ask for home and work as the app opens.
    ui.set_ask_home(!home_work.is_set() && read(HOME_LATER_FILE).is_empty());
    let last = read(LAST_TRIP_FILE).trim().split_once('\t').map(|(f, t)| (f.to_string(), t.to_string()));
    if home_work.is_set() && last.as_ref().is_none_or(|(f, t)| home_work.matches(f, t)) {
        // Home and work open the way they go at this time of day.
        let (f, t) = home_work.way_at(&settings, local_now().1);
        ui.set_from_text(f.into());
        ui.set_to_text(t.into());
    } else if let Some((f, t)) = &last {
        // The widget's saved trip opens the way it goes at this time of day, when set.
        let choice = read(WIDGET_TRIP_FILE).trim().parse::<usize>().unwrap_or(0);
        let saved = favs.get(choice).filter(|v| (&v.from == f && &v.to == t) || (&v.from == t && &v.to == f));
        let (f, t) = match saved {
            Some(v) if settings.way_back_from > 0 => {
                if settings.way_back_at(local_now().1) {
                    (v.to.as_str(), v.from.as_str())
                } else {
                    (v.from.as_str(), v.to.as_str())
                }
            }
            _ => (f.as_str(), t.as_str()),
        };
        ui.set_from_text(f.into());
        ui.set_to_text(t.into());
    }
    ui.set_live_key_set(!live_key.is_empty());
    ui.set_live_ready(live_on());
    ui.set_live_status(
        if !live_on() {
            live_off_text(city())
        } else {
            "On. Live info shows on today's trips.".into()
        }
        .into(),
    );
    let mut session = Session::default();
    session.set_links(city().links());
    session.set_settings(settings);
    let app: Shared = Arc::new(Mutex::new(App {
        session,
        plan_generation: 0,
        planning: None,
        replan_wanted: false,
        last_stops: None,
        pin_generation: 0,
        home_generation: 0,
        data_dir,
        base_dir,
        external_dir,
        time_text: clock(now),
        time_by_hand: false,
        maps: Vec::new(),
        selected: 0,
        view: {
            // The city's middle, before anything is fitted.
            let mut v = View::new(0.0, 0.0);
            v.centre_on(city().centre(), 60.0);
            v
        },
        fit_pending: false,
        drawn: None,
        drawn_trains: Vec::new(),
        motion: Motion::default(),
        motion_clock: Instant::now(),
        gliding: false,
        picked_train: None,
        follow: None,
        my_train: None,
        train_info: None,
        pin_pick: None,
        positions_at: None,
        positions_busy: false,
        positions_slow_until: None,
        picked_stamps: (0, 0),
        views: Vec::new(),
        plan_date: None,
        planned_at: None,
        favourites: favs,
        removed_favourite: None,
        ride_from_pin: false,
        live_key,
        live: None,
        live_busy: false,
        live_error: None,
        live_at: None,
        live_got: None,
        positions_got: None,
        last_request: None,
        recent: recent_stations,
        recent_places,
        current,
        pinned: None,
        map_pinned: false,
        route_hidden: false,
        open_legs: HashSet::new(),
        open_trains: HashSet::new(),
        keep_pin: false,
        pin_auto_open: None,
        fix: None,
        arrive_by: false,
        timetable: None,
        cache_stamp: None,
        loading: false,
        load_error: None,
        background_busy: false,
        stops: None,
        route_maps: None,
        network: None,
        picked: None,
        pair: None,
        place: None,
        box_spot: [None, None],
        plan_ride: false,
        navigate_pending: false,
        ride_map: None,
        ride_entry: None,
        ride_times: None,
        here_pending: None,
        me: None,
        me_acc: 0.0,
        following: false,
        loc_asked: location_note.contains("asked"),
        loc_later: location_note.contains("later"),
        loc_quiet_until: None,
        locating: false,
        locate_centre: false,
        centre_pending: None,
        finds: Vec::new(),
        tiles: None,
        place_cache: Default::default(),
        place_busy: false,
        place_at: None,
        suggest_near: false,
        near_list: None,
        picked_at: None,
        walk_status: String::new(),
        walk_working: false,
        walk_generation: 0,
        walk_to_stop: None,
    }));
    // Street map tiles are fetched in the background; each new one is drawn as it comes.
    {
        static REDRAW_DUE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let dir = app.lock().unwrap().base_dir.join("tiles");
        let weak = ui.as_weak();
        let a = app.clone();
        let store = TileStore::start(dir, move || {
            if REDRAW_DUE.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let a = a.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                REDRAW_DUE.store(false, std::sync::atomic::Ordering::SeqCst);
                show_tiles(&ui, &a, false);
            });
        });
        app.lock().unwrap().tiles = Some(store);
    }
    show_favourites(&ui, &app);
    refresh_date_label(&ui);
    show_settings(&ui, &settings);

    // Keep the weekly check for a new timetable in step with the setting, then load the
    // saved timetable in the background (which asks for an update if it's due).
    update::schedule(settings.auto_update);
    {
        let cache = app.lock().unwrap().data_dir.join(CACHE_FILE);
        if cache.exists() {
            ui.set_busy("Loading saved timetable…".into());
            spawn_load(&ui, &app, move |_| widget::load_shared(&cache), false);
        } else if settings.auto_update {
            update::run_soon();
        }
    }
    show_timetable(&ui, &app);
    show_pin(&ui, &app);
    // Watch the saved trips at the times chosen in Settings (set again each time the app
    // opens, since a restart of the phone clears it).
    if let Err(e) = widget::call_static("au.trainplanner.rust.SavedAlerts", "start", None) {
        log::warn!("saved alerts: {e}");
    }
    // Keep watching a pinned trip for delays and alerts (the watch stops when the phone
    // restarts or the trip is over).
    if app.lock().unwrap().current.is_some() {
        if let Err(e) = widget::call_static("au.trainplanner.rust.PinAlerts", "start", None) {
            log::warn!("pin alerts: {e}");
        }
    }

    wire_timetable(&ui, &app);
    wire_trip_boxes(&ui, &app);
    wire_home_work(&ui, &app);
    wire_when(&ui, &app);
    wire_plans(&ui, &app);
    wire_settings(&ui, &app);
    wire_settings_choices(&ui, &app);
    wire_walking(&ui, &app);
    {
        let g = app.lock().unwrap();
        show_server(&ui, &g.live_key);
    }
    appcheck::start(&ui, &app);
    wire_options(&ui, &app);
    wire_map_view(&ui, &app);
    wire_ride(&ui, &app);
    wire_map_search(&ui, &app);
    wire_location(&ui, &app);
    wire_map_picks(&ui, &app);

    // Every 30 s: keep "leaves in" current and live info fresh. Every second: open the
    // pinned trip when asked and follow the phone on the map. Many times a second while the
    // Map tab shows: live trains glide to their new positions.
    // All three stop while the app is out of sight (see on_android_event).
    let ticker = every(&ui, &app, Duration::from_secs(30), half_minute_tick);
    let loc_timer = every(&ui, &app, Duration::from_secs(1), |ui, app| {
        if RESUMED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            // TalkBack may have been turned on or off meanwhile: ask again at the next tick.
            TALKBACK.with(|t| t.borrow_mut().ticks = 0);
            // Back from Android's settings, perhaps having allowed exact alarms or turned the
            // phone's dark mode on or off.
            let s = app.lock().unwrap().session.settings();
            show_exact_alarms(ui, s.get_off_minutes);
            apply_dark_mode(ui, s.dark_mode);
        }
        // Location allowed since Navigate asked: its note has done its job.
        if ui.get_map_note() == ALLOW_LOCATION_NOTE && location::permission() == location::Permission::Granted {
            ui.set_map_note("".into());
        }
        open_pinned_if_asked(ui, app);
        location_tick(ui, app);
        ride_tick(ui, app);
    });
    let glide_timer = every(&ui, &app, Duration::from_millis(80), glide_tick);
    // TalkBack: whether it's on every few seconds, and while it is, what's on screen.
    let talkback_timer = every(&ui, &app, Duration::from_millis(500), |ui, _| talkback_tick(ui));

    let result = ui.run();
    drop(glide_timer);
    drop(talkback_timer);
    drop(loc_timer);
    drop(ticker);
    result
}

thread_local! {
    /// TalkBack: whether it's on (with the tick it was last asked), the elements of the list
    /// last sent to Android, that list's number and its text, and the window they're in.
    static TALKBACK: std::cell::RefCell<Talkback> = std::cell::RefCell::new(Talkback::default());
}

#[derive(Default)]
struct Talkback {
    on: bool,
    ticks: u32,
    generation: u64,
    elements: Vec<i_slint_backend_testing::ElementHandle>,
    sent: String,
    window: Option<slint::Weak<AppWindow>>,
}

/// Every half second: every 6th asks Android whether TalkBack (or another screen reader) is
/// on, which also sets up AccessBridge.java the first time; while it's on, sends what's on
/// screen when it has changed (see access.rs).
fn talkback_tick(ui: &AppWindow) {
    let ask = TALKBACK.with(|t| {
        let mut t = t.borrow_mut();
        t.ticks = t.ticks.wrapping_add(1);
        t.ticks % 6 == 1
    });
    if ask {
        let on = widget::call_static_string("au.trainplanner.rust.AccessBridge", "wanted").is_ok_and(|s| s.trim() == "1");
        TALKBACK.with(|t| {
            let mut t = t.borrow_mut();
            if t.on != on {
                log::info!("talkback: {}", if on { "on" } else { "off" });
                t.sent.clear();
                // What was sent before is out of date: a double tap still queued for it
                // (TalkBack being turned on or off) does nothing rather than tap whatever is
                // at that place in the list now.
                t.generation += 1;
                t.elements.clear();
            }
            t.on = on;
            t.window = Some(ui.as_weak());
        });
    }
    if TALKBACK.with(|t| t.borrow().on) {
        talkback_send(ui);
    }
}

/// Has TalkBack say `text` now, when it's on: for news that appears away from its focus.
fn talkback_say(text: &str) {
    if talkback_on() {
        if let Err(e) = widget::call_static_text("au.trainplanner.rust.AccessBridge", "announce", text) {
            log::warn!("talkback: {e}");
        }
    }
}

/// Whether TalkBack (or another screen reader) is on, as last asked.
fn talkback_on() -> bool {
    TALKBACK.with(|t| t.borrow().on)
}

/// Sends Android the list of what's on screen, when it's changed since the last one.
/// `scrolled`: where the scrolling part just scrolled by TalkBack is.
fn talkback_send(ui: &AppWindow) {
    talkback_send_scrolled(ui, None);
}

fn talkback_send_scrolled(ui: &AppWindow, scrolled: Option<[f32; 4]>) {
    let size = ui.window().size();
    let scale = ui.window().scale_factor().max(0.1);
    let (nodes, elements) = access::walk(ui, size.width as f32 / scale, size.height as f32 / scale);
    let body = access::encode(0, &nodes, scale);
    let scrolled = scrolled.and_then(|r| nodes.iter().position(|n| n.kind == "scroll" && n.rect == r));
    let text = TALKBACK.with(|t| {
        let mut t = t.borrow_mut();
        // After TalkBack's scroll the list goes again even if a tick sent it already, so the
        // scroll is told.
        if t.sent == body && scrolled.is_none() {
            return None;
        }
        t.generation += 1;
        t.sent = body;
        t.elements = elements;
        Some(access::encode_scrolled(t.generation, &nodes, scale, scrolled))
    });
    if let Some(text) = text {
        if let Err(e) = widget::call_static_text("au.trainplanner.rust.AccessBridge", "update", &text) {
            log::warn!("talkback: {e}");
        }
    }
}

/// A double tap or a scroll from TalkBack, on the list numbered `generation`: done on the
/// UI's thread, then the screen is sent again.
fn talkback_action(generation: u64, index: usize, code: i32) {
    let Some(action) = access::Action::from_code(code) else { return };
    let _ = slint::invoke_from_event_loop(move || {
        let (element, ui) = TALKBACK.with(|t| {
            let t = t.borrow();
            let element = if t.generation == generation { t.elements.get(index).cloned() } else { None };
            (element, t.window.as_ref().and_then(|w| w.upgrade()))
        });
        let (Some(element), Some(ui)) = (element, ui) else { return };
        let at = [element.absolute_position().x, element.absolute_position().y, element.size().width, element.size().height];
        access::act(ui.window(), &element, action);
        // A scroll shows once the page has moved: send the list again after a frame or two.
        if action == access::Action::Click {
            talkback_send(&ui);
        } else {
            let weak = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(120), move || {
                if let Some(ui) = weak.upgrade() {
                    talkback_send_scrolled(&ui, Some(at));
                }
            });
        }
    });
}

/// Called by AccessBridge.nativeAction(int generation, int index, int action) on Android's
/// own thread: 0 a double tap, 1 scroll on, 2 scroll back.
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_AccessBridge_nativeAction(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
    generation: jni::sys::jint,
    index: jni::sys::jint,
    action: jni::sys::jint,
) {
    if let (Ok(g), Ok(i)) = (u64::try_from(generation), usize::try_from(index)) {
        talkback_action(g, i, action);
    }
}

/// Downloading or importing a timetable.
fn wire_timetable(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_download(move || {
        let ui = weak.unwrap();
        let (dir, key) = {
            let g = a.lock().unwrap();
            (g.data_dir.clone(), g.live_key.clone())
        };
        ui.set_error("".into());
        ui.set_busy(format!("Downloading {}'s timetable ({}, use Wi-Fi)…", city().name(), city().download_size()).into());
        // Moving until the first bytes come, then how far it has got.
        ui.set_progress(-1.0);
        spawn_load(&ui, &a, move |progress| update::download_and_save(&dir, &key, progress).map(|f| widget::share_feed(&dir.join(CACHE_FILE), f)), true);
    });

    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_import_local(move || {
        let ui = weak.unwrap();
        let (dir, ext) = {
            let g = a.lock().unwrap();
            (g.data_dir.clone(), g.external_dir.clone())
        };
        ui.set_error("".into());
        let Some(zip) = ext.as_deref().and_then(newest_zip) else {
            let folder = if cfg!(target_os = "ios") {
                "Files > On My iPhone > ATP".to_string()
            } else {
                ext.map(|p| p.display().to_string()).unwrap_or_else(|| "the app's files folder".into())
            };
            ui.set_error(
                format!("No .zip found. Copy gtfs.zip into {folder}, then tap Import zip.")
                    .into(),
            );
            return;
        };
        ui.set_busy(format!("Importing {}…", zip.file_name().unwrap_or_default().to_string_lossy()).into());
        ui.set_progress(-1.0);
        spawn_load(&ui, &a, move |progress| update::import_and_save(&zip, &dir, progress).map(|f| widget::share_feed(&dir.join(CACHE_FILE), f)), true);
    });
}

/// The From and To boxes: matches as you type, recent stations, picking one, and swapping them.
fn wire_trip_boxes(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_from_edited(move |text| box_edited(&weak.unwrap(), &a, 1, &text));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_to_edited(move |text| box_edited(&weak.unwrap(), &a, 2, &text));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_from_focused(move || box_focused(&weak.unwrap(), &a, 1));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_to_focused(move || box_focused(&weak.unwrap(), &a, 2));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_from_picked(move |name| box_picked(&weak.unwrap(), &a, 1, name));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_to_picked(move |name| box_picked(&weak.unwrap(), &a, 2, name));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_swap(move || {
        let ui = weak.unwrap();
        let (f, t) = (ui.get_from_text(), ui.get_to_text());
        ui.set_from_text(t);
        ui.set_to_text(f);
        a.lock().unwrap().box_spot.swap(0, 1);
        show_favourites(&ui, &a);
    });
}

/// The From box (`which` 1) or the To box (2), as the screen numbers them.
fn box_text(ui: &AppWindow, which: i32) -> SharedString {
    if which == 1 {
        ui.get_from_text()
    } else {
        ui.get_to_text()
    }
}

fn set_box_text(ui: &AppWindow, which: i32, text: SharedString) {
    if which == 1 {
        ui.set_from_text(text);
    } else {
        ui.set_to_text(text);
    }
}

/// The list under the From box (`which` 1) or the To box (2).
fn set_box_matches(ui: &AppWindow, which: i32, list: Vec<String>) {
    if which == 1 {
        ui.set_from_matches(strings(list));
    } else {
        ui.set_to_matches(strings(list));
    }
}

/// Closes the lists under both trip boxes.
fn hide_box_matches(ui: &AppWindow) {
    set_box_matches(ui, 1, Vec::new());
    set_box_matches(ui, 2, Vec::new());
}

/// Typing in a trip box lists the stations and stops that match.
fn box_edited(ui: &AppWindow, app: &Shared, which: i32, text: &str) {
    let m = trip_matches(app, selected_date(ui), text);
    set_box_matches(ui, which, m);
    show_favourites(ui, app);
}

/// Tapping into a trip box offers Here, then home and work, then the last few stations and
/// places planned.
fn box_focused(ui: &AppWindow, app: &Shared, which: i32) {
    // Picking a line under the box puts the cursor at the end of the name, which can give the
    // box the focus (with TalkBack, the double tap was on the line): no list again for that.
    if app.lock().unwrap().picked_at.is_some_and(|t| t.elapsed() < Duration::from_millis(800)) {
        return;
    }
    let list = {
        let g = app.lock().unwrap();
        let hw = HomeWork::decode(&std::fs::read_to_string(g.data_dir.join(HOME_FILE)).unwrap_or_default());
        let home_work = hw.is_set().then_some((hw.home.as_str(), hw.work.as_str()));
        recent::offers(home_work, &g.recent, &g.recent_places, &box_text(ui, which))
    };
    set_box_matches(ui, which, list);
    set_box_matches(ui, 3 - which, Vec::new());
}

/// A line under a trip box was tapped: a station goes in the box, an address is looked up
/// on the map.
fn box_picked(ui: &AppWindow, app: &Shared, which: i32, name: SharedString) {
    if let Some(q) = places::address_query(&name) {
        search_address(ui, app, which, q.to_string());
        return;
    }
    let offer = recent::offer_of(&name, &app.lock().unwrap().recent_places);
    let name: SharedString = match offer {
        recent::Offer::Here => {
            ui.invoke_here_pick(which);
            return;
        }
        recent::Offer::Place(p) => {
            set_box_spot(ui, app, which, p.at, &p.name);
            show_favourites(ui, app);
            return;
        }
        recent::Offer::Home(stop) | recent::Offer::Work(stop) => stop.into(),
        recent::Offer::Name(_) => name,
    };
    talkback_say(&format!("{} is {name}", if which == 2 { "To" } else { "From" }));
    app.lock().unwrap().picked_at = Some(Instant::now());
    set_box_text(ui, which, name);
    set_box_matches(ui, which, Vec::new());
    show_favourites(ui, app);
}

/// Home and work on the Settings tab, and the button that plans between them.
fn wire_home_work(ui: &AppWindow, app: &Shared) {
    // Home and work on the Settings tab.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_home_edited(move |which, text| {
        let ui = weak.unwrap();
        let m = strings(matches(&a, selected_date(&ui), &text));
        if which == 1 {
            ui.set_home_matches(m);
        } else {
            ui.set_work_matches(m);
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_home_focused(move |which| {
        let ui = weak.unwrap();
        let text = if which == 1 { ui.get_home_text() } else { ui.get_work_text() };
        let list = strings(recent::suggestions(&a.lock().unwrap().recent, &text));
        if which == 1 {
            ui.set_home_matches(list);
            ui.set_work_matches(strings(vec![]));
        } else {
            ui.set_work_matches(list);
            ui.set_home_matches(strings(vec![]));
        }
    });
    let weak = ui.as_weak();
    ui.on_home_picked(move |which, name| {
        let ui = weak.unwrap();
        if which == 1 {
            ui.set_home_text(name);
        } else {
            ui.set_work_text(name);
        }
        ui.set_home_matches(strings(vec![]));
        ui.set_work_matches(strings(vec![]));
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_home_later({
        let a = a.clone();
        move || {
            let dir = a.lock().unwrap().data_dir.clone();
            if let Err(e) = std::fs::write(dir.join(HOME_LATER_FILE), "1") {
                log::warn!("home later: {e}");
            }
        }
    });
    ui.on_save_home(move || {
        let ui = weak.unwrap();
        ui.set_home_matches(strings(vec![]));
        ui.set_work_matches(strings(vec![]));
        let date = selected_date(&ui);
        // Each box has to name a station or stop the timetable knows, when there is one.
        let check = |text: &str| -> Option<StopRef> {
            let mut g = a.lock().unwrap();
            if !g.session.has_feed() {
                return Some(StopRef::named(text));
            }
            g.session.stop(date, text)
        };
        let (home_text, work_text) = (ui.get_home_text(), ui.get_work_text());
        let (Some(h), Some(w)) = (check(&home_text), check(&work_text)) else {
            let bad = if check(&home_text).is_none() { home_text } else { work_text };
            show_home_work(&ui, &HomeWork::default(), &format!("No station or stop is called {bad}. Pick one from the list as you type."));
            return;
        };
        let hw = HomeWork::of(&h, &w);
        if !hw.is_set() {
            show_home_work(&ui, &hw, "Home and work need to be two different stations.");
            return;
        }
        let (dir, settings) = {
            let g = a.lock().unwrap();
            (g.data_dir.clone(), g.session.settings())
        };
        let _ = std::fs::write(dir.join(HOME_FILE), hw.encode());
        // The widget shows home and work from now on; Settings can pick a saved trip again.
        let _ = std::fs::write(dir.join(WIDGET_TRIP_FILE), home::WIDGET_HOME);
        // Plan's boxes get the trip only when they're empty: a trip already typed there stays.
        if ui.get_from_text().trim().is_empty() && ui.get_to_text().trim().is_empty() {
            let (f, t) = hw.way_at(&settings, local_now().1);
            ui.set_from_text(f.into());
            ui.set_to_text(t.into());
        }
        show_home_work(&ui, &hw, "");
        show_favourites(&ui, &a);
        widget::refresh();
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_clear_home(move || {
        let ui = weak.unwrap();
        let dir = a.lock().unwrap().data_dir.clone();
        let _ = std::fs::remove_file(dir.join(HOME_FILE));
        let _ = std::fs::write(dir.join(WIDGET_TRIP_FILE), "0");
        ui.set_home_text("".into());
        ui.set_work_text("".into());
        show_home_work(&ui, &HomeWork::default(), "");
        show_favourites(&ui, &a);
        widget::refresh();
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_home_trip(move || {
        let ui = weak.unwrap();
        let (dir, settings) = {
            let g = a.lock().unwrap();
            (g.data_dir.clone(), g.session.settings())
        };
        let hw = HomeWork::decode(&std::fs::read_to_string(dir.join(HOME_FILE)).unwrap_or_default());
        if !hw.is_set() {
            return;
        }
        let (f, t) = hw.next_way(&settings, local_now().1, &ui.get_from_text(), &ui.get_to_text());
        ui.set_from_text(f.into());
        ui.set_to_text(t.into());
        show_favourites(&ui, &a);
    });
}

/// The time and day to plan for.
fn wire_when(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_now(move || {
        let ui = weak.unwrap();
        let (_, now) = local_now();
        {
            let mut g = a.lock().unwrap();
            g.time_text = clock(now);
            g.time_by_hand = false;
        }
        ui.set_time_text(clock(now).into());
        ui.set_day_offset(0);
        refresh_date_label(&ui);
    });
    let weak = ui.as_weak();
    ui.on_set_day(move |d| {
        let ui = weak.unwrap();
        ui.set_day_offset(d);
        refresh_date_label(&ui);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_open_time_picker(move || {
        let ui = weak.unwrap();
        // The time in the box, or now when it's empty or half typed.
        let t = parse_clock(&a.lock().unwrap().time_text).unwrap_or(local_now().1).rem_euclid(24 * 3600);
        ui.set_picker_hour(t / 3600);
        ui.set_picker_minute(t % 3600 / 60);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_time_picked(move |h, m| {
        let ui = weak.unwrap();
        let text = format!("{:02}:{:02}", h.clamp(0, 23), m.clamp(0, 59));
        {
            let mut g = a.lock().unwrap();
            g.time_text = text.clone();
            g.time_by_hand = true;
        }
        ui.set_time_text(text.into());
    });
    let weak = ui.as_weak();
    ui.on_open_date_picker(move || {
        let ui = weak.unwrap();
        let (y, m, d) = selected_date(&ui).ymd();
        ui.set_picker_year(y);
        ui.set_picker_month(m as i32);
        ui.set_picker_day(d as i32);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_date_picked(move |y, m, d| {
        let ui = weak.unwrap();
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return;
        }
        let date = Day::from_ymd(y, m as u32, d as u32);
        if let Some((first, last)) = a.lock().unwrap().session.date_range() {
            if date < first || date > last {
                ui.set_error(format!("The timetable has trains from {first} to {last}. Pick a day in that range, or download a newer timetable.").into());
                return;
            }
        }
        ui.set_error("".into());
        ui.set_day_offset(date.0 - local_now().0 .0);
        refresh_date_label(&ui);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_time_edited(move |text| {
        let ui = weak.unwrap();
        let mut g = a.lock().unwrap();
        let tidy = time_entry(&g.time_text, &text);
        g.time_text = tidy.clone();
        g.time_by_hand = true;
        if tidy != text.as_str() {
            ui.set_time_text(tidy.into());
        }
    });
}

/// Planning, stepping through trains, saved trips, and planning again around a pinned trip.
fn wire_plans(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_clear_plan(move || clear_plan(&weak.unwrap(), &a));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_plan(move || {
        let ui = weak.unwrap();
        hide_box_matches(&ui);
        plan(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_toggle_train(move |t| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let t = t.max(0) as usize;
            if !g.open_trains.remove(&t) {
                g.open_trains.insert(t);
            }
        }
        refresh_rows(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_later(move || {
        let ui = weak.unwrap();
        step_trains(&ui, &a, false);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_earlier(move || {
        let ui = weak.unwrap();
        step_trains(&ui, &a, true);
    });

    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_toggle_favourite(move || {
        let ui = weak.unwrap();
        let (from, to) = (ui.get_from_text(), ui.get_to_text());
        if from.trim().is_empty() || to.trim().is_empty() {
            return;
        }
        {
            let mut g = a.lock().unwrap();
            let fav = shown_trip(&mut g, selected_date(&ui), &from, &to);
            g.favourites = if favourites::contains(&g.favourites, &fav) {
                favourites::remove(&g.favourites, &fav)
            } else {
                favourites::add(&g.favourites, fav)
            };
            save_favourites(&g);
            g.removed_favourite = None;
        }
        ui.set_favourite_removed("".into());
        show_favourites(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_remove_favourite(move |i| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            if i < 0 || i as usize >= g.favourites.len() {
                return;
            }
            let f = g.favourites.remove(i as usize);
            ui.set_favourite_removed(f.title().into());
            g.removed_favourite = Some((i as usize, f));
            save_favourites(&g);
        }
        show_favourites(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_undo_remove_favourite(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            if let Some((i, f)) = g.removed_favourite.take() {
                if !favourites::contains(&g.favourites, &f) {
                    let at = i.min(g.favourites.len());
                    g.favourites.insert(at, f);
                    save_favourites(&g);
                }
            }
        }
        ui.set_favourite_removed("".into());
        show_favourites(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_plan_favourite(move |i, reverse| {
        let ui = weak.unwrap();
        let Some(f) = a.lock().unwrap().favourites.get(i as usize).cloned() else { return };
        let f = if reverse { f.reversed() } else { f };
        a.lock().unwrap().removed_favourite = None;
        ui.set_favourite_removed("".into());
        // Planned the way it was saved: by train, a ride, or both, from and to its stops or spots.
        set_plan_mode(&ui, &a, f.mode);
        ui.set_from_text(f.from.clone().into());
        ui.set_to_text(f.to.clone().into());
        {
            let mut g = a.lock().unwrap();
            g.box_spot = [f.from_at.map(|p| (p, f.from.clone())), f.to_at.map(|p| (p, f.to.clone()))];
        }
        hide_box_matches(&ui);
        ui.set_tab(0);
        ui.set_arrive_by(false);
        plan(&ui, &a);
        show_favourites(&ui, &a);
    });

    // A pinned trip that no longer works: plan it again from where it broke, then pin the
    // best new way or show all of them.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_pin_fix_plan(move |pin_best| {
        let ui = weak.unwrap();
        let (c, from, at) = {
            let g = a.lock().unwrap();
            let (Some(c), Some(f)) = (g.current.clone(), g.fix.clone()) else { return };
            // Never from a time already gone: the problem may have been seen a while ago.
            let (today, now) = local_now();
            let now_on = now + (today.0 - c.date.0) * 24 * 3600;
            (c, f.1, f.2.max(now_on))
        };
        ui.set_from_text(from.clone().into());
        ui.set_to_text(c.to.clone().into());
        {
            let mut g = a.lock().unwrap();
            g.time_text = clock(at);
            g.time_by_hand = true;
        }
        ui.set_time_text(clock(at).into());
        ui.set_day_offset(c.date.0 - local_now().0 .0);
        refresh_date_label(&ui);
        ui.set_arrive_by(false);
        ui.set_tab(0);
        let then: Option<AfterPlan> = pin_best.then(|| -> AfterPlan {
            Box::new(|ui: &AppWindow, app: &Shared| {
                // The one suggested on the card: the soonest in, whatever order the list is in.
                let best = {
                    let g = app.lock().unwrap();
                    g.views.iter().enumerate().filter(|(_, v)| v.has_journey).min_by_key(|(_, v)| (v.arrive_at, v.changes.parse::<i32>().unwrap_or(0))).map(|(i, _)| i)
                };
                if let Some(i) = best {
                    pin(ui, app, i as i32);
                }
            })
        });
        run_plan_then(&ui, &a, (from, c.to.clone(), at, c.date), false, false, then);
        show_favourites(&ui, &a);
    });

    // The pinned trip's way back: plan it the other way round, as Saved's Way back does.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_pin_way_back(move || {
        let ui = weak.unwrap();
        let Some(c) = a.lock().unwrap().current.clone() else { return };
        ui.set_from_text(c.to.into());
        ui.set_to_text(c.from.into());
        ui.set_tab(0);
        ui.set_arrive_by(false);
        plan(&ui, &a);
        show_favourites(&ui, &a);
    });
}

/// A line's colour for the screen, from 0xAARRGGBB, and the text colour that reads on it.
/// The line and where it goes, as TalkBack says them: "Belgrave via City Loop" when the
/// headsign starts with the line's name, not "Belgrave to Belgrave via City Loop".
fn heading_words(line: &str, headsign: &str) -> String {
    let (l, h) = (line.trim(), headsign.trim());
    if h.is_empty() {
        l.to_string()
    } else if l.is_empty() || h.to_lowercase().starts_with(&l.to_lowercase()) {
        h.to_string()
    } else {
        format!("{l} to {h}")
    }
}

/// How soon something leaves, short enough for the narrow column beside it: "now", "7 min",
/// and from an hour away "1h 05", so "583 min" never runs past its column.
fn soon_text(mins: i32) -> String {
    match mins {
        m if m <= 0 => "now".into(),
        m if m < 60 => format!("{m} min"),
        m => format!("{}h {:02}", m / 60, m % 60),
    }
}

fn line_tones(argb: u32) -> (slint::Color, slint::Color) {
    let c = slint::Color::from_argb_encoded(argb);
    let lum = 0.299 * c.red() as f32 + 0.587 * c.green() as f32 + 0.114 * c.blue() as f32;
    let ink = if lum > 160.0 { slint::Color::from_rgb_u8(0x1a, 0x1a, 0x1a) } else { slint::Color::from_rgb_u8(0xff, 0xff, 0xff) };
    (c, ink)
}

/// Where the app icon saved as `saved` is in [APP_ICONS]; the first (the default) when none
/// is saved or it's no longer listed.
fn app_icon_index(saved: &str) -> usize {
    APP_ICONS.iter().position(|id| *id == saved.trim()).unwrap_or(0)
}

/// The Settings tab.
fn wire_settings(ui: &AppWindow, app: &Shared) {
    // The look, kept for next time.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_look_chosen(move |i| {
        let ui = weak.unwrap();
        let Some(name) = LOOKS.get(i as usize) else { return };
        let _ = std::fs::write(a.lock().unwrap().base_dir.join(LOOK_FILE), name);
        ui.set_look(i);
        // The home-screen widgets take the look's colours too.
        widget::refresh();
        show_home(&ui, &a);
        // Stay on Settings so the choice can be changed again straight away.
        ui.set_tab(3);
    });
    // The app icon: saved, then the launcher swapped to it.
    let a = app.clone();
    ui.on_app_icon_chosen(move |i| {
        let Some(id) = APP_ICONS.get(i as usize) else { return };
        let _ = std::fs::write(a.lock().unwrap().base_dir.join(APP_ICON_FILE), id);
        if let Err(e) = widget::call_static("au.trainplanner.rust.AppIcons", "apply", None) {
            log::warn!("app icon: {e}");
        }
    });
    ui.on_open_key_site(|| {
        if let Err(e) = widget::open_url(city().key_site()) {
            log::warn!("open key site: {e}");
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_refresh_live(move || {
        let ui = weak.unwrap();
        fetch_live(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_save_key(move |key| {
        let ui = weak.unwrap();
        let key = key.trim().to_string();
        if key.is_empty() {
            return;
        }
        {
            let mut g = a.lock().unwrap();
            if let Err(e) = std::fs::write(g.data_dir.join(LIVE_KEY_FILE), &key) {
                ui.set_live_status(format!("Couldn't save the key: {e}").into());
                return;
            }
            g.live_key = key;
            g.live = None;
        }
        ui.set_key_text("".into());
        ui.set_live_key_set(true);
        ui.set_live_ready(true);
        show_server(&ui, "saved");
        ui.set_live_status("Key saved. Checking it…".into());
        fetch_live(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_clear_key(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let _ = std::fs::remove_file(g.data_dir.join(LIVE_KEY_FILE));
            g.live_key.clear();
            g.live = None;
        }
        ui.set_live_key_set(false);
        ui.set_live_ready(live_on());
        show_server(&ui, "");
        ui.set_live_status(
            if live_on() { "The key was removed from this phone. Live info now comes through the ATP server.".to_string() } else { format!("The key was removed. {}", live_off_text(city())) }.into(),
        );
        apply_live(&ui, &a);
    });
}

/// What Settings says about where live info comes from now.
fn show_server(ui: &AppWindow, key: &str) {
    let c = city();
    ui.set_live_ready(live_on());
    ui.set_server_note(
        if !c.has_live() || !c.live_needs_key() {
            // No live feeds, or open ones that take no key: nothing to choose.
            String::new()
        } else if key.trim().is_empty() {
            format!("Live info comes from the ATP server. Add your own API key to ask {} directly.", c.agency())
        } else {
            format!("Your own API key is used. If {} doesn't answer, the ATP server is asked instead.", c.agency())
        }
        .into(),
    );
}

fn wire_settings_choices(ui: &AppWindow, app: &Shared) {

    // Settings > Alerts: Android's page for letting the app set exact alarms. The button
    // goes once the app is back in sight with them allowed (see on_android_event).
    ui.on_allow_exact_alarms(|| {
        if let Err(e) = widget::call_static("au.trainplanner.rust.PinAlerts", "askExact", None) {
            log::warn!("exact alarms: {e}");
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_setting_choose(move |which, index| {
        let ui = weak.unwrap();
        if which == 12 {
            let c = City::ALL.get(index.max(0) as usize).copied().unwrap_or_default();
            switch_city(&ui, &a, c);
            return;
        }
        if which == 4 {
            // Which saved trip the home-screen widget shows.
            let dir = a.lock().unwrap().data_dir.clone();
            let hw = HomeWork::decode(&std::fs::read_to_string(dir.join(HOME_FILE)).unwrap_or_default());
            let _ = std::fs::write(dir.join(WIDGET_TRIP_FILE), home::widget_choice_text(&hw, index.max(0) as usize));
            ui.set_widget_trip_index(index.max(0));
            widget::refresh();
            return;
        }
        let (s, due) = {
            let mut g = a.lock().unwrap();
            let mut s = g.session.settings();
            match which {
                0 => s.cutoff_minutes = pick(&CUTOFF_CHOICES, index, s.cutoff_minutes),
                1 => s.extra_change_minutes = pick(&EXTRA_CHANGE_CHOICES, index, s.extra_change_minutes),
                2 => s.walk_percent = pick(&WALK_CHOICES, index, s.walk_percent),
                3 => s.live_auto = index == 0,
                5 => s.modes = Modes::CHOICES.get(index.max(0) as usize).copied().unwrap_or_default(),
                7 => s.street_map = index == 0,
                8 => s.car_park_alerts = index == 0,
                9 => s.way_back_from = WAY_BACK_CHOICES.get(index.max(0) as usize).copied().unwrap_or(0),
                10 => s.app_update_check = index == 0,
                11 => s.line_style = LineStyle::CHOICES.get(index.max(0) as usize).copied().unwrap_or_default(),
                13 => s.get_off_minutes = pick(&GET_OFF_CHOICES, index, s.get_off_minutes),
                14 => s.saved_watch = SavedWatch::CHOICES.get(index.max(0) as usize).copied().unwrap_or_default(),
                // Step-free trips: Settings > Trips, and the Step-free chip on the Trip tab.
                30 => s.step_free = index == 1,
                // Dark mode: Settings > Look and icon.
                31 => s.dark_mode = DarkMode::CHOICES.get(index.max(0) as usize).copied().unwrap_or_default(),
                // By bike: the Bike chip on the Trip tab, and the bike choices in Settings > Trips.
                32 => s.bike = index == 1,
                // Which sections show: Plan and Ride, public transport only, bikes only.
                37 => s.sections = Sections::ALL.get(index.max(0) as usize).copied().unwrap_or_default(),
                33 => s.vehicle = trainplanner_core::bikes::Vehicle::ALL.get(index.max(0) as usize).copied().unwrap_or_default(),
                36 => s.max_ride_km = MAX_RIDE_CHOICES.get(index.max(0) as usize).copied().unwrap_or(0),
                34 => s.avoid_hills = index == 1,
                // E-scooters on Victoria's trams and buses too: Settings > Trips.
                38 => s.scooter_trams_buses = index == 1,
                // The Plan tab's Train, Ride and Both choice.
                39 => s.plan_mode = PlanMode::ALL.get(index.max(0) as usize).copied().unwrap_or_default(),
                35 => s.bike_profile = BIKE_PROFILE_KEYS.get(index.max(0) as usize).map(|k| k.0).unwrap_or_default(),
                6 => s.auto_update = index == 0,
                _ => {
                    log::warn!("unknown setting {which}");
                    return;
                }
            }
            g.session.set_settings(s);
            let _ = std::fs::write(g.base_dir.join(SETTINGS_FILE), s.encode());
            (s, freshness::needs_update(g.timetable.as_ref(), update::now_unix()))
        };
        if which == 14 {
            if s.saved_watch != SavedWatch::Off {
                widget::pin_alerts_ask();
            }
            if let Err(e) = widget::call_static("au.trainplanner.rust.SavedAlerts", "start", None) {
                log::warn!("saved alerts: {e}");
            }
        }
        if which == 13 && a.lock().unwrap().current.is_some() {
            // Work out the pinned trip's next alert with the new timing.
            widget::pin_alerts(true, s.get_off_minutes > 0);
        }
        if which == 6 {
            update::schedule(s.auto_update);
            if s.auto_update && due {
                update::run_soon();
            }
        }
        show_settings(&ui, &s);
        if which == 31 {
            apply_dark_mode(&ui, s.dark_mode);
        }
        if which == 10 && s.app_update_check {
            appcheck::check(&ui, a.lock().unwrap().base_dir.clone(), false);
        }
        if which == 7 || which == 11 {
            draw_map(&ui, &a);
        }
        if which == 9 {
            show_home(&ui, &a);
        }
        if ((32..=36).contains(&which) || which == 38) && !a.lock().unwrap().views.is_empty() {
            plan(&ui, &a);
        }
        if which == 39 {
            // Another kind of plan: a plan on screen is planned again with it.
            let planned = !a.lock().unwrap().views.is_empty();
            if planned {
                plan(&ui, &a);
            }
            show_favourites(&ui, &a);
        }
        if which == 37 {
            // Public transport only: a ride planned before leaves the map and its Navigate.
            let stale = {
                let g = a.lock().unwrap();
                !s.sections.ride() && g.plan_ride && !g.views.is_empty()
            };
            if stale {
                clear_plan(&ui, &a);
            }
            draw_map(&ui, &a);
        }
        if which == 30 {
            // Plan again with the new choice, if there's a plan on screen.
            if !a.lock().unwrap().views.is_empty() {
                plan(&ui, &a);
            }
            show_stop(&ui, &a);
            draw_map(&ui, &a);
        }
        if which == 8 {
            apply_live(&ui, &a);
            rebuild_pin(&ui, &a);
            show_pin(&ui, &a);
            show_home(&ui, &a);
        }
        widget::refresh();
    });
}

/// Choosing, pinning and unpinning an option, and opening its legs.
fn wire_options(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_select(move |i| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            if i < 0 || i as usize >= g.maps.len() {
                return;
            }
            g.selected = i as usize;
            g.map_pinned = false;
            g.route_hidden = false;
            g.fit_pending = true;
        }
        ui.set_selected(i);
        ui.set_map_pinned(false);
        ui.set_map_route_hidden(false);
        show_selected_map(&ui, &a);
    });

    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_pin(move |i| {
        let ui = weak.unwrap();
        pin(&ui, &a, i);
    });
    // Share and Calendar on an opened option: hand the trip to another app.
    let a = app.clone();
    ui.on_share_trip(move |i| {
        let text = {
            let g = a.lock().unwrap();
            let (Some(v), Some((from, to, _, date))) = (g.views.get(i as usize), g.last_request.as_ref()) else { return };
            trainplanner_core::share::share_text(v, from, to, *date)
        };
        if let Err(e) = widget::call_static_text("au.trainplanner.rust.Share", "text", &text) {
            log::warn!("share: {e}");
        }
    });
    let a = app.clone();
    ui.on_calendar_trip(move |i| {
        let event = {
            let g = a.lock().unwrap();
            let (Some(v), Some((from, to, _, date))) = (g.views.get(i as usize), g.last_request.as_ref()) else { return };
            trainplanner_core::share::calendar_event(v, from, to, *date, &city().zone()).encode()
        };
        if let Err(e) = widget::call_static_text("au.trainplanner.rust.Share", "calendar", &event) {
            log::warn!("calendar: {e}");
        }
    });
    // The order the trains are listed in, kept for next time; the plan is shown again in it.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_sort_chosen(move |i| {
        let ui = weak.unwrap();
        let by = SortBy::CHOICES.get(i.max(0) as usize).copied().unwrap_or_default();
        let again = {
            let mut g = a.lock().unwrap();
            let mut s = g.session.settings();
            s.sort_by = by;
            g.session.set_settings(s);
            let _ = std::fs::write(g.base_dir.join(SETTINGS_FILE), s.encode());
            g.last_request.clone().map(|r| (r, g.arrive_by))
        };
        ui.set_sort_index(i.max(0));
        if let Some((request, arrive_by)) = again {
            run_plan(&ui, &a, request, arrive_by, false);
        }
    });

    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_unpin(move || {
        let ui = weak.unwrap();
        log::info!("unpin");
        // Directions for the pinned ride end with the pin: nothing keeps talking about a
        // trip that's gone. A ride started from the map for somewhere else keeps going.
        let ride_was_pinned = {
            let mut g = a.lock().unwrap();
            // Started from the plan before it was pinned, it's still the pinned trip's ride.
            let same = g.ride_map.is_some() && g.pinned.as_ref().is_some_and(|v| v.map == g.ride_map);
            std::mem::take(&mut g.ride_from_pin) | same
        };
        if ride_was_pinned && ui.get_ride_on() {
            ui.invoke_ride_stop();
        }
        let was_on_map = {
            let mut g = a.lock().unwrap();
            let selected_was_pinned = g.views.get(g.selected).is_some_and(|v| is_pinned(&g, v));
            let map_was_pinned = g.map_pinned;
            g.route_hidden = hides_after_unpin(map_was_pinned, selected_was_pinned);
            g.current = None;
            g.pinned = None;
            g.keep_pin = false;
            g.pin_auto_open = None;
            g.open_legs.retain(|(k, _)| k != PIN);
            widget::keep_pin(&g.data_dir, None);
            std::mem::take(&mut g.map_pinned) || g.route_hidden
        };
        widget::refresh();
        widget::pin_alerts(false, false);
        ui.set_map_pinned(false);
        ui.set_map_route_hidden(a.lock().unwrap().route_hidden);
        if was_on_map {
            a.lock().unwrap().fit_pending = true;
            show_selected_map(&ui, &a);
        }
        refresh_rows(&ui, &a);
        show_pin(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_pin_map(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            if g.pinned.is_none() {
                return;
            }
            g.map_pinned = true;
            g.route_hidden = false;
            g.fit_pending = true;
        }
        ui.set_map_pinned(true);
        ui.set_map_route_hidden(false);
        show_selected_map(&ui, &a);
        ui.set_tab(1);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_legs_toggled(move |i, l| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let key = if i < 0 {
                PIN.to_string()
            } else {
                match g.views.get(i as usize) {
                    Some(v) => v.label.clone(),
                    None => return,
                }
            };
            let k = (key, l.max(0) as usize);
            if !g.open_legs.remove(&k) {
                g.open_legs.insert(k);
            }
        }
        if i < 0 {
            show_pin(&ui, &a);
        } else {
            refresh_rows(&ui, &a);
        }
    });
}

/// Moving the map: resizing, dragging, zooming, centring and tapping it.
fn wire_map_view(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_resized(move |w, h| {
        let ui = weak.unwrap();
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        {
            let mut g = a.lock().unwrap();
            let (w, h) = (w as f64, h as f64);
            if g.view.width > 0.0 && (g.view.width - w).abs() > 1.0 {
                // The phone turned: fit the journey again.
                g.fit_pending = true;
                g.view.resize(w, h);
            } else {
                // Only the height changed, as when a stop's card opens under the map or the
                // search list above it: same zoom, same place on screen.
                g.view.resize_keep_top(w, h);
                // Keep a tapped stop in sight above the card.
                let picked = g.picked.zip(g.stops.as_ref()).filter(|(i, s)| (*i as usize) < s.len()).map(|(i, s)| s.get(i).at);
                if let Some(at) = picked {
                    let (_, y) = g.view.project(at);
                    if y > h - 40.0 {
                        g.view.pan(0.0, (h - 40.0) - y);
                    }
                }
                // And a followed train in the middle of what's left.
                keep_followed_in_middle(&mut g);
            }
        }
        draw_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    // Dragging and pinching move the map drawn before; it is drawn again, sharp and filled
    // in to the edges, once the fingers have been still for a moment.
    ui.on_map_pan(move |dx, dy| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            g.follow = None;
            g.view.pan(dx as f64, dy as f64);
        }
        move_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_zoom(move |f| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let (w, h) = (g.view.width, g.view.height);
            g.view.zoom(f as f64, w / 2.0, h / 2.0);
        }
        move_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_zoom_at(move |f, x, y| {
        let ui = weak.unwrap();
        if !f.is_finite() || f <= 0.0 {
            return;
        }
        {
            let mut g = a.lock().unwrap();
            // A followed train stays in the middle: zoom about it.
            let (x, y) = if g.follow.is_some() { (g.view.width / 2.0, g.view.height / 2.0) } else { (x as f64, y as f64) };
            g.view.zoom(f as f64, x, y);
        }
        move_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_me(move || {
        let ui = weak.unwrap();
        let known = {
            let mut g = a.lock().unwrap();
            match g.me {
                Some(p) => {
                    g.follow = None;
                    g.centre_pending = Some((p, 2.0));
                    true
                }
                None => false,
            }
        };
        if known {
            draw_map(&ui, &a);
        } else {
            {
                let mut g = a.lock().unwrap();
                g.follow = None;
                g.loc_asked = true;
                g.loc_later = false;
                save_location(&g);
            }
            locate(&ui, &a, true);
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_train(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let now = g.motion_clock.elapsed().as_secs_f64();
            let Some(id) = g.my_train.clone() else { return };
            let Some(at) = g.motion.at(&id, now) else { return };
            g.centre_pending = Some((at, 3.0));
            g.follow = Some(id);
        }
        draw_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_toggle(move |which| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let mut s = g.session.settings();
            match which {
                0 => s.map_trains = !s.map_trains,
                1 => s.map_trams = !s.map_trams,
                3 => s.map_ferries = !s.map_ferries,
                4 => s.map_bikes = !s.map_bikes,
                _ => s.map_buses = !s.map_buses,
            }
            g.session.set_settings(s);
            let _ = std::fs::write(g.base_dir.join(SETTINGS_FILE), s.encode());
            ui.set_map_show_trains(s.map_trains);
            ui.set_map_show_trams(s.map_trams);
            ui.set_map_show_buses(s.map_buses);
    ui.set_map_show_bikes(s.map_bikes);
            ui.set_map_show_ferries(s.map_ferries);
        }
        draw_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_fit(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            g.follow = None;
            if !fit_network(&mut g) {
                g.fit_pending = true;
            }
        }
        draw_map(&ui, &a);
    });

    // The Map tab's network map: a kind's whole network, or back to the street map.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_network_chosen(move |k| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let was = g.network;
            g.network = match k {
                0 => Some(Mode::Train),
                1 => Some(Mode::Tram),
                2 => Some(Mode::Bus),
                3 => Some(Mode::Ferry),
                _ => None,
            };
            g.follow = None;
            // The map fits the network when it first opens; after that, switching kinds (or
            // back to the street map) keeps the place and zoom you're looking at.
            if was.is_none() && g.network.is_some() {
                fit_network(&mut g);
            }
        }
        ui.set_network_pick(k.clamp(-1, 3));
        draw_map(&ui, &a);
    });

    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_tapped(move |x, y| {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            // Something open (a stop, a train, a spot) closes on a tap beside it; with nothing
            // open, a tap on an empty spot marks it, to go from or to.
            let was_open = g.picked.is_some() || g.picked_train.is_some() || g.place.is_some();
            // A train first: it sits over the stops.
            let train = train_at(&g, x as f64, y as f64, 26.0);
            if train != g.picked_train {
                g.picked_stamps = (0, 0);
                // Ask for its position straight away.
                g.positions_at = Instant::now().checked_sub(Duration::from_secs(60));
            }
            g.picked_train = train.clone();
            g.follow = train.clone();
            // With a stop open, a tap on another stop on its lines makes a trip between them.
            let second = match (train.is_none(), g.picked, g.stops.clone()) {
                (true, Some(p), Some(ix)) if ix.at_point_among(&g.view, x as f64, y as f64, 20.0, &[p]).is_none() => {
                    let (_, on_lines) = stop_group(&g, p);
                    ix.at_point_among(&g.view, x as f64, y as f64, 26.0, &on_lines).map(|q| (p, q))
                }
                _ => None,
            };
            if second.is_some() {
                g.pair = second;
            } else {
                g.pair = None;
                g.picked = if train.is_some() { None } else { g.stops.as_ref().and_then(|ix| ix.at_point(&g.view, x as f64, y as f64, 26.0)) };
            }
            if g.picked.is_some() || train.is_some() || (was_open && ui.get_pick_target() == 0) {
                g.place = None;
            } else {
                let at = g.view.unproject(x as f64, y as f64);
                g.place = Some((at, spot_name(&g, at)));
            }
            keep_followed_in_middle(&mut g);
        }
        // Planning trains: the stops near a spot tapped, to pick from.
        let spot = {
            let g = a.lock().unwrap();
            g.place.clone().filter(|_| g.picked.is_none() && !rides(&g.session.settings()))
        };
        show_finds(&ui, &a, Vec::new());
        // What the last spot or stop said ("No bike route was found") goes with it.
        ui.set_map_note("".into());
        show_stop(&ui, &a);
        show_train(&ui, &a);
        draw_map(&ui, &a);
        if let Some((at, name)) = spot {
            suggest_stops_near(&ui, &a, at, &name, false);
        }
    });
}

/// The search box over the map.
fn wire_map_search(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_search_edited(move |text| {
        let ui = weak.unwrap();
        search_edited(&ui, &a, &text);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_search_go(move |text| {
        let ui = weak.unwrap();
        search_edited(&ui, &a, &text);
        // Enter picks the first stop found, or searches places when no stop matches.
        let first = a.lock().unwrap().finds.first().cloned();
        match first {
            Some(Find::Stop(_)) | Some(Find::SearchPlaces(_)) => find_picked(&ui, &a, 0),
            _ => {}
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_map_find_picked(move |i| {
        let ui = weak.unwrap();
        if i >= 0 {
            find_picked(&ui, &a, i as usize);
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_clear_finds(move || {
        let ui = weak.unwrap();
        show_finds(&ui, &a, Vec::new());
    });
}

/// Where the phone is: the nearest stop, near me, and the card asking for location.
fn wire_location(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_nearest_stop(move |target| {
        let ui = weak.unwrap();
        hide_box_matches(&ui);
        if talkback_on() {
            // With TalkBack the map is no help: the nearest stops are listed under the box
            // instead, to pick like any other suggestion.
            {
                let mut g = a.lock().unwrap();
                g.near_list = Some(target);
                g.loc_asked = true;
                g.loc_later = false;
                save_location(&g);
            }
            ui.set_error("Finding the stops nearest to you…".into());
            locate(&ui, &a, false);
            return;
        }
        ui.set_pick_target(target);
        show_finds(&ui, &a, Vec::new());
        {
            let mut g = a.lock().unwrap();
            g.picked = None;
            g.pair = None;
            g.place = None;
            g.suggest_near = true;
            g.loc_asked = true;
            g.loc_later = false;
            save_location(&g);
        }
        show_stop(&ui, &a);
        ui.set_map_note("Finding the stop nearest to you…".into());
        ui.set_tab(1);
        locate(&ui, &a, true);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_near_me(move || {
        let ui = weak.unwrap();
        show_finds(&ui, &a, Vec::new());
        {
            let mut g = a.lock().unwrap();
            g.loc_asked = true;
            g.loc_later = false;
            save_location(&g);
        }
        locate(&ui, &a, true);
    });
    // Nearby departures' button: ask for your position, staying on this tab.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_nearby_ask(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            g.loc_asked = true;
            g.loc_later = false;
            save_location(&g);
        }
        ui.set_nearby_can_ask(false);
        ui.set_nearby_note("Finding where you are…".into());
        locate(&ui, &a, false);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_location_allow(move || {
        let ui = weak.unwrap();
        if ui.get_location_ask() == 2 {
            // Android may still ask (its question was closed without an answer, say): ask,
            // and open the app's settings only when no question comes up.
            std::thread::spawn(|| {
                location::start();
                let began = Instant::now();
                while began.elapsed() < Duration::from_millis(1500) {
                    std::thread::sleep(Duration::from_millis(150));
                    if matches!(location::permission(), Permission::Asking | Permission::Granted) {
                        return;
                    }
                }
                location::open_settings();
            });
        }
        {
            let mut g = a.lock().unwrap();
            g.loc_asked = true;
            g.loc_later = false;
            g.loc_quiet_until = Some(Instant::now() + Duration::from_secs(3));
            save_location(&g);
        }
        ui.set_location_ask(0);
        locate(&ui, &a, true);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_location_later(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            g.loc_later = true;
            save_location(&g);
        }
        ui.set_location_ask(0);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_tab_shown(move |tab| {
        let ui = weak.unwrap();
        location_tick(&ui, &a);
        // Lists under the From and To boxes close when another page opens.
        hide_box_matches(&ui);
        // The Now tab and the home screen list how each line is running: fresh live info
        // for it when what's kept is more than two minutes old.
        if tab == 0 || tab == 5 {
            show_nearby(&ui, &a);
        }
        if tab == 4 || tab == 5 {
            let stale = a.lock().unwrap().live_got.is_none_or(|t| t.elapsed() > Duration::from_secs(120));
            show_lines(&ui, &a);
            if stale {
                fetch_live(&ui, &a);
            }
        }
    });
}

/// The name a box shows for where you are.
const WHERE_I_AM: &str = "Where I am";

/// Navigate here on a spot's card: from where you are to the spot, planned the way you
/// travel (a ride when Ride is on), and with a ride, its voice directions started.
fn navigate_here(ui: &AppWindow, app: &Shared) {
    let (me, place, ride) = {
        let g = app.lock().unwrap();
        let s = g.session.settings();
        // Directions to follow are a ride's: a ride whenever Ride is on.
        let ride = s.sections.ride();
        (g.me, g.place.clone(), ride)
    };
    let Some((at, name)) = place else { return };
    let Some(me) = me else {
        {
            let mut g = app.lock().unwrap();
            g.navigate_pending = true;
            g.loc_asked = true;
            g.loc_later = false;
            save_location(&g);
        }
        ui.set_map_note("Finding where you are…".into());
        locate(ui, app, false);
        return;
    };
    if trainplanner_core::geo::metres(me, at) < 30.0 {
        ui.set_map_note("You're already there.".into());
        return;
    }
    if !ride {
        return;
    }
    {
        let mut g = app.lock().unwrap();
        g.place = None;
        g.picked = None;
    }
    show_stop(ui, app);
    ui.set_map_note("Finding the way there…".into());
    // Planned on its own, now: the trip planned on Plan or Ride stays as it is.
    let (date, now) = local_now();
    let mut session = app.lock().unwrap().session.clone();
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        let from = PlanEnd::Spot(WHERE_I_AM.to_string(), me);
        let to = PlanEnd::Spot(name, at);
        let found = session.plan_bikes(date, &from, &to, now, false, city());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let first = match found {
                Ok(views) => views.into_iter().find(|v| v.has_journey && !v.rides.is_empty()),
                Err(e) => {
                    ui.set_map_note(e.into());
                    return;
                }
            };
            let Some(v) = first else {
                ui.set_map_note("No ride there was found.".into());
                return;
            };
            ui.set_map_note("".into());
            ui.set_tab(1);
            a.lock().unwrap().ride_from_pin = false;
            start_ride(&ui, &a, &v);
        });
    });
}

/// Picking a stop or a train on the map to plan with.
fn wire_map_picks(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_navigate_here(move || navigate_here(&weak.unwrap(), &a));
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_here_pick(move |which| {
        let ui = weak.unwrap();
        hide_box_matches(&ui);
        let me = a.lock().unwrap().me;
        // A fix from the last few minutes is good enough; otherwise ask the phone.
        let fresh = matches!(location::fix(), Fix::At(_, _, age) if age < 180);
        match me {
            Some(p) if fresh => set_box_spot(&ui, &a, which, p, WHERE_I_AM),
            _ => {
                {
                    let mut g = a.lock().unwrap();
                    g.here_pending = Some(which);
                    g.loc_asked = true;
                    g.loc_later = false;
                    save_location(&g);
                }
                ui.set_error("Finding where you are…".into());
                locate(&ui, &a, false);
            }
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_pick_on_map(move |target| {
        let ui = weak.unwrap();
        // The recent places under the box close: the map picks instead.
        hide_box_matches(&ui);
        ui.set_pick_target(target);
        ui.set_map_note("".into());
        show_finds(&ui, &a, Vec::new());
        // Start at the stop already in the box, if there is one; the map moves to you once
        // the phone says where you are.
        let text = if target == 1 { ui.get_from_text() } else { ui.get_to_text() };
        let at = {
            let mut g = a.lock().unwrap();
            g.picked = None;
            g.pair = None;
            let id = g.session.stop(selected_date(&ui), &text).map(|r| r.id).unwrap_or_default();
            g.stops.as_ref().and_then(|ix| ix.find_id(&id).map(|i| ix.get(i).at))
        };
        show_stop(&ui, &a);
        ui.set_tab(1);
        match at {
            Some(p) => centre_map(&ui, &a, p, 1.5),
            None => {
                let mut g = a.lock().unwrap();
                if g.view.metres_per_pixel() > 3.0 {
                    let c = g.view.centre();
                    g.centre_pending = Some((c, 3.0));
                }
            }
        }
        locate(&ui, &a, true);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_stop_closed(move || {
        let ui = weak.unwrap();
        {
            // Close shuts the panel for good: a spot or address under the stop goes too, and
            // so does the list of stops near it, so the spot's panel doesn't come back.
            let mut g = a.lock().unwrap();
            g.picked = None;
            g.pair = None;
            g.place = None;
        }
        show_finds(&ui, &a, Vec::new());
        ui.set_map_note("".into());
        show_stop(&ui, &a);
        draw_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_swap_pair(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            let Some((p, q)) = pair_of(&g) else { return };
            g.picked = Some(q);
            g.pair = Some((q, p));
        }
        show_stop(&ui, &a);
        draw_map(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_plan_pair(move || {
        let ui = weak.unwrap();
        let names = {
            let mut g = a.lock().unwrap();
            let names = pair_of(&g).and_then(|(p, q)| stop_label(&mut g, p).zip(stop_label(&mut g, q)));
            g.picked = None;
            g.pair = None;
            names
        };
        let Some((from, to)) = names else { return };
        ui.set_from_text(from.into());
        ui.set_to_text(to.into());
        hide_box_matches(&ui);
        ui.set_pick_target(0);
        ui.set_map_note("".into());
        show_stop(&ui, &a);
        ui.set_tab(0);
        ui.set_arrive_by(false);
        plan(&ui, &a);
        show_favourites(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_train_closed(move || {
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            g.picked_train = None;
            g.follow = None;
        }
        show_train(&ui, &a);
        refresh_me(&ui, &a);
    });
    // A stop picked on a tapped train's card: plan from the train's next stop to it, leaving
    // when the train does, so the first option is that train.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_train_stop_picked(move |i| {
        let ui = weak.unwrap();
        let trip = {
            let mut g = a.lock().unwrap();
            let Some(info) = g.train_info.clone() else { return };
            let (Some(first), Some(to)) = (info.stops.first(), usize::try_from(i).ok().and_then(|i| info.stops.get(i))) else { return };
            if i == 0 {
                return;
            }
            g.picked_train = None;
            (first.1.clone(), to.1.clone(), first.2)
        };
        ui.set_from_text(trip.0.into());
        ui.set_to_text(trip.1.into());
        {
            let mut g = a.lock().unwrap();
            g.time_text = clock(trip.2);
            g.time_by_hand = true;
        }
        ui.set_time_text(clock(trip.2).into());
        // A next stop after midnight is tomorrow's time, not this morning's.
        ui.set_day_offset(trip.2.div_euclid(24 * 3600));
        refresh_date_label(&ui);
        ui.set_arrive_by(false);
        hide_box_matches(&ui);
        ui.set_pick_target(0);
        show_train(&ui, &a);
        ui.set_tab(0);
        plan(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_use_stop(move |which| {
        let ui = weak.unwrap();
        let (name, spot) = {
            let mut g = a.lock().unwrap();
            let name = g.picked.and_then(|i| stop_label(&mut g, i));
            // No stop open: the spot or address on the map.
            let spot = if name.is_none() { g.place.take() } else { None };
            g.picked = None;
            g.pair = None;
            (name, spot)
        };
        if let Some((at, name)) = spot {
            set_box_spot(&ui, &a, which, at, &name);
        } else {
            let Some(name) = name else { return };
            if which == 2 {
                ui.set_to_text(name.into());
            } else {
                ui.set_from_text(name.into());
            }
        }
        hide_box_matches(&ui);
        ui.set_pick_target(0);
        ui.set_map_note("".into());
        show_stop(&ui, &a);
        show_favourites(&ui, &a);
        ui.set_tab(0);
    });
}

/// Every 30 s: keep "leaves in" current, and every LIVE_EVERY refresh live info for today's
/// options and a pinned trip under way.
fn half_minute_tick(ui: &AppWindow, a: &Shared) {
    keep_day_after_midnight(ui);
    follow_clock(ui, a);
    {
        // The background job has finished: "already being updated" no longer holds, whether
        // or not it saved a new timetable (reload_if_saved loads one if it did).
        let mut g = a.lock().unwrap();
        if timetable_error_done(&ui.get_error(), g.load_error.as_deref(), false, update::is_writing()) {
            ui.set_error("".into());
            g.load_error = None;
        }
    }
    refresh_rows(ui, a);
    reload_if_saved(ui, a);
    show_timetable(ui, a);
    show_pin(ui, a);
    show_home(ui, a);
    if ui.get_tab() == 0 || ui.get_tab() == 5 {
        show_nearby(ui, a);
    }
    let due = {
        let g = a.lock().unwrap();
        let (today, now) = local_now();
        // Today's options planned in the last hour, or a pinned trip under way today.
        let planned = g.plan_date == Some(today) && g.planned_at.is_some_and(|t| t.elapsed() < LIVE_FOR);
        // A trip that runs past midnight is still under way the next day.
        let riding = g.current.as_ref().is_some_and(|c| c.is_current(today, now));
        live_on()
            && g.session.settings().live_auto
            && !g.live_busy
            && (planned || riding)
            && g.live_at.is_none_or(|t| t.elapsed() >= LIVE_EVERY)
    };
    if due {
        fetch_live(ui, a);
    }
}

/// Starts a timer that calls `tick` every `period` while the window is open. Keep it alive
/// for as long as it should run.
fn every(ui: &AppWindow, app: &Shared, period: Duration, tick: impl Fn(&AppWindow, &Shared) + 'static) -> std::rc::Rc<slint::Timer> {
    let timer = std::rc::Rc::new(slint::Timer::default());
    let weak = ui.as_weak();
    let app = app.clone();
    timer.start(slint::TimerMode::Repeated, period, move || {
        if let Some(ui) = weak.upgrade() {
            tick(&ui, &app);
        }
    });
    TIMERS.with(|ts| ts.borrow_mut().push(std::rc::Rc::downgrade(&timer)));
    timer
}

/// The choice at `index` in `choices`, or `current` when the index is out of range.
fn pick(choices: &[i32], index: i32, current: i32) -> i32 {
    usize::try_from(index).ok().and_then(|i| choices.get(i)).copied().unwrap_or(current)
}

/// Puts the settings' choices and the chosen ones on the Settings tab, and the cut-off on
/// the Trip tab.
/// The city on the Settings tab, and what in Settings and on the Trip tab depends on it.
fn show_city(ui: &AppWindow, c: City) {
    ui.set_city_choices(strings(City::ALL.iter().map(|c| c.name().to_string()).collect()));
    ui.set_city_index(City::ALL.iter().position(|&x| x == c).unwrap_or(0) as i32);
    ui.set_city_note(
        format!(
            "Each city keeps its own timetable, trips, home and work and API key. {} comes from {}.{}",
            c.name(),
            c.agency(),
            if c.has_live() { "" } else { " Timetable only: no live delays or cancellations, so check for disruptions before you go." }
        )
        .into(),
    );
    ui.set_key_agency(c.agency().into());
    ui.set_key_steps(c.key_steps().into());
    // A key of your own only helps where the city's live feeds take one.
    ui.set_key_useful(c.has_live() && c.live_needs_key());
    ui.set_download_note(
        if cfg!(target_os = "ios") {
            format!("It's {}, so use Wi-Fi. Updating by itself happens when you open ATP on Wi-Fi.", c.download_size())
        } else {
            format!("It's {}, so use Wi-Fi. Updating by itself waits for Wi-Fi and a charged battery.", c.download_size())
        }
        .into(),
    );
}

/// Makes `c` the city in use and starts the app again on it, since nearly everything on
/// screen (the timetable, saved trips, the map) belongs to the city.
fn switch_city(ui: &AppWindow, app: &Shared, c: City) {
    if c == city() {
        return;
    }
    let base = app.lock().unwrap().base_dir.clone();
    if let Err(e) = std::fs::write(base.join(trainplanner_core::city::CITY_FILE), c.id()) {
        ui.set_city_note(format!("Couldn't switch city: {e}").into());
        return;
    }
    let _ = std::fs::create_dir_all(c.dir(&base));
    widget::refresh();
    ui.set_city_note(format!("Switching to {}…", c.name()).into());
    if let Err(e) = widget::call_static("au.trainplanner.rust.Restart", "now", None) {
        log::warn!("restart: {e}");
        ui.set_city_note(format!("{} is chosen. Close ATP and open it again to switch.", c.name()).into());
    }
}

/// Whether Settings > Alerts offers the button for exact alarms: only while get-off alerts
/// are on and the phone doesn't allow them.
fn show_exact_alarms(ui: &AppWindow, get_off_minutes: i32) {
    let allowed = widget::call_static_string("au.trainplanner.rust.PinAlerts", "exactAllowed").map_or(true, |s| s != "0");
    ui.set_exact_alarms_missing(get_off_minutes > 0 && !allowed);
}

/// Dark mode: on, off, or as the phone is (Settings > Look and icon).
fn apply_dark_mode(ui: &AppWindow, mode: DarkMode) {
    let phone_dark = mode == DarkMode::FollowPhone
        && widget::call_static_string("au.trainplanner.rust.Accessibility", "nightMode").is_ok_and(|s| s.trim() == "1");
    ui.set_dark_mode(mode.dark(phone_dark));
}

/// Light icons in the phone's status bar and bottom buttons over the app's dark colours, dark
/// ones over its light colours.
fn system_bars(ui: &AppWindow) {
    let page = brush_colour(&ui.global::<Look>().get_page());
    let under = |b: slint::Brush| {
        let c = brush_colour(&b);
        // See-through (Aurora's header): the page shows through it.
        if c.alpha() < 128 { page } else { c }
    };
    let icons = |c: slint::Color| if trainplanner_core::look::is_dark(c.red(), c.green(), c.blue()) { 'l' } else { 'd' };
    let code: String = [icons(under(ui.get_status_bg())), icons(under(ui.get_bottom_bg()))].iter().collect();
    if let Err(e) = widget::call_static_string_arg("au.trainplanner.rust.SystemBars", "setIcons", &code) {
        log::warn!("system bars: {e}");
    }
}

/// A brush's main colour: its colour, or a gradient's first.
fn brush_colour(b: &slint::Brush) -> slint::Color {
    match b {
        slint::Brush::LinearGradient(g) => g.stops().next().map(|s| s.color).unwrap_or_default(),
        slint::Brush::RadialGradient(g) => g.stops().next().map(|s| s.color).unwrap_or_default(),
        b => b.color(),
    }
}

fn show_settings(ui: &AppWindow, s: &Settings) {
    show_exact_alarms(ui, s.get_off_minutes);
    ui.set_cutoff_choices(strings(CUTOFF_CHOICES.iter().map(|m| format!("{m} minutes slower than the fastest")).collect()));
    ui.set_change_choices(strings(EXTRA_CHANGE_CHOICES.iter().map(|&m| match m {
        0 => "Timetable minimum".to_string(),
        m => format!("{m} minutes more"),
    }).collect()));
    ui.set_walk_choices(strings(WALK_CHOICES.iter().map(|&p| match p {
        100 => "Normal".to_string(),
        p => format!("{} slower ({p}% of the time)", if p <= 125 { "A bit" } else { "Much" }),
    }).collect()));
    let index = |choices: &[i32], v: i32| choices.iter().position(|&c| c == v).unwrap_or(0) as i32;
    ui.set_cutoff_index(index(&CUTOFF_CHOICES, s.cutoff_minutes));
    ui.set_change_index(index(&EXTRA_CHANGE_CHOICES, s.extra_change_minutes));
    ui.set_walk_index(index(&WALK_CHOICES, s.walk_percent));
    ui.set_live_auto_index(if s.live_auto { 0 } else { 1 });
    ui.set_sort_index(SortBy::CHOICES.iter().position(|&b| b == s.sort_by).unwrap_or(0) as i32);
    ui.set_dark_mode_index(DarkMode::CHOICES.iter().position(|&d| d == s.dark_mode).unwrap_or(0) as i32);
    ui.set_saved_watch_index(SavedWatch::CHOICES.iter().position(|&w| w == s.saved_watch).unwrap_or(0) as i32);
    ui.set_step_free(s.step_free);
    ui.set_step_free_index(if s.step_free { 1 } else { 0 });
    ui.set_bike(false);
    ui.set_bike_index(if s.bike { 1 } else { 0 });
    ui.set_sections(Sections::ALL.iter().position(|&x| x == s.sections).unwrap_or(0) as i32);
    ui.set_sections_index(Sections::ALL.iter().position(|&x| x == s.sections).unwrap_or(0) as i32);
    show_plan_mode(ui, s);
    ui.set_vehicle_index(trainplanner_core::bikes::Vehicle::ALL.iter().position(|&v| v == s.vehicle).unwrap_or(0) as i32);
    ui.set_bike_chip(if s.vehicle == trainplanner_core::bikes::Vehicle::EScooter { "Scooter" } else { "Bike" }.into());
    ui.set_max_ride_choices(strings(MAX_RIDE_CHOICES.iter().map(|&k| if k == 0 { "No limit".to_string() } else { format!("{k} km (hills count against it with a motor)") }).collect()));
    ui.set_max_ride_index(MAX_RIDE_CHOICES.iter().position(|&k| k == s.max_ride_km).unwrap_or(0) as i32);
    ui.set_avoid_hills_index(if s.avoid_hills { 1 } else { 0 });
    ui.set_scooter_trams_buses_index(if s.scooter_trams_buses { 1 } else { 0 });
    ui.set_scooter_trams_buses_shown(s.vehicle == trainplanner_core::bikes::Vehicle::EScooter && city() == City::Melbourne);
    ui.set_bike_profile_index(BIKE_PROFILE_KEYS.iter().position(|k| k.0 == s.bike_profile).unwrap_or(1) as i32);
    ui.set_get_off_index(GET_OFF_CHOICES.iter().position(|&m| m == s.get_off_minutes).unwrap_or(0) as i32);
    ui.set_modes_choices(strings(Modes::CHOICES.iter().map(|m| m.label().to_string()).collect()));
    ui.set_modes_index(Modes::CHOICES.iter().position(|&m| m == s.modes).unwrap_or(0) as i32);
    ui.set_auto_update_index(if s.auto_update { 0 } else { 1 });
    ui.set_street_map_index(if s.street_map { 0 } else { 1 });
    ui.set_car_park_index(if s.car_park_alerts { 0 } else { 1 });
    ui.set_app_update_check_index(if s.app_update_check { 0 } else { 1 });
    ui.set_line_style_choices(strings(LineStyle::CHOICES.iter().map(|b| b.label().to_string()).collect()));
    ui.set_line_style_index(LineStyle::CHOICES.iter().position(|&b| b == s.line_style).unwrap_or(0) as i32);
    ui.set_map_show_trains(s.map_trains);
    ui.set_map_show_trams(s.map_trams);
    ui.set_map_show_buses(s.map_buses);
    ui.set_map_show_bikes(s.map_bikes);
    ui.set_map_show_ferries(s.map_ferries);
    ui.set_way_back_index(WAY_BACK_CHOICES.iter().position(|&h| h == s.way_back_from).unwrap_or(0) as i32);
    ui.set_options_note(
        format!(
            "Plan lists every place to change that gets you there within {} minutes of the fastest trip, quickest first.",
            s.cutoff_minutes
        )
        .into(),
    );
}

fn strings(v: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

fn selected_date(ui: &AppWindow) -> Day {
    local_now().0.add_days(ui.get_day_offset())
}

/// At midnight the day chosen on the Trip tab stays the same date: "tomorrow" becomes
/// "today", and "today" moves on to the new day.
fn keep_day_after_midnight(ui: &AppWindow) {
    use std::sync::atomic::{AtomicI32, Ordering};
    static SEEN: AtomicI32 = AtomicI32::new(i32::MIN);
    let today = local_now().0 .0;
    let seen = SEEN.swap(today, Ordering::Relaxed);
    if seen == i32::MIN || seen == today {
        return;
    }
    let offset = ui.get_day_offset();
    if offset > 0 {
        ui.set_day_offset((offset - (today - seen)).max(0));
    }
    refresh_date_label(ui);
}

/// Keeps "Leave after" at the time now, unless a time was set by hand, another day is
/// picked, or the trip is to arrive by a time.
fn follow_clock(ui: &AppWindow, app: &Shared) {
    let mut g = app.lock().unwrap();
    let now = clock(local_now().1);
    if let Some(t) = clock_time_due(g.time_by_hand, ui.get_day_offset(), ui.get_arrive_by(), &ui.get_time_text(), &now) {
        g.time_text = t.clone();
        drop(g);
        ui.set_time_text(t.into());
    }
}

/// The time to put in the time box ([follow_clock]), when it should change.
fn clock_time_due(by_hand: bool, day_offset: i32, arrive_by: bool, shown: &str, now: &str) -> Option<String> {
    (!by_hand && day_offset == 0 && !arrive_by && shown != now).then(|| now.to_string())
}

fn refresh_date_label(ui: &AppWindow) {
    let d = selected_date(ui);
    let offset = ui.get_day_offset();
    let when = match offset {
        0 => "today, ".to_string(),
        1 => "tomorrow, ".to_string(),
        _ => String::new(),
    };
    ui.set_date_label(format!("{when}{} {}", d.weekday_name(), d).into());
}

fn plan(ui: &AppWindow, app: &Shared) {
    follow_clock(ui, app);
    let date = selected_date(ui);
    let Some(time) = entered_time(&ui.get_time_text()) else {
        ui.set_error("Type the time as four digits, like 0830 for 08:30".into());
        return;
    };
    ui.set_error("".into());
    let from = ui.get_from_text().trim().to_string();
    let to = ui.get_to_text().trim().to_string();
    if from.is_empty() || to.is_empty() {
        let missing = match (from.is_empty(), to.is_empty()) {
            (true, true) => "Pick where you're going from and to first.",
            (true, false) => "Pick where you're going from first.",
            _ => "Pick where you're going to first.",
        };
        ui.set_error(missing.into());
        talkback_say(missing);
        return;
    }
    run_plan(ui, app, (from, to, time, date), ui.get_arrive_by(), false);
}

/// Earlier or later trains than the options on screen. Leaving after a time: later moves the
/// time to just after the top option leaves, and earlier to the latest leave time of a trip
/// getting in before the first arrival on screen. Arriving by a time: earlier moves it to
/// just before the first arrival on screen, and later to when the quickest trip leaving after
/// the last departure on screen gets in.
fn step_trains(ui: &AppWindow, app: &Shared, earlier: bool) {
    enum Step {
        At(i32),
        // These need a plan of their own, made away from the screen.
        LeaveForEarlier(Session, Day, String, String, i32),
        ArriveForLater(Session, Day, String, String, i32),
        None,
    }
    let (step, arrive_by) = {
        let mut g = app.lock().unwrap();
        let Some((from, to, asked, date)) = g.last_request.clone() else { return };
        let arrive_by = g.arrive_by;
        if g.plan_ride {
            // By bike: a quarter of an hour either way.
            let t = asked + if earlier { -900 } else { 900 };
            drop(g);
            step_to(ui, app, (t >= 0).then_some(t), arrive_by, earlier, false);
            return;
        }
        let trips: Vec<(i32, i32)> = g.views.iter().filter(|v| v.has_journey).map(|v| (v.depart_at, v.arrive_at)).collect();
        let first_arrival = trips.iter().map(|t| t.1).min();
        let last_departure = trips.iter().map(|t| t.0).max();
        // A step moves past all the trains on screen.
        let step = match (arrive_by, earlier, first_arrival, last_departure) {
            (false, false, _, Some(d)) => Step::At(d + 60),
            (false, true, Some(a), _) => Step::LeaveForEarlier(g.session.clone(), date, stop_for(&mut g, 0, &from), stop_for(&mut g, 1, &to), a),
            (true, true, Some(a), _) => Step::At(a - 60),
            (true, false, _, Some(d)) => Step::ArriveForLater(g.session.clone(), date, stop_for(&mut g, 0, &from), stop_for(&mut g, 1, &to), d + 60),
            _ => Step::None,
        };
        (step, arrive_by)
    };
    let found = match step {
        Step::At(t) => Some(t),
        Step::None => None,
        slow => {
            ui.set_error("".into());
            ui.set_result_note(if earlier { "Finding earlier trains…" } else { "Finding later trains…" }.into());
            let weak = ui.as_weak();
            let a = app.clone();
            // What was on screen when asked: changed since, the answer is for another trip.
            let boxes = |ui: &AppWindow| (ui.get_from_text(), ui.get_to_text(), ui.get_time_text(), ui.get_day_offset(), ui.get_arrive_by());
            let asked_of = app.lock().unwrap().plan_generation;
            let (from, to, time, day, by) = boxes(ui);
            let asked_with = (from.to_string(), to.to_string(), time.to_string(), day, by);
            std::thread::spawn(move || {
                let t = match slow {
                    Step::LeaveForEarlier(mut s, date, from, to, arrive) => s.leave_for_earlier_trains(date, &from, &to, arrive, TRAINS_SHOWN),
                    Step::ArriveForLater(mut s, date, from, to, leave) => s.arrive_for_later_trains(date, &from, &to, leave, TRAINS_SHOWN),
                    _ => None,
                };
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    let (from, to, time, day, by) = boxes(&ui);
                    if a.lock().unwrap().plan_generation == asked_of && (from.to_string(), to.to_string(), time.to_string(), day, by) == asked_with {
                        step_to(&ui, &a, t, arrive_by, earlier, true);
                    } else if a.lock().unwrap().planning.is_none() {
                        ui.set_result_note("".into());
                    }
                });
            });
            return;
        }
    };
    step_to(ui, app, found, arrive_by, earlier, false);
}

/// A time counted from a day's midnight, as days on from that day and the time of day.
fn day_and_time(t: i32) -> (i32, i32) {
    (t.div_euclid(24 * 3600), t.rem_euclid(24 * 3600))
}

/// Which day `depart_at` is on, for a trip planned for `date`, when it isn't that day:
/// "today", "tomorrow" or the day's name. A plan for tonight can find tomorrow's first train
/// and one for just after midnight, tonight's last. Empty when it leaves on the day planned.
fn other_day(date: Day, depart_at: i32, today: Day) -> String {
    let day = date.add_days(day_and_time(depart_at).0);
    match (day == date, day.0 - today.0) {
        (true, _) => String::new(),
        (false, 0) => "today".into(),
        (false, 1) => "tomorrow".into(),
        _ => day.weekday_name().to_string(),
    }
}

/// Plans again from time `t`, found by [step_trains].
fn step_to(ui: &AppWindow, app: &Shared, found: Option<i32>, arrive_by: bool, earlier: bool, slow: bool) {
    let Some(t) = found else {
        if slow {
            ui.set_result_note("".into());
        }
        ui.set_error(if earlier { "No earlier trains that day." } else { "No later trains that day." }.into());
        return;
    };
    // Past midnight either way it's another day's time.
    let (days, t) = day_and_time(t);
    if days != 0 {
        ui.set_day_offset(ui.get_day_offset() + days);
        refresh_date_label(ui);
    }
    {
        let mut g = app.lock().unwrap();
        g.time_text = clock(t);
        g.time_by_hand = true;
    }
    ui.set_time_text(clock(t).into());
    ui.set_arrive_by(arrive_by);
    plan(ui, app);
}

/// Back from the trains planned: takes the options away, leaving From, To and the time as
/// they are, and shows what's leaving near you again.
fn clear_plan(ui: &AppWindow, app: &Shared) {
    {
        let mut g = app.lock().unwrap();
        g.maps.clear();
        g.views.clear();
        g.selected = 0;
        g.plan_date = None;
        // Nothing to plan again when live info comes in.
        g.last_request = None;
        // A plan still being worked out is dropped when it lands.
        g.plan_generation += 1;
        g.planning = None;
        g.replan_wanted = false;
        g.open_trains.clear();
    }
    ui.set_selected(0);
    ui.set_expanded(-1);
    ui.set_results(ModelRc::new(VecModel::from(Vec::<OptionRow>::new())));
    ui.set_result_note("".into());
    ui.set_error("".into());
    show_selected_map(ui, app);
    show_nearby(ui, app);
}

/// Pins option `i` as the trip you're on and opens the Current tab.
fn pin(ui: &AppWindow, app: &Shared, i: i32) {
    {
        let mut g = app.lock().unwrap();
        let (Some((from, to, time, date)), Some(v)) = (g.last_request.clone(), usize::try_from(i).ok().and_then(|i| g.views.get(i)).cloned()) else {
            return;
        };
        if !v.has_journey {
            return;
        }
        // A ride's bike or scooter legs, before and after any train, kept with the pin.
        let first_other = v.legs.iter().position(|l| l.kind != "bike");
        let rides: Vec<trainplanner_core::current::PinnedRide> = v
            .legs
            .iter()
            .enumerate()
            .filter(|(_, l)| l.kind == "bike")
            .map(|(k, l)| trainplanner_core::current::PinnedRide {
                after: first_other.is_some_and(|f| k > f),
                start: l.start,
                end: l.end,
                from: l.from.clone(),
                to: l.to.clone(),
                line: l.line.clone(),
                title: l.title.clone(),
                what: l.what.clone(),
                detail: l.detail.clone(),
            })
            .collect();
        let trip = if let Some(t) = v.train_part.clone() {
            // A ride and a train (or Ride's train from a stop): the train part is found again
            // with alerts and live news like any trip, by the stops' names as Plan has them
            // and what Plan calls it, the rides kept around it.
            let on = g.session.label_for_id(&t.on_id).unwrap_or(t.on);
            let off = g.session.label_for_id(&t.off_id).unwrap_or(t.off);
            CurrentTrip {
                from: on,
                to: off,
                time: t.leaves,
                date,
                label: t.label,
                depart_at: t.leaves,
                arrive_at: t.gets_in,
                trips: v.trip_ids.clone(),
                rides,
                ride_only: false,
                ride_label: v.label.clone(),
                late_by: 0,
            }
        } else if !rides.is_empty() {
            // A ride alone: pinned as planned.
            CurrentTrip { from, to, time, date, label: v.label.clone(), depart_at: v.depart_at, arrive_at: v.arrive_at, trips: Vec::new(), rides, ride_only: true, ride_label: String::new(), late_by: 0 }
        } else {
            let (from, to) = g.last_stops.clone().unwrap_or((from, to));
            CurrentTrip { from, to, time, date, label: v.label.clone(), depart_at: v.depart_at, arrive_at: v.arrive_at, trips: v.trip_ids.clone(), rides: Vec::new(), ride_only: false, ride_label: String::new(), late_by: 0 }
        };
        log::info!("pin: {} {} at {}, same as pinned: {}", trip.date, trip.label, clock(trip.depart_at), g.current.as_ref() == Some(&trip));
        let (today, now) = local_now();
        g.keep_pin = !trip.is_current(today, now);
        g.pin_auto_open = None;
        if g.current.as_ref() != Some(&trip) {
            widget::keep_pin(&g.data_dir, Some(&trip));
            widget::refresh();
            // Ask for notifications when there's live news to give, or a get-off alert.
            widget::pin_alerts(true, live_on() || g.session.settings().get_off_minutes > 0);
            g.current = Some(trip);
            g.open_legs.retain(|(k, _)| k != PIN);
            g.pinned = Some(v);
            if g.map_pinned {
                g.fit_pending = true;
            }
        }
    }
    refresh_rows(ui, app);
    show_pin(ui, app);
    ui.set_tab(4);
}

/// Finds the pinned trip in the timetable again (after loading it, or on new live info),
/// with today's live news laid over it, on a copy of the session away from the screen, then
/// shows it on the Current tab and the map.
fn rebuild_pin(ui: &AppWindow, app: &Shared) {
    let (c, mut session, live, generation) = {
        let mut g = app.lock().unwrap();
        let Some(c) = g.current.clone() else {
            g.pinned = None;
            return;
        };
        if !g.session.has_feed() {
            return;
        }
        // Today's trip, or one under way across midnight.
        let (day, now) = local_now();
        let today = c.now_on(day, now).is_some();
        g.pin_generation += 1;
        (c, g.session.clone(), if today { recent_live(&g).cloned() } else { None }, g.pin_generation)
    };
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        // Found the same way the widget and the alerts find it, so all three follow one trip.
        let found = session.find_pinned_trip(&c, live.as_ref());
        log::info!("pinned trip found again in {} ms", started.elapsed().as_millis());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            {
                let mut g = a.lock().unwrap();
                if g.pin_generation != generation || g.current.as_ref() != Some(&c) {
                    return;
                }
                let (found, pick) = match found {
                    Some((v, p)) => (Some(v), p),
                    None => (None, None),
                };
                if pick.is_some() || found.is_some() {
                    g.pin_pick = pick;
                }
                // A pinned ride's own lines on the map are kept: the timetable has only the trains.
                let mut found = found;
                if let (Some(f), Some(old)) = (found.as_mut(), g.pinned.as_ref().and_then(|p| p.map.as_ref())) {
                    let bikes: Vec<_> = old.legs.iter().filter(|l| l.kind == MapLegKind::Bike).cloned().collect();
                    if !bikes.is_empty() {
                        match f.map.as_mut() {
                            Some(m) if !m.legs.iter().any(|l| l.kind == MapLegKind::Bike) => {
                                let mut legs = bikes;
                                legs.append(&mut m.legs);
                                m.legs = legs;
                            }
                            Some(_) => {}
                            None => f.map = Some(old.clone()),
                        }
                    }
                }
                // Its rides too: found again from the timetable it has only the trains, and
                // without them the Pinned card loses its riding screen mid-ride.
                if let (Some(f), Some(old)) = (found.as_mut(), g.pinned.as_ref()) {
                    if f.rides.is_empty() && !old.rides.is_empty() {
                        f.rides = old.rides.clone();
                    }
                }
                // Keep what was found before if the timetable no longer has it (say, a cancelled train).
                if found.is_some() || g.pinned.is_none() {
                    g.pinned = found;
                }
                // How late it now runs, kept with the pin so it stays on until it gets in.
                let told = g.pinned.as_ref().and_then(|v| {
                    v.legs.iter().rev().find(|l| l.kind != "walk" && l.kind != "bike")?.live_due?;
                    Some(v.due_arrival() - v.arrive_at)
                });
                if let Some(late) = told.filter(|&late| g.current.as_ref().is_some_and(|c| c.late_by != late)) {
                    if let Some(c) = g.current.as_mut() {
                        c.late_by = late;
                    }
                    widget::keep_pin(&g.data_dir, g.current.as_ref());
                }
            }
            show_pin(&ui, &a);
            draw_map(&ui, &a);
        });
    });
}

/// Whether option `v` of the plan on screen is the pinned trip.
fn is_pinned(g: &App, v: &OptionView) -> bool {
    match (&g.current, &g.last_request) {
        (Some(c), Some((from, to, _, date))) => {
            let same_trains = if c.trips.is_empty() || v.trip_ids.is_empty() { c.depart_at == v.depart_at } else { c.trips == v.trip_ids };
            // Pinned from Ride with a train: kept by the train part's stops, so known by
            // Ride's name for it and its trains.
            let at_stops = g.last_stops.as_ref().is_some_and(|(a, b)| &c.from == a && &c.to == b);
            let same_ends = !c.ride_label.is_empty() || (&c.from == from && &c.to == to) || at_stops;
            v.has_journey && c.date == *date && same_ends && c.shown_label() == v.label && same_trains
        }
        _ => false,
    }
}

/// The Current tab: the pinned trip with the time it leaves or gets in, stop by stop. Drops
/// the pin once the trip is well over.
fn show_pin(ui: &AppWindow, app: &Shared) {
    let (today, now) = local_now();
    let dropped = {
        let mut g = app.lock().unwrap();
        let over = !g.keep_pin && g.current.as_ref().is_some_and(|c| !c.is_current(today, now));
        if over {
            let selected_was_pinned = g.views.get(g.selected).is_some_and(|v| is_pinned(&g, v));
            g.route_hidden = hides_after_unpin(g.map_pinned, selected_was_pinned);
            g.current = None;
            g.pinned = None;
            g.open_legs.retain(|(k, _)| k != PIN);
            widget::keep_pin(&g.data_dir, None);
        }
        over.then(|| std::mem::take(&mut g.map_pinned) || g.route_hidden)
    };
    // The trip is over: take the pin off the options too, and off the map.
    if let Some(was_on_map) = dropped {
        widget::refresh();
        widget::pin_alerts(false, false);
        ui.set_map_pinned(false);
        ui.set_map_route_hidden(app.lock().unwrap().route_hidden);
        if was_on_map {
            app.lock().unwrap().fit_pending = true;
            show_selected_map(ui, app);
        }
        refresh_rows(ui, app);
    }
    let mut g = app.lock().unwrap();
    let Some(c) = g.current.clone() else {
        ui.set_has_pin(false);
        ui.set_pin_note("".into());
        return;
    };
    ui.set_pin_can_ride(g.pinned.as_ref().is_some_and(|v| !v.rides.is_empty()));
    let Some(v) = g.pinned.clone() else {
        ui.set_has_pin(false);
        ui.set_pin_note(
            if g.session.has_feed() {
                format!("Your pinned trip, {}, isn't in the timetable any more. Plan it again and pin an option that runs.", c.summary())
            } else {
                format!("Loading the timetable to show your pinned trip, {}…", c.summary())
            }
            .into(),
        );
        return;
    };
    let now_on = c.now_on(today, now);
    let leaves_on = c.leaves_on();
    let trouble = now_on.and_then(|n| trainplanner_core::widget::trouble(&v, n));
    // Open the leg you're riding, once, so its next stops show without a tap.
    if let Some(i) = now_on.and_then(|n| trainplanner_core::session::riding_leg(&v, n)) {
        if g.pin_auto_open != Some(i) {
            g.pin_auto_open = Some(i);
            g.open_legs.insert((PIN.to_string(), i));
        }
    }
    let next = match now_on {
        Some(n) => trainplanner_core::session::next_step(&v, n),
        None => trainplanner_core::session::first_board(&v),
    };
    let row = option_row(&v, String::new(), now_on, &g.open_legs, PIN, true);
    let status = match now_on {
        Some(n) if n >= v.due_arrival() => "Arrived".to_string(),
        Some(n) if n >= v.due_departure() => {
            let m = (v.due_arrival() - n + 59) / 60;
            format!("On the way, arrives in {m} min")
        }
        Some(n) => depart_in(v.due_departure(), n),
        None => String::new(),
    };
    let changes = match v.changes.as_str() {
        "0" => "no changes".to_string(),
        "1" => "1 change".to_string(),
        n => format!("{n} changes"),
    };
    let mut when: Vec<String> = Vec::new();
    // In large type in the new layouts: how long until it leaves or arrives, or its day.
    let big = match (status.is_empty(), leaves_on.0 - today.0) {
        (false, _) => status.clone(),
        (true, 0) => format!("Leaves at {}", clock(v.depart_at)),
        (true, 1) => format!("Tomorrow at {}", clock(v.depart_at)),
        (true, _) => format!("{} at {}", leaves_on.weekday_name(), clock(v.depart_at)),
    };
    ui.set_pin_status(big.into());
    if !status.is_empty() {
        when.push(status);
    }
    when.push(format!("{} → {}", clock(v.depart_at), clock(v.arrive_at)));
    when.push(format!("{} min", v.minutes));
    when.push(changes);
    let date = match leaves_on.0 - today.0 {
        0 => String::new(),
        1 => format!("Tomorrow, {} {leaves_on}", leaves_on.weekday_name()),
        _ => format!("{} {leaves_on}", leaves_on.weekday_name()),
    };
    drop(g);
    let (from, to) = c.ends();
    ui.set_pin_title(format!("{from} → {to}").into());
    ui.set_pin_when(when.join(" · ").into());
    ui.set_pin_date(date.into());
    ui.set_pin_row(row);
    ui.set_pin_next(next.into());
    ui.set_pin_note("".into());
    ui.set_has_pin(true);
    show_fix(ui, app, &c, trouble);
}

/// The warning and the best new way when the pinned trip no longer works. The new way is
/// found once for each problem, by itself, so it's ready when the app opens.
fn show_fix(ui: &AppWindow, app: &Shared, c: &CurrentTrip, trouble: Option<trainplanner_core::widget::Trouble>) {
    let Some(t) = trouble else {
        app.lock().unwrap().fix = None;
        ui.set_pin_broken("".into());
        ui.set_pin_fix("".into());
        return;
    };
    ui.set_pin_broken(t.what.clone().into());
    let mut g = app.lock().unwrap();
    // The same problem, found from about the same time: keep it. Once you're past the
    // station it's planned from, the time moves on, so look again every few minutes
    // rather than offer a train that has already left.
    if let Some(f) = g.fix.as_ref().filter(|f| f.0 == t.what && t.at < f.2 + 5 * 60) {
        ui.set_pin_fix(f.3.clone().into());
        return;
    }
    // Found on a copy of the session away from the screen, so the plan on screen and the
    // app's taps aren't held up; shown when it's ready.
    let mut session = g.session.clone();
    let (today, now) = local_now();
    let live = if c.now_on(today, now).is_some() { recent_live(&g).cloned() } else { None };
    g.fix = Some((t.what.clone(), t.from.clone(), t.at, "Finding the best new way…".to_string()));
    drop(g);
    ui.set_pin_fix("Finding the best new way…".into());
    let (date, to) = (c.date, c.to.clone());
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        session.set_live(date, live.as_ref());
        let found = session.plan(date, &t.from, &to, t.at);
        let line = match found.ok().and_then(|rows| rows.into_iter().find(|v| v.has_journey)) {
            Some(v) => format!(
                "Suggested: {} {} → {} · {}",
                t.from,
                clock(v.depart_at),
                clock(v.arrive_at),
                if v.changes == "0" { "direct".to_string() } else { format!("{} change{}", v.changes, if v.changes == "1" { "" } else { "s" }) }
            ),
            None => "No other way found today.".to_string(),
        };
        log::info!("fix for {}: {line}", t.what);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let mut g = a.lock().unwrap();
            if g.fix.as_ref().is_some_and(|f| f.0 == t.what && f.2 == t.at) {
                g.fix = Some((t.what, t.from, t.at, line.clone()));
                drop(g);
                ui.set_pin_fix(line.into());
            }
        });
    });
}

/// Plans again with the last request, on new live info, keeping the option shown.
fn replan_live(ui: &AppWindow, app: &Shared) {
    let (request, arrive_by) = {
        let g = app.lock().unwrap();
        match &g.last_request {
            Some(r) if r.3 == local_now().0 => (r.clone(), g.arrive_by),
            _ => return,
        }
    };
    run_plan(ui, app, request, arrive_by, true);
}

/// The live info kept, while it's recent enough to show as current.
fn recent_live(g: &App) -> Option<&LiveFeed> {
    g.live.as_ref().filter(|_| g.live_got.is_some_and(|t| t.elapsed() < LIVE_PLAN_FOR))
}

/// The live info to plan `date` on: today's, when it's on hand and recent.
fn live_for(g: &App, date: Day) -> Option<LiveFeed> {
    let fresh = date == local_now().0 && g.live_got.is_some_and(|t| t.elapsed() < LIVE_PLAN_FOR);
    if fresh {
        g.live.clone()
    } else {
        None
    }
}

/// What to do once a plan is on screen.
type AfterPlan = Box<dyn FnOnce(&AppWindow, &Shared) + Send>;

/// Plans on a copy of the session away from the screen, so the app keeps answering taps
/// while it works, then shows the result. A newer plan started meanwhile wins.
fn run_plan(ui: &AppWindow, app: &Shared, request: (String, String, i32, Day), arrive_by: bool, quiet: bool) {
    run_plan_then(ui, app, request, arrive_by, quiet, None);
}

fn run_plan_then(ui: &AppWindow, app: &Shared, request: (String, String, i32, Day), arrive_by: bool, quiet: bool, then: Option<AfterPlan>) {
    let (from, to, time, date) = request.clone();
    let started = std::time::Instant::now();
    let (mut session, live, generation, ride, ride_only, ends, stops) = {
        let mut g = app.lock().unwrap();
        // New live info while a trip is being planned waits for it: planning the last trip
        // again here would throw the new one away.
        if quiet && g.planning.is_some() {
            g.replan_wanted = true;
            return;
        }
        g.plan_generation += 1;
        if !quiet {
            g.planning = Some(g.plan_generation);
            g.replan_wanted = false;
        }
        let ride = rides(&g.session.settings());
        let ride_only = ride && g.session.settings().plan_mode_shown() == PlanMode::Ride;
        // A ride goes from and to the spots themselves; trains from the stops nearest them.
        let ends = [box_end(&g, 0, &from), box_end(&g, 1, &to)];
        let stops = (stop_for(&mut g, 0, &from), stop_for(&mut g, 1, &to));
        (g.session.clone(), live_for(&g, date), g.plan_generation, ride, ride_only, ends, stops)
    };
    if !quiet {
        ui.set_error("".into());
        ui.set_result_note("Planning…".into());
    }
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        // Laying the live times over the day's timetable makes a copy of it: done here too.
        session.set_live(date, live.as_ref());
        let result = if ride {
            // Ride: riding all the way only. Both: with trains where they help, too.
            session.plan_bikes(date, &ends[0], &ends[1], time, arrive_by, city()).map(|mut rows| {
                if ride_only {
                    rows.retain(|r| r.legs.iter().all(|l| l.kind == "bike" || l.kind == "walk"));
                }
                rows
            })
        } else {
            session.plan_trains(date, &stops.0, &stops.1, time, arrive_by, TRAINS_SHOWN)
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let replan = {
                let mut g = a.lock().unwrap();
                if g.plan_generation != generation {
                    return;
                }
                if result.is_ok() {
                    g.session.adopt_plan(session);
                    g.plan_ride = ride;
                    g.last_stops = Some(stops);
                }
                g.planning = None;
                std::mem::take(&mut g.replan_wanted)
            };
            show_plan(&ui, &a, request, arrive_by, quiet, started, result);
            if let Some(then) = then {
                then(&ui, &a);
            }
            if replan {
                replan_live(&ui, &a);
                apply_live(&ui, &a);
            }
        });
    });
}

/// How many of a ride plan's options ride all the way and how many take a train too, leaving
/// out a kind there's none of: "3 bike routes", "2 bike routes and 1 bike and train trip".
fn ride_counts(bike_only: usize, with_train: usize) -> String {
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let rides = format!("{bike_only} bike route{}", s(bike_only));
    let trains = format!("{with_train} bike and train trip{}", s(with_train));
    match (bike_only, with_train) {
        (_, 0) => rides,
        (0, _) => trains,
        _ => format!("{rides} and {trains}"),
    }
}

/// What TalkBack says when a plan is ready, since it lands away from where its focus is:
/// how many options and the first one's times.
fn plan_words(rows: &[OptionView], date: Day, today: Day) -> String {
    let shown: Vec<&OptionView> = rows.iter().filter(|r| r.has_journey && r.first_of_train).collect();
    let Some(first) = shown.first() else { return "No trips were found.".to_string() };
    let n = shown.len();
    let day = other_day(date, first.depart_at, today);
    format!(
        "{n} option{}. First: {}, leave {}{}, arrive {}.",
        if n == 1 { "" } else { "s" },
        access::speakable(&first.label),
        clock(first.depart_at),
        if day.is_empty() { day } else { format!(" {day}") },
        first.arrive
    )
}

/// Puts a finished plan on screen.
fn show_plan(
    ui: &AppWindow,
    app: &Shared,
    request: (String, String, i32, Day),
    arrive_by: bool,
    quiet: bool,
    started: Instant,
    result: Result<Vec<OptionView>, String>,
) {
    let (from, to, time, date) = request.clone();
    match result {
        Ok(mut rows) => {
            let live_times = {
                let mut g = app.lock().unwrap();
                let by = g.session.settings().sort_by;
                g.session.sort_plan(&mut rows, by);
                g.session.planned_live()
            };
            let firsts: Vec<&OptionView> = rows.iter().filter(|r| r.has_journey && r.first_of_train).collect();
            let trains = firsts.len();
            // "trains", "trams", "buses" or "ferries" when they're all one kind, else "trips".
            let nouns: HashSet<&str> = firsts.iter().filter_map(|r| r.legs.iter().find(|l| l.kind != "walk").map(|l| vehicle_noun(l.kind))).collect();
            let noun = if nouns.len() == 1 { *nouns.iter().next().unwrap() } else { "trip" };
            let by_bike = rows.iter().any(|r| r.legs.iter().any(|l| l.kind == "bike"));
            if by_bike {
                let bike_only = rows.iter().filter(|r| r.legs.iter().all(|l| l.kind == "bike")).count();
                ui.set_result_note(
                    format!(
                        "{}, planned in {} ms{}",
                        ride_counts(bike_only, rows.len() - bike_only),
                        started.elapsed().as_millis(),
                        if arrive_by { ". Bike and train trips are planned leaving at a time, not arriving by one." } else { "" }
                    )
                    .into(),
                );
            } else {
            ui.set_result_note(
                format!(
                    "{}{}, planned in {} ms for {} {}{}",
                    match trains {
                        0 => format!("{} option{}", rows.len(), if rows.len() == 1 { "" } else { "s" }),
                        1 => format!("1 {noun}"),
                        n => format!("Next {n} {}", plural(noun)),
                    },
                    if arrive_by { format!(" arriving by {}", clock(time)) } else { String::new() },
                    started.elapsed().as_millis(),
                    date.weekday_name(),
                    date,
                    if live_times { ", with live times" } else { "" }
                )
                .into(),
            );
            }
            if !quiet {
                talkback_say(&plan_words(&rows, date, local_now().0));
            }
            let keep = {
                let mut g = app.lock().unwrap();
                let n = rows.len();
                let keep = quiet && n == g.views.len() && g.selected < n;
                g.maps = rows
                    .iter()
                    .enumerate()
                    .map(|(i, r)| MapEntry {
                        title: r.label.clone(),
                        subtitle: format!(
                            "Option {} of {n}: leave {}, arrive {}{}",
                            i + 1,
                            clock(r.depart_at),
                            r.arrive,
                            if r.fastest { ", the fastest" } else { "" }
                        ),
                        map: r.map.clone(),
                    })
                    .collect();
                g.views = rows;
                g.plan_date = Some(date);
                g.last_request = Some(request);
                g.arrive_by = arrive_by;
                if !keep {
                    g.selected = 0;
                    g.map_pinned = false;
                    g.route_hidden = false;
                    g.fit_pending = true;
                }
                if !quiet {
                    g.open_trains.clear();
                    g.open_legs.retain(|(k, _)| k == PIN);
                    g.planned_at = Some(Instant::now());
                    // Spots aren't stops: they're not kept as the last trip or as recent stops.
                    let spot = [box_end(&g, 0, &from), box_end(&g, 1, &to)].map(|e| matches!(e, PlanEnd::Spot(..)));
                    if !spot[0] && !spot[1] {
                        let _ = std::fs::write(g.data_dir.join(LAST_TRIP_FILE), format!("{from}\t{to}"));
                    }
                    let stops: Vec<StopRef> = [(&from, spot[0]), (&to, spot[1])].into_iter().filter(|x| !x.1).map(|x| stop_of(&mut g, date, x.0)).collect();
                    g.recent = recent::push(&g.recent, &stops);
                    let _ = std::fs::write(g.data_dir.join(RECENT_FILE), recent::encode(&g.recent));
                    // Addresses and spots tapped are kept as recent places; where you are isn't.
                    for (which, text) in [(0, &from), (1, &to)] {
                        if let PlanEnd::Spot(name, at) = box_end(&g, which, text) {
                            if name != WHERE_I_AM {
                                g.recent_places = recent::push_place(&g.recent_places, recent::Place { name, at });
                            }
                        }
                    }
                    let _ = std::fs::write(g.data_dir.join(RECENT_PLACES_FILE), recent::encode_places(&g.recent_places));
                }
                keep
            };
            if !keep {
                ui.set_selected(0);
                // Every result starts folded; a tap opens one.
                ui.set_expanded(-1);
                ui.set_map_pinned(false);
                ui.set_map_route_hidden(false);
                ui.set_results(ModelRc::new(VecModel::from(Vec::<OptionRow>::new())));
            }
            apply_live(ui, app);
            show_selected_map(ui, app);
            if quiet {
                return;
            }
            let stale = {
                let g = app.lock().unwrap();
                // Another day still gets the alerts for planned works, which change slowly.
                let fresh_for = Duration::from_secs(if date == local_now().0 { 60 } else { 600 });
                live_on() && g.live_at.is_none_or(|t| t.elapsed() >= fresh_for)
            };
            if stale {
                fetch_live(ui, app);
            }
        }
        Err(e) => {
            if quiet {
                return;
            }
            talkback_say(&e);
            ui.set_error(e.into());
            ui.set_results(ModelRc::new(VecModel::from(Vec::<OptionRow>::new())));
            ui.set_result_note("".into());
            let mut g = app.lock().unwrap();
            g.maps.clear();
            g.views.clear();
            g.plan_date = None;
            // Nothing to plan again when live info comes in: it would bring the old trip back.
            g.last_request = None;
        }
    }
}

/// Puts the selected option's title, legend and (once the map has a size) drawing on screen.
fn show_selected_map(ui: &AppWindow, app: &Shared) {
    let (title, subtitle, legend, empty) = {
        let g = app.lock().unwrap();
        let pinned = match (&g.current, &g.pinned) {
            (Some(c), Some(v)) if g.map_pinned => Some(MapEntry {
                title: format!("{} → {}", c.from, c.to),
                subtitle: format!("Pinned trip: {}, arrive {}", v.label, v.arrive),
                map: v.map.clone(),
            }),
            _ => None,
        };
        // Riding with directions: the map draws that ride, so its title says that ride, not a
        // plan made since (such as the way back).
        let riding = match (&g.ride_map, &g.ride_entry) {
            (Some(m), Some((t, sub))) if ride::on() => Some(MapEntry { title: t.clone(), subtitle: sub.clone(), map: Some(m.clone()) }),
            _ => None,
        };
        let selected = if g.route_hidden { None } else { g.maps.get(g.selected) };
        match riding.as_ref().or(pinned.as_ref()).or(selected) {
            Some(e) => match &e.map {
                Some(m) => (e.title.clone(), e.subtitle.clone(), legend_rows(m, g.session.settings().vehicle.noun()), m.is_empty()),
                None => (e.title.clone(), e.subtitle.clone(), Vec::new(), true),
            },
            None => (String::new(), String::new(), Vec::new(), true),
        }
    };
    let can_ride = {
        let g = app.lock().unwrap();
        if g.map_pinned {
            g.pinned.as_ref().is_some_and(|v| !v.rides.is_empty())
        } else {
            !g.route_hidden && g.views.get(g.selected).is_some_and(|v| !v.rides.is_empty())
        }
    };
    ui.set_ride_can_start(can_ride);
    ui.set_map_title(title.into());
    ui.set_map_subtitle(subtitle.into());
    ui.set_map_legend(ModelRc::new(VecModel::from(legend)));
    ui.set_map_empty(empty);
    draw_map(ui, app);
}

/// What Navigate says on the map while location isn't allowed; it goes once it is.
const ALLOW_LOCATION_NOTE: &str = "Allow location, then tap Navigate again.";

/// Navigate on the map: the riding screen and spoken directions for the bike or scooter
/// option shown, and ending them (ride.rs).
fn wire_ride(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_ride_start(move || {
        let ui = weak.unwrap();
        let (v, pinned) = {
            let g = a.lock().unwrap();
            if g.map_pinned { (g.pinned.clone(), true) } else { (g.views.get(g.selected).cloned(), false) }
        };
        if let Some(v) = v {
            a.lock().unwrap().ride_from_pin = pinned;
            start_ride(&ui, &a, &v);
        }
    });
    // The Pinned tab's Navigate: the pinned trip's map, and its riding screen at once.
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_pin_navigate(move || {
        let ui = weak.unwrap();
        if ui.get_ride_on() {
            ui.set_tab(1);
            ui.set_nav_open(true);
            nav_changed(&ui, &a);
            return;
        }
        let v = {
            let mut g = a.lock().unwrap();
            let Some(v) = g.pinned.clone() else { return };
            g.map_pinned = true;
            g.route_hidden = false;
            g.fit_pending = true;
            v
        };
        ui.set_map_pinned(true);
        ui.set_map_route_hidden(false);
        show_selected_map(&ui, &a);
        ui.set_tab(1);
        a.lock().unwrap().ride_from_pin = true;
        start_ride(&ui, &a, &v);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_ride_stop(move || {
        ride::stop();
        let ui = weak.unwrap();
        {
            let mut g = a.lock().unwrap();
            g.ride_from_pin = false;
            g.ride_map = None;
            g.ride_entry = None;
            g.ride_times = None;
        }
        // Back to the whole map: no stops list or note left from before the ride.
        show_finds(&ui, &a, Vec::new());
        ui.set_map_note("".into());
        ui.set_nav_open(false);
        show_selected_map(&ui, &a);
        nav_changed(&ui, &a);
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_nav_changed(move || nav_changed(&weak.unwrap(), &a));
}

/// Starts the riding screen and spoken directions for option `v`, whose route the map then
/// shows while you ride.
fn start_ride(ui: &AppWindow, a: &Shared, v: &OptionView) {
    {
        let (streets, rides, max_ride, train) = {
            let g = a.lock().unwrap();
            let s = g.session.settings();
            let v = Some(v);
            // The train part of a ride and train trip, for the riding screen.
            let train = v
                .and_then(|v| v.legs.iter().find(|l| l.kind != "bike" && l.kind != "walk"))
                .map(|l| {
                    let mut t = format!("{} from {} at {}", l.line, l.from, clock(l.start));
                    if !l.platform.is_empty() {
                        t += &format!(", platform {}", l.platform);
                    }
                    t
                })
                .unwrap_or_default();
            (g.session.streets(), v.map(|v| v.rides.clone()).unwrap_or_default(), (s.max_ride_km > 0).then_some(s.max_ride_km as f64 * 1000.0), train)
        };
        let Some(streets) = streets else {
            ui.set_map_note("Navigating needs the street map: Settings > Map, Download walking map.".into());
            return;
        };
        if location::permission() != location::Permission::Granted {
            location::start();
            ui.set_map_note(ALLOW_LOCATION_NOTE.into());
            return;
        }
        // Turn by turn needs the GPS, which "Approximate" location doesn't give.
        #[cfg(target_os = "android")]
        if widget::call_static_string("au.trainplanner.rust.Locator", "precise").is_ok_and(|p| p == "no") {
            if let Err(e) = widget::call_static("au.trainplanner.rust.Locator", "askPrecise", None) {
                log::warn!("location: {e}");
            }
            ui.set_map_note("Spoken directions need precise location. Allow it (or turn it on in Android's settings for this app), then tap again.".into());
            return;
        }
        match ride::start(streets, rides, max_ride, train) {
            Ok(banner) => {
                {
                    let mut g = a.lock().unwrap();
                    g.ride_map = v.map.clone();
                    g.ride_entry = Some((v.label.clone(), format!("Riding now: arrive {}", v.arrive)));
                    let with_train = v.legs.iter().any(|l| l.kind != "bike" && l.kind != "walk");
                    g.ride_times = with_train.then(|| (v.legs.iter().filter(|l| l.kind == "bike").map(|l| l.end).collect(), v.arrive_at));
                }
                // The map's search lines and notes go: the riding screen has the whole screen,
                // and the map is whole again once directions end.
                show_finds(ui, a, Vec::new());
                ui.set_map_note("".into());
                ui.set_ride_on(true);
                ui.set_ride_banner(banner.into());
                ride::set_muted(ui.get_nav_muted());
                ui.set_nav_follow(true);
                ui.set_nav_free(false);
                ui.set_nav_open(true);
                location::follow(true);
                nav_changed(ui, a);
            }
            Err(e) => ui.set_map_note(e.into()),
        }
    }
}

/// The riding screen opened, closed or a button on it tapped: speech, the screen staying on,
/// and the map following or showing the whole route.
fn nav_changed(ui: &AppWindow, app: &Shared) {
    ride::set_muted(ui.get_nav_muted());
    let keep_on = ui.get_nav_open() && ui.get_ride_on() && ui.get_nav_screen_on();
    if let Err(e) = widget::call_static_string_arg("au.trainplanner.rust.SystemBars", "keepOn", if keep_on { "1" } else { "0" }) {
        log::warn!("keep screen on: {e}");
    }
    {
        let mut g = app.lock().unwrap();
        if (!ui.get_nav_open() || !ui.get_nav_follow()) && !ui.get_nav_free() {
            // The whole route, on the ordinary map or the riding screen's overview.
            g.fit_pending = true;
        }
    }
    nav_tick(ui, app);
    draw_map(ui, app);
}

/// Each second while the riding screen is open: what it shows, and the map kept on you.
fn nav_tick(ui: &AppWindow, app: &Shared) {
    if !ui.get_nav_open() || !ui.get_ride_on() {
        return;
    }
    let sc = ride::screen();
    let (_, now) = local_now();
    let dist = |m: f64| if m >= 950.0 { format!("{:.1} km", m / 1000.0) } else { format!("{} m", ((m / 10.0).round() * 10.0) as i64) };
    match &sc.view {
        Some(v) => {
            ui.set_nav_turn(if v.walk { 9 } else { v.turn.map_or(8, |t| t.code()) });
            ui.set_nav_cross(v.cross);
            ui.set_nav_dist(dist(v.to_next_m).into());
            ui.set_nav_text(v.text.clone().into());
            ui.set_nav_street(v.street.clone().into());
            ui.set_nav_left(dist(v.left_m).into());
            ui.set_nav_heading(v.heading as f32);
            let s = app.lock().unwrap().session.settings();
            ui.set_nav_range(if sc.motor && s.max_ride_km > 0 { dist(v.range_left_m).into() } else { "".into() });
        }
        None => {
            ui.set_nav_turn(0);
            ui.set_nav_dist("".into());
            ui.set_nav_text("".into());
            ui.set_nav_left("".into());
            ui.set_nav_range("".into());
        }
    }
    ui.set_nav_speed(sc.speed.map(|v| format!("{:.0} km/h", v * 3.6)).unwrap_or_default().into());
    // The whole trip's arrival: on a ride to a train, when the trip gets in, later by as much
    // as this ride runs late.
    let times = app.lock().unwrap().ride_times.clone();
    let eta = sc.seconds_left.map(|t| now + t.round() as i32).map(|done| match &times {
        Some((ends, arrive)) if sc.part + 1 < sc.parts => arrive + (done - ends.get(sc.part).copied().unwrap_or(done)).max(0),
        _ => done,
    });
    let eta = if sc.waiting { times.as_ref().map(|t| t.1) } else { eta };
    ui.set_nav_eta(eta.map(clock).unwrap_or_default().into());
    let info = if sc.rerouting {
        "Off the route: finding a new way…".to_string()
    } else if sc.waiting {
        if sc.train.is_empty() { "On the train: directions go on near the station you get off at.".to_string() } else { format!("{}. Directions go on near the station you get off at.", sc.train) }
    } else if !sc.train.is_empty() {
        format!("Then: {}", sc.train)
    } else {
        String::new()
    };
    ui.set_nav_info(info.into());
    // Darker from evening to early morning.
    ui.set_nav_night(!(6 * 3600..20 * 3600 + 1800).contains(&(now % 86400)));
    // Following you, unless the map was moved by hand (then left where it was put).
    if ui.get_nav_follow() && !ui.get_nav_free() {
        if let Some(v) = &sc.view {
            let mut g = app.lock().unwrap();
            // About 1.2 m a pixel, closer at walking pace.
            let mpp = if sc.speed.is_some_and(|v| v < 2.0) { 0.9 } else { 1.3 };
            g.view.centre_on(v.at, mpp);
            g.fit_pending = false;
        }
        draw_map(ui, app);
    }
}

/// Each second: the next thing to do on screen while directions are on (and on iPhone, the
/// ride followed from the map's location).
fn ride_tick(ui: &AppWindow, app: &Shared) {
    #[cfg(target_os = "ios")]
    ride::tick();
    let on = ride::on();
    if on {
        ui.set_ride_banner(ride::banner().into());
    }
    if ui.get_ride_on() != on {
        ui.set_ride_on(on);
        if !on {
            // Arrived, or stopped from the notification: the riding screen goes too.
            ui.set_nav_open(false);
            nav_changed(ui, app);
        }
    }
    nav_tick(ui, app);
}

/// The map's key; `ridden` names what bike routes are ridden on ("Bike", "Scooter").
fn legend_rows(m: &JourneyMap, ridden: &str) -> Vec<LegendRow> {
    let mut seen: HashSet<String> = HashSet::new();
    m.legs
        .iter()
        // A bike route comes in many pieces: each kind once.
        .filter(|l| seen.insert(format!("{:?}{:?}{}", l.kind, l.line, l.color)))
        .map(|l| LegendRow {
            color: slint::Color::from_argb_encoded(l.color),
            text: match l.kind {
                MapLegKind::Walk => match l.line.as_deref() {
                    Some(what) => format!("{what} (dashed)").into(),
                    None => "Walk (dashed)".into(),
                },
                MapLegKind::Bike => format!("{ridden}: {}", l.line.as_deref().unwrap_or("ride").to_lowercase()).into(),
                MapLegKind::Bus => {
                    let line = l.line.as_deref().unwrap_or("bus");
                    format!("Replacement bus: {} (orange, dashed)", line.strip_suffix(" replacement bus").unwrap_or(line)).into()
                }
                MapLegKind::Train => format!("{} train", l.line.as_deref().unwrap_or("")).into(),
                MapLegKind::Tram | MapLegKind::RouteBus | MapLegKind::Ferry => l.line.clone().unwrap_or_default().into(),
            },
        })
        .collect()
}

/// The route on the Map tab: the pinned trip's, or the selected option's.
fn shown_map(g: &App) -> Option<JourneyMap> {
    // Riding with directions: that ride's route.
    if g.ride_map.is_some() && ride::on() {
        return g.ride_map.clone();
    }
    match route_on_map(g.map_pinned, g.route_hidden) {
        RouteOnMap::Pinned => g.pinned.as_ref().and_then(|v| v.map.clone()),
        RouteOnMap::Selected => g.maps.get(g.selected).and_then(|e| e.map.clone()),
        RouteOnMap::Nothing => None,
    }
}

#[derive(Debug, PartialEq)]
enum RouteOnMap {
    Pinned,
    Selected,
    Nothing,
}

/// Which trip the map shows: the pinned one when it was opened on the map, else the
/// selected option, unless that was just unpinned.
fn route_on_map(map_pinned: bool, route_hidden: bool) -> RouteOnMap {
    if map_pinned {
        RouteOnMap::Pinned
    } else if route_hidden {
        RouteOnMap::Nothing
    } else {
        RouteOnMap::Selected
    }
}

/// Whether unpinning leaves the map without a trip: when the map showed the pinned trip, or
/// the option it falls back to is that same trip. Otherwise it keeps showing the option.
fn hides_after_unpin(map_was_pinned: bool, selected_was_pinned: bool) -> bool {
    map_was_pinned || selected_was_pinned
}

/// Whether the timetable message `shown` on screen should go: it's the last failed load's
/// (`load_error`) and a load has worked since (`loaded`), or it said the timetable was
/// already being updated and nothing is writing it any more. Other messages (a plan's)
/// stay.
fn timetable_error_done(shown: &str, load_error: Option<&str>, loaded: bool, writing: bool) -> bool {
    let Some(e) = load_error.filter(|e| !shown.is_empty() && *e == shown) else { return false };
    loaded || (e == update::ALREADY_UPDATING && !writing)
}

#[cfg(test)]
mod dot_tests {
    use super::dot_rows;
    use trainplanner_core::gtfs::Mode;
    use trainplanner_core::map::{LatLon, View};
    use trainplanner_core::stops::{StopIndex, StopPoint};

    #[test]
    fn stop_dots_follow_the_map_buttons() {
        let stop = |name: &str, lat: f64, lon: f64, mode: Mode| StopPoint {
            id: name.into(),
            name: name.into(),
            area: String::new(),
            at: LatLon::new(lat, lon),
            mode,
        };
        let ix = StopIndex::new(vec![
            stop("Flinders Street", -37.8183, 144.9671, Mode::Train),
            stop("13-Federation Square/Swanston St", -37.8173, 144.9675, Mode::Tram),
        ]);
        let mut view = View::new(400.0, 600.0);
        view.centre_on(LatLon::new(-37.8180, 144.9665), 3.0);
        let modes = |shown: [bool; 4], picked: Option<u32>| {
            let mut m: Vec<i32> = dot_rows(Some(&ix), &view, shown, picked, &[], None).iter().map(|d| d.mode).collect();
            m.sort();
            m
        };
        assert_eq!(modes([true; 4], None), vec![0, 1]);
        // Trains off: the station's dot goes, as its line does.
        assert_eq!(modes([false, true, true, true], None), vec![1]);
        assert_eq!(modes([false; 4], None), Vec::<i32>::new());
        // A tapped stop shows whatever its kind.
        assert_eq!(modes([false; 4], Some(0)), vec![0]);
    }
}

#[cfg(test)]
mod ride_count_tests {
    use super::ride_counts;

    #[test]
    fn a_kind_there_is_none_of_is_left_out() {
        assert_eq!(ride_counts(3, 0), "3 bike routes");
        assert_eq!(ride_counts(1, 0), "1 bike route");
        assert_eq!(ride_counts(0, 2), "2 bike and train trips");
        assert_eq!(ride_counts(2, 1), "2 bike routes and 1 bike and train trip");
    }
}

#[cfg(test)]
mod clock_time_tests {
    use super::clock_time_due;

    #[test]
    fn leave_after_follows_the_clock_until_a_time_is_set() {
        // Opened at 08:00, now 08:30: the box moves on.
        assert_eq!(clock_time_due(false, 0, false, "08:00", "08:30").as_deref(), Some("08:30"));
        assert_eq!(clock_time_due(false, 0, false, "08:30", "08:30"), None);
        // A time typed or picked stays, and so does one for another day or arriving by.
        assert_eq!(clock_time_due(true, 0, false, "07:45", "08:30"), None);
        assert_eq!(clock_time_due(false, 1, false, "08:00", "08:30"), None);
        assert_eq!(clock_time_due(false, 0, true, "08:00", "08:30"), None);
    }
}

#[cfg(test)]
mod timetable_error_tests {
    use super::*;

    #[test]
    fn already_being_updated_goes_once_the_update_is_over() {
        let busy = update::ALREADY_UPDATING;
        // Still being written: it stays.
        assert!(!timetable_error_done(busy, Some(busy), false, true));
        // The job finished and the new timetable loaded: it goes.
        assert!(timetable_error_done(busy, Some(busy), true, false));
        // The job finished without a new timetable (it failed): it goes too.
        assert!(timetable_error_done(busy, Some(busy), false, false));
        // Another failed download stays until a load works.
        let other = "Download failed: no network";
        assert!(!timetable_error_done(other, Some(other), false, false));
        assert!(timetable_error_done(other, Some(other), true, false));
        // A plan's message is never the timetable's to clear.
        assert!(!timetable_error_done("No later trains that day.", Some(busy), true, false));
        assert!(!timetable_error_done("", Some(busy), true, false));
        assert!(!timetable_error_done(busy, None, true, false));
    }
}

#[cfg(test)]
mod unpin_tests {
    use super::*;

    #[test]
    fn an_unpinned_trip_leaves_the_map() {
        // Pinned trip open on the map, then unpinned: nothing, not the same trip as an option.
        assert!(hides_after_unpin(true, false));
        assert!(hides_after_unpin(true, true));
        // The map showed the option that was pinned: it goes too.
        assert!(hides_after_unpin(false, true));
        // Another option on the map stays.
        assert!(!hides_after_unpin(false, false));
        assert_eq!(route_on_map(false, true), RouteOnMap::Nothing);
        assert_eq!(route_on_map(false, false), RouteOnMap::Selected);
        assert_eq!(route_on_map(true, true), RouteOnMap::Pinned);
    }
}

/// The street map, the network in grey, every stop at this zoom, the journey (if one is
/// shown) in its line colours, and station markers on top.
/// Fits the map to the network map's kind, when one shows. False with the street map.
fn fit_network(g: &mut App) -> bool {
    let Some(mode) = g.network else { return false };
    let bounds = g.route_maps.as_ref().and_then(|v| v.iter().find(|m| m.mode() == mode).and_then(LineMap::bounds));
    if let Some(b) = bounds {
        let pad = 12.0;
        g.view.fit(b, pad);
    }
    g.fit_pending = false;
    true
}

fn draw_map(ui: &AppWindow, app: &Shared) {
    let mut g = app.lock().unwrap();
    if g.view.width <= 0.0 || g.view.height <= 0.0 {
        return;
    }
    // The network map shows on the Map tab only: the riding screen and Map First's map over
    // the Trip tab keep the street map.
    let net_view = g.network.filter(|_| ui.get_tab() == 1 && !ui.get_nav_open());
    let map = if net_view.is_some() { None } else { shown_map(&g) };
    if let Some((p, mpp)) = g.centre_pending.take() {
        g.view.centre_on(p, mpp);
        g.fit_pending = false;
    } else if g.fit_pending {
        if let Some(b) = map.as_ref().and_then(JourneyMap::bounds) {
            // Room at the sides for the station names next to the end markers.
            let pad = (g.view.width / 5.0).clamp(36.0, 90.0);
            g.view.fit(b, pad);
        }
        g.fit_pending = false;
    }
    let view = g.view;
    let track: Option<Arc<TrackShapes>> = g.session.track();
    let (today, now) = local_now();
    let pick = match (&g.live, &map) {
        _ if net_view.is_some() => None,
        (Some(_), Some(_)) if g.plan_date == Some(today) && !g.map_pinned => g.session.train_pick(g.selected),
        // The pinned trip's trains, picked when it was last found.
        (Some(_), Some(_)) if g.map_pinned && g.current.as_ref().is_some_and(|c| c.date == today) => g.pin_pick.clone(),
        _ => None,
    };
    let (mut trains, seen) = match (&pick, &g.live) {
        (Some(p), Some(feed)) => (p.live(feed), p.own_seen_at(feed)),
        _ => (Vec::new(), None),
    };
    // Each train glides from where it's drawn to its newest position.
    let glide_now = g.motion_clock.elapsed().as_secs_f64();
    g.motion.update(trains.iter().map(|t| (t.trip_id.as_str(), LatLon::new(t.lat, t.lon))), glide_now);
    if g.picked_train.as_ref().is_some_and(|id| !trains.iter().any(|t| &t.trip_id == id)) {
        g.picked_train = None;
        g.train_info = None;
        ui.set_train_title("".into());
    }
    if g.follow.as_ref().is_some_and(|id| !trains.iter().any(|t| &t.trip_id == id)) {
        g.follow = None;
    }
    g.my_train = pick.as_ref().and_then(|p| p.current(&trains, now)).map(|t| t.trip_id.clone());
    let live_note = if trains.is_empty() {
        String::new()
    } else {
        // How old your train's position is: the feed only says where it was then.
        let age = seen.map(|s| (update::now_unix() - s as i64).max(0));
        let at = g.positions_got.or(g.live_got).map(|t| now - t.elapsed().as_secs() as i32).unwrap_or(now);
        let own = trains.iter().any(|t| t.own);
        format!(
            "Live at {}: {}grey ones are others on these lines. Triangles are trains, squares trams, pentagons buses, pointing the way they go. Tap one for its stops.",
            clock(at.max(0)),
            match age {
                Some(a) if a >= 20 => format!("blue is where your train was {} ago, ", if a < 120 { format!("{a} s") } else { format!("{} min", a / 60) }),
                _ if own => "blue is your train, ".to_string(),
                _ => String::new(),
            }
        )
    };
    let extras = map_extras(&g);
    let stops = g.stops.clone();
    let picked = g.picked;
    // With no trip on the map, the walk to the stop tapped.
    let walk_only = match (&map, &g.walk_to_stop) {
        (None, Some((stop, points))) if Some(*stop) == picked && net_view.is_none() => Some(JourneyMap {
            legs: vec![trainplanner_core::map::MapLeg {
                kind: MapLegKind::Walk,
                line: None,
                color: trainplanner_core::map::WALK_COLOR,
                points: points.clone(),
            }],
            stops: Vec::new(),
        }),
        _ => None,
    };
    let route_maps = g.route_maps.clone();
    let settings = g.session.settings();
    // The tapped stop's lines (and a second stop's, once one is tapped on them).
    let (highlight, on_lines) = match picked {
        Some(p) => stop_group(&g, p),
        None => (Vec::new(), Vec::new()),
    };
    let pair = pair_of(&g);
    let highlight = match (pair, &stops) {
        (Some((_, q)), Some(ix)) => shared_routes(&g, &highlight, &ix.get(q).id),
        _ => highlight,
    };
    let second = pair.map(|p| p.1);
    let street = g.session.settings().street_map;
    let me = g.me.map(|p| (p, g.me_acc));
    // The Bikes button shows only when the street map has a bike layer.
    let street_map = g.session.streets();
    ui.set_map_has_bikes(street_map.as_ref().is_some_and(|m| m.bikes().is_some()));
    let bike_map = street_map.filter(|_| settings.map_bikes && net_view.is_none());
    drop(g);
    set_me(ui, me, &view);
    ui.set_map_live(live_note.into());
    let shown = |m: Mode| match m {
        Mode::Train => settings.map_trains,
        Mode::Tram => settings.map_trams,
        Mode::Bus => settings.map_buses,
        Mode::Ferry => settings.map_ferries,
    };
    // The faint grey railway stays under a journey. Otherwise the blue train lines take its
    // place, and the Trains button hides both (a timetable saved before train lines were
    // kept still shows the grey).
    let have_train_lines = route_maps.as_ref().is_some_and(|v| v.iter().any(|m| m.mode() == Mode::Train && !m.is_empty()));
    let grey = if net_view.is_some() {
        None
    } else if map.is_some() || (shown(Mode::Train) && !have_train_lines) {
        track.as_deref()
    } else {
        None
    };
    let (network, lines, markers) = render(map.as_ref().or(walk_only.as_ref()), &extras, grey, &view);
    // Other trains under yours.
    trains.sort_by_key(|t| t.own);
    ui.set_map_has_train(trains.iter().any(|t| t.own));
    {
        let mut g = app.lock().unwrap();
        g.drawn = Some(view);
        g.drawn_trains = trains;
        show_vehicles(ui, &g, &view);
    }
    // Me shows before the first position comes (just after a restart, say): tapping it finds
    // where you are and centres there.
    ui.set_map_has_me(true);
    ui.set_map_vb_w(0.0);
    ui.set_map_network(network.into());
    ui.set_map_lines(ModelRc::new(VecModel::from(lines)));
    let mut route_rows: Vec<MapLine> = bike_layer(bike_map.as_deref(), &view);
    route_rows.extend(route_maps
        .iter()
        .flat_map(|v| v.iter())
        .enumerate()
        .flat_map(|(k, m)| {
            let picked_routes = highlight.get(k).cloned().unwrap_or_default();
            if let Some(n) = net_view {
                // The network map: its kind's routes in their colours, faded under a tapped
                // stop's routes; a tapped stop's other kinds of line over them.
                let mut out = if m.mode() == n { m.network_paths(&view, !picked_routes.is_empty()) } else { Vec::new() };
                out.extend(m.paths(&view, LineStyle::TappedStop, &picked_routes));
                return out;
            }
            // A tapped stop's lines show even when their kind is hidden.
            let style = if shown(m.mode()) { settings.line_style } else { LineStyle::TappedStop };
            m.paths(&view, style, &picked_routes)
        })
        .map(|p| MapLine { path: p.path.into(), color: slint::Color::from_argb_encoded(p.color), width: p.width as f32 }));
    ui.set_map_routes(ModelRc::new(VecModel::from(route_rows)));
    ui.set_map_markers(ModelRc::new(VecModel::from(markers)));
    let kinds = match net_view {
        Some(n) => [n == Mode::Train, n == Mode::Tram, n == Mode::Bus, n == Mode::Ferry],
        None => kinds_shown(&settings),
    };
    ui.set_map_dots(ModelRc::new(VecModel::from(dot_rows(stops.as_deref(), &view, kinds, picked, &on_lines, second))));
    ui.set_map_scale(scale_text(&view).into());
    ui.set_map_credit(if street { tiles::ATTRIBUTION } else { "" }.into());
    show_tiles(ui, app, true);
}

/// Bike paths are drawn once zoomed in as far as bus lines show: further out there are too
/// many to draw quickly.
const BIKE_LAYER_MAX_MPP: f64 = trainplanner_core::stops::BUS_STOPS_BELOW_M_PER_PX;
/// The street grid's cells (about 220 m) the layer looks through at most.
const BIKE_LAYER_MAX_CELLS: usize = 2500;
/// The Bikes layer's colour: a green that reads over the street map's tiles.
const BIKE_LAYER_COLOR: u32 = 0xC02E_7D32;

/// The Bikes layer: the bike paths in view as one line, under the train, tram and bus lines.
fn bike_layer(streets: Option<&trainplanner_core::streets::Streets>, view: &View) -> Vec<MapLine> {
    let Some(streets) = streets else { return Vec::new() };
    if view.metres_per_pixel() > BIKE_LAYER_MAX_MPP {
        return Vec::new();
    }
    // A little past the screen's edges, so a small drag doesn't show a gap.
    let margin = 40.0;
    let south_west = view.unproject(-margin, view.height + margin);
    let north_east = view.unproject(view.width + margin, -margin);
    let Some(paths) = streets.bike_paths_in(south_west, north_east, BIKE_LAYER_MAX_CELLS) else { return Vec::new() };
    let mut d = String::new();
    for points in &paths {
        d += &view.path_within(points, margin, 1.5);
    }
    if d.trim().is_empty() {
        return Vec::new();
    }
    vec![MapLine { path: d.into(), color: slint::Color::from_argb_encoded(BIKE_LAYER_COLOR), width: 2.5 }]
}

/// Markers that aren't part of a journey: you, a place found by the search, and the name of
/// the stop tapped. (position, name, role as in app.slint).
fn map_extras(g: &App) -> Vec<(LatLon, String, i32)> {
    let mut out = Vec::new();
    if let (Some(i), Some(stops)) = (g.picked, &g.stops) {
        if (i as usize) < stops.len() {
            let s = stops.get(i);
            out.push((s.at, s.name.clone(), 8));
        }
    }
    if let Some((p, name)) = &g.place {
        out.push((*p, name.clone(), 7));
    }
    if let Some(p) = g.me {
        out.push((p, "You".to_string(), 6));
    }
    out
}

thread_local! {
    /// Draws the map again, sharp and filled in to the edges, once it has been still for a
    /// moment after a drag, a pinch or a followed train's move.
    static SETTLE: slint::Timer = slint::Timer::default();
    /// Street map tiles read from their files, kept while they're likely to be drawn again.
    static TILE_IMAGES: std::cell::RefCell<std::collections::HashMap<TileKey, slint::Image>> = Default::default();
}

fn tile_image(store: &TileStore, key: TileKey) -> Option<slint::Image> {
    if let Some(i) = TILE_IMAGES.with(|c| c.borrow().get(&key).cloned()) {
        return Some(i);
    }
    if !store.has(key) {
        return None;
    }
    let img = slint::Image::load_from_path(&store.path(key)).ok()?;
    TILE_IMAGES.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 300 {
            c.clear();
        }
        c.insert(key, img.clone());
    });
    Some(img)
}

/// The street map tiles for the view: each tile from its file, or while it's being fetched,
/// the matching part of a bigger tile already saved. With `fetch`, the missing and
/// week-old tiles are asked for.
fn tile_rows(store: &TileStore, view: &View, fetch: bool) -> Vec<MapTile> {
    let z = tiles::zoom_for(view);
    let places = tiles::tiles_for(view, z, 0.0);
    let mut rows = Vec::new();
    for p in &places {
        let found = tile_image(store, p.key).map(|i| (i, 0.0, 0.0, 256.0)).or_else(|| {
            (1..=5).find_map(|d| {
                let (k, ox, oy, size) = p.key.ancestor(d)?;
                tile_image(store, k).map(|i| (i, ox, oy, size))
            })
        });
        if let Some((image, cx, cy, cs)) = found {
            // A hair larger, so no seam shows between neighbours.
            rows.push(MapTile {
                image,
                x: p.x as f32,
                y: p.y as f32,
                w: (p.w + 0.6) as f32,
                h: (p.h + 0.6) as f32,
                cx: cx as i32,
                cy: cy as i32,
                cs: cs as i32,
            });
        }
    }
    if fetch {
        store.want(&places.iter().map(|p| p.key).collect::<Vec<_>>());
    }
    rows
}

/// Puts the street map under the map (or takes it away when it's off in Settings).
fn show_tiles(ui: &AppWindow, app: &Shared, fetch: bool) {
    let (store, view, on) = {
        let g = app.lock().unwrap();
        (g.tiles.clone(), g.view, g.session.settings().street_map)
    };
    let rows = match store {
        Some(store) if on && view.width > 0.0 && view.height > 0.0 => tile_rows(&store, &view, fetch),
        _ => Vec::new(),
    };
    ui.set_map_tiles(ModelRc::new(VecModel::from(rows)));
}

/// Which kinds of stop the map's buttons show: trains, trams, buses, ferries.
fn kinds_shown(s: &Settings) -> [bool; 4] {
    [s.map_trains, s.map_trams, s.map_buses, s.map_ferries]
}

/// The stops to draw at this zoom, the tapped one on top: only the kinds `shown` (in the
/// order of [MapDot]'s mode), like the lines.
/// `on_lines` are the stops on a tapped stop's lines, drawn at any zoom (and whatever their
/// kind, as its lines are) so the next tap can find them, and `second` a second stop tapped
/// on them.
fn dot_rows(stops: Option<&StopIndex>, view: &View, shown: [bool; 4], picked: Option<u32>, on_lines: &[u32], second: Option<u32>) -> Vec<MapDot> {
    let Some(stops) = stops else { return Vec::new() };
    let mode = |m: Mode| match m {
        Mode::Train => 0,
        Mode::Tram => 1,
        Mode::Bus => 2,
        Mode::Ferry => 3,
    };
    let mut rows: Vec<MapDot> = stops
        .on_screen(view, 20.0)
        .into_iter()
        .rev() // buses under trams under trains
        .filter(|&(i, _, _)| Some(i) != picked && Some(i) != second && shown[mode(stops.get(i).mode) as usize])
        .map(|(i, x, y)| MapDot { x: x as f32, y: y as f32, mode: mode(stops.get(i).mode), picked: false })
        .collect();
    let drawn: std::collections::HashSet<u32> = stops.on_screen(view, 20.0).into_iter().map(|d| d.0).collect();
    for &i in on_lines {
        if (i as usize) >= stops.len() || drawn.contains(&i) || Some(i) == picked || Some(i) == second {
            continue;
        }
        let s = stops.get(i);
        let (x, y) = view.project(s.at);
        if x >= -20.0 && y >= -20.0 && x <= view.width + 20.0 && y <= view.height + 20.0 {
            rows.push(MapDot { x: x as f32, y: y as f32, mode: mode(s.mode), picked: false });
        }
    }
    for i in [picked, second].into_iter().flatten().filter(|&i| (i as usize) < stops.len()) {
        let s = stops.get(i);
        let (x, y) = view.project(s.at);
        rows.push(MapDot { x: x as f32, y: y as f32, mode: mode(s.mode), picked: true });
    }
    rows
}

/// Where each live train is drawn at `now` on the glide clock.
fn train_spots(g: &App, now: f64) -> Vec<(&LiveTrain, LatLon)> {
    g.drawn_trains.iter().filter_map(|t| g.motion.at(&t.trip_id, now).map(|at| (t, at))).collect()
}

/// The live train under the point (x, y) on the map, within `reach` pixels.
fn train_at(g: &App, x: f64, y: f64, reach: f64) -> Option<String> {
    let now = g.motion_clock.elapsed().as_secs_f64();
    train_spots(g, now)
        .into_iter()
        .map(|(t, at)| {
            let (tx, ty) = g.view.project(at);
            (t, (tx - x).hypot(ty - y))
        })
        .filter(|(_, d)| *d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(t, _)| t.trip_id.clone())
}

/// Live trains as shapes on the map (yours on top): a triangle for a train, a square for a
/// tram, a pentagon for a bus and a boat for a ferry, each pointing the way it's going.
fn show_vehicles(ui: &AppWindow, g: &App, view: &View) {
    let now = g.motion_clock.elapsed().as_secs_f64();
    let rows: Vec<MapVehicle> = train_spots(g, now)
        .into_iter()
        .filter_map(|(t, at)| {
            let (x, y) = view.project(at);
            if x < -30.0 || y < -30.0 || x > view.width + 30.0 || y > view.height + 30.0 {
                return None;
            }
            // Which way it has been seen moving, else which way the feed says it faces.
            let heading = g.motion.heading(&t.trip_id).or(t.bearing.map(f64::from));
            let size = if t.own { 1.3 } else { 1.0 };
            Some(MapVehicle {
                x: x as f32,
                y: y as f32,
                path: vehicle_path(t.mode, heading, size).into(),
                own: t.own,
                picked: g.picked_train.as_deref() == Some(t.trip_id.as_str()),
            })
        })
        .collect();
    ui.set_map_vehicles(ModelRc::new(VecModel::from(rows)));
}

/// The outline of a vehicle's shape in a 40 by 40 box with the vehicle at its centre,
/// turned to `heading` (degrees clockwise from north; pointing up when not known).
fn vehicle_path(mode: Mode, heading: Option<f64>, size: f64) -> String {
    let mut shapes: Vec<Vec<(f64, f64)>> = match mode {
        Mode::Train => vec![vec![(0.0, -11.0), (7.5, 7.0), (0.0, 3.5), (-7.5, 7.0)]],
        Mode::Tram => vec![vec![(-6.5, -6.5), (6.5, -6.5), (6.5, 6.5), (-6.5, 6.5)]],
        Mode::Bus => vec![(0..5).map(|k| (-90.0 + 72.0 * k as f64).to_radians()).map(|a| (7.5 * a.cos(), 7.5 * a.sin())).collect()],
        // A boat: pointed bow, square stern.
        Mode::Ferry => vec![vec![(0.0, -10.0), (6.0, -3.0), (6.0, 8.0), (-6.0, 8.0), (-6.0, -3.0)]],
    };
    // The square and the pentagon get a small arrowhead in front.
    if matches!(mode, Mode::Tram | Mode::Bus) && heading.is_some() {
        let base = if mode == Mode::Tram { -8.0 } else { -9.0 };
        shapes.push(vec![(-4.5, base), (0.0, base - 5.5), (4.5, base)]);
    }
    let (sin, cos) = heading.unwrap_or(0.0).to_radians().sin_cos();
    let mut out = String::new();
    for shape in shapes {
        for (k, &(px, py)) in shape.iter().enumerate() {
            let (px, py) = (px * size, py * size);
            let (x, y) = (px * cos - py * sin + 20.0, px * sin + py * cos + 20.0);
            out += &format!("{} {x:.1} {y:.1} ", if k == 0 { "M" } else { "L" });
        }
        out += "Z ";
    }
    out
}

/// Moves the live trains a step along their glides, while any are on the move and the map
/// shows. Called many times a second.
fn glide_tick(ui: &AppWindow, app: &Shared) {
    let on_map = ui.get_tab() == 1 || ui.get_layout() == 2;
    let mut g = app.lock().unwrap();
    if !on_map || g.drawn.is_none() || g.drawn_trains.is_empty() {
        return;
    }
    let moving = g.motion.moving(g.motion_clock.elapsed().as_secs_f64());
    // One more frame once they stop, so each ends where the feed put it.
    let frame = moving || g.gliding;
    g.gliding = moving;
    if !frame {
        return;
    }
    if g.follow.is_some() && keep_followed_in_middle(&mut g) {
        // The map moves with the train, the quick way a drag does.
        drop(g);
        move_map(ui, app);
        return;
    }
    let view = g.view;
    show_vehicles(ui, &g, &view);
}

/// Moves the map so the train it follows is in the middle, at the same zoom. True if it
/// moved.
fn keep_followed_in_middle(g: &mut App) -> bool {
    let now = g.motion_clock.elapsed().as_secs_f64();
    let Some(at) = g.follow.as_ref().and_then(|id| g.motion.at(id, now)) else { return false };
    let (x, y) = g.view.project(at);
    let (dx, dy) = (g.view.width / 2.0 - x, g.view.height / 2.0 - y);
    if dx.abs() < 0.5 && dy.abs() < 0.5 {
        return false;
    }
    g.view.pan(dx, dy);
    true
}

/// While a finger moves the map: shift and scale the paths drawn before with a view box and
/// put the markers, stops and tiles where they now are, which is quick, then draw
/// everything again once the map has been still for a moment.
fn move_map(ui: &AppWindow, app: &Shared) {
    let quick = {
        let g = app.lock().unwrap();
        match g.drawn {
            // Moved by the view box over what's drawn, only when that was drawn at this size.
            Some(drawn) if !g.fit_pending && g.centre_pending.is_none() && drawn.width == g.view.width && drawn.height == g.view.height => Some((
                drawn,
                g.view,
                shown_map(&g),
                map_extras(&g),
                g.stops.clone(),
                g.picked,
                g.me.map(|p| (p, g.me_acc)),
                g.picked.map(|p| stop_group(&g, p).1).unwrap_or_default(),
                pair_of(&g).map(|p| p.1),
                kinds_shown(&g.session.settings()),
            )),
            _ => None,
        }
    };
    let Some((drawn, view, map, extras, stops, picked, me, on_lines, second, kinds)) = quick else {
        draw_map(ui, app);
        return;
    };
    let (bx, by, bw, bh) = view.viewbox_from(&drawn);
    ui.set_map_vb_x(bx as f32);
    ui.set_map_vb_y(by as f32);
    ui.set_map_vb_h(bh as f32);
    ui.set_map_vb_w(bw as f32);
    let markers = place_markers(map.as_ref(), &extras, &view);
    ui.set_map_markers(ModelRc::new(VecModel::from(markers)));
    show_vehicles(ui, &app.lock().unwrap(), &view);
    ui.set_map_dots(ModelRc::new(VecModel::from(dot_rows(stops.as_deref(), &view, kinds, picked, &on_lines, second))));
    ui.set_map_scale(scale_text(&view).into());
    set_me(ui, me, &view);
    show_tiles(ui, app, false);
    let weak = ui.as_weak();
    let a = app.clone();
    SETTLE.with(|t| {
        t.start(slint::TimerMode::SingleShot, Duration::from_millis(150), move || {
            if let Some(ui) = weak.upgrade() {
                draw_map(&ui, &a);
            }
        })
    });
}

fn render(
    map: Option<&JourneyMap>,
    extras: &[(LatLon, String, i32)],
    track: Option<&TrackShapes>,
    view: &View,
) -> (String, Vec<MapLine>, Vec<MapMarker>) {
    // Draw half a screen past each edge, so a drag shows track before the map is drawn
    // again, and skip points on the same pixel: the paths are read again every frame.
    let margin = view.width.max(view.height) / 2.0;
    let mut network = String::new();
    if let Some(t) = track {
        for shape in t.all() {
            let p = view.path_within(shape, margin, 1.5);
            if !p.is_empty() {
                network.push(' ');
                network.push_str(&p);
            }
        }
    }
    let white = slint::Color::from_argb_encoded(0xFFFF_FFFF);
    let mut lines = Vec::new();
    let legs: &[trainplanner_core::map::MapLeg] = map.map_or(&[], |m| &m.legs);
    // A white casing under every line keeps it readable over the grey network.
    for leg in legs {
        lines.push(MapLine { path: view.path_within(&leg.points, margin, 1.0).into(), color: white, width: 9.0 });
    }
    for leg in legs {
        let color = slint::Color::from_argb_encoded(leg.color);
        let (path, width) = match leg.kind {
            MapLegKind::Train => (view.path_within(&leg.points, margin, 1.0), 6.0),
            MapLegKind::Tram | MapLegKind::RouteBus | MapLegKind::Ferry | MapLegKind::Bike => (view.path_within(&leg.points, margin, 1.0), 5.0),
            MapLegKind::Bus | MapLegKind::Walk => (view.dashed_path(&leg.points, 7.0, 6.0), 5.0),
        };
        lines.push(MapLine { path: path.into(), color, width });
    }
    let markers = place_markers(map, extras, view);
    (network, lines, markers)
}

/// Station markers, with names placed so they don't cover each other or run off the map.
/// The tapped stop, start and end are named first, then a place found, changes and you,
/// then (only once zoomed in) the stops on the way; each name tries the right, left, above
/// and below its marker, and is left off if none of those is free.
fn place_markers(map: Option<&JourneyMap>, extras: &[(LatLon, String, i32)], view: &View) -> Vec<MapMarker> {
    let close = view.metres_per_pixel() < 12.0;
    let journey = map.map_or(&[][..], |m| &m.stops[..]).iter().map(|s| {
        let role = match s.role {
            MapStopRole::Start => 0,
            MapStopRole::End => 1,
            MapStopRole::Change => 2,
            MapStopRole::Stop => 3,
        };
        (s.at, s.name.clone(), role)
    });
    let mut markers: Vec<MapMarker> = journey
        .chain(extras.iter().cloned())
        .map(|(at, name, role)| {
            let (x, y) = view.project(at);
            MapMarker { x: x as f32, y: y as f32, label: name.into(), role, show_label: false, label_x: 0.0, label_y: 0.0 }
        })
        .filter(|m| m.x > -50.0 && m.y > -50.0 && (m.x as f64) < view.width + 50.0 && (m.y as f64) < view.height + 50.0)
        .collect();
    let rank = |role: i32| match role {
        8 => 0,
        0 | 1 => 1,
        7 => 2,
        2 => 3,
        6 => 4,
        _ => 5,
    };
    let mut order: Vec<usize> = (0..markers.len()).collect();
    order.sort_by_key(|&i| rank(markers[i].role));
    // You are a map pin standing on your spot (28 by 36 px, its tip at the spot).
    let mut taken: Vec<(f32, f32, f32, f32)> = markers
        .iter()
        .map(|m| if m.role == 6 { (m.x - 14.0, m.y - 36.0, m.x + 14.0, m.y) } else { (m.x - 8.0, m.y - 8.0, m.x + 8.0, m.y + 8.0) })
        .collect();
    let (w, h) = (view.width as f32, view.height as f32);
    for i in order {
        let m = &markers[i];
        if m.role == 3 && !close {
            continue;
        }
        // About 7 px a letter at 13 px, plus the tag's padding.
        let per_char = if m.role == 3 { 6.2 } else { 7.4 };
        let tw = m.label.chars().count() as f32 * per_char + 8.0;
        let th = 20.0;
        let candidates = if m.role == 6 {
            [
                (m.x + 16.0, m.y - 23.0 - th / 2.0),
                (m.x - 16.0 - tw, m.y - 23.0 - th / 2.0),
                (m.x - tw / 2.0, m.y - 40.0 - th),
                (m.x - tw / 2.0, m.y + 4.0),
            ]
        } else {
            [
                (m.x + 11.0, m.y - th / 2.0),
                (m.x - 11.0 - tw, m.y - th / 2.0),
                (m.x - tw / 2.0, m.y - 12.0 - th),
                (m.x - tw / 2.0, m.y + 12.0),
            ]
        };
        let free = |r: (f32, f32, f32, f32)| {
            r.0 >= 2.0
                && r.1 >= 2.0
                && r.2 <= w - 64.0 // keep clear of the zoom buttons
                && r.3 <= h - 24.0 // and of the scale and credit
                && !taken.iter().any(|t| r.0 < t.2 && t.0 < r.2 && r.1 < t.3 && t.1 < r.3)
        };
        if let Some(&(lx, ly)) = candidates.iter().find(|&&(lx, ly)| free((lx, ly, lx + tw, ly + th))) {
            taken.push((lx, ly, lx + tw, ly + th));
            let m = &mut markers[i];
            m.show_label = true;
            m.label_x = lx;
            m.label_y = ly;
        }
    }
    markers
}

/// Moves the map to `p` at `mpp` metres a pixel now if it has a size, else when it gets one.
fn centre_map(ui: &AppWindow, app: &Shared, p: LatLon, mpp: f64) {
    app.lock().unwrap().centre_pending = Some((p, mpp));
    draw_map(ui, app);
}

/// The stops counted with a tapped one: itself, stops of its kind within 60 m (the other
/// side of the road) and other kinds within 200 m (a station's bus bays and tram stop).
const SAME_KIND_NEAR_M: f64 = 60.0;
const OTHER_KIND_NEAR_M: f64 = 200.0;

/// The routes at a tapped stop and the stops near it (by route map, as `route_maps` lists
/// them), and every stop on those routes.
fn stop_group(g: &App, p: u32) -> (Vec<Vec<u16>>, Vec<u32>) {
    let (Some(ix), Some(maps)) = (g.stops.as_ref(), g.route_maps.as_ref()) else { return (Vec::new(), Vec::new()) };
    if (p as usize) >= ix.len() {
        return (Vec::new(), Vec::new());
    }
    let here = ix.get(p);
    let near: Vec<&str> = ix
        .near(here.at, OTHER_KIND_NEAR_M, 60)
        .into_iter()
        .filter(|&(i, d)| i == p || ix.get(i).mode != here.mode || d <= SAME_KIND_NEAR_M)
        .map(|(i, _)| ix.get(i).id.as_str())
        .chain([here.id.as_str()])
        .collect();
    let mut routes: Vec<Vec<u16>> = Vec::new();
    let mut on_lines: Vec<u32> = Vec::new();
    for m in maps.iter() {
        let mut r: Vec<u16> = near.iter().flat_map(|id| m.routes_at(id)).collect();
        r.sort_unstable();
        r.dedup();
        on_lines.extend(m.stops_on(&r).into_iter().filter_map(|id| ix.find_id(id)).filter(|&i| i != p));
        routes.push(r);
    }
    on_lines.sort_unstable();
    on_lines.dedup();
    (routes, on_lines)
}

/// Of a group's routes, those that call at stop `q`; all of them when none does (the second
/// stop is on a line of a stop near the first).
fn shared_routes(g: &App, group: &[Vec<u16>], q: &str) -> Vec<Vec<u16>> {
    let Some(maps) = g.route_maps.as_ref() else { return group.to_vec() };
    let shared: Vec<Vec<u16>> = maps
        .iter()
        .zip(group)
        .map(|(m, r)| {
            let at = m.routes_at(q);
            r.iter().copied().filter(|x| at.contains(x)).collect()
        })
        .collect();
    if shared.iter().all(Vec::is_empty) {
        group.to_vec()
    } else {
        shared
    }
}

/// "Craigieburn line; Buses 200 and 207" for routes by route map, trains first.
fn routes_words(g: &App, routes: &[Vec<u16>]) -> String {
    let Some(maps) = g.route_maps.as_ref() else { return String::new() };
    let mut parts: Vec<String> = maps.iter().zip(routes).filter(|(_, r)| !r.is_empty()).map(|(m, r)| m.names_text(r)).collect();
    parts.reverse();
    parts.join("; ")
}

/// The second stop tapped on the first one's lines, while the first is still open.
fn pair_of(g: &App) -> Option<(u32, u32)> {
    g.pair.filter(|&(p, _)| Some(p) == g.picked)
}

/// The tapped stop's card under the map, or none.
fn show_stop(ui: &AppWindow, app: &Shared) {
    let mut g = app.lock().unwrap();
    let stop = g.picked.zip(g.stops.as_ref()).filter(|(i, s)| (*i as usize) < s.len()).map(|(i, s)| s.get(i).clone());
    g.walk_to_stop = None;
    ui.set_stop_spot(false);
    let Some(stop) = stop else {
        // A spot or an address found: go from it, to it, or there from where you are.
        if let Some((at, name)) = g.place.clone() {
            let s = g.session.settings();
            let ends = rides(&s);
            let mut detail = match (ends, s.sections.ride()) {
                (true, _) => "Ride from or to here, or tap Navigate here to go from where you are.".to_string(),
                (false, true) => "Pick a stop near it, below or on the map, or tap Navigate here to ride there.".to_string(),
                (false, false) => "Pick a stop near it, below or on the map.".to_string(),
            };
            ui.set_spot_ends(ends);
            ui.set_spot_navigate(s.sections.ride());
            if let Some(me) = g.me {
                detail = format!("{} from you. {detail}", stops::distance_label(trainplanner_core::geo::metres(me, at)));
            }
            ui.set_stop_name(name.into());
            ui.set_stop_detail(detail.into());
            ui.set_stop_pair(false);
            ui.set_stop_spot(true);
            return;
        }
        ui.set_stop_name("".into());
        ui.set_stop_detail("".into());
        return;
    };
    if let (Some((p, q)), Some(ix)) = (pair_of(&g), &g.stops) {
        // A trip between two stops on the same lines.
        let (group, _) = stop_group(&g, p);
        let shared = shared_routes(&g, &group, &ix.get(q).id);
        let on = routes_words(&g, &shared);
        ui.set_stop_name(format!("{} to {}", ix.get(p).name, ix.get(q).name).into());
        ui.set_stop_detail(if on.is_empty() { "Plan a trip between these stops.".into() } else { format!("On {on}.").into() });
        ui.set_stop_pair(true);
        return;
    }
    ui.set_stop_pair(false);
    let mut detail = stops::kind_label(stop.mode).to_string();
    let (group, _) = stop_group(&g, g.picked.unwrap_or(0));
    let routes = routes_words(&g, &group);
    if !routes.is_empty() {
        detail = format!("{detail}. Here: {routes}");
    }
    // The walk there along the streets, from the place found or from you.
    let from = g.place.as_ref().map(|p| (p.0, "there")).or(g.me.map(|p| (p, "you")));
    let walk = match (from, g.session.streets()) {
        (Some((p, _)), Some(map)) if trainplanner_core::geo::metres(p, stop.at) <= 2500.0 => {
            trainplanner_core::streets::walk_between(&map, p, stop.at, 3000.0, g.session.settings().step_free)
        }
        _ => None,
    };
    if let (Some(w), Some((_, who))) = (&walk, from) {
        detail += &format!(", {} min walk from {who} ({})", w.minutes(), stops::distance_label(w.metres));
        g.walk_to_stop = Some((g.picked.unwrap_or(0), w.points.clone()));
    } else if let (Some(me), Some(ix)) = (g.me, &g.stops) {
        let m = ix.metres(me, stop.at);
        detail += &if m < 1000.0 { format!(", {:.0} m from you", (m / 10.0).round() * 10.0) } else { format!(", {:.1} km from you", m / 1000.0) };
    }
    if !g.session.settings().modes.list().contains(&stop.mode) {
        detail += ". Planning leaves these out: change \"Plan with\" in Settings to plan from it.";
    }
    if !routes.is_empty() {
        detail += ". Tap another stop on these lines to plan a trip there.";
    }
    ui.set_stop_name(stop.name.into());
    ui.set_stop_detail(detail.into());
}

/// The card for the live train tapped on the map: what it is, how it's running, and its
/// stops left, any of which plans a trip on it.
fn show_train(ui: &AppWindow, app: &Shared) {
    let mut guard = app.lock().unwrap();
    let g = &mut *guard;
    let (today, now) = local_now();
    let id = g.picked_train.clone();
    // What the positions feed says of the train itself: its cars, and how fresh its position is.
    let mut feed_bits: Vec<String> = Vec::new();
    if id.as_ref().is_some_and(|id| g.drawn_trains.iter().any(|t| &t.trip_id == id && t.own)) {
        feed_bits.push("Your train".into());
    }
    if let Some(v) = id.as_ref().and_then(|id| g.live.as_ref().and_then(|f| f.vehicles.iter().find(|v| &v.trip_id == id))) {
        if !v.label.is_empty() {
            feed_bits.push(format!("Cars {}", v.label));
        }
        if v.timestamp > 0 {
            let age = (update::now_unix() - v.timestamp as i64).max(0);
            let (a, b) = g.picked_stamps;
            feed_bits.push(if a > 0 && b > a { format!("seen {age} s ago, updates every ~{} s", b - a) } else { format!("seen {age} s ago") });
        }
    }
    let info = id.and_then(|id| g.session.train_info(today, &id, now, g.live.as_ref()));
    if g.picked_train.is_some() && info.is_none() {
        // A train the timetable doesn't know: say what little the feed does.
        ui.set_train_title("Live train".into());
        ui.set_train_to("".into());
        ui.set_train_line("".into());
        ui.set_train_status("".into());
        ui.set_train_level(0);
        ui.set_train_detail("".into());
        ui.set_train_facts("It isn't in the timetable on this phone, so its stops aren't known.".into());
        ui.set_train_feed(feed_bits.join(", ").into());
        ui.set_train_stops(ModelRc::new(VecModel::from(Vec::<TrainStop>::new())));
        g.train_info = None;
        return;
    }
    if info.as_ref().is_some_and(|i| i.stops.len() > 1) {
        feed_bits.push("tap a stop to plan to it".into());
    }
    let rows: Vec<TrainStop> = info
        .iter()
        .flat_map(|i| i.stops.iter())
        .map(|s| TrainStop { name: s.0.clone().into(), time: clock(s.2).into(), platform: s.3.clone().into() })
        .collect();
    let (tone, ink) = line_tones(info.as_ref().map_or(0xff00_0000, |i| i.color));
    let text = |f: fn(&TrainInfo) -> &String| -> slint::SharedString { info.as_ref().map(|i| f(i).clone()).unwrap_or_default().into() };
    ui.set_train_title(text(|i| &i.title));
    ui.set_train_to(text(|i| &i.to));
    ui.set_train_line(text(|i| &i.line));
    ui.set_train_tone(tone);
    ui.set_train_ink(ink);
    ui.set_train_status(text(|i| &i.status));
    ui.set_train_level(info.as_ref().map_or(0, |i| i.level as i32));
    ui.set_train_detail(text(|i| &i.detail));
    ui.set_train_facts(text(|i| &i.facts));
    let mut feed = feed_bits.join(", ");
    if let Some(c) = feed.get(..1) {
        feed = c.to_uppercase() + &feed[1..];
    }
    ui.set_train_feed(if info.is_some() { feed.into() } else { "".into() });
    ui.set_train_stops(ModelRc::new(VecModel::from(rows)));
    g.train_info = info;
}

/// What a line under the map's search box stands for.
#[derive(Clone)]
enum Find {
    Stop(u32),
    /// A stop suggested near an address or near you, and how far it is.
    NearStop(u32, f64),
    Place(Place),
    SearchPlaces(String),
    Note,
}

fn show_finds(ui: &AppWindow, app: &Shared, finds: Vec<Find>) {
    let rows: Vec<MapFind> = {
        let g = app.lock().unwrap();
        // A stop's suburb goes after its name when another result has the same name.
        let names: Vec<&str> = finds
            .iter()
            .filter_map(|f| match f {
                Find::Stop(i) | Find::NearStop(i, _) => g.stops.as_ref().map(|ix| ix.get(*i).name.as_str()),
                _ => None,
            })
            .collect();
        let title = |s: &stops::StopPoint| {
            if s.area.is_empty() || names.iter().filter(|n| **n == s.name).count() < 2 {
                s.name.clone()
            } else {
                format!("{} ({})", s.name, s.area)
            }
        };
        finds
            .iter()
            .map(|f| match f {
                Find::Stop(i) => {
                    let s = g.stops.as_ref().map(|ix| ix.get(*i).clone());
                    MapFind {
                        title: s.as_ref().map(&title).unwrap_or_default().into(),
                        detail: s.map(|s| stops::kind_label(s.mode)).unwrap_or_default().into(),
                        kind: 0,
                    }
                }
                Find::NearStop(i, m) => {
                    let s = g.stops.as_ref().map(|ix| ix.get(*i).clone());
                    MapFind {
                        title: s.as_ref().map(&title).unwrap_or_default().into(),
                        detail: s.map(|s| format!("{}, {} away", stops::kind_label(s.mode), stops::distance_label(*m))).unwrap_or_default().into(),
                        kind: 0,
                    }
                }
                Find::Place(p) => MapFind { title: p.name.clone().into(), detail: p.detail.clone().into(), kind: 1 },
                Find::SearchPlaces(q) => MapFind { title: format!("Search streets and places for “{q}”").into(), detail: "".into(), kind: 2 },
                Find::Note => MapFind { title: "".into(), detail: "".into(), kind: 3 },
            })
            .collect()
    };
    app.lock().unwrap().finds = finds;
    ui.set_map_finds(ModelRc::new(VecModel::from(rows)));
}

/// One line under the search box that isn't a result, such as "No places found".
fn show_find_note(ui: &AppWindow, app: &Shared, text: &str) {
    app.lock().unwrap().finds = vec![Find::Note];
    ui.set_map_finds(ModelRc::new(VecModel::from(vec![MapFind { title: text.into(), detail: "".into(), kind: 3 }])));
}

/// Stops matching what's typed, then (with the street map on) a line to search places.
fn search_edited(ui: &AppWindow, app: &Shared, text: &str) {
    let (stops, street) = {
        let g = app.lock().unwrap();
        (g.stops.clone(), g.session.settings().street_map)
    };
    let q = text.trim();
    if q.is_empty() {
        show_finds(ui, app, Vec::new());
        return;
    }
    let mut finds: Vec<Find> = stops.map(|ix| ix.search(q, 5)).unwrap_or_default().into_iter().map(Find::Stop).collect();
    if street && q.chars().count() >= 3 {
        finds.push(Find::SearchPlaces(q.to_string()));
    }
    show_finds(ui, app, finds);
}

/// Searches OpenStreetMap for places (one search at a time, at most one a second, and
/// each answer kept so the same search isn't sent twice).
fn search_places(ui: &AppWindow, app: &Shared, query: String) {
    let key = query.to_lowercase();
    let cached = {
        let mut g = app.lock().unwrap();
        if g.place_busy {
            return;
        }
        let c = g.place_cache.get(&key).cloned();
        if c.is_none() {
            g.place_busy = true;
        }
        c
    };
    if let Some(places) = cached {
        place_results(ui, app, &query, Ok(places));
        return;
    }
    show_find_note(ui, app, "Searching…");
    let wait = app.lock().unwrap().place_at.map(|t| Duration::from_millis(1100).saturating_sub(t.elapsed())).unwrap_or_default();
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        let result = (|| -> Result<Vec<Place>, String> {
            let resp = ureq::get(&city().place_search_url(&query))
                .set("User-Agent", tiles::USER_AGENT)
                .timeout(Duration::from_secs(15))
                .call()
                .map_err(|e| match e {
                    ureq::Error::Status(code, _) => format!("the search answered {code}"),
                    e => format!("no connection ({e})"),
                })?;
            let mut text = String::new();
            resp.into_reader().take(1 << 20).read_to_string(&mut text).map_err(|e| e.to_string())?;
            places::parse_results(&text)
        })();
        {
            let mut g = a.lock().unwrap();
            g.place_busy = false;
            g.place_at = Some(Instant::now());
            if let Ok(p) = &result {
                g.place_cache.insert(key, p.clone());
            }
        }
        let _ = weak.upgrade_in_event_loop(move |ui| place_results(&ui, &a, &query, result));
    });
}

fn place_results(ui: &AppWindow, app: &Shared, query: &str, result: Result<Vec<Place>, String>) {
    match result {
        Ok(p) if p.is_empty() => show_find_note(ui, app, &format!("No streets or places found for “{query}”.")),
        Ok(p) => show_finds(ui, app, p.into_iter().map(Find::Place).collect()),
        Err(e) => show_find_note(ui, app, &format!("The place search didn't work: {e}.")),
    }
}

/// A line under the search box was tapped.
fn find_picked(ui: &AppWindow, app: &Shared, i: usize) {
    let Some(f) = app.lock().unwrap().finds.get(i).cloned() else { return };
    match f {
        Find::Stop(s) => open_found_stop(ui, app, s, true),
        // The address stays on the map; the stop opens with From here and To here.
        Find::NearStop(s, _) => open_found_stop(ui, app, s, false),
        Find::Place(p) => {
            let ride = rides(&app.lock().unwrap().session.settings());
            let target = ui.get_pick_target();
            ui.invoke_release_search();
            if ride && (target == 1 || target == 2) {
                // Searched from Ride's From or To box: the address itself goes in the box.
                show_finds(ui, app, Vec::new());
                ui.set_pick_target(0);
                ui.set_map_note("".into());
                set_box_spot(ui, app, target, p.at, &p.name);
                show_favourites(ui, app);
                ui.set_tab(0);
                return;
            }
            {
                let mut g = app.lock().unwrap();
                g.place = Some((p.at, p.name.clone()));
                g.picked = None;
                g.pair = None;
            }
            show_stop(ui, app);
            if ride {
                show_finds(ui, app, Vec::new());
                ui.set_map_note("".into());
                draw_map(ui, app);
            } else {
                suggest_stops_near(ui, app, p.at, &p.name, false);
            }
            centre_map(ui, app, p.at, 2.0);
        }
        Find::SearchPlaces(q) => {
            ui.invoke_release_search();
            search_places(ui, app, q);
        }
        Find::Note => {}
    }
}

/// Opens stop `s` from the search lines and moves the map to it, dropping the searched
/// place from the map when `drop_place`.
fn open_found_stop(ui: &AppWindow, app: &Shared, s: u32, drop_place: bool) {
    let at = {
        let mut g = app.lock().unwrap();
        g.picked = Some(s);
        g.pair = None;
        if drop_place {
            g.place = None;
        }
        g.stops.as_ref().map(|ix| ix.get(s).at)
    };
    show_finds(ui, app, Vec::new());
    ui.invoke_release_search();
    ui.set_map_note("".into());
    show_stop(ui, app);
    if let Some(at) = at {
        centre_map(ui, app, at, 1.5);
    }
}

/// Finds where the phone is (asking for permission the first time), then shows it on the
/// map, and with `centre` moves the map there to show the stops nearby.
fn locate(ui: &AppWindow, app: &Shared, centre: bool) {
    {
        let mut g = app.lock().unwrap();
        g.locate_centre |= centre;
        if g.locating {
            return;
        }
        g.locating = true;
        // No "Location is off" card in the moment before Android's question comes up.
        g.loc_quiet_until = Some(Instant::now() + Duration::from_secs(3));
    }
    if centre {
        ui.set_map_note("Finding where you are…".into());
    }
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        location::start();
        let began = Instant::now();
        let mut was_denied = false;
        let fix = loop {
            let f = location::fix();
            let waited = began.elapsed();
            match f {
                // A recent position, or after a few seconds whatever the phone last knew.
                Fix::At(_, _, age) if age < 120 || waited > Duration::from_secs(5) => break f,
                Fix::Denied => was_denied = true,
                _ if was_denied => {
                    // Permission just given: now ask for a fresh position.
                    was_denied = false;
                    location::start();
                }
                _ => {}
            }
            if waited > Duration::from_secs(30) {
                break f;
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let centre = {
                let mut g = a.lock().unwrap();
                g.locating = false;
                std::mem::take(&mut g.locate_centre)
            };
            match fix {
                Fix::At(p, accuracy, _) => {
                    {
                        let mut g = a.lock().unwrap();
                        g.me = Some(p);
                        g.me_acc = accuracy;
                    }
                    ui.set_map_note(if accuracy > 500.0 { "Your position is rough (within about a kilometre)." } else { "" }.into());
                    if centre {
                        centre_map(&ui, &a, p, 1.5);
                    } else {
                        draw_map(&ui, &a);
                    }
                    show_stop(&ui, &a);
                    show_nearby(&ui, &a);
                    if std::mem::take(&mut a.lock().unwrap().suggest_near) {
                        suggest_stops_near(&ui, &a, p, "you", true);
                    }
                    let near_list = a.lock().unwrap().near_list.take();
                    if let Some(target) = near_list {
                        list_stops_near(&ui, &a, p, target);
                    }
                    let here = a.lock().unwrap().here_pending.take();
                    if let Some(which) = here {
                        ui.set_error("".into());
                        set_box_spot(&ui, &a, which, p, WHERE_I_AM);
                    }
                    if std::mem::take(&mut a.lock().unwrap().navigate_pending) {
                        navigate_here(&ui, &a);
                    }
                }
                Fix::Denied => {
                    // The card under the search box says how to allow it.
                    ui.set_map_note("".into());
                    let mut g = a.lock().unwrap();
                    if g.here_pending.take().is_some() | std::mem::take(&mut g.navigate_pending) {
                        let text = "Location is off for ATP. Allow it in Android's settings to ride from where you are.";
                        ui.set_error(text.into());
                        talkback_say(text);
                    }
                    if g.near_list.take().is_some() {
                        let text = "Location is off for ATP. Allow it in Android's settings to find the stops nearest to you.";
                        ui.set_error(text.into());
                        talkback_say(text);
                    }
                    g.suggest_near = false;
                    g.loc_later = false;
                    g.loc_quiet_until = None;
                    drop(g);
                    location_tick(&ui, &a);
                }
                Fix::Waiting => {
                    let ride_wait = {
                        let mut g = a.lock().unwrap();
                        g.here_pending.take().is_some() | std::mem::take(&mut g.navigate_pending)
                    };
                    if ride_wait {
                        let text = "Couldn't find where you are. Check that location is on, then try again.";
                        ui.set_error(text.into());
                        ui.set_map_note(text.into());
                        talkback_say(text);
                        return;
                    }
                    if a.lock().unwrap().near_list.take().is_some() {
                        let text = "Couldn't find where you are. Check that location is on, then tap Nearest again.";
                        ui.set_error(text.into());
                        talkback_say(text);
                    }
                    let nearest = std::mem::take(&mut a.lock().unwrap().suggest_near);
                    let again = if nearest { "Nearest" } else { "Near me" };
                    ui.set_map_note(format!("Couldn't find where you are. Check that location is on, then tap {again}.").into());
                }
            }
        });
    });
}

/// "1 km" style scale: the width of 80 pixels, rounded.
fn scale_text(view: &View) -> String {
    let m = view.metres_per_pixel() * 80.0;
    if m >= 1000.0 {
        format!("80 px ≈ {:.1} km", m / 1000.0)
    } else if m >= 100.0 {
        format!("80 px ≈ {:.0} m", (m / 10.0).round() * 10.0)
    } else {
        format!("80 px ≈ {:.0} m", m.round())
    }
}

fn save_location(g: &App) {
    let mut words = Vec::new();
    if g.loc_asked {
        words.push("asked");
    }
    if g.loc_later {
        words.push("later");
    }
    let _ = std::fs::write(g.base_dir.join(LOCATION_FILE), words.join(" "));
}

/// The blue circle of how far off your position may be, under the "You" dot.
fn set_me(ui: &AppWindow, me: Option<(LatLon, f64)>, view: &View) {
    match me {
        Some((p, acc)) => {
            let (x, y) = view.project(p);
            let r = (acc.max(0.0) / view.metres_per_pixel()).min(4000.0);
            ui.set_map_me_x(x as f32);
            ui.set_map_me_y(y as f32);
            ui.set_map_me_r(r as f32);
            ui.set_map_me_shown(true);
        }
        None => ui.set_map_me_shown(false),
    }
}

/// Opens the Current tab when OpenPinned.java left word that the widget or a notification
/// about the pinned trip was tapped.
fn open_pinned_if_asked(ui: &AppWindow, app: &Shared) {
    let flag = app.lock().unwrap().base_dir.join(OPEN_PINNED_FILE);
    if std::fs::remove_file(&flag).is_err() {
        return;
    }
    log::info!("open pinned: {}", app.lock().unwrap().current.is_some());
    if app.lock().unwrap().current.is_some() {
        show_pin(ui, app);
        ui.set_tab(4);
    }
}

/// Called every second and when the tab changes. While the Map tab is open: once location
/// is allowed, keeps the position fresh and moves the blue pin when it changes; otherwise
/// shows the card asking for it (unless "Not now" was tapped). Stops following elsewhere.
fn location_tick(ui: &AppWindow, app: &Shared) {
    let on_map = ui.get_tab() == 1 || ui.get_layout() == 2;
    let mut g = app.lock().unwrap();
    // Following was stopped while the app was out of sight: start it again below.
    if LOCATION_DROPPED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        g.following = false;
    }
    if !on_map {
        if g.following {
            g.following = false;
            drop(g);
            location::follow(false);
        }
        return;
    }
    // Trains on the map move: ask for their positions every 20 s while they show, and as
    // often as the feed allows while one is tapped. The feed takes 24 calls a minute for
    // metro trains, shared with delays and alerts, so every 3 s leaves room for those.
    let fast = g.picked_train.is_some() && g.positions_slow_until.is_none_or(|t| Instant::now() >= t);
    let every = Duration::from_secs(city().positions_every_secs(fast));
    let positions_due = live_on()
        && !g.live_busy
        && !g.positions_busy
        && !g.drawn_trains.is_empty()
        && g.live_got.is_some_and(|t| t.elapsed() < LIVE_FOR)
        && g.positions_at.or(g.live_at).is_none_or(|t| t.elapsed() >= every);
    if positions_due {
        g.positions_at = Some(Instant::now());
        g.positions_busy = true;
        let key = g.live_key.clone();
        let buses = uses_bus(&g);
        let weak = ui.as_weak();
        let a = app.clone();
        std::thread::spawn(move || {
            let got = download_positions(&key, buses);
            let _ = weak.upgrade_in_event_loop(move |ui| match got {
                Ok(vehicles) => {
                    let picked = {
                        let mut g = a.lock().unwrap();
                        g.positions_busy = false;
                        let stamp = g.picked_train.as_ref().and_then(|id| vehicles.iter().find(|v| &v.trip_id == id)).map(|v| v.timestamp);
                        if let Some(t) = stamp.filter(|&t| t > 0 && t != g.picked_stamps.1) {
                            g.picked_stamps = (g.picked_stamps.1, t);
                        }
                        let Some(feed) = g.live.as_mut() else { return };
                        feed.vehicles = vehicles;
                        g.positions_got = Some(Instant::now());
                        g.picked_train.is_some()
                    };
                    draw_map(&ui, &a);
                    if picked {
                        show_train(&ui, &a);
                    }
                }
                Err(e) => {
                    log::warn!("train positions: {e}");
                    let mut g = a.lock().unwrap();
                    g.positions_busy = false;
                    g.positions_slow_until = Some(Instant::now() + Duration::from_secs(60));
                }
            });
        });
    }
    let quiet = g.loc_quiet_until.is_some_and(|t| Instant::now() < t);
    let (following, later) = (g.following, g.loc_later);
    drop(g);
    match location::permission() {
        Permission::Granted => {
            if ui.get_location_ask() != 0 {
                ui.set_location_ask(0);
            }
            if !following {
                app.lock().unwrap().following = true;
                location::follow(true);
            }
            if let Fix::At(p, acc, age) = location::fix() {
                let changed = {
                    let mut g = app.lock().unwrap();
                    let moved = g.me.is_none_or(|m| m != p) || (g.me_acc - acc).abs() > 1.0;
                    if age < 300 && moved {
                        g.me = Some(p);
                        g.me_acc = acc;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    refresh_me(ui, app);
                }
            }
        }
        perm => {
            if following {
                app.lock().unwrap().following = false;
                location::follow(false);
            }
            let ask = location::card(perm, quiet, later);
            if ui.get_location_ask() != ask {
                ui.set_location_ask(ask);
            }
        }
    }
}

/// Moves the "You" dot and its circle without drawing the whole map again.
fn refresh_me(ui: &AppWindow, app: &Shared) {
    let g = app.lock().unwrap();
    if g.drawn.is_none() || g.view.width <= 0.0 {
        drop(g);
        draw_map(ui, app);
        return;
    }
    let view = g.view;
    let map = shown_map(&g);
    let extras = map_extras(&g);
    let me = g.me.map(|p| (p, g.me_acc));
    show_vehicles(ui, &g, &view);
    drop(g);
    let markers = place_markers(map.as_ref(), &extras, &view);
    ui.set_map_markers(ModelRc::new(VecModel::from(markers)));
    set_me(ui, me, &view);
}

fn save_favourites(g: &App) {
    // The widget's trip, kept by its place in the list, moves with it.
    let read = |file: &str| std::fs::read_to_string(g.data_dir.join(file)).unwrap_or_default();
    let old = favourites::decode(&read(FAVOURITES_FILE));
    if let Some(choice) = home::widget_choice_after(&old, &g.favourites, &read(WIDGET_TRIP_FILE)) {
        let _ = std::fs::write(g.data_dir.join(WIDGET_TRIP_FILE), choice);
    }
    let _ = std::fs::write(g.data_dir.join(FAVOURITES_FILE), favourites::encode(&g.favourites));
    widget::refresh();
}

/// The stop `text` names, with its id when the timetable knows it.
/// Whether the Plan tab plans rides now: Ride or Both chosen (and offered by the sections
/// shown). Train plans public transport (the old Bike chip's setting is kept but unused).
fn rides(s: &Settings) -> bool {
    s.plan_mode_shown().rides()
}

/// Puts the Plan tab on Train, Ride or Both (a saved trip's mode), keeping it for next time.
fn set_plan_mode(ui: &AppWindow, app: &Shared, mode: PlanMode) {
    let s = {
        let mut g = app.lock().unwrap();
        let mut s = g.session.settings();
        if s.plan_mode == mode {
            return;
        }
        s.plan_mode = mode;
        g.session.set_settings(s);
        let _ = std::fs::write(g.base_dir.join(SETTINGS_FILE), s.encode());
        s
    };
    show_plan_mode(ui, &s);
}

/// The Plan tab's Train, Ride and Both choice: which is on (app.slint shows the ones the
/// sections offer, as [Sections::plan_modes] lists them).
fn show_plan_mode(ui: &AppWindow, s: &Settings) {
    ui.set_plan_mode(s.plan_mode_shown().index());
}

/// The trip in the From and To boxes, as it would be saved: its stops (or spots) and the
/// Plan tab's mode.
fn shown_trip(g: &mut App, date: Day, from: &str, to: &str) -> Favourite {
    let spot = |g: &App, which: usize, text: &str| match box_end(g, which, text) {
        PlanEnd::Spot(_, at) => Some(at),
        PlanEnd::Stop(_) => None,
    };
    let (from_at, to_at) = (spot(g, 0, from), spot(g, 1, to));
    let mode = g.session.settings().plan_mode_shown();
    trip_of(g, date, from, to).with_mode(mode).with_spots(from_at, to_at)
}

/// What's in box `which` (0 From, 1 To) saying `text`: a spot put there, or a stop's name.
fn box_end(g: &App, which: usize, text: &str) -> PlanEnd {
    match &g.box_spot[which] {
        Some((at, name)) if name.trim() == text.trim() => PlanEnd::Spot(name.clone(), *at),
        _ => PlanEnd::Stop(text.to_string()),
    }
}

/// The stop to plan trains from (or to) for box `which` saying `text`: for a spot, the stop
/// planning uses nearest it.
fn stop_for(g: &mut App, which: usize, text: &str) -> String {
    let PlanEnd::Spot(_, at) = box_end(g, which, text) else { return text.to_string() };
    let modes = g.session.settings().modes.list();
    let near = g.stops.as_ref().and_then(|ix| ix.suggest_near(at, modes, 1).first().map(|f| f.0));
    near.and_then(|s| stop_label(g, s)).unwrap_or_else(|| text.to_string())
}

/// What a spot tapped on the map is called: the street it's on, as near as can be told.
fn spot_name(g: &App, at: LatLon) -> String {
    g.session.streets().and_then(|m| m.name_near(at, 80.0)).map(|n| format!("Near {n}")).unwrap_or_else(|| "Spot on the map".to_string())
}

/// Puts a spot in box `which` (1 From, 2 To), under `name`.
fn set_box_spot(ui: &AppWindow, app: &Shared, which: i32, at: LatLon, name: &str) {
    app.lock().unwrap().box_spot[(which.clamp(1, 2) - 1) as usize] = Some((at, name.to_string()));
    set_box_text(ui, which, name.into());
    set_box_matches(ui, which, Vec::new());
    talkback_say(&format!("{} is {name}", if which == 2 { "To" } else { "From" }));
}

fn stop_of(g: &mut App, date: Day, text: &str) -> StopRef {
    if !g.session.has_feed() {
        return StopRef::named(text);
    }
    g.session.stop(date, text).unwrap_or_else(|| StopRef::named(text))
}

/// The trip from `from` to `to`, as it would be saved.
fn trip_of(g: &mut App, date: Day, from: &str, to: &str) -> Favourite {
    Favourite::of(&stop_of(g, date, from), &stop_of(g, date, to))
}

/// What the Trip tab calls the map's stop `s`: its name, with its suburb when stops far
/// apart share that name.
fn stop_label(g: &mut App, s: u32) -> Option<String> {
    let stop = g.stops.as_ref().filter(|ix| (s as usize) < ix.len())?.get(s).clone();
    Some(g.session.label_for_id(&stop.id).unwrap_or(stop.name))
}

/// Brings the saved trips, recent stops, and home and work up to date with the timetable
/// just loaded: each keeps its stop's id, filled in from its name when it was saved before
/// ids were kept, and the name the app now shows for that stop.
fn refresh_saved_stops(g: &mut App) {
    let mut favs = std::mem::take(&mut g.favourites);
    let mut changed = false;
    for f in &mut favs {
        changed |= g.session.refresh_ends(f);
    }
    g.favourites = favs;
    if changed {
        let _ = std::fs::write(g.data_dir.join(FAVOURITES_FILE), favourites::encode(&g.favourites));
    }
    let mut recent = std::mem::take(&mut g.recent);
    let changed = recent.iter_mut().fold(false, |c, r| g.session.refresh_stop(r) | c);
    g.recent = recent::push(&[], &recent);
    if changed {
        let _ = std::fs::write(g.data_dir.join(RECENT_FILE), recent::encode(&g.recent));
    }
    let path = g.data_dir.join(HOME_FILE);
    let hw = HomeWork::decode(&std::fs::read_to_string(&path).unwrap_or_default());
    if hw.is_set() {
        let (mut home, mut work) = (hw.home_stop(), hw.work_stop());
        if g.session.refresh_stop(&mut home) | g.session.refresh_stop(&mut work) {
            let _ = std::fs::write(&path, HomeWork::of(&home, &work).encode());
        }
    }
}

/// Settings' home and work boxes and the line under them; `problem`, when not empty, takes
/// the line's place and the boxes keep what was typed.
fn show_home_work(ui: &AppWindow, hw: &HomeWork, problem: &str) {
    ui.set_home_problem(problem.into());
    if problem.is_empty() {
        ui.set_home_text(hw.home.as_str().into());
        ui.set_work_text(hw.work.as_str().into());
        ui.set_home_set(hw.is_set());
        if hw.is_set() {
            ui.set_ask_home(false);
        }
    }
    let note = if !problem.is_empty() {
        problem.to_string()
    } else if hw.is_set() {
        "The widget, the home screen and the Home button where you plan a trip use these. They go the way back from the hour set below.".to_string()
    } else {
        "Pick the two stations or stops you travel between most. Any two work the same: where to change, walks and platforms come from the timetable.".to_string()
    };
    ui.set_home_note(note.into());
}

/// The Saved tab's list, and whether the trip in From and To is one of them.
fn show_favourites(ui: &AppWindow, app: &Shared) {
    let mut g = app.lock().unwrap();
    let rows: Vec<FavRow> = g.favourites.iter().map(|f| FavRow { title: f.title().into(), tag: f.mode_tag().into() }).collect();
    ui.set_favourites(ModelRc::new(VecModel::from(rows)));
    let shown = shown_trip(&mut g, selected_date(ui), &ui.get_from_text(), &ui.get_to_text());
    ui.set_is_favourite(favourites::contains(&g.favourites, &shown));
    // The widget's trip choice in Settings.
    let shown = std::fs::read_to_string(g.data_dir.join(WIDGET_TRIP_FILE)).unwrap_or_default();
    let hw = HomeWork::decode(&std::fs::read_to_string(g.data_dir.join(HOME_FILE)).unwrap_or_default());
    let (choices, index) = home::widget_choices(&g.favourites, &hw, &shown);
    ui.set_widget_trip_choices(strings(choices));
    ui.set_widget_trip_index(index as i32);
    drop(g);
    show_home(ui, app);
}

/// The home screen's next trains (layout 3): the same trip and trains the widget shows.
fn show_home(ui: &AppWindow, app: &Shared) {
    if ui.get_layout() != 3 {
        return;
    }
    let (today, now) = local_now();
    let (mut session, live, trips, choice, back, generation) = {
        let mut g = app.lock().unwrap();
        if g.loading || !g.session.has_feed() {
            return;
        }
        let shown = std::fs::read_to_string(g.data_dir.join(WIDGET_TRIP_FILE)).unwrap_or_default();
        let hw = HomeWork::decode(&std::fs::read_to_string(g.data_dir.join(HOME_FILE)).unwrap_or_default());
        let (trips, choice) = home::widget_trip(&g.favourites, &hw, &shown);
        let back = g.session.settings().way_back_at(now);
        g.home_generation += 1;
        (g.session.clone(), live_for(&g, today), trips, choice, back, g.home_generation)
    };
    // Worked out on a copy of the session away from the screen, as the widget does.
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        let state = match &live {
            Some(f) => trainplanner_core::widget::LiveState::Loaded(f),
            None => trainplanner_core::widget::LiveState::Off,
        };
        let view = trainplanner_core::widget::widget_view(&mut session, &trips, choice, back, trainplanner_core::widget::ROWS, today, now, state);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            {
                let mut g = a.lock().unwrap();
                if g.home_generation != generation {
                    return;
                }
                g.session.adopt_caches(&session);
            }
            show_home_view(&ui, view);
        });
    });
}

/// Puts the home screen's next trains on screen.
fn show_home_view(ui: &AppWindow, view: trainplanner_core::widget::WidgetView) {
    let rows: Vec<HomeTrain> = match view.body {
        trainplanner_core::widget::Body::Trains(rows) => rows
            .into_iter()
            .map(|r| HomeTrain { depart: r.depart.into(), arrive: r.arrive.into(), badge: r.badge.into(), label: r.label.into(), detail: r.detail.into() })
            .collect(),
        _ => Vec::new(),
    };
    ui.set_home_title(view.title.into());
    ui.set_home_trains(ModelRc::new(VecModel::from(rows)));
}

/// Puts the live info (if any, and only for today's options) on the options, then redraws.
fn apply_live(ui: &AppWindow, app: &Shared) {
    {
        let mut g = app.lock().unwrap();
        let today = g.plan_date == Some(local_now().0);
        // Another day: no delays, but the alerts that will be in force then (planned works,
        // replacement buses), which the feeds publish ahead.
        let feed = if today && recent_live(&g).is_some() {
            g.live.clone()
        } else {
            g.live.as_ref().map(|f| LiveFeed { fetched_at: f.fetched_at, alerts: f.alerts.clone(), ..Default::default() })
        };
        let day_start = g.plan_date.map(|d| city().zone().epoch(d, 0));
        g.session.set_alerts_day(day_start);
        let mut views = std::mem::take(&mut g.views);
        g.session.apply_live(&mut views, feed.as_ref());
        g.views = views;
    }
    refresh_rows(ui, app);
}

/// Rebuilds the option cards from the kept views, in place when the count is unchanged so
/// the list doesn't jump.
fn refresh_rows(ui: &AppWindow, app: &Shared) {
    note_pill_room(ui);
    let (now_date, now) = local_now();
    let rows: Vec<OptionRow> = {
        let g = app.lock().unwrap();
        let today = g.plan_date == Some(now_date);
        g.views
            .iter()
            .map(|v| {
                let day = g.plan_date.filter(|_| v.has_journey).map(|d| other_day(d, v.depart_at, now_date)).unwrap_or_default();
                let mut r = option_row(v, day, if today { Some(now) } else { None }, &g.open_legs, &v.label, is_pinned(&g, v));
                // A train's other ways show under its quickest when opened, or when one of
                // them is pinned.
                let open = g.open_trains.contains(&v.train) || g.views.iter().any(|o| o.train == v.train && is_pinned(&g, o) && !o.first_of_train);
                r.open = open;
                r.shown = !v.has_journey || v.first_of_train || open;
                r
            })
            .collect()
    };
    log::info!("rows: {} shown, pinned {:?}", rows.len(), rows.iter().position(|r| r.pinned));
    let model = ui.get_results();
    if model.row_count() == rows.len() {
        for (i, r) in rows.into_iter().enumerate() {
            model.set_row_data(i, r);
        }
    } else {
        ui.set_results(ModelRc::new(VecModel::from(rows)));
    }
}

/// "Leaves in 7 min" for an option leaving soon today.
fn depart_in(depart_at: i32, now: i32) -> String {
    let secs = depart_at - now;
    match secs {
        s if s < -60 && s > -3600 => format!("Left {} min ago", -s / 60),
        s if (-60..60).contains(&s) => "Leaves now".into(),
        s if (60..3 * 3600).contains(&s) => {
            let m = (s + 59) / 60;
            if m < 60 {
                format!("Leaves in {m} min")
            } else {
                format!("Leaves in {} h {} min", m / 60, m % 60)
            }
        }
        _ => String::new(),
    }
}

/// Nearby departures (Trip tab before a plan, home screen): the next few services from up
/// to three stops around you, from the timetable with the live info kept. Asks for your
/// position only when you've allowed it; otherwise offers a button.
fn show_nearby(ui: &AppWindow, app: &Shared) {
    use trainplanner_core::live::LiveLevel;
    let granted = matches!(location::permission(), Permission::Granted);
    let mut g = app.lock().unwrap();
    // The phone's latest position, when allowed (it may have moved since).
    if granted {
        if let Fix::At(p, acc, age) = location::fix() {
            if g.me.is_none() || age < 300 {
                g.me = Some(p);
                g.me_acc = acc;
            }
        }
    }
    let Some(me) = g.me else {
        drop(g);
        ui.set_nearby(ModelRc::new(VecModel::from(Vec::<NearbyStop>::new())));
        ui.set_nearby_note(if granted { "Finding where you are…" } else { "" }.into());
        ui.set_nearby_can_ask(!granted);
        if granted {
            locate(ui, app, false);
        }
        return;
    };
    let Some(ix) = g.stops.clone() else {
        drop(g);
        ui.set_nearby_note("Loading the timetable…".into());
        ui.set_nearby_can_ask(false);
        return;
    };
    let (today, now) = local_now();
    let modes = g.session.settings().modes.list().to_vec();
    let live = recent_live(&g).cloned();
    let mut stops = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let near = ix.nearby(me, &modes, 6);
    let none_near = near.is_empty();
    for (i, metres) in near {
        if stops.len() == 3 {
            break;
        }
        let id = ix.get(i).id.clone();
        let Some((name, deps)) = g.session.departures_at(today, &id, now, 3, live.as_ref()) else { continue };
        if deps.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        let rows: Vec<NearbyDep> = deps
            .iter()
            .map(|d| {
                let (tone, ink) = line_tones(d.color);
                let m = (d.at - now).max(0) / 60;
                let (live_text, lvl) = match (d.cancelled, d.offset) {
                    (true, _) => ("Cancelled".to_string(), LiveLevel::Problem),
                    (_, Some(0)) => ("On time".to_string(), LiveLevel::OnTime),
                    (_, Some(o)) if o > 0 => (format!("+{o}"), LiveLevel::Late),
                    (_, Some(o)) => (format!("{o}"), LiveLevel::Late),
                    _ => (String::new(), LiveLevel::None),
                };
                NearbyDep {
                    mins: if d.cancelled { "—".into() } else { soon_text(m).into() },
                    time: clock(d.at).into(),
                    line: d.line.as_str().into(),
                    tone,
                    ink,
                    headsign: d.headsign.as_str().into(),
                    heading: heading_words(&d.line, &d.headsign).into(),
                    platform: d.platform.as_str().into(),
                    live: live_text.into(),
                    level: level(lvl),
                }
            })
            .collect();
        let away = if metres < 1000.0 { format!("{:.0} m", (metres / 10.0).round() * 10.0) } else { format!("{:.1} km", metres / 1000.0) };
        stops.push(NearbyStop { name: name.into(), away: away.into(), deps: ModelRc::new(VecModel::from(rows)) });
    }
    drop(g);
    let note = if none_near {
        format!("No stops within {} of you.", trainplanner_core::stops::distance_label(trainplanner_core::stops::NEARBY_REACH_M))
    } else if stops.is_empty() {
        "Nothing leaving the stops near you in the next while.".to_string()
    } else {
        String::new()
    };
    ui.set_nearby(ModelRc::new(VecModel::from(stops)));
    ui.set_nearby_note(note.into());
    ui.set_nearby_can_ask(false);
}

/// The line status list (Now tab, home screen) from the live info kept.
fn show_lines(ui: &AppWindow, app: &Shared) {
    let (rows, note) = {
        let mut g = app.lock().unwrap();
        if !live_on() {
            (Vec::new(), format!("{} publishes no open live data, so there's no word on how each line is running.", city().name()))
        } else if let Some(feed) = g.live.clone() {
            let today = local_now().0;
            let lines = g.session.line_status(today, &feed);
            let age = g.live_got.map(|t| t.elapsed().as_secs() / 60).unwrap_or(0);
            let rows: Vec<LineRow> = lines
                .iter()
                .map(|l| {
                    let (tone, ink) = line_tones(l.color);
                    LineRow {
                        name: l.name.as_str().into(),
                        tone,
                        ink,
                        level: level(l.level),
                        summary: l.summary.as_str().into(),
                        alerts: ModelRc::new(VecModel::from(l.alerts.iter().map(|(h, _)| SharedString::from(h.as_str())).collect::<Vec<_>>())),
                    }
                })
                .collect();
            let note = if rows.is_empty() {
                "No lines in the timetable for today yet.".to_string()
            } else if age < 1 {
                "From the live info just now.".to_string()
            } else {
                format!("From the live info {age} min ago.")
            };
            (rows, note)
        } else if g.live_busy {
            (Vec::new(), "Getting live info…".to_string())
        } else if let Some(e) = &g.live_error {
            (Vec::new(), format!("Couldn't get live info: {e}"))
        } else {
            (Vec::new(), "Tap Refresh for how each line is running.".to_string())
        }
    };
    ui.set_line_status(ModelRc::new(VecModel::from(rows)));
    ui.set_line_status_note(note.into());
}

/// Gets both live feeds on a thread, then shows them on today's options.
fn fetch_live(ui: &AppWindow, app: &Shared) {
    let (key, buses) = {
        let mut g = app.lock().unwrap();
        if !live_on() || g.live_busy {
            return;
        }
        g.live_busy = true;
        g.live_at = Some(Instant::now());
        (g.live_key.clone(), uses_bus(&g))
    };
    ui.set_live_busy(true);
    ui.set_live_status("Getting live info…".into());
    let weak = ui.as_weak();
    let app = app.clone();
    std::thread::spawn(move || {
        let result = download_live(&key, buses, false);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let today = {
                let mut g = app.lock().unwrap();
                g.live_busy = false;
                g.plan_date.is_none_or(|d| d == local_now().0)
            };
            ui.set_live_busy(false);
            match result {
                Ok(feed) => {
                    let car_parks = app.lock().unwrap().session.settings().car_park_alerts;
                    let alerts = feed.alerts.iter().filter(|a| a.active_at(feed.fetched_at) && (car_parks || !a.about_car_parks())).count();
                    let stale = feed.stale_parts > 0;
                    // The widgets and alerts, in this same process, can use it too.
                    widget::offer_live(&feed, buses);
                    {
                        let mut g = app.lock().unwrap();
                        g.live = Some(feed);
                        g.live_got = Some(Instant::now());
                        g.positions_got = None;
                        g.live_error = None;
                    }
                    let mut status = format!("Live info from {}", clock(local_now().1));
                    status += &match alerts {
                        0 => ", no service alerts on the network.".to_string(),
                        1 => ", 1 service alert on the network.".to_string(),
                        n => format!(", {n} service alerts on the network."),
                    };
                    if stale {
                        status += &format!(" {}'s delays haven't been updated for a while, so they're left out.", city().agency());
                    }
                    if !today {
                        status += " Delays only show on today's trips; planned works show on any day's.";
                    }
                    ui.set_live_status(status.into());
                    // Plan today's trip again on the live times, then lay the news over it.
                    let started = Instant::now();
                    replan_live(&ui, &app);
                    apply_live(&ui, &app);
                    rebuild_pin(&ui, &app);
                    show_pin(&ui, &app);
                    log::info!("live info laid over the trips in {} ms", started.elapsed().as_millis());
                    show_home(&ui, &app);
                    show_lines(&ui, &app);
                    draw_map(&ui, &app);
                }
                Err(e) => {
                    {
                        // Try again in about 30 s rather than a whole round later, so live
                        // info comes back soon after the connection does.
                        let mut g = app.lock().unwrap();
                        g.live_error = Some(e.clone());
                        g.live_at = Instant::now().checked_sub(LIVE_EVERY.saturating_sub(Duration::from_secs(30)));
                    }
                    ui.set_line_status_note(format!("Couldn't get live info: {e}").into());
                    ui.set_live_status(e.into());
                    apply_live(&ui, &app);
                    rebuild_pin(&ui, &app);
                    show_home(&ui, &app);
                }
            }
        });
    });
}

/// Whether a trip on screen (an option or the pinned trip) rides a bus, so the city's big
/// bus feeds are worth asking for.
fn uses_bus(g: &App) -> bool {
    g.views.iter().chain(g.pinned.iter()).flat_map(|v| v.legs.iter()).any(|l| matches!(l.kind, "busroute" | "bus"))
}

/// Only the vehicle positions: for the map while you ride, more often than the rest.
/// `buses`: the bus positions too (see [uses_bus]).
fn download_positions(key: &str, buses: bool) -> Result<Vec<trainplanner_core::live::Vehicle>, String> {
    let c = city();
    let mut feed = LiveFeed::default();
    let mut first_error = None;
    let bus: &[trainplanner_core::city::LiveUrl] = if buses { c.bus_positions() } else { &[] };
    for (k, f) in c.positions().iter().chain(bus).enumerate() {
        if k > 0 {
            std::thread::sleep(Duration::from_millis(c.live_gap_ms()));
        }
        if let Err(e) = live_get(key, f.url).and_then(|b| read_feed_prefixed(&b, &mut feed, f.prefixes)) {
            log::warn!("positions {}: {e}", f.url);
            first_error.get_or_insert(e);
        }
    }
    match first_error {
        Some(e) if feed.vehicles.is_empty() => Err(e),
        _ => Ok(feed.vehicles),
    }
}

fn live_get(key: &str, url: &str) -> Result<Vec<u8>, String> {
    let resp = fetch(url, key, true, Some(Duration::from_secs(15))).map_err(|e| match e {
        ureq::Error::Status(c @ (401 | 403), _) if !key.trim().is_empty() => {
            format!("The live feed turned the API key down (HTTP {c}). Check it with Change API key.")
        }
        // No key of your own: the ATP server or the agency turned the request down.
        ureq::Error::Status(c @ (401 | 403), _) => format!("The live feed isn't answering just now (HTTP {c}). Try Refresh later."),
        ureq::Error::Status(429, _) => "Too many live requests just now. Try Refresh in a minute.".to_string(),
        ureq::Error::Status(c, _) => format!("The live feed had a problem (HTTP {c}). Try Refresh later."),
        // No connection (airplane mode, no signal): plain words on screen, the details in the log.
        ureq::Error::Transport(t) => {
            log::warn!("live feed {url}: {t}");
            "Couldn't reach the live feed. Check the connection; it tries again by itself.".to_string()
        }
    })?;
    let mut bytes = Vec::new();
    resp.into_reader().take(32 << 20).read_to_end(&mut bytes).map_err(|e| format!("Live feed download failed: {e}"))?;
    Ok(bytes)
}

/// Delays, cancellations and alerts from the city's live feeds, and where its trains, trams,
/// buses and ferries are. The first trip updates feed (the main trains) must load; another
/// part's feed that fails is left out, unless it turned the key down. `buses`: the city's
/// big bus feeds too, when a trip on screen rides a bus (see [uses_bus]). `background`: for
/// a widget or a notification, which Android gives about a minute: no positions (nothing
/// draws them there), and no more of the other feeds once [BACKGROUND_LIVE_FOR] has gone.
pub(crate) fn download_live(key: &str, buses: bool, background: bool) -> Result<LiveFeed, String> {
    let started = Instant::now();
    let c = city();
    let now = update::now_unix();
    // The city's offset from UTC now, so feeds that give clock times can be read.
    let local = i64::from(city().zone().local(now).1);
    let utc_offset = ((local - now.rem_euclid(86_400) + 43_200).rem_euclid(86_400) - 43_200) as i32;
    let mut feed = LiveFeed { fetched_at: now, utc_offset: Some(utc_offset), ..Default::default() };
    let needed = c.trip_updates().first().map(|f| f.url);
    let none: &[trainplanner_core::city::LiveUrl] = &[];
    let (bus_trips, bus_alerts, bus_positions) = if buses { (c.bus_trip_updates(), c.bus_alerts(), c.bus_positions()) } else { (none, none, none) };
    for (asked, f) in c.trip_updates().iter().chain(bus_trips).chain(c.alerts()).chain(bus_alerts).enumerate() {
        if asked > 0 {
            if background && started.elapsed() >= BACKGROUND_LIVE_FOR {
                log::warn!("live: out of time in the background, {} left out", f.url);
                continue;
            }
            std::thread::sleep(Duration::from_millis(c.live_gap_ms()));
        }
        let got = live_get(key, f.url)
            .and_then(|b| read_feed_prefixed(&b, &mut feed, f.prefixes).map_err(|e| format!("Couldn't read the live feed: {e}")));
        match got {
            Ok(()) => {}
            Err(e) if Some(f.url) == needed || e.contains("API key") => return Err(e),
            Err(e) => log::warn!("live {}: {e}", f.url),
        }
    }
    if background {
        return Ok(feed);
    }
    // Positions are only for the map, so delays still show if these fail.
    for f in c.positions().iter().chain(bus_positions) {
        std::thread::sleep(Duration::from_millis(c.live_gap_ms()));
        if let Err(e) = live_get(key, f.url).and_then(|b| read_feed_prefixed(&b, &mut feed, f.prefixes)) {
            log::warn!("positions {}: {e}", f.url);
        }
    }
    Ok(feed)
}

fn level(l: trainplanner_core::live::LiveLevel) -> i32 {
    use trainplanner_core::live::LiveLevel::*;
    match l {
        None => 0,
        OnTime => 1,
        Late => 2,
        Problem => 3,
    }
}

/// How full a train is, in words: "8 carriages, few seats left" (the fullest carriage
/// decides), or the whole train's "Few seats left"; empty when the live feed doesn't say.
fn crowd_words(l: &trainplanner_core::session::LegView) -> String {
    use trainplanner_core::live::crowding_words;
    if !l.cars.is_empty() {
        let known: Vec<u8> = l.cars.iter().copied().filter(|&c| c < 7).collect();
        let (most, least) = (known.iter().max().copied(), known.iter().min().copied());
        let words = match (least.and_then(crowding_words), most.and_then(crowding_words)) {
            (Some(a), Some(b)) if a != b => format!(", {} to {}", a.to_lowercase(), b.to_lowercase()),
            (Some(a), _) => format!(", {}", a.to_lowercase()),
            _ => String::new(),
        };
        return format!("{} carriages{words}", l.cars.len());
    }
    l.full.and_then(crowding_words).unwrap_or("").to_string()
}

/// One option for the screen. `now` (seconds after midnight of its day, when it's today)
/// dims what's already behind you; `key` names it in `open` (the legs with stops opened).
fn option_row(v: &OptionView, day: String, now: Option<i32>, open: &HashSet<(String, usize)>, key: &str, pinned: bool) -> OptionRow {
    let past = |t: i32| now.is_some_and(|n| t <= n);
    // Riding all the way sets off whenever you do: once its time has come it leaves now,
    // never "Left 2 min ago".
    let any_time = v.has_journey && !v.legs.is_empty() && v.legs.iter().all(|l| l.kind == "bike");
    let depart_at = match now {
        Some(n) if any_time => v.depart_at.max(n),
        _ => v.depart_at,
    };
    let mut row = OptionRow {
        depart_in: match now {
            Some(now) if v.has_journey => depart_in(depart_at, now).into(),
            _ => "".into(),
        },
        depart_mins: match now {
            Some(now) if v.has_journey && (-60..3 * 3600).contains(&(depart_at - now)) => ((depart_at - now + 59) / 60).max(0),
            _ => -1,
        },
        day: day.into(),
        platform: v.platform.as_str().into(),
        bus_note: v.bus_note.as_str().into(),
        step_free_note: v.step_free_note.as_str().into(),
        live_summary: v.live_summary.as_str().into(),
        live_level: level(v.live_level),
        offset: v.legs.iter().find(|l| l.kind != "walk").map(|l| l.live_offset.as_str()).unwrap_or("").into(),
        crowd: v.legs.iter().find(|l| l.kind != "walk").map(crowd_words).unwrap_or_default().into(),
        alerts: ModelRc::new(VecModel::from(
            v.alerts
                .iter()
                .map(|(h, d)| AlertRow { header: h.as_str().into(), description: d.as_str().into() })
                .collect::<Vec<_>>(),
        )),
        label: v.label.as_str().into(),
        arrive: v.arrive.as_str().into(),
        minutes: v.minutes.as_str().into(),
        changes: v.changes.as_str().into(),
        wait: v.wait.as_str().into(),
        walk: v.walk.as_str().into(),
        fastest: v.fastest,
        has_journey: v.has_journey,
        pinned,
        train: v.train as i32,
        first: v.first_of_train || !v.has_journey,
        others: v.others as i32,
        shown: true,
        open: false,
        legs: ModelRc::new(VecModel::from(
            v.legs
                .iter()
                .enumerate()
                .map(|(i, l)| LegRow {
                    kind: l.kind.into(),
                    line: l.line.as_str().into(),
                    tone: line_tones(l.color).0,
                    ink: line_tones(l.color).1,
                    title: l.title.as_str().into(),
                    detail: l.detail.as_str().into(),
                    note: l.note.as_str().into(),
                    live: l.live.as_str().into(),
                    live_level: level(l.live_level),
                    offset: l.live_offset.as_str().into(),
                    cars: ModelRc::new(VecModel::from(l.cars.iter().map(|&c| c as i32).collect::<Vec<_>>())),
                    full: l.full.map(|f| f as i32).unwrap_or(-1),
                    crowd: crowd_words(l).into(),
                    backup: l.backup.as_str().into(),
                    platform: l.platform.as_str().into(),
                    what: l.what.as_str().into(),
                    from: l.from.as_str().into(),
                    to: l.to.as_str().into(),
                    depart: clock(l.start).into(),
                    arrive: clock(l.end).into(),
                    to_platform: l.to_platform.as_str().into(),
                    minutes: format!("{} min", ((l.end - l.start) / 60).max(1)).into(),
                    mins: ((l.end - l.start) / 60).max(1),
                    open: open.contains(&(key.to_string(), i)),
                    depart_past: past(l.start),
                    arrive_past: past(l.end),
                    stops: ModelRc::new(VecModel::from(
                        l.stops
                            .iter()
                            .map(|st| StopRow { time: clock(st.at).into(), name: st.name.as_str().into(), past: past(st.at) })
                            .collect::<Vec<_>>(),
                    )),
                })
                .collect::<Vec<_>>(),
        )),
        pills: Default::default(),
    };
    let legs: Vec<LegRow> = row.legs.iter().collect();
    let texts: Vec<String> = legs.iter().map(|l| if l.kind == "walk" { format!("Walk {}", l.mins) } else { l.line.to_string() }).collect();
    let scale = PILL_SCALE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0;
    let room = PILL_ROOM.load(std::sync::atomic::Ordering::Relaxed) as f32;
    row.pills = ModelRc::new(VecModel::from(
        pill_rows(&texts, scale, room)
            .into_iter()
            .map(|r| PillRow { cont: r.start > 0, legs: ModelRc::new(VecModel::from(legs[r].to_vec())) })
            .collect::<Vec<_>>(),
    ));
    row
}

/// What a leg rides, by its kind: "train", "tram", "bus" or "ferry".
fn vehicle_noun(kind: &str) -> &'static str {
    match kind {
        "tram" => "tram",
        "bus" | "busroute" => "bus",
        "ferry" => "ferry",
        _ => "train",
    }
}

fn plural(noun: &str) -> String {
    match noun {
        "bus" => "buses".into(),
        "ferry" => "ferries".into(),
        n => format!("{n}s"),
    }
}

/// Keeps the card width for `pill_rows`: the window less the card's margins and padding.
fn note_pill_room(ui: &AppWindow) {
    let w = ui.window().size().width as f32 / ui.window().scale_factor().max(0.5);
    if w > 100.0 {
        PILL_ROOM.store((w - 56.0).max(200.0) as u32, std::sync::atomic::Ordering::Relaxed);
    }
}

/// About how wide a line pill is: its writing (bold, 12 px times the font size) and padding.
fn pill_width(text: &str, scale: f32) -> f32 {
    (text.chars().count() as f32 * 7.6 * scale + 16.0).min(160.0)
}

/// Splits an option's legs into rows of pills that fit `room` pixels across, each row as
/// full as it'll go, with the "›" between pills counted.
fn pill_rows(texts: &[String], scale: f32, room: f32) -> Vec<std::ops::Range<usize>> {
    let mut rows = Vec::new();
    let (mut start, mut used) = (0, 0.0);
    for (i, t) in texts.iter().enumerate() {
        let w = pill_width(t, scale) + if i > 0 { 4.0 + 8.0 * scale + 4.0 } else { 0.0 };
        if i > start && used + w > room {
            rows.push(start..i);
            start = i;
            used = 0.0;
        }
        used += w;
    }
    if start < texts.len() {
        rows.push(start..texts.len());
    }
    rows
}

/// Progress callback: (message, fraction or -1 for unknown).
type Progress = Box<dyn Fn(String, f32) + Send>;

/// Runs `work` on a thread, then installs the feed in the session and updates the UI.
/// `fresh` is for a timetable just downloaded or imported (already saved by `work`).
fn spawn_load(
    ui: &AppWindow,
    app: &Shared,
    work: impl FnOnce(&Progress) -> Result<Arc<Feed>, String> + Send + 'static,
    fresh: bool,
) {
    app.lock().unwrap().loading = true;
    let weak = ui.as_weak();
    let app = app.clone();
    std::thread::spawn(move || {
        let w = weak.clone();
        let progress: Progress = Box::new(move |msg, frac| {
            let _ = w.upgrade_in_event_loop(move |ui| {
                ui.set_busy(msg.into());
                ui.set_progress(frac);
            });
        });
        let feed = work(&progress);
        // Today's timetable, the stop index and the rest are made here, without holding the
        // app, so the screen keeps answering while they're built.
        let prepared = feed.as_ref().ok().map(|f| {
            let (mut session, dir) = {
                let g = app.lock().unwrap();
                (g.session.clone(), g.data_dir.clone())
            };
            session.set_feed(f.clone());
            let warnings = session.ensure(local_now().0).map(<[String]>::to_vec).unwrap_or_default();
            // The names station search looks through, ready before the first key is typed.
            session.prepare_search();
            let info = update::info_for(&dir, f);
            let stamp = cache_stamp(&dir);
            let stops = Arc::new(StopIndex::from_feed(f));
            let route_maps =
                Arc::new([Mode::Bus, Mode::Ferry, Mode::Tram, Mode::Train].into_iter().map(|m| LineMap::from_feed(f, m)).collect::<Vec<_>>());
            (session, warnings, info, stamp, stops, route_maps)
        });
        let (warnings, due) = {
            let mut g = app.lock().unwrap();
            g.loading = false;
            match prepared {
                Some((session, warnings, info, stamp, stops, route_maps)) => {
                    g.timetable = info;
                    g.cache_stamp = stamp;
                    // Settings changed while it was built: build again from the new ones.
                    if session.settings() == g.session.settings() {
                        g.session = session;
                    } else if let Ok(f) = &feed {
                        g.session.set_feed(f.clone());
                    }
                    g.stops = Some(stops);
                    g.route_maps = Some(route_maps);
                    g.picked = None;
                    g.pair = None;
                    refresh_saved_stops(&mut g);
                    let due = g.session.settings().auto_update && freshness::needs_update(g.timetable.as_ref(), update::now_unix());
                    (warnings, due)
                }
                None => {
                    // Not loaded: don't try the same file again every 30 s, only once a new
                    // one is saved.
                    g.cache_stamp = cache_stamp(&g.data_dir);
                    (Vec::new(), false)
                }
            }
        };
        if due {
            update::run_soon();
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_busy("".into());
            // A message from an earlier load that failed no longer holds once one works
            // (such as "already being updated" while the background job was at it).
            let shown = ui.get_error().to_string();
            {
                let mut g = app.lock().unwrap();
                if timetable_error_done(&shown, g.load_error.as_deref(), feed.is_ok(), update::is_writing()) {
                    ui.set_error("".into());
                }
                g.load_error = feed.as_ref().err().cloned();
            }
            match feed {
                Ok(f) => {
                    // A timetable saved before bus lines were kept has none until it's updated.
                    let old = Mode::ALL.into_iter().any(|m| f.lines(m).is_empty() && f.routes.iter().any(|r| r.mode == m));
                    // The map's buttons for the kinds this timetable has.
                    ui.set_map_has_trams(f.routes.iter().any(|r| r.mode == Mode::Tram));
                    ui.set_map_has_trains(f.routes.iter().any(|r| r.mode == Mode::Train));
                    ui.set_map_has_buses(f.routes.iter().any(|r| r.mode == Mode::Bus));
                    ui.set_map_has_ferries(f.routes.iter().any(|r| r.mode == Mode::Ferry));
                    ui.set_line_style_note(if old { "Tap Update now under Timetable once to get all the route lines.".into() } else { "".into() });
                    if fresh {
                        widget::refresh();
                    }
                    ui.set_ready(true);
                    ui.set_warnings(strings(warnings));
                    // The walking map: downloaded with a timetable that was just downloaded
                    // or saved by the background job, then the walks between its stops.
                    start_walking(&ui, &app, f.clone(), fresh, false);
                    show_stop(&ui, &app);
                    rebuild_pin(&ui, &app);
                    show_pin(&ui, &app);
                    draw_map(&ui, &app);
                }
                Err(e) => ui.set_error(e.into()),
            }
            show_timetable(&ui, &app);
        });
    });
}

/// When the saved timetable file was last written.
fn cache_stamp(dir: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(dir.join(CACHE_FILE)).and_then(|m| m.modified()).ok()
}

/// Loads the timetable again when the background job has saved a new one.
fn reload_if_saved(ui: &AppWindow, app: &Shared) {
    let cache = {
        let g = app.lock().unwrap();
        if g.loading {
            return;
        }
        let stamp = cache_stamp(&g.data_dir);
        if stamp.is_none() || stamp == g.cache_stamp {
            return;
        }
        g.data_dir.join(CACHE_FILE)
    };
    ui.set_busy("Loading the new timetable…".into());
    ui.set_progress(-1.0);
    spawn_load(ui, app, move |_| widget::load_shared(&cache), true);
}

/// The timetable's line on the Settings tab and, when it's missing or out of date, the
/// warning on the Trip tab.
fn show_timetable(ui: &AppWindow, app: &Shared) {
    let writing = update::is_writing();
    let (info, loading) = {
        let mut g = app.lock().unwrap();
        // The background job downloading (the first timetable, or a new city's): say so where
        // Update now is, and keep that from being tapped, rather than show nothing until it's
        // done and then "already being updated".
        let background = background_text();
        if writing && ui.get_busy().is_empty() {
            ui.set_busy(background.clone().into());
            ui.set_progress(-1.0);
            g.background_busy = true;
        } else if !writing && g.background_busy {
            g.background_busy = false;
            if ui.get_busy() == background.as_str() {
                ui.set_busy("".into());
            }
        }
        // The job writes the note just after the timetable, so read it again.
        if let Some(i) = update::read_info(&g.data_dir).filter(|i| g.timetable.is_some_and(|t| i.saved >= t.saved)) {
            g.timetable = Some(i);
        }
        (g.timetable, g.loading)
    };
    let (today, _) = local_now();
    let now = update::now_unix();
    if loading && info.is_none() {
        ui.set_timetable_warning("".into());
        ui.set_timetable_note("".into());
        return;
    }
    ui.set_timetable_warning(freshness::warning(info.as_ref(), today, now, "on the Settings tab").unwrap_or_default().into());
    ui.set_timetable_note(freshness::warning(info.as_ref(), today, now, "below").unwrap_or_default().into());
    ui.set_feed_summary(
        match &info {
            Some(i) => format!(
                "{} timetable from {}. {}",
                city().name(),
                city().agency(),
                freshness::describe(i, today.add_days(-((now - i.saved).max(0) / 86_400) as i32))
            ),
            None if writing => format!("No {} timetable yet. It's downloading from {} now.", city().name(), city().agency()),
            None => format!("No {} timetable yet. Tap Update now to download it from {}.", city().name(), city().agency()),
        }
        .into(),
    );
}

/// The busy line while the background job downloads the timetable.
fn background_text() -> String {
    format!("Downloading {}'s timetable in the background…", city().name())
}

/// What to list under a station box: the last few stations while it's empty, otherwise
/// the stations and stops that match.
fn matches(app: &Shared, date: Day, text: &str) -> Vec<String> {
    let mut g = app.lock().unwrap();
    if text.trim().is_empty() {
        recent::suggestions(&g.recent, "")
    } else {
        g.session.search(date, text, 6)
    }
}

/// The Trip tab's From and To lists: stations as for [matches], then, with the street map on,
/// a last line that searches addresses for what's typed.
fn trip_matches(app: &Shared, date: Day, text: &str) -> Vec<String> {
    let mut list = matches(app, date, text);
    let mut g = app.lock().unwrap();
    if g.session.settings().street_map && places::offer_address(text) && g.session.station_named(date, text).is_none() {
        list.push(places::address_row(text));
    }
    list
}

/// From the Trip tab: searches addresses for `query` and shows them on the Map tab, where
/// picking one lists the stops near it for From (1) or To (2).
fn search_address(ui: &AppWindow, app: &Shared, target: i32, query: String) {
    hide_box_matches(ui);
    ui.set_pick_target(target);
    ui.set_search_text(query.as_str().into());
    ui.set_map_note("".into());
    {
        let mut g = app.lock().unwrap();
        g.picked = None;
        g.pair = None;
        g.place = None;
    }
    show_stop(ui, app);
    ui.set_tab(1);
    search_places(ui, app, query);
}

/// Lists the stops planning uses near `at` under the map's search box, nearest first. With
/// `suggest` (Nearest) the nearest is opened so From here or To here takes it at once.
fn suggest_stops_near(ui: &AppWindow, app: &Shared, at: LatLon, near_what: &str, suggest: bool) {
    let found = {
        let g = app.lock().unwrap();
        let modes = g.session.settings().modes.list();
        let found = g.stops.as_ref().map(|ix| ix.suggest_near(at, modes, 6)).unwrap_or_default();
        // How far each is to walk along the streets, nearest walk first.
        match (g.session.streets(), &g.stops) {
            (Some(map), Some(ix)) => walk_metres_from(&map, at, found, ix, g.session.settings().step_free),
            _ => found,
        }
    };
    let Some(&(first, metres)) = found.first() else {
        show_finds(ui, app, Vec::new());
        ui.set_map_note(format!("No stops you plan with are within 5 km of {near_what}.").into());
        return;
    };
    show_finds(ui, app, found.iter().map(|&(i, m)| Find::NearStop(i, m)).collect());
    if suggest {
        let name = {
            let mut g = app.lock().unwrap();
            g.picked = Some(first);
            g.pair = None;
            g.stops.as_ref().map(|ix| ix.get(first).name.clone()).unwrap_or_default()
        };
        show_stop(ui, app);
        ui.set_map_note(format!("Nearest: {name}, {} away. Take it, or pick another below.", stops::distance_label(metres)).into());
    } else {
        ui.set_map_note(format!("Pick a stop near {near_what}, below or on the map.").into());
    }
    draw_map(ui, app);
}

/// With TalkBack on, Nearest lists the closest few stops under the box it's beside, nearest
/// first, to pick like any suggestion.
fn list_stops_near(ui: &AppWindow, app: &Shared, at: LatLon, target: i32) {
    let names: Vec<String> = {
        let mut g = app.lock().unwrap();
        let modes = g.session.settings().modes.list().to_vec();
        let found = g.stops.as_ref().map(|ix| ix.suggest_near(at, &modes, 6)).unwrap_or_default();
        let found = match (g.session.streets(), &g.stops) {
            (Some(map), Some(ix)) => walk_metres_from(&map, at, found, ix, g.session.settings().step_free),
            _ => found,
        };
        let mut names = Vec::new();
        for (i, _) in found {
            if let Some(n) = stop_label(&mut g, i) {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        names
    };
    if names.is_empty() {
        ui.set_error("No stops you plan with are within 5 km of you.".into());
        talkback_say("No stops you plan with are within 5 km of you.");
        return;
    }
    ui.set_error("".into());
    talkback_say(&format!("{} stops nearest to you are listed under {}, nearest first.", names.len(), if target == 2 { "To" } else { "From" }));
    set_box_matches(ui, target, names);
}

/// `found` (stops and straight metres from `at`) with walking metres along the streets where
/// the street map has a way, nearest walk first.
fn walk_metres_from(map: &trainplanner_core::streets::Streets, at: LatLon, found: Vec<(u32, f64)>, ix: &StopIndex, step_free: bool) -> Vec<(u32, f64)> {
    let targets: Vec<LatLon> = found.iter().map(|&(i, _)| ix.get(i).at).collect();
    let walks = trainplanner_core::streets::walk_metres_to_many(map, at, &targets, 6000.0, step_free);
    let mut out: Vec<(u32, f64)> = found.iter().zip(walks).map(|(&(i, m), w)| (i, w.unwrap_or(m))).collect();
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

/// Settings > Map: the walking map's line and its Download button.
fn wire_walking(ui: &AppWindow, app: &Shared) {
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_walk_map_download(move || {
        let ui = weak.unwrap();
        let feed = a.lock().unwrap().session.feed();
        match feed {
            Some(f) => start_walking(&ui, &a, f, true, true),
            None => {
                a.lock().unwrap().walk_status = "Download the timetable first.".into();
                show_walk_map(&ui, &a);
            }
        }
    });
    show_walk_map(ui, app);
}

fn show_walk_map(ui: &AppWindow, app: &Shared) {
    let g = app.lock().unwrap();
    let map = g.session.streets();
    ui.set_walk_map_note(walking::note(&g.data_dir, map.as_deref(), &g.walk_status).into());
    ui.set_walk_map_busy(g.walk_working);
}

/// Gets the walking map ready on its own thread: downloads it first when `fetch` and it's
/// missing or a month old (or always when `force`), then reads it and works out the walks
/// between `feed`'s stops (or reads them, kept from last time). Plans use it from then on.
fn start_walking(ui: &AppWindow, app: &Shared, feed: Arc<Feed>, fetch: bool, force: bool) {
    let (dir, generation) = {
        let mut g = app.lock().unwrap();
        g.walk_generation += 1;
        g.walk_working = true;
        g.walk_status = String::new();
        (g.data_dir.clone(), g.walk_generation)
    };
    show_walk_map(ui, app);
    let c = city();
    let weak = ui.as_weak();
    let a = app.clone();
    std::thread::spawn(move || {
        let say = |text: String| {
            let a = a.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let mut g = a.lock().unwrap();
                if g.walk_generation == generation {
                    g.walk_status = text;
                    drop(g);
                    show_walk_map(&ui, &a);
                }
            });
        };
        let mut problem = String::new();
        if force || (fetch && walking::wanted(&dir)) {
            say("Downloading the walking map…".into());
            if let Err(e) = walking::download(&dir, c, &|text: String, _: f32| say(text)) {
                problem = e;
            }
        }
        let have_map = walking::map_path(&dir).exists();
        if have_map {
            say("Working out the walks between stops along the streets…".into());
        }
        let ready = if have_map {
            walking::prepare(&dir, c, &feed, &|pct: u32| {
                if pct.is_multiple_of(10) {
                    say(format!("Working out the walks between stops along the streets… {pct}%"));
                }
            })
        } else {
            None
        };
        let a = a.clone();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            {
                let mut g = a.lock().unwrap();
                if g.walk_generation != generation {
                    return;
                }
                g.walk_working = false;
                g.walk_status = problem;
                // Only for the timetable it was made for.
                if g.session.feed().is_some_and(|f| Arc::ptr_eq(&f, &feed)) {
                    let (map, walks) = ready.map_or((None, None), |(m, w)| (Some(m), Some(w)));
                    g.session.set_streets(map);
                    g.session.set_walks(walks);
                }
            }
            show_walk_map(&ui, &a);
            show_stop(&ui, &a);
            draw_map(&ui, &a);
        });
    });
}

fn newest_zip(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("zip")))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

#[cfg(test)]
mod pill_tests {
    use super::{pill_rows, soon_text};

    #[test]
    fn a_long_trip_wraps_its_line_pills_rather_than_squeezing_them() {
        let legs: Vec<String> =
            ["Walk 4", "Ferry to Manly", "Walk 3", "Northern Beaches B-Line", "Walk 6"].iter().map(|s| s.to_string()).collect();
        let rows = pill_rows(&legs, 1.0, 320.0);
        assert!(rows.len() >= 2, "{rows:?}");
        assert_eq!(rows.first().unwrap().start, 0);
        assert_eq!(rows.last().unwrap().end, legs.len());
        // Bigger writing needs more rows.
        assert!(pill_rows(&legs, 1.4, 320.0).len() >= rows.len());
        // Two short pills share a row.
        assert_eq!(pill_rows(&["Walk 2".into(), "Sandringham".into()], 1.0, 320.0), vec![0..2]);
        // One pill too wide for the row still gets a row of its own.
        assert_eq!(pill_rows(&["A very long line name indeed".into()], 1.4, 100.0), vec![0..1]);
    }

    #[test]
    fn a_line_named_for_where_it_goes_says_it_once() {
        use super::heading_words;
        assert_eq!(heading_words("Belgrave", "Belgrave via City Loop"), "Belgrave via City Loop");
        assert_eq!(heading_words("Frankston", "Frankston"), "Frankston");
        assert_eq!(heading_words("Sandringham", "Flinders Street"), "Sandringham to Flinders Street");
        assert_eq!(heading_words("Tram 19", ""), "Tram 19");
    }

    #[test]
    fn how_soon_fits_its_column() {
        assert_eq!(soon_text(0), "now");
        assert_eq!(soon_text(7), "7 min");
        assert_eq!(soon_text(65), "1h 05");
        assert_eq!(soon_text(583), "9h 43");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_past_midnight_name_their_day() {
        assert_eq!(day_and_time(-1800), (-1, 23 * 3600 + 1800));
        assert_eq!(day_and_time(8 * 3600), (0, 8 * 3600));
        assert_eq!(day_and_time(29 * 3600), (1, 5 * 3600));
        // Fri 25 December.
        let fri = Day::from_ymd(2026, 12, 25);
        assert_eq!(other_day(fri, 8 * 3600, fri), "");
        assert_eq!(other_day(fri, 29 * 3600, fri), "tomorrow");
        assert_eq!(other_day(fri.add_days(1), -1800, fri), "today");
        assert_eq!(other_day(fri.add_days(3), 29 * 3600, fri), "Tue");
    }
}
