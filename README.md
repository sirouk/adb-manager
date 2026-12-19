# ADB Manager

A small, fast, native-feeling manager for Android devices over USB or Wi-Fi:
**see your devices, install APKs, manage apps, browse files, watch logs, take
screenshots and open a real shell.**

![ADB Manager overview](docs/overview.png)

## Download & install

Grab the latest packages from the [Releases page](https://github.com/sirouk/adb-manager/releases/latest).
Every release ships `SHA256SUMS.txt` (and `.sig` signatures once release-signing
secrets are configured — see [`RELEASE_SIGNING.md`](RELEASE_SIGNING.md)).

**Windows 10/11 (x64)**

- `ADB.Manager_<version>_x64-setup.exe` — installer (recommended), or
  `ADB.Manager_<version>_x64_en-US.msi` for managed installs.
- `ADB-Manager-windows-x64.exe` — portable single executable, no install needed.
- If SmartScreen appears: *More info → Run anyway* (builds are unsigned unless
  code-signing secrets are configured — see below).
- Or build and install from source in one step:
  ```powershell
  powershell -ExecutionPolicy Bypass -File install.ps1
  ```
- Requires Microsoft Edge WebView2 (preinstalled on Windows 11; the installer
  adds it on Windows 10).

**macOS 11+ (Apple silicon or Intel)**

- `ADB.Manager_<version>_aarch64.dmg` (Apple silicon) or
  `ADB.Manager_<version>_x64.dmg` (Intel) — open the disk image and drag
  **ADB Manager** to Applications. Zip builds (`ADB-Manager-macos-arm64.zip`,
  `ADB-Manager-macos-x64.zip`) are also provided.
- On first launch: if Gatekeeper says the developer cannot be verified,
  right-click the app → **Open**, or use System Settings → Privacy & Security →
  **Open Anyway**. Allow **Local Network** when asked so Wi-Fi ADB works.
- Or build and install from source in one step:
  ```sh
  ./install.sh
  ```

**Linux** — download `adb-manager-core` from Releases (or `cargo build -p
adb-manager-core --release`) and open it in a browser:

```sh
adb-manager-core serve --open     # http://127.0.0.1:8787/ — installable PWA
```

Everything is localhost-only by default. No cloud, no accounts, no telemetry.

## How it is built

It is the same app on every platform:

- **Core** (`core/`, Rust): speaks the ADB wire protocol directly to the local adb
  server (host queries, transport switching, `shell,v2` with PTY/exit codes,
  sync file push) and serves a local HTTP + WebSocket API with the web UI embedded.
- **UI** (`ui/`): a dependency-free, installable PWA (no framework, no build step;
  xterm.js is vendored for the terminal).
- **Desktop app** (`src-tauri/`): a Tauri 2 shell that embeds the core in-process on
  a random loopback port and shows the same UI in a native window.
  Produces a macOS `.app` / `.dmg` on macOS, and an `.exe` / `.msi` on Windows.

## Features

- **Devices** — live list (USB / Wi-Fi / emulator) via `host:track-devices-l`,
  with model, serial, state (`device`, `unauthorized`, `offline`, …).
- **Connect over Wi-Fi** — `adb connect`, `adb disconnect`, and Android 11+
  wireless-debugging **pairing** (`host:pair:<code>:<addr>`). The device talks to
  ADB over your local network — no cable needed once paired.
- **Install** — drag & drop or pick an APK. It is pushed to `/data/local/tmp` over
  the sync protocol with a live progress bar, then installed with `pm install`
  (`-r` replace, `-d` downgrade, `-g` grant permissions).
- **Apps** — installed packages (User / System / All), search filter, one-click
  uninstall (system apps: uninstall for user 0), with confirmation.
- **Shell** — interactive PTY shell (`shell,v2,pty`) rendered with xterm.js:
  colors, resize, Ctrl-C, EOF, multiple sessions.
- **ADB auto-setup** — if `adb` isn't found (override, `$ADB_PATH`, managed
  download, Android SDK, `PATH`), the core can download Google's platform-tools
  and start the adb server itself.
- **Overview** — battery, storage, memory and network at a glance, device facts
  (model, Fire OS / Android build, security patch, uptime) and quick actions:
  Screenshot (view + save to Downloads), Wake, Sleep, Wireless ADB (`tcpip 5555`),
  Restart, Recovery, Bootloader, Power off.
- **Files** — browse the device filesystem, download files (sync `RECV`), upload
  via drag & drop or picker, create folders, delete. Defaults to `/sdcard`.
- **Logs** — live `logcat` stream with severity (E/W/I/D) and text filters,
  pause, and clear.
- **App actions** — per-app menu: App info (version, SDK, install dates, paths),
  Force stop, Clear data, Uninstall.
- **Saved devices** — keep named devices (e.g. TVs) with one-click Connect /
  Open / Remove. Stored per installation in `saved-devices.json` under the app
  data directory (`~/Library/Application Support/adb-manager/` on macOS,
  `%LOCALAPPDATA%\adb-manager\` on Windows); nothing is pre-populated in source.
- **Network discovery** — browses mDNS for `_adb-tls-connect` / `_adb-tls-pairing`
  (and `_adb`) endpoints so phones with Wireless debugging show up in the Connect
  dialog. On macOS this is what triggers the Privacy & Security → Local Network
  prompt (declared via `NSLocalNetworkUsageDescription` / `NSBonjourServices`).

The phone side is plain Android: enable *Developer options → USB debugging* (and
*Wireless debugging* for Wi-Fi). The app only talks to the device through the
standard adb server on your own machine.

## Privacy & security

- Localhost-only daemon; non-loopback binds automatically require a random
  128-bit token.
- Host-header and Origin checks defend the local API against DNS rebinding and
  cross-site requests, with nosniff / no-referrer / frame-deny / CSP headers on
  every response.
- No telemetry, analytics, accounts or cloud services. The only network traffic
  is Google's official platform-tools download (only when no `adb` is present
  and you ask for setup), the local adb server, and device connections you make.
- Personal data (saved devices, screenshots you save) stays on your machine;
  the repository and app bundles ship with no saved devices or identifying
  information.

See [`SECURITY.md`](SECURITY.md) for the full notes and vulnerability reporting,
[`PRIVACY.md`](PRIVACY.md) for exactly what the app stores and where, and
[`RELEASE_SIGNING.md`](RELEASE_SIGNING.md) for the release-signing public key
and how to verify downloads (`node scripts/verify-release.mjs <file>`).

## Works everywhere

- macOS (Apple silicon and Intel), Windows x64, and Linux (core + PWA).
- Unicode device, file and app names work end to end, including non-Latin and
  right-to-left text (names are rendered with automatic text direction), and
  file sizes are formatted with the system locale's number conventions.
- Accessibility: keyboard focus rings, ARIA labels on icon buttons, and honouring
  `prefers-reduced-motion`. The interface language is English.

## Quick start

### One-command build & install from source

```sh
# macOS — builds and copies to ~/Applications/ADB Manager.app
./install.sh
# Windows (PowerShell) — builds and installs to %LOCALAPPDATA%\Programs\ADB Manager
powershell -ExecutionPolicy Bypass -File install.ps1
# Windows (Git Bash) or Linux
./install.sh              # Linux installs the adb-manager-core daemon to ~/.local/bin
./install.sh --core-only  # any OS: just the adb-manager-core binary (~/.local/bin)
```

### Building packages

| Target | Command (on that OS) | Output |
| --- | --- | --- |
| macOS (Apple silicon or Intel) | `npm run build:mac` or `npm run build` | `target/release/bundle/macos/ADB Manager.app`, `target/release/bundle/dmg/*.dmg` |
| Windows (x64) | `powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1` or `npm run build` | `target/release/bundle/nsis/*-setup.exe`, `target/release/bundle/msi/*.msi` |
| Linux core / PWA | `cargo build -p adb-manager-core --release` | `target/release/adb-manager-core` |

CI (`.github/workflows/ci.yml`) runs the tests on all three OSes and builds
artifacts for macOS arm64 + x64, Windows x64 (installers) and Linux x64 (core)
on every push. Pushing a tag like `v1.0.0` runs `.github/workflows/release.yml`,
which builds all platform artifacts, writes `SHA256SUMS.txt`, and attaches
everything to a GitHub Release.

**Optional code signing for public releases** (recommended so Gatekeeper and
SmartScreen trust the downloads): configure repository secrets and the release
workflow signs and notarizes automatically.

- macOS: `APPLE_CERTIFICATE` (base64 `.p12`), `APPLE_CERTIFICATE_PASSWORD`,
  `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`.
- Windows: `WINDOWS_CERTIFICATE` (base64 `.pfx`) and
  `WINDOWS_CERTIFICATE_PASSWORD`.

Without those secrets the workflow still builds working (ad-hoc/unsigned)
artifacts and prints a note.

### Desktop app (macOS / Windows)

Prerequisites: Rust (stable) and Node (for the Tauri CLI), plus the usual
platform toolchain (Xcode command line tools on macOS; WebView2 + MSVC build
tools on Windows).

```sh
npm install
npm run app          # tauri dev — runs the native window
npm run build        # tauri build — bundles the app
```

Build outputs:

- macOS: `target/release/bundle/macos/ADB Manager.app` and
  `target/release/bundle/dmg/ADB Manager_1.0.0_aarch64.dmg` (arch depends on host).
  `./install.sh` copies the app to `~/Applications/ADB Manager.app`.
- Windows: `target/release/bundle/nsis/ADB Manager_1.0.0_x64-setup.exe` and
  `target/release/bundle/msi/...`

### Browser / PWA mode (any OS, including Linux)

```sh
cargo run -p adb-manager-core --release -- serve --open
```

Opens `http://127.0.0.1:8787/`. The page registers a service worker and manifest,
so Chrome/Edge can install it as a standalone app (the *install app* icon in the
address bar).

Options: `--port PORT` (0 = random), `--bind ADDR`, `--token TOKEN`,
`--adb-path PATH`, `--open`. Binding to a non-loopback address auto-generates a
token (required as `?token=…` or `Authorization: Bearer …`) — handy if you want to
open the UI from another machine while adb runs here.

`adb-manager-core doctor` prints adb binary, server and device status.

## Architecture

```
ui/                 embedded PWA (index.html, app.css, app.js, sw.js, manifest, xterm)
core/               Rust library + `adb-manager-core` binary
  src/protocol.rs   ADB wire protocol client (host, transport, shell v2, sync)
  src/adb.rs        adb binary discovery, platform-tools download, server control
  src/server.rs     HTTP/WS API (axum) + auth + static UI, device monitor
  src/testkit.rs    in-process fake adb server for tests/demos
src-tauri/          Tauri 2 desktop shell (macOS .app, Windows .exe)
```

Why one core and two shells: the ADB protocol lives in one Rust crate that runs
identically on macOS/Windows/Linux. The PWA needs nothing installed beyond the
core binary (and works from a phone browser if you bind to LAN with a token); the
Tauri app adds a native window, dock icon and bundle without duplicating any
logic — it calls `server::run_in_background()` and loads the same URL.

### HTTP API

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/api/status` | Adb status + cached device list |
| POST | `/api/adb/setup` | Locate/download adb, start server |
| POST | `/api/adb/server/restart` | `adb kill-server` + start |
| POST | `/api/adb/path` | `{ "path": "…/adb" }` override binary |
| GET | `/api/devices` | Refresh device list |
| POST | `/api/devices/connect` | `{ "addr": "ip[:port]" }` |
| POST | `/api/devices/disconnect` | `{ "addr": "ip[:port]" }` |
| POST | `/api/devices/pair` | `{ "addr": "ip:port", "code": "123456" }` |
| GET | `/api/devices/{serial}/overview` | Manufacturer, model, Android, SDK |
| GET | `/api/devices/{serial}/packages?kind=user\|system\|all` | Installed packages |
| POST | `/api/devices/{serial}/install` | multipart: `file` (APK), optional `options` JSON |
| POST | `/api/devices/{serial}/uninstall` | `{ "package": "…", "user0": false, "keepData": false }` |
| WS | `/ws` | Server events: snapshot, devices, adb status, install jobs |
| WS | `/ws/shell?serial=…&pty=1&cols=…&rows=…` | Interactive shell; binary output, JSON input |
| GET | `/api/discover?timeout=2500` | mDNS discovery of wireless-debugging endpoints |
| GET | `/api/saved` | List saved devices |
| POST | `/api/saved` | `{ "name": "Living Room TV", "address": "192.168.1.50" }` (port defaults to 5555) |
| POST | `/api/saved/remove` | `{ "address": "192.168.1.50:5555" }` |
| GET | `/api/devices/{serial}/stats` | Battery, storage, memory, IP, uptime |
| GET | `/api/devices/{serial}/screenshot` | PNG screenshot (`screencap -p`) |
| POST | `/api/devices/{serial}/screenshot/save` | Saves a screenshot to `~/Downloads` |
| POST | `/api/devices/{serial}/control` | `{ "action": "reboot\|recovery\|bootloader\|poweroff\|wake\|sleep\|tcpip" }` |
| GET | `/api/devices/{serial}/files?path=/sdcard` | List a device folder |
| GET | `/api/devices/{serial}/files/download?path=…` | Download a file |
| POST | `/api/devices/{serial}/files/upload` | multipart: `path` (folder) + `file` |
| POST | `/api/devices/{serial}/files/delete` · `/files/mkdir` | `{ "path": "…" }` |
| GET | `/api/devices/{serial}/app/info?package=…` | App version, SDKs, install dates, paths |
| POST | `/api/devices/{serial}/app/stop` · `/app/clear` | `{ "package": "…" }` |
| WS | `/ws/logcat?serial=…` | Live `logcat` stream |

## Testing

```sh
cargo test                                   # protocol + API tests against the fake adb server
cargo run --example fake_adb -- 15037        # fake adb server for UI work
ANDROID_ADB_SERVER_PORT=15037 cargo run -p adb-manager-core -- serve
```

The fake server implements `host:version`, `host:devices-l`, `host:track-devices-l`,
`host:connect/disconnect/pair`, `shell,v2,raw`, legacy `shell:`, `shell,v2,pty`
(echo + resize + exit) and `sync:` SEND/RECV — so the whole app can be exercised
without a phone. The same flows are exercised against real Android/Fire TV
devices in practice; on a machine with `adb` and a device you can run
`adb-manager-core doctor`.

## License

MIT — see [`LICENSE`](LICENSE). Third-party notices (xterm.js, Rust crates) are
in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

ADB Manager is an independent project and is not affiliated with Google, Amazon,
ADBLink or the Android Open Source Project.

## Notes and limits

- Only one process should own the adb server at a time; the app reuses an existing
  server if one is on port 5037 (`ANDROID_ADB_SERVER_PORT` respected).
- Install uses `pm install` of a pushed file rather than `adb install` streaming;
  it works on all Android versions and lets the UI show upload and push progress
  separately. Split APKs / AAB bundles are not supported yet.
- Uninstalling a preinstalled system app removes it for the current user only.
- Release binaries are ad-hoc/unsigned until the Apple Developer ID or Windows
  certificate secrets described above are added; the release workflow signs and
  notarizes automatically once they are present.
