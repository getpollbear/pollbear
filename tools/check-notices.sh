#!/bin/sh
# Check THIRD-PARTY-NOTICES.md against what the library really links: every
# library it is built with on macOS or Windows has to be named there, and
# nothing may be named that it is no longer built with.
#
#   tools/check-notices.sh
#
# Run by CI. When it fails, a library was added, dropped or swapped: bring
# the notices up to date, with the new library's own copyright line.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
notices="$root/THIRD-PARTY-NOTICES.md"

# Everything the library is built with, with sending answers switched on,
# on each system it has a panel for. PollBear itself is left out.
linked=$(
    for target in aarch64-apple-darwin x86_64-pc-windows-msvc; do
        cargo tree --manifest-path "$root/Cargo.toml" --locked -p pollbear \
            --features http -e normal --prefix none --format '{p}' --target "$target"
    done | awk '{ print $1 }' | grep -v '^pollbear$' | sort -u
)

# Every library the notices name: the first cell of each table row.
named=$(sed -n 's/^| `\([^`]*\)` |.*/\1/p' "$notices" | sort -u)

status=0
for library in $linked; do
    if ! printf '%s\n' "$named" | grep -qx "$library"; then
        echo "built with $library, which THIRD-PARTY-NOTICES.md does not name" >&2
        status=1
    fi
done
for library in $named; do
    if ! printf '%s\n' "$linked" | grep -qx "$library"; then
        echo "THIRD-PARTY-NOTICES.md names $library, which is no longer built in" >&2
        status=1
    fi
done

if [ "$status" -eq 0 ]; then
    echo "the notices name all $(printf '%s\n' "$linked" | wc -l | tr -d ' ') libraries PollBear is built with"
fi
exit "$status"
