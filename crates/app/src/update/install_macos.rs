//! macOS: rongo replaces its own bundle. The disk image is attached
//! read-only and unseen by Finder, its rongo.app copied beside the
//! installed one under a hidden name and checked (identifier, version, its
//! signature intact); then the two are swapped by renames, the installed
//! one kept under another hidden name (the previous app), and the new one
//! is started. The new rongo takes the note at its launch and deletes the
//! previous app (`finish_at`); if no rongo takes the note within 20 s, the
//! previous app is put back and the banner says so.
//!
//! Only for a rongo.app that macOS runs where it is (not a translocated
//! copy, as when started straight from the disk image), in a folder this
//! user can write; elsewhere, and for a development build, the banner
//! offers the download page instead.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::Version;
use super::flow::{self, Note};

/// The identifier of every rongo.app (`scripts/bundle-macos.sh`).
pub const BUNDLE_ID: &str = "dev.rongo.app";

/// How long the old rongo waits for the new one to take the note.
#[cfg(not(test))]
pub const TAKEOVER: Duration = Duration::from_secs(20);

/// The bundle `exe` runs from, `<name>.app/Contents/MacOS/<program>`; None
/// for a program outside a bundle (a development build) or one macOS runs
/// from a temporary copy (App Translocation).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let shaped = macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app";
    let translocated = exe.components().any(|c| c.as_os_str() == "AppTranslocation");
    (shaped && !translocated && bundle.is_absolute()).then(|| bundle.to_path_buf())
}

/// The copy being installed, hidden beside the installed app (the same
/// volume: the swap is a rename).
pub fn new_copy(bundle: &Path, version: Version) -> PathBuf {
    bundle.with_file_name(format!(".rongo-{version}-new.app"))
}

/// The installed app once the new one has its place, kept until the new
/// one has started.
pub fn previous_app(bundle: &Path, running: Version) -> PathBuf {
    bundle.with_file_name(format!(".rongo-{running}-previous.app"))
}

/// A value of an Info.plist as `scripts/bundle-macos.sh` writes them:
/// `<key>K</key><string>V</string>`.
pub fn plist_value(text: &str, key: &str) -> Option<String> {
    let after = text.split_once(&format!("<key>{key}</key>"))?.1.trim_start();
    Some(after.strip_prefix("<string>")?.split_once("</string>")?.0.trim().to_string())
}

/// A bundle's identifier and version, from its Info.plist.
pub fn bundle_info(bundle: &Path) -> Option<(String, Option<Version>)> {
    let text = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    let id = plist_value(&text, "CFBundleIdentifier")?;
    Some((id, plist_value(&text, "CFBundleShortVersionString").and_then(|v| Version::parse(&v))))
}

/// The installed app becomes `previous` and `new` takes its place; if the
/// second rename fails, the previous app goes back.
pub fn swap(installed: &Path, new: &Path, previous: &Path) -> Result<(), String> {
    std::fs::rename(installed, previous).map_err(|e| format!("{} couldn't be moved aside: {e}", installed.display()))?;
    if let Err(e) = std::fs::rename(new, installed) {
        let back = std::fs::rename(previous, installed);
        return Err(match back {
            Ok(()) => format!("the new version couldn't take its place: {e}"),
            Err(b) => format!("the new version couldn't take its place ({e}), and the old one couldn't be put back ({b}): it is at {}", previous.display()),
        });
    }
    Ok(())
}

/// The new app (at `installed`) goes, by way of `aside`, and the previous
/// app takes its place again.
pub fn put_back(installed: &Path, previous: &Path, aside: &Path) -> Result<(), String> {
    std::fs::rename(installed, aside).map_err(|e| format!("the new version couldn't be moved aside: {e}"))?;
    if let Err(e) = std::fs::rename(previous, installed) {
        let _ = std::fs::rename(aside, installed);
        return Err(format!("the old version couldn't be put back ({e}): it is at {}", previous.display()));
    }
    let _ = std::fs::remove_dir_all(aside);
    Ok(())
}

/// Whether `path` is a previous app (or a copy) of rongo's beside `bundle`:
/// hidden, named as rongo names them, and a folder of its own (not a link).
pub fn is_ours_beside(path: &Path, bundle: &Path, suffix: &str) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    path.parent() == bundle.parent() && path != bundle && name.starts_with(".rongo-") && name.ends_with(suffix) && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// At the new rongo's launch: the previous app the note names goes, when
/// it is one beside this bundle.
pub fn finish_at(bundle: &Path, note: &Note) {
    if let Some(previous) = &note.previous
        && is_ours_beside(previous, bundle, "-previous.app")
    {
        let _ = std::fs::remove_dir_all(previous);
    }
}

/// Waits up to `limit` for a rongo to take the note in `notes` (it renames
/// it away at its launch): whether one did.
pub fn taken_within(notes: &Path, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    loop {
        if !notes.join(flow::NOTE).exists() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The updater, when this rongo can replace its bundle.
#[cfg(not(test))]
pub fn updater(keys: Vec<String>, download: super::flow::Download) -> Option<super::flow::Updater> {
    use std::sync::Arc;
    let bundle = bundle_of(&std::env::current_exe().ok()?)?;
    if !writable(bundle.parent()?) {
        return None;
    }
    let running = Version::running()?;
    let notes = super::download::update_dir()?;
    let b = bundle.clone();
    let install: super::flow::Install = Arc::new(move |i| install(&b, &notes, running, i));
    let b = bundle.clone();
    let installed: super::flow::InstalledVersion = Arc::new(move || bundle_info(&b).and_then(|(_, v)| v));
    let finish: super::flow::Finish = Arc::new(move |note| finish_at(&bundle, note));
    let exit: super::flow::Exit = Arc::new(|ctx: &egui::Context| ctx.send_viewport_cmd(egui::ViewportCommand::Close));
    Some(super::flow::Updater { os: super::download::Os::Mac, keys, download, install, exit, installed: Some(installed), finish: Some(finish) })
}

/// Whether this user can write `dir` (rename the bundle inside it).
#[cfg(not(test))]
fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: a NUL-terminated path, read only.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// Runs a system tool: why it failed, if it did.
#[cfg(not(test))]
fn run(tool: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let out = std::process::Command::new(tool).args(args).output().map_err(|e| format!("{tool} couldn't start: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(format!("{tool} failed ({}): {}", out.status, err.trim()))
}

/// Installs the checked disk image over `bundle` and starts the new rongo
/// (with no file, only starts the rongo installed now: another window
/// installed it). Any failure undoes what was done.
#[cfg(not(test))]
fn install(bundle: &Path, notes: &Path, running: Version, i: super::flow::Installing) -> Result<(), String> {
    let super::flow::Installing { version, file, attempt } = i;
    let Some(dmg) = file else { return open_new(bundle) };
    let attempt = attempt.ok_or("its download folder is gone")?;
    let new = new_copy(bundle, version);
    if is_ours_beside(&new, bundle, "-new.app") {
        // Left by an earlier attempt.
        std::fs::remove_dir_all(&new).map_err(|e| format!("{}: {e}", new.display()))?;
    }
    copy_out(&dmg, &attempt.dir.join("mnt"), &new)?;
    if let Err(e) = check_copy(&new, version) {
        let _ = std::fs::remove_dir_all(&new);
        return Err(e);
    }
    let previous = previous_app(bundle, running);
    if is_ours_beside(&previous, bundle, "-previous.app") {
        let _ = std::fs::remove_dir_all(&previous);
    }
    if let Err(e) = swap(bundle, &new, &previous) {
        let _ = std::fs::remove_dir_all(&new);
        return Err(e);
    }
    let note = Note { version: Some(version), from: Some(running), previous: Some(previous.clone()) };
    let started = flow::write_note(notes, &note).and_then(|()| open_new(bundle));
    if started.is_ok() && taken_within(notes, TAKEOVER) {
        return Ok(());
    }
    // No rongo took the note: this one takes it back (one that took it
    // meanwhile has started after all).
    if started.is_ok() && flow::take_note(notes).is_none() {
        return Ok(());
    }
    put_back(bundle, &previous, &new)?;
    Err(match started {
        Err(e) => e,
        Ok(()) => format!("rongo {version} didn't start. The old version is back"),
    })
}

/// The disk image's rongo.app, copied to `to`: attached read-only at
/// `mnt`, unseen by Finder, and always detached again.
#[cfg(not(test))]
fn copy_out(dmg: &Path, mnt: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(mnt).map_err(|e| format!("{}: {e}", mnt.display()))?;
    let attach: [&std::ffi::OsStr; 7] = ["attach".as_ref(), "-nobrowse".as_ref(), "-readonly".as_ref(), "-noautoopen".as_ref(), "-mountpoint".as_ref(), mnt.as_os_str(), dmg.as_os_str()];
    run("/usr/bin/hdiutil", &attach).map_err(|e| format!("the disk image couldn't be opened: {e}"))?;
    let copied = run("/usr/bin/ditto", &[mnt.join("rongo.app").as_os_str(), to.as_os_str()]).map_err(|e| format!("rongo.app couldn't be copied: {e}"));
    if run("/usr/bin/hdiutil", &["detach".as_ref(), mnt.as_os_str()]).is_err() {
        let _ = run("/usr/bin/hdiutil", &["detach".as_ref(), "-force".as_ref(), mnt.as_os_str()]);
    }
    copied
}

/// The copy is rongo, of the version asked for, and whole.
#[cfg(not(test))]
fn check_copy(new: &Path, version: Version) -> Result<(), String> {
    let (id, v) = bundle_info(new).ok_or("its app has no readable Info.plist")?;
    if id != BUNDLE_ID {
        return Err(format!("its app is not rongo ({id})"));
    }
    if v != Some(version) {
        return Err(format!("its app is not rongo {version}"));
    }
    run("/usr/bin/codesign", &["--verify".as_ref(), "--deep".as_ref(), "--strict".as_ref(), new.as_os_str()]).map_err(|e| format!("its app is damaged: {e}"))
}

/// Starts the rongo at `bundle` as a new process.
#[cfg(not(test))]
fn open_new(bundle: &Path) -> Result<(), String> {
    run("/usr/bin/open", &["-n".as_ref(), bundle.as_os_str()]).map_err(|e| format!("the new version couldn't be started: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn v(patch: u64) -> Version {
        Version { major: 0, minor: 1, patch }
    }

    /// A made-up rongo.app at `path`, of `version`, holding `mark`.
    fn bundle(path: &Path, version: &str, mark: &str) {
        std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        let plist = format!("<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict>\n  <key>CFBundleIdentifier</key><string>{BUNDLE_ID}</string>\n  <key>CFBundleShortVersionString</key><string>{version}</string>\n</dict></plist>\n");
        std::fs::write(path.join("Contents/Info.plist"), plist).unwrap();
        std::fs::write(path.join("Contents/MacOS/rongo"), mark).unwrap();
    }

    fn mark(path: &Path) -> String {
        std::fs::read_to_string(path.join("Contents/MacOS/rongo")).unwrap()
    }

    /// Only a program inside a .app bundle, run where it is, has a bundle
    /// to replace: not a development build, nor a translocated copy.
    #[test]
    fn a_bundle_is_found_from_its_program() {
        assert_eq!(bundle_of(Path::new("/Applications/rongo.app/Contents/MacOS/rongo")), Some(PathBuf::from("/Applications/rongo.app")));
        assert_eq!(bundle_of(Path::new("/Users/som/Applications/rongo.app/Contents/MacOS/rongo")), Some(PathBuf::from("/Users/som/Applications/rongo.app")));
        for no in [
            "/Users/som/src/rongo/target/release/rongo",
            "/private/var/folders/x/T/AppTranslocation/0F2C/d/rongo.app/Contents/MacOS/rongo",
            "/Applications/rongo/Contents/MacOS/rongo",
            "/Applications/rongo.app/Contents/Resources/rongo",
            "rongo.app/Contents/MacOS/rongo",
            "/rongo",
        ] {
            assert_eq!(bundle_of(Path::new(no)), None, "{no}");
        }
    }

    /// The identifier and version come from the bundle's Info.plist.
    #[test]
    fn a_bundle_says_what_it_is() {
        let temp = TempDir::new();
        let app = temp.0.join("rongo.app");
        bundle(&app, "0.1.12", "new");
        assert_eq!(bundle_info(&app), Some((BUNDLE_ID.to_string(), Some(v(12)))));
        assert_eq!(plist_value("<key>A</key>\n  <string> x </string>", "A").as_deref(), Some("x"));
        assert_eq!(plist_value("<key>A</key><integer>1</integer>", "A"), None);
        assert_eq!(plist_value("<key>B</key><string>x</string>", "A"), None);
        assert_eq!(bundle_info(&temp.0.join("none.app")), None);
    }

    /// The swap moves the installed app aside and puts the new one in its
    /// place; when the new one can't take it, the old one is put back.
    #[test]
    fn the_swap_puts_the_old_app_back_on_failure() {
        let temp = TempDir::new();
        let (installed, new) = (temp.0.join("rongo.app"), new_copy(&temp.0.join("rongo.app"), v(12)));
        let previous = previous_app(&installed, v(11));
        assert_eq!(previous, temp.0.join(".rongo-0.1.11-previous.app"));
        assert_eq!(new, temp.0.join(".rongo-0.1.12-new.app"));
        bundle(&installed, "0.1.11", "old");
        bundle(&new, "0.1.12", "new");
        swap(&installed, &new, &previous).unwrap();
        assert_eq!((mark(&installed), mark(&previous)), ("new".to_string(), "old".to_string()));
        assert!(!new.exists());

        std::fs::remove_dir_all(&installed).unwrap();
        std::fs::rename(&previous, &installed).unwrap();
        let e = swap(&installed, &new, &previous).unwrap_err();
        assert!(e.contains("couldn't take its place"), "{e}");
        assert_eq!(mark(&installed), "old", "put back");
        assert!(!previous.exists());
    }

    /// When the new rongo doesn't start, it goes and the previous app comes
    /// back to its place.
    #[test]
    fn put_back_restores_the_previous_app() {
        let temp = TempDir::new();
        let installed = temp.0.join("rongo.app");
        let (previous, aside) = (previous_app(&installed, v(11)), new_copy(&installed, v(12)));
        bundle(&installed, "0.1.12", "new");
        bundle(&previous, "0.1.11", "old");
        put_back(&installed, &previous, &aside).unwrap();
        assert_eq!(mark(&installed), "old");
        assert!(!previous.exists() && !aside.exists());
    }

    /// The new rongo deletes the previous app the note names only when it
    /// is a hidden folder of rongo's beside its own bundle: never a link,
    /// a folder elsewhere, or the bundle itself.
    #[test]
    fn only_a_previous_app_beside_it_is_deleted() {
        let temp = TempDir::new();
        let installed = temp.0.join("rongo.app");
        bundle(&installed, "0.1.12", "new");
        let elsewhere = temp.0.join("elsewhere");
        let note = |previous: &Path| Note { version: Some(v(12)), from: Some(v(11)), previous: Some(previous.to_path_buf()) };

        let previous = previous_app(&installed, v(11));
        bundle(&previous, "0.1.11", "old");
        finish_at(&installed, &note(&previous));
        assert!(!previous.exists(), "deleted");

        let kept = temp.0.join("keep");
        bundle(&kept, "0", "keep");
        std::os::unix::fs::symlink(&kept, &previous).unwrap();
        finish_at(&installed, &note(&previous));
        assert!(previous.exists() && kept.join("Contents/MacOS/rongo").exists(), "a link is left, and what it points at");
        std::fs::remove_file(&previous).unwrap();

        let far = elsewhere.join(".rongo-0.1.11-previous.app");
        bundle(&far, "0.1.11", "far");
        let visible = temp.0.join("rongo-0.1.11-previous.app");
        bundle(&visible, "0.1.11", "visible");
        for left in [&far, &visible, &installed] {
            finish_at(&installed, &note(left));
            assert!(left.exists(), "{}", left.display());
        }
        finish_at(&installed, &Note { previous: None, ..note(&far) });
    }

    /// The old rongo waits for a new one to take the note, and no longer
    /// than it is told.
    #[test]
    fn the_old_rongo_waits_for_the_note_to_be_taken() {
        let temp = TempDir::new();
        let notes = temp.0.join("update");
        let note = Note { version: Some(v(12)), from: Some(v(11)), previous: None };
        flow::write_note(&notes, &note).unwrap();
        assert!(!taken_within(&notes, Duration::from_millis(150)), "nobody took it");
        let n = notes.clone();
        let taker = std::thread::spawn(move || flow::take_note(&n));
        assert!(taken_within(&notes, Duration::from_secs(60)));
        assert_eq!(taker.join().unwrap(), Some(note));
    }
}
