import Foundation

/// Runs OpenDive Core and exchanges JSON lines with it over pipes only this app holds.
final class CoreLink {
    private var pid: pid_t = 0
    private var input: FileHandle?
    private let queue = DispatchQueue(label: "core.link")
    private var restarts = 0
    var onEvent: (([String: Any]) -> Void)?
    var onExit: ((String) -> Void)?
    private var closing = false

    /// Core is its own app inside this one, so macOS asks for its permissions separately.
    static var executable: URL {
        if let p = ProcessInfo.processInfo.environment["OPENDIVE_CORE"] { return URL(fileURLWithPath: p) }
        return Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/OpenDive Core.app/Contents/MacOS/opendive-core")
    }

    func start() {
        var toCore: [Int32] = [0, 0], fromCore: [Int32] = [0, 0]
        guard pipe(&toCore) == 0, pipe(&fromCore) == 0 else { onExit?("OpenDive could not start its engine"); return }
        var files: posix_spawn_file_actions_t?
        posix_spawn_file_actions_init(&files)
        posix_spawn_file_actions_adddup2(&files, toCore[0], 0)
        posix_spawn_file_actions_adddup2(&files, fromCore[1], 1)
        posix_spawn_file_actions_addinherit_np(&files, 2)
        var attr: posix_spawnattr_t?
        posix_spawnattr_init(&attr)
        posix_spawnattr_setflags(&attr, Int16(POSIX_SPAWN_CLOEXEC_DEFAULT))
        // Core answers for its own permissions instead of this app. When a test starts the app
        // from a terminal, Core uses the terminal's: that lends nothing the starter lacks.
        if ProcessInfo.processInfo.environment["OPENDIVE_SHARE_PERMISSIONS"] == nil, let f = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "responsibility_spawnattrs_setdisclaim") {
            typealias F = @convention(c) (UnsafeMutablePointer<posix_spawnattr_t?>, Int32) -> Int32
            _ = unsafeBitCast(f, to: F.self)(&attr, 1)
        }
        let path = Self.executable.path
        var argv: [UnsafeMutablePointer<CChar>?] = [strdup(path), strdup("serve"), nil]
        let rc = posix_spawn(&pid, path, &files, &attr, &argv, environ)
        argv.forEach { free($0) }
        posix_spawn_file_actions_destroy(&files)
        posix_spawnattr_destroy(&attr)
        close(toCore[0]); close(fromCore[1])
        guard rc == 0 else {
            close(toCore[1]); close(fromCore[0])
            onExit?("OpenDive’s engine is missing. Please reinstall the app")
            return
        }
        signal(SIGPIPE, SIG_IGN)
        input = FileHandle(fileDescriptor: toCore[1], closeOnDealloc: true)
        let out = FileHandle(fileDescriptor: fromCore[0], closeOnDealloc: true)
        Thread.detachNewThread { [weak self] in self?.read(out) }
    }

    private func read(_ h: FileHandle) {
        var buf = Data()
        while true {
            let d = h.availableData
            if d.isEmpty { break }
            buf.append(d)
            while let i = buf.firstIndex(of: 10) {
                let line = buf[buf.startIndex..<i]
                buf.removeSubrange(buf.startIndex...i)
                if let v = try? JSONSerialization.jsonObject(with: line) as? [String: Any] {
                    DispatchQueue.main.async { self.onEvent?(v) }
                }
            }
        }
        var status: Int32 = 0
        waitpid(pid, &status, 0)
        DispatchQueue.main.async { [self] in
            input = nil
            guard !closing else { return }
            restarts += 1
            if restarts <= 3 {
                onExit?("")
                DispatchQueue.main.asyncAfter(deadline: .now() + Double(restarts)) { self.start() }
            } else {
                onExit?("OpenDive’s engine keeps stopping. Please restart your Mac or reinstall the app")
            }
        }
    }

    func send(_ what: String, _ args: [String: Any] = [:]) {
        var m = args
        m["do"] = what
        guard let d = try? JSONSerialization.data(withJSONObject: m) else { return }
        queue.async { [weak self] in try? self?.input?.write(contentsOf: d + [10]) }
    }

    func close_() {
        closing = true
        queue.sync { try? input?.close(); input = nil }
    }
}
