//! Getting a new timetable for the city in use: from the Settings tab's buttons, and about
//! weekly by itself from a background job (java/au/trainplanner/rust/TimetableJob.java) that
//! Android runs on Wi-Fi.
//! Both save the timetable with a small note of when it was saved (timetable_info.txt), which
//! the Trip tab and the widget use to warn when it's out of date.

use super::{city, fetch, use_city, Progress, CACHE_FILE, LIVE_KEY_FILE, SETTINGS_FILE};
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use trainplanner_core::freshness::{self, TimetableInfo};
use trainplanner_core::city::{City, Source};
use trainplanner_core::gtfs::{Mode, PartFile};
use trainplanner_core::settings::Settings;
use trainplanner_core::Feed;

pub const INFO_FILE: &str = "timetable_info.txt";
const JOB_CLASS: &str = "au.trainplanner.rust.TimetableJob";

/// Held while a timetable is downloaded or imported, so the app and the job never write the
/// saved timetable at the same time.
static WRITING: Mutex<()> = Mutex::new(());

/// Holds [WRITING] while the timetable is written. A download that panicked leaves the lock
/// poisoned but free, so it's taken anyway rather than blocking every update until restart.
fn writing() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    match WRITING.try_lock() {
        Ok(g) => Ok(g),
        Err(std::sync::TryLockError::Poisoned(p)) => Ok(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => Err(ALREADY_UPDATING.to_string()),
    }
}

/// What a download or import says when the timetable is already being written (by the
/// background job, usually). The app takes it off the screen once that's over.
pub const ALREADY_UPDATING: &str = "The timetable is already being updated in the background. It shows here when it's done.";

/// Whether the timetable is being written just now, by the app or the job.
pub fn is_writing() -> bool {
    matches!(WRITING.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

/// Seconds since 1970, as the live feed and the timetable note count time.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The note saved with the timetable, if there is one.
pub fn read_info(dir: &Path) -> Option<TimetableInfo> {
    TimetableInfo::decode(&std::fs::read_to_string(dir.join(INFO_FILE)).ok()?)
}

/// The note for a timetable loaded from `dir`: the saved one, or for a timetable saved
/// before the app kept notes, one worked out from the feed, dated by the file and marked as
/// an older format so it updates.
pub fn info_for(dir: &Path, feed: &Feed) -> Option<TimetableInfo> {
    if let Some(mut i) = read_info(dir) {
        // Older notes took the last day anything was listed, which can be
        // months past the timetable's real end (a few Sydney services ran to October):
        // correct the note from the feed, so the widgets read the same.
        if let Some(last) = feed.service_until().filter(|&l| l != i.last) {
            i.last = last;
            let _ = std::fs::write(dir.join(INFO_FILE), i.encode());
        }
        return Some(i);
    }
    let saved = std::fs::metadata(dir.join(CACHE_FILE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    TimetableInfo::of(feed, saved).map(|i| TimetableInfo { format: 1, ..i })
}

/// Saves `feed` as the timetable, with its note.
fn save(dir: &Path, feed: &Feed) -> Result<(), String> {
    feed.save_cache(&dir.join(CACHE_FILE)).map_err(|e| e.to_string())?;
    match TimetableInfo::of(feed, now_unix()) {
        Some(i) => std::fs::write(dir.join(INFO_FILE), i.encode()).map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

fn reading_message(mode: Mode) -> String {
    match mode {
        Mode::Train => "Reading the train timetable…",
        Mode::Tram => "Reading the tram timetable…",
        Mode::Bus => "Reading the bus timetable (the biggest part)…",
        Mode::Ferry => "Reading the ferry timetable…",
    }
    .into()
}

/// Reports download progress as the zip streams through: once the first bytes come, then
/// every megabyte.
struct Counting<'a, R> {
    inner: R,
    done: u64,
    last: u64,
    total: Option<u64>,
    progress: &'a Progress,
    /// What's coming down, for the progress line ("timetable", "the bus timetable").
    what: String,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        let first = self.done == 0 && n > 0;
        self.done += n as u64;
        if first || self.done - self.last >= 1 << 20 {
            self.last = self.done;
            let (text, frac) = download_line(&self.what, self.done, self.total);
            (self.progress)(text, frac);
        }
        Ok(n)
    }
}

/// The progress line and bar for `done` bytes of `total` (when the server says how many):
/// "Downloading timetable… 12 of 95 MB (13%)" and its fraction, or "… 12 MB so far" and
/// an unknown fraction (-1).
fn download_line(what: &str, done: u64, total: Option<u64>) -> (String, f32) {
    let mb = |b: u64| b as f64 / 1_048_576.0;
    let places = |b: u64| if mb(b) < 10.0 { 1 } else { 0 };
    match total.filter(|&t| t > 0) {
        Some(t) => {
            let frac = (done as f64 / t as f64).min(1.0);
            (
                format!(
                    "Downloading {what}… {:.*} of {:.*} MB ({:.0}%)",
                    places(done),
                    mb(done),
                    places(t),
                    mb(t),
                    (frac * 100.0).floor()
                ),
                frac as f32,
            )
        }
        None => (format!("Downloading {what}… {:.*} MB so far", places(done), mb(done)), -1.0),
    }
}

fn remove_parts(parts: &[(Mode, PathBuf)]) {
    for (_, p) in parts {
        let _ = std::fs::remove_file(p);
    }
}

/// Downloads the city's timetable into its folder `dir` and saves it. `key` is the city's
/// API key, which Sydney's download needs.
pub fn download_and_save(dir: &Path, key: &str, progress: &Progress) -> Result<Feed, String> {
    let _writing = writing()?;
    let c = city();
    match c.source() {
        Source::Victorian(url) => download_victorian(dir, url, progress),
        Source::Parts(parts) => download_parts(dir, c, parts, key, progress),
    }
}

/// Streams the Victorian download, keeping only the metro train, tram and bus parts (the
/// 300 MB file is never written to the phone), reads them and saves the result.
fn download_victorian(dir: &Path, url: &str, progress: &Progress) -> Result<Feed, String> {
    let parts_dir = dir.join("parts");
    std::fs::create_dir_all(&parts_dir).map_err(|e| e.to_string())?;
    let resp = fetch(url, "", false, None).map_err(|e| format!("Download failed: {e}"))?;
    let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let reader = Counting { inner: resp.into_reader(), done: 0, last: 0, total, progress, what: "timetable".into() };
    let parts = Feed::extract_parts_from_stream(reader, &parts_dir)
        .map_err(|e| format!("Download failed: {e}. Check the connection and try again."))?;
    let result = if !parts.iter().any(|p| p.0 == Mode::Train) {
        Err("The download has no metro train timetable (folder 2). Has the file changed?".to_string())
    } else {
        Feed::read_parts(&parts, |m| progress(reading_message(m), -1.0)).map_err(|e| e.to_string()).and_then(|feed| {
            progress("Saving timetable…".into(), -1.0);
            save(dir, &feed).map(|_| feed)
        })
    };
    remove_parts(&parts);
    result
}

/// What a part is called in the progress line.
fn part_words(mode: Option<Mode>) -> &'static str {
    match mode {
        None => "the timetable",
        Some(Mode::Train) => "a train timetable",
        Some(Mode::Tram) => "a light rail timetable",
        Some(Mode::Bus) => "the bus timetable (the biggest part)",
        Some(Mode::Ferry) => "the ferry timetable",
    }
}

/// Downloads each part of the city's network to a file, then reads them all and saves the
/// result. A part with a fixed mode other than trains may be left out with a note in the log
/// (see [freshness::may_leave_out]: a network that's gone, or one not saved before); else any
/// part failing keeps the timetable already saved.
fn download_parts(dir: &Path, c: City, parts: &[trainplanner_core::city::Part], key: &str, progress: &Progress) -> Result<Feed, String> {
    let parts_dir = dir.join("parts");
    std::fs::create_dir_all(&parts_dir).map_err(|e| e.to_string())?;
    let mut files: Vec<PartFile> = Vec::new();
    let mut failed: Option<String> = None;
    let old = read_info(dir);
    for p in parts {
        let path = parts_dir.join(format!("{}.zip", p.file));
        let mut gone = false;
        let got = fetch(p.url, key, c.timetable_needs_key(), None).map_err(|e| match e {
            ureq::Error::Status(code @ (401 | 403), _) => {
                format!("{} turned the API key down (HTTP {code}). Check it under Live delays in Settings.", c.agency())
            }
            e => {
                gone = matches!(e, ureq::Error::Status(404 | 410, _));
                format!("Download failed: {e}")
            }
        });
        let saved = got.and_then(|resp| {
            let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
            let mut reader =
                Counting { inner: resp.into_reader(), done: 0, last: 0, total, progress, what: part_words(p.mode).to_string() };
            let mut out = std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| e.to_string())?);
            std::io::copy(&mut reader, &mut out).map_err(|e| format!("Download failed: {e}. Check the connection and try again."))?;
            std::io::Write::flush(&mut out).map_err(|e| e.to_string())?;
            Ok(())
        });
        match saved {
            Ok(()) => files.push(PartFile { mode: p.mode, prefix: p.prefix.to_string(), path }),
            Err(e) if p.mode.is_some_and(|m| m != Mode::Train && freshness::may_leave_out(old.as_ref(), m, gone)) && !e.contains("API key") => {
                log::warn!("timetable part {} left out: {e}", p.file);
                let _ = std::fs::remove_file(&path);
            }
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    let result = match failed {
        Some(e) => Err(e),
        None => Feed::read_part_files(&files, |m| progress(reading_part(m), -1.0)).map_err(|e| e.to_string()).and_then(|feed| {
            progress("Saving timetable…".into(), -1.0);
            save(dir, &feed).map(|_| feed)
        }),
    };
    for f in &files {
        let _ = std::fs::remove_file(&f.path);
    }
    result
}

fn reading_part(mode: Option<Mode>) -> String {
    match mode {
        Some(m) => reading_message(m),
        None => "Reading the timetable…".into(),
    }
}

/// Reads a full Victorian zip, or a plain GTFS zip, and saves it as the timetable.
pub fn import_and_save(zip: &Path, dir: &Path, progress: &Progress) -> Result<Feed, String> {
    let _writing = writing()?;
    let parts_dir = dir.join("parts");
    std::fs::create_dir_all(&parts_dir).map_err(|e| e.to_string())?;
    let parts = Feed::extract_parts(zip, &parts_dir).map_err(|e| e.to_string())?;
    let feed = if parts.is_empty() {
        Feed::read_zip_file(zip).map_err(|e| e.to_string())
    } else if !parts.iter().any(|p| p.0 == Mode::Train) {
        Err("This zip has no metro train timetable (folder 2).".to_string())
    } else {
        Feed::read_parts(&parts, |m| progress(reading_message(m), -1.0)).map_err(|e| e.to_string())
    };
    remove_parts(&parts);
    let feed = feed?;
    progress("Saving timetable…".into(), -1.0);
    save(dir, &feed)?;
    Ok(feed)
}

/// What the background job does: download a new timetable for the city in use when it's
/// due and updates are on. "updated", "" when nothing was due, or "error: ..." to have
/// Android try again later. `base` is the app's own folder.
pub fn update_if_due(base: &Path) -> String {
    let settings = Settings::decode(&std::fs::read_to_string(base.join(SETTINGS_FILE)).unwrap_or_default());
    let dir = use_city(base);
    if !settings.auto_update || !freshness::needs_update(read_info(&dir).as_ref(), now_unix()) {
        return String::new();
    }
    let key = std::fs::read_to_string(dir.join(LIVE_KEY_FILE)).unwrap_or_default();
    let quiet: Progress = Box::new(|_, _| {});
    match download_and_save(&dir, &key, &quiet) {
        Ok(_) => {
            // The walking map comes with it when it's missing or a month old.
            if super::walking::wanted(&dir) {
                if let Err(e) = super::walking::download(&dir, City::saved(base), &|_: String, _: f32| {}) {
                    log::warn!("timetable job: {e}");
                }
            }
            "updated".into()
        }
        Err(e) => {
            log::warn!("timetable job: {e}");
            format!("error: {e}")
        }
    }
}

/// Called by TimetableJob.nativeUpdate(String dataDir) on the job's own thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_au_trainplanner_rust_TimetableJob_nativeUpdate<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    dir: JString<'l>,
) -> jstring {
    let dir: String = match env.get_string(&dir) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let text = std::panic::catch_unwind(|| update_if_due(Path::new(&dir))).unwrap_or_else(|_| "error: the update stopped".into());
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Turns the daily check for a new timetable on or off.
pub fn schedule(on: bool) {
    if let Err(e) = super::widget::call_static(JOB_CLASS, "schedule", Some(on)) {
        log::warn!("timetable job: {e}");
    }
}

/// Asks for a check as soon as the phone is on Wi-Fi.
pub fn run_soon() {
    if let Err(e) = super::widget::call_static(JOB_CLASS, "runSoon", None) {
        log::warn!("timetable job: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::download_line;

    #[test]
    fn the_download_shows_how_far_it_has_got() {
        let mb = 1_048_576;
        let (text, frac) = download_line("timetable", 12 * mb, Some(95 * mb));
        assert_eq!(text, "Downloading timetable… 12 of 95 MB (12%)");
        assert!((frac - 12.0 / 95.0).abs() < 1e-6);
        let (text, frac) = download_line("a train timetable", mb / 2, Some(4 * mb));
        assert_eq!((text.as_str(), frac), ("Downloading a train timetable… 0.5 of 4.0 MB (12%)", 0.125));
        // The server didn't say how big: megabytes so far, and a bar that just moves.
        assert_eq!(download_line("timetable", 30 * mb, None), ("Downloading timetable… 30 MB so far".to_string(), -1.0));
        assert_eq!(download_line("timetable", 3 * mb, Some(0)).1, -1.0);
        // Never past the end, should the server have said less than it sent.
        assert_eq!(download_line("timetable", 5 * mb, Some(4 * mb)).1, 1.0);
    }
}
