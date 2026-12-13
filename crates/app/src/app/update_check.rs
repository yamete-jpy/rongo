//! The update check and the update: asking GitHub at launch, taking the
//! answer in, the banner under the toolbar, and Update and Restart's
//! stages (download and check, wait, install, end), with the note an
//! update leaves for the next launch.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use egui::Ui;

use crate::job::Job;
use crate::settings::Settings;
use crate::tabs::TabKind;
use crate::theme;
use crate::update::flow::{self, Downloaded, Installing, Note, Outcome, Progress, Stage};
use crate::update::{self, Banner, BannerAction, Checked, Fetch, Release, Version, download};

use super::RongoApp;

impl RongoApp {
    /// At every launch: the note an earlier update left (`take_update_note`);
    /// then, while the check is on in Settings, the banner for a newer
    /// version an earlier check found (before any answer, and when this
    /// check fails), and, unless rongo has no request to make (test apps),
    /// a request for the latest release on a thread of its own. That thread
    /// also saves what it found (only for an answer that read: a failed
    /// check leaves the version remembered), so no settings write holds up
    /// a frame.
    pub(super) fn start_update_check(&mut self) {
        let Some(running) = Version::running() else { return };
        self.take_update_note(running);
        if !self.settings.check_updates {
            return;
        }
        let skipped = self.settings.skipped_version;
        self.update.found = self.settings.latest_version.map(Release::remembered).filter(|r| update::offer(r, running, skipped));
        let Some(fetch) = self.update.hooks.fetch.clone() else { return };
        let (path, fallback) = (self.settings_path.clone(), self.settings.clone());
        self.update.job = Some(Job::start(&self.ctx, "update-check", move |_| ask(&fetch, path.as_deref(), &fallback).ok().flatten()));
    }

    /// Settings' Check for Updates: asks GitHub now, whether or not the
    /// launch check is on; Settings says the result.
    pub(super) fn check_for_updates(&mut self) {
        if self.update.checking.is_some() {
            return;
        }
        let Some(fetch) = self.update.hooks.fetch.clone() else {
            self.update.checked = Some(Checked::Failed("this rongo can't ask GitHub".into()));
            return;
        };
        self.update.checked = Some(Checked::Checking);
        let (path, fallback) = (self.settings_path.clone(), self.settings.clone());
        self.update.checking = Some(Job::start(&self.ctx, "update-check-now", move |_| ask(&fetch, path.as_deref(), &fallback)));
    }

    /// The note an update left, taken at launch (before the master password:
    /// macOS's install waits for the new rongo to take it). Running the
    /// version it installed, the update worked: what is left of the old
    /// version goes (`Finish`), and nothing is said. Still running an older
    /// one, it didn't: the banner says so, with Try Again. A note about an
    /// older version says nothing. Downloads older than a day go too.
    fn take_update_note(&mut self, running: Version) {
        let Some(dir) = self.update.dir.clone() else { return };
        let root = dir.clone();
        let _ = std::thread::Builder::new().name("update-clean".into()).spawn(move || download::clean_old_attempts(&root, SystemTime::now()));
        let Some(note) = flow::take_note(&dir) else { return };
        match flow::outcome(&note, running) {
            Outcome::Updated => {
                if let Some(finish) = self.update.hooks.updater.as_ref().and_then(|u| u.finish.clone()) {
                    let _ = std::thread::Builder::new().name("update-finish".into()).spawn(move || finish(&note));
                }
            }
            Outcome::NotInstalled(version) => self.update.stage = Stage::Failed { version, why: flow::not_installed(version) },
            Outcome::Stale => {}
        }
    }

    /// Takes the answer in, also while the launch dialog shows (it was
    /// saved on its thread): the newest version is remembered, and the
    /// banner offers it if it is newer than this one and not hidden by
    /// Later. A failed check changes nothing and says nothing. Then a page
    /// opening that failed is said, and an update moves on.
    pub(super) fn poll_update_check(&mut self) {
        if let Some(done) = self.update.job.as_ref().and_then(|j| j.poll()) {
            self.update.job = None;
            if let Ok(Some(release)) = done {
                // As its thread left it on disk.
                self.settings.latest_version = Some(release.version);
                let skipped = self.settings.skipped_version;
                let offered = Some(release).filter(|r| Version::running().is_some_and(|running| update::offer(r, running, skipped)));
                // What Check for Updates found stays, hidden by Later or not.
                if offered.is_some() || !self.update.found_now {
                    self.update.found = offered;
                }
            }
        }
        if let Some(done) = self.update.checking.as_ref().and_then(|j| j.poll()) {
            self.update.checking = None;
            self.update.checked = Some(match done {
                Ok(Ok(Some(release))) => {
                    self.settings.latest_version = Some(release.version);
                    let v = release.version;
                    if Version::running().is_some_and(|running| v > running) {
                        // Offered also when Later hid it, and with the
                        // launch check off: the banner shows it this session.
                        self.update.found = Some(release);
                        self.update.found_now = true;
                        Checked::Available(v)
                    } else {
                        Checked::Latest
                    }
                }
                Ok(Ok(None)) => Checked::Failed(update::UNREADABLE.into()),
                Ok(Err(why)) | Err(why) => Checked::Failed(why),
            });
        }
        if let Some(done) = self.update.opening.as_ref().and_then(|j| j.poll()) {
            self.update.opening = None;
            match done {
                Ok(Ok(())) => {}
                Ok(Err(e)) => self.toast(e, true),
                Err(e) => self.toast(format!("Couldn't open the download page: {e}"), true),
            }
        }
        self.poll_update_stage();
    }

    /// The update's next step: the download checked (or why not); once it
    /// is ready, the install when nothing is running and no dialog is open
    /// (asking first if a script would be lost); the end of the process
    /// once the install has handed over.
    fn poll_update_stage(&mut self) {
        self.update.stage = match std::mem::replace(&mut self.update.stage, Stage::Idle) {
            Stage::Downloading { version, job, progress } => match job.poll() {
                None => Stage::Downloading { version, job, progress },
                Some(Ok(Ok(downloaded))) => Stage::Ready { version, downloaded, go: false, asking: None },
                Some(Ok(Err(why)) | Err(why)) => Stage::Failed { version, why },
            },
            Stage::Ready { version, downloaded, go, .. } => {
                // Read now, not at the press: a script typed during the
                // download is asked about too.
                let tabs = self.unsaved_scripts();
                if self.update_waits() {
                    Stage::Ready { version, downloaded, go, asking: None }
                } else if tabs > 0 && !go {
                    Stage::Ready { version, downloaded, go, asking: Some(tabs) }
                } else {
                    self.install_update(version, downloaded)
                }
            }
            Stage::Installing { version, job: Some(job) } => match job.poll() {
                None => Stage::Installing { version, job: Some(job) },
                Some(Ok(Ok(()))) => {
                    if let Some(u) = &self.update.hooks.updater {
                        (u.exit)(&self.ctx);
                    }
                    Stage::Installing { version, job: None }
                }
                Some(Ok(Err(why)) | Err(why)) => Stage::Failed { version, why },
            },
            other => other,
        };
    }

    /// Whether the restart must wait: a dialog is open (or the launch
    /// dialog), or something is running: a request waiting for its answer
    /// (every write, copy, import, export and restore, and the Collection
    /// History they write), a script in IntelliShell, or Collection History
    /// files being measured, deleted or moved.
    fn update_waits(&self) -> bool {
        self.modal_open()
            || self.vault.is_none()
            || self.unlock.is_some()
            || !self.requests.pending.is_empty()
            || self.history_busy(None, None)
            || self.tabs.iter().any(|t| matches!(&t.kind, TabKind::Shell(s) if s.is_running()))
            || !self.history_files.idle()
            || self.startup_purge.is_some()
            || self.keychain_forget.is_some()
    }

    /// The IntelliShell tabs whose scripts a restart would lose.
    fn unsaved_scripts(&self) -> usize {
        self.tabs.iter().filter(|t| matches!(&t.kind, TabKind::Shell(s) if s.unsaved_script())).count()
    }

    /// Update and Restart (or Try Again) for `version`: downloads it and
    /// checks its signature on a thread of its own, or, when another window
    /// has installed it already, only restarts into it.
    fn start_update(&mut self, version: Version) {
        let Some(updater) = self.update.hooks.updater.clone() else { return };
        let Some(dir) = self.update.dir.clone() else {
            self.update.stage = Stage::Failed { version, why: "rongo has no cache folder to download it into".into() };
            return;
        };
        if updater.installed.as_ref().is_some_and(|installed| installed().is_some_and(|v| v >= version)) {
            self.update.stage = Stage::Ready { version, downloaded: Downloaded { attempt: None, file: None }, go: false, asking: None };
            return;
        }
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        let job = Job::start(&self.ctx, "update-download", move |stop| flow::fetch_and_check(&updater, &dir, version, stop, &p));
        self.update.stage = Stage::Downloading { version, job, progress };
    }

    /// The install, on a thread of its own: the note first, then the
    /// system's install. A failed install takes its note back (this rongo
    /// says why itself).
    fn install_update(&mut self, version: Version, downloaded: Downloaded) -> Stage {
        let (Some(updater), Some(dir)) = (self.update.hooks.updater.clone(), self.update.dir.clone()) else {
            return Stage::Failed { version, why: "rongo can't install it here".into() };
        };
        let from = Version::running();
        let job = Job::start(&self.ctx, "update-install", move |_| {
            flow::write_note(&dir, &Note { version: Some(version), from, previous: None })?;
            let Downloaded { attempt, file } = downloaded;
            let result = (updater.install)(Installing { version, file, attempt });
            if result.is_err() {
                flow::take_note(&dir);
            }
            result
        });
        Stage::Installing { version, job: Some(job) }
    }

    /// Settings' Update and Restart: the banner's, unless an update is
    /// already under way.
    pub(super) fn update_from_settings(&mut self, version: Version) {
        if matches!(self.update.stage, Stage::Idle | Stage::Failed { .. }) {
            self.start_update(version);
        }
    }

    /// The release page of `version` in the browser, off the UI thread
    /// (macOS's `open` waits for the browser to take it); a failure is said.
    pub(super) fn open_release_page(&mut self, version: Version) {
        let url = self.update.found.as_ref().filter(|r| r.version == version).map_or_else(|| Release::remembered(version).url, |r| r.url.clone());
        let open = self.update.hooks.open.clone();
        self.update.opening = Some(Job::start(&self.ctx, "open-download-page", move |_| open(&url).map_err(|e| format!("Couldn't open the download page ({e}). It is at {url}"))));
    }

    /// What the banner shows: the update under way, or a newer release
    /// while the check is on in Settings (or Settings' Check for Updates
    /// found it).
    fn update_banner_view(&self) -> Option<Banner> {
        let can_update = self.update.hooks.updater.is_some();
        Some(match &self.update.stage {
            Stage::Idle => {
                if !self.settings.check_updates && !self.update.found_now {
                    return None;
                }
                Banner::Offer { release: self.update.found.clone()?, can_update }
            }
            Stage::Downloading { version, progress, .. } => Banner::Downloading { version: *version, percent: progress.percent() },
            Stage::Ready { version, asking: Some(tabs), .. } => Banner::Asking { version: *version, tabs: *tabs },
            Stage::Ready { version, .. } => Banner::Waiting { version: *version },
            Stage::Installing { version, .. } => Banner::Installing { version: *version },
            Stage::Failed { version, why } => Banner::Failed { version: *version, why: why.clone(), can_update },
        })
    }

    /// The banner under the toolbar (only in the main window: never over
    /// the launch dialog), and what its buttons ask for.
    pub(super) fn update_banner(&mut self, ui: &mut Ui) {
        let Some(banner) = self.update_banner_view() else { return };
        if matches!(banner, Banner::Downloading { .. }) {
            // The percent, written on the download's thread.
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let action = egui::Panel::top("update-banner")
            .frame(egui::Frame::new().fill(theme::RAISED).inner_margin(egui::Margin::symmetric(10, 4)))
            .show(ui, |ui| update::banner(ui, &banner))
            .inner;
        let version = banner.version();
        match action {
            Some(BannerAction::Open) => self.open_release_page(version),
            Some(BannerAction::Later) => {
                self.update.found = None;
                self.update.stage = Stage::Idle;
                self.settings.skipped_version = Some(version);
                self.save_skipped();
            }
            Some(BannerAction::Update) => self.start_update(version),
            // A download stops at its next read and its thread deletes it;
            // one that is ready is deleted now.
            Some(BannerAction::Cancel) => self.update.stage = Stage::Idle,
            Some(BannerAction::RestartNow) => {
                if let Stage::Ready { go, .. } = &mut self.update.stage {
                    *go = true;
                }
            }
            None => {}
        }
    }

    /// Later's version, saved into settings.json as it is on disk now (as
    /// the launch check saves its own), so it never undoes Settings another
    /// window saved. On a click, like a Save in Settings. A file that can't
    /// be read is left alone, and a failure is said nowhere: at worst the
    /// banner shows again at the next launch.
    fn save_skipped(&self) {
        let Some(path) = &self.settings_path else { return };
        let skipped = self.settings.skipped_version;
        let _ = Settings::change_on_disk(path, &self.settings, |s| s.skipped_version = skipped);
    }
}

/// Asks GitHub for the latest release, on a thread: the release, None for
/// an answer that doesn't read, or why it couldn't ask. Only an answer
/// that read (newer or not) is saved: a failed one (offline at launch, say)
/// leaves the version remembered, and so does one naming that version
/// again (most launches: no write). Into the file as it is on disk; a
/// failure to save is said nowhere: at worst the next launch's banner
/// waits for its answer.
fn ask(fetch: &Fetch, path: Option<&std::path::Path>, fallback: &Settings) -> Result<Option<Release>, String> {
    let release = update::parse_release(&fetch()?);
    if let (Some(path), Some(release)) = (path, &release)
        && fallback.latest_version != Some(release.version)
    {
        let _ = Settings::change_on_disk(path, fallback, |s| s.latest_version = Some(release.version));
    }
    Ok(release)
}
