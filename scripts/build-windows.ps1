# Build the Windows installers: NSIS setup .exe and .msi.
# Usage (in PowerShell, on Windows):  powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
  throw "Rust is required: https://rustup.rs"
}
if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
  throw "Node.js/npm is required: https://nodejs.org"
}

if (-not (Test-Path "node_modules")) {
  npm install --no-audit --no-fund
}

npx tauri build

Write-Host ""
Write-Host "Built:"
Get-ChildItem "target\release\bundle\nsis\*.exe" -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "  $($_.FullName)" }
Get-ChildItem "target\release\bundle\msi\*.msi" -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "  $($_.FullName)" }
Write-Host ""
Write-Host "Standalone executable: target\release\adb-manager-app.exe"
Write-Host "Or install with install.sh in Git Bash."
