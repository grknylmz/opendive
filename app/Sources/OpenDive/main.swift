import AppKit
import SwiftUI

/// The bar: takes typing without making OpenDive the active app.
final class BarPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    var onEscape: (() -> Void)?
    override func cancelOperation(_ sender: Any?) { onEscape?() }
}

@MainActor final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    let m = AppModel()
    let speech = SpeechInput()
    var bar: BarPanel!
    var overlays: [NSPanel] = []
    var closers: [Int: NSPanel] = [:]
    var status: NSStatusItem!
    var settings: NSWindow?
    var listening = false { didSet { renderBar() } }
    private var host: NSHostingView<BarView>!

    func applicationDidFinishLaunching(_ n: Notification) {
        buildMenu()
        status = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        status.button?.image = NSImage(systemSymbolName: "arrow.down.forward.circle.fill", accessibilityDescription: "OpenDive")
        let menu = NSMenu()
        menu.addItem(withTitle: "Open OpenDive", action: #selector(toggleBar), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Stop", action: #selector(stopTask), keyEquivalent: "").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "Settings…", action: #selector(openSettings), keyEquivalent: ",").target = self
        menu.addItem(withTitle: "Setup…", action: #selector(openSetup), keyEquivalent: "").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "Quit OpenDive", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        status.menu = menu

        buildBar()
        buildOverlays()
        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { [weak self] _ in MainActor.assumeIsolated { self?.buildOverlays() } }
        Hotkey.shared.action = { [weak self] in self?.toggleBar() }
        if !Hotkey.shared.register() { m.engineProblem = "Another app uses \(Hotkey.shared.label). Choose another shortcut in Settings" }

        speech.onPartial = { [weak self] t in
            guard let self else { return }
            m.heard = t
            // "Stop" acts at once; everything else waits for the end of the sentence.
            if m.running, ["stop", "stop.", "stop!", "cancel", "cancel."].contains(t.lowercased()) { m.stop() } else { m.core.send("partial", ["text": t]) }
        }
        speech.onFinal = { [weak self] t in
            guard let self else { return }
            m.heard = ""
            if !["stop", "stop.", "stop!", "cancel", "cancel."].contains(t.lowercased()) { m.submit(t) }
        }
        speech.onProblem = { [weak self] t in self?.listening = false; self?.m.result = t; self?.m.phase = .failed }
        m.onSubmit = { [weak self] in self?.giveKeyboardBack() }
        m.onNotify = { [weak self] in
            guard let self else { return }
            // Shown without taking the keyboard away from what the user does now.
            if !bar.isVisible {
                let s = NSScreen.main?.visibleFrame ?? .zero
                top = s.maxY - 12
                bar.setFrameOrigin(NSPoint(x: s.midX - 230, y: s.maxY - 12 - bar.frame.height))
            }
            bar.orderFrontRegardless()
            NSSound(named: "Glass")?.play()
        }
        m.onOpenSettings = { [weak self] p in self?.showSettings(p) }
        m.start()
        watchMarks()
        Task { @MainActor in
            for _ in 0..<50 where !m.statusSeen { try? await Task.sleep(for: .milliseconds(100)) }
            if m.setupNeeded { showSettings("setup") } else if CommandLine.arguments.contains("--open") { toggleBar() }
        }
    }

    /// Without a menu, Copy and Paste would not work in text fields.
    private func buildMenu() {
        let main = NSMenu(), app = NSMenuItem(), edit = NSMenuItem()
        main.addItem(app); main.addItem(edit)
        app.submenu = NSMenu()
        app.submenu?.addItem(withTitle: "Settings…", action: #selector(openSettings), keyEquivalent: ",").target = self
        app.submenu?.addItem(withTitle: "Quit OpenDive", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        let e = NSMenu(title: "Edit"); edit.submenu = e
        e.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        e.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        e.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        e.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        e.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        NSApp.mainMenu = main
    }

    // MARK: bar

    private func view() -> BarView {
        BarView(m: m, listening: listening, mic: { [weak self] in self?.toggleMic() }, hide: { [weak self] in self?.hideBar() },
                resized: { [weak self] h in self?.fit(h) })
    }

    private func renderBar() { host?.rootView = view() }

    private func buildBar() {
        bar = BarPanel(contentRect: NSRect(x: 0, y: 0, width: 460, height: 60), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        bar.level = .statusBar
        bar.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        bar.isOpaque = false; bar.backgroundColor = .clear; bar.hasShadow = true
        bar.isMovableByWindowBackground = true; bar.hidesOnDeactivate = false; bar.isReleasedWhenClosed = false
        bar.title = "OpenDive"
        bar.delegate = self
        bar.onEscape = { [weak self] in
            guard let self else { return }
            // While something runs, Escape twice stops it (Core listens for that).
            if !m.running { if m.draft.isEmpty { hideBar() } else { m.draft = "" } }
        }
        host = NSHostingView(rootView: view())
        host.sizingOptions = []
        bar.contentView = host
    }

    /// Grows and shrinks with its content; the top edge stays where it is.
    private func fit(_ h: CGFloat) {
        let t = top ?? bar.frame.maxY
        guard h > 0, abs(bar.frame.height - h) > 0.5 else { return }
        bar.setFrame(NSRect(x: bar.frame.minX, y: t - h, width: 460, height: h), display: true)
        bar.invalidateShadow()
    }

    private var top: CGFloat?

    @objc func toggleBar() {
        if bar.isVisible && bar.isKeyWindow && !m.running { hideBar(); return }
        if !bar.isVisible {
            let s = (NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) } ?? NSScreen.main)?.visibleFrame ?? .zero
            top = s.maxY - 12
            bar.setFrameOrigin(NSPoint(x: s.midX - 230, y: s.maxY - 12 - bar.frame.height))
            if !m.running { m.result = ""; m.note = ""; m.answers = []; m.warning = ""; m.phase = .idle }
        }
        bar.makeKeyAndOrderFront(nil)
        NotificationCenter.default.post(name: .focusBar, object: nil)
        m.core.send("open")
    }

    /// After a request the keys belong to the user's app again; the bar stays visible.
    private func giveKeyboardBack() {
        guard bar.isKeyWindow else { return }
        bar.orderOut(nil)
        bar.orderFrontRegardless()
    }

    func hideBar() {
        if listening { toggleMic() }
        m.core.send("clear")
        bar.orderOut(nil)
    }

    func windowDidMove(_ n: Notification) { if n.object as? NSWindow === bar, NSEvent.pressedMouseButtons != 0 { top = bar.frame.maxY } }
    func windowDidBecomeKey(_ n: Notification) { if n.object as? NSWindow === bar { m.core.send("bar", ["focused": true]) } }
    func windowDidResignKey(_ n: Notification) { if n.object as? NSWindow === bar { m.core.send("bar", ["focused": false]) } }

    func toggleMic() {
        if listening { speech.stop(); listening = false; m.heard = "" } else { listening = true; Task { await speech.start() } }
    }

    @objc func stopTask() { m.stop() }

    // MARK: overlay

    private func panel(_ f: NSRect) -> NSPanel {
        let p = NSPanel(contentRect: f, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.level = .statusBar; p.isOpaque = false; p.backgroundColor = .clear; p.hasShadow = false; p.hidesOnDeactivate = false; p.isReleasedWhenClosed = false
        // Transient: marks belong to windows, so they go away while Mission Control moves those.
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        return p
    }

    private func buildOverlays() {
        overlays.forEach { $0.orderOut(nil) }
        let h = NSScreen.screens.first?.frame.height ?? 0
        overlays = NSScreen.screens.map { s in
            let p = panel(s.frame)
            p.ignoresMouseEvents = true
            p.level = NSWindow.Level(NSWindow.Level.statusBar.rawValue - 1)
            // Core counts from the top left of the main screen, AppKit from its bottom left.
            p.contentView = NSHostingView(rootView: OverlayView(m: m, screen: CGRect(x: s.frame.minX, y: h - s.frame.maxY, width: s.frame.width, height: s.frame.height)))
            p.setFrame(s.frame, display: false)
            return p
        }
        showOverlays()
    }

    private func showOverlays() {
        let on = !m.marks.isEmpty || m.running && m.pointer != nil
        for p in overlays where p.isVisible != on { on ? p.orderFrontRegardless() : p.orderOut(nil) }
    }

    /// Shows the overlay only while there is something on it, and a small button on each mark.
    private func watchMarks() {
        withObservationTracking { _ = (m.marks, m.pointer, m.phase) } onChange: { [weak self] in
            DispatchQueue.main.async { MainActor.assumeIsolated { self?.marksChanged() } }
        }
    }

    private func marksChanged() {
        showOverlays()
        let h = NSScreen.screens.first?.frame.height ?? 0
        for (id, p) in closers where !m.marks.contains(where: { $0.id == id }) { p.orderOut(nil); closers[id] = nil }
        for k in m.marks {
            let at: NSPoint = k.kind == "note" ? NSPoint(x: (NSScreen.screens.first?.frame.width ?? 0) / 2 - 150, y: 170) : NSPoint(x: k.frame.minX - 17, y: h - k.frame.minY - 3)
            if closers[k.id] == nil {
                let p = panel(NSRect(x: 0, y: 0, width: 20, height: 20))
                p.contentView = NSHostingView(rootView: Button { [weak self] in self?.m.core.send("clear", ["mark": k.id]) } label: {
                    Image(systemName: "xmark.circle.fill").font(.system(size: 17)).foregroundStyle(.white, Color.glass)
                }.buttonStyle(.plain).accessibilityLabel("Remove mark"))
                closers[k.id] = p
                p.orderFrontRegardless()
            }
            closers[k.id]?.setFrameOrigin(at)
        }
        watchMarks()
    }

    // MARK: settings

    @objc func openSettings() { showSettings("settings") }
    @objc func openSetup() { showSettings("setup") }

    func showSettings(_ page: String) {
        if settings == nil {
            let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 620, height: 560), styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
            w.title = "OpenDive"; w.isReleasedWhenClosed = false; w.center()
            w.contentView = NSHostingView(rootView: SettingsView(m: m, page: page))
            settings = w
        }
        NotificationCenter.default.post(name: .settingsPage, object: page)
        settings?.makeKeyAndOrderFront(nil)
        if ProcessInfo.processInfo.environment["OPENDIVE_SHARE_PERMISSIONS"] == nil { NSApp.activate() }
    }

    func applicationShouldHandleReopen(_ s: NSApplication, hasVisibleWindows: Bool) -> Bool { m.setupNeeded ? openSetup() : toggleBar(); return false }
    func applicationWillTerminate(_ n: Notification) { m.core.close_() }
}

let args = CommandLine.arguments
if args.contains("--transcribe") {
    Task { @MainActor in await SpeechInput.transcribe(); exit(0) }
    dispatchMain()
}
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let delegate = MainActor.assumeIsolated { AppDelegate() }
app.delegate = delegate
app.run()
