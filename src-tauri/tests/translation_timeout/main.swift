import Foundation

let finished = DispatchSemaphore(value: 0)
let reply = Reply(context: nil) { _, code, detail in
    precondition(code == Code.failed.rawValue)
    precondition(detail.map(String.init(cString:)) == "timeout")
    finished.signal()
}
reply.armTimeout(seconds: 1)
reply.armTimeout(seconds: 30)
precondition(finished.wait(timeout: .now() + 2) == .timedOut)
precondition(reply.pending)

reply.armTimeout(seconds: 1)
precondition(finished.wait(timeout: .now() + 5) == .success)
precondition(!reply.pending)
precondition(!reply.send(.ok, "late result"))
