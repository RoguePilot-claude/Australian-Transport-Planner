//! Alerts for saved trips at the times you usually travel, as AT Mobile, Opal Travel and the
//! Translink app give them: while a window chosen in Settings is open, the next train of each
//! saved trip (home to work and back, once those are set) is looked at every few minutes, and
//! a notification says when it's cancelled, running late or has a service alert.

use crate::favourites::Favourite;
use crate::live::{LiveFeed, LiveLevel};
use crate::session::Session;
use crate::widget::{PinNews, NOTIFY_LATE_MIN};
use crate::{clock, Date, Seconds};

/// How often to look while a window is open.
pub const WATCH_EVERY: Seconds = 10 * 60;

/// When saved trips are watched (Settings > Alerts for saved trips).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SavedWatch {
    Off,
    /// Weekdays 6 to 10 am, the trips as saved.
    Mornings,
    /// Weekdays 3 to 7 pm, the trips the way back.
    Evenings,
    /// Both.
    #[default]
    Weekdays,
    /// Every day 6 am to 10 pm: as saved until noon, the way back after.
    EveryDay,
}

impl SavedWatch {
    /// In the order the Settings tab lists them.
    pub const CHOICES: [SavedWatch; 5] = [SavedWatch::Weekdays, SavedWatch::Mornings, SavedWatch::Evenings, SavedWatch::EveryDay, SavedWatch::Off];

    pub fn label(self) -> &'static str {
        match self {
            SavedWatch::Weekdays => "Weekday mornings (6-10) and evenings (3-7, the way back)",
            SavedWatch::Mornings => "Weekday mornings, 6-10",
            SavedWatch::Evenings => "Weekday evenings, 3-7, the way back",
            SavedWatch::EveryDay => "Every day, 6 am to 10 pm",
            SavedWatch::Off => "Off",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            SavedWatch::Off => "off",
            SavedWatch::Mornings => "mornings",
            SavedWatch::Evenings => "evenings",
            SavedWatch::Weekdays => "weekdays",
            SavedWatch::EveryDay => "everyday",
        }
    }

    pub fn from_key(k: &str) -> Option<SavedWatch> {
        SavedWatch::CHOICES.into_iter().find(|w| w.key() == k)
    }

    /// The windows on `date` as (from, to, the way back), seconds after midnight.
    fn windows(self, date: Date) -> Vec<(Seconds, Seconds, bool)> {
        const H: Seconds = 3600;
        let weekday = date.weekday() < 5;
        match self {
            SavedWatch::Off => vec![],
            SavedWatch::Mornings if weekday => vec![(6 * H, 10 * H, false)],
            SavedWatch::Evenings if weekday => vec![(15 * H, 19 * H, true)],
            SavedWatch::Weekdays if weekday => vec![(6 * H, 10 * H, false), (15 * H, 19 * H, true)],
            SavedWatch::EveryDay => vec![(6 * H, 12 * H, false), (12 * H, 22 * H, true)],
            _ => vec![],
        }
    }

    /// Whether a window is open at `now` on `date`, and if so whether it's for the way back.
    pub fn open_at(self, date: Date, now: Seconds) -> Option<bool> {
        self.windows(date).into_iter().find(|&(a, b, _)| (a..b).contains(&now)).map(|w| w.2)
    }

    /// Seconds until the next window opens (0: never, the watch is off).
    pub fn next_in(self, date: Date, now: Seconds) -> Seconds {
        for days in 0..8 {
            let d = date.add_days(days);
            for (a, _, _) in self.windows(d) {
                let at = a + days * 24 * 3600;
                if at > now {
                    return at - now;
                }
            }
        }
        0
    }
}

/// How far back to look for a late train that hasn't left yet.
const LOOK_BACK: Seconds = 40 * 60;

/// News on the next train of each of `trips` (the way back when `back`) at `now` on `today`
/// with `feed`: cancelled, 3+ min late or with a service alert. Its key changes only when the
/// news does, so a notification sounds once.
pub fn saved_news(session: &mut Session, trips: &[Favourite], back: bool, today: Date, now: Seconds, feed: &LiveFeed) -> PinNews {
    let mut news = PinNews { refresh_in: WATCH_EVERY, ..Default::default() };
    if !session.has_feed() {
        return news;
    }
    let (mut lines, mut key) = (Vec::new(), Vec::new());
    let mut worst = "";
    for f in trips {
        let (from, to) = if back { (&f.to, &f.from) } else { (&f.from, &f.to) };
        // Planned on the timetable with the news laid over, so a cancelled train shows.
        session.set_live(today, None);
        // A late train is still the next one after its timetabled time, so look back for it;
        // where that finds none still to leave (very frequent trains), look from now.
        let mut next = None;
        for (since, trains) in [(LOOK_BACK, 8), (0, 1)] {
            let Ok(mut rows) = session.plan_trains(today, from, to, (now - since).max(0), false, trains) else { continue };
            session.apply_live(&mut rows, Some(feed));
            next = rows.into_iter().find(|r| {
                // By its first train only: one later on being late doesn't bring it back.
                r.has_journey && r.first_of_train && r.depart_at + r.first_ride_late() >= now
            });
            if next.is_some() {
                break;
            }
        }
        let Some(v) = next else { continue };
        let late = v.legs.iter().filter_map(|l| l.live_offset.parse::<i32>().ok()).max().unwrap_or(0);
        let what = match v.live_level {
            LiveLevel::Problem => {
                let cancelled = v.live_summary.starts_with(crate::live::CANCELLED);
                if cancelled || worst.is_empty() || worst == "running late" || worst == "service alert" {
                    worst = if cancelled { "train cancelled" } else { "you may miss a change" };
                }
                v.live_summary.split(". ").next().unwrap_or("Disruption").to_string()
            }
            _ if late >= NOTIFY_LATE_MIN => {
                if worst.is_empty() || worst == "service alert" {
                    worst = "running late";
                }
                format!("running about {late} min late")
            }
            _ if !v.alerts.is_empty() => {
                if worst.is_empty() {
                    worst = "service alert";
                }
                format!("alert: {}", v.alerts[0].0)
            }
            _ => continue,
        };
        key.push(format!("{from}>{to}:{}:{}", v.depart_at, match v.live_level {
            LiveLevel::Problem => "x".to_string(),
            _ if late >= NOTIFY_LATE_MIN => format!("late{}", late / 5),
            _ => format!("alert:{}", v.alerts[0].0),
        }));
        lines.push(format!("{from} → {to}, the {}: {what}", clock(v.depart_at)));
    }
    if lines.is_empty() {
        return news;
    }
    news.key = key.join("|");
    news.title = if lines.len() == 1 { format!("Your saved trip: {worst}") } else { format!("{} saved trips: {worst}", lines.len()) };
    news.text = lines.join("\n");
    news
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_open_on_weekdays_and_the_evening_one_goes_the_way_back() {
        let mon = Date::from_ymd(2026, 12, 14);
        let sat = Date::from_ymd(2026, 12, 19);
        let w = SavedWatch::Weekdays;
        assert_eq!(w.open_at(mon, 7 * 3600), Some(false));
        assert_eq!(w.open_at(mon, 16 * 3600), Some(true));
        assert_eq!(w.open_at(mon, 12 * 3600), None);
        assert_eq!(w.open_at(sat, 7 * 3600), None);
        assert_eq!(w.next_in(mon, 12 * 3600), 3 * 3600);
        // Friday night: Monday 6 am.
        assert_eq!(w.next_in(Date::from_ymd(2026, 12, 18), 20 * 3600), 10 * 3600 + 2 * 24 * 3600);
        assert_eq!(SavedWatch::EveryDay.open_at(sat, 13 * 3600), Some(true));
        assert_eq!(SavedWatch::Off.next_in(mon, 0), 0);
        assert_eq!(SavedWatch::from_key("everyday"), Some(SavedWatch::EveryDay));
    }

    #[test]
    fn the_next_train_of_a_saved_trip_with_its_news() {
        let d = Date::from_ymd(2026, 12, 14);
        let mut s = Session::default();
        s.set_feed(std::sync::Arc::new(crate::session::tests::feed()));
        let trips = [Favourite::new("Westall", "Upfield")];
        let mut feed = LiveFeed::default();
        let quiet = saved_news(&mut s, &trips, false, d, 7 * 3600 + 50 * 60, &feed);
        assert_eq!((quiet.key.as_str(), quiet.refresh_in), ("", WATCH_EVERY), "{quiet:?}");
        feed.delays.insert("u1".into(), crate::live::TripDelay { next: Some(6 * 60), ..Default::default() });
        let late = saved_news(&mut s, &trips, false, d, 7 * 3600 + 50 * 60, &feed);
        assert!(late.title == "Your saved trip: running late" && late.text.contains("Westall → Upfield"), "{late:?}");
        // Past its timetabled time, but its first train is late too and still to leave: the
        // news stays. (With only a later train late, the trip has left without you.)
        assert_eq!(saved_news(&mut s, &trips, false, d, 8 * 3600 + 3 * 60, &feed).key, "");
        feed.delays.insert("c1".into(), crate::live::TripDelay { next: Some(6 * 60), ..Default::default() });
        let still = saved_news(&mut s, &trips, false, d, 8 * 3600 + 3 * 60, &feed);
        assert!(still.key == late.key, "{still:?} {late:?}");
        feed.cancelled.insert("u1".into());
        let gone = saved_news(&mut s, &trips, false, d, 7 * 3600 + 50 * 60, &feed);
        assert!(gone.key != late.key && gone.title.ends_with("train cancelled"), "{gone:?}");
    }
}
