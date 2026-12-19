//! Locates (or downloads) the platform-tools `adb` binary and manages the local
//! adb server process. Works on macOS, Windows and Linux.

use crate::error::{AdbError, Result};
use crate::protocol;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::Command;

pub const ADB_BINARY: &str = if cfg!(windows) { "adb.exe" } else { "adb" };

pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = env_path("ADB_MANAGER_DATA_DIR") {
        return dir;
    }
    #[cfg(target_os = "macos")]
    {
        home_dir().join("Library/Application Support/adb-manager")
    }
    #[cfg(target_os = "windows")]
    {
        env_path("LOCALAPPDATA")
            .or_else(|| env_path("APPDATA"))
            .unwrap_or_else(|| home_dir().join("AppData/Local"))
            .join("adb-manager")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        env_path("XDG_DATA_HOME")
            .unwrap_or_else(|| home_dir().join(".local/share"))
            .join("adb-manager")
    }
}

fn home_dir() -> PathBuf {
    env_path("HOME")
        .or_else(|| env_path("USERPROFILE"))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn managed_platform_tools() -> PathBuf {
    app_data_dir().join("platform-tools")
}

pub fn managed_adb() -> PathBuf {
    managed_platform_tools().join(ADB_BINARY)
}

fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: never flash a console window from the GUI app.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn path_lookup() -> Option<PathBuf> {
    let path_var: OsString = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(ADB_BINARY);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn sdk_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(root) = env_path(key) {
            out.push(root.join("platform-tools").join(ADB_BINARY));
        }
    }
    let home = home_dir();
    out.push(
        home.join("Library/Android/sdk/platform-tools")
            .join(ADB_BINARY),
    );
    out.push(home.join("Android/Sdk/platform-tools").join(ADB_BINARY));
    out
}

/// Manages discovery and download of the adb binary.
pub struct AdbManager {
    override_path: Mutex<Option<PathBuf>>,
    download_lock: tokio::sync::Mutex<()>,
}

impl AdbManager {
    pub fn new(explicit: Option<PathBuf>) -> Self {
        AdbManager {
            override_path: Mutex::new(explicit),
            download_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn set_override(&self, path: Option<PathBuf>) {
        *self.override_path.lock().unwrap() = path;
    }

    pub fn override_path(&self) -> Option<PathBuf> {
        self.override_path.lock().unwrap().clone()
    }

    /// Finds an adb binary: explicit override, ADB_PATH, managed download, SDK
    /// installs, then PATH.
    pub fn locate(&self) -> Option<PathBuf> {
        if let Some(p) = self.override_path() {
            if is_executable_file(&p) {
                return Some(p);
            }
        }
        if let Some(p) = env_path("ADB_PATH") {
            if is_executable_file(&p) {
                return Some(p);
            }
        }
        let managed = managed_adb();
        if is_executable_file(&managed) {
            return Some(managed);
        }
        for candidate in sdk_candidates() {
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
        path_lookup()
    }

    /// Downloads Google's platform-tools zip into the managed data dir if no
    /// managed adb exists yet. Uses the system `curl` and `tar`/PowerShell.
    pub async fn download_platform_tools(&self) -> Result<PathBuf> {
        let _guard = self.download_lock.lock().await;
        let target = managed_adb();
        if is_executable_file(&target) {
            return Ok(target);
        }
        let dir = app_data_dir();
        tokio::fs::create_dir_all(&dir).await?;
        let zip_path = dir.join("platform-tools.zip");
        let os = if cfg!(target_os = "macos") {
            "darwin"
        } else if cfg!(windows) {
            "windows"
        } else {
            "linux"
        };
        let url =
            format!("https://dl.google.com/android/repository/platform-tools-latest-{os}.zip");
        let curl = command("curl")
            .arg("-fL")
            .arg("--retry")
            .arg("2")
            .arg("-sS")
            .arg("-o")
            .arg(&zip_path)
            .arg(&url)
            .output()
            .await?;
        if !curl.status.success() {
            return Err(AdbError::MissingAdb(format!(
                "downloading platform-tools failed: {}",
                String::from_utf8_lossy(&curl.stderr).trim()
            )));
        }
        let extracted = extract_zip(&zip_path, &dir).await;
        let _ = tokio::fs::remove_file(&zip_path).await;
        if !extracted {
            return Err(AdbError::MissingAdb(
                "could not extract platform-tools.zip".to_string(),
            ));
        }
        if is_executable_file(&target) {
            Ok(target)
        } else {
            Err(AdbError::MissingAdb(
                "platform-tools archive did not contain adb".to_string(),
            ))
        }
    }
}

async fn extract_zip(zip: &Path, dest: &Path) -> bool {
    // bsdtar (macOS / Windows 10+ / most Linux) reads zip archives.
    if let Ok(out) = command("tar")
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(dest)
        .output()
        .await
    {
        if out.status.success() {
            return true;
        }
    }
    #[cfg(unix)]
    if let Ok(out) = command("unzip")
        .arg("-qo")
        .arg(zip)
        .arg("-d")
        .arg(dest)
        .output()
        .await
    {
        if out.status.success() {
            return true;
        }
    }
    #[cfg(windows)]
    if let Ok(out) = command("powershell")
        .args(["-NoProfile", "-Command"])
        .arg(format!(
            "Expand-Archive -Force -LiteralPath '{}' -DestinationPath '{}'",
            zip.display(),
            dest.display()
        ))
        .output()
        .await
    {
        if out.status.success() {
            return true;
        }
    }
    false
}

/// Extracts a display version such as "1.0.41" from `adb version`.
pub async fn adb_version(adb: &Path) -> Option<String> {
    let output = tokio::time::timeout(Duration::from_secs(5), command(adb).arg("version").output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next().unwrap_or("").trim();
    first
        .split_whitespace()
        .last()
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

/// Makes sure an adb server is reachable on 127.0.0.1, starting one with the
/// given binary if needed.
pub async fn ensure_server(adb: &Path) -> Result<()> {
    if protocol::server_version().await.is_ok() {
        return Ok(());
    }
    let output = tokio::time::timeout(
        Duration::from_secs(20),
        command(adb).arg("start-server").output(),
    )
    .await
    .map_err(|_| AdbError::Timeout("adb start-server".to_string()))??;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Err(AdbError::Adb(if !stderr.is_empty() {
            stderr
        } else {
            stdout
        }));
    }
    // Give the server a moment to accept connections, then verify.
    for _ in 0..20 {
        if protocol::server_version().await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(AdbError::Adb("adb server did not come up".to_string()))
}

pub async fn kill_server(adb: &Path) -> Result<()> {
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        command(adb).arg("kill-server").output(),
    )
    .await
    .map_err(|_| AdbError::Timeout("adb kill-server".to_string()))??;
    if output.status.success() {
        Ok(())
    } else {
        Err(AdbError::Adb(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    }
}
