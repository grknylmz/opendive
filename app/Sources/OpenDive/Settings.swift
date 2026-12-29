import SwiftUI

struct SettingsView: View {
    @Bindable var m: AppModel
    @State var page: String
    @State private var recording = false
    @State private var shortcut = Hotkey.shared.label
    @State private var shortcutNote = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Picker("Page", selection: $page) {
                Text("Setup").tag("setup"); Text("Settings").tag("settings"); Text("Models").tag("models"); Text("Connect").tag("connect")
            }
            .pickerStyle(.segmented).labelsHidden().padding(.bottom, 18)
            ScrollView {
                Group {
                    switch page {
                    case "setup": setup
                    case "models": models
                    case "connect": ConnectView(m: m, done: { page = "models" })
                    default: general
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .padding(24).frame(width: 620, height: 560)
        .tint(.sea)
        .onReceive(NotificationCenter.default.publisher(for: .settingsPage)) { page = $0.object as? String ?? page }
        .onReceive(Timer.publish(every: 2, on: .main, in: .common).autoconnect()) { _ in if page == "setup" { m.core.send("status") } }
        .onAppear { m.core.send("discover") }
    }

    // MARK: setup

    private var setup: some View {
        VStack(alignment: .leading, spacing: 0) {
            title("Set up OpenDive", "Your voice stays on this Mac. Your screen does too, unless you connect an online provider.")
            permission("Control apps", "Lets OpenDive click and type for you", "accessibility", "Privacy_Accessibility")
            permission("See the screen", "For apps that don’t describe their controls", "screen_recording", "Privacy_ScreenCapture")
            permission("Notice when you take over", "Pauses when you use the app, and stops on Escape twice", "input_monitoring", "Privacy_ListenEvent")
            if let d = m.locals.first(where: { $0.id == "decision" }) { local(d, "Decision model", "Always runs on this Mac") }
            Line("Planning model", m.model.isEmpty ? "Download one, or connect a provider you already use" : m.whereLine) {
                Button(m.model.isEmpty ? "Choose" : "Change") { page = "models" }
            }
            problem
            if !m.setupNeeded && m.statusSeen {
                Text("Ready. Press \(shortcut) in any app to start.").fontWeight(.semibold).foregroundStyle(Color.seaText).padding(.top, 14)
            }
        }
    }

    private func permission(_ t: String, _ s: String, _ key: String, _ pane: String) -> some View {
        Line(t, s) {
            if m.permissions[key] == true {
                Text("Allowed").fontWeight(.semibold).foregroundStyle(Color.seaText)
            } else {
                Button("Allow") {
                    m.core.send("permission", ["kind": key])
                    if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") { NSWorkspace.shared.open(u) }
                }
            }
        }
    }

    @ViewBuilder private var problem: some View {
        if !m.downloadError.isEmpty { Text(m.downloadError).foregroundStyle(.red).padding(.top, 10) }
        ForEach(m.engine.values.filter { !["loading", "ready", ""].contains($0) }, id: \.self) { Text($0).foregroundStyle(.red).padding(.top, 10) }
    }

    /// A model file: size, progress, download and cancel.
    private func local(_ d: LocalModel, _ name: String, _ note: String) -> some View {
        let size = ByteCountFormatter.string(fromByteCount: d.size, countStyle: .file)
        let p = m.progress[d.id]
        return Line(name, p.map { "\(note). \(ByteCountFormatter.string(fromByteCount: Int64(Double(d.size) * $0), countStyle: .file)) of \(size)" } ?? "\(note). \(size)") {
            if let p {
                ProgressView(value: p).frame(width: 130).accessibilityLabel("\(name) download")
                Button("Cancel") { m.core.send("cancel_download", ["id": d.id]) }
            } else if d.installed {
                Text("Ready").fontWeight(.semibold).foregroundStyle(Color.seaText)
            } else {
                Button("Download") { m.downloadError = ""; m.core.send("download", ["id": d.id]) }
            }
        }
    }

    // MARK: settings

    private var general: some View {
        VStack(alignment: .leading, spacing: 0) {
            title("Settings", "Changes apply to the next request.")
            Line("Open OpenDive", shortcutNote) {
                Button(recording ? "Press a shortcut" : shortcut) { recording.toggle(); shortcutNote = "" }
                    .background(KeyCatcher(on: $recording) { e in
                        recording = false
                        if Hotkey.shared.change(e) { shortcut = Hotkey.shared.label } else { shortcutNote = "Use Command, Option or Control with a key that is still free" }
                    })
            }
            Line("Action speed", "How quickly it clicks and types") {
                Picker("Action speed", selection: Binding(get: { m.speed }, set: { m.speed = $0; m.set(["speed": $0]) })) {
                    Text("Deliberate").tag("deliberate"); Text("Balanced").tag("balanced"); Text("Fast").tag("fast")
                }
                .pickerStyle(.segmented).labelsHidden().fixedSize()
            }
            Line("Work in the background", "Keep using your Mac while it works") {
                Toggle("Work in the background", isOn: Binding(get: { m.background }, set: { m.background = $0; m.set(["background": $0]) })).labelsHidden()
            }
            Line("Model", m.model.isEmpty ? "None yet" : m.online.map { "\(m.modelName), from \($0.name)" } ?? "\(m.modelName), on this Mac") { Button("Change") { page = "models" } }
            VStack(alignment: .leading, spacing: 6) {
                Text("Your instructions")
                TextEditor(text: $m.instructions).font(.system(size: 13)).frame(height: 62).scrollContentBackground(.hidden).padding(5)
                    .background(.background, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(.separator))
                    .accessibilityLabel("Your instructions")
                Text("For example: Use Apple Mail for email").font(.callout).foregroundStyle(.secondary)
            }
            .padding(.vertical, 12).overlay(alignment: .top) { Divider() }
            .onChange(of: m.instructions) { _, v in m.set(["instructions": v]) }
            tasks
            VStack(alignment: .leading, spacing: 6) {
                Text("Apps never sent online")
                Text("Password managers are on this list from the start.").font(.callout).foregroundStyle(.secondary)
                ForEach(m.neverSend.filter { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) != nil }, id: \.self) { b in
                    HStack {
                        Text(Self.appName(b)).font(.callout)
                        Spacer()
                        Button("Remove") { m.set(["never_send": m.neverSend.filter { $0 != b }]) }.controlSize(.small).accessibilityLabel("Remove \(Self.appName(b))")
                    }
                }
                Button("Add an app") { addApp() }.controlSize(.small)
            }
            .padding(.vertical, 12).overlay(alignment: .top) { Divider() }
        }
    }

    /// Requests the user kept.
    @ViewBuilder private var tasks: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Remembered requests")
            Text(m.tasks.isEmpty ? "Choose Remember after a request to keep it here." : "Ask in these words to run one again, without planning.").font(.callout).foregroundStyle(.secondary)
            ForEach(m.tasks, id: \.self) { t in
                HStack {
                    Text(t).font(.callout).lineLimit(2)
                    Spacer()
                    Button("Remove") { m.core.send("forget_task", ["name": t]) }.controlSize(.small).accessibilityLabel("Remove \(t)")
                }
            }
        }
        .padding(.vertical, 12).overlay(alignment: .top) { Divider() }
    }

    static func appName(_ bundle: String) -> String {
        NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle).map { $0.deletingPathExtension().lastPathComponent } ?? (bundle.split(separator: ".").last.map(String.init) ?? bundle)
    }

    private func addApp() {
        let p = NSOpenPanel()
        p.directoryURL = URL(fileURLWithPath: "/Applications"); p.allowedContentTypes = [.application]
        if p.runModal() == .OK, let id = p.url.flatMap({ Bundle(url: $0)?.bundleIdentifier }), !m.neverSend.contains(id) { m.set(["never_send": m.neverSend + [id]]) }
    }

    // MARK: models

    private var models: some View {
        VStack(alignment: .leading, spacing: 0) {
            title("Models", "OpenDive uses the one you pick and never switches by itself.")
            Text("On this Mac").fontWeight(.semibold).padding(.bottom, 6)
            ForEach(m.locals.filter(\.planner)) { l in
                if l.installed && m.progress[l.id] == nil {
                    pick("local/\(l.id)", l.name + (l.recommended ? " (recommended)" : ""), "Nothing leaves this Mac")
                } else {
                    local(l, l.name + (l.recommended ? " (recommended)" : ""), l.fits ? l.note : l.note + ". Too large for this Mac")
                }
            }
            problem
            ForEach(m.groups) { g in
                HStack {
                    Text(g.local ? "\(g.name), running on this Mac" : g.name).fontWeight(.semibold)
                    Spacer()
                    if !g.local {
                        Toggle("Pictures", isOn: Binding(get: { g.pictures }, set: { on in m.set(["pictures": m.groups.filter { $0.id == g.id ? on : $0.pictures }.map(\.id)]) })).toggleStyle(.checkbox).help("Also send pictures of windows when words are not enough")
                    }
                    if !["ollama", "lmstudio", "localllm"].contains(g.id) { Button("Disconnect") { m.core.send("disconnect", ["provider": g.id]) }.controlSize(.small) }
                }
                .padding(.top, 18).padding(.bottom, 6)
                ForEach(g.models.prefix(12)) { r in pick(r.id, r.name, g.local ? "Nothing leaves this Mac" : "Sends window text to \(g.name)" + price(r)) }
                if g.models.count > 12 {
                    Menu("More models") { ForEach(g.models.dropFirst(12)) { r in Button(r.name) { choose(r.id) } } }.fixedSize().padding(.vertical, 8)
                    if g.models.dropFirst(12).contains(where: { $0.id == m.model }) { Text("In use: \(m.modelName)").foregroundStyle(Color.seaText) }
                }
            }
            Button("Connect a provider") { page = "connect" }.padding(.top, 18)
        }
    }

    private func price(_ r: RemoteModel) -> String {
        guard let c = r.cost, c.count == 2, c[0] + c[1] > 0 else { return "" }
        return String(format: ". $%.2f in, $%.2f out per million tokens", c[0], c[1])
    }

    private func choose(_ id: String) { m.model = id; m.set(["model": id]) }

    private func pick(_ id: String, _ name: String, _ note: String) -> some View {
        Button { choose(id) } label: {
            HStack(spacing: 12) {
                Image(systemName: m.model == id ? "largecircle.fill.circle" : "circle").foregroundStyle(m.model == id ? Color.seaText : .secondary).font(.system(size: 17))
                VStack(alignment: .leading, spacing: 1) { Text(name); Text(note).font(.callout).foregroundStyle(.secondary) }
                Spacer(minLength: 0)
                if m.model == id, m.engine["planner"] == "loading" { Text("Loading").font(.callout).foregroundStyle(.secondary) }
            }
            .padding(.vertical, 9).contentShape(Rectangle())
        }
        .buttonStyle(.plain).overlay(alignment: .top) { Divider() }
        .accessibilityAddTraits(m.model == id ? .isSelected : [])
    }

    private func title(_ t: String, _ s: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(t).font(.system(size: 21, weight: .bold)); Text(s).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        .padding(.bottom, 14)
    }
}

struct Line<Trailing: View>: View {
    let title: String, note: String
    @ViewBuilder let trailing: Trailing
    init(_ t: String, _ n: String, @ViewBuilder _ x: () -> Trailing) { title = t; note = n; trailing = x() }
    var body: some View {
        HStack(spacing: 14) {
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                if !note.isEmpty { Text(note).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
            Spacer(minLength: 0)
            trailing
        }
        .padding(.vertical, 12).overlay(alignment: .top) { Divider() }
    }
}

struct ConnectView: View {
    var m: AppModel
    var done: () -> Void
    @State private var search = ""
    @State private var chosen = "anthropic"
    @State private var key = ""
    @State private var name = ""
    @State private var address = ""
    @State private var api = "openai-completions"

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Connect a provider").font(.system(size: 21, weight: .bold)); Text("Keys are stored in your Mac’s Keychain.").foregroundStyle(.secondary)
            }
            HStack(alignment: .top, spacing: 24) {
                VStack(alignment: .leading, spacing: 8) {
                    TextField("Search providers", text: $search).textFieldStyle(.roundedBorder)
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 2) {
                            item("custom", "Custom address")
                            ForEach(m.catalog.filter { search.isEmpty || $0.name.localizedCaseInsensitiveContains(search) }) { item($0.id, $0.name) }
                        }
                    }
                    .frame(height: 340)
                }
                .frame(width: 200)
                form.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    private func item(_ id: String, _ n: String) -> some View {
        Button(n) { chosen = id; key = ""; m.connectError = ""; m.connected = nil }
            .buttonStyle(.plain).padding(.horizontal, 10).padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading)
            .background(chosen == id ? Color.sea : .clear, in: RoundedRectangle(cornerRadius: 7)).foregroundStyle(chosen == id ? .white : .primary).contentShape(Rectangle())
            .accessibilityAddTraits(chosen == id ? .isSelected : [])
    }

    @ViewBuilder private var form: some View {
        let p = m.catalog.first { $0.id == chosen }
        let title = chosen == "custom" ? "Custom address" : p?.name ?? ""
        VStack(alignment: .leading, spacing: 12) {
            Text(title).fontWeight(.semibold)
            if let c = m.connected {
                Label("Connected", systemImage: "checkmark.circle.fill").foregroundStyle(Color.seaText)
                if let ms = c.ms {
                    Text("The first step took \(String(format: "%.1f", Double(ms) / 1000)) seconds, and the test plan was \(c.right ? "right" : "wrong. Another model may work better").").fixedSize(horizontal: false, vertical: true)
                }
                Text("Now choose which of its models to use.").foregroundStyle(.secondary)
                Button("Choose a model") { m.connected = nil; key = ""; done() }.buttonStyle(.borderedProminent)
            } else {
                if chosen == "custom" {
                    field("Name") { TextField("My server", text: $name) }
                    field("Address") { TextField("https://llm.example.com/v1", text: $address) }
                    field("Format") {
                        Picker("Format", selection: $api) {
                            Text("OpenAI Chat Completions").tag("openai-completions"); Text("OpenAI Responses").tag("openai-responses")
                            Text("Anthropic Messages").tag("anthropic-messages"); Text("Google Generative AI").tag("google-generative-ai")
                        }.labelsHidden()
                    }
                }
                field("API key") { SecureField("Paste your key", text: $key).onSubmit(connect) }
                if chosen == "custom" {
                    Text("Models are read from this address. A server on this Mac needs no key.").note()
                } else {
                    Text("Create a key at \(p?.keys ?? "the provider’s website"). The provider bills you directly.").note()
                    Text("When you send a request, the text of the window you are using goes to \(title). Pictures stay off until you allow them.").note()
                }
                if !m.connectError.isEmpty { Text(m.connectError).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                HStack {
                    Button("Connect and test speed", action: connect).buttonStyle(.borderedProminent).disabled(m.connecting || (chosen == "custom" ? address.isEmpty : key.isEmpty))
                    if m.connecting { ProgressView().controlSize(.small) }
                }
            }
        }
    }

    private func connect() {
        guard !m.connecting else { return }
        m.connecting = true; m.connectError = ""
        m.core.send("connect", chosen == "custom" ? ["provider": "", "name": name, "base": address, "api": api, "key": key] : ["provider": chosen, "key": key])
    }

    private func field(_ l: String, @ViewBuilder _ c: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 4) { Text(l).font(.callout); c().textFieldStyle(.roundedBorder).accessibilityLabel(l) }
    }
}

extension Text { func note() -> some View { font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
extension Notification.Name { static let settingsPage = Notification.Name("settingsPage") }

/// Catches one key combination while recording a shortcut.
struct KeyCatcher: NSViewRepresentable {
    @Binding var on: Bool
    var got: (NSEvent) -> Void
    final class Box { var monitor: Any? }
    func makeCoordinator() -> Box { Box() }
    func makeNSView(context: Context) -> NSView { NSView() }
    func updateNSView(_ v: NSView, context: Context) {
        if on, context.coordinator.monitor == nil {
            context.coordinator.monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { e in got(e); return nil }
        } else if !on, let m = context.coordinator.monitor {
            NSEvent.removeMonitor(m); context.coordinator.monitor = nil
        }
    }
}
