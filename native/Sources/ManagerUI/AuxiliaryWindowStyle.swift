import AppKit

/// Shared geometry for Settings, Actions and Sessions. Heights are content points,
/// independent of the title bar or toolbar installed by a particular window.
enum AuxiliaryWindowStyle {
    static let minimumContentHeight: CGFloat = 360
    static let defaultContentHeight: CGFloat = 600
    static let paneInset: CGFloat = 16
    static let inspectorHorizontalInset: CGFloat = 12
    static let inspectorVerticalInset: CGFloat = 8
    static let rowInset: CGFloat = 6
    static let rowVerticalInset: CGFloat = 4
    static let rowSpacing: CGFloat = 2
    static let rowHeight: CGFloat = 30
    static let detailRowHeight: CGFloat = 44
    static let sectionHeight: CGFloat = 28
    static let settingsHorizontalInset: CGFloat = 40
    static let settingsVerticalInset: CGFloat = 28

    @MainActor static func makeWindow(title: String, width: CGFloat, minimumWidth: CGFloat,
                                     fullSizeContent: Bool = false) -> NSWindow {
        var style: NSWindow.StyleMask = [.titled, .closable, .miniaturizable, .resizable]
        if fullSizeContent { style.insert(.fullSizeContentView) }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: width, height: defaultContentHeight),
            styleMask: style, backing: .buffered, defer: false)
        window.title = title; window.isReleasedWhenClosed = false
        window.isOpaque = true; window.backgroundColor = .windowBackgroundColor
        window.level = .normal
        window.contentMinSize = NSSize(width: minimumWidth, height: minimumContentHeight)
        return window
    }

    @MainActor static func configure(_ table: NSTableView, in scroll: NSScrollView, detailed: Bool = false) {
        // Own the margins in one place; sourceList/inset styles add their own.
        table.style = .fullWidth
        table.rowHeight = detailed ? detailRowHeight : rowHeight
        table.intercellSpacing = .zero
        scroll.automaticallyAdjustsContentInsets = false
        scroll.contentInsets = NSEdgeInsetsZero
    }
}

@MainActor class AuxiliaryListCell: NSTableCellView {
    let name = NSTextField(labelWithString: "")
    let subtitle = NSTextField(labelWithString: "")
    let icon = NSImageView()

    init(name: String, subtitle: String? = nil, image: NSImage? = nil, iconSize: CGFloat = 24, accessories: [NSView] = []) {
        super.init(frame: .zero)
        self.name.stringValue = name
        self.name.font = .systemFont(ofSize: 13, weight: subtitle == nil ? .regular : .medium)
        self.subtitle.stringValue = subtitle ?? ""
        self.subtitle.font = .systemFont(ofSize: 11)
        self.subtitle.textColor = .secondaryLabelColor
        for label in [self.name, self.subtitle] {
            label.maximumNumberOfLines = 1; label.lineBreakMode = .byTruncatingTail
            label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        }
        textField = self.name
        let labels = NSStackView(views: subtitle == nil ? [self.name] : [self.name, self.subtitle])
        labels.orientation = .vertical; labels.alignment = .leading; labels.spacing = AuxiliaryWindowStyle.rowSpacing
        icon.image = image; icon.imageScaling = .scaleProportionallyDown
        let row = NSStackView(views: (image == nil ? [] : [icon]) + accessories + [labels])
        row.spacing = AuxiliaryWindowStyle.rowInset; row.alignment = .centerY
        row.translatesAutoresizingMaskIntoConstraints = false; addSubview(row)
        NSLayoutConstraint.activate([
            row.leadingAnchor.constraint(equalTo: leadingAnchor, constant: AuxiliaryWindowStyle.rowInset),
            row.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -AuxiliaryWindowStyle.rowInset),
            row.centerYAnchor.constraint(equalTo: centerYAnchor),
            row.topAnchor.constraint(greaterThanOrEqualTo: topAnchor, constant: AuxiliaryWindowStyle.rowVerticalInset),
            row.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -AuxiliaryWindowStyle.rowVerticalInset),
        ])
        if image != nil {
            icon.widthAnchor.constraint(equalToConstant: iconSize).isActive = true
            icon.heightAnchor.constraint(equalToConstant: iconSize).isActive = true
        }
        setAccessibilityLabel([name, subtitle].compactMap { $0 }.joined(separator: ", "))
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
}

/// A pinned navigation row with the same content geometry as a scrolling row.
@MainActor final class AuxiliaryNavigationButton: NSButton {
    init(title: String, symbol: String) {
        super.init(frame: .zero)
        self.title = title; isBordered = false; setButtonType(.pushOnPushOff)
        let cell = AuxiliaryListCell(name: title,
            image: NSImage(systemSymbolName: symbol, accessibilityDescription: nil), iconSize: 24)
        cell.translatesAutoresizingMaskIntoConstraints = false; addSubview(cell)
        NSLayoutConstraint.activate([
            cell.leadingAnchor.constraint(equalTo: leadingAnchor), cell.trailingAnchor.constraint(equalTo: trailingAnchor),
            cell.topAnchor.constraint(equalTo: topAnchor), cell.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        setAccessibilityLabel(title)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func hitTest(_ point: NSPoint) -> NSView? {
        super.hitTest(point) == nil ? nil : self
    }
    override func draw(_ dirtyRect: NSRect) {
        if state == .on {
            NSColor.unemphasizedSelectedContentBackgroundColor.setFill()
            bounds.fill()
        }
    }
}
