//! Local HTTP + WebSocket daemon that powers both the embedded PWA and the desktop app.

use crate::adb::{self, AdbManager};
use crate::error::{AdbError, Result as AdbResult};
use crate::protocol::{self, CommandOutput, Device};
use crate::saved;
use axum::{
    extract::{
        multipart::Multipart,
        ws::{Message, WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, Path as AxPath, Query, Request, State,
    },
    http::{header, HeaderValue, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use include_dir::{include_dir, Dir};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, RwLock};

static UI_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../ui");

#[derive(Clone, Debug, Serialize, Default)]
pub struct AdbStatus {
    pub ready: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub server: bool,
    pub downloading: bool,
    pub error: Option<String>,
}

pub struct AppState {
    pub adb: AdbManager,
    pub devices: RwLock<Vec<Device>>,
    pub adb_status: RwLock<AdbStatus>,
    pub events: broadcast::Sender<String>,
    pub token: Option<String>,
    allowed_hosts: Vec<String>,
    allow_any_host: bool,
    setup_lock: tokio::sync::Mutex<()>,
    job_seq: AtomicU64,
}

impl AppState {
    pub fn emit(&self, value: Value) {
        let _ = self.events.send(value.to_string());
    }

    async fn set_adb_status(&self, status: AdbStatus) {
        *self.adb_status.write().await = status.clone();
        self.emit(json!({"type": "adb", "adb": status}));
    }

    async fn snapshot(&self) -> Value {
        json!({
            "devices": self.devices.read().await.clone(),
            "adb": self.adb_status.read().await.clone(),
            "saved": saved::load().unwrap_or_default(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub port: u16,
    pub token: Option<String>,
    pub open_browser: bool,
    pub adb_path: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            bind: "127.0.0.1".to_string(),
            port: 8787,
            token: None,
            open_browser: false,
            adb_path: None,
        }
    }
}

impl Config {
    pub fn ephemeral() -> Self {
        Config {
            port: 0,
            ..Config::default()
        }
    }
}

pub struct Running {
    pub addr: SocketAddr,
    pub token: Option<String>,
    pub state: Arc<AppState>,
}

pub fn build_state(config: &Config) -> Arc<AppState> {
    let (events, _) = broadcast::channel(512);
    let bind = config.bind.trim().trim_matches(['[', ']']);
    // Wildcard binds accept any Host header; explicit binds only answer to their
    // own address, loopback names, and never to arbitrary DNS-rebinding hosts.
    let allow_any_host = matches!(bind, "0.0.0.0" | "::");
    let mut allowed_hosts = vec![
        "127.0.0.1".to_string(),
        "localhost".to_string(),
        "::1".to_string(),
    ];
    if !allow_any_host && !bind.is_empty() && !allowed_hosts.iter().any(|h| h == bind) {
        allowed_hosts.push(bind.to_string());
    }
    Arc::new(AppState {
        adb: AdbManager::new(config.adb_path.clone()),
        devices: RwLock::new(Vec::new()),
        adb_status: RwLock::new(AdbStatus::default()),
        events,
        token: config.token.clone(),
        allowed_hosts,
        allow_any_host,
        setup_lock: tokio::sync::Mutex::new(()),
        job_seq: AtomicU64::new(1),
    })
}

/// Private per-user staging directory for uploads (not the shared temp dir).
pub fn uploads_dir() -> std::path::PathBuf {
    crate::adb::app_data_dir().join("uploads")
}

async fn ensure_uploads_dir() -> std::io::Result<std::path::PathBuf> {
    let dir = uploads_dir();
    tokio::fs::create_dir_all(&dir).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).await;
    }
    Ok(dir)
}

/// Removes stale upload files left behind by interrupted installs.
pub fn cleanup_uploads() {
    let dir = uploads_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let cutoff = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .saturating_sub(24 * 3600);
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() < cutoff)
            .unwrap_or(false);
        if old {
            let _ = std::fs::remove_file(path);
        }
    }
}

// ---------------------------------------------------------------------------
// ADB readiness + device tracking
// ---------------------------------------------------------------------------

async fn ensure_ready(state: &Arc<AppState>) -> AdbResult<PathBuf> {
    {
        let st = state.adb_status.read().await.clone();
        if st.ready && st.server {
            if let Some(path) = st.path.as_deref() {
                if FsPath::new(path).is_file() && protocol::server_version().await.is_ok() {
                    return Ok(PathBuf::from(path));
                }
            }
        }
    }
    let _guard = state.setup_lock.lock().await;
    if let Some(path) = state.adb.locate() {
        let version = adb::adb_version(&path).await;
        match adb::ensure_server(&path).await {
            Ok(()) => {
                state
                    .set_adb_status(AdbStatus {
                        ready: true,
                        path: Some(path.display().to_string()),
                        version,
                        server: true,
                        downloading: false,
                        error: None,
                    })
                    .await;
                return Ok(path);
            }
            Err(e) => {
                state
                    .set_adb_status(AdbStatus {
                        ready: true,
                        path: Some(path.display().to_string()),
                        version,
                        server: false,
                        downloading: false,
                        error: Some(e.to_string()),
                    })
                    .await;
                return Err(e);
            }
        }
    }

    // No adb anywhere: fetch Google's platform-tools into the app data dir.
    let previous_status = state.adb_status.read().await.clone();
    state
        .set_adb_status(AdbStatus {
            downloading: true,
            ..previous_status
        })
        .await;
    match state.adb.download_platform_tools().await {
        Ok(path) => {
            let version = adb::adb_version(&path).await;
            match adb::ensure_server(&path).await {
                Ok(()) => {
                    state
                        .set_adb_status(AdbStatus {
                            ready: true,
                            path: Some(path.display().to_string()),
                            version,
                            server: true,
                            downloading: false,
                            error: None,
                        })
                        .await;
                    Ok(path)
                }
                Err(e) => {
                    state
                        .set_adb_status(AdbStatus {
                            ready: true,
                            path: Some(path.display().to_string()),
                            version,
                            server: false,
                            downloading: false,
                            error: Some(e.to_string()),
                        })
                        .await;
                    Err(e)
                }
            }
        }
        Err(e) => {
            state
                .set_adb_status(AdbStatus {
                    ready: false,
                    path: None,
                    version: None,
                    server: false,
                    downloading: false,
                    error: Some(e.to_string()),
                })
                .await;
            Err(e)
        }
    }
}

pub fn spawn_monitor(state: Arc<AppState>) {
    tokio::spawn(async move {
        loop {
            if ensure_ready(&state).await.is_ok() {
                let state2 = state.clone();
                let result = protocol::track_devices(move |devices| {
                    let state2 = state2.clone();
                    tokio::spawn(async move {
                        *state2.devices.write().await = devices.clone();
                        state2.emit(json!({"type": "devices", "devices": devices}));
                    });
                })
                .await;
                if let Err(e) = result {
                    let mut st = state.adb_status.read().await.clone();
                    st.server = false;
                    st.error = Some(e.to_string());
                    state.set_adb_status(st).await;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

// ---------------------------------------------------------------------------
// HTTP API
// ---------------------------------------------------------------------------

fn ok_json(value: Value) -> Response {
    Json(value).into_response()
}

fn err_json(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({"ok": false, "error": message.into()}))).into_response()
}

fn adb_err(e: AdbError) -> Response {
    let status = match &e {
        AdbError::MissingAdb(_) => StatusCode::SERVICE_UNAVAILABLE,
        AdbError::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::BAD_GATEWAY,
    };
    err_json(status, e.to_string())
}

async fn api_status(State(state): State<Arc<AppState>>) -> Response {
    ok_json(state.snapshot().await)
}

async fn api_adb_setup(State(state): State<Arc<AppState>>) -> Response {
    match ensure_ready(&state).await {
        Ok(_) => ok_json(json!({"ok": true, "adb": state.adb_status.read().await.clone()})),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn api_server_restart(State(state): State<Arc<AppState>>) -> Response {
    let path = match ensure_ready(&state).await {
        Ok(p) => p,
        Err(e) => return err_json(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let _ = adb::kill_server(&path).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    match adb::ensure_server(&path).await {
        Ok(()) => {
            let mut st = state.adb_status.read().await.clone();
            st.server = true;
            st.error = None;
            state.set_adb_status(st).await;
            ok_json(json!({"ok": true}))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

#[derive(Deserialize)]
struct AdbPathRequest {
    path: Option<String>,
}

async fn api_set_adb_path(
    State(state): State<Arc<AppState>>,
    Json(body): Json<AdbPathRequest>,
) -> Response {
    let path = body
        .path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    if let Some(p) = &path {
        if !p.is_file() {
            return err_json(
                StatusCode::BAD_REQUEST,
                format!("{} is not a file", p.display()),
            );
        }
    }
    state.adb.set_override(path);
    state
        .set_adb_status(AdbStatus {
            downloading: false,
            ..AdbStatus::default()
        })
        .await;
    match ensure_ready(&state).await {
        Ok(_) => ok_json(json!({"ok": true, "adb": state.adb_status.read().await.clone()})),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn api_devices(State(state): State<Arc<AppState>>) -> Response {
    match protocol::list_devices().await {
        Ok(devices) => {
            *state.devices.write().await = devices.clone();
            ok_json(json!({"ok": true, "devices": devices}))
        }
        Err(e) => adb_err(e),
    }
}

#[derive(Deserialize)]
struct AddrRequest {
    addr: String,
}

fn clean_addr(addr: &str) -> String {
    let a = addr.trim();
    if a.is_empty() || a.contains(char::is_whitespace) {
        return String::new();
    }
    if a.contains(':') {
        a.to_string()
    } else {
        format!("{a}:5555")
    }
}

async fn api_connect(Json(body): Json<AddrRequest>) -> Response {
    let addr = clean_addr(&body.addr);
    if addr.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "enter a host[:port] address");
    }
    match protocol::connect_network(&addr).await {
        Ok(message) => {
            let ok = message.starts_with("connected") || message.starts_with("already");
            ok_json(json!({"ok": ok, "message": message}))
        }
        Err(e) => adb_err(e),
    }
}

async fn api_disconnect(Json(body): Json<AddrRequest>) -> Response {
    let addr = clean_addr(&body.addr);
    if addr.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "enter a host[:port] address");
    }
    match protocol::disconnect_network(&addr).await {
        Ok(message) => ok_json(json!({"ok": true, "message": message})),
        Err(e) => adb_err(e),
    }
}

#[derive(Deserialize)]
struct PairRequest {
    addr: String,
    code: String,
}

async fn api_pair(Json(body): Json<PairRequest>) -> Response {
    let addr = clean_addr(&body.addr);
    let code = body.code.trim().to_string();
    if addr.is_empty() || code.is_empty() {
        return err_json(
            StatusCode::BAD_REQUEST,
            "pairing needs host:port and the code",
        );
    }
    match protocol::pair_network(&addr, &code).await {
        Ok(message) => {
            let ok = message.starts_with("Successfully paired");
            ok_json(json!({"ok": ok, "message": message}))
        }
        Err(e) => adb_err(e),
    }
}

#[derive(Deserialize)]
struct DiscoverQuery {
    timeout: Option<u64>,
}

/// mDNS discovery of wireless-debugging endpoints on the local network.
async fn api_discover(Query(q): Query<DiscoverQuery>) -> Response {
    match crate::discover::discover(q.timeout.unwrap_or(2500)).await {
        Ok(found) => ok_json(json!({"ok": true, "devices": found})),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn api_saved_list() -> Response {
    match saved::load() {
        Ok(list) => ok_json(json!({"ok": true, "saved": list})),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
struct SavedRequest {
    #[serde(default)]
    name: String,
    address: String,
}

async fn api_saved_add(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SavedRequest>,
) -> Response {
    match saved::add(&body.name, &body.address) {
        Ok(list) => {
            state.emit(json!({"type": "saved", "saved": list}));
            ok_json(json!({"ok": true, "saved": list}))
        }
        Err(e) => err_json(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

async fn api_saved_remove(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SavedRequest>,
) -> Response {
    match saved::remove(&body.address) {
        Ok(list) => {
            state.emit(json!({"type": "saved", "saved": list}));
            ok_json(json!({"ok": true, "saved": list}))
        }
        Err(e) => err_json(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

fn valid_serial(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() < 200
        && serial
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:[]%@".contains(c))
}

fn valid_package(pkg: &str) -> bool {
    !pkg.is_empty()
        && pkg.len() < 255
        && pkg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

async fn api_overview(AxPath(serial): AxPath<String>) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let cmd = "getprop ro.product.manufacturer; getprop ro.product.model; getprop ro.build.version.release; getprop ro.build.version.sdk; getprop ro.product.device; getprop ro.build.display.id; getprop ro.build.version.security_patch";
    match protocol::run_command(&serial, cmd).await {
        Ok(out) => {
            let lines: Vec<String> = out.stdout.lines().map(|l| l.trim().to_string()).collect();
            let get = |i: usize| lines.get(i).cloned().filter(|s| !s.is_empty());
            ok_json(json!({
                "ok": true,
                "manufacturer": get(0),
                "model": get(1),
                "android": get(2),
                "sdk": get(3),
                "codename": get(4),
                "build": get(5),
                "security_patch": get(6),
            }))
        }
        Err(e) => adb_err(e),
    }
}

#[derive(Deserialize)]
struct PackagesQuery {
    #[serde(default)]
    kind: String,
}

#[derive(Serialize)]
struct PackageInfo {
    package: String,
    apk_path: Option<String>,
}

async fn api_packages(AxPath(serial): AxPath<String>, Query(q): Query<PackagesQuery>) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let flag = match q.kind.as_str() {
        "user" => "-3",
        "system" => "-s",
        _ => "",
    };
    let cmd = if flag.is_empty() {
        "pm list packages -f".to_string()
    } else {
        format!("pm list packages -f {flag}")
    };
    match protocol::run_command(&serial, &cmd).await {
        Ok(out) => {
            let mut packages: Vec<PackageInfo> = out
                .stdout
                .lines()
                .filter_map(|line| {
                    let line = line.trim().strip_prefix("package:")?;
                    let (path, package) = match line.rsplit_once('=') {
                        Some((p, n)) => (Some(p.to_string()), n.to_string()),
                        None => (None, line.to_string()),
                    };
                    if package.is_empty() {
                        return None;
                    }
                    Some(PackageInfo {
                        package,
                        apk_path: path,
                    })
                })
                .collect();
            packages.sort_by(|a, b| a.package.cmp(&b.package));
            ok_json(json!({"ok": true, "packages": packages}))
        }
        Err(e) => adb_err(e),
    }
}

#[derive(Deserialize)]
struct UninstallRequest {
    package: String,
    #[serde(default)]
    user0: bool,
    #[serde(default)]
    keep_data: bool,
}

async fn api_uninstall(
    AxPath(serial): AxPath<String>,
    Json(body): Json<UninstallRequest>,
) -> Response {
    if !valid_serial(&serial) || !valid_package(&body.package) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial or package");
    }
    let mut cmd = String::from("pm uninstall");
    if body.user0 {
        cmd.push_str(" --user 0");
    }
    if body.keep_data {
        cmd.push_str(" -k");
    }
    cmd.push_str(&format!(" \"{}\"", body.package));
    match protocol::run_command(&serial, &cmd).await {
        Ok(out) => {
            let text = format!("{}{}", out.stdout, out.stderr);
            let trimmed = text.trim();
            let ok = trimmed.contains("Success") && !trimmed.contains("Failure");
            let message = last_meaningful_line(trimmed)
                .unwrap_or_else(|| format!("pm exited with {}", out.exit));
            ok_json(json!({"ok": ok, "message": message}))
        }
        Err(e) => adb_err(e),
    }
}

fn last_meaningful_line(text: &str) -> Option<String> {
    text.lines()
        .map(|l| l.trim())
        .rfind(|l| !l.is_empty())
        .map(|l| l.chars().take(400).collect())
}

fn pm_install_result(out: &CommandOutput) -> std::result::Result<String, String> {
    let combined = format!("{}\n{}", out.stdout, out.stderr);
    let trimmed = combined.trim();
    let success = trimmed.lines().any(|l| l.trim() == "Success");
    if success {
        Ok("Success".to_string())
    } else {
        Err(last_meaningful_line(trimmed)
            .unwrap_or_else(|| format!("pm install exited with {}", out.exit)))
    }
}

#[derive(Deserialize, Default, Clone)]
struct InstallOptions {
    #[serde(default = "default_true")]
    reinstall: bool,
    #[serde(default)]
    downgrade: bool,
    #[serde(default)]
    grant: bool,
}

fn default_true() -> bool {
    true
}

async fn api_install(
    State(state): State<Arc<AppState>>,
    AxPath(serial): AxPath<String>,
    mut multipart: Multipart,
) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let job_id = format!(
        "{:x}{:x}",
        state.job_seq.fetch_add(1, Ordering::Relaxed),
        nanos
    );
    let tmp_dir = match ensure_uploads_dir().await {
        Ok(d) => d,
        Err(e) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let tmp_path = tmp_dir.join(format!("{job_id}.apk"));

    let mut options = InstallOptions {
        reinstall: true,
        ..InstallOptions::default()
    };
    let mut upload_path: Option<PathBuf> = None;
    let mut file_size: u64 = 0;

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => return err_json(StatusCode::BAD_REQUEST, format!("upload error: {e}")),
        };
        let name = field.name().unwrap_or("").to_string();
        if name == "options" {
            if let Ok(text) = field.text().await {
                if let Ok(parsed) = serde_json::from_str::<InstallOptions>(&text) {
                    options = parsed;
                }
            }
        } else if name == "file" {
            let mut field = field;
            let mut file = match tokio::fs::File::create(&tmp_path).await {
                Ok(f) => f,
                Err(e) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            };
            loop {
                match field.chunk().await {
                    Ok(Some(chunk)) => {
                        file_size += chunk.len() as u64;
                        if let Err(e) = file.write_all(&chunk).await {
                            return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        return err_json(StatusCode::BAD_REQUEST, format!("upload error: {e}"))
                    }
                }
            }
            let _ = file.flush().await;
            upload_path = Some(tmp_path.clone());
        }
    }

    let Some(path) = upload_path else {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return err_json(StatusCode::BAD_REQUEST, "no APK file in the upload");
    };
    if file_size == 0 {
        let _ = tokio::fs::remove_file(&path).await;
        return err_json(StatusCode::BAD_REQUEST, "the APK file is empty");
    }

    let state2 = state.clone();
    let serial2 = serial.clone();
    let job2 = job_id.clone();
    tokio::spawn(async move {
        let result = run_install_task(&state2, &job2, &serial2, &path, file_size, &options).await;
        let _ = tokio::fs::remove_file(&path).await;
        match result {
            Ok(message) => state2.emit(json!({
                "type": "job", "id": job2, "serial": serial2, "stage": "done",
                "ok": true, "message": message, "sent": file_size, "total": file_size,
            })),
            Err(message) => state2.emit(json!({
                "type": "job", "id": job2, "serial": serial2, "stage": "done",
                "ok": false, "message": message, "sent": file_size, "total": file_size,
            })),
        }
    });

    ok_json(json!({"ok": true, "job": job_id, "size": file_size}))
}

async fn run_install_task(
    state: &Arc<AppState>,
    job_id: &str,
    serial: &str,
    local: &FsPath,
    total: u64,
    options: &InstallOptions,
) -> std::result::Result<String, String> {
    let remote = format!("/data/local/tmp/adb-manager-{job_id}.apk");
    state.emit(json!({
        "type": "job", "id": job_id, "serial": serial, "stage": "push",
        "sent": 0, "total": total,
    }));
    let push = protocol::push_file(serial, local, &remote, 0o644, |sent, total| {
        state.emit(json!({
            "type": "job", "id": job_id, "serial": serial, "stage": "push",
            "sent": sent, "total": total,
        }));
    })
    .await;
    if let Err(e) = push {
        let _ = protocol::run_command(serial, &format!("rm -f \"{remote}\"")).await;
        return Err(format!("pushing APK to device failed: {e}"));
    }

    state.emit(json!({
        "type": "job", "id": job_id, "serial": serial, "stage": "install",
        "sent": total, "total": total,
    }));
    let mut cmd = String::from("pm install");
    if options.reinstall {
        cmd.push_str(" -r");
    }
    if options.downgrade {
        cmd.push_str(" -d");
    }
    if options.grant {
        cmd.push_str(" -g");
    }
    cmd.push_str(&format!(" \"{remote}\""));
    let install = protocol::run_command(serial, &cmd).await;
    let _ = protocol::run_command(serial, &format!("rm -f \"{remote}\"")).await;
    match install {
        Ok(out) => pm_install_result(&out),
        Err(e) => Err(format!("pm install failed to run: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Overview stats, screenshots, device control
// ---------------------------------------------------------------------------

fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn valid_remote_path(path: &str) -> bool {
    let p = path.trim();
    !p.is_empty()
        && p.starts_with('/')
        && p.len() < 1024
        && !p.contains('\0')
        && !p.contains('\n')
        && !p.contains('\r')
}

async fn api_stats(AxPath(serial): AxPath<String>) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let cmd = "echo @@BAT; dumpsys battery; echo @@DF; df /data 2>/dev/null; echo @@MEM; cat /proc/meminfo 2>/dev/null; echo @@IP; ip -f inet addr show wlan0 2>/dev/null; ip route 2>/dev/null; echo @@UP; cat /proc/uptime 2>/dev/null";
    let out = match protocol::run_command(&serial, cmd).await {
        Ok(o) => o,
        Err(e) => return adb_err(e),
    };
    let mut sections: BTreeMap<&str, String> = BTreeMap::new();
    let mut current = "";
    for line in out.stdout.lines() {
        if let Some(marker) = line.trim().strip_prefix("@@") {
            current = match marker {
                "BAT" => "bat",
                "DF" => "df",
                "MEM" => "mem",
                "IP" => "ip",
                "UP" => "up",
                _ => "",
            };
            sections.entry(current).or_default();
            continue;
        }
        if !current.is_empty() {
            sections.entry(current).or_default().push_str(line);
            sections.get_mut(current).unwrap().push('\n');
        }
    }

    // Battery
    let bat = sections.get("bat").cloned().unwrap_or_default();
    let field = |key: &str| -> Option<String> {
        bat.lines()
            .find_map(|l| l.trim().strip_prefix(key))
            .map(|v| v.trim().to_string())
    };
    let level = field("level:").and_then(|v| v.parse::<i64>().ok());
    let status = field("status:").and_then(|v| v.parse::<i64>().ok());
    let temperature = field("temperature:")
        .and_then(|v| v.parse::<f64>().ok())
        .map(|t| (t / 10.0 * 10.0).round() / 10.0);
    let powered = ["AC powered:", "USB powered:", "Wireless powered:"]
        .iter()
        .any(|k| field(k).as_deref() == Some("true"));
    let charging = powered || matches!(status, Some(2) | Some(5));

    // Storage (/data): Filesystem 1K-blocks Used Available Use% Mounted
    let mut storage = serde_json::Value::Null;
    if let Some(df) = sections.get("df") {
        for line in df.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 6 && cols.last() == Some(&"/data") {
                let parse = |i: usize| cols.get(i).and_then(|v| v.parse::<u64>().ok());
                if let (Some(total), Some(used), Some(avail)) = (parse(1), parse(2), parse(3)) {
                    storage = json!({
                        "total": total * 1024,
                        "used": used * 1024,
                        "free": avail * 1024,
                    });
                }
                break;
            }
        }
    }

    // Memory
    let mem_text = sections.get("mem").cloned().unwrap_or_default();
    let kb = |key: &str| -> Option<u64> {
        mem_text.lines().find_map(|l| {
            let rest = l.strip_prefix(key)?;
            rest.split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
        })
    };
    let mut memory = serde_json::Value::Null;
    if let Some(total) = kb("MemTotal:") {
        let available = kb("MemAvailable:").or_else(|| kb("MemFree:"));
        memory = json!({
            "total": total * 1024,
            "available": available.map(|v| v * 1024),
        });
    }

    // Network
    let ip_text = sections.get("ip").cloned().unwrap_or_default();
    let mut ip = None;
    for line in ip_text.lines() {
        if let Some(rest) = line.trim().strip_prefix("inet ") {
            ip = rest.split('/').next().map(|s| s.to_string());
            break;
        }
    }
    if ip.is_none() {
        for line in ip_text.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if let Some(idx) = cols.iter().position(|c| *c == "src") {
                ip = cols.get(idx + 1).map(|s| s.to_string());
                break;
            }
        }
    }

    let uptime = sections
        .get("up")
        .and_then(|t| t.split_whitespace().next())
        .and_then(|v| v.parse::<f64>().ok());

    ok_json(json!({
        "ok": true,
        "battery": { "level": level, "charging": charging, "temperature": temperature },
        "storage": storage,
        "memory": memory,
        "ip": ip,
        "uptime": uptime,
    }))
}

async fn api_screenshot(AxPath(serial): AxPath<String>) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    match protocol::run_command_bytes(&serial, "screencap -p").await {
        Ok(bytes) if bytes.starts_with(&[0x89, b'P', b'N', b'G']) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Ok(_) => err_json(
            StatusCode::BAD_GATEWAY,
            "device did not return a PNG screenshot",
        ),
        Err(e) => adb_err(e),
    }
}

fn downloads_dir() -> std::path::PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let downloads = home.join("Downloads");
    if downloads.is_dir() {
        downloads
    } else {
        crate::adb::app_data_dir()
    }
}

async fn api_screenshot_save(AxPath(serial): AxPath<String>) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    match protocol::run_command_bytes(&serial, "screencap -p").await {
        Ok(bytes) if bytes.starts_with(&[0x89, b'P', b'N', b'G']) => {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let path = downloads_dir().join(format!("adb-manager-screenshot-{nanos}.png"));
            if let Some(dir) = path.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            match tokio::fs::write(&path, &bytes).await {
                Ok(()) => ok_json(json!({"ok": true, "path": path.display().to_string()})),
                Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        }
        Ok(_) => err_json(
            StatusCode::BAD_GATEWAY,
            "device did not return a PNG screenshot",
        ),
        Err(e) => adb_err(e),
    }
}

#[derive(Deserialize)]
struct ControlRequest {
    action: String,
}

async fn device_ip(serial: &str) -> Option<String> {
    let out = protocol::run_command(serial, "ip route 2>/dev/null")
        .await
        .ok()?;
    for line in out.stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if let Some(idx) = cols.iter().position(|c| *c == "src") {
            if let Some(ip) = cols.get(idx + 1) {
                return Some(ip.to_string());
            }
        }
    }
    None
}

async fn api_control(AxPath(serial): AxPath<String>, Json(body): Json<ControlRequest>) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let action = body.action.as_str();
    match action {
        "reboot" | "recovery" | "bootloader" | "poweroff" => {
            let cmd = match action {
                "reboot" => "reboot",
                "recovery" => "reboot recovery",
                "bootloader" => "reboot bootloader",
                _ => "reboot -p",
            };
            // The transport usually drops as the device reboots; treat that as success.
            let message = match protocol::run_command(&serial, cmd).await {
                Ok(out) if out.exit != 0 => format!("{}{}", out.stdout.trim(), out.stderr.trim()),
                _ => format!("{cmd} sent"),
            };
            ok_json(json!({"ok": true, "message": message}))
        }
        "wake" | "sleep" => {
            let cmd = if action == "wake" {
                "input keyevent KEYCODE_WAKEUP"
            } else {
                "input keyevent KEYCODE_SLEEP"
            };
            match protocol::run_command(&serial, cmd).await {
                Ok(_) => ok_json(json!({"ok": true, "message": format!("{action} sent")})),
                Err(e) => adb_err(e),
            }
        }
        "tcpip" => match protocol::enable_tcpip(&serial, 5555).await {
            Ok(()) => {
                let ip = device_ip(&serial).await;
                let message = match &ip {
                    Some(ip) => format!("Wireless ADB enabled · connect to {ip}:5555"),
                    None => "Wireless ADB enabled on port 5555 — connect using the device's IP"
                        .to_string(),
                };
                ok_json(json!({"ok": true, "message": message, "ip": ip, "port": 5555}))
            }
            Err(e) => adb_err(e),
        },
        other => err_json(StatusCode::BAD_REQUEST, format!("unknown action: {other}")),
    }
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

#[derive(Serialize)]
struct FileEntry {
    name: String,
    dir: bool,
    size: Option<u64>,
}

async fn api_files_list(AxPath(serial): AxPath<String>, Query(q): Query<PathQuery>) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let path = q.path.unwrap_or_else(|| "/sdcard".to_string());
    if !valid_remote_path(&path) {
        return err_json(StatusCode::BAD_REQUEST, "invalid path");
    }
    let quoted = sh_quote(path.trim());
    let cmd = format!(
        "cd {quoted} 2>/dev/null || {{ echo __ADB_ERR__; exit 1; }}; echo __ADB_OK__; for f in *; do [ -e \"$f\" ] || continue; if [ -d \"$f\" ]; then printf 'd\\t0\\t%s\\n' \"$f\"; else s=$(stat -c%s \"$f\" 2>/dev/null); printf 'f\\t%s\\t%s\\n' \"${{s:-0}}\" \"$f\"; fi; done"
    );
    let out = match protocol::run_command(&serial, &cmd).await {
        Ok(o) => o,
        Err(e) => return adb_err(e),
    };
    if !out.stdout.contains("__ADB_OK__") {
        let msg = out.stderr.trim();
        return err_json(
            StatusCode::NOT_FOUND,
            if msg.is_empty() {
                format!("cannot open {path}")
            } else {
                msg.to_string()
            },
        );
    }
    let mut entries = Vec::new();
    let mut in_list = false;
    for line in out.stdout.lines() {
        let line = line.trim_end_matches('\r');
        if !in_list {
            if line == "__ADB_OK__" {
                in_list = true;
            }
            continue;
        }
        let mut parts = line.splitn(3, '\t');
        let Some(kind) = parts.next() else { continue };
        let size = parts.next().and_then(|s| s.parse::<u64>().ok());
        let Some(name) = parts.next() else { continue };
        if name.is_empty() || name == "__ADB_ERR__" {
            continue;
        }
        entries.push(FileEntry {
            name: name.to_string(),
            dir: kind == "d",
            size: size.filter(|_| kind != "d"),
        });
    }
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    ok_json(json!({"ok": true, "path": path, "entries": entries}))
}

async fn api_files_download(
    AxPath(serial): AxPath<String>,
    Query(q): Query<PathQuery>,
) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let Some(path) = q.path.filter(|p| valid_remote_path(p)) else {
        return err_json(StatusCode::BAD_REQUEST, "invalid path");
    };
    match protocol::pull_file_bytes(&serial, &path).await {
        Ok(bytes) => {
            let name = path.rsplit('/').next().unwrap_or("file").to_string();
            let safe: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || "._- ()".contains(*c))
                .collect();
            let disposition = format!(
                "attachment; filename=\"{}\"",
                if safe.is_empty() { "file".into() } else { safe }
            );
            (
                [
                    (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                    (header::CONTENT_DISPOSITION, disposition),
                    (header::CACHE_CONTROL, "no-store".to_string()),
                ],
                bytes,
            )
                .into_response()
        }
        Err(e) => adb_err(e),
    }
}

async fn api_files_upload(AxPath(serial): AxPath<String>, mut multipart: Multipart) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let tmp_dir = match ensure_uploads_dir().await {
        Ok(d) => d,
        Err(e) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = tmp_dir.join(format!("upload-{nanos}.bin"));
    let mut dir = "/sdcard".to_string();
    let mut filename: Option<String> = None;
    let mut size = 0u64;

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => return err_json(StatusCode::BAD_REQUEST, format!("upload error: {e}")),
        };
        match field.name().unwrap_or("") {
            "path" => {
                if let Ok(text) = field.text().await {
                    if valid_remote_path(&text) {
                        dir = text.trim().to_string();
                    }
                }
            }
            "file" => {
                let original = field.file_name().unwrap_or("file").to_string();
                let base: String = original
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("file")
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect();
                if base.is_empty() || base == "." || base == ".." {
                    return err_json(StatusCode::BAD_REQUEST, "invalid file name");
                }
                filename = Some(base);
                let mut field = field;
                let mut file = match tokio::fs::File::create(&tmp_path).await {
                    Ok(f) => f,
                    Err(e) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
                };
                loop {
                    match field.chunk().await {
                        Ok(Some(chunk)) => {
                            size += chunk.len() as u64;
                            if let Err(e) = file.write_all(&chunk).await {
                                return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            return err_json(StatusCode::BAD_REQUEST, format!("upload error: {e}"))
                        }
                    }
                }
                let _ = file.flush().await;
            }
            _ => {}
        }
    }

    let Some(name) = filename else {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return err_json(StatusCode::BAD_REQUEST, "no file in the upload");
    };
    let remote = format!("{}/{}", dir.trim_end_matches('/'), name);
    let result = protocol::push_file(&serial, &tmp_path, &remote, 0o644, |_, _| {}).await;
    let _ = tokio::fs::remove_file(&tmp_path).await;
    match result {
        Ok(()) => ok_json(json!({"ok": true, "path": remote, "size": size})),
        Err(e) => adb_err(e),
    }
}

#[derive(Deserialize)]
struct PathRequest {
    path: String,
}

fn safe_delete_path(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_end_matches('/');
    if !valid_remote_path(trimmed) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in trimmed.split('/').skip(1) {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        parts.push(part);
    }
    // Only paths inside a top-level folder may be deleted.
    if parts.len() < 2 {
        return None;
    }
    let normalized = format!("/{}", parts.join("/"));
    const PROTECTED: [&str; 8] = [
        "/system", "/vendor", "/data", "/proc", "/sys", "/dev", "/sdcard", "/storage",
    ];
    if PROTECTED.contains(&normalized.as_str()) {
        return None;
    }
    Some(normalized)
}

async fn api_files_delete(
    AxPath(serial): AxPath<String>,
    Json(body): Json<PathRequest>,
) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let Some(path) = safe_delete_path(&body.path) else {
        return err_json(StatusCode::BAD_REQUEST, "refusing to delete this path");
    };
    let cmd = format!("rm -rf {}", sh_quote(&path));
    match protocol::run_command(&serial, &cmd).await {
        Ok(out) if out.exit == 0 => ok_json(json!({"ok": true})),
        Ok(out) => err_json(
            StatusCode::BAD_GATEWAY,
            if out.stderr.trim().is_empty() {
                "delete failed".into()
            } else {
                out.stderr.trim().to_string()
            },
        ),
        Err(e) => adb_err(e),
    }
}

async fn api_files_mkdir(
    AxPath(serial): AxPath<String>,
    Json(body): Json<PathRequest>,
) -> Response {
    if !valid_serial(&serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    let path = body.path.trim();
    if !valid_remote_path(path) {
        return err_json(StatusCode::BAD_REQUEST, "invalid path");
    }
    let cmd = format!("mkdir -p {}", sh_quote(path));
    match protocol::run_command(&serial, &cmd).await {
        Ok(out) if out.exit == 0 => ok_json(json!({"ok": true, "path": path})),
        Ok(out) => err_json(
            StatusCode::BAD_GATEWAY,
            if out.stderr.trim().is_empty() {
                "mkdir failed".into()
            } else {
                out.stderr.trim().to_string()
            },
        ),
        Err(e) => adb_err(e),
    }
}

// ---------------------------------------------------------------------------
// App actions (stop, clear data, info)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct AppRequest {
    package: String,
}

#[derive(Deserialize)]
struct AppInfoQuery {
    package: String,
}

async fn api_app_stop(AxPath(serial): AxPath<String>, Json(body): Json<AppRequest>) -> Response {
    if !valid_serial(&serial) || !valid_package(&body.package) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial or package");
    }
    let cmd = format!("am force-stop {}", sh_quote(&body.package));
    match protocol::run_command(&serial, &cmd).await {
        Ok(_) => ok_json(json!({"ok": true, "message": format!("{} stopped", body.package)})),
        Err(e) => adb_err(e),
    }
}

async fn api_app_clear(AxPath(serial): AxPath<String>, Json(body): Json<AppRequest>) -> Response {
    if !valid_serial(&serial) || !valid_package(&body.package) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial or package");
    }
    let cmd = format!("pm clear {}", sh_quote(&body.package));
    match protocol::run_command(&serial, &cmd).await {
        Ok(out) => {
            let text = format!("{}{}", out.stdout, out.stderr);
            let ok = text.contains("Success");
            let message =
                last_meaningful_line(text.trim()).unwrap_or_else(|| "pm clear failed".into());
            ok_json(json!({"ok": ok, "message": message}))
        }
        Err(e) => adb_err(e),
    }
}

async fn api_app_info(AxPath(serial): AxPath<String>, Query(q): Query<AppInfoQuery>) -> Response {
    if !valid_serial(&serial) || !valid_package(&q.package) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial or package");
    }
    let cmd = format!("dumpsys package {}", sh_quote(&q.package));
    let out = match protocol::run_command(&serial, &cmd).await {
        Ok(o) => o,
        Err(e) => return adb_err(e),
    };
    let text = out.stdout;
    let find = |key: &str| -> Option<String> {
        text.lines().find_map(|line| {
            let t = line.trim();
            let rest = t.strip_prefix(key)?;
            let v = rest.trim().trim_end_matches(',');
            (!v.is_empty()).then(|| v.to_string())
        })
    };
    let find_token = |key: &str| -> Option<String> {
        text.lines().find_map(|line| {
            line.split_whitespace().find_map(|tok| {
                tok.strip_prefix(key)
                    .map(|v| v.trim_end_matches(',').to_string())
                    .filter(|v| !v.is_empty())
            })
        })
    };
    let version_name = find("versionName=");
    let version_code = find_token("versionCode=");
    if version_name.is_none() && version_code.is_none() {
        return err_json(
            StatusCode::NOT_FOUND,
            format!("{} was not found on the device", q.package),
        );
    }
    ok_json(json!({
        "ok": true,
        "package": q.package,
        "version_name": version_name,
        "version_code": version_code,
        "target_sdk": find_token("targetSdk="),
        "min_sdk": find_token("minSdk="),
        "first_install": find("firstInstallTime="),
        "last_update": find("lastUpdateTime="),
        "data_dir": find("dataDir="),
        "code_path": find("codePath="),
    }))
}

// ---------------------------------------------------------------------------
// WebSockets
// ---------------------------------------------------------------------------

async fn ws_events(State(state): State<Arc<AppState>>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| handle_events(state, socket))
}

async fn handle_events(state: Arc<AppState>, socket: WebSocket) {
    let (mut tx, mut rx) = socket.split();
    let mut events = state.events.subscribe();
    let snapshot = {
        let snap = state.snapshot().await;
        json!({"type": "snapshot", "devices": snap["devices"], "adb": snap["adb"]})
    };
    if tx
        .send(Message::Text(snapshot.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    loop {
        tokio::select! {
            ev = events.recv() => {
                match ev {
                    Ok(text) => {
                        if tx.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = rx.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct ShellQuery {
    serial: String,
    pty: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
    term: Option<String>,
}

async fn ws_shell(Query(q): Query<ShellQuery>, ws: WebSocketUpgrade) -> Response {
    if !valid_serial(&q.serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    ws.max_message_size(16 * 1024 * 1024)
        .on_upgrade(move |socket| shell_bridge(socket, q))
}

async fn shell_bridge(socket: WebSocket, q: ShellQuery) {
    let term = q.term.unwrap_or_else(|| "xterm-256color".to_string());
    let pty = !matches!(q.pty.as_deref(), Some("0") | Some("false") | Some("no"));
    let session = match protocol::ShellSession::open(&q.serial, pty, &term).await {
        Ok(s) => s,
        Err(e) => {
            let mut socket = socket;
            let _ = socket
                .send(Message::Text(
                    json!({"t": "error", "message": e.to_string()})
                        .to_string()
                        .into(),
                ))
                .await;
            let _ = socket.close().await;
            return;
        }
    };
    let v2 = session.v2;
    let pty_actual = session.pty;
    let (mut device_rd, mut device_wr) = session.split();
    let (mut ws_tx, mut ws_rx) = socket.split();

    let ready = json!({"t": "ready", "v2": v2, "pty": pty_actual});
    if ws_tx
        .send(Message::Text(ready.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    if pty_actual {
        if let (Some(rows), Some(cols)) = (q.rows, q.cols) {
            let _ = device_wr.resize(rows, cols).await;
        }
    }

    let mut to_client = tokio::spawn(async move {
        loop {
            match device_rd.next().await {
                Ok(protocol::ShellEvent::Stdout(data)) => {
                    if !data.is_empty() && ws_tx.send(Message::Binary(data.into())).await.is_err() {
                        break;
                    }
                }
                Ok(protocol::ShellEvent::Stderr(data)) => {
                    if !data.is_empty() && ws_tx.send(Message::Binary(data.into())).await.is_err() {
                        break;
                    }
                }
                Ok(protocol::ShellEvent::Exit(code)) => {
                    let _ = ws_tx
                        .send(Message::Text(
                            json!({"t": "exit", "code": code}).to_string().into(),
                        ))
                        .await;
                    break;
                }
                Ok(protocol::ShellEvent::Closed) => {
                    let _ = ws_tx
                        .send(Message::Text(
                            json!({"t": "exit", "code": null}).to_string().into(),
                        ))
                        .await;
                    break;
                }
                Err(e) => {
                    let _ = ws_tx
                        .send(Message::Text(
                            json!({"t": "error", "message": e.to_string()})
                                .to_string()
                                .into(),
                        ))
                        .await;
                    break;
                }
            }
        }
        let _ = ws_tx.close().await;
    });

    loop {
        match ws_rx.next().await {
            Some(Ok(Message::Text(text))) => {
                let value: Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                match value["t"].as_str() {
                    Some("in") => {
                        if let Some(data) = value["d"].as_str() {
                            if device_wr.send_stdin(data.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some("resize") => {
                        let rows = value["rows"].as_u64().unwrap_or(24) as u16;
                        let cols = value["cols"].as_u64().unwrap_or(80) as u16;
                        let _ = device_wr.resize(rows, cols).await;
                    }
                    Some("close") => {
                        let _ = device_wr.close_stdin().await;
                    }
                    _ => {}
                }
            }
            Some(Ok(Message::Binary(data))) => {
                if device_wr.send_stdin(&data).await.is_err() {
                    break;
                }
            }
            Some(Ok(Message::Close(_))) | None => break,
            Some(Ok(_)) => {}
            Some(Err(_)) => break,
        }
    }

    drop(device_wr);
    let _ = tokio::time::timeout(Duration::from_millis(1500), &mut to_client).await;
    to_client.abort();
}

#[derive(Deserialize)]
struct LogcatQuery {
    serial: String,
}

async fn ws_logcat(Query(q): Query<LogcatQuery>, ws: WebSocketUpgrade) -> Response {
    if !valid_serial(&q.serial) {
        return err_json(StatusCode::BAD_REQUEST, "bad serial");
    }
    ws.max_message_size(4 * 1024 * 1024)
        .on_upgrade(move |socket| logcat_bridge(socket, q.serial))
}

async fn logcat_bridge(socket: WebSocket, serial: String) {
    use tokio::io::AsyncReadExt;
    let logcat_cmd = "logcat -v time -T 200 2>/dev/null || logcat -v time";
    let mut stream =
        match protocol::open_service(&serial, &format!("shell,v2,raw:{logcat_cmd}")).await {
            Ok(s) => s,
            Err(_) => match protocol::open_service(&serial, &format!("shell:{logcat_cmd}")).await {
                Ok(s) => s,
                Err(e) => {
                    let mut socket = socket;
                    let _ = socket
                        .send(Message::Text(
                            json!({"t": "error", "message": e.to_string()})
                                .to_string()
                                .into(),
                        ))
                        .await;
                    let _ = socket.close().await;
                    return;
                }
            },
        };
    let (mut ws_tx, mut ws_rx) = socket.split();
    // Reader task: device -> websocket
    let mut reader = tokio::spawn(async move {
        loop {
            {
                let mut header = [0u8; 5];
                match stream.read_exact(&mut header).await {
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    Err(_) => break,
                }
                // The first byte of a legacy raw stream is ASCII; detect v2 only if id is small.
                let id = header[0];
                let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
                if id > 5 || len > 8 * 1024 * 1024 {
                    let mut legacy = vec![0u8; 1];
                    legacy[0] = id;
                    legacy.extend_from_slice(&header[1..]);
                    if ws_tx.send(Message::Binary(legacy.into())).await.is_err() {
                        break;
                    }
                    let mut buf = vec![0u8; 16384];
                    loop {
                        match stream.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if ws_tx
                                    .send(Message::Binary(buf[..n].to_vec().into()))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                    break;
                }
                let mut data = vec![0u8; len];
                if len > 0 && stream.read_exact(&mut data).await.is_err() {
                    break;
                }
                match id {
                    1 | 2 => {
                        if !data.is_empty()
                            && ws_tx.send(Message::Binary(data.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    3 => {
                        let _ = ws_tx
                            .send(Message::Text(
                                json!({"t": "exit", "code": data.first().copied().unwrap_or(0)})
                                    .to_string()
                                    .into(),
                            ))
                            .await;
                        break;
                    }
                    _ => {}
                }
            }
        }
        let _ = ws_tx.close().await;
    });

    // Wait for the client to close (or the reader to end).
    loop {
        tokio::select! {
            res = &mut reader => { let _ = res; break; }
            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    reader.abort();
}

// ---------------------------------------------------------------------------
// Static UI + auth
// ---------------------------------------------------------------------------

fn mime_for(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

async fn static_handler(uri: Uri) -> Response {
    let raw = uri.path().trim_start_matches('/');
    let path = if raw.is_empty() { "index.html" } else { raw };
    // Never let traversal escape the embedded tree (paths are matched literally anyway).
    let path = path.trim_start_matches("./");
    let Some(file) = UI_DIR.get_file(path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let cache = if path == "index.html" || path == "sw.js" || path.ends_with(".webmanifest") {
        "no-cache"
    } else {
        "public, max-age=3600"
    };
    (
        [
            (header::CONTENT_TYPE, mime_for(path)),
            (header::CACHE_CONTROL, cache),
        ],
        file.contents(),
    )
        .into_response()
}

fn host_only(host_header: &str) -> String {
    let h = host_header.trim().to_ascii_lowercase();
    if let Some(rest) = h.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_string();
    }
    match h.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name.to_string(),
        _ => h,
    }
}

fn origin_host(origin: &str) -> Option<String> {
    let rest = origin.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split('/').next().unwrap_or("");
    Some(host_only(authority))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn auth_middleware(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    // Guard against DNS rebinding: only answer on hosts we actually serve.
    let host_header = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !state.allow_any_host {
        let host = host_only(&host_header);
        if host.is_empty() || !state.allowed_hosts.iter().any(|h| h == &host) {
            return (
                StatusCode::FORBIDDEN,
                [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                "forbidden host",
            )
                .into_response();
        }
    }
    // Cross-site browser requests must come from the UI's own origin.
    if let Some(origin) = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        let origin_ok = match origin_host(origin) {
            Some(h) if state.allow_any_host => {
                h == host_only(&host_header) || state.allowed_hosts.iter().any(|a| a == &h)
            }
            Some(h) => h == host_only(&host_header),
            None => false,
        };
        if !origin_ok {
            return (
                StatusCode::FORBIDDEN,
                [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                "forbidden origin",
            )
                .into_response();
        }
    }

    // Access token (required when bound beyond loopback, or when configured).
    if let Some(token) = state.token.clone().filter(|t| !t.is_empty()) {
        let mut provided: Option<String> = None;
        if let Some(value) = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        {
            provided = value.strip_prefix("Bearer ").map(|s| s.to_string());
        }
        if provided.is_none() {
            if let Some(query) = req.uri().query() {
                for pair in query.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        if k == "token" {
                            provided = Some(v.to_string());
                        }
                    }
                }
            }
        }
        if provided.is_none() {
            if let Some(cookie) = req
                .headers()
                .get(header::COOKIE)
                .and_then(|v| v.to_str().ok())
            {
                for part in cookie.split(';') {
                    if let Some((k, v)) = part.trim().split_once('=') {
                        if k == "adb_token" {
                            provided = Some(v.to_string());
                        }
                    }
                }
            }
        }
        if !provided
            .as_deref()
            .map(|p| constant_time_eq(p.as_bytes(), token.as_bytes()))
            .unwrap_or(false)
        {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "<h3>ADB Manager</h3><p>Unauthorized. Open the URL printed by the daemon, including its <code>?token=…</code> parameter.</p>",
            )
                .into_response();
        }
    }

    let path = req.uri().path().to_string();
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; connect-src 'self' ws: wss:; font-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    if path.starts_with("/api/") {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if state.token.is_some() {
        if let Some(token) = &state.token {
            if let Ok(cookie) = HeaderValue::from_str(&format!(
                "adb_token={token}; Path=/; HttpOnly; SameSite=Lax"
            )) {
                headers.append(header::SET_COOKIE, cookie);
            }
        }
    }
    response
}

// ---------------------------------------------------------------------------
// Router + entry points
// ---------------------------------------------------------------------------

pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/status", get(api_status))
        .route("/adb/setup", post(api_adb_setup))
        .route("/adb/server/restart", post(api_server_restart))
        .route("/adb/path", post(api_set_adb_path))
        .route("/devices", get(api_devices))
        .route("/devices/connect", post(api_connect))
        .route("/devices/disconnect", post(api_disconnect))
        .route("/devices/pair", post(api_pair))
        .route("/discover", get(api_discover))
        .route("/saved", get(api_saved_list).post(api_saved_add))
        .route("/saved/remove", post(api_saved_remove))
        .route("/devices/{serial}/overview", get(api_overview))
        .route("/devices/{serial}/stats", get(api_stats))
        .route("/devices/{serial}/screenshot", get(api_screenshot))
        .route(
            "/devices/{serial}/screenshot/save",
            post(api_screenshot_save),
        )
        .route("/devices/{serial}/control", post(api_control))
        .route("/devices/{serial}/files", get(api_files_list))
        .route("/devices/{serial}/files/download", get(api_files_download))
        .route(
            "/devices/{serial}/files/upload",
            post(api_files_upload).layer(DefaultBodyLimit::disable()),
        )
        .route("/devices/{serial}/files/delete", post(api_files_delete))
        .route("/devices/{serial}/files/mkdir", post(api_files_mkdir))
        .route("/devices/{serial}/app/stop", post(api_app_stop))
        .route("/devices/{serial}/app/clear", post(api_app_clear))
        .route("/devices/{serial}/app/info", get(api_app_info))
        .route("/devices/{serial}/packages", get(api_packages))
        .route(
            "/devices/{serial}/install",
            post(api_install).layer(DefaultBodyLimit::disable()),
        )
        .route("/devices/{serial}/uninstall", post(api_uninstall));

    // WebSocket routes live at the root so the web UI can reach them same-origin.
    let ws_routes = Router::new()
        .route("/ws", get(ws_events))
        .route("/ws/shell", get(ws_shell))
        .route("/ws/logcat", get(ws_logcat));

    Router::new()
        .merge(ws_routes)
        .nest("/api", api)
        .fallback(static_handler)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .with_state(state)
}

pub async fn serve(listener: tokio::net::TcpListener, state: Arc<AppState>) -> std::io::Result<()> {
    cleanup_uploads();
    spawn_monitor(state.clone());
    let app = router(state);
    axum::serve(listener, app).await
}

/// Binds synchronously and runs the daemon on a background thread with its own
/// runtime. Used by the desktop app to get a ready port before opening a window.
pub fn run_in_background(config: Config) -> std::io::Result<Running> {
    let state = build_state(&config);
    let std_listener = std::net::TcpListener::bind((config.bind.as_str(), config.port))?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let token = state.token.clone();
    let state_thread = state.clone();
    std::thread::Builder::new()
        .name("adb-manager-core".to_string())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(std_listener).expect("tcp listener");
                let _ = serve(listener, state_thread).await;
            });
        })?;
    Ok(Running { addr, token, state })
}

pub fn open_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quoting_handles_special_characters() {
        assert_eq!(sh_quote("/sdcard/a b.txt"), "'/sdcard/a b.txt'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_quote("$(reboot); `id`"), "'$(reboot); `id`'");
        assert_eq!(sh_quote("/sdcard/写真 写真.txt"), "'/sdcard/写真 写真.txt'");
    }

    #[test]
    fn delete_paths_are_normalized_and_guarded() {
        assert_eq!(
            safe_delete_path("/sdcard/Download/old.bin").as_deref(),
            Some("/sdcard/Download/old.bin")
        );
        assert_eq!(
            safe_delete_path("/sdcard/写真/写真.txt/").as_deref(),
            Some("/sdcard/写真/写真.txt")
        );
        for bad in [
            "/",
            "/sdcard",
            "/system",
            "/sdcard/..",
            "/sdcard/.",
            "/sdcard//x",
            "sdcard/x",
            "",
        ] {
            assert_eq!(safe_delete_path(bad), None, "should reject {bad:?}");
        }
    }
}
