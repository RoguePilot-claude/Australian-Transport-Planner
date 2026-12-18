//! Getting a new timetable: from the Settings tab's buttons, and about weekly by itself from
//! a background job (java/au/trainplanner/rust/TimetableJob.java) that Android runs on Wi-Fi.
//! Both save the timetable with a small note of when it was saved (timetable_info.txt), which
//! the Trip tab and the widget use to warn when it's out of date.

use super::{Progress, CACHE_FILE, GTFS_URL, SETTINGS_FILE};
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use trainplanner_core::freshness::{self, TimetableInfo};
use trainplanner_core::gtfs::Mode;
use trainplanner_core::settings::Settings;
use trainplanner_core::Feed;

pub const INFO_FILE: &str = "timetable_info.txt";
const JOB_CLASS: &str = "au.trainplanner.rust.TimetableJob";

/// Held while a timetable is downloaded or imported, so the app and the job never write the
/// saved timetable at the same time.
static WRITING: Mutex<()> = Mutex::new(());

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
    if let Some(i) = read_info(dir) {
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
    }
    .into()
}

/// Reports download progress every 2 MB while the zip streams through.
struct Counting<'a, R> {
    inner: R,
    done: u64,
    last: u64,
    total: Option<u64>,
    progress: &'a Progress,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        if self.done - self.last > 2 << 20 {
            self.last = self.done;
            let mb = self.done as f32 / 1_048_576.0;
            match self.total {
                Some(t) => (self.progress)(
                    format!("Downloading timetable… {mb:.0} of {:.0} MB", t as f32 / 1_048_576.0),
                    self.done as f32 / t as f32,
                ),
                None => (self.progress)(format!("Downloading timetable… {mb:.0} MB"), -1.0),
            }
        }
        Ok(n)
    }
}

fn remove_parts(parts: &[(Mode, PathBuf)]) {
    for (_, p) in parts {
        let _ = std::fs::remove_file(p);
    }
}

/// Streams the download, keeping only the metro train, tram and bus parts (the 300 MB file
/// is never written to the phone), reads them and saves the result as the timetable.
pub fn download_and_save(dir: &Path, progress: &Progress) -> Result<Feed, String> {
    let _writing = WRITING.try_lock().map_err(|_| "The timetable is already being updated. Try again in a few minutes.".to_string())?;
    let parts_dir = dir.join("parts");
    std::fs::create_dir_all(&parts_dir).map_err(|e| e.to_string())?;
    let resp = ureq::get(GTFS_URL).call().map_err(|e| format!("Download failed: {e}"))?;
    let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let reader = Counting { inner: resp.into_reader(), done: 0, last: 0, total, progress };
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

/// Reads a full Victorian zip, or a plain GTFS zip, and saves it as the timetable.
pub fn import_and_save(zip: &Path, dir: &Path, progress: &Progress) -> Result<Feed, String> {
    let _writing = WRITING.try_lock().map_err(|_| "The timetable is already being updated. Try again in a few minutes.".to_string())?;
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

/// What the background job does: download a new timetable when it's due and updates are
/// on. "updated", "" when nothing was due, or "error: ..." to have Android try again later.
pub fn update_if_due(dir: &Path) -> String {
    let settings = Settings::decode(&std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap_or_default());
    if !settings.auto_update || !freshness::needs_update(read_info(dir).as_ref(), now_unix()) {
        return String::new();
    }
    let quiet: Progress = Box::new(|_, _| {});
    match download_and_save(dir, &quiet) {
        Ok(_) => "updated".into(),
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
