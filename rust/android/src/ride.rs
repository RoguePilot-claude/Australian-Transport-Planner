//! Spoken directions while riding a bike or scooter route (core/src/guidance.rs).
//!
//! On Android, java/au/trainplanner/rust/RideGuide.java is a foreground service: it keeps
//! going with the screen off or the phone in a pocket, takes a GPS fix each second, hands it
//! to [fix] through `RideGuide.nativeFix`, shows the first line it gets back in its
//! notification and says the rest with Android's text to speech (as navigation, so music
//! turns down while it speaks). On iPhone, the app follows the ride while it's open, from
//! the same location it shows on the map ([tick]), and speaks with AVSpeechSynthesizer.
//!
//! A ride can have two parts (riding to a station, then from the station you get off at):
//! after the first, it waits until you're back near the route's next part, then goes on.
//! When you leave the route, it plans again from where you are, with the same kind of
//! route, at most every 15 seconds.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trainplanner_core::bikes::{BikeMap, BikeRoute};
use trainplanner_core::geo;
use trainplanner_core::guidance::{Fix, Guide, NavView, Navigator};
use trainplanner_core::map::LatLon;
use trainplanner_core::streets::Streets;

struct Part {
    route: BikeRoute,
    end_text: String,
}

struct Ride {
    streets: Arc<Streets>,
    parts: Vec<Part>,
    current: usize,
    /// None while waiting for the next part (on the train).
    nav: Option<Navigator>,
    max_ride_m: Option<f64>,
    planned_again: Option<Instant>,
    banner: String,
    /// Said but not yet handed to the speech (the start, before the first fix).
    pending: Vec<String>,
    done: bool,
    /// The train part, for the riding screen: "Train from Clayton at 8:10, platform 2".
    train: String,
    /// Off the route and planning a new way, until back on one.
    rerouting: bool,
    /// The last position and when it came, and the speed worked out, m/s.
    last: Option<(LatLon, Instant)>,
    speed: Option<f64>,
}

/// What the riding screen shows.
#[derive(Clone, Debug, Default)]
pub struct Screen {
    pub view: Option<NavView>,
    /// Speed now, m/s, once known.
    pub speed: Option<f64>,
    /// Seconds of riding left, at the speed you're going (or the route's).
    pub seconds_left: Option<f64>,
    pub rerouting: bool,
    /// On the train, between the two parts of a ride.
    pub waiting: bool,
    pub train: String,
    pub motor: bool,
    /// Which ride of the trip this is (0 first), of how many.
    pub part: usize,
    pub parts: usize,
}

/// Spoken directions muted from the riding screen (the screen still shows them).
static MUTED: AtomicBool = AtomicBool::new(false);

pub fn set_muted(on: bool) {
    // Muted now: what's being said stops too, not only what comes next.
    if !MUTED.swap(on, Ordering::Relaxed) && on && self::on() {
        speech("hush");
    }
}

/// The app's window is gone. If it was closed rather than taken away by Android for a while,
/// directions end with it: nothing would be left on screen to end them from.
#[cfg(target_os = "android")]
pub fn app_closed() {
    if on() {
        speech("closed");
    }
}

/// RideGuide's `stop` (ends directions) or `hush` (stops only what's being said).
fn speech(method: &str) {
    if let Err(e) = super::widget::call_static("au.trainplanner.rust.RideGuide", method, None) {
        log::warn!("ride: {method}: {e}");
    }
}

pub fn muted() -> bool {
    MUTED.load(Ordering::Relaxed)
}

/// The riding screen's state now.
pub fn screen() -> Screen {
    let g = lock();
    let Some(r) = g.as_ref() else { return Screen::default() };
    let part = &r.parts[r.current.min(r.parts.len() - 1)];
    let view = r.nav.as_ref().map(|n| n.view());
    // The route's own speed, or yours once you're moving.
    let planned = if part.route.seconds > 0.0 { part.route.metres / part.route.seconds } else { 4.0 };
    let pace = r.speed.filter(|v| *v > 1.5).unwrap_or(planned);
    Screen {
        seconds_left: view.as_ref().map(|v| v.left_m / pace),
        view,
        speed: r.speed,
        rerouting: r.rerouting,
        waiting: r.nav.is_none() && !r.done,
        train: r.train.clone(),
        motor: part.route.rider.vehicle.motor(),
        part: r.current.min(r.parts.len() - 1),
        parts: r.parts.len(),
    }
}

static RIDE: Mutex<Option<Ride>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<Ride>> {
    RIDE.lock().unwrap_or_else(|e| e.into_inner())
}

fn start_of(r: &BikeRoute) -> Option<LatLon> {
    r.pieces.first().and_then(|p| p.1.first().copied())
}

fn end_of(r: &BikeRoute) -> Option<LatLon> {
    r.pieces.last().and_then(|p| p.1.last().copied())
}

/// Starts directions for `parts` (each ride and what's said on arriving), on `streets`, and
/// asks the phone to follow. Gives the first line to show.
pub fn start(streets: Arc<Streets>, parts: Vec<(BikeRoute, String)>, max_ride_m: Option<f64>, train: String) -> Result<String, String> {
    let bm = BikeMap::new(&streets).ok_or("This street map has no bike routes.")?;
    let first = parts.first().ok_or("No ride to guide.")?;
    let mut nav = Navigator::new(Guide::new(&bm, &first.0, &first.1));
    let mut pending = nav.start(max_ride_m);
    if parts.len() > 1 {
        pending.push("After the train, directions go on from the station you get off at.".into());
    }
    let banner = pending.first().cloned().unwrap_or_default();
    *lock() = Some(Ride {
        streets: streets.clone(),
        parts: parts.into_iter().map(|(route, end_text)| Part { route, end_text }).collect(),
        current: 0,
        nav: Some(nav),
        max_ride_m,
        planned_again: None,
        banner: banner.clone(),
        pending,
        done: false,
        train,
        rerouting: false,
        last: None,
        speed: None,
    });
    #[cfg(not(target_os = "ios"))]
    super::widget::call_static("au.trainplanner.rust.RideGuide", "start", None)?;
    #[cfg(target_os = "ios")]
    {
        super::location::follow(true);
        for line in take() {
            speak(&line);
        }
    }
    Ok(banner)
}

/// Stops the directions.
pub fn stop() {
    // The speech first: the ride itself can be held for a moment while a new way is found.
    speech("stop");
    *lock() = None;
}

/// Whether directions are on.
pub fn on() -> bool {
    lock().as_ref().is_some_and(|r| !r.done)
}

/// The line to show: the next thing to do and how far it is.
pub fn banner() -> String {
    lock().as_ref().map(|r| r.banner.clone()).unwrap_or_default()
}

/// What's waiting to be said.
pub fn take() -> Vec<String> {
    lock().as_mut().map(|r| std::mem::take(&mut r.pending)).unwrap_or_default()
}

/// A new position: what to say, and whether the ride is over.
pub fn fix(at: LatLon, accuracy_m: f64, speed_m_s: Option<f64>) -> (Vec<String>, bool) {
    let mut g = lock();
    let Some(ride) = g.as_mut() else { return (Vec::new(), true) };
    let mut speak = std::mem::take(&mut ride.pending);
    if ride.done {
        return (speak, true);
    }
    // Speed: the phone's, or worked out from the last position, smoothed.
    let now = Instant::now();
    let measured = speed_m_s.or_else(|| {
        let (p, t) = ride.last?;
        let dt = now.duration_since(t).as_secs_f64();
        (0.5..10.0).contains(&dt).then(|| geo::metres(p, at) / dt)
    });
    if accuracy_m <= 50.0 {
        ride.last = Some((at, now));
        if let Some(v) = measured {
            ride.speed = Some(match ride.speed {
                Some(old) => old * 0.6 + v * 0.4,
                None => v,
            });
        }
    }
    let f = Fix { at, accuracy_m, speed_m_s };
    if ride.nav.is_none() {
        // Waiting for the next part: back near where it starts.
        let part = &ride.parts[ride.current];
        let near = start_of(&part.route).is_some_and(|p| geo::metres(p, at) < 80.0);
        if !near {
            ride.banner = "Directions go on near the station you get off at".into();
            return (speak, false);
        }
        if let Some(bm) = BikeMap::new(&ride.streets) {
            let mut nav = Navigator::new(Guide::new(&bm, &part.route, &part.end_text));
            speak.push("Ride on.".into());
            speak.extend(nav.start(ride.max_ride_m));
            ride.nav = Some(nav);
        }
    }
    let Some(nav) = ride.nav.as_mut() else { return (speak, false) };
    let up = nav.update(&f);
    if !up.off_route {
        ride.rerouting = false;
    }
    speak.extend(up.speak);
    ride.banner = up.banner;
    if up.off_route && ride.planned_again.is_none_or(|t| t.elapsed() > Duration::from_secs(15)) {
        ride.planned_again = Some(Instant::now());
        ride.rerouting = true;
        let part = &ride.parts[ride.current];
        let rider = part.route.rider;
        let found = BikeMap::new(&ride.streets).and_then(|bm| {
            let to = end_of(&part.route)?;
            let r = bm.route(at, to, rider, geo::metres(at, to) * 2.5 + 3000.0)?;
            Some(Navigator::new(Guide::new(&bm, &r, &part.end_text)))
        });
        match found {
            Some(mut n) => {
                ride.rerouting = false;
                speak.push("Off the route. Here's a new one.".into());
                // The heading and the first turn, without the ride's length again.
                speak.extend(n.start(None).into_iter().skip(1));
                ride.nav = Some(n);
            }
            None => speak.push("Off the route, and there's no new route from here.".into()),
        }
    }
    if up.arrived {
        if ride.current + 1 < ride.parts.len() {
            ride.current += 1;
            ride.nav = None;
        } else {
            ride.done = true;
        }
    }
    (speak, ride.done)
}

/// On iPhone: the next position from the map's location, once a second while riding.
#[cfg(target_os = "ios")]
pub fn tick() {
    if !on() {
        return;
    }
    if let super::location::Fix::At(at, acc, age) = super::location::fix() {
        if age <= 5 {
            let (lines, done) = fix(at, acc, None);
            if !muted() {
                for line in lines {
                    speak(&line);
                }
            }
            if done {
                *lock() = None;
            }
        }
    }
}

#[cfg(target_os = "ios")]
fn speak(text: &str) {
    if let Err(e) = super::ios::call("RideGuide", "speak", super::ios::Arg::Text(text)) {
        log::warn!("ride: {e}");
    }
}

/// RideGuide.nativeFix(lat, lon, accuracy, speed): the line to show, then each thing to say,
/// one a line; a last line "#done" once the ride is over.
#[cfg(not(target_os = "ios"))]
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_RideGuide_nativeFix<'l>(
    env: jni::JNIEnv<'l>,
    _class: jni::objects::JClass<'l>,
    lat: jni::sys::jdouble,
    lon: jni::sys::jdouble,
    accuracy: jni::sys::jfloat,
    speed: jni::sys::jfloat,
) -> jni::sys::jstring {
    let (lines, done) = fix(LatLon::new(lat, lon), accuracy as f64, (speed >= 0.0).then_some(speed as f64));
    // Muted on the riding screen: shown, not said.
    let lines = if muted() { Vec::new() } else { lines };
    answer(env, lines, done)
}

/// RideGuide.nativeTake(): the line to show and what's waiting to be said (the start).
#[cfg(not(target_os = "ios"))]
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_RideGuide_nativeTake<'l>(env: jni::JNIEnv<'l>, _class: jni::objects::JClass<'l>) -> jni::sys::jstring {
    let lines = take();
    let done = lock().is_none();
    answer(env, lines, done)
}

/// RideGuide.nativeStopped(): the service stopped (its Stop button, or Android).
#[cfg(not(target_os = "ios"))]
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_RideGuide_nativeStopped(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    *lock() = None;
}

#[cfg(not(target_os = "ios"))]
fn answer(env: jni::JNIEnv, lines: Vec<String>, done: bool) -> jni::sys::jstring {
    let mut text = banner();
    for l in lines {
        text.push('\n');
        text.push_str(&l.replace('\n', " "));
    }
    if done {
        text.push_str("\n#done");
    }
    match env.new_string(text) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}
