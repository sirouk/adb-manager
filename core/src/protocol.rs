//! ADB wire-protocol client.
//!
//! Speaks directly to the local adb server (default 127.0.0.1:5037): host queries,
//! transport selection, shell protocol v2 (streams, exit codes, window size) and the
//! sync `SEND` file-push used for APK installs. No CLI output parsing is involved.

use crate::error::{AdbError, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;

pub const DEFAULT_SERVER_PORT: u16 = 5037;
/// Sync DATA chunks must not exceed 64 KiB (`SYNC_DATA_MAX`).
const SYNC_DATA_MAX: usize = 64 * 1024;

pub fn server_port() -> u16 {
    std::env::var("ANDROID_ADB_SERVER_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_SERVER_PORT)
}

pub fn server_addr() -> String {
    format!("127.0.0.1:{}", server_port())
}

// Shell protocol v2 packet ids.
const SHELL_STDIN: u8 = 0;
const SHELL_STDOUT: u8 = 1;
const SHELL_STDERR: u8 = 2;
const SHELL_EXIT: u8 = 3;
const SHELL_CLOSE_STDIN: u8 = 4;
const SHELL_WINDOW_SIZE: u8 = 5;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub product: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<u32>,
    pub usb: Option<String>,
    /// "usb", "network" or "emulator"
    pub connection: String,
}

fn classify_connection(serial: &str) -> String {
    if serial.starts_with("emulator-") {
        "emulator".to_string()
    } else if serial.contains(':')
        || serial.contains("._adb-tls-")
        || serial.starts_with("adb-")
    {
        "network".to_string()
    } else {
        "usb".to_string()
    }
}

pub fn parse_devices_l(payload: &str) -> Vec<Device> {
    payload
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(parse_device_line)
        .collect()
}

fn parse_device_line(line: &str) -> Option<Device> {
    let line = line.trim();
    let (serial, rest) = match line.split_once(char::is_whitespace) {
        Some((s, r)) => (s.to_string(), r.trim()),
        None => return None,
    };
    let (state, attrs) = if let Some(after) = rest.strip_prefix("no permissions") {
        ("no permissions".to_string(), after.trim())
    } else {
        match rest.split_once(char::is_whitespace) {
            Some((st, a)) => (st.to_string(), a.trim()),
            None => (rest.to_string(), ""),
        }
    };
    let mut attrs = attrs;
    // Some servers put "(user in ...)" text after "no permissions".
    if state == "no permissions" {
        if let Some(idx) = attrs.find("usb:") {
            attrs = &attrs[idx..];
        } else if let Some(idx) = attrs.find("transport_id:") {
            attrs = &attrs[idx..];
        } else {
            attrs = "";
        }
    }
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for tok in attrs.split_whitespace() {
        if let Some((k, v)) = tok.split_once(':') {
            map.insert(k.to_string(), v.to_string());
        }
    }
    Some(Device {
        connection: classify_connection(&serial),
        serial,
        state,
        model: map.get("model").cloned(),
        product: map.get("product").cloned(),
        device: map.get("device").cloned(),
        transport_id: map.get("transport_id").and_then(|v| v.parse().ok()),
        usb: map.get("usb").cloned(),
    })
}

// ---------------------------------------------------------------------------
// Low-level framing
// ---------------------------------------------------------------------------

async fn connect_raw() -> Result<TcpStream> {
    let stream = TcpStream::connect(server_addr()).await.map_err(|e| {
        AdbError::Io(std::io::Error::new(
            e.kind(),
            format!("cannot reach adb server at {}: {e}", server_addr()),
        ))
    })?;
    stream.set_nodelay(true).ok();
    Ok(stream)
}

async fn send_request(stream: &mut TcpStream, service: &str) -> Result<()> {
    if service.len() > 0xffff {
        return Err(AdbError::protocol("service request too long"));
    }
    let request = format!("{:04x}{}", service.len(), service);
    stream.write_all(request.as_bytes()).await?;
    Ok(())
}

async fn read_exact_vec(stream: &mut TcpStream, len: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

async fn read_hex_len(stream: &mut TcpStream) -> Result<usize> {
    let raw = read_exact_vec(stream, 4).await?;
    let text = std::str::from_utf8(&raw)
        .map_err(|_| AdbError::protocol("non-ascii length prefix"))?;
    usize::from_str_radix(text, 16)
        .map_err(|_| AdbError::protocol(format!("bad length prefix {text:?}")))
}

/// Reads the 4-byte status word; on FAIL reads and returns the server message.
async fn read_status(stream: &mut TcpStream) -> Result<()> {
    let status = read_exact_vec(stream, 4).await?;
    match &status[..] {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let len = read_hex_len(stream).await?;
            let msg = read_exact_vec(stream, len).await?;
            Err(AdbError::Adb(String::from_utf8_lossy(&msg).into_owned()))
        }
        other => Err(AdbError::protocol(format!(
            "unexpected status {:?}",
            String::from_utf8_lossy(other)
        ))),
    }
}

/// Runs a `host:` query whose answer is OKAY/FAIL followed by a length-prefixed string.
pub async fn query_host(service: &str) -> Result<String> {
    let mut stream = connect_raw().await?;
    send_request(&mut stream, service).await?;
    read_status(&mut stream).await?;
    let len = read_hex_len(&mut stream).await?;
    let data = read_exact_vec(&mut stream, len).await?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// Opens `host:transport:<serial>` and then `service` on that device transport.
pub async fn open_service(serial: &str, service: &str) -> Result<TcpStream> {
    let mut stream = connect_raw().await?;
    send_request(&mut stream, &format!("host:transport:{serial}")).await?;
    read_status(&mut stream).await?;
    send_request(&mut stream, service).await?;
    read_status(&mut stream).await?;
    Ok(stream)
}

// ---------------------------------------------------------------------------
// Host commands
// ---------------------------------------------------------------------------

pub async fn server_version() -> Result<String> {
    query_host("host:version").await
}

pub async fn list_devices() -> Result<Vec<Device>> {
    let payload = query_host("host:devices-l").await?;
    Ok(parse_devices_l(&payload))
}

pub async fn list_devices_short() -> Result<Vec<Device>> {
    let payload = query_host("host:devices").await?;
    Ok(parse_devices_l(&payload))
}

pub async fn connect_network(addr: &str) -> Result<String> {
    query_host(&format!("host:connect:{addr}")).await
}

pub async fn disconnect_network(addr: &str) -> Result<String> {
    query_host(&format!("host:disconnect:{addr}")).await
}

pub async fn pair_network(addr: &str, code: &str) -> Result<String> {
    query_host(&format!("host:pair:{code}:{addr}")).await
}

/// Subscribes to `host:track-devices-l` (falling back to `host:track-devices` on
/// older servers). Calls `on_change` with the full device list on every update.
pub async fn track_devices<F>(mut on_change: F) -> Result<()>
where
    F: FnMut(Vec<Device>),
{
    let mut stream = connect_raw().await?;
    send_request(&mut stream, "host:track-devices-l").await?;
    match read_status(&mut stream).await {
        Ok(()) => {}
        Err(AdbError::Adb(_)) => {
            // Older adb server: retry with the short format on a fresh connection.
            let mut fallback = connect_raw().await?;
            send_request(&mut fallback, "host:track-devices").await?;
            read_status(&mut fallback).await?;
            stream = fallback;
        }
        Err(e) => return Err(e),
    }
    loop {
        let len = read_hex_len(&mut stream).await?;
        let data = read_exact_vec(&mut stream, len).await?;
        on_change(parse_devices_l(&String::from_utf8_lossy(&data)));
    }
}

// ---------------------------------------------------------------------------
// Shell protocol v2
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum ShellEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exit(u8),
    Closed,
}

pub struct ShellReader {
    rd: OwnedReadHalf,
    v2: bool,
}

pub struct ShellWriter {
    wr: OwnedWriteHalf,
    v2: bool,
    pty: bool,
}

impl ShellWriter {
    async fn write_packet(&mut self, id: u8, data: &[u8]) -> Result<()> {
        let mut header = [0u8; 5];
        header[0] = id;
        header[1..].copy_from_slice(&(data.len() as u32).to_le_bytes());
        self.wr.write_all(&header).await?;
        if !data.is_empty() {
            self.wr.write_all(data).await?;
        }
        Ok(())
    }

    pub async fn send_stdin(&mut self, data: &[u8]) -> Result<()> {
        if self.v2 {
            self.write_packet(SHELL_STDIN, data).await
        } else {
            self.wr.write_all(data).await?;
            Ok(())
        }
    }

    pub async fn close_stdin(&mut self) -> Result<()> {
        if self.v2 {
            self.write_packet(SHELL_CLOSE_STDIN, &[]).await
        } else {
            self.wr.shutdown().await?;
            Ok(())
        }
    }

    /// Window size change packet: ASCII "rowsxcols,xpixelxypixel" plus NUL.
    pub async fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        if self.v2 && self.pty {
            let mut data = format!("{rows}x{cols},0x0").into_bytes();
            data.push(0);
            self.write_packet(SHELL_WINDOW_SIZE, &data).await?;
        }
        Ok(())
    }
}

impl ShellReader {
    pub async fn next(&mut self) -> Result<ShellEvent> {
        if !self.v2 {
            let mut buf = vec![0u8; 8192];
            let n = self.rd.read(&mut buf).await?;
            if n == 0 {
                return Ok(ShellEvent::Closed);
            }
            buf.truncate(n);
            return Ok(ShellEvent::Stdout(buf));
        }
        loop {
            let mut header = [0u8; 5];
            match self.rd.read_exact(&mut header).await {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(ShellEvent::Closed)
                }
                Err(e) => return Err(e.into()),
            }
            let id = header[0];
            let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
            if len > 32 * 1024 * 1024 {
                return Err(AdbError::protocol(format!("shell packet too large: {len}")));
            }
            let mut data = vec![0u8; len];
            if len > 0 {
                self.rd.read_exact(&mut data).await?;
            }
            match id {
                SHELL_STDOUT => return Ok(ShellEvent::Stdout(data)),
                SHELL_STDERR => return Ok(ShellEvent::Stderr(data)),
                SHELL_EXIT => return Ok(ShellEvent::Exit(data.first().copied().unwrap_or(0))),
                SHELL_STDIN | SHELL_CLOSE_STDIN | SHELL_WINDOW_SIZE => continue,
                _ => continue,
            }
        }
    }
}

pub struct ShellSession {
    pub reader: ShellReader,
    pub writer: ShellWriter,
    pub v2: bool,
    pub pty: bool,
}

impl ShellSession {
    /// Opens an interactive shell. Uses `shell,v2[,pty]`, falling back to plain
    /// `shell:` for devices without the shell protocol feature.
    pub async fn open(serial: &str, pty: bool, term: &str) -> Result<Self> {
        let service = if pty {
            format!("shell,v2,pty,TERM={term}:")
        } else {
            "shell,v2,raw:".to_string()
        };
        let (stream, v2) = match open_service(serial, &service).await {
            Ok(stream) => (stream, true),
            Err(AdbError::Adb(_)) => (open_service(serial, "shell:").await?, false),
            Err(e) => return Err(e),
        };
        let (rd, wr) = stream.into_split();
        Ok(ShellSession {
            reader: ShellReader { rd, v2 },
            writer: ShellWriter { wr, v2, pty },
            v2,
            pty,
        })
    }

    pub fn split(self) -> (ShellReader, ShellWriter) {
        (self.reader, self.writer)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit: i32,
}

/// Runs a non-interactive command via `shell,v2,raw:<command>` and collects output
/// and exit status. Falls back to a legacy `shell:<command>` stream on old devices.
pub async fn run_command(serial: &str, command: &str) -> Result<CommandOutput> {
    let service = format!("shell,v2,raw:{command}");
    match open_service(serial, &service).await {
        Ok(mut stream) => {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut exit = 0i32;
            loop {
                let mut header = [0u8; 5];
                match stream.read_exact(&mut header).await {
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    Err(e) => return Err(e.into()),
                }
                let id = header[0];
                let len =
                    u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
                if len > 64 * 1024 * 1024 {
                    return Err(AdbError::protocol("command output too large"));
                }
                let mut data = vec![0u8; len];
                if len > 0 {
                    stream.read_exact(&mut data).await?;
                }
                match id {
                    SHELL_STDOUT => stdout.extend_from_slice(&data),
                    SHELL_STDERR => stderr.extend_from_slice(&data),
                    SHELL_EXIT => {
                        exit = data.first().copied().unwrap_or(0) as i32;
                        break;
                    }
                    _ => {}
                }
            }
            Ok(CommandOutput {
                stdout: String::from_utf8_lossy(&stdout).into_owned(),
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
                exit,
            })
        }
        Err(AdbError::Adb(_)) => {
            let mut stream = open_service(serial, &format!("shell:{command}")).await?;
            let mut out = Vec::new();
            stream.read_to_end(&mut out).await?;
            Ok(CommandOutput {
                stdout: String::from_utf8_lossy(&out).into_owned(),
                stderr: String::new(),
                exit: 0,
            })
        }
        Err(e) => Err(e),
    }
}

// ---------------------------------------------------------------------------
// Sync push (used for APK install)
// ---------------------------------------------------------------------------

/// Pushes a local file to the device using the sync protocol (`SEND` v1).
/// `mode` is the unix file mode in decimal, typically 0o644 (33188).
pub async fn push_file<F>(
    serial: &str,
    local: &Path,
    remote: &str,
    mode: u32,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(u64, u64),
{
    let total = tokio::fs::metadata(local).await?.len();
    let mut stream = open_service(serial, "sync:").await?;
    let spec = format!("{remote},{mode}");
    let mut head = Vec::with_capacity(8 + spec.len());
    head.extend_from_slice(b"SEND");
    head.extend_from_slice(&(spec.len() as u32).to_le_bytes());
    head.extend_from_slice(spec.as_bytes());
    stream.write_all(&head).await?;

    let mut file = tokio::fs::File::open(local).await?;
    let mut buf = vec![0u8; SYNC_DATA_MAX];
    let mut sent = 0u64;
    on_progress(0, total);
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let mut packet = Vec::with_capacity(8 + n);
        packet.extend_from_slice(b"DATA");
        packet.extend_from_slice(&(n as u32).to_le_bytes());
        packet.extend_from_slice(&buf[..n]);
        stream.write_all(&packet).await?;
        sent += n as u64;
        on_progress(sent, total);
    }

    let mtime = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0);
    let mut done = [0u8; 8];
    done[..4].copy_from_slice(b"DONE");
    done[4..].copy_from_slice(&mtime.to_le_bytes());
    stream.write_all(&done).await?;

    let mut status = [0u8; 8];
    stream.read_exact(&mut status).await?;
    let msg_len = u32::from_le_bytes([status[4], status[5], status[6], status[7]]) as usize;
    let msg = if msg_len > 0 {
        let mut m = vec![0u8; msg_len.min(8192)];
        stream.read_exact(&mut m).await?;
        String::from_utf8_lossy(&m).into_owned()
    } else {
        String::new()
    };
    // Best-effort orderly quit.
    let mut quit = [0u8; 8];
    quit[..4].copy_from_slice(b"QUIT");
    let _ = stream.write_all(&quit).await;

    match &status[..4] {
        b"OKAY" => Ok(()),
        b"FAIL" => Err(AdbError::Adb(if msg.is_empty() {
            "push failed".to_string()
        } else {
            msg
        })),
        other => Err(AdbError::protocol(format!(
            "unexpected sync status {:?}",
            String::from_utf8_lossy(other)
        ))),
    }
}

/// Runs a command and returns its raw stdout bytes (for binary output such as
/// `screencap -p`). Stderr is discarded.
pub async fn run_command_bytes(serial: &str, command: &str) -> Result<Vec<u8>> {
    let service = format!("shell,v2,raw:{command}");
    match open_service(serial, &service).await {
        Ok(mut stream) => {
            let mut stdout = Vec::new();
            loop {
                let mut header = [0u8; 5];
                match stream.read_exact(&mut header).await {
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    Err(e) => return Err(e.into()),
                }
                let id = header[0];
                let len =
                    u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
                if len > 256 * 1024 * 1024 {
                    return Err(AdbError::protocol("command output too large"));
                }
                let mut data = vec![0u8; len];
                if len > 0 {
                    stream.read_exact(&mut data).await?;
                }
                match id {
                    SHELL_STDOUT => stdout.extend_from_slice(&data),
                    SHELL_EXIT => break,
                    _ => {}
                }
            }
            Ok(stdout)
        }
        Err(AdbError::Adb(_)) => {
            let mut stream = open_service(serial, &format!("shell:{command}")).await?;
            let mut out = Vec::new();
            stream.read_to_end(&mut out).await?;
            Ok(out)
        }
        Err(e) => Err(e),
    }
}

/// Downloads a file from the device using the sync `RECV` request.
pub async fn pull_file_bytes(serial: &str, remote: &str) -> Result<Vec<u8>> {
    let mut stream = open_service(serial, "sync:").await?;
    let mut head = Vec::with_capacity(8 + remote.len());
    head.extend_from_slice(b"RECV");
    head.extend_from_slice(&(remote.len() as u32).to_le_bytes());
    head.extend_from_slice(remote.as_bytes());
    stream.write_all(&head).await?;

    let mut data = Vec::new();
    loop {
        let mut header = [0u8; 8];
        stream.read_exact(&mut header).await?;
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        match &header[..4] {
            b"DATA" => {
                if data.len() + len > 1024 * 1024 * 1024 {
                    return Err(AdbError::protocol("file too large"));
                }
                let start = data.len();
                data.resize(start + len, 0);
                stream.read_exact(&mut data[start..]).await?;
            }
            b"DONE" => break,
            b"FAIL" => {
                let mut msg = vec![0u8; len.min(4096)];
                if len > 0 {
                    stream.read_exact(&mut msg).await?;
                }
                let text = String::from_utf8_lossy(&msg).trim().to_string();
                return Err(AdbError::Adb(if text.is_empty() {
                    "pull failed".to_string()
                } else {
                    text
                }));
            }
            other => {
                return Err(AdbError::protocol(format!(
                    "unexpected sync response {:?}",
                    String::from_utf8_lossy(other)
                )))
            }
        }
    }
    let mut quit = [0u8; 8];
    quit[..4].copy_from_slice(b"QUIT");
    let _ = stream.write_all(&quit).await;
    Ok(data)
}

/// Switches the device's adbd into TCP mode on `port` (`adb tcpip`).
pub async fn enable_tcpip(serial: &str, port: u16) -> Result<()> {
    let mut stream = open_service(serial, &format!("tcpip:{port}")).await?;
    // The device restarts adbd; the response is either a short message or EOF.
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), stream.read_to_end(&mut buf)).await;
    Ok(())
}
