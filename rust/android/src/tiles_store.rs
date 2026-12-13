//! Fetching and keeping OpenStreetMap tiles for the street map (see trainplanner_core::tiles
//! for the policy they're used under). One background thread fetches the tiles the map
//! asks for, one at a time and the middle of the screen first, and saves each as a file;
//! the map draws from the files. A tile is used for a week before it's checked again (with
//! its ETag, so an unchanged tile isn't sent twice). Nothing is fetched ahead of being
//! looked at, and the folder is trimmed to the most recently fetched tiles.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};
use trainplanner_core::tiles::{TileKey, KEEP_SECONDS, USER_AGENT};

/// The folder is trimmed to this many tiles (about 20 KB each) when the app starts.
const KEEP_TILES: usize = 3000;
/// A tile that failed isn't asked for again for this long.
const RETRY_AFTER: Duration = Duration::from_secs(60);

pub struct TileStore {
    dir: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    /// Tiles to fetch, the most wanted first.
    wanted: Vec<TileKey>,
    /// Tiles known to have a file, and whether it's been seen to be under a week old.
    on_disk: HashMap<TileKey, bool>,
    /// Tiles known to have no file yet.
    absent: HashSet<TileKey>,
    failed: HashMap<TileKey, Instant>,
    /// The tile server refused the app (say, blocked): stop asking until the app restarts.
    refused: bool,
}

impl TileStore {
    /// Starts the fetching thread. `fetched` is called (on that thread) after each new tile.
    pub fn start(dir: PathBuf, fetched: impl Fn() + Send + 'static) -> Arc<TileStore> {
        let store = Arc::new(TileStore { dir, state: Mutex::new(State::default()), wake: Condvar::new() });
        let s = store.clone();
        std::thread::spawn(move || {
            trim(&s.dir, KEEP_TILES);
            s.run(fetched);
        });
        store
    }

    pub fn path(&self, key: TileKey) -> PathBuf {
        self.dir.join(key.file())
    }

    /// Whether the tile has a file to draw.
    pub fn has(&self, key: TileKey) -> bool {
        let mut st = self.state.lock().unwrap();
        if st.on_disk.contains_key(&key) {
            return true;
        }
        if st.absent.contains(&key) {
            return false;
        }
        if self.path(key).exists() {
            st.on_disk.insert(key, false);
            true
        } else {
            st.absent.insert(key);
            false
        }
    }

    /// The tiles the map shows now, the most wanted first: those with no file, or a file
    /// over a week old, are fetched. Replaces what was asked for before, so tiles scrolled
    /// past aren't fetched.
    pub fn want(&self, keys: &[TileKey]) {
        let mut wanted = Vec::new();
        let mut stale = Vec::new();
        for &k in keys {
            if !self.has(k) {
                wanted.push(k);
                continue;
            }
            let fresh = self.state.lock().unwrap().on_disk.get(&k).copied().unwrap_or(false);
            if !fresh {
                let age = std::fs::metadata(self.path(k))
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                    .map_or(0, |d| d.as_secs());
                if age > KEEP_SECONDS {
                    stale.push(k);
                } else {
                    self.state.lock().unwrap().on_disk.insert(k, true);
                }
            }
        }
        // Missing tiles before ones that only need checking.
        wanted.extend(stale);
        let mut st = self.state.lock().unwrap();
        let now = Instant::now();
        st.failed.retain(|_, t| now.duration_since(*t) < RETRY_AFTER);
        let failed = st.failed.clone();
        st.wanted = wanted.into_iter().filter(|k| !failed.contains_key(k)).collect();
        if !st.wanted.is_empty() {
            self.wake.notify_one();
        }
    }

    fn run(&self, fetched: impl Fn()) {
        let agent = ureq::AgentBuilder::new()
            .user_agent(USER_AGENT)
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build();
        loop {
            let key = {
                let mut st = self.state.lock().unwrap();
                while st.wanted.is_empty() || st.refused {
                    st = self.wake.wait(st).unwrap();
                }
                st.wanted.remove(0)
            };
            match self.fetch(&agent, key) {
                Ok(true) => fetched(),
                Ok(false) => {}
                Err(refused) => {
                    let mut st = self.state.lock().unwrap();
                    st.failed.insert(key, Instant::now());
                    if refused {
                        log::warn!("tile server refused the app; no more tiles until a restart");
                        st.refused = true;
                    }
                }
            }
        }
    }

    /// Fetches one tile. Ok(true) when a new picture was saved, Ok(false) when the saved one
    /// is still right; Err(true) when the server refused the app outright.
    fn fetch(&self, agent: &ureq::Agent, key: TileKey) -> Result<bool, bool> {
        let path = self.path(key);
        let etag_path = path.with_extension("etag");
        let mut req = agent.get(&key.url());
        let etag = std::fs::read_to_string(&etag_path).ok().filter(|_| path.exists());
        if let Some(e) = &etag {
            req = req.set("If-None-Match", e.trim());
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => {
                log::warn!("tile {}: HTTP {code}", key.file());
                return Err(code == 403 || code == 418 || code == 429);
            }
            Err(e) => {
                log::warn!("tile {}: {e}", key.file());
                return Err(false);
            }
        };
        if resp.status() == 304 {
            // Unchanged: use the saved one for another week.
            let _ = std::fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
            self.state.lock().unwrap().on_disk.insert(key, true);
            return Ok(false);
        }
        let new_etag = resp.header("ETag").map(str::to_string);
        let mut bytes = Vec::new();
        if resp.into_reader().take(2 << 20).read_to_end(&mut bytes).is_err() || !bytes.starts_with(b"\x89PNG") {
            return Err(false);
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("part");
        if std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
            return Err(false);
        }
        match new_etag {
            Some(e) => {
                let _ = std::fs::write(&etag_path, e);
            }
            None => {
                let _ = std::fs::remove_file(&etag_path);
            }
        }
        let mut st = self.state.lock().unwrap();
        st.absent.remove(&key);
        st.on_disk.insert(key, true);
        Ok(true)
    }
}

/// Deletes the oldest tiles once there are more than `keep`, down to three quarters of it.
fn trim(dir: &Path, keep: usize) {
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "png") {
                let t = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                files.push((t, p));
            }
        }
    }
    if files.len() <= keep {
        return;
    }
    files.sort();
    let drop = files.len() - keep * 3 / 4;
    for (_, p) in files.into_iter().take(drop) {
        let _ = std::fs::remove_file(p.with_extension("etag"));
        let _ = std::fs::remove_file(p);
    }
}
