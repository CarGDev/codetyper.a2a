//! Signing key material: the seed guard, OS randomness, the key id and the key file reader/writer.
//!
//! A signing key file holds the 32-byte ed25519 seed as 64 lowercase hex characters and a newline
//! (65 bytes). It is created with `create_new` and mode 0600 from the start, read only through a
//! no-follow open with the checks on the descriptor, and every buffer that held the secret is
//! overwritten before it is dropped (a volatile write, so the compiler cannot drop it). No type
//! here implements `Debug`, `Display`, `Clone` or `Serialize`, and error values are fixed classes
//! that never contain a path, an OS message or key bytes.
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;

const SEED_BYTES: usize = 32;
const KEY_FILE_BYTES: usize = SEED_BYTES * 2 + 1;
const MAX_AGENT_NAME: usize = 64;

/// Overwrite `buf` with zeros in a way the optimizer must keep.
pub(crate) fn wipe(buf: &mut [u8]) {
    for byte in buf.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference to one initialized u8.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// The secret seed. Zeroed on drop; deliberately without `Debug`, `Clone` or `Display`.
pub(crate) struct Seed([u8; SEED_BYTES]);

impl Seed {
    pub(crate) fn from_bytes(bytes: [u8; SEED_BYTES]) -> Seed {
        Seed(bytes)
    }

    /// The raw seed, for signing and for writing the key file only.
    pub(crate) fn expose(&self) -> &[u8; SEED_BYTES] {
        &self.0
    }
}

impl Drop for Seed {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Fills a buffer with random bytes; `false` means it could not (never replaced by anything weaker).
pub(crate) type Entropy = fn(&mut [u8]) -> bool;

/// The operating system's CSPRNG (`getentropy`, at most 256 bytes per call).
#[cfg(unix)]
pub(crate) fn os_entropy(buf: &mut [u8]) -> bool {
    buf.len() <= 256 && {
        // SAFETY: the pointer and length describe the live, writable slice `buf`.
        unsafe { libc::getentropy(buf.as_mut_ptr().cast(), buf.len()) == 0 }
    }
}

#[cfg(not(unix))]
pub(crate) fn os_entropy(_buf: &mut [u8]) -> bool {
    false
}

pub(crate) fn generate_seed(entropy: Entropy) -> Option<Seed> {
    let mut bytes = [0u8; SEED_BYTES];
    if !entropy(&mut bytes) {
        wipe(&mut bytes);
        return None;
    }
    let seed = Seed(bytes);
    wipe(&mut bytes);
    Some(seed)
}

pub(crate) fn public_key(seed: &Seed) -> [u8; 32] {
    *ed25519_dalek::SigningKey::from_bytes(seed.expose())
        .verifying_key()
        .as_bytes()
}

/// The key id: the first 16 hex characters (64 bits) of the SHA-256 of the 32-byte public key.
pub(crate) fn kid(public: &[u8; 32]) -> String {
    hex(&Sha256::digest(public)[..8])
}

/// Hex of a secret as bytes, so the caller can wipe it (a `String` cannot be wiped safely).
fn hex_bytes(bytes: &[u8]) -> Vec<u8> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = Vec::with_capacity(bytes.len() * 2 + 1);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)]);
        out.push(DIGITS[usize::from(byte & 0x0f)]);
    }
    out
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `[A-Za-z0-9._-]{1,64}` and not starting with a dot: safe as a file name, never a path.
pub(crate) fn valid_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_AGENT_NAME
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeyProblem {
    Symlink,
    NotRegular,
    WrongOwner,
    Mode,
    Size,
    NotHex,
    Unreadable,
}

impl KeyProblem {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Symlink => "the signing key file is a symlink",
            Self::NotRegular => "the signing key file is not a regular file",
            Self::WrongOwner => "the signing key file belongs to another user",
            Self::Mode => "the signing key file is readable or writable by others (must be 0600)",
            Self::Size => "the signing key file has the wrong size",
            Self::NotHex => "the signing key file is not 64 lowercase hex characters and a newline",
            Self::Unreadable => "the signing key file cannot be read",
        }
    }
}

/// Read a signing key file: no-follow open, checks on the descriptor (regular file, owned by the
/// owner of `owner_of`, no group/other permission bits, exactly 65 bytes), strict hex.
#[cfg(unix)]
pub(crate) fn read_signing_key(path: &Path, owner_of: &Path) -> Result<Seed, KeyProblem> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| {
            if e.raw_os_error() == Some(libc::ELOOP) {
                KeyProblem::Symlink
            } else {
                KeyProblem::Unreadable
            }
        })?;
    let meta = file.metadata().map_err(|_| KeyProblem::Unreadable)?;
    if !meta.is_file() {
        return Err(KeyProblem::NotRegular);
    }
    let owner = std::fs::metadata(owner_of)
        .map_err(|_| KeyProblem::Unreadable)?
        .uid();
    if meta.uid() != owner {
        return Err(KeyProblem::WrongOwner);
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(KeyProblem::Mode);
    }
    if meta.len() != KEY_FILE_BYTES as u64 {
        return Err(KeyProblem::Size);
    }
    let mut buf = vec![0u8; KEY_FILE_BYTES + 1];
    let read = file.read(&mut buf).map_err(|_| KeyProblem::Unreadable);
    let parsed = read.and_then(|n| {
        if n == KEY_FILE_BYTES {
            parse_seed(&buf[..n])
        } else {
            Err(KeyProblem::Size)
        }
    });
    wipe(&mut buf);
    parsed
}

#[cfg(not(unix))]
pub(crate) fn read_signing_key(_path: &Path, _owner_of: &Path) -> Result<Seed, KeyProblem> {
    Err(KeyProblem::Unreadable)
}

fn parse_seed(text: &[u8]) -> Result<Seed, KeyProblem> {
    if text.last() != Some(&b'\n') {
        return Err(KeyProblem::NotHex);
    }
    let mut bytes = [0u8; SEED_BYTES];
    for (slot, pair) in bytes.iter_mut().zip(text[..SEED_BYTES * 2].chunks(2)) {
        let high = nibble(pair[0]);
        let low = nibble(pair[1]);
        match (high, low) {
            (Some(h), Some(l)) => *slot = (h << 4) | l,
            _ => {
                wipe(&mut bytes);
                return Err(KeyProblem::NotHex);
            }
        }
    }
    let seed = Seed(bytes);
    wipe(&mut bytes);
    Ok(seed)
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// Create the key file (never overwriting one) with mode 0600 from the first byte.
#[cfg(unix)]
pub(crate) fn write_signing_key_new(path: &Path, seed: &Seed) -> Result<(), &'static str> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| "cannot create the signing key file (it may already exist)")?;
    let mut text = hex_bytes(seed.expose());
    text.push(b'\n');
    let written = file.write_all(&text).and_then(|()| file.sync_all());
    wipe(&mut text);
    if written.is_err() {
        let _ = std::fs::remove_file(path);
        return Err("cannot write the signing key file");
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn write_signing_key_new(_path: &Path, _seed: &Seed) -> Result<(), &'static str> {
    Err("identity keys are not supported on this platform")
}
