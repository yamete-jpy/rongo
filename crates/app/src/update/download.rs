//! Getting a release file: its name and address (rongo builds both from
//! the version, never from GitHub's answer), the folder it goes into (one
//! private folder per attempt, removed when the attempt ends), and the copy
//! that hashes what it writes. `RONGO_UPDATE_DIR` names a folder to take
//! `latest.json` and the files from instead of GitHub (a trial before a
//! release); what is taken from it is checked the same way.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use rongo_core::update_sig::Sha256;

use super::Version;

/// The most a release file may be: the disk image is about 16 MB.
pub const MAX_FILE: u64 = 256 << 20;

/// A download gives up after this long without a byte (not after a total
/// time: a slow connection still gets there).
#[cfg(not(test))]
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Where the release files of a version are.
pub const DOWNLOADS: &str = "https://github.com/yamete-jpy/rongo/releases/download/";

/// An attempt's folder this old is left over (a crash, a Windows
/// installer's): removed at launch.
pub const STALE: Duration = Duration::from_secs(24 * 60 * 60);

/// The systems a release has a file for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    /// macOS on Apple silicon: the disk image.
    Mac,
    /// Windows 10/11 x64: the installer.
    Windows,
}

impl Os {
    /// This system, if a release has a file for it.
    pub const THIS: Option<Os> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(Os::Mac)
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        Some(Os::Windows)
    } else {
        None
    };
}

/// The release file's name, as `scripts/release.sh` makes them.
pub fn asset_name(os: Os, v: Version) -> String {
    match os {
        Os::Mac => format!("rongo-{v}-arm64.dmg"),
        Os::Windows => format!("rongo-{v}-x64-setup.exe"),
    }
}

/// Where a release file of version `v` is.
pub fn asset_url(v: Version, name: &str) -> String {
    format!("{DOWNLOADS}v{v}/{name}")
}

/// The signature's file for a release file.
pub fn sig_name(name: &str) -> String {
    format!("{name}.sig")
}

/// rongo's update folder: the downloads and the note, in the cache folder
/// (`~/Library/Caches/dev.rongo.rongo/update`,
/// `%LOCALAPPDATA%\rongo\rongo\cache\update`). Test apps have their own.
#[cfg(not(test))]
pub fn update_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "rongo", "rongo").map(|d| d.cache_dir().join("update"))
}

/// The trial folder, when `RONGO_UPDATE_DIR` names one.
#[cfg(not(test))]
pub fn trial_dir() -> Option<PathBuf> {
    std::env::var_os("RONGO_UPDATE_DIR").filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// One attempt's folder, private, inside `update/`: removed with it (the
/// download, the copied app, whatever the attempt left), unless kept for the
/// Windows installer, which runs from it after rongo has gone.
pub struct Attempt {
    pub dir: PathBuf,
    keep: bool,
}

impl Attempt {
    pub fn new(root: &Path) -> std::io::Result<Attempt> {
        static N: AtomicU64 = AtomicU64::new(0);
        rongo_core::fsx::create_private_dir(root)?;
        let millis = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let dir = root.join(format!("{millis}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        rongo_core::fsx::create_private_dir(&dir)?;
        Ok(Attempt { dir, keep: false })
    }

    /// The folder stays (for a day: then a launch removes it). Windows'
    /// install keeps its own: the installer runs from it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn keep(mut self) -> PathBuf {
        self.keep = true;
        self.dir.clone()
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Removes the attempts in `root` older than a day at `now`, by the time in
/// their names (`Attempt::new`'s); other files (the note) and folders stay.
pub fn clean_old_attempts(root: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let now = now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(millis) = name.to_str().and_then(|n| n.split('-').next()).and_then(|m| m.parse::<u128>().ok()) else { continue };
        if e.file_type().is_ok_and(|t| t.is_dir()) && now.saturating_sub(millis) > STALE.as_millis() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Copies `from` into a new file `dest`, hashing what it writes: its
/// SHA-256. `progress` is told the bytes written so far. Past `max` bytes,
/// or once `stop` is raised, it ends with an error and leaves no file.
pub fn copy_counted(from: &mut dyn Read, dest: &Path, max: u64, stop: &AtomicBool, progress: &dyn Fn(u64)) -> Result<[u8; 32], String> {
    let result = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        let mut hash = Sha256::default();
        let mut buf = vec![0u8; 1 << 16];
        let mut done = 0u64;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(CANCELLED.to_string());
            }
            let n = from.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > max {
                return Err(format!("the file is larger than {} MB", max >> 20));
            }
            hash.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", dest.display()))?;
            progress(done);
        }
        file.sync_all().map_err(|e| format!("{}: {e}", dest.display()))?;
        Ok(hash.finish())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

/// What a stopped download says (never shown: Cancel puts the banner back).
pub const CANCELLED: &str = "cancelled";

/// Downloads `url` into `dest` (HTTPS only, `User-Agent: rongo/<version>`,
/// the system's proxy as the update check has it, at most `MAX_FILE`, 30 s
/// at most without a byte): its SHA-256. `progress`: bytes so far, and the
/// size when the server says it.
#[cfg(not(test))]
pub fn download_file(url: &str, dest: &Path, stop: &AtomicBool, progress: &dyn Fn(u64, Option<u64>)) -> Result<[u8; 32], String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(READ_TIMEOUT))
        .timeout_recv_response(Some(READ_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .user_agent(format!("rongo/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut answer = agent.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => "it isn't on GitHub (404)".to_string(),
        e => e.to_string(),
    })?;
    let total = answer.body().content_length();
    if total.is_some_and(|t| t > MAX_FILE) {
        return Err(format!("the file is larger than {} MB", MAX_FILE >> 20));
    }
    let mut body = answer.body_mut().with_config().limit(MAX_FILE + 1).reader();
    copy_counted(&mut body, dest, MAX_FILE, stop, &|done| progress(done, total))
}

/// The trial folder's file `name` copied into `dest`, as a download would be.
pub fn copy_from_dir(dir: &Path, name: &str, dest: &Path, stop: &AtomicBool, progress: &dyn Fn(u64, Option<u64>)) -> Result<[u8; 32], String> {
    let from = dir.join(name);
    let mut file = std::fs::File::open(&from).map_err(|e| format!("{}: {e}", from.display()))?;
    let total = file.metadata().ok().map(|m| m.len());
    copy_counted(&mut file, dest, MAX_FILE, stop, &|done| progress(done, total))
}

/// The trial folder's `latest.json`, read as GitHub's answer is.
pub fn latest_from_dir(dir: &Path) -> Result<Vec<u8>, String> {
    let path = dir.join("latest.json");
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > super::MAX_BODY { Err(format!("{} is too large", path.display())) } else { Ok(bytes) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn v(patch: u64) -> Version {
        Version { major: 0, minor: 1, patch }
    }

    /// The names `scripts/release.sh` makes, at GitHub's address for the
    /// version's tag, and the signature beside each.
    #[test]
    fn names_and_addresses_come_from_the_version() {
        assert_eq!(asset_name(Os::Mac, v(12)), "rongo-0.1.12-arm64.dmg");
        assert_eq!(asset_name(Os::Windows, v(12)), "rongo-0.1.12-x64-setup.exe");
        assert_eq!(asset_url(v(12), "rongo-0.1.12-arm64.dmg"), "https://github.com/yamete-jpy/rongo/releases/download/v0.1.12/rongo-0.1.12-arm64.dmg");
        assert_eq!(sig_name("rongo-0.1.12-arm64.dmg"), "rongo-0.1.12-arm64.dmg.sig");
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert_eq!(Os::THIS, Some(Os::Mac));
        }
    }

    /// What is written is what was read, hashed on the way, with the bytes
    /// so far told as they go.
    #[test]
    fn a_download_is_hashed_as_written() {
        let dir = TempDir::new();
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i * 7) as u8).collect();
        let told = std::sync::Mutex::new(Vec::new());
        let dest = dir.0.join("file");
        let sha = copy_counted(&mut bytes.as_slice(), &dest, MAX_FILE, &AtomicBool::new(false), &|n| told.lock().unwrap().push(n)).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), bytes);
        assert_eq!(sha, rongo_core::update_sig::sha256_file(&dest).unwrap());
        let told = told.into_inner().unwrap();
        assert!(told.windows(2).all(|w| w[0] < w[1]) && told.last() == Some(&200_000), "{told:?}");
    }

    /// Over the limit, or stopped: an error, and no file left.
    #[test]
    fn a_stop_or_too_much_leaves_no_file() {
        let dir = TempDir::new();
        let dest = dir.0.join("file");
        let big = vec![1u8; 1001];
        let too_much = copy_counted(&mut big.as_slice(), &dest, 1000, &AtomicBool::new(false), &|_| {});
        assert!(too_much.is_err() && !dest.exists(), "{too_much:?}");
        assert!(copy_counted(&mut vec![1u8; 1000].as_slice(), &dest, 1000, &AtomicBool::new(false), &|_| {}).is_ok(), "the limit itself is fine");
        std::fs::remove_file(&dest).unwrap();

        // Stopped after the first piece.
        let stop = AtomicBool::new(false);
        let data = vec![2u8; 300_000];
        let stopped = copy_counted(&mut data.as_slice(), &dest, MAX_FILE, &stop, &|_| stop.store(true, Ordering::Relaxed));
        assert_eq!(stopped, Err(CANCELLED.to_string()));
        assert!(!dest.exists());
        // An existing file is never written over.
        std::fs::write(&dest, b"there").unwrap();
        assert!(copy_counted(&mut b"new".as_slice(), &dest, MAX_FILE, &AtomicBool::new(false), &|_| {}).is_err());
    }

    /// An attempt's folder goes with it unless kept; at launch, attempts a
    /// day old go, and the note and anything else stay.
    #[test]
    fn old_attempts_go_at_launch() {
        let root = TempDir::new().0.join("update");
        let a = Attempt::new(&root).unwrap();
        let dir = a.dir.clone();
        std::fs::write(dir.join("x"), b"x").unwrap();
        drop(a);
        assert!(!dir.exists(), "dropped: removed");
        let kept = Attempt::new(&root).unwrap().keep();
        assert!(kept.exists(), "kept");
        std::fs::write(root.join("pending.json"), b"{}").unwrap();
        std::fs::create_dir(root.join("other")).unwrap();
        clean_old_attempts(&root, SystemTime::now());
        assert!(kept.exists(), "a fresh one stays");
        clean_old_attempts(&root, SystemTime::now() + STALE + Duration::from_secs(60));
        assert!(!kept.exists(), "a day old: gone");
        assert!(root.join("pending.json").exists() && root.join("other").exists());
    }

    /// The trial folder gives `latest.json` and the files as GitHub would.
    #[test]
    fn the_trial_folder_stands_in_for_github() {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("latest.json"), br#"{"tag_name": "v0.1.12"}"#).unwrap();
        std::fs::write(dir.0.join("rongo-0.1.12-arm64.dmg"), b"image").unwrap();
        assert_eq!(super::super::parse_release(&latest_from_dir(&dir.0).unwrap()).map(|r| r.version), Some(v(12)));
        let into = TempDir::new();
        let sha = copy_from_dir(&dir.0, "rongo-0.1.12-arm64.dmg", &into.0.join("f"), &AtomicBool::new(false), &|_, total| assert_eq!(total, Some(5))).unwrap();
        assert_eq!(sha, rongo_core::update_sig::sha256_file(&dir.0.join("rongo-0.1.12-arm64.dmg")).unwrap());
        assert!(copy_from_dir(&dir.0, "missing", &into.0.join("g"), &AtomicBool::new(false), &|_, _| {}).is_err());
    }
}
