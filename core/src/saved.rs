//! User-saved devices: a small JSON list stored in the app data directory.
//! Nothing is shipped populated; each installation keeps its own list.

use crate::adb::app_data_dir;
use crate::error::{AdbError, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_port() -> u16 {
    5555
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedDevice {
    pub name: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
}

impl SavedDevice {
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

pub fn saved_path() -> PathBuf {
    app_data_dir().join("saved-devices.json")
}

/// Splits "host", "host:port" or "[v6]:port" into host and port (default 5555).
pub fn parse_address(input: &str) -> Option<(String, u16)> {
    let text = input.trim();
    if text.is_empty() || text.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    let valid_host = |h: &str| {
        !h.is_empty()
            && h.len() < 255
            && h.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._:".contains(c))
    };
    if let Some(rest) = text.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None => default_port(),
        };
        return valid_host(host).then(|| (host.to_string(), port));
    }
    if text.matches(':').count() == 1 {
        let (host, port) = text.rsplit_once(':')?;
        if let Ok(port) = port.parse::<u16>() {
            return valid_host(host).then(|| (host.to_string(), port));
        }
    }
    valid_host(text).then(|| (text.to_string(), default_port()))
}

pub fn load() -> Result<Vec<SavedDevice>> {
    let path = saved_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(AdbError::Io(e)),
    };
    serde_json::from_str(&text)
        .map_err(|e| AdbError::protocol(format!("{} is not valid: {e}", path.display())))
}

fn store(list: &[SavedDevice]) -> Result<()> {
    let path = saved_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(list)
        .map_err(|e| AdbError::protocol(format!("cannot serialize saved devices: {e}")))?;
    std::fs::write(&path, text)?;
    Ok(())
}

/// Adds a device (or renames an existing host:port entry) and returns the list.
pub fn add(name: &str, address: &str) -> Result<Vec<SavedDevice>> {
    let (host, port) = parse_address(address)
        .ok_or_else(|| AdbError::protocol("enter a device address like 192.168.1.50"))?;
    let name = name.trim();
    let mut list = load()?;
    if let Some(existing) = list.iter_mut().find(|d| d.host == host && d.port == port) {
        if !name.is_empty() {
            existing.name = name.to_string();
        }
    } else {
        list.push(SavedDevice {
            name: if name.is_empty() {
                host.to_string()
            } else {
                name.to_string()
            },
            host,
            port,
        });
    }
    store(&list)?;
    Ok(list)
}

pub fn remove(address: &str) -> Result<Vec<SavedDevice>> {
    let Some((host, port)) = parse_address(address) else {
        return Err(AdbError::protocol("invalid address"));
    };
    let mut list = load()?;
    list.retain(|d| !(d.host == host && d.port == port));
    store(&list)?;
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses() {
        assert_eq!(
            parse_address("192.168.1.5"),
            Some(("192.168.1.5".into(), 5555))
        );
        assert_eq!(
            parse_address("192.168.1.5:5556"),
            Some(("192.168.1.5".into(), 5556))
        );
        assert_eq!(
            parse_address("[fe80::1]:5557"),
            Some(("fe80::1".into(), 5557))
        );
        assert_eq!(
            parse_address(" [fe80::1]:5557 "),
            Some(("fe80::1".into(), 5557))
        );
        assert_eq!(parse_address("tv.local"), Some(("tv.local".into(), 5555)));
        assert_eq!(parse_address(""), None);
        assert_eq!(parse_address("bad host"), None);
    }
}
