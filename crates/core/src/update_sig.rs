//! The signature on a release file, which the app checks before it installs
//! an update and `rongo-sign` makes when a release is built.
//!
//! For a file named `N` whose SHA-256 in lowercase hex is `H`, the signed
//! message is the bytes of `rongo-update-v1\n<N>\n<H>\n`, signed with
//! Ed25519; `N.sig` holds the 64-byte signature in base64 on one line. The
//! name carries the version, so an older signed file can't be passed off as
//! a newer one: the app asks only for a version newer than itself and
//! checks against the name it asked for.

use std::io::{self, Read};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::digest;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

/// The public keys an update may be signed with, in base64: a signature is
/// good when any of them verifies it. A list, so the key can change without
/// stranding anyone (a release signed with the old key adds the new one).
/// Empty: this rongo can't update itself (its banner offers the download
/// page, as before).
pub const UPDATE_KEYS: &[&str] = &[
    "k1Xh2SCDB5kzAhB0USQu+ao0fEZOobIuewAYfbPz23g=",
];

/// What starts every signed message, and names the format.
pub const FORMAT: &str = "rongo-update-v1";

/// Why a release file's signature was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SigError {
    /// No key to check with (none built into this rongo).
    NoKeys,
    /// The `.sig` file is not one signature in base64.
    Unreadable,
    /// No key verifies it: another file, another name, another signer.
    Mismatch,
}

impl std::fmt::Display for SigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SigError::NoKeys => "this rongo has no key to check an update's signature with",
            SigError::Unreadable => "its signature file can't be read",
            SigError::Mismatch => "its signature doesn't match",
        })
    }
}

/// A SHA-256 in lowercase hex.
pub fn hex(sha256: &[u8; 32]) -> String {
    sha256.iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes that are signed for a file `name` whose SHA-256 is `sha256`.
pub fn message(name: &str, sha256: &[u8; 32]) -> Vec<u8> {
    format!("{FORMAT}\n{name}\n{}\n", hex(sha256)).into_bytes()
}

/// The signature of that message with the key `secret` (an Ed25519 seed), as
/// a `.sig` file holds it: base64 and a newline.
pub fn sign(secret: &[u8; 32], name: &str, sha256: &[u8; 32]) -> String {
    let pair = Ed25519KeyPair::from_seed_unchecked(secret).expect("any 32 bytes are a seed");
    format!("{}\n", STANDARD.encode(pair.sign(&message(name, sha256)).as_ref()))
}

/// The public key of `secret`, in base64: the line for `UPDATE_KEYS`.
pub fn public_key(secret: &[u8; 32]) -> String {
    let pair = Ed25519KeyPair::from_seed_unchecked(secret).expect("any 32 bytes are a seed");
    STANDARD.encode(pair.public_key().as_ref())
}

/// A new secret key: 32 random bytes from the OS.
pub fn new_secret() -> Result<[u8; 32], String> {
    let mut secret = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut secret).map_err(|_| "the system gave no random bytes".to_string())?;
    Ok(secret)
}

/// What a key file holds for `secret`: base64 and a newline.
pub fn secret_text(secret: &[u8; 32]) -> String {
    format!("{}\n", STANDARD.encode(secret))
}

/// A key file's text: 32 bytes in base64, with any spaces or newlines around.
pub fn read_secret(text: &str) -> Result<[u8; 32], String> {
    let bytes = STANDARD.decode(text.trim()).map_err(|_| "the key file is not base64".to_string())?;
    bytes.try_into().map_err(|_| "the key file does not hold 32 bytes".to_string())
}

/// Whether a `.sig` file's text (`sig_text`) is a signature of the file
/// `name` with SHA-256 `sha256` by one of `keys`. The text may end in a
/// newline (or CRLF); anything else around the base64 is refused.
pub fn verify(name: &str, sha256: &[u8; 32], sig_text: &[u8], keys: &[&str]) -> Result<(), SigError> {
    if keys.is_empty() {
        return Err(SigError::NoKeys);
    }
    let text = sig_text.strip_suffix(b"\n").unwrap_or(sig_text);
    let text = text.strip_suffix(b"\r").unwrap_or(text);
    let sig = STANDARD.decode(text).map_err(|_| SigError::Unreadable)?;
    if sig.len() != 64 {
        return Err(SigError::Unreadable);
    }
    // One name per line: a name with a line break could be read two ways.
    if name.contains(['\n', '\r']) {
        return Err(SigError::Mismatch);
    }
    verify_raw(&message(name, sha256), &sig, keys)
}

/// Standard Ed25519 over `message`, by any of `keys` (base64); a key that
/// isn't 32 bytes of base64 verifies nothing.
fn verify_raw(message: &[u8], sig: &[u8], keys: &[&str]) -> Result<(), SigError> {
    let good = keys.iter().filter_map(|k| STANDARD.decode(k).ok()).filter(|k| k.len() == 32).any(|k| UnparsedPublicKey::new(&ED25519, k).verify(message, sig).is_ok());
    if good { Ok(()) } else { Err(SigError::Mismatch) }
}

/// SHA-256 computed as the bytes go by (a download hashes what it writes,
/// so the file is read once).
pub struct Sha256(digest::Context);

impl Default for Sha256 {
    fn default() -> Self {
        Sha256(digest::Context::new(&digest::SHA256))
    }
}

impl Sha256 {
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finish().as_ref().try_into().expect("SHA-256 is 32 bytes")
    }
}

/// The SHA-256 of a file.
pub fn sha256_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::default();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finish());
        }
        hash.update(&buf[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "rongo-0.1.12-arm64.dmg";

    fn key(n: u8) -> ([u8; 32], String) {
        let secret = [n; 32];
        (secret, public_key(&secret))
    }

    /// The message is exactly the format, the name and the hash in hex.
    #[test]
    fn the_message_is_exact() {
        let mut sha = [0xabu8; 32];
        sha[0] = 0x01;
        let want = format!("rongo-update-v1\nrongo-0.1.12-arm64.dmg\n01{}\n", "ab".repeat(31));
        assert_eq!(message(NAME, &sha), want.as_bytes());
        assert_eq!(hex(&[0u8; 32]), "0".repeat(64));
    }

    /// It is standard Ed25519 (RFC 8032's first test vector), so any tool
    /// that makes Ed25519 signatures could make one rongo accepts.
    #[test]
    fn it_is_standard_ed25519() {
        let unhex = |s: &str| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let secret: [u8; 32] = unhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60").try_into().unwrap();
        let public = STANDARD.encode(unhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"));
        assert_eq!(public_key(&secret), public);
        let sig = unhex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b");
        assert_eq!(verify_raw(b"", &sig, &[&public]), Ok(()));
        assert_eq!(verify_raw(b"x", &sig, &[&public]), Err(SigError::Mismatch));
    }

    /// A signature verifies its own file under its own name with its own
    /// key, and nothing else: one byte changed in the file's hash, another
    /// name (an older release passed off as this one), one byte changed in
    /// the signature, another key.
    #[test]
    fn a_signature_verifies_only_its_file_and_name() {
        let (secret, public) = key(7);
        let (_, other) = key(8);
        let sha = [3u8; 32];
        let sig = sign(&secret, NAME, &sha);
        assert!(sig.ends_with('\n') && !sig.trim_end().contains('\n'), "one line: {sig:?}");
        assert_eq!(verify(NAME, &sha, sig.as_bytes(), &[&public]), Ok(()));
        assert_eq!(verify(NAME, &sha, sig.as_bytes(), &[&other, &public]), Ok(()), "any of the keys");

        let mut changed = sha;
        changed[31] ^= 1;
        assert_eq!(verify(NAME, &changed, sig.as_bytes(), &[&public]), Err(SigError::Mismatch), "another file");
        assert_eq!(verify("rongo-0.1.11-arm64.dmg", &sha, sig.as_bytes(), &[&public]), Err(SigError::Mismatch), "another name");
        assert_eq!(verify("rongo-0.1.12-x64-setup.exe", &sha, sig.as_bytes(), &[&public]), Err(SigError::Mismatch), "the other system's file");
        let mut bytes = STANDARD.decode(sig.trim_end()).unwrap();
        bytes[10] ^= 1;
        assert_eq!(verify(NAME, &sha, STANDARD.encode(&bytes).as_bytes(), &[&public]), Err(SigError::Mismatch), "a changed signature");
        assert_eq!(verify(NAME, &sha, sig.as_bytes(), &[&other]), Err(SigError::Mismatch), "another key");
        assert_eq!(verify(NAME, &sha, sig.as_bytes(), &["not a key", "AAAA"]), Err(SigError::Mismatch), "keys that aren't keys");
        let two_lines = sign(&secret, "a\nb", &sha);
        assert_eq!(verify("a\nb", &sha, two_lines.as_bytes(), &[&public]), Err(SigError::Mismatch), "a name with a line break");
    }

    /// A `.sig` file is one line of base64 holding 64 bytes; a newline or
    /// CRLF at its end is fine, anything else is refused.
    #[test]
    fn a_signature_file_is_read_with_care() {
        let (secret, public) = key(7);
        let sha = [3u8; 32];
        let line = sign(&secret, NAME, &sha).trim_end().to_string();
        for ok in [line.clone(), format!("{line}\n"), format!("{line}\r\n")] {
            assert_eq!(verify(NAME, &sha, ok.as_bytes(), &[&public]), Ok(()), "{ok:?}");
        }
        let short = STANDARD.encode(&STANDARD.decode(&line).unwrap()[..63]);
        let long = STANDARD.encode([STANDARD.decode(&line).unwrap(), vec![0]].concat());
        for bad in [String::new(), "\n".into(), "not base64!".into(), short, long, format!(" {line}"), format!("{line}\n\n"), format!("{line}\n{line}\n"), format!("{line} ")] {
            assert_eq!(verify(NAME, &sha, bad.as_bytes(), &[&public]), Err(SigError::Unreadable), "{bad:?}");
        }
    }

    #[test]
    fn no_keys_verify_nothing() {
        let (secret, _) = key(7);
        let sig = sign(&secret, NAME, &[3u8; 32]);
        assert_eq!(verify(NAME, &[3u8; 32], sig.as_bytes(), &[]), Err(SigError::NoKeys));
    }

    /// Each key built in is 32 bytes of base64 (a mistyped one would quietly
    /// verify nothing).
    #[test]
    fn every_built_in_key_is_a_key() {
        for k in UPDATE_KEYS {
            assert_eq!(STANDARD.decode(k).map(|b| b.len()), Ok(32), "{k}");
        }
    }

    /// A key file's text reads with spaces and newlines around it; anything
    /// that isn't 32 bytes of base64 is refused.
    #[test]
    fn a_key_file_reads_with_whitespace() {
        let text = format!("  {}\n", STANDARD.encode([5u8; 32]));
        assert_eq!(read_secret(&text), Ok([5u8; 32]));
        assert_eq!(read_secret(&secret_text(&[6u8; 32])), Ok([6u8; 32]));
        assert!(read_secret("").is_err());
        assert!(read_secret(&STANDARD.encode([5u8; 31])).is_err());
        assert!(read_secret("not base64").is_err());
        let a = new_secret().unwrap();
        assert_ne!(a, new_secret().unwrap(), "random");
    }

    /// The hash of a file is its SHA-256, the same as hashing as it goes.
    #[test]
    fn a_file_hashes_as_its_bytes() {
        let dir = crate::testkit::TempDir::made();
        let path = dir.0.join("f");
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(hex(&sha256_file(&path).unwrap()), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut h = Sha256::default();
        h.update(b"a");
        h.update(b"bc");
        assert_eq!(h.finish(), sha256_file(&path).unwrap());
    }
}
