use std::fmt;
use std::io;

/// Errors surfaced by the ADB client and daemon.
#[derive(Debug)]
pub enum AdbError {
    Io(io::Error),
    /// The adb server or device answered FAIL with a message.
    Adb(String),
    Protocol(String),
    MissingAdb(String),
    Timeout(String),
}

impl AdbError {
    pub fn protocol(msg: impl Into<String>) -> Self {
        AdbError::Protocol(msg.into())
    }
}

impl fmt::Display for AdbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdbError::Io(e) => write!(f, "io error: {e}"),
            AdbError::Adb(m) => write!(f, "{m}"),
            AdbError::Protocol(m) => write!(f, "adb protocol error: {m}"),
            AdbError::MissingAdb(m) => write!(f, "{m}"),
            AdbError::Timeout(m) => write!(f, "timed out: {m}"),
        }
    }
}

impl std::error::Error for AdbError {}

impl From<io::Error> for AdbError {
    fn from(e: io::Error) -> Self {
        AdbError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, AdbError>;
