//! The home-screen widgets' Rust side: the pinned trip while there is one, else the next
//! trains for a saved trip, in the colours of the look chosen in Settings. The widgets
//! themselves are small Java classes (java/au/trainplanner/rust/, TripWidgetBase.java and the
//! three sizes) that build-apk.sh adds to the APK; they call
//! [Java_au_trainplanner_rust_Widgets_nativeView] for the lines to show and
//! [Java_au_trainplanner_rust_Widgets_nativeLook] for the colours, and the app calls [refresh]
//! so they redraw when saved trips, settings, the look or the timetable change.
//! [call_static] is also how the app reaches the timetable job (see update.rs).

use super::{
    city, download_live, live_on, local_at, local_now, use_city, CACHE_FILE, CURRENT_FILE, FAVOURITES_FILE, HOME_FILE, LAYOUT_FILE, LIVE_KEY_FILE, LOOK_FILE,
    SETTINGS_FILE, WIDGET_TRIP_FILE,
};
use jni::objects::{JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};
use trainplanner_core::date::Date;
use trainplanner_core::Seconds;
use trainplanner_core::current::CurrentTrip;
use trainplanner_core::live::LiveFeed;
use trainplanner_core::look::{look_from, widget_look, LOOKS};
use trainplanner_core::{favourites, freshness};
use trainplanner_core::session::Session;
use trainplanner_core::settings::Settings;
use trainplanner_core::widget::{get_off, pinned_news, pinned_view, widget_view, GetOff, LiveState, PinNews, WATCH_EVERY};
use trainplanner_core::Feed;

/// The timetable loaded for the widget, kept while the app's process lives, with the time
/// the saved timetable file was written so a new download is picked up.
static LOADED: Mutex<Option<(SystemTime, Session)>> = Mutex::new(None);

/// The saved timetable as last read in this process (by the app or for the widget), with
/// the file and when it was written. The app, the widgets and the alerts run in one
/// process, and a timetable takes a few hundred MB, so they share one copy rather than
/// each reading their own.
static SHARED: Mutex<Option<(std::path::PathBuf, SystemTime, std::sync::Weak<Feed>)>> = Mutex::new(None);

fn file_stamp(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Offers `feed`, just read from or saved to `cache`, to the rest of the process.
pub fn share_feed(cache: &Path, feed: Feed) -> Arc<Feed> {
    share_feed_at(cache, file_stamp(cache), Arc::new(feed))
}

fn share_feed_at(cache: &Path, stamp: Option<SystemTime>, feed: Arc<Feed>) -> Arc<Feed> {
    if let Some(t) = stamp {
        *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = Some((cache.to_path_buf(), t, Arc::downgrade(&feed)));
    }
    feed
}

/// The saved timetable in `cache`: the copy already in memory when it's of the file as it
/// is now, else read (and shared).
pub fn load_shared(cache: &Path) -> Result<Arc<Feed>, String> {
    // The file's time before reading, so a file replaced while it's read isn't taken for
    // the new one.
    let stamp = file_stamp(cache);
    {
        let shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((path, t, weak)) = shared.as_ref() {
            if path == cache && Some(*t) == stamp {
                if let Some(f) = weak.upgrade() {
                    return Ok(f);
                }
            }
        }
    }
    let feed = Feed::load_cache(cache).map_err(|e| e.to_string())?;
    Ok(share_feed_at(cache, stamp, Arc::new(feed)))
}

/// The last live info the widget downloaded, kept briefly: a pinned trip redraws the widget
/// every minute, and the feeds don't need fetching that often.
static LIVE: Mutex<Option<(Instant, trainplanner_core::city::City, bool, LiveFeed)>> = Mutex::new(None);
/// Held while the widgets or alerts download live info, so they make one download between
/// them. Not [LIVE] itself: the app's screen takes that one ([offer_live]) and can't wait.
static DOWNLOADING: Mutex<()> = Mutex::new(());
const LIVE_KEEP_SECS: u64 = 110;

/// The city's live info, kept for a couple of minutes. `buses`: the big bus feeds too (see
/// [trainplanner_core::city::City::bus_trip_updates]), for a pinned trip that rides a bus.
fn live_info(key: &str, buses: bool) -> Result<LiveFeed, ()> {
    let _one = DOWNLOADING.lock().unwrap_or_else(|e| e.into_inner());
    let kept = || LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, c, had_buses, feed)) = kept().as_ref() {
        if at.elapsed().as_secs() < LIVE_KEEP_SECS && *c == city() && (*had_buses || !buses) {
            return Ok(feed.clone());
        }
    }
    match download_live(key, buses, true) {
        Ok(feed) => {
            *kept() = Some((Instant::now(), city(), buses, feed.clone()));
            Ok(feed)
        }
        Err(e) => {
            log::warn!("widget: live info: {e}");
            // In the background Android can keep the network from the app for a while; the
            // last live info, from here or from the app, is better than none for a few minutes.
            match kept().as_ref() {
                Some((at, c, _, feed)) if at.elapsed().as_secs() < LIVE_FALLBACK_SECS && *c == city() => Ok(feed.clone()),
                _ => Err(()),
            }
        }
    }
}

/// How old the kept live info may be and still stand in when a download fails.
const LIVE_FALLBACK_SECS: u64 = 10 * 60;

/// Live info the app has just downloaded, kept for the widgets and alerts in this process.
pub fn offer_live(feed: &LiveFeed, buses: bool) {
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), city(), buses, feed.clone()));
}

/// Whether a pinned trip rides a bus, by its trips' ids ("bus:" in Melbourne and Sydney;
/// a city whose buses share the trains' ids isn't told apart, and goes without bus delays
/// on the widget).
fn rides_bus(trip: &CurrentTrip) -> bool {
    trip.trips.iter().any(|t| trainplanner_core::gtfs::Mode::of_id(t) == trainplanner_core::gtfs::Mode::Bus)
}

/// The timetable for the widget and the pinned trip's alerts, loaded when `wanted` and the
/// saved timetable is newer than the one kept. None when there's no timetable.
pub(crate) fn loaded_session(dir: &Path, wanted: bool) -> std::sync::MutexGuard<'static, Option<(SystemTime, Session)>> {
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    let cache = dir.join(CACHE_FILE);
    let stamp = std::fs::metadata(&cache).and_then(|m| m.modified()).ok();
    if stamp.is_none() {
        *loaded = None;
    } else if wanted && loaded.as_ref().map(|l| l.0) != stamp {
        *loaded = None;
        match load_shared(&cache) {
            Ok(feed) => {
                let mut s = Session::default();
                s.set_links(city().links());
                s.set_feed(feed);
                *loaded = stamp.map(|t| (t, s));
            }
            Err(e) => log::warn!("widget: couldn't load the timetable: {e}"),
        }
    }
    loaded
}

/// What the notifications about the pinned trip should say now, encoded as
/// [trainplanner_core::widget::PinNews::encode_with] describes: the live news (its key is
/// "keep" when the live info didn't load, so a notification already showing stays as it is),
/// then the get-off alert, which needs no API key. `base` is the app's own folder; the pinned
/// trip is in the city's.
pub fn alerts_text(base: &Path) -> String {
    let city_dir = use_city(base);
    let dir = city_dir.as_path();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let key = read(LIVE_KEY_FILE).trim().to_string();
    let Some(mut trip) = CurrentTrip::decode(&read(CURRENT_FILE)) else {
        return PinNews::default().encode_with(&GetOff::default());
    };
    let (date, now) = local_now();
    if drop_ended_pin(dir, &trip, date, now) {
        return PinNews::default().encode_with(&GetOff::default());
    }
    let settings = Settings::decode(&std::fs::read_to_string(base.join(SETTINGS_FILE)).unwrap_or_default());
    let before = settings.get_off_minutes * 60;
    let mut loaded = loaded_session(dir, true);
    let mut empty = Session::default();
    let session = loaded.as_mut().map(|l| &mut l.1).unwrap_or(&mut empty);
    session.set_settings(settings);
    if !live_on() {
        // No live news without a key: only the get-off alerts, on timetable times, and a look
        // once the trip is over to take the pin off.
        let refresh_in = till_unpin(&trip, date, now);
        let g = get_off(session, &trip, date, now, None, before);
        return PinNews { refresh_in, ..Default::default() }.encode_with(&g);
    }
    let when = pinned_news(session, &trip, date, now, None);
    let feed = if when.refresh_in == WATCH_EVERY { Some(live_info(&key, rides_bus(&trip))) } else { None };
    if let Some(Ok(feed)) = &feed {
        note_late(dir, &mut trip, session, date, now, feed);
    }
    let news = match &feed {
        None => when,
        Some(Ok(feed)) => pinned_news(session, &trip, date, now, Some(feed)),
        Some(Err(())) => PinNews { key: "keep".into(), ..when },
    };
    let g = get_off(session, &trip, date, now, feed.as_ref().and_then(|f| f.as_ref().ok()), before);
    log::info!("pin alerts: {:?} {} / {:?}", news.key, news.title, g.key);
    news.encode_with(&g)
}

/// Seconds until the pinned `trip` comes off, half an hour after it arrives, plus a minute.
fn till_unpin(trip: &CurrentTrip, today: trainplanner_core::Date, now: i32) -> i32 {
    let now_on = now + (today.0 - trip.date.0) * 24 * 3600;
    (trip.arrive_at + trip.late_by + trainplanner_core::current::KEEP_AFTER_ARRIVAL - now_on).max(0) + 60
}

/// Keeps how late `feed` says the pinned `trip` now runs, in the pin's own file, so it
/// isn't taken off (nor its alerts and widget stopped) while the train is still going.
///
/// The live info can take a while to come, and the trip may have been unpinned, or another
/// pinned, meanwhile: then the file is left alone.
fn note_late(dir: &Path, trip: &mut CurrentTrip, session: &mut Session, date: trainplanner_core::Date, now: i32, feed: &LiveFeed) {
    let Some(late) = trainplanner_core::widget::pinned_late(session, trip, date, now, feed) else { return };
    if late == trip.late_by {
        return;
    }
    let _file = pin_file();
    let kept = still_pinned(dir, trip);
    trip.late_by = late;
    if !kept {
        return;
    }
    if let Err(e) = std::fs::write(dir.join(CURRENT_FILE), trip.encode()) {
        log::warn!("pin: couldn't keep how late it is: {e}");
    }
}

/// Held while the pin's file is written or deleted, by the app or in the background.
static PIN_FILE: Mutex<()> = Mutex::new(());

fn pin_file() -> std::sync::MutexGuard<'static, ()> {
    PIN_FILE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether `trip` is still the one in the pin's file, however late it was last known to run.
/// Call it holding [pin_file].
fn still_pinned(dir: &Path, trip: &CurrentTrip) -> bool {
    let kept = CurrentTrip::decode(&std::fs::read_to_string(dir.join(CURRENT_FILE)).unwrap_or_default());
    kept.is_some_and(|k| CurrentTrip { late_by: trip.late_by, ..k } == *trip)
}

/// Keeps `trip` as the pinned one, or with None takes the pin off.
pub fn keep_pin(dir: &Path, trip: Option<&CurrentTrip>) {
    let _file = pin_file();
    let path = dir.join(CURRENT_FILE);
    let _ = match trip {
        Some(t) => std::fs::write(path, t.encode()),
        None => std::fs::remove_file(path),
    };
}

/// Takes the pin off (deletes its file) once the trip is over, half an hour after it arrives,
/// so the app and the widget go back to the saved trip even when the app isn't open. A trip
/// pinned after it was already over is left for the app, which keeps it on purpose.
fn drop_ended_pin(dir: &Path, trip: &CurrentTrip, today: trainplanner_core::Date, now: i32) -> bool {
    if trip.is_current(today, now) {
        return false;
    }
    let path = dir.join(CURRENT_FILE);
    let pinned_at = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| local_at(d.as_secs() as libc::time_t));
    let Some((day, secs)) = pinned_at else { return false };
    if !trip.is_current(day, secs) {
        return false;
    }
    let _file = pin_file();
    if !still_pinned(dir, trip) {
        return false;
    }
    log::info!("pin over, taking it off: {}", trip.summary());
    std::fs::remove_file(&path).is_ok()
}

/// What the notification about the saved trips should say now, encoded as
/// [trainplanner_core::widget::PinNews::encode] describes: news on the next train of each
/// saved trip (home to work first, once set) while a window from Settings > Alerts for saved
/// trips is open; otherwise when to look again (0: not at all). `base` is the app's own
/// folder; the trips are in the city's.
pub fn saved_alerts_text(base: &Path) -> String {
    use trainplanner_core::savedwatch::{saved_news, SavedWatch};
    let city_dir = use_city(base);
    let dir = city_dir.as_path();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let settings = Settings::decode(&std::fs::read_to_string(base.join(SETTINGS_FILE)).unwrap_or_default());
    let key = read(LIVE_KEY_FILE).trim().to_string();
    let mut trips = Vec::new();
    let home_work = trainplanner_core::home::HomeWork::decode(&read(HOME_FILE));
    if home_work.is_set() {
        trips.push(home_work.trip());
    }
    // Trips by public transport between stops: the ones whose next train can be watched.
    for f in favourites::decode(&read(FAVOURITES_FILE)).into_iter().filter(|f| f.by_train()) {
        if !trips.iter().any(|t| t.from == f.from && t.to == f.to) {
            trips.push(f);
        }
    }
    if settings.saved_watch == SavedWatch::Off || trips.is_empty() || !live_on() {
        return PinNews::default().encode();
    }
    let (date, now) = local_now();
    let Some(back) = settings.saved_watch.open_at(date, now) else {
        return PinNews { refresh_in: settings.saved_watch.next_in(date, now), ..Default::default() }.encode();
    };
    let mut loaded = loaded_session(dir, true);
    let mut empty = Session::default();
    let session = loaded.as_mut().map(|l| &mut l.1).unwrap_or(&mut empty);
    session.set_settings(settings);
    let news = match live_info(&key, false) {
        Ok(feed) => saved_news(session, &trips, back, date, now, &feed),
        Err(()) => PinNews { key: "keep".into(), refresh_in: trainplanner_core::savedwatch::WATCH_EVERY, ..Default::default() },
    };
    log::info!("saved alerts: {:?} {}", news.key, news.title);
    news.encode()
}

/// Called by SavedAlerts.nativeCheck(String dataDir).
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_SavedAlerts_nativeCheck<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, dir: JString<'l>) -> jstring {
    let dir: String = match env.get_string(&dir) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let text = std::panic::catch_unwind(|| saved_alerts_text(Path::new(&dir))).unwrap_or_else(|_| PinNews::default().encode());
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Called by PinAlerts.nativeCheck(String dataDir).
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_PinAlerts_nativeCheck<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, dir: JString<'l>) -> jstring {
    let dir: String = match env.get_string(&dir) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let text = std::panic::catch_unwind(|| alerts_text(Path::new(&dir))).unwrap_or_else(|_| PinNews::default().encode_with(&GetOff::default()));
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// A widget's lines for the pinned trip while there is one, else for the saved trip it shows
/// (the way back when `reverse`) with up to `rows` trains, encoded as
/// [trainplanner_core::widget::WidgetView::encode] describes. `base` is the app's own
/// folder; the trips and timetable are in the city's.
pub fn widget_text(base: &Path, reverse: bool, rows: usize) -> String {
    let city_dir = use_city(base);
    let dir = city_dir.as_path();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let saved = favourites::decode(&read(FAVOURITES_FILE));
    let home_work = trainplanner_core::home::HomeWork::decode(&read(HOME_FILE));
    let (favs, choice) = trainplanner_core::home::widget_trip(&saved, &home_work, &read(WIDGET_TRIP_FILE));
    let settings = Settings::decode(&std::fs::read_to_string(base.join(SETTINGS_FILE)).unwrap_or_default());
    let key = read(LIVE_KEY_FILE).trim().to_string();
    let (date, now) = local_now();
    let mut pinned = CurrentTrip::decode(&read(CURRENT_FILE)).filter(|c| !drop_ended_pin(dir, c, date, now) && c.is_current(date, now));
    let wanted = !favs.is_empty() || pinned.is_some();

    let mut loaded = loaded_session(dir, wanted);
    let mut empty = Session::default();
    let session = loaded.as_mut().map(|l| &mut l.1).unwrap_or(&mut empty);
    session.set_settings(settings);
    // Live info is only for today's trains (or a pinned trip under way across midnight).
    let live_wanted = match &pinned {
        Some(c) => c.now_on(date, now).is_some(),
        None => !favs.is_empty(),
    };
    let buses = pinned.as_ref().is_some_and(rides_bus);
    let live = if !live_on() || !live_wanted || !session.has_feed() { None } else { Some(live_info(&key, buses)) };
    let state = match &live {
        None => LiveState::Off,
        Some(Err(())) => LiveState::Failed,
        Some(Ok(f)) => LiveState::Loaded(f),
    };
    if let (Some(c), Some(Ok(f))) = (pinned.as_mut(), &live) {
        note_late(dir, c, session, date, now, f);
    }
    let reverse = widget_reverse(dir, &settings, reverse, date, now);
    let mut view = match &pinned {
        Some(c) => pinned_view(session, c, date, now, state),
        None => widget_view(session, &favs, choice, reverse, rows, date, now, state),
    };
    let info = super::update::read_info(dir);
    view.warning = freshness::warning(info.as_ref(), date, super::update::now_unix(), "in the app's Settings").unwrap_or_default();
    view.encode()
}

/// Called by Widgets.nativeView(String dataDir, boolean reverse, int rows).
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_Widgets_nativeView<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    dir: JString<'l>,
    reverse: jboolean,
    rows: jint,
) -> jstring {
    let dir: String = match env.get_string(&dir) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let rows = rows.clamp(1, trainplanner_core::widget::ROWS_BOARD as jint) as usize;
    let text = std::panic::catch_unwind(|| widget_text(Path::new(&dir), reverse != 0, rows))
        .unwrap_or_else(|_| "ATP\u{1e}\u{1e}0\u{1e}\u{1e}0\u{1e}message\u{1e}Something went wrong working out the next departures.".into());
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// The widgets' colours in the look chosen in Settings, encoded as
/// [trainplanner_core::look::WidgetLook::encode] describes. `night` is whether the phone is
/// in its dark colours, for the looks that follow it.
pub fn look_text(dir: &Path, night: bool) -> String {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let look = LOOKS[look_from(&read(LOOK_FILE), &read(LAYOUT_FILE))];
    widget_look(look, night).encode()
}

/// Called by Widgets.nativeLook(String dataDir, boolean night).
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_Widgets_nativeLook<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    dir: JString<'l>,
    night: jboolean,
) -> jstring {
    let dir: String = match env.get_string(&dir) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let text = std::panic::catch_unwind(|| look_text(Path::new(&dir), night != 0)).unwrap_or_else(|_| widget_look("old", true).encode());
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

static VM: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static ACTIVITY: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Keeps the Java VM and the app's activity, so [refresh] can reach the widget.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn set_java(vm: *mut c_void, activity: *mut c_void) {
    VM.store(vm, Ordering::Relaxed);
    ACTIVITY.store(activity, Ordering::Relaxed);
}

/// Asks any widgets on the home screen, of every size, to redraw. Does nothing off Android or
/// when there are none; a failure is only logged, since the widgets also refresh by themselves.
pub fn refresh() {
    if let Err(e) = call_static("au.trainplanner.rust.Widgets", "refreshAll", None) {
        log::warn!("widget refresh: {e}");
    }
}

/// Asks to show notifications, on Android 13 and later, when not allowed yet.
pub fn pin_alerts_ask() {
    if let Err(e) = call_static("au.trainplanner.rust.PinAlerts", "ask", None) {
        log::warn!("notifications: {e}");
    }
}

/// Starts watching the pinned trip for delays and alerts (asking to show notifications the
/// first time, on Android 13 and later), or stops and clears its notification.
pub fn pin_alerts(on: bool, ask: bool) {
    let result = if on {
        let asked = if ask { call_static("au.trainplanner.rust.PinAlerts", "ask", None) } else { Ok(()) };
        asked.and(call_static("au.trainplanner.rust.PinAlerts", "start", None))
    } else {
        call_static("au.trainplanner.rust.PinAlerts", "stop", None)
    };
    if let Err(e) = result {
        log::warn!("pin alerts: {e}");
    }
}

/// Calls `class.method(Context)`, or `class.method(Context, boolean)` when `flag` is given,
/// on one of the app's own Java classes. Does nothing off Android.
#[cfg_attr(target_os = "ios", allow(unreachable_code, unused_variables))]
pub fn call_static(class: &str, method: &str, flag: Option<bool>) -> Result<(), String> {
    #[cfg(target_os = "ios")]
    return super::ios::call(class, method, flag.map_or(super::ios::Arg::None, super::ios::Arg::Flag)).map(|_| ());
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return Ok(());
    }
    // SAFETY: both pointers come from the running NativeActivity and live as long as it.
    let vm = unsafe { jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(activity as jni::sys::jobject) };
    // The app's own classes are found through its class loader, not from a native thread.
    let result = (|| -> jni::errors::Result<()> {
        let loader = env.call_method(&activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
        let name = env.new_string(class)?;
        let class = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?;
        let class = JClass::from(class);
        match flag {
            None => env.call_static_method(&class, method, "(Landroid/content/Context;)V", &[JValue::Object(&activity)])?,
            Some(b) => env.call_static_method(
                &class,
                method,
                "(Landroid/content/Context;Z)V",
                &[JValue::Object(&activity), JValue::Bool(b as u8)],
            )?,
        };
        Ok(())
    })();
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.map_err(|e| e.to_string())
}

/// Calls `class.method(Context, String)` on the app's own class with `text`.
#[cfg_attr(target_os = "ios", allow(unreachable_code, unused_variables))]
pub fn call_static_text(class: &str, method: &str, text: &str) -> Result<(), String> {
    #[cfg(target_os = "ios")]
    return super::ios::call(class, method, super::ios::Arg::Text(text)).map(|_| ());
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return Ok(());
    }
    // SAFETY: both pointers come from the running NativeActivity and live as long as it.
    let vm = unsafe { jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(activity as jni::sys::jobject) };
    let result = (|| -> jni::errors::Result<()> {
        let loader = env.call_method(&activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
        let name = env.new_string(class)?;
        let class = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?;
        let class = JClass::from(class);
        let text = env.new_string(text)?;
        env.call_static_method(&class, method, "(Landroid/content/Context;Ljava/lang/String;)V", &[JValue::Object(&activity), JValue::Object(&text)])?;
        Ok(())
    })();
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.map_err(|e| e.to_string())
}

/// Opens `url` in the phone's browser. Does nothing off Android.
#[cfg_attr(target_os = "ios", allow(unreachable_code, unused_variables))]
pub fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "ios")]
    return super::ios::open_url(url);
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return Ok(());
    }
    // SAFETY: both pointers come from the running NativeActivity and live as long as it.
    let vm = unsafe { jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(activity as jni::sys::jobject) };
    let result = (|| -> jni::errors::Result<()> {
        let text = env.new_string(url)?;
        let uri = env
            .call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&text)])?
            .l()?;
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;Landroid/net/Uri;)V",
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        // FLAG_ACTIVITY_NEW_TASK, since this may run off the UI thread.
        env.call_method(&intent, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(0x1000_0000)])?;
        env.call_method(&activity, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    })();
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.map_err(|e| e.to_string())
}

/// Calls `class.method(Context)` that returns a String, on one of the app's own Java
/// classes. Empty off Android.
#[cfg_attr(target_os = "ios", allow(unreachable_code, unused_variables))]
pub fn call_static_string(class: &str, method: &str) -> Result<String, String> {
    #[cfg(target_os = "ios")]
    return super::ios::call(class, method, super::ios::Arg::None);
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return Ok(String::new());
    }
    // SAFETY: both pointers come from the running NativeActivity and live as long as it.
    let vm = unsafe { jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(activity as jni::sys::jobject) };
    let result = (|| -> jni::errors::Result<String> {
        let loader = env.call_method(&activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
        let name = env.new_string(class)?;
        let class = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?;
        let class = JClass::from(class);
        let out = env.call_static_method(&class, method, "(Landroid/content/Context;)Ljava/lang/String;", &[JValue::Object(&activity)])?.l()?;
        if out.is_null() {
            return Ok(String::new());
        }
        let s: String = env.get_string(&JString::from(out))?.into();
        Ok(s)
    })();
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.map_err(|e| e.to_string())
}

/// Calls `class.method(Context, String)` that returns a String, on one of the app's own
/// Java classes. Empty off Android.
#[cfg_attr(target_os = "ios", allow(unreachable_code, unused_variables))]
pub fn call_static_string_arg(class: &str, method: &str, arg: &str) -> Result<String, String> {
    #[cfg(target_os = "ios")]
    return super::ios::call(class, method, super::ios::Arg::Text(arg));
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return Ok(String::new());
    }
    // SAFETY: both pointers come from the running NativeActivity and live as long as it.
    let vm = unsafe { jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(activity as jni::sys::jobject) };
    let result = (|| -> jni::errors::Result<String> {
        let loader = env.call_method(&activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
        let name = env.new_string(class)?;
        let class = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?;
        let class = JClass::from(class);
        let arg = env.new_string(arg)?;
        let out = env
            .call_static_method(
                &class,
                method,
                "(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&activity), JValue::Object(&arg)],
            )?
            .l()?;
        if out.is_null() {
            return Ok(String::new());
        }
        let s: String = env.get_string(&JString::from(out))?.into();
        Ok(s)
    })();
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.map_err(|e| e.to_string())
}

/// Which way the widget shows its saved trip. The flip button turns it round; with
/// "Way back from" set, it goes the way back from that hour, and a flip lasts only until the
/// next switch (midnight or that hour). `flipped` is the flip button's state, which
/// widget_flip.txt remembers as "unflipped" at each switch.
fn widget_reverse(dir: &Path, settings: &Settings, flipped: bool, date: Date, now: Seconds) -> bool {
    if settings.way_back_from == 0 {
        return flipped;
    }
    let file = dir.join("widget_flip.txt");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let mut parts = text.split_whitespace();
    let base = parts.next().map(|b| b == "1");
    let since = parts.next().and_then(|t| t.parse::<i64>().ok()).unwrap_or(i64::MIN);
    let switched = date.0 as i64 * 86_400 + settings.way_switched_at(now) as i64;
    let base = match base {
        Some(b) if since >= switched => b,
        _ => {
            let at = date.0 as i64 * 86_400 + now as i64;
            let _ = std::fs::write(&file, format!("{} {at}", if flipped { 1 } else { 0 }));
            flipped
        }
    };
    settings.way_back_at(now) ^ (flipped != base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A trip unpinned, or another pinned, while the alerts were downloading its live info.
    #[test]
    fn how_late_a_trip_is_isnt_kept_once_its_unpinned() {
        use trainplanner_core::{gtfs::*, live::TripDelay};
        let dir = std::env::temp_dir().join(format!("pin-late-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let day = Date::from_ymd(2026, 12, 14);
        let stop = |id: &str| Stop { id: id.into(), name: id.into(), parent: None, location_type: 1, lat: f64::NAN, lon: f64::NAN, platform: String::new() };
        let at = |stop: u32, t: i32| StopTime { stop, arrival: t, departure: t };
        let mut s = Session::default();
        s.set_feed(Arc::new(Feed {
            stops: vec![stop("Pear"), stop("Sage")],
            routes: vec![Route { id: "A".into(), short_name: "A".into(), long_name: "A".into(), color: None, mode: Mode::Train }],
            trips: vec![Trip { id: "x".into(), route: 0, service: 0, headsign: "Sage".into() }],
            stop_times: vec![vec![at(0, 28_800), at(1, 30_600)]].into(),
            services: vec!["S".into()],
            calendars: vec![Calendar { service: 0, days: 0x7f, start: day, end: day }],
            ..Default::default()
        }));
        let v = s.plan_trains(day, "Pear", "Sage", 28_000, false, 1).unwrap().remove(0);
        let pin = CurrentTrip {
            from: "Pear".into(),
            to: "Sage".into(),
            time: 28_000,
            date: day,
            label: v.label.clone(),
            depart_at: v.depart_at,
            arrive_at: v.arrive_at,
            trips: v.trip_ids.clone(),
            rides: vec![],
            ride_only: false,
            ride_label: String::new(),
            late_by: 0,
        };
        let mut feed = LiveFeed::default();
        feed.delays.insert("x".into(), TripDelay { next: Some(300), ..Default::default() });
        let kept = || CurrentTrip::decode(&std::fs::read_to_string(dir.join(CURRENT_FILE)).unwrap_or_default());
        keep_pin(&dir, Some(&pin));
        note_late(&dir, &mut pin.clone(), &mut s, day, 28_700, &feed);
        assert_eq!(kept().unwrap().late_by, 300);
        // Read by the alerts, then unpinned in the app.
        keep_pin(&dir, None);
        let mut read = pin.clone();
        note_late(&dir, &mut read, &mut s, day, 28_700, &feed);
        assert_eq!((kept(), read.late_by), (None, 300));
        // Or another pinned in its place.
        let other = CurrentTrip { label: "another".into(), ..pin.clone() };
        keep_pin(&dir, Some(&other));
        note_late(&dir, &mut pin.clone(), &mut s, day, 28_700, &feed);
        assert_eq!(kept(), Some(other));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn handing_over_live_info_doesnt_wait_for_a_download() {
        let _downloading = DOWNLOADING.lock().unwrap_or_else(|e| e.into_inner());
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            offer_live(&LiveFeed::default(), false);
            let _ = done.send(());
        });
        assert!(wait.recv_timeout(Duration::from_secs(10)).is_ok());
    }

    #[test]
    fn an_ended_pin_comes_off_unless_it_was_pinned_after_it_ended() {
        let dir = std::env::temp_dir().join(format!("pin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (today, now) = local_now();
        // Two days ago, getting in after midnight; pinned two days ago, so then still current.
        let trip = CurrentTrip {
            from: "Westall".into(),
            to: "Upfield".into(),
            time: 0,
            date: today.add_days(-2),
            label: "direct".into(),
            depart_at: 24 * 3600,
            arrive_at: 25 * 3600,
            trips: Vec::new(),
            rides: Vec::new(),
            ride_only: false,
            ride_label: String::new(),
            late_by: 0,
        };
        let path = dir.join(CURRENT_FILE);
        let pin = |age: Duration| {
            std::fs::write(&path, trip.encode()).unwrap();
            let f = std::fs::File::options().write(true).open(&path).unwrap();
            f.set_modified(SystemTime::now() - age).unwrap();
        };
        pin(Duration::from_secs(2 * 24 * 3600));
        assert!(drop_ended_pin(&dir, &trip, today, now));
        assert!(!path.exists());
        // Pinned just now, after it was over: the app keeps it on purpose.
        pin(Duration::ZERO);
        assert!(!drop_ended_pin(&dir, &trip, today, now));
        assert!(path.exists());
        assert_eq!(till_unpin(&trip, today.add_days(-2), 23 * 3600), 2 * 3600 + 30 * 60 + 60);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_widgets_take_the_look_chosen_in_settings() {
        let dir = std::env::temp_dir().join(format!("look-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = |night| look_text(&dir, night).split('\u{1f}').next().unwrap_or_default().to_string();
        assert_eq!(key(false), "navy");
        std::fs::write(dir.join(LOOK_FILE), "board").unwrap();
        assert_eq!(key(true), "board");
        std::fs::write(dir.join(LOOK_FILE), "home").unwrap();
        assert_eq!((key(false).as_str(), key(true).as_str()), ("light", "dark"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
