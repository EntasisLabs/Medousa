import XCTest
import Vision

class RNDRChatTestCase: XCTestCase {
    var bundleID: String { "org.medousa.fixture-chat" }
    lazy var app = XCUIApplication(bundleIdentifier: bundleID)

    override func setUp() {
        continueAfterFailure = false
    }

    func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    // Hit the actual rendered RNDR label. Only the native composer has UIKit
    // accessibility elements. Vision's normalized Y axis points upwards.
    func labels() throws -> [(String, CGRect)] {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        let screen = app.screenshot().image.cgImage!
        try VNImageRequestHandler(cgImage: screen).perform([request])
        return (request.results ?? []).compactMap {
            guard let text = $0.topCandidates(1).first?.string else { return nil }
            return (text, $0.boundingBox)
        }
    }

    @discardableResult
    func find(_ label: String, timeout: TimeInterval = 10) throws -> CGRect {
        let deadline = Date().addingTimeInterval(timeout)
        var seen: [(String, CGRect)] = []
        repeat {
            seen = try labels()
            if let match = seen.first(where: { $0.0.caseInsensitiveCompare(label) == .orderedSame }) {
                return match.1
            }
            Thread.sleep(forTimeInterval: 0.12)
        } while Date() < deadline
        shot("missing-" + label)
        throw NSError(domain: "Visible text", code: 1, userInfo: [
            NSLocalizedDescriptionKey: "Missing '\(label)'. Screen read \(seen.map { $0.0 })"
        ])
    }

    func tap(_ label: String) throws {
        let rect = try find(label)
        app.coordinate(withNormalizedOffset: CGVector(dx: rect.midX, dy: 1 - rect.midY)).tap()
    }

}

final class ChatTests: RNDRChatTestCase {
    func start(_ scenario: String) throws {
        app.launchEnvironment = ["MEDOUSA_FIXTURE": scenario, "MEDOUSA_FIXTURE_RUN": UUID().uuidString]
        app.launch()
        try tap("Connect fixture")
        try find("Chats")
        shot("chat-list")
        try tap("Workshop chat")
        try find("Send a message below.")
    }

    func send(_ text: String) throws {
        let field = app.textFields["Message"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        field.typeText(text)
        let sendButton = app.buttons["send-message"]
        XCTAssertLessThanOrEqual(field.frame.maxY, keyboard.frame.minY)
        XCTAssertLessThanOrEqual(sendButton.frame.maxY, keyboard.frame.minY)
        XCTAssertTrue(sendButton.isHittable)
        shot("keyboard-and-draft")
        sendButton.tap()
    }

    func testLongMixedHeightTranscriptReturnsToBottom() throws {
        try start("long-transcript")
        let upper = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25))
        let lower = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.85))
        for _ in 0..<4 { upper.press(forDuration: 0.05, thenDragTo: lower) }
        XCTAssertTrue(try labels().contains { $0.0.hasPrefix("Fixture message") })
        XCTAssertFalse(try labels().contains { $0.0 == "Send a message below." })
        shot("long-transcript-older")
        for _ in 0..<5 { lower.press(forDuration: 0.05, thenDragTo: upper) }
        try find("Send a message below.")
    }

    func testTallMessageScrollReversesAndKeepsChromeInteractive() throws {
        try start("tall-message")
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.62, dy: 0.28))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.62, dy: 0.82))
        var inside = false
        for _ in 0..<10 {
            top.press(forDuration: 0.05, thenDragTo: bottom)
            if try labels().contains(where: { $0.0.hasPrefix("Section ") }) {
                inside = true
                break
            }
        }
        XCTAssertTrue(inside, "The drag should enter the tall message from its recent end")
        top.press(forDuration: 0.05, thenDragTo: bottom)
        let deeper = try labels().map { $0.0 }.filter { $0.hasPrefix("Section ") }
        XCTAssertFalse(deeper.isEmpty)
        shot("tall-message-partially-visible")
        bottom.press(forDuration: 0.05, thenDragTo: top)
        let reversed = try labels().map { $0.0 }.filter { $0.hasPrefix("Section ") }
        XCTAssertFalse(reversed.isEmpty)
        XCTAssertNotEqual(deeper, reversed)
        // Link markup is literal text in this app; it must not take over taps.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.52)).tap()
        try find("Workshop chat")
        try tap("Chats")
        try find("More chats")
    }

    func testDraftAndKeyboardDuringTallStreamRecovery() throws {
        try start("tall-transient")
        try send("One explicit submission")
        let field = app.textFields["Message"]
        field.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        field.typeText("Keep this draft")
        let barY = field.frame.minY
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.62, dy: 0.23))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.62, dy: 0.57))
        top.press(forDuration: 0.05, thenDragTo: bottom)
        try find("Offline")
        XCTAssertTrue(field.isEnabled)
        XCTAssertFalse(app.buttons["send-message"].isEnabled)
        XCTAssertEqual(field.frame.minY, barY, accuracy: 1)
        try tap("Reconnect")
        try find("Online")
        XCTAssertTrue(keyboard.exists)
        XCTAssertEqual(field.value as? String, "Keep this draft")
        field.typeText(" intact")
        XCTAssertEqual(field.value as? String, "Keep this draft intact")
        try find("Offline", timeout: 18)
        try tap("Reconnect")
        try find("Chats", timeout: 18)
        XCTAssertEqual(field.value as? String, "Keep this draft intact")
        for _ in 0..<5 { bottom.press(forDuration: 0.05, thenDragTo: top) }
        try find("hello")
        XCTAssertEqual(try labels().filter { $0.0 == "One explicit submission" }.count, 1)
    }

    func testReplayScrollAndResume() throws {
        try start("replay")
        let recent = try labels().map { $0.0 }
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.30))
        start.press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.86)))
        let older = try labels().map { $0.0 }
        XCTAssertNotEqual(recent, older)
        XCTAssertFalse(older.contains("Send a message below."))
        shot("scrolled-history")
        try send("Stream check")
        try find("Offline")
        try find("hel")
        shot("partial-hel")
        try tap("Reconnect")
        try find("hello")
        // Wait for the terminal event to replace the preview with history.
        try find("Chats")
        shot("settled-hello")
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 8))
        app.activate()
        try find("Workshop chat")
        try find("hello")
        shot("resumed")
    }

    func testCompleteWhileAwayAndColdResume() throws {
        try start("away")
        try send("Finish away")
        try find("hel")
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 8))
        app.terminate()
        app.launch()
        try find("Workshop chat")
        try find("Chats")
        let visible = try labels().map { $0.0 }
        XCTAssertEqual(visible.filter { $0 == "Finish away" }.count, 1)
        XCTAssertEqual(visible.filter { $0 == "hello" }.count, 1)
        shot("finished-away")
    }

    func testUnknownSurvivesRelaunch() throws {
        try start("lost-ack")
        try send("Same words")
        try find("Delivery unknown")
        XCTAssertFalse(app.buttons["send-message"].isEnabled)
        shot("lost-ack")
        app.terminate()
        app.launch()
        try find("Delivery unknown")
        try find("Reviewed - allow new message")
        let visible = try labels().map { $0.0.lowercased() }
        XCTAssertEqual(visible.filter { $0 == "same words" }.count, 2)
        XCTAssertFalse(app.buttons["send-message"].isEnabled)
        shot("uncertain-after-relaunch")
        try tap("Reviewed - allow new message")
        try find("Chats")
        XCTAssertTrue(app.buttons["send-message"].isEnabled)
    }
}

final class LiveSetupTests: RNDRChatTestCase {
    override var bundleID: String { "org.medousa.rndr-chat" }

    func testSecureInviteEntryRejectsInvalidLink() throws {
        app.launch()
        try tap("Pair workshop")
        let alert = app.alerts.firstMatch
        let field = alert.secureTextFields["Full pairing invite"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText("invalid")
        alert.buttons["Pair"].tap()
        try find("Invalid pairing invite")
        try find("Pair workshop")
    }
}
