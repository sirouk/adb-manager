//! A small in-process fake adb server used by tests, examples and UI demos.
//! It speaks enough of the host/device wire protocol to exercise every code path
//! without a physical Android device.

use std::io;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

pub const DEVICE_LINES: &str = "FAKE123\tdevice product:panther model:Pixel_7 device:panther transport_id:1 usb:1-1\nOLDSER\tunauthorized transport_id:2\n";

#[derive(Debug, Clone)]
pub struct PushedFile {
    pub remote: String,
    pub mode: String,
    pub data: Vec<u8>,
}

#[derive(Clone)]
pub struct FakeAdb {
    pub port: u16,
    pub pushed: Arc<Mutex<Vec<PushedFile>>>,
    pub resizes: Arc<Mutex<Vec<(u16, u16)>>>,
    pub shell_input: Arc<Mutex<Vec<u8>>>,
}

pub async fn start_fake_adb(port: u16) -> io::Result<FakeAdb> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let port = listener.local_addr()?.port();
    let fake = FakeAdb {
        port,
        pushed: Arc::new(Mutex::new(Vec::new())),
        resizes: Arc::new(Mutex::new(Vec::new())),
        shell_input: Arc::new(Mutex::new(Vec::new())),
    };
    let pushed = fake.pushed.clone();
    let resizes = fake.resizes.clone();
    let shell_input = fake.shell_input.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let pushed = pushed.clone();
            let resizes = resizes.clone();
            let shell_input = shell_input.clone();
            tokio::spawn(async move {
                let _ = handle_conn(stream, pushed, resizes, shell_input).await;
            });
        }
    });
    Ok(fake)
}

async fn read_request<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<String>> {
    let mut lenbuf = [0u8; 4];
    match r.read_exact(&mut lenbuf).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len_text = String::from_utf8_lossy(&lenbuf);
    let len = usize::from_str_radix(len_text.trim(), 16)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad length"))?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

async fn write_okay<W: AsyncWrite + Unpin>(w: &mut W) -> io::Result<()> {
    w.write_all(b"OKAY").await
}

async fn write_fail<W: AsyncWrite + Unpin>(w: &mut W, msg: &str) -> io::Result<()> {
    w.write_all(b"FAIL").await?;
    w.write_all(format!("{:04x}", msg.len()).as_bytes()).await?;
    w.write_all(msg.as_bytes()).await
}

async fn write_payload<W: AsyncWrite + Unpin>(w: &mut W, text: &str) -> io::Result<()> {
    w.write_all(format!("{:04x}", text.len()).as_bytes())
        .await?;
    w.write_all(text.as_bytes()).await
}

async fn host_reply<W: AsyncWrite + Unpin>(w: &mut W, text: &str) -> io::Result<()> {
    write_okay(w).await?;
    write_payload(w, text).await
}

async fn shell_packet<W: AsyncWrite + Unpin>(w: &mut W, id: u8, data: &[u8]) -> io::Result<()> {
    let mut header = [0u8; 5];
    header[0] = id;
    header[1..].copy_from_slice(&(data.len() as u32).to_le_bytes());
    w.write_all(&header).await?;
    if !data.is_empty() {
        w.write_all(data).await?;
    }
    Ok(())
}

async fn handle_conn(
    stream: tokio::net::TcpStream,
    pushed: Arc<Mutex<Vec<PushedFile>>>,
    resizes: Arc<Mutex<Vec<(u16, u16)>>>,
    shell_input: Arc<Mutex<Vec<u8>>>,
) -> io::Result<()> {
    let (rd, mut wr) = stream.into_split();
    let mut rd = BufReader::new(rd);
    loop {
        let Some(service) = read_request(&mut rd).await? else {
            return Ok(());
        };
        if service == "host:version" {
            host_reply(&mut wr, "0029").await?;
        } else if service == "host:devices-l" || service == "host:devices" {
            host_reply(&mut wr, DEVICE_LINES).await?;
        } else if service == "host:track-devices-l" || service == "host:track-devices" {
            write_okay(&mut wr).await?;
            write_payload(&mut wr, DEVICE_LINES).await?;
            // Hold the connection open until the peer disconnects.
            let mut buf = [0u8; 64];
            loop {
                match rd.read(&mut buf).await {
                    Ok(0) => return Ok(()),
                    Ok(_) => {}
                    Err(_) => return Ok(()),
                }
            }
        } else if let Some(addr) = service.strip_prefix("host:connect:") {
            host_reply(&mut wr, &format!("connected to {addr}")).await?;
        } else if let Some(addr) = service.strip_prefix("host:disconnect:") {
            host_reply(&mut wr, &format!("disconnected {addr}")).await?;
        } else if let Some(rest) = service.strip_prefix("host:pair:") {
            host_reply(
                &mut wr,
                &format!("Successfully paired to {rest} [guid=test]"),
            )
            .await?;
        } else if let Some(serial) = service.strip_prefix("host:transport:") {
            write_okay(&mut wr).await?;
            let Some(device_service) = read_request(&mut rd).await? else {
                return Ok(());
            };
            let old = serial != "FAKE123";
            if old && device_service.starts_with("shell,v2") {
                write_fail(&mut wr, "unknown service").await?;
                return Ok(());
            }
            if device_service.starts_with("shell,v2,pty") {
                shell_pty_loop(&mut rd, &mut wr, resizes.clone(), shell_input.clone()).await?;
                return Ok(());
            } else if let Some(cmd) = device_service.strip_prefix("shell,v2,raw:") {
                let (stdout, stderr, code) = fake_command(cmd);
                write_okay(&mut wr).await?;
                if !stdout.is_empty() {
                    shell_packet(&mut wr, 1, &stdout).await?;
                }
                if !stderr.is_empty() {
                    shell_packet(&mut wr, 2, stderr.as_bytes()).await?;
                }
                shell_packet(&mut wr, 3, &[code]).await?;
                return Ok(());
            } else if let Some(cmd) = device_service.strip_prefix("shell:") {
                write_okay(&mut wr).await?;
                let out = format!("legacy output: {cmd}\n");
                wr.write_all(out.as_bytes()).await?;
                return Ok(());
            } else if device_service == "sync:" {
                write_okay(&mut wr).await?;
                sync_loop(&mut rd, &mut wr, pushed.clone()).await?;
                return Ok(());
            } else {
                write_fail(&mut wr, "unsupported service").await?;
                return Ok(());
            }
        } else {
            write_fail(&mut wr, "unknown host service").await?;
            return Ok(());
        }
    }
}

fn fake_command(cmd: &str) -> (Vec<u8>, String, u8) {
    let text = |s: &str| (s.as_bytes().to_vec(), String::new(), 0);
    if cmd.starts_with("pm list packages") {
        if cmd.ends_with("-s") {
            text("package:/system/app/Settings/Settings.apk=com.android.settings\n")
        } else {
            text("package:/data/app/~~a==/com.example.app-xyz==/base.apk=com.example.app\npackage:/data/app/~~b==/com.other-abc==/base.apk=com.other\n")
        }
    } else if cmd.starts_with("pm uninstall") {
        if cmd.contains("com.system.locked") {
            (
                b"Failure [DELETE_FAILED_INTERNAL_ERROR]\n".to_vec(),
                String::new(),
                1,
            )
        } else {
            text("Success\n")
        }
    } else if cmd.starts_with("pm install") {
        text("Performing Streamed Install\nSuccess\n")
    } else if cmd.contains("getprop") {
        if cmd.contains("ro.build.display.id") {
            text("Google\nPixel 7\n14\n34\npanther\nFAKE.1.2\n2024-05-01\n")
        } else {
            text("Google\nPixel 7\n14\n34\npanther\n")
        }
    } else if cmd.starts_with("rm ")
        || cmd.starts_with("mkdir ")
        || cmd.starts_with("am force-stop")
    {
        text("")
    } else if cmd.starts_with("pm clear") {
        text("Success\n")
    } else if cmd.starts_with("screencap -p") {
        (
            vec![
                137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0,
                1, 8, 4, 0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100,
                248, 15, 0, 1, 5, 1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
                130,
            ],
            String::new(),
            0,
        )
    } else if cmd.contains("@@BAT") {
        text("@@BAT\nlevel: 80\nstatus: 2\ntemperature: 300\nAC powered: true\n@@DF\nFilesystem 1K-blocks Used Available Use% Mounted on\n/dev/block/dm-6 1000000 600000 400000 60% /data\n@@MEM\nMemTotal: 2000000 kB\nMemFree: 500000 kB\nMemAvailable: 800000 kB\n@@IP\n2: wlan0: <BROADCAST>\n    inet 192.168.1.50/24 brd 192.168.1.255 scope global wlan0\n@@UP\n12345.67 100.00\n")
    } else if cmd.contains("__ADB_OK__") {
        if cmd.contains("/nope") {
            text("__ADB_ERR__\n")
        } else {
            text("__ADB_OK__\nd\t0\tDownload\nf\t42\tnote.txt\nf\t7\tÜnïcode 写真.txt\n")
        }
    } else if cmd.starts_with("dumpsys package") {
        if cmd.contains("com.example.app") {
            text("    versionCode=42 minSdk=21 targetSdk=33\n    versionName=1.2.3\n    firstInstallTime=2024-01-02 03:04:05\n    lastUpdateTime=2024-02-03 04:05:06\n    dataDir=/data/user/0/com.example.app\n    codePath=/data/app/com.example.app/base.apk\n")
        } else {
            text("")
        }
    } else if cmd.starts_with("logcat") {
        text("12-18 18:00:00.000  123  456 I FakeTag: hello logcat\n")
    } else {
        (format!("ran: {cmd}\n").into_bytes(), String::new(), 0)
    }
}

async fn shell_pty_loop<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    rd: &mut R,
    wr: &mut W,
    resizes: Arc<Mutex<Vec<(u16, u16)>>>,
    shell_input: Arc<Mutex<Vec<u8>>>,
) -> io::Result<()> {
    write_okay(wr).await?;
    shell_packet(wr, 1, b"welcome to fake shell\r\n").await?;
    loop {
        let mut header = [0u8; 5];
        match rd.read_exact(&mut header).await {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        let id = header[0];
        let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
        let mut data = vec![0u8; len];
        if len > 0 {
            rd.read_exact(&mut data).await?;
        }
        match id {
            0 => {
                shell_input.lock().unwrap().extend_from_slice(&data);
                shell_packet(wr, 1, &data).await?;
            }
            4 => {
                shell_packet(wr, 3, &[0]).await?;
                return Ok(());
            }
            5 => {
                let text = String::from_utf8_lossy(&data)
                    .trim_end_matches('\0')
                    .to_string();
                let dims = text.split(',').next().unwrap_or("");
                if let Some((r, c)) = dims.split_once('x') {
                    if let (Ok(r), Ok(c)) = (r.parse(), c.parse()) {
                        resizes.lock().unwrap().push((r, c));
                    }
                }
            }
            _ => {}
        }
    }
}

async fn sync_loop<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    rd: &mut R,
    wr: &mut W,
    pushed: Arc<Mutex<Vec<PushedFile>>>,
) -> io::Result<()> {
    let mut current: Option<(String, String, Vec<u8>)> = None;
    loop {
        let mut header = [0u8; 8];
        match rd.read_exact(&mut header).await {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        let id = &header[..4];
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        match id {
            b"RECV" => {
                let mut path = vec![0u8; len];
                rd.read_exact(&mut path).await?;
                let path = String::from_utf8_lossy(&path).into_owned();
                if path.ends_with("note.txt") {
                    let data = b"hello from device\n";
                    wr.write_all(b"DATA").await?;
                    wr.write_all(&(data.len() as u32).to_le_bytes()).await?;
                    wr.write_all(data).await?;
                    wr.write_all(b"DONE").await?;
                    wr.write_all(&0u32.to_le_bytes()).await?;
                } else {
                    let msg = b"No such file or directory";
                    wr.write_all(b"FAIL").await?;
                    wr.write_all(&(msg.len() as u32).to_le_bytes()).await?;
                    wr.write_all(msg).await?;
                }
                return Ok(());
            }
            b"SEND" => {
                let mut spec = vec![0u8; len];
                rd.read_exact(&mut spec).await?;
                let spec = String::from_utf8_lossy(&spec).into_owned();
                let (path, mode) = spec.rsplit_once(',').unwrap_or((spec.as_str(), "0"));
                current = Some((path.to_string(), mode.to_string(), Vec::new()));
            }
            b"DATA" => {
                let mut data = vec![0u8; len];
                rd.read_exact(&mut data).await?;
                if let Some(cur) = current.as_mut() {
                    cur.2.extend_from_slice(&data);
                }
            }
            b"DONE" => {
                if let Some((remote, mode, data)) = current.take() {
                    pushed
                        .lock()
                        .unwrap()
                        .push(PushedFile { remote, mode, data });
                }
                wr.write_all(b"OKAY").await?;
                wr.write_all(&0u32.to_le_bytes()).await?;
                return Ok(());
            }
            b"QUIT" => return Ok(()),
            _ => {
                wr.write_all(b"FAIL").await?;
                let msg = b"unexpected sync command";
                wr.write_all(&(msg.len() as u32).to_le_bytes()).await?;
                wr.write_all(msg).await?;
                return Ok(());
            }
        }
    }
}

/// Convenience for examples: run the fake server forever on `port`.
pub async fn serve_forever(port: u16) -> io::Result<()> {
    let fake = start_fake_adb(port).await?;
    println!("fake adb server listening on 127.0.0.1:{}", fake.port);
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}
