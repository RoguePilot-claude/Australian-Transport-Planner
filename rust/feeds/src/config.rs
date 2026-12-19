//! The server's settings (feeds.toml) and its keys (an env file kept out of git).

use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
pub struct Config {
    /// Where phones reach us. Loopback by default: a tunnel or reverse proxy fronts it.
    #[serde(default = "d_bind")]
    pub bind: String,
    /// /status and /healthz for us only, never published.
    #[serde(default = "d_admin")]
    pub admin_bind: String,
    pub data_dir: PathBuf,
    pub keys_file: PathBuf,
    /// A live feed nobody has asked for in this long stops being polled.
    #[serde(default = "d_idle")]
    pub idle_after_secs: u64,
    /// Older than this, a feed is not served at all (503) rather than shown as live.
    #[serde(default = "d_stale")]
    pub max_stale_secs: u64,
    /// How often mirrored timetable zips are checked for a new version.
    #[serde(default = "d_static_hours")]
    pub static_check_hours: u64,
    /// Requests a minute from one address (by CF-Connecting-IP behind the tunnel) before 429.
    #[serde(default = "d_per_ip")]
    pub per_ip_per_minute: u32,
    /// Testing only: send every upstream request to `<this>/<agency host>/<path>`.
    #[serde(default)]
    pub upstream_override: Option<String>,
    pub city: HashMap<String, CityConfig>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct CityConfig {
    pub trips_secs: u64,
    pub positions_secs: u64,
    pub alerts_secs: u64,
    /// Our own ceiling on calls a minute to this agency (below its published limit).
    pub per_minute: u32,
    /// Our own ceiling on calls a day; a weekly limit is given as `per_week` and counts as a
    /// seventh of it a day.
    #[serde(default)]
    pub per_day: Option<u32>,
    #[serde(default)]
    pub per_week: Option<u32>,
    /// The least time between two calls to this agency.
    #[serde(default)]
    pub gap_ms: u64,
    /// How phones get the timetable zips: "redirect" (to the agency, no bandwidth of ours)
    /// or "mirror" (we download and serve them; needed where the download wants our key).
    #[serde(default)]
    pub timetable: StaticMode,
    /// Keep polling with nobody asking (otherwise feeds go quiet after `idle_after_secs`).
    #[serde(default)]
    pub always_warm: bool,
}

impl CityConfig {
    pub fn day_budget(&self) -> Option<u32> {
        let week = self.per_week.map(|w| w / 7);
        match (self.per_day, week) {
            (Some(d), Some(w)) => Some(d.min(w)),
            (d, w) => d.or(w),
        }
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StaticMode {
    #[default]
    Redirect,
    Mirror,
}

fn d_bind() -> String {
    "127.0.0.1:8787".into()
}
fn d_admin() -> String {
    "127.0.0.1:8788".into()
}
fn d_idle() -> u64 {
    600
}
fn d_stale() -> u64 {
    300
}
fn d_per_ip() -> u32 {
    300
}
fn d_static_hours() -> u64 {
    24
}

pub fn load(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads `MELBOURNE_KEY=...` style lines. A variable already in the environment wins, so a
/// service manager can hand keys in without the file. Values are never logged.
pub fn load_keys(path: &Path) -> HashMap<String, String> {
    let mut keys = HashMap::new();
    match std::fs::read_to_string(path) {
        Ok(text) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(m) = std::fs::metadata(path) {
                    if m.permissions().mode() & 0o077 != 0 {
                        crate::log!("warning: {} is readable by others; chmod 600 it", path.display());
                    }
                }
            }
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() {
                        keys.insert(k.trim().to_string(), v.to_string());
                    }
                }
            }
        }
        Err(e) => crate::log!("no keys file {} ({e}); keyed feeds will answer 503", path.display()),
    }
    for city in trainplanner_core::city::City::ALL {
        let name = key_var(city.id());
        if let Ok(v) = std::env::var(&name) {
            if !v.trim().is_empty() {
                keys.insert(name, v.trim().to_string());
            }
        }
    }
    keys
}

/// "sydney" -> "SYDNEY_KEY".
pub fn key_var(city_id: &str) -> String {
    format!("{}_KEY", city_id.to_ascii_uppercase())
}
