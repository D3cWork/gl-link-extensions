import Foundation

/// What `gllink-ext check` says about a package beyond "the app would refuse it": things that
/// run, but that an author would want to know before sharing it.
public struct ExtensionLint: Equatable, Sendable {
    public var warnings: [String] = []

    public init(_ package: ExtensionPackage) {
        let m = package.manifest
        if let data = try? Data(contentsOf: package.url.appendingPathComponent("manifest.json")),
           let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            for key in object.keys.sorted() where !ExtensionManifest.known.contains(key) {
                warnings.append("manifest.json: “\(key)” isn’t a field GL-Link knows; it’s ignored")
            }
            if let permissions = object["permissions"] as? [String: Any] {
                let known: Set = ["routers", "network", "files", "lan", "internet", "listen", "devices", "read",
                                  "control", "notify", "export", "sms"]
                for key in permissions.keys.sorted() where !known.contains(key) {
                    warnings.append("manifest.json: “permissions.\(key)” isn’t a permission; it grants nothing")
                }
            }
        }
        if m.summary.isEmpty {
            warnings.append("manifest.json: no “summary”; it’s the sentence people read before installing")
        }
        for rule in m.permissions.network ?? [] {
            if let r = NetworkRule(rule), r.wildcard, !r.host.contains(".") {
                warnings.append("manifest.json: “\(rule)” reaches every site under .\(r.host); name the hosts it uses")
            }
        }
        if m.kind == .app, let script = try? package.script() {
            let uses: [(call: String, granted: Bool, permission: String)] = [
                ("gllink.routers(", m.permissions.routers != nil, "routers"),
                ("fetch(", m.permissions.network != nil, "network"),
                ("gllink.connect(", m.permissions.network != nil, "network"),
                ("gllink.readFile(", m.permissions.files != nil, "files"),
            ]
            for use in uses where !use.granted && script.contains(use.call) {
                warnings.append("\(m.main): calls \(use.call)…) with no “\(use.permission)” permission in the manifest; the call will fail")
            }
        }
        // Its languages (host API 2).
        let locales = package.url.appendingPathComponent("locales")
        let files = (try? FileManager.default.contentsOfDirectory(atPath: locales.path)) ?? []
        for file in files.sorted() where !file.hasPrefix(".") {
            let lang = (file as NSString).deletingPathExtension
            guard file.hasSuffix(".json"), ExtensionWords.languages.contains(lang) else {
                warnings.append("locales/\(file): not one of GL-Link’s languages (\(ExtensionWords.languages.joined(separator: ", ")).json); it’s ignored")
                continue
            }
            let object = (try? Data(contentsOf: locales.appendingPathComponent(file)))
                .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
            if object == nil {
                warnings.append("locales/\(file): isn’t a JSON object from English to \(lang); it’s ignored")
            }
        }
        if !files.isEmpty, m.hostAPI < 2 {
            warnings.append("manifest.json: it has locales/ with “host_api” 1; set it to 2, which a GL-Link that speaks them needs")
        }
        if m.kind == .app, m.hostAPI < 2, let script = try? package.script(), script.contains("gllink.t(") {
            warnings.append("\(m.main): calls gllink.t(…) with “host_api” 1; set it to 2, or older GL-Link apps fail on it")
        }
        if m.repo == nil {
            warnings.append("manifest.json: no “repo”; the marketplace lists only extensions with public source on GitHub")
        }
    }
}
