# Third-party notices

ADB Manager's own source code is released under the MIT License (see `LICENSE`).

## xterm.js and @xterm/addon-fit

The vendored terminal files in `ui/vendor/` (`xterm.js`, `xterm.css`, `addon-fit.js`)
come from [xterm.js](https://github.com/xtermjs/xterm.js) and its fit addon, both
distributed under the MIT License:

```
Copyright (c) 2017-2019, The xterm.js authors (https://github.com/xtermjs/xterm.js)
Copyright (c) 2014-2016, SourceLair Private Company (https://www.sourcelair.com)
Copyright (c) 2012-2013, Christopher Jeffrey (https://github.com/chjj/)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## Rust crates and Tauri

The core and desktop app link open-source Rust crates (axum, tokio, mdns-sd,
tauri, and their transitive dependencies) whose license terms are listed in
`Cargo.lock`/crate metadata. All are permissively licensed (MIT/Apache-2.0/
BSD-style). Tauri and its icons/bundler tooling are MIT/Apache-2.0 licensed.

## adb

The app talks to Android Debug Bridge (`adb`) from Google's Android
platform-tools, which can be downloaded by the app on first run when no `adb`
is found on the machine.
