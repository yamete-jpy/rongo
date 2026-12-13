//! Windows: rongo replaces itself by running the release's installer in its
//! update mode (`/S /UPDATE`, `scripts/windows/rongo.nsi`), then ending. The
//! installer waits for every rongo to close, writes the new rongo.exe over
//! the old one (put back if that fails) and starts rongo again in every
//! case: the new one, or after a failure the one still installed, which
//! finds the note and says the update wasn't installed.
//!
//! Only for the rongo.exe the installer put where it registered it
//! (`InstallLocation` under `HKCU\…\Uninstall\rongo`): a copy run from
//! elsewhere, or a development build, offers the download page instead.

#[cfg(all(windows, not(test)))]
use super::flow::{Download, Installing, Updater};
use std::path::Path;

/// Whether `exe` is the rongo.exe in `location`, the folder the installer
/// registered (Windows paths: either separator, any case, a trailing
/// separator or not).
pub fn runs_from(exe: &Path, location: &str) -> bool {
    let norm = |s: &str| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let exe = exe.to_string_lossy();
    let Some((folder, name)) = exe.rsplit_once(['\\', '/']) else { return false };
    !location.trim().is_empty() && name.eq_ignore_ascii_case("rongo.exe") && norm(folder) == norm(location.trim())
}

/// The updater, when this rongo is the installed one.
#[cfg(all(windows, not(test)))]
pub fn updater(keys: Vec<String>, download: Download) -> Option<Updater> {
    let exe = std::env::current_exe().ok()?;
    let location = windows_registry::CURRENT_USER.open(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\rongo").ok()?.get_string("InstallLocation").ok()?;
    if !runs_from(&exe, &location) {
        return None;
    }
    let exit: super::flow::Exit = std::sync::Arc::new(|ctx: &egui::Context| ctx.send_viewport_cmd(egui::ViewportCommand::Close));
    Some(Updater { os: super::download::Os::Windows, keys, download, install: std::sync::Arc::new(install), exit, installed: None, finish: None })
}

/// Starts the downloaded installer in update mode, on its own (not a child
/// that ends with rongo), and keeps its folder: it runs from there. It
/// waits for this rongo to end.
#[cfg(all(windows, not(test)))]
fn install(i: Installing) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    // The note stays for the next rongo the installer starts.
    let Installing { version, file, attempt } = i;
    let file = file.ok_or("there is no installer to run")?;
    std::process::Command::new(&file)
        .args(["/S", "/UPDATE"])
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map_err(|e| format!("the installer of rongo {version} couldn't start: {e}"))?;
    if let Some(attempt) = attempt {
        // Removed with the other downloads a day later.
        attempt.keep();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the rongo.exe in the folder the installer registered updates
    /// itself; Windows paths compare in any case and with either separator.
    #[test]
    fn only_the_installed_rongo_updates_itself() {
        let location = r"C:\Users\som\AppData\Local\Programs\rongo";
        for (exe, ok) in [
            (r"C:\Users\som\AppData\Local\Programs\rongo\rongo.exe", true),
            (r"c:\users\SOM\appdata\local\programs\rongo\RONGO.EXE", true),
            ("C:/Users/som/AppData/Local/Programs/rongo/rongo.exe", true),
            (r"C:\Users\som\Downloads\rongo.exe", false),
            (r"C:\Users\som\AppData\Local\Programs\rongo\old\rongo.exe", false),
            (r"C:\Users\som\AppData\Local\Programs\rongo-dev\rongo.exe", false),
            (r"C:\Users\som\AppData\Local\Programs\rongo\rongo-copy.exe", false),
            (r"C:\src\rongo\target\release\rongo.exe", false),
            ("rongo.exe", false),
        ] {
            assert_eq!(runs_from(Path::new(exe), location), ok, "{exe}");
        }
        let exe = Path::new(r"C:\Users\som\AppData\Local\Programs\rongo\rongo.exe");
        assert!(runs_from(exe, r"C:\Users\som\AppData\Local\Programs\rongo\"), "a trailing separator");
        assert!(runs_from(exe, " C:\\Users\\som\\AppData\\Local\\Programs\\rongo "), "spaces around it");
        assert!(!runs_from(exe, ""), "nothing registered");
        assert!(!runs_from(exe, "  "));
    }
}
