use super::*;
const FP: &str = "SHA256:Test/Fingerprint";

#[test]
fn password_is_shared_across_windows_but_bound_to_an_exact_identity() {
    let p = Profile::parse("window.example", "22", "Guest", "").unwrap();
    write(&p, FP, " test ").unwrap();
    std::thread::spawn(|| {
        let p = Profile::parse("WINDOW.EXAMPLE.", "22", "Guest", "").unwrap();
        assert!(read(&p, FP).unwrap().unwrap().as_str() == " test ");
        write(&p, FP, "更新").unwrap();
    })
    .join()
    .unwrap();

    for other in [
        Profile {
            port: 2222,
            ..p.clone()
        },
        Profile {
            host: "other.example".into(),
            ..p.clone()
        },
        Profile {
            user: "guest".into(),
            ..p.clone()
        },
    ] {
        assert!(read(&other, FP).unwrap().is_none());
    }
    let changed = "SHA256:test/Fingerprint";
    assert!(read(&p, changed).unwrap().is_none());
    write(&p, changed, "另一台主机").unwrap();
    delete(&p, changed).unwrap();
    assert!(read(&p, FP).unwrap().unwrap().as_str() == "更新");
    delete(&p, FP).unwrap();
    delete(&p, FP).unwrap();
    assert!(read(&p, FP).unwrap().is_none());
}

#[test]
fn ipv6_and_delimiters_do_not_confuse_accounts() {
    let p = Profile::parse("[0:0:0:0:0:0:0:1]", "22", "a/b", "").unwrap();
    let short = Profile::parse("::1", "22", "a/b", "").unwrap();
    let other = Profile::parse("::1", "22", "a", "").unwrap();
    assert_eq!(account(&p, "c"), account(&short, "c"));
    assert_ne!(account(&p, "c"), account(&other, "b/c"));
}

#[test]
fn rejects_missing_fingerprints_keyfiles_and_empty_passwords() {
    let p = Profile::parse("guard.example", "22", "guest", "").unwrap();
    for fp in ["", "  ", "bad\nvalue"] {
        assert!(write(&p, fp, "test").is_err());
        assert!(read(&p, fp).is_err());
        assert!(delete(&p, fp).is_err());
    }
    assert!(write(&p, FP, "").is_err());
    assert!(read(&p, FP).unwrap().is_none());
    let key = Profile {
        key_file: Some("~/key".into()),
        ..p
    };
    assert!(write(&key, FP, "test").is_err());
    assert!(read(&key, FP).is_err());
    assert!(delete(&key, FP).is_err());
}

use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink},
    process::Command,
    sync::Barrier,
    thread,
};

fn fixture(user: &str) -> Entry {
    let p = Profile::parse("storage.example", "22", user, "").unwrap();
    Entry::new(&p, FP).unwrap()
}

fn record_path(root: &Path, entry: &Entry) -> PathBuf {
    root.join("TideTTY").join(files::RECORDS).join(&entry.id)
}

// Pre-keychain layout: one 0600 key file per login under the legacy directory.
fn legacy_key_path(root: &Path, entry: &Entry) -> PathBuf {
    root.join(files::KEYS).join(&entry.id)
}

fn write_legacy_key(root: &Path, entry: &Entry, key: &[u8]) {
    let dir = root.join(files::KEYS);
    if !dir.exists() {
        fs::DirBuilder::new().mode(0o700).create_all(&dir).unwrap();
    }
    let path = legacy_key_path(root, entry);
    fs::write(&path, key).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn records_are_private_encrypted_and_fresh_even_on_identical_updates() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = fixture("private");
    let value = "  fixture 密码 with spaces  ";
    assert!(entry.read(root).unwrap().is_none());
    entry.delete(root).unwrap();
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    entry.write(root, value).unwrap();
    let record = record_path(root, &entry);
    let key_file = keys::stored(&entry.id);
    assert_eq!(record.metadata().unwrap().mode() & 0o777, 0o600);
    for dir in [
        record.parent().unwrap(),
        record.parent().unwrap().parent().unwrap(),
    ] {
        assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o700);
    }
    assert!(
        !fs::read(&record)
            .unwrap()
            .windows(value.len())
            .any(|w| w == value.as_bytes())
    );
    // Saving writes no key material into the data directory any more.
    assert!(!root.join(files::KEYS).exists());
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    let stored = keys::load(&entry.id).unwrap().unwrap();
    assert_eq!(stored.len(), keys::LEN);
    assert_eq!(fs::read(&key_file).unwrap(), stored.as_slice());
    let first = fs::read(&record).unwrap();
    entry.write(root, value).unwrap();
    assert_ne!(first[..NONCE_LEN], fs::read(&record).unwrap()[..NONCE_LEN]);
    assert!(entry.read(root).unwrap().unwrap().as_str() == value);
    entry.delete(root).unwrap();
    assert!(!key_file.exists() && !record.exists());
    assert!(keys::load(&entry.id).unwrap().is_none());
}

#[test]
fn damaged_or_missing_key_requires_explicit_forget_before_resaving() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = fixture("lost");
    let record = record_path(root, &entry);
    let key_file = keys::stored(&entry.id);
    for payload in [Some(vec![]), Some(vec![0u8; 32]), Some(vec![1; 33]), None] {
        entry.write(root, "temporary").unwrap();
        let before = fs::read(&record).unwrap();
        match payload {
            Some(data) => fs::write(&key_file, data).unwrap(),
            None => fs::remove_file(&key_file).unwrap(),
        }
        assert!(entry.read(root).is_err());
        assert!(entry.write(root, "new").is_err());
        assert_eq!(before, fs::read(&record).unwrap());
        entry.delete(root).unwrap();
        assert!(!key_file.exists() && !record.exists());
    }
    entry.write(root, "recovered").unwrap();
    assert!(entry.read(root).unwrap().unwrap().as_str() == "recovered");
    entry.delete(root).unwrap();
}

#[test]
fn altered_records_and_swapping_both_files_cannot_cross_accounts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let a = fixture("alpha");
    let b = fixture("beta");
    a.write(root, "fixture-alpha").unwrap();
    b.write(root, "fixture-beta").unwrap();
    let record_a = record_path(root, &a);
    let (key_a, key_b) = (keys::stored(&a.id), keys::stored(&b.id));
    let record_b = record_path(root, &b);
    assert!(fs::read(&key_a).unwrap() != fs::read(&key_b).unwrap());
    let mut modified = fs::read(&record_a).unwrap();
    modified[NONCE_LEN] ^= 1;
    for data in [modified, vec![], vec![1; 11], vec![0; MAX_PASSWORD + 64]] {
        fs::write(&record_a, data).unwrap();
        assert!(a.read(root).is_err());
        assert!(a.write(root, "replacement").is_err());
    }
    fs::copy(&record_b, &record_a).unwrap();
    fs::copy(&key_b, &key_a).unwrap();
    assert!(a.read(root).is_err());
    a.delete(root).unwrap();
    assert!(b.read(root).unwrap().unwrap().as_str() == "fixture-beta");
    b.delete(root).unwrap();
}

#[test]
fn rejects_links_and_exposed_files_without_writing_through_them() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = fixture("links");
    let record = record_path(root, &entry);
    let target = root.join("elsewhere");
    fs::create_dir(&target).unwrap();
    symlink(&target, root.join("TideTTY")).unwrap();
    assert!(entry.write(root, "temporary").is_err());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert!(keys::load(&entry.id).unwrap().is_none());
    fs::remove_file(root.join("TideTTY")).unwrap();
    entry.write(root, "temporary").unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(entry.read(root).is_err());
    assert!(entry.write(root, "ignored").is_err());
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    let saved = target.join("original");
    fs::rename(&record, &saved).unwrap();
    symlink(&saved, &record).unwrap();
    assert!(entry.read(root).is_err());
    assert!(entry.write(root, "ignored").is_err());
    fs::remove_file(&record).unwrap();
    fs::rename(&saved, &record).unwrap();
    assert!(entry.read(root).unwrap().unwrap().as_str() == "temporary");
    entry.delete(root).unwrap();
    assert!(keys::load(&entry.id).unwrap().is_none());
}

#[test]
fn simultaneous_first_writes_publish_one_consistent_account() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = fixture("race");
    let start = Barrier::new(8);
    thread::scope(|scope| {
        for index in 0..8 {
            let (entry, start) = (&entry, &start);
            scope.spawn(move || {
                start.wait();
                entry.write(root, &format!("fixture-{index}")).unwrap();
                assert!(entry.read(root).unwrap().unwrap().starts_with("fixture-"));
            });
        }
    });
    assert_eq!(
        fs::read_dir(root.join("TideTTY").join(files::RECORDS))
            .unwrap()
            .count(),
        1
    );
    assert!(!root.join(files::KEYS).exists());
    assert!(keys::load(&entry.id).unwrap().is_some());
    assert!(entry.read(root).unwrap().unwrap().starts_with("fixture-"));
    entry.delete(root).unwrap();
}

#[test]
fn legacy_key_files_move_into_the_key_store_on_first_save() {
    use ring::aead::{Aad, AES_256_GCM, LessSafeKey, Nonce, UnboundKey};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = fixture("legacy-save");
    let legacy = [0x5a; keys::LEN];
    write_legacy_key(root, &entry, &legacy);

    // No record yet: saving adopts the migrated key and deletes the file copy.
    entry.write(root, "legacy secret").unwrap();
    assert!(!legacy_key_path(root, &entry).exists());
    let stored = keys::load(&entry.id).unwrap().unwrap();
    assert_eq!(stored.as_slice(), &legacy[..]);

    // The new record really is sealed under the migrated key.
    let mut sealed = fs::read(record_path(root, &entry)).unwrap();
    let (nonce, body) = sealed.split_at_mut(NONCE_LEN);
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &legacy).unwrap());
    let plain = key
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).unwrap(),
            Aad::from(entry.identity.as_bytes()),
            body,
        )
        .unwrap();
    assert_eq!(std::str::from_utf8(plain).unwrap(), "legacy secret");
    assert!(entry.read(root).unwrap().unwrap().as_str() == "legacy secret");
    entry.delete(root).unwrap();
    assert!(keys::load(&entry.id).unwrap().is_none());
}

#[test]
fn a_key_left_in_the_old_directory_is_migrated_on_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = fixture("legacy-read");
    entry.write(root, "old install secret").unwrap();

    // Simulate a pre-keychain installation: the key exists only as a file.
    let dir = root.join(files::KEYS);
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let legacy = legacy_key_path(root, &entry);
    fs::rename(keys::stored(&entry.id), &legacy).unwrap();
    assert!(keys::load(&entry.id).unwrap().is_none());

    assert!(entry.read(root).unwrap().unwrap().as_str() == "old install secret");
    assert!(!legacy.exists());
    assert!(keys::load(&entry.id).unwrap().is_some());
    entry.delete(root).unwrap();
}

#[test]
fn forgetting_clears_key_files_left_by_older_versions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = fixture("legacy-forget");
    write_legacy_key(root, &entry, &[0x11; keys::LEN]);
    // The data directory does not even exist: forgetting still clears the key.
    entry.delete(root).unwrap();
    assert!(!legacy_key_path(root, &entry).exists());
    assert!(keys::load(&entry.id).unwrap().is_none());
}

#[test]
fn saved_password_survives_a_fresh_process() {
    // The child only reads an isolated fixture under the parent's temporary cwd.
    let entry = fixture("restart");
    if std::env::var_os("TIDETTY_TEST_REOPEN").is_some() {
        assert!(entry.read(Path::new(".")).unwrap().unwrap().as_str() == "fresh process fixture");
        println!("fixture-reopened");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    entry.write(tmp.path(), "fresh process fixture").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "vault::tests::saved_password_survives_a_fresh_process",
            "--nocapture",
        ])
        .current_dir(tmp.path())
        .env("TIDETTY_TEST_REOPEN", "1")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("fixture-reopened"));
    entry.delete(tmp.path()).unwrap();
    assert!(keys::load(&entry.id).unwrap().is_none());
}
