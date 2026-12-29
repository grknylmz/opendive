import AVFAudio
import AVFoundation
import Speech

/// Notices when someone stops talking, from the sound itself: recognized words arrive in bursts
/// and say little about when the voice ended.
struct PauseDetector {
    private var floor: Float = 0.003
    private var spoke = false
    private var quiet = 0.0
    /// A request is finished after this much silence.
    static let pause = 0.75

    /// Takes the loudness of a stretch of sound; true once when a pause follows speech.
    mutating func ended(rms: Float, seconds: Double) -> Bool {
        if rms > max(floor * 3.5, 0.008) {
            spoke = true; quiet = 0
            return false
        }
        // Follow the room's noise slowly, and only while nobody speaks.
        floor = min(max(floor * 0.95 + rms * 0.05, 0.0005), 0.02)
        guard spoke else { return false }
        quiet += seconds
        if quiet >= Self.pause { spoke = false; quiet = 0; return true }
        return false
    }
}

struct SpeechProblem: LocalizedError {
    var errorDescription: String?
    init(_ s: String) { errorDescription = s }
}

/// Speech to text on this Mac. `onPartial` gets the words so far, `onFinal` a finished request.
@MainActor final class SpeechInput {
    var onPartial: ((String) -> Void)?
    var onFinal: ((String) -> Void)?
    var onProblem: ((String) -> Void)?
    private(set) var on = false
    private var audio: AVAudioEngine?
    private var feed: AsyncStream<AnalyzerInput>.Continuation?
    private var tasks: [Task<Void, Never>] = []
    private var analyzer: SpeechAnalyzer?
    /// Words the recognizer will not change any more, and those it still may.
    private var settled = "", open = ""
    private var ending = false

    static func transcriber() async -> SpeechTranscriber? {
        var l = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current)
        if l == nil { l = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en-US")) }
        guard let l else { return nil }
        return SpeechTranscriber(locale: l, transcriptionOptions: [], reportingOptions: [.volatileResults, .fastResults], attributeOptions: [])
    }

    func start() async {
        guard !on else { return }
        // A recorded voice stands in for the microphone in tests.
        let file = ProcessInfo.processInfo.environment["OPENDIVE_TEST_AUDIO"].map { URL(fileURLWithPath: $0) }
        if file == nil {
            guard await AVCaptureDevice.requestAccess(for: .audio) else {
                onProblem?("Allow the microphone in System Settings > Privacy & Security to speak")
                return
            }
        }
        on = true
        do {
            guard let t = await Self.transcriber() else { throw SpeechProblem("Speech is not available in your language yet") }
            // Apple's speech model for this language is downloaded the first time.
            if let r = try await AssetInventory.assetInstallationRequest(supporting: [t]) { try await r.downloadAndInstall() }
            guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [t]) else { throw SpeechProblem("Speech recognition is not ready") }
            let (stream, cont) = AsyncStream<AnalyzerInput>.makeStream()
            feed = cont
            let a = SpeechAnalyzer(modules: [t])
            analyzer = a
            tasks.append(Task { [weak self] in
                do {
                    for try await r in t.results { self?.take(String(r.text.characters), final: r.isFinal) }
                } catch { self?.fail(error) }
            })
            try await a.start(inputSequence: stream)
            guard on else { return }
            if let file { try play(file, to: cont, format) } else { try listen(cont, format) }
        } catch { fail(error) }
    }

    private func listen(_ cont: AsyncStream<AnalyzerInput>.Continuation, _ format: AVAudioFormat) throws {
        let e = AVAudioEngine(), node = e.inputNode, natural = node.outputFormat(forBus: 0)
        guard natural.sampleRate > 0, let conv = AVAudioConverter(from: natural, to: format) else { throw SpeechProblem("No microphone was found") }
        var p = PauseDetector()
        node.installTap(onBus: 0, bufferSize: 1024, format: natural) { [weak self] b, _ in
            if let c = Self.convert(b, conv, format) { cont.yield(AnalyzerInput(buffer: c)) }
            if p.ended(rms: Self.loudness(b), seconds: Double(b.frameLength) / natural.sampleRate) { DispatchQueue.main.async { MainActor.assumeIsolated { self?.paused() } } }
        }
        e.prepare()
        try e.start()
        audio = e
    }

    private func play(_ url: URL, to cont: AsyncStream<AnalyzerInput>.Continuation, _ format: AVAudioFormat) throws {
        let src = try AVAudioFile(forReading: url)
        guard let conv = AVAudioConverter(from: src.processingFormat, to: format) else { throw SpeechProblem("The sound file cannot be read") }
        tasks.append(Task { [weak self] in
            var p = PauseDetector()
            let n = AVAudioFrameCount(src.processingFormat.sampleRate / 40)
            while self?.on == true, let b = AVAudioPCMBuffer(pcmFormat: src.processingFormat, frameCapacity: n) {
                if src.framePosition < src.length { try? src.read(into: b, frameCount: n) } else {
                    // Then silence, as from a quiet room.
                    b.frameLength = n
                    if let d = b.floatChannelData { for c in 0..<Int(src.processingFormat.channelCount) { d[c].update(repeating: 0, count: Int(n)) } }
                }
                if let c = Self.convert(b, conv, format) { cont.yield(AnalyzerInput(buffer: c)) }
                if p.ended(rms: Self.loudness(b), seconds: 0.025) { self?.paused() }
                try? await Task.sleep(for: .milliseconds(25))
            }
        })
    }

    private func fail(_ e: Error) {
        guard on else { return }
        stop()
        onProblem?(e.localizedDescription)
    }

    func stop() {
        on = false
        audio?.inputNode.removeTap(onBus: 0); audio?.stop(); audio = nil
        feed?.finish(); feed = nil
        tasks.forEach { $0.cancel() }; tasks = []
        if let a = analyzer { Task { await a.cancelAndFinishNow() } }
        analyzer = nil
        settled = ""; open = ""; ending = false
    }

    private func take(_ text: String, final: Bool) {
        if final { settled += text; open = "" } else { open = text }
        let all = words
        if !all.isEmpty && !ending { onPartial?(all) }
    }

    private var words: String { (settled + open).trimmingCharacters(in: .whitespacesAndNewlines) }

    /// The voice paused: have the recognizer settle what it heard, then hand it over.
    private func paused() {
        guard on, !ending else { return }
        ending = true
        Task { [weak self] in
            guard let self, let a = self.analyzer else { return }
            try? await a.finalize(through: nil)
            for _ in 0..<20 where !self.open.isEmpty { try? await Task.sleep(for: .milliseconds(20)) }
            let t = self.words
            self.settled = ""; self.open = ""; self.ending = false
            if self.on, !t.isEmpty { self.onFinal?(t) }
        }
    }

    nonisolated static func loudness(_ b: AVAudioPCMBuffer) -> Float {
        guard let d = b.floatChannelData?[0], b.frameLength > 0 else { return 0 }
        var s: Float = 0
        for i in 0..<Int(b.frameLength) { s += d[i] * d[i] }
        return (s / Float(b.frameLength)).squareRoot()
    }

    nonisolated static func convert(_ b: AVAudioPCMBuffer, _ c: AVAudioConverter, _ f: AVAudioFormat) -> AVAudioPCMBuffer? {
        guard let o = AVAudioPCMBuffer(pcmFormat: f, frameCapacity: AVAudioFrameCount(Double(b.frameLength) * f.sampleRate / b.format.sampleRate) + 64) else { return nil }
        var used = false
        var err: NSError?
        c.convert(to: o, error: &err) { _, s in
            if used { s.pointee = .noDataNow; return nil }
            used = true; s.pointee = .haveData; return b
        }
        return err == nil && o.frameLength > 0 ? o : nil
    }

    /// For tests: prints what is recognized and when each request ends.
    static func transcribe() async {
        let s = SpeechInput(), t0 = Date()
        let at = { String(format: "%.2f", Date().timeIntervalSince(t0)) }
        s.onPartial = { print(at(), "partial", $0) }
        s.onFinal = { print(at(), "request", $0) }
        s.onProblem = { print("error:", $0); exit(1) }
        await s.start()
        try? await Task.sleep(for: .seconds(Double(ProcessInfo.processInfo.environment["OPENDIVE_TEST_SECONDS"] ?? "10") ?? 10))
        s.stop()
    }
}
