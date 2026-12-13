#!/bin/sh
# Copy the Swift package, with a freshly built library, into another project.
# For an app that cannot fetch the package from the PollBear repository.
#
#   swift/vendor.sh /path/to/app/Packages/PollBearKit
#
# The folder is replaced whole, so give it one of its own.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
dest=${1:?usage: swift/vendor.sh <destination folder>}

# Only ever replace an earlier copy made by this script.
if [ -d "$dest" ] && [ -n "$(ls -A "$dest")" ] && [ ! -f "$dest/SOURCE" ]; then
    echo "$dest has other things in it; refusing to replace it" >&2
    exit 1
fi

"$here/build-xcframework.sh"

mkdir -p "$dest"
rsync -a --delete --exclude .build --exclude .swiftpm "$here/PollBearKit/" "$dest/"
# The copy leaves the repository, so the licence goes with it, and so do
# the notices of what the library is built with.
cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/THIRD-PARTY-NOTICES.md" "$dest/"

commit=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo "unknown")
changed=$(git -C "$root" status --porcelain 2>/dev/null | grep -vc '^??' || true)
{
    if [ "$changed" = "0" ]; then
        echo "PollBear $commit"
    else
        echo "PollBear $commit, plus changes not committed there yet"
    fi
    echo "Copied here by swift/vendor.sh in the PollBear repository."
    echo "Do not edit this folder: change PollBear and copy it again."
} > "$dest/SOURCE"

echo "copied to $dest"
cat "$dest/SOURCE" | head -1
