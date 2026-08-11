// swift-tools-version: 5.9
import PackageDescription

// One-shot helper that runs Apple's SpeechAnalyzer/SpeechTranscriber over a
// single audio file and streams JSON result lines to stdout. The Speech
// `SpeechAnalyzer` API is macOS 26+, but the package targets .v13 so it builds
// alongside the rest of the app; the executable guards with `#available` and
// exits cleanly on older hosts (the Rust factory also gates on macOS 26).
let package = Package(
    name: "buddy-speech-helper",
    platforms: [.macOS(.v13)],
    targets: [
        .executableTarget(
            name: "buddy-speech-helper",
            path: "Sources/buddy-speech-helper",
            linkerSettings: [
                .linkedFramework("AVFoundation"),
                .linkedFramework("Speech"),
                .linkedFramework("CoreMedia"),
            ]
        ),
    ]
)
