#!/usr/bin/env bash
# Build the macOS packages: "ADB Manager.app" and the .dmg installer.
# Usage: scripts/build-macos.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

[ "$(uname -s)" = "Darwin" ] || { echo "error: build-macos.sh must run on macOS" >&2; exit 1; }
command -v cargo >/dev/null 2>&1 || { echo "error: Rust is required (https://rustup.rs)" >&2; exit 1; }
command -v npm >/dev/null 2>&1 || { echo "error: Node.js/npm is required (https://nodejs.org)" >&2; exit 1; }

[ -d node_modules ] || npm install --no-audit --no-fund
npx tauri build

echo
echo "Built:"
echo "  target/release/bundle/macos/ADB Manager.app"
ls target/release/bundle/dmg/*.dmg 2>/dev/null | sed 's/^/  /' || true
echo
echo "Install locally with: ./install.sh"
