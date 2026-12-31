//! Exercise the installed executable and real Git hooks in disposable repositories.
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const XTASK: &str = env!("CARGO_BIN_EXE_xtask");
const MARKER: &str = "synthetic-private-marker";
const SAMPLE: &str = "sample.txt";

struct Repo(TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Self(
            tempfile::Builder::new()
                .prefix("test repo ")
                .tempdir()
                .unwrap(),
        );
        repo.git(&["init", "-q", "--template="]);
        repo.git(&["config", "user.name", "Fixture"]);
        repo.git(&["config", "user.email", "fixture@users.noreply.github.com"]);
        repo
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .current_dir(self.0.path())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.0.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
    }

    fn git(&self, args: &[&str]) {
        let out = self.run("git", args);
        assert!(out.status.success(), "{out:?}");
    }

    fn check(&self, args: &[&str], code: i32) {
        let out = self.run(XTASK, args);
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        redacted(&out, MARKER);
    }

    fn write(&self, path: &str, data: &str) {
        fs::write(self.0.path().join(path), data).unwrap();
    }
}

fn redacted(out: &Output, value: &str) {
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains(value));
    }
}

#[test]
fn index_and_history_are_independent_of_worktree_edits() {
    let repo = Repo::new();
    let credential = format!("ghp_{}", "x".repeat(32));
    repo.write(SAMPLE, "ok");
    repo.git(&["add", SAMPLE]);
    repo.write(SAMPLE, &credential);
    repo.check(&["privacy"], 0);
    repo.git(&["commit", "-qm", "clean"]);
    repo.git(&["add", SAMPLE]);
    repo.write(SAMPLE, "ok");
    let out = repo.run(XTASK, &["privacy"]);
    assert_eq!(out.status.code(), Some(1));
    redacted(&out, &credential);
    repo.check(&["privacy", "--tree", "HEAD"], 0);
    repo.git(&["commit", "-qm", "synthetic fixture"]);
    repo.git(&["add", SAMPLE]);
    repo.check(&["privacy"], 0);
    repo.check(&["privacy", "--tree", "HEAD"], 1);
    repo.check(&["privacy", "--tree", "missing-commit"], 2);
}

#[test]
fn private_paths_messages_and_both_identities_are_checked() {
    let repo = Repo::new();
    repo.write(".git/tidetty-private-patterns", &MARKER.to_uppercase());
    repo.write("message", MARKER);
    repo.check(&["privacy", "--message", "message"], 1);
    repo.check(&["privacy", "--message", "missing"], 2);
    repo.write(MARKER, "ok");
    repo.git(&["add", MARKER]);
    repo.check(&["privacy"], 1);
    repo.git(&["rm", "-q", "--cached", MARKER]);
    repo.check(&["privacy"], 0);
    for key in ["author.email", "committer.email"] {
        let email = "fixture@example.org";
        repo.git(&["config", key, email]);
        let out = repo.run(XTASK, &["privacy"]);
        assert_eq!(out.status.code(), Some(1));
        redacted(&out, email);
        repo.git(&["config", "--unset", key]);
    }
}

#[test]
fn installed_hooks_guard_real_commits_and_temporary_indexes() {
    let repo = Repo::new();
    repo.write(".git/tidetty-private-patterns", MARKER);
    repo.check(&["install-hooks"], 0);
    repo.check(&["install-hooks"], 0);
    repo.write(SAMPLE, "ok");
    repo.git(&["add", SAMPLE]);
    repo.git(&["hook", "run", "pre-commit"]);
    repo.git(&["commit", "-qm", "initial"]);
    let head = || repo.run("git", &["rev-parse", "HEAD"]).stdout;
    let initial = head();
    repo.write(SAMPLE, MARKER);
    // Git passes a temporary GIT_INDEX_FILE to hooks for path-limited commits.
    for args in [
        &["commit", "-qm", "changed", "--", SAMPLE][..],
        &["commit", "--allow-empty", "-qm", MARKER],
    ] {
        let out = repo.run("git", args);
        assert!(!out.status.success());
        redacted(&out, MARKER);
        assert_eq!(head(), initial);
    }
    repo.write(SAMPLE, "updated");
    repo.git(&["commit", "-qam", "clean"]);
    assert_ne!(head(), initial);
}

#[cfg(unix)]
#[test]
fn install_preserves_existing_user_hooks() {
    use std::os::unix::fs::PermissionsExt;
    for dir in [".git/hooks", "custom"] {
        let repo = Repo::new();
        if dir == "custom" {
            repo.git(&["config", "core.hooksPath", dir]);
        }
        let hook = repo.0.path().join(dir).join("pre-commit");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "user hook").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let config = || {
            repo.run("git", &["config", "--get", "core.hooksPath"])
                .stdout
        };
        let before = config();
        assert!(!repo.run(XTASK, &["install-hooks"]).status.success());
        assert_eq!(before, config());
        assert_eq!(fs::read_to_string(hook).unwrap(), "user hook");
    }
}

#[test]
fn subdirectory_checks_cover_the_whole_repository() {
    let repo = Repo::new();
    repo.write("fixture.key\n", "fixture");
    repo.git(&["add", "--all"]);
    repo.git(&["commit", "-qm", "test only"]);
    let subdir = repo.0.path().join("nested");
    fs::create_dir(&subdir).unwrap();
    for args in [vec!["privacy"], vec!["privacy", "--tree", "HEAD"]] {
        let out = Command::new(XTASK)
            .args(args)
            .current_dir(&subdir)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", repo.0.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        redacted(&out, "fixture.key");
    }
}

#[test]
fn installed_hooks_move_with_the_repository() {
    let repo = Repo::new();
    repo.check(&["install-hooks"], 0);
    let moved = Repo(tempfile::tempdir().unwrap());
    fs::rename(repo.0.path().join(".git"), moved.0.path().join(".git")).unwrap();
    moved.git(&["hook", "run", "pre-commit"]);
    moved.write("fixture.key", "test");
    moved.git(&["add", "--all"]);
    assert!(
        !moved
            .run("git", &["commit", "-qm", "blocked"])
            .status
            .success()
    );
    moved.check(&["install-hooks"], 0);
}
