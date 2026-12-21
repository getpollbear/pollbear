import AppKit
import XCTest

// Testable for one thing only: the order headers are handed to C in, which
// nothing outside the wrapper can see.
@testable import PollBearKit

/// These drive the real library through the Swift wrapper, against a real
/// window. What is checked here is that Swift's strings, rules, closures and
/// lifetimes arrive on the other side intact, and that what a click on the
/// card reports comes back as the right Swift value. The clicks are mouse
/// events handed straight to the card's window, so they need neither the
/// pointer nor the screen.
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

    /// "How was that export?", with a follow-up for anyone who says "Bad".
    private func exportSurvey() -> PollBear.Survey {
        .init(
            id: "export-quality", question: "How was that export?", options: ["Bad", "Fine", "Good"],
            followUp: .init("What went wrong?", placeholder: "A few words", after: .choices([0])))
    }

    /// The card: the one window PollBear hangs on the test's window.
    private func card() throws -> NSWindow {
        try XCTUnwrap(window.childWindows?.first, "no card is up")
    }

    /// The follow-up's text box, while one is up.
    private func textBox() throws -> NSTextField? {
        try card().contentView?.subviews.compactMap { $0 as? NSTextField }.first
    }

    /// Click the card at a point measured from its bottom-left corner.
    ///
    /// Where things are comes from the card's layout
    /// (`crates/pollbear/src/layout.rs`): the card is 300 wide with 14 clear
    /// at each side, and its bottom row starts 12 above the bottom edge.
    private func click(x: CGFloat, y: CGFloat) throws {
        let card = try card()
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = try XCTUnwrap(
                NSEvent.mouseEvent(
                    with: type,
                    location: NSPoint(x: x, y: y),
                    modifierFlags: [],
                    timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: card.windowNumber,
                    context: nil,
                    eventNumber: 0,
                    clickCount: 1,
                    pressure: type == .leftMouseDown ? 1 : 0
                ))
            card.sendEvent(event)
        }
    }

    /// The middle of answer `index` in a row of `count` answers.
    private func answer(_ index: Int, of count: Int, gap: CGFloat = 6) -> CGFloat {
        let width = (272 - gap * CGFloat(count - 1)) / CGFloat(count)
        return 14 + (width + gap) * CGFloat(index) + width / 2
    }

    /// A card that remembers in this test's folder and has no gap to wait out.
    private func makeBear() throws -> PollBear {
        let bear = try XCTUnwrap(PollBear(window: window))
        XCTAssertTrue(bear.setApp(id: "io.pollbear.kit.tests", version: "0", storageDirectory: notes))
        bear.setGap(0)
        return bear
    }

    /// The first request `server` is sent, waited for as an app would: with
    /// the main run loop turning.
    private func firstRequest(to server: Server, within seconds: TimeInterval = 10) -> Server.Request? {
        let deadline = Date().addingTimeInterval(seconds)
        while server.requests.isEmpty, Date() < deadline {
            spin(0.05)
        }
        return server.requests.first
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

    /// What VoiceOver calls each button on the card, in reading order.
    private func buttonNames() throws -> [String] {
        let things = try XCTUnwrap(card().contentView?.accessibilityChildren(), "the card says nothing of itself")
        return things.compactMap { thing in
            guard let element = thing as? NSAccessibilityElement, element.accessibilityRole() == .button else {
                return nil
            }
            return element.accessibilityLabel()
        }
    }

    func testTheCardsOwnWordsAreInTheLanguageItIsTold() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        // A language that does not come built in changes nothing.
        XCTAssertFalse(bear.setLanguage("tlh"))
        bear.show(exportSurvey())
        spin()
        XCTAssertEqual(try card().title, "Survey")
        XCTAssertEqual(try buttonNames().last, "Close")

        // A card that is up changes at once, and a region falls back on its
        // language.
        XCTAssertTrue(bear.setLanguage("de-AT"))
        spin()
        XCTAssertEqual(try card().title, "Umfrage")
        XCTAssertEqual(try buttonNames(), ["Bad", "Fine", "Good", "Schlie\u{df}en"])

        try click(x: answer(0, of: 3), y: 27)
        XCTAssertEqual(try buttonNames(), ["\u{dc}berspringen", "Senden", "Schlie\u{df}en"])

        // Words of the app's own replace only the ones that are given.
        bear.setWords(skip: "Sp\u{e4}ter", thanks: "")
        spin()
        XCTAssertEqual(try buttonNames(), ["Sp\u{e4}ter", "Senden", "Schlie\u{df}en"])
    }

    func testClickingAnAnswerReportsWhichOne() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }
        bear.show(survey("pick"))
        spin()

        // A row of answers is 30 high.
        try click(x: answer(1, of: 2), y: 27)
        XCTAssertEqual(
            events,
            [
                .shown(surveyID: "pick"),
                .answered(.init(surveyID: "pick", questionID: "q1", value: .choice(index: 1, label: "Yes"))),
            ])
    }

    func testAScoreReportsTheNumberPicked() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }

        // Eleven numbers, 28 high, set closer together than answers are.
        bear.show(.score(id: "recommend", question: "How likely are you to recommend it?"))
        spin()
        try click(x: answer(7, of: 11, gap: 3), y: 26)
        XCTAssertEqual(
            events.last,
            .answered(.init(surveyID: "recommend", questionID: "q1", value: .score(7))))

        // A score that starts at 1 reports the number shown, not its place
        // in the row. Words under the ends lift the row by 19.
        bear.show(
            .score(
                id: "stars", question: "How was it?", from: 1, to: 5,
                lowLabel: "Poor", highLabel: "Great"))
        spin()
        try click(x: answer(3, of: 5), y: 26 + 19)
        XCTAssertEqual(
            events.last,
            .answered(.init(surveyID: "stars", questionID: "q1", value: .score(4))))
    }

    func testAFollowUpTakesWhatWasTyped() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }
        bear.show(exportSurvey())
        spin()
        XCTAssertNil(try textBox(), "the text box waits for the first answer")

        try click(x: answer(0, of: 3), y: 27)
        // The first answer is reported straight away, before anything is typed.
        XCTAssertEqual(
            events.last,
            .answered(.init(surveyID: "export-quality", questionID: "q1", value: .choice(index: 0, label: "Bad"))))
        let box = try XCTUnwrap(try textBox(), "the follow-up puts up a text box")
        XCTAssertEqual(box.placeholderString, "A few words")
        XCTAssertTrue(bear.isVisible)

        // Send is 58 wide and 26 high, at the right of the bottom row.
        box.stringValue = "  the audio drifted \u{1f43b}  "
        try click(x: 300 - 14 - 29, y: 25)
        XCTAssertEqual(
            events.last,
            .answered(
                .init(surveyID: "export-quality", questionID: "q2", value: .text("the audio drifted \u{1f43b}"))))
        XCTAssertEqual(events.count, 3)
        XCTAssertNil(try textBox(), "the text box goes once its text is sent")
    }

    func testAFollowUpOnlyComesAfterTheAnswersItNames() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }
        bear.show(exportSurvey())
        spin()

        try click(x: answer(2, of: 3), y: 27)
        XCTAssertEqual(
            events.last,
            .answered(.init(surveyID: "export-quality", questionID: "q1", value: .choice(index: 2, label: "Good"))))
        XCTAssertNil(try textBox())
    }

    func testSkippingAFollowUpReportsNothingMore() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        var events: [PollBear.Event] = []
        bear.onEvent { events.append($0) }
        bear.show(exportSurvey())
        spin()
        try click(x: answer(0, of: 3), y: 27)
        let box = try XCTUnwrap(try textBox())
        box.stringValue = "half a thought"

        // Skip is 52 wide, 6 to the left of Send.
        try click(x: 300 - 14 - 58 - 6 - 26, y: 25)
        XCTAssertEqual(events.count, 2, "the showing and the first answer, and no more")
        XCTAssertNil(try textBox())

        // Sending an empty box says nothing either.
        bear.show(exportSurvey())
        spin()
        try click(x: answer(0, of: 3), y: 27)
        let before = events.count
        try click(x: 300 - 14 - 29, y: 25)
        XCTAssertEqual(events.count, before)
    }

    func testALowScoreIsAskedWhyAndAHighOneIsNot() throws {
        let bear = try XCTUnwrap(PollBear(window: window))
        let recommend = PollBear.Survey.score(
            id: "recommend", question: "How likely are you to recommend it?",
            followUp: .init("What is the main reason?", after: .scoreAtMost(6)))

        bear.show(recommend)
        spin()
        try click(x: answer(3, of: 11, gap: 3), y: 26)
        XCTAssertNotNil(try textBox(), "a score of 3 is asked why")

        bear.show(recommend)
        spin()
        try click(x: answer(9, of: 11, gap: 3), y: 26)
        XCTAssertNil(try textBox(), "a score of 9 is not")

        let delighted = PollBear.Survey.score(
            id: "delighted", question: "How likely are you to recommend it?",
            followUp: .init("What do you like most?", after: .scoreAtLeast(9)))
        bear.show(delighted)
        spin()
        try click(x: answer(10, of: 11, gap: 3), y: 26)
        XCTAssertNotNil(try textBox(), "a score of 10 is asked what they like")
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

    func testAnswersAreNotSentInTheClear() throws {
        let bear = try makeBear()
        XCTAssertFalse(bear.sendToWebhook("http://example.com/pollbear"))
        XCTAssertFalse(
            bear.sendToSupabase(
                projectURL: "http://abcdefgh.supabase.co", publishableKey: "sb_publishable_tests"))
        // Plain http is taken for this machine alone. Nothing listens on
        // this port, and no card goes up, so nothing is sent.
        XCTAssertTrue(bear.sendToWebhook("http://localhost:9/pollbear"))
    }

    func testAWebhookGetsTheHeadersItWasGiven() throws {
        let server = try Server()
        defer { server.stop() }
        let bear = try makeBear()
        XCTAssertTrue(
            bear.sendToWebhook(
                "http://127.0.0.1:\(server.port)/answers",
                headers: ["X-PollBear-Key": "pb_tests_only", "X-Source": "PollBearKit tests"]))

        // A card going up is the first thing a webhook is told.
        bear.show(survey("sent-with-headers"))
        let request = try XCTUnwrap(firstRequest(to: server), "nothing reached the server")
        XCTAssertEqual(request.headers["x-pollbear-key"], "pb_tests_only")
        XCTAssertEqual(request.headers["x-source"], "PollBearKit tests")
        XCTAssertEqual(request.headers["content-type"], "application/json")
        let row = try XCTUnwrap(JSONSerialization.jsonObject(with: request.body) as? [String: Any])
        XCTAssertEqual(row["survey_id"] as? String, "sent-with-headers")
        XCTAssertEqual(row["outcome"] as? String, "shown")
    }

    func testAWebhookWithNoHeadersGetsItsRowsAsBefore() throws {
        let server = try Server()
        defer { server.stop() }
        let bear = try makeBear()
        XCTAssertTrue(bear.sendToWebhook("http://127.0.0.1:\(server.port)/answers"))

        bear.show(survey("sent-plain"))
        let request = try XCTUnwrap(firstRequest(to: server), "nothing reached the server")
        XCTAssertNil(request.headers["x-pollbear-key"])
        XCTAssertEqual(request.headers["content-type"], "application/json")
        let row = try XCTUnwrap(JSONSerialization.jsonObject(with: request.body) as? [String: Any])
        XCTAssertEqual(row["survey_id"] as? String, "sent-plain")
    }

    func testHeadersAreHandedOnInTheSameOrderEveryRun() {
        // A dictionary gives these back in a different order each time the
        // tests run. By name, capitals first, is the order every time.
        let headers = [
            "X-PollBear-Key": "key", "Authorization": "token", "x-source": "small", "X-Source": "capital",
            "Accept": "anything",
        ]
        let handedOn = PollBear.inOrder(headers)
        XCTAssertEqual(handedOn.map(\.name), ["Accept", "Authorization", "X-PollBear-Key", "X-Source", "x-source"])
        XCTAssertEqual(handedOn.map(\.value), ["anything", "token", "key", "capital", "small"])
        XCTAssertTrue(PollBear.inOrder([:]).isEmpty)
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

/// A small HTTP server on the loopback address. It keeps each request it is
/// sent and answers 200, so that a test can see what a webhook really got.
private final class Server: @unchecked Sendable {
    struct Request {
        /// The headers, with their names in lower case.
        var headers: [String: String]
        var body: Data
    }

    let port: UInt16
    private let listener: Int32
    private let lock = NSLock()
    private var received: [Request] = []
    private var stopped = false

    init() throws {
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        // The loopback address only, on whichever port is free.
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let listening = withUnsafeMutablePointer(to: &address) { address in
            address.withMemoryRebound(to: sockaddr.self, capacity: 1) { address in
                bind(listener, address, size) == 0 && listen(listener, 4) == 0
                    && getsockname(listener, address, &size) == 0
            }
        }
        guard listening else {
            let reason = POSIXErrorCode(rawValue: errno) ?? .EIO
            close(listener)
            throw POSIXError(reason)
        }
        self.listener = listener
        port = UInt16(bigEndian: address.sin_port)
        Thread.detachNewThread { self.serve() }
    }

    /// Stop listening. The port is let go of a moment later.
    func stop() {
        lock.lock()
        stopped = true
        lock.unlock()
    }

    var requests: [Request] {
        lock.lock()
        defer { lock.unlock() }
        return received
    }

    private func serve() {
        defer { close(listener) }
        while true {
            lock.lock()
            let stopped = self.stopped
            lock.unlock()
            if stopped { return }
            // Look up now and then, so that being stopped is noticed.
            var waiting = pollfd(fd: listener, events: Int16(POLLIN), revents: 0)
            guard poll(&waiting, 1, 50) > 0 else { continue }
            let connection = accept(listener, nil, nil)
            guard connection >= 0 else { continue }
            if let request = Self.read(from: connection) {
                lock.lock()
                received.append(request)
                lock.unlock()
            }
            close(connection)
        }
    }

    /// Read one request and answer it.
    private static func read(from connection: Int32) -> Request? {
        // Never wait for long on a sender that has gone quiet, and never be
        // stopped by one that has gone away.
        var patience = timeval(tv_sec: 5, tv_usec: 0)
        setsockopt(connection, SOL_SOCKET, SO_RCVTIMEO, &patience, socklen_t(MemoryLayout<timeval>.size))
        var on: Int32 = 1
        setsockopt(connection, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))

        var data = Data()
        var chunk = [UInt8](repeating: 0, count: 4096)
        func readMore() -> Bool {
            let count = recv(connection, &chunk, chunk.count, 0)
            if count > 0 { data.append(contentsOf: chunk[..<count]) }
            return count > 0
        }

        // The head ends at the first empty line.
        var found: Range<Data.Index>?
        while found == nil {
            guard readMore() else { return nil }
            found = data.range(of: Data("\r\n\r\n".utf8))
        }
        guard let end = found else { return nil }
        var headers: [String: String] = [:]
        let head = String(decoding: data[..<end.lowerBound], as: UTF8.self)
        for line in head.components(separatedBy: "\r\n").dropFirst() {
            guard let colon = line.firstIndex(of: ":") else { continue }
            let value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            headers[line[..<colon].lowercased()] = value
        }
        let length = Int(headers["content-length"] ?? "") ?? 0
        while data.count - end.upperBound < length {
            guard readMore() else { break }
        }

        let reply = Array("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".utf8)
        _ = send(connection, reply, reply.count, 0)
        return Request(headers: headers, body: data.subdata(in: end.upperBound..<data.count))
    }
}
