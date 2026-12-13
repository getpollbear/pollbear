// swift-tools-version: 5.9
import PackageDescription

// The Swift package as a folder of its own, with its library beside it:
// what swift/vendor.sh copies into another project. An app that adds
// PollBear by the repository's address uses the Package.swift at the top of
// the repository instead, which builds these same sources.

let package = Package(
    name: "PollBearKit",
    platforms: [.macOS(.v11)],
    products: [
        .library(name: "PollBearKit", targets: ["PollBearKit"])
    ],
    targets: [
        // PollBear itself: the Rust library behind its C interface. Built by
        // swift/build-xcframework.sh in the PollBear repository.
        .binaryTarget(name: "PollBearFFI", path: "PollBearFFI.xcframework"),
        // The Swift face of it.
        .target(
            name: "PollBearKit",
            dependencies: ["PollBearFFI"],
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("Foundation"),
                .linkedFramework("CoreFoundation"),
                .linkedLibrary("objc"),
            ]
        ),
        .testTarget(name: "PollBearKitTests", dependencies: ["PollBearKit"]),
    ]
)
