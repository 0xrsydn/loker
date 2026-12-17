#!/bin/sh
set -eu

version="${1:?usage: release-notes.sh <version> [changelog]}"
changelog="${2:-CHANGELOG.md}"
version="${version#v}"

notes="$(awk -v heading="## [$version]" '
    index($0, heading) == 1 { found = 1; next }
    found && /^## / { exit }
    found && /^\[[^]]+\]: / { exit }
    found { print }
' "$changelog")"

[ -n "$(printf '%s' "$notes" | tr -d '[:space:]')" ] || {
    echo "release-notes: no entry for $version in $changelog" >&2
    exit 1
}
printf '%s\n' "$notes" | awk 'NF { for (; pending > 0; pending--) print ""; print; started = 1; next } started { pending++ }'
