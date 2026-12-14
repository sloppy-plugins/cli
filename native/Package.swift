// swift-tools-version: 5.9
import PackageDescription
import Foundation
let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
let libraries = ProcessInfo.processInfo.environment["SLOPPY_RUST_LIBRARY_PATH"] ?? root.appendingPathComponent("target/release").path
let shipping = ProcessInfo.processInfo.environment["SLOPPY_SHIPPING"] == "1"
let package = Package(name: "SloppyPluginsManagement", platforms: [.macOS(.v13)],
    products: [.executable(name: "SloppyPluginsManagement", targets: ["ManagerApp"])],
    targets: [.systemLibrary(name: "CSloppyManager"),
        .target(name: "ManagerUI", dependencies: ["CSloppyManager"],
            swiftSettings: shipping ? [.define("SLOPPY_SHIPPING")] : [],
            linkerSettings: [.unsafeFlags(["-L", libraries, "-lz", "-liconv", "-framework", "Security", "-framework", "SystemConfiguration"])]),
        .executableTarget(name: "ManagerApp", dependencies: ["ManagerUI"])])
