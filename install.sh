#!/bin/sh
set -eu

REPO="0xrsydn/loker"
BIN_NAME="loker"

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

Usage: install.sh [--version <tag>] [--dir <path>]

Options:
  --version <tag>  Release tag to install, for example v0.0.1 (default: the latest release)
  --dir <path>     Install directory (default: $HOME/.local/bin)
  -h, --help       Show this help

Environment (flags win):
  LOKER_VERSION      release tag to install
  LOKER_INSTALL_DIR  install directory
  LOKER_GITHUB_URL   GitHub base URL, for a mirror (default: https://github.com)
USAGE
}

has() {
    command -v "$1" >/dev/null 2>&1
}

fetch() {
    if has curl; then
        curl --fail --silent --show-error --location --retry 3 --output "$2" "$1"
    elif has wget; then
        wget --quiet --tries=3 --output-document="$2" "$1"
    else
        err "need curl or wget to download files"
    fi
}

sha256_of() {
    if has sha256sum; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif has shasum; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        err "need sha256sum or shasum to verify the download"
    fi
}

running_under_rosetta() {
    [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]
}

detect_asset() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux) os=linux ;;
        Darwin) os=darwin ;;
        *) err "unsupported OS: $os (supported: Linux, macOS; on Windows use WSL)" ;;
    esac

    case "$arch" in
        x86_64 | amd64) arch=x64 ;;
        aarch64 | arm64) arch=arm64 ;;
        *) err "unsupported CPU architecture: $arch (supported: x86_64, arm64)" ;;
    esac

    if [ "$os" = darwin ] && [ "$arch" = x64 ] && running_under_rosetta; then
        arch=arm64
    fi

    echo "$BIN_NAME-$os-$arch"
}

print_path_hint() {
    case ":$PATH:" in
        *":$install_dir:"*) return ;;
    esac

    case "${SHELL:-}" in
        */fish) line="fish_add_path $install_dir" ;;
        */zsh) line="echo 'export PATH=\"$install_dir:\$PATH\"' >> ~/.zshrc" ;;
        *) line="echo 'export PATH=\"$install_dir:\$PATH\"' >> ~/.bashrc" ;;
    esac
    say "$install_dir is not on your PATH. Add it with:"
    say "  $line"
}

main() {
    version="${LOKER_VERSION:-}"
    install_dir="${LOKER_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}"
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

    asset="$(detect_asset)"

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

    chmod 0755 "$tmp_dir/$asset"
    installed_version="$("$tmp_dir/$asset" --version 2>/dev/null)" ||
        err "the downloaded binary does not run on this system"

    mkdir -p "$install_dir" || err "cannot create $install_dir"
    staged="$install_dir/.$BIN_NAME.tmp.$$"
    if ! { cp "$tmp_dir/$asset" "$staged" && chmod 0755 "$staged" && mv -f "$staged" "$install_dir/$BIN_NAME"; }; then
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
