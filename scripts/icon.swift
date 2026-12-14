import AppKit

let destination = URL(fileURLWithPath: CommandLine.arguments[1])
let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".iconset")
try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: folder) }
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = size * scale
        let image = NSImage(size: NSSize(width: pixels, height: pixels))
        image.lockFocus()
        let bounds = NSRect(x: 0, y: 0, width: pixels, height: pixels)
        let shape = NSBezierPath(roundedRect: bounds.insetBy(dx: CGFloat(pixels) * 0.06, dy: CGFloat(pixels) * 0.06),
            xRadius: CGFloat(pixels) * 0.20, yRadius: CGFloat(pixels) * 0.20)
        NSGradient(starting: NSColor(srgbRed: 0.12, green: 0.40, blue: 0.72, alpha: 1),
            ending: NSColor(srgbRed: 0.02, green: 0.08, blue: 0.22, alpha: 1))!.draw(in: shape, angle: -90)
        let symbol = NSImage(systemSymbolName: "puzzlepiece.extension.fill", accessibilityDescription: nil)!
        let configuration = NSImage.SymbolConfiguration(pointSize: CGFloat(pixels) * 0.55, weight: .regular)
            .applying(.init(paletteColors: [.white]))
        symbol.withSymbolConfiguration(configuration)!.draw(in: bounds.insetBy(dx: CGFloat(pixels) * 0.23, dy: CGFloat(pixels) * 0.23))
        image.unlockFocus()
        let bitmap = NSBitmapImageRep(data: image.tiffRepresentation!)!
        try bitmap.representation(using: .png, properties: [:])!.write(to: folder.appendingPathComponent("icon_\(size)x\(size)\(scale == 2 ? "@2x" : "").png"))
    }
}
let process = Process(); process.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
process.arguments = ["-c", "icns", folder.path, "-o", destination.path]
try process.run(); process.waitUntilExit()
if process.terminationStatus != 0 { exit(process.terminationStatus) }
