use std::collections::VecDeque;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::Duration;
use url::{Host, Url};

pub const MAX_PLUGIN_LOGS: usize = 50;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_COVER_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

pub trait PluginHttpTransport: Send + Sync {
    fn send(&self, req: &HttpRequest) -> Result<HttpResponse, String>;
    fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, String>;
}

#[derive(Clone)]
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqTransport {
    pub fn new() -> Self {
        let ua = format!("Eclipse/{} (https://github.com/caly-sys/eclipse)", env!("CARGO_PKG_VERSION"));
        let agent = ureq::AgentBuilder::new()
            .timeout(HTTP_TIMEOUT)
            .user_agent(&ua)
            .build();
        Self { agent }
    }
}

impl PluginHttpTransport for UreqTransport {
    fn send(&self, req: &HttpRequest) -> Result<HttpResponse, String> {
        let method = req.method.trim().to_ascii_uppercase();
        if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "DELETE" | "HEAD") {
            return Err(format!("Unsupported HTTP method '{}'", req.method));
        }

        let mut request = self.agent.request(&method, &req.url);
        for (k, v) in &req.headers {
            request = request.set(k, v);
        }

        let result = if let Some(ref body) = req.body {
            request.send_string(body)
        } else {
            request.call()
        };

        let (status, resp) = match result {
            Ok(resp) => (resp.status(), resp),
            Err(ureq::Error::Status(code, resp)) => (code, resp),
            Err(ureq::Error::Transport(err)) => {
                return Err(format!("HTTP request failed: {err}"));
            }
        };

        let headers: Vec<(String, String)> = resp
            .headers_names()
            .into_iter()
            .filter_map(|name| resp.header(&name).map(|val| (name, val.to_string())))
            .collect();
        let body = resp
            .into_string()
            .map_err(|e| format!("Failed to read HTTP response body: {e}"))?;

        Ok(HttpResponse {
            status,
            body,
            headers,
        })
    }

    fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let resp = self
            .agent
            .get(url)
            .call()
            .map_err(|e| format!("HTTP fetch failed: {e}"))?;
        let mut buf = Vec::new();
        resp.into_reader()
            .take(MAX_COVER_BYTES)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Failed to read image bytes: {e}"))?;
        if buf.is_empty() {
            return Err("Downloaded empty image response".to_string());
        }
        Ok(buf)
    }
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let oct = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || (oct[0] == 100 && (oct[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
}

fn is_forbidden_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_forbidden_ipv4(mapped);
    }
    let segs = v6.segments();
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || (segs[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
        || (segs[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
}

fn host_matches_allowlist(host_lower: &str, allowed_hosts: &[String]) -> bool {
    allowed_hosts.iter().any(|entry| {
        let pattern = entry.trim().to_ascii_lowercase();
        if pattern.is_empty() || pattern == "*" {
            return false;
        }
        if let Some(suffix) = pattern.strip_prefix("*.") {
            !suffix.is_empty()
                && host_lower.len() > suffix.len() + 1
                && host_lower.ends_with(suffix)
                && host_lower.as_bytes()[host_lower.len() - suffix.len() - 1] == b'.'
        } else {
            host_lower == pattern
        }
    })
}

/// Validates an outgoing plugin URL: requires HTTPS, blocks loopback/LAN targets,
/// and verifies the host is explicitly declared in `[permissions].http_hosts`.
pub fn validate_http_url(raw_url: &str, allowed_hosts: &[String]) -> Result<Url, String> {
    let parsed = Url::parse(raw_url.trim())
        .map_err(|e| format!("Invalid plugin HTTP URL '{raw_url}': {e}"))?;

    if !parsed.scheme().eq_ignore_ascii_case("https") {
        return Err(format!(
            "Plugin HTTP requests must use https:// (got '{}://')",
            parsed.scheme()
        ));
    }

    let host = parsed
        .host()
        .ok_or_else(|| "Plugin HTTP URL is missing a host".to_string())?;

    let host_lower = match host {
        Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty()
                || lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
            {
                return Err(format!("Blocked local host '{lower}'"));
            }
            if let Ok(ip) = lower.parse::<IpAddr>() {
                if is_forbidden_ip(ip) {
                    return Err(format!("Blocked private/loopback IP '{ip}'"));
                }
            }
            lower
        }
        Host::Ipv4(v4) => {
            if is_forbidden_ipv4(v4) {
                return Err(format!("Blocked private/loopback IP '{v4}'"));
            }
            v4.to_string()
        }
        Host::Ipv6(v6) => {
            if is_forbidden_ipv6(v6) {
                return Err(format!("Blocked private/loopback IP '{v6}'"));
            }
            v6.to_string()
        }
    };

    if !host_matches_allowlist(&host_lower, allowed_hosts) {
        return Err(format!(
            "Host '{host_lower}' is not in [permissions].http_hosts"
        ));
    }

    Ok(parsed)
}

/// Validates a cover artwork URL returned by a metadata plugin against its `http_hosts`.
pub fn validate_cover_download_url(raw_url: &str, allowed_hosts: &[String]) -> Result<Url, String> {
    validate_http_url(raw_url, allowed_hosts)
}

/// Pure-Rust RFC 1321 MD5 returning 32-char lowercase hex (used by `eclipse.crypto.md5`).
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
        5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (
        0x6745_2301_u32,
        0xefcd_ab89_u32,
        0x98ba_dcfe_u32,
        0x1032_5476_u32,
    );

    let (chunks, _) = msg.as_chunks::<64>();
    for chunk in chunks {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            let off = i * 4;
            *w = u32::from_le_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }

        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a
                .wrapping_add(f)
                .wrapping_add(K[i])
                .wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }

        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());

    let mut out = String::with_capacity(32);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginLogEntry {
    pub level: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct PluginLogBuffer {
    entries: Mutex<VecDeque<PluginLogEntry>>,
}

impl PluginLogBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, level: &str, message: impl Into<String>) {
        let lvl = level.trim().to_ascii_uppercase();
        let lvl = if lvl.is_empty() {
            "INFO".to_string()
        } else {
            lvl
        };
        if let Ok(mut guard) = self.entries.lock() {
            if guard.len() >= MAX_PLUGIN_LOGS {
                guard.pop_front();
            }
            guard.push_back(PluginLogEntry {
                level: lvl,
                message: message.into(),
            });
        }
    }

    pub fn snapshot(&self) -> Vec<PluginLogEntry> {
        self.entries
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginTrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub filename: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginLyricsResult {
    pub synced_lrc: Option<String>,
    pub plain: Option<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginMetadataPatch {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<u32>,
    pub track_number: Option<u32>,
    pub cover_url: Option<String>,
    pub confidence: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginPresenceState {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u64,
    pub position_secs: u64,
    pub is_playing: bool,
    pub source: String,
    pub now_secs: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_md5_hex_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn test_validate_http_url_enforces_https_allowlist_and_blocks_private_ips() {
        let allowed = vec!["ws.audioscrobbler.com".to_string(), "*.musicbrainz.org".to_string()];

        assert!(validate_http_url("https://ws.audioscrobbler.com/2.0/", &allowed).is_ok());
        assert!(validate_http_url("https://beta.musicbrainz.org/ws/2/recording", &allowed).is_ok());

        // Reject HTTP, loopback, private LAN, and unlisted hosts
        assert!(validate_http_url("http://ws.audioscrobbler.com/2.0/", &allowed).is_err());
        assert!(validate_http_url("https://127.0.0.1/api", &["127.0.0.1".to_string()]).is_err());
        assert!(validate_http_url("https://localhost/api", &["localhost".to_string()]).is_err());
        assert!(validate_http_url("https://[::1]/api", &["[::1]".to_string()]).is_err());
        assert!(validate_http_url("https://192.168.1.10/api", &["192.168.1.10".to_string()]).is_err());
        assert!(validate_http_url("https://10.0.0.5/api", &["10.0.0.5".to_string()]).is_err());
        assert!(validate_http_url("https://evil.example.com/", &allowed).is_err());
    }
}
