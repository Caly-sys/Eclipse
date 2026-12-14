use serde_json::{json, Map, Value};
#[cfg(windows)]
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

pub const IPC_OP_HANDSHAKE: u32 = 0;
pub const IPC_OP_FRAME: u32 = 1;
pub const IPC_OP_CLOSE: u32 = 2;

const MAX_IPC_FRAME_BYTES: usize = 64 * 1024;
const INITIAL_BACKOFF_SECS: u64 = 5;
const MAX_BACKOFF_SECS: u64 = 30;

/// Discord Rich Presence activity fields passed from Lua plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscordActivity {
    pub details: Option<String>,
    pub state: Option<String>,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
    pub small_image: Option<String>,
    pub small_text: Option<String>,
    pub start_timestamp: Option<i64>,
    pub end_timestamp: Option<i64>,
}

/// Encodes a Discord IPC frame: 4-byte LE opcode + 4-byte LE payload length + payload bytes.
pub fn encode_ipc_frame(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u32;
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn build_handshake_payload(client_id: &str) -> String {
    json!({
        "v": 1,
        "client_id": client_id,
    })
    .to_string()
}

pub fn build_set_activity_payload(
    pid: u32,
    activity: Option<&DiscordActivity>,
    nonce: &str,
) -> String {
    let activity_val = match activity {
        None => Value::Null,
        Some(act) => {
            let mut obj = Map::new();
            if let Some(ref d) = act.details {
                if !d.trim().is_empty() {
                    obj.insert("details".to_string(), Value::String(d.clone()));
                }
            }
            if let Some(ref s) = act.state {
                if !s.trim().is_empty() {
                    obj.insert("state".to_string(), Value::String(s.clone()));
                }
            }

            let mut assets = Map::new();
            if let Some(ref img) = act.large_image {
                if !img.trim().is_empty() {
                    assets.insert("large_image".to_string(), Value::String(img.clone()));
                }
            }
            if let Some(ref txt) = act.large_text {
                if !txt.trim().is_empty() {
                    assets.insert("large_text".to_string(), Value::String(txt.clone()));
                }
            }
            if let Some(ref img) = act.small_image {
                if !img.trim().is_empty() {
                    assets.insert("small_image".to_string(), Value::String(img.clone()));
                }
            }
            if let Some(ref txt) = act.small_text {
                if !txt.trim().is_empty() {
                    assets.insert("small_text".to_string(), Value::String(txt.clone()));
                }
            }
            if !assets.is_empty() {
                obj.insert("assets".to_string(), Value::Object(assets));
            }

            let mut timestamps = Map::new();
            if let Some(start) = act.start_timestamp {
                timestamps.insert("start".to_string(), json!(start));
            }
            if let Some(end) = act.end_timestamp {
                timestamps.insert("end".to_string(), json!(end));
            }
            if !timestamps.is_empty() {
                obj.insert("timestamps".to_string(), Value::Object(timestamps));
            }

            Value::Object(obj)
        }
    };

    json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": pid,
            "activity": activity_val,
        },
        "nonce": nonce,
    })
    .to_string()
}

/// Transport abstraction so Lua `eclipse.discord.*` can be unit-tested offline.
pub trait DiscordIpcTransport: Send {
    /// Connects (or reuses an existing connection) to Discord IPC for `client_id`.
    /// Returns `Ok(true)` if connected, `Ok(false)` if Discord is not running or backing off.
    fn connect(&mut self, client_id: &str) -> Result<bool, String>;
    fn set_activity(&mut self, activity: &DiscordActivity) -> Result<(), String>;
    fn clear_activity(&mut self) -> Result<(), String>;
    fn disconnect(&mut self);
}

trait PipeStream: Read + Write + Send {}
impl<T: Read + Write + Send> PipeStream for T {}

/// Lightweight native Discord IPC client over Windows named pipes or Unix domain sockets.
pub struct NativeDiscordIpc {
    stream: Option<Box<dyn PipeStream>>,
    client_id: Option<String>,
    nonce_seq: u64,
    next_retry_at: Option<Instant>,
    backoff_secs: u64,
}

impl Default for NativeDiscordIpc {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeDiscordIpc {
    pub fn new() -> Self {
        Self {
            stream: None,
            client_id: None,
            nonce_seq: 0,
            next_retry_at: None,
            backoff_secs: INITIAL_BACKOFF_SECS,
        }
    }

    fn next_nonce(&mut self) -> String {
        self.nonce_seq = self.nonce_seq.wrapping_add(1);
        format!("eclipse-{}", self.nonce_seq)
    }

    fn record_backoff(&mut self) {
        self.stream = None;
        self.next_retry_at = Some(Instant::now() + Duration::from_secs(self.backoff_secs));
        self.backoff_secs = (self.backoff_secs.saturating_mul(2)).min(MAX_BACKOFF_SECS);
    }

    fn reset_backoff(&mut self) {
        self.next_retry_at = None;
        self.backoff_secs = INITIAL_BACKOFF_SECS;
    }

    fn write_and_flush(&mut self, opcode: u32, payload: &[u8]) -> std::io::Result<()> {
        let Some(ref mut stream) = self.stream else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "Discord IPC not connected",
            ));
        };
        let frame = encode_ipc_frame(opcode, payload);
        stream.write_all(&frame)?;
        stream.flush()
    }

    fn read_reply_best_effort(&mut self) -> std::io::Result<()> {
        let Some(ref mut stream) = self.stream else {
            return Ok(());
        };
        let mut header = [0u8; 8];
        stream.read_exact(&mut header)?;
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if len > 0 && len <= MAX_IPC_FRAME_BYTES {
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body)?;
        }
        Ok(())
    }

    fn try_connect_now(&mut self, client_id: &str) -> bool {
        let Some(stream) = open_native_ipc_stream() else {
            return false;
        };
        self.stream = Some(stream);
        let handshake = build_handshake_payload(client_id);
        if self
            .write_and_flush(IPC_OP_HANDSHAKE, handshake.as_bytes())
            .is_err()
        {
            self.stream = None;
            return false;
        }
        if self.read_reply_best_effort().is_err() {
            self.stream = None;
            return false;
        }
        self.client_id = Some(client_id.to_string());
        self.reset_backoff();
        true
    }
}

impl DiscordIpcTransport for NativeDiscordIpc {
    fn connect(&mut self, client_id: &str) -> Result<bool, String> {
        let trimmed = client_id.trim();
        if trimmed.is_empty() {
            return Err("Discord client_id must not be empty".to_string());
        }

        if self.stream.is_some() && self.client_id.as_deref() == Some(trimmed) {
            return Ok(true);
        }

        if self.stream.is_some() {
            self.disconnect();
        }

        if let Some(retry_at) = self.next_retry_at {
            if Instant::now() < retry_at {
                return Ok(false);
            }
        }

        if self.try_connect_now(trimmed) {
            Ok(true)
        } else {
            self.record_backoff();
            Ok(false)
        }
    }

    fn set_activity(&mut self, activity: &DiscordActivity) -> Result<(), String> {
        if self.stream.is_none() {
            let Some(cid) = self.client_id.clone() else {
                return Ok(());
            };
            if !self.connect(&cid)? {
                return Ok(());
            }
        }

        let nonce = self.next_nonce();
        let payload = build_set_activity_payload(std::process::id(), Some(activity), &nonce);
        if self.write_and_flush(IPC_OP_FRAME, payload.as_bytes()).is_err() {
            self.record_backoff();
        }
        Ok(())
    }

    fn clear_activity(&mut self) -> Result<(), String> {
        if self.stream.is_none() {
            return Ok(());
        }
        let nonce = self.next_nonce();
        let payload = build_set_activity_payload(std::process::id(), None, &nonce);
        if self.write_and_flush(IPC_OP_FRAME, payload.as_bytes()).is_err() {
            self.record_backoff();
        }
        Ok(())
    }

    fn disconnect(&mut self) {
        if self.stream.is_some() {
            let _ = self.clear_activity();
            let _ = self.write_and_flush(IPC_OP_CLOSE, b"{}");
        }
        self.stream = None;
    }
}

#[cfg(windows)]
fn open_native_ipc_stream() -> Option<Box<dyn PipeStream>> {
    for slot in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{slot}");
        if let Ok(pipe) = OpenOptions::new().read(true).write(true).open(&path) {
            return Some(Box::new(pipe));
        }
    }
    None
}

#[cfg(unix)]
fn open_native_ipc_stream() -> Option<Box<dyn PipeStream>> {
    use std::os::unix::net::UnixStream;
    let candidates = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"];
    let mut dirs: Vec<String> = candidates
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .filter(|v| !v.trim().is_empty())
        .collect();
    dirs.push("/tmp".to_string());

    for dir in dirs {
        for slot in 0..10 {
            let path = std::path::Path::new(&dir).join(format!("discord-ipc-{slot}"));
            if let Ok(stream) = UnixStream::connect(&path) {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                return Some(Box::new(stream));
            }
        }
    }
    None
}

#[cfg(not(any(windows, unix)))]
fn open_native_ipc_stream() -> Option<Box<dyn PipeStream>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_ipc_frame_layout() {
        let payload = br#"{"v":1}"#;
        let frame = encode_ipc_frame(IPC_OP_FRAME, payload);
        assert_eq!(&frame[0..4], &1u32.to_le_bytes());
        assert_eq!(&frame[4..8], &(payload.len() as u32).to_le_bytes());
        assert_eq!(&frame[8..], payload);
    }

    #[test]
    fn test_build_set_activity_payload_active_and_clear() {
        let act = DiscordActivity {
            details: Some("Midnight City".to_string()),
            state: Some("M83 - Hurry Up".to_string()),
            large_image: Some("eclipse".to_string()),
            large_text: Some("Eclipse".to_string()),
            small_image: None,
            small_text: None,
            start_timestamp: Some(1000),
            end_timestamp: Some(1240),
        };
        let json_str = build_set_activity_payload(42, Some(&act), "n1");
        let v: Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(v["cmd"], "SET_ACTIVITY");
        assert_eq!(v["args"]["pid"], 42);
        assert_eq!(v["args"]["activity"]["details"], "Midnight City");
        assert_eq!(v["args"]["activity"]["state"], "M83 - Hurry Up");
        assert_eq!(v["args"]["activity"]["assets"]["large_image"], "eclipse");
        assert_eq!(v["args"]["activity"]["timestamps"]["start"], 1000);
        assert_eq!(v["args"]["activity"]["timestamps"]["end"], 1240);
        assert_eq!(v["nonce"], "n1");

        let clear_str = build_set_activity_payload(42, None, "n2");
        let cv: Value = serde_json::from_str(&clear_str).unwrap();
        assert_eq!(cv["cmd"], "SET_ACTIVITY");
        assert!(cv["args"]["activity"].is_null());
        assert_eq!(cv["nonce"], "n2");
    }
}
