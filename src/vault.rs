//! Application-managed SSH passwords. Only call after persistent host verification.
//! Per-login keys live in the macOS login keychain; only ciphertext records are
//! kept under Application Support. A standalone copy of that directory, such as
//! a backup that omits the keychain, no longer yields passwords. A process the
//! keychain accepts as TideTTY can still read the keys and recover them.
mod files;
mod keys;
#[cfg(test)]
mod tests;

use crate::protocol::Profile;
use files::{Access, Dirs};
use ring::{
    aead::{self, AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fmt::Write,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, &'static str>;
const DAMAGED: &str = "本机密码或密钥无效，请先「忘记密码」再重新保存";
const RANDOM: &str = "无法生成安全随机数，未保存密码";
const MAX_PASSWORD: usize = 16_384; // Matches the input field's byte limit.
const NONCE_LEN: usize = aead::NONCE_LEN;

#[cfg(not(test))]
fn support_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .ok_or("无法定位本机密码目录")?;
    Ok(home.join("Library/Application Support"))
}

#[cfg(test)]
fn support_dir() -> Result<PathBuf> {
    // Transport and UI tests exercise the production file format without ever
    // opening the user's own Application Support directory.
    static ROOT: std::sync::LazyLock<tempfile::TempDir> =
        std::sync::LazyLock::new(|| tempfile::tempdir().unwrap());
    Ok(ROOT.path().to_owned())
}

fn account(p: &Profile, fingerprint: &str) -> Result<String> {
    if p.key_file.is_some() {
        return Err("私钥模式不使用已保存的登录密码");
    }
    if fingerprint.is_empty()
        || fingerprint
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("缺少有效的主机指纹");
    }
    let p = Profile::parse(&p.host, &p.port.to_string(), &p.user, "")?;
    // None of these validated fields accepts NUL. Keep account case intact.
    Ok(format!(
        "TideTTY.ssh.v1\0{}\0{}\0{}\0{}",
        p.host, p.port, p.user, fingerprint
    ))
}

struct Entry {
    id: String,
    identity: String,
}

impl Entry {
    fn new(p: &Profile, fingerprint: &str) -> Result<Self> {
        let identity = account(p, fingerprint)?;
        let mut id = String::with_capacity(64);
        for byte in digest(&SHA256, identity.as_bytes()).as_ref() {
            write!(id, "{byte:02x}").unwrap();
        }
        Ok(Self { id, identity })
    }

    /// Returns the AES key for this login. A key that is still a file from a
    /// pre-keychain version is moved into the keychain and the file removed.
    /// `create` allows generating a new key only when no record exists.
    fn key(&self, root: &Path, create: bool) -> Result<LessSafeKey> {
        let bytes = match keys::load(&self.id)? {
            Some(bytes) => bytes,
            None => match files::legacy_key(root, &self.id)? {
                // Every window migrating this login stores the same bytes, and
                // unlinking the file twice is harmless.
                Some(bytes) => {
                    keys::store(&self.id, &bytes)?;
                    files::remove_legacy_key(root, &self.id)?;
                    bytes
                }
                None if create => {
                    let mut key = Zeroizing::new(vec![0; keys::LEN]);
                    SystemRandom::new().fill(&mut key).map_err(|_| RANDOM)?;
                    keys::store(&self.id, &key)?;
                    key
                }
                None => {
                    // Another reader may have migrated the key after our first
                    // keychain lookup and before the legacy lookup.
                    match keys::load(&self.id)? {
                        Some(bytes) => bytes,
                        None => return Err(DAMAGED),
                    }
                }
            },
        };
        if bytes.len() != keys::LEN {
            return Err(DAMAGED);
        }
        UnboundKey::new(&AES_256_GCM, &bytes)
            .map(LessSafeKey::new)
            .map_err(|_| DAMAGED)
    }

    fn read(&self, root: &Path) -> Result<Option<Zeroizing<String>>> {
        let Some(dirs) = Dirs::open(root, Access::Read)? else {
            return Ok(None);
        };
        let Some(mut record) = self.load(&dirs)? else {
            return Ok(None);
        };
        let key = self.key(root, false)?;
        let secret = self.open(&key, &mut record)?;
        Ok(Some(Zeroizing::new(secret.to_owned())))
    }

    fn load(&self, dirs: &Dirs) -> Result<Option<Zeroizing<Vec<u8>>>> {
        files::load(
            &dirs.records,
            &self.id,
            MAX_PASSWORD + NONCE_LEN + AES_256_GCM.tag_len(),
        )
    }

    fn open<'a>(&self, key: &LessSafeKey, record: &'a mut [u8]) -> Result<&'a str> {
        let (nonce, sealed) = record.split_at_mut_checked(NONCE_LEN).ok_or(DAMAGED)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| DAMAGED)?;
        let bytes = key
            .open_in_place(nonce, Aad::from(self.identity.as_bytes()), sealed)
            .map_err(|_| DAMAGED)?;
        if bytes.is_empty() {
            return Err(DAMAGED);
        }
        std::str::from_utf8(bytes).map_err(|_| DAMAGED)
    }

    fn write(&self, root: &Path, secret: &str) -> Result<()> {
        if secret.is_empty() || secret.len() > MAX_PASSWORD {
            return Err("密码为空或过长，未保存");
        }
        let dirs = Dirs::open(root, Access::Save)?.ok_or(DAMAGED)?;
        let old = self.load(&dirs)?;
        // Never silently regenerate a missing key over an existing record.
        let key = self.key(root, old.is_none())?;
        if let Some(mut old) = old {
            self.open(&key, &mut old)?;
        }
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(|_| RANDOM)?;
        // v1 file: fresh 96-bit nonce || ciphertext || authentication tag.
        let mut record = Zeroizing::new(Vec::with_capacity(
            NONCE_LEN + secret.len() + AES_256_GCM.tag_len(),
        ));
        record.extend_from_slice(&nonce);
        record.extend_from_slice(secret.as_bytes());
        let tag = key
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(self.identity.as_bytes()),
                &mut record[NONCE_LEN..],
            )
            .map_err(|_| "未能加密密码")?;
        record.extend_from_slice(tag.as_ref());
        files::store(&dirs.records, &self.id, &record)
    }

    fn delete(&self, root: &Path) -> Result<()> {
        // Deletion does not require decryption or a working key, and it still
        // clears key material when the data directory is already gone.
        if let Some(dirs) = Dirs::open(root, Access::Forget)? {
            files::remove(&dirs.records, &self.id)?;
        }
        keys::remove(&self.id)?;
        files::remove_legacy_key(root, &self.id)?;
        Ok(())
    }
}

pub fn read(p: &Profile, fingerprint: &str) -> Result<Option<Zeroizing<String>>> {
    Entry::new(p, fingerprint)?.read(&support_dir()?)
}

pub fn write(p: &Profile, fingerprint: &str, secret: &str) -> Result<()> {
    Entry::new(p, fingerprint)?.write(&support_dir()?, secret)
}

pub fn delete(p: &Profile, fingerprint: &str) -> Result<()> {
    Entry::new(p, fingerprint)?.delete(&support_dir()?)
}
