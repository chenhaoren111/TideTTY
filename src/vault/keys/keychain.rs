//! macOS login-keychain backend for per-login data keys.
//!
//! Each login's 32-byte key is a generic-password item identified by
//! `(SERVICE, record id)`. Items are created in the user's default (login)
//! keychain, which is unlocked when the user signs in. The keychain stores the
//! item encrypted and records which signed binary created it, so other
//! processes cannot read the key without the system asking the user first.

use super::LEN;
use crate::vault::Result;
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};
use zeroize::Zeroizing;

/// Generic-password service; the same string was the key directory name before
/// the move, so the keychain item and the old file describe the same login.
const SERVICE: &str = "dev.tidetty.TideTTY.keys-v1";
const DENIED: &str = "未能获得系统钥匙串授权，未读取或保存密码";
const UNAVAILABLE: &str = "无法访问系统钥匙串，请确认登录钥匙串已解锁";

// Security.framework status codes (Security/SecBase.h); the crate returns them verbatim.
const ITEM_NOT_FOUND: i32 = -25300;
const AUTH_FAILED: i32 = -25293;
const USER_CANCELED: i32 = -128;
const INTERACTION_NOT_ALLOWED: i32 = -25308;

fn query(account: &str) -> PasswordOptions {
    PasswordOptions::new_generic_password(SERVICE, account)
}

fn reason(code: i32) -> &'static str {
    match code {
        AUTH_FAILED | USER_CANCELED | INTERACTION_NOT_ALLOWED => DENIED,
        _ => UNAVAILABLE,
    }
}

/// Returns the stored key bytes, or `None` when no item exists for this login.
pub(crate) fn load(account: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
    match generic_password(query(account)) {
        Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
        Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
        Err(error) => Err(reason(error.code())),
    }
}

/// Creates the item, or replaces the value of an existing item.
pub(crate) fn store(account: &str, key: &[u8]) -> Result<()> {
    debug_assert_eq!(key.len(), LEN);
    set_generic_password_options(key, query(account)).map_err(|error| reason(error.code()))
}

/// Deleting an item that does not exist succeeds.
pub(crate) fn remove(account: &str) -> Result<()> {
    match delete_generic_password_options(query(account)) {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
        Err(error) => Err(reason(error.code())),
    }
}

#[cfg(test)]
mod tests {
    use super::{LEN, load, remove, store};

    /// Opt-in check against the real login keychain. Ignored by default so the
    /// regular suite stays hermetic.
    #[test]
    #[ignore = "writes a throwaway item to the real login keychain"]
    fn keychain_roundtrip() {
        let account = format!("keychain-roundtrip-test-{}", std::process::id());
        let _ = remove(&account);
        assert!(load(&account).unwrap().is_none());
        store(&account, &[7u8; LEN]).unwrap();
        assert!(
            load(&account)
                .unwrap()
                .is_some_and(|key| *key == vec![7u8; LEN])
        );
        store(&account, &[9u8; LEN]).unwrap();
        assert!(
            load(&account)
                .unwrap()
                .is_some_and(|key| *key == vec![9u8; LEN])
        );
        remove(&account).unwrap();
        assert!(load(&account).unwrap().is_none());
        remove(&account).unwrap();
    }
}
