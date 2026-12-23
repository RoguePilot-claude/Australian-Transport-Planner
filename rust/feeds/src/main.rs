//! atp-feeds: ATP's own feed server.
//!
//! The app, with `city::PROXY` set to `Access::Proxy("https://<us>")`, asks for every
//! timetable and live address as `/<city id>/<agency host>/<path>`. This server answers
//! exactly those paths (built from the app's own core crate, so they can't drift) and
//! nothing else: it is not an open proxy. Live feeds are polled with our keys within each
//! agency's limits and only while phones are asking; every phone gets the same cached bytes.
//!
//! Run: `atp-feeds <feeds.toml>`. See docs/SERVER.md.

mod budget;
mod config;
mod live;
mod statics;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use budget::Budget;
use config::{Config, StaticMode};
use live::{Feed, Kind};
use statics::StaticFile;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tower::ServiceExt;
use trainplanner_core::city::{Access, City, Source};

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => {{
        let s = $crate::unix_now();
        eprintln!("{:02}:{:02}:{:02}Z {}", s / 3600 % 24, s / 60 % 60, s % 60, format!($($t)*));
    }};
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

enum Target {
    Live(Arc<Feed>),
    Static(Arc<StaticFile>),
}

struct CityRt {
    city: City,
    conf: config::CityConfig,
    budget: Budget,
    key: Option<String>,
    feeds: Vec<Arc<Feed>>,
    statics: Vec<Arc<StaticFile>>,
}

struct App {
    conf: Config,
    cities: Vec<CityRt>,
    routes: HashMap<String, (usize, Target)>,
    client: reqwest::Client,
    started: Instant,
    /// Requests this minute per phone address: (minute started, count).
    per_ip: std::sync::Mutex<HashMap<String, (Instant, u32)>>,
}

impl App {
    /// The address actually fetched: the agency's, or the test stand-in's.
    fn upstream(&self, url: &str) -> String {
        match &self.conf.upstream_override {
            Some(o) => format!("{}/{}", o.trim_end_matches('/'), url.split_once("://").map_or(url, |(_, r)| r)),
            None => url.to_string(),
        }
    }

    fn too_many(&self, ip: String) -> bool {
        let mut m = self.per_ip.lock().unwrap();
        if m.len() > 10_000 {
            m.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(60));
        }
        let e = m.entry(ip).or_insert((Instant::now(), 0));
        if e.0.elapsed() >= Duration::from_secs(60) {
            *e = (Instant::now(), 0);
        }
        e.1 += 1;
        e.1 > self.conf.per_ip_per_minute
    }

    fn wanted(&self, f: &Feed, c: &CityRt) -> bool {
        c.conf.always_warm
            || f.state.lock().unwrap().last_asked.is_some_and(|t| t.elapsed() < Duration::from_secs(self.conf.idle_after_secs))
    }

    fn fresh_for(f: &Feed, c: &CityRt) -> Duration {
        f.interval.mul_f64(c.budget.stretch())
    }
}

/// Our path for an agency address: exactly what the app asks for.
fn route_of(city: City, url: &str) -> String {
    city.fetch_url(url, Access::Proxy(""))
}

fn build(conf: Config) -> Result<App, String> {
    let keys = config::load_keys(&conf.keys_file);
    let saved: HashMap<String, budget::Saved> = std::fs::read_to_string(conf.data_dir.join("budget.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut cities = Vec::new();
    let mut routes = HashMap::new();
    for city in City::ALL {
        let Some(cc) = conf.city.get(city.id()).cloned() else {
            log!("{}: not in the config, not served", city.id());
            continue;
        };
        if city.timetable_needs_key() && cc.timetable != StaticMode::Mirror {
            return Err(format!("{}: its timetable download needs our key, so set timetable = \"mirror\"", city.id()));
        }
        let idx = cities.len();
        let mut feeds = Vec::new();
        for (kind, urls, secs) in [
            (Kind::Trips, city.trip_updates(), cc.trips_secs),
            (Kind::Alerts, city.alerts(), cc.alerts_secs),
            (Kind::Positions, city.positions(), cc.positions_secs),
            // Buses: fetched like the rest, but only while phones ask (they ask only for
            // trips that use a bus).
            (Kind::Trips, city.bus_trip_updates(), cc.trips_secs),
            (Kind::Alerts, city.bus_alerts(), cc.alerts_secs),
            (Kind::Positions, city.bus_positions(), cc.positions_secs),
        ] {
            for u in urls {
                let f = Arc::new(Feed {
                    city,
                    kind,
                    url: u.url,
                    route: route_of(city, u.url),
                    interval: Duration::from_secs(secs.max(5)),
                    state: Default::default(),
                    fetching: Default::default(),
                });
                routes.insert(f.route.clone(), (idx, Target::Live(f.clone())));
                feeds.push(f);
            }
        }
        let zips: Vec<(&'static str, &'static str)> = match city.source() {
            Source::Victorian(url) => vec![(url, "gtfs")],
            Source::Parts(parts) => parts.iter().map(|p| (p.url, p.file)).collect(),
        };
        let mut st = Vec::new();
        for (url, file) in zips {
            let s = Arc::new(StaticFile {
                city,
                url,
                route: route_of(city, url),
                mode: cc.timetable,
                path: conf.data_dir.join("static").join(city.id()).join(format!("{file}.zip")),
                meta: Default::default(),
            });
            s.load_meta();
            routes.insert(s.route.clone(), (idx, Target::Static(s.clone())));
            st.push(s);
        }
        let key = keys.get(&config::key_var(city.id())).cloned();
        log!(
            "{}: {} live feeds, {} timetable zips ({:?}), key {}",
            city.id(),
            feeds.len(),
            st.len(),
            cc.timetable,
            match (&key, (city.has_live() && city.live_needs_key()) || city.timetable_needs_key()) {
                (_, false) => "not needed",
                (Some(_), true) => "set",
                (None, true) => "missing",
            }
        );
        cities.push(CityRt {
            city,
            budget: Budget::new(cc.per_minute, cc.day_budget(), cc.gap_ms, saved.get(city.id()).copied().unwrap_or_default()),
            conf: cc,
            key,
            feeds,
            statics: st,
        });
    }
    let client = reqwest::Client::builder()
        .user_agent(concat!("atp-feeds/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    Ok(App { conf, cities, routes, client, started: Instant::now(), per_ip: Default::default() })
}

/// One loop per city: poll each feed phones have asked for lately, when it's due.
async fn poll_city(app: Arc<App>, idx: usize) {
    let c = &app.cities[idx];
    loop {
        for f in &c.feeds {
            let fresh_for = App::fresh_for(f, c);
            let due = f.age().is_none_or(|a| a >= fresh_for);
            if due && app.wanted(f, c) {
                live::refresh(f, fresh_for, &c.budget, &app.client, &app.upstream(f.url), c.key.as_deref()).await;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Mirrored timetable zips: checked at start, then every `static_check_hours`.
async fn mirror_loop(app: Arc<App>) {
    loop {
        for c in &app.cities {
            for s in c.statics.iter().filter(|s| s.mode == StaticMode::Mirror) {
                s.mirror(&c.budget, &app.client, &app.upstream(s.url), c.key.as_deref()).await;
            }
        }
        tokio::time::sleep(Duration::from_secs(app.conf.static_check_hours.max(1) * 3600)).await;
    }
}

/// Saves today's call counts each minute, so a restart doesn't forget them.
async fn save_budgets(app: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        write_budgets(&app);
    }
}

fn write_budgets(app: &App) {
    let m: HashMap<&str, budget::Saved> = app.cities.iter().map(|c| (c.city.id(), c.budget.saved())).collect();
    let _ = std::fs::write(app.conf.data_dir.join("budget.json"), serde_json::to_vec(&m).unwrap_or_default());
}

fn plain(code: StatusCode, msg: &str) -> Response {
    let mut r = (code, msg.to_string()).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Every phone request. Only the app's own addresses are answered.
async fn serve(State(app): State<Arc<App>>, req: Request) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return plain(StatusCode::METHOD_NOT_ALLOWED, "GET only");
    }
    let Some((idx, target)) = app.routes.get(req.uri().path()) else {
        return plain(StatusCode::NOT_FOUND, "not one of the app's feeds");
    };
    // Behind the tunnel every request comes from loopback; Cloudflare names the phone.
    let ip = req.headers().get("cf-connecting-ip").and_then(|v| v.to_str().ok()).unwrap_or("local").to_string();
    if app.too_many(ip) {
        let mut r = plain(StatusCode::TOO_MANY_REQUESTS, "slow down");
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        return r;
    }
    let c = &app.cities[*idx];
    match target {
        Target::Live(f) => {
            let inm = req.headers().get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).map(str::to_string);
            serve_live(&app, c, f, inm).await
        }
        Target::Static(s) => match s.mode {
            StaticMode::Redirect => {
                let mut r = StatusCode::FOUND.into_response();
                r.headers_mut().insert(header::LOCATION, HeaderValue::from_str(&app.upstream(s.url)).unwrap());
                r
            }
            StaticMode::Mirror if s.ready() => {
                // Range requests and If-Modified-Since are handled by ServeFile.
                let (parts, _) = req.into_parts();
                let req = Request::from_parts(parts, Body::empty());
                match tower_http::services::ServeFile::new(&s.path).oneshot(req).await {
                    Ok(r) => r.map(Body::new),
                    Err(never) => match never {},
                }
            }
            StaticMode::Mirror => {
                let mut r = plain(StatusCode::SERVICE_UNAVAILABLE, "timetable not mirrored yet");
                r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("600"));
                r
            }
        },
    }
}

async fn serve_live(app: &App, c: &CityRt, f: &Feed, if_none_match: Option<String>) -> Response {
    f.state.lock().unwrap().last_asked = Some(Instant::now());
    let fresh_for = App::fresh_for(f, c);
    // Cold (nobody asked for a while) or never fetched: fetch now, a phone is waiting. A
    // little past due is left to the poller, which runs every second.
    if f.age().is_none_or(|a| a > fresh_for + Duration::from_secs(5)) {
        let _ = tokio::time::timeout(
            Duration::from_secs(10),
            live::refresh(f, fresh_for, &c.budget, &app.client, &app.upstream(f.url), c.key.as_deref()),
        )
        .await;
    }
    let mut s = f.state.lock().unwrap();
    let age = s.fetched_at.map(|t| t.elapsed());
    let (Some(bytes), Some(age)) = (s.bytes.clone(), age) else {
        drop(s);
        let mut r = plain(StatusCode::SERVICE_UNAVAILABLE, "live feed not available yet");
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
        return r;
    };
    // A feed paced slower than the usual limit isn't out of date until its next fetch is
    // overdue.
    if age > Duration::from_secs(app.conf.max_stale_secs).max(fresh_for + Duration::from_secs(60)) {
        drop(s);
        let mut r = plain(StatusCode::SERVICE_UNAVAILABLE, "live feed is out of date");
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
        return r;
    }
    let max_age = fresh_for.saturating_sub(age).as_secs().max(1);
    let etag = s.etag.clone();
    let matched = if_none_match.as_deref() == Some(etag.as_str());
    if matched {
        s.not_modified += 1;
    } else {
        s.served += 1;
    }
    let feed_time = s.feed_time;
    drop(s);
    let mut r = if matched { StatusCode::NOT_MODIFIED.into_response() } else { Body::from(bytes).into_response() };
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-protobuf"));
    h.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    h.insert(header::CACHE_CONTROL, HeaderValue::from_str(&format!("public, max-age={max_age}")).unwrap());
    h.insert("x-feed-age", HeaderValue::from(age.as_secs()));
    if let Some(t) = feed_time {
        h.insert("x-feed-timestamp", HeaderValue::from(t));
    }
    r
}

async fn status(State(app): State<Arc<App>>) -> Response {
    let cities: Vec<_> = app
        .cities
        .iter()
        .map(|c| {
            serde_json::json!({
                "city": c.city.id(),
                "key": c.key.is_some(),
                "budget": c.budget.status(),
                "feeds": c.feeds.iter().map(|f| f.status()).collect::<Vec<_>>(),
                "timetable": c.statics.iter().map(|s| s.status()).collect::<Vec<_>>(),
            })
        })
        .collect();
    axum::Json(serde_json::json!({ "up_s": app.started.elapsed().as_secs(), "cities": cities })).into_response()
}

async fn shutdown(app: Arc<App>) {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        tokio::select! { _ = ctrl_c => {}, _ = term.recv() => {} }
    }
    #[cfg(not(unix))]
    let _ = ctrl_c.await;
    write_budgets(&app);
    log!("stopping");
}

/// Every path the app can ask for, as JSON: for a Cloudflare Worker (or anything else) to
/// take its allowlist from the app's own core crate instead of a hand-kept copy.
fn routes_json() -> serde_json::Value {
    let mut out = Vec::new();
    for city in City::ALL {
        for (kind, urls) in [
            ("trips", city.trip_updates()),
            ("alerts", city.alerts()),
            ("positions", city.positions()),
            ("trips", city.bus_trip_updates()),
            ("alerts", city.bus_alerts()),
            ("positions", city.bus_positions()),
        ] {
            for u in urls {
                out.push(serde_json::json!({
                    "city": city.id(), "kind": kind, "route": route_of(city, u.url), "url": u.url, "key": city.live_needs_key()
                }));
            }
        }
        let zips: Vec<&str> = match city.source() {
            Source::Victorian(url) => vec![url],
            Source::Parts(parts) => parts.iter().map(|p| p.url).collect(),
        };
        for url in zips {
            out.push(serde_json::json!({
                "city": city.id(), "kind": "timetable", "route": route_of(city, url), "url": url, "key": city.timetable_needs_key()
            }));
        }
    }
    serde_json::Value::Array(out)
}

#[tokio::main]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("--routes") {
        println!("{}", serde_json::to_string_pretty(&routes_json()).unwrap());
        return;
    }
    let path = std::env::args().nth(1).unwrap_or_else(|| "feeds.toml".into());
    let conf = match config::load(Path::new(&path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("atp-feeds: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = std::fs::create_dir_all(&conf.data_dir) {
        eprintln!("atp-feeds: {}: {e}", conf.data_dir.display());
        std::process::exit(2);
    }
    let (bind, admin_bind) = (conf.bind.clone(), conf.admin_bind.clone());
    let app = match build(conf) {
        Ok(a) => Arc::new(a),
        Err(e) => {
            eprintln!("atp-feeds: {e}");
            std::process::exit(2);
        }
    };
    for i in 0..app.cities.len() {
        tokio::spawn(poll_city(app.clone(), i));
    }
    tokio::spawn(mirror_loop(app.clone()));
    tokio::spawn(save_budgets(app.clone()));

    let public = Router::new().route("/healthz", get(|| async { "ok" })).fallback(serve).with_state(app.clone());
    let admin = Router::new().route("/status", get(status)).route("/healthz", get(|| async { "ok" })).with_state(app.clone());
    let pl = tokio::net::TcpListener::bind(&bind).await.unwrap_or_else(|e| panic!("bind {bind}: {e}"));
    let al = tokio::net::TcpListener::bind(&admin_bind).await.unwrap_or_else(|e| panic!("bind {admin_bind}: {e}"));
    log!("serving phones on {bind}, status on {admin_bind}");
    tokio::spawn(async move { axum::serve(al, admin).await });
    axum::serve(pl, public).with_graceful_shutdown(shutdown(app)).await.expect("server");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_are_the_apps_paths() {
        let url = "https://api.transport.nsw.gov.au/v2/gtfs/realtime/metro";
        // What the app asks for, minus its base address, is our route.
        let app_asks = City::Sydney.fetch_url(url, Access::Proxy("https://feeds.example.com"));
        assert_eq!(format!("https://feeds.example.com{}", route_of(City::Sydney, url)), app_asks);
        assert_eq!(route_of(City::Sydney, url), "/sydney/api.transport.nsw.gov.au/v2/gtfs/realtime/metro");
    }

    /// The Worker's allowlist is a copy; this fails when city.rs changes and it isn't redone.
    #[test]
    fn worker_routes_file_is_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/worker/src/routes.json");
        let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(file, routes_json(), "redo it: cargo run -- --routes > worker/src/routes.json");
    }
}
