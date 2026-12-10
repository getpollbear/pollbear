import AppKit
import XCTest

import PollBearKit

/// These drive the real library through the Swift wrapper, against a real
/// window. They cannot click the card, so what a click does is left to
/// PollBear's own tests; what is checked here is that Swift's strings,
/// rules, closures and lifetimes arrive on the other side intact.
@MainActor
final class PollBearKitTests: XCTestCase {
    private var window: NSWindow!
    /// A folder of its own for each test, for what PollBear remembers.
    private var notes: URL!

    override func setUp() async throws {
        _ = NSApplication.shared
        window = NSWindow(
            contentRect: NSRect(x: 80, y: 80, width: 800, height: 560),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        window.isReleasedWhenClosed = false
        window.orderFront(nil)
        notes = FileManager.default.temporaryDirectory
            .appendingPathComponent("pollbearkit-tests-\(UUID().uuidString)")
    }

    override func tearDown() async throws {
        window.close()
        window = nil
        try? FileManager.default.removeItem(at: notes)
    }

    /// Let the main run loop turn for a while, as it would in an app.
    private func spin(_ seconds: TimeInterval = 0.25) {
        RunLoop.main.run(until: Date().addingTimeInterval(seconds))
    }

    private func survey(_ id: String) -> PollBear.Survey {
        .init(id: id, question: "A question?", options: ["No", "Yes"])
    }

    /// A card that remembers in this test's folder and has no gap to wait out.
    private func makeBear() throws -> PollBear {
        let bear = try XCTUnwrap(PollBear(window: window))
        XCTAssertTrue(bear.setApp(id: "io.pollbear.kit.tests", version: "0", storageDirectory: notes))
        bear.setGap(0)
        return bear
    }

    func testACardShownByHandGoesUpAndIsReportedAfterTheCall() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }

        bear.show(survey("by-hand"))
        XCTAssertTrue(bear.isVisible)
        XCTAssertEqual(events, [], "a listener is never called from inside show")

        spin()
        XCTAssertEqual(events, [.shown(surveyID: "by-hand")])

        bear.hide()
        XCTAssertFalse(bear.isVisible)
    }

    func testARuleAsksOnTheSecondTime() throws {
        let bear = try makeBear()
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }
        bear.add(survey("by-rule"), when: .on("export-finished", fromNth: 2))

        bear.track("export-finished")
        spin(0.1)
        XCTAssertFalse(bear.isVisible)

        bear.track("export-finished")
        spin(0.1)
        XCTAssertTrue(bear.isVisible)
        XCTAssertEqual(events, [.shown(surveyID: "by-rule")])
    }

    func testAnEventTrackedFromAnotherThreadAsksToo() throws {
        let bear = try makeBear()
        bear.add(survey("by-rule"), when: .on("export-finished"))

        let tracked = expectation(description: "tracked off the main thread")
        DispatchQueue.global().async {
            bear.track("export-finished")
            tracked.fulfill()
        }
        wait(for: [tracked], timeout: 2)
        spin()
        XCTAssertTrue(bear.isVisible)
    }

    func testADelayIsWaitedOut() throws {
        let bear = try makeBear()
        bear.add(survey("later"), when: .on("export-finished", delay: 0.6))

        bear.track("export-finished")
        spin(0.2)
        XCTAssertFalse(bear.isVisible, "the card waits out its delay")
        spin(0.8)
        XCTAssertTrue(bear.isVisible)
    }

    func testQuietTakesTheCardDownAndHoldsRulesBack() throws {
        let bear = try makeBear()
        bear.add(survey("first"), when: .on("export-finished"))
        bear.add(survey("second"), when: .on("import-finished"))
        bear.track("export-finished")
        XCTAssertTrue(bear.isVisible)

        bear.setQuiet(true)
        XCTAssertFalse(bear.isVisible)
        bear.track("import-finished")
        spin(0.1)
        XCTAssertFalse(bear.isVisible)

        bear.setQuiet(false)
        bear.track("import-finished")
        XCTAssertTrue(bear.isVisible)
    }

    func testAChanceOfZeroNeverAsks() throws {
        let bear = try makeBear()
        bear.add(survey("never"), when: .on("export-finished", chance: 0))
        for _ in 0..<40 {
            bear.track("export-finished")
        }
        spin(0.1)
        XCTAssertFalse(bear.isVisible)
    }

    func testTheGapHoldsBetweenCards() throws {
        let bear = try makeBear()
        bear.setGap(7 * 24 * 60 * 60)
        bear.add(survey("first"), when: .on("export-finished"))
        bear.add(survey("second"), when: .on("import-finished"))

        bear.track("export-finished")
        XCTAssertTrue(bear.isVisible)
        bear.hide()
        bear.track("import-finished")
        spin(0.1)
        XCTAssertFalse(bear.isVisible, "a card was up seconds ago")
    }

    func testWhatWasAskedIsStillKnownToTheNextCard() throws {
        do {
            let firstRun = try makeBear()
            firstRun.add(survey("once"), when: .on("launch"))
            firstRun.track("launch")
            XCTAssertTrue(firstRun.isVisible)
        }
        // The first card is gone; this stands in for the app starting again.
        spin(0.1)

        let secondRun = try makeBear()
        secondRun.add(survey("once"), when: .on("launch"))
        secondRun.track("launch")
        spin(0.1)
        XCTAssertFalse(secondRun.isVisible, "asked in the last run, and its rule asks once")

        // The count carried over as well: one in each run so far, so this
        // is the third.
        secondRun.add(survey("third-launch"), when: .on("launch", fromNth: 3))
        secondRun.track("launch")
        XCTAssertTrue(secondRun.isVisible)
    }

    func testForgettingStartsOver() throws {
        let bear = try makeBear()
        bear.add(survey("once"), when: .on("launch"))
        bear.track("launch")
        bear.hide()
        bear.track("launch")
        XCTAssertFalse(bear.isVisible)

        bear.forget()
        bear.track("launch")
        XCTAssertTrue(bear.isVisible)
    }

    func testNamesOutsideASCIIArriveWhole() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }
        bear.show(.init(id: "caf\u{e9}-\u{1f43b}", question: "\u{c7}a va ?", options: ["Non", "Oui"]))
        spin()
        XCTAssertEqual(events, [.shown(surveyID: "caf\u{e9}-\u{1f43b}")])
    }

    func testASurveyWithNoOptionsIsHarmless() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        bear.show(.init(id: "empty", question: "Nothing to pick", options: []))
        spin(0.1)
        bear.hide()
    }

    func testSendingNeedsTheAppToBeNamedFirst() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        // Nothing listens on this port, so nothing is ever delivered; the
        // question is only whether the queue can be set up.
        XCTAssertFalse(bear.sendToWebhook("http://127.0.0.1:9/pollbear"))
        XCTAssertTrue(bear.setApp(id: "io.pollbear.kit.tests", version: "0", storageDirectory: notes))
        XCTAssertTrue(bear.sendToWebhook("http://127.0.0.1:9/pollbear"))
    }

    func testAFolderThatCannotBeUsedIsReported() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        let file = notes.appendingPathExtension("txt")
        try "in the way".write(to: file, atomically: true, encoding: .utf8)
        defer { try? FileManager.default.removeItem(at: file) }

        XCTAssertFalse(bear.setApp(id: "io.pollbear.kit.tests", version: "0", storageDirectory: file))
        // Without a memory, a rule does not get to ask.
        bear.setGap(0)
        bear.add(survey("by-rule"), when: .on("export-finished"))
        bear.track("export-finished")
        spin(0.1)
        XCTAssertFalse(bear.isVisible)
        // Showing by hand still works.
        bear.show(survey("by-hand"))
        XCTAssertTrue(bear.isVisible)
    }

    func testTheLastReferenceCanGoAwayOnAnotherThread() throws {
        var bear: PollBear? = try XCTUnwrap(PollBear(window: window))
        var events = 0
        bear?.onEvent { _ in events += 1 }
        bear?.show(survey("by-hand"))

        let released = expectation(description: "released off the main thread")
        DispatchQueue.global().async { [bear] in
            // Hold the card until the test has let go of it, so that this
            // closure's reference is the last one.
            Thread.sleep(forTimeInterval: 0.1)
            _ = bear
            released.fulfill()
        }
        bear = nil
        wait(for: [released], timeout: 2)
        // The card is taken down on the main queue. Nothing may crash while
        // that happens, and at most the one showing is reported.
        spin(0.4)
        XCTAssertLessThanOrEqual(events, 1)
    }
}
