// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "OpenDive",
    platforms: [.macOS(.v26)],
    targets: [.executableTarget(name: "OpenDive", path: "Sources/OpenDive")],
    swiftLanguageModes: [.v5]
)
