//! adb-manager-core: run the ADB Manager daemon (PWA / browser mode) or diagnose ADB.

use adb_manager_core::adb::{self, AdbManager};
use adb_manager_core::protocol;
use adb_manager_core::server::{self, Config};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        return bytes.iter().map(|b| format!("{b:02x}")).collect();
    }
    // Fallback if the OS randomness source is unavailable.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let mut x = nanos as u64 ^ ((pid as u64) << 32) ^ 0x9e37_79b9_7f4a_7c15;
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    format!("{:016x}{:016x}", x, (x >> 17) ^ nanos as u64)
}

fn usage() -> ! {
    eprintln!(
        "ADB Manager core {}

USAGE:
  adb-manager-core [serve] [options]   Run the local daemon and web UI (PWA)
  adb-manager-core doctor [--adb-path PATH]

SERVE OPTIONS:
  --port PORT        Listen port (default 8787; 0 picks a free port)
  --bind ADDR        Bind address (default 127.0.0.1)
  --token TOKEN      Require this access token (auto-generated for non-loopback binds)
  --adb-path PATH    Use this adb binary instead of auto-discovery
  --open             Open the UI in the default browser

The daemon embeds the web UI; the same HTTP/WS API is used by the macOS/Windows app.",
        env!("CARGO_PKG_VERSION")
    );
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match args.first().map(|s| s.as_str()) {
        Some("doctor") => "doctor",
        Some("serve") => "serve",
        Some("-h") | Some("--help") | Some("help") => usage(),
        Some("--version") | Some("-V") => {
            println!("adb-manager-core {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some(other) if other.starts_with('-') => "serve",
        Some(other) => {
            eprintln!("unknown command: {other}");
            usage();
        }
        None => "serve",
    };

    let mut config = Config::default();
    let mut adb_path: Option<PathBuf> = None;
    let mut open = false;
    let mut token_flag = false;
    let mut i = 1usize;
    let mut port_set = false;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> String {
            i += 1;
            if i >= args.len() {
                eprintln!("{name} needs a value");
                std::process::exit(2);
            }
            args[i].clone()
        };
        match arg.as_str() {
            "--port" => {
                let v = take_value("--port");
                config.port = v.parse().unwrap_or_else(|_| {
                    eprintln!("invalid port: {v}");
                    std::process::exit(2);
                });
                port_set = true;
            }
            "--bind" => config.bind = take_value("--bind"),
            "--token" => {
                config.token = Some(take_value("--token"));
                token_flag = true;
            }
            "--adb-path" => adb_path = Some(PathBuf::from(take_value("--adb-path"))),
            "--open" => open = true,
            "serve" | "doctor" => {}
            other => {
                eprintln!("unknown option: {other}");
                usage();
            }
        }
        i += 1;
    }
    let _ = port_set;
    config.adb_path = adb_path.clone();
    config.open_browser = open;

    if command == "doctor" {
        let manager = AdbManager::new(adb_path);
        match manager.locate() {
            Some(path) => {
                println!("adb binary: {}", path.display());
                let version = adb::adb_version(&path).await;
                println!(
                    "adb version: {}",
                    version.unwrap_or_else(|| "unknown".into())
                );
                match adb::ensure_server(&path).await {
                    Ok(()) => println!("adb server: running at {}", protocol::server_addr()),
                    Err(e) => println!("adb server: FAILED: {e}"),
                }
                match protocol::list_devices().await {
                    Ok(devices) => {
                        if devices.is_empty() {
                            println!("devices: none");
                        } else {
                            for d in devices {
                                let model = d.model.clone().unwrap_or_default();
                                println!(
                                    "device: {} [{}] {} ({})",
                                    d.serial, d.state, model, d.connection
                                );
                            }
                        }
                    }
                    Err(e) => println!("devices: FAILED: {e}"),
                }
            }
            None => {
                println!("adb binary: not found (run the daemon to download platform-tools)");
            }
        }
        return;
    }

    let loopback = config.bind == "127.0.0.1" || config.bind == "localhost" || config.bind == "::1";
    if !loopback && !token_flag {
        config.token = Some(random_token());
        println!(
            "binding {} (non-loopback): access token generated, open the URL with ?token=<token>",
            config.bind
        );
    }

    let bind = config.bind.clone();
    let port = config.port;
    let token = config.token.clone();
    let state = server::build_state(&config);
    let listener = match tokio::net::TcpListener::bind((bind.as_str(), port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot bind {bind}:{port}: {e}");
            std::process::exit(1);
        }
    };
    let addr = match listener.local_addr() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cannot read listen address: {e}");
            std::process::exit(1);
        }
    };
    let mut url = format!("http://{addr}/");
    if let Some(t) = &token {
        url = format!("http://{addr}/?token={t}");
    }
    println!(
        "ADB Manager core {} listening on {url}",
        env!("CARGO_PKG_VERSION")
    );
    println!("Press Ctrl+C to stop.");
    if config.open_browser {
        server::open_in_browser(&url);
    }
    if let Err(e) = server::serve(listener, state).await {
        eprintln!("server error: {e}");
        std::process::exit(1);
    }
}
