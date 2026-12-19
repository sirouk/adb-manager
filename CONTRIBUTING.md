# Contributing

Issues and pull requests are welcome.

## Development

```sh
cargo test -p adb-manager-core     # runs against an in-process fake adb server
cargo run -p adb-manager-core -- serve --open   # browser/PWA mode
npm install && npm run app         # Tauri desktop app (needs Rust + Node + platform toolchain)
```

The fake adb server lives in `core/src/testkit.rs`; `cargo run --example
fake_adb -- 15037` starts it standalone for UI work (point the daemon at it
with `ANDROID_ADB_SERVER_PORT=15037`). Please add an API or protocol test for
behaviour changes, keep the UI dependency-free (only vendored xterm.js), and
run `cargo fmt --check`, `cargo clippy` and `cargo test` before opening a PR.

## Code of conduct

Be kind, stay on topic, and assume good faith.
