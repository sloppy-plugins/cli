import Foundation

/// Validates the shared Actions wire format without importing the receiver's editor or built-ins.
enum ActionSnapshot {
    static func validate(_ value: Any) throws {
        guard let document = value as? [String: Any], document["schema_version"] as? Int == 1,
              let root = document["root"] as? String,
              let nodes = document["nodes"] as? [String: [String: Any]], nodes.count <= 4096,
              let bindings = document["bindings"] as? [String: [String: Any]],
              let dots = document["dots"] as? [Any], dots.count == 4,
              nodes[root]?["kind"] as? String == "menu" else {
            throw ServiceError.message("Sloppy returned incompatible Actions settings. Update Sloppy and retry.")
        }
        var visited = Set<String>(), active = Set<String>()
        func visit(_ id: String) throws {
            guard let node = nodes[id], active.insert(id).inserted, !visited.contains(id),
                  let kind = node["kind"] as? String,
                  ["action", "menu", "separator", "provider_section"].contains(kind) else {
                throw ServiceError.message("Actions contain missing, repeated or circular menu entries.")
            }
            if kind == "action" {
                guard let binding = node["binding_id"] as? String, bindings[binding] != nil else {
                    throw ServiceError.message("An Actions entry refers to a missing binding.")
                }
            }
            for child in node["children"] as? [String] ?? [] { try visit(child) }
            active.remove(id); visited.insert(id)
        }
        try visit(root)
        guard visited.count == nodes.count else { throw ServiceError.message("Actions contain detached menu entries.") }
        for dot in dots where !(dot is NSNull) {
            guard let id = dot as? String, nodes[id] != nil else { throw ServiceError.message("A dot refers to a missing action.") }
        }
    }
}
