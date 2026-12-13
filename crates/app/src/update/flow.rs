//! An update under way: its stages, the download and its check on a thread
//! of their own, and the note that tells the next rongo to start whether
//! the update happened (the process that installed it may have gone).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rongo_core::update_sig;
use serde::{Deserialize, Serialize};

use super::download::{self, Attempt, Os};
use super::{Version, version_text};
use crate::job::Job;

/// Downloads a release file of a version into a folder: its SHA-256.
/// `progress`: bytes so far, and the size when known. The real one asks
/// GitHub (or copies from the trial folder); tests give a stub.
pub type Download = Arc<dyn Fn(Version, &str, &Path, &AtomicBool, &dyn Fn(u64, Option<u64>)) -> Result<[u8; 32], String> + Send + Sync>;

/// Installs what was downloaded and starts the new rongo (or, with no file,
/// only starts the rongo installed now): `Ok` once this process should end.
/// Runs on a thread of its own, once the note is written.
pub type Install = Arc<dyn Fn(Installing) -> Result<(), String> + Send + Sync>;

/// Ends this process (once the new rongo has taken over).
pub type Exit = Arc<dyn Fn(&egui::Context) + Send + Sync>;

/// The version installed on disk now, when another window may have updated
/// it (macOS: the bundle's own version).
pub type InstalledVersion = Arc<dyn Fn() -> Option<Version> + Send + Sync>;

/// After an update that worked, at the new rongo's launch: what is left of
/// the old one goes (macOS: the previous app).
pub type Finish = Arc<dyn Fn(&Note) + Send + Sync>;

/// How rongo replaces itself here. None in `Hooks` where it can't (no
/// release file for this system, not installed the way the installer or
/// the disk image put it, no key to check a signature with, a test app).
#[derive(Clone)]
pub struct Updater {
    pub os: Os,
    /// The public keys a release file's signature is checked against.
    pub keys: Vec<String>,
    pub download: Download,
    pub install: Install,
    pub exit: Exit,
    pub installed: Option<InstalledVersion>,
    pub finish: Option<Finish>,
}

/// What an install is given. The note is in the update folder already.
pub struct Installing {
    pub version: Version,
    /// The downloaded release file, checked; None: only restart.
    pub file: Option<PathBuf>,
    /// Its folder (Windows keeps it: the installer runs from it).
    pub attempt: Option<Attempt>,
}

/// The download's progress, written on its thread.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    /// 0: not known.
    pub total: AtomicU64,
}

impl Progress {
    /// Whole percent, when the size is known.
    pub fn percent(&self) -> Option<u8> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.done.load(Ordering::Relaxed).min(total) * 100 / total) as u8)
    }
}

/// A release file downloaded and its signature checked, in its attempt's
/// folder (removed when this is dropped); or nothing to download, when the
/// version is installed already (another window updated).
pub struct Downloaded {
    pub attempt: Option<Attempt>,
    pub file: Option<PathBuf>,
}

/// Where an update is.
pub enum Stage {
    Idle,
    Downloading { version: Version, job: Job<Result<Downloaded, String>>, progress: Arc<Progress> },
    /// Downloaded and checked: it installs once nothing is running and no
    /// dialog is open, and, if a script would be lost, once Restart Now
    /// is pressed (`go`). `asking`: the IntelliShell tabs whose scripts a
    /// restart would lose, when that is all it waits for.
    Ready { version: Version, downloaded: Downloaded, go: bool, asking: Option<usize> },
    /// The install, on its thread; None once it is done and the process
    /// was asked to end.
    Installing { version: Version, job: Option<Job<Result<(), String>>> },
    Failed { version: Version, why: String },
}

/// Downloads `version`'s release file and its signature into a new attempt
/// folder in `root`, and checks the signature: the file, or why not (the
/// folder is then gone).
pub fn fetch_and_check(updater: &Updater, root: &Path, version: Version, stop: &AtomicBool, progress: &Progress) -> Result<Downloaded, String> {
    let attempt = Attempt::new(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let name = download::asset_name(updater.os, version);
    let file = attempt.dir.join(&name);
    let sha = (updater.download)(version, &name, &file, stop, &|done, total| {
        progress.done.store(done, Ordering::Relaxed);
        progress.total.store(total.unwrap_or(0), Ordering::Relaxed);
    })?;
    let sig_name = download::sig_name(&name);
    let sig_file = attempt.dir.join(&sig_name);
    (updater.download)(version, &sig_name, &sig_file, stop, &|_, _| {}).map_err(|e| format!("its signature couldn't be downloaded: {e}"))?;
    let sig = std::fs::read(&sig_file).map_err(|e| format!("{}: {e}", sig_file.display()))?;
    let keys: Vec<&str> = updater.keys.iter().map(String::as_str).collect();
    update_sig::verify(&name, &sha, &sig, &keys).map_err(|e| e.to_string())?;
    Ok(Downloaded { file: Some(file), attempt: Some(attempt) })
}

/// The note of an update under way, `pending.json` in the update folder:
/// written just before the install, read and removed by the next rongo to
/// start. If that is the new version the update worked; if it is still
/// the old one, it didn't, whatever the cause.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Note {
    /// The version being installed.
    #[serde(with = "version_text")]
    pub version: Option<Version>,
    /// The version that installed it.
    #[serde(with = "version_text")]
    pub from: Option<Version>,
    /// macOS: the previous app, kept until the new one has started.
    #[serde(default)]
    pub previous: Option<PathBuf>,
}

pub const NOTE: &str = "pending.json";

pub fn write_note(dir: &Path, note: &Note) -> Result<(), String> {
    rongo_core::fsx::create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let json = serde_json::to_vec_pretty(note).map_err(|e| e.to_string())?;
    let path = dir.join(NOTE);
    rongo_core::vault::write_atomically(&path, &json).map_err(|e| format!("{}: {e}", path.display()))
}

/// Takes the note, if there is one: renamed away first, so of two rongos
/// (the new one starting, the old one giving up on it) only one has it.
/// A note that can't be read is removed and is none.
pub fn take_note(dir: &Path) -> Option<Note> {
    let taken = dir.join(format!("{NOTE}.{}", std::process::id()));
    std::fs::rename(dir.join(NOTE), &taken).ok()?;
    let note = std::fs::read(&taken).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let _ = std::fs::remove_file(&taken);
    note
}

/// What a note means to the rongo that took it, running `running`.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// It is the new version: the update worked.
    Updated,
    /// It is not: that version wasn't installed.
    NotInstalled(Version),
    /// A note about an older version, or one that says nothing: nothing to say.
    Stale,
}

pub fn outcome(note: &Note, running: Version) -> Outcome {
    match note.version {
        Some(v) if v == running => Outcome::Updated,
        Some(v) if v > running => Outcome::NotInstalled(v),
        _ => Outcome::Stale,
    }
}

/// The banner's sentence for an update that didn't happen while rongo was
/// closed.
pub fn not_installed(v: Version) -> String {
    format!("rongo {v} wasn't installed. The version you had is still here")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn v(patch: u64) -> Version {
        Version { major: 0, minor: 1, patch }
    }

    /// The note reads back; only one taker gets it; a note that can't be
    /// read is gone and is none.
    #[test]
    fn a_note_is_taken_once() {
        let dir = TempDir::new().0.join("update");
        let note = Note { version: Some(v(12)), from: Some(v(11)), previous: Some(PathBuf::from("/Applications/.rongo-0.1.11-previous.app")) };
        write_note(&dir, &note).unwrap();
        assert_eq!(take_note(&dir), Some(note));
        assert_eq!(take_note(&dir), None, "taken");
        std::fs::write(dir.join(NOTE), b"{not json").unwrap();
        assert_eq!(take_note(&dir), None);
        assert!(!dir.join(NOTE).exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing left behind");
    }

    /// The new version took it: updated. The old one: not installed. A
    /// note of an older version, or without a version: nothing.
    #[test]
    fn a_note_means_what_is_running() {
        let note = |version| Note { version, from: Some(v(11)), previous: None };
        assert_eq!(outcome(&note(Some(v(12))), v(12)), Outcome::Updated);
        assert_eq!(outcome(&note(Some(v(12))), v(11)), Outcome::NotInstalled(v(12)));
        assert_eq!(outcome(&note(Some(v(11))), v(12)), Outcome::Stale);
        assert_eq!(outcome(&note(None), v(12)), Outcome::Stale);
    }

    /// Whole percent once the size is known.
    #[test]
    fn progress_in_percent() {
        let p = Progress::default();
        assert_eq!(p.percent(), None);
        p.total.store(200, Ordering::Relaxed);
        p.done.store(90, Ordering::Relaxed);
        assert_eq!(p.percent(), Some(45));
        p.done.store(300, Ordering::Relaxed);
        assert_eq!(p.percent(), Some(100));
    }
}
