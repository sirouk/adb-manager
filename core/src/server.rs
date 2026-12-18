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
    response::{ IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use include_dir::{include_dir, Dir};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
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
    Arc::new(AppState {
        adb: AdbManager::new(config.adb_path.clone()),
        devices: RwLock::new(Vec::new()),
        adb_status: RwLock::new(AdbStatus::default()),
        events,
        token: config.token.clone(),
        setup_lock: tokio::sync::Mutex::new(()),
        job_seq: AtomicU64::new(1),
    })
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
            return err_json(StatusCode::BAD_REQUEST, format!("{} is not a file", p.display()));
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
        return err_json(StatusCode::BAD_REQUEST, "pairing needs host:port and the code");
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

async fn api_saved_add(State(state): State<Arc<AppState>>, Json(body): Json<SavedRequest>) -> Response {
    match saved::add(&body.name, &body.address) {
        Ok(list) => {
            state.emit(json!({"type": "saved", "saved": list}));
            ok_json(json!({"ok": true, "saved": list}))
        }
        Err(e) => err_json(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

async fn api_saved_remove(State(state): State<Arc<AppState>>, Json(body): Json<SavedRequest>) -> Response {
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
    let cmd = "getprop ro.product.manufacturer; getprop ro.product.model; getprop ro.build.version.release; getprop ro.build.version.sdk; getprop ro.product.device";
    match protocol::run_command(&serial, cmd).await {
        Ok(out) => {
            let lines: Vec<String> = out
                .stdout
                .lines()
                .map(|l| l.trim().to_string())
                .collect();
            let get = |i: usize| lines.get(i).cloned().filter(|s| !s.is_empty());
            ok_json(json!({
                "ok": true,
                "manufacturer": get(0),
                "model": get(1),
                "android": get(2),
                "sdk": get(3),
                "codename": get(4),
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

async fn api_packages(
    AxPath(serial): AxPath<String>,
    Query(q): Query<PackagesQuery>,
) -> Response {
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
        .filter(|l| !l.is_empty())
        .last()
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
    let job_id = format!("{:x}{:x}", state.job_seq.fetch_add(1, Ordering::Relaxed), nanos);
    let tmp_dir = std::env::temp_dir().join("adb-manager-uploads");
    if let Err(e) = tokio::fs::create_dir_all(&tmp_dir).await {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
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
// WebSockets
// ---------------------------------------------------------------------------

async fn ws_events(
    State(state): State<Arc<AppState>>,
    ws: WebSocketUpgrade,
) -> Response {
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

async fn ws_shell(
    Query(q): Query<ShellQuery>,
    ws: WebSocketUpgrade,
) -> Response {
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

async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let Some(token) = state.token.clone().filter(|t| !t.is_empty()) else {
        return next.run(req).await;
    };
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
    if provided.as_deref() == Some(token.as_str()) {
        let mut response = next.run(req).await;
        if let Ok(cookie) = HeaderValue::from_str(&format!(
            "adb_token={token}; Path=/; HttpOnly; SameSite=Lax"
        )) {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
        response
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            "<h3>ADB Manager</h3><p>Unauthorized. Open the URL printed by the daemon, including its <code>?token=…</code> parameter.</p>",
        )
            .into_response()
    }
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
        .route("/devices/{serial}/packages", get(api_packages))
        .route(
            "/devices/{serial}/install",
            post(api_install).layer(DefaultBodyLimit::disable()),
        )
        .route("/devices/{serial}/uninstall", post(api_uninstall));

    // WebSocket routes live at the root so the web UI can reach them same-origin.
    let ws_routes = Router::new()
        .route("/ws", get(ws_events))
        .route("/ws/shell", get(ws_shell));

    Router::new()
        .merge(ws_routes)
        .nest("/api", api)
        .fallback(static_handler)
        .layer(middleware::from_fn_with_state(state.clone(), auth_middleware))
        .with_state(state)
}

pub async fn serve(listener: tokio::net::TcpListener, state: Arc<AppState>) -> std::io::Result<()> {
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
