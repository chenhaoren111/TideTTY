//! Keep native hooks in Git's own metadata. Relative links survive a move,
//! worktrees share the same binary, and cargo clean never removes the guard.
use crate::{output, run};
use anyhow::{Result, ensure};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

const NAMES: [&str; 2] = ["pre-commit", "commit-msg"];
const EXE: &str = "tidetty-privacy";

fn git_path(args: &[&str]) -> Result<PathBuf> {
    let path = output(
        Command::new("git")
            .args(["rev-parse", "--path-format=absolute"])
            .args(args),
    )?;
    ensure!(Path::new(&path).is_absolute(), "无法确定 Git 路径");
    Ok(path.into())
}

// Only retire the previous project setting and the two known hook blobs.
// Never silently disable unrelated hooks or overwrite a user's changes.
fn check_legacy(active: &Path) -> Result<()> {
    ensure!(
        active == git_path(&["--show-toplevel"])?.join(".githooks")
            && !active.is_symlink()
            && output(Command::new("git").args([
                "config",
                "--show-scope",
                "--get-all",
                "core.hooksPath"
            ]))? == "local\t.githooks",
        "已配置其他 Git 钩子目录，保留原配置"
    );
    if !active.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(active)? {
        let entry = entry?;
        let expected = match entry.file_name().to_str() {
            Some("pre-commit") => "ad2b9323c4124b149638fa90f5973a0eb35c705e",
            Some("commit-msg") => "d817c982a5b588fe0a5d2c9f8cd64cd989582f18",
            Some(".DS_Store") => continue,
            _ => anyhow::bail!("发现自定义 Git 钩子，保留原配置"),
        };
        ensure!(
            entry.file_type()?.is_file()
                && output(
                    Command::new("git")
                        .args(["hash-object", "--no-filters", "--"])
                        .arg(entry.path())
                )? == expected,
            "发现自定义 Git 钩子，保留原配置"
        );
    }
    Ok(())
}

pub(crate) fn install() -> Result<()> {
    let active = git_path(&["--git-path", "hooks"])?;
    let dest = git_path(&["--git-common-dir"])?.join("hooks");
    let migrate = active != dest;
    if migrate {
        check_legacy(&active)?;
    }
    ensure!(!dest.is_symlink(), "钩子目录为符号链接，保留原配置");
    fs::create_dir_all(&dest)?;
    let exe = dest.join(EXE);
    let installed = exe.try_exists()?;
    ensure!(
        !exe.is_symlink() && (!installed || exe.is_file()),
        "本地钩子程序路径无效"
    );
    for entry in fs::read_dir(&dest)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().unwrap_or_default();
        if NAMES.contains(&name) {
            ensure!(
                installed && fs::read_link(entry.path()).is_ok_and(|p| p == Path::new(EXE)),
                "发现自定义 Git 钩子，保留原文件"
            );
        } else if migrate && !name.ends_with(".sample") && name != EXE && name != ".DS_Store" {
            anyhow::bail!("默认目录存在其他钩子，保留原配置");
        }
    }
    // Prepare the replacement first. Updating the executable atomically
    // switches both hooks and never requires a compiler during a commit.
    let stage = tempfile::tempdir_in(&dest)?;
    let new_binary = stage.path().join(EXE);
    fs::copy(std::env::current_exe()?, &new_binary)?;
    fs::set_permissions(&new_binary, fs::Permissions::from_mode(0o700))?;
    if installed {
        ensure!(
            NAMES.iter().any(|n| dest.join(n).is_symlink()),
            "已存在同名文件，未覆盖"
        );
        fs::rename(&new_binary, &exe)?;
    } else {
        fs::hard_link(&new_binary, &exe)?;
    }
    for name in NAMES {
        let hook = dest.join(name);
        if !hook.is_symlink() {
            symlink(EXE, hook)?;
        }
    }
    if migrate {
        run(Command::new("git").args([
            "config",
            "--local",
            "--unset",
            "core.hooksPath",
            r"^\.githooks$",
        ]))?;
    }
    ensure!(
        git_path(&["--git-path", "hooks"])? == dest,
        "本地 Git 钩子配置未生效"
    );
    println!("已安装 TideTTY 的 pre-commit 和 commit-msg 隐私检查");
    Ok(())
}
