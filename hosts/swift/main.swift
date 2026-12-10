// Spike host: a SwiftUI app that reaches PollBear through its C interface.
//
// Build and run with ./build.sh, or ./build.sh selftest to run the scripted
// checks and exit.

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
        // Send answers somewhere if the environment says where. A real app
        // would pass its own project URL and key.
        let environment = ProcessInfo.processInfo.environment
        if let url = environment["POLLBEAR_WEBHOOK"] {
            _ = pollbear_send_to_webhook(panel, url, "io.pollbear.host.swift", "0.0.0")
        } else if let url = environment["POLLBEAR_SUPABASE_URL"],
            let key = environment["POLLBEAR_SUPABASE_KEY"]
        {
            _ = pollbear_send_to_supabase(panel, url, key, "io.pollbear.host.swift", "0.0.0")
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
