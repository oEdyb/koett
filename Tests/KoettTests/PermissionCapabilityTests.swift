import AVFoundation
import Foundation
@testable import Koett
import Synchronization
import XCTest

@MainActor
final class PermissionCapabilityTests: XCTestCase {
    func testDeniedPermissionsNeverRunAProbe() async {
        var probes: [PermissionKind] = []
        let center = PermissionCenter(capabilityProbe: { kind in
            probes.append(kind)
            return true
        }, granted: { $0 == .accessibility })
        await center.checkCapabilities()
        XCTAssertEqual(probes, [.accessibility])
        XCTAssertEqual(center.row(.accessibility).capability, true)
        XCTAssertNil(center.row(.microphone).capability)
        XCTAssertNil(center.row(.screenRecording).capability)
    }

    func testGrantedFlagCannotHideFailedCapabilityAndRetryCanRecover() async {
        var works = false
        let center = PermissionCenter(capabilityProbe: { _ in works }, granted: { _ in true })
        XCTAssertNil(center.row(.screenRecording).capability)
        await center.checkCapabilities([.screenRecording])
        XCTAssertEqual(center.row(.screenRecording).capability, false)
        works = true
        await center.checkCapabilities([.screenRecording])
        XCTAssertEqual(center.row(.screenRecording).capability, true)
    }

    func testGrantRevokedDuringProbeCannotAppearReady() async {
        var granted = true
        let center = PermissionCenter(capabilityProbe: { _ in
            granted = false
            return true
        }, granted: { _ in granted })
        await center.checkCapabilities([.accessibility])
        XCTAssertFalse(center.row(.accessibility).allowed)
        XCTAssertNil(center.row(.accessibility).capability)
    }

    func testRealBufferReceiptIsRequiredAndInputAlwaysStops() async throws {
        let available = ProbeInput(providesBuffer: true)
        let received = try await PermissionCapabilities.microphone(input: available)
        XCTAssertTrue(received)
        XCTAssertEqual(available.stops, 1)
        let noBuffers = ProbeInput(providesBuffer: false)
        let timedOut = try await PermissionCapabilities.microphone(input: noBuffers, timeout: .milliseconds(40))
        XCTAssertFalse(timedOut, "Permission alone is insufficient when no buffers arrive")
        XCTAssertEqual(noBuffers.stops, 1)
    }

    func testPartiallyOpenedInputStopsAfterStartFailure() async {
        let input = ProbeInput(providesBuffer: false, failsStart: true)
        do {
            _ = try await PermissionCapabilities.microphone(input: input)
            XCTFail("Start failure must be propagated")
        } catch {}
        XCTAssertEqual(input.stops, 1)
    }

    func testSystemAudioProbeSucceedsWhenFramesArriveAndPersistsVerification() async throws {
        let name = "koett-sysaudio-pass-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        let source = ProbeSystemAudioSource(connected: true)
        let deliverTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(25))
            source.ring.received.store(true, ordering: .releasing)
        }
        defer { deliverTask.cancel() }

        let ok = await PermissionCapabilities.systemAudio(
            makeSource: { source },
            timeout: .milliseconds(300),
            defaults: defaults
        )
        XCTAssertTrue(ok)
        XCTAssertEqual(source.stops, 1)
        XCTAssertTrue(defaults.bool(forKey: PermissionKind.systemAudioVerifiedKey))
    }

    func testSystemAudioProbeReturnsFalseWhenSourceThrows() async throws {
        let name = "koett-sysaudio-throw-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        let ok = await PermissionCapabilities.systemAudio(
            makeSource: { throw NSError(domain: "Fixture", code: 2) },
            timeout: .milliseconds(100),
            defaults: defaults
        )
        XCTAssertFalse(ok)
        XCTAssertFalse(defaults.bool(forKey: PermissionKind.systemAudioVerifiedKey))
    }

    func testSystemAudioProbeReturnsFalseWhenSourceDisconnects() async throws {
        let name = "koett-sysaudio-disconnect-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        let source = ProbeSystemAudioSource(connected: false)
        let ok = await PermissionCapabilities.systemAudio(
            makeSource: { source },
            timeout: .milliseconds(300),
            defaults: defaults
        )
        XCTAssertFalse(ok)
        XCTAssertEqual(source.stops, 1)
        XCTAssertFalse(defaults.bool(forKey: PermissionKind.systemAudioVerifiedKey))
    }

    func testSystemAudioProbeReturnsFalseOnTimeout() async throws {
        let name = "koett-sysaudio-timeout-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        let source = ProbeSystemAudioSource(connected: true)
        let ok = await PermissionCapabilities.systemAudio(
            makeSource: { source },
            timeout: .milliseconds(45),
            defaults: defaults
        )
        XCTAssertFalse(ok)
        XCTAssertEqual(source.stops, 1)
        XCTAssertFalse(defaults.bool(forKey: PermissionKind.systemAudioVerifiedKey))
    }

    func testExplicitSystemAudioCheckProbesWhenUnverifiedAndFlipsRowToReady() async throws {
        let name = "koett-sysaudio-explicit-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        var probed: [PermissionKind] = []
        let center = PermissionCenter(
            defaults: defaults,
            capabilityProbe: { kind in
                probed.append(kind)
                return true
            },
            installedAppURLs: { _ in [] }
        )

        XCTAssertFalse(center.isGranted(.systemAudio))
        XCTAssertFalse(center.row(.systemAudio).allowed)
        XCTAssertNil(center.row(.systemAudio).capability)

        await center.checkCapabilities([.systemAudio])

        XCTAssertEqual(probed, [.systemAudio])
        XCTAssertTrue(defaults.bool(forKey: PermissionKind.systemAudioVerifiedKey))
        XCTAssertTrue(center.isGranted(.systemAudio))
        XCTAssertTrue(center.row(.systemAudio).allowed)
        XCTAssertEqual(center.row(.systemAudio).capability, true)
    }
}

@MainActor
private final class ProbeSystemAudioSource: MeetingAudioSource {
    let ring = MeetingAudioRing(rate: 48_000, channels: 1, capacityFrames: 480)
    var isConnected: Bool
    private(set) var stops = 0

    init(connected: Bool) {
        self.isConnected = connected
    }

    func stop() {
        stops += 1
        ring.stop()
    }
}

@MainActor
private final class ProbeInput: MicrophoneCapturing {
    let format = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
    var error: Error? { nil }
    let providesBuffer: Bool
    let failsStart: Bool
    private(set) var stops = 0

    init(providesBuffer: Bool, failsStart: Bool = false) {
        self.providesBuffer = providesBuffer
        self.failsStart = failsStart
    }

    func start(onAudio: @escaping @Sendable (AVAudioPCMBuffer) -> Void) throws {
        if failsStart { throw NSError(domain: "Fixture", code: 1) }
        if providesBuffer {
            let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 16)!
            buffer.frameLength = 16
            onAudio(buffer)
        }
    }

    func stop() { stops += 1 }
}
