#!/bin/sh
# Build the library for a release of the Swift package, and point the Swift
# package at it.
#
#   swift/package-release.sh 0.1.0
#
# It builds the library for both kinds of Mac, packs it as
# target/swift-release/PollBearFFI.xcframework.zip, and writes that file's
# address and checksum into the Package.swift at the top of the repository.
# The release itself is made by .github/workflows/release.yml, which runs
# this and then attaches the file to the release it drafts.
#
# The address leads nowhere until a release called v<version> has the file
# attached, so do not commit by hand what this writes.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
version=${1:?usage: swift/package-release.sh <version>, the one in Cargo.toml}
# Which manifest to write into. Only a test has a reason to name another.
manifest=${POLLBEAR_MANIFEST:-$root/Package.swift}
out="$root/target/swift-release"

# A version is three numbers, and it has to be the one the library has.
if ! expr "$version" : '[0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*$' >/dev/null; then
    echo "not a version: $version" >&2
    exit 1
fi
declared=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
if [ "$version" != "$declared" ]; then
    echo "Cargo.toml says the version is $declared, not $version" >&2
    exit 1
fi

# Where releases are kept: the address crates.io is given too.
repository=$(sed -n 's/^repository = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
if [ -z "$repository" ]; then
    echo "Cargo.toml names no repository" >&2
    exit 1
fi

"$here/build-xcframework.sh"

rm -rf "$out"
mkdir -p "$out"
zip="$out/PollBearFFI.xcframework.zip"
# Swift's package manager wants the framework's folder at the top of the
# file and nothing beside it, so the Mac's own file attributes are left out
# (-X); they would otherwise arrive as a second folder.
(cd "$here/PollBearKit" && zip -q -r -X "$zip" PollBearFFI.xcframework)
checksum=$(shasum -a 256 "$zip" | awk '{ print $1 }')
url="$repository/releases/download/v$version/PollBearFFI.xcframework.zip"

# The two lines of the manifest that say where the library is.
sed -i '' \
    -e "s|^        url: \".*\",\$|        url: \"$url\",|" \
    -e "s|^        checksum: \".*\"\$|        checksum: \"$checksum\"|" \
    "$manifest"
if ! grep -q "url: \"$url\"," "$manifest" || ! grep -q "checksum: \"$checksum\"" "$manifest"; then
    echo "could not write the library's address into $manifest" >&2
    exit 1
fi

cat > "$out/notes.md" <<NOTES
The library behind the Swift package: PollBear $version for Apple Silicon and Intel Macs, macOS 11 or later.

Add PollBear to an app by this repository's address and the file below is downloaded for you. There is nothing to build and no need for Rust.

SHA-256 of \`PollBearFFI.xcframework.zip\`: \`$checksum\`
NOTES

echo "packed $zip"
echo "address: $url"
echo "checksum: $checksum"
