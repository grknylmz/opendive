import AppKit
import Observation

struct Step: Identifiable, Equatable {
    var id: Int
    var label: String
    var status: String
}

struct Question: Equatable {
    var key: Int
    var title: String
    var action: String
    var details: [[String]]
    var frame: CGRect?
}

struct Mark: Identifiable, Equatable {
    var id: Int
    var kind: String
    var frame: CGRect
    var text: String
}

struct LocalModel: Identifiable, Equatable {
    var id: String, name: String, note: String
    var size: Int64
    var installed: Bool, downloading: Bool, recommended: Bool, fits: Bool, planner: Bool
}

struct RemoteModel: Identifiable, Equatable {
    var id: String, name: String
    var cost: [Double]?
}

struct ProviderGroup: Identifiable, Equatable {
    var id: String, name: String
    var local: Bool, pictures: Bool
    var models: [RemoteModel]
}

struct CatalogItem: Identifiable, Equatable {
    var id: String, name: String, keys: String?
}

/// Everything the windows show. Core decides; this only mirrors what it reports.
@MainActor @Observable final class AppModel {
    enum Phase: Equatable { case idle, listening, planning, loading, acting, watching, confirming, paused, handover, stopping, done, failed }

    let core = CoreLink()
    var phase: Phase = .idle
    var draft = ""
    var request = ""
    var heard = ""
    var steps: [Step] = []
    var answers: [String] = []
    var warning = ""
    var result = ""
    var note = ""
    var canUndo = false
    var canKeep = false
    var tasks: [String] = []
    var question: Question?
    var asksUser = false
    var app = ""
    var marks: [Mark] = []
    var pointer: CGPoint?
    var engineProblem = ""

    // Settings, as Core stores them.
    var model = ""
    var speed = "balanced"
    var background = true
    var instructions = ""
    var neverSend: [String] = []
    var permissions: [String: Bool] = [:]
    var locals: [LocalModel] = []
    var groups: [ProviderGroup] = []
    var catalog: [CatalogItem] = []
    var memory = 0
    var progress: [String: Double] = [:]
    var downloadError = ""
    var engine: [String: String] = [:]
    var connecting = false
    var connectError = ""
    var connected: (name: String, model: String, ms: Int?, right: Bool)?
    var statusSeen = false

    var onSubmit: (() -> Void)?
    /// Something the user waited for has happened.
    var onNotify: (() -> Void)?
    var onOpenSettings: ((String) -> Void)?
    private var current = 0
    private var ids = 0
    @ObservationIgnored private var resetTask: Task<Void, Never>?

    var running: Bool { [.planning, .loading, .acting, .watching, .confirming, .paused, .handover, .stopping].contains(phase) }

    func start() {
        core.onEvent = { [weak self] v in MainActor.assumeIsolated { self?.receive(v) } }
        core.onExit = { [weak self] text in
            MainActor.assumeIsolated {
                self?.engineProblem = text
                if self?.running == true {
                    self?.finish(.failed, "OpenDive’s engine stopped. Nothing further was done")
                }
            }
        }
        core.start()
    }

    // MARK: requests

    func submit(_ text: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return }
        ids += 1
        current = ids
        resetTask?.cancel()
        request = t; draft = ""; heard = ""; steps = []; answers = []; warning = ""; result = ""; note = ""
        canUndo = false; canKeep = false; question = nil; asksUser = false; pointer = nil
        phase = .planning
        core.send("request", ["id": current, "text": t])
        onSubmit?()
    }

    func stop() {
        if running { phase = .stopping }
        core.send("stop")
    }

    func approve() {
        guard let q = question else { return }
        question = nil
        phase = .acting
        core.send("approve", ["key": q.key])
    }

    func decline() { question = nil; core.send("decline") }
    func resume() { phase = .planning; core.send("continue") }

    func undo() {
        ids += 1; current = ids
        steps = []; canUndo = false; result = ""
        phase = .acting
        core.send("undo", ["id": current])
    }

    /// Keeps the finished request: asking for it in the same words runs it without the planner.
    func keep() { canKeep = false; note = "Ask in the same words to run it again"; core.send("remember") }

    func set(_ values: [String: Any]) { core.send("settings", ["set": values]) }

    private func finish(_ p: Phase, _ text: String) {
        phase = p; result = text; question = nil; pointer = nil
    }

    // MARK: events

    private func rect(_ v: Any?) -> CGRect? {
        guard let a = v as? [Double], a.count == 4, a[2] > 0 else { return nil }
        return CGRect(x: a[0], y: a[1], width: a[2], height: a[3])
    }

    func receive(_ v: [String: Any]) {
        let text = v["text"] as? String ?? ""
        if let id = v["id"] as? Int, id != current, ["state", "step", "result", "confirm", "answer", "warning", "handover"].contains(v["event"] as? String ?? "") { return }
        switch v["event"] as? String ?? "" {
        case "ready":
            engineProblem = ""
            core.send("status"); core.send("catalog")
        case "state":
            app = v["app"] as? String ?? app
            guard phase != .stopping else { return }
            switch v["state"] as? String ?? "" {
            case "planning": phase = .planning
            case "loading": phase = .loading
            case "acting": phase = .acting
            case "watching": phase = .watching
            case "confirming": phase = .confirming
            case "paused": phase = .paused
            case "handover": phase = .handover
            case "stopping": phase = .stopping
            default: break
            }
        case "step":
            let n = v["n"] as? Int ?? 0, status = v["status"] as? String ?? ""
            let s = Step(id: n, label: v["label"] as? String ?? "", status: status)
            if let i = steps.firstIndex(where: { $0.id == n }) { steps[i] = s } else { steps.append(s) }
            if status == "running", let f = rect(v["frame"]) { pointer = CGPoint(x: f.midX, y: f.midY) }
        case "confirm":
            question = Question(key: v["key"] as? Int ?? 0, title: v["title"] as? String ?? "", action: v["action"] as? String ?? "Go ahead", details: v["details"] as? [[String]] ?? [], frame: rect(v["frame"]))
            if let f = question?.frame { pointer = CGPoint(x: f.midX, y: f.midY) }
            phase = .confirming
        case "handover": note = text
        case "answer": answers.append(text)
        case "warning": warning = text
        case "draw":
            marks = (v["marks"] as? [[String: Any]] ?? []).map { Mark(id: $0["id"] as? Int ?? 0, kind: $0["kind"] as? String ?? "", frame: rect($0["frame"]) ?? .zero, text: $0["text"] as? String ?? "") }
        case "result":
            canUndo = v["undo"] as? Bool ?? false
            canKeep = v["can_keep"] as? Bool ?? false
            if v["notify"] as? Bool ?? false, v["result"] as? String != "stopped" { onNotify?() }
            let n = v["steps"] as? Int ?? 0
            var parts: [String] = []
            if n > 0 { parts.append(n == 1 ? "1 step" : "\(n) steps") }
            if let c = v["cost"] as? Double { parts.append(c < 0.01 ? "less than $0.01" : String(format: "about $%.2f", c)) }
            switch v["result"] as? String ?? "" {
            case "done":
                note = parts.joined(separator: ", ")
                finish(.done, answers.isEmpty ? text : "")
            case "unsure":
                note = parts.joined(separator: ", ")
                finish(.failed, text)
            case "question":
                asksUser = true; note = ""
                finish(.done, text)
            case "stopped":
                note = n > 0 ? "\(parts[0]) done before that" : "Nothing was changed"
                finish(.done, "Stopped")
            case "declined":
                note = ""
                finish(.done, text)
            default:
                note = n > 0 ? "\(parts[0]) done before that" : ""
                finish(.failed, text)
            }
        case "status": status(v)
        case "catalog":
            catalog = (v["providers"] as? [[String: Any]] ?? []).map { CatalogItem(id: $0["id"] as? String ?? "", name: $0["name"] as? String ?? "", keys: $0["keys"] as? String) }
        case "model": engine[v["which"] as? String ?? ""] = (v["state"] as? String ?? "") == "failed" ? text : (v["state"] as? String ?? "")
        case "download":
            if let id = v["id"] as? String, let d = v["done"] as? Double, let t = v["total"] as? Double, t > 0 { progress[id] = d / t }
        case "downloaded":
            if let id = v["id"] as? String { progress[id] = nil }
            downloadError = (v["ok"] as? Bool ?? false) || text == "cancelled" ? "" : text
        case "connected":
            connecting = false
            if v["ok"] as? Bool ?? false {
                connectError = ""
                let t = v["test"] as? [String: Any] ?? [:]
                connected = (v["name"] as? String ?? "", v["model"] as? String ?? "", t["first_ms"] as? Int, t["right"] as? Bool ?? true)
            } else {
                connectError = text
            }
        default: break
        }
    }

    private func status(_ v: [String: Any]) {
        statusSeen = true
        permissions = (v["permissions"] as? [String: Any] ?? [:]).compactMapValues { $0 as? Bool }
        tasks = v["tasks"] as? [String] ?? []
        memory = v["memory_gb"] as? Int ?? 0
        if let s = v["settings"] as? [String: Any] {
            model = s["model"] as? String ?? ""
            speed = s["speed"] as? String ?? "balanced"
            background = s["background"] as? Bool ?? true
            instructions = s["instructions"] as? String ?? ""
            neverSend = s["never_send"] as? [String] ?? []
        }
        locals = (v["models"] as? [[String: Any]] ?? []).map {
            LocalModel(id: $0["id"] as? String ?? "", name: $0["name"] as? String ?? "", note: $0["note"] as? String ?? "", size: ($0["size"] as? NSNumber)?.int64Value ?? 0,
                       installed: $0["installed"] as? Bool ?? false, downloading: $0["downloading"] as? Bool ?? false, recommended: $0["recommended"] as? Bool ?? false, fits: $0["fits"] as? Bool ?? true, planner: $0["planner"] as? Bool ?? false)
        }
        groups = (v["groups"] as? [[String: Any]] ?? []).map { g in
            ProviderGroup(id: g["id"] as? String ?? "", name: g["name"] as? String ?? "", local: g["local"] as? Bool ?? false, pictures: g["pictures"] as? Bool ?? false,
                  models: (g["models"] as? [[String: Any]] ?? []).map { RemoteModel(id: $0["id"] as? String ?? "", name: $0["name"] as? String ?? "", cost: $0["cost"] as? [Double]) })
        }
    }

    // MARK: words

    /// Which model answers, and where the window's text goes.
    var modelName: String {
        if model.hasPrefix("local/") { return locals.first { "local/\($0.id)" == model }?.name ?? "" }
        return groups.flatMap(\.models).first { $0.id == model }?.name ?? String(model.drop { $0 != "/" }.dropFirst())
    }

    /// The online provider in use, if any.
    var online: ProviderGroup? {
        guard !model.isEmpty, !model.hasPrefix("local/") else { return nil }
        return groups.first { model.hasPrefix($0.id + "/") && !$0.local }
    }

    var whereLine: String {
        if model.isEmpty { return "Choose a model in Settings to get started" }
        if let o = online { return "Sends window text to \(o.name) when you ask" }
        return "\(modelName), on this Mac"
    }

    var setupNeeded: Bool {
        statusSeen && (permissions["accessibility"] != true || model.isEmpty || !(locals.first { $0.id == "decision" }?.installed ?? true))
    }
}
