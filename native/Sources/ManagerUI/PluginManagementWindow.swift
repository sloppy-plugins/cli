import AppKit

@MainActor final class PluginManagementWindow: NSObject, NSWindowDelegate {
    let window: NSWindow
    let pluginsView: PluginsSettingsView
    init(view: PluginsSettingsView, autosaveName: String? = "Sloppy Plugins Management") {
        pluginsView = view
        window = AuxiliaryWindowStyle.makeWindow(title: "Sloppy Plugins Management", width: 900, minimumWidth: 640)
        super.init()
        let pane = SettingsPaneView(); pane.stack.addArrangedSubview(view); view.widthAnchor.constraint(equalTo: pane.stack.widthAnchor).isActive = true
        pane.stretchToViewport(view); window.contentView = pane; window.delegate = self
        if let autosaveName { window.setFrameAutosaveName(autosaveName) }
    }
    func show() { window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true) }
    func invalidate() { pluginsView.invalidate(); window.close() }
}
