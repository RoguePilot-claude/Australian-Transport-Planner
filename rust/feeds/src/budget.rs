//! One agency's call budget: a per-minute window, a least gap between calls, and a daily
//! allowance that slows polling down when the day's calls run ahead of the clock.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct Budget {
    pub per_minute: u32,
    pub per_day: Option<u32>,
    gap: Duration,
    inner: Mutex<Inner>,
}

struct Inner {
    recent: VecDeque<Instant>,
    last_call: Option<Instant>,
    day: u64,
    used_today: u32,
    refused: u64,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy)]
pub struct Saved {
    pub day: u64,
    pub used_today: u32,
}

enum Check {
    Go,
    Wait(Duration),
    No,
}

fn utc_day_and_frac() -> (u64, f64) {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    (s / 86_400, (s % 86_400) as f64 / 86_400.0)
}

impl Budget {
    pub fn new(per_minute: u32, per_day: Option<u32>, gap_ms: u64, saved: Saved) -> Budget {
        let (day, _) = utc_day_and_frac();
        let used_today = if saved.day == day { saved.used_today } else { 0 };
        Budget {
            per_minute,
            per_day,
            gap: Duration::from_millis(gap_ms),
            inner: Mutex::new(Inner { recent: VecDeque::new(), last_call: None, day, used_today, refused: 0 }),
        }
    }

    fn check(&self) -> Check {
        let mut b = self.inner.lock().unwrap();
        let now = Instant::now();
        let (day, _) = utc_day_and_frac();
        if day != b.day {
            b.day = day;
            b.used_today = 0;
        }
        while b.recent.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60)) {
            b.recent.pop_front();
        }
        if self.per_day.is_some_and(|d| b.used_today >= d) || b.recent.len() as u32 >= self.per_minute {
            b.refused += 1;
            return Check::No;
        }
        if let Some(last) = b.last_call {
            let since = now.duration_since(last);
            if since < self.gap {
                return Check::Wait(self.gap - since);
            }
        }
        b.recent.push_back(now);
        b.last_call = Some(now);
        b.used_today += 1;
        Check::Go
    }

    /// Takes one call, waiting out the least gap; false if this minute's or today's calls are
    /// used up (the caller skips this poll and serves what it has).
    pub async fn take(&self) -> bool {
        loop {
            match self.check() {
                Check::Go => return true,
                Check::No => return false,
                Check::Wait(d) => tokio::time::sleep(d).await,
            }
        }
    }

    /// How much longer than configured to wait between polls: 1 while today's calls keep pace
    /// with the clock (with 5% to spare), up to 8 when they run ahead.
    pub fn stretch(&self) -> f64 {
        let Some(day_budget) = self.per_day else { return 1.0 };
        let (_, frac) = utc_day_and_frac();
        let allowed = day_budget as f64 * (frac + 0.05);
        let used = self.inner.lock().unwrap().used_today as f64;
        (used / allowed.max(1.0)).clamp(1.0, 8.0)
    }

    pub fn saved(&self) -> Saved {
        let b = self.inner.lock().unwrap();
        Saved { day: b.day, used_today: b.used_today }
    }

    pub fn status(&self) -> serde_json::Value {
        let b = self.inner.lock().unwrap();
        serde_json::json!({
            "per_minute": self.per_minute,
            "last_minute": b.recent.len(),
            "per_day": self.per_day,
            "used_today_utc": b.used_today,
            "refused": b.refused,
            "stretch": (self.stretch_locked(&b) * 100.0).round() / 100.0,
        })
    }

    fn stretch_locked(&self, b: &Inner) -> f64 {
        let Some(day_budget) = self.per_day else { return 1.0 };
        let (_, frac) = utc_day_and_frac();
        (b.used_today as f64 / (day_budget as f64 * (frac + 0.05)).max(1.0)).clamp(1.0, 8.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn minute_window_and_day_cap() {
        let b = Budget::new(3, Some(1000), 0, Saved::default());
        assert!(b.take().await && b.take().await && b.take().await);
        assert!(!b.take().await, "fourth call in a minute is refused");
        let d = Budget::new(100, Some(2), 0, Saved::default());
        assert!(d.take().await && d.take().await);
        assert!(!d.take().await, "day cap");
    }

    #[tokio::test]
    async fn gap_is_waited_out() {
        let b = Budget::new(100, None, 120, Saved::default());
        let t = Instant::now();
        assert!(b.take().await && b.take().await);
        assert!(t.elapsed() >= Duration::from_millis(115));
    }

    #[test]
    fn stretch_grows_when_ahead() {
        let (day, _) = utc_day_and_frac();
        let calm = Budget::new(100, Some(1_000_000), 0, Saved { day, used_today: 0 });
        assert_eq!(calm.stretch(), 1.0);
        let busy = Budget::new(100, Some(100), 0, Saved { day, used_today: 1000 });
        assert_eq!(busy.stretch(), 8.0);
    }
}
