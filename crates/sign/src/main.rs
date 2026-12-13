//! rongo-sign: makes the key that signs rongo's release files, and signs
//! and checks them (`scripts/release.sh` runs it).
//!
//!   rongo-sign new-key        make the key file (never over an existing one)
//!                             and print the line for `UPDATE_KEYS`
//!   rongo-sign public         print the key file's public key
//!   rongo-sign check          the key file is there and rongo trusts it
//!                             (`scripts/release.sh` asks before building)
//!   rongo-sign sign <file>    write <file>.sig
//!   rongo-sign verify <file>  check <file>.sig against the keys built into
//!                             rongo, as the app does
//!
//! The key file is `~/.config/rongo-release/update.key`, or wherever
//! `RONGO_UPDATE_KEY` says: 32 random bytes in base64, readable only by you.
//! It must never be in the repository or uploaded anywhere. Keep a copy
//! somewhere safe that is not this computer: without it no release can be
//! signed, and everyone has to install the next one by hand.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rongo_core::update_sig;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["new-key"] => key_path().and_then(|p| new_key(&p).map(|public| new_key_text(&p, &public))),
        ["public"] => key_path().and_then(|p| read_key(&p)).map(|secret| update_sig::public_key(&secret)),
        ["check"] => key_path().and_then(|p| read_key(&p)).and_then(|secret| check_key(&secret, update_sig::UPDATE_KEYS)),
        ["sign", file] => key_path().and_then(|p| read_key(&p)).and_then(|secret| sign_file(&secret, Path::new(file))),
        ["verify", file] => verify_file(Path::new(file), update_sig::UPDATE_KEYS),
        _ => Err("usage: rongo-sign new-key | public | check | sign <file> | verify <file>".into()),
    };
    match result {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("rongo-sign: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Where the key file is: `RONGO_UPDATE_KEY`, or `~/.config/rongo-release/update.key`.
fn key_path() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("RONGO_UPDATE_KEY") {
        return Ok(PathBuf::from(p));
    }
    let home = directories::BaseDirs::new().ok_or("no home folder")?.home_dir().to_path_buf();
    Ok(home.join(".config").join("rongo-release").join("update.key"))
}

fn new_key_text(path: &Path, public: &str) -> String {
    format!(
        "Made {}.\n\
         Put this line into UPDATE_KEYS in crates/core/src/update_sig.rs and commit it:\n\
         \n    \"{public}\",\n\n\
         Then copy the key file somewhere safe that is not this computer (a password manager, say).",
        path.display()
    )
}

/// Makes a key file at `path` (its folder private to you, the file readable
/// only by you) and answers its public key. Never over an existing file.
fn new_key(path: &Path) -> Result<String, String> {
    if let Some(dir) = path.parent() {
        rongo_core::fsx::create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let secret = update_sig::new_secret()?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} already exists; it is left as it is (delete it yourself to make a new key)", path.display()),
        _ => format!("{}: {e}", path.display()),
    })?;
    file.write_all(update_sig::secret_text(&secret).as_bytes()).and_then(|()| file.sync_all()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(update_sig::public_key(&secret))
}

/// The key file's public key is one rongo trusts: in `keys` (`UPDATE_KEYS`).
fn check_key(secret: &[u8; 32], keys: &[&str]) -> Result<String, String> {
    let public = update_sig::public_key(secret);
    if keys.contains(&public.as_str()) {
        return Ok(format!("the update key is one rongo trusts ({public})"));
    }
    Err(format!("the update key's public key, {public}, is not in UPDATE_KEYS in crates/core/src/update_sig.rs: rongo would refuse what it signs. Add it there (new-key printed the line), or use the key file that matches"))
}

fn read_key(path: &Path) -> Result<[u8; 32], String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e} (make one with: rongo-sign new-key)", path.display()))?;
    update_sig::read_secret(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The file's name, which the signature covers.
fn file_name(file: &Path) -> Result<&str, String> {
    file.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("{}: not a file name rongo can ask for", file.display()))
}

fn sig_path(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".sig");
    PathBuf::from(s)
}

/// Writes `<file>.sig`; answers its path.
fn sign_file(secret: &[u8; 32], file: &Path) -> Result<String, String> {
    let name = file_name(file)?;
    let sha = update_sig::sha256_file(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let sig = sig_path(file);
    std::fs::write(&sig, update_sig::sign(secret, name, &sha)).map_err(|e| format!("{}: {e}", sig.display()))?;
    Ok(sig.display().to_string())
}

/// Checks `<file>.sig` against `keys`, with the app's function.
fn verify_file(file: &Path, keys: &[&str]) -> Result<String, String> {
    let name = file_name(file)?;
    let sha = update_sig::sha256_file(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let sig = sig_path(file);
    let text = std::fs::read(&sig).map_err(|e| format!("{}: {e}", sig.display()))?;
    update_sig::verify(name, &sha, &text, keys).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(format!("{}: the signature is good", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            Temp(std::env::temp_dir().join(format!("rongo-sign-test-{}-{nanos}", std::process::id())))
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A new key file is made in a private folder, readable only by you, and
    /// never over an existing one (its key stays as it was).
    #[test]
    fn new_key_never_overwrites() {
        let t = Temp::new();
        let path = t.0.join("release").join("update.key");
        let public = new_key(&path).unwrap();
        let secret = read_key(&path).unwrap();
        assert_eq!(update_sig::public_key(&secret), public);
        let again = new_key(&path);
        assert!(again.as_ref().is_err_and(|e| e.contains("already exists")), "{again:?}");
        assert_eq!(read_key(&path).unwrap(), secret, "the key is as it was");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    /// `check` passes only for a key rongo trusts (its public key in the
    /// list), and says what to do otherwise.
    #[test]
    fn check_wants_a_key_rongo_trusts() {
        let secret = [9u8; 32];
        let public = update_sig::public_key(&secret);
        let other = update_sig::public_key(&[1u8; 32]);
        assert!(check_key(&secret, &[&other, &public]).is_ok());
        for keys in [&[][..], &[other.as_str()][..]] {
            let e = check_key(&secret, keys).unwrap_err();
            assert!(e.contains(&public) && e.contains("UPDATE_KEYS"), "{e}");
        }
    }

    /// `sign` writes `<file>.sig`, which `verify` accepts with that key and
    /// refuses with another, or once the file changed.
    #[test]
    fn a_signed_file_verifies() {
        let t = Temp::new();
        std::fs::create_dir_all(&t.0).unwrap();
        let file = t.0.join("rongo-0.1.12-arm64.dmg");
        std::fs::write(&file, b"a disk image").unwrap();
        let secret = [9u8; 32];
        let public = update_sig::public_key(&secret);
        assert_eq!(sign_file(&secret, &file).unwrap(), t.0.join("rongo-0.1.12-arm64.dmg.sig").display().to_string());
        assert!(verify_file(&file, &[&public]).is_ok());
        assert!(verify_file(&file, &[&update_sig::public_key(&[1u8; 32])]).is_err());
        assert!(verify_file(&file, &[]).is_err(), "no keys");
        std::fs::write(&file, b"a disk imagf").unwrap();
        assert!(verify_file(&file, &[&public]).is_err(), "a changed file");
    }
}
