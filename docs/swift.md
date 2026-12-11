# From Swift, and from C

`swift/PollBearKit` is a Swift package around PollBear's C interface. It
gives a Mac app the same card, with Swift values in and out.

1. [Add the package](#1-add-the-package)
2. [Attach it to your window](#2-attach-it-to-your-window)
3. [Use it](#3-use-it)

C and C++ apps use the interface underneath directly:
[From C and C++](#from-c-and-c).

## 1. Add the package

The package links a prebuilt library that is not kept in the repository, so
build it first.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin   # once
swift/build-xcframework.sh
```

That makes `swift/PollBearKit/PollBearFFI.xcframework`: one file for Apple
Silicon and Intel Macs, about 2.6 MB. Then either:

- **add `swift/PollBearKit` to your Xcode project** as a local package, or
- **copy it into your project** with `swift/vendor.sh <folder>`, which
  builds the library and copies the whole package, licence included.

Two things that catch people out:

- **The package will not build until the library has been.** If Xcode or
  `swift build` says `PollBearFFI` is missing, run
  `swift/build-xcframework.sh`.
- **A copy made by `vendor.sh` is replaced whole the next time.** Give it a
  folder of its own and do not edit what is in it.

The package needs macOS 11 or later.

## 2. Attach it to your window

On the main thread, once the window exists:

```swift
import PollBearKit

let bear = PollBear(window: window)
```

It gives back `nil` if the window has no content view yet. Keep the object:
the card is removed when the last reference to it goes away.

**In SwiftUI** there is no window to hand over, so let an invisible view
report the one SwiftUI puts it in:

```swift
import PollBearKit
import SwiftUI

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

@MainActor
final class Surveys {
    static let shared = Surveys()
    private(set) var bear: PollBear?

    func attach(to window: NSWindow) {
        // The view can be moved more than once. Attach the first time only.
        if bear == nil { bear = PollBear(window: window) }
    }
}

struct ContentView: View {
    var body: some View {
        Text("Your app")
            .background(WindowFinder { window in Surveys.shared.attach(to: window) })
    }
}
```

## 3. Use it

```swift
bear?.setApp(id: "com.example.editor", version: "1.2.0")
bear?.add(
    .init(
        id: "export-quality", question: "How was that export?", options: ["Bad", "Fine", "Good"],
        followUp: .init("What went wrong?", after: .choices([0]))),
    when: .on("export-finished", fromNth: 3)
)
bear?.add(
    .score(
        id: "recommend", question: "How likely are you to recommend Editor?",
        lowLabel: "Not likely", highLabel: "Very likely"),
    when: .on("export-finished", fromNth: 20)
)

bear?.track("export-finished") // wherever it happens, from any thread
bear?.setQuiet(true)           // while a card would be in the way
bear?.setLanguage("de")        // the card's own words; English until told

bear?.onEvent { event in
    if case .answered(let answer) = event {
        print(answer.surveyID, answer.questionID, answer.value) // .choice, .score or .text
    }
}
```

Everything after `PollBear(window:)` can be called from any thread. The
guides apply as they are written; only the spelling differs:

| In the guides | In Swift |
|---|---|
| `bear.show(survey)` | `bear.show(survey)` |
| `bear.add_survey(survey.when(rule))` | `bear.add(survey, when: rule)` |
| `bear.remember(&app)` | `bear.setApp(id:version:)` |
| `bear.set_limits(...)` | `bear.setGap(seconds)` |
| `bear.set_language("de")` | `bear.setLanguage("de")` |
| `http::supabase(url, key)` | `bear.sendToSupabase(projectURL:publishableKey:)` |
| `http::webhook(url)` | `bear.sendToWebhook(url)` |

## From C and C++

Everything is in one header,
[`pollbear.h`](../crates/pollbear-ffi/include/pollbear.h), which describes
each function. Build the library it goes with:

```sh
cargo build -p pollbear-ffi --release
```

That leaves a static library and a dynamic one in `target/release`
(`libpollbear_ffi.a` and `libpollbear_ffi.dylib` on macOS,
`pollbear_ffi.lib` and `pollbear_ffi.dll` on Windows).

```c
#include "pollbear.h"

/* On the UI thread, once the window exists. */
PollBearPanel *bear = pollbear_attach_hwnd(hwnd); /* or pollbear_attach_ns_view(view) */

const char *answers[] = {"Bad", "Fine", "Good"};
PollBearSurvey *survey =
    pollbear_survey_choice("export-quality", "How was that export?", answers, 3);
pollbear_show(bear, survey); /* copies it */
pollbear_survey_free(survey);

/* When the window is going away. */
pollbear_free(bear);
```

- **Strings are UTF-8**, and are copied before a function returns.
- **A null panel is ignored** by every function, so a failed attach does not
  need a check before each call.

---

[Back to the README](../README.md)
