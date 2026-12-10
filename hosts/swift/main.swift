// Spike host: a SwiftUI app that reaches PollBear through its C interface.
//
// Build and run with ./build.sh, or ./build.sh selftest to run the scripted
// checks and exit, or ./build.sh rules to check the rule functions of the C
// interface across two runs.

import AppKit
import SwiftUI

/// Owns the PollBear handle for the app's one window.
@MainActor
final class Bear {
    static let shared = Bear()
    private var panel: OpaquePointer?

    func attach(to window: NSWindow) {
        guard panel == nil, let view = window.contentView else { return }
        panel = pollbear_attach_ns_view(Unmanaged.passUnretained(view).toOpaque())
        guard let panel else {
            print("pollbear: attach failed")
            return
        }
        let environment = ProcessInfo.processInfo.environment

        if let run = environment["POLLBEAR_RULES_CHECK"] {
            RulesCheck(panel: panel, secondRun: run == "2").start()
            return
        }

        // Send answers somewhere if the environment says where. A real app
        // would always say which app it is, and pass its own project URL
        // and key.
        if let url = environment["POLLBEAR_WEBHOOK"] {
            _ = pollbear_set_app(panel, "io.pollbear.host.swift", "0.0.0", nil)
            _ = pollbear_send_to_webhook(panel, url)
        } else if let url = environment["POLLBEAR_SUPABASE_URL"],
            let key = environment["POLLBEAR_SUPABASE_KEY"]
        {
            _ = pollbear_set_app(panel, "io.pollbear.host.swift", "0.0.0", nil)
            _ = pollbear_send_to_supabase(panel, url, key)
        }

        if pollbear_selftest_requested() {
            pollbear_run_selftest(panel, "swiftui")
            return
        }

        pollbear_on_event(
            panel,
            { event, surveyId, index, _ in
                let id = surveyId.map { String(cString: $0) } ?? "?"
                fputs("pollbear: \(id) event \(event) index \(index)\n", stderr)
            },
            nil
        )

        // The C interface takes an array of C strings and copies them.
        let labels: [String] = ["Bad", "Fine", "Good"]
        let options: [UnsafeMutablePointer<CChar>?] = labels.map { strdup($0) }
        defer { options.forEach { free($0) } }
        let pointers: [UnsafePointer<CChar>?] = options.map { UnsafePointer($0) }
        pointers.withUnsafeBufferPointer { buffer in
            pollbear_show(
                panel,
                "export-quality",
                "How was that export?",
                buffer.baseAddress,
                buffer.count
            )
        }
    }
}

/// Add a two-answer survey that a rule asks, through the C interface, which
/// takes an array of C strings and copies them.
func addSurvey(
    _ panel: OpaquePointer,
    _ id: String,
    event: String,
    rule: UnsafePointer<PollBearRule>?
) {
    let labels: [String] = ["No", "Yes"]
    let options: [UnsafeMutablePointer<CChar>?] = labels.map { strdup($0) }
    defer { options.forEach { free($0) } }
    let pointers: [UnsafePointer<CChar>?] = options.map { UnsafePointer($0) }
    pointers.withUnsafeBufferPointer { buffer in
        pollbear_add_survey(
            panel,
            id,
            "Asked by a rule. Was that right?",
            buffer.baseAddress,
            buffer.count,
            event,
            rule
        )
    }
}

/// Drives the rule functions of the C interface on a timer and checks what
/// each one does to the card. It runs twice, in two processes: the second
/// run checks what the first one left on disk.
final class RulesCheck {
    private struct Step {
        let name: String
        let wait: Double
        /// Whether a card should be up once `wait` has passed.
        let visible: Bool
        let act: () -> Void
    }

    private let panel: OpaquePointer
    private let secondRun: Bool
    private var steps: [Step] = []
    private var failed: [String] = []

    init(panel: OpaquePointer, secondRun: Bool) {
        self.panel = panel
        self.secondRun = secondRun
    }

    func start() {
        // A folder of its own, named by whoever runs the check, so it
        // never meets what other runs of this host remember.
        let notes = ProcessInfo.processInfo.environment["POLLBEAR_RULES_DIR"]
        if !pollbear_set_app(panel, "io.pollbear.host.swift.rules", "0.0.0", notes) {
            failed.append("pollbear_set_app could not use the folder")
        }
        pollbear_set_gap(panel, 0)
        steps = secondRun ? secondRunSteps() : firstRunSteps()
        // Let the window finish arriving first.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) { self.run(0) }
    }

    private func firstRunSteps() -> [Step] {
        let panel = self.panel
        return [
            Step(name: "a rule waits for the second time", wait: 0.6, visible: false) {
                pollbear_forget(panel)
                var rule = PollBearRule()
                rule.from_nth = 2
                addSurvey(panel, "c-rule", event: "c-export", rule: &rule)
                pollbear_track(panel, "c-export")
            },
            Step(name: "the second time asks", wait: 0.6, visible: true) {
                pollbear_track(panel, "c-export")
            },
            Step(name: "going quiet takes the card down", wait: 0.5, visible: false) {
                pollbear_set_quiet(panel, true)
            },
            Step(name: "nothing is asked while quiet", wait: 0.6, visible: false) {
                addSurvey(panel, "c-second", event: "c-import", rule: nil)
                pollbear_track(panel, "c-import")
            },
            Step(name: "asking resumes after the quiet", wait: 0.6, visible: true) {
                pollbear_set_quiet(panel, false)
                pollbear_track(panel, "c-import")
            },
            Step(name: "hide takes the card away", wait: 0.4, visible: false) {
                pollbear_hide(panel)
            },
        ]
    }

    private func secondRunSteps() -> [Step] {
        let panel = self.panel
        return [
            // If the last run's showings had been forgotten, "c-second"
            // would be asked here.
            Step(name: "surveys asked in the last run are not asked again", wait: 0.8, visible: false) {
                var second = PollBearRule()
                second.from_nth = 2
                addSurvey(panel, "c-rule", event: "c-export", rule: &second)
                addSurvey(panel, "c-second", event: "c-import", rule: nil)
                var fiftieth = PollBearRule()
                fiftieth.from_nth = 50
                addSurvey(panel, "c-far-off", event: "c-export", rule: &fiftieth)
                pollbear_track(panel, "c-export")
                pollbear_track(panel, "c-import")
            },
            // "c-export" happened twice in the last run and once above, so
            // this is the fourth time only if the count was kept.
            Step(name: "counts carry over from the last run", wait: 0.6, visible: true) {
                var fourth = PollBearRule()
                fourth.from_nth = 4
                addSurvey(panel, "c-fourth", event: "c-export", rule: &fourth)
                pollbear_track(panel, "c-export")
            },
        ]
    }

    private func run(_ index: Int) {
        guard index < steps.count else {
            finish()
        }
        let step = steps[index]
        step.act()
        DispatchQueue.main.asyncAfter(deadline: .now() + step.wait) {
            if pollbear_is_visible(self.panel) != step.visible {
                self.failed.append(step.name)
            }
            self.run(index + 1)
        }
    }

    private func finish() -> Never {
        let pass = failed.isEmpty
        let list = failed.map { "\"\($0)\"" }.joined(separator: ",")
        print(
            "{\"check\":\"c-rules\",\"run\":\(secondRun ? 2 : 1),\"pass\":\(pass),"
                + "\"steps\":\(steps.count),\"failed\":[\(list)]}"
        )
        exit(pass ? 0 : 1)
    }
}

/// An invisible view that reports the window SwiftUI puts it in.
final class WindowReportingView: NSView {
    var onWindow: ((NSWindow) -> Void)?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let window { onWindow?(window) }
    }
}

struct WindowFinder: NSViewRepresentable {
    let onWindow: (NSWindow) -> Void

    func makeNSView(context: Context) -> WindowReportingView {
        let view = WindowReportingView()
        view.onWindow = onWindow
        return view
    }

    func updateNSView(_ nsView: WindowReportingView, context: Context) {}
}

struct ContentView: View {
    @State private var draft = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("SwiftUI host").font(.title2)
            Text("Type below, then click the card. Typing should carry on.")
            TextField("Type here", text: $draft)
                .frame(width: 320)
                .onChange(of: draft) { _, value in fputs("draft=\(value)\n", stderr) }
            Spacer()
        }
        .padding(20)
        .frame(minWidth: 760, minHeight: 520, alignment: .topLeading)
        .background(WindowFinder { window in Bear.shared.attach(to: window) })
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        // This host runs as a bare executable, not an .app bundle, so it has
        // to ask to be a regular foreground app.
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }
}

@main
struct HostApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        WindowGroup("PollBear spike: SwiftUI") {
            ContentView()
        }
    }
}
