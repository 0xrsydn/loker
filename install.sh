#!/bin/sh
set -eu

REPO="0xrsydn/loker"
BIN_NAME="loker"
TARGETS="linux-x64 linux-arm64 darwin-arm64 darwin-x64"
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

Downloads the prebuilt binary for this machine, verifies it against the
release's SHA256SUMS, and installs it without sudo.

  curl -fsSL https://raw.githubusercontent.com/0xrsydn/loker/main/install.sh | sh
  curl -fsSL https://raw.githubusercontent.com/0xrsydn/loker/main/install.sh | sh -s -- --version v0.0.1

Usage: install.sh [--version <tag>] [--dir <path>] [--target <os-arch>]

The script asks nothing. It works out the machine by itself, and a flag or
an environment variable overrides each choice.

Options:
  --version <tag>     Release tag to install, for example v0.0.1 (default: the latest release)
  --dir <path>        Install directory (default: $XDG_BIN_HOME, or $HOME/.local/bin)
  --target <os-arch>  Binary to install instead of the one detected:
                      linux-x64, linux-arm64, darwin-arm64 or darwin-x64
  -h, --help          Show this help

Environment (flags win):
  LOKER_VERSION      release tag to install
  LOKER_INSTALL_DIR  install directory
  LOKER_TARGET       binary to install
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
        wget -q -O "$2" "$1"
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
  curl or wget, to download the binary"
    has sha256sum || has shasum || has openssl || missing="$missing
  sha256sum, shasum or openssl, to verify it"
    for tool in uname mktemp awk cut sed; do
        has "$tool" || missing="$missing
  $tool"
    done
    [ -z "$missing" ] || err "this script needs tools that are not installed:$missing
Install them with your package manager and run it again."
}

unsupported() {
    err "$1
Prebuilt binaries: $TARGETS (choose one with --target).
Anywhere else, build from source: $SOURCE_INSTALL"
}

running_under_rosetta() {
    [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]
}

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux) os=linux ;;
        Darwin) os=darwin ;;
        MINGW* | MSYS* | CYGWIN*) unsupported "there is no Windows binary yet. Run this inside WSL instead." ;;
        *) unsupported "no prebuilt binary for $os." ;;
    esac

    case "$arch" in
        x86_64 | amd64) arch=x64 ;;
        aarch64 | arm64) arch=arm64 ;;
        *) unsupported "no prebuilt binary for $arch CPUs." ;;
    esac

    if [ "$os" = darwin ] && [ "$arch" = x64 ] && running_under_rosetta; then
        arch=arm64
    fi

    echo "$os-$arch"
}

known_target() {
    case " $TARGETS " in
        *" $1 "*) return 0 ;;
    esac
    return 1
}

print_path_hint() {
    case ":$PATH:" in
        *":$install_dir:"*) return ;;
    esac

    say "$install_dir is not on your PATH."
    case "${SHELL:-}" in
        */fish)
            say "  fish_add_path $install_dir"
            return
            ;;
        */zsh) profile="$HOME/.zshrc" ;;
        */bash) profile="$HOME/.bashrc" ;;
        *) profile="$HOME/.profile" ;;
    esac
    say "For this shell:      export PATH=\"$install_dir:\$PATH\""
    say "For every new shell: add that line to $profile"
}

main() {
    version="${LOKER_VERSION:-}"
    install_dir="${LOKER_INSTALL_DIR:-${XDG_BIN_HOME:-${HOME:?HOME is not set}/.local/bin}}"
    target="${LOKER_TARGET:-}"
    github_url="${LOKER_GITHUB_URL:-https://github.com}"

    while [ "${1+given}" = given ]; do
        case "$1" in
            --version)
                [ "${2+given}" = given ] || err "--version needs a value"
                version="$2"
                shift 2
                ;;
            --dir)
                [ "${2+given}" = given ] || err "--dir needs a value"
                install_dir="$2"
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

    unexpanded_home='~'
    case "$install_dir" in
        "$unexpanded_home") install_dir="$HOME" ;;
        "$unexpanded_home"/*) install_dir="$HOME$(printf '%s' "$install_dir" | cut -c 2-)" ;;
    esac
    github_url="$(printf '%s' "$github_url" | sed 's:/*$::')"

    require_tools
    if [ -z "$target" ]; then
        target="$(detect_target)"
    fi
    known_target "$target" || unsupported "unknown target: $target."
    asset="$BIN_NAME-$target"

    tmp_dir="$(mktemp -d 2>/dev/null || mktemp -d -t loker-install)"
    trap 'rm -rf "$tmp_dir"' EXIT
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
        err "download failed: $download_base/$asset (does that release have binaries?)"
    fetch "$download_base/SHA256SUMS" "$tmp_dir/SHA256SUMS" ||
        err "download failed: $download_base/SHA256SUMS"

    expected="$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1; exit }' "$tmp_dir/SHA256SUMS")"
    [ -n "$expected" ] || err "SHA256SUMS has no entry for $asset"
    actual="$(sha256_of "$tmp_dir/$asset")"
    [ "$actual" = "$expected" ] ||
        err "checksum mismatch for $asset: expected $expected, got $actual"

    mkdir -p "$install_dir" || err "cannot create $install_dir"
    staged="$install_dir/.$BIN_NAME.tmp.$$"
    if ! { cp "$tmp_dir/$asset" "$staged" && chmod 0755 "$staged"; }; then
        rm -f "$staged"
        err "cannot write to $install_dir (choose another directory with --dir)"
    fi
    if ! installed_version="$("$staged" --version 2>/dev/null)"; then
        rm -f "$staged"
        err "$asset does not run on this machine. If it is the wrong one, choose with --target ($TARGETS).
If $install_dir is mounted noexec, choose another directory with --dir."
    fi
    if ! mv -f "$staged" "$install_dir/$BIN_NAME"; then
        rm -f "$staged"
        err "cannot write $install_dir/$BIN_NAME"
    fi

    say "installed $installed_version at $install_dir/$BIN_NAME"

    existing="$(command -v "$BIN_NAME" 2>/dev/null || true)"
    if [ -n "$existing" ] && [ "$existing" != "$install_dir/$BIN_NAME" ]; then
        say "warning: another $BIN_NAME at $existing comes first on your PATH"
    fi

    print_path_hint
    say "next: loker config init --country <your ISO code>, then loker ingest --all"
}

main "$@"
