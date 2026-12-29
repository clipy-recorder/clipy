// Apple's on-device language model for Do (macOS 26 and later): which control
// of a list did the person mean? `crates/clipy-local-act/src/pick.rs` asks
// only when their words nearly name one, and takes only an answer it had in
// mind itself. Nothing leaves the Mac and nothing is downloaded: the model is
// part of Apple Intelligence, and without that it is simply not there.
//
// An older SDK compiles this to stubs, so Do keeps asking the chosen model.

import Foundation

#if canImport(FoundationModels) && compiler(>=6.2)
import FoundationModels

/// By hand: the macros for this need the whole of Xcode to build.
@available(macOS 26.0, *)
private func choice() throws -> GenerationSchema {
    let number = DynamicGenerationSchema.Property(
        name: "number", description: "The number of the control, or -1",
        schema: DynamicGenerationSchema(type: Int.self))
    return try GenerationSchema(
        root: DynamicGenerationSchema(name: "Choice", properties: [number]), dependencies: [])
}

/// A session that has read one list already. It answers once: what it said
/// before must not colour the next answer.
@available(macOS 26.0, *)
private final class Waiting: @unchecked Sendable {
    static let shared = Waiting()
    private let lock = NSLock()
    private var instructions = ""
    private var session: LanguageModelSession?

    func ready(_ text: String) {
        let session = make(text)
        session.prewarm()
        lock.lock()
        defer { lock.unlock() }
        self.instructions = text
        self.session = session
    }

    func take(_ text: String) -> LanguageModelSession {
        lock.lock()
        defer { lock.unlock() }
        let waiting = instructions == text ? session : nil
        session = nil
        return waiting ?? make(text)
    }

    private func make(_ text: String) -> LanguageModelSession {
        // Its input is other apps' words, which the default guardrails refuse
        // now and then. The answer is only a number.
        let model = SystemLanguageModel(guardrails: .permissiveContentTransformations)
        return LanguageModelSession(model: model, instructions: text)
    }
}

private final class Answer: @unchecked Sendable {
    var number: Int32 = -1
}
#endif

@_cdecl("clipy_fm_available")
public func clipy_fm_available() -> Bool {
    #if canImport(FoundationModels) && compiler(>=6.2)
    if #available(macOS 26.0, *) {
        return SystemLanguageModel.default.isAvailable
    }
    #endif
    return false
}

@_cdecl("clipy_fm_ready")
public func clipy_fm_ready(_ instructions: UnsafePointer<CChar>) {
    #if canImport(FoundationModels) && compiler(>=6.2)
    if #available(macOS 26.0, *) {
        Waiting.shared.ready(String(cString: instructions))
    }
    #endif
}

/// Called on a plain thread, never on Swift's own. -1: none, or not in time.
@_cdecl("clipy_fm_pick")
public func clipy_fm_pick(
    _ instructions: UnsafePointer<CChar>, _ said: UnsafePointer<CChar>, _ milliseconds: Int32
) -> Int32 {
    #if canImport(FoundationModels) && compiler(>=6.2)
    if #available(macOS 26.0, *) {
        let session = Waiting.shared.take(String(cString: instructions))
        let prompt = "They said: \"\(String(cString: said))\""
        let answer = Answer()
        let done = DispatchSemaphore(value: 0)
        let task = Task.detached {
            let options = GenerationOptions(sampling: .greedy)
            if let schema = try? choice(),
                let said = try? await session.respond(
                    to: prompt, schema: schema, options: options),
                let number = try? said.content.value(Int.self, forProperty: "number")
            {
                answer.number = Int32(clamping: number)
            }
            done.signal()
        }
        guard done.wait(timeout: .now() + .milliseconds(Int(milliseconds))) == .success else {
            task.cancel()
            return -1
        }
        return answer.number
    }
    #endif
    return -1
}
