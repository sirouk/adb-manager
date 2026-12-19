# Build and install ADB Manager on Windows (PowerShell).
#
#   powershell -ExecutionPolicy Bypass -File install.ps1
#   powershell -ExecutionPolicy Bypass -File install.ps1 -NoLaunch
#
# Requires Rust (https://rustup.rs) and Node.js 18+ (https://nodejs.org).
# Installs the app to %LOCALAPPDATA%\Programs\ADB Manager and adds a Start Menu
# shortcut. For installers (.exe/.msi) use scripts\build-windows.ps1 instead.

param(
    [switch]$NoLaunch,
    [string]$Prefix = ""
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

function Say($msg) { Write-Host "==> $msg" }
function Fail($msg) { Write-Host "error: $msg" -ForegroundColor Red; exit 1 }

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Fail "Rust is required. Install it from https://rustup.rs and reopen PowerShell."
}
if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
    Fail "Node.js 18+ is required. Install it from https://nodejs.org and reopen PowerShell."
}

if (-not (Test-Path "node_modules") -or ((Get-Item "package.json").LastWriteTime -gt (Get-Item "node_modules").LastWriteTime)) {
    Say "Installing build tools (Tauri CLI)..."
    npm install --no-audit --no-fund
}

Say "Building ADB Manager (release)..."
npx tauri build --no-bundle

$exe = "target\release\adb-manager-app.exe"
if (-not (Test-Path $exe)) { Fail "build finished but $exe was not produced" }

if ($Prefix) {
    $destDir = $Prefix
} else {
    $destDir = Join-Path $env:LOCALAPPDATA "Programs\ADB Manager"
}
New-Item -ItemType Directory -Force -Path $destDir | Out-Null
$dest = Join-Path $destDir "ADB Manager.exe"
Copy-Item $exe $dest -Force
Say "Installed $dest"

# Start Menu shortcut
try {
    $startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
    $shell = New-Object -ComObject WScript.Shell
    $lnk = $shell.CreateShortcut((Join-Path $startMenu "ADB Manager.lnk"))
    $lnk.TargetPath = $dest
    $lnk.WorkingDirectory = $destDir
    $lnk.Description = "ADB Manager"
    $lnk.Save()
    Say "Added Start Menu shortcut"
} catch {
    Write-Host "note: could not create Start Menu shortcut ($($_.Exception.Message))"
}

if (-not $NoLaunch) {
    Start-Process -FilePath $dest
    Say "Launched ADB Manager"
}

Write-Host ""
Write-Host "Next steps:"
Write-Host "  1. Connect an Android device with USB debugging enabled, or use Connect over Wi-Fi."
Write-Host "  2. The app downloads Google's platform-tools (adb) automatically if none is installed."
Write-Host "For .exe/.msi installers run: powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1"
