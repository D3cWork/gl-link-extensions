import Foundation

/// An extension's words in each language (host API 2, docs/extensions.md "Languages"): its
/// package's `locales/<lang>.json`, each an object from its English to the language's. A value
/// is a string, or plural forms (`{"one": …, "other": …}`) chosen by the first number. The
/// languages are GL-Link's: zh-Hans, zh-Hant, ja, es and fr, English being the keys themselves.
///
/// The same rules as the router's words (gllink_core::text in gl-link): Apple's format
/// specifiers (`%@`, `%lld`, `%1$@`, `%%`), and English where a language has no words.
public struct ExtensionWords: Sendable {
    /// GL-Link's languages besides English.
    public static let languages = ["zh-Hans", "zh-Hant", "ja", "es", "fr"]

    private var plain: [String: [String: String]] = [:]
    private var plural: [String: [String: [String: String]]] = [:]

    public init() {}

    /// A package's `locales/*.json`; files it can't read are left out.
    public init(package url: URL) {
        let folder = url.appendingPathComponent("locales")
        for lang in Self.languages {
            if let data = try? Data(contentsOf: folder.appendingPathComponent("\(lang).json")) {
                add(lang, data)
            }
        }
    }

    public mutating func add(_ lang: String, _ data: Data) {
        guard let map = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        for (key, value) in map {
            if let s = value as? String {
                plain[key, default: [:]][lang] = s
            } else if let forms = value as? [String: String] {
                plural[key, default: [:]][lang] = forms
            }
        }
    }

    /// The languages it has words in.
    public var available: [String] {
        Self.languages.filter { lang in
            plain.values.contains { $0[lang] != nil } || plural.values.contains { $0[lang] != nil }
        }
    }

    /// `key` in `lang` with `args` filled: "%lld nodes" with [12] → "12 个节点".
    public func say(_ key: String, _ args: [String] = [], count: Int? = nil, in lang: String = Self.current) -> String {
        let template: String
        if let forms = plural[key]?[lang] {
            template = forms[Self.pluralForm(lang, count ?? 0)] ?? forms["other"] ?? key
        } else {
            template = plain[key]?[lang] ?? key
        }
        return Self.format(template, args)
    }

    /// The app's language among GL-Link's, as iOS or macOS chose it for the app; "en" for any
    /// other.
    public static var current: String {
        language(for: Bundle.main.preferredLocalizations.first ?? "en")
    }

    /// One of GL-Link's languages for a preference: "zh-HK" → "zh-Hant", "fr-CA" → "fr".
    public static func language(for preferred: String) -> String {
        let p = preferred.replacingOccurrences(of: "_", with: "-").lowercased()
        if p.hasPrefix("zh") {
            let traditional = p.contains("hant") || ["-tw", "-hk", "-mo"].contains { p.hasSuffix($0) }
            return traditional ? "zh-Hant" : "zh-Hans"
        }
        let base = p.split(separator: "-").first.map(String.init) ?? ""
        return ["ja", "es", "fr"].contains(base) ? base : "en"
    }

    static func pluralForm(_ lang: String, _ n: Int) -> String {
        switch lang.split(separator: "-").first.map(String.init) ?? lang {
        case "zh", "ja": "other"
        case "fr": n == 0 || n == 1 ? "one" : "other"
        default: n == 1 ? "one" : "other"
        }
    }

    /// Fills `%@`, `%lld`, `%d`, `%2$@` and `%%` with words.
    static func format(_ template: String, _ args: [String]) -> String {
        var out = ""
        var next = 0
        var rest = Substring(template)
        while let i = rest.firstIndex(of: "%") {
            out += rest[..<i]
            rest = rest[rest.index(after: i)...]
            if rest.first == "%" {
                out += "%"
                rest = rest.dropFirst()
                continue
            }
            var position: Int?
            let digits = rest.prefix(while: \.isNumber)
            if !digits.isEmpty, rest.dropFirst(digits.count).first == "$" {
                position = Int(digits)
                rest = rest.dropFirst(digits.count + 1)
            }
            guard let spec = ["lld", "ld", "d", "@"].first(where: { rest.hasPrefix($0) }) else {
                out += "%"
                continue
            }
            rest = rest.dropFirst(spec.count)
            let index: Int
            if let position {
                index = position - 1
            } else {
                index = next
                next += 1
            }
            out += args.indices.contains(index) ? args[index] : ""
        }
        return out + rest
    }
}

public extension ExtensionPackage {
    /// Its words, from `locales/` (host API 2).
    var words: ExtensionWords { ExtensionWords(package: url) }

    /// Its name and summary in the app's language, where its locales have them.
    var localizedName: String { words.say(manifest.name) }
    var localizedSummary: String { words.say(manifest.summary) }
}
