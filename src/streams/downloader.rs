use crate::library::model::Track;
use crate::library::Database;
use crate::streams::controller::StreamEvent;
use crate::streams::credentials::CredentialStore;
use crate::streams::playback::{
    build_match_query, resolve_youtube_match_for_track, YouTubeAlternativeMatch,
};
pub use crate::streams::provider::{DownloadFormat, DownloadJob, DownloadStatus, StreamTrack};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, Tag, TagExt};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::SystemTime;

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

/// Locate yt-dlp executable on the system PATH or common installation directories.
pub fn find_yt_dlp() -> Option<PathBuf> {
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
    if video_id.is_empty() {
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

    Some(YouTubeAlternativeMatch {
        video_id: video_id.to_string(),
        title: matched_title,
        channel_title: channel,
        duration_secs: duration,
        thumbnail_url,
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

/// Key-less YouTube video search fallback for a `StreamTrack` using `yt-dlp` (`ytsearch5:{query}`)
/// ranked with `select_best_youtube_candidate`, falling back to direct web scraping.
pub fn resolve_youtube_match_keyless_for_track(
    track: &StreamTrack,
) -> Result<YouTubeAlternativeMatch, String> {
    let query = build_match_query(&track.artist, &track.title);

    // 1. Try yt-dlp multi-candidate JSON search if installed
    if let Some(yt_dlp) = find_yt_dlp() {
        let search_arg = format!("ytsearch5:{query}");
        let output = silent_command(yt_dlp)
            .args([
                "--flat-playlist",
                "--dump-json",
                "--no-warnings",
                "--no-playlist",
                &search_arg,
            ])
            .output();

        if let Ok(out) = output {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let candidates = parse_yt_dlp_search_json(&stdout, &track.artist, &track.title);
                if let Some(best) =
                    crate::streams::matcher::select_best_youtube_candidate(track, &candidates)
                {
                    return Ok(best.clone());
                }
            }
        }
    }

    // 2. Fall back to scraping YouTube search results via HTTP
    scrape_youtube_search(&query, &track.artist, &track.title)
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
                });
            }
        }
        search_pos = start;
    }

    Err(format!("No YouTube video match found for query: '{query}'"))
}

/// Resolve a track pairing: first check SQLite cache (with TTL), then YouTube Data API if key exists, then key-less fallback.
pub fn resolve_track_for_download(
    db: &Database,
    track: &StreamTrack,
) -> Result<YouTubeAlternativeMatch, String> {
    let cache_key = track.provider_cache_key();

    // 1. Check SQLite cache
    if let Ok(Some(cached)) = db.get_cached_stream_match(
        &cache_key,
        Some(crate::library::db::DEFAULT_STREAM_MATCH_TTL_SECS),
    ) {
        return Ok(YouTubeAlternativeMatch {
            video_id: cached.youtube_id,
            title: cached.matched_title,
            channel_title: cached.channel,
            duration_secs: cached.duration_secs as f64,
            thumbnail_url: track.art_url.clone(),
        });
    }

    // 2. Try YouTube Data API if key is configured
    if let Ok(Some(api_key)) = CredentialStore::get_youtube_api_key() {
        let trimmed = api_key.trim();
        if !trimmed.is_empty() {
            if let Ok(matched) = resolve_youtube_match_for_track(trimmed, track) {
                let _ = db.upsert_stream_match(
                    &cache_key,
                    &matched.video_id,
                    &matched.title,
                    &matched.channel_title,
                    matched.duration_secs,
                );
                return Ok(matched);
            }
        }
    }

    // 3. Fall back to key-less search/scrape
    let matched = resolve_youtube_match_keyless_for_track(track)?;
    let _ = db.upsert_stream_match(
        &cache_key,
        &matched.video_id,
        &matched.title,
        &matched.channel_title,
        matched.duration_secs,
    );
    Ok(matched)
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
/// Returns (spotify_id, cache_path) on success.
pub fn cache_stream_track_in_dir(
    cache_dir: &Path,
    db_path: Option<&Path>,
    track: &StreamTrack,
) -> Result<(String, PathBuf), String> {
    // 1. Instant cache lookup
    if let Some((spotify_id, cache_path)) = get_cached_stream_path_in_dir(cache_dir, track) {
        return Ok((spotify_id, cache_path));
    }

    let spotify_id = extract_stream_track_id(track);
    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create stream cache directory: {e}"))?;

    let safe_id = sanitize_filename(&spotify_id);
    let cache_path = cache_dir.join(format!("eclipse_stream_{safe_id}.mp3"));
    let cancel_flag = AtomicBool::new(false);

    // 2. Resolve audio stream match (video_id) and download via yt-dlp.
    // If a cached match fails to download, invalidate it and re-resolve + retry once.
    let saved_path = if track.provider.eq_ignore_ascii_case("youtube")
        && !track.id.is_empty()
        && track.id.len() == 11
    {
        download_audio_with_ytdlp(&track.id, &cache_path, DownloadFormat::Mp3, &cancel_flag)?
    } else {
        let db = match db_path {
            Some(p) => Database::open_at(p),
            None => Database::open(),
        }
        .map_err(|e| format!("Failed to open library database: {e}"))?;

        let cache_key = track.provider_cache_key();
        let cached_match = db
            .get_cached_stream_match(
                &cache_key,
                Some(crate::library::db::DEFAULT_STREAM_MATCH_TTL_SECS),
            )
            .ok()
            .flatten();

        let (video_id, from_cache) = if let Some(cached) = cached_match {
            (cached.youtube_id, true)
        } else {
            let api_key = CredentialStore::get_youtube_api_key().ok().flatten();
            let matched = crate::streams::playback::resolve_or_cached_match(
                &db,
                api_key.as_deref(),
                track,
            )
            .map_err(|e| format!("Failed to match stream track: {e}"))?;
            (matched.video_id, false)
        };

        match download_audio_with_ytdlp(&video_id, &cache_path, DownloadFormat::Mp3, &cancel_flag) {
            Ok(p) => p,
            Err(first_err) if from_cache => {
                let _ = db.invalidate_stream_match(&cache_key);
                let api_key = CredentialStore::get_youtube_api_key().ok().flatten();
                let re_matched = crate::streams::playback::resolve_or_cached_match(
                    &db,
                    api_key.as_deref(),
                    track,
                )
                .map_err(|e| {
                    format!(
                        "Failed to re-resolve stream track after cache invalidation ({first_err}): {e}"
                    )
                })?;
                download_audio_with_ytdlp(
                    &re_matched.video_id,
                    &cache_path,
                    DownloadFormat::Mp3,
                    &cancel_flag,
                )?
            }
            Err(e) => return Err(e),
        }
    };

    // 4. Prune cache to maintain size limit (MAX_STREAM_CACHE_BYTES)
    let _ = prune_stream_cache_dir(cache_dir, MAX_STREAM_CACHE_BYTES);

    Ok((spotify_id, saved_path))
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

/// Download audio stream via yt-dlp to destination path.
pub fn download_audio_with_ytdlp(
    video_id: &str,
    target_path: &Path,
    format: DownloadFormat,
    cancel_flag: &AtomicBool,
) -> Result<PathBuf, String> {
    let yt_dlp = find_yt_dlp().ok_or_else(|| {
        "yt-dlp is required to download and extract audio streams. Please install yt-dlp.".to_string()
    })?;

    if cancel_flag.load(Ordering::Relaxed) {
        return Err("Download cancelled by user".to_string());
    }

    let video_url = format!("https://www.youtube.com/watch?v={video_id}");
    let stem = target_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| sanitize_filename(video_id));
    // Escape '%' as '%%' for yt-dlp output template syntax (which parses %(ext)s)
    let escaped_stem = stem.replace('%', "%%");
    let out_template = target_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{escaped_stem}.%(ext)s"));

    let ext = format.ext();

    let mut child = silent_command(yt_dlp)
        .args([
            "-x",
            "--audio-format",
            ext,
            "--audio-quality",
            "0",
            "-o",
            &out_template.to_string_lossy(),
            &video_url,
            "--no-playlist",
            "--no-warnings",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch yt-dlp: {e}"))?;

    // Poll child process while checking cancellation token
    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            let _ = child.kill();
            return Err("Download cancelled by user".to_string());
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let mut stderr_msg = String::new();
                    if let Some(mut err_pipe) = child.stderr.take() {
                        let _ = std::io::Read::read_to_string(&mut err_pipe, &mut stderr_msg);
                    }
                    let trimmed = stderr_msg.trim();
                    if trimmed.contains("ffmpeg") || trimmed.contains("ffprobe") {
                        return Err(format!(
                            "ffmpeg is required for audio extraction/conversion but was not found in PATH. Install via 'winget install Gyan.FFmpeg': {trimmed}"
                        ));
                    }
                    if !trimmed.is_empty() {
                        return Err(format!("yt-dlp exited with error: {trimmed}"));
                    }
                    return Err(format!("yt-dlp exited with non-zero status: {:?}", status.code()));
                }
                break;
            }
            Ok(None) => {
                thread::sleep(std::time::Duration::from_millis(250));
            }
            Err(e) => {
                return Err(format!("Error waiting for yt-dlp process: {e}"));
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

    Err(format!(
        "Audio download completed but output file was not found at {:?}",
        target_path
    ))
}

/// Strict concurrency cap for parallel background downloads.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 2;

struct DownloadManagerInner {
    pending_queue: VecDeque<String>,
    running_jobs: HashMap<String, u64>,
    next_gen: u64,
    jobs: HashMap<String, DownloadJob>,
    cancellations: HashMap<String, Arc<AtomicBool>>,
    data_dir: Option<PathBuf>,
    music_folders: Vec<String>,
    write_genre_tags: bool,
}

impl DownloadManagerInner {
    fn new(data_dir: Option<PathBuf>) -> Self {
        Self {
            pending_queue: VecDeque::new(),
            running_jobs: HashMap::new(),
            next_gen: 0,
            jobs: HashMap::new(),
            cancellations: HashMap::new(),
            data_dir,
            music_folders: Vec::new(),
            write_genre_tags: false,
        }
    }

    /// Extract up to (MAX_CONCURRENT_DOWNLOADS - running_jobs.len()) tasks from the pending queue.
    fn pop_next_tasks_to_start(
        &mut self,
    ) -> Vec<(String, u64, StreamTrack, DownloadFormat, Arc<AtomicBool>)> {
        let mut tasks = Vec::new();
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

fn is_current_generation(inner: &Arc<Mutex<DownloadManagerInner>>, job_id: &str, job_gen: u64) -> bool {
    lock_inner(inner).running_jobs.get(job_id).copied() == Some(job_gen)
}

fn fail_job_if_current(
    inner: &Arc<Mutex<DownloadManagerInner>>,
    tx: &Sender<StreamEvent>,
    guard: &mut WorkerGuard,
    job_id: &str,
    job_gen: u64,
    error: String,
) {
    guard.completed = true;
    let is_current = {
        let mut lock = lock_inner(inner);
        if lock.running_jobs.get(job_id).copied() == Some(job_gen) {
            if let Some(job) = lock.jobs.get_mut(job_id) {
                job.status = DownloadStatus::Failed(error.clone());
                job.error = Some(error.clone());
            }
            true
        } else {
            false
        }
    };
    if is_current {
        let _ = tx.send(StreamEvent::DownloadFailed {
            job_id: job_id.to_string(),
            error,
        });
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
        let next_tasks = {
            let mut lock = lock_inner(&self.inner);
            let is_current_gen = lock.running_jobs.get(&self.job_id).copied() == Some(self.job_gen);
            if is_current_gen {
                lock.running_jobs.remove(&self.job_id);
                lock.cancellations.remove(&self.job_id);
                if !self.completed {
                    if let Some(job) = lock.jobs.get_mut(&self.job_id) {
                        if job.is_active() {
                            let err = "Download worker terminated unexpectedly".to_string();
                            job.status = DownloadStatus::Failed(err.clone());
                            job.error = Some(err.clone());
                            let _ = self.event_tx.send(StreamEvent::DownloadFailed {
                                job_id: self.job_id.clone(),
                                error: err,
                            });
                        }
                    }
                }
            }
            lock.pop_next_tasks_to_start()
        };

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
            );
        }
    }
}

fn spawn_download_worker(
    job_id: String,
    job_gen: u64,
    track: StreamTrack,
    format: DownloadFormat,
    cancel_flag: Arc<AtomicBool>,
    inner: Arc<Mutex<DownloadManagerInner>>,
    tx: Sender<StreamEvent>,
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

            let update_job_status = |status: DownloadStatus| {
                let mut lock = lock_inner(&inner);
                if lock.running_jobs.get(&job_id).copied() != Some(job_gen) {
                    return;
                }
                if let Some(job) = lock.jobs.get_mut(&job_id) {
                    job.status = status.clone();
                    let _ = tx.send(StreamEvent::DownloadUpdated(job.clone()));
                }
            };

            // Check cancellation
            if cancel_flag.load(Ordering::Relaxed) || !is_current_generation(&inner, &job_id, job_gen) {
                guard.completed = true;
                if is_current_generation(&inner, &job_id, job_gen) {
                    let _ = tx.send(StreamEvent::DownloadFailed {
                        job_id,
                        error: "Download cancelled".to_string(),
                    });
                }
                return;
            }

            let (data_dir, music_folders, write_genre_tags) = {
                let lock = lock_inner(&inner);
                (
                    lock.data_dir.clone(),
                    lock.music_folders.clone(),
                    lock.write_genre_tags,
                )
            };
            let open_db = || match data_dir {
                Some(ref dir) => Database::open_at(&dir.join("library.db")),
                None => Database::open(),
            };

            // Stage 1: Resolving audio source
            update_job_status(DownloadStatus::Resolving);
            let db_opt = open_db().ok();
            let matched = match &db_opt {
                Some(db) => resolve_track_for_download(db, &track),
                None => resolve_youtube_match_keyless_for_track(&track),
            };

            let matched_video = match matched {
                Ok(m) => m,
                Err(e) => {
                    fail_job_if_current(&inner, &tx, &mut guard, &job_id, job_gen, e);
                    return;
                }
            };

            // Check cancellation
            if cancel_flag.load(Ordering::Relaxed) || !is_current_generation(&inner, &job_id, job_gen) {
                guard.completed = true;
                if is_current_generation(&inner, &job_id, job_gen) {
                    let _ = tx.send(StreamEvent::DownloadFailed {
                        job_id,
                        error: "Download cancelled".to_string(),
                    });
                }
                return;
            }

            // Stage 2: Downloading audio file
            update_job_status(DownloadStatus::Downloading(0.0));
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

            let download_res = download_audio_with_ytdlp(
                &matched_video.video_id,
                &target_path,
                format,
                &cancel_flag,
            );

            let final_path = match download_res {
                Ok(p) => p,
                Err(e) => {
                    fail_job_if_current(&inner, &tx, &mut guard, &job_id, job_gen, e);
                    return;
                }
            };

            update_job_status(DownloadStatus::Downloading(1.0));

            // Check cancellation
            if cancel_flag.load(Ordering::Relaxed) || !is_current_generation(&inner, &job_id, job_gen) {
                guard.completed = true;
                let _ = fs::remove_file(&final_path);
                if is_current_generation(&inner, &job_id, job_gen) {
                    let _ = tx.send(StreamEvent::DownloadFailed {
                        job_id,
                        error: "Download cancelled".to_string(),
                    });
                }
                return;
            }

            // Stage 3: Tagging
            update_job_status(DownloadStatus::Tagging);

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
                    fail_job_if_current(&inner, &tx, &mut guard, &job_id, job_gen, err);
                    return;
                }
            };

            // Stage 5: Completed
            guard.completed = true;
            let is_current = {
                let mut lock = lock_inner(&inner);
                if lock.running_jobs.get(&job_id).copied() == Some(job_gen) {
                    if let Some(job) = lock.jobs.get_mut(&job_id) {
                        job.status = DownloadStatus::Completed(final_path.clone());
                        job.track.set_local_match(local_track_id, final_path.to_string_lossy());
                    }
                    true
                } else {
                    false
                }
            };

            if is_current {
                let _ = tx.send(StreamEvent::DownloadCompleted {
                    job_id,
                    path: final_path,
                    local_track_id,
                    sample_rate,
                    bit_depth,
                });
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

    /// Submit a track to be resolved, downloaded, tagged, and indexed with bounded concurrency.
    pub fn start_download(&self, track: StreamTrack, format: DownloadFormat) {
        let job_id = if !track.id.is_empty() {
            track.id.clone()
        } else {
            track.uri.clone()
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let initial_job = DownloadJob::with_format(job_id.clone(), track, format);

        let next_tasks = {
            let mut lock = lock_inner(&self.inner);
            lock.cancellations.insert(job_id.clone(), cancel_flag);
            lock.jobs.insert(job_id.clone(), initial_job.clone());
            if !lock.running_jobs.contains_key(&job_id) && !lock.pending_queue.contains(&job_id) {
                lock.pending_queue.push_back(job_id);
            }
            lock.pop_next_tasks_to_start()
        };

        let _ = self.event_tx.send(StreamEvent::DownloadUpdated(initial_job));

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
            );
        }
    }

    /// Submit a batch of tracks for background download with bounded concurrency.
    /// Returns the number of newly queued jobs.
    pub fn start_download_batch(&self, tracks: Vec<StreamTrack>, format: DownloadFormat) -> usize {
        let mut queued_count = 0;
        let mut events = Vec::new();

        let next_tasks = {
            let mut lock = lock_inner(&self.inner);
            for track in tracks {
                let job_id = if !track.id.is_empty() {
                    track.id.clone()
                } else {
                    track.uri.clone()
                };

                // Skip if currently running or already in pending queue
                if lock.running_jobs.contains_key(&job_id) || lock.pending_queue.contains(&job_id) {
                    continue;
                }

                let cancel_flag = Arc::new(AtomicBool::new(false));
                let initial_job = DownloadJob::with_format(job_id.clone(), track, format);
                lock.cancellations.insert(job_id.clone(), cancel_flag);
                lock.jobs.insert(job_id.clone(), initial_job.clone());
                lock.pending_queue.push_back(job_id);
                events.push(initial_job);
                queued_count += 1;
            }
            lock.pop_next_tasks_to_start()
        };

        for ev in events {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(ev));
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
        let next_tasks = {
            let mut lock = lock_inner(&self.inner);
            if let Some(flag) = lock.cancellations.remove(id) {
                flag.store(true, Ordering::Relaxed);
            }
            // Release running slot immediately so an instant retry can start without waiting
            // for the old worker thread to unwind; generation guards prevent stale updates.
            lock.running_jobs.remove(id);
            lock.pending_queue.retain(|jid| jid != id);
            if let Some(job) = lock.jobs.get_mut(id) {
                if job.is_active() {
                    job.status = DownloadStatus::Failed("Download cancelled".to_string());
                    job.error = Some("Download cancelled".to_string());
                    event_to_send = Some(job.clone());
                }
            }
            lock.pop_next_tasks_to_start()
        };

        if let Some(job) = event_to_send {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(job));
        }
        let _ = self.event_tx.send(StreamEvent::DownloadFailed {
            job_id: id.to_string(),
            error: "Download cancelled".to_string(),
        });

        for (jid, jgen, trk, fmt, flag) in next_tasks {
            spawn_download_worker(
                jid,
                jgen,
                trk,
                fmt,
                flag,
                self.inner.clone(),
                self.event_tx.clone(),
            );
        }
    }

    /// Cancel all Queued, Resolving, and Downloading jobs.
    pub fn cancel_all_downloads(&self) {
        let mut cancelled_jobs = Vec::new();
        {
            let mut lock = lock_inner(&self.inner);
            for (_, flag) in lock.cancellations.drain() {
                flag.store(true, Ordering::Relaxed);
            }
            lock.running_jobs.clear();
            lock.pending_queue.clear();
            for job in lock.jobs.values_mut() {
                if job.is_active() {
                    job.status = DownloadStatus::Failed("Download cancelled".to_string());
                    job.error = Some("Download cancelled".to_string());
                    cancelled_jobs.push(job.clone());
                }
            }
        }

        for job in cancelled_jobs {
            let _ = self.event_tx.send(StreamEvent::DownloadUpdated(job.clone()));
            let _ = self.event_tx.send(StreamEvent::DownloadFailed {
                job_id: job.id,
                error: "Download cancelled".to_string(),
            });
        }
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

    /// Retry all failed downloads currently recorded.
    pub fn retry_all_failed(&self) {
        let failed_jobs: Vec<(StreamTrack, DownloadFormat)> = {
            let lock = lock_inner(&self.inner);
            lock.jobs
                .values()
                .filter(|j| j.is_failed())
                .map(|j| (j.track.clone(), j.format))
                .collect()
        };

        for (track, format) in failed_jobs {
            self.start_download(track, format);
        }
    }

    /// Clear all completed jobs from memory.
    pub fn clear_completed(&self) {
        let mut lock = lock_inner(&self.inner);
        lock.jobs.retain(|_, j| !matches!(j.status, DownloadStatus::Completed(_)));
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
            if let StreamEvent::DownloadFailed { job_id, error } = ev {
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
    fn test_bounded_concurrency_scheduler_max_2_and_batch() {
        let (tx, rx) = std::sync::mpsc::channel();
        let manager = DownloadManager::new(tx);

        assert_eq!(MAX_CONCURRENT_DOWNLOADS, 2);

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

        // Verify that running workers count does not exceed MAX_CONCURRENT_DOWNLOADS (2)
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
}
