import AppKit
import Foundation
import PollBearFFI

/// A survey card attached to one window.
///
/// The card is a small native panel pinned to the bottom-right corner of the
/// window. It takes the keyboard only when the person puts it in the text
/// box of a follow-up, by a click or with VoiceOver, and gives it back when
/// they send or skip.
///
/// ```swift
/// let bear = PollBear(window: window)             // on the main thread
/// bear?.setApp(id: "com.example.editor", version: "1.2.0")
/// bear?.add(
///     .init(
///         id: "export-quality", question: "How was that export?", options: ["Bad", "Fine", "Good"],
///         followUp: .init("What went wrong?", after: .choices([0]))),
///     when: .on("export-finished", fromNth: 3)
/// )
/// bear?.add(
///     .score(
///         id: "recommend", question: "How likely are you to recommend Editor?",
///         lowLabel: "Not likely", highLabel: "Very likely"),
///     when: .on("export-finished", fromNth: 20, installedFor: 14 * 86_400)
/// )
///
/// bear?.track("export-finished")                  // wherever it happens
/// bear?.setQuiet(true)                            // while a card would be in the way
/// ```
///
/// Make it on the main thread, once the window exists. After that, every
/// method may be called from any thread. The card is removed when the last
/// reference to this object goes away.
public final class PollBear: @unchecked Sendable {
    /// One thing to ask: a question answered with one click, and perhaps a
    /// follow-up answered in a few words.
    public struct Survey: Sendable, Equatable {
        /// How the question is answered.
        public enum Answers: Sendable, Equatable {
            /// One-click answers. Up to four short ones sit side by side;
            /// more, or longer ones, are stacked one under another. The
            /// card shows eight at most.
            case choices([String])
            /// A row of numbers to pick from, `min` to `max`: 0 to 10, or 1
            /// to 5. A range of more than eleven numbers is cut short at
            /// the top. The labels go under the two ends of the row.
            case score(min: Int, max: Int, lowLabel: String?, highLabel: String?)
        }

        /// One more thing to ask once the question is answered.
        ///
        /// The card swaps its buttons for a small text box. The first
        /// answer is reported as soon as it is given, so it is kept even if
        /// the follow-up is skipped.
        public struct FollowUp: Sendable, Equatable {
            /// Which answers to the question bring the follow-up up.
            public enum After: Sendable, Equatable {
                /// Whatever was answered.
                case anyAnswer
                /// One of these options, by position, counting from 0.
                case choices([Int])
                /// A score of this or less.
                case scoreAtMost(Int)
                /// A score of this or more.
                case scoreAtLeast(Int)
            }

            public var question: String
            /// Shown in the box until something is typed.
            public var placeholder: String?
            public var after: After

            public init(_ question: String, placeholder: String? = nil, after: After = .anyAnswer) {
                self.question = question
                self.placeholder = placeholder
                self.after = after
            }
        }

        /// Your own stable name for the question. Results are grouped by it,
        /// and it is how PollBear remembers that the question has been asked,
        /// so the wording can change later without asking everyone again.
        public var id: String
        public var question: String
        public var answers: Answers
        public var followUp: FollowUp?

        public init(id: String, question: String, answers: Answers, followUp: FollowUp? = nil) {
            self.id = id
            self.question = question
            self.answers = answers
            self.followUp = followUp
        }

        /// A question with one-click answers.
        public init(id: String, question: String, options: [String], followUp: FollowUp? = nil) {
            self.init(id: id, question: question, answers: .choices(options), followUp: followUp)
        }

        /// A question answered by picking a number.
        public static func score(
            id: String,
            question: String,
            from min: Int = 0,
            to max: Int = 10,
            lowLabel: String? = nil,
            highLabel: String? = nil,
            followUp: FollowUp? = nil
        ) -> Survey {
            Survey(
                id: id,
                question: question,
                answers: .score(min: min, max: max, lowLabel: lowLabel, highLabel: highLabel),
                followUp: followUp
            )
        }
    }

    /// When a survey may be asked on its own.
    ///
    /// A rule starts from something that happens in your app, which you
    /// report with ``PollBear/track(_:)``. Everything else narrows it down.
    public struct Rule: Sendable, Equatable {
        /// Whether a survey that has been shown may come back.
        public enum Repeat: Sendable, Equatable {
            /// Shown once per install, whatever the person does with it.
            case never
            /// May be asked again this long after it was last shown.
            case every(TimeInterval)
            /// A card that was closed or ignored may be asked again after
            /// this long. Once answered, it never comes back.
            case untilAnswered(retryAfter: TimeInterval)
        }

        /// The name you pass to ``PollBear/track(_:)``.
        public var event: String
        /// Not before the event has happened this many times on this
        /// install, counted across runs.
        public var fromNth: Int
        /// Not until PollBear has been part of this install for this long.
        public var installedFor: TimeInterval
        /// Wait this long after the event before the card appears.
        public var delay: TimeInterval
        /// Ask only some of the time: 0 is never and 1 is always.
        public var chance: Double
        public var repeats: Repeat

        public init(
            on event: String,
            fromNth: Int = 1,
            installedFor: TimeInterval = 0,
            delay: TimeInterval = 0,
            chance: Double = 1,
            repeats: Repeat = .never
        ) {
            self.event = event
            self.fromNth = fromNth
            self.installedFor = installedFor
            self.delay = delay
            self.chance = chance
            self.repeats = repeats
        }

        /// The same as the initializer, reading as a sentence at the call:
        /// `when: .on("export-finished", fromNth: 3)`.
        public static func on(
            _ event: String,
            fromNth: Int = 1,
            installedFor: TimeInterval = 0,
            delay: TimeInterval = 0,
            chance: Double = 1,
            repeats: Repeat = .never
        ) -> Rule {
            Rule(
                on: event,
                fromNth: fromNth,
                installedFor: installedFor,
                delay: delay,
                chance: chance,
                repeats: repeats
            )
        }
    }

    /// What one person said to one question.
    public struct Answer: Sendable, Equatable {
        public enum Value: Sendable, Equatable {
            /// The option at `index`, counting from 0, and the words on it.
            case choice(index: Int, label: String)
            /// The number that was picked.
            case score(Int)
            /// The words typed into a follow-up.
            case text(String)
        }

        public var surveyID: String
        /// `"q1"` for the question and `"q2"` for its follow-up.
        public var questionID: String
        public var value: Value

        public init(surveyID: String, questionID: String, value: Value) {
            self.surveyID = surveyID
            self.questionID = questionID
            self.value = value
        }
    }

    /// What happened to a card.
    public enum Event: Sendable, Equatable {
        /// The card went up, whether a rule asked for it or the app did.
        case shown(surveyID: String)
        /// The person answered the question, or its follow-up. A survey
        /// with a follow-up can report two of these.
        case answered(Answer)
        /// The person closed the card without answering.
        case dismissed(surveyID: String)
    }

    private let panel: OpaquePointer
    private let lock = NSLock()
    /// Kept alive for as long as the card may still call them.
    private var listeners: [Unmanaged<Listener>] = []

    /// Attach a card to `window`. Nothing is shown yet.
    ///
    /// Returns nil if the window has no content view or the card could not
    /// be made.
    @MainActor
    public init?(window: NSWindow) {
        guard let view = window.contentView,
            let panel = pollbear_attach_ns_view(Unmanaged.passUnretained(view).toOpaque())
        else {
            return nil
        }
        self.panel = panel
    }

    deinit {
        pollbear_free(panel)
        // Off the main thread, the card is taken down a moment later, and a
        // listener may be called once more before that. Let go of them only
        // after the main queue has got that far.
        let listeners = self.listeners
        DispatchQueue.main.async {
            for listener in listeners {
                listener.release()
            }
        }
    }

    /// Say which app this is. From here on PollBear remembers across runs
    /// what has happened and what it has asked. Call it once, right after
    /// attaching, and before ``sendToSupabase(projectURL:publishableKey:)``.
    ///
    /// - Parameters:
    ///   - id: Names the app. A reverse-DNS id works well.
    ///   - version: Stored with every answer.
    ///   - storageDirectory: The folder PollBear keeps its files in. Leave
    ///     it out for a folder named after `id` in the user's Application
    ///     Support.
    /// - Returns: False if the folder cannot be used. Then no rule asks
    ///   anything, because asking again on every run would be worse than
    ///   not asking. ``show(_:)`` still works.
    @discardableResult
    public func setApp(id: String, version: String, storageDirectory: URL? = nil) -> Bool {
        if let storageDirectory {
            return pollbear_set_app(panel, id, version, storageDirectory.path)
        }
        return pollbear_set_app(panel, id, version, nil)
    }

    /// Add a survey that PollBear asks on its own, when `rule` allows. A
    /// survey whose id is already known is replaced.
    public func add(_ survey: Survey, when rule: Rule) {
        var options = PollBearRule()
        options.from_nth = UInt32(clamping: rule.fromNth)
        options.installed_for_seconds = Self.whole(rule.installedFor)
        options.delay_ms = Self.whole(rule.delay * 1000)
        // The C interface reads zero as "always", which is what an untouched
        // rule holds there. Here zero means never, so send the smallest
        // chance there is instead; it rounds to none at all.
        options.chance = rule.chance <= 0 ? .leastNonzeroMagnitude : rule.chance
        switch rule.repeats {
        case .never:
            break
        case .every(let time):
            options.again_after_seconds = max(1, Self.whole(time))
        case .untilAnswered(let retryAfter):
            options.again_after_seconds = max(1, Self.whole(retryAfter))
            options.again_only_if_unanswered = true
        }
        Self.withCSurvey(survey) { made in
            pollbear_add_survey(panel, made, rule.event, &options)
        }
    }

    /// Say that something just happened in the app, by a name of your own.
    ///
    /// PollBear counts it and, if a survey's rule was waiting for it and
    /// this is a good moment, asks that survey. One event asks at most one
    /// survey. To see why a card did or did not appear, set the
    /// `POLLBEAR_DEBUG` environment variable.
    public func track(_ event: String) {
        pollbear_track(panel, event)
    }

    /// Say whether this is a bad moment for a card. Going quiet takes down
    /// the card that is up. While quiet no rule asks anything; events are
    /// still counted, but nothing is saved up to be asked afterwards.
    public func setQuiet(_ quiet: Bool) {
        pollbear_set_quiet(panel, quiet)
    }

    /// Set the least time between two cards, whichever surveys they are. It
    /// is a week unless changed.
    public func setGap(_ gap: TimeInterval) {
        pollbear_set_gap(panel, Self.whole(gap))
    }

    /// Put the card's own words (the Skip and Send of a follow-up, the
    /// thank-you, and what VoiceOver calls the card and its close button) in
    /// a language that comes built in, named the way the system names it:
    /// `"de"`, `"pt-BR"`, `"zh-Hant"`.
    ///
    /// Returns false, and changes nothing, if that language does not come
    /// built in. A card is in English until this is called: PollBear does
    /// not go by the Mac's language, because the question is yours. To
    /// follow the language your app is running in:
    ///
    ///     bear.setLanguage(Bundle.main.preferredLocalizations.first ?? "en")
    @discardableResult
    public func setLanguage(_ tag: String) -> Bool {
        pollbear_set_language(panel, tag)
    }

    /// Replace any of the card's own words with words of yours. One that is
    /// left out, or empty, stays as it is.
    public func setWords(
        survey: String? = nil, close: String? = nil, skip: String? = nil, send: String? = nil,
        thanks: String? = nil
    ) {
        pollbear_set_words(panel, survey, close, skip, send, thanks)
    }

    /// Show a card now. No rule or limit is consulted, and it works while
    /// quiet, but the card still counts towards the gap between cards.
    public func show(_ survey: Survey) {
        Self.withCSurvey(survey) { made in
            pollbear_show(panel, made)
        }
    }

    /// Take the card away.
    public func hide() {
        pollbear_hide(panel)
    }

    /// Whether a card is up right now.
    public var isVisible: Bool {
        pollbear_is_visible(panel)
    }

    /// Forget every count and everything that has been asked, as on a new
    /// install.
    public func forget() {
        pollbear_forget(panel)
    }

    /// Call `handler` on the main thread whenever a card is shown, answered
    /// or dismissed. Each call adds a listener. It is never called from
    /// inside one of your own calls into PollBear.
    public func onEvent(_ handler: @escaping (Event) -> Void) {
        let listener = Unmanaged.passRetained(Listener(handler))
        lock.lock()
        listeners.append(listener)
        lock.unlock()
        pollbear_on_event(
            panel,
            { event, context in
                guard let context, let event = event?.pointee, let told = PollBear.event(from: event)
                else {
                    return
                }
                Unmanaged<Listener>.fromOpaque(context).takeUnretainedValue().handler(told)
            },
            listener.toOpaque()
        )
    }

    /// What the C interface reported, as an ``Event``. Nil for a kind of
    /// event or of answer from a newer PollBear than this file knows.
    private static func event(from event: PollBearEvent) -> Event? {
        guard let surveyID = event.survey_id.map({ String(cString: $0) }) else { return nil }
        switch Int(event.kind) {
        case Int(POLLBEAR_SHOWN): return .shown(surveyID: surveyID)
        case Int(POLLBEAR_DISMISSED): return .dismissed(surveyID: surveyID)
        case Int(POLLBEAR_ANSWERED):
            let value: Answer.Value
            switch Int(event.answer) {
            case Int(POLLBEAR_ANSWER_CHOICE):
                value = .choice(
                    index: Int(event.index), label: event.label.map { String(cString: $0) } ?? "")
            case Int(POLLBEAR_ANSWER_SCORE):
                value = .score(Int(event.score))
            case Int(POLLBEAR_ANSWER_TEXT):
                value = .text(event.text.map { String(cString: $0) } ?? "")
            default:
                return nil
            }
            let questionID = event.question_id.map { String(cString: $0) } ?? ""
            return .answered(Answer(surveyID: surveyID, questionID: questionID, value: value))
        default:
            return nil
        }
    }

    /// Send a row to a table in a Supabase project each time a card is
    /// shown, answered or dismissed. Create the table first with
    /// `supabase/setup.sql` from the PollBear repository.
    ///
    /// Rows are queued on disk and sent in the background, so an answer
    /// given offline goes out later. Call ``setApp(id:version:storageDirectory:)``
    /// first.
    ///
    /// - Returns: False if the queue could not be set up, or if `projectURL`
    ///   does not start with `https://`.
    @discardableResult
    public func sendToSupabase(projectURL: String, publishableKey: String) -> Bool {
        pollbear_send_to_supabase(panel, projectURL, publishableKey)
    }

    /// Send the same rows as a JSON `POST` to any URL.
    ///
    /// - Parameters:
    ///   - url: Where to send them. It has to start with `https://`. Plain
    ///     `http` is taken for this machine alone (`localhost`,
    ///     `127.0.0.1`), which is how a server is tried out. A redirect is
    ///     not followed: the row is dropped instead.
    ///   - headers: Added to every request: a key the server asks for, say.
    ///     A header is part of where the rows go, as the URL is. Rows that
    ///     could not be sent wait on disk for a later run that sends to the
    ///     same place, so give a header the same value every time the app
    ///     runs.
    /// - Returns: False if the queue could not be set up, or if `url` is
    ///   not such an address.
    @discardableResult
    public func sendToWebhook(_ url: String, headers: [String: String] = [:]) -> Bool {
        let headers = Self.inOrder(headers)
        return Self.withCStrings(headers.map(\.name)) { names, count in
            Self.withCStrings(headers.map(\.value)) { values, _ in
                pollbear_send_to_webhook_with_headers(panel, url, names, values, count)
            }
        }
    }

    /// `headers` in an order that is the same on every run: by name.
    ///
    /// A dictionary hands its entries out in an order that changes from one
    /// run of the app to the next. The headers are part of where the rows
    /// go, so they are handed on the same way every time.
    static func inOrder(_ headers: [String: String]) -> [(name: String, value: String)] {
        headers.sorted { $0.key < $1.key }.map { (name: $0.key, value: $0.value) }
    }

    /// A span of time as a whole number, with anything that is not a
    /// sensible span read as none.
    private static func whole(_ time: TimeInterval) -> UInt64 {
        guard time.isFinite, time > 0 else { return 0 }
        return time >= Double(UInt64.max) ? .max : UInt64(time)
    }

    /// Lend `survey` to C. The copy made for the call is released after it.
    private static func withCSurvey(_ survey: Survey, _ body: (OpaquePointer?) -> Void) {
        let whole = { (number: Int) in UInt32(clamping: number) }
        let made: OpaquePointer?
        switch survey.answers {
        case .choices(let options):
            made = withCStrings(options) { labels, count in
                pollbear_survey_choice(survey.id, survey.question, labels, count)
            }
        case .score(let min, let max, let lowLabel, let highLabel):
            made = pollbear_survey_score(survey.id, survey.question, whole(min), whole(max))
            if lowLabel != nil || highLabel != nil {
                pollbear_survey_set_score_labels(made, lowLabel, highLabel)
            }
        }
        defer { pollbear_survey_free(made) }

        if let followUp = survey.followUp {
            pollbear_survey_set_follow_up(made, followUp.question, followUp.placeholder)
            switch followUp.after {
            case .anyAnswer:
                break
            case .choices(let indexes):
                let indexes = indexes.map(whole)
                pollbear_survey_follow_up_after_choices(made, indexes, indexes.count)
            case .scoreAtMost(let score):
                pollbear_survey_follow_up_after_score_at_most(made, whole(score))
            case .scoreAtLeast(let score):
                pollbear_survey_follow_up_after_score_at_least(made, whole(score))
            }
        }
        body(made)
    }

    /// Lend `strings` to C as an array of C strings.
    private static func withCStrings<Result>(
        _ strings: [String],
        _ body: (UnsafePointer<UnsafePointer<CChar>?>?, Int) -> Result
    ) -> Result {
        let copies: [UnsafeMutablePointer<CChar>?] = strings.map { strdup($0) }
        defer { copies.forEach { free($0) } }
        let pointers: [UnsafePointer<CChar>?] = copies.map { UnsafePointer($0) }
        return pointers.withUnsafeBufferPointer { body($0.baseAddress, $0.count) }
    }
}

/// Carries a Swift closure through the C interface's context pointer.
private final class Listener {
    let handler: (PollBear.Event) -> Void

    init(_ handler: @escaping (PollBear.Event) -> Void) {
        self.handler = handler
    }
}
