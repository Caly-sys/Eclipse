use crate::library::artist_parse::split_and_normalize_artists;
use crate::library::db::DownloadJobRecord;
use crate::library::model::Track;
use crate::library::Database;
use crate::streams::controller::StreamEvent;
use crate::streams::credentials::CredentialStore;
use crate::streams::playback::{
    build_match_query, YouTubeAlternativeMatch,
};
pub use crate::streams::provider::{DownloadFormat, DownloadJob, DownloadStatus, StreamTrack};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, Tag, TagExt};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

static GLOBAL_YTDLP_COOKIES_PATH: OnceLock<RwLock<Option<String>>> = OnceLock::new();
static WARNED_MISSING_COOKIES_PATH: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// Update the active optional `cookies.txt` path used by `yt-dlp` helpers (download & stream cache).
pub fn set_global_ytdlp_cookies_path(path: Option<String>) {
    let normalized = path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    let lock = GLOBAL_YTDLP_COOKIES_PATH.get_or_init(|| RwLock::new(None));
    match lock.write() {
        Ok(mut guard) => *guard = normalized,
        Err(poisoned) => *poisoned.into_inner() = normalized,
    }
}

/// Read the active optional `cookies.txt` path (poison-safe).
pub fn get_global_ytdlp_cookies_path() -> Option<String> {
    let lock = GLOBAL_YTDLP_COOKIES_PATH.get_or_init(|| RwLock::new(None));
    match lock.read() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// Resolve an optional configured cookies.txt path to an existing file on disk.
/// Never reads or logs file contents; warns once per missing path.
pub fn resolve_ytdlp_cookies_file(configured: Option<&str>) -> Option<PathBuf> {
    let trimmed = configured.map(str::trim).filter(|s| !s.is_empty())?;
    let path = PathBuf::from(trimmed);
    if path.is_file() {
        return Some(path);
    }
    let warn_lock = WARNED_MISSING_COOKIES_PATH.get_or_init(|| Mutex::new(None));
    let mut last_warned = match warn_lock.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if last_warned.as_deref() != Some(trimmed) {
        eprintln!(
            "[WARN] Configured yt-dlp cookies file does not exist (skipping --cookies): {trimmed}"
        );
        *last_warned = Some(trimmed.to_string());
    }
    None
}

/// Helper to normalize text for title/artist comparison while preserving version tags
/// (e.g. `(Slowed Down)`, `(English Version)`, `Remix`, `Live`, `Instrumental`).
pub fn normalize_match_title(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = match ch {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{00B4}' | '\u{FF07}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{FF02}' => '"',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' | '\u{FF0D}' => '-',
            '\u{FF08}' => '(',
            '\u{FF09}' => ')',
            '\u{FF3B}' => '[',
            '\u{FF3D}' => ']',
            other => other,
        };
        if mapped.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            for lc in mapped.to_lowercase() {
                normalized.push(lc);
            }
            prev_space = false;
        }
    }
    while normalized.ends_with(' ') {
        normalized.pop();
    }
    normalized
}

fn normalize_artist_tokens(raw: &str) -> Vec<String> {
    split_and_normalize_artists(raw)
        .into_iter()
        .map(|a| normalize_match_title(&a))
        .filter(|a| !a.is_empty())
        .collect()
}

fn canonical_path_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn collect_stream_track_keys(track: &StreamTrack) -> Vec<String> {
    let mut keys = Vec::new();
    let id = track.id.trim();
    if !id.is_empty() {
        keys.push(id.to_string());
    }
    let uri = track.uri.trim();
    if !uri.is_empty() && uri != id {
        keys.push(uri.to_string());
    }
    keys
}

fn artists_overlap(a: &[String], b: &[String]) -> bool {
    if a.is_empty() && b.is_empty() {
        return true;
    }
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a.iter().any(|left| b.iter().any(|right| left == right))
}

#[derive(Debug, Clone)]
pub struct IndexedLocalTrack {
    pub track_id: i64,
    pub path: String,
    pub artists_normalized: Vec<String>,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamTrackStatus {
    Downloaded { local_track_id: Option<i64> },
    InQueue,
    NotDownloaded,
}

impl StreamTrackStatus {
    pub fn is_downloaded(&self) -> bool {
        matches!(self, Self::Downloaded { .. })
    }

    pub fn is_in_queue(&self) -> bool {
        matches!(self, Self::InQueue)
    }

    pub fn is_not_downloaded(&self) -> bool {
        matches!(self, Self::NotDownloaded)
    }
}

#[derive(Debug, Clone, Default)]
pub struct LibraryDownloadIndex {
    pub provider_keys: HashSet<String>,
    pub provider_key_track_ids: HashMap<String, i64>,
    pub normalized_tracks: HashMap<String, Vec<IndexedLocalTrack>>,
    last_sig: (u64, usize, u64),
    initialized: bool,
}

impl LibraryDownloadIndex {
    pub fn needs_rebuild(&self, sig: (u64, usize, u64)) -> bool {
        !self.initialized || self.last_sig != sig
    }

    pub fn build(
        tracks: &[Track],
        completed_downloads: &[(String, Option<String>)],
        sig: (u64, usize, u64),
    ) -> Self {
        let mut path_to_track_id: HashMap<String, i64> = HashMap::with_capacity(tracks.len());
        let mut normalized_tracks: HashMap<String, Vec<IndexedLocalTrack>> = HashMap::new();

        for track in tracks {
            path_to_track_id.insert(canonical_path_key(&track.path), track.id);
            let title_key = normalize_match_title(track.display_title());
            if title_key.is_empty() {
                continue;
            }
            normalized_tracks
                .entry(title_key)
                .or_default()
                .push(IndexedLocalTrack {
                    track_id: track.id,
                    path: track.path.clone(),
                    artists_normalized: normalize_artist_tokens(track.display_artist()),
                    duration_secs: track.duration_secs,
                });
        }

        let mut provider_keys = HashSet::new();
        let mut provider_key_track_ids = HashMap::new();
        for (provider_key, output_path_opt) in completed_downloads {
            let trimmed_key = provider_key.trim();
            if trimmed_key.is_empty() {
                continue;
            }
            let Some(out_path) = output_path_opt.as_deref() else {
                continue;
            };
            let trimmed_out = out_path.trim();
            if trimmed_out.is_empty() {
                continue;
            }
            let local_id = path_to_track_id.get(&canonical_path_key(trimmed_out)).copied();
            if local_id.is_some() || Path::new(trimmed_out).exists() {
                provider_keys.insert(trimmed_key.to_string());
                if let Some(tid) = local_id {
                    provider_key_track_ids.insert(trimmed_key.to_string(), tid);
                }
            }
        }

        Self {
            provider_keys,
            provider_key_track_ids,
            normalized_tracks,
            last_sig: sig,
            initialized: true,
        }
    }
}

pub fn job_matches_stream_track(job: &DownloadJob, track: &StreamTrack) -> bool {
    let track_keys = collect_stream_track_keys(track);
    let job_id = job.id.trim();
    let job_track_id = job.track.id.trim();
    let job_uri = job.track.uri.trim();

    if track_keys.iter().any(|k| {
        (!job_id.is_empty() && k == job_id)
            || (!job_track_id.is_empty() && k == job_track_id)
            || (!job_uri.is_empty() && k == job_uri)
    }) {
        return true;
    }

    let t_title = normalize_match_title(&track.title);
    let j_title = normalize_match_title(&job.track.title);
    if t_title.is_empty() || t_title != j_title {
        return false;
    }

    let t_artists = normalize_artist_tokens(&track.artist);
    let j_artists = normalize_artist_tokens(&job.track.artist);
    artists_overlap(&t_artists, &j_artists)
}

pub fn lookup_track_download_state(
    track: &StreamTrack,
    index: &LibraryDownloadIndex,
    jobs: &[DownloadJob],
) -> StreamTrackStatus {
    if jobs.iter().any(|j| j.is_active() && job_matches_stream_track(j, track)) {
        return StreamTrackStatus::InQueue;
    }

    if track.is_available_locally() {
        return StreamTrackStatus::Downloaded {
            local_track_id: track.local_track_id,
        };
    }

    for key in collect_stream_track_keys(track) {
        if index.provider_keys.contains(&key) {
            return StreamTrackStatus::Downloaded {
                local_track_id: index.provider_key_track_ids.get(&key).copied(),
            };
        }
    }

    let title_key = normalize_match_title(track.display_title());
    if !title_key.is_empty() {
        if let Some(candidates) = index.normalized_tracks.get(&title_key) {
            let stream_artists = normalize_artist_tokens(track.display_artist());
            for cand in candidates {
                if !artists_overlap(&stream_artists, &cand.artists_normalized) {
                    continue;
                }
                if track.duration_secs > 0.0
                    && cand.duration_secs > 0.0
                    && (track.duration_secs - cand.duration_secs).abs() > 15.0
                {
                    continue;
                }
                return StreamTrackStatus::Downloaded {
                    local_track_id: Some(cand.track_id),
                };
            }
        }
    }

    StreamTrackStatus::NotDownloaded
}

#[derive(Debug, Clone, Default)]
pub struct BatchDownloadPartition {
    pub missing: Vec<StreamTrack>,
    pub already_downloaded_count: usize,
    pub in_queue_count: usize,
}

pub fn partition_batch_download_tracks(
    tracks: &[StreamTrack],
    index: &LibraryDownloadIndex,
    jobs: &[DownloadJob],
) -> BatchDownloadPartition {
    let mut out = BatchDownloadPartition::default();
    for track in tracks {
        match lookup_track_download_state(track, index, jobs) {
            StreamTrackStatus::Downloaded { .. } => out.already_downloaded_count += 1,
            StreamTrackStatus::InQueue => out.in_queue_count += 1,
            StreamTrackStatus::NotDownloaded => out.missing.push(track.clone()),
        }
    }
    out
}

/// Helper to construct a process Command with CREATE_NO_WINDOW on Windows and null stdin.
pub fn silent_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

/// Sanitize artist and title strings so they are safe to use as Windows/POSIX file paths.
pub fn sanitize_filename(name: &str) -> String {
    let invalid_chars = ['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\0', '\n', '\r'];
    let cleaned: String = name
        .chars()
        .map(|c| if invalid_chars.contains(&c) { '_' } else { c })
        .collect();

    // Trim trailing and leading periods and spaces which are invalid on Windows
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "track".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Retrieve the download directory for downloaded audio files using configured library folders.
pub fn get_download_dir_for_folders(music_folders: &[String]) -> PathBuf {
    // 1. Try first configured music folder that exists
    for folder in music_folders {
        let trimmed = folder.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = PathBuf::from(trimmed);
        if p.exists() {
            let downloads = p.join("Downloads");
            if fs::create_dir_all(&downloads).is_ok() {
                return downloads;
            }
        }
    }

    // 2. Try user's Music or Downloads directory
    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        let music = home.join("Music");
        if music.exists() {
            let music_downloads = music.join("Downloads");
            if fs::create_dir_all(&music_downloads).is_ok() {
                return music_downloads;
            }
        }
        let downloads = home.join("Downloads");
        if downloads.exists() {
            return downloads;
        }
    }

    // 3. Fallback to app data downloads directory
    let fallback = crate::config::app_data_dir().join("downloads");
    let _ = fs::create_dir_all(&fallback);
    fallback
}

/// Retrieve the default download directory for audio files.
pub fn get_default_download_dir() -> PathBuf {
    let folders = crate::config::AppConfig::load().music_folders;
    get_download_dir_for_folders(&folders)
}

fn tool_filename(name: &str) -> String {
    #[cfg(windows)]
    {
        if name.to_ascii_lowercase().ends_with(".exe") {
            name.to_string()
        } else {
            format!("{name}.exe")
        }
    }
    #[cfg(not(windows))]
    {
        name.to_string()
    }
}

fn user_tools_bin_dir() -> PathBuf {
    crate::config::app_data_dir().join("bin")
}

fn exe_tools_bin_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("bin")))
}

/// Resolve an external tool binary with deterministic directory injection for testing.
///
/// Priority order:
/// 1. Explicit user-configured path (if present and points to an existing file).
/// 2. User-writable `%APPDATA%\Eclipse\bin\<name>` (allows non-admin updates).
/// 3. Bundled `<current_exe_dir>\bin\<name>` (next to installed `eclipse.exe`).
/// 4. Bare `<name>` (falls back to system `PATH`).
pub fn resolve_tool_with_dirs(
    name: &str,
    configured_path: Option<&Path>,
    user_bin_dir: Option<&Path>,
    exe_bin_dir: Option<&Path>,
) -> PathBuf {
    if let Some(cfg) = configured_path.filter(|p| p.is_file()) {
        return cfg.to_path_buf();
    }

    let filename = tool_filename(name);
    if let Some(dir) = user_bin_dir {
        let candidate = dir.join(&filename);
        if candidate.is_file() {
            return candidate;
        }
    }

    if let Some(dir) = exe_bin_dir {
        let candidate = dir.join(&filename);
        if candidate.is_file() {
            return candidate;
        }
    }

    PathBuf::from(name)
}

/// Resolve an external CLI tool (`yt-dlp`, `ffmpeg`, `ffprobe`, etc.) across
/// user override, `%APPDATA%\Eclipse\bin`, bundled `<exe_dir>\bin`, or bare `PATH`.
pub fn resolve_tool(name: &str) -> PathBuf {
    let user_bin = user_tools_bin_dir();
    let exe_bin = exe_tools_bin_dir();
    resolve_tool_with_dirs(name, None, Some(&user_bin), exe_bin.as_deref())
}

/// Extract a concrete parent directory for `yt-dlp --ffmpeg-location` when `ffmpeg`
/// resolved to an existing file on disk (e.g. `<exe_dir>\bin\ffmpeg.exe`).
pub fn resolve_ffmpeg_location_from_path(ffmpeg_path: &Path) -> Option<PathBuf> {
    if !ffmpeg_path.is_file() {
        return None;
    }
    ffmpeg_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty() && dir.is_dir())
        .map(Path::to_path_buf)
}

/// Resolve the directory containing bundled or user-overridden `ffmpeg`, if any.
pub fn resolve_ffmpeg_location() -> Option<PathBuf> {
    let resolved = resolve_tool("ffmpeg");
    resolve_ffmpeg_location_from_path(&resolved)
}

/// Build a child-process `PATH` value with existing Eclipse tool directories prepended
/// (user bin first, then bundled exe bin) so `yt-dlp` also discovers bundled `deno.exe`
/// without mutating the system `PATH`.
pub fn build_ytdlp_child_path(
    user_bin_dir: Option<&Path>,
    exe_bin_dir: Option<&Path>,
    inherited_path: Option<&std::ffi::OsStr>,
) -> Option<std::ffi::OsString> {
    let mut entries: Vec<PathBuf> = Vec::new();
    for dir in [user_bin_dir, exe_bin_dir].into_iter().flatten() {
        if dir.is_dir() && !entries.iter().any(|existing| existing == dir) {
            entries.push(dir.to_path_buf());
        }
    }
    if entries.is_empty() {
        return None;
    }
    if let Some(inherited) = inherited_path {
        for existing in std::env::split_paths(inherited) {
            if !existing.as_os_str().is_empty() && !entries.iter().any(|e| e == &existing) {
                entries.push(existing);
            }
        }
    }
    std::env::join_paths(entries).ok()
}

/// Construct a direct `yt-dlp` subprocess with `PYTHONUTF8=1` and Eclipse's local tool
/// `bin` directories prepended to the child's `PATH`.
fn configure_ytdlp_command(yt_dlp: &Path) -> std::process::Command {
    let mut cmd = silent_command(yt_dlp);
    cmd.env("PYTHONUTF8", "1");
    let user_bin = user_tools_bin_dir();
    let exe_bin = exe_tools_bin_dir();
    let inherited = std::env::var_os("PATH");
    if let Some(child_path) =
        build_ytdlp_child_path(Some(&user_bin), exe_bin.as_deref(), inherited.as_deref())
    {
        cmd.env("PATH", child_path);
    }
    cmd
}

/// Locate yt-dlp executable via Eclipse's local tool resolution first, then system PATH.
pub fn find_yt_dlp() -> Option<PathBuf> {
    let resolved = resolve_tool("yt-dlp");
    if resolved.is_file() {
        return Some(resolved);
    }

    // Check PATH via where.exe (Windows) or which (Unix)
    #[cfg(windows)]
    {
        if let Ok(output) = silent_command("where.exe").arg("yt-dlp").output() {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(first_line) = stdout.lines().next() {
                    let p = PathBuf::from(first_line.trim());
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }

        // Check common user Python Scripts directory
        if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            let py_dir = home.join("AppData\\Local\\Programs\\Python");
            if py_dir.is_dir() {
                if let Ok(entries) = fs::read_dir(py_dir) {
                    for entry in entries.flatten() {
                        let candidate = entry.path().join("Scripts\\yt-dlp.exe");
                        if candidate.is_file() {
                            return Some(candidate);
                        }
                    }
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Ok(output) = silent_command("which").arg("yt-dlp").output() {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(first_line) = stdout.lines().next() {
                    let p = PathBuf::from(first_line.trim());
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }

    None
}

fn json_value_to_youtube_match(
    val: &serde_json::Value,
    fallback_artist: &str,
    fallback_title: &str,
) -> Option<YouTubeAlternativeMatch> {
    let video_id = val.get("id").and_then(|v| v.as_str())?.trim();
    if video_id.is_empty()
        || !video_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let matched_title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(fallback_title)
        .to_string();
    let channel = val
        .get("uploader")
        .or_else(|| val.get("channel"))
        .and_then(|v| v.as_str())
        .unwrap_or(fallback_artist)
        .to_string();
    let duration = val
        .get("duration")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let thumbnail_url = val
        .get("thumbnail")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let description = val
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    Some(YouTubeAlternativeMatch {
        video_id: video_id.to_string(),
        title: matched_title,
        channel_title: channel,
        duration_secs: duration,
        thumbnail_url,
        description,
    })
}

/// Parse multi-line JSON objects emitted by `yt-dlp --flat-playlist --dump-json`.
fn parse_yt_dlp_search_json(
    stdout: &str,
    fallback_artist: &str,
    fallback_title: &str,
) -> Vec<YouTubeAlternativeMatch> {
    let mut matches = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(m) = json_value_to_youtube_match(&val, fallback_artist, fallback_title) {
                matches.push(m);
            }
        }
    }
    if matches.is_empty() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(stdout.trim()) {
            if let Some(m) = json_value_to_youtube_match(&val, fallback_artist, fallback_title) {
                matches.push(m);
            }
        }
    }
    matches
}

/// Key-less multi-candidate YouTube search using `yt-dlp` (`ytsearch{N}:{query}`),
/// falling back to direct HTTP search scraping.
pub fn search_youtube_candidates_keyless(
    query: &str,
    fallback_artist: &str,
    fallback_title: &str,
    max_results: usize,
) -> Result<Vec<YouTubeAlternativeMatch>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let limit = max_results.clamp(1, 10);

    // 1. Try yt-dlp multi-candidate JSON search if installed
    if let Some(yt_dlp) = find_yt_dlp() {
        let search_arg = format!("ytsearch{limit}:{trimmed}");
        let cookies_file = resolve_ytdlp_cookies_file(get_global_ytdlp_cookies_path().as_deref());
        let mut cmd = configure_ytdlp_command(&yt_dlp);
        cmd.args([
            "--flat-playlist",
            "--dump-json",
            "--no-warnings",
            "--no-playlist",
        ]);
        if let Some(ref cookies) = cookies_file {
            cmd.arg("--cookies").arg(cookies);
        }
        let output = cmd.arg(&search_arg).output();

        if let Ok(out) = output {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let candidates = parse_yt_dlp_search_json(&stdout, fallback_artist, fallback_title);
                if !candidates.is_empty() {
                    return Ok(candidates);
                }
            }
        }
    }

    // 2. Fall back to scraping YouTube search results via HTTP
    scrape_youtube_search(trimmed, fallback_artist, fallback_title).map(|m| vec![m])
}

/// Key-less YouTube video search fallback for a `StreamTrack` using the studio-first two-stage
/// query strategy and deterministic studio-version scorer.
pub fn resolve_youtube_match_keyless_for_track(
    track: &StreamTrack,
) -> Result<YouTubeAlternativeMatch, String> {
    let ranked = crate::streams::playback::resolve_ranked_candidates_with(track, |q, limit| {
        search_youtube_candidates_keyless(q, &track.artist, &track.title, limit)
    })?;
    ranked
        .into_iter()
        .next()
        .map(|s| s.candidate)
        .ok_or_else(|| {
            let query = build_match_query(&track.artist, &track.title);
            format!("No YouTube video match found for query: '{query}'")
        })
}

/// Key-less YouTube video search fallback using yt-dlp or direct web scraping.
pub fn resolve_youtube_match_keyless(
    artist: &str,
    title: &str,
) -> Result<YouTubeAlternativeMatch, String> {
    let track = StreamTrack::new("", title, artist, "", 0.0, None, "", "");
    resolve_youtube_match_keyless_for_track(&track)
}

/// Fallback YouTube HTML scraper to resolve video ID without any API keys or CLI dependencies.
pub fn scrape_youtube_search(
    query: &str,
    fallback_artist: &str,
    fallback_title: &str,
) -> Result<YouTubeAlternativeMatch, String> {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("https://www.youtube.com/results?search_query={encoded}");

    let response = ureq::get(&url)
        .set(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
        )
        .set("Accept-Language", "en-US,en;q=0.9")
        .timeout(std::time::Duration::from_secs(8))
        .call()
        .map_err(|e| format!("YouTube search scrape request failed: {e}"))?;

    let html = response
        .into_string()
        .map_err(|e| format!("Failed to read YouTube search response: {e}"))?;

    // Extract video ID from watch?v= links
    let mut search_pos = 0;
    while let Some(idx) = html[search_pos..].find("/watch?v=") {
        let start = search_pos + idx + 9;
        if let Some(potential_id) = html.get(start..start + 11) {
            if potential_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return Ok(YouTubeAlternativeMatch {
                    video_id: potential_id.to_string(),
                    title: format!("{fallback_artist} - {fallback_title}"),
                    channel_title: fallback_artist.to_string(),
                    duration_secs: 0.0,
                    thumbnail_url: None,
                    description: None,
                });
            }
        }
        search_pos = start;
    }

    Err(format!("No YouTube video match found for query: '{query}'"))
}

/// Resolve a track pairing: check manual override, then SQLite cache (with TTL),
/// then studio-version ranked search.
pub fn resolve_track_for_download(
    db: &Database,
    track: &StreamTrack,
) -> Result<YouTubeAlternativeMatch, String> {
    let api_key = CredentialStore::get_youtube_api_key().ok().flatten();
    crate::streams::playback::resolve_or_cached_match(db, api_key.as_deref(), track)
}

/// Tag an audio file with Title, Artist, Album, and optional Front Cover Art using lofty.
pub fn tag_audio_file(
    path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    art_bytes: Option<&[u8]>,
) -> Result<(), String> {
    tag_audio_file_with_genre(path, title, artist, album, art_bytes, None)
}

/// Tag an audio file with Title, Artist, Album, Genre, and optional Front Cover Art using lofty.
pub fn tag_audio_file_with_genre(
    path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    art_bytes: Option<&[u8]>,
    genre: Option<&str>,
) -> Result<(), String> {
    let mut tagged_file = Probe::open(path)
        .map_err(|e| format!("Failed to open file for tagging: {e}"))?
        .read()
        .map_err(|e| format!("Failed to read tags: {e}"))?;

    let tag = match tagged_file.primary_tag_mut() {
        Some(t) => t,
        None => {
            let tag_type = tagged_file.primary_tag_type();
            tagged_file.insert_tag(Tag::new(tag_type));
            tagged_file
                .primary_tag_mut()
                .ok_or_else(|| "Failed to initialize tag".to_string())?
        }
    };

    if !title.trim().is_empty() {
        tag.set_title(title.to_string());
    }
    if !artist.trim().is_empty() {
        tag.set_artist(artist.to_string());
    }
    if !album.trim().is_empty() {
        tag.set_album(album.to_string());
    }
    if let Some(g) = genre {
        let trimmed = g.trim();
        if !trimmed.is_empty() {
            tag.set_genre(trimmed.to_string());
        }
    }

    if let Some(art) = art_bytes {
        if !art.is_empty() {
            let pic = Picture::new_unchecked(
                PictureType::CoverFront,
                Some(MimeType::Jpeg),
                None,
                art.to_vec(),
            );
            tag.push_picture(pic);
        }
    }

    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| format!("Failed to write tags to audio file: {e}"))?;

    Ok(())
}

fn clean_album_tag_for_download(raw_album: &str) -> &str {
    let trimmed = raw_album.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("YouTube Music")
        || trimmed.eq_ignore_ascii_case("Unknown Album")
    {
        ""
    } else {
        trimmed
    }
}

/// Tag a downloaded audio file from a StreamTrack and optional cover art bytes using lofty.
/// If cover art is not provided or empty, falls back to fetching missing cover art online.
/// Resolves missing genre online via genre_fetcher before persisting tags.
pub fn tag_downloaded_file(
    path: &Path,
    track: &StreamTrack,
    cover_art: Option<&[u8]>,
) -> Result<(), String> {
    let clean_album = clean_album_tag_for_download(&track.album);
    let fallback_art;
    let art_bytes = match cover_art {
        Some(bytes) if !bytes.is_empty() => Some(bytes),
        _ => {
            fallback_art = crate::library::art_fetcher::fetch_missing_cover_art(
                &track.artist,
                &track.title,
                clean_album,
            );
            fallback_art.as_deref()
        }
    };

    let genre = crate::library::genre_fetcher::fetch_track_genre(&track.artist, &track.title);

    tag_audio_file_with_genre(
        path,
        &track.title,
        &track.artist,
        clean_album,
        art_bytes,
        genre.as_deref(),
    )
}

/// Maximum allowed size for streaming cache in bytes (500 MB).
pub const MAX_STREAM_CACHE_BYTES: u64 = 500 * 1024 * 1024;

fn strip_stream_id_prefix<'a>(raw: &'a str, provider: &str) -> &'a str {
    let dynamic_prefix = format!("stream:{provider}:");
    raw.strip_prefix("spotify:track:")
        .or_else(|| raw.strip_prefix("stream:spotify:"))
        .or_else(|| raw.strip_prefix("stream:deezer:"))
        .or_else(|| raw.strip_prefix("deezer:track:"))
        .or_else(|| raw.strip_prefix("deezer:"))
        .or_else(|| raw.strip_prefix(&dynamic_prefix))
        .unwrap_or(raw)
}

/// Helper to extract clean track ID for caching and lookup.
pub fn extract_stream_track_id(track: &StreamTrack) -> String {
    if !track.id.is_empty() {
        strip_stream_id_prefix(&track.id, &track.provider).to_string()
    } else if !track.uri.is_empty() {
        strip_stream_id_prefix(&track.uri, &track.provider).to_string()
    } else {
        sanitize_filename(&format!("{}_{}", track.artist, track.title))
    }
}

/// Retrieve the dedicated stream cache directory in the user app data directory (%APPDATA%\Eclipse\stream_cache).
pub fn get_stream_cache_dir() -> PathBuf {
    let dir = crate::config::app_data_dir().join("stream_cache");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Check if an audio stream file is already cached and valid (> 1024 bytes) in `cache_dir`.
/// If valid, touches the file to update its accessed/modified timestamp for LRU,
/// and returns Some((spotify_id, cache_path)). Otherwise returns None.
pub fn get_cached_stream_path_in_dir(cache_dir: &Path, track: &StreamTrack) -> Option<(String, PathBuf)> {
    let spotify_id = extract_stream_track_id(track);
    let safe_id = sanitize_filename(&spotify_id);
    let cache_path = cache_dir.join(format!("eclipse_stream_{safe_id}.mp3"));

    if cache_path.is_file() {
        if let Ok(meta) = fs::metadata(&cache_path) {
            if meta.len() > 1024 {
                // Update accessed and modified timestamp so LRU knows it was recently used
                if let Ok(file) = fs::OpenOptions::new().write(true).open(&cache_path) {
                    let _ = file.set_modified(SystemTime::now());
                }
                return Some((spotify_id, cache_path));
            }
        }
    }
    None
}

/// Check if an audio stream file is already cached and valid (> 1024 bytes).
pub fn get_cached_stream_path(track: &StreamTrack) -> Option<(String, PathBuf)> {
    get_cached_stream_path_in_dir(&get_stream_cache_dir(), track)
}

/// Prune a specific cache directory using LRU (least recently used) eviction.
/// Deletes oldest files until total size is <= 90% of max_bytes (or 0 if max_bytes is 0).
pub fn prune_stream_cache_dir(dir: &Path, max_bytes: u64) -> Result<usize, String> {
    if !dir.is_dir() {
        return Ok(0);
    }

    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read stream cache directory: {e}"))?;

    let mut files: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    let mut total_size: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Ok(meta) = entry.metadata() {
                let size = meta.len();
                total_size += size;
                let ts = meta
                    .modified()
                    .or_else(|_| meta.accessed())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                files.push((path, ts, size));
            }
        }
    }

    if total_size <= max_bytes {
        return Ok(0);
    }

    // Target 90% of max_bytes to avoid pruning thrash
    let target_size = (max_bytes * 9) / 10;
    // Sort oldest timestamp first (LRU)
    files.sort_by_key(|(_, ts, _)| *ts);

    let mut deleted_count = 0;
    for (path, _, size) in files {
        if total_size <= target_size {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total_size = total_size.saturating_sub(size);
            deleted_count += 1;
        }
    }

    Ok(deleted_count)
}

/// Prune the stream cache if total size exceeds max_bytes.
/// Deletes oldest files one by one until total cache size is under 90% of max_bytes.
/// Returns the number of files deleted.
pub fn prune_stream_cache(max_bytes: u64) -> Result<usize, String> {
    prune_stream_cache_dir(&get_stream_cache_dir(), max_bytes)
}

/// Calculate total bytes currently consumed by files in a directory.
pub fn get_stream_cache_size_in_dir(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total += meta.len();
            }
        }
    }
    total
}

/// Calculate total bytes currently consumed by files in the stream cache directory.
pub fn get_stream_cache_size() -> u64 {
    get_stream_cache_size_in_dir(&get_stream_cache_dir())
}

/// Clear all cached stream audio files in a specific directory.
/// Returns total bytes freed.
pub fn clear_stream_cache_dir(dir: &Path) -> Result<u64, String> {
    if !dir.is_dir() {
        return Ok(0);
    }

    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read stream cache directory: {e}"))?;

    let mut freed_bytes: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Ok(meta) = entry.metadata() {
                let size = meta.len();
                if fs::remove_file(&path).is_ok() {
                    freed_bytes += size;
                }
            }
        }
    }

    Ok(freed_bytes)
}

/// Clear all cached stream audio files in the stream cache directory.
/// Returns total bytes freed.
pub fn clear_stream_cache() -> Result<u64, String> {
    clear_stream_cache_dir(&get_stream_cache_dir())
}

/// Resolve and cache audio stream for a streaming track into `cache_dir`.
/// Outcome of resolving and caching a stream track on disk.
#[derive(Debug, Clone)]
pub struct CachedStreamResolution {
    pub spotify_id: String,
    pub cache_path: PathBuf,
    pub source_id: Option<String>,
    pub is_override: bool,
    pub ranked_candidates: Option<Vec<crate::streams::version::ScoredVersionCandidate>>,
}

/// Remove any cached `.mp3` stream file for `track` inside `cache_dir` (used on version switch/reset).
pub fn invalidate_cached_stream_file_in_dir(cache_dir: &Path, track: &StreamTrack) {
    let spotify_id = extract_stream_track_id(track);
    let safe_id = sanitize_filename(&spotify_id);
    let cache_path = cache_dir.join(format!("eclipse_stream_{safe_id}.mp3"));
    let _ = fs::remove_file(&cache_path);
}

/// Download and cache a specific YouTube `source_id` for `track` into `cache_dir`,
/// replacing any previously cached audio file for that track.
pub fn cache_stream_track_for_source_id_in_dir(
    cache_dir: &Path,
    track: &StreamTrack,
    source_id: &str,
) -> Result<(String, PathBuf), String> {
    let spotify_id = extract_stream_track_id(track);
    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create stream cache directory: {e}"))?;

    let safe_id = sanitize_filename(&spotify_id);
    let cache_path = cache_dir.join(format!("eclipse_stream_{safe_id}.mp3"));
    let _ = fs::remove_file(&cache_path);

    let cancel_flag = AtomicBool::new(false);
    let saved_path =
        download_audio_with_ytdlp(source_id, &cache_path, DownloadFormat::Mp3, &cancel_flag)?;
    let _ = prune_stream_cache_dir(cache_dir, MAX_STREAM_CACHE_BYTES);
    Ok((spotify_id, saved_path))
}

/// Resolve and cache audio stream for a streaming track, returning version metadata and any
/// freshly-ranked candidates for the in-memory `Switch Version` cache.
pub fn cache_stream_track_with_resolution_in_dir(
    cache_dir: &Path,
    db_path: Option<&Path>,
    track: &StreamTrack,
) -> Result<CachedStreamResolution, String> {
    let open_db = || match db_path {
        Some(p) => Database::open_at(p),
        None => Database::open(),
    };

    // 1. Instant cache lookup
    if let Some((spotify_id, cache_path)) = get_cached_stream_path_in_dir(cache_dir, track) {
        let (source_id, is_override) = open_db()
            .ok()
            .map(|db| {
                let key = track.provider_cache_key();
                if let Ok(Some(ov)) = db.get_stream_version_override(&key) {
                    (Some(ov.source_id), true)
                } else if let Ok(Some(cached)) = db.get_cached_stream_match(&key, None) {
                    (Some(cached.youtube_id), false)
                } else if track.provider.eq_ignore_ascii_case("youtube") && track.id.len() == 11 {
                    (Some(track.id.clone()), false)
                } else {
                    (None, false)
                }
            })
            .unwrap_or_else(|| {
                let fallback_id = (track.provider.eq_ignore_ascii_case("youtube")
                    && track.id.len() == 11)
                    .then(|| track.id.clone());
                (fallback_id, false)
            });

        return Ok(CachedStreamResolution {
            spotify_id,
            cache_path,
            source_id,
            is_override,
            ranked_candidates: None,
        });
    }

    let spotify_id = extract_stream_track_id(track);
    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create stream cache directory: {e}"))?;

    let safe_id = sanitize_filename(&spotify_id);
    let cache_path = cache_dir.join(format!("eclipse_stream_{safe_id}.mp3"));
    let cancel_flag = AtomicBool::new(false);

    let db = open_db().map_err(|e| format!("Failed to open library database: {e}"))?;
    let cache_key = track.provider_cache_key();

    // 2. Check manual override first (works for Spotify, Deezer, and YouTube tracks alike)
    if let Ok(Some(ov)) = db.get_stream_version_override(&cache_key) {
        let saved_path = download_audio_with_ytdlp(
            &ov.source_id,
            &cache_path,
            DownloadFormat::Mp3,
            &cancel_flag,
        )?;
        let _ = prune_stream_cache_dir(cache_dir, MAX_STREAM_CACHE_BYTES);
        return Ok(CachedStreamResolution {
            spotify_id,
            cache_path: saved_path,
            source_id: Some(ov.source_id),
            is_override: true,
            ranked_candidates: None,
        });
    }

    // 3. Direct YouTube video ID without override
    if track.provider.eq_ignore_ascii_case("youtube")
        && !track.id.is_empty()
        && track.id.len() == 11
    {
        let saved_path =
            download_audio_with_ytdlp(&track.id, &cache_path, DownloadFormat::Mp3, &cancel_flag)?;
        let _ = prune_stream_cache_dir(cache_dir, MAX_STREAM_CACHE_BYTES);
        return Ok(CachedStreamResolution {
            spotify_id,
            cache_path: saved_path,
            source_id: Some(track.id.clone()),
            is_override: false,
            ranked_candidates: None,
        });
    }

    // 4. Resolve via TTL match cache or studio-version scorer; retry once on stale cached match
    let cached_match = db
        .get_cached_stream_match(
            &cache_key,
            Some(crate::library::db::DEFAULT_STREAM_MATCH_TTL_SECS),
        )
        .ok()
        .flatten();

    let (mut video_id, from_cache, mut ranked_candidates) = if let Some(cached) = cached_match {
        (cached.youtube_id, true, None)
    } else {
        let api_key = CredentialStore::get_youtube_api_key().ok().flatten();
        let resolved = crate::streams::playback::resolve_or_cached_match_detailed(
            &db,
            api_key.as_deref(),
            track,
        )
        .map_err(|e| format!("Failed to match stream track: {e}"))?;
        (
            resolved.matched.video_id,
            false,
            resolved.ranked_candidates,
        )
    };

    let saved_path = match download_audio_with_ytdlp(
        &video_id,
        &cache_path,
        DownloadFormat::Mp3,
        &cancel_flag,
    ) {
        Ok(p) => p,
        Err(first_err) if from_cache => {
            let _ = db.invalidate_stream_match(&cache_key);
            let api_key = CredentialStore::get_youtube_api_key().ok().flatten();
            let re_resolved = crate::streams::playback::resolve_or_cached_match_detailed(
                &db,
                api_key.as_deref(),
                track,
            )
            .map_err(|e| {
                format!(
                    "Failed to re-resolve stream track after cache invalidation ({first_err}): {e}"
                )
            })?;
            video_id = re_resolved.matched.video_id;
            ranked_candidates = re_resolved.ranked_candidates;
            download_audio_with_ytdlp(
                &video_id,
                &cache_path,
                DownloadFormat::Mp3,
                &cancel_flag,
            )?
        }
        Err(e) => return Err(e),
    };

    let _ = prune_stream_cache_dir(cache_dir, MAX_STREAM_CACHE_BYTES);

    Ok(CachedStreamResolution {
        spotify_id,
        cache_path: saved_path,
        source_id: Some(video_id),
        is_override: false,
        ranked_candidates,
    })
}

/// Returns (spotify_id, cache_path) on success.
pub fn cache_stream_track_in_dir(
    cache_dir: &Path,
    db_path: Option<&Path>,
    track: &StreamTrack,
) -> Result<(String, PathBuf), String> {
    let resolved = cache_stream_track_with_resolution_in_dir(cache_dir, db_path, track)?;
    Ok((resolved.spotify_id, resolved.cache_path))
}

/// Resolve and cache audio stream for a streaming track into a symphonia-compatible .mp3 file.
/// Returns (spotify_id, cache_path) on success.
pub fn cache_stream_track(track: &StreamTrack) -> Result<(String, PathBuf), String> {
    cache_stream_track_in_dir(&get_stream_cache_dir(), None, track)
}

/// Probe audio tags and properties for true sample rate, bit depth, and bitrate.
/// Returns `(0, 0, 0)` (or `0` for unknown fields) instead of fabricating bit depth or bitrate.
pub fn probe_track_audio_specs(path: &Path, _format: DownloadFormat) -> (u32, u16, u32) {
    if let Ok(tagged_file) = Probe::open(path).and_then(|p| p.read()) {
        let props = tagged_file.properties();
        let sample_rate = props.sample_rate().unwrap_or(0);
        let bitrate_kbps = props.audio_bitrate().or_else(|| props.overall_bitrate()).unwrap_or(0);
        let bit_depth = props.bit_depth().map(|b| b as u16).unwrap_or(0);
        (sample_rate, bit_depth, bitrate_kbps)
    } else {
        (0, 0, 0)
    }
}

/// Helper to extract all candidate streaming URIs and IDs for a stream track.
pub fn get_stream_candidate_uris(track: &StreamTrack) -> Vec<String> {
    let mut candidates = Vec::new();

    if !track.uri.trim().is_empty() {
        candidates.push(track.uri.trim().to_string());
    }
    if !track.id.trim().is_empty() {
        candidates.push(track.id.trim().to_string());
    }

    let clean_id = track
        .id
        .strip_prefix("spotify:track:")
        .or_else(|| track.id.strip_prefix("stream:spotify:"))
        .or_else(|| track.id.strip_prefix(&format!("stream:{}:", track.provider)))
        .unwrap_or(&track.id)
        .trim();

    let uri_clean_id = track
        .uri
        .strip_prefix("spotify:track:")
        .or_else(|| track.uri.strip_prefix("stream:spotify:"))
        .or_else(|| track.uri.strip_prefix(&format!("stream:{}:", track.provider)))
        .unwrap_or(&track.uri)
        .trim();

    for id_str in [clean_id, uri_clean_id] {
        if !id_str.is_empty() {
            candidates.push(format!("spotify:track:{id_str}"));
            candidates.push(format!("stream:spotify:{id_str}"));
            candidates.push(format!("stream:{}:{id_str}", track.provider));
            if !track.provider.eq_ignore_ascii_case("youtube") {
                candidates.push(format!("stream:youtube:{id_str}"));
            }
        }
    }

    candidates.sort();
    candidates.dedup();
    candidates
}

/// Auto-link saved playlists and tracks to newly downloaded local file path.
/// Upgrades matching stream track entries in SQLite to local tracks.
pub fn auto_link_downloaded_track_to_playlists(
    db: &Database,
    local_path: &Path,
    track: &StreamTrack,
    local_track_id: i64,
    format: DownloadFormat,
) -> usize {
    let candidates = get_stream_candidate_uris(track);
    let path_str = local_path.to_string_lossy().to_string();
    let format_str = format.label();
    let conn = db.lock_conn();
    let mut upgraded_count = 0;

    // Find all track rows in tracks table matching any candidate URI or URL
    let mut matching_track_ids = Vec::new();
    for cand in &candidates {
        if let Ok(mut stmt) = conn.prepare("SELECT id FROM tracks WHERE path = ?1 OR url = ?1") {
            if let Ok(rows) = stmt.query_map(rusqlite::params![cand], |r| r.get::<_, i64>(0)) {
                for id_res in rows.flatten() {
                    if id_res != local_track_id {
                        matching_track_ids.push(id_res);
                    }
                }
            }
        }
    }

    // Also match by partial clean id if long enough (e.g. spotify track ids are 22 chars)
    let clean_id = track
        .id
        .strip_prefix("spotify:track:")
        .or_else(|| track.id.strip_prefix("stream:spotify:"))
        .unwrap_or(&track.id)
        .trim();
    if clean_id.len() >= 8 {
        let pattern = format!("%{clean_id}%");
        if let Ok(mut stmt) =
            conn.prepare("SELECT id FROM tracks WHERE (path LIKE ?1 OR url LIKE ?1) AND id != ?2")
        {
            if let Ok(rows) = stmt.query_map(rusqlite::params![pattern, local_track_id], |r| {
                r.get::<_, i64>(0)
            }) {
                for id_res in rows.flatten() {
                    matching_track_ids.push(id_res);
                }
            }
        }
    }

    matching_track_ids.sort();
    matching_track_ids.dedup();

    // Re-link playlist_items to the new local track ID
    for old_id in &matching_track_ids {
        if let Ok(affected) = conn.execute(
            "UPDATE OR IGNORE playlist_items SET track_id = ?1 WHERE track_id = ?2",
            rusqlite::params![local_track_id, old_id],
        ) {
            upgraded_count += affected;
        }
        let _ = conn.execute(
            "DELETE FROM playlist_items WHERE track_id = ?1",
            rusqlite::params![old_id],
        );
        let _ = conn.execute(
            "DELETE FROM tracks WHERE id = ?1",
            rusqlite::params![old_id],
        );
    }

    // Ensure the local track row has format, path, and source = 'local'
    let _ = conn.execute(
        "UPDATE tracks SET path = ?1, format = ?2, source = 'local' WHERE id = ?3",
        rusqlite::params![path_str, format_str, local_track_id],
    );

    // If an optional playlist_tracks table exists in the schema, update it as well
    let has_playlist_tracks: bool = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='playlist_tracks'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|c| c > 0)
        .unwrap_or(false);

    if has_playlist_tracks {
        for cand in &candidates {
            let _ = conn.execute(
                "UPDATE playlist_tracks SET path = ?1, format = ?2 WHERE path = ?3",
                rusqlite::params![path_str, format_str, cand],
            );
        }
    }

    upgraded_count
}

/// Index a newly downloaded and tagged audio file into the SQLite tracks database.
/// Returns (local_track_id, sample_rate, bit_depth).
pub fn index_downloaded_track(
    db: &Database,
    path: &Path,
    track: &StreamTrack,
    format: DownloadFormat,
) -> Result<(i64, u32, u16), String> {
    index_downloaded_track_with_genre_opt(db, path, track, format, false)
}

/// Index a newly downloaded audio file, writing genre tags into the audio file only when
/// `write_genre_tags` is explicitly `true`.
pub fn index_downloaded_track_with_genre_opt(
    db: &Database,
    path: &Path,
    track: &StreamTrack,
    format: DownloadFormat,
    write_genre_tags: bool,
) -> Result<(i64, u32, u16), String> {
    let (probed_sample_rate, probed_bit_depth, probed_bitrate) = probe_track_audio_specs(path, format);

    let mut inspected = crate::library::scanner::inspect_audio_file(path).unwrap_or_else(|| Track {
        path: path.to_string_lossy().to_string(),
        title: if !track.title.trim().is_empty() {
            track.title.clone()
        } else {
            "Unknown Title".to_string()
        },
        artist: track.artist.clone(),
        album_artist: String::new(),
        album: clean_album_tag_for_download(&track.album).to_string(),
        duration_secs: track.duration_secs,
        format: format.label().to_string(),
        folder: path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        sample_rate: probed_sample_rate,
        bitrate_kbps: probed_bitrate,
        ..Default::default()
    });

    inspected.format = format.label().to_string();
    if inspected.sample_rate == 0 && probed_sample_rate > 0 {
        inspected.sample_rate = probed_sample_rate;
    }
    if inspected.bitrate_kbps == 0 && probed_bitrate > 0 {
        inspected.bitrate_kbps = probed_bitrate;
    }

    let local_path_str = path.to_string_lossy().to_string();
    let format_str = format.label();
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    inspected.added_at = now;

    // If local_path does not exist yet in tracks, but a streaming row matches this track,
    // upgrade the existing streaming row in tracks directly so row ID and playlist links are preserved.
    let candidates = get_stream_candidate_uris(track);
    let existing_local_id = {
        let conn = db.lock_conn();
        conn.query_row(
            "SELECT id FROM tracks WHERE path = ?1",
            rusqlite::params![local_path_str],
            |r| r.get::<_, i64>(0),
        )
        .ok()
    };

    if existing_local_id.is_none() {
        let conn = db.lock_conn();
        for cand in &candidates {
            if let Ok(mut stmt) = conn.prepare("SELECT id FROM tracks WHERE path = ?1 OR url = ?1") {
                if let Ok(mut rows) = stmt.query(rusqlite::params![cand]) {
                    if let Ok(Some(row)) = rows.next() {
                        if let Ok(old_id) = row.get::<_, i64>(0) {
                            let _ = conn.execute(
                                "UPDATE tracks SET path = ?1, codec = ?2, source = 'local', added = ?3 WHERE id = ?4",
                                rusqlite::params![local_path_str, format_str, now, old_id],
                            );
                            break;
                        }
                    }
                }
            }
        }
    }

    // Populate genre if missing or unknown prior to SQLite insertion
    if crate::library::genre_fetcher::is_missing_or_unknown_genre(&inspected.genre) {
        if let Some(genre) =
            crate::library::genre_fetcher::fetch_track_genre(&inspected.artist, &inspected.title)
        {
            let trimmed = genre.trim();
            if !trimmed.is_empty() {
                inspected.genre = trimmed.to_string();
                if write_genre_tags {
                    let _ = crate::library::genre_fetcher::embed_genre_in_file(path, trimmed);
                }
            }
        }
    }

    let track_id = db
        .insert_track(&inspected)
        .map_err(|e| format!("Failed to insert track into SQLite library: {e}"))?;
    let _ = db.set_track_added_at(track_id, now);

    if !inspected.genre.is_empty() {
        let _ = db.update_track_genre(track_id, &inspected.genre);
    }

    // Auto-link any playlist references to this newly downloaded local file
    auto_link_downloaded_track_to_playlists(db, path, track, track_id, format);

    let final_sr = if inspected.sample_rate > 0 {
        inspected.sample_rate
    } else {
        probed_sample_rate
    };

    Ok((track_id, final_sr, probed_bit_depth))
}

/// Helper for indexing a downloaded track returning only the local track ID.
pub fn index_downloaded_track_id(
    db: &Database,
    path: &Path,
    track: &StreamTrack,
    format: DownloadFormat,
) -> Result<i64, String> {
    index_downloaded_track(db, path, track, format).map(|(id, _, _)| id)
}

const MAX_YTDLP_INLINE_ERROR_CHARS: usize = 140;
const MAX_YTDLP_STDERR_CAPTURE_BYTES: usize = 64 * 1024;

/// Strip ANSI escape sequences (CSI / OSC) from subprocess output.
fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Truncate a string cleanly on a UTF-8 character boundary to at most `max_chars` characters.
fn truncate_utf8_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 3 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

/// Actionable inline card summary shown when YouTube flags a download with a bot check.
pub const YOUTUBE_BOT_CHECK_SUMMARY: &str =
    "YouTube bot check — pause VPN/WARP, wait, or set cookies.txt in Settings.";

/// Inline note assigned to remaining Retry Failed queue items when a bot check pauses the batch.
pub const RETRY_PAUSED_BOT_CHECK_MSG: &str =
    "Retry paused — YouTube bot check detected. Pause VPN/WARP, wait, or set cookies.txt in Settings.";

/// Structured `yt-dlp` error preserving both a concise inline summary and the full untruncated `ERROR:` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtdlpError {
    pub inline: String,
    pub full: String,
    pub is_bot_check: bool,
}

impl YtdlpError {
    fn plain(msg: impl Into<String>) -> Self {
        let full = msg.into();
        let is_bot_check = is_youtube_bot_check(&full);
        let inline = if is_bot_check {
            YOUTUBE_BOT_CHECK_SUMMARY.to_string()
        } else {
            truncate_utf8_chars(&full, MAX_YTDLP_INLINE_ERROR_CHARS)
        };
        Self {
            inline,
            full,
            is_bot_check,
        }
    }
}

/// Case-insensitive detection for YouTube bot checks matching both straight `'` and curly `’` apostrophes.
pub fn is_youtube_bot_check(text: &str) -> bool {
    let normalized = text.replace(['\u{2019}', '\u{2018}'], "'").to_ascii_lowercase();
    normalized.contains("sign in to confirm you")
}

/// Extract both a concise inline error summary and the full untruncated ANSI-stripped `ERROR:` line from `yt-dlp` `stderr`.
pub fn extract_ytdlp_error_details(stderr: &str, code: Option<i32>) -> YtdlpError {
    let cleaned = strip_ansi_codes(stderr);
    let lines: Vec<&str> = cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    let full = lines
        .iter()
        .rev()
        .find_map(|line| {
            let trimmed = line
                .strip_prefix("ERROR:")
                .or_else(|| line.strip_prefix("error:"))
                .map(str::trim);
            trimmed.filter(|t| !t.is_empty()).map(str::to_string)
        })
        .or_else(|| lines.last().map(|l| (*l).to_string()))
        .unwrap_or_else(|| match code {
            Some(c) => format!("yt-dlp exited with status {c}"),
            None => "yt-dlp exited with non-zero status".to_string(),
        });

    let is_bot_check = is_youtube_bot_check(&full) || is_youtube_bot_check(&cleaned);
    let inline = if is_bot_check {
        YOUTUBE_BOT_CHECK_SUMMARY.to_string()
    } else {
        truncate_utf8_chars(&full, MAX_YTDLP_INLINE_ERROR_CHARS)
    };

    YtdlpError {
        inline,
        full,
        is_bot_check,
    }
}

/// Extract a concise, human-readable error line from `yt-dlp` `stderr`.
///
/// - Strips ANSI escape codes.
/// - Prefers the last non-empty line starting with `ERROR:` (trimming the prefix).
/// - Detects YouTube bot checks (`sign in to confirm you...`, straight or curly apostrophe).
/// - Falls back to the last non-empty line of `stderr`.
/// - Falls back to `yt-dlp exited with status <code>` only when `stderr` is empty.
/// - Truncates non-bot-check inline errors cleanly on a UTF-8 char boundary (`<= 140` chars).
pub fn extract_ytdlp_error(stderr: &str, code: Option<i32>) -> String {
    extract_ytdlp_error_details(stderr, code).inline
}

/// Validate a YouTube video ID before passing it to `yt-dlp` (standard 11-char `[A-Za-z0-9_-]`).
pub fn validate_youtube_video_id(video_id: &str) -> Result<&str, String> {
    let trimmed = video_id.trim();
    if trimmed.len() != 11
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "Invalid YouTube video ID: '{}'",
            truncate_utf8_chars(trimmed, 32)
        ));
    }
    Ok(trimmed)
}

/// Build the direct `yt-dlp` argument vector for audio extraction.
/// Includes `--cookies <path>` only when `cookies_path` points to an existing file on disk.
pub fn build_ytdlp_download_args(
    video_url: &str,
    out_template: &str,
    format: DownloadFormat,
    cookies_path: Option<&Path>,
) -> Vec<String> {
    build_ytdlp_download_args_with_ffmpeg(video_url, out_template, format, cookies_path, None)
}

/// Build the direct `yt-dlp` argument vector for audio extraction, optionally passing
/// `--ffmpeg-location <dir>` when a concrete local `ffmpeg` directory is resolved.
pub fn build_ytdlp_download_args_with_ffmpeg(
    video_url: &str,
    out_template: &str,
    format: DownloadFormat,
    cookies_path: Option<&Path>,
    ffmpeg_location: Option<&Path>,
) -> Vec<String> {
    let mut args = Vec::with_capacity(20);
    if matches!(format, DownloadFormat::M4a) {
        // Prefer native m4a when available, falling back to bestaudio + ffmpeg conversion to m4a.
        args.push("-f".to_string());
        args.push("bestaudio[ext=m4a]/bestaudio".to_string());
    }
    args.extend([
        "-x".to_string(),
        "--audio-format".to_string(),
        format.ext().to_string(),
        "--audio-quality".to_string(),
        "0".to_string(),
        "-o".to_string(),
        out_template.to_string(),
        "--no-playlist".to_string(),
        "--no-warnings".to_string(),
        "--sleep-requests".to_string(),
        "1".to_string(),
    ]);
    if let Some(ffmpeg_dir) = ffmpeg_location.filter(|p| p.is_dir()) {
        if !args
            .iter()
            .any(|a| a == "--ffmpeg-location" || a.starts_with("--ffmpeg-location="))
        {
            args.push("--ffmpeg-location".to_string());
            args.push(ffmpeg_dir.to_string_lossy().to_string());
        }
    }
    if let Some(cookies) = cookies_path.filter(|p| p.is_file()) {
        args.push("--cookies".to_string());
        args.push(cookies.to_string_lossy().to_string());
    }
    args.push("--".to_string());
    args.push(video_url.to_string());
    args
}

/// Drain a pipe reader until EOF on a worker thread while retaining at most `max_bytes`
/// so the subprocess can never deadlock on a full OS pipe buffer.
fn drain_pipe_bounded<R: std::io::Read>(mut reader: R, max_bytes: usize) -> String {
    let mut captured = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if captured.len() < max_bytes {
                    let take = n.min(max_bytes - captured.len());
                    captured.extend_from_slice(&chunk[..take]);
                }
            }
        }
    }
    String::from_utf8_lossy(&captured).into_owned()
}

/// Download audio stream via yt-dlp to destination path.
pub fn download_audio_with_ytdlp(
    video_id: &str,
    target_path: &Path,
    format: DownloadFormat,
    cancel_flag: &AtomicBool,
) -> Result<PathBuf, String> {
    let configured = get_global_ytdlp_cookies_path();
    download_audio_with_ytdlp_detailed(
        video_id,
        target_path,
        format,
        configured.as_deref(),
        cancel_flag,
    )
    .map_err(|e| e.inline)
}

fn download_audio_with_ytdlp_detailed(
    video_id: &str,
    target_path: &Path,
    format: DownloadFormat,
    configured_cookies: Option<&str>,
    cancel_flag: &AtomicBool,
) -> Result<PathBuf, YtdlpError> {
    let yt_dlp = find_yt_dlp().ok_or_else(|| {
        YtdlpError::plain(
            "yt-dlp is required to download and extract audio streams. Please install yt-dlp.",
        )
    })?;

    if cancel_flag.load(Ordering::Relaxed) {
        return Err(YtdlpError::plain("Download cancelled by user"));
    }

    let valid_id = validate_youtube_video_id(video_id).map_err(YtdlpError::plain)?;
    let video_url = format!("https://www.youtube.com/watch?v={valid_id}");
    let stem = target_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| sanitize_filename(valid_id));
    // Escape '%' as '%%' for yt-dlp output template syntax (which parses %(ext)s)
    let escaped_stem = stem.replace('%', "%%");
    let out_template = target_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{escaped_stem}.%(ext)s"));

    let ext = format.ext();
    let out_template_str = out_template.to_string_lossy().to_string();
    let cookies_file = resolve_ytdlp_cookies_file(configured_cookies);
    let ffmpeg_location = resolve_ffmpeg_location();
    let args = build_ytdlp_download_args_with_ffmpeg(
        &video_url,
        &out_template_str,
        format,
        cookies_file.as_deref(),
        ffmpeg_location.as_deref(),
    );

    let mut child = configure_ytdlp_command(&yt_dlp)
        .args(&args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| YtdlpError::plain(format!("Failed to launch yt-dlp: {e}")))?;

    // Drain stderr concurrently on a bounded reader thread so yt-dlp can never deadlock on a full pipe.
    let stderr_handle = child.stderr.take().map(|pipe| {
        thread::spawn(move || drain_pipe_bounded(pipe, MAX_YTDLP_STDERR_CAPTURE_BYTES))
    });

    // Poll child process while checking cancellation token
    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            return Err(YtdlpError::plain("Download cancelled by user"));
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                let full_stderr = stderr_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();

                if !status.success() {
                    let trimmed_full = full_stderr.trim();
                    if !trimmed_full.is_empty() {
                        eprintln!(
                            "[Eclipse][yt-dlp] failed (status={:?}, video_id={valid_id}):\n{trimmed_full}",
                            status.code()
                        );
                    }
                    let mut details = extract_ytdlp_error_details(&full_stderr, status.code());
                    let lower_full = trimmed_full.to_lowercase();
                    if !details.is_bot_check
                        && (lower_full.contains("ffmpeg") || lower_full.contains("ffprobe"))
                    {
                        details.inline = truncate_utf8_chars(
                            &format!(
                                "ffmpeg missing (winget install Gyan.FFmpeg): {}",
                                details.inline
                            ),
                            MAX_YTDLP_INLINE_ERROR_CHARS,
                        );
                    }
                    return Err(details);
                }
                break;
            }
            Ok(None) => {
                thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = stderr_handle {
                    let _ = h.join();
                }
                return Err(YtdlpError::plain(format!(
                    "Error waiting for yt-dlp process: {e}"
                )));
            }
        }
    }

    // Determine the produced file (yt-dlp unescapes %% back to % in the final file name on disk)
    let produced_file = target_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{stem}.{ext}"));
    if produced_file.is_file() {
        // Rename to the requested target filename
        if produced_file != target_path {
            if target_path.exists() {
                let _ = fs::remove_file(target_path);
            }
            let _ = fs::rename(&produced_file, target_path);
        }
        return Ok(target_path.to_path_buf());
    }

    // Fallback: check raw out_template extension in case yt-dlp preserved template characters
    let fallback_file = out_template.with_extension(ext);
    if fallback_file.is_file() {
        if fallback_file != target_path {
            if target_path.exists() {
                let _ = fs::remove_file(target_path);
            }
            let _ = fs::rename(&fallback_file, target_path);
        }
        return Ok(target_path.to_path_buf());
    }

    if target_path.is_file() {
        return Ok(target_path.to_path_buf());
    }

    Err(YtdlpError::plain(format!(
        "Audio download completed but output file was not found at {:?}",
        target_path
    )))
}

/// Strict sequential cap for background downloads (at most 1 active `yt-dlp` process at a time).
pub const MAX_CONCURRENT_DOWNLOADS: usize = 1;

/// Pacing pause between consecutive queued downloads to avoid rapid-burst IP blocks.
const INTER_DOWNLOAD_DELAY: Duration = Duration::from_millis(1750);

/// Sleep up to `duration` on a background worker thread, exiting immediately on shutdown or cancellation.
fn sleep_interruptible(duration: Duration, shutdown: &AtomicBool, cancel: &AtomicBool) -> bool {
    if duration.is_zero() {
        return !shutdown.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed);
    }
    let deadline = Instant::now() + duration;
    loop {
        if shutdown.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let step = (deadline - now).min(Duration::from_millis(50));
        thread::sleep(step);
    }
}

struct DownloadManagerInner {
    pending_queue: VecDeque<String>,
    running_jobs: HashMap<String, u64>,
    retry_batch_jobs: HashSet<String>,
    next_gen: u64,
    jobs: HashMap<String, DownloadJob>,
    cancellations: HashMap<String, Arc<AtomicBool>>,
    data_dir: Option<PathBuf>,
    music_folders: Vec<String>,
    write_genre_tags: bool,
    ytdlp_cookies_path: Option<String>,
    shutdown: Arc<AtomicBool>,
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl DownloadManagerInner {
    fn new(data_dir: Option<PathBuf>) -> Self {
        Self {
            pending_queue: VecDeque::new(),
            running_jobs: HashMap::new(),
            retry_batch_jobs: HashSet::new(),
            next_gen: 0,
            jobs: HashMap::new(),
            cancellations: HashMap::new(),
            data_dir,
            music_folders: Vec::new(),
            write_genre_tags: false,
            ytdlp_cookies_path: None,
            shutdown: Arc::new(AtomicBool::new(false)),
            repaint_ctx: Arc::new(Mutex::new(None)),
        }
    }

    /// Stop remaining queued items from an active Retry Failed batch after a YouTube bot check.
    fn pause_remaining_retry_batch_on_bot_check(
        &mut self,
        trigger_detail: Option<&str>,
    ) -> Vec<DownloadJob> {
        let mut paused = Vec::new();
        if self.retry_batch_jobs.is_empty() {
            return paused;
        }
        let retry_ids = std::mem::take(&mut self.retry_batch_jobs);
        self.pending_queue.retain(|jid| {
            if !retry_ids.contains(jid) {
                return true;
            }
            if let Some(flag) = self.cancellations.remove(jid) {
                flag.store(true, Ordering::Relaxed);
            }
            if let Some(job) = self.jobs.get_mut(jid) {
                if job.is_active() {
                    job.status = DownloadStatus::Failed(RETRY_PAUSED_BOT_CHECK_MSG.to_string());
                    job.error = Some(RETRY_PAUSED_BOT_CHECK_MSG.to_string());
                    job.error_detail = trigger_detail.map(str::to_string);
                    paused.push(job.clone());
                }
            }
            false
        });
        paused
    }

    /// Extract up to (MAX_CONCURRENT_DOWNLOADS - running_jobs.len()) tasks from the pending queue.
    fn pop_next_tasks_to_start(
        &mut self,
    ) -> Vec<(String, u64, StreamTrack, DownloadFormat, Arc<AtomicBool>)> {
        let mut tasks = Vec::new();
        if self.shutdown.load(Ordering::Relaxed) {
            return tasks;
        }
        while self.running_jobs.len() < MAX_CONCURRENT_DOWNLOADS {
            let Some(job_id) = self.pending_queue.pop_front() else {
                break;
            };

            let Some(job) = self.jobs.get_mut(&job_id) else {
                continue;
            };

            let cancel_flag = self
                .cancellations
                .entry(job_id.clone())
                .or_insert_with(|| Arc::new(AtomicBool::new(false)))
                .clone();

            if cancel_flag.load(Ordering::Relaxed) || job.is_failed() || job.is_completed() {
                continue;
            }

            self.next_gen = self.next_gen.wrapping_add(1).max(1);
            let job_gen = self.next_gen;
            self.running_jobs.insert(job_id.clone(), job_gen);
            tasks.push((job_id, job_gen, job.track.clone(), job.format, cancel_flag));
        }
        tasks
    }
}

#[inline]
fn lock_inner(inner: &Mutex<DownloadManagerInner>) -> std::sync::MutexGuard<'_, DownloadManagerInner> {
    match inner.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            eprintln!("[WARN] Recovering from poisoned DownloadManagerInner mutex");
            poisoned.into_inner()
        }
    }
}

fn open_db_for_persistence(data_dir: Option<&Path>) -> Option<Database> {
    if let Some(dir) = data_dir {
        Database::open_at(&dir.join("library.db")).ok()
    } else if cfg!(test) {
        None
    } else {
        Database::open().ok()
    }
}

fn job_to_db_record(
    job: &DownloadJob,
    status: &str,
    output_path: Option<&Path>,
    error_msg: Option<&str>,
) -> DownloadJobRecord {
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let dur = if job.track.duration_secs > 0.0 {
        Some(job.track.duration_secs.round() as i64)
    } else {
        None
    };
    DownloadJobRecord {
        id: job.id.clone(),
        title: job.track.title.clone(),
        artist: job.track.artist.clone(),
        album: (!job.track.album.trim().is_empty()).then(|| job.track.album.clone()),
        duration_secs: dur,
        source_url: (!job.track.uri.trim().is_empty()).then(|| job.track.uri.clone()),
        provider_key: (!job.track.id.trim().is_empty()).then(|| job.track.id.clone()),
        cover_url: job.track.art_url.clone(),
        format: job.format.label().to_string(),
        status: status.to_string(),
        output_path: output_path.map(|p| p.to_string_lossy().to_string()),
        error_msg: error_msg.map(str::to_string),
        created_at: job.created_at_secs as i64,
        updated_at: now,
    }
}

fn db_record_to_job(rec: DownloadJobRecord) -> DownloadJob {
    let format = DownloadFormat::from_ext(&rec.format).unwrap_or(DownloadFormat::M4a);
    let track_id = rec.provider_key.unwrap_or_else(|| rec.id.clone());
    let track_uri = rec.source_url.unwrap_or_else(|| track_id.clone());
    let mut track = StreamTrack::new(
        track_id,
        rec.title,
        rec.artist,
        rec.album.unwrap_or_default(),
        rec.duration_secs.unwrap_or(0).max(0) as f64,
        rec.cover_url,
        track_uri,
        "deezer",
    );
    let status = match rec.status.as_str() {
        "completed" => {
            let p = PathBuf::from(rec.output_path.clone().unwrap_or_default());
            if !p.as_os_str().is_empty() {
                track.local_path = Some(p.to_string_lossy().to_string());
            }
            DownloadStatus::Completed(p)
        }
        "failed" => DownloadStatus::Failed(
            rec.error_msg
                .clone()
                .unwrap_or_else(|| "Download failed".to_string()),
        ),
        _ => DownloadStatus::Queued,
    };
    DownloadJob {
        id: rec.id,
        track,
        format,
        status,
        created_at_secs: rec.created_at.max(0) as u64,
        error: rec.error_msg,
        error_detail: None,
    }
}

fn persist_job_record(data_dir: Option<&Path>, rec: &DownloadJobRecord) {
    if let Some(db) = open_db_for_persistence(data_dir) {
        let _ = db.upsert_download_job(rec);
    }
}

fn persist_job_status(
    data_dir: Option<&Path>,
    job_id: &str,
    status: &str,
    output_path: Option<&Path>,
    error_msg: Option<&str>,
) {
    if let Some(db) = open_db_for_persistence(data_dir) {
        let out_str = output_path.map(|p| p.to_string_lossy().to_string());
        let _ = db.update_download_job_status(job_id, status, out_str.as_deref(), error_msg);
    }
}

fn wake_ui(repaint_ctx: &Mutex<Option<egui::Context>>) {
    if let Ok(guard) = repaint_ctx.try_lock() {
        if let Some(ref ctx) = *guard {
            ctx.request_repaint();
        }
    }
}

fn cleanup_partial_download_temps(download_dir: &Path, artist: &str, title: &str) {
    let stem = format!("{} - {}", sanitize_filename(artist), sanitize_filename(title));
    if let Ok(entries) = fs::read_dir(download_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with(&stem)
                && (name.ends_with(".part") || name.ends_with(".ytdl") || name.ends_with(".temp"))
            {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

fn is_current_generation(inner: &Arc<Mutex<DownloadManagerInner>>, job_id: &str, job_gen: u64) -> bool {
    lock_inner(inner).running_jobs.get(job_id).copied() == Some(job_gen)
}

#[allow(clippy::too_many_arguments)]
fn fail_job_if_current(
    inner: &Arc<Mutex<DownloadManagerInner>>,
    tx: &Sender<StreamEvent>,
    guard: &mut WorkerGuard,
    job_id: &str,
    job_gen: u64,
    error: String,
    error_detail: Option<String>,
    is_bot_check: bool,
    db_status: &str,
) {
    guard.completed = true;
    let (is_current, paused_retry_jobs, data_dir, repaint_ctx) = {
        let mut lock = lock_inner(inner);
        let dir = lock.data_dir.clone();
        let rc = lock.repaint_ctx.clone();
        let was_retry_batch = lock.retry_batch_jobs.remove(job_id);
        let (cur, paused) = if lock.running_jobs.get(job_id).copied() == Some(job_gen) {
            if let Some(job) = lock.jobs.get_mut(job_id) {
                job.status = DownloadStatus::Failed(error.clone());
                job.error = Some(error.clone());
                job.error_detail = error_detail.clone();
            }
            let paused = if is_bot_check && was_retry_batch {
                lock.pause_remaining_retry_batch_on_bot_check(error_detail.as_deref())
            } else {
                Vec::new()
            };
            (true, paused)
        } else {
            (false, Vec::new())
        };
        (cur, paused, dir, rc)
    };
    if is_current {
        persist_job_status(data_dir.as_deref(), job_id, db_status, None, Some(&error));
        let _ = tx.send(StreamEvent::DownloadFailed {
            job_id: job_id.to_string(),
            error,
            error_detail,
        });
        for paused_job in paused_retry_jobs {
            persist_job_status(
                data_dir.as_deref(),
                &paused_job.id,
                "failed",
                None,
                paused_job.error.as_deref(),
            );
            let paused_err = paused_job
                .error
                .clone()
                .unwrap_or_else(|| RETRY_PAUSED_BOT_CHECK_MSG.to_string());
            let paused_detail = paused_job.error_detail.clone();
            let paused_id = paused_job.id.clone();
            let _ = tx.send(StreamEvent::DownloadUpdated(paused_job));
            let _ = tx.send(StreamEvent::DownloadFailed {
                job_id: paused_id,
                error: paused_err,
                error_detail: paused_detail,
            });
        }
        wake_ui(&repaint_ctx);
    }
}

/// RAII Drop guard ensuring running_jobs slot is always released and next pending job is started.
struct WorkerGuard {
    inner: Arc<Mutex<DownloadManagerInner>>,
    event_tx: Sender<StreamEvent>,
    job_id: String,
    job_gen: u64,
    completed: bool,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        let (next_tasks, failed_to_persist, data_dir, repaint_ctx) = {
            let mut lock = lock_inner(&self.inner);
            let dir = lock.data_dir.clone();
            let rc = lock.repaint_ctx.clone();
            let is_shutting_down = lock.shutdown.load(Ordering::Relaxed);
            let is_current_gen = lock.running_jobs.get(&self.job_id).copied() == Some(self.job_gen);
            let mut err_out = None;
            if is_current_gen {
                lock.running_jobs.remove(&self.job_id);
                lock.cancellations.remove(&self.job_id);
                lock.retry_batch_jobs.remove(&self.job_id);
                if !self.completed && !is_shutting_down {
                    if let Some(job) = lock.jobs.get_mut(&self.job_id) {
                        if job.is_active() {
                            let err = "Download worker terminated unexpectedly".to_string();
                            job.status = DownloadStatus::Failed(err.clone());
                            job.error = Some(err.clone());
                            job.error_detail = Some(err.clone());
                            err_out = Some(err.clone());
                            let _ = self.event_tx.send(StreamEvent::DownloadFailed {
                                job_id: self.job_id.clone(),
                                error: err.clone(),
                                error_detail: Some(err),
                            });
                        }
                    }
                }
            }
            let tasks = if is_shutting_down {
                Vec::new()
            } else {
                lock.pop_next_tasks_to_start()
            };
            (tasks, err_out, dir, rc)
        };

        if let Some(err) = failed_to_persist {
            persist_job_status(data_dir.as_deref(), &self.job_id, "failed", None, Some(&err));
            wake_ui(&repaint_ctx);
        }

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
                INTER_DOWNLOAD_DELAY,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_download_worker(
    job_id: String,
    job_gen: u64,
    track: StreamTrack,
    format: DownloadFormat,
    cancel_flag: Arc<AtomicBool>,
    inner: Arc<Mutex<DownloadManagerInner>>,
    tx: Sender<StreamEvent>,
    start_delay: Duration,
) {
    thread::Builder::new()
        .name(format!("downloader-{job_id}"))
        .spawn(move || {
            let mut guard = WorkerGuard {
                inner: inner.clone(),
                event_tx: tx.clone(),
                job_id: job_id.clone(),
                job_gen,
                completed: false,
            };

            let (
                data_dir,
                music_folders,
                write_genre_tags,
                ytdlp_cookies_path,
                shutdown_flag,
                repaint_ctx,
            ) = {
                let lock = lock_inner(&inner);
                (
                    lock.data_dir.clone(),
                    lock.music_folders.clone(),
                    lock.write_genre_tags,
                    lock.ytdlp_cookies_path
                        .clone()
                        .or_else(get_global_ytdlp_cookies_path),
                    lock.shutdown.clone(),
                    lock.repaint_ctx.clone(),
                )
            };

            if !start_delay.is_zero()
                && !sleep_interruptible(start_delay, &shutdown_flag, &cancel_flag)
            {
                guard.completed = true;
                if !shutdown_flag.load(Ordering::Relaxed)
                    && is_current_generation(&inner, &job_id, job_gen)
                {
                    persist_job_status(
                        data_dir.as_deref(),
                        &job_id,
                        "canceled",
                        None,
                        Some("Download cancelled"),
                    );
                    let _ = tx.send(StreamEvent::DownloadFailed {
                        job_id,
                        error: "Download cancelled".to_string(),
                        error_detail: None,
                    });
                    wake_ui(&repaint_ctx);
                }
                return;
            }

            let update_job_status = |status: DownloadStatus, persist_downloading: bool| {
                let updated_job = {
                    let mut lock = lock_inner(&inner);
                    if lock.running_jobs.get(&job_id).copied() != Some(job_gen) {
                        return;
                    }
                    lock.jobs.get_mut(&job_id).map(|job| {
                        job.status = status.clone();
                        job.clone()
                    })
                };
                if let Some(job) = updated_job {
                    if persist_downloading {
                        persist_job_status(data_dir.as_deref(), &job_id, "downloading", None, None);
                    }
                    let _ = tx.send(StreamEvent::DownloadUpdated(job));
                    wake_ui(&repaint_ctx);
                }
            };

            if shutdown_flag.load(Ordering::Relaxed) {
                guard.completed = true;
                return;
            }

            // Check explicit cancellation
            if cancel_flag.load(Ordering::Relaxed) || !is_current_generation(&inner, &job_id, job_gen) {
                guard.completed = true;
                if !shutdown_flag.load(Ordering::Relaxed) && is_current_generation(&inner, &job_id, job_gen) {
                    persist_job_status(
                        data_dir.as_deref(),
                        &job_id,
                        "canceled",
                        None,
                        Some("Download cancelled"),
                    );
                    let _ = tx.send(StreamEvent::DownloadFailed {
                        job_id,
                        error: "Download cancelled".to_string(),
                        error_detail: None,
                    });
                    wake_ui(&repaint_ctx);
                }
                return;
            }

            let open_db = || match data_dir {
                Some(ref dir) => Database::open_at(&dir.join("library.db")),
                None => Database::open(),
            };

            // Stage 1: Resolving audio source (mark as 'downloading' in SQLite outside lock)
            update_job_status(DownloadStatus::Resolving, true);
            let db_opt = open_db().ok();
            let matched = match &db_opt {
                Some(db) => resolve_track_for_download(db, &track),
                None => resolve_youtube_match_keyless_for_track(&track),
            };

            if shutdown_flag.load(Ordering::Relaxed) {
                guard.completed = true;
                return;
            }

            let matched_video = match matched {
                Ok(m) => m,
                Err(e) => {
                    let is_bot = is_youtube_bot_check(&e);
                    let inline = if is_bot {
                        YOUTUBE_BOT_CHECK_SUMMARY.to_string()
                    } else {
                        e.clone()
                    };
                    fail_job_if_current(
                        &inner,
                        &tx,
                        &mut guard,
                        &job_id,
                        job_gen,
                        inline,
                        Some(e),
                        is_bot,
                        "failed",
                    );
                    return;
                }
            };

            // Check cancellation
            if cancel_flag.load(Ordering::Relaxed) || !is_current_generation(&inner, &job_id, job_gen) {
                guard.completed = true;
                if !shutdown_flag.load(Ordering::Relaxed) && is_current_generation(&inner, &job_id, job_gen) {
                    persist_job_status(
                        data_dir.as_deref(),
                        &job_id,
                        "canceled",
                        None,
                        Some("Download cancelled"),
                    );
                    let _ = tx.send(StreamEvent::DownloadFailed {
                        job_id,
                        error: "Download cancelled".to_string(),
                        error_detail: None,
                    });
                    wake_ui(&repaint_ctx);
                }
                return;
            }

            // Stage 2: Downloading audio file
            update_job_status(DownloadStatus::Downloading(0.0), false);
            let download_dir = if music_folders.is_empty() {
                get_default_download_dir()
            } else {
                get_download_dir_for_folders(&music_folders)
            };
            let filename = format!(
                "{} - {}.{}",
                sanitize_filename(&track.artist),
                sanitize_filename(&track.title),
                format.ext()
            );
            let target_path = download_dir.join(filename);

            let download_res = download_audio_with_ytdlp_detailed(
                &matched_video.video_id,
                &target_path,
                format,
                ytdlp_cookies_path.as_deref(),
                &cancel_flag,
            );

            if shutdown_flag.load(Ordering::Relaxed) {
                guard.completed = true;
                return;
            }

            let final_path = match download_res {
                Ok(p) => p,
                Err(e) => {
                    let db_status = if cancel_flag.load(Ordering::Relaxed) {
                        "canceled"
                    } else {
                        "failed"
                    };
                    fail_job_if_current(
                        &inner,
                        &tx,
                        &mut guard,
                        &job_id,
                        job_gen,
                        e.inline,
                        Some(e.full),
                        e.is_bot_check,
                        db_status,
                    );
                    return;
                }
            };

            update_job_status(DownloadStatus::Downloading(1.0), false);

            // Check cancellation
            if cancel_flag.load(Ordering::Relaxed) || !is_current_generation(&inner, &job_id, job_gen) {
                guard.completed = true;
                let _ = fs::remove_file(&final_path);
                if !shutdown_flag.load(Ordering::Relaxed) && is_current_generation(&inner, &job_id, job_gen) {
                    persist_job_status(
                        data_dir.as_deref(),
                        &job_id,
                        "canceled",
                        None,
                        Some("Download cancelled"),
                    );
                    let _ = tx.send(StreamEvent::DownloadFailed {
                        job_id,
                        error: "Download cancelled".to_string(),
                        error_detail: None,
                    });
                    wake_ui(&repaint_ctx);
                }
                return;
            }

            // Stage 3: Tagging
            update_job_status(DownloadStatus::Tagging, false);

            // Fill missing album/cover from a strict Deezer match; never write a guessed album.
            let mut track = track.clone();
            if track.art_url.is_none() || clean_album_tag_for_download(&track.album).is_empty() {
                if let Some(e) = crate::streams::deezer::enrich_track_meta(
                    &track.artist,
                    &track.title,
                    track.duration_secs,
                ) {
                    if clean_album_tag_for_download(&track.album).is_empty() {
                        track.album = e.album;
                    }
                    if track.art_url.is_none() {
                        track.art_url = Some(e.cover_url);
                    }
                }
            }

            let mut art_bytes = track.art_url.as_ref().and_then(|url| {
                ureq::get(url)
                    .timeout(std::time::Duration::from_secs(8))
                    .call()
                    .ok()
                    .and_then(|resp| {
                        let mut buf = Vec::new();
                        use std::io::Read;
                        resp.into_reader().read_to_end(&mut buf).ok().map(|_| buf)
                    })
            });

            // If track.art_url is None or failed to download, query online art fetcher fallback
            if art_bytes.is_none() {
                art_bytes = crate::library::art_fetcher::fetch_missing_cover_art(
                    &track.artist,
                    &track.title,
                    &track.album,
                );
            }

            if let Err(e) = tag_downloaded_file(&final_path, &track, art_bytes.as_deref()) {
                eprintln!("[WARN] Failed to tag audio file: {e}");
            }

            // Stage 4: Indexing into SQLite tracks table & Auto-linking to playlists
            let index_res = open_db()
                .map_err(|e| format!("Failed to open library database after download: {e}"))
                .and_then(|db| {
                    index_downloaded_track_with_genre_opt(
                        &db,
                        &final_path,
                        &track,
                        format,
                        write_genre_tags,
                    )
                });
            let (local_track_id, sample_rate, bit_depth) = match index_res {
                Ok(vals) => vals,
                Err(err) => {
                    fail_job_if_current(
                        &inner,
                        &tx,
                        &mut guard,
                        &job_id,
                        job_gen,
                        err.clone(),
                        Some(err),
                        false,
                        "failed",
                    );
                    return;
                }
            };

            // Stage 5: Completed
            guard.completed = true;
            let completed_rec = {
                let mut lock = lock_inner(&inner);
                if lock.running_jobs.get(&job_id).copied() == Some(job_gen) {
                    lock.jobs.get_mut(&job_id).map(|job| {
                        job.status = DownloadStatus::Completed(final_path.clone());
                        job.error = None;
                        job.error_detail = None;
                        job.track.set_local_match(local_track_id, final_path.to_string_lossy());
                        job_to_db_record(job, "completed", Some(&final_path), None)
                    })
                } else {
                    None
                }
            };

            if let Some(rec) = completed_rec {
                persist_job_record(data_dir.as_deref(), &rec);
                let _ = tx.send(StreamEvent::DownloadCompleted {
                    job_id,
                    path: final_path,
                    local_track_id,
                    sample_rate,
                    bit_depth,
                });
                wake_ui(&repaint_ctx);
            }
        })
        .ok();
}

/// Download manager managing async downloads with bounded concurrency.
pub struct DownloadManager {
    event_tx: Sender<StreamEvent>,
    inner: Arc<Mutex<DownloadManagerInner>>,
}

impl DownloadManager {
    pub fn new(event_tx: Sender<StreamEvent>) -> Self {
        Self::new_with_data_dir(event_tx, None)
    }

    pub fn new_with_data_dir(event_tx: Sender<StreamEvent>, data_dir: Option<PathBuf>) -> Self {
        Self {
            event_tx,
            inner: Arc::new(Mutex::new(DownloadManagerInner::new(data_dir))),
        }
    }

    pub fn set_music_folders(&self, folders: Vec<String>) {
        lock_inner(&self.inner).music_folders = folders;
    }

    pub fn set_write_genre_tags(&self, enabled: bool) {
        lock_inner(&self.inner).write_genre_tags = enabled;
    }

    pub fn set_ytdlp_cookies_path(&self, path: Option<String>) {
        let normalized = path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        set_global_ytdlp_cookies_path(normalized.clone());
        lock_inner(&self.inner).ytdlp_cookies_path = normalized;
    }

    pub fn set_repaint_ctx(&self, ctx: egui::Context) {
        let rc = lock_inner(&self.inner).repaint_ctx.clone();
        let mut guard = match rc.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if guard.is_none() {
            *guard = Some(ctx);
        }
    }

    /// Stop active worker threads cleanly on normal app exit without deleting/canceling persisted `queued`/`downloading` SQLite rows.
    pub fn shutdown(&self) {
        let mut lock = lock_inner(&self.inner);
        lock.shutdown.store(true, Ordering::SeqCst);
        for flag in lock.cancellations.values() {
            flag.store(true, Ordering::Relaxed);
        }
        lock.pending_queue.clear();
        lock.running_jobs.clear();
        lock.retry_batch_jobs.clear();
    }

    /// Startup recovery: reset interrupted `'downloading'` rows to `'queued'`, clean partial temps, load up to 200 history items, and resume queued tasks.
    pub fn recover_and_resume(&self) {
        self.recover_jobs_into_memory(true);
    }

    pub(crate) fn recover_jobs_into_memory(&self, start_workers: bool) {
        let (data_dir, music_folders) = {
            let lock = lock_inner(&self.inner);
            (lock.data_dir.clone(), lock.music_folders.clone())
        };
        let Some(db) = open_db_for_persistence(data_dir.as_deref()) else {
            return;
        };
        let Ok((queued_recs, history_recs)) = db.recover_interrupted_download_jobs() else {
            return;
        };
        if queued_recs.is_empty() && history_recs.is_empty() {
            return;
        }

        let download_dir = if music_folders.is_empty() {
            get_default_download_dir()
        } else {
            get_download_dir_for_folders(&music_folders)
        };
        for rec in &queued_recs {
            cleanup_partial_download_temps(&download_dir, &rec.artist, &rec.title);
        }

        let mut events_to_send = Vec::with_capacity(history_recs.len() + queued_recs.len());
        let next_tasks = {
            let mut lock = lock_inner(&self.inner);
            // Reverse history so older -> newer emission leaves newest first when UI inserts
            for rec in history_recs.into_iter().rev() {
                let job = db_record_to_job(rec);
                if !lock.jobs.contains_key(&job.id) {
                    events_to_send.push(job.clone());
                    lock.jobs.insert(job.id.clone(), job);
                }
            }
            for rec in queued_recs {
                let job = db_record_to_job(rec);
                let jid = job.id.clone();
                if lock.running_jobs.contains_key(&jid) || lock.pending_queue.contains(&jid) {
                    continue;
                }
                let cancel_flag = Arc::new(AtomicBool::new(false));
                lock.cancellations.insert(jid.clone(), cancel_flag);
                events_to_send.push(job.clone());
                lock.jobs.insert(jid.clone(), job);
                lock.pending_queue.push_back(jid);
            }
            if start_workers {
                lock.pop_next_tasks_to_start()
            } else {
                Vec::new()
            }
        };

        for job in events_to_send {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(job));
        }

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
                Duration::ZERO,
            );
        }
    }

    /// Non-blocking snapshot helper for UI callers (`try_lock`). Returns `None` if worker currently holds the lock.
    pub fn try_jobs_snapshot(&self) -> Option<Vec<DownloadJob>> {
        self.inner
            .try_lock()
            .ok()
            .map(|lock| lock.jobs.values().cloned().collect())
    }

    /// Enqueue a track for background download, rejecting duplicate active jobs.
    /// Returns `true` if queued, or `false` if an equivalent job is already active.
    pub fn enqueue(&self, track: StreamTrack, format: DownloadFormat) -> bool {
        let job_id = if !track.id.is_empty() {
            track.id.clone()
        } else {
            track.uri.clone()
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let initial_job = DownloadJob::with_format(job_id.clone(), track.clone(), format);
        let initial_rec = job_to_db_record(&initial_job, "queued", None, None);

        let (data_dir, next_tasks, repaint_ctx) = {
            let mut lock = lock_inner(&self.inner);
            if lock.running_jobs.contains_key(&job_id)
                || lock.pending_queue.contains(&job_id)
                || lock
                    .jobs
                    .values()
                    .any(|j| j.is_active() && job_matches_stream_track(j, &track))
            {
                return false;
            }
            lock.cancellations.insert(job_id.clone(), cancel_flag);
            lock.jobs.insert(job_id.clone(), initial_job.clone());
            lock.pending_queue.push_back(job_id);
            (lock.data_dir.clone(), lock.pop_next_tasks_to_start(), lock.repaint_ctx.clone())
        };

        persist_job_record(data_dir.as_deref(), &initial_rec);
        let _ = self.event_tx.send(StreamEvent::DownloadUpdated(initial_job));
        wake_ui(&repaint_ctx);

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
                Duration::ZERO,
            );
        }
        true
    }

    /// Submit a track to be resolved, downloaded, tagged, and indexed with bounded concurrency.
    pub fn start_download(&self, track: StreamTrack, format: DownloadFormat) {
        let _ = self.enqueue(track, format);
    }

    /// Submit a batch of tracks for background download with bounded concurrency.
    /// Returns the number of newly queued jobs.
    pub fn start_download_batch(&self, tracks: Vec<StreamTrack>, format: DownloadFormat) -> usize {
        let mut queued_count = 0;
        let mut events = Vec::new();
        let mut recs = Vec::new();

        let (data_dir, next_tasks, repaint_ctx) = {
            let mut lock = lock_inner(&self.inner);
            for track in tracks {
                let job_id = if !track.id.is_empty() {
                    track.id.clone()
                } else {
                    track.uri.clone()
                };

                // Skip if currently active or duplicated in pending/running queue
                if lock.running_jobs.contains_key(&job_id)
                    || lock.pending_queue.contains(&job_id)
                    || lock
                        .jobs
                        .values()
                        .any(|j| j.is_active() && job_matches_stream_track(j, &track))
                {
                    continue;
                }

                let cancel_flag = Arc::new(AtomicBool::new(false));
                let initial_job = DownloadJob::with_format(job_id.clone(), track, format);
                recs.push(job_to_db_record(&initial_job, "queued", None, None));
                lock.cancellations.insert(job_id.clone(), cancel_flag);
                lock.jobs.insert(job_id.clone(), initial_job.clone());
                lock.pending_queue.push_back(job_id);
                events.push(initial_job);
                queued_count += 1;
            }
            (lock.data_dir.clone(), lock.pop_next_tasks_to_start(), lock.repaint_ctx.clone())
        };

        if !recs.is_empty() {
            if let Some(db) = open_db_for_persistence(data_dir.as_deref()) {
                for rec in &recs {
                    let _ = db.upsert_download_job(rec);
                }
            }
        }

        for ev in events {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(ev));
        }
        wake_ui(&repaint_ctx);

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
                Duration::ZERO,
            );
        }

        queued_count
    }

    /// Submit a track for background download with the default audio format.
    pub fn start_download_default(&self, track: StreamTrack) {
        self.start_download(track, DownloadFormat::default());
    }

    /// Cancel an in-progress or queued download.
    pub fn cancel_download(&self, id: &str) {
        let mut event_to_send = None;
        let (data_dir, next_tasks, repaint_ctx) = {
            let mut lock = lock_inner(&self.inner);
            if let Some(flag) = lock.cancellations.remove(id) {
                flag.store(true, Ordering::Relaxed);
            }
            lock.running_jobs.remove(id);
            lock.retry_batch_jobs.remove(id);
            lock.pending_queue.retain(|jid| jid != id);
            if let Some(job) = lock.jobs.get_mut(id) {
                if job.is_active() {
                    job.status = DownloadStatus::Failed("Download cancelled".to_string());
                    job.error = Some("Download cancelled".to_string());
                    job.error_detail = None;
                    event_to_send = Some(job.clone());
                }
            }
            (lock.data_dir.clone(), lock.pop_next_tasks_to_start(), lock.repaint_ctx.clone())
        };

        persist_job_status(
            data_dir.as_deref(),
            id,
            "canceled",
            None,
            Some("Download cancelled"),
        );

        if let Some(job) = event_to_send {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(job));
        }
        let _ = self.event_tx.send(StreamEvent::DownloadFailed {
            job_id: id.to_string(),
            error: "Download cancelled".to_string(),
            error_detail: None,
        });
        wake_ui(&repaint_ctx);

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
                Duration::ZERO,
            );
        }
    }

    /// Cancel all Queued, Resolving, and Downloading jobs.
    pub fn cancel_all_downloads(&self) {
        let mut cancelled_jobs = Vec::new();
        let (data_dir, repaint_ctx) = {
            let mut lock = lock_inner(&self.inner);
            for (_, flag) in lock.cancellations.drain() {
                flag.store(true, Ordering::Relaxed);
            }
            lock.running_jobs.clear();
            lock.pending_queue.clear();
            lock.retry_batch_jobs.clear();
            for job in lock.jobs.values_mut() {
                if job.is_active() {
                    job.status = DownloadStatus::Failed("Download cancelled".to_string());
                    job.error = Some("Download cancelled".to_string());
                    job.error_detail = None;
                    cancelled_jobs.push(job.clone());
                }
            }
            (lock.data_dir.clone(), lock.repaint_ctx.clone())
        };

        if !cancelled_jobs.is_empty() {
            if let Some(db) = open_db_for_persistence(data_dir.as_deref()) {
                for job in &cancelled_jobs {
                    let _ = db.update_download_job_status(
                        &job.id,
                        "canceled",
                        None,
                        Some("Download cancelled"),
                    );
                }
            }
        }

        for job in cancelled_jobs {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(job.clone()));
            let _ = self.event_tx.send(StreamEvent::DownloadFailed {
                job_id: job.id,
                error: "Download cancelled".to_string(),
                error_detail: None,
            });
        }
        wake_ui(&repaint_ctx);
    }

    /// Retry a previously failed or completed download.
    pub fn retry_download(&self, id: &str) {
        let job_opt = {
            let lock = lock_inner(&self.inner);
            lock.jobs.get(id).map(|j| (j.track.clone(), j.format))
        };

        if let Some((track, format)) = job_opt {
            self.start_download(track, format);
        }
    }

    /// Retry all failed downloads currently recorded, tracking them as a retry batch so
    /// a YouTube bot check immediately pauses the remaining queued retry items.
    pub fn retry_all_failed(&self) {
        let mut events = Vec::new();
        let mut recs = Vec::new();

        let (data_dir, next_tasks, repaint_ctx) = {
            let mut lock = lock_inner(&self.inner);
            let failed_ids: Vec<String> = lock
                .jobs
                .values()
                .filter(|j| j.is_failed())
                .map(|j| j.id.clone())
                .collect();

            for job_id in failed_ids {
                if lock.running_jobs.contains_key(&job_id) || lock.pending_queue.contains(&job_id) {
                    continue;
                }
                if let Some(job) = lock.jobs.get_mut(&job_id) {
                    job.status = DownloadStatus::Queued;
                    job.error = None;
                    job.error_detail = None;
                    recs.push(job_to_db_record(job, "queued", None, None));
                    events.push(job.clone());
                } else {
                    continue;
                }
                lock.cancellations
                    .insert(job_id.clone(), Arc::new(AtomicBool::new(false)));
                lock.pending_queue.push_back(job_id.clone());
                lock.retry_batch_jobs.insert(job_id);
            }

            (
                lock.data_dir.clone(),
                lock.pop_next_tasks_to_start(),
                lock.repaint_ctx.clone(),
            )
        };

        if !recs.is_empty() {
            if let Some(db) = open_db_for_persistence(data_dir.as_deref()) {
                for rec in &recs {
                    let _ = db.upsert_download_job(rec);
                }
            }
        }

        for ev in events {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(ev));
        }
        wake_ui(&repaint_ctx);

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
                Duration::ZERO,
            );
        }
    }

    /// Clear all completed jobs from memory and SQLite.
    pub fn clear_completed(&self) {
        let data_dir = {
            let mut lock = lock_inner(&self.inner);
            lock.jobs.retain(|_, j| !matches!(j.status, DownloadStatus::Completed(_)));
            lock.data_dir.clone()
        };
        if let Some(db) = open_db_for_persistence(data_dir.as_deref()) {
            let _ = db.clear_completed_download_jobs();
        }
    }

    /// Clear all finished (completed & failed) history jobs from memory and SQLite while preserving active queued/running jobs.
    pub fn clear_history(&self) {
        let data_dir = {
            let mut lock = lock_inner(&self.inner);
            lock.jobs.retain(|_, j| j.is_active());
            lock.data_dir.clone()
        };
        if let Some(db) = open_db_for_persistence(data_dir.as_deref()) {
            let _ = db.clear_finished_download_jobs();
        }
    }

    /// Number of workers currently actively executing in threads (0..=MAX_CONCURRENT_DOWNLOADS).
    pub fn running_count(&self) -> usize {
        lock_inner(&self.inner).running_jobs.len()
    }

    /// Number of jobs waiting in the pending queue.
    pub fn queued_count(&self) -> usize {
        lock_inner(&self.inner).pending_queue.len()
    }

    /// Total count of active (running + queued) jobs.
    pub fn active_count(&self) -> usize {
        lock_inner(&self.inner).jobs.values().filter(|j| j.is_active()).count()
    }

    /// Get a snapshot of a specific job by id.
    pub fn get_job(&self, id: &str) -> Option<DownloadJob> {
        lock_inner(&self.inner).jobs.get(id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_lock_inner_recovers_from_poisoned_mutex() {
        let inner = Arc::new(Mutex::new(DownloadManagerInner::new(None)));

        // Intentionally poison the mutex in a spawned thread
        let inner_clone = inner.clone();
        let _ = std::thread::spawn(move || {
            let _guard = inner_clone.lock().unwrap();
            panic!("Intentional test panic to poison mutex");
        })
        .join();

        assert!(inner.is_poisoned());

        // lock_inner must recover gracefully without panicking
        let guard = lock_inner(&inner);
        assert_eq!(guard.running_jobs.len(), 0);
    }

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(
            sanitize_filename("AC/DC: Highway to Hell?"),
            "AC_DC_ Highway to Hell_"
        );
        assert_eq!(sanitize_filename("...Invalid..."), "Invalid");
        assert_eq!(sanitize_filename("Normal Title"), "Normal Title");
    }

    #[test]
    fn test_get_default_download_dir_not_empty() {
        let dir = get_default_download_dir();
        assert!(!dir.as_os_str().is_empty());
    }

    #[test]
    fn test_download_job_status_transitions() {
        let track = StreamTrack::new(
            "test_1",
            "Song",
            "Artist",
            "Album",
            120.0,
            None,
            "spotify:track:test_1",
            "spotify",
        );
        let mut job = DownloadJob::new("test_1", track);
        assert_eq!(job.status, DownloadStatus::Queued);
        assert!(job.is_active());

        job.status = DownloadStatus::Resolving;
        assert!(job.is_active());

        job.status = DownloadStatus::Downloading(0.5);
        assert!(job.is_active());

        job.status = DownloadStatus::Tagging;
        assert!(job.is_active());

        job.status = DownloadStatus::Completed(PathBuf::from("C:\\music\\song.mp3"));
        assert!(!job.is_active());
        assert!(job.is_completed());

        job.status = DownloadStatus::Failed("Network error".to_string());
        assert!(!job.is_active());
        assert!(job.is_failed());
    }

    #[test]
    fn test_sqlite_track_indexing_with_insert_track() {
        let db = Database::open_in_memory().expect("open memory db");
        let track = StreamTrack::new(
            "dl_test_track",
            "Midnight City",
            "M83",
            "Hurry Up, We're Dreaming",
            243.0,
            Some("https://example.com/art.jpg".to_string()),
            "spotify:track:dl_test_track",
            "spotify",
        );

        let dummy_path = PathBuf::from("C:\\music\\Downloads\\M83 - Midnight City.mp3");
        let (id, sr, bd) = index_downloaded_track(&db, &dummy_path, &track, DownloadFormat::Mp3).expect("insert downloaded track");
        assert!(id > 0);
        assert_eq!(sr, 0);
        assert_eq!(bd, 0);

        let retrieved = db.get_track_by_id(id).expect("query track").expect("track exists");
        assert_eq!(retrieved.title, "Midnight City");
        assert_eq!(retrieved.artist, "M83");
        assert_eq!(retrieved.album, "Hurry Up, We're Dreaming");
        assert_eq!(retrieved.duration_secs, 243.0);
        assert_eq!(retrieved.format, "MP3");
        assert!(!retrieved.is_hires());
        assert!(!retrieved.is_lossless());

        // Verify indexing M4A format preserves honest format label without fabricating lossless specs
        let m4a_path = PathBuf::from("C:\\music\\Downloads\\M83 - Midnight City.m4a");
        let (m4a_id, m4a_sr, m4a_bd) = index_downloaded_track(&db, &m4a_path, &track, DownloadFormat::M4a).expect("insert m4a track");
        assert!(m4a_id > 0);
        assert_eq!(m4a_sr, 0);
        assert_eq!(m4a_bd, 0);
        let m4a_row = db.get_track_by_id(m4a_id).unwrap().unwrap();
        assert_eq!(m4a_row.format, "M4A");
        assert!(!m4a_row.is_hires());
        assert_eq!(m4a_row.quality_badge_text(), "AUDIO");

        // Verify indexing across all supported formats sets format = format.label()
        for fmt in DownloadFormat::ALL {
            let path = PathBuf::from(format!("C:\\music\\Downloads\\test.{}", fmt.ext()));
            let (track_id, _, _) = index_downloaded_track(&db, &path, &track, fmt).expect("insert format track");
            let row = db.get_track_by_id(track_id).unwrap().unwrap();
            assert_eq!(row.format, fmt.label());
        }
    }

    #[test]
    fn test_resolve_track_for_download_cached() {
        let db = Database::open_in_memory().expect("open memory db");
        let track = StreamTrack::new(
            "cached_dl_track",
            "Instant Crush",
            "Daft Punk",
            "Random Access Memories",
            337.0,
            None,
            "spotify:track:cached_dl_track",
            "spotify",
        );

        // Pre-populate match cache using provider_cache_key
        db.upsert_stream_match(
            &track.provider_cache_key(),
            "a5uQMwRMHcs",
            "Daft Punk - Instant Crush ft. Julian Casablancas",
            "Daft Punk",
            337.0,
        )
        .expect("set stream match");

        let resolved = resolve_track_for_download(&db, &track).expect("resolve from cache");
        assert_eq!(resolved.video_id, "a5uQMwRMHcs");
        assert_eq!(resolved.channel_title, "Daft Punk");
    }

    #[test]
    fn test_download_manager_queue_and_cancellation() {
        let (tx, rx) = std::sync::mpsc::channel();
        let manager = DownloadManager::new(tx);

        let track = StreamTrack::new(
            "cancel_job_1",
            "Some Song",
            "Some Artist",
            "Some Album",
            180.0,
            None,
            "spotify:track:cancel_job_1",
            "spotify",
        );

        manager.cancel_download(&track.id);

        let mut got_cancelled = false;
        while let Ok(ev) = rx.try_recv() {
            if let StreamEvent::DownloadFailed { job_id, error, .. } = ev {
                if job_id == "cancel_job_1" && error.contains("cancelled") {
                    got_cancelled = true;
                    break;
                }
            }
        }
        assert!(got_cancelled);
    }

    #[test]
    fn test_silent_command_construction() {
        let cmd = silent_command("echo");
        assert_eq!(cmd.get_program(), "echo");
    }

    #[test]
    fn test_stream_cache_dir_and_reuse() {
        let temp_dir = crate::config::TestTempDir::new("stream_cache_reuse");
        let cache_dir = temp_dir.path().join("stream_cache");
        fs::create_dir_all(&cache_dir).expect("create isolated cache dir");

        let spotify_id = "test_stream_cache_id_999";
        let cache_file = cache_dir.join(format!("eclipse_stream_{spotify_id}.mp3"));
        // Write dummy cached audio data (> 1024 bytes)
        let dummy_data = vec![0u8; 2048];
        fs::write(&cache_file, &dummy_data).expect("write dummy cache file");

        let track = StreamTrack::new(
            spotify_id,
            "Cache Test Track",
            "Cache Artist",
            "Cache Album",
            150.0,
            None,
            format!("spotify:track:{spotify_id}"),
            "spotify",
        );

        let (returned_id, returned_path) =
            cache_stream_track_in_dir(&cache_dir, None, &track).expect("cache_stream_track reuse");
        assert_eq!(returned_id, spotify_id);
        assert_eq!(returned_path, cache_file);
        assert!(returned_path.is_file());
    }

    #[test]
    fn test_probe_track_audio_specs_does_not_fabricate_unknowns() {
        let db = Database::open_in_memory().expect("open memory db");
        let dummy_m4a = PathBuf::from("C:\\music\\Downloads\\sample.m4a");
        let (sr, bd, br) = probe_track_audio_specs(&dummy_m4a, DownloadFormat::M4a);
        assert_eq!(sr, 0);
        assert_eq!(bd, 0);
        assert_eq!(br, 0);

        let dummy_mp3 = PathBuf::from("C:\\music\\Downloads\\std_sample.mp3");
        let (sr_mp3, bd_mp3, br_mp3) = probe_track_audio_specs(&dummy_mp3, DownloadFormat::Mp3);
        assert_eq!(sr_mp3, 0);
        assert_eq!(bd_mp3, 0);
        assert_eq!(br_mp3, 0);

        let track = StreamTrack::new(
            "m4a_dl_track",
            "Sample Track",
            "Sample Artist",
            "Sample Album",
            200.0,
            None,
            "spotify:track:m4a_dl_track",
            "spotify",
        );

        let (track_id, track_sr, track_bd) =
            index_downloaded_track(&db, &dummy_m4a, &track, DownloadFormat::M4a).expect("index m4a");
        assert!(track_id > 0);
        assert_eq!(track_sr, 0);
        assert_eq!(track_bd, 0);

        let row = db.get_track_by_id(track_id).unwrap().unwrap();
        assert_eq!(row.format, "M4A");
        assert_eq!(row.bitrate_kbps, 0);
        assert!(!row.is_hires());
        assert_eq!(row.quality_badge_text(), "AUDIO");
    }

    #[test]
    fn test_auto_link_saved_playlists_upgrade_stream_to_local() {
        let db = Database::open_in_memory().expect("open memory db");
        let track = StreamTrack::new(
            "test_auto_link_spotify_1",
            "Get Lucky",
            "Daft Punk",
            "Random Access Memories",
            248.0,
            None,
            "spotify:track:test_auto_link_spotify_1",
            "spotify",
        );

        // 1. Simulate saving imported playlist with stream-only track
        let pl_id = db.create_playlist("Retro Waves").expect("create playlist");
        let stream_track_id = crate::streams::matcher::insert_or_get_stream_track(&db, &track)
            .expect("insert stream track");
        db.add_track_to_playlist(pl_id, stream_track_id)
            .expect("add track to playlist");

        // Verify initial state: playlist contains 1 track which is STREAM
        let initial_pl_tracks = db.get_playlist_tracks(pl_id).expect("query playlist tracks");
        assert_eq!(initial_pl_tracks.len(), 1);
        assert_eq!(initial_pl_tracks[0].path, "spotify:track:test_auto_link_spotify_1");
        assert!(initial_pl_tracks[0].is_stream());

        // 2. Perform indexing of newly downloaded track
        let downloaded_local_path = PathBuf::from("C:\\music\\Downloads\\Daft Punk - Get Lucky.m4a");
        let (local_id, sr, bd) = index_downloaded_track(
            &db,
            &downloaded_local_path,
            &track,
            DownloadFormat::M4a,
        )
        .expect("index downloaded track");

        assert!(local_id > 0);
        assert_eq!(sr, 0);
        assert_eq!(bd, 0);

        // 3. Verify that the playlist track has been automatically upgraded from STREAM to LOCAL
        let upgraded_pl_tracks = db.get_playlist_tracks(pl_id).expect("query playlist tracks after dl");
        assert_eq!(upgraded_pl_tracks.len(), 1);
        assert_eq!(
            upgraded_pl_tracks[0].path,
            downloaded_local_path.to_string_lossy()
        );
        assert_eq!(upgraded_pl_tracks[0].format, "M4A");
        assert!(!upgraded_pl_tracks[0].is_stream(), "Playlist track must be converted from STREAM to LOCAL");
    }

    #[test]
    fn test_bounded_concurrency_scheduler_sequential_and_batch() {
        let (tx, rx) = std::sync::mpsc::channel();
        let manager = DownloadManager::new(tx);

        assert_eq!(MAX_CONCURRENT_DOWNLOADS, 1);

        let tracks: Vec<StreamTrack> = (1..=5)
            .map(|i| {
                StreamTrack::new(
                    format!("batch_track_{i}"),
                    format!("Batch Title {i}"),
                    "Batch Artist",
                    "Batch Album",
                    180.0,
                    None,
                    format!("spotify:track:batch_track_{i}"),
                    "spotify",
                )
            })
            .collect();

        // Start batch
        let queued = manager.start_download_batch(tracks, DownloadFormat::M4a);
        assert_eq!(queued, 5);

        // Verify that running workers count does not exceed MAX_CONCURRENT_DOWNLOADS (1)
        let running = manager.running_count();
        assert!(running <= MAX_CONCURRENT_DOWNLOADS);

        // Cancel all downloads
        manager.cancel_all_downloads();
        assert_eq!(manager.queued_count(), 0);

        // Drain channel events
        let mut cancel_event_count = 0;
        while let Ok(ev) = rx.try_recv() {
            if let StreamEvent::DownloadFailed { error, .. } = ev {
                if error.contains("cancelled") {
                    cancel_event_count += 1;
                }
            }
        }
        assert!(cancel_event_count > 0);
    }

    #[test]
    fn test_get_cached_stream_path_and_timestamp_update() {
        let temp_dir = crate::config::TestTempDir::new("cached_lookup_spec");
        let cache_dir = temp_dir.path().join("stream_cache");
        fs::create_dir_all(&cache_dir).expect("create isolated cache dir");
        let spotify_id = "test_lookup_spec_123";
        let cache_file = cache_dir.join(format!("eclipse_stream_{spotify_id}.mp3"));

        let track = StreamTrack::new(
            spotify_id,
            "Lookup Title",
            "Lookup Artist",
            "Lookup Album",
            120.0,
            None,
            format!("spotify:track:{spotify_id}"),
            "spotify",
        );

        // 1. Missing cache file -> returns None
        assert!(get_cached_stream_path_in_dir(&cache_dir, &track).is_none());

        // 2. Cache file too small (<= 1024 bytes) -> returns None
        let small_data = vec![0u8; 512];
        fs::write(&cache_file, &small_data).expect("write small dummy file");
        assert!(get_cached_stream_path_in_dir(&cache_dir, &track).is_none());

        // 3. Cache file valid (> 1024 bytes) -> returns Some and updates timestamp
        let valid_data = vec![0u8; 2048];
        fs::write(&cache_file, &valid_data).expect("write valid dummy file");

        // Backdate modified time by 60 seconds
        let past_time = SystemTime::now() - Duration::from_secs(60);
        if let Ok(f) = fs::OpenOptions::new().write(true).open(&cache_file) {
            let _ = f.set_modified(past_time);
        }

        let res = get_cached_stream_path_in_dir(&cache_dir, &track);
        assert!(res.is_some());
        let (ret_id, ret_path) = res.unwrap();
        assert_eq!(ret_id, spotify_id);
        assert_eq!(ret_path, cache_file);

        // Verify that timestamp was touched/updated recently
        if let Ok(meta) = fs::metadata(&cache_file) {
            if let Ok(mtime) = meta.modified() {
                assert!(mtime > past_time);
            }
        }
    }

    #[test]
    fn test_prune_stream_cache_lru_eviction() {
        let temp_test_dir = std::env::temp_dir().join("eclipse_test_prune_lru");
        let _ = fs::create_dir_all(&temp_test_dir);

        let f1 = temp_test_dir.join("eclipse_stream_file1.mp3");
        let f2 = temp_test_dir.join("eclipse_stream_file2.mp3");
        let f3 = temp_test_dir.join("eclipse_stream_file3.mp3");

        // 1000 bytes each
        fs::write(&f1, vec![1u8; 1000]).unwrap();
        fs::write(&f2, vec![2u8; 1000]).unwrap();
        fs::write(&f3, vec![3u8; 1000]).unwrap();

        let now = SystemTime::now();
        // f1 oldest, f2 middle, f3 newest
        if let Ok(f) = fs::OpenOptions::new().write(true).open(&f1) {
            let _ = f.set_modified(now - Duration::from_secs(300));
        }
        if let Ok(f) = fs::OpenOptions::new().write(true).open(&f2) {
            let _ = f.set_modified(now - Duration::from_secs(200));
        }
        if let Ok(f) = fs::OpenOptions::new().write(true).open(&f3) {
            let _ = f.set_modified(now - Duration::from_secs(100));
        }

        assert_eq!(get_stream_cache_size_in_dir(&temp_test_dir), 3000);

        // When max_bytes is 3500 (total 3000 <= 3500), prune does nothing
        let deleted = prune_stream_cache_dir(&temp_test_dir, 3500).unwrap();
        assert_eq!(deleted, 0);
        assert!(f1.exists() && f2.exists() && f3.exists());

        // When max_bytes is 2500 (total 3000 > 2500), target is 2500 * 9 / 10 = 2250 bytes.
        // It must delete f1 (oldest, 1000 bytes), remaining is 2000 bytes <= 2250.
        let deleted = prune_stream_cache_dir(&temp_test_dir, 2500).unwrap();
        assert_eq!(deleted, 1);
        assert!(!f1.exists(), "Oldest file f1 must be pruned");
        assert!(f2.exists());
        assert!(f3.exists());
        assert_eq!(get_stream_cache_size_in_dir(&temp_test_dir), 2000);

        let _ = fs::remove_dir_all(&temp_test_dir);
    }

    #[test]
    fn test_clear_stream_cache_and_size_calculation() {
        let temp_test_dir = std::env::temp_dir().join("eclipse_test_clear_cache");
        let _ = fs::create_dir_all(&temp_test_dir);

        let f1 = temp_test_dir.join("eclipse_stream_alpha.mp3");
        let f2 = temp_test_dir.join("eclipse_stream_beta.mp3");

        fs::write(&f1, vec![0u8; 1500]).unwrap();
        fs::write(&f2, vec![0u8; 2500]).unwrap();

        assert_eq!(get_stream_cache_size_in_dir(&temp_test_dir), 4000);

        let freed = clear_stream_cache_dir(&temp_test_dir).unwrap();
        assert_eq!(freed, 4000);
        assert_eq!(get_stream_cache_size_in_dir(&temp_test_dir), 0);
        assert!(!f1.exists());
        assert!(!f2.exists());

        let _ = fs::remove_dir_all(&temp_test_dir);
    }

    #[test]
    fn test_public_stream_cache_functions() {
        let temp_dir = std::env::temp_dir().join("eclipse_test_cache_isolated");
        let _ = fs::create_dir_all(&temp_dir);
        let test_file = temp_dir.join("eclipse_stream_pub_test.mp3");
        fs::write(&test_file, vec![0u8; 1200]).unwrap();
        assert!(get_stream_cache_size_in_dir(&temp_dir) >= 1200);

        let freed = clear_stream_cache_dir(&temp_dir);
        assert!(freed.is_ok());
        assert!(!test_file.exists());
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_download_template_percent_escaping() {
        let title = "100% Pure & 50% Off";
        let sanitized = sanitize_filename(title);
        let escaped = sanitized.replace('%', "%%");
        assert!(escaped.contains("%%"));
        assert_eq!(escaped, "100%% Pure & 50%% Off");
    }

    #[test]
    fn test_get_download_dir_for_folders_uses_configured_folder() {
        let temp = crate::config::TestTempDir::new("dl_configured_folder");
        let music_dir = temp.path().join("MyMusic");
        fs::create_dir_all(&music_dir).unwrap();

        let resolved = get_download_dir_for_folders(&[music_dir.to_string_lossy().to_string()]);
        assert_eq!(resolved, music_dir.join("Downloads"));
        assert!(resolved.is_dir());
    }

    #[test]
    fn test_retry_after_cancel_releases_slot_and_ignores_stale_worker() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let temp = crate::config::TestTempDir::new("dl_retry_after_cancel");
        let manager = DownloadManager::new_with_data_dir(tx, Some(temp.path().to_path_buf()));

        let track = StreamTrack::new(
            "retry_cancel_track",
            "Track",
            "Artist",
            "Album",
            180.0,
            None,
            "spotify:track:retry_cancel_track",
            "spotify",
        );

        let stale_flag = Arc::new(AtomicBool::new(false));
        {
            let mut lock = lock_inner(&manager.inner);
            lock.next_gen = 1;
            lock.running_jobs.insert(track.id.clone(), 1);
            lock.cancellations.insert(track.id.clone(), stale_flag.clone());
            let mut job = DownloadJob::with_format(track.id.clone(), track.clone(), DownloadFormat::M4a);
            job.status = DownloadStatus::Downloading(0.4);
            lock.jobs.insert(track.id.clone(), job);
        }

        manager.cancel_download(&track.id);
        assert!(stale_flag.load(Ordering::Relaxed));
        assert_eq!(manager.running_count(), 0);

        // Put back one queued/running transition check: simulate immediate retry before old worker drops
        manager.retry_download(&track.id);
        let new_gen = {
            let lock = lock_inner(&manager.inner);
            assert_eq!(
                lock.pending_queue.len(),
                0,
                "retried job must not remain stuck queued after cancellation"
            );
            lock.running_jobs.get(&track.id).copied()
        };
        assert!(new_gen.is_some_and(|g| g > 1));

        // Dropping an unwind guard from the cancelled generation (gen 1) must not evict gen 2
        {
            let _stale_guard = WorkerGuard {
                inner: manager.inner.clone(),
                event_tx: manager.event_tx.clone(),
                job_id: track.id.clone(),
                job_gen: 1,
                completed: true,
            };
        }
        assert_eq!(
            lock_inner(&manager.inner).running_jobs.get(&track.id).copied(),
            new_gen
        );
    }

    #[test]
    fn test_indexed_download_sets_added_at_and_appears_first_in_recently_added() {
        let db = Database::open_in_memory().expect("open memory db");

        // Older scanned local track added 5 days ago
        let now = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let old_track = Track {
            path: "C:\\music\\Library\\Old Song.flac".to_string(),
            title: "Old Song".to_string(),
            artist: "Old Artist".to_string(),
            format: "FLAC".to_string(),
            added_at: now - 5.0 * 86_400.0,
            ..Default::default()
        };
        let old_id = db.insert_track(&old_track).unwrap();

        // Older imported stream track added 2 days ago (will be upgraded by download)
        let stream_track = StreamTrack::new(
            "dl_recent_1",
            "Fresh Download",
            "New Artist",
            "New Album",
            210.0,
            None,
            "spotify:track:dl_recent_1",
            "spotify",
        );
        let stream_id = crate::streams::matcher::insert_or_get_stream_track(&db, &stream_track).unwrap();
        db.set_track_added_at(stream_id, now - 2.0 * 86_400.0).unwrap();

        // Index newly downloaded file
        let dl_path = PathBuf::from("C:\\music\\Downloads\\New Artist - Fresh Download.m4a");
        let (dl_id, _, _) =
            index_downloaded_track(&db, &dl_path, &stream_track, DownloadFormat::M4a)
                .expect("index downloaded track");
        assert_eq!(dl_id, stream_id, "existing stream row should be upgraded in place");

        let recent = db.get_recently_added(50).expect("query recently added");
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, dl_id, "newly downloaded track must rank #1");
        assert_eq!(recent[1].id, old_id);
        assert!(recent[0].added_at >= now - 5.0);
        assert_eq!(recent[0].relative_added_str(), "today");
        assert_eq!(recent[1].relative_added_str(), "5 d");
    }

    #[test]
    fn test_extract_stream_track_id_strips_deezer_and_spotify_prefixes() {
        let dz_direct = StreamTrack::new("deezer:987654", "Title", "Artist", "Album", 200.0, None, "deezer:987654", "deezer");
        assert_eq!(extract_stream_track_id(&dz_direct), "987654");

        let dz_stream = StreamTrack::new("stream:deezer:555111", "Title", "Artist", "Album", 200.0, None, "stream:deezer:555111", "deezer");
        assert_eq!(extract_stream_track_id(&dz_stream), "555111");

        let sp_track = StreamTrack::new("spotify:track:abcXYZ", "Title", "Artist", "Album", 200.0, None, "spotify:track:abcXYZ", "spotify");
        assert_eq!(extract_stream_track_id(&sp_track), "abcXYZ");
    }

    #[test]
    fn test_parse_yt_dlp_search_json_multi_line_and_select_best() {
        let ndjson = r#"{"id":"mv_vid","title":"M83 - Midnight City (Official Video)","uploader":"M83VEVO","duration":285.0}
{"id":"topic_vid","title":"Midnight City","channel":"M83 - Topic","duration":243.0}
{"id":"live_vid","title":"Midnight City (Live)","uploader":"Random Live","duration":250.0}"#;

        let track = StreamTrack::new(
            "deezer:101",
            "Midnight City",
            "M83",
            "Hurry Up, We're Dreaming",
            243.0,
            None,
            "deezer:101",
            "deezer",
        );

        let candidates = parse_yt_dlp_search_json(ndjson, &track.artist, &track.title);
        assert_eq!(candidates.len(), 3);
        let best = crate::streams::matcher::select_best_youtube_candidate(&track, &candidates)
            .expect("select best candidate");
        assert_eq!(best.video_id, "topic_vid");
    }

    #[test]
    fn test_download_manager_persists_shutdown_and_recovers_without_canceling_queue() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let db = Database::open_at(&temp.path().join("library.db")).expect("db open");

        let dl_dir = temp.path().join("Downloads");
        fs::create_dir_all(&dl_dir).unwrap();
        let partial_file = dl_dir.join("Ado - New Genesis.m4a.part");
        fs::write(&partial_file, b"partial").unwrap();

        let make_rec = |id: &str, title: &str, status: &str, created: i64| DownloadJobRecord {
            id: id.to_string(),
            title: title.to_string(),
            artist: "Ado".to_string(),
            album: Some("Uta's Songs".to_string()),
            duration_secs: Some(220),
            source_url: None,
            provider_key: Some(format!("deezer:{id}")),
            cover_url: None,
            format: "M4A".to_string(),
            status: status.to_string(),
            output_path: None,
            error_msg: if status == "failed" {
                Some("timeout".to_string())
            } else if status == "canceled" {
                Some("Download cancelled".to_string())
            } else {
                None
            },
            created_at: created,
            updated_at: created,
        };

        db.upsert_download_job(&make_rec("101", "New Genesis", "downloading", 10))
            .unwrap();
        db.upsert_download_job(&make_rec("102", "Backlight", "completed", 20))
            .unwrap();
        db.upsert_download_job(&make_rec("103", "Fleeting Lullaby", "failed", 30))
            .unwrap();
        db.upsert_download_job(&make_rec("104", "Tot Musica", "canceled", 40))
            .unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let dm = DownloadManager::new_with_data_dir(tx, Some(temp.path().to_path_buf()));
        dm.set_music_folders(vec![temp.path().to_string_lossy().to_string()]);

        // Recover persisted jobs without spawning live yt-dlp subprocesses
        dm.recover_jobs_into_memory(false);

        // Partial temp file was cleaned up on recovery
        assert!(!partial_file.exists());

        // Shutdown leaves queued rows in SQLite rather than canceling them
        dm.shutdown();
        let (queued_after_shutdown, _) = db.recover_interrupted_download_jobs().unwrap();
        assert_eq!(queued_after_shutdown.len(), 1);
        assert_eq!(queued_after_shutdown[0].id, "101");

        // Verify DownloadUpdated events were emitted for history + queued, NOT canceled
        let mut seen_ids = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let StreamEvent::DownloadUpdated(j) = ev {
                seen_ids.push(j.id);
            }
        }
        assert!(seen_ids.contains(&"101".to_string()));
        assert!(seen_ids.contains(&"102".to_string()));
        assert!(seen_ids.contains(&"103".to_string()));
        assert!(!seen_ids.contains(&"104".to_string()));
    }

    #[test]
    fn test_library_download_index_provider_key_hit() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open_at(&dir.path().join("library.db")).unwrap();
        let saved_file = dir.path().join("track_999.m4a");
        std::fs::write(&saved_file, b"audio-bytes").unwrap();

        let rec = DownloadJobRecord {
            id: "deezer:999".to_string(),
            title: "Provider Only Song".to_string(),
            artist: "Various".to_string(),
            album: Some("Test Album".to_string()),
            duration_secs: Some(210),
            source_url: Some("https://deezer.com/track/999".to_string()),
            provider_key: Some("deezer:999".to_string()),
            cover_url: None,
            format: "M4A".to_string(),
            status: "completed".to_string(),
            output_path: Some(saved_file.to_string_lossy().to_string()),
            error_msg: None,
            created_at: 100,
            updated_at: 100,
        };
        db.upsert_download_job(&rec).unwrap();

        let completed_keys = db.list_completed_download_provider_keys().unwrap();
        let index = LibraryDownloadIndex::build(&[], &completed_keys, (1, 0, 1));
        let stream_track = StreamTrack::new(
            "deezer:999",
            "Different Renamed Stream Title",
            "Someone Else",
            "",
            210.0,
            None,
            "https://deezer.com/track/999",
            "deezer",
        );

        assert_eq!(
            lookup_track_download_state(&stream_track, &index, &[]),
            StreamTrackStatus::Downloaded {
                local_track_id: None
            }
        );
    }

    #[test]
    fn test_library_download_index_collab_match_and_variant_guard() {
        let local_collab = Track {
            id: 42,
            path: "C:/Music/1_percent_battery_girl.flac".to_string(),
            title: "1% Battery Girl".to_string(),
            artist: "S\u{0101}n-Z, HOYO-MiX, ChiiChii".to_string(),
            duration_secs: 186.0,
            ..Default::default()
        };

        let local_3d = Track {
            id: 43,
            path: "C:/Music/3d.flac".to_string(),
            title: "3D".to_string(),
            artist: "Jung Kook".to_string(),
            duration_secs: 201.0,
            ..Default::default()
        };

        let local_blazing = Track {
            id: 44,
            path: "C:/Music/blazing_heart.flac".to_string(),
            title: "Blazing Heart".to_string(),
            artist: "HOYO-MiX".to_string(),
            duration_secs: 190.0,
            ..Default::default()
        };

        let index = LibraryDownloadIndex::build(
            &[local_collab, local_3d, local_blazing],
            &[],
            (1, 3, 0),
        );

        // Multi-artist collab hit within +/- 15s
        let deezer_collab = StreamTrack::new(
            "dz:1",
            "  1%  Battery Girl ",
            "S\u{0101}n-Z",
            "",
            185.0,
            None,
            "",
            "deezer",
        );
        assert_eq!(
            lookup_track_download_state(&deezer_collab, &index, &[]),
            StreamTrackStatus::Downloaded {
                local_track_id: Some(42)
            }
        );

        // Duration mismatch (>15s delta) must NOT match
        let wrong_dur = StreamTrack::new(
            "dz:1b",
            "1% Battery Girl",
            "S\u{0101}n-Z",
            "",
            230.0,
            None,
            "",
            "deezer",
        );
        assert_eq!(
            lookup_track_download_state(&wrong_dur, &index, &[]),
            StreamTrackStatus::NotDownloaded
        );

        // Variant version tags must NOT collide with base song
        let slowed = StreamTrack::new(
            "dz:2",
            "3D (Slowed Down)",
            "Jung Kook",
            "",
            201.0,
            None,
            "",
            "deezer",
        );
        assert_eq!(
            lookup_track_download_state(&slowed, &index, &[]),
            StreamTrackStatus::NotDownloaded
        );

        let eng_ver = StreamTrack::new(
            "dz:3",
            "Blazing Heart (English Version)",
            "HOYO-MiX",
            "",
            190.0,
            None,
            "",
            "deezer",
        );
        assert_eq!(
            lookup_track_download_state(&eng_ver, &index, &[]),
            StreamTrackStatus::NotDownloaded
        );
    }

    #[test]
    fn test_batch_partition_and_enqueue_duplicate_guard() {
        let dir = tempfile::TempDir::new().unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let dm = DownloadManager::new_with_data_dir(tx, Some(dir.path().to_path_buf()));
        // Shut down worker spawning in test so queued job stays active synchronously without network
        {
            let lock = lock_inner(&dm.inner);
            lock.shutdown.store(true, Ordering::Relaxed);
        }

        let local_saved = Track {
            id: 7,
            path: "C:/Music/saved.flac".to_string(),
            title: "Saved Song".to_string(),
            artist: "Artist A".to_string(),
            duration_secs: 200.0,
            ..Default::default()
        };
        let index = LibraryDownloadIndex::build(&[local_saved], &[], (1, 1, 0));

        let t_saved = StreamTrack::new("dz:10", "Saved Song", "Artist A", "", 200.0, None, "", "deezer");
        let t_queued = StreamTrack::new("dz:11", "Queued Song", "Artist B", "", 180.0, None, "", "deezer");
        let t_queued_alias = StreamTrack::new("dz:99", "Queued Song", "Artist B feat. C", "", 180.0, None, "", "deezer");
        let t_missing = StreamTrack::new("dz:12", "Missing Song", "Artist D", "", 215.0, None, "", "deezer");

        // Pre-insert an active queued job directly into manager state
        assert!(dm.enqueue(t_queued.clone(), DownloadFormat::M4a));
        // Duplicate active job under a different id/collab string is rejected
        assert!(!dm.enqueue(t_queued_alias.clone(), DownloadFormat::M4a));

        let jobs_snapshot = dm.try_jobs_snapshot().unwrap();
        let batch = vec![t_saved.clone(), t_queued.clone(), t_missing.clone()];
        let part = partition_batch_download_tracks(&batch, &index, &jobs_snapshot);

        assert_eq!(part.already_downloaded_count, 1);
        assert_eq!(part.in_queue_count, 1);
        assert_eq!(part.missing.len(), 1);
        assert_eq!(part.missing[0].id, "dz:12");

        // Keep dm used cleanly
        dm.shutdown();
    }

    #[test]
    fn test_extract_ytdlp_error_ansi_prefix_fallback_and_utf8_truncation() {
        // 1. ANSI-colored output with curly apostrophe bot check -> concise actionable inline, full raw preserved
        let curly_bot_stderr = concat!(
            "WARNING: [youtube] Falling back to generic extractor\n",
            "\x1b[0;31mERROR:\x1b[0m [youtube] abc12345678: Video unavailable\n",
            "\x1b[0;31mERROR:\x1b[0m [youtube] sv1aHo-YQDw: Sign in to confirm you\u{2019}re not a bot. This helps protect our community. Use --cookies-from-browser or --cookies for the authentication.\n",
            "Some trailing hint line\n"
        );
        let curly_details = extract_ytdlp_error_details(curly_bot_stderr, Some(1));
        assert!(curly_details.is_bot_check);
        assert_eq!(curly_details.inline, YOUTUBE_BOT_CHECK_SUMMARY);
        assert_eq!(extract_ytdlp_error(curly_bot_stderr, Some(1)), YOUTUBE_BOT_CHECK_SUMMARY);
        assert_eq!(
            curly_details.full,
            "[youtube] sv1aHo-YQDw: Sign in to confirm you\u{2019}re not a bot. This helps protect our community. Use --cookies-from-browser or --cookies for the authentication."
        );
        assert!(!curly_details.full.ends_with("..."));

        // 2. Straight apostrophe bot check (mixed case)
        let straight_bot_stderr =
            "ERROR: [youtube] dQw4w9WgXcQ: SIGN IN TO CONFIRM YOU'RE NOT A BOT. Please try again later.";
        let straight_details = extract_ytdlp_error_details(straight_bot_stderr, Some(1));
        assert!(straight_details.is_bot_check);
        assert_eq!(straight_details.inline, YOUTUBE_BOT_CHECK_SUMMARY);
        assert_eq!(
            straight_details.full,
            "[youtube] dQw4w9WgXcQ: SIGN IN TO CONFIRM YOU'RE NOT A BOT. Please try again later."
        );

        // 3. No ERROR: line -> falls back to last non-empty stderr line
        let plain_stderr = "line one\n   \nHTTP Error 403: Forbidden\n\n";
        assert_eq!(
            extract_ytdlp_error(plain_stderr, Some(1)),
            "HTTP Error 403: Forbidden"
        );

        // 4. Empty / whitespace-only stderr -> falls back to status code
        assert_eq!(
            extract_ytdlp_error("   \n\t\n", Some(1)),
            "yt-dlp exited with status 1"
        );
        assert_eq!(
            extract_ytdlp_error("", None),
            "yt-dlp exited with non-zero status"
        );

        // 5. Long multi-byte CJK + curly apostrophe string truncates inline safely on UTF-8 char boundary
        // while keeping the full raw ERROR: line untruncated for tooltip/copy.
        let raw_payload = format!("ダウンロード失敗\u{2019}テスト {}", "廻廻奇譚".repeat(50));
        let long_cjk = format!("ERROR: {raw_payload}");
        let details = extract_ytdlp_error_details(&long_cjk, Some(1));
        assert!(!details.is_bot_check);
        assert!(details.inline.chars().count() <= MAX_YTDLP_INLINE_ERROR_CHARS);
        assert!(details.inline.ends_with("..."));
        assert_eq!(details.full, raw_payload);
        assert!(details.full.chars().count() > MAX_YTDLP_INLINE_ERROR_CHARS);
    }

    #[test]
    fn test_validate_youtube_video_id_m4a_args_and_cookies_gating() {
        assert_eq!(validate_youtube_video_id("-tKVN2mAKRI").unwrap(), "-tKVN2mAKRI");
        assert_eq!(validate_youtube_video_id(" dQw4w9WgXcQ ").unwrap(), "dQw4w9WgXcQ");
        assert!(validate_youtube_video_id("").is_err());
        assert!(validate_youtube_video_id("short").is_err());
        assert!(validate_youtube_video_id("https://youtu.be/dQw4w9WgXcQ").is_err());
        assert!(validate_youtube_video_id("abc&cmd=123").is_err());

        // Without cookies
        let m4a_args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=-tKVN2mAKRI",
            "C:\\Music\\It\u{2019}s.%(ext)s",
            DownloadFormat::M4a,
            None,
        );
        assert_eq!(
            m4a_args,
            vec![
                "-f",
                "bestaudio[ext=m4a]/bestaudio",
                "-x",
                "--audio-format",
                "m4a",
                "--audio-quality",
                "0",
                "-o",
                "C:\\Music\\It\u{2019}s.%(ext)s",
                "--no-playlist",
                "--no-warnings",
                "--sleep-requests",
                "1",
                "--",
                "https://www.youtube.com/watch?v=-tKVN2mAKRI",
            ]
        );
        assert!(!m4a_args.contains(&"--cookies".to_string()));

        // Missing cookies file -> omitted
        let temp_dir = crate::config::TestTempDir::new("ytdlp_cookies_args");
        let missing_cookies = temp_dir.path().join("does_not_exist_cookies.txt");
        let args_missing = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "C:\\Music\\track.%(ext)s",
            DownloadFormat::Mp3,
            Some(&missing_cookies),
        );
        assert!(!args_missing.contains(&"--cookies".to_string()));
        assert!(!args_missing.contains(&"-f".to_string()));
        assert!(args_missing.contains(&"--sleep-requests".to_string()));
        assert_eq!(args_missing[args_missing.len() - 2], "--");

        // Existing cookies file -> included via --cookies <path>
        let existing_cookies = temp_dir.path().join("cookies.txt");
        fs::write(&existing_cookies, "# Netscape HTTP Cookie File\n").expect("write temp cookies");
        let args_with_cookies = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "C:\\Music\\track.%(ext)s",
            DownloadFormat::M4a,
            Some(&existing_cookies),
        );
        let cookies_idx = args_with_cookies
            .iter()
            .position(|a| a == "--cookies")
            .expect("--cookies must be passed when file exists");
        assert_eq!(
            args_with_cookies[cookies_idx + 1],
            existing_cookies.to_string_lossy()
        );
    }

    #[test]
    fn test_retry_failed_batch_pauses_remaining_jobs_on_bot_check() {
        let (tx, rx) = std::sync::mpsc::channel();
        let inner = Arc::new(Mutex::new(DownloadManagerInner::new(None)));

        // Seed 3 jobs belonging to a Retry Failed batch: job_1 running, job_2 & job_3 queued, plus 1 normal queued job
        {
            let mut lock = lock_inner(&inner);
            for i in 1..=3 {
                let id = format!("retry_{i}");
                let track = StreamTrack::new(
                    &id,
                    format!("Retry Song {i}"),
                    "Artist",
                    "Album",
                    180.0,
                    None,
                    format!("spotify:track:{id}"),
                    "spotify",
                );
                let job = DownloadJob::with_format(&id, track, DownloadFormat::M4a);
                lock.jobs.insert(id.clone(), job);
                lock.cancellations
                    .insert(id.clone(), Arc::new(AtomicBool::new(false)));
                lock.retry_batch_jobs.insert(id.clone());
                if i == 1 {
                    lock.running_jobs.insert(id, 1);
                } else {
                    lock.pending_queue.push_back(id);
                }
            }
            // Also seed a non-retry queued job to prove only retry-batch items are paused
            let normal_track = StreamTrack::new(
                "normal_1",
                "Normal Song",
                "Artist",
                "Album",
                180.0,
                None,
                "spotify:track:normal_1",
                "spotify",
            );
            lock.jobs.insert(
                "normal_1".to_string(),
                DownloadJob::with_format("normal_1", normal_track, DownloadFormat::M4a),
            );
            lock.pending_queue.push_back("normal_1".to_string());
        }

        let mut guard = WorkerGuard {
            inner: inner.clone(),
            event_tx: tx.clone(),
            job_id: "retry_1".to_string(),
            job_gen: 1,
            completed: false,
        };
        let raw_bot_err = "[youtube] sv1aHo-YQDw: Sign in to confirm you\u{2019}re not a bot.";
        fail_job_if_current(
            &inner,
            &tx,
            &mut guard,
            "retry_1",
            1,
            YOUTUBE_BOT_CHECK_SUMMARY.to_string(),
            Some(raw_bot_err.to_string()),
            true,
            "failed",
        );
        // Prevent Drop from spawning a live worker for normal_1 during this unit test
        {
            let lock = lock_inner(&inner);
            lock.shutdown.store(true, Ordering::SeqCst);
            assert_eq!(lock.pending_queue.len(), 1);
            assert_eq!(lock.pending_queue.front().map(String::as_str), Some("normal_1"));
            assert!(lock.retry_batch_jobs.is_empty());

            for paused_id in ["retry_2", "retry_3"] {
                let job = lock.jobs.get(paused_id).expect("paused retry job present");
                assert_eq!(
                    job.status,
                    DownloadStatus::Failed(RETRY_PAUSED_BOT_CHECK_MSG.to_string())
                );
                assert_eq!(job.error_detail.as_deref(), Some(raw_bot_err));
            }
        }
        drop(guard);

        let mut failed_ids = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let StreamEvent::DownloadFailed { job_id, .. } = ev {
                failed_ids.push(job_id);
            }
        }
        assert!(failed_ids.contains(&"retry_1".to_string()));
        assert!(failed_ids.contains(&"retry_2".to_string()));
        assert!(failed_ids.contains(&"retry_3".to_string()));
    }

    #[test]
    fn test_resolve_tool_priority_and_fallback() {
        let temp_dir = crate::config::TestTempDir::new("resolve_tool_priority");
        let custom_dir = temp_dir.path().join("custom");
        let user_bin = temp_dir.path().join("appdata_bin");
        let exe_bin = temp_dir.path().join("exe_bin");
        fs::create_dir_all(&custom_dir).expect("create custom dir");
        fs::create_dir_all(&user_bin).expect("create user bin dir");
        fs::create_dir_all(&exe_bin).expect("create exe bin dir");

        let tool_file = tool_filename("yt-dlp");
        let custom_tool = custom_dir.join(&tool_file);
        let user_tool = user_bin.join(&tool_file);
        let exe_tool = exe_bin.join(&tool_file);

        // 4. Fallback to bare name when neither user bin nor exe bin has the tool
        assert_eq!(
            resolve_tool_with_dirs("yt-dlp", None, Some(&user_bin), Some(&exe_bin)),
            PathBuf::from("yt-dlp")
        );

        // 3. Bundled <exe_dir>\bin\ selected when user bin is absent
        fs::write(&exe_tool, b"bundled").expect("write bundled tool");
        assert_eq!(
            resolve_tool_with_dirs("yt-dlp", None, Some(&user_bin), Some(&exe_bin)),
            exe_tool
        );

        // 2. %APPDATA%\Eclipse\bin\ overrides <exe_dir>\bin\
        fs::write(&user_tool, b"user-override").expect("write user tool");
        assert_eq!(
            resolve_tool_with_dirs("yt-dlp", None, Some(&user_bin), Some(&exe_bin)),
            user_tool
        );

        // 1. Explicit configured path overrides both when present; falls through when missing
        assert_eq!(
            resolve_tool_with_dirs(
                "yt-dlp",
                Some(&custom_tool),
                Some(&user_bin),
                Some(&exe_bin)
            ),
            user_tool
        );
        fs::write(&custom_tool, b"configured").expect("write configured tool");
        assert_eq!(
            resolve_tool_with_dirs(
                "yt-dlp",
                Some(&custom_tool),
                Some(&user_bin),
                Some(&exe_bin)
            ),
            custom_tool
        );
    }

    #[test]
    fn test_ffmpeg_location_passed_when_resolved_locally() {
        let temp_dir = crate::config::TestTempDir::new("ffmpeg_location_args");
        let exe_bin = temp_dir.path().join("bin");
        fs::create_dir_all(&exe_bin).expect("create bin dir");

        // Bare fallback -> no --ffmpeg-location
        let bare = resolve_tool_with_dirs("ffmpeg", None, None, Some(&exe_bin));
        assert_eq!(bare, PathBuf::from("ffmpeg"));
        assert_eq!(resolve_ffmpeg_location_from_path(&bare), None);

        // Local bin\ffmpeg.exe -> passes --ffmpeg-location <bin_dir> before `--`
        let bundled_ffmpeg = exe_bin.join(tool_filename("ffmpeg"));
        fs::write(&bundled_ffmpeg, b"ffmpeg").expect("write dummy ffmpeg");
        let resolved = resolve_tool_with_dirs("ffmpeg", None, None, Some(&exe_bin));
        assert_eq!(resolved, bundled_ffmpeg);

        let ffmpeg_dir =
            resolve_ffmpeg_location_from_path(&resolved).expect("ffmpeg parent dir resolved");
        assert_eq!(ffmpeg_dir, exe_bin);

        let args = build_ytdlp_download_args_with_ffmpeg(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "C:\\Music\\track.%(ext)s",
            DownloadFormat::M4a,
            None,
            Some(&ffmpeg_dir),
        );
        let flag_idx = args
            .iter()
            .position(|a| a == "--ffmpeg-location")
            .expect("--ffmpeg-location flag must be present");
        let sep_idx = args
            .iter()
            .position(|a| a == "--")
            .expect("-- separator must be present");
        assert!(flag_idx + 1 < sep_idx);
        assert_eq!(args[flag_idx + 1], exe_bin.to_string_lossy());
    }

    #[test]
    fn test_build_ytdlp_child_path_prepends_existing_bin_dirs() {
        let temp_dir = crate::config::TestTempDir::new("ytdlp_child_path");
        let user_bin = temp_dir.path().join("user_bin");
        let exe_bin = temp_dir.path().join("exe_bin");
        let missing_bin = temp_dir.path().join("missing_bin");
        let existing_sys = temp_dir.path().join("sys_bin");
        fs::create_dir_all(&user_bin).expect("create user_bin");
        fs::create_dir_all(&exe_bin).expect("create exe_bin");
        fs::create_dir_all(&existing_sys).expect("create sys_bin");

        let inherited = std::env::join_paths([&existing_sys]).expect("join inherited path");
        let combined = build_ytdlp_child_path(
            Some(&user_bin),
            Some(&exe_bin),
            Some(inherited.as_os_str()),
        )
        .expect("combined PATH");
        let parts: Vec<PathBuf> = std::env::split_paths(&combined).collect();
        assert_eq!(parts[0], user_bin);
        assert_eq!(parts[1], exe_bin);
        assert_eq!(parts[2], existing_sys);

        // Missing directories return None so inherited PATH is untouched
        assert!(build_ytdlp_child_path(
            Some(&missing_bin),
            None,
            Some(inherited.as_os_str())
        )
        .is_none());
    }
}
