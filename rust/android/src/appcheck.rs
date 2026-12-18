//! Looking for a newer build of the app on GitHub: by itself about once a day when the app
//! opens (if Settings allows it), and from Settings > App's "Check now". A newer build shows
//! a notice on the Trip tab (and layout 3's home screen) with "Download", which opens the
//! APK in the phone's browser to install over this one, and "Not now", which hides that
//! build's notice. Fails quietly when offline; only a check by hand says what went wrong.

use super::{AppWindow, Shared};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use trainplanner_core::appupdate::{self, CheckState, RELEASES_URL};

const STATE_FILE: &str = "update_check.txt";
/// Set while a check runs, so two never overlap.
static CHECKING: AtomicBool = AtomicBool::new(false);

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

/// Puts what the last check found on screen.
pub fn show(ui: &AppWindow, dir: &Path) {
    let s = load(dir);
    let own = own();
    let now = super::update::now_unix();
    ui.set_app_update_notice(s.to_show(own).map(|r| appupdate::notice(own, r)).unwrap_or_default().into());
    ui.set_app_update_newer(s.newer(own).is_some());
    ui.set_app_update_status(appupdate::status(own, &s, &appupdate::ago(now - s.checked)).into());
}

/// Asks GitHub for its list of releases and returns the newest build with an APK.
fn fetch() -> Result<Option<appupdate::Release>, String> {
    let resp = ureq::get(RELEASES_URL)
        .set("User-Agent", "Melbourne-train-planner-app")
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(403 | 429, _) => "GitHub asked to wait a while. Try again later.".to_string(),
            ureq::Error::Status(code, _) => format!("GitHub answered {code}. Try again later."),
            ureq::Error::Transport(_) => "Couldn't reach GitHub. Check the connection.".to_string(),
        })?;
    let body = resp.into_string().map_err(|e| format!("Couldn't read GitHub's answer ({e})"))?;
    appupdate::newest_release(&body)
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
    let dir = app.lock().unwrap().data_dir.clone();
    show(ui, &dir);
    if app.lock().unwrap().session.settings().app_update_check {
        check(ui, dir.clone(), false);
    }

    let d = dir.clone();
    ui.on_app_update_get(move || {
        let s = load(&d);
        let url = s.newer(own()).map(|r| r.apk_url.clone()).unwrap_or_else(|| appupdate::RELEASES_PAGE.to_string());
        if let Err(e) = super::widget::open_url(&url) {
            log::warn!("open update: {e}");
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
