//! File-backed double for the login keychain, used only by unit tests.
//!
//! The suite must never read or write the developer's real keychain, yet the
//! fresh-process test needs a key store that outlives the parent process.
//! Files live in a per-test-binary directory under the system temporary
//! directory, so a spawned copy of the same test binary sees the same items.

use super::LEN;
use crate::vault::Result;
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    path::PathBuf,
};
use zeroize::Zeroizing;

fn dir() -> PathBuf {
    let mut hash = DefaultHasher::new();
    if let Ok(path) = std::env::current_exe() {
        path.hash(&mut hash);
    }
    let dir = std::env::temp_dir().join(format!("tidetty-vault-test-keys-{:016x}", hash.finish()));
    let _ = fs::create_dir_all(&dir);
    dir
}

pub(crate) fn stored(account: &str) -> PathBuf {
    dir().join(account)
}

pub(crate) fn load(account: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
    match fs::read(stored(account)) {
        Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("测试密钥存储不可读"),
    }
}

pub(crate) fn store(account: &str, key: &[u8]) -> Result<()> {
    debug_assert_eq!(key.len(), LEN);
    fs::write(stored(account), key).map_err(|_| "测试密钥存储不可写")
}

pub(crate) fn remove(account: &str) -> Result<()> {
    match fs::remove_file(stored(account)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("测试密钥存储不可删除"),
    }
}
