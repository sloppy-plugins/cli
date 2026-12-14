import AppKit

/// The manager's workers own downloads/setup. This view only polls snapshots and
/// presents a concrete migration review before publishing a prepared version.
@MainActor private final class PluginSettingsButton: NSButton { var payload: Any? }

@MainActor final class PluginsSettingsView: NSView, NSTableViewDataSource, NSTableViewDelegate, NSSearchFieldDelegate {
    private let backend: ([String: Any]) throws -> [String: Any]
    private let readActions: () throws -> Any
    private let didCommit: () throws -> Void
    var canChangeActions: (() -> Bool)?
    let mode = NSSegmentedControl(labels: ["Installed", "Browse", "Catalogues"], trackingMode: .selectOne, target: nil, action: nil)
    let search = NSSearchField()
    let table = NSTableView()
    let splitController = NSSplitViewController()
    var split: NSSplitView { splitController.splitView }
    let load = NSButton(title: "Load Local…", target: nil, action: nil)
    let refresh = NSButton(title: "Refresh Catalogues", target: nil, action: nil)
    let addCatalogue = NSButton(title: "Add Catalogue…", target: nil, action: nil)
    private let sync = NSButton(title: "Register with Sloppy…", target: nil, action: nil)
    private let registrationStatus = NSTextField(wrappingLabelWithString: "")
    private let detail = NSStackView()
    private let status = NSTextField(wrappingLabelWithString: "")
    private let phase = NSTextField(wrappingLabelWithString: "")
    private let spinner = NSProgressIndicator()
    private let cancel = NSButton(title: "Cancel", target: nil, action: nil)
    private let detailsButton = NSButton(title: "Show Details", target: nil, action: nil)
    private let details = NSTextView()
    private let detailsScroll = NSScrollView()
    private let download = NSButton(title: "Install Missing Dependency…", target: nil, action: nil)
    private var downloadURL: URL?
    private var snapshot: [String: Any] = [:]
    private var rows: [[String: Any]] = []
    private var signature = ""
    private var timer: Timer?
    private var handledJobs: Set<String> = []
    private var replacement: [String: String] = [:]
    private var scopes: [String: URL] = [:]
    private var lastRequest: [String: Any]?
    private var retryFrom: String?
    private var selectedVersions: [String: String] = [:]
    private let retry = NSButton(title: "Try Again", target: nil, action: nil)
    private var activeJob: String?
    private var retryScope: URL?

    init(backend: @escaping ([String: Any]) throws -> [String: Any], readActions: @escaping () throws -> Any, didCommit: @escaping () throws -> Void) {
        self.backend = backend; self.readActions = readActions; self.didCommit = didCommit
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        let stack = NSStackView(); stack.orientation = .vertical; stack.alignment = .leading; stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false; addSubview(stack)
        NSLayoutConstraint.activate([stack.leadingAnchor.constraint(equalTo: leadingAnchor), stack.trailingAnchor.constraint(equalTo: trailingAnchor), stack.topAnchor.constraint(equalTo: topAnchor), stack.bottomAnchor.constraint(equalTo: bottomAnchor)])
        let title = NSTextField(labelWithString: "Plugins"); title.font = .systemFont(ofSize: 18, weight: .semibold)
        stack.addArrangedSubview(title)
        for (button, selector) in [(load, #selector(loadUnpacked(_:))), (refresh, #selector(refreshCatalogues(_:))), (addCatalogue, #selector(addSource(_:)))] { button.target = self; button.action = selector }
        let toolbar = NSStackView(views: [refresh, addCatalogue, load]); toolbar.spacing = 8; stack.addArrangedSubview(toolbar)
        sync.target = self; sync.action = #selector(syncRegistrations(_:)); sync.isHidden = true
        registrationStatus.textColor = .secondaryLabelColor; registrationStatus.isHidden = true
        let registrations = NSStackView(views: [registrationStatus, sync]); registrations.spacing = 8; stack.addArrangedSubview(registrations)
        registrations.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        registrationStatus.setContentHuggingPriority(.defaultLow, for: .horizontal)
        mode.selectedSegment = 0; mode.target = self; mode.action = #selector(changeMode(_:)); search.delegate = self; search.placeholderString = "Search plugins or catalogues"
        let controls = NSStackView(views: [mode, search]); controls.spacing = 12; stack.addArrangedSubview(controls)
        search.setContentHuggingPriority(.defaultLow, for: .horizontal); search.widthAnchor.constraint(greaterThanOrEqualToConstant: 120).isActive = true
        split.isVertical = true; split.dividerStyle = .thin
        split.translatesAutoresizingMaskIntoConstraints = false
        let list = NSScrollView(); list.hasVerticalScroller = true; list.borderType = .bezelBorder
        let column = NSTableColumn(identifier: .init("plugin")); column.resizingMask = .autoresizingMask; table.addTableColumn(column)
        table.headerView = nil; table.dataSource = self; table.delegate = self; table.allowsEmptySelection = false
        list.documentView = table; AuxiliaryWindowStyle.configure(table, in: list, detailed: true); table.setAccessibilityLabel("Plugins and catalogues")
        let right = SettingsPaneView()
        right.setContentInsets(horizontal: AuxiliaryWindowStyle.inspectorHorizontalInset, vertical: AuxiliaryWindowStyle.inspectorVerticalInset, minimumWidth: 250)
        detail.orientation = .vertical; detail.alignment = .leading; detail.spacing = 12
        detail.translatesAutoresizingMaskIntoConstraints = false
        right.stack.addArrangedSubview(detail)
        detail.widthAnchor.constraint(equalTo: right.stack.widthAnchor).isActive = true
        let listController = NSViewController(); listController.view = list
        let listItem = NSSplitViewItem(viewController: listController); listItem.minimumThickness = 170; listItem.maximumThickness = 480; listItem.holdingPriority = .init(251)
        splitController.addSplitViewItem(listItem)
        let detailController = NSViewController(); detailController.view = right
        let detailItem = NSSplitViewItem(viewController: detailController); detailItem.minimumThickness = 250
        splitController.addSplitViewItem(detailItem)
        let splitContainer = splitController.view
        split.isVertical = true; split.dividerStyle = .thin
        stack.addArrangedSubview(splitContainer); splitContainer.heightAnchor.constraint(greaterThanOrEqualToConstant: 150).isActive = true
        splitContainer.setContentHuggingPriority(.init(1), for: .vertical)
        setContentHuggingPriority(.init(1), for: .vertical)
        spinner.style = .spinning; spinner.controlSize = .small; spinner.isDisplayedWhenStopped = false
        cancel.target = self; cancel.action = #selector(cancelPluginOperation(_:)); retry.target = self; retry.action = #selector(retryOperation(_:))
        let progress = NSStackView(views: [spinner, phase, cancel, retry]); progress.alignment = .centerY; progress.spacing = 8
        phase.setContentHuggingPriority(.defaultLow, for: .horizontal); stack.addArrangedSubview(progress)
        status.maximumNumberOfLines = 4; status.lineBreakMode = .byTruncatingTail; phase.maximumNumberOfLines = 2; status.textColor = .systemRed; status.isSelectable = true; status.isHidden = true; stack.addArrangedSubview(status)
        download.target = self; download.action = #selector(openDependency(_:)); download.isHidden = true; stack.addArrangedSubview(download)
        detailsButton.target = self; detailsButton.action = #selector(toggleDetails(_:)); detailsButton.isHidden = true; stack.addArrangedSubview(detailsButton)
        details.autoresizingMask = [.width]; details.isHorizontallyResizable = false; details.textContainer?.widthTracksTextView = true; details.isEditable = false; details.isSelectable = true; details.font = .monospacedSystemFont(ofSize: 11, weight: .regular); details.isRichText = false
        detailsScroll.documentView = details; detailsScroll.hasVerticalScroller = true; detailsScroll.borderType = .bezelBorder; detailsScroll.isHidden = true
        detailsScroll.heightAnchor.constraint(equalToConstant: 95).isActive = true; stack.addArrangedSubview(detailsScroll)
        for view in [toolbar, controls, splitContainer, progress, status, detailsScroll] { view.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
        cancel.isHidden = true; retry.isHidden = true
        do {
            let catalogueFile = Bundle.main.resourceURL?.appendingPathComponent("plugin-catalogue.json")
            let configured = catalogueFile.flatMap { try? Data(contentsOf: $0) }.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: String] }?["default_url"]
            var configuration: [String: Any] = ["op": "plugins_configure"]
            if let defaultURL = ProcessInfo.processInfo.environment["SLOPPY_DEFAULT_CATALOGUE"] ?? configured { configuration["default_catalogue"] = defaultURL }
            _ = try call(configuration)
            try poll()
        } catch { show(error) }
        let timer = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in MainActor.assumeIsolated {
            guard let self, self.window?.isVisible == true, !self.isHiddenOrHasHiddenAncestor || self.activeJob != nil else { return }
            do { try self.poll() } catch { self.show(error) }
        }}
        RunLoop.main.add(timer, forMode: .common); self.timer = timer
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    func invalidate() { timer?.invalidate(); timer = nil; for url in scopes.values { url.stopAccessingSecurityScopedResource() }; scopes.removeAll(); retryScope?.stopAccessingSecurityScopedResource(); retryScope = nil }
    private func call(_ body: [String: Any]) throws -> [String: Any] { try backend(body) }
    private func values(_ key: String) -> [[String: Any]] { snapshot[key] as? [[String: Any]] ?? [] }
    private func string(_ value: [String: Any], _ key: String) -> String { value[key] as? String ?? "" }
    private func descriptor(_ value: [String: Any]) -> [String: Any] { ((value["manifest"] ?? (value["release"] as? [String: Any])?["manifest"]) as? [String: Any])?["plugin"] as? [String: Any] ?? [:] }
    private func rowID(_ row: [String: Any]) -> String { string(row, "row_id") }
    private var selected: [String: Any]? { rows.indices.contains(table.selectedRow) ? rows[table.selectedRow] : nil }
    private func show(_ error: Error) { status.stringValue = error.localizedDescription; status.isHidden = false }
    private func show(_ message: String) { status.stringValue = message; status.isHidden = false }
    func poll() throws {
        let update = try call(["op": "plugins_poll", "signature": signature])
        if update["changed"] as? Bool == true {
            snapshot = update; signature = update["signature"] as? String ?? ""; reloadRows()
        } else { snapshot["jobs"] = update["jobs"] }
        let pending = update["pending_registrations"] as? Int ?? 0
        registrationStatus.stringValue = "\(pending) plugin registration\(pending == 1 ? "" : "s") waiting for Sloppy. Pair with `sloppy pair` in Terminal if needed."
        registrationStatus.isHidden = pending == 0; sync.isHidden = pending == 0
        let jobs = values("jobs")
        let job = jobs.first(where: { ["running", "ready"].contains(string($0, "state")) }) ?? jobs.last
        guard let job else { phase.stringValue = ""; cancel.isHidden = true; spinner.stopAnimation(nil); return }
        let id = string(job, "id"), state = string(job, "state")
        let phaseTitle = string(job, "phase")
        let latest = string(job, "detail").split(separator: "\n").last(where: { !$0.hasPrefix("{") }).map { String($0.prefix(180)) }
        phase.stringValue = phaseTitle + (state == "running" ? latest.map { "\n" + $0 } ?? "" : ""); cancel.isHidden = !["running", "ready"].contains(state)
        activeJob = cancel.isHidden ? nil : id
        load.isEnabled = cancel.isHidden; refresh.isEnabled = cancel.isHidden; addCatalogue.isEnabled = cancel.isHidden
        if state == "running" { spinner.startAnimation(nil) } else { spinner.stopAnimation(nil) }
        let text = string(job, "detail"); if details.string != text { details.string = text }
        detailsButton.isHidden = text.isEmpty
        retry.isHidden = !((state == "failed" && lastRequest != nil) || (state == "ready" && handledJobs.contains(id)))
        retry.title = state == "ready" ? "Review Changes…" : "Try Again"
        downloadURL = (job["dependency_url"] as? String).flatMap(URL.init(string:)); download.isHidden = downloadURL == nil
        if state == "failed", let error = job["error"] as? String { show(error) }
        if state == "failed", let url = scopes.removeValue(forKey: id) { retryScope = url }
        if ["ready", "cancelled", "succeeded"].contains(state), let url = scopes.removeValue(forKey: id) { url.stopAccessingSecurityScopedResource() }
        if state == "ready", !handledJobs.contains(id) {
            handledJobs.insert(id)
            DispatchQueue.main.async { [weak self] in self?.finishPrepared(id) }
        }
    }
    private func reloadRows() {
        let previous = selected.map(rowID); let query = search.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        switch mode.selectedSegment {
        case 0:
            rows = values("installed").map { record in var row = record; let plugin = descriptor(record); row["row_id"] = record["selector"]; row["title"] = plugin["name"]; row["subtitle"] = string(plugin, "version") + (record["update_available"] as? Bool == true ? " · Update available" : ""); return row }
        case 1:
            var seen: Set<String> = []
            rows = values("releases").filter { seen.insert(string($0, "catalogue_id") + ":" + string($0, "plugin_id")).inserted }.map { release in var row = release; row["row_id"] = string(release, "catalogue_id") + ":" + string(release, "plugin_id"); row["title"] = release["name"]; row["subtitle"] = release["catalogue_name"]; return row }
        default:
            rows = values("catalogues").map { source in var row = source; row["row_id"] = source["id"]; row["title"] = (source["catalogue"] as? [String: Any])?["name"] ?? "Catalogue"; row["subtitle"] = source["error"] as? String ?? source["url"]; return row }
        }
        rows = rows.filter { query.isEmpty || [string($0, "title"), string($0, "subtitle"), string($0, "description")].joined(separator: " ").localizedCaseInsensitiveContains(query) }
            .sorted { string($0, "title").localizedStandardCompare(string($1, "title")) == .orderedAscending }
        table.reloadData()
        if let index = rows.firstIndex(where: { rowID($0) == previous }) { table.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false) }
        else if !rows.isEmpty { table.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false) }
        rebuildDetail()
    }
    func numberOfRows(in tableView: NSTableView) -> Int { rows.count }
    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let cell = AuxiliaryListCell(name: string(rows[row], "title"), subtitle: string(rows[row], "subtitle"),
            image: PluginIcon.image(rows[row]["display_icon"] as? String ?? descriptor(rows[row])["icon"] as? String, fallback: mode.selectedSegment == 2 ? "books.vertical" : "puzzlepiece.extension"))
        if rows[row]["update_available"] as? Bool == true { cell.subtitle.textColor = .controlAccentColor }
        return cell
    }
    func tableViewSelectionDidChange(_ notification: Notification) { rebuildDetail() }
    func controlTextDidChange(_ obj: Notification) { reloadRows() }
    private func label(_ text: String, heading: Bool = false) {
        let label = NSTextField(wrappingLabelWithString: text); label.isSelectable = true; label.font = .systemFont(ofSize: heading ? 17 : 12, weight: heading ? .semibold : .regular)
        detail.addArrangedSubview(label); label.widthAnchor.constraint(equalTo: detail.widthAnchor).isActive = true
    }
    private func button(_ title: String, action: Selector, payload: Any? = nil) -> NSButton {
        let button = PluginSettingsButton(title: title, target: self, action: action); button.payload = payload; detail.addArrangedSubview(button); return button
    }
    private func rebuildDetail() {
        for child in detail.arrangedSubviews { detail.removeArrangedSubview(child); child.removeFromSuperview() }
        guard let row = selected else { label(mode.selectedSegment == 0 ? "No plugins installed. Browse a catalogue or load a plugin folder." : "No matching entries. Refresh catalogues or add a catalogue link."); return }
        label(string(row, "title"), heading: true)
        if mode.selectedSegment == 2 {
            label(string(row, "url"))
            if let catalogue = row["catalogue"] as? [String: Any] { label(string(catalogue, "description")); label("\((catalogue["plugins"] as? [Any])?.count ?? 0) plugins") }
            if let error = row["error"] as? String { label("Refresh failed: " + error) }
            if let date = row["updated_at_ms"] as? Double { label("Last refreshed " + Date(timeIntervalSince1970: date / 1000).formatted()) }
            _ = button("Open Repository", action: #selector(openRepository(_:)), payload: row["url"])
            _ = button("Remove Catalogue…", action: #selector(removeSource(_:)), payload: row["id"])
            label("Removing a catalogue keeps its installed plugins and saved actions.")
            return
        }
        if mode.selectedSegment == 0 {
            let manifest = row["manifest"] as? [String: Any] ?? [:]; let plugin = descriptor(row)
            label(string(plugin, "description")); label("Version " + string(plugin, "version"))
            showPackageSource((row["source"] as? [String: Any])?["package"] as? [String: Any])
            let enabled = NSButton(checkboxWithTitle: "Enable plugin", target: self, action: #selector(toggleEnabled(_:))); enabled.state = row["enabled"] as? Bool == true ? .on : .off; enabled.identifier = .init(string(row, "selector")); detail.addArrangedSubview(enabled)
            if row["default"] as? Bool == true { label("Default version for sloppy " + string(plugin, "id")) }
            else { _ = button("Use as Default", action: #selector(setDefault(_:)), payload: row["selector"]) }
            _ = button("Show Installed Files", action: #selector(showFolder(_:)), payload: row["directory"])
            if manifest["background"] != nil {
                _ = button(row["running"] as? Bool == true ? "Stop Plugin" : "Start Plugin", action: #selector(toggleRunning(_:)), payload: row)
            } else {
                label("Launch with sloppy " + string(row, "selector") + " from your terminal or originating application.")
            }
            if let error = row["last_run_error"] as? String { label("Last run: " + error) }
            showManifest(manifest)
            let choices = versionChoices(pluginID: string(plugin, "id"), excluding: string(plugin, "version"))
            if !choices.isEmpty {
                label(row["update_available"] as? Bool == true ? "A newer version is available." : "Change to another version")
                let popup = makeVersionPicker(choices, key: rowID(row), preferred: (row["latest"] as? [String: Any]).map(choiceID))
                popup.identifier = .init("replacement-version")
                _ = button(row["update_available"] as? Bool == true ? "Update…" : "Change Version…", action: #selector(updatePlugin(_:)), payload: popup)
            }
            _ = button("Remove Plugin…", action: #selector(removePlugin(_:)), payload: row["selector"])
        } else {
            label(string(row, "description"))
            let choices = values("releases").filter { string($0, "plugin_id") == string(row, "plugin_id") && string($0, "catalogue_id") == string(row, "catalogue_id") }.sorted { version($0).localizedStandardCompare(version($1)) == .orderedDescending }
            let latest = choices.first(where: { $0["latest"] as? Bool == true })
            let popup = makeVersionPicker(choices, key: rowID(row), preferred: latest.map(choiceID)); popup.identifier = .init("install-version")
            let chosen = popup.selectedItem?.representedObject as? [String: Any] ?? [:]
            showPackageSource((chosen["release"] as? [String: Any])?["source"] as? [String: Any], repository: string(chosen, "repository"))
            let manifest = (chosen["release"] as? [String: Any])?["manifest"] as? [String: Any] ?? [:]
            showManifest(manifest)
            let installed = values("installed").contains { string($0, "selector") == string(row, "plugin_id") + "@" + version(chosen) }
            let add = button(installed ? "Installed" : "Add Plugin…", action: #selector(installPlugin(_:)), payload: popup); add.isEnabled = !installed && !choices.isEmpty
            _ = button("Open Repository", action: #selector(openRepository(_:)), payload: row["repository"])
        }
    }
    private func packageSourceName(_ source: [String: Any]) -> String? {
        switch string(source, "kind") {
        case "npm": return "npm · " + string(source, "package")
        case "pypi": return "PyPI · " + string(source, "project")
        default: return nil
        }
    }
    private func showPackageSource(_ source: [String: Any]?, repository: String? = nil) {
        if let source, let name = packageSourceName(source) { label("Source: " + name) }
        else if let repository, !repository.isEmpty { label("Source: " + repository) }
    }
    private func showManifest(_ manifest: [String: Any]) {
        if let dependencies = manifest["dependencies"] as? [[String: Any]], !dependencies.isEmpty { label("Requires " + dependencies.map { string($0, "runtime").capitalized + " " + string($0, "minimum_version") + "+" }.joined(separator: ", ")) }
        if let initialization = manifest["initialization"] as? [[String: Any]], !initialization.isEmpty { label("Setup: " + initialization.map { step in
            switch string(step, "kind") {
            case "python_venv": return "create a private Python environment and install dependencies"
            case "npm_install": return "install Node.js dependencies"
            default:
                let command = ([string(step, "program")] + (step["arguments"] as? [String] ?? [])).joined(separator: " ")
                if let path = step["if_missing"] as? String { return command + " (only if " + path + " is missing)" }
                return command
            }
        }.joined(separator: "; ")) }
        if let packaged = manifest["actions"] as? [String: Any], let catalog = packaged["catalog"] as? [String: Any], let definitions = catalog["actions"] as? [[String: Any]], !definitions.isEmpty {
            label("Provides " + String(definitions.count) + " actions")
            for action in definitions { label("• " + string(action, "title") + (string(action, "interaction") == "input_bubble" ? " · asks for input" : "")) }
        }
    }
    private func version(_ choice: [String: Any]) -> String { (choice["release"] as? [String: Any])?["version"] as? String ?? (descriptor(choice)["version"] as? String ?? "") }
    private func choiceID(_ choice: [String: Any]) -> String { string(choice, "catalogue_id") + ":" + version(choice) + ":" + string(choice, "selector") }
    private func versionChoices(pluginID: String, excluding: String) -> [[String: Any]] {
        let installed = values("installed").filter { string(descriptor($0), "id") == pluginID && string(descriptor($0), "version") != excluding }
        let releases = values("releases").filter { string($0, "plugin_id") == pluginID && version($0) != excluding }
        return (installed + releases).sorted { version($0).localizedStandardCompare(version($1)) == .orderedDescending }
    }
    private func makeVersionPicker(_ choices: [[String: Any]], key: String, preferred: String?) -> NSPopUpButton {
        let popup = NSPopUpButton(); popup.target = self; popup.action = #selector(changeVersion(_:)); popup.identifier = .init(key)
        for choice in choices {
            popup.addItem(withTitle: version(choice) + " · " + (choice["selector"] != nil ? "Already installed" : string(choice, "catalogue_name")))
            popup.lastItem?.representedObject = choice
        }
        let wanted = selectedVersions[key] ?? preferred
        if let index = choices.firstIndex(where: { choiceID($0) == wanted }) { popup.selectItem(at: index) }
        detail.addArrangedSubview(popup)
        popup.widthAnchor.constraint(equalTo: detail.widthAnchor).isActive = true
        popup.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); popup.cell?.lineBreakMode = .byTruncatingTail
        popup.setAccessibilityLabel("Plugin version")
        return popup
    }
    @objc private func changeVersion(_ sender: NSPopUpButton) {
        if let row = selected, let choice = sender.selectedItem?.representedObject as? [String: Any] { selectedVersions[rowID(row)] = choiceID(choice); rebuildDetail() }
    }
    @objc private func changeMode(_ sender: Any?) { reloadRows(); if mode.selectedSegment == 1 && values("releases").isEmpty && activeJob == nil { refreshCatalogues(nil) } }
    @objc private func refreshCatalogues(_ sender: Any?) { begin(["op": "plugins_refresh"]) }
    private func begin(_ request: [String: Any], from: String? = nil, scope: URL? = nil) {
        do {
            guard canChangeActions?() ?? true else { throw ServiceError.message("Apply or revert your edits in Actions before changing plugins.") }
            if let previous = retryScope, previous != scope { previous.stopAccessingSecurityScopedResource() }; retryScope = nil
            status.isHidden = true; lastRequest = request; retryFrom = from
            let result = try call(request)
            if let id = result["id"] as? String { if let from { replacement[id] = from }; if let scope { scopes[id] = scope } }
            try poll()
        } catch { scope?.stopAccessingSecurityScopedResource(); show(error) }
    }
    @objc private func addSource(_ sender: Any?) {
        guard let window else { return }; let alert = NSAlert(); alert.messageText = "Add Catalogue"; alert.informativeText = "Enter the HTTPS Git repository containing a Sloppy catalogue.json. Sloppy validates it before adding the source."
        let input = NSTextField(frame: NSRect(x: 0, y: 0, width: 390, height: 24)); input.placeholderString = "https://example.com/owner/catalogue"; alert.accessoryView = input
        alert.addButton(withTitle: "Add Catalogue"); alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: window) { [weak self] response in if response == .alertFirstButtonReturn { self?.begin(["op": "plugins_add_catalogue", "url": input.stringValue]) } }
    }
    @objc private func loadUnpacked(_ sender: Any?) {
        guard let window else { return }; let panel = NSOpenPanel(); panel.canChooseDirectories = true; panel.canChooseFiles = false; panel.allowsMultipleSelection = false
        panel.message = "Choose a plugin folder containing plugin.json. Sloppy installs its own copy and prepares declared dependencies."
        panel.beginSheetModal(for: window) { [weak self] response in
            guard let self, response == .OK, let folder = panel.url else { return }
            let accessing = folder.startAccessingSecurityScopedResource()
            do {
                let manifest = try JSONSerialization.jsonObject(with: Data(contentsOf: folder.appendingPathComponent("plugin.json"))) as? [String: Any] ?? [:]
                self.confirmPreparation(manifest, source: folder.path) { accepted in
                    if accepted {
                        let descriptor = manifest["plugin"] as? [String: Any] ?? [:]
                        let selection = self.string(descriptor, "id") + "@" + self.string(descriptor, "version")
                        let replacing = self.values("installed").contains { self.string($0, "selector") == selection }
                        self.begin(["op": "plugins_prepare_local", "directory": folder.path], from: replacing ? selection : nil, scope: accessing ? folder : nil)
                    }
                    else if accessing { folder.stopAccessingSecurityScopedResource() }
                }
            } catch { if accessing { folder.stopAccessingSecurityScopedResource() }; self.show(error) }
        }
    }
    private func confirmPreparation(_ manifest: [String: Any], source: String, completion: @escaping (Bool) -> Void) {
        guard let window else { completion(false); return }; let plugin = manifest["plugin"] as? [String: Any] ?? [:]
        let alert = NSAlert(); alert.messageText = "Prepare \(string(plugin, "name")) \(string(plugin, "version"))?"
        alert.informativeText = "Sloppy will copy this plugin into Application Support and run its declared initialization steps. Dependencies are downloaded automatically. You can cancel while setup runs.\n\nSource: " + source
        alert.addButton(withTitle: "Prepare Plugin"); alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: window) { response in completion(response == .alertFirstButtonReturn) }
    }
    private func prepare(_ choice: [String: Any], from: String?) {
        if let selection = choice["selector"] as? String { begin(["op": "plugins_prepare_existing", "selector": selection], from: from); return }
        guard let release = choice["release"] as? [String: Any], let manifest = release["manifest"] as? [String: Any] else { return }
        var origin = string(choice, "repository")
        if let source = release["source"] as? [String: Any], let name = packageSourceName(source) {
            origin = name + " · " + string(release, "version") + "\nDownload: " + string(source, "url")
        } else if let commit = release["commit"] as? String, !commit.isEmpty {
            origin += "\nCommit: " + commit
        }
        confirmPreparation(manifest, source: origin) { [weak self] accepted in
            if accepted { self?.begin(["op": "plugins_prepare_release", "id": choice["catalogue_id"] ?? "", "plugin_id": choice["plugin_id"] ?? "", "version": release["version"] ?? ""], from: from) }
        }
    }
    @objc private func installPlugin(_ sender: NSButton) { guard let popup = (sender as? PluginSettingsButton)?.payload as? NSPopUpButton, let choice = popup.selectedItem?.representedObject as? [String: Any] else { return }; prepare(choice, from: nil) }
    @objc private func updatePlugin(_ sender: NSButton) { guard let row = selected, let popup = (sender as? PluginSettingsButton)?.payload as? NSPopUpButton, let choice = popup.selectedItem?.representedObject as? [String: Any] else { return }; prepare(choice, from: string(row, "selector")) }
    private func currentActions() throws -> Any { try readActions() }
    private func finishPrepared(_ id: String) {
        do {
            var request: [String: Any] = ["op": "plugins_change_plan", "job_id": id, "current_actions": try currentActions()]
            if let from = replacement[id] { request["from"] = from }
            let plan = try call(request)
            if replacement[id] == nil { try commit(request, plan: plan); return }
            review(request, plan: plan, remove: false)
        } catch { show(error) }
    }
    private func review(_ request: [String: Any], plan: [String: Any], remove: Bool) {
        guard let window else { return }
        do { try ActionSnapshot.validate(plan["actions"] ?? [:]) } catch { show(error); return }
        let kept = plan["kept"] as? [String] ?? [], removed = plan["removed"] as? [String] ?? []
        let alert = NSAlert(); alert.messageText = remove ? "Remove this plugin version?" : plan["merge"] as? Bool == true ? "Merge into the installed version?" : "Replace this plugin version?"
        var message = remove ? "This version and its installed files will be removed." : "The selected version will replace this installation. Other installed versions stay available."
        let blocked = plan["blocked_by_sessions"] as? Bool == true
        let canForce = plan["can_force_disconnect"] as? Bool == true
        if blocked {
            message += canForce ? "\n\nThis version is still in use. Disconnect its Sloppy sessions to continue. Its background plugin process will also stop."
                : "\n\nClose this version's running launchers before reloading it with the same version number."
        }
        if !kept.isEmpty { message += "\n\nThese actions will reference the replacement version:\n" + kept.joined(separator: "\n") }
        if !removed.isEmpty { message += "\n\nThese unsupported actions and their menu/dot assignments will be removed:\n" + removed.joined(separator: "\n") }
        if plan["merge"] as? Bool == true { message += "\n\nThe existing installation is reused; supported actions from this version migrate to it." }
        let review = NSScrollView(frame: NSRect(x: 0, y: 0, width: 430, height: 210)); review.hasVerticalScroller = true; review.borderType = .bezelBorder
        let text = NSTextView(frame: review.bounds); text.isEditable = false; text.isRichText = false; text.font = .systemFont(ofSize: 12); text.autoresizingMask = [.width]; text.isHorizontallyResizable = false; text.textContainer?.widthTracksTextView = true; text.string = message; review.documentView = text
        alert.accessoryView = review
        alert.informativeText = remove ? "Review the actions that will be removed with this local installation." : "Supported actions migrate to the replacement; unsupported actions are removed. Review the list below."
        alert.addButton(withTitle: remove ? "Remove Plugin" : "Replace Version"); alert.addButton(withTitle: "Cancel")
        alert.buttons[0].isEnabled = !blocked
        if blocked && canForce { alert.addButton(withTitle: "Disconnect Sessions and Continue") }
        alert.beginSheetModal(for: window) { [weak self] response in
            guard let self else { return }
            if response == .alertFirstButtonReturn { do { try self.commit(request, plan: plan) } catch { self.show(error) } }
            else if response == .alertThirdButtonReturn {
                var forced = request; forced["force_disconnect"] = true
                do { try self.commit(forced, plan: plan) } catch { self.show(error) }
            }
            else if let id = request["job_id"] as? String { do { _ = try self.call(["op": "plugins_cancel", "id": id]); try self.poll() } catch { self.show(error) } }
        }
    }
    @objc private func syncRegistrations(_ sender: Any?) {
        do {
            let response = try call(["op": "manager_sync"])
            guard let plan = response["plan"] as? [String: Any] else { try poll(); return }
            let kept = plan["kept"] as? [String] ?? [], removed = plan["removed"] as? [String] ?? []
            let alert = NSAlert(); alert.messageText = "Register plugin changes with Sloppy?"
            var text = "Sloppy receives the plugin name, version and action definitions."
            if !kept.isEmpty { text += "\n\nActions to migrate: " + kept.joined(separator: ", ") }
            if !removed.isEmpty { text += "\n\nActions to remove: " + removed.joined(separator: ", ") }
            let blocked = plan["blocked_by_sessions"] as? Bool == true
            if blocked { text += "\n\nAffected sessions are connected. Continuing will disconnect them." }
            alert.informativeText = text; alert.addButton(withTitle: blocked ? "Disconnect and Register" : "Register"); alert.addButton(withTitle: "Cancel")
            guard let window else { return }
            alert.beginSheetModal(for: window) { [weak self] result in
                guard let self, result == .alertFirstButtonReturn else { return }
                do {
                    _ = try self.call(["op": "manager_sync", "id": response["id"] ?? "", "confirm_token": plan["token"] ?? "", "force_disconnect": blocked])
                    try self.poll()
                } catch { self.show(error) }
            }
        } catch { show(error) }
    }
    private func commit(_ original: [String: Any], plan: [String: Any]) throws {
        guard canChangeActions?() ?? true else { throw ServiceError.message("Apply or revert your edits in Actions before changing plugins.") }
        var request = original; request["op"] = "plugins_commit"; request["token"] = plan["token"]
        _ = try call(request); try didCommit(); status.isHidden = true; signature = ""; try poll()
    }
    @objc private func removePlugin(_ sender: NSButton) {
        guard let selection = (sender as? PluginSettingsButton)?.payload as? String else { return }
        do { let request: [String: Any] = ["op": "plugins_change_plan", "from": selection, "current_actions": try currentActions()]; review(request, plan: try call(request), remove: true) } catch { show(error) }
    }
    @objc private func toggleEnabled(_ sender: NSButton) { guard let key = sender.identifier?.rawValue else { return }; do { _ = try call(["op": "plugins_set_enabled", "selector": key, "enabled": sender.state == .on]); try didCommit(); try poll() } catch { show(error); sender.state = sender.state == .on ? .off : .on } }
    @objc private func setDefault(_ sender: NSButton) { guard let key = (sender as? PluginSettingsButton)?.payload as? String else { return }; do { _ = try call(["op": "plugins_set_default", "selector": key]); try poll() } catch { show(error) } }
    @objc private func toggleRunning(_ sender: NSButton) {
        guard let row = (sender as? PluginSettingsButton)?.payload as? [String: Any] else { return }
        do { _ = try call(["op": row["running"] as? Bool == true ? "plugins_stop" : "plugins_start", "selector": row["selector"] ?? ""]); try poll() } catch { show(error) }
    }
    @objc private func cancelPluginOperation(_ sender: Any?) { guard let id = activeJob else { return }; do { _ = try call(["op": "plugins_cancel", "id": id]); try poll() } catch { show(error) } }
    @objc private func retryOperation(_ sender: Any?) { if let id = activeJob { finishPrepared(id); return }; guard let request = lastRequest else { return }; let scope = retryScope; retryScope = nil; begin(request, from: retryFrom, scope: scope) }
    @objc private func toggleDetails(_ sender: Any?) { detailsScroll.isHidden.toggle(); detailsButton.title = detailsScroll.isHidden ? "Show Details" : "Hide Details" }
    @objc private func openDependency(_ sender: Any?) { if let downloadURL { NSWorkspace.shared.open(downloadURL) } }
    @objc private func openRepository(_ sender: NSButton) { if let value = (sender as? PluginSettingsButton)?.payload as? String, let url = URL(string: value) { NSWorkspace.shared.open(url) } }
    @objc private func showFolder(_ sender: NSButton) { if let value = (sender as? PluginSettingsButton)?.payload as? String { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: value)]) } }
    @objc private func removeSource(_ sender: NSButton) { guard let id = (sender as? PluginSettingsButton)?.payload as? String else { return }; do { _ = try call(["op": "plugins_remove_catalogue", "id": id]); try poll() } catch { show(error) } }
}
