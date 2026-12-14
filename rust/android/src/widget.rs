//! The home-screen widget's Rust side: the pinned trip while there is one, else the next
//! trains for a saved trip. The widget itself is a small Java class
//! (java/au/trainplanner/rust/TripWidget.java) that build-apk.sh adds to the APK; it calls
//! [Java_au_trainplanner_rust_TripWidget_nativeView] for the lines to show, and the app calls
//! [refresh] so the widget redraws when saved trips, settings or the timetable change.
//! [call_static] is also how the app reaches the timetable job (see update.rs).

use super::{download_live, local_now, CACHE_FILE, CURRENT_FILE, FAVOURITES_FILE, LIVE_KEY_FILE, SETTINGS_FILE, WIDGET_TRIP_FILE};
use jni::objects::{JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jstring};
use jni::JNIEnv;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};
use trainplanner_core::current::CurrentTrip;
use trainplanner_core::live::LiveFeed;
use trainplanner_core::{favourites, freshness};
use trainplanner_core::session::Session;
use trainplanner_core::settings::Settings;
use trainplanner_core::widget::{pinned_news, pinned_view, widget_view, LiveState, PinNews, WATCH_EVERY};
use trainplanner_core::Feed;

/// The timetable loaded for the widget, kept while the app's process lives, with the time
/// the saved timetable file was written so a new download is picked up.
static LOADED: Mutex<Option<(SystemTime, Session)>> = Mutex::new(None);

/// The last live info the widget downloaded, kept briefly: a pinned trip redraws the widget
/// every minute, and the feeds don't need fetching that often.
static LIVE: Mutex<Option<(Instant, LiveFeed)>> = Mutex::new(None);
const LIVE_KEEP_SECS: u64 = 110;

fn live_info(key: &str) -> Result<LiveFeed, ()> {
    let mut kept = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, feed)) = kept.as_ref() {
        if at.elapsed().as_secs() < LIVE_KEEP_SECS {
            return Ok(feed.clone());
        }
    }
    let feed = download_live(key).map_err(|e| log::warn!("widget: live info: {e}"))?;
    *kept = Some((Instant::now(), feed.clone()));
    Ok(feed)
}

/// The timetable for the widget and the pinned trip's alerts, loaded when `wanted` and the
/// saved timetable is newer than the one kept. None when there's no timetable.
fn loaded_session(dir: &Path, wanted: bool) -> std::sync::MutexGuard<'static, Option<(SystemTime, Session)>> {
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    let cache = dir.join(CACHE_FILE);
    let stamp = std::fs::metadata(&cache).and_then(|m| m.modified()).ok();
    if stamp.is_none() {
        *loaded = None;
    } else if wanted && loaded.as_ref().map(|l| l.0) != stamp {
        *loaded = None;
        match Feed::load_cache(&cache) {
            Ok(feed) => {
                let mut s = Session::default();
                s.set_feed(Arc::new(feed));
                *loaded = stamp.map(|t| (t, s));
            }
            Err(e) => log::warn!("widget: couldn't load the timetable: {e}"),
        }
    }
    loaded
}

/// What a notification about the pinned trip should say now, encoded as
/// [trainplanner_core::widget::PinNews::encode] describes. The key is "keep" when the live
/// info didn't load, so a notification already showing stays as it is.
pub fn alerts_text(dir: &Path) -> String {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let key = read(LIVE_KEY_FILE).trim().to_string();
    let Some(trip) = CurrentTrip::decode(&read(CURRENT_FILE)) else {
        return PinNews::default().encode();
    };
    if key.is_empty() {
        return PinNews::default().encode();
    }
    let (date, now) = local_now();
    let mut loaded = loaded_session(dir, true);
    let mut empty = Session::default();
    let session = loaded.as_mut().map(|l| &mut l.1).unwrap_or(&mut empty);
    session.set_settings(Settings::decode(&read(SETTINGS_FILE)));
    let when = pinned_news(session, &trip, date, now, None);
    if when.refresh_in != WATCH_EVERY {
        return when.encode();
    }
    let news = match live_info(&key) {
        Ok(feed) => pinned_news(session, &trip, date, now, Some(&feed)),
        Err(()) => PinNews { key: "keep".into(), ..when },
    };
    log::info!("pin alerts: {:?} {}", news.key, news.title);
    news.encode()
}

/// Called by PinAlerts.nativeCheck(String dataDir).
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_PinAlerts_nativeCheck<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, dir: JString<'l>) -> jstring {
    let dir: String = match env.get_string(&dir) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let text = std::panic::catch_unwind(|| alerts_text(Path::new(&dir))).unwrap_or_else(|_| PinNews::default().encode());
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// The widget's lines for the pinned trip while there is one, else for the saved trip it shows
/// (the way back when `reverse`), encoded as [trainplanner_core::widget::WidgetView::encode]
/// describes.
pub fn widget_text(dir: &Path, reverse: bool) -> String {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let favs = favourites::decode(&read(FAVOURITES_FILE));
    let choice = read(WIDGET_TRIP_FILE).trim().parse::<usize>().unwrap_or(0);
    let settings = Settings::decode(&read(SETTINGS_FILE));
    let key = read(LIVE_KEY_FILE).trim().to_string();
    let (date, now) = local_now();
    let pinned = CurrentTrip::decode(&read(CURRENT_FILE)).filter(|c| c.is_current(date, now));
    let wanted = !favs.is_empty() || pinned.is_some();

    let mut loaded = loaded_session(dir, wanted);
    let mut empty = Session::default();
    let session = loaded.as_mut().map(|l| &mut l.1).unwrap_or(&mut empty);
    session.set_settings(settings);
    // Live info is only for today's trains (or a pinned trip from yesterday past midnight).
    let live_wanted = match &pinned {
        Some(c) => (0..=1).contains(&(date.0 - c.date.0)),
        None => !favs.is_empty(),
    };
    let live = if key.is_empty() || !live_wanted || !session.has_feed() { None } else { Some(live_info(&key)) };
    let state = match &live {
        None => LiveState::Off,
        Some(Err(())) => LiveState::Failed,
        Some(Ok(f)) => LiveState::Loaded(f),
    };
    let mut view = match &pinned {
        Some(c) => pinned_view(session, c, date, now, state),
        None => widget_view(session, &favs, choice, reverse, date, now, state),
    };
    let info = super::update::read_info(dir);
    view.warning = freshness::warning(info.as_ref(), date, super::update::now_unix(), "in the app's Settings").unwrap_or_default();
    view.encode()
}

/// Called by TripWidget.nativeView(String dataDir, boolean reverse).
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_TripWidget_nativeView<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    dir: JString<'l>,
    reverse: jboolean,
) -> jstring {
    let dir: String = match env.get_string(&dir) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let text = std::panic::catch_unwind(|| widget_text(Path::new(&dir), reverse != 0))
        .unwrap_or_else(|_| "Trains (Rust)\u{1e}\u{1e}0\u{1e}\u{1e}0\u{1e}message\u{1e}Something went wrong working out the trains.".into());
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

/// Asks any widgets on the home screen to redraw. Does nothing off Android or when there are
/// none; a failure is only logged, since the widget also refreshes by itself.
pub fn refresh() {
    if let Err(e) = call_static("au.trainplanner.rust.TripWidget", "refreshAll", None) {
        log::warn!("widget refresh: {e}");
    }
}

/// Starts watching the pinned trip for delays and alerts (asking to show notifications the
/// first time, on Android 13 and later), or stops and clears its notification.
pub fn pin_alerts(on: bool) {
    let result = if on {
        call_static("au.trainplanner.rust.PinAlerts", "ask", None).and(call_static("au.trainplanner.rust.PinAlerts", "start", None))
    } else {
        call_static("au.trainplanner.rust.PinAlerts", "stop", None)
    };
    if let Err(e) = result {
        log::warn!("pin alerts: {e}");
    }
}

/// Calls `class.method(Context)`, or `class.method(Context, boolean)` when `flag` is given,
/// on one of the app's own Java classes. Does nothing off Android.
pub fn call_static(class: &str, method: &str, flag: Option<bool>) -> Result<(), String> {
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

/// Calls `class.method(Context)` that returns a String, on one of the app's own Java
/// classes. Empty off Android.
pub fn call_static_string(class: &str, method: &str) -> Result<String, String> {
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
