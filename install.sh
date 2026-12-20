#!/bin/sh
set -eu

REPO="0xrsydn/loker"
BIN_NAME="loker"
TARGETS="x86_64-unknown-linux-musl aarch64-unknown-linux-musl aarch64-apple-darwin x86_64-apple-darwin"
SOURCE_INSTALL="cargo install --locked --git https://github.com/$REPO $BIN_NAME"

say() {
    printf 'loker-install: %s\n' "$*"
}

err() {
    printf 'loker-install: error: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'USAGE'
Install the loker CLI from GitHub Releases.

Downloads the release archive for this machine, verifies it against the
release's SHA256SUMS, and installs the binary without sudo.

  curl -fsSL https://github.com/0xrsydn/loker/releases/latest/download/install.sh | sh
  curl -fsSL https://github.com/0xrsydn/loker/releases/latest/download/install.sh | sh -s -- --version v0.1.0

Usage: install.sh [--version <tag>] [--dir <path>] [--target <triple>]

The script asks nothing. It works out the machine by itself, and a flag or
an environment variable overrides each choice.

Options:
  --version <tag>     Release tag to install, for example v0.1.0 (default: the latest release)
  --dir <path>        Install directory (default: $XDG_BIN_HOME, or $HOME/.local/bin)
  --target <triple>   Archive to install instead of the one detected:
                      x86_64-unknown-linux-musl, aarch64-unknown-linux-musl,
                      aarch64-apple-darwin or x86_64-apple-darwin
  -h, --help          Show this help

Environment (flags win):
  LOKER_VERSION      release tag to install
  LOKER_INSTALL_DIR  install directory
  LOKER_TARGET       archive to install
  LOKER_GITHUB_URL   GitHub base URL, for a mirror (default: https://github.com)

The Linux binaries are static, so they run on any distribution, Alpine and
NixOS included. To uninstall, delete the installed file; your data is in
~/.loker.
USAGE
}

has() {
    command -v "$1" >/dev/null 2>&1
}

fetch() {
    if has curl; then
        case "$1" in
            https://*) curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location --retry 3 --output "$2" "$1" ;;
            *) curl --fail --silent --show-error --location --retry 3 --output "$2" "$1" ;;
        esac
    else
        secure=""
        case "$1" in
            https://*)
                case "$(wget --help 2>&1 || true)" in
                    *--https-only*) secure="--https-only" ;;
                esac
                ;;
        esac
        if wget $secure -O "$2" "$1" 2>"$2.log"; then
            rm -f "$2.log"
        else
            cat "$2.log" >&2
            return 1
        fi
    fi
}

sha256_of() {
    if has sha256sum; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif has shasum; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        openssl dgst -sha256 "$1" | awk '{ print $NF }'
    fi
}

require_tools() {
    missing=""
    has curl || has wget || missing="$missing
  curl or wget, to download the release"
    has sha256sum || has shasum || has openssl || missing="$missing
  sha256sum, shasum or openssl, to verify it"
    has tar || missing="$missing
  tar, to unpack it"
    has gzip || missing="$missing
  gzip, to unpack it"
    for tool in uname mktemp awk cut sed tr; do
        has "$tool" || missing="$missing
  $tool"
    done
    [ -z "$missing" ] || err "this script needs tools that are not installed:$missing
Install them with your package manager and run it again."
}

unsupported() {
    err "$1
Prebuilt archives: $TARGETS (choose one with --target).
Anywhere else, build from source: $SOURCE_INSTALL"
}

running_under_rosetta() {
    translated="$(sysctl -n sysctl.proc_translated 2>/dev/null || /usr/sbin/sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)"
    [ "$translated" = 1 ]
}

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux) os=unknown-linux-musl ;;
        Darwin) os=apple-darwin ;;
        MINGW* | MSYS* | CYGWIN*) unsupported "there is no Windows build yet. Run this inside WSL instead." ;;
        *) unsupported "no prebuilt archive for $os." ;;
    esac

    case "$arch" in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) unsupported "no prebuilt archive for $arch CPUs." ;;
    esac

    if [ "$os" = apple-darwin ] && [ "$arch" = x86_64 ] && running_under_rosetta; then
        arch=aarch64
    fi

    echo "$arch-$os"
}

normalize_target() {
    case "$1" in
        x86_64-unknown-linux-musl | linux-x64) echo x86_64-unknown-linux-musl ;;
        aarch64-unknown-linux-musl | linux-arm64) echo aarch64-unknown-linux-musl ;;
        aarch64-apple-darwin | darwin-arm64) echo aarch64-apple-darwin ;;
        x86_64-apple-darwin | darwin-x64) echo x86_64-apple-darwin ;;
        *) unsupported "unknown target: $1." ;;
    esac
}

print_path_hint() {
    case ":$PATH:" in
        *":$install_dir:"*) return ;;
    esac

    say "$install_dir is not on your PATH."
    profile=""
    case "${SHELL:-}" in
        */fish)
            quoted_dir="$(printf '%s\n' "$install_dir" | sed "s/\\\\/\\\\\\\\/g; s/'/\\\\'/g")"
            say "  fish_add_path '$quoted_dir'"
            return
            ;;
        */zsh)
            if [ -n "${ZDOTDIR:-}" ]; then
                profile="$ZDOTDIR/.zshrc"
            elif [ -n "${HOME:-}" ]; then
                profile="$HOME/.zshrc"
            fi
            ;;
        */bash) [ -z "${HOME:-}" ] || profile="$HOME/.bashrc" ;;
        *) [ -z "${HOME:-}" ] || profile="$HOME/.profile" ;;
    esac
    quoted_dir="$(printf '%s\n' "$install_dir" | sed "s/'/'\\\\''/g")"
    say "For this shell:      export PATH='$quoted_dir':\"\$PATH\""
    [ -z "$profile" ] || say "For every new shell: add that line to $profile"
}

main() {
    version="${LOKER_VERSION:-}"
    install_dir="${LOKER_INSTALL_DIR:-${XDG_BIN_HOME:-}}"
    dir_set=0
    target="${LOKER_TARGET:-}"
    github_url="${LOKER_GITHUB_URL:-https://github.com}"

    while [ "${1+given}" = given ]; do
        case "$1" in
            --version=*)
                version="${1#--version=}"
                shift
                ;;
            --dir=*)
                install_dir="${1#--dir=}"
                dir_set=1
                shift
                ;;
            --target=*)
                target="${1#--target=}"
                shift
                ;;
            --version)
                [ "${2+given}" = given ] || err "--version needs a value"
                version="$2"
                shift 2
                ;;
            --dir)
                [ "${2+given}" = given ] || err "--dir needs a value"
                install_dir="$2"
                dir_set=1
                shift 2
                ;;
            --target)
                [ "${2+given}" = given ] || err "--target needs a value"
                target="$2"
                shift 2
                ;;
            -h | --help)
                usage
                return 0
                ;;
            *) err "unknown argument: $1 (see --help)" ;;
        esac
    done

    require_tools

    if [ "$dir_set" = 1 ] && [ -z "$install_dir" ]; then
        err "--dir cannot be empty"
    fi
    if [ -z "$install_dir" ]; then
        install_dir="${HOME:?HOME is not set}/.local/bin"
    fi
    unexpanded_home='~'
    case "$install_dir" in
        "$unexpanded_home") install_dir="${HOME:?HOME is not set}" ;;
        "$unexpanded_home"/*) install_dir="${HOME:?HOME is not set}${install_dir#"$unexpanded_home"}" ;;
    esac
    install_dir="$(printf '%s\n' "$install_dir" | sed 's:\(.\)/*$:\1:')"
    github_url="$(printf '%s\n' "$github_url" | sed 's:/*$::')"
    [ ! -d "$install_dir/$BIN_NAME" ] || err "$install_dir/$BIN_NAME is a directory"
    [ "$version" != latest ] || version=""

    if [ -z "$target" ]; then
        target="$(detect_target)"
    fi
    target="$(normalize_target "$target")"
    stem="$BIN_NAME-$target"
    asset="$stem.tar.gz"

    staged=""
    tmp_dir="$(mktemp -d 2>/dev/null || mktemp -d -t loker-install)"
    trap 'rm -rf "$tmp_dir"; [ -z "$staged" ] || rm -f "$staged"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    if [ -z "$version" ]; then
        download_base="$github_url/$REPO/releases/latest/download"
        shown="the latest release"
    else
        case "$version" in
            v*) ;;
            *) version="v$version" ;;
        esac
        download_base="$github_url/$REPO/releases/download/$version"
        shown="$version"
    fi

    say "downloading $asset from $shown"
    fetch "$download_base/$asset" "$tmp_dir/$asset" ||
        err "download failed: $download_base/$asset (does that release have archives?)"
    fetch "$download_base/SHA256SUMS" "$tmp_dir/SHA256SUMS" ||
        err "download failed: $download_base/SHA256SUMS"

    expected="$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1; exit }' "$tmp_dir/SHA256SUMS" | tr 'A-F' 'a-f')"
    [ -n "$expected" ] || err "SHA256SUMS has no entry for $asset"
    case "$expected" in
        *[!0-9a-f]*) err "SHA256SUMS has a malformed entry for $asset" ;;
    esac
    [ "${#expected}" = 64 ] || err "SHA256SUMS has a malformed entry for $asset"
    actual="$(sha256_of "$tmp_dir/$asset" | tr 'A-F' 'a-f')"
    [ "$actual" = "$expected" ] ||
        err "checksum mismatch for $asset: expected $expected, got $actual"

    mkdir "$tmp_dir/unpacked"
    tar -xzf "$tmp_dir/$asset" -C "$tmp_dir/unpacked" ||
        err "could not unpack $asset (tar and gzip must both work)"
    [ -f "$tmp_dir/unpacked/$stem/$BIN_NAME" ] || err "$asset has no $stem/$BIN_NAME"

    mkdir -p "$install_dir" || err "cannot create $install_dir"
    case "$install_dir" in
        /*) install_dir="$(CDPATH='' cd -- "$install_dir" && pwd)" ;;
        *) install_dir="$(CDPATH='' cd -- "./$install_dir" && pwd)" ;;
    esac
    staged="$install_dir/.$BIN_NAME.tmp.$$"
    if ! { cp "$tmp_dir/unpacked/$stem/$BIN_NAME" "$staged" && chmod 0755 "$staged"; }; then
        err "cannot write to $install_dir (choose another directory with --dir)"
    fi
    if ! installed_version="$("$staged" --version 2>/dev/null)"; then
        err "$asset does not run on this machine. If it is the wrong one, choose with --target ($TARGETS).
If $install_dir is mounted noexec, choose another directory with --dir."
    fi
    [ ! -d "$install_dir/$BIN_NAME" ] || err "$install_dir/$BIN_NAME is a directory"
    mv -f "$staged" "$install_dir/$BIN_NAME" || err "cannot write $install_dir/$BIN_NAME"
    staged=""

    say "installed $installed_version at $install_dir/$BIN_NAME"

    existing="$(command -v "$BIN_NAME" 2>/dev/null || true)"
    if [ -n "$existing" ] && [ "$existing" != "$install_dir/$BIN_NAME" ]; then
        say "warning: another $BIN_NAME at $existing comes first on your PATH"
    fi

    print_path_hint
    say "next: loker config init --country <your ISO code>, then loker ingest --all"
}

main "$@"
