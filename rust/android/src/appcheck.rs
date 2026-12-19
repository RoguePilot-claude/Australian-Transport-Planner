//! Looking for a newer build of the app on GitHub: by itself about once a day when the app
//! opens (if Settings allows it), and from Settings > App's "Check now". A newer build shows
//! a notice on the Trip tab (and layout 3's home screen) with "Download", which downloads
//! the APK inside the app (with progress) into files/updates/ and hands it to Android's
//! installer (java/.../AppInstaller.java), and "Not now", which hides that build's notice.
//! Android asks once to allow installs from ATP, and confirms every install itself.
//! Checking fails quietly when offline; only a check by hand says what went wrong.

use super::{AppWindow, Shared};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use trainplanner_core::appupdate::{self, CheckState};

const STATE_FILE: &str = "update_check.txt";
const UPDATES_DIR: &str = "updates";
const INSTALLER: &str = "au.trainplanner.rust.AppInstaller";
/// Set while a check runs, so two never overlap.
static CHECKING: AtomicBool = AtomicBool::new(false);
/// Set while a build downloads.
static DOWNLOADING: AtomicBool = AtomicBool::new(false);

/// This app's build number, baked in by the release workflow (0 for a build made by hand).
pub fn own() -> u32 {
    appupdate::own_build(option_env!("TRAINPLANNER_BUILD"))
}

fn load(dir: &Path) -> CheckState {
    CheckState::decode(&std::fs::read_to_string(dir.join(STATE_FILE)).unwrap_or_default())
}

fn save(dir: &Path, s: &CheckState) {
    if let Err(e) = std::fs::write(dir.join(STATE_FILE), s.encode()) {
        log::warn!("update check: {e}");
    }
}

/// Where a downloaded build is saved.
fn apk_path(dir: &Path, build: u32) -> PathBuf {
    dir.join(UPDATES_DIR).join(appupdate::apk_name(build))
}

/// Deletes downloads that aren't for `keep` (older builds, this one once installed, and
/// half-finished downloads).
fn tidy(dir: &Path, keep: Option<u32>) {
    let Ok(entries) = std::fs::read_dir(dir.join(UPDATES_DIR)) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if appupdate::build_of_apk(&name).is_none_or(|b| Some(b) != keep) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Puts what the last check found on screen.
pub fn show(ui: &AppWindow, dir: &Path) {
    let s = load(dir);
    let own = own();
    let now = super::update::now_unix();
    ui.set_app_update_notice(s.to_show(own).map(|r| appupdate::notice(own, r)).unwrap_or_default().into());
    ui.set_app_update_newer(s.newer(own).is_some());
    ui.set_app_update_ready(s.newer(own).is_some_and(|r| apk_path(dir, r.build).is_file()));
    // On the iPhone there's no installer to hand an APK to: "Download" opens the release
    // page, where the build's ATP.ipa is, to install with a sideloading tool.
    if cfg!(target_os = "ios") {
        ui.set_app_update_ready(false);
        if s.newer(own).is_some() {
            ui.set_app_update_note("Opens the release page in Safari: download ATP.ipa there and install it with Sideloadly, as before.".into());
        }
    }
    ui.set_app_update_status(appupdate::status(own, &s, &appupdate::ago(now - s.checked)).into());
}

/// Asks GitHub for its list of releases and returns the newest build with an APK. The list
/// isn't in build order, so every page is read.
fn fetch() -> Result<Option<appupdate::Release>, String> {
    let mut best: Option<appupdate::Release> = None;
    for page in 1..=appupdate::MAX_PAGES {
        let resp = ureq::get(&appupdate::releases_page(page))
            .set("User-Agent", "Australian-Transport-Planner-app")
            .set("Accept", "application/vnd.github+json")
            .timeout(Duration::from_secs(20))
            .call()
            .map_err(|e| match e {
                ureq::Error::Status(403 | 429, _) => "GitHub asked to wait a while. Try again later.".to_string(),
                ureq::Error::Status(code, _) => format!("GitHub answered {code}. Try again later."),
                ureq::Error::Transport(_) => "Couldn't reach GitHub. Check the connection.".to_string(),
            })?;
        let body = resp.into_string().map_err(|e| format!("Couldn't read GitHub's answer ({e})"))?;
        if let Some(r) = appupdate::newest_release(&body)? {
            if best.as_ref().is_none_or(|b| r.build > b.build) {
                best = Some(r);
            }
        }
        if appupdate::page_len(&body) < appupdate::PER_PAGE {
            break;
        }
    }
    Ok(best)
}

/// Checks in the background and shows the result. `by_hand` is "Check now": it always asks
/// and says when something went wrong; otherwise it asks only when a day has passed and
/// keeps quiet about errors (the next launch tries again).
pub fn check(ui: &AppWindow, dir: PathBuf, by_hand: bool) {
    if !by_hand && !load(&dir).due(super::update::now_unix()) {
        return;
    }
    if CHECKING.swap(true, Ordering::SeqCst) {
        return;
    }
    if by_hand {
        ui.set_app_update_checking(true);
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = fetch();
        if let Ok(latest) = &result {
            let mut s = load(&dir);
            s.checked = super::update::now_unix();
            s.latest = latest.clone();
            save(&dir, &s);
        } else if let Err(e) = &result {
            log::warn!("update check: {e}");
        }
        CHECKING.store(false, Ordering::SeqCst);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_app_update_checking(false);
            show(&ui, &dir);
            if let (true, Err(e)) = (by_hand, result) {
                ui.set_app_update_status(e.into());
            }
        });
    });
}

/// Shows what was last found, checks if it's due, and wires the buttons.
pub fn start(ui: &AppWindow, app: &Shared) {
    let dir = app.lock().unwrap().base_dir.clone();
    // Once a downloaded build is installed (or a newer one is out), its file goes.
    if !DOWNLOADING.load(Ordering::SeqCst) {
        tidy(&dir, load(&dir).newer(own()).map(|r| r.build));
    }
    show(ui, &dir);
    if app.lock().unwrap().session.settings().app_update_check {
        check(ui, dir.clone(), false);
    }

    let weak = ui.as_weak();
    let d = dir.clone();
    ui.on_app_update_get(move || {
        let ui = weak.unwrap();
        let Some(r) = load(&d).newer(own()).cloned() else { return };
        if cfg!(target_os = "ios") {
            if let Err(e) = super::widget::open_url(&r.page_url) {
                log::warn!("app update: {e}");
            }
            return;
        }
        if apk_path(&d, r.build).is_file() {
            install(&ui, &d, r.build);
        } else {
            download(&ui, d.clone(), r);
        }
    });
    let weak = ui.as_weak();
    let d = dir.clone();
    ui.on_app_update_later(move || {
        let mut s = load(&d);
        if let Some(b) = s.latest.as_ref().map(|r| r.build) {
            s.dismissed = b;
            save(&d, &s);
        }
        show(&weak.unwrap(), &d);
    });
    let weak = ui.as_weak();
    ui.on_app_update_check(move || check(&weak.unwrap(), dir.clone(), true));
}

/// Hands a downloaded build to Android's installer, and says what happened.
fn install(ui: &AppWindow, dir: &Path, build: u32) {
    let path = apk_path(dir, build);
    let text = match super::widget::call_static_string_arg(INSTALLER, "install", &path.to_string_lossy()) {
        Ok(r) if r == "allow" => {
            "Turn on \"Allow from this source\" for ATP, then come back and tap Install.".to_string()
        }
        Ok(r) if r == "started" || r.is_empty() => String::new(),
        Ok(r) => format!("Couldn't open the installer ({}).", r.trim_start_matches("error: ")),
        Err(e) => format!("Couldn't open the installer ({e})."),
    };
    ui.set_app_update_note(text.into());
}

/// Downloads `r`'s APK into the updates folder with progress, then opens the installer.
fn download(ui: &AppWindow, dir: PathBuf, r: appupdate::Release) {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return;
    }
    ui.set_app_update_note("".into());
    ui.set_app_update_busy(appupdate::download_text(r.build, 0, None).into());
    ui.set_app_update_progress(-1.0);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let progress = |text: String, frac: f32| {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_app_update_busy(text.into());
                ui.set_app_update_progress(frac);
            });
        };
        let result = fetch_apk(&dir, &r, &progress);
        DOWNLOADING.store(false, Ordering::SeqCst);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_app_update_busy("".into());
            show(&ui, &dir);
            match result {
                Ok(()) => install(&ui, &dir, r.build),
                Err(e) => {
                    log::warn!("update download: {e}");
                    ui.set_app_update_note(e.into());
                }
            }
        });
    });
}

fn fetch_apk(dir: &Path, r: &appupdate::Release, progress: &dyn Fn(String, f32)) -> Result<(), String> {
    let folder = dir.join(UPDATES_DIR);
    std::fs::create_dir_all(&folder).map_err(|e| format!("Couldn't save the download ({e})."))?;
    tidy(dir, None);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .user_agent("Australian-Transport-Planner-app")
        .build();
    let resp = agent.get(&r.apk_url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("The download failed (GitHub answered {code}). Try again later."),
        ureq::Error::Transport(_) => "The download failed. Check the connection and try again.".to_string(),
    })?;
    let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let part = folder.join(format!("{}.part", appupdate::apk_name(r.build)));
    let mut out = std::fs::File::create(&part).map_err(|e| format!("Couldn't save the download ({e})."))?;
    let mut reader = resp.into_reader();
    let (mut buf, mut done, mut start) = (vec![0u8; 64 * 1024], 0u64, Vec::new());
    let mut shown = Instant::now();
    let copied = loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(_) => break Err("The download stopped. Check the connection and try again.".to_string()),
        };
        if start.len() < 4 {
            start.extend_from_slice(&buf[..n.min(4 - start.len())]);
        }
        if let Err(e) = out.write_all(&buf[..n]) {
            break Err(format!("Couldn't save the download ({e})."));
        }
        done += n as u64;
        if shown.elapsed() > Duration::from_millis(250) {
            shown = Instant::now();
            let frac = total.filter(|&t| t > 0).map_or(-1.0, |t| done as f32 / t as f32);
            progress(appupdate::download_text(r.build, done, total), frac);
        }
    };
    let finished = copied.and_then(|_| out.sync_all().map_err(|e| format!("Couldn't save the download ({e})."))).and_then(|_| {
        if appupdate::looks_like_apk(&start, done, total) {
            std::fs::rename(&part, apk_path(dir, r.build)).map_err(|e| format!("Couldn't save the download ({e})."))
        } else {
            Err("The download didn't come through whole. Try again.".to_string())
        }
    });
    if finished.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    finished
}
