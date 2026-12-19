//! Checking GitHub for a newer build of the app. Every run of the "Android release" workflow
//! publishes a release tagged `build-N` with the APK attached, and bakes N into the app it
//! builds. The app reads the repository's list of releases (test builds included), finds the
//! highest build with an APK and says so when it's newer than its own. What it last saw is
//! kept in a small "key=value" note so it checks about once a day and can be told "not now".

use serde::Deserialize;

/// GitHub's list of this repository's releases, read without signing in, a page at a time.
/// GitHub doesn't keep the list newest first (build-100 came after build-59), so the app
/// reads every page, up to [`MAX_PAGES`], and takes the highest build.
pub const RELEASES_URL: &str = "https://api.github.com/repos/RoguePilot-claude/Australian-Transport-Planner/releases";
/// Releases on one page: GitHub's most.
pub const PER_PAGE: usize = 100;
/// Pages read at most (1,000 releases).
pub const MAX_PAGES: usize = 10;

/// The address of page `page` (from 1) of the list of releases.
pub fn releases_page(page: usize) -> String {
    format!("{RELEASES_URL}?per_page={PER_PAGE}&page={page}")
}

/// How many releases a page of GitHub's list holds; fewer than [`PER_PAGE`] means it was the
/// last page.
pub fn page_len(json: &str) -> usize {
    serde_json::from_str::<Vec<serde_json::Value>>(json).map_or(0, |v| v.len())
}
/// The releases page, for when a release has no APK link we can use.
pub const RELEASES_PAGE: &str = "https://github.com/RoguePilot-claude/Australian-Transport-Planner/releases";
/// Check by itself at most this often (a little under a day, so a daily habit still checks).
pub const CHECK_EVERY_SECS: i64 = 20 * 3600;

/// A published build of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub build: u32,
    /// Where the APK downloads from.
    pub apk_url: String,
    /// The release's own page on GitHub.
    pub page_url: String,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// The build number in a release tag: "build-55" is 55. Other tags (v0.2.0) have none.
pub fn build_of_tag(tag: &str) -> Option<u32> {
    let n = tag.trim().strip_prefix("build-")?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok().filter(|&n| n > 0)
}

/// The build number baked into the app (the text of TRAINPLANNER_BUILD at build time), or 0
/// for a build made by hand, whose number isn't known.
pub fn own_build(baked: Option<&str>) -> u32 {
    baked.and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Only links on GitHub are opened, so a changed release can't send the phone elsewhere.
fn github_link(url: &str) -> bool {
    url.starts_with("https://github.com/") || url.starts_with("https://objects.githubusercontent.com/")
}

/// The highest published build that has an APK, from GitHub's JSON list of releases.
/// Drafts, tags that aren't `build-N` and releases without an APK are skipped.
pub fn newest_release(json: &str) -> Result<Option<Release>, String> {
    let list: Vec<GhRelease> = serde_json::from_str(json).map_err(|e| format!("GitHub's answer didn't make sense ({e})"))?;
    Ok(list
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let build = build_of_tag(&r.tag_name)?;
            let apk = r
                .assets
                .iter()
                .filter(|a| a.name.to_ascii_lowercase().ends_with(".apk") && github_link(&a.browser_download_url))
                // The phone build, when a release ever carries more than one APK.
                .max_by_key(|a| a.name.contains("arm64"))?;
            let page_url = if github_link(&r.html_url) { r.html_url.clone() } else { RELEASES_PAGE.to_string() };
            Some(Release { build, apk_url: apk.browser_download_url.clone(), page_url })
        })
        .max_by_key(|r| r.build))
}

/// What was last seen, kept as update_check.txt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckState {
    /// When GitHub was last asked, in seconds since 1970 (0 = never).
    pub checked: i64,
    /// The newest build seen then, if any.
    pub latest: Option<Release>,
    /// The build "Not now" was tapped on; it isn't shown on the Trip tab again.
    pub dismissed: u32,
}

impl CheckState {
    pub fn encode(&self) -> String {
        let mut s = format!("checked={}\ndismissed={}\n", self.checked, self.dismissed);
        if let Some(r) = &self.latest {
            s += &format!("build={}\napk={}\npage={}\n", r.build, r.apk_url, r.page_url);
        }
        s
    }

    pub fn decode(text: &str) -> CheckState {
        let get = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()));
        let latest = (|| {
            let build = get("build")?.parse().ok().filter(|&b| b > 0)?;
            let apk_url = get("apk").filter(|u| github_link(u))?.to_string();
            let page_url = get("page").filter(|u| github_link(u)).unwrap_or(RELEASES_PAGE).to_string();
            Some(Release { build, apk_url, page_url })
        })();
        CheckState {
            checked: get("checked").and_then(|v| v.parse().ok()).unwrap_or(0),
            latest,
            dismissed: get("dismissed").and_then(|v| v.parse().ok()).unwrap_or(0),
        }
    }

    /// Whether to ask GitHub again by itself: never asked, a day since, or the clock went back.
    pub fn due(&self, now: i64) -> bool {
        self.checked <= 0 || now < self.checked || now - self.checked >= CHECK_EVERY_SECS
    }

    /// The release that's newer than `own`, if one was seen. A build made by hand (0)
    /// is never told about one.
    pub fn newer(&self, own: u32) -> Option<&Release> {
        self.latest.as_ref().filter(|r| own > 0 && r.build > own)
    }

    /// The newer release to show on the Trip tab: one that's newer and not put off.
    pub fn to_show(&self, own: u32) -> Option<&Release> {
        self.newer(own).filter(|r| r.build > self.dismissed)
    }
}

/// The file a downloaded build is saved as, in the app's updates folder.
pub fn apk_name(build: u32) -> String {
    format!("MTP-build-{build}.apk")
}

/// The build a file in the updates folder holds, from its name (see [apk_name]).
pub fn build_of_apk(name: &str) -> Option<u32> {
    let n = name.strip_prefix("MTP-build-")?.strip_suffix(".apk")?;
    build_of_tag(&format!("build-{n}"))
}

/// Whether downloaded bytes look like an APK: a zip of the size the server said.
pub fn looks_like_apk(start: &[u8], got: u64, expected: Option<u64>) -> bool {
    start.starts_with(b"PK\x03\x04") && got > 0 && expected.is_none_or(|e| e == got)
}

/// What downloading says as it goes: "Downloading build 56… 4 of 15 MB".
pub fn download_text(build: u32, done: u64, total: Option<u64>) -> String {
    let mb = |b: u64| (b as f64 / 1_048_576.0).round() as u64;
    match total {
        Some(t) if t > 0 => format!("Downloading build {build}… {} of {} MB", mb(done), mb(t).max(1)),
        _ => format!("Downloading build {build}… {} MB", mb(done)),
    }
}

/// The line for the Trip tab's notice.
pub fn notice(own: u32, r: &Release) -> String {
    format!("Test build {} is out. You have build {own}.", r.build)
}

/// The line under Settings > App: which build this is and what the last check found.
/// `ago` is how long since the check, in words ("" when never checked).
pub fn status(own: u32, state: &CheckState, ago: &str) -> String {
    let this = if own > 0 { format!("This is test build {own}.") } else { "This build was made by hand, so its number isn't known.".to_string() };
    if state.checked <= 0 {
        return format!("{this} Not checked for a newer one yet.");
    }
    match (&state.latest, state.newer(own)) {
        (_, Some(r)) => format!("{this} Build {} is out (checked {ago}).", r.build),
        (Some(r), None) if own == 0 => format!("{this} The newest is build {} (checked {ago}).", r.build),
        _ => format!("{this} It's the newest (checked {ago})."),
    }
}

/// "just now", "5 minutes ago", "3 hours ago", "2 days ago".
pub fn ago(secs: i64) -> String {
    let secs = secs.max(0);
    let plural = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match secs {
        s if s < 60 => "just now".to_string(),
        s if s < 3600 => plural(s / 60, "minute"),
        s if s < 86_400 => plural(s / 3600, "hour"),
        s => plural(s / 86_400, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_read_until_a_short_one() {
        assert_eq!(releases_page(2), format!("{RELEASES_URL}?per_page=100&page=2"));
        assert_eq!(page_len("[{}, {}]"), 2);
        assert_eq!(page_len("not json"), 0);
    }

    #[test]
    fn build_100_beats_build_99_in_any_order() {
        let rel = |n: u32| {
            format!(
                r#"{{"tag_name":"build-{n}","draft":false,"html_url":"https://github.com/x/releases/tag/build-{n}","assets":[{{"name":"TrainPlanner-Rust-arm64.apk","browser_download_url":"https://github.com/x/releases/download/build-{n}/TrainPlanner-Rust-arm64.apk"}}]}}"#
            )
        };
        // GitHub's own order: 99 first, 101 and 100 further down.
        let json = format!("[{},{},{},{}]", rel(99), rel(59), rel(101), rel(100));
        assert_eq!(newest_release(&json).unwrap().unwrap().build, 101);
    }

    const SAMPLE: &str = r#"[
      {"tag_name": "build-55", "draft": false, "prerelease": true,
       "html_url": "https://github.com/RoguePilot-claude/Australian-Transport-Planner/releases/tag/build-55",
       "assets": [{"name": "TrainPlanner-Rust-arm64.apk",
                   "browser_download_url": "https://github.com/RoguePilot-claude/Australian-Transport-Planner/releases/download/build-55/TrainPlanner-Rust-arm64.apk"}]},
      {"tag_name": "build-57", "draft": true, "html_url": "https://github.com/x",
       "assets": [{"name": "a.apk", "browser_download_url": "https://github.com/a.apk"}]},
      {"tag_name": "build-56", "draft": false, "html_url": "https://github.com/r/56", "assets": []},
      {"tag_name": "v0.2.0", "draft": false, "html_url": "https://github.com/r/v",
       "assets": [{"name": "b.apk", "browser_download_url": "https://github.com/b.apk"}]},
      {"tag_name": "build-60", "draft": false, "html_url": "https://github.com/r/60",
       "assets": [{"name": "c.apk", "browser_download_url": "https://evil.example/c.apk"}]},
      {"tag_name": "build-9", "assets": [{"name": "Old.APK", "browser_download_url": "https://github.com/old.apk"}]}
    ]"#;

    #[test]
    fn tags_give_build_numbers() {
        assert_eq!(build_of_tag("build-55"), Some(55));
        assert_eq!(build_of_tag(" build-7 "), Some(7));
        for t in ["v0.2.0", "build-", "build-0", "build-5a", "build--5", "Build-5", "build-+5"] {
            assert_eq!(build_of_tag(t), None, "{t}");
        }
        assert_eq!(own_build(Some("54")), 54);
        assert_eq!((own_build(Some("")), own_build(None), own_build(Some("x"))), (0, 0, 0));
    }

    #[test]
    fn newest_release_skips_drafts_tags_and_missing_apks() {
        let r = newest_release(SAMPLE).unwrap().unwrap();
        assert_eq!(r.build, 55);
        assert!(r.apk_url.ends_with("/build-55/TrainPlanner-Rust-arm64.apk"));
        assert!(r.page_url.ends_with("/tag/build-55"));
        assert_eq!(newest_release("[]").unwrap(), None);
        assert!(newest_release("{\"message\": \"API rate limit exceeded\"}").is_err());
        assert!(newest_release("not json").is_err());
        // Older lists still work, and the arm64 APK wins when there are two.
        let two = r#"[{"tag_name":"build-3","html_url":"https://github.com/p","assets":[
            {"name":"x86_64.apk","browser_download_url":"https://github.com/x.apk"},
            {"name":"TrainPlanner-Rust-arm64.apk","browser_download_url":"https://github.com/arm.apk"}]}]"#;
        assert_eq!(newest_release(two).unwrap().unwrap().apk_url, "https://github.com/arm.apk");
    }

    #[test]
    fn state_round_trips_and_decides_what_to_show() {
        let rel = Release { build: 56, apk_url: "https://github.com/a.apk".into(), page_url: "https://github.com/p".into() };
        let s = CheckState { checked: 1_000_000, latest: Some(rel.clone()), dismissed: 0 };
        assert_eq!(CheckState::decode(&s.encode()), s);
        assert_eq!(CheckState::decode(""), CheckState::default());
        // A link that isn't GitHub's is dropped.
        let bad = CheckState::decode("checked=5\nbuild=60\napk=https://evil.example/x.apk\n");
        assert_eq!((bad.checked, bad.latest), (5, None));

        assert_eq!(s.newer(55), Some(&rel));
        assert_eq!(s.newer(56), None);
        assert_eq!(s.newer(57), None);
        assert_eq!(s.newer(0), None);
        assert_eq!(s.to_show(55), Some(&rel));
        let put_off = CheckState { dismissed: 56, ..s.clone() };
        assert_eq!(put_off.to_show(55), None);
        assert_eq!(put_off.newer(55), Some(&rel));
        // A newer build than the one put off shows again.
        let later = CheckState { latest: Some(Release { build: 57, ..rel.clone() }), ..put_off };
        assert_eq!(later.to_show(55).map(|r| r.build), Some(57));
    }

    #[test]
    fn checks_about_daily() {
        let s = CheckState { checked: 100_000, ..CheckState::default() };
        assert!(CheckState::default().due(5));
        assert!(!s.due(100_000 + CHECK_EVERY_SECS - 1));
        assert!(s.due(100_000 + CHECK_EVERY_SECS));
        assert!(s.due(50_000));
    }

    #[test]
    fn downloaded_files() {
        assert_eq!(apk_name(56), "MTP-build-56.apk");
        assert_eq!(build_of_apk(&apk_name(56)), Some(56));
        for n in ["MTP-build-.apk", "MTP-build-5.apk.part", "other.apk", "MTP-build-x.apk", "MTP-build-0.apk"] {
            assert_eq!(build_of_apk(n), None, "{n}");
        }
        assert!(looks_like_apk(b"PK\x03\x04rest", 100, Some(100)));
        assert!(looks_like_apk(b"PK\x03\x04rest", 100, None));
        assert!(!looks_like_apk(b"PK\x03\x04rest", 99, Some(100)));
        assert!(!looks_like_apk(b"<html>", 100, Some(100)));
        assert!(!looks_like_apk(b"", 0, None));
        assert_eq!(download_text(56, 4 << 20, Some(15 << 20)), "Downloading build 56… 4 of 15 MB");
        assert_eq!(download_text(56, 3 << 20, None), "Downloading build 56… 3 MB");
    }

    #[test]
    fn words() {
        let rel = Release { build: 56, apk_url: "https://github.com/a.apk".into(), page_url: RELEASES_PAGE.into() };
        assert_eq!(notice(55, &rel), "Test build 56 is out. You have build 55.");
        let never = CheckState::default();
        assert_eq!(status(55, &never, ""), "This is test build 55. Not checked for a newer one yet.");
        let s = CheckState { checked: 1, latest: Some(rel), dismissed: 0 };
        assert_eq!(status(55, &s, "just now"), "This is test build 55. Build 56 is out (checked just now).");
        assert_eq!(status(56, &s, "2 hours ago"), "This is test build 56. It's the newest (checked 2 hours ago).");
        assert!(status(0, &s, "just now").ends_with("The newest is build 56 (checked just now)."));
        assert_eq!((ago(10), ago(60), ago(7200), ago(3 * 86_400)), ("just now".into(), "1 minute ago".into(), "2 hours ago".into(), "3 days ago".into()));
    }
}
