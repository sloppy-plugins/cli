import AppKit
import CSloppyManager

@MainActor final class NativePluginManager {
    private var handle: OpaquePointer?
    let connectionFile: URL

    init(connectionFile: URL, managementDirectory: URL) throws {
        self.connectionFile = connectionFile
        var options: [String: Any] = ["connection_file": connectionFile.path]
        options["management_directory"] = managementDirectory.path
        let configuration = try Self.json(options)
        let reply = configuration.withCString { sloppy_manager_create($0, &handle) }
        do { _ = try Self.decode(reply) }
        catch {
            if let handle { sloppy_manager_destroy(handle); self.handle = nil }
            throw error
        }
        guard handle != nil else { throw ServiceError.message("Rust service did not return a handle") }
    }

    deinit { if let handle { sloppy_manager_destroy(handle) } }

    func call(_ body: [String: Any]) throws -> Any {
        guard let handle else { throw ServiceError.message("Rust service is unavailable") }
        return try Self.json(body).withCString { try Self.decode(sloppy_manager_call(handle, $0)) }
    }

    static func json(_ body: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: body, options: [.sortedKeys])
        guard let string = String(data: data, encoding: .utf8) else { throw ServiceError.message("Invalid UTF-8 request") }
        return string
    }

    static func decode(_ pointer: UnsafeMutablePointer<CChar>?) throws -> Any {
        guard let pointer else { throw ServiceError.message("Rust service returned no response") }
        defer { sloppy_manager_string_free(pointer) }
        let data = Data(String(cString: pointer).utf8)
        guard let reply = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let ok = reply["ok"] as? Bool else { throw ServiceError.message("Invalid Rust service response") }
        guard ok else { throw ServiceError.message(reply["error"] as? String ?? "Unknown Rust service error") }
        guard let value = reply["value"] else { throw ServiceError.message("Rust service response is missing its value") }
        return value
    }
}
