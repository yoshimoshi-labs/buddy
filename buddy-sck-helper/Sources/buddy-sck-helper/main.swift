import Foundation

if #unavailable(macOS 13.0) {
    fputs("buddy-sck-helper: requires macOS 13.0 or later\n", stderr)
    exit(1)
}

let bundleIDs = parseBundleIDs()
guard !bundleIDs.isEmpty else {
    fputs("Usage: buddy-sck-helper --apps <bundle-id> [bundle-id ...]\n", stderr)
    exit(1)
}

let exitCode = runBlocking {
    do {
        let capture = try await AudioCapture.start(bundleIDs: bundleIDs)
        fputs("buddy-sck-helper: capture started — writing 16 kHz mono f32 PCM to stdout\n", stderr)
        await waitForTermination()
        fputs("buddy-sck-helper: stopping\n", stderr)
        try await capture.stop()
        return Int32(0)
    } catch {
        fputs("buddy-sck-helper: fatal error: \(error)\n", stderr)
        return Int32(1)
    }
}

exit(exitCode)

// MARK: - Helpers

func parseBundleIDs() -> Set<String> {
    let args = Array(CommandLine.arguments.dropFirst())
    guard let idx = args.firstIndex(of: "--apps") else { return [] }
    let ids = args[(idx + 1)...].prefix(while: { !$0.hasPrefix("-") })
    return Set(ids)
}

/// Runs an async closure and blocks the calling thread until it returns.
func runBlocking<T: Sendable>(_ body: @escaping @Sendable () async -> T) -> T {
    let sem = DispatchSemaphore(value: 0)
    var result: T?
    Task {
        result = await body()
        sem.signal()
    }
    sem.wait()
    return result!
}

/// Suspends until SIGTERM or SIGINT is received.
@Sendable func waitForTermination() async {
    await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
        signal(SIGTERM, SIG_IGN)
        signal(SIGINT,  SIG_IGN)

        let sigtermSrc = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .global())
        let sigintSrc  = DispatchSource.makeSignalSource(signal: SIGINT,  queue: .global())

        var done = false
        let finish: () -> Void = {
            guard !done else { return }
            done = true
            sigtermSrc.cancel()
            sigintSrc.cancel()
            continuation.resume()
        }

        sigtermSrc.setEventHandler(handler: finish)
        sigintSrc.setEventHandler(handler: finish)
        sigtermSrc.resume()
        sigintSrc.resume()
    }
}
