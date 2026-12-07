// swift-tools-version:6.0
import PackageDescription

let swiftSettings: [SwiftSetting] = [.swiftLanguageMode(.v5)]

let package = Package(
    name: "Recordify",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "Recordify", targets: ["Recordify"]),
        .executable(name: "recordify-selftest", targets: ["RecordifySelfTest"]),
    ],
    targets: [
        .target(name: "RecordifyCore", swiftSettings: swiftSettings),
        .executableTarget(
            name: "Recordify",
            dependencies: ["RecordifyCore"],
            exclude: ["Info.plist"],
            swiftSettings: swiftSettings
        ),
        .executableTarget(
            name: "RecordifySelfTest",
            dependencies: ["RecordifyCore"],
            swiftSettings: swiftSettings
        ),
        .testTarget(
            name: "RecordifyCoreTests",
            dependencies: ["RecordifyCore"],
            swiftSettings: swiftSettings
        ),
    ]
)
