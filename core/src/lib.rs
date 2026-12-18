//! ADB Manager core library: an ADB wire-protocol client plus a local HTTP/WebSocket
//! daemon that serves the embedded web UI (PWA) and the desktop app.

pub mod adb;
pub mod discover;
pub mod error;
pub mod protocol;
pub mod saved;
pub mod server;
pub mod testkit;

pub use error::{AdbError, Result};
