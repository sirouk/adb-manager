# Security & privacy

## Design

- **Local by default.** The daemon binds `127.0.0.1` and refuses non-loopback
  binds unless you pass `--bind`, which automatically enables a random 128-bit
  access token (`?token=…`, `Authorization: Bearer …`, or an HttpOnly cookie).
- **Host and origin checks.** Requests must carry a Host header this server
  actually answers on, and browser requests with an `Origin` header must match
  it — protecting the local API from DNS rebinding and cross-site calls.
- **Hardening headers.** Every response carries `X-Content-Type-Options:
  nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY` and a
  restrictive Content-Security-Policy; API responses are `Cache-Control:
  no-store`.
- **Input boundaries.** Serial numbers, package names and device paths are
  validated; device paths are single-quoted for the device shell and the root
  and system folders cannot be deleted from the Files tab. Uploads are staged
  in a private per-user directory and removed after use or after 24 hours.
- **No cloud, no accounts, no telemetry.** The only outbound network traffic
  is:
  - downloads of Google's official `platform-tools` from
    `https://dl.google.com/android/repository/` — only when no `adb` binary is
    found and you accept the setup action;
  - connections to the adb server on `127.0.0.1:5037`;
  - local-network traffic initiated by adb/mDNS when you connect to a device
    (USB or Wi-Fi / Wireless debugging).
- **Your data stays with you.** Saved devices (`saved-devices.json` under the
  app data directory) and screenshots you choose to save are stored locally.
  The repository and the built app bundles contain no personal information.

## Reporting a vulnerability

Please use GitHub's private vulnerability reporting (Security → Report a
vulnerability) on the repository. Include steps to reproduce and the version
you tested. Please do not open a public issue for security problems.
