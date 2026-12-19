//! Timetable zips. Where the agency's download is open, phones are sent to it (a redirect,
//! none of our bandwidth). Where it wants a key (Sydney), we keep a mirror: checked once a
//! day with a conditional request, downloaded to a side file, opened as a zip, then swapped in.

use crate::budget::Budget;
use crate::config::StaticMode;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use trainplanner_core::city::City;

pub struct StaticFile {
    pub city: City,
    pub url: &'static str,
    pub route: String,
    pub mode: StaticMode,
    pub path: PathBuf,
    pub meta: Mutex<Meta>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Meta {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub size: Option<u64>,
    pub fetched_unix: Option<u64>,
    pub checked_unix: Option<u64>,
    pub last_error: Option<String>,
}

impl StaticFile {
    fn meta_path(&self) -> PathBuf {
        self.path.with_extension("meta.json")
    }

    pub fn load_meta(&self) {
        if let Ok(t) = std::fs::read_to_string(self.meta_path()) {
            if let Ok(m) = serde_json::from_str(&t) {
                *self.meta.lock().unwrap() = m;
            }
        }
    }

    fn save_meta(&self) {
        let m = self.meta.lock().unwrap().clone();
        let _ = std::fs::write(self.meta_path(), serde_json::to_vec_pretty(&m).unwrap_or_default());
    }

    pub fn ready(&self) -> bool {
        self.path.is_file()
    }

    pub fn status(&self) -> serde_json::Value {
        let m = self.meta.lock().unwrap();
        serde_json::json!({
            "route": self.route,
            "mode": format!("{:?}", self.mode).to_lowercase(),
            "ready": self.mode == StaticMode::Redirect || self.ready(),
            "size": m.size,
            "fetched_unix": m.fetched_unix,
            "checked_unix": m.checked_unix,
            "last_error": m.last_error,
        })
    }

    /// Checks the agency for a newer zip and downloads it if there is one.
    pub async fn mirror(&self, budget: &Budget, client: &reqwest::Client, upstream: &str, key: Option<&str>) {
        let res = self.mirror_inner(budget, client, upstream, key).await;
        {
            let mut m = self.meta.lock().unwrap();
            m.checked_unix = Some(crate::unix_now());
            match &res {
                Ok(_) => m.last_error = None,
                Err(e) => m.last_error = Some(e.clone()),
            }
        }
        match res {
            Ok(true) => crate::log!("{}: new timetable zip mirrored", self.route),
            Ok(false) => {}
            Err(e) => crate::log!("{}: {e}", self.route),
        }
        self.save_meta();
    }

    async fn mirror_inner(&self, budget: &Budget, client: &reqwest::Client, upstream: &str, key: Option<&str>) -> Result<bool, String> {
        let needs_key = self.city.timetable_needs_key();
        if needs_key && key.is_none() {
            return Err("no key configured".into());
        }
        if needs_key && !budget.take().await {
            return Err("skipped: call budget used up".into());
        }
        let mut req = client.get(upstream).timeout(Duration::from_secs(30 * 60));
        if let (true, Some(k)) = (needs_key, key) {
            for (h, v) in self.city.live_headers(k) {
                req = req.header(h, v);
            }
        }
        if self.ready() {
            let m = self.meta.lock().unwrap().clone();
            if let Some(e) = m.etag {
                req = req.header("If-None-Match", e);
            }
            if let Some(lm) = m.last_modified {
                req = req.header("If-Modified-Since", lm);
            }
        }
        let resp = req.send().await.map_err(|e| e.without_url().to_string())?;
        if resp.status().as_u16() == 304 {
            return Ok(false);
        }
        if !resp.status().is_success() {
            return Err(format!("agency answered HTTP {}", resp.status().as_u16()));
        }
        let header = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        let (etag, last_modified) = (header("etag"), header("last-modified"));
        if let Some(dir) = self.path.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(|e| e.to_string())?;
        }
        let part = self.path.with_extension("zip.part");
        let mut out = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
        let mut size = 0u64;
        let mut body = resp.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| e.without_url().to_string())?;
            size += chunk.len() as u64;
            out.write_all(&chunk).await.map_err(|e| e.to_string())?;
        }
        out.flush().await.map_err(|e| e.to_string())?;
        drop(out);
        let check = part.clone();
        tokio::task::spawn_blocking(move || {
            let f = std::fs::File::open(&check).map_err(|e| e.to_string())?;
            let z = zip::ZipArchive::new(f).map_err(|e| format!("download isn't a zip: {e}"))?;
            if z.is_empty() {
                return Err("download is an empty zip".to_string());
            }
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())??;
        if self.ready() {
            let _ = tokio::fs::rename(&self.path, self.path.with_extension("zip.prev")).await;
        }
        tokio::fs::rename(&part, &self.path).await.map_err(|e| e.to_string())?;
        let mut m = self.meta.lock().unwrap();
        m.etag = etag;
        m.last_modified = last_modified;
        m.size = Some(size);
        m.fetched_unix = Some(crate::unix_now());
        Ok(true)
    }
}
