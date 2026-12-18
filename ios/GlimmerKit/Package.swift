// swift-tools-version: 5.9
import PackageDescription

// Everything about talking to a Glimmer server and to a Twinkly string in
// setup mode that needs no screen, so it can be tested on a Mac.
let package = Package(
    name: "GlimmerKit",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [.library(name: "GlimmerKit", targets: ["GlimmerKit"])],
    targets: [
        .target(name: "GlimmerKit"),
        .testTarget(name: "GlimmerKitTests", dependencies: ["GlimmerKit"]),
    ]
)
