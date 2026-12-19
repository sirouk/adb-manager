#!/usr/bin/env bash
# Build and install ADB Manager on this machine.
#
#   ./install.sh              macOS/Windows: build the desktop app and install it
#                             Linux: build the core daemon (PWA/browser mode)
#   ./install.sh --core-only  build only the adb-manager-core binary (any OS)
#   ./install.sh --prefix DIR install prefix (default: ~/Applications on macOS,
#                             ~/.local on Linux, %LOCALAPPDATA%\Programs on Windows)
#
# On Windows PowerShell you can also run:  powershell -ExecutionPolicy Bypass -File install.ps1
# After installing, launch "ADB Manager" from your Applications/Start menu,
# or run `adb-manager-core serve --open` for browser/PWA mode.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$REPO_ROOT"

MODE="app"
PREFIX=""

usage() {
  sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
  case "$1" in
    --core-only) MODE="core"; shift ;;
    --prefix)
      [ $# -ge 2 ] || { echo "error: --prefix needs a directory" >&2; exit 2; }
      PREFIX="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "error: unknown option $1" >&2; usage >&2; exit 2 ;;
  esac
done

UNAME_S="$(uname -s)"
case "$UNAME_S" in
  Darwin) OS="macos" ;;
  Linux) OS="linux" ;;
  MINGW*|MSYS*|CYGWIN*) OS="windows" ;;
  *) echo "error: unsupported operating system: $UNAME_S" >&2; exit 1 ;;
esac

say()  { printf '==> %s\n' "$*"; }
fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

need_core() {
  command -v cargo >/dev/null 2>&1 || fail "Rust is required (install with: curl https://sh.rustup.rs -sSf | sh)"
}

need_app() {
  need_core
  command -v node >/dev/null 2>&1 || fail "Node.js 18+ is required to build the desktop app (https://nodejs.org/)"
  command -v npm >/dev/null 2>&1 || fail "npm is required to build the desktop app"
}

npm_deps() {
  if [ ! -d node_modules ] || [ package.json -nt node_modules ]; then
    say "Installing npm dependencies (Tauri CLI)…"
    npm install --no-audit --no-fund
  fi
}

install_core_binary() {
  local prefix="${PREFIX:-$HOME/.local}"
  local bindir="$prefix/bin"
  local exe="adb-manager-core"
  [ "$OS" = "windows" ] && exe="adb-manager-core.exe"
  say "Building adb-manager-core (release)…"
  cargo build -p adb-manager-core --release
  mkdir -p "$bindir"
  cp "target/release/$exe" "$bindir/$exe"
  say "Installed $bindir/$exe"
  if [ "$OS" = "windows" ]; then
    echo "Run: $bindir\\$exe serve --open"
  else
    echo "Run: $bindir/$exe serve --open"
  fi
  echo "This starts the local daemon and opens the installable web app (PWA)."
}

install_macos_app() {
  local prefix="${PREFIX:-$HOME/Applications}"
  need_app
  npm_deps
  say "Building ADB Manager for macOS (release)…"
  # Only the .app is needed for a local install; this avoids the disk-image
  # helper that can fail while Finder has an old image mounted.
  npx tauri build --bundles app
  local app="target/release/bundle/macos/ADB Manager.app"
  [ -d "$app" ] || fail "build finished but $app was not produced"
  mkdir -p "$prefix"
  rm -rf "$prefix/ADB Manager.app"
  cp -R "$app" "$prefix/ADB Manager.app"
  say "Installed $prefix/ADB Manager.app"
  local dmg
  dmg="$(ls target/release/bundle/dmg/*.dmg 2>/dev/null | head -1 || true)"
  [ -n "$dmg" ] && echo "Installable disk image: $REPO_ROOT/$dmg"
  echo "Open it with: open \"$prefix/ADB Manager.app\""
}

install_windows_app() {
  need_app
  npm_deps
  # Build the standalone executable (no installer needed to run it).
  say "Building ADB Manager for Windows (release)…"
  npx tauri build --no-bundle
  local exe="target/release/adb-manager-app.exe"
  [ -f "$exe" ] || fail "build finished but $exe was not produced"
  local base prefix
  if [ -n "$PREFIX" ]; then
    prefix="$PREFIX"
  else
    base="${LOCALAPPDATA:-$HOME/AppData/Local}"
    prefix="$base/Programs/ADB Manager"
  fi
  mkdir -p "$prefix"
  cp "$exe" "$prefix/ADB Manager.exe"
  say "Installed $prefix/ADB Manager.exe"
  echo "Run it from Explorer, or for an installer (.exe/.msi) run scripts/build-windows.ps1 in PowerShell."
}

case "$OS:$MODE" in
  *:core) install_core_binary ;;
  macos:app) install_macos_app ;;
  linux:app)
    say "Linux uses ADB Manager in browser/PWA mode — installing the core daemon."
    install_core_binary ;;
  windows:app) install_windows_app ;;
esac
