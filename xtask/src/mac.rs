//! Build and package the native app in private directories on the output volume.
use crate::{output, run};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::{CString, OsString},
    fs::{self, File, Permissions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::{Builder, TempDir};

const APP: &str = "TideTTY.app";
const PLIST: &str = "packaging/Info.plist";
const BIN: &str = "Contents/MacOS/tidetty";

fn directory(path: &Path) -> Result<PathBuf> {
    let path: PathBuf = path.components().collect();
    ensure!(!path.is_symlink(), "输出目录不能是符号链接");
    fs::create_dir_all(&path)?;
    Ok(path.canonicalize()?)
}

fn lock(dir: &Path) -> Result<File> {
    let file = File::open(dir)?;
    file.try_lock()
        .context("无法锁定输出目录，请确认没有其他构建正在运行")?;
    Ok(file)
}

fn staging(out: &Path, prefix: &str) -> Result<TempDir> {
    Ok(Builder::new()
        .prefix(prefix)
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(out)?)
}

fn env_path(name: &str, fallback: &str) -> PathBuf {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(fallback), PathBuf::from)
}

fn prepare() -> Result<(PathBuf, File)> {
    ensure!(
        cfg!(target_arch = "aarch64"),
        "请在 Apple Silicon Mac 的原生终端中构建 TideTTY"
    );
    let out = directory(&env_path("TIDETTY_DIST_DIR", "dist"))?;
    let guard = lock(&out)?;
    Ok((out, guard))
}

pub(crate) fn build() -> Result<()> {
    let (out, _lock) = prepare()?;
    build_at(&out)
}

// Keep existing compiler options. Cargo's encoded form handles spaces in
// project paths without quoting, shell expansion or a second round of parsing.
fn release_flags() -> Result<OsString> {
    let mut flags = match env::var_os("CARGO_ENCODED_RUSTFLAGS").filter(|s| !s.is_empty()) {
        Some(encoded) => encoded,
        None => env::var("RUSTFLAGS")
            .unwrap_or_default()
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join("\x1f")
            .into(),
    };
    let home = env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .context("找不到主目录")?;
    for (path, to) in [
        (PathBuf::from(home), "/build"),
        (env::current_dir()?, "/src/tidetty"),
    ] {
        ensure!(
            !path.as_os_str().as_bytes().contains(&0x1f),
            "无法重映射构建路径"
        );
        if !flags.is_empty() {
            flags.push("\x1f");
        }
        flags.push("--remap-path-prefix=");
        flags.push(path);
        flags.push("=");
        flags.push(to);
    }
    Ok(flags)
}

fn install(source: &Path, dest: &Path, mode: u32) -> Result<()> {
    // Copy just the data fork, never the developer's extended attributes.
    let mut file = File::create_new(dest)?;
    io::copy(&mut File::open(source)?, &mut file)?;
    file.set_permissions(Permissions::from_mode(mode))?;
    Ok(())
}

fn build_at(out: &Path) -> Result<()> {
    run(Command::new("/usr/bin/plutil").args(["-lint", PLIST]))?;
    if !Path::new("Cargo.lock").try_exists()? {
        run(Command::new("cargo").arg("generate-lockfile"))?;
    }
    let target = env_path("CARGO_TARGET_DIR", "target");
    let cargo = |action: &str| {
        let mut command = Command::new("cargo");
        command
            .args([action, "--locked", "--target-dir"])
            .arg(&target);
        command
    };
    run(cargo("test").args(["--features", "ui-tests"]))?;
    run(cargo("build")
        .args(["--release", "--bin", "tidetty"])
        .env("CARGO_ENCODED_RUSTFLAGS", release_flags()?))?;

    let stage = staging(out, ".packaging.")?;
    let bundle = stage.path().join(APP);
    let contents = bundle.join("Contents");
    let info = contents.join("Info.plist");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir(contents.join("Resources"))?;
    install(&target.join("release/tidetty"), &bundle.join(BIN), 0o755)?;
    install(Path::new(PLIST), &info, 0o644)?;
    let icon = Path::new("packaging/TideTTY.icns");
    if icon.try_exists()? {
        install(icon, &contents.join("Resources/TideTTY.icns"), 0o644)?;
        run(Command::new("/usr/bin/plutil")
            .args(["-insert", "CFBundleIconFile", "-string", "TideTTY.icns"])
            .arg(&info))?;
    }
    run(Command::new("/usr/bin/plutil").arg("-lint").arg(&info))?;
    run(Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-", "--timestamp=none"])
        .arg(&bundle))?;
    verify(&bundle)?;

    let dest = out.join(APP);
    let archive = if dest.is_symlink() || dest.try_exists()? {
        let version = verify(&dest).context("无法确认原应用的身份和签名，已保留原文件")?;
        let archives = directory(&out.join("Archives"))?;
        let suffix = stage
            .path()
            .extension()
            .and_then(|s| s.to_str())
            .context("无效的暂存目录")?;
        let archive = archives.join(format!("TideTTY-{version}-{suffix}.zip"));
        let backup = stage.path().join("backup.zip");
        run(Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&dest)
            .arg(&backup))?;
        run(Command::new("/usr/bin/unzip").arg("-tq").arg(&backup))?;
        fs::hard_link(backup, &archive).context("无法安全归档旧版本")?;
        Some(archive)
    } else {
        None
    };

    publish(&bundle, &dest, archive.is_some())?;
    println!("已构建本机预览版 {}", dest.display());
    if let Some(archive) = archive {
        println!("上一版已归档至 {}", archive.display());
    }
    Ok(())
}

fn publish(bundle: &Path, dest: &Path, replace: bool) -> Result<()> {
    let src = CString::new(bundle.as_os_str().as_bytes())?;
    let dst = CString::new(dest.as_os_str().as_bytes())?;
    let flags = if replace {
        libc::RENAME_SWAP
    } else {
        libc::RENAME_EXCL
    };
    // SAFETY: both C strings live through the syscall. On failure neither
    // path changes. After a swap, TempDir owns the previous bundle.
    if unsafe { libc::renamex_np(src.as_ptr(), dst.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error()).context("无法原子更新应用，已保留原文件");
    }
    Ok(())
}

fn check_tree(dir: &Path) -> Result<()> {
    ensure!(dir.symlink_metadata()?.is_dir(), "应用目录无效");
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            check_tree(&entry.path())?;
        } else {
            ensure!(kind.is_file(), "应用内包含符号链接或特殊文件");
        }
    }
    Ok(())
}

fn plist(path: &Path, key: &str) -> Result<String> {
    output(
        Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw"])
            .arg(path),
    )
}

fn verify(app: &Path) -> Result<String> {
    check_tree(app)?;
    let info = app.join("Contents/Info.plist");
    let bin = app.join(BIN);
    ensure!(
        info.is_file()
            && bin.is_file()
            && bin.metadata()?.permissions().mode() & 0o111 != 0
            && plist(&info, "CFBundleIdentifier")? == "dev.tidetty.TideTTY"
            && plist(&info, "CFBundleExecutable")? == "tidetty",
        "无效的 TideTTY 应用"
    );
    let version = plist(&info, "CFBundleShortVersionString")?;
    ensure!(
        version.split('.').count() == 3
            && version
                .split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
        "无效的应用版本号"
    );
    run(Command::new("/usr/bin/lipo")
        .arg(&bin)
        .args(["-verify_arch", "arm64"]))?;
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(app))?;
    Ok(version)
}

fn sha256(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn package(no_build: bool) -> Result<()> {
    let (out, _lock) = prepare()?;
    if !no_build {
        build_at(&out)?;
    }
    let app = out.join(APP);
    let version = verify(&app)?;
    ensure!(
        version == plist(Path::new(PLIST), "CFBundleShortVersionString")?,
        "应用版本号不匹配，请先重新构建"
    );
    let name = format!("TideTTY-{version}-macos-arm64.dmg");
    let stage = staging(&out, ".dmg.")?;
    let volume = stage.path().join("volume");
    let bundle = volume.join(APP);
    let raw = stage.path().join("raw.dmg");
    let image = stage.path().join(&name);
    fs::create_dir(&volume)?;
    run(Command::new("/usr/bin/ditto")
        .args(["--norsrc", "--noextattr", "--noacl"])
        .arg(&app)
        .arg(&bundle))?;
    ensure!(verify(&bundle)? == version, "复制后的应用版本不匹配");
    symlink("/Applications", volume.join("Applications"))?;
    run(Command::new("/usr/bin/hdiutil")
        .args(["makehybrid", "-hfs", "-hfs-volume-name", "TideTTY", "-o"])
        .arg(&raw)
        .arg(&volume))?;
    run(Command::new("/usr/bin/hdiutil")
        .args(["convert", "-format", "UDZO", "-o"])
        .arg(&image)
        .arg(&raw))?;
    run(Command::new("/usr/bin/hdiutil").arg("verify").arg(&image))?;

    let final_image = out.join(&name);
    let checksum = format!("{}.sha256", name);
    let staged_sum = stage.path().join(&checksum);
    let final_sum = out.join(&checksum);
    let line = format!("{}  {name}\n", sha256(&image)?);
    fs::write(&staged_sum, &line)?;
    for path in [&final_image, &final_sum] {
        ensure!(
            !path.is_symlink() && (!path.try_exists()? || path.is_file()),
            "安装包目标路径无效"
        );
    }
    fs::rename(image, &final_image)?;
    fs::rename(staged_sum, &final_sum)?;
    ensure!(
        fs::read_to_string(&final_sum)? == format!("{}  {name}\n", sha256(&final_image)?),
        "安装镜像校验失败"
    );
    println!("{line}安装镜像 {}", final_image.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_held_for_entire_publication() -> Result<()> {
        let d = tempfile::tempdir()?;
        let guard = lock(d.path())?;
        assert!(lock(d.path()).is_err());
        drop(guard);
        lock(d.path())?;
        Ok(())
    }

    #[test]
    fn aliases_cannot_redirect_package_or_archive_writes() -> Result<()> {
        let d = tempfile::tempdir()?;
        let link = d.path().join("Archives");
        symlink(d.path(), &link)?;
        assert!(directory(&link.join("")).is_err());
        assert!(check_tree(&link).is_err());
        assert!(check_tree(d.path()).is_err());
        Ok(())
    }

    #[test]
    fn publication_is_exclusive_or_exchanges_both_directories() -> Result<()> {
        let out = tempfile::tempdir()?;
        let dest = out.path().join(APP);
        let stage = staging(out.path(), ".packaging.")?;
        assert_eq!(stage.path().metadata()?.permissions().mode() & 0o077, 0);
        let bundle = stage.path().join(APP);
        fs::create_dir(&bundle)?;
        fs::write(bundle.join("version"), "old")?;
        publish(&bundle, &dest, false)?;
        fs::create_dir(&bundle)?;
        fs::write(bundle.join("version"), "new")?;
        assert!(publish(&bundle, &dest, false).is_err());
        assert_eq!(fs::read(dest.join("version"))?, b"old");
        publish(&bundle, &dest, true)?;
        assert_eq!(fs::read(bundle.join("version"))?, b"old");
        assert_eq!(fs::read(dest.join("version"))?, b"new");
        Ok(())
    }

    #[test]
    fn checksum_matches_standard_test_vector() -> Result<()> {
        let out = tempfile::tempdir()?;
        let path = out.path().join("test.dmg");
        fs::write(&path, b"abc")?;
        assert_eq!(
            sha256(&path)?,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        Ok(())
    }
}
