import AppKit
import Foundation
import PollBearFFI

/// A survey card attached to one window.
///
/// The card is a small native panel pinned to the bottom-right corner of the
/// window. It never takes keyboard focus.
///
/// ```swift
/// let bear = PollBear(window: window)             // on the main thread
/// bear?.setApp(id: "com.example.editor", version: "1.2.0")
/// bear?.add(
///     .init(id: "export-quality", question: "How was that export?", options: ["Bad", "Fine", "Good"]),
///     when: .on("export-finished", fromNth: 3)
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
    /// One thing to ask, with a row of one-click answers.
    public struct Survey: Sendable, Equatable {
        /// Your own stable name for the question. Results are grouped by it,
        /// and it is how PollBear remembers that the question has been asked,
        /// so the wording can change later without asking everyone again.
        public var id: String
        public var question: String
        public var options: [String]

        public init(id: String, question: String, options: [String]) {
            self.id = id
            self.question = question
            self.options = options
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

    /// What happened to a card.
    public enum Event: Sendable, Equatable {
        /// The card went up, whether a rule asked for it or the app did.
        case shown(surveyID: String)
        /// The person picked the option at `index`.
        case answered(surveyID: String, index: Int)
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
        Self.withCStrings(survey.options) { labels, count in
            pollbear_add_survey(
                panel, survey.id, survey.question, labels, count, rule.event, &options)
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

    /// Show a card now. No rule or limit is consulted, and it works while
    /// quiet, but the card still counts towards the gap between cards.
    public func show(_ survey: Survey) {
        Self.withCStrings(survey.options) { labels, count in
            pollbear_show(panel, survey.id, survey.question, labels, count)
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
            { kind, surveyID, index, context in
                guard let context, let surveyID else { return }
                let listener = Unmanaged<Listener>.fromOpaque(context).takeUnretainedValue()
                let id = String(cString: surveyID)
                switch Int(kind) {
                case Int(POLLBEAR_SHOWN): listener.handler(.shown(surveyID: id))
                case Int(POLLBEAR_ANSWERED):
                    listener.handler(.answered(surveyID: id, index: Int(index)))
                case Int(POLLBEAR_DISMISSED): listener.handler(.dismissed(surveyID: id))
                default: break  // An event from a newer PollBear than this file knows.
                }
            },
            listener.toOpaque()
        )
    }

    /// Send a row to a table in a Supabase project each time a card is
    /// shown, answered or dismissed. Create the table first with
    /// `supabase/setup.sql` from the PollBear repository.
    ///
    /// Rows are queued on disk and sent in the background, so an answer
    /// given offline goes out later. Call ``setApp(id:version:storageDirectory:)``
    /// first.
    ///
    /// - Returns: False if the queue could not be set up.
    @discardableResult
    public func sendToSupabase(projectURL: String, publishableKey: String) -> Bool {
        pollbear_send_to_supabase(panel, projectURL, publishableKey)
    }

    /// Send the same rows as a JSON `POST` to any URL.
    @discardableResult
    public func sendToWebhook(_ url: String) -> Bool {
        pollbear_send_to_webhook(panel, url)
    }

    /// A span of time as a whole number, with anything that is not a
    /// sensible span read as none.
    private static func whole(_ time: TimeInterval) -> UInt64 {
        guard time.isFinite, time > 0 else { return 0 }
        return time >= Double(UInt64.max) ? .max : UInt64(time)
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
