#!/bin/bash
# Build a local arm64 preview. Signing is ad hoc, not Developer ID distribution.
set -euo pipefail

cd "$(dirname "$0")/.."
project="$(pwd -P)"
if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
    echo "请在 Apple Silicon Mac 的原生终端中构建 TideTTY。" >&2
    exit 1
fi

# Homebrew rustup may be on PATH without its Cargo or rustc proxies.
if command -v rustup >/dev/null 2>&1; then
    cargo_path="$(rustup which cargo)"
    export PATH="$(dirname "$cargo_path"):$PATH"
fi
command -v cargo >/dev/null || { echo "找不到 Cargo，请先安装 Rust 工具链。" >&2; exit 1; }
/usr/bin/plutil -lint packaging/Info.plist
if [[ ! -f Cargo.lock ]]; then
    echo "首次解析依赖并生成 Cargo.lock"
    cargo generate-lockfile
fi

target_dir="${CARGO_TARGET_DIR:-$project/target}"
flags=(--locked --target-dir "$target_dir")
cargo test "${flags[@]}" --features ui-tests
# Avoid embedding the developer's home, dependency cache and checkout
# paths in Rust source locations in the distributable binary.
if [[ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS}"$'\x1f'"--remap-path-prefix=$HOME=/build"$'\x1f'"--remap-path-prefix=$project=/src/tidetty"
elif [[ -n "${RUSTFLAGS:-}" ]]; then
    export RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$HOME=/build --remap-path-prefix=$project=/src/tidetty"
else
    export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/build"$'\x1f'"--remap-path-prefix=$project=/src/tidetty"
fi
cargo build "${flags[@]}" --release --bin tidetty
binary="$target_dir/release/tidetty"
/usr/bin/lipo "$binary" -verify_arch arm64

# Package and validate in a private staging directory before replacing a build.
out="${TIDETTY_DIST_DIR:-$project/dist}"
if [[ -L "${out%/}" ]]; then
    echo "输出目录是符号链接，已停止构建。" >&2
    exit 1
fi
mkdir -p "$out"
out="$(cd "$out" && pwd -P)"
staging="$(mktemp -d "$out/.packaging.XXXXXXXX")"
trap 'rm -rf -- "$staging"' EXIT
bundle="$staging/TideTTY.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$binary" "$contents/MacOS/tidetty"
install -m 644 packaging/Info.plist "$contents/Info.plist"
if [[ -f packaging/TideTTY.icns ]]; then
    install -m 644 packaging/TideTTY.icns "$contents/Resources/TideTTY.icns"
    /usr/bin/plutil -insert CFBundleIconFile -string TideTTY.icns "$contents/Info.plist"
fi
/usr/bin/plutil -lint "$contents/Info.plist"
/usr/bin/codesign --force --sign - --timestamp=none "$bundle"
/usr/bin/codesign --verify --strict --verbose=2 "$bundle"

# Serialize publication to this directory, including the previous-version ZIP.
exec 9< "$out"
/usr/bin/lockf -t 0 9
dest="$out/TideTTY.app"
archive=""
if [[ -e "$dest" || -L "$dest" ]]; then
    info="$dest/Contents/Info.plist"
    if [[ ! -d "$dest" || -L "$dest" || ! -f "$info" || ! -x "$dest/Contents/MacOS/tidetty" ]] ||
        ! links="$(find "$dest" -type l -print -quit)" || [[ -n "$links" ]] ||
        [[ "$(/usr/bin/plutil -extract CFBundleIdentifier raw "$info")" != dev.tidetty.TideTTY ]] ||
        [[ "$(/usr/bin/plutil -extract CFBundleExecutable raw "$info")" != tidetty ]]; then
        echo "原有目标不是受支持的 TideTTY 应用，已保留原文件。" >&2
        exit 1
    fi
    /usr/bin/codesign --verify --strict "$dest"
    version="$(/usr/bin/plutil -extract CFBundleShortVersionString raw "$info")"
    [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "旧版本号无效。" >&2; exit 1; }

    # Keep a restorable ZIP, never another indexed app. Link without overwriting.
    archives="$out/Archives"
    if [[ -L "$archives" ]]; then
        echo "归档目录是符号链接，已保留原应用。" >&2
        exit 1
    fi
    mkdir -p "$archives"
    archive="$archives/TideTTY-$version-${staging##*.}.zip"
    [[ ! -e "$archive" && ! -L "$archive" ]] || { echo "归档已存在。" >&2; exit 1; }
    /usr/bin/ditto -c -k --keepParent "$dest" "$staging/backup.zip"
    /usr/bin/unzip -tq "$staging/backup.zip" >/dev/null
    /bin/ln "$staging/backup.zip" "$archive"
fi

# An atomic swap leaves the original at its normal path on any failure.
# Both bundles live on the same volume. EXIT removes the staged copy.
/usr/bin/cc -x c -o "$staging/publish" - <<'C'
#include <stdio.h>
int main(int argc, char **argv) {
    if (renamex_np(argv[1], argv[2], *argv[3] ? RENAME_SWAP : RENAME_EXCL)) {
        perror("renamex_np");
        return 1;
    }
}
C
"$staging/publish" "$bundle" "$dest" "$archive"
printf '已构建本机预览版 %s\n' "$dest"
if [[ -n "$archive" ]]; then printf '上一版已归档至 %s\n' "$archive"; fi
