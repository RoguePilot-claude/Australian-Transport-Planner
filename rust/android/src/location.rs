//! Where the phone is, through java/au/trainplanner/rust/Locator.java: followed while the
//! Map tab is open (once allowed), and asked for when "Near me" or "Pick on map" is tapped.
//! Android asks for permission the first time.

use trainplanner_core::map::LatLon;

/// What the phone said when asked where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fix {
    /// A position, how far off it may be in metres, and how old it is in seconds.
    At(LatLon, f64, u64),
    /// The app isn't allowed to know (yet: the permission question may be up).
    Denied,
    /// No position yet.
    Waiting,
}

/// Asks for permission the first time, else for a fresh position.
pub fn start() {
    if let Err(e) = super::widget::call_static("au.trainplanner.rust.Locator", "start", None) {
        log::warn!("location: {e}");
    }
}

/// Whether the app may use location: allowed, Android will still ask, or Android won't
/// ask again (turned off, or never asked yet).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Permission {
    Granted,
    /// Something covers the app, such as Android's question about it.
    Asking,
    /// Android was asked before and was told no, but will ask again.
    Rationale,
    /// The app has never asked: Android will ask the first time.
    Never,
    /// Asked before, and Android won't ask again (turned off, or "Don't ask again").
    No,
}

pub fn permission() -> Permission {
    match super::widget::call_static_string("au.trainplanner.rust.Locator", "state") {
        Ok(s) => permission_from(&s),
        Err(e) => {
            log::warn!("location: {e}");
            Permission::No
        }
    }
}

/// Reads Locator.state()'s answer.
fn permission_from(s: &str) -> Permission {
    match s {
        "granted" => Permission::Granted,
        "asking" => Permission::Asking,
        "rationale" => Permission::Rationale,
        "never" => Permission::Never,
        _ => Permission::No,
    }
}

/// The card over the map about location: 0 none, 1 "Allow location" (Android will ask),
/// 2 "Location is off" with a button to the app's settings. None while Android's question
/// is up, for a few seconds after a tap that asks (`quiet`), or after "Not now" (`later`).
pub fn card(p: Permission, quiet: bool, later: bool) -> i32 {
    match p {
        Permission::Granted | Permission::Asking => 0,
        _ if quiet || later => 0,
        Permission::No => 2,
        Permission::Never | Permission::Rationale => 1,
    }
}

/// Keeps the position fresh every couple of seconds (on), or stops (off).
pub fn follow(on: bool) {
    if let Err(e) = super::widget::call_static("au.trainplanner.rust.Locator", "follow", Some(on)) {
        log::warn!("location: {e}");
    }
}

/// Opens the app's page in Android's settings.
pub fn open_settings() {
    if let Err(e) = super::widget::call_static("au.trainplanner.rust.Locator", "openSettings", None) {
        log::warn!("location: {e}");
    }
}

/// The newest position the phone has.
pub fn fix() -> Fix {
    match super::widget::call_static_string("au.trainplanner.rust.Locator", "where") {
        Ok(s) => parse(&s),
        Err(e) => {
            log::warn!("location: {e}");
            Fix::Waiting
        }
    }
}

fn parse(s: &str) -> Fix {
    if s == "denied" {
        return Fix::Denied;
    }
    let p: Vec<f64> = s.split(',').filter_map(|v| v.trim().parse().ok()).collect();
    match p[..] {
        // Exactly 0, 0 (in the sea off Africa) is a phone with no real position yet.
        [lat, lon, _, _] if lat == 0.0 && lon == 0.0 => Fix::Waiting,
        [lat, lon, acc, age] if lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0 => {
            Fix::At(LatLon::new(lat, lon), acc, age as u64)
        }
        _ => Fix::Waiting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read() {
        assert_eq!(parse("-37.9,145.1,12.5,30"), Fix::At(LatLon::new(-37.9, 145.1), 12.5, 30));
        assert_eq!(parse("denied"), Fix::Denied);
        assert_eq!(parse(""), Fix::Waiting);
        // No real position: 0, 0 or out of range.
        assert_eq!(parse("0.0,0.0,20,1"), Fix::Waiting);
        assert_eq!(parse("-137.9,145.1,12.5,30"), Fix::Waiting);
    }

    #[test]
    fn the_card_asks_until_android_wont() {
        assert_eq!(permission_from("never"), Permission::Never);
        assert_eq!(permission_from("no"), Permission::No);
        assert_eq!(permission_from("granted"), Permission::Granted);
        // Never asked: offer to allow it, whatever the app tapped before.
        assert_eq!(card(Permission::Never, false, false), 1);
        assert_eq!(card(Permission::Rationale, false, false), 1);
        // Android won't ask: the app's settings.
        assert_eq!(card(Permission::No, false, false), 2);
        // Nothing while Android's question is up, just after a tap, or after "Not now".
        assert_eq!(card(Permission::Asking, false, false), 0);
        assert_eq!(card(Permission::No, true, false), 0);
        assert_eq!(card(Permission::Never, false, true), 0);
        assert_eq!(card(Permission::Granted, false, false), 0);
    }
}
