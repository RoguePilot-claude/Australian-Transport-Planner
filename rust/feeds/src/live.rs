//! Live GTFS Realtime feeds: fetched from the agency with our key, checked, kept in memory
//! as the agency's own Protocol Buffers bytes and handed to every phone unchanged.

use crate::budget::Budget;
use bytes::Bytes;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use trainplanner_core::city::City;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Trips,
    Alerts,
    Positions,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Trips => "trips",
            Kind::Alerts => "alerts",
            Kind::Positions => "positions",
        }
    }
}

pub struct Feed {
    pub city: City,
    pub kind: Kind,
    /// The agency's address, as in the app.
    pub url: &'static str,
    /// Our path for it: `/<city>/<agency host>/<path>`, as `City::fetch_url` makes it.
    pub route: String,
    pub interval: Duration,
    pub state: Mutex<State>,
    /// One fetch at a time per feed, whoever asks (the poller or a phone).
    pub fetching: tokio::sync::Mutex<()>,
}

#[derive(Default)]
pub struct State {
    pub bytes: Option<Bytes>,
    pub etag: String,
    pub fetched_at: Option<Instant>,
    pub fetched_unix: u64,
    /// The feed header's own timestamp, when it has one.
    pub feed_time: Option<u64>,
    pub last_asked: Option<Instant>,
    pub last_error: Option<String>,
    /// Failures in a row, and no new try before `retry_at`: doubling from the feed's
    /// interval up to ten minutes, so a broken feed doesn't eat the day's calls.
    pub fail_streak: u32,
    pub retry_at: Option<Instant>,
    pub polls: u64,
    pub fails: u64,
    pub served: u64,
    pub not_modified: u64,
}

impl Feed {
    fn failed(&self, why: String, wait: Duration) {
        let mut s = self.state.lock().unwrap();
        s.fails += 1;
        s.fail_streak += 1;
        s.retry_at = Some(Instant::now() + wait);
        s.last_error = Some(why);
    }

    pub fn age(&self) -> Option<Duration> {
        self.state.lock().unwrap().fetched_at.map(|t| t.elapsed())
    }

    pub fn status(&self) -> serde_json::Value {
        let s = self.state.lock().unwrap();
        serde_json::json!({
            "route": self.route,
            "kind": self.kind.name(),
            "interval_s": self.interval.as_secs(),
            "age_s": s.fetched_at.map(|t| t.elapsed().as_secs()),
            "bytes": s.bytes.as_ref().map(|b| b.len()),
            "feed_time": s.feed_time,
            "asked_s_ago": s.last_asked.map(|t| t.elapsed().as_secs()),
            "polls": s.polls,
            "fails": s.fails,
            "served": s.served,
            "not_modified": s.not_modified,
            "last_error": s.last_error,
            "retry_in_s": s.retry_at.map(|t| t.saturating_duration_since(Instant::now()).as_secs()),
        })
    }
}

/// Refreshes `feed` unless it is fresher than `fresh_for`. Returns quietly on any failure,
/// noting it in the feed's state; what was cached stays.
pub async fn refresh(feed: &Feed, fresh_for: Duration, budget: &Budget, client: &reqwest::Client, upstream: &str, key: Option<&str>) {
    let _one = feed.fetching.lock().await;
    if feed.age().is_some_and(|a| a < fresh_for) {
        return; // someone else just did it
    }
    if feed.state.lock().unwrap().retry_at.is_some_and(|t| Instant::now() < t) {
        return;
    }
    // Open feeds (Translink, Adelaide Metro) need no key.
    let key = match key {
        Some(k) => k,
        None if !feed.city.live_needs_key() => "",
        None => {
            feed.failed("no key configured".into(), Duration::from_secs(600));
            return;
        }
    };
    if !budget.take().await {
        feed.failed("skipped: our call budget is used up for now".into(), Duration::from_secs(5));
        return;
    }
    let mut req = client.get(upstream).timeout(Duration::from_secs(15));
    for (h, v) in feed.city.live_headers(key) {
        req = req.header(h, v);
    }
    let got = match req.send().await {
        Ok(r) if r.status().is_success() => r.bytes().await.map_err(|e| e.without_url().to_string()),
        Ok(r) => Err(format!("agency answered HTTP {}", r.status().as_u16())),
        Err(e) => Err(e.without_url().to_string()),
    };
    let checked = got.and_then(|b| check(&b).map(|t| (b, t)));
    feed.state.lock().unwrap().polls += 1;
    let (bytes, feed_time) = match checked {
        Ok(ok) => ok,
        Err(e) => {
            crate::log!("{}: {e}", feed.route);
            let streak = feed.state.lock().unwrap().fail_streak.min(10);
            feed.failed(e, (feed.interval * 2u32.pow(streak)).min(Duration::from_secs(600)));
            return;
        }
    };
    let mut s = feed.state.lock().unwrap();
    s.fail_streak = 0;
    s.retry_at = None;
    s.etag = format!("\"{:016x}-{}\"", fnv(&bytes), bytes.len());
    s.bytes = Some(bytes);
    s.fetched_at = Some(Instant::now());
    s.fetched_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    s.feed_time = feed_time;
    s.last_error = None;
}

/// Is this a GTFS Realtime feed? An agency's error page (HTML) or a JSON answer (Auckland,
/// asked wrongly) must not replace good data. Returns the header's timestamp.
pub fn check(b: &[u8]) -> Result<Option<u64>, String> {
    if b.first() != Some(&0x0a) {
        let start: String = String::from_utf8_lossy(&b[..b.len().min(40)]).chars().filter(|c| !c.is_control()).collect();
        return Err(format!("not a GTFS-R feed ({} bytes, starts {start:?})", b.len()));
    }
    let mut feed = trainplanner_core::live::LiveFeed::default();
    trainplanner_core::live::read_feed(b, &mut feed).map_err(|e| format!("feed doesn't read: {e}"))?;
    Ok(header_timestamp(b))
}

/// FeedMessage.header (1) .timestamp (3), read by hand: the core reader skips the header.
fn header_timestamp(b: &[u8]) -> Option<u64> {
    let (tag, rest) = varint(b)?;
    if tag != (1 << 3 | 2) {
        return None;
    }
    let (len, rest) = varint(rest)?;
    let mut h = rest.get(..len as usize)?;
    while !h.is_empty() {
        let (tag, rest) = varint(h)?;
        match tag & 7 {
            0 => {
                let (v, rest) = varint(rest)?;
                if tag >> 3 == 3 {
                    return Some(v);
                }
                h = rest;
            }
            2 => {
                let (len, rest) = varint(rest)?;
                h = rest.get(len as usize..)?;
            }
            _ => return None,
        }
    }
    None
}

fn varint(b: &[u8]) -> Option<(u64, &[u8])> {
    let mut v = 0u64;
    for (i, byte) in b.iter().enumerate().take(10) {
        v |= ((byte & 0x7f) as u64) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((v, &b[i + 1..]));
        }
    }
    None
}

fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3))
}

#[cfg(test)]
pub mod tests {
    /// A FeedMessage with only a header: version "2.0", timestamp `ts`.
    pub fn tiny_feed(ts: u64) -> Vec<u8> {
        let mut header = vec![0x0a, 3, b'2', b'.', b'0', 0x18];
        let mut v = ts;
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                header.push(byte);
                break;
            }
            header.push(byte | 0x80);
        }
        let mut out = vec![0x0a, header.len() as u8];
        out.extend(header);
        out
    }

    #[test]
    fn checks_feeds_and_reads_their_time() {
        assert_eq!(super::check(&tiny_feed(1_766_000_000)).unwrap(), Some(1_766_000_000));
        assert!(super::check(b"<html>Quota exceeded</html>").is_err());
        assert!(super::check(b"{\"header\":{}}").is_err());
        assert!(super::check(b"").is_err());
    }
}
