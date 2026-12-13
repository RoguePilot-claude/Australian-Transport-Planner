//! Where the phone is, through java/au/trainplanner/rust/Locator.java. Asked for only when
//! "Near me" or "Pick on map" is tapped; Android asks for permission the first time.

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
        [lat, lon, acc, age] if lat.is_finite() && lon.is_finite() => Fix::At(LatLon::new(lat, lon), acc, age as u64),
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
    }
}
