#!/bin/sh
# Build PollBear's C interface as an XCFramework for the Swift package: one
# static library for Apple Silicon and Intel Macs, with its header.
#
#   swift/build-xcframework.sh
#
# The result goes to swift/PollBearKit/PollBearFFI.xcframework, where
# Package.swift expects it. It needs both Rust targets:
#
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
work="$root/target/xcframework"
out="$here/PollBearKit/PollBearFFI.xcframework"

# Optimise the whole library as one piece, so that only what the C functions
# reach is kept. Unwinding stays on: PollBear relies on it to stop a panic
# from reaching the app.
export CARGO_PROFILE_RELEASE_LTO=fat
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s
# The oldest macOS that both kinds of Mac have in common.
export MACOSX_DEPLOYMENT_TARGET=11.0

cargo build --manifest-path "$root/Cargo.toml" --locked -p pollbear-ffi --release \
    --target aarch64-apple-darwin --target x86_64-apple-darwin --target-dir "$work"

rm -rf "$work/package"
mkdir -p "$work/package/slices" "$work/package/headers/PollBearFFI"
for arch in aarch64 x86_64; do
    cp "$work/$arch-apple-darwin/release/libpollbear_ffi.a" "$work/package/slices/$arch.a"
    # Rust's standard library comes with debug information, which is most of
    # the file. The app's own build would drop it anyway.
    strip -S "$work/package/slices/$arch.a" 2>/dev/null
done
lipo -create "$work/package/slices/aarch64.a" "$work/package/slices/x86_64.a" \
    -output "$work/package/libpollbear_ffi.a"

# The header, and the module map that lets Swift `import PollBearFFI`. They
# sit in a folder of their own so that they cannot collide with another
# library's module map in the same app.
cp "$root/crates/pollbear-ffi/include/pollbear.h" "$work/package/headers/PollBearFFI/"
cat > "$work/package/headers/PollBearFFI/module.modulemap" <<'EOF'
module PollBearFFI {
    header "pollbear.h"
    export *
}
EOF

rm -rf "$out"
xcodebuild -create-xcframework \
    -library "$work/package/libpollbear_ffi.a" \
    -headers "$work/package/headers" \
    -output "$out" >/dev/null

echo "built $out"
lipo -info "$out"/*/libpollbear_ffi.a
du -sh "$out" | awk '{print "size: " $1}'
