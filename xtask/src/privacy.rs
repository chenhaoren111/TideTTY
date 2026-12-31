//! Audit Git blobs directly, including partially staged files and non-UTF-8 names.
//! Diagnostics must never print matched contents, identities or sensitive paths.
use aho_corasick::AhoCorasick;
use anyhow::{Context, Result, ensure};
use regex::bytes::{Regex, RegexBuilder};
use std::{
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Write},
    net::Ipv4Addr,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::{Command, Stdio},
    str,
};

struct Rules {
    noreply: Regex,
    private_path: Regex,
    key: Regex,
    home: Regex,
    secret: Regex,
    email: Regex,
    ip: Regex,
    denied: AhoCorasick,
    binary_denied: AhoCorasick,
}

impl Rules {
    fn new(words: &[u8]) -> Result<Self> {
        // Byte patterns preserve ASCII word boundaries even next to malformed UTF-8.
        let re = |s: &str| RegexBuilder::new(s).unicode(false).build();
        let literals = |min: usize| {
            AhoCorasick::builder().ascii_case_insensitive(true).build(
                words
                    .split(|c| matches!(c, b'\n' | b'\r'))
                    .filter(|w| w.len() >= min),
            )
        };
        Ok(Self {
            noreply: re(r"(?i)\A[a-z0-9+-]+@users\.noreply\.github\.com\z")?,
            private_path: re(concat!(
                r"(?i)(^|/)(\.ssh|passwords-v\d+|[^/]*\.keys-v\d+)(/|$)|",
                r"(^|/)(\.env(\.[\s\S]*)?|\.netrc|\.git-credentials|authorized_keys|known_hosts|",
                r"id_(?:ed25519|ecdsa|rsa|dsa)(?:_sk)?|tidetty-private-patterns)$|",
                r"\.(?:sqlite\d*|db)(?:-wal|-shm|-journal)?$|\.(?:pem|ppk|key|pub|p12|pfx)$",
            ))?,
            key: re(concat!(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----|ssh-(?:rsa|ed25519) AAAA[\w+/]{24,}|",
                r"gh[pousr]_[a-zA-Z0-9]{24,}|github_pat_\w{40,}|(?:AKIA|ASIA)[A-Z0-9]{16}",
            ))?,
            home: re(r"(?:/Users/|/Volumes/|/home/|[A-Za-z]:\\Users\\)[\w.\x80-\xff-]+")?,
            secret: re(concat!(
                r#"(?im)(?:password|passwd|passphrase|secret|api[_-]?key|token)["']?\s*[:=]\s*"#,
                r#"(?:b?["'][^"'\r\n]+["']|[a-z0-9_./+!%-]{6,}[ \t]*\r?$)|"#,
                r"(?:https?|s?ftp|ssh)://[^:/\s]+:[^/\s]+@|authorization:\s*bearer\s+\S{12,}",
            ))?,
            email: re(r"\b[\w.+-]{1,64}@([A-Za-z0-9.-]+\.[A-Za-z]{2,})\b")?,
            ip: re(r"\b(?:\d{1,3}\.){3}\d{1,3}\b")?,
            denied: literals(1)?,
            // A short byte sequence can occur by chance in compressed image data.
            binary_denied: literals(8)?,
        })
    }

    fn findings(&self, data: &[u8], blob: bool) -> Vec<&'static str> {
        let mut issues = Vec::new();
        let binary = blob && data.contains(&0);
        let words = if binary {
            &self.binary_denied
        } else {
            &self.denied
        };
        if words.is_match(data) {
            issues.push("本地隐私词");
        }
        if data.windows(16).any(|s| s == b"SQLite format 3\0") {
            issues.push("SQLite 数据");
        }
        if self.key.is_match(data) {
            issues.push("密钥或令牌");
        }
        if self
            .home
            .find_iter(data)
            .any(|m| m.as_bytes() != b"/home/guest")
        {
            issues.push("个人目录");
        }
        if binary {
            return issues;
        }
        if self.secret.is_match(data) {
            issues.push("疑似明文凭据");
        }
        if self.email.captures_iter(data).any(|e| {
            let domain = e[1].to_ascii_lowercase();
            !self.noreply.is_match(&e[0])
                && ![
                    "example.com",
                    "example.net",
                    "example.org",
                    "example",
                    "invalid",
                    "test",
                ]
                .iter()
                .any(|d| {
                    domain
                        .strip_suffix(d.as_bytes())
                        .is_some_and(|s| s.is_empty() || s.ends_with(b"."))
                })
        }) {
            issues.push("邮箱或主机地址");
        }
        // Reject valid IPs, not fragments of longer dotted SDK versions.
        if self.ip.find_iter(data).any(|m| {
            if data[..m.start()].ends_with(b".")
                || matches!(&data[m.end()..], [b'.', b'0'..=b'9', ..])
            {
                return false;
            }
            let Some(ip) = str::from_utf8(m.as_bytes())
                .ok()
                .and_then(|s| s.parse::<Ipv4Addr>().ok())
            else {
                return false;
            };
            !ip.is_unspecified() && !ip.is_loopback() && !ip.is_documentation()
        }) {
            issues.push("IPv4 地址");
        }
        issues
    }
}

fn git() -> Command {
    let mut cmd = Command::new("git");
    // Do not follow local object replacements, prompt for credentials or
    // echo an argument (which could be a private path) on a failed command.
    cmd.args(["--no-replace-objects"])
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stderr(Stdio::null());
    cmd
}

fn output(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output()?;
    ensure!(out.status.success(), "Git 无法读取待审查的数据");
    Ok(out.stdout)
}

fn valid_identity(rules: &Rules, ident: &[u8]) -> bool {
    let Some(start) = ident.iter().rposition(|&c| c == b'<') else {
        return false;
    };
    let Some(end) = ident.iter().rposition(|&c| c == b'>') else {
        return false;
    };
    start < end
        && rules.noreply.is_match(&ident[start + 1..end])
        && rules.findings(&ident[..start], false).is_empty()
}

fn snapshot(rules: &Rules, tree: Option<&OsStr>) -> Result<(bool, Vec<u8>)> {
    let mut safe = true;
    let index = if let Some(tree) = tree {
        let mut rev = tree.to_os_string();
        rev.push("^{}");
        let oid = output(
            git()
                .args(["rev-parse", "--verify", "--end-of-options"])
                .arg(rev),
        )?;
        let oid = str::from_utf8(&oid)?.trim();
        ensure!(
            !oid.is_empty() && oid.bytes().all(|b| b.is_ascii_hexdigit()),
            "无效的 Git 对象"
        );
        if output(git().args(["cat-file", "-t", oid]))? == b"commit\n" {
            let meta = output(git().args([
                "show",
                "-s",
                "--no-show-signature",
                "--no-notes",
                "--format=%an <%ae>%x00%cn <%ce>%x00%B",
                oid,
                "--",
            ]))?;
            let mut fields = meta.splitn(3, |&c| c == 0);
            for _ in 0..2 {
                safe &= valid_identity(rules, fields.next().context("缺少提交身份")?);
            }
            safe &= rules
                .findings(fields.next().context("缺少提交说明")?, false)
                .is_empty();
        }
        output(git().args(["ls-tree", "--full-tree", "-rz", oid]))?
    } else {
        for key in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
            safe &= valid_identity(rules, &output(git().args(["var", key]))?);
        }
        // Always cover the full index, including when invoked in a subdirectory.
        output(git().env_remove("GIT_LITERAL_PATHSPECS").args([
            "ls-files",
            "--stage",
            "--full-name",
            "-z",
            "--",
            ":/",
        ]))?
    };
    Ok((safe, index))
}

fn scan_blobs(
    rules: &Rules,
    index: &[u8],
    mut input: impl Write,
    mut reader: impl BufRead,
) -> Result<bool> {
    let mut safe = true;
    let mut header = String::new();
    let mut blob = Vec::new();
    for row in index.split(|&c| c == 0).filter(|r| !r.is_empty()) {
        let tab = row
            .iter()
            .position(|&b| b == b'\t')
            .context("无效的 Git 条目")?;
        let name = &row[tab + 1..];
        let hidden = rules.private_path.is_match(name.trim_ascii_end())
            || !rules.findings(name, false).is_empty();
        if hidden {
            eprintln!("[路径已隐藏] 敏感文件名或路径");
            safe = false;
        }
        let mut fields = str::from_utf8(&row[..tab])?.split_ascii_whitespace();
        let (Some(mode), Some(middle), Some(last), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            anyhow::bail!("无效的 Git 条目");
        };
        if mode == "160000" {
            continue; // A gitlink points at a commit in a separate repository.
        }
        let oid = match (middle, last) {
            ("blob", id) | (id, "0") => id,
            _ => anyhow::bail!("存在未合并或无效的 Git 条目"),
        };
        writeln!(input, "{oid}")?;
        input.flush()?;
        header.clear();
        reader.read_line(&mut header)?;
        let Some(size) = header
            .strip_prefix(oid)
            .and_then(|s| s.strip_prefix(" blob "))
        else {
            anyhow::bail!("无法读取 Git 文件对象");
        };
        let len = size.trim_end().parse::<usize>()?;
        blob.clear();
        blob.try_reserve(len)?;
        blob.resize(len, 0);
        reader.read_exact(&mut blob)?;
        let mut end = [0];
        reader.read_exact(&mut end)?;
        ensure!(end[0] == b'\n', "Git 文件对象不完整");
        if !hidden {
            let issues = rules.findings(&blob, true);
            if !issues.is_empty() {
                eprintln!("{:?}  {}", String::from_utf8_lossy(name), issues.join("、"));
                safe = false;
            }
        }
    }
    Ok(safe)
}

/// A positive result means every requested object passed. A failed scan is
/// distinct from a positive match, but both must block the commit.
pub(crate) fn check(tree: Option<&OsStr>, message: Option<&Path>) -> Result<bool> {
    let path = output(git().args(["rev-parse", "--git-path", "tidetty-private-patterns"]))?;
    let path = Path::new(OsStr::from_bytes(
        path.strip_suffix(b"\n").context("无效的词表路径")?,
    ));
    let words = match fs::read(path) {
        Ok(words) => words,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    let rules = Rules::new(&words)?;
    let (mut safe, index) = snapshot(&rules, tree)?;
    if let Some(message) = message {
        safe &= rules.findings(&fs::read(message)?, false).is_empty();
    }
    if !safe {
        eprintln!("提交身份或说明包含隐私信息，请检查作者和提交者是否都使用 GitHub noreply 邮箱");
    }
    let mut cat = git()
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    // Close both pipes even on parse failure before waiting for the child.
    let result = scan_blobs(
        &rules,
        &index,
        cat.stdin.take().context("无法写入 Git")?,
        BufReader::new(cat.stdout.take().context("无法读取 Git")?),
    );
    ensure!(cat.wait()?.success(), "Git 文件检查未完成");
    Ok(safe & result?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_both_the_name_and_the_full_email() {
        let rules = Rules::new(b"fixture-word\n").unwrap();
        assert!(valid_identity(
            &rules,
            b"Sample <23+demo-1@users.noreply.github.com> 0 +0000"
        ));
        assert!(!valid_identity(
            &rules,
            b"Fixture-WORD <demo@users.noreply.github.com>"
        ));
        assert!(!valid_identity(&rules, b"Sample <demo@example.org>"));
        assert!(!valid_identity(
            &rules,
            b"Sample <demo@users.noreply.github.com.invalid>"
        ));
        assert!(!valid_identity(&rules, b"Sample <>"));
    }

    #[test]
    fn allows_examples_and_long_version_numbers_only() {
        let rules = Rules::new(b"").unwrap();
        for text in [
            "demo@host.example.org demo@host.test guest@server.example",
            "demo@users.noreply.github.com /home/guest/sample",
            "127.0.0.1 0.0.0.0 192.0.2.5 198.51.100.9 203.0.113.55",
            concat!("v1.2.3.", "4 9.8.7.", "6.5 192.0.2.1"),
        ] {
            assert!(rules.findings(text.as_bytes(), true).is_empty());
        }
        for text in [
            concat!("guest@", "notexample.org"),
            concat!("guest@", "example.org.private"),
            concat!("10.", "23.45.7:22"),
            concat!("address (172.", "16.0.4)."),
            concat!("/Users/", "fixture"),
            concat!("/home/", "guest2"),
            concat!(r"X:\Users\", "demo"),
        ] {
            assert!(!rules.findings(text.as_bytes(), true).is_empty());
        }
    }

    #[test]
    fn detects_secrets_and_distinguishes_binary_word_lengths() {
        let rules = Rules::new(b"\r\nx.y\r\nFixture-Word\n").unwrap();
        assert!(rules.findings(b"\x00short X.Y", true).is_empty());
        assert!(rules.findings(b"short X-Y", true).is_empty());
        assert!(!rules.findings(b"short X.Y", true).is_empty());
        assert!(
            !rules
                .findings(b"\xff\x00long fixture-word", true)
                .is_empty()
        );
        for text in [
            "SQLite format 3\0",
            concat!("\0-----BEGIN ", "PRIVATE KEY-----"),
            concat!("ssh-ed25519 ", "AAAA", "abcdefghijklmnopqrstuvwx"),
            concat!("gh", "p_", "abcdefghijklmnopqrstuvwx"),
            concat!("api_", "key: 'fixture'"),
            concat!("pass", "word=abcdef\n"),
            concat!("https://", "guest:value", "@sample.example"),
            concat!("Authorization: ", "Bearer ", "abcdefghijkl"),
        ] {
            assert!(!rules.findings(text.as_bytes(), true).is_empty());
        }
    }

    #[test]
    fn reads_exact_batch_frames_and_never_uses_working_files() {
        let rules = Rules::new(b"fixture-word").unwrap();
        let index = b"100644 abc 0\tx\n\t\xff.rs\0";
        let tree = b"120000 blob abc\tlink\0";
        for entries in [index.as_slice(), tree.as_slice()] {
            let mut input = Vec::new();
            assert!(scan_blobs(&rules, entries, &mut input, &b"abc blob 4\ndemo\n"[..]).unwrap());
            assert_eq!(input, b"abc\n");
            assert!(
                !scan_blobs(
                    &rules,
                    entries,
                    io::sink(),
                    &b"abc blob 12\nfixture-word\n"[..]
                )
                .unwrap()
            );
            assert!(scan_blobs(&rules, entries, io::sink(), &b"abc blob 4\nbad"[..]).is_err());
            assert!(scan_blobs(&rules, entries, io::sink(), &b"def blob 0\n\n"[..]).is_err());
        }
        for path in [
            "keys/.ssh/id_ed25519",
            "cache.sqlite3-wal",
            ".env.local",
            "id_rsa",
            "test.key",
            "passwords-v1/a",
            "tidetty-private-patterns",
        ] {
            assert!(rules.private_path.is_match(path.as_bytes()));
        }
    }
}
