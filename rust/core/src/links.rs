/// A walk between two stations, given by name so it survives GTFS id changes.
#[derive(Clone, Debug, PartialEq)]
pub struct WalkingLink {
    pub station_a: String,
    pub station_b: String,
    pub seconds: i32,
    pub note: String,
}

/// Walking pace on a link, along the path given: the same 1.2 m/s as walks to tram and bus
/// stops.
const WALK_M_PER_S: f64 = 1.2;
/// Seconds per metre of depth to climb or descend. Escalators slope at 30 degrees, so each
/// metre of depth is 2 m of escalator, and they move at about 0.5 m/s.
const CLIMB_S_PER_M: f64 = 4.0;
/// Finding the way, waiting at the top of an escalator and the like.
const FIND_WAY_S: f64 = 60.0;

/// How long a change takes on foot, platform to platform: `walk_m` metres along the way you
/// actually walk (concourses, subways, along the platforms) and `climb_m` metres of depth
/// up and down, rounded up to the whole minute.
pub fn link_seconds(walk_m: f64, climb_m: f64) -> i32 {
    let s = FIND_WAY_S + walk_m / WALK_M_PER_S + climb_m * CLIMB_S_PER_M;
    ((s / 60.0).ceil() * 60.0) as i32
}

/// The defaults, platform to platform. Transport Victoria says it "takes about four minutes
/// to walk across each concourse" (read 14 December 2026), which leaves out the escalators:
/// Town Hall's platforms are 27 m and State Library's 36 m below the street.
/// - Flinders Street to Town Hall: about 370 m from the middle of a Flinders Street platform
///   by the Degraves Street subway and Campbell Arcade to the middle of a Town Hall platform,
///   21 m down from the arcade to Town Hall's platforms and 6 m from Flinders Street's: 8 min,
///   as PTV's journey planner gives it.
/// - Melbourne Central to State Library: about 340 m along the concourse and the platforms,
///   26 m from the concourse to State Library's platforms and 13 m to Melbourne Central's:
///   9 min. An estimate; no official platform to platform figure found.
/// - North Melbourne to Arden: a street walk; 8 min as before, no distance checked.
pub const DEFAULT_TEXT: &str = "\
# Walks the planner can use between stations, platform to platform.
# Format: Station A | Station B | metres walked | metres of depth climbed | note
#    or:  Station A | Station B | seconds | note
Melbourne Central | State Library | 340 | 39 | Underground concourse and escalators, about 9 min
Flinders Street | Town Hall | 370 | 27 | Degraves St subway, Campbell Arcade and escalators, about 8 min
North Melbourne | Arden | 480 | Street walk, about 8 min
";

pub fn defaults() -> Vec<WalkingLink> {
    parse(DEFAULT_TEXT)
}

/// Parses lines of "Station A | Station B | seconds | note"; blank lines and # comments are skipped.
pub fn parse(text: &str) -> Vec<WalkingLink> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('|').map(str::trim).collect();
            // Two numbers: metres walked and metres climbed. One: seconds.
            let (seconds, note) = match parts.get(3).and_then(|c| c.parse::<f64>().ok()) {
                Some(climb) => (link_seconds(parts.get(2)?.parse().ok()?, climb), parts.get(4)),
                None => (parts.get(2)?.parse().ok()?, parts.get(3)),
            };
            Some(WalkingLink {
                station_a: parts[0].to_string(),
                station_b: parts[1].to_string(),
                seconds,
                note: note.unwrap_or(&"").to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_count_the_escalators() {
        let by = |a: &str| defaults().into_iter().find(|l| l.station_a == a).unwrap().seconds;
        assert_eq!(by("Flinders Street"), 8 * 60);
        assert_eq!(by("Melbourne Central"), 9 * 60);
        assert_eq!(by("North Melbourne"), 8 * 60);
    }

    #[test]
    fn a_file_can_give_seconds_or_metres() {
        let l = parse("A | B | 300 | old note\nC | D | 120 | 0 | flat\n");
        assert_eq!((l[0].seconds, l[0].note.as_str()), (300, "old note"));
        assert_eq!((l[1].seconds, l[1].note.as_str()), (180, "flat"));
    }
}
