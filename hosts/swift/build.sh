#!/bin/sh
# Build the SwiftUI spike host against PollBear's C interface, then run it.
#
#   ./build.sh            build and run
#   ./build.sh selftest   build, run the scripted checks, and exit
#   ./build.sh build      build only
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

# The selftest feature adds the entry points this host uses for its scripted
# checks; a real app would leave it off.
cargo build --manifest-path "$root/Cargo.toml" -p pollbear-ffi --release --features selftest

mkdir -p "$here/build"
swiftc -O -parse-as-library -Xcc -DPOLLBEAR_SELFTEST \
    -import-objc-header "$root/crates/pollbear-ffi/include/pollbear.h" \
    "$here/main.swift" \
    "$root/target/release/libpollbear_ffi.a" \
    -o "$here/build/host-swift"

case "${1:-run}" in
    build) ;;
    selftest) POLLBEAR_SELFTEST=1 exec "$here/build/host-swift" ;;
    *) exec "$here/build/host-swift" ;;
esac
