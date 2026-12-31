//! All names below the Application Support directory are fixed or SHA-256 hex.
//! Resolve each component relative to an open directory without following links.
use rustix::{
    fs::{AtFlags, Mode, OFlags, mkdirat, open, openat, renameat, unlinkat},
    io::Errno,
    process::geteuid,
};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};
use zeroize::Zeroizing;

use super::{Result, keys};

const ACCESS: &str = "无法访问本机密码文件，请检查权限";
const UNSAFE: &str = "本机密码文件权限异常，已停止读写";
const SAVE: &str = "未能保存密码，请检查本机文件权限与可用空间";
const DELETE: &str = "未能删除本机密码，请检查文件权限";
pub(super) const RECORDS: &str = "passwords-v1";
/// Pre-keychain versions kept one 32-byte key per login in this directory.
pub(super) const KEYS: &str = "dev.tidetty.TideTTY.keys-v1";

fn directory(parent: &File, name: &str, create: bool) -> Result<Option<File>> {
    if create {
        match mkdirat(parent, name, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return Err(SAVE),
        }
    }
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let dir = match openat(parent, name, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) if !create => return Ok(None),
        Err(_) => return Err(ACCESS),
    };
    let meta = dir.metadata().map_err(|_| ACCESS)?;
    // Older metadata directories may be readable, but never writable, by others.
    let forbidden = if name == "TideTTY" { 0o022 } else { 0o077 };
    if meta.uid() != geteuid().as_raw() || meta.mode() & forbidden != 0 {
        return Err(UNSAFE);
    }
    Ok(Some(dir))
}

// Preserve existing installations without embedding the old personal app ID.
// Compare the directory name only. Never inspect unrelated folders or follow links.
const LEGACY_KEY_DIR: [u8; 32] = [
    0xf9, 0xbb, 0xdc, 0x90, 0x43, 0x1a, 0x3a, 0x86, 0xe8, 0x66, 0x21, 0x93, 0x5e, 0x80, 0xc2, 0xdf,
    0xe8, 0x86, 0x04, 0x29, 0x97, 0x48, 0x22, 0xaf, 0xd1, 0x6c, 0xc4, 0x90, 0x30, 0x7b, 0xa1, 0x21,
];

// Read-only lookup of a pre-keychain key directory for migration. Nothing is
// created: only keys, not directories, ever leave the keychain.
fn key_directory(root: &File, support: &Path, legacy: &[u8]) -> Result<Option<File>> {
    use ring::digest::{SHA256, digest};
    if let Some(dir) = directory(root, KEYS, false)? {
        return Ok(Some(dir));
    }
    for item in std::fs::read_dir(support).map_err(|_| ACCESS)? {
        let name = item.map_err(|_| ACCESS)?.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.ends_with(".TideTTY.keys-v1") && digest(&SHA256, name.as_bytes()).as_ref() == legacy
        {
            return directory(root, name, false);
        }
    }
    Ok(None)
}

#[test]
fn key_directory_only_trusts_the_expected_private_directory() {
    use ring::digest::{SHA256, digest};
    use std::os::unix::fs::{MetadataExt, symlink};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path();
    let root = File::open(path).unwrap();
    let name = "test.example.TideTTY.keys-v1";
    let old = digest(&SHA256, name.as_bytes());
    let find = || key_directory(&root, path, old.as_ref());
    let _other = directory(&root, "test.other.TideTTY.keys-v1", true).unwrap();
    assert!(find().unwrap().is_none());
    let original = directory(&root, name, true).unwrap().unwrap();
    assert_eq!(
        find().unwrap().unwrap().metadata().unwrap().ino(),
        original.metadata().unwrap().ino()
    );
    assert!(!path.join(KEYS).exists());
    std::fs::rename(path.join(name), path.join("saved")).unwrap();
    symlink(path.join("saved"), path.join(name)).unwrap();
    assert!(find().is_err());
    drop(original);
    std::fs::remove_file(path.join(name)).unwrap();
    let fixed = directory(&root, KEYS, true).unwrap().unwrap();
    assert_eq!(
        find().unwrap().unwrap().metadata().unwrap().ino(),
        fixed.metadata().unwrap().ino()
    );
}

fn legacy_keys_dir(support: &Path) -> Result<Option<File>> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let root = File::from(open(support, flags, Mode::empty()).map_err(|_| ACCESS)?);
    key_directory(&root, support, &LEGACY_KEY_DIR)
}

// Migration reads a key file left by a pre-keychain version. Callers copy the
// bytes into the keychain and then delete the file.
pub(super) fn legacy_key(support: &Path, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let Some(dir) = legacy_keys_dir(support)? else {
        return Ok(None);
    };
    load(&dir, name, keys::LEN)
}

pub(super) fn remove_legacy_key(support: &Path, name: &str) -> Result<()> {
    let Some(dir) = legacy_keys_dir(support)? else {
        return Ok(());
    };
    remove(&dir, name)
}

pub(super) enum Access {
    Read,
    Save,
    Forget,
}

pub(super) struct Dirs {
    pub records: File,
}

impl Dirs {
    pub fn open(support: &Path, access: Access) -> Result<Option<Self>> {
        let create = matches!(access, Access::Save);
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
        let root = File::from(open(support, flags, Mode::empty()).map_err(|_| ACCESS)?);
        let Some(app) = directory(&root, "TideTTY", create)? else {
            return Ok(None);
        };
        let Some(records) = directory(&app, RECORDS, create)? else {
            return Ok(None);
        };
        // Directory flock spans key generation and record publication, even when
        // two copies of the app save the same login for the first time.
        match access {
            Access::Read => records.lock_shared(),
            Access::Save | Access::Forget => records.lock(),
        }
        .map_err(|_| ACCESS)?;
        Ok(Some(Self { records }))
    }
}

pub(super) fn load(dir: &File, name: &str, limit: usize) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = match openat(dir, name, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(ACCESS),
    };
    let meta = file.metadata().map_err(|_| ACCESS)?;
    if !meta.is_file()
        || meta.uid() != geteuid().as_raw()
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
    {
        return Err(UNSAFE);
    }
    if meta.len() > limit as u64 {
        return Err(super::DAMAGED);
    }
    let mut bytes = Zeroizing::new(vec![0; meta.len() as usize]);
    (&file).read_exact(&mut bytes).map_err(|_| ACCESS)?;
    Ok(Some(bytes))
}

// Called only under the exclusive directory lock. A crash leaves at most a
// staged ciphertext, never a plaintext password or a partial live file.
pub(super) fn store(dir: &File, name: &str, bytes: &[u8]) -> Result<()> {
    const STAGE: &str = ".pending";
    remove(dir, STAGE).map_err(|_| SAVE)?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut file =
        File::from(openat(dir, STAGE, flags, Mode::RUSR | Mode::WUSR).map_err(|_| SAVE)?);
    let result = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| SAVE)
        .and_then(|_| renameat(dir, STAGE, dir, name).map_err(|_| SAVE));
    if result.is_err() {
        let _ = remove(dir, STAGE);
    }
    result
}

pub(super) fn remove(dir: &File, name: &str) -> Result<()> {
    match unlinkat(dir, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(_) => Err(DELETE),
    }
}
