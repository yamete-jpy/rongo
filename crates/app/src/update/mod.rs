//! Updates. At every launch rongo asks GitHub for its latest release on a
//! thread of its own, and a banner under the toolbar says when that is
//! newer than the running version; the newest version found is remembered
//! (Settings' `latest_version`), so the banner shows at every launch, before
//! the answer and without one, until Later or an update. A check that fails
//! (offline, blocked, rate-limited, an answer it doesn't expect) changes and
//! says nothing; Settings' Check for Updates asks now and says the result.
//!
//! rongo downloads and installs a new version only when Update and Restart
//! is pressed, and only a file that carries the release signature
//! (`rongo_core::update_sig`): `download` gets it, `flow` holds the stages
//! and the note for the next launch, and `install_macos`/`install_windows`
//! replace the app, one file per system. Everything that reaches outside
//! (the request, the download, the install, ending the process, the
//! browser) is the app's `Hooks`: test apps get none, or stubs.

pub mod download;
pub mod flow;
#[cfg(target_os = "macos")]
pub mod install_macos;
// Also in tests on any system: its path check is plain text.
#[cfg(any(windows, test))]
pub mod install_windows;

use std::fmt;
use std::sync::Arc;

use egui::{Align, Layout, RichText, Ui};
use egui_phosphor::regular as icon;
use crate::job::Job;
use crate::theme;

/// GitHub's latest release of the public repository (drafts and
/// pre-releases are never "latest"). Not in test builds: tests never ask.
#[cfg(not(test))]
pub const LATEST_API: &str = "https://api.github.com/repos/yamete-jpy/rongo/releases/latest";

/// The only pages the banner opens start with this.
pub const RELEASES: &str = "https://github.com/yamete-jpy/rongo/releases/";

/// What the banner opens when the answer's page is not one of those.
pub const LATEST_PAGE: &str = "https://github.com/yamete-jpy/rongo/releases/latest";

/// The most of an answer that is read: GitHub's is a few KB.
pub const MAX_BODY: usize = 1 << 20;

/// A release's number, compared number by number (0.1.10 is newer than 0.1.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Exactly three numbers of ASCII digits, separated by dots ("0.1.6").
    pub fn parse(s: &str) -> Option<Version> {
        // Digits only: `u64::from_str` would also take "+1".
        let number = |n: &str| if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) { n.parse().ok() } else { None };
        let mut parts = s.split('.');
        let v = Version { major: number(parts.next()?)?, minor: number(parts.next()?)?, patch: number(parts.next()?)? };
        parts.next().is_none().then_some(v)
    }

    /// The version running now; None for one that isn't three numbers (a
    /// pre-release, say), which then never asks.
    pub fn running() -> Option<Version> {
        Version::parse(env!("CARGO_PKG_VERSION"))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A release tag as `scripts/release.sh` makes them, `v0.1.6` (the `v` may
/// be left out); anything else is no version.
pub fn parse_tag(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag))
}

/// A release newer than this one may be: its number, and the page to open
/// for it (always one `page_url` lets through).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub url: String,
}

impl Release {
    /// A version an earlier check found, with its release's page (the tag
    /// `scripts/release.sh` makes).
    pub fn remembered(version: Version) -> Release {
        Release { version, url: format!("{RELEASES}tag/v{version}") }
    }
}

/// The two fields of GitHub's answer rongo reads; serde skips the rest.
/// Either may be of any type: one that isn't text counts as missing.
#[derive(serde::Deserialize)]
struct Answer {
    tag_name: Option<serde_json::Value>,
    html_url: Option<serde_json::Value>,
}

/// GitHub's answer: its `tag_name` and `html_url`. An answer over
/// `MAX_BODY`, not a JSON object, without a tag of three numbers, or with a
/// field given twice is no release.
pub fn parse_release(body: &[u8]) -> Option<Release> {
    // An object, as GitHub answers: serde would also read the struct from
    // an array of two values.
    if body.len() > MAX_BODY || body.trim_ascii_start().first() != Some(&b'{') {
        return None;
    }
    let answer: Answer = serde_json::from_slice(body).ok()?;
    let version = parse_tag(answer.tag_name?.as_str()?)?;
    Some(Release { version, url: page_url(answer.html_url.as_ref().and_then(|u| u.as_str())) })
}

/// The page to open for an answer's `html_url`: that page when it is a
/// release's page, `releases/tag/<tag>` (the tag one plain path segment)
/// or `releases/latest`; otherwise the latest release's page. Nothing else
/// from the answer is ever opened, a download among them.
pub fn page_url(html_url: Option<&str>) -> String {
    let plain = |seg: &str| !seg.is_empty() && seg != "." && seg != ".." && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    match html_url.and_then(|u| u.strip_prefix(RELEASES)) {
        Some(rest) if rest == "latest" || rest.strip_prefix("tag/").is_some_and(plain) => format!("{RELEASES}{rest}"),
        _ => LATEST_PAGE.into(),
    }
}

/// Whether the banner offers `release`: newer than the running version and,
/// after Later, newer than the version Later hid.
pub fn offer(release: &Release, running: Version, skipped: Option<Version>) -> bool {
    release.version > running && skipped.is_none_or(|s| release.version > s)
}

/// Asks GitHub for the latest release: the answer's body, or why not.
pub type Fetch = Arc<dyn Fn() -> Result<Vec<u8>, String> + Send + Sync>;

/// Opens a page in the default browser.
pub type Open = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Shows a file in the file manager (an export's, from the Operations panel).
pub type Reveal = Arc<dyn Fn(&std::path::Path) -> Result<(), String> + Send + Sync>;

/// How the app reaches the outside: the request, the browser, the file
/// manager, and (where rongo can replace itself) the download, the install
/// and the end of the process. The app has the real ones (`system`); test
/// apps have none unless a test gives them stubs.
pub struct Hooks {
    /// None: no check at all.
    pub fetch: Option<Fetch>,
    pub open: Open,
    pub reveal: Reveal,
    /// None: rongo can't replace itself here, and the banner offers the
    /// download page instead of Update and Restart.
    pub updater: Option<flow::Updater>,
}

impl Hooks {
    /// The real request, browser and file manager, and the updater of this
    /// system when rongo can replace itself. `RONGO_UPDATE_DIR` takes the
    /// latest release and its files from that folder instead of GitHub.
    #[cfg(not(test))]
    pub fn system() -> Self {
        let trial = download::trial_dir();
        let fetch: Fetch = match trial.clone() {
            Some(dir) => Arc::new(move || download::latest_from_dir(&dir)),
            None => Arc::new(fetch_latest),
        };
        let download: flow::Download = match trial {
            Some(dir) => Arc::new(move |_, name, dest, stop, progress| download::copy_from_dir(&dir, name, dest, stop, progress)),
            None => Arc::new(|v, name, dest, stop, progress| download::download_file(&download::asset_url(v, name), dest, stop, progress)),
        };
        let keys: Vec<String> = rongo_core::update_sig::UPDATE_KEYS.iter().map(|k| k.to_string()).collect();
        // Only where a release has a file for this system (not an Intel
        // Mac), and with a key to check its signature with.
        let updater = match download::Os::THIS {
            Some(_) if !keys.is_empty() => system_updater(keys, download),
            _ => None,
        };
        Hooks { fetch: Some(fetch), open: Arc::new(open_page), reveal: Arc::new(|p| rongo_core::fsx::reveal(p).map_err(|e| e.to_string())), updater }
    }

    /// No request, no updater, and a browser and file manager that only say
    /// they aren't there.
    #[cfg(test)]
    pub fn none() -> Self {
        Hooks { fetch: None, open: Arc::new(|_| Err("tests never open a browser".into())), reveal: Arc::new(|_| Err("tests never open a file manager".into())), updater: None }
    }
}

/// This system's updater, when this rongo can replace itself.
#[cfg(all(not(test), target_os = "macos"))]
fn system_updater(keys: Vec<String>, download: flow::Download) -> Option<flow::Updater> {
    install_macos::updater(keys, download)
}

#[cfg(all(not(test), windows))]
fn system_updater(keys: Vec<String>, download: flow::Download) -> Option<flow::Updater> {
    install_windows::updater(keys, download)
}

#[cfg(all(not(test), not(any(target_os = "macos", windows))))]
fn system_updater(_keys: Vec<String>, _download: flow::Download) -> Option<flow::Updater> {
    None
}

/// One GET of `LATEST_API`, with `Accept` and `User-Agent: rongo/<version>`
/// only; 10 s for all of it, at most `MAX_BODY` read; HTTPS only.
#[cfg(not(test))]
pub fn fetch_latest() -> Result<Vec<u8>, String> {
    // Set on the agent, so a proxy gets the same two headers.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .https_only(true)
        .user_agent(format!("rongo/{}", env!("CARGO_PKG_VERSION")))
        .accept("application/vnd.github+json")
        .build()
        .into();
    let mut answer = agent.get(LATEST_API).call().map_err(|e| e.to_string())?;
    answer.body_mut().with_config().limit(MAX_BODY as u64).read_to_vec().map_err(|e| e.to_string())
}

/// The default browser, without a shell in between.
#[cfg(not(test))]
pub fn open_page(url: &str) -> Result<(), String> {
    open::that_detached(url).map_err(|e| e.to_string())
}

/// What Settings' Check for Updates found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    Checking,
    Latest,
    Available(Version),
    Failed(String),
}

/// The check and the update as the app holds them: the launch request, the
/// release the banner offers, the page being opened, Settings' check, and
/// an update under way.
pub struct UpdateCheck {
    pub hooks: Hooks,
    pub job: Option<Job<Option<Release>>>,
    /// A newer release, not hidden by Later: the banner shows it.
    pub found: Option<Release>,
    /// Found by Settings' Check for Updates: the banner shows it this
    /// session even with the launch check off.
    pub found_now: bool,
    /// Opening the page, off the UI thread (macOS's `open` waits for the
    /// browser to take it): why it failed, if it did.
    pub opening: Option<Job<Result<(), String>>>,
    /// Settings' Check for Updates: its request, and what it found (shown
    /// in Settings until it closes).
    pub checking: Option<Job<Result<Option<Release>, String>>>,
    pub checked: Option<Checked>,
    pub stage: flow::Stage,
    /// rongo's update folder (the downloads, the note); None without a
    /// cache folder.
    pub dir: Option<std::path::PathBuf>,
}

impl UpdateCheck {
    pub fn new(hooks: Hooks, dir: Option<std::path::PathBuf>) -> Self {
        Self { hooks, job: None, found: None, found_now: false, opening: None, checking: None, checked: None, stage: flow::Stage::Idle, dir }
    }
}

/// What the banner's buttons ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerAction {
    /// Open Download Page, or Release notes: the release's page.
    Open,
    /// Later: hide it until a newer version is out.
    Later,
    /// Update and Restart, or Try Again.
    Update,
    /// Stop the download, or the update waiting to restart.
    Cancel,
    /// Restart although a script not saved to a file is lost.
    RestartNow,
}

/// What the banner shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Banner {
    /// A newer release; `can_update`: rongo can install it itself.
    Offer { release: Release, can_update: bool },
    Downloading { version: Version, percent: Option<u8> },
    /// Downloaded and checked, waiting for the running work and dialogs.
    Waiting { version: Version },
    /// Ready, but restarting closes IntelliShell tabs with scripts not saved.
    Asking { version: Version, tabs: usize },
    Installing { version: Version },
    Failed { version: Version, why: String, can_update: bool },
}

impl Banner {
    /// The version it is about.
    pub fn version(&self) -> Version {
        match self {
            Banner::Offer { release, .. } => release.version,
            Banner::Downloading { version, .. } | Banner::Waiting { version } | Banner::Asking { version, .. } | Banner::Installing { version } | Banner::Failed { version, .. } => *version,
        }
    }
}

/// The banner's message.
pub fn available(v: Version) -> String {
    format!("rongo {v} is available.")
}

pub fn downloading(v: Version, percent: Option<u8>) -> String {
    match percent {
        Some(p) => format!("Updating to rongo {v}… {p}%"),
        None => format!("Updating to rongo {v}…"),
    }
}

pub fn waiting(v: Version) -> String {
    format!("rongo {v} is ready. It restarts when the running work is done.")
}

pub fn asking(v: Version, tabs: usize) -> String {
    let tabs = if tabs == 1 { "1 IntelliShell tab".to_string() } else { format!("{tabs} IntelliShell tabs") };
    format!("rongo {v} is ready. Restarting closes {tabs}; scripts not saved to a file are lost.")
}

pub fn installing(v: Version) -> String {
    format!("Restarting into rongo {v}…")
}

/// Settings' line under Check for Updates.
pub const CHECKING: &str = "Checking…";
pub const LATEST: &str = "You have the latest version.";

/// Why a check failed when GitHub answered something it doesn't expect.
pub const UNREADABLE: &str = "GitHub's answer couldn't be read";

pub fn couldnt_check(why: &str) -> String {
    format!("Couldn't check: {}.", why.trim_end_matches('.'))
}

pub fn failed(why: &str) -> String {
    format!("Couldn't update: {}.", why.trim_end_matches('.'))
}

/// The banner under the toolbar: the message on the left, cut short rather
/// than widening the window, and the buttons on the right.
pub fn banner(ui: &mut Ui, banner: &Banner) -> Option<BannerAction> {
    let mut action = None;
    let (glyph, colour, message, url) = match banner {
        Banner::Offer { release, .. } => (icon::ARROW_CIRCLE_UP, theme::ACCENT, available(release.version), Some(release.url.as_str())),
        Banner::Downloading { version, percent } => (icon::ARROW_CIRCLE_UP, theme::ACCENT, downloading(*version, *percent), None),
        Banner::Waiting { version } => (icon::ARROW_CIRCLE_UP, theme::ACCENT, waiting(*version), None),
        Banner::Asking { version, tabs } => (icon::ARROW_CIRCLE_UP, theme::ACCENT, asking(*version, *tabs), None),
        Banner::Installing { version } => (icon::ARROW_CIRCLE_UP, theme::ACCENT, installing(*version), None),
        Banner::Failed { why, .. } => (icon::WARNING, theme::ERROR, failed(why), None),
    };
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut button = |ui: &mut Ui, label: &str, primary: bool, hover: &str, a: BannerAction| {
                let b = if primary { ui.add(theme::primary_button(label, false)) } else { ui.button(label) };
                if b.on_hover_text(hover).clicked() {
                    action = Some(a);
                }
            };
            match banner {
                Banner::Offer { release, can_update } => {
                    button(ui, "Later", false, "Hide this until a newer version is out", BannerAction::Later);
                    if *can_update {
                        button(ui, "Update and Restart", true, "Download it, check its signature, install it and open rongo again", BannerAction::Update);
                    } else {
                        button(ui, "Open Download Page", true, &release.url, BannerAction::Open);
                    }
                }
                Banner::Downloading { .. } | Banner::Waiting { .. } => button(ui, "Cancel", false, "Stop the update; the version you have stays", BannerAction::Cancel),
                Banner::Asking { .. } => {
                    button(ui, "Cancel", false, "Stop the update; the version you have stays", BannerAction::Cancel);
                    button(ui, "Restart Now", true, "Close rongo, install the new version and open it", BannerAction::RestartNow);
                }
                Banner::Installing { .. } => {}
                Banner::Failed { can_update, .. } => {
                    button(ui, "Later", false, "Hide this until a newer version is out", BannerAction::Later);
                    button(ui, "Open Download Page", false, "Download and install it yourself", BannerAction::Open);
                    if *can_update {
                        button(ui, "Try Again", true, "Download it again", BannerAction::Update);
                    }
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new(glyph).color(colour));
                // The message in what the link (if any) leaves, cut short.
                let link_w = if url.is_some() && matches!(banner, Banner::Offer { can_update: true, .. }) { 110.0 } else { 0.0 };
                let room = (ui.available_width() - link_w).max(0.0);
                ui.allocate_ui_with_layout(egui::vec2(room, ui.available_height()), Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(&message).strong()).truncate()));
                if link_w > 0.0
                    && let Some(url) = url
                    && ui.link("Release notes").on_hover_text(url).clicked()
                {
                    action = Some(BannerAction::Open);
                }
            });
        });
    });
    action
}

/// Settings' `skipped_version`: "0.1.6". Text that isn't a version is none
/// (the banner may show again).
pub mod version_text {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::Version;

    pub fn serialize<S: Serializer>(v: &Option<Version>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(v) => s.serialize_some(&v.to_string()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Version>, D::Error> {
        Ok(Option::<String>::deserialize(d)?.and_then(|t| Version::parse(&t)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u64, minor: u64, patch: u64) -> Version {
        Version { major, minor, patch }
    }

    /// Versions compare number by number: 0.1.10 is newer than 0.1.9. A tag
    /// is `v` and three numbers of digits; anything else is no version.
    #[test]
    fn versions_compare_by_number() {
        assert_eq!(parse_tag("v0.1.6"), Some(v(0, 1, 6)));
        assert_eq!(parse_tag("0.1.6"), Some(v(0, 1, 6)), "the v may be left out");
        assert_eq!(Version::parse("10.20.30"), Some(v(10, 20, 30)));
        assert!(parse_tag("v0.1.10") > parse_tag("v0.1.9"));
        assert!(parse_tag("v0.2.0") > parse_tag("v0.1.99"));
        assert!(parse_tag("v1.0.0") > parse_tag("v0.99.99"));
        assert_eq!(parse_tag("v0.1.6"), parse_tag("v0.1.6"));
        assert!(parse_tag("v0.1.5") < parse_tag("v0.1.6"));
        for bad in ["", "v", "v1", "v1.2", "v1.2.3.4", "v1.2.x", "v1.2.3-beta", "v1.2.3+build", "v+1.2.3", "v1.+2.3", "v-1.2.3", "v1..3", "v 1.2.3", "v1.2.3 ", "V1.2.3", "vv1.2.3", "v١.٢.٣", "v99999999999999999999999.0.0", "latest", "nightly"] {
            assert_eq!(parse_tag(bad), None, "{bad:?}");
        }
        assert_eq!(Version::parse("v0.1.6"), None, "a version has no v; only a tag does");
        assert_eq!(Version::running().map(|v| v.to_string()).as_deref(), Some(env!("CARGO_PKG_VERSION")), "the workspace version is three numbers");
        assert_eq!(v(0, 1, 10).to_string(), "0.1.10");
    }

    fn answer(tag: &str, url: Option<&str>) -> String {
        let url = url.map_or(String::new(), |u| format!(r#""html_url": {},"#, serde_json::Value::from(u)));
        format!(r#"{{"id": 1, {url} "tag_name": {}, "name": "rongo", "draft": false, "prerelease": false, "assets": [{{"name": "rongo-0.1.6-arm64.dmg", "size": 9000000}}]}}"#, serde_json::Value::from(tag))
    }

    /// GitHub's answer gives the tag and the page; an answer missing the
    /// tag, with a tag that isn't three numbers, not JSON, or over 1 MiB is
    /// no release. A missing or foreign page falls back to the latest
    /// release's page.
    #[test]
    fn answers_are_read_with_care() {
        let page = "https://github.com/yamete-jpy/rongo/releases/tag/v0.1.6";
        assert_eq!(parse_release(answer("v0.1.6", Some(page)).as_bytes()), Some(Release { version: v(0, 1, 6), url: page.into() }));
        assert_eq!(parse_release(answer("v0.1.6", None).as_bytes()).map(|r| r.url), Some(LATEST_PAGE.into()), "no page: the latest release's");
        assert_eq!(parse_release(answer("v0.1.6", Some("https://evil.example/rongo.dmg")).as_bytes()).map(|r| r.url), Some(LATEST_PAGE.into()), "a foreign page is never opened");
        assert_eq!(parse_release(br#"{"tag_name": "v0.1.6", "html_url": null}"#).map(|r| r.url), Some(LATEST_PAGE.into()));
        assert_eq!(parse_release(br#"{"tag_name": "v0.1.6", "html_url": 7}"#).map(|r| r.url), Some(LATEST_PAGE.into()));
        for (why, body) in [
            ("no tag", br#"{"html_url": "https://github.com/yamete-jpy/rongo/releases/tag/v0.1.6"}"#.to_vec()),
            ("a tag that isn't three numbers", answer("v0.1.6-rc1", Some(page)).into_bytes()),
            ("a tag that isn't text", br#"{"tag_name": 106}"#.to_vec()),
            ("null", b"null".to_vec()),
            ("an array", br#"[{"tag_name": "v0.1.6"}]"#.to_vec()),
            ("not JSON", b"<html>rate limited</html>".to_vec()),
            ("nothing", Vec::new()),
            ("half an answer", answer("v0.1.6", Some(page)).as_bytes()[..40].to_vec()),
            ("GitHub's error", br#"{"message": "API rate limit exceeded", "documentation_url": "https://docs.github.com"}"#.to_vec()),
            ("the two values in an array", br#"["v0.1.6", "https://github.com/yamete-jpy/rongo/releases/tag/v0.1.6"]"#.to_vec()),
            ("a tag given twice", br#"{"tag_name": "v0.1.6", "tag_name": "v9.9.9"}"#.to_vec()),
        ] {
            assert_eq!(parse_release(&body), None, "{why}");
        }
        // Up to 1 MiB is read; past it, nothing.
        let padded = |len: usize| {
            let head = r#"{"tag_name": "v0.1.6", "body": ""#;
            let tail = r#""}"#;
            format!("{head}{}{tail}", "x".repeat(len - head.len() - tail.len()))
        };
        assert_eq!(parse_release(padded(MAX_BODY).as_bytes()).map(|r| r.version), Some(v(0, 1, 6)));
        assert_eq!(parse_release(padded(MAX_BODY + 1).as_bytes()), None, "over 1 MiB");
    }

    /// Only a release's page opens (`releases/tag/<tag>`, or
    /// `releases/latest`); anything else in the answer, a download among
    /// them, opens the latest release's page instead.
    #[test]
    fn only_release_pages_open() {
        for ok in ["https://github.com/yamete-jpy/rongo/releases/tag/v0.1.6", "https://github.com/yamete-jpy/rongo/releases/latest", "https://github.com/yamete-jpy/rongo/releases/tag/v0.1.10"] {
            assert_eq!(page_url(Some(ok)), ok);
        }
        for foreign in [
            "https://github.com/yamete-jpy/rongo/releases/download/v0.1.6/rongo-0.1.6-arm64.dmg",
            "https://github.com/yamete-jpy/rongo/releases/latest/download/rongo.dmg",
            "https://github.com/yamete-jpy/rongo/releases/new",
            "https://github.com/yamete-jpy/rongo/releases/edit/v0.1.6",
            "https://github.com/yamete-jpy/rongo/releases/v0.1.6",
            "https://github.com/yamete-jpy/rongo/releases/tag/v0.1.6/assets",
            "https://github.com/yamete-jpy/rongo/releases/tag/v0.1.6/",
            "https://github.com/yamete-jpy/rongo/releases/tag/",
            "https://github.com/yamete-jpy/rongo/releases/tag",
            "https://github.com/yamete-jpy/rongo/releases/latest/",
            "https://evil.example/",
            "http://github.com/yamete-jpy/rongo/releases/tag/v0.1.6",
            "https://github.com/yamete-jpy/rongo/releasesX/tag/v0.1.6",
            "https://github.com/yamete-jpy/rongo/releases",
            "https://github.com/yamete-jpy/rongo/releases/",
            "https://github.com/yamete-jpy/rongo/releases/../../other/repo",
            "https://github.com/yamete-jpy/rongo/releases/tag/./v1",
            "https://github.com/yamete-jpy/rongo/releases//evil.example",
            "https://github.com/yamete-jpy/rongo/releases/tag/%2e%2e",
            "https://github.com/yamete-jpy/rongo/releases/tag/v1?redirect=https://evil.example",
            "https://github.com/yamete-jpy/rongo/releases/tag/v1#x",
            "https://github.com/yamete-jpy/rongo/releases/tag/v1 & calc.exe",
            "https://github.com/yamete-jpy/rongo/releases/tag/v1\"",
            "https://github.com/yamete-jpy/rongo/releases/tag/v1\n",
            "https://github.com/yamete-jpy/rongo/releases/tag/v1\\..\\x",
            "https://github.com.evil.example/yamete-jpy/rongo/releases/tag/v1",
            "https://github.com/yamete-jpy/rongo-evil/releases/tag/v1",
            "https://user@github.com/yamete-jpy/rongo/releases/tag/v1",
            "HTTPS://GITHUB.COM/yamete-jpy/rongo/releases/tag/v1",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "",
        ] {
            assert_eq!(page_url(Some(foreign)), LATEST_PAGE, "{foreign:?}");
        }
        assert_eq!(page_url(None), LATEST_PAGE);
    }

    /// A version remembered from an earlier check opens its release's page,
    /// one the allow-list lets through.
    #[test]
    fn a_remembered_release_opens_its_tag_page() {
        let r = Release::remembered(v(0, 1, 6));
        assert_eq!(r, Release { version: v(0, 1, 6), url: "https://github.com/yamete-jpy/rongo/releases/tag/v0.1.6".into() });
        assert_eq!(page_url(Some(&r.url)), r.url);
    }

    /// The banner offers a release newer than this one; Later hides that
    /// version, but not a newer one.
    #[test]
    fn later_hides_that_version_but_not_a_newer_one() {
        let release = |version| Release { version, url: LATEST_PAGE.into() };
        let running = v(0, 1, 4);
        assert!(offer(&release(v(0, 1, 6)), running, None));
        assert!(offer(&release(v(0, 1, 10)), v(0, 1, 9), None));
        assert!(!offer(&release(v(0, 1, 4)), running, None), "the same version");
        assert!(!offer(&release(v(0, 1, 3)), running, None), "an older one");
        assert!(!offer(&release(v(0, 1, 6)), running, Some(v(0, 1, 6))), "hidden by Later");
        assert!(offer(&release(v(0, 1, 7)), running, Some(v(0, 1, 6))), "a newer one shows");
        assert!(!offer(&release(v(0, 1, 6)), running, Some(v(0, 1, 7))), "older than the one Later hid");
    }

    /// `banner` drawn in a window `width` wide: each text and where, and
    /// what a click on `click` (a drawn text) asked for.
    fn draw_banner(width: f32, banner: &Banner, click: Option<&str>) -> (Vec<(String, egui::Rect)>, Option<BannerAction>) {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut drawn: Vec<(String, egui::Rect)> = Vec::new();
        let mut action = None;
        let mut events = Vec::new();
        for frame in 0..6 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 80.0))), events: std::mem::take(&mut events), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| action = action.or(super::banner(ui, banner)));
            out.textures_delta.clear();
            drawn = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                _ => None,
            }).collect::<Vec<_>>();
            if frame == 2
                && let Some(label) = click
            {
                let at = drawn.iter().find(|(t, _)| t == label).unwrap_or_else(|| panic!("{label} drawn")).1.center();
                let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
                events = vec![egui::Event::PointerMoved(at), button(true), button(false)];
            }
        }
        (drawn, action)
    }

    /// Each state of the banner: its message and its buttons, all inside
    /// the narrowest window, the message on the left; each button asks for
    /// what it says.
    #[test]
    fn the_banner_says_where_the_update_is() {
        let release = Release { version: v(0, 1, 6), url: LATEST_PAGE.into() };
        let version = v(0, 1, 6);
        // A banner, its message, and its buttons with what each asks for.
        type Case<'a> = (Banner, &'a str, Vec<(&'a str, BannerAction)>);
        let cases: Vec<Case> = vec![
            (Banner::Offer { release: release.clone(), can_update: true }, "rongo 0.1.6 is available.", vec![("Release notes", BannerAction::Open), ("Update and Restart", BannerAction::Update), ("Later", BannerAction::Later)]),
            (Banner::Offer { release: release.clone(), can_update: false }, "rongo 0.1.6 is available.", vec![("Open Download Page", BannerAction::Open), ("Later", BannerAction::Later)]),
            (Banner::Downloading { version, percent: Some(45) }, "Updating to rongo 0.1.6… 45%", vec![("Cancel", BannerAction::Cancel)]),
            (Banner::Downloading { version, percent: None }, "Updating to rongo 0.1.6…", vec![("Cancel", BannerAction::Cancel)]),
            (Banner::Waiting { version }, "rongo 0.1.6 is ready. It restarts when the running work is done.", vec![("Cancel", BannerAction::Cancel)]),
            (Banner::Asking { version, tabs: 3 }, "rongo 0.1.6 is ready. Restarting closes 3 IntelliShell tabs; scripts not saved to a file are lost.", vec![("Restart Now", BannerAction::RestartNow), ("Cancel", BannerAction::Cancel)]),
            (Banner::Asking { version, tabs: 1 }, "rongo 0.1.6 is ready. Restarting closes 1 IntelliShell tab; scripts not saved to a file are lost.", vec![]),
            (Banner::Installing { version }, "Restarting into rongo 0.1.6…", vec![]),
            (Banner::Failed { version, why: "its signature doesn't match".into(), can_update: true }, "Couldn't update: its signature doesn't match.", vec![("Try Again", BannerAction::Update), ("Open Download Page", BannerAction::Open), ("Later", BannerAction::Later)]),
            (Banner::Failed { version, why: "no".into(), can_update: false }, "Couldn't update: no.", vec![("Open Download Page", BannerAction::Open), ("Later", BannerAction::Later)]),
        ];
        for (banner, message, buttons) in cases {
            let (drawn, _) = draw_banner(1440.0, &banner, None);
            let texts: Vec<&str> = drawn.iter().map(|(t, _)| t.as_str()).collect();
            assert!(texts.contains(&message), "{message}: {texts:?}");
            for (label, _) in &buttons {
                assert!(texts.contains(label), "{label}: {texts:?}");
            }
            for no in ["Update and Restart", "Open Download Page", "Cancel", "Restart Now", "Try Again", "Release notes"] {
                assert!(buttons.iter().any(|(l, _)| *l == no) || !texts.contains(&no) || matches!(banner, Banner::Asking { tabs: 1, .. }), "{no} is not offered: {texts:?}");
            }
            assert!(!texts.iter().any(|t| t.contains("brew")), "no Homebrew line any more: {texts:?}");
            let narrow = draw_banner(760.0, &banner, None).0;
            for (text, rect) in &narrow {
                assert!(rect.left() >= 0.0 && rect.right() <= 760.0, "{text} is inside the window: {rect:?}");
            }
            for (label, want) in buttons {
                assert_eq!(draw_banner(1440.0, &banner, Some(label)).1, Some(want), "{label}");
            }
        }
    }

    /// The bookkeeping Settings keeps reads back; text that isn't a version
    /// is none rather than an unreadable settings file.
    #[test]
    fn bookkeeping_reads_back() {
        #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
        struct Kept {
            #[serde(with = "version_text", default)]
            skipped: Option<Version>,
        }
        let kept = Kept { skipped: Some(v(0, 1, 6)) };
        let json = serde_json::to_string(&kept).unwrap();
        assert_eq!(json, r#"{"skipped":"0.1.6"}"#);
        assert_eq!(serde_json::from_str::<Kept>(&json).unwrap(), kept);
        let none = Kept { skipped: None };
        assert_eq!(serde_json::from_str::<Kept>(r#"{"skipped": "v0.1.6"}"#).unwrap(), none);
        assert_eq!(serde_json::from_str::<Kept>(r#"{"skipped": null}"#).unwrap(), none);
        assert_eq!(serde_json::from_str::<Kept>("{}").unwrap(), none);
    }
}
