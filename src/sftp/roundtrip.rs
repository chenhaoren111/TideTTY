//! Tiny SFTP v3 peer over a fragmented byte stream. Exercise the production
//! wire codec and disk staging together without touching an SSH account.
use super::{
    Error,
    transfer::{
        download, download_folder, download_promised_folder, preview, upload, upload_folder,
    },
    wire::Client,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

fn number(data: &mut &[u8]) -> u32 {
    u32::from_be_bytes(data.split_off(..4).unwrap().try_into().unwrap())
}

fn string<'a>(data: &mut &'a [u8]) -> &'a [u8] {
    let len = number(data) as usize;
    data.split_off(..len).unwrap()
}

fn push_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_be_bytes());
    out.extend(bytes);
}

fn status(out: &mut Vec<u8>, code: u32) {
    out[0] = 101;
    out.extend(code.to_be_bytes());
    out.extend([0; 8]); // two empty strings
}

async fn peer(mut io: DuplexStream) -> HashMap<String, Vec<u8>> {
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    let mut directories = HashSet::from([
        "/数据".to_owned(),
        "/数据/link-fixture".to_owned(),
        "/数据/invalid-fixture".to_owned(),
    ]);
    let mut browsing = None;
    let mut entries = Vec::<(String, u32)>::new();
    let mut open = None;
    assert_eq!(io.read_u32().await.unwrap(), 5);
    assert_eq!(io.read_u8().await.unwrap(), 1);
    assert_eq!(io.read_u32().await.unwrap(), 3);
    io.write_all(&[0, 0, 0, 5, 2, 0, 0, 0, 3]).await.unwrap();
    while let Ok(len) = io.read_u32().await {
        assert!(len <= 65536);
        let mut buf = vec![0; len as usize];
        io.read_exact(&mut buf).await.unwrap();
        let mut data = &buf[5..];
        let mut reply = vec![101];
        reply.extend_from_slice(&buf[1..5]); // request ID
        let path = std::str::from_utf8(string(&mut data)).unwrap();
        match buf[0] {
            7 => {
                // LSTAT
                if let Some(file) = files.get(path) {
                    reply[0] = 105;
                    reply.extend(5u32.to_be_bytes()); // size + permissions
                    reply.extend((file.len() as u64).to_be_bytes());
                    reply.extend(0o100600u32.to_be_bytes());
                } else if directories.contains(path) {
                    reply[0] = 105;
                    reply.extend(4u32.to_be_bytes());
                    reply.extend(0o040700u32.to_be_bytes());
                } else {
                    status(&mut reply, 2);
                }
            }
            11 => {
                // OPENDIR. Serve one name at a time to exercise paging.
                assert!(directories.contains(path));
                assert!(browsing.replace(path.to_owned()).is_none());
                entries.clear();
                for (name, mode) in directories
                    .iter()
                    .map(|x| (x, 0o040700))
                    .chain(files.keys().map(|x| (x, 0o100600)))
                {
                    if let Some((parent, child)) = name.rsplit_once('/')
                        && parent == path
                    {
                        entries.push((child.to_owned(), mode));
                    }
                }
                if path == "/数据/link-fixture" {
                    entries.push(("bad-link".into(), 0o120777));
                } else if path == "/数据/invalid-fixture" {
                    entries.push(("../escape".into(), 0o100600));
                }
                entries.push((".".into(), 0o040700));
                entries.push(("..".into(), 0o040700));
                reply[0] = 102;
                push_string(&mut reply, path.as_bytes());
            }
            12 => {
                assert_eq!(browsing.as_deref(), Some(path));
                if let Some((name, mode)) = entries.pop() {
                    reply[0] = 104;
                    reply.extend(1u32.to_be_bytes());
                    push_string(&mut reply, name.as_bytes());
                    push_string(&mut reply, b"");
                    reply.extend(4u32.to_be_bytes());
                    reply.extend(mode.to_be_bytes());
                } else {
                    status(&mut reply, 1);
                }
            }
            14 => {
                assert!(path.starts_with("/数据/.tidetty-"));
                assert!(directories.contains(path.rsplit_once('/').unwrap().0));
                assert_eq!(number(&mut data), 4);
                assert_eq!(number(&mut data), 0o700);
                assert!(directories.insert(path.to_owned()));
                status(&mut reply, 0);
            }
            15 => {
                assert!(path.starts_with("/数据/.tidetty-"));
                let prefix = format!("{path}/");
                assert!(
                    !directories
                        .iter()
                        .chain(files.keys())
                        .any(|name| name.starts_with(&prefix))
                );
                assert!(directories.remove(path));
                status(&mut reply, 0);
            }
            3 => {
                // OPEN: the path is our opaque handle
                assert!(open.replace(path.to_owned()).is_none());
                match number(&mut data) {
                    1 => {
                        assert_eq!(number(&mut data), 0);
                        assert!(files.contains_key(path));
                    }
                    0x2a => {
                        assert!(path.starts_with("/数据/.tidetty-"));
                        assert!(directories.contains(path.rsplit_once('/').unwrap().0));
                        assert_eq!(number(&mut data), 4);
                        assert_eq!(number(&mut data), 0o600);
                        assert!(files.insert(path.to_owned(), Vec::new()).is_none());
                    }
                    flags => panic!("unexpected open flags {flags}"),
                }
                reply[0] = 102;
                push_string(&mut reply, path.as_bytes());
            }
            5 | 6 => {
                // READ or WRITE
                assert_eq!(open.as_deref(), Some(path));
                let file = files.get_mut(path).unwrap();
                let offset =
                    u64::from_be_bytes(data.split_off(..8).unwrap().try_into().unwrap()) as usize;
                if buf[0] == 6 {
                    assert_eq!(offset, file.len());
                    file.extend_from_slice(string(&mut data));
                    status(&mut reply, 0);
                } else {
                    // Return short reads to force correct byte offsets.
                    let limit = number(&mut data).min(10_007) as usize;
                    if offset == file.len() {
                        status(&mut reply, 1);
                    } else {
                        reply[0] = 103;
                        push_string(&mut reply, &file[offset..file.len().min(offset + limit)]);
                    }
                }
            }
            4 => {
                // CLOSE
                if browsing.as_deref() == Some(path) {
                    assert!(open.is_none());
                    browsing = None;
                } else {
                    assert_eq!(open.take().as_deref(), Some(path));
                }
                status(&mut reply, 0);
            }
            13 | 18 => {
                // REMOVE or RENAME
                assert!(open.is_none());
                assert!(path.starts_with("/数据/.tidetty-"));
                if buf[0] == 13 {
                    files.remove(path).unwrap();
                } else {
                    assert!(path.ends_with(".part"));
                    let destination = std::str::from_utf8(string(&mut data)).unwrap();
                    assert!(!directories.contains(destination) && !files.contains_key(destination));
                    if directories.contains(path) {
                        let prefix = format!("{path}/");
                        for dir in directories.clone() {
                            if dir == path || dir.starts_with(&prefix) {
                                directories.remove(&dir);
                                assert!(directories.insert(dir.replacen(path, destination, 1)));
                            }
                        }
                        let old_paths: Vec<_> = files
                            .keys()
                            .filter(|p| p.starts_with(&prefix))
                            .cloned()
                            .collect();
                        for old in old_paths {
                            let file = files.remove(&old).unwrap();
                            assert!(
                                files
                                    .insert(old.replacen(path, destination, 1), file)
                                    .is_none()
                            );
                        }
                    } else {
                        let file = files.remove(path).unwrap();
                        assert!(files.insert(destination.to_owned(), file).is_none());
                    }
                }
                status(&mut reply, 0);
            }
            op => panic!("unexpected packet {op}"),
        }
        assert!(data.is_empty());
        io.write_u32(reply.len() as u32).await.unwrap();
        io.write_all(&reply).await.unwrap();
    }
    assert!(open.is_none() && browsing.is_none());
    assert!(
        !directories
            .iter()
            .chain(files.keys())
            .any(|p| p.contains(".tidetty-"))
    );
    files
}

#[tokio::test(flavor = "current_thread")]
async fn multipart_roundtrip_preserves_bytes_and_cleans_up_after_cancel_and_conflict() {
    let (stream, server) = tokio::io::duplex(509);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("local.bin");
    let dest = dir.path().join("download.bin");
    let remote = "/数据/对照 1.bin";
    let input: Vec<u8> = (0..100_019).map(|i| (i % 251) as u8).collect();
    let size = input.len() as u64;
    std::fs::write(&source, &input).unwrap();
    let test = async {
        let Ok(mut client) = Client::new(stream).await else {
            panic!("SFTP handshake failed")
        };
        let cancel = |done, _| {
            if done > 0 {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        };
        assert!(matches!(
            upload(&mut client, &source, remote, cancel).await,
            Err(Error::Cancelled)
        ));
        let mut sent = vec![];
        assert!(matches!(upload(&mut client,&source,remote,|n,total| {
            assert_eq!(total,Some(size));
            sent.push(n);
            Ok(())
        }).await,Ok(n) if n==size));
        assert!(sent.len() >= 4 && sent.windows(2).all(|v| v[0] <= v[1]));
        // Both a cancelled preview and a successful short-read preview must
        // close the handle, preserve the source and create no local file.
        assert!(matches!(
            preview(&mut client, remote, cancel).await,
            Err(Error::Cancelled)
        ));
        let mut received = 0;
        let data = preview(&mut client, remote, |n, total| {
            assert_eq!(total, Some(size));
            assert!(n >= received && n <= size);
            received = n;
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(received, size);
        assert_eq!(data, input);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        assert!(matches!(
            upload(&mut client, &source, remote, |_, _| Ok(())).await,
            Err(Error::Exists)
        ));
        assert!(matches!(
            download(&mut client, &dest, remote, cancel).await,
            Err(Error::Cancelled)
        ));
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        assert!(matches!(download(&mut client,&dest,remote,|_,_| Ok(())).await,Ok(n) if n==size));
        assert_eq!(std::fs::read(&dest).unwrap(), input);
        std::fs::write(&dest, b"preserve me").unwrap();
        assert!(matches!(
            download(&mut client, &dest, remote, |_, _| Ok(())).await,
            Err(Error::Exists)
        ));
        assert_eq!(std::fs::read(&dest).unwrap(), b"preserve me");
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    };
    let (files, ()) = tokio::join!(peer(server), test);
    assert_eq!(files.len(), 1);
    assert_eq!(files[remote], input);
}

#[tokio::test(flavor = "current_thread")]
async fn folder_roundtrip_preserves_tree_and_cleans_cancelled_and_conflicting_transfers() {
    let (stream, server) = tokio::io::duplex(509);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("上传");
    let dest = dir.path().join("下载");
    let remote = "/数据/目录 1";
    let contents = vec![0x9b; 88_888];
    fs::create_dir_all(source.join("子目录/空目录")).unwrap();
    fs::write(source.join("子目录/data.bin"), &contents).unwrap();
    fs::write(source.join(".hidden"), b"abc").unwrap();
    fs::write(source.join("empty"), b"").unwrap();
    let total = contents.len() as u64 + 3;
    let test = async {
        let mut client = Client::new(stream).await.unwrap();
        let cancel = |done, _| {
            if done > 3 {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        };
        assert!(matches!(
            upload_folder(&mut client, &source, remote, cancel).await,
            Err(Error::Cancelled)
        ));
        let mut sent = vec![];
        let n = upload_folder(&mut client, &source, remote, |done, size| {
            assert_eq!(size, None);
            sent.push(done);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(n, total);
        assert!(sent.windows(2).all(|p| p[1] >= p[0]));
        assert!(matches!(
            upload_folder(&mut client, &source, remote, |_, _| Ok(())).await,
            Err(Error::Exists)
        ));
        assert!(matches!(
            download_folder(&mut client, &dest, remote, cancel).await,
            Err(Error::Cancelled)
        ));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        // A Finder user may create an empty directory between choosing the
        // destination and the final rename. Even it must not be replaced.
        let conflict = download_folder(&mut client, &dest, remote, |done, _| {
            if done == total && !dest.exists() {
                fs::create_dir(&dest).unwrap();
            }
            Ok(())
        })
        .await;
        assert!(matches!(conflict, Err(Error::Exists)), "{conflict:?}");
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
        fs::remove_dir(&dest).unwrap();
        let mut received = vec![];
        let n = download_folder(&mut client, &dest, remote, |done, size| {
            assert_eq!(size, None);
            received.push(done);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(n, total);
        assert!(received.windows(2).all(|p| p[1] >= p[0]));
        assert_eq!(fs::read(dest.join("子目录/data.bin")).unwrap(), contents);
        assert!(dest.join("子目录/空目录").is_dir());
        assert_eq!(fs::read(dest.join(".hidden")).unwrap(), b"abc");
        assert_eq!(fs::read(dest.join("empty")).unwrap(), b"");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        let promised = dir.path().join("Finder 测试");
        assert!(matches!(
            download_promised_folder(&mut client, &promised, remote, cancel).await,
            Err(Error::Cancelled)
        ));
        assert!(!promised.exists());
        assert_eq!(
            download_promised_folder(&mut client, &promised, remote, |_, _| Ok(()))
                .await
                .unwrap(),
            total
        );
        assert_eq!(
            fs::read(promised.join("子目录/data.bin")).unwrap(),
            contents
        );
        assert!(promised.join("子目录/空目录").is_dir());
        assert!(matches!(
            download_promised_folder(&mut client, &promised, remote, |_, _| Ok(())).await,
            Err(Error::Exists)
        ));
    };
    let (files, ()) = tokio::join!(peer(server), test);
    assert_eq!(files.len(), 3);
    assert_eq!(files["/数据/目录 1/子目录/data.bin"], contents);
}

#[tokio::test(flavor = "current_thread")]
async fn directory_transfers_reject_links_and_unsafe_names_without_publishing_partial_trees() {
    let (stream, server) = tokio::io::duplex(509);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    std::os::unix::fs::symlink(dir.path(), source.join("loop")).unwrap();
    let test = async {
        let mut client = Client::new(stream).await.unwrap();
        assert!(
            matches!(upload_folder(&mut client,&source,"/数据/tree",|_,_| Ok(())).await,
            Err(Error::Message(e)) if e.contains("链接"))
        );
        assert!(
            upload_folder(&mut client, &source.join("loop"), "/数据/tree", |_, _| Ok(
                ()
            ))
            .await
            .is_err()
        );
        let dest = dir.path().join("dest");
        for remote in [
            "/数据/invalid-fixture",
            "/数据/link-fixture",
            "/数据/../foo",
        ] {
            assert!(
                download_folder(&mut client, &dest, remote, |_, _| Ok(()))
                    .await
                    .is_err()
            );
            assert!(!dest.exists());
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    };
    let (files, ()) = tokio::join!(peer(server), test);
    assert!(files.is_empty());
}
