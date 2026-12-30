//! Optional macOS interoperability check. Use the local SFTP peer's stdin and
//! stdout only, with no SSH login, network listener, or user files.
use super::{
    Error, images,
    transfer::{
        download, download_folder, download_promised, download_promised_folder, preview, upload,
        upload_folder,
    },
    wire::Client,
};
use std::{
    fs,
    os::{fd::OwnedFd, unix::fs::PermissionsExt, unix::net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
};

// Reap the fixture even if a test assertion fails or the wire times out.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(directory: &Path) -> (Server, tokio::net::UnixStream) {
    let (client, server) = UnixStream::pair().unwrap();
    client.set_nonblocking(true).unwrap();
    let child = Command::new("/usr/libexec/sftp-server")
        .env_clear()
        .current_dir(directory)
        .arg("-d")
        .arg(directory)
        .stdin(Stdio::from(OwnedFd::from(server.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(server)))
        .spawn()
        .expect("requires the local macOS sftp-server fixture");
    (
        Server(child),
        tokio::net::UnixStream::from_std(client).unwrap(),
    )
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "uses the local macOS sftp-server executable over stdio"]
async fn local_sftp_roundtrip() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let remote = root.join("server");
    fs::create_dir(&remote).unwrap();
    let (_server, socket) = start(&remote);
    let mut client = Client::new(socket).await.unwrap();
    assert_eq!(Path::new(&client.realpath(".").await.unwrap()), remote);

    let progress = |_, _| Ok(());
    let payload: Vec<u8> = (0..100_019).map(|i| (i % 251) as u8).collect();
    let source = root.join("source");
    let nested = source.join("子目录/inner");
    fs::create_dir_all(nested.join("empty")).unwrap();
    fs::write(source.join(".hidden"), b"dot").unwrap();
    fs::write(nested.join("zero"), b"").unwrap();
    let file = nested.join("sample 1.bin");
    fs::write(&file, &payload).unwrap();

    let single = remote.join("single.bin");
    let name = single.to_str().unwrap();
    let copy = root.join("download.bin");
    let bytes = payload.len() as u64;
    assert_eq!(
        upload(&mut client, &file, name, progress).await.unwrap(),
        bytes
    );
    assert_eq!(
        download(&mut client, &copy, name, progress).await.unwrap(),
        bytes
    );
    assert_eq!(fs::read(&copy).unwrap(), payload);
    fs::write(&copy, b"keep").unwrap();
    assert!(matches!(
        upload(&mut client, &copy, name, progress).await,
        Err(Error::Exists)
    ));
    assert!(matches!(
        download(&mut client, &copy, name, progress).await,
        Err(Error::Exists)
    ));
    assert_eq!(fs::read(&copy).unwrap(), b"keep");
    assert_eq!(fs::read(&single).unwrap(), payload);

    // A file promise is fulfilled by writing the exact URL, without
    // publishing a temporary sibling via an exclusive rename or hard link.
    let promised = root.join("promised output.bin");
    let interrupted = download_promised(&mut client, &promised, name, |n, _| {
        if n > 0 {
            assert!(promised.exists());
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    })
    .await;
    assert!(matches!(interrupted, Err(Error::Cancelled)));
    assert!(!promised.exists());
    let count = download_promised(&mut client, &promised, name, progress)
        .await
        .unwrap();
    assert_eq!(count, bytes);
    assert_eq!(fs::read(&promised).unwrap(), payload);
    assert!(matches!(
        download_promised(&mut client, &promised, name, progress).await,
        Err(Error::Exists)
    ));
    assert_eq!(fs::read(&promised).unwrap(), payload);

    let tree = remote.join("project files");
    let name = tree.to_str().unwrap();
    let copy = root.join("downloaded folder");
    // Interrupt a multi-chunk file, then retry the very same destination.
    let cancel = |n, _| {
        if n >= 32 * 1024 {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        upload_folder(&mut client, &source, name, cancel).await,
        Err(Error::Cancelled)
    ));
    assert_eq!(remote.read_dir().unwrap().count(), 1);
    assert_eq!(
        upload_folder(&mut client, &source, name, progress)
            .await
            .unwrap(),
        bytes + 3
    );
    // A terminal link to a directory lists it directly; an existing file
    // locates the entry inside its canonical parent, without downloading it.
    use super::{Update, read_target};
    let folder = tree.join("子目录/inner");
    let file = folder.join("sample 1.bin");
    let path = file.to_str().unwrap();
    assert!(matches!(
        read_target(&mut client, name, true, || false).await.unwrap(),
        Update::Directory { path, .. } if path == name
    ));
    assert!(
        read_target(&mut client, path, false, || false)
            .await
            .is_err()
    );
    assert!(matches!(
        read_target(&mut client, path, true, || false).await.unwrap(),
        Update::Located {path, entries, name}
        if Path::new(&path) == folder && name == "sample 1.bin" && entries.iter().any(|e| e.name==name)
    ));
    assert!(
        read_target(&mut client, "missing", true, || false)
            .await
            .is_err()
    );
    assert!(client.is_ready());
    let before = root.read_dir().unwrap().count();
    assert!(matches!(
        download_folder(&mut client, &copy, name, cancel).await,
        Err(Error::Cancelled)
    ));
    assert_eq!(root.read_dir().unwrap().count(), before);
    assert_eq!(
        download_folder(&mut client, &copy, name, progress)
            .await
            .unwrap(),
        bytes + 3
    );
    for dir in [&tree, &copy] {
        assert_eq!(fs::read(dir.join(".hidden")).unwrap(), b"dot");
        let inner = dir.join("子目录/inner");
        assert_eq!(fs::read(inner.join("sample 1.bin")).unwrap(), payload);
        assert!(fs::read(inner.join("zero")).unwrap().is_empty());
        assert_eq!(inner.join("empty").read_dir().unwrap().count(), 0);
    }
    let promised_tree = root.join("incoming folder");
    assert!(matches!(
        download_promised_folder(&mut client, &promised_tree, name, cancel).await,
        Err(Error::Cancelled)
    ));
    assert!(!promised_tree.exists());
    assert_eq!(
        download_promised_folder(&mut client, &promised_tree, name, progress)
            .await
            .unwrap(),
        bytes + 3
    );
    assert_eq!(
        fs::read(promised_tree.join("子目录/inner/sample 1.bin")).unwrap(),
        payload
    );
    assert!(promised_tree.join("子目录/inner/empty").is_dir());
    assert_eq!(fs::read(promised_tree.join(".hidden")).unwrap(), b"dot");
    assert!(matches!(
        download_promised_folder(&mut client, &promised_tree, name, progress).await,
        Err(Error::Exists)
    ));
    // Simulate the user adding a new, unrelated file to a visible folder
    // while a Finder transfer is in progress. Rollback must preserve it.
    let shared = root.join("partial");
    let stop = |n, _| {
        if n >= 32768 {
            fs::write(shared.join("keep"), b"keep").unwrap();
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        download_promised_folder(&mut client, &shared, name, stop).await,
        Err(Error::Cancelled)
    ));
    assert_eq!(shared.read_dir().unwrap().count(), 1);
    assert_eq!(fs::read(shared.join("keep")).unwrap(), b"keep");
    fs::write(copy.join(".hidden"), b"keep").unwrap();
    assert!(matches!(
        upload_folder(&mut client, &copy, name, progress).await,
        Err(Error::Exists)
    ));
    assert!(matches!(
        download_folder(&mut client, &copy, name, progress).await,
        Err(Error::Exists)
    ));
    assert_eq!(fs::read(tree.join(".hidden")).unwrap(), b"dot");
    assert_eq!(fs::read(copy.join(".hidden")).unwrap(), b"keep");

    // A generated 1×1 grayscale PNG. Never read the machine's clipboard.
    let png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 0,
        0, 0, 0, 58, 126, 155, 85, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156, 99, 248, 15, 0, 1, 1, 1,
        0, 177, 56, 246, 20, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let png = images::encode(png).unwrap();
    let mut pending = images::Pending::default();
    let path = images::upload(&mut client, &mut pending, png.clone(), progress)
        .await
        .unwrap();
    let image = Path::new(&path);
    assert_eq!(image.parent(), Some(remote.as_path()));
    assert!(
        image
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with('.')
    );
    assert!(path.ends_with(".png"));
    assert_eq!(fs::read(image).unwrap(), png);
    let relative = format!("./{}", image.file_name().unwrap().to_str().unwrap());
    assert_eq!(
        preview(&mut client, &relative, progress).await.unwrap(),
        png
    );
    let read_back = preview(&mut client, &path, progress).await.unwrap();
    assert_eq!(read_back, png);
    let image_frame = crate::preview_render::render(&read_back, 0, 80).unwrap();
    assert_eq!((image_frame.width, image_frame.height), (1, 1));
    let doc = remote.join("图 1.pdf");
    fs::write(&doc, crate::preview_render::tests::pdf()).unwrap();
    let bytes = preview(&mut client, "./图 1.pdf", progress).await.unwrap();
    let rotated = crate::preview_render::render(&bytes, 1, 100).unwrap();
    assert_eq!((rotated.width, rotated.height, rotated.pages), (60, 100, 2));
    fs::remove_file(doc).unwrap();
    assert!(preview(&mut client, "./../source", progress).await.is_err());
    assert!(client.is_ready());
    assert_eq!(
        fs::metadata(image).unwrap().permissions().mode() & 0o777,
        0o600
    );

    pending.purge(&mut client, false).await.unwrap();
    assert!(image.exists());
    pending.purge(&mut client, true).await.unwrap();
    assert!(!image.exists());
    let n = remote.read_dir().unwrap().count();
    assert!(matches!(
        images::upload(&mut client, &mut pending, png, |bytes, _| {
            if bytes == 0 {
                Ok(())
            } else {
                Err(Error::Cancelled)
            }
        })
        .await,
        Err(Error::Cancelled)
    ));
    assert_eq!(remote.read_dir().unwrap().count(), n);
}
