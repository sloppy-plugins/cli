import AppKit

@MainActor private final class PluginManagementDelegate: NSObject, NSApplicationDelegate {
    private var service: NativePluginManager?
    private var controller: PluginManagementWindow?
    private var testRoot: URL?
    func applicationDidFinishLaunching(_ notification: Notification) {
        do {
            guard let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
                throw ServiceError.message("Application Support is unavailable.")
            }
            #if SLOPPY_SHIPPING
            let root = support.appendingPathComponent("Sloppy")
            #else
            let checking = CommandLine.arguments.contains("--validate-management")
            let root = checking ? FileManager.default.temporaryDirectory.appendingPathComponent("sloppy-management-check-" + UUID().uuidString) : support.appendingPathComponent("Sloppy")
            if checking { testRoot = root }
            #endif
            let connection = ProcessInfo.processInfo.environment["SLOPPY_CONNECTION_FILE"].map { URL(fileURLWithPath: $0) } ?? root.appendingPathComponent("connection.json")
            let service = try NativePluginManager(connectionFile: connection, managementDirectory: root)
            self.service = service
            let view = PluginsSettingsView(backend: { request in
                guard let reply = try service.call(request) as? [String: Any] else { throw ServiceError.message("Invalid management response.") }
                return reply
            }, readActions: { try service.call(["op": "manager_actions"]) }, didCommit: {})
            #if SLOPPY_SHIPPING
            controller = PluginManagementWindow(view: view, autosaveName: "Sloppy Plugins Management")
            controller?.show()
            #else
            controller = PluginManagementWindow(view: view, autosaveName: checking ? nil : "Sloppy Plugins Management")
            if checking {
                let snapshot = try service.call(["op": "plugins_snapshot"]) as? [String: Any]
                guard (snapshot?["installed"] as? [Any])?.isEmpty == true,
                      controller?.window.contentMinSize.height == 360 else { throw ServiceError.message("Management app did not create an isolated, responsive window.") }
                controller?.window.setContentSize(NSSize(width: 720, height: 360))
                controller?.window.contentView?.layoutSubtreeIfNeeded()
                guard !FileManager.default.fileExists(atPath: root.appendingPathComponent("connection.json").path) else { throw ServiceError.message("The management app started a receiver server.") }
                print("Standalone management app passed: shared backend, isolated registry, 360-point layout and no second receiver.")
                NSApp.terminate(nil)
            } else { controller?.show() }
            #endif
        } catch {
            if testRoot != nil { fputs("Management check failed: \(error)\n", stderr); exit(EXIT_FAILURE) }
            let alert = NSAlert(); alert.messageText = "Sloppy Plugins Management"; alert.informativeText = error.localizedDescription
            alert.runModal(); NSApp.terminate(nil)
        }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool { controller?.show(); return true }
    func applicationWillTerminate(_ notification: Notification) { controller?.invalidate(); controller = nil; service = nil; if let testRoot { try? FileManager.default.removeItem(at: testRoot) } }
}

public func runPluginManagementApplication() {
    MainActor.assumeIsolated {
        let app = NSApplication.shared
        let delegate = PluginManagementDelegate()
        app.delegate = delegate; app.setActivationPolicy(.regular)
        let menu = NSMenu(), appItem = NSMenuItem(), editItem = NSMenuItem(title: "Edit", action: nil, keyEquivalent: "")
        let appMenu = NSMenu(); appMenu.addItem(withTitle: "Quit Sloppy Plugins Management", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu; menu.addItem(appItem)
        let edit = NSMenu(title: "Edit")
        for (title, action, key) in [("Cut", #selector(NSText.cut(_:)), "x"), ("Copy", #selector(NSText.copy(_:)), "c"), ("Paste", #selector(NSText.paste(_:)), "v"), ("Select All", #selector(NSText.selectAll(_:)), "a")] {
            edit.addItem(withTitle: title, action: action, keyEquivalent: key)
        }
        editItem.submenu = edit; menu.addItem(editItem); app.mainMenu = menu
        app.run()
    }
}
