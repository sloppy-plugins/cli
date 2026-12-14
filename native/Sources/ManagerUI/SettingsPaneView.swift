import AppKit

@MainActor final class SettingsPaneView: NSView {
    override var isFlipped: Bool { true }
    let scrollView = NSScrollView()
    let stack = NSStackView()
    override var isOpaque: Bool { true }
    private var insetConstraints: [NSLayoutConstraint] = []
    private var viewportFills: [NSLayoutConstraint] = []
    private var minimumWidth: NSLayoutConstraint?

    override init(frame: NSRect) {
        super.init(frame: frame)
        scrollView.frame = bounds
        scrollView.autoresizingMask = [.width, .height]
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.drawsBackground = false
        scrollView.contentView.drawsBackground = false
        addSubview(scrollView)
        let document = SettingsDocumentView()
        document.translatesAutoresizingMaskIntoConstraints = false
        scrollView.documentView = document
        stack.orientation = .vertical; stack.alignment = .leading; stack.spacing = 14
        stack.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(stack)
        let width = document.widthAnchor.constraint(equalTo: scrollView.contentView.widthAnchor)
        width.priority = .defaultHigh
        insetConstraints = [
            stack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: AuxiliaryWindowStyle.settingsHorizontalInset),
            stack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -AuxiliaryWindowStyle.settingsHorizontalInset),
            stack.topAnchor.constraint(equalTo: document.topAnchor, constant: AuxiliaryWindowStyle.settingsVerticalInset),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: document.bottomAnchor, constant: -AuxiliaryWindowStyle.settingsVerticalInset),
        ]
        let minimumWidth = document.widthAnchor.constraint(greaterThanOrEqualToConstant: 624)
        self.minimumWidth = minimumWidth
        let preferredHeight = document.heightAnchor.constraint(equalTo: scrollView.contentView.heightAnchor)
        preferredHeight.priority = .init(249)
        NSLayoutConstraint.activate(insetConstraints + [width, minimumWidth,
            document.heightAnchor.constraint(greaterThanOrEqualTo: scrollView.contentView.heightAnchor), preferredHeight])
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func setContentInsets(horizontal: CGFloat, vertical: CGFloat, minimumWidth: CGFloat) {
        insetConstraints[0].constant = horizontal; insetConstraints[1].constant = -horizontal
        insetConstraints[2].constant = vertical; insetConstraints[3].constant = -vertical
        self.minimumWidth?.constant = minimumWidth
        viewportFills.forEach { $0.constant = -2 * vertical }
    }

    func stretchToViewport(_ view: NSView) {
        let fill = view.heightAnchor.constraint(equalTo: scrollView.contentView.heightAnchor, constant: insetConstraints[3].constant - insetConstraints[2].constant)
        fill.priority = .defaultLow; fill.isActive = true
        viewportFills.append(fill)
    }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.windowBackgroundColor.setFill(); bounds.fill()
    }
}


@MainActor private final class SettingsDocumentView: NSView { override var isFlipped: Bool { true } }
