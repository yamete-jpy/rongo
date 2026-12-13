//! The update check at launch, and its banner. GitHub and the browser are
//! stubs here: tests never touch the network or open a page.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use super::*;
use crate::test_support::TempDir;
use crate::update::download::{self, Os};
use crate::update::{self, Hooks, LATEST_PAGE, Version, flow};

/// A stub GitHub that counts the requests, and a browser that keeps what
/// it was asked to open.
struct Stub {
    asked: Arc<AtomicUsize>,
    opened: Arc<Mutex<Vec<String>>>,
}

impl Stub {
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }
}

/// Hooks answering `answer` to every request; the browser fails with
/// `open_fails` when given.
fn github_with(answer: Result<String, String>, open_fails: Option<&'static str>) -> (Hooks, Stub) {
    let asked = Arc::new(AtomicUsize::new(0));
    let opened = Arc::new(Mutex::new(Vec::new()));
    let (count, keep) = (asked.clone(), opened.clone());
    let fetch: update::Fetch = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        answer.clone().map(String::into_bytes)
    });
    let open: update::Open = Arc::new(move |url: &str| {
        keep.lock().unwrap().push(url.to_string());
        open_fails.map_or(Ok(()), |e| Err(e.to_string()))
    });
    (Hooks { fetch: Some(fetch), open, ..Hooks::none() }, Stub { asked, opened })
}

fn github(answer: Result<String, String>) -> (Hooks, Stub) {
    github_with(answer, None)
}

/// GitHub's answer for a release of `v`, its page at `url`.
fn answer_at(v: Version, url: &str) -> String {
    serde_json::json!({ "tag_name": format!("v{v}"), "html_url": url, "name": format!("rongo {v}"), "assets": [] }).to_string()
}

fn page(v: Version) -> String {
    format!("https://github.com/yamete-jpy/rongo/releases/tag/v{v}")
}

fn answer(v: Version) -> String {
    answer_at(v, &page(v))
}

/// The running version with `n` added to its patch number.
fn newer(n: u64) -> Version {
    let r = Version::running().unwrap();
    Version { patch: r.patch + n, ..r }
}

/// An app on `temp` (a settings file the test wrote, say) with `hooks`.
fn app_with(temp: TempDir, hooks: Hooks) -> (egui::Context, RongoApp) {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let app = RongoApp::with_hooks(&cc, runtime(false), false, temp, hooks);
    (ctx, app)
}

/// A folder whose settings.json is `json`.
fn folder_with(json: &serde_json::Value) -> TempDir {
    let temp = TempDir::new();
    std::fs::write(temp.0.join("settings.json"), json.to_string()).unwrap();
    temp
}

/// The check's answer taken in.
fn answered(ctx: &egui::Context, app: &mut RongoApp) {
    step_until(ctx, app, "the update check answers", |a| a.update.job.is_none());
}

/// settings.json as it is on disk (null when there is none).
fn on_disk(app: &RongoApp) -> serde_json::Value {
    match std::fs::read(app.settings_path.as_ref().unwrap()) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Value::Null,
        Err(e) => panic!("settings.json: {e}"),
    }
}

fn banner_shown(texts: &[String], v: Version) -> bool {
    texts.iter().any(|t| *t == update::available(v))
}

/// Test apps never ask GitHub: the app a test builds the usual way has no
/// request to make, so it starts no check.
#[test]
fn test_apps_never_ask_github() {
    let (ctx, mut app) = test_app(false);
    assert!(app.update.hooks.fetch.is_none());
    drawn_texts(&ctx, &mut app);
    assert!(app.update.job.is_none() && app.update.found.is_none());
}

/// At launch rongo asks GitHub once, in the background, and when the
/// latest release is newer than this one, a banner under the toolbar
/// names it.
#[test]
fn a_newer_release_shows_a_banner_under_the_toolbar() {
    let (hooks, stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    assert_eq!(stub.asked(), 1);
    assert_eq!(app.update.found.as_ref().map(|r| (r.version, r.url.clone())), Some((newer(1), page(newer(1)))));

    let mut frame = eframe::Frame::_new_kittest();
    let mut out = ctx.run_ui(frame_input(), |ui| eframe::App::ui(&mut app, ui, &mut frame));
    out.textures_delta.clear();
    let mut out = ctx.run_ui(frame_input(), |ui| eframe::App::ui(&mut app, ui, &mut frame));
    out.textures_delta.clear();
    let y = |want: &str| text_shapes(&out).find(|t| t.galley.text() == want).map(|t| t.pos.y).unwrap_or_else(|| panic!("{want} is drawn: {:?}", texts_of(&out)));
    let message = update::available(newer(1));
    assert!(y(&format!("rongo {}", env!("CARGO_PKG_VERSION"))) < y(&message), "under the toolbar");
    assert!(y(&message) < y("A MongoDB client in Rust"), "above the tabs");
    for want in ["Open Download Page", "Later"] {
        y(want);
    }
    // The Homebrew line and its Copy were replaced by Update and Restart.
    assert!(!texts_of(&out).iter().any(|t| t.contains("brew")), "{:?}", texts_of(&out));
    for _ in 0..5 {
        drawn_texts(&ctx, &mut app);
    }
    assert_eq!(stub.asked(), 1, "asked once");
    assert!(app.toasts.is_empty());
}

/// The check starts at launch, behind the launch dialog, and is taken in
/// there; the banner waits for the main window, so it never covers the
/// dialog.
#[test]
fn the_banner_waits_for_the_unlock() {
    let (hooks, stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    let vault = app.vault.take();
    let path = vault.as_ref().unwrap().path().to_path_buf();
    app.unlock = Some(UnlockDialog::new(path, false, Vec::new()));
    answered(&ctx, &mut app);
    assert_eq!(stub.asked(), 1);
    assert!(app.update.found.is_some(), "taken in behind the dialog");
    let texts = drawn_texts(&ctx, &mut app);
    assert!(texts.iter().any(|t| t.contains("Unlock rongo")), "{texts:?}");
    assert!(!banner_shown(&texts, newer(1)), "{texts:?}");

    app.vault = vault;
    app.unlock = None;
    assert!(banner_shown(&drawn_texts(&ctx, &mut app), newer(1)));
}

/// Later hides the banner and saves that version: no banner for it at
/// later launches, but there is one once a newer version is out.
#[test]
fn later_hides_the_banner_until_a_newer_release() {
    let (hooks, _stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    click_text(&ctx, &mut app, "Later", |t| t == "Later");
    assert!(app.update.found.is_none());
    assert!(!banner_shown(&drawn_texts(&ctx, &mut app), newer(1)));
    assert_eq!(app.settings.skipped_version, Some(newer(1)));
    assert_eq!(on_disk(&app)["skipped_version"], newer(1).to_string());

    // The next launches: the same release, then a newer one.
    let saved = on_disk(&app);
    for (latest, shown) in [(newer(1), false), (newer(2), true)] {
        let (hooks, stub) = github(Ok(answer(latest)));
        let (ctx, mut app) = app_with(folder_with(&saved), hooks);
        answered(&ctx, &mut app);
        assert_eq!(stub.asked(), 1);
        assert_eq!(banner_shown(&drawn_texts(&ctx, &mut app), latest), shown, "{latest}");
    }
}

/// Open Download Page opens the release's page in the browser, and only a
/// page of the repository's releases: anything else in the answer opens
/// the latest release's page. A browser that can't open it is said, with
/// the address.
#[test]
fn open_download_page_opens_only_the_release_page() {
    for (url, opens) in [(page(newer(1)), page(newer(1))), ("https://evil.example/rongo.dmg".to_string(), LATEST_PAGE.to_string())] {
        let (hooks, stub) = github(Ok(answer_at(newer(1), &url)));
        let (ctx, mut app) = app_with(TempDir::new(), hooks);
        answered(&ctx, &mut app);
        click_text(&ctx, &mut app, "Open Download Page", |t| t == "Open Download Page");
        let opened = stub.opened.clone();
        step_until(&ctx, &mut app, "the page opens", move |a| !opened.lock().unwrap().is_empty() && a.update.opening.is_none());
        assert_eq!(stub.opened(), [opens]);
        assert!(app.toasts.is_empty());
        assert!(banner_shown(&drawn_texts(&ctx, &mut app), newer(1)), "the banner stays until Later");
    }

    let (hooks, stub) = github_with(Ok(answer(newer(1))), Some("no browser"));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    click_text(&ctx, &mut app, "Open Download Page", |t| t == "Open Download Page");
    step_until(&ctx, &mut app, "the failure is said", |a| !a.toasts.is_empty());
    assert_eq!(stub.opened(), [page(newer(1))]);
    let toasts = toast_texts(&app);
    assert!(toasts[0].contains("no browser") && toasts[0].contains(&page(newer(1))), "{toasts:?}");
}

/// Turned off in Settings, rongo never asks (nothing is written either);
/// turning it off hides a banner already shown.
#[test]
fn turned_off_it_never_asks() {
    let json = serde_json::json!({ "check_updates": false });
    let (hooks, stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(folder_with(&json), hooks);
    assert!(!app.settings.check_updates);
    for _ in 0..5 {
        drawn_texts(&ctx, &mut app);
    }
    assert_eq!(stub.asked(), 0, "no request at all");
    assert!(app.update.job.is_none());
    assert_eq!(on_disk(&app), json, "nothing written");

    let (hooks, _stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    assert!(banner_shown(&drawn_texts(&ctx, &mut app), newer(1)));
    let off = Settings { check_updates: false, ..app.settings.clone() };
    app.settings_action(SettingsAction::Save(off));
    assert!(!banner_shown(&drawn_texts(&ctx, &mut app), newer(1)), "hidden once turned off");
}

/// rongo asks at every launch, however lately it asked before: the launch
/// right after one that asked asks again, once, and takes a newer answer
/// in.
#[test]
fn it_asks_at_every_launch() {
    let (hooks, first) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    assert_eq!(first.asked(), 1);
    let mut saved = on_disk(&app);
    for latest in [newer(1), newer(2)] {
        let (hooks, stub) = github(Ok(answer(latest)));
        let (ctx, mut next) = app_with(folder_with(&saved), hooks);
        for _ in 0..3 {
            drawn_texts(&ctx, &mut next);
        }
        answered(&ctx, &mut next);
        assert_eq!(stub.asked(), 1, "{latest}: asked again, once");
        assert_eq!(next.update.found.as_ref().map(|r| r.version), Some(latest));
        assert_eq!(on_disk(&next)["latest_version"], latest.to_string());
        saved = on_disk(&next);
    }
}

/// Asking at every launch doesn't write settings.json at every launch: an
/// answer naming the version already remembered leaves the file as it is
/// (0.1.9's, with the time it last asked, stays byte for byte); a newer
/// answer is saved, and that time, no longer kept, goes.
#[test]
fn an_answer_that_changes_nothing_writes_nothing() {
    let kept = serde_json::json!({ "page_size": 75, "last_update_check": "2026-12-08T03:00:00Z", "latest_version": newer(1).to_string() });
    let (hooks, stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(folder_with(&kept), hooks);
    answered(&ctx, &mut app);
    assert_eq!(stub.asked(), 1);
    assert!(app.update.found.is_some());
    assert_eq!(std::fs::read_to_string(app.settings_path.as_ref().unwrap()).unwrap(), kept.to_string(), "not written again");

    let (hooks, _stub) = github(Ok(answer(newer(2))));
    let (ctx, mut app) = app_with(folder_with(&kept), hooks);
    answered(&ctx, &mut app);
    assert!(app.toasts.is_empty(), "0.1.9's file reads as any other");
    let disk = on_disk(&app);
    assert_eq!((disk["page_size"].as_i64(), disk["latest_version"].as_str()), (Some(75), Some(newer(2).to_string().as_str())));
    assert!(disk.get("last_update_check").is_none(), "{disk}");
}

/// A newer release found once is remembered: the banner shows at every
/// launch, before GitHub answers and also when that check fails, until
/// Later hides it or rongo is that version or newer. A newer answer
/// replaces it.
#[test]
fn a_found_update_shows_at_every_launch_until_later_or_an_update() {
    // Found at the first launch, remembered for the next one: offline
    // there, the banner is the remembered release's, from the first frame.
    let (hooks, _stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    assert_eq!(app.settings.latest_version, Some(newer(1)));
    assert_eq!(on_disk(&app)["latest_version"], newer(1).to_string());
    let (hooks, stub) = github(Err("offline".to_string()));
    let (ctx, mut next) = app_with(folder_with(&on_disk(&app)), hooks);
    assert!(banner_shown(&drawn_texts(&ctx, &mut next), newer(1)), "before any answer");
    answered(&ctx, &mut next);
    assert_eq!(stub.asked(), 1, "it asked all the same");
    assert!(banner_shown(&drawn_texts(&ctx, &mut next), newer(1)), "the failed check leaves it");
    assert_eq!(next.update.found.as_ref().map(|r| r.url.clone()), Some(page(newer(1))), "its release's page");

    let remembered = |latest: Version, skipped: Option<Version>| {
        let mut json = serde_json::json!({ "latest_version": latest.to_string() });
        if let Some(s) = skipped {
            json["skipped_version"] = s.to_string().into();
        }
        json
    };
    let running = Version::running().unwrap();
    for (why, json, reply, shown) in [
        ("offline", remembered(newer(1), None), Err("offline".to_string()), Some(newer(1))),
        ("hidden by Later", remembered(newer(1), Some(newer(1))), Ok(answer(newer(1))), None),
        ("hidden by Later, offline", remembered(newer(1), Some(newer(1))), Err("offline".to_string()), None),
        ("updated to it", remembered(running, None), Ok(answer(running)), None),
        ("a newer answer replaces it", remembered(newer(1), None), Ok(answer(newer(2))), Some(newer(2))),
        ("a newer answer, after Later", remembered(newer(1), Some(newer(1))), Ok(answer(newer(2))), Some(newer(2))),
    ] {
        let (hooks, _stub) = github(reply);
        let (ctx, mut app) = app_with(folder_with(&json), hooks);
        answered(&ctx, &mut app);
        let texts = drawn_texts(&ctx, &mut app);
        assert_eq!(app.update.found.as_ref().map(|r| r.version), shown, "{why}");
        for v in [newer(1), newer(2)] {
            assert_eq!(banner_shown(&texts, v), shown == Some(v), "{why}: {texts:?}");
        }
        if shown == Some(newer(2)) {
            assert_eq!(on_disk(&app)["latest_version"], newer(2).to_string(), "{why}");
        }
    }
}

/// The launch check saves what it found on its own thread: no settings
/// write holds up a frame. The file is written before
/// the app has drawn a single frame to take the answer in.
#[test]
fn the_launch_check_saves_off_the_ui_thread() {
    let (hooks, _stub) = github(Ok(answer(newer(1))));
    let (_ctx, app) = app_with(TempDir::new(), hooks);
    let path = app.settings_path.clone().unwrap();
    let end = Instant::now() + WAIT;
    while Settings::read(&path).ok().flatten().is_none_or(|s| s.latest_version.is_none()) {
        assert!(Instant::now() < end, "timed out waiting for the check to save");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(Settings::read(&path).unwrap().unwrap().latest_version, Some(newer(1)));
    assert!(app.update.job.is_some(), "no frame took the answer in: the UI thread wrote nothing");
}

/// Offline, blocked, rate-limited, or an answer it doesn't expect: no
/// banner and no message, and nothing saved. An answer that read (the
/// same version, say) is saved, banner or not.
#[test]
fn a_failed_check_shows_and_says_nothing() {
    let older = Version::running().unwrap();
    for (why, reply) in [
        ("offline", Err("Connection refused".to_string())),
        ("rate-limited", Err("http status: 403".to_string())),
        ("not JSON", Ok("<html>blocked</html>".to_string())),
        ("no tag", Ok(r#"{"message": "Not Found"}"#.to_string())),
        ("a tag that isn't a version", Ok(serde_json::json!({ "tag_name": "nightly" }).to_string())),
        ("the same version", Ok(answer(older))),
        ("too large", Ok(format!(r#"{{"tag_name": "v{}", "body": "{}"}}"#, newer(1), "x".repeat(update::MAX_BODY)))),
    ] {
        let (hooks, stub) = github(reply);
        let (ctx, mut app) = app_with(TempDir::new(), hooks);
        answered(&ctx, &mut app);
        assert_eq!(stub.asked(), 1, "{why}");
        assert!(app.update.found.is_none(), "{why}");
        let texts = drawn_texts(&ctx, &mut app);
        assert!(!texts.iter().any(|t| t.contains("is available")), "{why}: {texts:?}");
        assert!(app.toasts.is_empty(), "{why}: nothing said");
        let read = (why == "the same version").then_some(older);
        assert_eq!(on_disk(&app)["latest_version"].as_str().map(str::to_string), read.map(|v| v.to_string()), "{why}: only an answer that read is saved");
        assert_eq!(app.settings.latest_version, read, "{why}: nor in memory");
    }
}

/// Saving Settings keeps what the update check saved meanwhile: the
/// dialog, opened before Later, doesn't bring the banner back.
#[test]
fn saving_settings_keeps_what_the_update_check_saved() {
    let (hooks, _stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    // As a dialog opened before the answer and Later has them.
    let opened_before = Settings { latest_version: None, ..app.settings.clone() };
    assert_eq!(opened_before.skipped_version, None);
    click_text(&ctx, &mut app, "Later", |t| t == "Later");
    app.settings_action(SettingsAction::Save(Settings { page_size: 75, ..opened_before }));
    assert_eq!((app.settings.page_size, app.settings.skipped_version, app.settings.latest_version), (75, Some(newer(1)), Some(newer(1))));
    let disk = on_disk(&app);
    assert_eq!((disk["page_size"].as_i64(), disk["skipped_version"].as_str(), disk["latest_version"].as_str()), (Some(75), Some(newer(1).to_string().as_str()), Some(newer(1).to_string().as_str())));
}

/// What the update check saves goes into settings.json as it is on disk,
/// so it never undoes Settings another window saved meanwhile; a file
/// rongo can't read is left alone.
#[test]
fn the_update_check_never_undoes_another_windows_settings() {
    let (hooks, _stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    let path = app.settings_path.clone().unwrap();
    let other = Settings { page_size: 75, ..Settings::load(&path).0 };
    other.save(&path).unwrap();
    click_text(&ctx, &mut app, "Later", |t| t == "Later");
    let disk = on_disk(&app);
    assert_eq!((disk["page_size"].as_i64(), disk["skipped_version"].as_str()), (Some(75), Some(newer(1).to_string().as_str())));
    assert_eq!(app.settings.page_size, 50, "this window's settings stay as they are");

    let (hooks, _stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    let path = app.settings_path.clone().unwrap();
    std::fs::write(&path, "{ a hand-made typo").unwrap();
    click_text(&ctx, &mut app, "Later", |t| t == "Later");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ a hand-made typo", "left alone");
    assert!(app.update.found.is_none() && app.toasts.is_empty());
}

// Update and Restart. The download, the install and the end of the process
// are a stub updater's: tests never download, install or exit.

/// The release key of these tests, and another one.
const SECRET: [u8; 32] = [7; 32];
const OTHER_SECRET: [u8; 32] = [8; 32];

/// What the stub release file holds.
const RELEASE_BYTES: &[u8] = b"the new rongo";

fn sha(bytes: &[u8]) -> [u8; 32] {
    let mut h = rongo_core::update_sig::Sha256::default();
    h.update(bytes);
    h.finish()
}

/// One install as the stub updater saw it.
#[derive(Debug, Clone, PartialEq)]
struct Installed {
    version: Version,
    /// The release file's bytes; None: only a restart.
    file: Option<Vec<u8>>,
    /// The note on disk when the install began.
    note: Option<flow::Note>,
    /// The download's folder came with it.
    folder: bool,
}

/// What a stub updater was asked to do.
#[derive(Default)]
struct Did {
    downloads: Mutex<Vec<String>>,
    installs: Mutex<Vec<Installed>>,
    /// At each exit: how many installs there had been.
    exits: Mutex<Vec<usize>>,
    finished: Mutex<Vec<flow::Note>>,
    /// While set, the release file's download waits (until it is stopped).
    hold: AtomicBool,
    /// The release file's downloads fail with these first, one per try.
    fails: Mutex<Vec<&'static str>>,
}

impl Did {
    fn downloads(&self) -> Vec<String> {
        self.downloads.lock().unwrap().clone()
    }
    fn installs(&self) -> Vec<Installed> {
        self.installs.lock().unwrap().clone()
    }
    fn exits(&self) -> Vec<usize> {
        self.exits.lock().unwrap().clone()
    }
    fn hold(&self, on: bool) {
        self.hold.store(on, Ordering::SeqCst);
    }
}

/// The `.sig` a release file of `name`, hashing to `sha`, comes with.
type SigFor = fn(&str, &[u8; 32]) -> Vec<u8>;

fn good_sig(name: &str, sha: &[u8; 32]) -> Vec<u8> {
    rongo_core::update_sig::sign(&SECRET, name, sha).into_bytes()
}

/// A stub updater for macOS's file, trusting `SECRET`'s key; `sig` makes
/// the `.sig` it serves. Its install reads the note in `temp`'s update
/// folder.
fn stub_updater_in(temp: &TempDir, sig: SigFor) -> (flow::Updater, Arc<Did>) {
    let notes = temp.0.join("update");
    let did = Arc::new(Did::default());
    let d = did.clone();
    let download: flow::Download = Arc::new(move |_v, name, dest, stop, progress| {
        d.downloads.lock().unwrap().push(name.to_string());
        if let Some(release) = name.strip_suffix(".sig") {
            std::fs::write(dest, sig(release, &sha(RELEASE_BYTES))).unwrap();
            return Ok(sha(b""));
        }
        while d.hold.load(Ordering::SeqCst) {
            if stop.load(Ordering::Relaxed) {
                return Err(download::CANCELLED.into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let fail = d.fails.lock().unwrap().pop();
        if let Some(e) = fail {
            return Err(e.into());
        }
        let total = RELEASE_BYTES.len() as u64;
        download::copy_counted(&mut &RELEASE_BYTES[..], dest, download::MAX_FILE, stop, &|done| progress(done, Some(total)))
    });
    let d = did.clone();
    let install: flow::Install = Arc::new(move |i: flow::Installing| {
        let note = std::fs::read(notes.join(flow::NOTE)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        d.installs.lock().unwrap().push(Installed { version: i.version, file: i.file.as_ref().map(|f| std::fs::read(f).unwrap()), note, folder: i.attempt.is_some() });
        Ok(())
    });
    let d = did.clone();
    let exit: flow::Exit = Arc::new(move |_| {
        let n = d.installs.lock().unwrap().len();
        d.exits.lock().unwrap().push(n);
    });
    let d = did.clone();
    let finish: flow::Finish = Arc::new(move |note| d.finished.lock().unwrap().push(note.clone()));
    let keys = vec![rongo_core::update_sig::public_key(&SECRET)];
    (flow::Updater { os: Os::Mac, keys, download, install, exit, installed: None, finish: Some(finish) }, did)
}

/// `stub_updater_in` for an app of its own (`app_updating`).
fn stub_updater(sig: SigFor) -> (flow::Updater, Arc<Did>, TempDir) {
    let temp = TempDir::new();
    let (updater, did) = stub_updater_in(&temp, sig);
    (updater, did, temp)
}

/// An app on `temp` that GitHub tells of `newer(1)`, with `updater`, its
/// answer taken in.
fn app_updating_in(temp: TempDir, updater: flow::Updater) -> (egui::Context, RongoApp, Stub) {
    let (mut hooks, stub) = github(Ok(answer(newer(1))));
    hooks.updater = Some(updater);
    let (ctx, mut app) = app_with(temp, hooks);
    answered(&ctx, &mut app);
    (ctx, app, stub)
}

/// `stub_updater`'s three, as it gave them.
fn app_updating((updater, did, temp): (flow::Updater, Arc<Did>, TempDir)) -> (egui::Context, RongoApp, Stub, Arc<Did>) {
    let (ctx, app, stub) = app_updating_in(temp, updater);
    (ctx, app, stub, did)
}

fn press(ctx: &egui::Context, app: &mut RongoApp, label: &'static str) {
    click_text(ctx, app, label, |t| t == label);
}

/// The release file's name for these tests' updater.
fn release_name() -> String {
    download::asset_name(Os::Mac, newer(1))
}

/// What is in the app's update folder: no attempt left behind.
fn update_folder(app: &RongoApp) -> Vec<String> {
    let dir = app.update.dir.clone().expect("a test app has an update folder");
    std::fs::read_dir(dir).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

/// Waits (by the clock) for a thread's work to show outside the app.
fn wait_for(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// An IntelliShell tab whose script is `text`, as rongo put it there.
fn shell_tab(app: &mut RongoApp, text: &str) -> usize {
    let cid = ConnectionProfile::new("shell").conn_id();
    app.open_shell(cid, None, Some(text.into()));
    app.active_tab
}

fn type_into(app: &mut RongoApp, tab: usize, text: &str) {
    match &mut app.tabs[tab].kind {
        TabKind::Shell(s) => s.script_mut().text.push_str(text),
        _ => panic!("not an IntelliShell tab"),
    }
}

/// One click: the release file and its signature are downloaded, the
/// signature checked, the note written, the file installed, and only then
/// does rongo end; the banner says each step.
#[test]
fn one_click_downloads_checks_and_installs() {
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    let texts = drawn_texts(&ctx, &mut app);
    assert!(banner_shown(&texts, newer(1)), "{texts:?}");
    for want in ["Update and Restart", "Release notes", "Later"] {
        assert!(texts.iter().any(|t| t == want), "{want}: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "Open Download Page"), "{texts:?}");

    press(&ctx, &mut app, "Update and Restart");
    let d = did.clone();
    step_until(&ctx, &mut app, "rongo ends", move |_| !d.exits().is_empty());
    assert_eq!(did.downloads(), [release_name(), format!("{}.sig", release_name())]);
    let running = Version::running().unwrap();
    assert_eq!(did.installs(), [Installed { version: newer(1), file: Some(RELEASE_BYTES.to_vec()), note: Some(flow::Note { version: Some(newer(1)), from: Some(running), previous: None }), folder: true }]);
    assert_eq!(did.exits(), [1], "after the install, once");
    let texts = drawn_texts(&ctx, &mut app);
    assert!(texts.contains(&update::installing(newer(1))), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Cancel"), "no Cancel once it installs: {texts:?}");
    assert_eq!(did.exits(), [1]);
}

/// A signature by another key, for another file, or that can't be read:
/// nothing is installed, the download is deleted, and the banner says why
/// with Try Again and Open Download Page.
#[test]
fn a_bad_signature_installs_nothing() {
    let cases: [(&str, SigFor, &str); 4] = [
        ("another key", |name, sha| rongo_core::update_sig::sign(&OTHER_SECRET, name, sha).into_bytes(), "its signature doesn't match"),
        ("another file's", |_, sha| rongo_core::update_sig::sign(&SECRET, "rongo-0.0.1-arm64.dmg", sha).into_bytes(), "its signature doesn't match"),
        ("not base64", |_, _| b"not a signature!\n".to_vec(), "its signature file can't be read"),
        ("empty", |_, _| Vec::new(), "its signature file can't be read"),
    ];
    for (why, sig, says) in cases {
        let (ctx, mut app, _gh, did) = app_updating(stub_updater(sig));
        press(&ctx, &mut app, "Update and Restart");
        step_until(&ctx, &mut app, "the check fails", |a| matches!(a.update.stage, flow::Stage::Failed { .. }));
        assert!(did.installs().is_empty() && did.exits().is_empty(), "{why}");
        assert_eq!(update_folder(&app), Vec::<String>::new(), "{why}: the download is deleted");
        let texts = drawn_texts(&ctx, &mut app);
        assert!(texts.contains(&update::failed(says)), "{why}: {texts:?}");
        for want in ["Try Again", "Open Download Page", "Later"] {
            assert!(texts.iter().any(|t| t == want), "{why}, {want}: {texts:?}");
        }
    }
}

/// The restart waits until no dialog is open and nothing is running; the
/// banner says the update is ready meanwhile.
#[test]
fn the_restart_waits_for_running_work_and_dialogs() {
    // A dialog (Settings) opened while it downloads.
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    did.hold(true);
    press(&ctx, &mut app, "Update and Restart");
    app.open_settings();
    did.hold(false);
    step_until(&ctx, &mut app, "the download is checked", |a| matches!(a.update.stage, flow::Stage::Ready { .. }));
    let texts = drawn_texts(&ctx, &mut app);
    assert!(texts.contains(&update::waiting(newer(1))), "{texts:?}");
    assert!(did.installs().is_empty(), "not while Settings is open");
    app.settings_dialog = None;
    let d = did.clone();
    step_until(&ctx, &mut app, "rongo ends", move |_| !d.exits().is_empty());
    assert_eq!(did.installs().len(), 1);

    // A request waiting for its answer.
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    app.requests.pending.insert(9_999, Sent::new(Origin::Notify { view: None, tree: None }));
    press(&ctx, &mut app, "Update and Restart");
    step_until(&ctx, &mut app, "the download is checked", |a| matches!(a.update.stage, flow::Stage::Ready { .. }));
    for _ in 0..3 {
        drawn_texts(&ctx, &mut app);
    }
    assert!(did.installs().is_empty(), "not while a request runs");
    app.requests.pending.remove(&9_999);
    let d = did.clone();
    step_until(&ctx, &mut app, "rongo ends", move |_| !d.exits().is_empty());
    assert_eq!(did.installs().len(), 1);
}

/// Restarting would lose a script typed into IntelliShell, so the banner
/// asks first, whether it was typed before the press or during the
/// download; Restart Now restarts. A tab holding only what rongo put
/// there is no reason to ask.
#[test]
fn restart_now_is_asked_for_an_unsaved_script() {
    // Untouched.
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    shell_tab(&mut app, "db.getCollection(\"p\").find({})");
    app.active_tab = 0;
    press(&ctx, &mut app, "Update and Restart");
    let d = did.clone();
    step_until(&ctx, &mut app, "rongo ends without asking", move |_| !d.exits().is_empty());

    for during in [false, true] {
        let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
        let typed = shell_tab(&mut app, "");
        let other = shell_tab(&mut app, "");
        app.active_tab = 0;
        if during {
            did.hold(true);
        } else {
            type_into(&mut app, typed, "print(1)");
            type_into(&mut app, other, "print(2)");
        }
        press(&ctx, &mut app, "Update and Restart");
        if during {
            type_into(&mut app, typed, "print(1)");
            did.hold(false);
        }
        step_until(&ctx, &mut app, "the download is checked", |a| matches!(a.update.stage, flow::Stage::Ready { .. }));
        let texts = drawn_texts(&ctx, &mut app);
        let tabs = if during { 1 } else { 2 };
        assert!(texts.contains(&update::asking(newer(1), tabs)), "typed during the download: {during}: {texts:?}");
        assert!(did.installs().is_empty(), "{during}: it waits for Restart Now");
        press(&ctx, &mut app, "Restart Now");
        let d = did.clone();
        step_until(&ctx, &mut app, "rongo ends", move |_| !d.exits().is_empty());
        assert_eq!(did.installs().len(), 1, "{during}");
    }
}

/// Cancel, while it downloads, waits for running work, or asks about a
/// script: the banner offers the update again at once, nothing is
/// installed, and the download is deleted (by its thread, once it stops).
#[test]
fn cancel_at_each_stage() {
    // Downloading.
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    did.hold(true);
    press(&ctx, &mut app, "Update and Restart");
    let texts = drawn_texts(&ctx, &mut app);
    assert!(texts.contains(&update::downloading(newer(1), None)), "{texts:?}");
    press(&ctx, &mut app, "Cancel");
    assert!(matches!(app.update.stage, flow::Stage::Idle));
    let texts = drawn_texts(&ctx, &mut app);
    assert!(texts.iter().any(|t| t == "Update and Restart"), "offered again at once: {texts:?}");
    let dir = app.update.dir.clone().unwrap();
    wait_for("the stopped download's folder goes", || std::fs::read_dir(&dir).map(|d| d.count() == 0).unwrap_or(true));

    // Ready, waiting for a request.
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    app.requests.pending.insert(9_999, Sent::new(Origin::Notify { view: None, tree: None }));
    press(&ctx, &mut app, "Update and Restart");
    step_until(&ctx, &mut app, "the download is checked", |a| matches!(a.update.stage, flow::Stage::Ready { .. }));
    assert_eq!(update_folder(&app).len(), 1, "the download waits in its folder");
    press(&ctx, &mut app, "Cancel");
    assert_eq!(update_folder(&app), Vec::<String>::new(), "deleted at once");
    app.requests.pending.remove(&9_999);
    for _ in 0..3 {
        drawn_texts(&ctx, &mut app);
    }
    assert!(did.installs().is_empty());

    // Asking about a script.
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    let tab = shell_tab(&mut app, "");
    type_into(&mut app, tab, "print(1)");
    app.active_tab = 0;
    press(&ctx, &mut app, "Update and Restart");
    step_until(&ctx, &mut app, "the download is checked", |a| matches!(a.update.stage, flow::Stage::Ready { .. }));
    press(&ctx, &mut app, "Cancel");
    assert_eq!(update_folder(&app), Vec::<String>::new());
    let texts = drawn_texts(&ctx, &mut app);
    assert!(banner_shown(&texts, newer(1)) && texts.iter().any(|t| t == "Update and Restart"), "{texts:?}");
    assert!(did.installs().is_empty() && did.exits().is_empty());
}

/// A download that fails says why, with Try Again (which downloads it
/// again) and Open Download Page; Later hides it as the offer's does.
#[test]
fn a_failed_download_offers_try_again_and_the_page() {
    let stub = stub_updater(good_sig);
    stub.1.fails.lock().unwrap().push("http status: 404");
    let (ctx, mut app, gh, did) = app_updating(stub);
    press(&ctx, &mut app, "Update and Restart");
    step_until(&ctx, &mut app, "the download fails", |a| matches!(a.update.stage, flow::Stage::Failed { .. }));
    let texts = drawn_texts(&ctx, &mut app);
    assert!(texts.contains(&update::failed("http status: 404")), "{texts:?}");
    press(&ctx, &mut app, "Open Download Page");
    let opened = gh.opened.clone();
    step_until(&ctx, &mut app, "the page opens", move |a| !opened.lock().unwrap().is_empty() && a.update.opening.is_none());
    assert_eq!(gh.opened(), [page(newer(1))]);
    assert!(drawn_texts(&ctx, &mut app).contains(&update::failed("http status: 404")), "the banner stays");
    press(&ctx, &mut app, "Try Again");
    let d = did.clone();
    step_until(&ctx, &mut app, "rongo ends", move |_| !d.exits().is_empty());
    assert_eq!(did.downloads(), [release_name(), release_name(), format!("{}.sig", release_name())]);

    let stub = stub_updater(good_sig);
    stub.1.fails.lock().unwrap().push("timed out");
    let (ctx, mut app, _gh, _did) = app_updating(stub);
    press(&ctx, &mut app, "Update and Restart");
    step_until(&ctx, &mut app, "the download fails", |a| matches!(a.update.stage, flow::Stage::Failed { .. }));
    press(&ctx, &mut app, "Later");
    assert!(matches!(app.update.stage, flow::Stage::Idle) && app.update.found.is_none());
    assert_eq!(on_disk(&app)["skipped_version"], newer(1).to_string());
    let texts = drawn_texts(&ctx, &mut app);
    assert!(!texts.iter().any(|t| t.starts_with("Couldn't update") || t.contains("is available")), "{texts:?}");
}

/// A second window, once the first has installed the new version: its
/// button only restarts into it, with nothing downloaded.
#[test]
fn a_second_window_only_restarts() {
    let mut stub = stub_updater(good_sig);
    stub.0.installed = Some(Arc::new(|| Some(newer(1))));
    let (ctx, mut app, _gh, did) = app_updating(stub);
    press(&ctx, &mut app, "Update and Restart");
    let d = did.clone();
    step_until(&ctx, &mut app, "rongo ends", move |_| !d.exits().is_empty());
    assert!(did.downloads().is_empty(), "{:?}", did.downloads());
    assert_eq!(did.installs().iter().map(|i| (i.version, i.file.clone())).collect::<Vec<_>>(), [(newer(1), None)]);
}

/// The note an update leaves is read by the next rongo to start: the old
/// version says the update wasn't installed (with Try Again and Open
/// Download Page); the new one says nothing and finishes it (macOS: the
/// previous app goes); a note about an older version says nothing. Each
/// note is removed.
#[test]
fn the_note_says_a_failed_update_at_the_next_launch() {
    let running = Version::running().unwrap();
    let older = Version { major: 0, minor: 0, patch: 1 };
    for (version, failed, finished) in [(newer(1), true, false), (running, false, true), (older, false, false)] {
        let temp = TempDir::new();
        let note = flow::Note { version: Some(version), from: Some(older), previous: None };
        flow::write_note(&temp.0.join("update"), &note).unwrap();
        let (updater, did) = stub_updater_in(&temp, good_sig);
        let (ctx, mut app, _gh) = app_updating_in(temp, updater);
        let texts = drawn_texts(&ctx, &mut app);
        let said = update::failed(&flow::not_installed(newer(1)));
        assert_eq!(texts.contains(&said), failed, "{version}: {texts:?}");
        if failed {
            assert_eq!(said, format!("Couldn't update: rongo {} wasn't installed. The version you had is still here.", newer(1)));
            for want in ["Try Again", "Open Download Page"] {
                assert!(texts.iter().any(|t| t == want), "{want}: {texts:?}");
            }
        }
        assert!(app.toasts.is_empty(), "{version}");
        assert!(!update_folder(&app).iter().any(|f| f.starts_with(flow::NOTE)), "{version}: the note is removed");
        if finished {
            let d = did.clone();
            wait_for("the update is finished", move || !d.finished.lock().unwrap().is_empty());
        }
        assert_eq!(*did.finished.lock().unwrap(), if finished { vec![note] } else { vec![] }, "{version}");
        assert!(did.installs().is_empty() && did.downloads().is_empty(), "{version}");
    }
}

/// A test app has no updater: it never downloads, and its banner offers
/// the download page.
#[test]
fn a_test_app_never_downloads() {
    assert!(Hooks::none().updater.is_none());
    let (ctx, mut app) = test_app(false);
    assert!(app.update.hooks.updater.is_none());
    app.update.found = Some(update::Release::remembered(newer(1)));
    let texts = drawn_texts(&ctx, &mut app);
    assert!(texts.iter().any(|t| t == "Open Download Page"), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Update and Restart"), "{texts:?}");
}

/// Where rongo can't replace itself (no release file for this system, not
/// installed where the installer or the disk image puts it, no key): the
/// banner is today's, Open Download Page and Later.
#[test]
fn where_rongo_cant_update_itself_the_banner_is_todays() {
    let (hooks, _stub) = github(Ok(answer(newer(1))));
    assert!(hooks.updater.is_none());
    let (ctx, mut app) = app_with(TempDir::new(), hooks);
    answered(&ctx, &mut app);
    let texts = drawn_texts(&ctx, &mut app);
    assert!(banner_shown(&texts, newer(1)));
    for (label, shown) in [("Open Download Page", true), ("Later", true), ("Update and Restart", false), ("Release notes", false), ("Try Again", false)] {
        assert_eq!(texts.iter().any(|t| t == label), shown, "{label}: {texts:?}");
    }
}

// Settings → Updates: Check for Updates and its result, and Update and
// Restart there.

/// Clicks the last drawn `label`: Settings' button, drawn over the banner's.
fn press_last(ctx: &egui::Context, app: &mut RongoApp, label: &'static str) {
    let mut frame = eframe::Frame::_new_kittest();
    let mut at = None;
    for _ in 0..3 {
        let mut out = ctx.run_ui(frame_input(), |ui| eframe::App::ui(app, ui, &mut frame));
        out.textures_delta.clear();
        at = text_shapes(&out).filter(|t| t.galley.text() == label).last().map(|t| t.galley.rect.translate(t.pos.to_vec2()).center());
    }
    let at = at.unwrap_or_else(|| panic!("{label} is drawn"));
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
        let mut input = frame_input();
        input.events = events;
        let mut out = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
        out.textures_delta.clear();
    }
}

/// Check for Updates asks GitHub now, also with the launch check off, and
/// says the result on the line under it until Settings closes: checking,
/// the latest version, a newer one (which the banner then offers for this
/// session), or why it couldn't check.
#[test]
fn check_for_updates_says_each_result() {
    let running = Version::running().unwrap();
    let cases = [
        (Ok(answer(newer(1))), update::available(newer(1))),
        (Ok(answer(running)), update::LATEST.to_string()),
        (Err("Connection refused".to_string()), update::couldnt_check("Connection refused")),
        (Ok("<html>blocked</html>".to_string()), update::couldnt_check(update::UNREADABLE)),
    ];
    for (reply, says) in cases {
        let off = serde_json::json!({ "check_updates": false });
        let hold = Arc::new(AtomicBool::new(true));
        let (asked, h) = (Arc::new(AtomicUsize::new(0)), hold.clone());
        let count = asked.clone();
        let fetch: update::Fetch = Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            while h.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            reply.clone().map(String::into_bytes)
        });
        let (ctx, mut app) = app_with(folder_with(&off), Hooks { fetch: Some(fetch), ..Hooks::none() });
        open_settings(&ctx, &mut app);
        assert_eq!(asked.load(Ordering::SeqCst), 0, "the launch check is off");
        press(&ctx, &mut app, "Check for Updates");
        let texts = drawn_texts(&ctx, &mut app);
        assert!(texts.iter().any(|t| t == update::CHECKING), "{texts:?}");
        hold.store(false, Ordering::SeqCst);
        step_until(&ctx, &mut app, "the check answers", |a| a.update.checking.is_none());
        let texts = drawn_texts(&ctx, &mut app);
        let found = says == update::available(newer(1));
        // Under it in Settings, and in the banner behind it when newer.
        assert_eq!(texts.iter().filter(|t| **t == says).count(), 1 + usize::from(found), "{says}: {texts:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(app.toasts.is_empty(), "said in Settings only");
        if found {
            assert!(texts.iter().any(|t| t == "Open Download Page"), "rongo can't update itself here: {texts:?}");
        }
        app.settings_dialog = None;
        let texts = drawn_texts(&ctx, &mut app);
        assert_eq!(banner_shown(&texts, newer(1)), found, "the banner, for this session: {texts:?}");
        open_settings(&ctx, &mut app);
        let texts = drawn_texts(&ctx, &mut app);
        let banner = usize::from(found);
        assert_eq!(texts.iter().filter(|t| **t == says).count(), banner, "gone from Settings once it closed: {texts:?}");
    }
}

/// Check for Updates offers a version Later hid, without erasing what
/// Later saved.
#[test]
fn it_offers_a_version_later_hid() {
    let hid = serde_json::json!({ "latest_version": newer(1).to_string(), "skipped_version": newer(1).to_string() });
    let (hooks, stub) = github(Ok(answer(newer(1))));
    let (ctx, mut app) = app_with(folder_with(&hid), hooks);
    answered(&ctx, &mut app);
    assert!(!banner_shown(&drawn_texts(&ctx, &mut app), newer(1)), "hidden by Later");
    open_settings(&ctx, &mut app);
    press(&ctx, &mut app, "Check for Updates");
    step_until(&ctx, &mut app, "the check answers", |a| a.update.checking.is_none());
    assert_eq!(stub.asked(), 2);
    assert!(drawn_texts(&ctx, &mut app).contains(&update::available(newer(1))));
    app.settings_dialog = None;
    assert!(banner_shown(&drawn_texts(&ctx, &mut app), newer(1)));
    assert_eq!(on_disk(&app)["skipped_version"], newer(1).to_string(), "what Later saved stays");
}

/// Update and Restart in Settings closes it and does what the banner's
/// does; it waits for unsaved Settings changes, as Reset… does.
#[test]
fn update_and_restart_waits_for_unsaved_settings() {
    let (ctx, mut app, _gh, did) = app_updating(stub_updater(good_sig));
    open_settings(&ctx, &mut app);
    press(&ctx, &mut app, "Check for Updates");
    step_until(&ctx, &mut app, "the check answers", |a| a.update.checking.is_none());
    app.settings_dialog.as_mut().unwrap().draft_mut().page_size = 75;
    press_last(&ctx, &mut app, "Update and Restart");
    assert!(app.settings_dialog.is_some() && matches!(app.update.stage, flow::Stage::Idle), "not with unsaved changes");
    app.settings_dialog.as_mut().unwrap().draft_mut().page_size = 50;
    press_last(&ctx, &mut app, "Update and Restart");
    assert!(app.settings_dialog.is_none(), "Settings closes");
    let d = did.clone();
    step_until(&ctx, &mut app, "rongo ends", move |_| !d.exits().is_empty());
    assert_eq!(did.installs().len(), 1);
}
