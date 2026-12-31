//! TideTTY development tasks. Never linked into the SSH client.
use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    ffi::{OsStr, OsString},
    path::Path,
    process::{Command, ExitCode},
};

mod hooks;
#[cfg(target_os = "macos")]
mod mac;
mod privacy;

const HELP: &str = "在 TideTTY 仓库根目录运行
  cargo xtask test [输出目录] [--motion] [--glow]   运行离线测试并生成预览
  cargo xtask privacy [--tree REV | --message FILE] 检查 Git 暂存区或历史
  cargo xtask install-hooks                          安装或更新本地提交检查
  cargo xtask build                                  测试并生成 Mac 应用
  cargo xtask package [--no-build]                    生成安装镜像与校验文件";

fn main() -> ExitCode {
    let mut args = env::args_os();
    let exe = args.next().unwrap_or_default();
    let name = Path::new(&exe).file_name().and_then(OsStr::to_str);
    let args: Vec<_> = args.collect();
    // Git invokes the same native binary by two different names. Never
    // reinterpret a commit message filename as an xtask subcommand.
    let result = match name {
        Some("pre-commit") if args.is_empty() => return audit(None, None),
        Some("commit-msg") if args.len() == 1 => return audit(None, Some(Path::new(&args[0]))),
        Some("pre-commit" | "commit-msg") => Err(anyhow::anyhow!("Git 钩子参数异常，已阻止提交。")),
        _ => dispatch(&args),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::from(2)
        }
    }
}

fn audit(tree: Option<&OsStr>, message: Option<&Path>) -> ExitCode {
    match privacy::check(tree, message) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        // A path or Git error may itself contain sensitive information.
        Err(_) => {
            eprintln!("Git 隐私检查未能完成，已阻止提交。请检查仓库、版本、文件和读取权限。");
            ExitCode::from(2)
        }
    }
}

fn dispatch(args: &[OsString]) -> Result<ExitCode> {
    match args.split_first().map(|(name, rest)| (name.to_str(), rest)) {
        None | Some((Some("help" | "--help" | "-h"), [])) => println!("{HELP}"),
        Some((Some("install-hooks"), [])) => hooks::install()?,
        Some((Some("privacy"), [])) => return Ok(audit(None, None)),
        Some((Some("privacy"), [flag, value])) if flag == "--tree" => {
            return Ok(audit(Some(value), None));
        }
        Some((Some("privacy"), [flag, value])) if flag == "--message" => {
            return Ok(audit(None, Some(Path::new(value))));
        }
        Some((Some("test"), options)) => test(options)?,
        #[cfg(target_os = "macos")]
        Some((Some("build"), [])) => mac::build()?,
        #[cfg(target_os = "macos")]
        Some((Some("package"), [])) => mac::package(false)?,
        #[cfg(target_os = "macos")]
        Some((Some("package"), [flag])) if flag == "--no-build" => mac::package(true)?,
        #[cfg(not(target_os = "macos"))]
        Some((Some("build" | "package"), _)) => bail!("构建应用与镜像需要 macOS"),
        _ => bail!("不支持的命令或参数。\n{HELP}"),
    }
    Ok(ExitCode::SUCCESS)
}

fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("无法启动 {:?}", cmd.get_program()))?;
    ensure!(
        status.success(),
        "{:?} 执行失败 ({status})",
        cmd.get_program()
    );
    Ok(())
}

fn output(cmd: &mut Command) -> Result<String> {
    let result = cmd
        .output()
        .with_context(|| format!("无法启动 {:?}", cmd.get_program()))?;
    ensure!(
        result.status.success(),
        "{:?} 执行失败 ({})",
        cmd.get_program(),
        result.status
    );
    let text = String::from_utf8(result.stdout)?;
    Ok(text.trim_end_matches('\n').to_owned())
}

fn test(options: &[OsString]) -> Result<()> {
    let mut dir = None;
    let mut flags = Vec::new();
    for arg in options {
        match arg.to_str() {
            Some("--motion" | "--glow") => flags.push(arg),
            Some(value) if !value.is_empty() && !value.starts_with('-') && dir.is_none() => {
                dir = Some(value)
            }
            _ => bail!("预览参数无效。\n{HELP}"),
        }
    }
    run(Command::new("cargo").args([
        "test",
        "--offline",
        "--locked",
        "--manifest-path",
        "xtask/Cargo.toml",
    ]))?;
    let temp = tempfile::tempdir()?;
    let tests = temp.path().join("tests");
    let render = temp.path().join("preview");
    let rustc = || {
        let mut c = Command::new("rustc");
        c.args(["--edition", "2024", "tools/preview.rs"]);
        c
    };
    run(rustc().args(["--test", "-o"]).arg(&tests))?;
    run(&mut Command::new(tests))?;
    run(rustc().arg("-o").arg(&render))?;
    run(Command::new(render)
        .arg(dir.unwrap_or("target/preview"))
        .args(flags))
}
