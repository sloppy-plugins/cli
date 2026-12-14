import AppKit

@MainActor enum PluginIcon {
    private static let cache = NSCache<NSString, NSImage>()
    static func image(_ uri: String?, fallback: String = "puzzlepiece.extension") -> NSImage? {
        if let uri, uri.hasPrefix("data:image/png;base64,"), uri.utf8.count <= 87_406 {
            cache.countLimit = 128
            if let image = cache.object(forKey: uri as NSString) { return image }
            if let data = Data(base64Encoded: String(uri.dropFirst(22))), data.count <= 65_536,
               let bitmap = NSBitmapImageRep(data: data), (1...256).contains(bitmap.pixelsWide),
               (1...256).contains(bitmap.pixelsHigh) {
                let image = NSImage(size: NSSize(width: bitmap.pixelsWide, height: bitmap.pixelsHigh))
                image.addRepresentation(bitmap); cache.setObject(image, forKey: uri as NSString)
                return image
            }
        }
        return NSImage(systemSymbolName: fallback, accessibilityDescription: nil)
    }
}
