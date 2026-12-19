//! Local-network discovery of Android wireless-debugging endpoints via mDNS.
//!
//! Android 11+ advertises two Bonjour services while Wireless debugging is on:
//! `_adb-tls-pairing._tcp` (pairing port + code dialog) and `_adb-tls-connect._tcp`
//! (the port used by `adb connect`). A `_adb._tcp` service is also honoured for
//! legacy adb-over-Wi-Fi implementations.
//!
//! Browsing mDNS also makes macOS register the app in Privacy & Security →
//! Local Network (with `NSBonjourServices` / `NSLocalNetworkUsageDescription`
//! in its Info.plist).

use crate::error::{AdbError, Result};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const SERVICES: [(&str, &str); 3] = [
    ("_adb-tls-connect._tcp.local.", "connect"),
    ("_adb-tls-pairing._tcp.local.", "pairing"),
    ("_adb._tcp.local.", "connect"),
];

#[derive(Debug, Clone, Serialize)]
pub struct Discovered {
    /// Instance name, e.g. "adb-R5CR1234-abc"
    pub name: String,
    /// Full mDNS service instance name
    pub service: String,
    /// IPv4 (or last-resort IPv6) address
    pub host: String,
    pub port: u16,
    /// "connect" (usable with adb connect) or "pairing" (use the code dialog)
    pub kind: String,
}

/// Browses for wireless-debugging endpoints for up to `timeout_ms` milliseconds.
pub async fn discover(timeout_ms: u64) -> Result<Vec<Discovered>> {
    let timeout = Duration::from_millis(timeout_ms.clamp(400, 8000));
    tokio::task::spawn_blocking(move || discover_blocking(timeout))
        .await
        .map_err(|e| AdbError::protocol(format!("discovery task failed: {e}")))?
}

fn discover_blocking(timeout: Duration) -> Result<Vec<Discovered>> {
    let daemon = ServiceDaemon::new()
        .map_err(|e| AdbError::protocol(format!("cannot start mDNS browser: {e}")))?;
    let mut receivers = Vec::new();
    for (service, kind) in SERVICES {
        match daemon.browse(service) {
            Ok(rx) => receivers.push((kind, rx)),
            Err(e) => {
                let _ = daemon.shutdown();
                return Err(AdbError::protocol(format!("mDNS browse {service}: {e}")));
            }
        }
    }

    let mut found: BTreeMap<String, Discovered> = BTreeMap::new();
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let slice = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(200));
        for (kind, rx) in &receivers {
            match rx.recv_timeout(slice) {
                Ok(ServiceEvent::ServiceResolved(info)) => {
                    let service = info.get_fullname().to_string();
                    let name = info
                        .get_hostname()
                        .trim_end_matches('.')
                        .trim_end_matches(".local")
                        .to_string();
                    let port = info.get_port();
                    let v4: Vec<_> = info.get_addresses_v4().into_iter().collect();
                    let host = if !v4.is_empty() {
                        v4[0].to_string()
                    } else {
                        match info.get_addresses().iter().next() {
                            Some(ip) => ip.to_string(),
                            None => continue,
                        }
                    };
                    // Prefer the tls-connect entry if the same name appears in both services.
                    if kind == &"pairing" && found.contains_key(&service) {
                        continue;
                    }
                    found.insert(
                        service.clone(),
                        Discovered {
                            name: if name.is_empty() {
                                service.clone()
                            } else {
                                name
                            },
                            service,
                            host,
                            port,
                            kind: kind.to_string(),
                        },
                    );
                }
                Ok(ServiceEvent::ServiceRemoved(_, fullname)) => {
                    found.remove(&fullname);
                }
                Ok(_) => {}
                Err(mdns_sd::RecvTimeoutError::Timeout) => {}
                Err(mdns_sd::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    let _ = daemon.shutdown();
    let mut out: Vec<Discovered> = found.into_values().collect();
    out.sort_by(|a, b| {
        (a.kind != "connect", &a.host, a.port).cmp(&(b.kind != "connect", &b.host, b.port))
    });
    Ok(out)
}
