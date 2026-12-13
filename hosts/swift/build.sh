#!/bin/sh
# Build the SwiftUI example app against PollBear's C interface, then run it.
#
#   ./build.sh            build and run
#   ./build.sh selftest   build, run the scripted checks (the longer script),
#                         and exit
#   ./build.sh rules      build, then check the rule functions of the C
#                         interface over two runs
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
    selftest)
        # The checks print their report on standard output. This host also
        # prints, on standard error, every event its C callback is told
        # about. The checks click an answer and a score whether or not the
        # host has the keyboard, so both have to have come through C.
        # The longer script, because the score is only picked there.
        log=$(mktemp)
        status=0
        POLLBEAR_SELFTEST=1 POLLBEAR_SELFTEST_FULL=1 "$here/build/host-swift" 2>"$log" || status=$?
        cat "$log" >&2
        for told in "answered survey=selftest .*choice index=" "answered survey=selftest-score .*score=7"; do
            if ! grep -q "c-event: $told" "$log"; then
                echo "the C callback was not told: $told" >&2
                status=1
            fi
        done
        rm -f "$log"
        exit "$status"
        ;;
    rules)
        # The second run checks what the first one left on disk. Both keep
        # their notes in a temporary folder, which is removed afterwards.
        notes=$(mktemp -d)
        status=0
        POLLBEAR_RULES_CHECK=1 POLLBEAR_RULES_DIR="$notes" "$here/build/host-swift" || status=$?
        if [ "$status" -eq 0 ]; then
            POLLBEAR_RULES_CHECK=2 POLLBEAR_RULES_DIR="$notes" "$here/build/host-swift" || status=$?
        fi
        rm -rf "$notes"
        exit "$status"
        ;;
    *) exec "$here/build/host-swift" ;;
esac
