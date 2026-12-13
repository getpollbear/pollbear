// swift-tools-version: 5.9
import Foundation
import PackageDescription

// The Swift package, for an app that adds PollBear by this repository's
// address. Its sources are in swift/PollBearKit, which is also a package of
// its own for swift/vendor.sh to copy into another project whole.

// PollBear itself is Rust, built ahead of time as one library for both kinds
// of Mac. A copy built here by swift/build-xcframework.sh is used when there
// is one, so that work on PollBear needs no release. Otherwise the copy
// built for this version and attached to its release is downloaded.
let builtHere = "swift/PollBearKit/PollBearFFI.xcframework"
let repository = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let library: Target =
    FileManager.default.fileExists(atPath: repository.appendingPathComponent(builtHere).path)
    ? .binaryTarget(name: "PollBearFFI", path: builtHere)
    : .binaryTarget(
        name: "PollBearFFI",
        // swift/package-release.sh writes these two lines when a release is
        // made. Until the first one they point at nothing.
        url: "https://github.com/getpollbear/pollbear/releases/download/v0.0.0/PollBearFFI.xcframework.zip",
        checksum: "0000000000000000000000000000000000000000000000000000000000000000"
    )

let package = Package(
    name: "PollBear",
    platforms: [.macOS(.v11)],
    products: [
        .library(name: "PollBearKit", targets: ["PollBearKit"])
    ],
    targets: [
        library,
        // The Swift face of it.
        .target(
            name: "PollBearKit",
            dependencies: ["PollBearFFI"],
            path: "swift/PollBearKit/Sources/PollBearKit",
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("Foundation"),
                .linkedFramework("CoreFoundation"),
                .linkedLibrary("objc"),
            ]
        ),
        .testTarget(
            name: "PollBearKitTests",
            dependencies: ["PollBearKit"],
            path: "swift/PollBearKit/Tests/PollBearKitTests"
        ),
    ]
)
