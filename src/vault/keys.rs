//! Per-login data-key storage.
//!
//! Release builds keep each login's random 32-byte data key as a generic
//! password item in the macOS login keychain (service `dev.tidetty.TideTTY.keys-v1`,
//! account = the record id). Access is then enforced by the keychain for the
//! signed app instead of by plain file permissions, so a copy of the
//! Application Support data directory alone no longer yields passwords.
//!
//! Unit tests use a temporary-file double so the suite never touches the
//! developer's real keychain. The keychain backend has its own opt-in ignored
//! test: `cargo test -- --ignored keychain_roundtrip`.

pub(super) const LEN: usize = 32;

#[cfg(target_os = "macos")]
mod keychain;

#[cfg(all(not(test), target_os = "macos"))]
pub(super) use keychain::{load, remove, store};

#[cfg(test)]
mod double;
#[cfg(test)]
pub(super) use double::{load, remove, store, stored};

// 仅 macOS 提供系统钥匙串；为其他目标构建时一律拒绝，不退回明文密钥文件。
#[cfg(all(not(test), not(target_os = "macos")))]
mod unsupported {
    use crate::vault::Result;
    use zeroize::Zeroizing;

    const MESSAGE: &str = "仅 macOS 支持系统钥匙串，未读取或保存密码";

    pub(crate) fn load(_: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        Err(MESSAGE)
    }
    pub(crate) fn store(_: &str, _: &[u8]) -> Result<()> {
        Err(MESSAGE)
    }
    pub(crate) fn remove(_: &str) -> Result<()> {
        Err(MESSAGE)
    }
}

#[cfg(all(not(test), not(target_os = "macos")))]
pub(super) use unsupported::{load, remove, store};
