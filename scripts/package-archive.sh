#!/bin/sh
set -eu

target="${1:?usage: package-archive.sh <target> [output-dir]}"
out_dir="${2:-.}"
stem="loker-$target"
binary="target/$target/dist/loker"

[ -f "$binary" ] || { echo "package-archive: $binary is missing" >&2; exit 1; }

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$stem"
cp "$binary" "$stage/$stem/loker"
cp LICENSE-MIT LICENSE-APACHE NOTICE README.md "$stage/$stem/"
chmod 0755 "$stage/$stem/loker"
chmod 0644 "$stage/$stem/LICENSE-MIT" "$stage/$stem/LICENSE-APACHE" "$stage/$stem/NOTICE" "$stage/$stem/README.md"

mkdir -p "$out_dir"
out_dir="$(cd "$out_dir" && pwd)"
if [ "$(uname -s)" = Darwin ]; then
    (cd "$stage" && COPYFILE_DISABLE=1 tar --no-xattrs --format ustar --uid 0 --gid 0 --numeric-owner -czf "$out_dir/$stem.tar.gz" "$stem")
else
    (cd "$stage" && tar --format=ustar --sort=name --owner=0 --group=0 --numeric-owner -czf "$out_dir/$stem.tar.gz" "$stem")
fi
echo "$out_dir/$stem.tar.gz"
