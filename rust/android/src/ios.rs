//! The iPhone app. The same Rust code and Slint screens as on Android: here Slint runs on its
//! winit backend and draws with Skia on Metal, and this file stands in for the small Java
//! classes the Android app has (java/au/trainplanner/rust/). The app reaches those through
//! [crate::widget::call_static] and its siblings with a class and method name; on iOS they
//! come to [call], which does the same thing with Apple's frameworks:
//!
//! - Locator: where the phone is, with Core Location (asks "while using the app").
//! - PinAlerts and SavedAlerts: the pinned trip's and saved trips' news as local
//!   notifications, worked out by the same Rust as on Android ([crate::widget::alerts_text])
//!   while the app is open. iOS doesn't let an app wake itself every couple of minutes, so
//!   when ATP goes into the background the pinned trip's get-off alerts are booked ahead as
//!   notifications at their timetabled times; live delays only update while ATP is open.
//! - Share: the share sheet for the trip as text, and a new calendar event (EventKit UI).
//! - AppIcons: iOS's alternate app icons. Accessibility: the text size and dark mode.
//! - AccessBridge: VoiceOver, from the same list of what's on screen TalkBack gets
//!   (access.rs), as accessibility elements on the app's view.
//! - TimetableJob: the weekly timetable update, when the app opens on Wi-Fi (not on mobile
//!   data or Low Data Mode), since iOS has no job that runs whenever the app likes.
//! - Restart: iOS apps can't start themselves again, so switching city asks to close ATP.
//! - RideGuide: spoken directions while riding, with AVSpeechSynthesizer in Australian English
//!   (the app follows the ride while it's open; see ride.rs).
//! - Widgets: none yet on iOS (WidgetKit needs an App Group, which a free Apple ID can't sign).
//!
//! [main] is the app's entry point: the app's folders, notifications and lifecycle, then
//! [crate::run], which never returns on iOS (UIKit owns the main thread from then on).

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_location::{CLAuthorizationStatus, CLLocation, CLLocationManager, CLLocationManagerDelegate};
use objc2_foundation::{
    NSArray, NSDate, NSDictionary, NSError, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSOperationQueue, NSString,
    NSURL,
};
use objc2_ui_kit::{
    UIAccessibilityElement, UIAccessibilityScrollDirection, UIAccessibilityTraits, UIActivityViewController, UIApplication,
    UIApplicationState, UIUserInterfaceStyle, UIView, UIViewController, UIWindowScene,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions, UNNotificationRequest,
    UNNotificationResponse, UNNotificationSound, UNTimeIntervalNotificationTrigger, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What [call] passes on, like the Java methods' arguments after the Context.
pub enum Arg<'a> {
    None,
    Flag(bool),
    Text(&'a str),
}

/// The app's own folder (Application Support), as [crate::run] got it.
static BASE: OnceLock<PathBuf> = OnceLock::new();

fn base() -> PathBuf {
    BASE.get().cloned().unwrap_or_default()
}

/// The app's entry point on iOS: the clang link in rust/android/ios/build-ios.sh makes the
/// staticlib's `main` the executable's.
#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
    // Application Support is the app's own (like Android's files folder); Documents shows in
    // the Files app as On My iPhone > ATP, for "Import zip".
    let base = home.join("Library").join("Application Support");
    let documents = home.join("Documents");
    let _ = std::fs::create_dir_all(&base);
    let _ = std::fs::create_dir_all(&documents);
    keep_out_of_backups(&base);
    let _ = BASE.set(base.clone());
    let Some(mtm) = MainThreadMarker::new() else {
        log::error!("not on the main thread");
        return 1;
    };
    notifications_start(mtm);
    location::init(mtm);
    lifecycle_start();
    network::start();
    log::info!("ATP {} starting", crate::appcheck::own());
    if let Err(e) = crate::run(base, Some(documents)) {
        log::error!("app stopped: {e}");
        return 1;
    }
    0
}

/// iOS settings that the app's screens show differently from Android's: called once as the
/// window is made.
pub fn dress(ui: &crate::AppWindow) {
    use slint::ComponentHandle;
    ui.set_ios(true);
    WINDOW.with(|w| *w.borrow_mut() = Some(ui.as_weak()));
}

// ---------------------------------------------------------------------------------------
// The Java classes' iOS versions.

/// Does what `class.method` does on Android. Getters answer as the Java ones do; setters
/// answer "".
pub fn call(class: &str, method: &str, arg: Arg) -> Result<String, String> {
    let class = class.rsplit('.').next().unwrap_or(class);
    let text = || match &arg {
        Arg::Text(t) => *t,
        _ => "",
    };
    let flag = || matches!(arg, Arg::Flag(true));
    let ok = |_: ()| String::new();
    match (class, method) {
        ("Locator", "start") => on_main(location::start).map(ok),
        ("Locator", "state") => Ok(location::state()),
        ("Locator", "follow") => {
            let on = flag();
            on_main(move |mtm| location::follow(mtm, on)).map(ok)
        }
        ("Locator", "where") => Ok(location::here()),
        ("Locator", "openSettings") => on_main(|mtm| open_settings(mtm)).map(ok),
        ("PinAlerts", "ask") => {
            ask_notifications();
            Ok(String::new())
        }
        ("PinAlerts", "start") => {
            ask_notifications();
            alerts::start_pin();
            Ok(String::new())
        }
        ("PinAlerts", "stop") => {
            alerts::stop_pin();
            Ok(String::new())
        }
        // iOS delivers a notification booked for a time on time.
        ("PinAlerts", "exactAllowed") => Ok("1".into()),
        ("PinAlerts", "askExact") => Ok(String::new()),
        ("SavedAlerts", "start") => {
            alerts::start_saved();
            Ok(String::new())
        }
        ("Widgets", "refreshAll") => Ok(String::new()),
        ("TimetableJob", "schedule") => {
            timetable::schedule(flag());
            Ok(String::new())
        }
        ("TimetableJob", "runSoon") => {
            timetable::run_soon();
            Ok(String::new())
        }
        ("Restart", "now") => Err("iOS apps can't restart themselves".into()),
        ("AppIcons", "apply") => on_main(apply_icon).map(ok),
        ("Accessibility", "fontScale") => Ok(main_only(font_scale).unwrap_or_else(|_| "1".into())),
        ("Accessibility", "nightMode") => main_only(|mtm| Ok(if night(mtm) { "1" } else { "0" }.to_string())),
        // The riding screen keeps the screen on: no dimming or locking while it's open.
        ("SystemBars", "keepOn") => {
            let on = text() == "1";
            on_main(move |mtm| {
                if let Some(a) = app(mtm) {
                    let _: () = unsafe { msg_send![&*a, setIdleTimerDisabled: on] };
                }
            })
            .map(ok)
        }
        ("SystemBars", "setIcons") => {
            let light = text().starts_with('l');
            on_main(move |mtm| status_bar(mtm, light)).map(ok)
        }
        ("Share", "text") => {
            let t = text().to_string();
            on_main(move |mtm| share_text(mtm, &t)).map(ok)
        }
        ("Share", "calendar") => {
            let t = text().to_string();
            on_main(move |mtm| calendar::add(mtm, &t)).map(ok)
        }
        ("AccessBridge", "wanted") => {
            Ok(if objc2_ui_kit::UIAccessibilityIsVoiceOverRunning() { "1" } else { "0" }.to_string())
        }
        ("AccessBridge", "announce") => {
            let t = text().to_string();
            on_main(move |_| voiceover::announce(&t)).map(ok)
        }
        ("AccessBridge", "update") => {
            let t = text().to_string();
            on_main(move |mtm| voiceover::update(mtm, &t)).map(ok)
        }
        ("RideGuide", "speak") => {
            let t = text().to_string();
            on_main(move |_| speak(&t)).map(ok)
        }
        ("RideGuide", "stop" | "hush") => on_main(|_| hush()).map(ok),
        _ => Err(format!("{class}.{method} isn't on iOS")),
    }
}

/// Opens `url` in Safari (or the app that takes it).
pub fn open_url(url: &str) -> Result<(), String> {
    let url = url.to_string();
    on_main(move |mtm| {
        let Some(app) = app(mtm) else { return };
        let Some(u) = NSURL::URLWithString(&NSString::from_str(&url)) else { return };
        unsafe { app.openURL_options_completionHandler(&u, &NSDictionary::new(), None) };
    })
}

/// Runs `f` on the main thread: now when already there, else soon.
fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) -> Result<(), String> {
    if let Some(mtm) = MainThreadMarker::new() {
        f(mtm);
        return Ok(());
    }
    let cell = Mutex::new(Some(f));
    let block = RcBlock::new(move || {
        if let (Some(f), Some(mtm)) = (cell.lock().unwrap_or_else(|e| e.into_inner()).take(), MainThreadMarker::new()) {
            f(mtm);
        }
    });
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block) };
    Ok(())
}

/// A getter that UIKit answers only on the main thread.
fn main_only(f: impl FnOnce(MainThreadMarker) -> Result<String, String>) -> Result<String, String> {
    match MainThreadMarker::new() {
        Some(mtm) => f(mtm),
        None => Err("not on the main thread".into()),
    }
}

/// The running app, once UIKit has started it (not before [crate::run] hands over to it).
fn app(mtm: MainThreadMarker) -> Option<Retained<UIApplication>> {
    let _ = mtm;
    unsafe { msg_send![UIApplication::class(), sharedApplication] }
}

/// The view controller on top, to show the share sheet or the calendar over.
fn top_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
    let mut top = root_controller(mtm)?;
    while let Some(p) = top.presentedViewController() {
        top = p;
    }
    Some(top)
}

/// The app window's own view controller, whose view winit draws into.
fn root_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
    let app = app(mtm)?;
    for scene in app.connectedScenes().iter() {
        let Ok(ws) = scene.downcast::<UIWindowScene>() else { continue };
        for w in ws.windows().iter() {
            if let Some(vc) = w.rootViewController() {
                return Some(vc);
            }
        }
    }
    None
}

fn open_settings(mtm: MainThreadMarker) {
    let Some(app) = app(mtm) else { return };
    let s = unsafe { objc2_ui_kit::UIApplicationOpenSettingsURLString };
    if let Some(u) = NSURL::URLWithString(s) {
        unsafe { app.openURL_options_completionHandler(&u, &NSDictionary::new(), None) };
    }
}

/// Settings > App icon: the first icon in icons/icons.txt is the app's own, the others are
/// alternate icons named AppIcon-<id> (build-ios.sh adds them).
fn apply_icon(mtm: MainThreadMarker) {
    let Some(app) = app(mtm) else { return };
    if !app.supportsAlternateIcons() {
        return;
    }
    let id = std::fs::read_to_string(base().join(crate::APP_ICON_FILE)).unwrap_or_default().trim().to_string();
    let first = crate::app_icon_index(&id) == 0;
    let name = (!first && !id.is_empty()).then(|| NSString::from_str(&format!("AppIcon-{id}")));
    let current = app.alternateIconName();
    if current.as_deref().map(|s| s.to_string()) == name.as_deref().map(|s| s.to_string()) {
        return;
    }
    let done = RcBlock::new(|e: *mut NSError| {
        if let Some(e) = unsafe { e.as_ref() } {
            log::warn!("app icon: {}", e.localizedDescription());
        }
    });
    app.setAlternateIconName_completionHandler(name.as_deref(), Some(&done));
}

/// The phone's text size (Settings > Display & Brightness > Text Size), as a scale on the
/// app's own: the default (Large) is 1.
fn font_scale(mtm: MainThreadMarker) -> Result<String, String> {
    use objc2_ui_kit::*;
    let category = match app(mtm) {
        Some(a) => a.preferredContentSizeCategory(),
        None => unsafe { UITraitCollection::currentTraitCollection().preferredContentSizeCategory() },
    };
    let sizes: [(&NSString, f32); 12] = unsafe {
        [
            (UIContentSizeCategoryExtraSmall, 0.82),
            (UIContentSizeCategorySmall, 0.88),
            (UIContentSizeCategoryMedium, 0.94),
            (UIContentSizeCategoryLarge, 1.0),
            (UIContentSizeCategoryExtraLarge, 1.12),
            (UIContentSizeCategoryExtraExtraLarge, 1.24),
            (UIContentSizeCategoryExtraExtraExtraLarge, 1.35),
            (UIContentSizeCategoryAccessibilityMedium, 1.4),
            (UIContentSizeCategoryAccessibilityLarge, 1.4),
            (UIContentSizeCategoryAccessibilityExtraLarge, 1.4),
            (UIContentSizeCategoryAccessibilityExtraExtraLarge, 1.4),
            (UIContentSizeCategoryAccessibilityExtraExtraExtraLarge, 1.4),
        ]
    };
    let scale = sizes.iter().find(|(s, _)| category.isEqualToString(s)).map(|s| s.1).unwrap_or(1.0);
    Ok(scale.to_string())
}

/// Whether the phone is in dark mode.
fn night(mtm: MainThreadMarker) -> bool {
    let _ = mtm;
    let style = unsafe { objc2_ui_kit::UITraitCollection::currentTraitCollection().userInterfaceStyle() };
    style == UIUserInterfaceStyle::Dark
}

/// Light status bar writing over the app's dark colours, dark over light: kept, and given to
/// winit's view controller (once the window is there; again each time the app comes back).
fn status_bar(_mtm: MainThreadMarker, light: bool) {
    LIGHT_BAR.store(light, Ordering::Relaxed);
    apply_status_bar();
}

static LIGHT_BAR: AtomicBool = AtomicBool::new(true);

thread_local! {
    static WINDOW: RefCell<Option<slint::Weak<crate::AppWindow>>> = const { RefCell::new(None) };
}

fn apply_status_bar() {
    use slint::winit_030::winit::platform::ios::{StatusBarStyle, WindowExtIOS};
    use slint::winit_030::WinitWindowAccessor;
    let Some(ui) = WINDOW.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) else { return };
    let style = if LIGHT_BAR.load(Ordering::Relaxed) { StatusBarStyle::LightContent } else { StatusBarStyle::DarkContent };
    use slint::ComponentHandle;
    ui.window().with_winit_window(|w| w.set_preferred_status_bar_style(style));
}

/// The share sheet with the trip as text.
fn share_text(mtm: MainThreadMarker, text: &str) {
    let Some(top) = top_controller(mtm) else { return };
    let item: Retained<AnyObject> = NSString::from_str(text).into();
    let items = NSArray::from_retained_slice(&[item]);
    let sheet = unsafe { UIActivityViewController::initWithActivityItems_applicationActivities(UIActivityViewController::alloc(mtm), &items, None) };
    point_popover(&sheet, &top);
    top.presentViewController_animated_completion(&sheet, true, None);
}

/// On an iPad a sheet shows as a popover, which needs a place to point at: the bottom middle.
fn point_popover(sheet: &UIViewController, over: &UIViewController) {
    let (Some(pop), Some(view)) = (sheet.popoverPresentationController(), over.view()) else { return };
    let b = view.bounds();
    pop.setSourceView(Some(&view));
    pop.setSourceRect(CGRect::new(CGPoint::new(b.size.width / 2.0, b.size.height - 40.0), CGSize::new(1.0, 1.0)));
}

/// Marks the app's folder so the timetable (hundreds of MB, downloaded again any time) isn't
/// copied into iCloud backups.
fn keep_out_of_backups(dir: &Path) {
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&dir.to_string_lossy()), true);
    let yes: Retained<AnyObject> = objc2_foundation::NSNumber::new_bool(true).into();
    let key = unsafe { objc2_foundation::NSURLIsExcludedFromBackupKey };
    let ok: Bool = unsafe { msg_send![&*url, setResourceValue: &*yes, forKey: key, error: std::ptr::null_mut::<*mut NSError>()] };
    if !ok.as_bool() {
        log::warn!("couldn't keep the app's folder out of backups");
    }
}

// ---------------------------------------------------------------------------------------
// The app going into the background and coming back.

/// Set while ATP is in the background (from UIKit's own notifications).
static IN_BACKGROUND: AtomicBool = AtomicBool::new(false);

fn lifecycle_start() {
    let centre = NSNotificationCenter::defaultCenter();
    let gone = RcBlock::new(|_: std::ptr::NonNull<NSNotification>| went_to_background());
    let back = RcBlock::new(|_: std::ptr::NonNull<NSNotification>| came_back());
    unsafe {
        let o = centre.addObserverForName_object_queue_usingBlock(
            Some(objc2_ui_kit::UIApplicationDidEnterBackgroundNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &gone,
        );
        std::mem::forget(o);
        let o = centre.addObserverForName_object_queue_usingBlock(
            Some(objc2_ui_kit::UIApplicationDidBecomeActiveNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &back,
        );
        std::mem::forget(o);
    }
}

/// Out of sight: the timers stop as on Android (no live info, no train positions, no
/// location), and the pinned trip's get-off alerts are booked as notifications, since this
/// process won't run again until the app is opened.
fn went_to_background() {
    use std::sync::atomic::Ordering::Relaxed;
    IN_BACKGROUND.store(true, Relaxed);
    if !crate::PAUSED.swap(true, Relaxed) {
        crate::for_each_timer(|t| t.stop());
        crate::location::follow(false);
        crate::LOCATION_DROPPED.store(true, Relaxed);
    }
    alerts::book_ahead();
}

/// Back in sight: the timers start again, the settings that may have changed are looked at
/// (dark mode), notifications booked ahead go (the app gives them itself while it's open),
/// and the timetable is updated if it's due.
fn came_back() {
    use std::sync::atomic::Ordering::Relaxed;
    IN_BACKGROUND.store(false, Relaxed);
    if crate::PAUSED.swap(false, Relaxed) {
        crate::for_each_timer(|t| t.restart());
    }
    crate::RESUMED.store(true, Relaxed);
    apply_status_bar();
    alerts::unbook_ahead();
    alerts::wake();
    timetable::opened();
}

// ---------------------------------------------------------------------------------------
// Notifications.

/// The notifications' ids: one each for the pinned trip's news, the get-off alert and the
/// saved trips' news, so a new one replaces the old; get-off alerts booked ahead are
/// AHEAD plus a number.
const PINNED_ID: &str = "pinned_trip";
const GET_OFF_ID: &str = "get_off";
const SAVED_ID: &str = "saved_trips";
const AHEAD_ID: &str = "get_off_ahead_";
const AHEAD_MAX: usize = 20;

define_class!(
    /// Shows ATP's notifications while ATP is open too (iOS hides them otherwise), and opens
    /// the pinned trip when one about it is tapped.
    #[unsafe(super = NSObject)]
    #[name = "AtpNotificationDelegate"]
    struct NotificationDelegate;

    unsafe impl NSObjectProtocol for NotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _centre: &UNUserNotificationCenter,
            _n: &UNNotification,
            handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn tapped(&self, _centre: &UNUserNotificationCenter, response: &UNNotificationResponse, handler: &block2::DynBlock<dyn Fn()>) {
            let id = response.notification().request().identifier().to_string();
            if id != SAVED_ID {
                // As OpenPinned.java: the app opens the pinned trip when it sees this.
                let _ = std::fs::write(base().join(crate::OPEN_PINNED_FILE), "");
            }
            handler.call(());
        }
    }
);

static DELEGATE: OnceLock<usize> = OnceLock::new();

fn notifications_start(_mtm: MainThreadMarker) {
    let delegate: Retained<NotificationDelegate> = unsafe { msg_send![NotificationDelegate::alloc(), init] };
    let centre = UNUserNotificationCenter::currentNotificationCenter();
    centre.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The centre keeps it weakly: keep it for the life of the app.
    let _ = DELEGATE.set(Retained::into_raw(delegate) as usize);
}

/// Asks to show notifications, the first time (iOS asks once and remembers the answer).
fn ask_notifications() {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    let done = RcBlock::new(|granted: Bool, _e: *mut NSError| log::info!("notifications allowed: {}", granted.as_bool()));
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &done);
}

/// Shows (or replaces) notification `id`, after `after` seconds when given; with a sound
/// when `sound`.
fn notify(id: &str, title: &str, body: &str, sound: bool, after: Option<f64>) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    if sound {
        content.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    let trigger = after.map(|s| UNTimeIntervalNotificationTrigger::triggerWithTimeInterval_repeats(s.max(1.0), false));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(id),
        &content,
        trigger.as_deref().map(|t| &**t),
    );
    UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&request, None);
}

/// Takes notifications `ids` away, shown or booked.
fn unnotify(ids: &[String]) {
    let ids: Vec<Retained<NSString>> = ids.iter().map(|s| NSString::from_str(s)).collect();
    let ids = NSArray::from_retained_slice(&ids);
    let centre = UNUserNotificationCenter::currentNotificationCenter();
    centre.removePendingNotificationRequestsWithIdentifiers(&ids);
    centre.removeDeliveredNotificationsWithIdentifiers(&ids);
}

/// The pinned trip's and the saved trips' alerts, worked out in Rust as on Android by a
/// thread that looks as often as the answers ask, while the app runs.
mod alerts {
    use super::*;
    use trainplanner_core::current::CurrentTrip;
    use trainplanner_core::settings::Settings;

    #[derive(Default)]
    struct Watch {
        pin: bool,
        saved: bool,
        pin_next: Option<Instant>,
        saved_next: Option<Instant>,
        pin_key: String,
        get_off_key: String,
        saved_key: String,
        started: bool,
    }

    static WATCH: Mutex<Watch> = Mutex::new(Watch {
        pin: false,
        saved: false,
        pin_next: None,
        saved_next: None,
        pin_key: String::new(),
        get_off_key: String::new(),
        saved_key: String::new(),
        started: false,
    });
    static NUDGE: Condvar = Condvar::new();

    fn lock() -> std::sync::MutexGuard<'static, Watch> {
        WATCH.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn start_pin() {
        let mut w = lock();
        w.pin = true;
        w.pin_next = Some(Instant::now());
        run(&mut w);
    }

    pub fn stop_pin() {
        {
            let mut w = lock();
            w.pin = false;
            w.pin_next = None;
            w.pin_key.clear();
            w.get_off_key.clear();
        }
        let mut ids = vec![PINNED_ID.to_string(), GET_OFF_ID.to_string()];
        ids.extend((0..AHEAD_MAX).map(|i| format!("{AHEAD_ID}{i}")));
        unnotify(&ids);
    }

    pub fn start_saved() {
        let mut w = lock();
        w.saved = true;
        w.saved_next = Some(Instant::now());
        run(&mut w);
    }

    /// Looks again now (the app came back).
    pub fn wake() {
        let mut w = lock();
        let now = Instant::now();
        if w.pin {
            w.pin_next = Some(now);
        }
        if w.saved {
            w.saved_next = Some(now);
        }
        NUDGE.notify_all();
    }

    fn run(w: &mut Watch) {
        if !w.started {
            w.started = true;
            std::thread::Builder::new().name("alerts".into()).spawn(watch).ok();
        }
        NUDGE.notify_all();
    }

    fn fields(text: &str) -> Vec<String> {
        text.split('\u{1e}').map(str::to_string).collect()
    }

    fn after(secs: &str) -> Option<Instant> {
        match secs.trim().parse::<u64>() {
            Ok(0) | Err(_) => None,
            // Never more often than every 30 seconds.
            Ok(s) => Some(Instant::now() + Duration::from_secs(s.max(30))),
        }
    }

    fn watch() {
        loop {
            let (pin_due, saved_due) = {
                let mut w = lock();
                loop {
                    let now = Instant::now();
                    let due = |n: Option<Instant>| n.is_some_and(|t| t <= now);
                    if (w.pin && due(w.pin_next)) || (w.saved && due(w.saved_next)) {
                        break;
                    }
                    let next = [w.pin.then_some(w.pin_next).flatten(), w.saved.then_some(w.saved_next).flatten()]
                        .into_iter()
                        .flatten()
                        .min();
                    let wait = next.map(|t| t.saturating_duration_since(now)).unwrap_or(Duration::from_secs(3600));
                    w = NUDGE.wait_timeout(w, wait.min(Duration::from_secs(600))).unwrap_or_else(|e| e.into_inner()).0;
                }
                let now = Instant::now();
                (w.pin && w.pin_next.is_some_and(|t| t <= now), w.saved && w.saved_next.is_some_and(|t| t <= now))
            };
            if pin_due {
                let text = std::panic::catch_unwind(|| crate::widget::alerts_text(&base())).unwrap_or_default();
                pinned(&fields(&text));
            }
            if saved_due {
                let text = std::panic::catch_unwind(|| crate::widget::saved_alerts_text(&base())).unwrap_or_default();
                saved(&fields(&text));
            }
        }
    }

    /// As PinAlerts.check(): the live news, then the get-off alert.
    fn pinned(f: &[String]) {
        let get = |i: usize| f.get(i).map(String::as_str).unwrap_or("");
        let next = after(get(0));
        let (key, title, body) = (get(1), get(2), get(3));
        let (gk, gt, gx) = (get(4), get(5), get(6));
        let mut w = lock();
        if !w.pin {
            return;
        }
        w.pin_next = next;
        if gk.is_empty() {
            if !w.get_off_key.is_empty() {
                unnotify(&[GET_OFF_ID.to_string()]);
            }
        } else if gk != w.get_off_key {
            notify(GET_OFF_ID, gt, gx, true, None);
        }
        w.get_off_key = gk.to_string();
        if next.is_none() {
            // The trip is over.
            w.pin = false;
            w.pin_key.clear();
            unnotify(&[PINNED_ID.to_string()]);
            return;
        }
        if key == "keep" {
            return;
        }
        if key.is_empty() {
            if !w.pin_key.is_empty() {
                unnotify(&[PINNED_ID.to_string()]);
            }
            w.pin_key.clear();
            return;
        }
        let fresh = key != w.pin_key;
        if fresh {
            notify(PINNED_ID, title, body, true, None);
        }
        w.pin_key = key.to_string();
    }

    /// As SavedAlerts.check(): the saved trips' news.
    fn saved(f: &[String]) {
        let get = |i: usize| f.get(i).map(String::as_str).unwrap_or("");
        let next = after(get(0));
        let (key, title, body) = (get(1), get(2), get(3));
        let mut w = lock();
        w.saved_next = next;
        if next.is_none() {
            w.saved = false;
        }
        if key == "keep" {
            return;
        }
        if key.is_empty() {
            if !w.saved_key.is_empty() {
                unnotify(&[SAVED_ID.to_string()]);
            }
            w.saved_key.clear();
            return;
        }
        if key != w.saved_key {
            notify(SAVED_ID, title, body, true, None);
        }
        w.saved_key = key.to_string();
    }

    /// Books the pinned trip's coming get-off alerts as notifications at their timetabled
    /// times, for while the app is in the background, with a little time asked of iOS to work
    /// them out.
    pub fn book_ahead() {
        if !lock().pin {
            return;
        }
        let task = MainThreadMarker::new().and_then(super::app).map(|app| {
            let id: usize = unsafe { msg_send![&*app, beginBackgroundTaskWithExpirationHandler: std::ptr::null::<c_void>()] };
            id
        });
        std::thread::spawn(move || {
            let alerts = std::panic::catch_unwind(coming_get_offs).unwrap_or_default();
            unbook_ahead();
            for (i, (secs, title, text)) in alerts.into_iter().take(AHEAD_MAX).enumerate() {
                notify(&format!("{AHEAD_ID}{i}"), &title, &text, true, Some(secs as f64));
            }
            if let Some(id) = task {
                let _ = super::on_main(move |mtm| {
                    if let Some(app) = super::app(mtm) {
                        let _: () = unsafe { msg_send![&*app, endBackgroundTask: id] };
                    }
                });
            }
        });
    }

    /// Takes the booked get-off alerts away: the app gives them itself, on live times, while
    /// it's open.
    pub fn unbook_ahead() {
        let ids: Vec<String> = (0..AHEAD_MAX).map(|i| format!("{AHEAD_ID}{i}")).collect();
        let ns: Vec<Retained<NSString>> = ids.iter().map(|s| NSString::from_str(s)).collect();
        UNUserNotificationCenter::currentNotificationCenter().removePendingNotificationRequestsWithIdentifiers(&NSArray::from_retained_slice(&ns));
    }

    /// The pinned trip's get-off alerts still to come: seconds from now, title and text, as
    /// [trainplanner_core::widget::get_off] gives them at each one's time.
    fn coming_get_offs() -> Vec<(i32, String, String)> {
        let base = base();
        let dir = crate::use_city(&base);
        let Some(trip) = CurrentTrip::decode(&std::fs::read_to_string(dir.join(crate::CURRENT_FILE)).unwrap_or_default()) else {
            return Vec::new();
        };
        let settings = Settings::decode(&std::fs::read_to_string(base.join(crate::SETTINGS_FILE)).unwrap_or_default());
        let before = settings.get_off_minutes * 60;
        if before <= 0 {
            return Vec::new();
        }
        let mut loaded = crate::widget::loaded_session(&dir, true);
        let Some((_, session)) = loaded.as_mut() else { return Vec::new() };
        session.set_settings(settings);
        let (date, now) = crate::local_now();
        let mut out = Vec::new();
        let mut t = now;
        for _ in 0..64 {
            let g = trainplanner_core::widget::get_off(session, &trip, date, t, None, before);
            if !g.key.is_empty() && t > now {
                out.push((t - now, g.title.clone(), g.text.clone()));
            }
            if g.next_in <= 0 {
                break;
            }
            t += g.next_in;
        }
        log::info!("get-off alerts booked ahead: {}", out.len());
        out
    }
}

// ---------------------------------------------------------------------------------------
// Location.

mod location {
    use super::*;
    use std::sync::atomic::AtomicI32;

    /// The newest position: latitude, longitude, accuracy in metres and when (Unix seconds).
    static FIX: Mutex<Option<(f64, f64, f64, f64)>> = Mutex::new(None);
    /// Core Location's answer on permission (CLAuthorizationStatus), kept so the app can ask
    /// from any thread; -1 before it's known.
    static STATUS: AtomicI32 = AtomicI32::new(-1);
    static ASKED: AtomicBool = AtomicBool::new(false);
    /// Following for the map (on), as against a single look for "Near me".
    static FOLLOWING: AtomicBool = AtomicBool::new(false);
    /// A single look stops at this time (Unix seconds), unless the map follows; 0 none.
    static ONE_LOOK_UNTIL: Mutex<f64> = Mutex::new(0.0);

    thread_local! {
        static MANAGER: RefCell<Option<(Retained<CLLocationManager>, Retained<LocationDelegate>)>> = const { RefCell::new(None) };
    }

    define_class!(
        /// Keeps the newest position Core Location gives, and its answer on permission.
        #[unsafe(super = NSObject)]
        #[name = "AtpLocationDelegate"]
        struct LocationDelegate;

        unsafe impl NSObjectProtocol for LocationDelegate {}

        unsafe impl CLLocationManagerDelegate for LocationDelegate {
            #[unsafe(method(locationManager:didUpdateLocations:))]
            fn updated(&self, _m: &CLLocationManager, locations: &NSArray<CLLocation>) {
                if let Some(l) = locations.lastObject() {
                    keep(&l);
                }
            }

            #[unsafe(method(locationManager:didFailWithError:))]
            fn failed(&self, _m: &CLLocationManager, e: &NSError) {
                log::info!("location: {}", e.localizedDescription());
            }

            #[unsafe(method(locationManagerDidChangeAuthorization:))]
            fn changed(&self, m: &CLLocationManager) {
                STATUS.store(unsafe { m.authorizationStatus() }.0, Ordering::Relaxed);
            }
        }
    );

    fn keep(l: &CLLocation) {
        let c = unsafe { l.coordinate() };
        let acc = unsafe { l.horizontalAccuracy() };
        if acc < 0.0 {
            return;
        }
        let at = unsafe { l.timestamp() }.timeIntervalSince1970();
        let mut fix = FIX.lock().unwrap_or_else(|e| e.into_inner());
        // As Locator.better(): newer and about as close, or the old one 10 s older.
        let better = match *fix {
            None => true,
            Some((_, _, old_acc, old_at)) => at - old_at > 10.0 || (at >= old_at && acc <= old_acc * 1.5),
        };
        if better {
            *fix = Some((c.latitude, c.longitude, acc, at));
        }
    }

    /// The location manager, made on the main thread (as Core Location wants) the first time.
    fn with_manager<R>(_mtm: MainThreadMarker, f: impl FnOnce(&CLLocationManager) -> R) -> R {
        MANAGER.with(|m| {
            let mut m = m.borrow_mut();
            let (manager, _) = m.get_or_insert_with(|| {
                let manager = unsafe { CLLocationManager::new() };
                let delegate: Retained<LocationDelegate> = unsafe { msg_send![LocationDelegate::alloc(), init] };
                unsafe {
                    manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                    manager.setDesiredAccuracy(objc2_core_location::kCLLocationAccuracyBest);
                }
                STATUS.store(unsafe { manager.authorizationStatus() }.0, Ordering::Relaxed);
                (manager, delegate)
            });
            f(manager)
        })
    }

    pub fn init(mtm: MainThreadMarker) {
        with_manager(mtm, |_| ());
    }

    fn status() -> CLAuthorizationStatus {
        CLAuthorizationStatus(STATUS.load(Ordering::Relaxed))
    }

    fn allowed(s: CLAuthorizationStatus) -> bool {
        s == CLAuthorizationStatus::AuthorizedWhenInUse || s == CLAuthorizationStatus::AuthorizedAlways
    }

    fn now() -> f64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
    }

    /// As Locator.state(): granted, asking (iOS's question is up), never (not asked yet) or
    /// no (turned off: only Settings can turn it on).
    pub fn state() -> String {
        let s = status();
        if allowed(s) {
            "granted"
        } else if s == CLAuthorizationStatus::NotDetermined || s.0 < 0 {
            if ASKED.load(Ordering::Relaxed) { "asking" } else { "never" }
        } else {
            "no"
        }
        .to_string()
    }

    /// Asks the first time, else looks for a fresh position for a few seconds.
    pub fn start(mtm: MainThreadMarker) {
        let s = with_manager(mtm, |m| unsafe { m.authorizationStatus() });
        STATUS.store(s.0, Ordering::Relaxed);
        if s == CLAuthorizationStatus::NotDetermined {
            ASKED.store(true, Ordering::Relaxed);
            with_manager(mtm, |m| unsafe { m.requestWhenInUseAuthorization() });
            return;
        }
        if !allowed(s) {
            return;
        }
        *ONE_LOOK_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = now() + 20.0;
        with_manager(mtm, |m| unsafe { m.startUpdatingLocation() });
    }

    /// Keeps the position fresh while on (the Map tab is open).
    pub fn follow(mtm: MainThreadMarker, on: bool) {
        FOLLOWING.store(on, Ordering::Relaxed);
        let looking = *ONE_LOOK_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) > 0.0;
        if on && allowed(status()) {
            with_manager(mtm, |m| unsafe { m.startUpdatingLocation() });
        } else if !on && !looking {
            with_manager(mtm, |m| unsafe { m.stopUpdatingLocation() });
        }
    }

    /// As Locator.where(): "lat,lon,accuracy,age", "denied" or "" (none yet).
    pub fn here() -> String {
        // A single look ends after a while unless the map follows.
        {
            let mut until = ONE_LOOK_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
            if *until > 0.0 && *until <= now() {
                *until = 0.0;
                if !FOLLOWING.load(Ordering::Relaxed) {
                    let _ = on_main(|mtm| with_manager(mtm, |m| unsafe { m.stopUpdatingLocation() }));
                }
            }
        }
        if !allowed(status()) {
            return "denied".into();
        }
        let Some((lat, lon, acc, at)) = *FIX.lock().unwrap_or_else(|e| e.into_inner()) else {
            return String::new();
        };
        format!("{lat},{lon},{acc},{}", (now() - at).max(0.0) as u64)
    }
}

// ---------------------------------------------------------------------------------------
// Calendar.

mod calendar {
    use super::*;

    #[link(name = "EventKit", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "EventKitUI", kind = "framework")]
    unsafe extern "C" {}

    define_class!(
        /// Closes the new-event screen when it's saved or cancelled.
        #[unsafe(super = NSObject)]
        #[name = "AtpEventEditDelegate"]
        struct EditDelegate;

        impl EditDelegate {
            #[unsafe(method(eventEditViewController:didCompleteWithAction:))]
            fn done(&self, controller: &AnyObject, _action: isize) {
                let none: Option<&block2::DynBlock<dyn Fn()>> = None;
                let _: () = unsafe { msg_send![controller, dismissViewControllerAnimated: true, completion: none] };
            }
        }
    );

    thread_local! {
        static DELEGATE: RefCell<Option<Retained<EditDelegate>>> = const { RefCell::new(None) };
    }

    /// As Share.calendar(): a new event in the calendar app's own screen, to save or cancel.
    /// Fields split by U+001F: title, description, place, begin and end (ms since 1970).
    pub fn add(mtm: MainThreadMarker, fields: &str) {
        let f: Vec<&str> = fields.split('\u{1f}').collect();
        if f.len() < 5 {
            return;
        }
        let (Ok(begin), Ok(end)) = (f[3].trim().parse::<f64>(), f[4].trim().parse::<f64>()) else { return };
        let (Some(store_class), Some(event_class), Some(screen_class)) =
            (AnyClass::get(c"EKEventStore"), AnyClass::get(c"EKEvent"), AnyClass::get(c"EKEventEditViewController"))
        else {
            log::warn!("calendar: EventKit isn't there");
            return;
        };
        let store: Retained<AnyObject> = unsafe { msg_send![store_class, new] };
        let show = {
            let store = store.clone();
            let (title, notes, place) = (f[0].to_string(), f[1].to_string(), f[2].to_string());
            move |mtm: MainThreadMarker| {
                let Some(top) = top_controller(mtm) else { return };
                unsafe {
                    let event: Retained<AnyObject> = msg_send![event_class, eventWithEventStore: &*store];
                    let _: () = msg_send![&*event, setTitle: &*NSString::from_str(&title)];
                    let _: () = msg_send![&*event, setNotes: &*NSString::from_str(&notes)];
                    let _: () = msg_send![&*event, setLocation: &*NSString::from_str(&place)];
                    let _: () = msg_send![&*event, setStartDate: &*NSDate::dateWithTimeIntervalSince1970(begin / 1000.0)];
                    let _: () = msg_send![&*event, setEndDate: &*NSDate::dateWithTimeIntervalSince1970(end / 1000.0)];
                    let screen: Retained<UIViewController> = msg_send![screen_class, new];
                    let _: () = msg_send![&*screen, setEventStore: &*store];
                    let _: () = msg_send![&*screen, setEvent: &*event];
                    let delegate = DELEGATE.with(|d| {
                        d.borrow_mut().get_or_insert_with(|| msg_send![EditDelegate::alloc(), init]).clone()
                    });
                    let _: () = msg_send![&*screen, setEditViewDelegate: &*delegate];
                    point_popover(&screen, &top);
                    top.presentViewController_animated_completion(&screen, true, None);
                }
            }
        };
        // From iOS 17 the new-event screen needs no calendar permission; before, ask first.
        let modern: Bool = unsafe { msg_send![&*store, respondsToSelector: objc2::sel!(requestWriteOnlyAccessToEventsWithCompletion:)] };
        if modern.as_bool() {
            show(mtm);
            return;
        }
        // The closure holds Objective-C objects, which only ever run on the main thread.
        struct OnMain<F>(F);
        unsafe impl<F> Send for OnMain<F> {}
        let show = Mutex::new(Some(OnMain(show)));
        let done = RcBlock::new(move |granted: Bool, _e: *mut NSError| {
            if let Some(show) = show.lock().unwrap_or_else(|e| e.into_inner()).take() {
                if granted.as_bool() {
                    let _ = on_main(move |mtm| {
                        let show = show;
                        (show.0)(mtm)
                    });
                }
            }
        });
        // EKEntityTypeEvent.
        let _: () = unsafe { msg_send![&*store, requestAccessToEntityType: 0usize, completion: &*done] };
    }
}

// ---------------------------------------------------------------------------------------
// VoiceOver.

mod voiceover {
    use super::*;

    pub struct Ivars {
        generation: Cell<u64>,
        index: Cell<usize>,
        /// The scrolling part it's in, by its place in the list.
        scroller: Cell<Option<usize>>,
    }

    define_class!(
        /// One thing on screen for VoiceOver. A double tap or a three-finger scroll goes
        /// back to the app as TalkBack's do (crate::talkback_action).
        #[unsafe(super = UIAccessibilityElement)]
        #[thread_kind = MainThreadOnly]
        #[name = "AtpAccessibilityElement"]
        #[ivars = Ivars]
        struct Element;

        impl Element {
            #[unsafe(method(accessibilityActivate))]
            fn activate(&self) -> Bool {
                let i = self.ivars();
                crate::talkback_action(i.generation.get(), i.index.get(), 0);
                Bool::YES
            }

            #[unsafe(method(accessibilityScroll:))]
            fn scroll(&self, direction: UIAccessibilityScrollDirection) -> Bool {
                let i = self.ivars();
                let Some(s) = i.scroller.get() else { return Bool::NO };
                let code = if direction == UIAccessibilityScrollDirection::Up {
                    1
                } else if direction == UIAccessibilityScrollDirection::Down {
                    2
                } else {
                    return Bool::NO;
                };
                crate::talkback_action(i.generation.get(), s, code);
                Bool::YES
            }
        }
    );

    /// As AccessBridge.announce(): VoiceOver says `text` now.
    pub fn announce(text: &str) {
        let text: Retained<AnyObject> = NSString::from_str(text).into();
        unsafe { objc2_ui_kit::UIAccessibilityPostNotification(objc2_ui_kit::UIAccessibilityAnnouncementNotification, Some(&text)) };
    }

    /// As AccessBridge.update(): the list from access::encode, as elements on the app's view.
    pub fn update(mtm: MainThreadMarker, text: &str) {
        let Some(view) = root_controller(mtm).and_then(|vc| vc.view()) else { return };
        let mut lines = text.lines();
        // "ATP-A11Y <generation>", perhaps with " scrolled=<index>" after it.
        let head = lines.next().and_then(|h| h.strip_prefix("ATP-A11Y ")).unwrap_or("");
        let Some(generation) = head.split_whitespace().next().and_then(|g| g.parse::<u64>().ok()) else {
            return;
        };
        let scale = view.contentScaleFactor().max(1.0);
        let rows: Vec<Vec<&str>> = lines.map(|l| l.split('\t').collect()).collect();
        let mut elements: Vec<Retained<AnyObject>> = Vec::new();
        for (index, r) in rows.iter().enumerate() {
            if r.len() < 10 || r[0] == "scroll" || r[0] == "list" {
                continue;
            }
            let num = |i: usize| r[i].parse::<f64>().unwrap_or(0.0) / scale;
            let parent = r[9].parse::<i64>().ok().filter(|p| *p >= 0).map(|p| p as usize);
            let scroller = parent.filter(|&p| rows.get(p).is_some_and(|row| row.first() == Some(&"scroll")));
            let e = Element::alloc(mtm).set_ivars(Ivars { generation: Cell::new(generation), index: Cell::new(index), scroller: Cell::new(scroller) });
            let e: Retained<Element> = unsafe { msg_send![super(e), initWithAccessibilityContainer: &*view] };
            let (kind, label, value) = (r[0], r[1], r[2]);
            e.setAccessibilityLabel(Some(&NSString::from_str(label)));
            let checked = r[7];
            let value = match (kind, checked) {
                ("check" | "switch", "1") => "on".to_string(),
                ("check" | "switch", "0") => "off".to_string(),
                _ => value.to_string(),
            };
            if !value.is_empty() {
                e.setAccessibilityValue(Some(&NSString::from_str(&value)));
            }
            let mut traits: UIAccessibilityTraits = unsafe {
                match kind {
                    "button" | "tab" | "combo" | "check" | "switch" => objc2_ui_kit::UIAccessibilityTraitButton,
                    "image" => objc2_ui_kit::UIAccessibilityTraitImage,
                    "progress" => objc2_ui_kit::UIAccessibilityTraitUpdatesFrequently,
                    "edit" => 0,
                    _ => objc2_ui_kit::UIAccessibilityTraitStaticText,
                }
            };
            if (kind == "tab" && checked == "1") || r.get(10) == Some(&"1") {
                traits |= unsafe { objc2_ui_kit::UIAccessibilityTraitSelected };
            }
            if r[8] == "0" {
                traits |= unsafe { objc2_ui_kit::UIAccessibilityTraitNotEnabled };
            }
            e.setAccessibilityTraits(traits);
            if kind == "edit" {
                e.setAccessibilityHint(Some(&NSString::from_str("Text field. Double-tap to type.")));
            }
            e.setAccessibilityFrameInContainerSpace(CGRect::new(CGPoint::new(num(3), num(4)), CGSize::new(num(5), num(6))));
            elements.push(Retained::into_super(Retained::into_super(Retained::into_super(Retained::into_super(e)))).into());
        }
        let array = NSArray::from_retained_slice(&elements);
        let _: () = unsafe { msg_send![&*view, setAccessibilityElements: &*array] };
        unsafe { objc2_ui_kit::UIAccessibilityPostNotification(objc2_ui_kit::UIAccessibilityLayoutChangedNotification, None) };
    }
}

// ---------------------------------------------------------------------------------------
// The timetable's weekly update.

mod timetable {
    use super::*;

    static ON: AtomicBool = AtomicBool::new(false);
    static RUNNING: AtomicBool = AtomicBool::new(false);

    /// As TimetableJob.schedule(): updating by itself on or off (Settings), and a look now.
    pub fn schedule(on: bool) {
        ON.store(on, Ordering::Relaxed);
        if on {
            run_soon();
        }
    }

    /// The app came back: update if it's due.
    pub fn opened() {
        if ON.load(Ordering::Relaxed) {
            run_soon();
        }
    }

    /// As TimetableJob.runSoon(): updates once on Wi-Fi (waiting up to 15 minutes for it),
    /// if the timetable is due (update::update_if_due checks the setting and the age). The
    /// app picks the new timetable up by itself (reload_if_saved).
    pub fn run_soon() {
        if RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::Builder::new()
            .name("timetable-update".into())
            .spawn(|| {
                let until = Instant::now() + Duration::from_secs(15 * 60);
                while !network::cheap() && Instant::now() < until {
                    std::thread::sleep(Duration::from_secs(20));
                }
                if network::cheap() {
                    let r = std::panic::catch_unwind(|| crate::update::update_if_due(&base())).unwrap_or_default();
                    if !r.is_empty() {
                        log::info!("timetable update: {r}");
                    }
                }
                RUNNING.store(false, Ordering::SeqCst);
            })
            .ok();
    }
}

/// Whether the phone is on a network that's fine for a big download (Wi-Fi, not mobile data
/// or Low Data Mode), from the Network framework's path monitor.
mod network {
    use super::*;

    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> *mut c_void;
        fn nw_path_monitor_set_update_handler(monitor: *mut c_void, handler: &block2::DynBlock<dyn Fn(*mut c_void)>);
        fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
        fn nw_path_monitor_start(monitor: *mut c_void);
        fn nw_path_get_status(path: *mut c_void) -> c_int;
        fn nw_path_is_expensive(path: *mut c_void) -> bool;
        fn nw_path_is_constrained(path: *mut c_void) -> bool;
    }
    unsafe extern "C" {
        fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
    }

    /// 0 not known yet, 1 fine for a download, 2 not (offline, mobile data, Low Data Mode).
    static STATE: AtomicU8 = AtomicU8::new(0);

    pub fn start() {
        unsafe {
            let monitor = nw_path_monitor_create();
            if monitor.is_null() {
                return;
            }
            let handler = RcBlock::new(|path: *mut c_void| {
                // nw_path_status_satisfied
                let fine = nw_path_get_status(path) == 1 && !nw_path_is_expensive(path) && !nw_path_is_constrained(path);
                STATE.store(if fine { 1 } else { 2 }, Ordering::Relaxed);
            });
            nw_path_monitor_set_update_handler(monitor, &handler);
            nw_path_monitor_set_queue(monitor, dispatch_get_global_queue(0, 0));
            nw_path_monitor_start(monitor);
            // The monitor runs for the life of the app.
        }
    }

    pub fn cheap() -> bool {
        STATE.load(Ordering::Relaxed) == 1
    }
}

// ---------------------------------------------------------------------------------------
// Log lines go to the console (Xcode, Console.app or `simctl launch --console`).

struct Logger;
static LOGGER: Logger = Logger;

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("trainplanner {} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

#[allow(dead_code)]
fn in_background() -> bool {
    IN_BACKGROUND.load(Ordering::Relaxed)
}

#[allow(dead_code)]
fn app_state(mtm: MainThreadMarker) -> Option<UIApplicationState> {
    app(mtm).map(|a| a.applicationState())
}

#[allow(dead_code)]
fn view_of(vc: &UIViewController) -> Option<Retained<UIView>> {
    vc.view()
}

// ---------------------------------------------------------------------------------------
// Spoken directions (ride.rs): AVSpeechSynthesizer, found by name so nothing else changes.

thread_local! {
    static SYNTH: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

/// Stops what's being said, and what's waiting to be.
fn hush() {
    SYNTH.with(|cell| {
        if let Some(synth) = cell.borrow().as_ref() {
            // AVSpeechBoundaryImmediate.
            let _: bool = unsafe { msg_send![&**synth, stopSpeakingAtBoundary: 0isize] };
        }
    });
}

fn speak(text: &str) {
    let (Some(synth_class), Some(utt_class)) = (AnyClass::get(c"AVSpeechSynthesizer"), AnyClass::get(c"AVSpeechUtterance")) else {
        log::warn!("ride: no speech on this phone");
        return;
    };
    SYNTH.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            let synth: Retained<AnyObject> = unsafe { msg_send![synth_class, new] };
            *cell = Some(synth);
        }
        let Some(synth) = cell.as_ref() else { return };
        let words = NSString::from_str(text);
        let utterance: Option<Retained<AnyObject>> = unsafe { msg_send![utt_class, speechUtteranceWithString: &*words] };
        let Some(utterance) = utterance else { return };
        if let Some(voice_class) = AnyClass::get(c"AVSpeechSynthesisVoice") {
            let lang = NSString::from_str("en-AU");
            let voice: Option<Retained<AnyObject>> = unsafe { msg_send![voice_class, voiceWithLanguage: &*lang] };
            if let Some(v) = voice {
                let _: () = unsafe { msg_send![&*utterance, setVoice: &*v] };
            }
        }
        let _: () = unsafe { msg_send![&**synth, speakUtterance: &*utterance] };
    });
}
