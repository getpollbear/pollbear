# What PollBear is built with, and under which licences

PollBear itself is yours to use under the MIT licence or the Apache License
2.0 ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).

When PollBear is built into an app, the libraries below are built into it
too. Every one of them allows that. What they ask in return is that their
notice travels with the app, and this file is that notice: put it, or what it
says, wherever your app lists its acknowledgements.

Where a library offers a choice of licences, PollBear uses it under the MIT
licence, whose text is at the end.

## On macOS

| Library | Its licence | Its notice |
|---|---|---|
| `bitflags` | MIT or Apache 2.0 | Copyright (c) 2014 The Rust Project Developers |
| `block2` | MIT | Copyright 2026 Mads Marquart |
| `objc2` | MIT | Copyright 2026 Mads Marquart |
| `objc2-app-kit` | Zlib, Apache 2.0 or MIT | Copyright 2026 Mads Marquart |
| `objc2-core-foundation` | Zlib, Apache 2.0 or MIT | Copyright 2026 Mads Marquart |
| `objc2-encode` | MIT | Copyright 2026 Mads Marquart |
| `objc2-foundation` | MIT | Copyright 2026 Mads Marquart |
| `raw-window-handle` | MIT, Apache 2.0 or Zlib | Copyright (c) 2019 Osspial |

The six `objc2` libraries come from one project,
<https://github.com/madsmtm/objc2>, whose own notes say that they are derived
from the headers Apple ships with Xcode.

## On Windows

| Library | Its licence | Its notice |
|---|---|---|
| `raw-window-handle` | MIT, Apache 2.0 or Zlib | Copyright (c) 2019 Osspial |
| `windows-link` | MIT or Apache 2.0 | Copyright (c) Microsoft Corporation. |
| `windows-sys` | MIT or Apache 2.0 | Copyright (c) Microsoft Corporation. |

## On both

Every Rust program also contains the Rust standard library, which is under
the MIT licence or the Apache License 2.0, at your option. Its copyrights are
kept by its contributors: see
<https://github.com/rust-lang/rust/blob/HEAD/COPYRIGHT>. Its full notice,
with the pieces it is built from in turn, comes with every copy of Rust, as
`COPYRIGHT-library.html` in its documentation.

## The MIT licence

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
