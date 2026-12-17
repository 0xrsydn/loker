#!/bin/sh
set -eu
LC_ALL=C
export LC_ALL

archives="${1:?usage: release-files.sh <archives-dir> <out-dir>}"
out_dir="${2:?usage: release-files.sh <archives-dir> <out-dir>}"

mkdir -p "$out_dir"
cp "$archives"/loker-*.tar.gz "$out_dir/"
cp install.sh "$out_dir/install.sh"

cd "$out_dir"
if command -v sha256sum >/dev/null 2>&1; then
    sha256sum install.sh loker-*.tar.gz > SHA256SUMS
else
    shasum -a 256 install.sh loker-*.tar.gz > SHA256SUMS
fi
