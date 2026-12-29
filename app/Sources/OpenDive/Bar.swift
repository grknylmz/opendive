import SwiftUI

extension Color {
    static let dive = Color(red: 1, green: 0.353, blue: 0.212)
    static let sea = Color(red: 0.051, green: 0.361, blue: 0.388)
    /// `sea` as text: lighter on a dark window.
    static let seaText = Color(nsColor: NSColor(name: nil) { $0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? NSColor(srgbRed: 0.43, green: 0.82, blue: 0.80, alpha: 1) : NSColor(srgbRed: 0.051, green: 0.361, blue: 0.388, alpha: 1) })
    static let glass = Color(red: 0.078, green: 0.125, blue: 0.122)
    static let soft = Color(red: 0.68, green: 0.74, blue: 0.73)
}

/// The floating bar: one line to ask in, and what is going on underneath it.
struct BarView: View {
    @Bindable var m: AppModel
    var listening: Bool
    var mic: () -> Void
    var hide: () -> Void
    var resized: (CGFloat) -> Void
    @FocusState private var typing: Bool
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            head
            if m.phase == .confirming, let q = m.question { confirm(q) } else { detail }
        }
        .foregroundStyle(.white)
        .frame(width: 460)
        .fixedSize(horizontal: false, vertical: true)
        .background(Color.glass.opacity(0.96), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(.white.opacity(0.09)))
        .environment(\.colorScheme, .dark)
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { resized($0) }
        .frame(maxHeight: .infinity, alignment: .top)
        .onChange(of: m.running) { _, r in if !r { typing = true } }
        .onAppear { typing = true }
        .onReceive(NotificationCenter.default.publisher(for: .focusBar)) { _ in typing = true }
    }

    // MARK: the first line

    private var head: some View {
        HStack(spacing: 11) {
            Signal(live: listening || m.phase == .planning || m.phase == .acting || m.phase == .loading, still: still)
            VStack(alignment: .leading, spacing: 1) {
                if m.running {
                    Text(title).font(.system(size: 14.5)).lineLimit(3).fixedSize(horizontal: false, vertical: true)
                } else if listening && !m.heard.isEmpty {
                    Text(m.heard).font(.system(size: 14.5)).fixedSize(horizontal: false, vertical: true)
                } else {
                    TextField("", text: $m.draft, prompt: Text(prompt).foregroundStyle(Color.soft))
                        .textFieldStyle(.plain).font(.system(size: 14.5)).focused($typing)
                        .onSubmit { m.submit(m.draft) }
                        .accessibilityLabel("Request")
                }
                if !subtitle.isEmpty {
                    Text(subtitle).font(.system(size: 12)).foregroundStyle(Color.soft).fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
            buttons
        }
        .padding(.leading, 16).padding(.trailing, 9).padding(.vertical, 8)
        .frame(minHeight: 50)
    }

    private var prompt: String { m.asksUser ? "Your answer" : "What should I do?" }

    private var title: String {
        switch m.phase {
        case .confirming: m.question?.title ?? m.request
        case .paused: "Paused while you use \(m.app.isEmpty ? "the app" : m.app)"
        case .handover: m.note
        case .stopping: "Stopping"
        default: m.request
        }
    }

    private var subtitle: String {
        if !m.engineProblem.isEmpty { return m.engineProblem }
        switch m.phase {
        case .loading: return "Loading \(m.modelName)"
        case .paused: return m.steps.isEmpty ? "" : "\(m.steps.filter { $0.status == "done" }.count) done so far"
        case .planning, .acting: return m.online.map { "Using \(m.modelName) from \($0.name)" } ?? ""
        case .watching: return "Watching \(m.app). You can go on working"
        case .confirming, .handover, .stopping: return ""
        default: return listening && m.heard.isEmpty ? "Listening" : m.whereLine
        }
    }

    @ViewBuilder private var buttons: some View {
        switch m.phase {
        case .confirming: EmptyView()
        case .paused, .handover:
            Button("Continue") { m.resume() }.buttonStyle(BarButton(main: true))
            Button("Stop") { m.stop() }.buttonStyle(BarButton())
        case .planning, .acting, .loading, .watching:
            Button("Stop") { m.stop() }.buttonStyle(BarButton()).help("Or press Escape twice")
        case .stopping: EmptyView()
        default:
            if m.model.isEmpty && m.statusSeen {
                Button("Set up") { m.onOpenSettings?("setup") }.buttonStyle(BarButton(main: true))
            } else if m.draft.isEmpty {
                Button(listening ? "Mute" : "Speak", action: mic).buttonStyle(BarButton()).keyboardShortcut("d", modifiers: .command).help("⌘D")
            } else {
                Button("Go") { m.submit(m.draft) }.buttonStyle(BarButton(main: true))
            }
            Button(action: hide) { Image(systemName: "xmark").font(.system(size: 11, weight: .bold)) }.buttonStyle(BarButton()).accessibilityLabel("Hide")
        }
    }

    // MARK: underneath

    @ViewBuilder private var detail: some View {
        let rows = m.running ? Array(m.steps.suffix(5)) : []
        if !m.warning.isEmpty {
            Label(m.warning, systemImage: "exclamationmark.triangle.fill").font(.system(size: 12.5)).foregroundStyle(.yellow)
                .fixedSize(horizontal: false, vertical: true).padding(.leading, 16).padding(.trailing, 16).padding(.bottom, 10)
        }
        if !m.answers.isEmpty {
            ScrollView {
                Text(m.answers.joined(separator: "\n\n")).font(.system(size: 14)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize).frame(maxHeight: 260).fixedSize(horizontal: false, vertical: true)
            .padding(.leading, 47).padding(.trailing, 16).padding(.bottom, 12)
        }
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: 5) {
                ForEach(rows) { s in
                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        Text(icon(s)).foregroundStyle(s.status == "running" ? Color.dive : .soft).fontWeight(.bold).frame(width: 18, alignment: .leading)
                        Text(s.label).foregroundStyle(s.status == "running" ? .white : .soft).lineLimit(2)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            .font(.system(size: 13.5)).padding(.leading, 47).padding(.trailing, 16).padding(.bottom, 12)
        }
        if !m.running, !m.result.isEmpty {
            HStack(alignment: .center, spacing: 10) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(m.result).font(.system(size: 14)).foregroundStyle(m.phase == .failed ? Color(red: 1, green: 0.72, blue: 0.62) : .white).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    if !m.note.isEmpty { Text(m.note).font(.system(size: 12)).foregroundStyle(Color.soft) }
                }
                Spacer(minLength: 0)
                if m.canKeep { Button("Remember") { m.keep() }.buttonStyle(BarButton()).help("Run it again later without planning") }
                if m.canUndo { Button("Undo") { m.undo() }.buttonStyle(BarButton()) }
            }
            .padding(.leading, 47).padding(.trailing, 9).padding(.bottom, 12)
        }
    }

    private func icon(_ s: Step) -> String {
        switch s.status { case "done": "✓"; case "running": "›"; case "failed": "!"; default: "·" }
    }

    private func confirm(_ q: Question) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Grid(alignment: .topLeading, horizontalSpacing: 14, verticalSpacing: 4) {
                ForEach(Array(q.details.enumerated()), id: \.offset) { _, d in
                    GridRow {
                        Text(d.first ?? "").foregroundStyle(Color.soft)
                        Text(d.last ?? "").textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            HStack(spacing: 8) {
                // No default key: Return must never approve by accident.
                Button(q.action) { m.approve() }.buttonStyle(BarButton(main: true))
                Button("Don’t \(q.action.prefix(1).lowercased() + q.action.dropFirst())") { m.decline() }.buttonStyle(BarButton())
            }
        }
        .font(.system(size: 13.5)).padding(.leading, 47).padding(.trailing, 16).padding(.bottom, 14)
    }
}

struct BarButton: ButtonStyle {
    var main = false
    func makeBody(configuration c: Configuration) -> some View {
        c.label.font(.system(size: 13.5, weight: main ? .semibold : .regular))
            .padding(.horizontal, 12).padding(.vertical, 7)
            .background(main ? Color.white : .white.opacity(c.isPressed ? 0.24 : 0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .foregroundStyle(main ? Color.glass : .white)
            .contentShape(Rectangle())
    }
}

/// Three bars that move while OpenDive listens or works.
struct Signal: View {
    var live: Bool, still: Bool
    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: !live || still)) { t in
            HStack(spacing: 2) {
                ForEach(0..<3) { i in
                    let h = live ? (still ? 12 : 6 + 12 * abs(sin(t.date.timeIntervalSinceReferenceDate * 4.5 + Double(i)))) : 5
                    Capsule().fill(live ? Color.dive : .soft.opacity(0.7)).frame(width: 3, height: h)
                }
            }
        }
        .frame(width: 20, height: 20).accessibilityHidden(true)
    }
}

extension Notification.Name { static let focusBar = Notification.Name("focusBar") }
