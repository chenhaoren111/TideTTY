//! One PTY line per toggle. No proxy credentials are sent back to the client:
//! the login shell keeps the six original scalars and their export flags.
use std::fmt::Write;

const NAMES: [&str; 6] = [
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
];

/// Call only from an idle shell prompt. Reuse a random token until restoration.
/// A literal leading space lets shells with HIST_IGNORE_SPACE skip this line.
pub fn command(token: u64, enable: Option<(u16, &'static str)>) -> Vec<u8> {
    let (url, ack) = match enable {
        Some((port @ 1.., scheme @ ("http" | "socks5h"))) => {
            (Some(format!("{scheme}://127.0.0.1:{port}")), "on")
        }
        Some(_) => return Vec::new(),
        None => (None, "off"),
    };
    let prefix = format!("_tt{token:x}_");
    let vars = NAMES.join(" ");
    // Keep the helper's locals out of the caller. Reject allexport/xtrace
    // before touching values. Inspect declaration flags using builtins only,
    // rejecting readonly, array, integer and nameref variables before writes.
    let mut line = format!(" {prefix}f() {{ ");
    line.push_str(r#"case $- in *[ax]*) return 1;; esac; [ -n "${BASH_VERSION-}${ZSH_VERSION-}" ] || return 1; local _tn _tf='' || return 1; "#);
    write!(line, "for _tn in {vars}; do ").unwrap();
    line.push_str(concat!(
        r#"case "$(builtin typeset -p "$_tn" 2>/dev/null)" in "#,
        r#""declare -x $_tn="*|"export $_tn="*) _tf=${_tf}x;; "#,
        r#""declare -- $_tn="*|"typeset $_tn="*|"typeset -g $_tn="*) _tf=${_tf}s;; "#,
        r#""declare -x $_tn") _tf=${_tf}e;; ""|"declare -- $_tn") _tf=${_tf}u;; "#,
        r#"*) return 1;; esac; done; "#,
    ));
    if let Some(url) = url {
        // A repeated enable may change ports but cannot replace the snapshot.
        write!(
            line,
            "if [ -z \"${{{prefix}flags+x}}\" ]; then {prefix}flags=$_tf"
        )
        .unwrap();
        for (i, name) in NAMES.iter().enumerate() {
            write!(line, " {prefix}{i}=\"${{{name}-}}\"").unwrap();
        }
        write!(
            line,
            "; fi; for _tn in {vars}; do builtin export \"$_tn={url}\" || return 1; done; "
        )
        .unwrap();
    } else {
        // Restore set/unset and exported/unexported independently. Unsetting
        // first clears the proxy's export attribute in both Bash and Zsh.
        write!(line, "_tf=\"${{{prefix}flags-}}\"; case $_tf in ??????) ;; *) return 1;; esac; builtin unset {vars} || return 1;").unwrap();
        for (i, name) in NAMES.iter().enumerate() {
            write!(line, " {name}=\"${prefix}{i}\"").unwrap();
        }
        write!(line, "; for _tn in {vars}; do ").unwrap();
        line.push_str(concat!(
            r#"case $_tf in x*) builtin export "$_tn";; u*) builtin unset "$_tn";; "#,
            r#"e*) builtin unset "$_tn" && builtin export "$_tn";; esac; _tf=${_tf#?}; done; "#,
        ));
        write!(line, "builtin unset {prefix}flags").unwrap();
        for i in 0..NAMES.len() {
            write!(line, " {prefix}{i}").unwrap();
        }
        line.push_str("; ");
    }
    // The command echo contains only printable escape spellings. The client
    // needs a real OSC terminator from this shell before reporting success.
    let marker = format!(r"\033]777;TideProxy;{token};");
    write!(line, "}}; if {prefix}f; then command printf '{marker}{ack}\\007'; else command printf '{marker}error\\007'; fi; unset -f {prefix}f\r").unwrap();
    line.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn run(script: &str, expected: &str) {
        for (shell, args) in [
            ("/bin/bash", &["--noprofile", "--norc", "-c"][..]),
            ("/bin/zsh", &["-f", "-c"][..]),
        ] {
            if !std::path::Path::new(shell).is_file() {
                continue;
            }
            let result = Command::new(shell)
                .env_clear()
                .args(args)
                .arg(script)
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&result.stdout);
            let err = String::from_utf8_lossy(&result.stderr);
            assert!(
                result.status.success(),
                "{shell}: {:?}: {out:?} {err}",
                result.status
            );
            assert_eq!(out, expected, "{shell}: {err}");
            assert_eq!(err, "", "{shell}");
        }
    }

    fn script(token: u64, enable: Option<(u16, &'static str)>) -> String {
        let bytes = command(token, enable);
        assert_eq!(bytes.first(), Some(&b' '));
        assert_eq!(bytes.last(), Some(&b'\r'));
        assert!(
            bytes.len() < 4096
                && bytes[..bytes.len() - 1]
                    .iter()
                    .all(|b| (32..127).contains(b))
        );
        String::from_utf8(bytes).unwrap().replace('\r', "\n")
    }

    #[test]
    fn both_shells_restore_exported_empty_private_and_unset_values() {
        let on = script(36, Some((1234, "http")));
        let again = script(36, Some((3456, "socks5h")));
        let off = script(36, None);
        let before = r#"set -eu
export http_proxy='old $HOME $(echo injected) " with spaces
and a newline'
https_proxy=''
export ALL_PROXY=''
HTTP_PROXY='local value'
old=$http_proxy
"#;
        let shared = r#"/bin/sh -c 'set -eu; for p in "$http_proxy" "$https_proxy" "$all_proxy" "$HTTP_PROXY" "$HTTPS_PROXY" "$ALL_PROXY"; do [ "$p" = "http://127.0.0.1:1234" ] || exit 4; done'
case "$(/usr/bin/env)" in *"_tt24_"*) exit 5;; esac
"#;
        let after = r#"[ "$http_proxy" = "$old" ] && [ "$HTTP_PROXY" = 'local value' ] && [ "$https_proxy" = '' ] || exit 6
[ -z "${all_proxy+x}${HTTPS_PROXY+x}${_tt24_flags+x}${_tt24_0+x}" ] || exit 7
/bin/sh -c 'set -eu; [ -z "${https_proxy+x}${HTTP_PROXY+x}" ] && [ "$ALL_PROXY" = "" ] && [ -n "$http_proxy" ]'
"#;
        run(
            &format!(
                "{before}{on}{shared}{again}[ \"$all_proxy\" = socks5h://127.0.0.1:3456 ]\n{off}{after}"
            ),
            "\x1b]777;TideProxy;36;on\x07\x1b]777;TideProxy;36;on\x07\x1b]777;TideProxy;36;off\x07",
        );
    }

    #[test]
    fn reject_unsafe_inputs_and_do_not_overwrite_orphans() {
        assert!(command(1, Some((0, "http"))).is_empty());
        assert!(command(1, Some((80, "http;false"))).is_empty());
        let on = script(u64::MAX, Some((65535, "http")));
        let off = script(u64::MAX, None);
        let error = format!("\x1b]777;TideProxy;{};error\x07", u64::MAX);
        for mode in [
            "readonly ALL_PROXY='blocked'",
            "set -a",
            "ALL_PROXY=(one two)",
        ] {
            run(
                &format!(
                    "set -eu\nhttp_proxy=private\n{mode}\n{on}{off}[ \"$http_proxy\" = private ]"
                ),
                &error.repeat(2),
            );
        }
        run(
            &format!("set -eu\nhttp_proxy=private\n{off}[ \"$http_proxy\" = private ]"),
            &error,
        );
    }
}
