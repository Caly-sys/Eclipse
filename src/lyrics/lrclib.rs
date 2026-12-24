use crate::lyrics::lrc::{LyricLine, Lyrics};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const LRCLIB_BASE_URL: &str = "https://lrclib.net";
pub const USER_AGENT: &str = concat!("Eclipse/", env!("CARGO_PKG_VERSION"), " (Desktop)");
pub const MAX_AUTO_SYNCED_DURATION_DIFF_SECS: f64 = 30.0;
pub const MAX_PICKER_CANDIDATES: usize = 20;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(8);

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrclibRecord {
    pub id: u64,
    pub name: Option<String>,
    pub track_name: String,
    pub artist_name: String,
    pub album_name: Option<String>,
    pub duration: Option<f64>,
    #[serde(default)]
    pub instrumental: bool,
    pub plain_lyrics: Option<String>,
    pub synced_lyrics: Option<String>,
}

impl LrclibRecord {
    pub fn has_synced(&self) -> bool {
        self.synced_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn has_plain(&self) -> bool {
        self.plain_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn to_lyrics(&self) -> Lyrics {
        if self.instrumental {
            return Lyrics {
                lines: vec![LyricLine {
                    timestamp_ms: 0,
                    text: "Instrumental".to_string(),
                }],
                is_synced: false,
                source: "LRCLIB (Instrumental)".to_string(),
            };
        }

        if let Some(ref synced) = self.synced_lyrics {
            if !synced.trim().is_empty() {
                return Lyrics::parse(synced, "LRCLIB (Synced)");
            }
        }

        if let Some(ref plain) = self.plain_lyrics {
            if !plain.trim().is_empty() {
                return Lyrics::parse(plain, "LRCLIB (Plain)");
            }
        }

        Lyrics {
            lines: Vec::new(),
            is_synced: false,
            source: "LRCLIB (Empty)".to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrclibCandidate {
    pub id: u64,
    #[serde(default)]
    pub track_name: String,
    #[serde(default)]
    pub artist_name: String,
    #[serde(default)]
    pub album_name: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub instrumental: bool,
    #[serde(default)]
    pub has_word_sync: bool,
    #[serde(default)]
    pub has_plain_lyrics: bool,
    #[serde(default)]
    pub has_synced_lyrics: bool,
    #[serde(default)]
    pub has_lyricsfile: bool,
    /// Cached full payload when sourced from `/api/search` (v1) or `/api/get`
    /// so applying the candidate avoids a redundant `/api/get/{id}` call.
    #[serde(skip)]
    pub full_record: Option<LrclibRecord>,
}

impl LrclibCandidate {
    pub fn from_record(rec: LrclibRecord) -> Self {
        let track_name = if !rec.track_name.trim().is_empty() {
            rec.track_name.clone()
        } else {
            rec.name.clone().unwrap_or_default()
        };
        let has_synced_lyrics = rec.has_synced();
        let has_plain_lyrics = rec.has_plain();
        let album_name = rec.album_name.as_deref().and_then(normalize_optional_meta);

        Self {
            id: rec.id,
            track_name,
            artist_name: rec.artist_name.clone(),
            album_name,
            duration: rec.duration,
            instrumental: rec.instrumental,
            has_word_sync: false,
            has_plain_lyrics,
            has_synced_lyrics,
            has_lyricsfile: false,
            full_record: Some(rec),
        }
    }

    pub fn display_title(&self) -> &str {
        if !self.track_name.trim().is_empty() {
            self.track_name.trim()
        } else if let Some(ref rec) = self.full_record {
            rec.name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Unknown Title")
        } else {
            "Unknown Title"
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedQuery {
    pub raw_title: String,
    pub raw_artist: String,
    pub raw_album: Option<String>,
    pub title: String,
    pub artist: String,
    pub primary_title: Option<String>,
}

impl SanitizedQuery {
    /// Clean pre-filled search string for the manual picker (`artist - title`, or just `title`).
    pub fn default_picker_query(&self) -> String {
        match (self.artist.is_empty(), self.title.is_empty()) {
            (false, false) => format!("{} - {}", self.artist, self.title),
            (true, false) => self.title.clone(),
            (false, true) => self.artist.clone(),
            (true, true) => String::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AutoLookupResult {
    pub winner: Option<LrclibRecord>,
    pub candidates: Vec<LrclibCandidate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchApiVersion {
    V2,
    V1,
}

/// Type-safe LRCLIB search parameters: `q` can never be combined with structured params.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LrclibSearchParams<'a> {
    Structured {
        track_name: &'a str,
        artist_name: Option<&'a str>,
    },
    Keyword {
        q: &'a str,
    },
}

#[derive(Debug)]
enum HttpError {
    NotFound,
    ClientStatus(u16),
    ServerStatus(u16),
    Deserialize(String),
    Transport(String),
}

impl HttpError {
    fn to_user_message(&self) -> String {
        match self {
            Self::NotFound => "HTTP 404 Not Found".to_string(),
            Self::ClientStatus(code) => format!("HTTP {code}"),
            Self::ServerStatus(code) => format!("LRCLIB temporarily unavailable (HTTP {code})"),
            Self::Deserialize(e) => format!("Invalid LRCLIB response: {e}"),
            Self::Transport(e) => format!("Network error: {e}"),
        }
    }
}

fn build_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
}

/// Parse an HTTP `Retry-After` header into a bounded `1..=2` second backoff delay.
pub fn parse_retry_after_secs(header: Option<&str>) -> u64 {
    header
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|secs| secs.clamp(1, 2))
        .unwrap_or(1)
}

fn get_json_with_retry<T: serde::de::DeserializeOwned>(
    agent: &ureq::Agent,
    url: &str,
) -> Result<T, HttpError> {
    for attempt in 0..2 {
        match agent.get(url).call() {
            Ok(res) => {
                return res
                    .into_json::<T>()
                    .map_err(|e| HttpError::Deserialize(e.to_string()));
            }
            Err(ureq::Error::Status(404, _)) => return Err(HttpError::NotFound),
            Err(ureq::Error::Status(code @ (429 | 503), res)) => {
                if attempt == 0 {
                    let delay = parse_retry_after_secs(res.header("Retry-After"));
                    std::thread::sleep(Duration::from_secs(delay));
                    continue;
                }
                return Err(HttpError::ServerStatus(code));
            }
            Err(ureq::Error::Status(code, _)) if (400..500).contains(&code) => {
                return Err(HttpError::ClientStatus(code));
            }
            Err(ureq::Error::Status(code, _)) => return Err(HttpError::ServerStatus(code)),
            Err(ureq::Error::Transport(e)) => return Err(HttpError::Transport(e.to_string())),
        }
    }
    Err(HttpError::ServerStatus(503))
}

fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn trim_trailing_separators(s: &str) -> String {
    let mut cur = s.trim();
    loop {
        let next = cur
            .trim_end_matches(|c: char| {
                c.is_whitespace() || matches!(c, '-' | '|' | '/' | '\u{2013}' | '\u{2014}')
            })
            .trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, '-' | '|' | '/' | '\u{2013}' | '\u{2014}')
            });
        if next.len() == cur.len() {
            break;
        }
        cur = next;
    }
    collapse_whitespace(cur)
}

/// Normalize optional metadata, mapping placeholders like `"Unknown Album"` / `"Unknown Artist"` to `None`.
pub fn normalize_optional_meta(value: &str) -> Option<String> {
    let collapsed = collapse_whitespace(value);
    if collapsed.is_empty() {
        return None;
    }
    let lower = collapsed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "unknown"
            | "unknown album"
            | "unknown artist"
            | "unknown title"
            | "[unknown]"
            | "<unknown>"
            | "n/a"
            | "none"
    ) {
        return None;
    }
    Some(collapsed)
}

fn is_noisy_bracket_tag(inner_raw: &str) -> bool {
    let inner = collapse_whitespace(inner_raw).to_ascii_lowercase();
    if inner.is_empty() {
        return true;
    }
    if matches!(
        inner.as_str(),
        "mv" | "m/v"
            | "pv"
            | "official"
            | "official video"
            | "official mv"
            | "official m/v"
            | "official music video"
            | "music video"
            | "official audio"
            | "lyric video"
            | "lyrics video"
            | "official lyric video"
            | "official lyrics video"
            | "visualizer"
            | "official visualizer"
            | "audio"
            | "video"
            | "explicit"
            | "clean"
            | "hd"
            | "4k"
            | "topic"
    ) {
        return true;
    }
    if inner.starts_with("feat.")
        || inner.starts_with("feat ")
        || inner.starts_with("ft.")
        || inner.starts_with("ft ")
        || inner.starts_with("featuring ")
        || inner.starts_with("with ")
    {
        return true;
    }
    [
        "remaster",
        "official video",
        "official mv",
        "official m/v",
        "music video",
        "official audio",
        "lyric video",
        "lyrics video",
        "official lyric",
        "visualizer",
        "radio edit",
        "album version",
        "explicit",
    ]
    .iter()
    .any(|kw| inner.contains(kw))
}

fn is_noisy_trailing_tail(tail_raw: &str) -> bool {
    let tail = collapse_whitespace(tail_raw).to_ascii_lowercase();
    if tail.is_empty() {
        return true;
    }
    if matches!(
        tail.as_str(),
        "mv" | "m/v"
            | "pv"
            | "official"
            | "official video"
            | "official mv"
            | "official m/v"
            | "music video"
            | "official audio"
            | "lyric video"
            | "lyrics video"
            | "visualizer"
            | "topic"
    ) {
        return true;
    }
    if tail.ends_with(" mv") || tail.ends_with(" m/v") {
        return true;
    }
    [
        "remaster",
        "official video",
        "official mv",
        "official m/v",
        "music video",
        "official audio",
        "lyric video",
        "lyrics video",
        "visualizer",
        "explicit",
        "radio edit",
        "album version",
    ]
    .iter()
    .any(|kw| tail.contains(kw))
}

/// Strip noisy artist channel suffixes such as `(Topic)` / `- Topic` and map placeholders to `""`.
pub fn clean_artist_for_search(artist: &str) -> String {
    let Some(mut s) = normalize_optional_meta(artist) else {
        return String::new();
    };
    loop {
        let prev = s.clone();
        for (open, close) in [('(', ')'), ('[', ']'), ('\u{FF08}', '\u{FF09}'), ('\u{3010}', '\u{3011}')] {
            if s.ends_with(close) {
                if let Some(idx) = s.rfind(open) {
                    let inner = &s[idx + open.len_utf8()..s.len() - close.len_utf8()];
                    if collapse_whitespace(inner).eq_ignore_ascii_case("topic") {
                        s = s[..idx].trim_end().to_string();
                    }
                }
            }
        }
        for sep in [" - ", " | ", " \u{2013} ", " \u{2014} "] {
            if let Some(idx) = s.rfind(sep) {
                let tail = &s[idx + sep.len()..];
                if collapse_whitespace(tail).eq_ignore_ascii_case("topic") {
                    s = s[..idx].trim_end().to_string();
                }
            }
        }
        s = trim_trailing_separators(&s);
        if s == prev {
            break;
        }
    }
    s
}

/// Strip common video/edition/feature suffixes (`- MV`, `[Official Video]`, `(feat. ...)`,
/// `(202X Remaster)`, etc.) while preserving core titles including Japanese/CJK text.
pub fn clean_track_title_for_search(title: &str) -> String {
    let raw_collapsed = collapse_whitespace(title);
    if raw_collapsed.is_empty() {
        return String::new();
    }

    let mut s = raw_collapsed.clone();
    loop {
        let prev = s.clone();
        for (open, close) in [('(', ')'), ('[', ']'), ('\u{FF08}', '\u{FF09}'), ('\u{3010}', '\u{3011}')] {
            if s.ends_with(close) {
                if let Some(idx) = s.rfind(open) {
                    let inner = &s[idx + open.len_utf8()..s.len() - close.len_utf8()];
                    if is_noisy_bracket_tag(inner) {
                        s = s[..idx].trim_end().to_string();
                    }
                }
            }
        }
        for sep in [" - ", " | ", " \u{2013} ", " \u{2014} "] {
            if let Some(idx) = s.rfind(sep) {
                let tail = &s[idx + sep.len()..];
                if is_noisy_trailing_tail(tail) {
                    s = s[..idx].trim_end().to_string();
                }
            }
        }
        s = trim_trailing_separators(&s);
        if s == prev {
            break;
        }
    }

    if s.is_empty() {
        raw_collapsed
    } else {
        s
    }
}

/// Extract a secondary primary-title segment for titles split by ` / ` or ` - `
/// (e.g. `Kanji / Romaji` or `Song - Artist`), used only when full cleaned searches return empty.
pub fn extract_primary_title(cleaned_title: &str) -> Option<String> {
    for sep in [" / ", " - ", " \u{2013} ", " \u{2014} "] {
        if let Some((head, _)) = cleaned_title.split_once(sep) {
            let trimmed = trim_trailing_separators(head);
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(cleaned_title) {
                return Some(trimmed);
            }
        }
    }
    None
}

pub fn sanitize_query(artist: &str, title: &str, album: &str) -> SanitizedQuery {
    let raw_title = collapse_whitespace(title);
    let raw_artist = normalize_optional_meta(artist).unwrap_or_default();
    let raw_album = normalize_optional_meta(album);
    let cleaned_title = clean_track_title_for_search(&raw_title);
    let cleaned_artist = clean_artist_for_search(&raw_artist);
    let primary_title = extract_primary_title(&cleaned_title);

    SanitizedQuery {
        raw_title,
        raw_artist,
        raw_album,
        title: cleaned_title,
        artist: cleaned_artist,
        primary_title,
    }
}

pub fn build_get_url(
    base_url: &str,
    artist: &str,
    title: &str,
    album: Option<&str>,
    duration_secs: f64,
) -> Option<String> {
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return None;
    }

    let mut url = format!("{}/api/get?track_name={}", base_url, urlencoding(clean_title));
    if let Some(clean_artist) = normalize_optional_meta(artist) {
        url.push_str(&format!("&artist_name={}", urlencoding(&clean_artist)));
    }
    if let Some(clean_album) = album.and_then(normalize_optional_meta) {
        url.push_str(&format!("&album_name={}", urlencoding(&clean_album)));
    }
    if duration_secs.is_finite() {
        let dur_int = duration_secs.round() as i64;
        if (1..=3600).contains(&dur_int) {
            url.push_str(&format!("&duration={dur_int}"));
        }
    }
    Some(url)
}

pub fn build_search_url(
    base_url: &str,
    version: SearchApiVersion,
    params: &LrclibSearchParams<'_>,
) -> Option<String> {
    let path = match version {
        SearchApiVersion::V2 => "/api/v2/search",
        SearchApiVersion::V1 => "/api/search",
    };

    match params {
        LrclibSearchParams::Structured {
            track_name,
            artist_name,
        } => {
            let t = track_name.trim();
            let a = artist_name.and_then(normalize_optional_meta);
            match (t.is_empty(), a) {
                (false, Some(artist)) => Some(format!(
                    "{base_url}{path}?track_name={}&artist_name={}",
                    urlencoding(t),
                    urlencoding(&artist)
                )),
                (false, None) => Some(format!("{base_url}{path}?track_name={}", urlencoding(t))),
                (true, Some(artist)) => {
                    Some(format!("{base_url}{path}?artist_name={}", urlencoding(&artist)))
                }
                (true, None) => None,
            }
        }
        LrclibSearchParams::Keyword { q } => {
            let trimmed = collapse_whitespace(q);
            if trimmed.is_empty() {
                None
            } else {
                Some(format!("{base_url}{path}?q={}", urlencoding(&trimmed)))
            }
        }
    }
}

pub fn parse_v2_candidates_json(json: &str) -> Result<Vec<LrclibCandidate>, String> {
    let mut candidates: Vec<LrclibCandidate> =
        serde_json::from_str(json).map_err(|e| format!("v2 JSON parse failed: {e}"))?;
    for c in &mut candidates {
        c.album_name = c.album_name.as_deref().and_then(normalize_optional_meta);
    }
    Ok(candidates)
}

pub fn parse_v1_candidates_json(json: &str) -> Result<Vec<LrclibCandidate>, String> {
    let records: Vec<LrclibRecord> =
        serde_json::from_str(json).map_err(|e| format!("v1 JSON parse failed: {e}"))?;
    Ok(records
        .into_iter()
        .map(LrclibCandidate::from_record)
        .collect())
}

pub fn lyrics_cache_dir() -> PathBuf {
    let dir = crate::config::app_data_dir().join("lyrics_cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn lyrics_cache_path(track_path: &Path) -> PathBuf {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    track_path.to_string_lossy().hash(&mut hasher);
    let hash = hasher.finish();
    lyrics_cache_dir().join(format!("{:016x}.lrc", hash))
}

/// Write a file atomically via a temp sibling `.tmp` file + rename.
/// `LibraryWatcher` ignores `.tmp` and `.lrc` extensions, so this never triggers a rescan.
pub fn write_file_atomic(target: &Path, content: &str) -> std::io::Result<()> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("lyrics.lrc");
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(
        ".{file_name}.eclipse_{}_{}.tmp",
        std::process::id(),
        seq
    ));

    if let Err(err) = std::fs::write(&tmp_path, content) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp_path, target) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

pub fn save_to_cache(track_path: &Path, content: &str) {
    if content.trim().is_empty() {
        return;
    }
    let path = lyrics_cache_path(track_path);
    let _ = write_file_atomic(&path, content);
}

pub fn load_from_cache(track_path: &Path) -> Option<String> {
    let path = lyrics_cache_path(track_path);
    if path.exists() {
        if let Ok(content) = std::fs::read_to_string(&path) {
            if !content.trim().is_empty() {
                return Some(content);
            }
        }
    }

    if let Some(stem) = track_path.file_stem().and_then(|s| s.to_str()) {
        let clean: String = stem
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let stem_path = lyrics_cache_dir().join(format!("{}.lrc", clean.trim()));
        if stem_path.exists() {
            if let Ok(content) = std::fs::read_to_string(&stem_path) {
                if !content.trim().is_empty() {
                    return Some(content);
                }
            }
        }
    }

    None
}

pub fn sidecar_lrc_path(track_path: &Path) -> Option<PathBuf> {
    if track_path.is_file() {
        Some(track_path.with_extension("lrc"))
    } else {
        None
    }
}

fn existing_sidecar_is_synced(sidecar: &Path) -> bool {
    if !sidecar.is_file() {
        return false;
    }
    std::fs::read_to_string(sidecar)
        .ok()
        .is_some_and(|raw| Lyrics::parse(&raw, "Local .lrc").is_synced)
}

pub fn record_raw_content(record: &LrclibRecord) -> Option<String> {
    if let Some(ref synced) = record.synced_lyrics {
        if !synced.trim().is_empty() {
            return Some(synced.clone());
        }
    }
    if let Some(ref plain) = record.plain_lyrics {
        if !plain.trim().is_empty() {
            return Some(plain.clone());
        }
    }
    if record.instrumental {
        return Some("[00:00.00] Instrumental\n".to_string());
    }
    None
}

/// Apply a fetched record to disk cache and (optionally) write the local `.lrc` sidecar atomically.
/// During automatic lookup (`overwrite_existing_sidecar = false`), an existing local synced `.lrc`
/// is preserved and only synced records are written to disk sidecars.
/// During explicit manual selection (`overwrite_existing_sidecar = true`), the sidecar is overwritten atomically.
pub fn apply_and_cache_record_with_policy(
    track_path: &Path,
    record: &LrclibRecord,
    save_lrc_locally: bool,
    overwrite_existing_sidecar: bool,
) -> Lyrics {
    let content = record_raw_content(record);

    if let Some(ref text) = content {
        save_to_cache(track_path, text);
        if save_lrc_locally && !text.trim().is_empty() && (record.has_synced() || overwrite_existing_sidecar) {
            if let Some(sidecar) = sidecar_lrc_path(track_path) {
                let should_write =
                    overwrite_existing_sidecar || !existing_sidecar_is_synced(&sidecar);
                if should_write {
                    let _ = write_file_atomic(&sidecar, text);
                }
            }
        }
    }
    record.to_lyrics()
}

pub fn apply_and_cache_record(
    track_path: &Path,
    record: &LrclibRecord,
    save_lrc_locally: bool,
) -> Lyrics {
    apply_and_cache_record_with_policy(track_path, record, save_lrc_locally, false)
}

pub fn fetch_by_id(id: u64) -> Result<LrclibRecord, String> {
    let agent = build_http_agent();
    fetch_by_id_with_agent(&agent, id)
}

fn fetch_by_id_with_agent(agent: &ureq::Agent, id: u64) -> Result<LrclibRecord, String> {
    let url = format!("{LRCLIB_BASE_URL}/api/get/{id}");
    get_json_with_retry::<LrclibRecord>(agent, &url).map_err(|e| e.to_user_message())
}

pub fn hydrate_candidate(candidate: &LrclibCandidate) -> Result<LrclibRecord, String> {
    if let Some(ref rec) = candidate.full_record {
        return Ok(rec.clone());
    }
    fetch_by_id(candidate.id)
}

pub fn search_candidates(params: &LrclibSearchParams<'_>) -> Result<Vec<LrclibCandidate>, String> {
    let agent = build_http_agent();
    search_candidates_with_agent(&agent, params)
}

fn search_candidates_with_agent(
    agent: &ureq::Agent,
    params: &LrclibSearchParams<'_>,
) -> Result<Vec<LrclibCandidate>, String> {
    let Some(v2_url) = build_search_url(LRCLIB_BASE_URL, SearchApiVersion::V2, params) else {
        return Ok(Vec::new());
    };

    match get_json_with_retry::<Vec<LrclibCandidate>>(agent, &v2_url) {
        Ok(mut list) => {
            for c in &mut list {
                c.album_name = c.album_name.as_deref().and_then(normalize_optional_meta);
            }
            Ok(list)
        }
        Err(HttpError::NotFound | HttpError::ClientStatus(_) | HttpError::Deserialize(_)) => {
            let Some(v1_url) = build_search_url(LRCLIB_BASE_URL, SearchApiVersion::V1, params)
            else {
                return Ok(Vec::new());
            };
            let records = get_json_with_retry::<Vec<LrclibRecord>>(agent, &v1_url)
                .map_err(|e| e.to_user_message())?;
            Ok(records
                .into_iter()
                .map(LrclibCandidate::from_record)
                .collect())
        }
        Err(err) => Err(err.to_user_message()),
    }
}

pub fn fetch_exact(
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: f64,
) -> Option<LrclibRecord> {
    let agent = build_http_agent();
    fetch_exact_with_agent(&agent, artist, title, Some(album), duration_secs)
}

fn fetch_exact_with_agent(
    agent: &ureq::Agent,
    artist: &str,
    title: &str,
    album: Option<&str>,
    duration_secs: f64,
) -> Option<LrclibRecord> {
    let url = build_get_url(LRCLIB_BASE_URL, artist, title, album, duration_secs)?;
    get_json_with_retry::<LrclibRecord>(agent, &url).ok()
}

fn normalized_tokens(text: &str) -> HashSet<String> {
    let mut tokens = HashSet::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            tokens.insert(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.insert(cur);
    }
    tokens
}

fn text_similarity_score(query_clean: &str, cand_clean: &str, max_overlap: i32, exact_bonus: i32) -> i32 {
    if query_clean.is_empty() || cand_clean.is_empty() {
        return 0;
    }
    let q_lower = query_clean.to_lowercase();
    let c_lower = cand_clean.to_lowercase();
    if q_lower == c_lower {
        return max_overlap + exact_bonus;
    }

    let q_tokens = normalized_tokens(&q_lower);
    let c_tokens = normalized_tokens(&c_lower);
    if q_tokens.is_empty() || c_tokens.is_empty() {
        return 0;
    }
    let matched = q_tokens.intersection(&c_tokens).count() as f64;
    let denom = q_tokens.len().max(c_tokens.len()) as f64;
    let mut score = ((matched / denom) * max_overlap as f64).round() as i32;

    if c_lower.contains(&q_lower) || q_lower.contains(&c_lower) {
        score = score.max((max_overlap as f64 * 0.65).round() as i32);
    }
    score
}

pub fn is_auto_selectable_synced(candidate: &LrclibCandidate, target_duration: f64) -> bool {
    if !candidate.has_synced_lyrics {
        return false;
    }
    if target_duration > 0.0 {
        if let Some(dur) = candidate.duration {
            return (dur - target_duration).abs() <= MAX_AUTO_SYNCED_DURATION_DIFF_SECS;
        }
    }
    true
}

/// Returns true when an LRCLIB candidate carries a strong non-studio variant tag
/// (`live`, `concert`, `acoustic`, `remix`, `cover`, `tv size`, `ライブ`, etc.)
/// that was NOT requested in the target track's title/album.
pub fn has_unrequested_lrclib_variant(
    candidate: &LrclibCandidate,
    target_title: &str,
    target_album: &str,
) -> bool {
    let cand_album = candidate.album_name.as_deref().unwrap_or("");
    let cand_variants = crate::streams::version::detect_strong_variants_in_pair(
        candidate.display_title(),
        cand_album,
    );
    if cand_variants.is_empty() {
        return false;
    }
    let requested =
        crate::streams::version::detect_strong_variants_in_pair(target_title, target_album);
    cand_variants.iter().any(|v| !requested.contains(v))
}

pub fn score_candidate(
    candidate: &LrclibCandidate,
    query_title: &str,
    query_artist: &str,
    target_duration: f64,
) -> i32 {
    // 1. Primary weight: sync tier (synced > plain > instrumental > empty)
    let mut score: i32 = if candidate.has_synced_lyrics {
        10_000
    } else if candidate.has_plain_lyrics {
        5_000
    } else if candidate.instrumental {
        1_000
    } else {
        0
    };

    // 2. Duration closeness
    if target_duration > 0.0 {
        if let Some(dur) = candidate.duration {
            let diff = (dur - target_duration).abs();
            let bucket = if diff <= 2.0 {
                600
            } else if diff <= 5.0 {
                450
            } else if diff <= 15.0 {
                250
            } else if diff <= MAX_AUTO_SYNCED_DURATION_DIFF_SECS {
                50 - ((diff - 15.0) * 10.0).round() as i32
            } else {
                -200 - ((diff - MAX_AUTO_SYNCED_DURATION_DIFF_SECS).min(300.0) * 8.0).round() as i32
            };
            let fine = -((diff * 2.0).min(120.0).round() as i32);
            score += bucket + fine;
        }
    }

    // 3. Text similarity on cleaned title & artist
    let q_title_clean = clean_track_title_for_search(query_title);
    let c_title_clean = clean_track_title_for_search(candidate.display_title());
    let q_artist_clean = clean_artist_for_search(query_artist);
    let c_artist_clean = clean_artist_for_search(&candidate.artist_name);

    score += text_similarity_score(&q_title_clean, &c_title_clean, 300, 250);
    score += text_similarity_score(&q_artist_clean, &c_artist_clean, 200, 120);

    // 4. Shared studio-version variant-tag guard: heavily penalize unrequested strong variants
    //    (e.g., Live, Cover, TV Size, ライブ) while keeping them in the ranked list for manual picking.
    if !query_title.trim().is_empty() {
        let cand_album = candidate.album_name.as_deref().unwrap_or("");
        let cand_variants = crate::streams::version::detect_strong_variants_in_pair(
            candidate.display_title(),
            cand_album,
        );
        if !cand_variants.is_empty() {
            let target_variants = crate::streams::version::detect_strong_variants(query_title);
            if cand_variants.iter().any(|v| !target_variants.contains(v)) {
                score -= 6_500;
            } else {
                score += 350;
            }
        }
    }

    score
}

pub fn rank_candidates(
    candidates: &[LrclibCandidate],
    query_title: &str,
    query_artist: &str,
    target_duration: f64,
) -> Vec<LrclibCandidate> {
    let mut deduped: HashMap<u64, LrclibCandidate> = HashMap::new();
    for cand in candidates {
        match deduped.get_mut(&cand.id) {
            Some(existing) => {
                if existing.full_record.is_none() && cand.full_record.is_some() {
                    *existing = cand.clone();
                }
            }
            None => {
                deduped.insert(cand.id, cand.clone());
            }
        }
    }

    let mut ranked: Vec<(i32, f64, LrclibCandidate)> = deduped
        .into_values()
        .map(|cand| {
            let score = score_candidate(&cand, query_title, query_artist, target_duration);
            let dur_diff = if target_duration > 0.0 {
                cand.duration
                    .map(|d| (d - target_duration).abs())
                    .unwrap_or(9999.0)
            } else {
                0.0
            };
            (score, dur_diff, cand)
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.2.id.cmp(&b.2.id))
    });

    ranked.into_iter().map(|(_, _, c)| c).collect()
}

fn is_duration_within_auto_limit(candidate: &LrclibCandidate, target_duration: f64) -> bool {
    if target_duration > 0.0 {
        if let Some(dur) = candidate.duration {
            return (dur - target_duration).abs() <= MAX_AUTO_SYNCED_DURATION_DIFF_SECS;
        }
    }
    true
}

pub fn select_best_auto_candidate(
    ranked: &[LrclibCandidate],
    target_duration: f64,
) -> Option<&LrclibCandidate> {
    if let Some(synced) = ranked
        .iter()
        .find(|c| is_auto_selectable_synced(c, target_duration))
    {
        return Some(synced);
    }
    if let Some(plain_close) = ranked
        .iter()
        .find(|c| c.has_plain_lyrics && is_duration_within_auto_limit(c, target_duration))
    {
        return Some(plain_close);
    }
    if let Some(plain_only) = ranked
        .iter()
        .find(|c| c.has_plain_lyrics && !c.has_synced_lyrics)
    {
        return Some(plain_only);
    }
    ranked
        .iter()
        .find(|c| c.instrumental && is_duration_within_auto_limit(c, target_duration))
        .or_else(|| ranked.iter().find(|c| c.instrumental))
}

/// Variant-aware auto-selection: excludes candidates carrying an unrequested strong variant
/// (such as `Live`, `Cover`, `TV Size`, or `ライブ`) from automatic picking while leaving
/// them intact in `ranked` for manual selection in `Match Lyrics`.
pub fn select_best_auto_candidate_for_target<'a>(
    ranked: &'a [LrclibCandidate],
    target_title: &str,
    target_album: &str,
    target_duration: f64,
) -> Option<&'a LrclibCandidate> {
    let variant_ok =
        |c: &&LrclibCandidate| !has_unrequested_lrclib_variant(c, target_title, target_album);

    if let Some(synced) = ranked
        .iter()
        .filter(variant_ok)
        .find(|c| is_auto_selectable_synced(c, target_duration))
    {
        return Some(synced);
    }
    if let Some(plain_close) = ranked
        .iter()
        .filter(variant_ok)
        .find(|c| c.has_plain_lyrics && is_duration_within_auto_limit(c, target_duration))
    {
        return Some(plain_close);
    }
    if let Some(plain_only) = ranked
        .iter()
        .filter(variant_ok)
        .find(|c| c.has_plain_lyrics && !c.has_synced_lyrics)
    {
        return Some(plain_only);
    }
    ranked
        .iter()
        .filter(variant_ok)
        .find(|c| c.instrumental && is_duration_within_auto_limit(c, target_duration))
        .or_else(|| ranked.iter().filter(variant_ok).find(|c| c.instrumental))
}

pub fn pick_best_record(records: Vec<LrclibRecord>, target_duration: f64) -> Option<LrclibRecord> {
    if records.is_empty() {
        return None;
    }
    let candidates: Vec<LrclibCandidate> = records
        .into_iter()
        .map(LrclibCandidate::from_record)
        .collect();
    let ranked = rank_candidates(&candidates, "", "", target_duration);
    select_best_auto_candidate(&ranked, target_duration)
        .and_then(|c| c.full_record.clone())
}

trait LrclibBackend {
    fn get_exact(
        &self,
        artist: &str,
        title: &str,
        album: Option<&str>,
        duration_secs: f64,
    ) -> Option<LrclibRecord>;
    fn search(&self, params: &LrclibSearchParams<'_>) -> Result<Vec<LrclibCandidate>, String>;
    fn get_by_id(&self, id: u64) -> Result<LrclibRecord, String>;
}

struct LiveLrclibBackend {
    agent: ureq::Agent,
}

impl LrclibBackend for LiveLrclibBackend {
    fn get_exact(
        &self,
        artist: &str,
        title: &str,
        album: Option<&str>,
        duration_secs: f64,
    ) -> Option<LrclibRecord> {
        fetch_exact_with_agent(&self.agent, artist, title, album, duration_secs)
    }

    fn search(&self, params: &LrclibSearchParams<'_>) -> Result<Vec<LrclibCandidate>, String> {
        search_candidates_with_agent(&self.agent, params)
    }

    fn get_by_id(&self, id: u64) -> Result<LrclibRecord, String> {
        fetch_by_id_with_agent(&self.agent, id)
    }
}

fn hydrate_with_backend<B: LrclibBackend>(
    backend: &B,
    candidate: &LrclibCandidate,
) -> Option<LrclibRecord> {
    if let Some(ref rec) = candidate.full_record {
        return Some(rec.clone());
    }
    backend.get_by_id(candidate.id).ok()
}

fn run_auto_lookup_cascade<B: LrclibBackend>(
    backend: &B,
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: f64,
) -> AutoLookupResult {
    let sanitized = sanitize_query(artist, title, album);
    if sanitized.raw_title.is_empty() && sanitized.title.is_empty() {
        return AutoLookupResult::default();
    }

    let mut pool: Vec<LrclibCandidate> = Vec::new();
    let mut best_plain: Option<LrclibRecord> = None;

    // 1. Exact /api/get
    if let Some(rec) = backend.get_exact(
        &sanitized.raw_artist,
        &sanitized.raw_title,
        sanitized.raw_album.as_deref(),
        duration_secs,
    ) {
        let cand = LrclibCandidate::from_record(rec.clone());
        let strong_synced = is_auto_selectable_synced(&cand, duration_secs);
        pool.push(cand);
        if strong_synced {
            return AutoLookupResult {
                winner: Some(rec),
                candidates: pool,
            };
        }
        if rec.has_plain() {
            best_plain = Some(rec);
        }
    }

    // 2. Cleaned /api/get (skip if cleaned title & artist match step 1 verbatim)
    let cleaned_differs = sanitized.title != sanitized.raw_title
        || sanitized.artist != sanitized.raw_artist;
    if cleaned_differs && !sanitized.title.is_empty() {
        if let Some(rec) = backend.get_exact(&sanitized.artist, &sanitized.title, None, duration_secs)
        {
            let cand = LrclibCandidate::from_record(rec.clone());
            let variant_ok = !has_unrequested_lrclib_variant(&cand, title, album);
            let strong_synced = variant_ok && is_auto_selectable_synced(&cand, duration_secs);
            pool.push(cand);
            if strong_synced {
                let mut candidates =
                    rank_candidates(&pool, title, &sanitized.artist, duration_secs);
                candidates.truncate(MAX_PICKER_CANDIDATES);
                return AutoLookupResult {
                    winner: Some(rec),
                    candidates,
                };
            }
            if variant_ok && rec.has_plain() && best_plain.is_none() {
                best_plain = Some(rec);
            }
        }
    }

    // 3. Structured search
    let artist_opt = (!sanitized.artist.is_empty()).then_some(sanitized.artist.as_str());
    if !sanitized.title.is_empty() {
        if let Ok(found) = backend.search(&LrclibSearchParams::Structured {
            track_name: &sanitized.title,
            artist_name: artist_opt,
        }) {
            pool.extend(found);
        }
    }

    let has_good_synced = |items: &[LrclibCandidate]| {
        items.iter().any(|c| {
            !has_unrequested_lrclib_variant(c, title, album)
                && is_auto_selectable_synced(c, duration_secs)
        })
    };

    // 4. Keyword search fallback when structured search yields no acceptable synced candidate
    if !has_good_synced(&pool) {
        let kw = format!("{} {}", sanitized.title, sanitized.artist);
        let kw_trimmed = kw.trim();
        if !kw_trimmed.is_empty() {
            if let Ok(found) = backend.search(&LrclibSearchParams::Keyword { q: kw_trimmed }) {
                pool.extend(found);
            }
        }

        if !has_good_synced(&pool) {
            if let Some(ref primary) = sanitized.primary_title {
                let kw2 = format!("{} {}", primary, sanitized.artist);
                let kw2_trimmed = kw2.trim();
                if !kw2_trimmed.is_empty() {
                    if let Ok(found) =
                        backend.search(&LrclibSearchParams::Keyword { q: kw2_trimmed })
                    {
                        pool.extend(found);
                    }
                }
            }
        }
    }

    // 5. Rank candidates & hydrate winner (single /api/get/{id} if from v2)
    let mut ranked = rank_candidates(&pool, title, &sanitized.artist, duration_secs);
    let winner = match select_best_auto_candidate_for_target(&ranked, title, album, duration_secs) {
        Some(chosen) if chosen.has_synced_lyrics => {
            hydrate_with_backend(backend, chosen).or(best_plain)
        }
        Some(chosen) if chosen.has_plain_lyrics => best_plain.or_else(|| {
            hydrate_with_backend(backend, chosen)
        }),
        Some(chosen) => best_plain.or_else(|| hydrate_with_backend(backend, chosen)),
        None => best_plain,
    };

    ranked.truncate(MAX_PICKER_CANDIDATES);
    AutoLookupResult {
        winner,
        candidates: ranked,
    }
}

pub fn fetch_online_cascade(
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: f64,
) -> AutoLookupResult {
    let backend = LiveLrclibBackend {
        agent: build_http_agent(),
    };
    run_auto_lookup_cascade(&backend, artist, title, album, duration_secs)
}

pub fn fetch_smart_search(
    artist: &str,
    title: &str,
    duration_secs: f64,
) -> Option<LrclibRecord> {
    let sanitized = sanitize_query(artist, title, "");
    if sanitized.title.is_empty() {
        return None;
    }
    let backend = LiveLrclibBackend {
        agent: build_http_agent(),
    };
    let mut pool = backend
        .search(&LrclibSearchParams::Structured {
            track_name: &sanitized.title,
            artist_name: (!sanitized.artist.is_empty()).then_some(sanitized.artist.as_str()),
        })
        .unwrap_or_default();
    if !pool.iter().any(|c| {
        !has_unrequested_lrclib_variant(c, title, "")
            && is_auto_selectable_synced(c, duration_secs)
    }) {
        let q = format!("{} {}", sanitized.title, sanitized.artist);
        if let Ok(extra) = backend.search(&LrclibSearchParams::Keyword { q: q.trim() }) {
            pool.extend(extra);
        }
    }
    let ranked = rank_candidates(&pool, title, &sanitized.artist, duration_secs);
    let chosen = select_best_auto_candidate_for_target(&ranked, title, "", duration_secs)?;
    hydrate_with_backend(&backend, chosen)
}

// shortcut: no unauthenticated public word-synced API exists without heavy scraping deps;
// fetch from LRCLIB and synthesize smooth word-by-word timings via estimate_word_timings.
pub fn fetch_online_record(
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: f64,
) -> Option<LrclibRecord> {
    fetch_online_cascade(artist, title, album, duration_secs).winner
}

pub fn fetch_online_with_fallback(
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: f64,
) -> Option<Lyrics> {
    fetch_online_record(artist, title, album, duration_secs).map(|r| r.to_lyrics())
}

pub fn fetch_online(
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: f64,
) -> Option<Lyrics> {
    fetch_online_with_fallback(artist, title, album, duration_secs)
}

pub fn fetch_online_with_fallback_and_cache(
    track_path: &Path,
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: f64,
    save_lrc_locally: bool,
) -> Option<Lyrics> {
    let record = fetch_online_record(artist, title, album, duration_secs)?;
    Some(apply_and_cache_record(track_path, &record, save_lrc_locally))
}

pub fn fetch_track_lyrics_async<F>(
    track_path: PathBuf,
    artist: String,
    title: String,
    album: String,
    duration_secs: f64,
    save_lrc_locally: bool,
    callback: F,
) -> std::thread::JoinHandle<()>
where
    F: FnOnce(Option<Lyrics>) + Send + 'static,
{
    std::thread::spawn(move || {
        if let Some(local) = crate::lyrics::lrc::Lyrics::load_with_cache(&track_path) {
            callback(Some(local));
            return;
        }

        let res = fetch_online_with_fallback_and_cache(
            &track_path,
            &artist,
            &title,
            &album,
            duration_secs,
            save_lrc_locally,
        );
        callback(res);
    })
}

/// Manual keyword search returning ranked candidates (up to `MAX_PICKER_CANDIDATES`).
pub fn search_lrclib_candidates_manual(
    query: &str,
    track_title: &str,
    track_artist: &str,
    target_duration: f64,
) -> Result<Vec<LrclibCandidate>, String> {
    let clean_q = collapse_whitespace(query);
    if clean_q.is_empty() {
        return Ok(Vec::new());
    }
    let raw = search_candidates(&LrclibSearchParams::Keyword { q: &clean_q })?;
    let mut ranked = rank_candidates(&raw, track_title, track_artist, target_duration);
    ranked.truncate(MAX_PICKER_CANDIDATES);
    Ok(ranked)
}

pub fn search_lrclib_manual(
    query: &str,
    track_name: Option<&str>,
    artist_name: Option<&str>,
) -> Result<Vec<LrclibRecord>, String> {
    let agent = build_http_agent();
    let clean_q = collapse_whitespace(query);
    let clean_t = track_name.map(str::trim).filter(|s| !s.is_empty());
    let clean_a = artist_name.and_then(normalize_optional_meta);

    let params = if let Some(t) = clean_t {
        LrclibSearchParams::Structured {
            track_name: t,
            artist_name: clean_a.as_deref(),
        }
    } else if !clean_q.is_empty() {
        LrclibSearchParams::Keyword { q: &clean_q }
    } else if let Some(ref a) = clean_a {
        LrclibSearchParams::Structured {
            track_name: "",
            artist_name: Some(a.as_str()),
        }
    } else {
        return Ok(Vec::new());
    };

    let Some(url) = build_search_url(LRCLIB_BASE_URL, SearchApiVersion::V1, &params) else {
        return Ok(Vec::new());
    };

    let records = get_json_with_retry::<Vec<LrclibRecord>>(&agent, &url)
        .map_err(|e| e.to_user_message())?;

    if records.is_empty() && !clean_q.is_empty() && matches!(params, LrclibSearchParams::Structured { .. }) {
        if let Some(retry_url) = build_search_url(
            LRCLIB_BASE_URL,
            SearchApiVersion::V1,
            &LrclibSearchParams::Keyword { q: &clean_q },
        ) {
            if let Ok(records2) = get_json_with_retry::<Vec<LrclibRecord>>(&agent, &retry_url) {
                return Ok(records2);
            }
        }
    }

    Ok(records)
}

pub fn urlencoding(s: &str) -> String {
    let mut encoded = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(b as char);
            }
            b' ' => encoded.push_str("%20"),
            _ => {
                encoded.push_str(&format!("%{:02X}", b));
            }
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn test_record_to_lyrics_synced() {
        let record = LrclibRecord {
            id: 100,
            name: Some("Test Track".to_string()),
            track_name: "Test Track".to_string(),
            artist_name: "Test Artist".to_string(),
            album_name: Some("Test Album".to_string()),
            duration: Some(180.0),
            instrumental: false,
            plain_lyrics: Some("Plain lyrics".to_string()),
            synced_lyrics: Some("[00:10.00] Synced line\n[00:20.00] Next line".to_string()),
        };
        let lyrics = record.to_lyrics();
        assert!(lyrics.is_synced);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].text, "Synced line");
        assert_eq!(lyrics.lines[0].timestamp_ms, 10000);
    }

    #[test]
    fn test_record_to_lyrics_plain() {
        let record = LrclibRecord {
            id: 101,
            name: None,
            track_name: "Test Track".to_string(),
            artist_name: "Test Artist".to_string(),
            album_name: None,
            duration: Some(120.0),
            instrumental: false,
            plain_lyrics: Some("Line 1\nLine 2".to_string()),
            synced_lyrics: None,
        };
        let lyrics = record.to_lyrics();
        assert!(!lyrics.is_synced);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].text, "Line 1");
    }

    #[test]
    fn test_record_to_lyrics_instrumental() {
        let record = LrclibRecord {
            id: 102,
            name: None,
            track_name: "Instrumental Piece".to_string(),
            artist_name: "Composer".to_string(),
            album_name: None,
            duration: Some(200.0),
            instrumental: true,
            plain_lyrics: None,
            synced_lyrics: None,
        };
        let lyrics = record.to_lyrics();
        assert_eq!(lyrics.lines.len(), 1);
        assert_eq!(lyrics.lines[0].text, "Instrumental");
    }

    #[test]
    fn test_pick_best_record_duration_filter() {
        let rec_close = LrclibRecord {
            id: 1,
            name: None,
            track_name: "Song".to_string(),
            artist_name: "Artist".to_string(),
            album_name: None,
            duration: Some(182.0),
            instrumental: false,
            plain_lyrics: None,
            synced_lyrics: Some("[00:05.00] Hi".to_string()),
        };
        let rec_far = LrclibRecord {
            id: 2,
            name: None,
            track_name: "Song".to_string(),
            artist_name: "Artist".to_string(),
            album_name: None,
            duration: Some(250.0),
            instrumental: false,
            plain_lyrics: None,
            synced_lyrics: Some("[00:05.00] Hi far".to_string()),
        };

        let target_duration = 180.0;
        let chosen = pick_best_record(vec![rec_far, rec_close], target_duration);
        assert!(chosen.is_some());
        assert_eq!(chosen.unwrap().id, 1);
    }

    #[test]
    fn test_pick_best_record_fallback_plain() {
        let rec_plain = LrclibRecord {
            id: 10,
            name: None,
            track_name: "Song".to_string(),
            artist_name: "Artist".to_string(),
            album_name: None,
            duration: Some(180.0),
            instrumental: false,
            plain_lyrics: Some("Just words".to_string()),
            synced_lyrics: None,
        };
        let chosen = pick_best_record(vec![rec_plain], 180.0);
        assert!(chosen.is_some());
        assert_eq!(chosen.unwrap().id, 10);
    }

    #[test]
    fn test_disk_cache_save_and_load() {
        let dummy_path = Path::new("C:/test_music/fake_artist/test_song.flac");
        let lrc_content = "[00:10.00] Cached lyric line\n[00:20.00] Another line";

        save_to_cache(dummy_path, lrc_content);
        let loaded = load_from_cache(dummy_path);
        assert_eq!(loaded.as_deref(), Some(lrc_content));

        let cache_file = lyrics_cache_path(dummy_path);
        let _ = std::fs::remove_file(cache_file);
    }

    #[test]
    fn test_urlencoding() {
        assert_eq!(urlencoding("Aimyon"), "Aimyon");
        assert_eq!(urlencoding("Track & Title"), "Track%20%26%20Title");
        assert_eq!(urlencoding("Hello World"), "Hello%20World");
    }

    #[test]
    fn test_apply_and_cache_record_respects_save_lrc_locally_and_overwrite_policy() {
        let dir = crate::config::TestTempDir::new("lrclib_sidecar");
        let track_path = dir.path().join("track.flac");
        std::fs::write(&track_path, b"dummy").expect("create track file");
        let sidecar = track_path.with_extension("lrc");

        let rec = LrclibRecord {
            id: 42,
            name: None,
            track_name: "Track".to_string(),
            artist_name: "Artist".to_string(),
            album_name: None,
            duration: Some(120.0),
            instrumental: false,
            plain_lyrics: None,
            synced_lyrics: Some("[00:01.00] Line one".to_string()),
        };

        // Disabled -> no sidecar created
        let _ = apply_and_cache_record(&track_path, &rec, false);
        assert!(!sidecar.exists());

        // Enabled -> sidecar .lrc created atomically next to audio file
        let _ = apply_and_cache_record(&track_path, &rec, true);
        assert!(sidecar.is_file());
        assert_eq!(
            std::fs::read_to_string(&sidecar).unwrap(),
            "[00:01.00] Line one"
        );

        // Automatic lookup must NOT overwrite an existing local synced .lrc
        let rec_v2 = LrclibRecord {
            id: 43,
            synced_lyrics: Some("[00:02.00] Replaced line".to_string()),
            ..rec.clone()
        };
        let _ = apply_and_cache_record_with_policy(&track_path, &rec_v2, true, false);
        assert_eq!(
            std::fs::read_to_string(&sidecar).unwrap(),
            "[00:01.00] Line one"
        );

        // Explicit manual selection MUST overwrite atomically
        let _ = apply_and_cache_record_with_policy(&track_path, &rec_v2, true, true);
        assert_eq!(
            std::fs::read_to_string(&sidecar).unwrap(),
            "[00:02.00] Replaced line"
        );
    }

    #[test]
    fn test_query_sanitizer_tags_placeholders_and_cjk() {
        assert_eq!(
            clean_track_title_for_search("Midnight City - Remastered 2011"),
            "Midnight City"
        );
        assert_eq!(
            clean_track_title_for_search("Time (Official Audio) [Explicit]"),
            "Time"
        );
        assert_eq!(
            clean_track_title_for_search("Starboy (feat. Daft Punk)"),
            "Starboy"
        );
        assert_eq!(
            clean_track_title_for_search("Kaikai Kitan - MV"),
            "Kaikai Kitan"
        );
        assert_eq!(
            clean_track_title_for_search("Song Name [Official Video] (2023 Remaster)"),
            "Song Name"
        );
        assert_eq!(
            clean_track_title_for_search("廻廻奇譚 - Eve MV"),
            "廻廻奇譚"
        );
        assert_eq!(
            clean_track_title_for_search("夜に駆ける (Official Music Video)   - "),
            "夜に駆ける"
        );
        assert_eq!(clean_artist_for_search("Eve (Topic)"), "Eve");
        assert_eq!(clean_artist_for_search("Unknown Artist"), "");
        assert_eq!(normalize_optional_meta("Unknown Album"), None);
        assert_eq!(normalize_optional_meta("  UNKNOWN ALBUM  "), None);
        assert_eq!(normalize_optional_meta("Actual Album"), Some("Actual Album".to_string()));

        let q = sanitize_query(
            "Eve - Topic",
            "廻廻奇譚 / Kaikai Kitan [Official Video]",
            "Unknown Album",
        );
        assert_eq!(q.artist, "Eve");
        assert_eq!(q.title, "廻廻奇譚 / Kaikai Kitan");
        assert_eq!(q.raw_album, None);
        assert_eq!(q.primary_title.as_deref(), Some("廻廻奇譚"));
        assert_eq!(q.default_picker_query(), "Eve - 廻廻奇譚 / Kaikai Kitan");
    }

    #[test]
    fn test_retry_after_clamping_and_user_agent() {
        assert!(USER_AGENT.starts_with("Eclipse/"));
        assert!(USER_AGENT.contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(parse_retry_after_secs(None), 1);
        assert_eq!(parse_retry_after_secs(Some("0")), 1);
        assert_eq!(parse_retry_after_secs(Some("1")), 1);
        assert_eq!(parse_retry_after_secs(Some("2")), 2);
        assert_eq!(parse_retry_after_secs(Some("120")), 2);
        assert_eq!(parse_retry_after_secs(Some("Wed, 21 Oct 2026 07:28:00 GMT")), 1);
    }

    #[test]
    fn test_v2_json_parsing_v1_fallback_mapping_and_query_param_exclusivity() {
        let v2_json = r#"[
            {
                "id": 9001,
                "trackName": "Kaikai Kitan",
                "artistName": "Eve",
                "albumName": "Kaikai Kitan",
                "duration": 221.0,
                "instrumental": false,
                "hasWordSync": true,
                "hasPlainLyrics": true,
                "hasSyncedLyrics": true,
                "hasLyricsfile": false
            },
            {
                "id": 9002,
                "trackName": "Kaikai Kitan",
                "artistName": "Eve",
                "albumName": "Unknown Album",
                "duration": 220.0,
                "instrumental": false,
                "hasPlainLyrics": true,
                "hasSyncedLyrics": false
            }
        ]"#;
        let v2 = parse_v2_candidates_json(v2_json).expect("parse v2 json");
        assert_eq!(v2.len(), 2);
        assert_eq!(v2[0].id, 9001);
        assert!(v2[0].has_synced_lyrics);
        assert!(v2[0].has_word_sync);
        assert!(v2[0].full_record.is_none());
        // Defensive defaults on omitted beta flags + placeholder album stripped
        assert!(!v2[1].has_word_sync);
        assert!(!v2[1].has_lyricsfile);
        assert_eq!(v2[1].album_name, None);

        let v1_json = r#"[
            {
                "id": 7001,
                "name": "Kaikai Kitan",
                "trackName": "Kaikai Kitan",
                "artistName": "Eve",
                "albumName": "Single",
                "duration": 221.0,
                "instrumental": false,
                "plainLyrics": "plain",
                "syncedLyrics": "[00:01.00] synced"
            }
        ]"#;
        let v1 = parse_v1_candidates_json(v1_json).expect("parse v1 json");
        assert_eq!(v1.len(), 1);
        assert!(v1[0].has_synced_lyrics);
        assert!(v1[0].has_plain_lyrics);
        assert!(v1[0].full_record.is_some());

        // Query param rule: q is never combined with track_name / artist_name / album_name
        let kw_url = build_search_url(
            LRCLIB_BASE_URL,
            SearchApiVersion::V2,
            &LrclibSearchParams::Keyword {
                q: "Kaikai Kitan Eve",
            },
        )
        .unwrap();
        assert!(kw_url.contains("/api/v2/search?q="));
        assert!(!kw_url.contains("track_name="));
        assert!(!kw_url.contains("artist_name="));
        assert!(!kw_url.contains("album_name="));

        let structured_url = build_search_url(
            LRCLIB_BASE_URL,
            SearchApiVersion::V2,
            &LrclibSearchParams::Structured {
                track_name: "Kaikai Kitan",
                artist_name: Some("Unknown Artist"),
            },
        )
        .unwrap();
        assert!(structured_url.contains("track_name=Kaikai%20Kitan"));
        assert!(!structured_url.contains("artist_name="));
        assert!(!structured_url.contains("q="));

        // Duration guard on /api/get: only sent when 1..=3600
        let get_zero = build_get_url(LRCLIB_BASE_URL, "Eve", "Kaikai Kitan", Some("Unknown Album"), 0.0).unwrap();
        assert!(!get_zero.contains("duration="));
        assert!(!get_zero.contains("album_name="));
        let get_huge = build_get_url(LRCLIB_BASE_URL, "Eve", "Kaikai Kitan", None, 4000.0).unwrap();
        assert!(!get_huge.contains("duration="));
        let get_valid = build_get_url(LRCLIB_BASE_URL, "Eve", "Kaikai Kitan", Some("Album"), 221.4).unwrap();
        assert!(get_valid.contains("duration=221"));
        assert!(get_valid.contains("album_name=Album"));
    }

    #[test]
    fn test_candidate_ranking_and_auto_pick_rules() {
        let mk = |id: u64, title: &str, artist: &str, dur: f64, synced: bool, plain: bool, inst: bool| {
            LrclibCandidate {
                id,
                track_name: title.to_string(),
                artist_name: artist.to_string(),
                album_name: None,
                duration: Some(dur),
                instrumental: inst,
                has_word_sync: false,
                has_plain_lyrics: plain,
                has_synced_lyrics: synced,
                has_lyricsfile: false,
                full_record: None,
            }
        };

        // Synced beats plain; closer duration wins; instrumental loses to synced/plain
        let plain_exact = mk(1, "Kaikai Kitan", "Eve", 221.0, false, true, false);
        let synced_far_ok = mk(2, "Kaikai Kitan", "Eve", 233.0, true, true, false);
        let synced_close = mk(3, "Kaikai Kitan", "Eve", 222.0, true, true, false);
        let instrumental = mk(4, "Kaikai Kitan", "Eve", 221.0, false, false, true);

        let ranked = rank_candidates(
            &[instrumental, plain_exact, synced_far_ok, synced_close],
            "Kaikai Kitan",
            "Eve",
            221.0,
        );
        assert_eq!(ranked[0].id, 3);
        assert_eq!(ranked[1].id, 2);
        assert_eq!(ranked[2].id, 1);
        assert_eq!(ranked[3].id, 4);

        // > 30s synced candidate is excluded from auto-pick but kept in ranked manual picker list
        let tv_size_synced = mk(10, "Kaikai Kitan", "Eve", 90.0, true, true, false);
        let full_plain = mk(11, "Kaikai Kitan", "Eve", 220.0, false, true, false);
        let ranked_tv = rank_candidates(&[tv_size_synced, full_plain], "Kaikai Kitan", "Eve", 221.0);
        assert_eq!(ranked_tv.len(), 2, "manual picker retains >30s synced candidate");
        assert!(ranked_tv.iter().any(|c| c.id == 10));
        let auto_pick = select_best_auto_candidate(&ranked_tv, 221.0).unwrap();
        assert_eq!(auto_pick.id, 11, ">30s synced must not be auto-selected; fall back to plain");

        // Studio local track must not auto-pick a Live synced lyric over a studio lyric,
        // while keeping the Live candidate visible in the ranked list for manual Match Lyrics picking.
        let live_synced = mk(20, "Kaikai Kitan (Live at Budokan)", "Eve", 221.0, true, true, false);
        let studio_synced = mk(21, "Kaikai Kitan", "Eve", 221.0, true, true, false);
        let ranked_var = rank_candidates(
            &[live_synced.clone(), studio_synced],
            "Kaikai Kitan",
            "Eve",
            221.0,
        );
        assert_eq!(ranked_var.len(), 2, "live candidate must stay available for manual picking");
        assert_eq!(ranked_var[0].id, 21, "studio synced must outrank unrequested live synced");
        assert_eq!(
            select_best_auto_candidate_for_target(&ranked_var, "Kaikai Kitan", "", 221.0)
                .map(|c| c.id),
            Some(21)
        );

        // Even when only a Live synced lyric and a Studio plain lyric exist, auto-pick avoids Live
        let studio_plain = mk(22, "Kaikai Kitan", "Eve", 221.0, false, true, false);
        let ranked_plain_vs_live =
            rank_candidates(&[live_synced, studio_plain], "Kaikai Kitan", "Eve", 221.0);
        assert_eq!(ranked_plain_vs_live[0].id, 22, "studio plain must outrank unrequested live synced");
        assert_eq!(
            select_best_auto_candidate_for_target(&ranked_plain_vs_live, "Kaikai Kitan", "", 221.0)
                .map(|c| c.id),
            Some(22)
        );
    }

    struct MockBackend {
        exact_responses: RefCell<HashMap<(String, String), LrclibRecord>>,
        search_responses: RefCell<Vec<Vec<LrclibCandidate>>>,
        by_id_responses: RefCell<HashMap<u64, LrclibRecord>>,
        exact_calls: RefCell<usize>,
        search_calls: RefCell<usize>,
    }

    impl LrclibBackend for MockBackend {
        fn get_exact(
            &self,
            artist: &str,
            title: &str,
            _album: Option<&str>,
            _duration_secs: f64,
        ) -> Option<LrclibRecord> {
            *self.exact_calls.borrow_mut() += 1;
            self.exact_responses
                .borrow()
                .get(&(artist.to_string(), title.to_string()))
                .cloned()
        }

        fn search(&self, _params: &LrclibSearchParams<'_>) -> Result<Vec<LrclibCandidate>, String> {
            *self.search_calls.borrow_mut() += 1;
            let mut list = self.search_responses.borrow_mut();
            if list.is_empty() {
                Ok(Vec::new())
            } else {
                Ok(list.remove(0))
            }
        }

        fn get_by_id(&self, id: u64) -> Result<LrclibRecord, String> {
            self.by_id_responses
                .borrow()
                .get(&id)
                .cloned()
                .ok_or_else(|| "not found".to_string())
        }
    }

    #[test]
    fn test_auto_cascade_preserves_plain_when_search_has_no_synced_match() {
        let plain_rec = LrclibRecord {
            id: 500,
            name: None,
            track_name: "Song".to_string(),
            artist_name: "Artist".to_string(),
            album_name: None,
            duration: Some(200.0),
            instrumental: false,
            plain_lyrics: Some("Line A\nLine B".to_string()),
            synced_lyrics: None,
        };
        let mut exact = HashMap::new();
        exact.insert(("Artist".to_string(), "Song".to_string()), plain_rec);

        // Search only returns a >30s TV-size synced candidate (rejected for auto-pick)
        let tv_synced = LrclibCandidate {
            id: 501,
            track_name: "Song".to_string(),
            artist_name: "Artist".to_string(),
            album_name: None,
            duration: Some(90.0),
            instrumental: false,
            has_word_sync: false,
            has_plain_lyrics: true,
            has_synced_lyrics: true,
            has_lyricsfile: false,
            full_record: None,
        };

        let backend = MockBackend {
            exact_responses: RefCell::new(exact),
            search_responses: RefCell::new(vec![vec![tv_synced]]),
            by_id_responses: RefCell::new(HashMap::new()),
            exact_calls: RefCell::new(0),
            search_calls: RefCell::new(0),
        };

        let result = run_auto_lookup_cascade(&backend, "Artist", "Song", "Unknown Album", 200.0);
        let winner = result.winner.expect("plain fallback should be preserved");
        assert_eq!(winner.id, 500);
        assert!(winner.has_plain());
        assert!(!winner.has_synced());
        // Manual picker still sees both candidates
        assert_eq!(result.candidates.len(), 2);
        // Cleaned title matched raw verbatim so step 2 was skipped (only 1 exact call)
        assert_eq!(*backend.exact_calls.borrow(), 1);
    }

    #[test]
    fn test_auto_cascade_upgrades_mv_title_to_synced_and_hydrates_by_id() {
        let synced_v2_summary = LrclibCandidate {
            id: 808,
            track_name: "Kaikai Kitan".to_string(),
            artist_name: "Eve".to_string(),
            album_name: Some("Kaikai Kitan".to_string()),
            duration: Some(221.0),
            instrumental: false,
            has_word_sync: true,
            has_plain_lyrics: true,
            has_synced_lyrics: true,
            has_lyricsfile: false,
            full_record: None,
        };
        let full_rec = LrclibRecord {
            id: 808,
            name: None,
            track_name: "Kaikai Kitan".to_string(),
            artist_name: "Eve".to_string(),
            album_name: Some("Kaikai Kitan".to_string()),
            duration: Some(221.0),
            instrumental: false,
            plain_lyrics: Some("plain".to_string()),
            synced_lyrics: Some("[00:01.00] synced".to_string()),
        };
        let mut by_id = HashMap::new();
        by_id.insert(808, full_rec);

        let backend = MockBackend {
            exact_responses: RefCell::new(HashMap::new()),
            search_responses: RefCell::new(vec![vec![synced_v2_summary]]),
            by_id_responses: RefCell::new(by_id),
            exact_calls: RefCell::new(0),
            search_calls: RefCell::new(0),
        };

        let result = run_auto_lookup_cascade(
            &backend,
            "Eve (Topic)",
            "Kaikai Kitan - MV",
            "Unknown Album",
            222.0,
        );
        let winner = result.winner.expect("should find and hydrate synced candidate");
        assert_eq!(winner.id, 808);
        assert!(winner.has_synced());
        assert_eq!(*backend.exact_calls.borrow(), 2); // raw + cleaned
        assert_eq!(*backend.search_calls.borrow(), 1); // structured search hit synced, stopped cascade
    }
}
