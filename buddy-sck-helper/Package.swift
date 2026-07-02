// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "buddy-sck-helper",
    platforms: [.macOS(.v13)],
    targets: [
        .target(
            name: "ResamplerCore",
            path: "Sources/ResamplerCore"
        ),
        .executableTarget(
            name: "buddy-sck-helper",
            dependencies: ["ResamplerCore"],
            path: "Sources/buddy-sck-helper",
            linkerSettings: [
                .linkedFramework("ScreenCaptureKit"),
                .linkedFramework("CoreMedia"),
            ]
        ),
        .testTarget(
            name: "buddy-sck-helperTests",
            dependencies: ["ResamplerCore"],
            path: "Tests/buddy-sck-helperTests"
        ),
    ]
)
