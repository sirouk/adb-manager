//! End-to-end tests of the HTTP/WS daemon against the in-process fake adb server.

use adb_manager_core::server::{self, Config};
use adb_manager_core::testkit;
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;

async fn http(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(ct) = content_type {
        req.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    stream.write_all(req.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or("")
        .to_string();
    (status, body)
}

fn isolate_data_dir(dir: &tempfile::TempDir) {
    std::env::set_var(
        "ADB_MANAGER_DATA_DIR",
        dir.path().to_string_lossy().to_string(),
    );
}

fn parse_json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("bad json {e}: {body}"))
}

/// Tests share ANDROID_ADB_SERVER_PORT, so they run one at a time.
async fn serial() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.lock().await
}

async fn setup() -> (std::net::SocketAddr, testkit::FakeAdb, tempfile::TempDir) {
    let fake = testkit::start_fake_adb(0).await.unwrap();
    std::env::set_var("ANDROID_ADB_SERVER_PORT", fake.port.to_string());
    let dir = tempfile::tempdir().unwrap();
    isolate_data_dir(&dir);
    let fake_adb = dir
        .path()
        .join(if cfg!(windows) { "adb.exe" } else { "adb" });
    std::fs::write(&fake_adb, b"#!/bin/sh\nexit 0\n").unwrap();
    let config = Config {
        port: 0,
        adb_path: Some(fake_adb),
        ..Config::default()
    };
    let state = server::build_state(&config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        server::serve(listener, state).await.unwrap();
    });
    // Wait for the device monitor to populate the snapshot.
    tokio::time::sleep(Duration::from_millis(400)).await;
    (addr, fake, dir)
}

#[tokio::test]
async fn api_devices_packages_and_actions() {
    let _guard = serial().await;
    let (addr, _fake, _dir) = setup().await;

    let (status, body) = http(addr, "GET", "/api/status", None, b"").await;
    assert_eq!(status, 200);
    let v = parse_json(&body);
    assert_eq!(v["adb"]["ready"], true);
    assert_eq!(v["devices"].as_array().unwrap().len(), 2);

    let (_, body) = http(
        addr,
        "GET",
        "/api/devices/FAKE123/packages?kind=user",
        None,
        b"",
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["ok"], true);
    assert_eq!(v["packages"].as_array().unwrap().len(), 2);
    assert_eq!(v["packages"][0]["package"], "com.example.app");

    let (_, body) = http(addr, "GET", "/api/devices/FAKE123/overview", None, b"").await;
    let v = parse_json(&body);
    assert_eq!(v["model"], "Pixel 7");
    assert_eq!(v["android"], "14");

    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/uninstall",
        Some("application/json"),
        br#"{"package":"com.other"}"#,
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["ok"], true);

    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/uninstall",
        Some("application/json"),
        br#"{"package":"com.system.locked"}"#,
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["ok"], false);
    assert!(v["message"].as_str().unwrap().contains("Failure"));

    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/pair",
        Some("application/json"),
        br#"{"addr":"10.0.0.5:37000","code":"123456"}"#,
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["ok"], true);

    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/connect",
        Some("application/json"),
        br#"{"addr":"10.0.0.5"}"#,
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["ok"], true);
    assert_eq!(v["message"], "connected to 10.0.0.5:5555");

    let (_, body) = http(
        addr,
        "POST",
        "/api/saved",
        Some("application/json"),
        br#"{"name":"Living Room","address":"192.168.1.50"}"#,
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["ok"], true);
    assert_eq!(v["saved"][0]["name"], "Living Room");
    assert_eq!(v["saved"][0]["port"], 5555);
    let (_, body) = http(addr, "GET", "/api/saved", None, b"").await;
    assert_eq!(parse_json(&body)["saved"].as_array().unwrap().len(), 1);
    let (_, body) = http(
        addr,
        "POST",
        "/api/saved/remove",
        Some("application/json"),
        br#"{"address":"192.168.1.50:5555"}"#,
    )
    .await;
    assert_eq!(parse_json(&body)["saved"].as_array().unwrap().len(), 0);

    let (status, body) = http(addr, "GET", "/", None, b"").await;
    assert_eq!(status, 200);
    assert!(body.contains("ADB Manager"));
}

#[tokio::test]
async fn ws_events_and_shell() {
    let _guard = serial().await;
    let (addr, fake, _dir) = setup().await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = msg.into_text().unwrap();
    let v = parse_json(&text);
    assert_eq!(v["type"], "snapshot");
    assert_eq!(v["devices"].as_array().unwrap().len(), 2);
    ws.close(None).await.unwrap();

    let (mut shell, _) = tokio_tungstenite::connect_async(format!(
        "ws://{addr}/ws/shell?serial=FAKE123&pty=1&cols=90&rows=25&term=xterm-256color"
    ))
    .await
    .unwrap();
    let mut seen = String::new();
    let mut got_ready = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        let msg = match tokio::time::timeout(Duration::from_millis(400), shell.next()).await {
            Ok(Some(Ok(m))) => m,
            _ => continue,
        };
        match msg {
            WsMessage::Text(t) => {
                if t.contains("\"ready\"") {
                    got_ready = true;
                    shell
                        .send(WsMessage::text(r#"{"t":"resize","rows":40,"cols":120}"#))
                        .await
                        .unwrap();
                    shell
                        .send(WsMessage::text(r#"{"t":"in","d":"ping\r"}"#))
                        .await
                        .unwrap();
                }
                if t.contains("\"exit\"") {
                    break;
                }
            }
            WsMessage::Binary(b) => {
                seen.push_str(&String::from_utf8_lossy(&b));
                if seen.contains("ping") && seen.contains("welcome") {
                    shell
                        .send(WsMessage::text(r#"{"t":"close"}"#))
                        .await
                        .unwrap();
                }
            }
            _ => {}
        }
    }
    assert!(got_ready, "shell ready handshake");
    assert!(seen.contains("welcome to fake shell"));
    assert!(seen.contains("ping"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(fake.resizes.lock().unwrap().contains(&(40, 120)));
}

#[tokio::test]
async fn auth_token_required_when_configured() {
    let _guard = serial().await;
    let fake = testkit::start_fake_adb(0).await.unwrap();
    std::env::set_var("ANDROID_ADB_SERVER_PORT", fake.port.to_string());
    let dir = tempfile::tempdir().unwrap();
    let fake_adb = dir
        .path()
        .join(if cfg!(windows) { "adb.exe" } else { "adb" });
    std::fs::write(&fake_adb, b"x").unwrap();
    let state = server::build_state(&Config {
        port: 0,
        token: Some("secret123".to_string()),
        adb_path: Some(fake_adb),
        ..Config::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        server::serve(listener, state).await.unwrap();
    });

    let (status, _) = http(addr, "GET", "/api/status", None, b"").await;
    assert_eq!(status, 401);
    let (status, _) = http(addr, "GET", "/api/status?token=secret123", None, b"").await;
    assert_eq!(status, 200);
    let (status, _) = http(addr, "GET", "/", None, b"").await;
    assert_eq!(status, 401);
    let (status, _) = http(addr, "GET", "/?token=secret123", None, b"").await;
    assert_eq!(status, 200);
}

async fn http_bytes(addr: std::net::SocketAddr, path: &str) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, buf[split..].to_vec())
}

#[tokio::test]
async fn api_stats_files_app_and_logcat() {
    let _guard = serial().await;
    let (addr, _fake, _dir) = setup().await;

    let (_, body) = http(addr, "GET", "/api/devices/FAKE123/stats", None, b"").await;
    let v = parse_json(&body);
    assert_eq!(v["battery"]["level"], 80);
    assert_eq!(v["battery"]["charging"], true);
    assert_eq!(v["battery"]["temperature"], 30.0);
    assert_eq!(v["ip"], "192.168.1.50");
    assert_eq!(v["storage"]["total"], 1000000u64 * 1024);
    assert_eq!(v["memory"]["total"], 2000000u64 * 1024);

    let (_, body) = http(addr, "GET", "/api/devices/FAKE123/overview", None, b"").await;
    let v = parse_json(&body);
    assert_eq!(v["build"], "FAKE.1.2");

    let (status, bytes) = http_bytes(addr, "/api/devices/FAKE123/screenshot").await;
    assert_eq!(status, 200);
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    let (_, body) = http(
        addr,
        "GET",
        "/api/devices/FAKE123/files?path=/sdcard",
        None,
        b"",
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["entries"][0]["name"], "Download");
    assert_eq!(v["entries"][0]["dir"], true);
    assert_eq!(v["entries"][1]["name"], "note.txt");
    assert_eq!(v["entries"][1]["size"], 42);

    let (status, bytes) = http_bytes(
        addr,
        "/api/devices/FAKE123/files/download?path=/sdcard/note.txt",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(bytes, b"hello from device\n");

    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/files/mkdir",
        Some("application/json"),
        br#"{"path":"/sdcard/newdir"}"#,
    )
    .await;
    assert_eq!(parse_json(&body)["ok"], true);
    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/files/delete",
        Some("application/json"),
        br#"{"path":"/sdcard/note.txt"}"#,
    )
    .await;
    assert_eq!(parse_json(&body)["ok"], true);

    let (_, body) = http(
        addr,
        "GET",
        "/api/devices/FAKE123/app/info?package=com.example.app",
        None,
        b"",
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["version_name"], "1.2.3");
    assert_eq!(v["version_code"], "42");
    assert_eq!(v["target_sdk"], "33");

    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/app/stop",
        Some("application/json"),
        br#"{"package":"com.example.app"}"#,
    )
    .await;
    assert_eq!(parse_json(&body)["ok"], true);
    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/app/clear",
        Some("application/json"),
        br#"{"package":"com.example.app"}"#,
    )
    .await;
    assert_eq!(parse_json(&body)["ok"], true);

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws/logcat?serial=FAKE123"))
            .await
            .unwrap();
    let mut text = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline && !text.contains("FakeTag") {
        if let Ok(Some(Ok(WsMessage::Binary(b)))) =
            tokio::time::timeout(Duration::from_millis(300), ws.next()).await
        {
            text.push_str(&String::from_utf8_lossy(&b));
        }
    }
    assert!(text.contains("FakeTag"), "logcat stream: {text:?}");
    let _ = ws.close(None).await;
}

async fn raw_get(
    addr: std::net::SocketAddr,
    path: &str,
    extra_headers: &str,
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let req =
        format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{extra_headers}\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

#[tokio::test]
async fn security_host_origin_and_headers() {
    let _guard = serial().await;
    let (addr, _fake, _dir) = setup().await;

    // Correct host works and carries hardening headers.
    let (status, head, _) = raw_get(addr, "/api/status", "").await;
    assert_eq!(status, 200);
    assert!(head
        .to_ascii_lowercase()
        .contains("x-content-type-options: nosniff"));
    assert!(head
        .to_ascii_lowercase()
        .contains("content-security-policy:"));
    assert!(head.to_ascii_lowercase().contains("x-frame-options: deny"));
    assert!(head
        .to_ascii_lowercase()
        .contains("cache-control: no-store"));

    // DNS-rebinding host is rejected.
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /api/status HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).await.unwrap();
    assert!(buf.starts_with("HTTP/1.1 403"), "unexpected: {buf}");

    // Cross-site browser origin is rejected; same-origin is accepted.
    let (status, _, _) = raw_get(addr, "/api/status", "Origin: http://evil.example\r\n").await;
    assert_eq!(status, 403);
    let (status, _, _) = raw_get(addr, "/api/status", &format!("Origin: http://{addr}\r\n")).await;
    assert_eq!(status, 200);

    // Protected top-level folders cannot be deleted.
    let (_, body) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/files/delete",
        Some("application/json"),
        br#"{"path":"/sdcard"}"#,
    )
    .await;
    assert_eq!(parse_json(&body)["ok"], false);
}

#[tokio::test]
async fn delete_path_validation() {
    let _guard = serial().await;
    let (addr, _fake, _dir) = setup().await;
    for path in [
        "/sdcard/..",
        "/sdcard/.",
        "/sdcard/../..",
        "/",
        "/system",
        "/sdcard",
    ] {
        let body = format!(r#"{{"path":"{path}"}}"#);
        let (_, resp) = http(
            addr,
            "POST",
            "/api/devices/FAKE123/files/delete",
            Some("application/json"),
            body.as_bytes(),
        )
        .await;
        assert_eq!(parse_json(&resp)["ok"], false, "should refuse {path}");
    }
    let (_, resp) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/files/delete",
        Some("application/json"),
        br#"{"path":"/sdcard/Download/old.bin"}"#,
    )
    .await;
    assert_eq!(parse_json(&resp)["ok"], true);
}

#[tokio::test]
async fn unicode_paths_round_trip() {
    let _guard = serial().await;
    let (addr, fake, _dir) = setup().await;

    // Listing carries UTF-8 names intact.
    let (_, body) = http(
        addr,
        "GET",
        "/api/devices/FAKE123/files?path=/sdcard",
        None,
        b"",
    )
    .await;
    let v = parse_json(&body);
    assert_eq!(v["entries"][2]["name"], "Ünïcode 写真.txt");

    // Multipart upload with a UTF-8 filename reaches the device unchanged.
    let boundary = "----adbmanagerboundary";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"path\"\r\n\r\n/sdcard\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"写真 Ünïcode ファイル.apk\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(b"hello");
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let (status, resp) = http(
        addr,
        "POST",
        "/api/devices/FAKE123/files/upload",
        Some(&format!("multipart/form-data; boundary={boundary}")),
        &body,
    )
    .await;
    assert_eq!(status, 200, "{resp}");
    let v = parse_json(&resp);
    assert_eq!(v["ok"], true, "{resp}");
    assert_eq!(v["path"], "/sdcard/写真 Ünïcode ファイル.apk");
    let pushed = fake.pushed.lock().unwrap();
    assert_eq!(
        pushed.last().unwrap().remote,
        "/sdcard/写真 Ünïcode ファイル.apk"
    );
    assert_eq!(pushed.last().unwrap().data, b"hello");
}
