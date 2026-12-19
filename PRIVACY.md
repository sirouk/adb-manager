# Privacy

ADB Manager is a local desktop/web tool. It does not have accounts, analytics,
telemetry, ads, or a backend service.

## What is stored, and where

| Data | Where | Why |
| --- | --- | --- |
| Saved devices (name, IP/host, port) | `saved-devices.json` in the app data directory | So your TV/phone shortcuts persist |
| App settings such as a custom adb path | in memory for the session | — |
| Upload staging files | `uploads/` in the app data directory | Temporary APK/file uploads; removed after use or after 24 hours |
| Screenshots you save | `~/Downloads` (or your app data directory if Downloads is absent) | Only when you press “Save to Downloads” |
| Shell/log history | not written to disk | Lives in the UI session only |

App data directory locations:

- macOS: `~/Library/Application Support/adb-manager/`
- Windows: `%LOCALAPPDATA%\adb-manager\`
- Linux: `$XDG_DATA_HOME/adb-manager/` (default `~/.local/share/adb-manager/`)

Deleting that folder (and any screenshots you saved) removes everything the app
keeps. Nothing is synced to any cloud.

## Network traffic

ADB Manager only talks to:

1. **The local adb server** on `127.0.0.1:5037` (or `$ANDROID_ADB_SERVER_PORT`).
2. **Android devices** you connect to over USB or your local network (Wi-Fi /
   Wireless debugging), through adb and mDNS discovery.
3. **Google's platform-tools download** (`https://dl.google.com/android/repository/platform-tools-latest-*.zip`),
   only when no `adb` is found on your machine and the app (or you) triggers the
   setup download.

If you run the daemon bound to a non-loopback address, it serves the UI/API over
plain HTTP on your LAN with a generated access token; that traffic stays on your
network. No usage data is sent anywhere.

## Your control

- Saved devices can be removed from the sidebar at any time.
- Uploaded temp files are deleted after installs/uploads or on the next launch
  once older than 24 hours.
- `adb-manager-core` respects `ADB_MANAGER_DATA_DIR` if you want to relocate its
  data directory.

This policy applies to the open-source software itself; it collects no personal
data, so there is nothing to export, sell or share under GDPR/CCPA-style rules.
