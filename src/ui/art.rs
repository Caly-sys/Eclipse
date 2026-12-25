use crate::library::scanner::{extract_artwork_from_file, get_or_extract_cover_art, load_cached_album_art};
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

const THUMB_MAX_DIM: u32 = 128;
const CARD_THUMB_MAX_DIM: u32 = 384;
const FULL_MAX_DIM: u32 = 512;
const MAX_THUMB_CACHE_SIZE: usize = 400;
const MAX_CARD_CACHE_SIZE: usize = 200;
const MAX_FULL_CACHE_SIZE: usize = 48;
const MAX_UPLOADS_PER_FRAME: usize = 8;
const WORKER_COUNT: usize = 3;
const MAX_QUEUE_LEN: usize = 256;
const MAX_REMOTE_ART_BYTES: u64 = 10 * 1024 * 1024;
const ARTIST_PROFILE_MISS_TTL_SECS: u64 = 86_400;
pub const ARTIST_PROFILE_KEY_PREFIX: &str = "artist_profile:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistAvatarState {
    Ready,
    Loading,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThumbTier {
    /// Fast compact thumbnails for Songs table rows, Up Next queue, and sidebar items.
    Row,
    /// High-clarity thumbnails for Album & Home grid cards (384x384 CatmullRom, JPEG 92).
    Card,
}

impl ThumbTier {
    pub const fn max_dim(self) -> u32 {
        match self {
            ThumbTier::Row => THUMB_MAX_DIM,
            ThumbTier::Card => CARD_THUMB_MAX_DIM,
        }
    }

    pub const fn jpeg_quality(self) -> u8 {
        match self {
            ThumbTier::Row => 86,
            ThumbTier::Card => 92,
        }
    }

    const fn filter(self) -> image::imageops::FilterType {
        match self {
            ThumbTier::Row => image::imageops::FilterType::Triangle,
            ThumbTier::Card => image::imageops::FilterType::CatmullRom,
        }
    }

    const fn cache_subdir(self) -> &'static str {
        match self {
            ThumbTier::Row => "thumbs",
            ThumbTier::Card => "thumbs_card",
        }
    }

    const fn as_art_size(self) -> ArtSize {
        match self {
            ThumbTier::Row => ArtSize::Thumb,
            ThumbTier::Card => ArtSize::Card,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtSize {
    Thumb,
    Card,
    Full,
    ArtistProfile,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ArtKey {
    path: String,
    size: ArtSize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ArtRequest {
    key: ArtKey,
    fingerprint: u64,
    generation: u64,
}

struct ArtResult {
    key: ArtKey,
    fingerprint: u64,
    generation: u64,
    image: Option<ColorImage>,
    accent: Option<egui::Color32>,
}

/// Extracts a chromatic adaptive cover-art accent from a decoded `ColorImage` on a worker thread.
/// Returns `None` for grayscale/monochrome artwork so themes retain their native accent.
fn extract_accent_from_color_image(img: &ColorImage) -> Option<egui::Color32> {
    let [w, h] = img.size;
    if w == 0 || h == 0 || img.pixels.len() < w.saturating_mul(h) {
        return None;
    }
    let step_x = (w / 32).max(1);
    let step_y = (h / 32).max(1);
    let mut rgba = Vec::with_capacity(w.div_ceil(step_x) * h.div_ceil(step_y) * 4);
    let mut y = 0;
    while y < h {
        let row = y * w;
        let mut x = 0;
        while x < w {
            let [r, g, b, a] = img.pixels[row + x].to_srgba_unmultiplied();
            rgba.extend_from_slice(&[r, g, b, a]);
            x += step_x;
        }
        y += step_y;
    }
    let extracted = crate::ui::ambient_blur::extract_adaptive_accent_from_rgba(&rgba);
    if extracted == crate::ui::ambient_blur::FROSTED_ICE_SLATE {
        None
    } else {
        Some(extracted)
    }
}

struct LruTextureCache {
    textures: HashMap<String, TextureHandle>,
    access_order: VecDeque<String>,
    capacity: usize,
}

impl LruTextureCache {
    fn new(capacity: usize) -> Self {
        Self {
            textures: HashMap::new(),
            access_order: VecDeque::new(),
            capacity,
        }
    }

    fn get_and_touch(&mut self, path: &str) -> Option<&TextureHandle> {
        if !self.textures.contains_key(path) {
            return None;
        }
        if let Some(pos) = self.access_order.iter().position(|p| p == path) {
            self.access_order.remove(pos);
        }
        self.access_order.push_back(path.to_string());
        self.textures.get(path)
    }

    fn get(&self, path: &str) -> Option<&TextureHandle> {
        self.textures.get(path)
    }

    fn contains_key(&self, path: &str) -> bool {
        self.textures.contains_key(path)
    }

    fn insert(&mut self, path: String, texture: TextureHandle) {
        if let Some(pos) = self.access_order.iter().position(|p| p == &path) {
            self.access_order.remove(pos);
        }
        self.textures.insert(path.clone(), texture);
        self.access_order.push_back(path);
        while self.textures.len() > self.capacity {
            if let Some(oldest) = self.access_order.pop_front() {
                self.textures.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn remove(&mut self, path: &str) {
        self.textures.remove(path);
        self.access_order.retain(|p| p != path);
    }

    fn clear(&mut self) {
        self.textures.clear();
        self.access_order.clear();
    }
}

struct LifoArtQueue {
    items: Vec<ArtRequest>,
    queued: HashSet<ArtKey>,
    max_len: usize,
}

impl LifoArtQueue {
    fn new(max_len: usize) -> Self {
        Self {
            items: Vec::new(),
            queued: HashSet::new(),
            max_len: max_len.max(1),
        }
    }

    fn push(&mut self, req: ArtRequest) -> Option<ArtKey> {
        if self.queued.contains(&req.key) {
            self.items.retain(|r| r.key != req.key);
            self.items.push(req);
            return None;
        }
        self.queued.insert(req.key.clone());
        self.items.push(req);
        if self.items.len() > self.max_len {
            let dropped = self.items.remove(0);
            self.queued.remove(&dropped.key);
            Some(dropped.key)
        } else {
            None
        }
    }

    fn bump_if_queued(&mut self, key: &ArtKey) {
        if self.queued.contains(key) {
            if let Some(pos) = self.items.iter().position(|r| &r.key == key) {
                let req = self.items.remove(pos);
                self.items.push(req);
            }
        }
    }

    fn pop(&mut self) -> Option<ArtRequest> {
        let req = self.items.pop()?;
        self.queued.remove(&req.key);
        Some(req)
    }

    fn remove_path(&mut self, path: &str) {
        self.items.retain(|r| r.key.path != path);
        self.queued.retain(|k| k.path != path);
    }

    fn clear(&mut self) {
        self.items.clear();
        self.queued.clear();
    }
}

struct WorkerShared {
    queue: LifoArtQueue,
    repaint_ctx: Option<Context>,
    shutdown: bool,
}

/// Directory for persistent cache of downloaded stream & remote artwork.
pub fn stream_art_cache_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("eclipse_art_cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn resize_for_display_with(
    dyn_img: image::DynamicImage,
    max_dim: u32,
    filter: image::imageops::FilterType,
) -> image::DynamicImage {
    if dyn_img.width() > max_dim || dyn_img.height() > max_dim {
        dyn_img.resize(max_dim, max_dim, filter)
    } else {
        dyn_img
    }
}

fn resize_for_display(dyn_img: image::DynamicImage, max_dim: u32) -> image::DynamicImage {
    resize_for_display_with(dyn_img, max_dim, image::imageops::FilterType::Triangle)
}

/// Decode raw image bytes (PNG, JPEG, WebP) and fast-resize to fit within `max_dim`.
pub fn decode_image_bytes_resized(bytes: &[u8], max_dim: u32) -> Option<ColorImage> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let resized = resize_for_display(dyn_img, max_dim);
    let rgba = resized.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// Helper to decode raw image bytes (PNG, JPEG, WebP) and downsample to 512x512.
pub fn decode_image_bytes(bytes: &[u8]) -> Option<ColorImage> {
    decode_image_bytes_resized(bytes, FULL_MAX_DIM)
}

fn is_remote_or_stream_key(key_path: &str) -> bool {
    key_path.starts_with(ARTIST_PROFILE_KEY_PREFIX)
        || key_path.starts_with("stream:")
        || key_path.starts_with("spotify:")
        || key_path.starts_with("deezer:")
        || key_path.starts_with("http://")
        || key_path.starts_with("https://")
}

/// Stable file fingerprint from length + modified timestamp (`0` when unavailable/remote).
pub fn file_fingerprint(path: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let Ok(meta) = std::fs::metadata(path) else {
        return 0;
    };
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    let mut hasher = DefaultHasher::new();
    secs.hash(&mut hasher);
    nanos.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    let h = hasher.finish();
    if h == 0 { 1 } else { h }
}

fn normalize_key_for_hash(key_path: &str) -> String {
    let mut norm = key_path.replace('\\', "/");
    if cfg!(windows) && !is_remote_or_stream_key(key_path) {
        norm.make_ascii_lowercase();
    }
    norm
}

pub fn thumb_tier_cache_path(
    cache_dir: &Path,
    key_path: &str,
    fingerprint: u64,
    tier: ThumbTier,
) -> PathBuf {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    normalize_key_for_hash(key_path).hash(&mut hasher);
    fingerprint.hash(&mut hasher);
    let hash = hasher.finish();
    cache_dir
        .join(tier.cache_subdir())
        .join(format!("{:016x}_{}.jpg", hash, fingerprint))
}

pub fn thumb_cache_path(cache_dir: &Path, key_path: &str, fingerprint: u64) -> PathBuf {
    thumb_tier_cache_path(cache_dir, key_path, fingerprint, ThumbTier::Row)
}

pub fn artist_profile_key(artist_name: &str) -> String {
    let norm = crate::library::art_fetcher::normalize_artist_profile_key(artist_name);
    format!("{ARTIST_PROFILE_KEY_PREFIX}{norm}")
}

fn artist_profile_hash(artist_name: &str) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let norm = crate::library::art_fetcher::normalize_artist_profile_key(artist_name);
    let mut hasher = DefaultHasher::new();
    norm.hash(&mut hasher);
    hasher.finish()
}

pub fn artist_profile_cache_path(cache_dir: &Path, artist_name: &str) -> PathBuf {
    cache_dir
        .join("artist_profiles")
        .join(format!("{:016x}.jpg", artist_profile_hash(artist_name)))
}

pub fn artist_profile_miss_path(cache_dir: &Path, artist_name: &str) -> PathBuf {
    cache_dir
        .join("artist_profiles")
        .join(format!("{:016x}.miss", artist_profile_hash(artist_name)))
}

fn is_fresh_miss_marker(miss_path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(miss_path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    match modified.elapsed() {
        Ok(age) => age.as_secs() < ARTIST_PROFILE_MISS_TTL_SECS,
        Err(_) => true,
    }
}

fn write_thumb_cache(thumb_path: &Path, resized: &image::DynamicImage, quality: u8) {
    if let Some(parent) = thumb_path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let rgb = resized.to_rgb8();
    let mut buf = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    if encoder
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .is_err()
    {
        return;
    }
    let tid = format!("{:?}", thread::current().id());
    let clean_tid: String = tid.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let tmp_path = thumb_path.with_extension(format!("jpg.{clean_tid}.tmp"));
    if std::fs::write(&tmp_path, &buf).is_ok() {
        if std::fs::rename(&tmp_path, thumb_path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
    } else {
        let _ = std::fs::remove_file(&tmp_path);
    }
}

fn resolve_raw_art_bytes(
    track_path: &str,
    size: ArtSize,
    allow_legacy_raw_cache: bool,
) -> Option<Vec<u8>> {
    if track_path.starts_with("stream:spotify:") || track_path.starts_with("spotify:") {
        resolve_spotify_artwork(track_path)
    } else if track_path.starts_with("stream:") {
        None
    } else if track_path.starts_with("http://") || track_path.starts_with("https://") {
        resolve_remote_url_artwork(track_path)
    } else {
        let path = Path::new(track_path);
        // Allow caching local standalone image files directly (used for custom playlist covers).
        let is_image_file = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "bmp"
                )
            });
        if is_image_file && path.is_file() {
            return std::fs::read(path).ok();
        }
        match size {
            ArtSize::Thumb | ArtSize::Card => extract_artwork_from_file(path).or_else(|| {
                if allow_legacy_raw_cache {
                    load_cached_album_art(path)
                } else {
                    None
                }
            }),
            ArtSize::Full | ArtSize::ArtistProfile => {
                if allow_legacy_raw_cache {
                    get_or_extract_cover_art(path)
                } else {
                    extract_artwork_from_file(path)
                }
            }
        }
    }
}

fn decode_tiered_thumb(
    req: &ArtRequest,
    cache_dir: &Path,
    allow_legacy_raw_cache: bool,
    tier: ThumbTier,
) -> Option<ColorImage> {
    let track_path = &req.key.path;
    let thumb_path = thumb_tier_cache_path(cache_dir, track_path, req.fingerprint, tier);
    if thumb_path.is_file() {
        if let Ok(bytes) = std::fs::read(&thumb_path) {
            if let Some(img) = decode_image_bytes_resized(&bytes, tier.max_dim()) {
                return Some(img);
            }
        }
        let _ = std::fs::remove_file(&thumb_path);
    }
    let raw = resolve_raw_art_bytes(track_path, tier.as_art_size(), allow_legacy_raw_cache)?;
    let dyn_img = image::load_from_memory(&raw).ok()?;
    let resized = resize_for_display_with(dyn_img, tier.max_dim(), tier.filter());
    write_thumb_cache(&thumb_path, &resized, tier.jpeg_quality());
    let rgba = resized.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

fn decode_artist_profile(
    req: &ArtRequest,
    cache_dir: &Path,
    allow_online_artist_fetch: bool,
) -> Option<ColorImage> {
    let artist_name = req
        .key
        .path
        .strip_prefix(ARTIST_PROFILE_KEY_PREFIX)
        .unwrap_or(&req.key.path)
        .trim();
    if artist_name.is_empty() || artist_name.eq_ignore_ascii_case("unknown artist") {
        return None;
    }

    let profile_path = artist_profile_cache_path(cache_dir, artist_name);
    if profile_path.is_file() {
        if let Ok(bytes) = std::fs::read(&profile_path) {
            if let Some(img) = decode_image_bytes_resized(&bytes, ThumbTier::Card.max_dim()) {
                return Some(img);
            }
        }
        let _ = std::fs::remove_file(&profile_path);
    }

    let miss_path = artist_profile_miss_path(cache_dir, artist_name);
    if is_fresh_miss_marker(&miss_path) {
        return None;
    }

    if !allow_online_artist_fetch {
        return None;
    }

    match crate::library::art_fetcher::fetch_artist_profile_photo(artist_name) {
        crate::library::art_fetcher::ArtistPhotoLookup::Found(raw) => {
            let dyn_img = image::load_from_memory(&raw).ok()?;
            let resized = resize_for_display_with(
                dyn_img,
                ThumbTier::Card.max_dim(),
                ThumbTier::Card.filter(),
            );
            write_thumb_cache(&profile_path, &resized, ThumbTier::Card.jpeg_quality());
            let _ = std::fs::remove_file(&miss_path);
            let rgba = resized.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
        }
        crate::library::art_fetcher::ArtistPhotoLookup::NotFound => {
            if let Some(parent) = miss_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&miss_path, b"miss");
            None
        }
        crate::library::art_fetcher::ArtistPhotoLookup::TransientError => None,
    }
}

fn decode_art_request(
    req: &ArtRequest,
    cache_dir: &Path,
    allow_legacy_raw_cache: bool,
    allow_online_artist_fetch: bool,
) -> Option<ColorImage> {
    let track_path = &req.key.path;
    match req.key.size {
        ArtSize::Thumb => decode_tiered_thumb(req, cache_dir, allow_legacy_raw_cache, ThumbTier::Row),
        ArtSize::Card => decode_tiered_thumb(req, cache_dir, allow_legacy_raw_cache, ThumbTier::Card),
        ArtSize::ArtistProfile => decode_artist_profile(req, cache_dir, allow_online_artist_fetch),
        ArtSize::Full => {
            let raw = resolve_raw_art_bytes(track_path, ArtSize::Full, allow_legacy_raw_cache)?;
            decode_image_bytes_resized(&raw, FULL_MAX_DIM)
        }
    }
}

/// Extract clean Spotify resource kind and ID from a URI or URL.
/// Handles `stream:spotify:{id}`, `stream:spotify:track:{id}`, `spotify:track:{id}`, `spotify:{id}`, etc.
pub fn parse_spotify_track_id(input: &str) -> Option<(&'static str, &str)> {
    let (res_type, id_part) = if let Some(rest) = input.strip_prefix("stream:spotify:") {
        if let Some(t_id) = rest.strip_prefix("track:") {
            ("track", t_id)
        } else if let Some(a_id) = rest.strip_prefix("album:") {
            ("album", a_id)
        } else if let Some(p_id) = rest.strip_prefix("playlist:") {
            ("playlist", p_id)
        } else {
            ("track", rest)
        }
    } else {
        let rest = input.strip_prefix("spotify:")?;
        if let Some(t_id) = rest.strip_prefix("track:") {
            ("track", t_id)
        } else if let Some(a_id) = rest.strip_prefix("album:") {
            ("album", a_id)
        } else if let Some(p_id) = rest.strip_prefix("playlist:") {
            ("playlist", p_id)
        } else {
            ("track", rest)
        }
    };

    let clean_id = id_part.split('?').next().unwrap_or(id_part).trim().trim_matches('/');
    if clean_id.is_empty() {
        None
    } else {
        Some((res_type, clean_id))
    }
}

/// Resolves artwork for Spotify tracks/albums/playlists via disk cache or public oEmbed.
pub fn resolve_spotify_artwork(path: &str) -> Option<Vec<u8>> {
    let (res_type, id) = parse_spotify_track_id(path)?;
    let cache_dir = stream_art_cache_dir();

    // 1. Check if cached thumbnail file already exists on disk in temp/eclipse_art_cache
    let cache_file = cache_dir.join(format!("spotify_{id}.img"));
    if cache_file.is_file() {
        if let Ok(bytes) = std::fs::read(&cache_file) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }

    // Also check other potential image extensions
    for ext in &["jpg", "jpeg", "png", "webp"] {
        let alt = cache_dir.join(format!("spotify_{id}.{ext}"));
        if alt.is_file() {
            if let Ok(bytes) = std::fs::read(&alt) {
                if !bytes.is_empty() {
                    return Some(bytes);
                }
            }
        }
    }

    // 2. Fetch public metadata asynchronously via official oEmbed
    let oembed_url = format!("https://open.spotify.com/oembed?url=https://open.spotify.com/{res_type}/{id}");
    let resp = ureq::get(&oembed_url)
        .timeout(std::time::Duration::from_secs(5))
        .call()
        .ok()?;

    let json_val: serde_json::Value = resp.into_json().ok()?;
    let thumb_url = json_val.get("thumbnail_url")?.as_str()?;

    // 3. Download image bytes
    let img_resp = ureq::get(thumb_url)
        .timeout(std::time::Duration::from_secs(5))
        .call()
        .ok()?;

    let mut bytes = Vec::new();
    img_resp
        .into_reader()
        .take(MAX_REMOTE_ART_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;

    if !bytes.is_empty() {
        let _ = std::fs::write(&cache_file, &bytes);
        Some(bytes)
    } else {
        None
    }
}

/// Non-blocking disk-cache lookup for stream/remote artwork (never performs HTTP on the UI thread).
pub fn read_cached_remote_artwork(key: &str) -> Option<Vec<u8>> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let cache_dir = stream_art_cache_dir();
    let cache_file = if key.starts_with("stream:spotify:") || key.starts_with("spotify:") {
        let id = key
            .strip_prefix("stream:spotify:")
            .or_else(|| key.strip_prefix("spotify:"))
            .unwrap_or(key);
        let safe_id: String = id
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if safe_id.is_empty() {
            return None;
        }
        cache_dir.join(format!("spotify_{safe_id}.img"))
    } else if key.starts_with("http://") || key.starts_with("https://") {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        cache_dir.join(format!("remote_{:016x}.img", hasher.finish()))
    } else {
        return None;
    };

    if cache_file.is_file() {
        let bytes = std::fs::read(&cache_file).ok()?;
        if !bytes.is_empty() {
            return Some(bytes);
        }
    }
    None
}

/// Resolves remote HTTP/HTTPS artwork with disk caching in eclipse_art_cache.
pub fn resolve_remote_url_artwork(url: &str) -> Option<Vec<u8>> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let cache_dir = stream_art_cache_dir();
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    let hash = hasher.finish();
    let cache_file = cache_dir.join(format!("remote_{:016x}.img", hash));

    if cache_file.is_file() {
        if let Ok(bytes) = std::fs::read(&cache_file) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }

    let resp = ureq::get(url)
        .timeout(std::time::Duration::from_secs(5))
        .call()
        .ok()?;

    let mut bytes = Vec::new();
    resp.into_reader()
        .take(MAX_REMOTE_ART_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;

    if !bytes.is_empty() {
        let _ = std::fs::write(&cache_file, &bytes);
        Some(bytes)
    } else {
        None
    }
}

pub struct AlbumArtManager {
    thumb_cache: LruTextureCache,
    card_cache: LruTextureCache,
    artist_profile_cache: LruTextureCache,
    full_cache: LruTextureCache,
    accent_cache: HashMap<String, egui::Color32>,
    in_flight: HashSet<ArtKey>,
    missing: HashMap<ArtKey, u64>,
    path_generations: HashMap<String, u64>,
    clear_generation: u64,
    repaint_ctx_registered: bool,
    cache_dir: PathBuf,
    allow_legacy_raw_cache: bool,
    worker_state: Arc<(Mutex<WorkerShared>, Condvar)>,
    workers: Vec<thread::JoinHandle<()>>,
    res_rx: Receiver<ArtResult>,
}

impl Default for AlbumArtManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AlbumArtManager {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.worker_state;
            if let Ok(mut shared) = lock.lock() {
                shared.shutdown = true;
                shared.queue.clear();
            }
            cv.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

impl AlbumArtManager {
    pub fn new() -> Self {
        Self::spawn_with_cache(crate::library::scanner::art_cache_dir(), true, true)
    }

    pub fn with_cache_dir(cache_dir: PathBuf) -> Self {
        Self::spawn_with_cache(cache_dir, false, false)
    }

    fn spawn_with_cache(
        cache_dir: PathBuf,
        allow_legacy_raw_cache: bool,
        allow_online_artist_fetch: bool,
    ) -> Self {
        let (res_tx, res_rx) = channel::<ArtResult>();
        let worker_state = Arc::new((
            Mutex::new(WorkerShared {
                queue: LifoArtQueue::new(MAX_QUEUE_LEN),
                repaint_ctx: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));

        let mut workers = Vec::with_capacity(WORKER_COUNT);
        for idx in 0..WORKER_COUNT {
            let state = Arc::clone(&worker_state);
            let tx = res_tx.clone();
            let dir = cache_dir.clone();
            if let Ok(handle) = thread::Builder::new()
                .name(format!("eclipse-art-worker-{idx}"))
                .spawn(move || {
                    let (lock, cv) = &*state;
                    loop {
                        let req = {
                            let Ok(mut guard) = lock.lock() else {
                                break;
                            };
                            loop {
                                if guard.shutdown {
                                    return;
                                }
                                if let Some(next) = guard.queue.pop() {
                                    break next;
                                }
                                let Ok(g) = cv.wait(guard) else {
                                    return;
                                };
                                guard = g;
                            }
                        };

                        let image = decode_art_request(
                            &req,
                            &dir,
                            allow_legacy_raw_cache,
                            allow_online_artist_fetch,
                        );
                        let accent = if req.key.size != ArtSize::ArtistProfile {
                            image.as_ref().and_then(extract_accent_from_color_image)
                        } else {
                            None
                        };
                        let _ = tx.send(ArtResult {
                            key: req.key,
                            fingerprint: req.fingerprint,
                            generation: req.generation,
                            image,
                            accent,
                        });
                        if let Ok(guard) = lock.lock() {
                            if let Some(ref ctx) = guard.repaint_ctx {
                                ctx.request_repaint();
                            }
                        }
                    }
                })
            {
                workers.push(handle);
            }
        }

        Self {
            thumb_cache: LruTextureCache::new(MAX_THUMB_CACHE_SIZE),
            card_cache: LruTextureCache::new(MAX_CARD_CACHE_SIZE),
            artist_profile_cache: LruTextureCache::new(MAX_CARD_CACHE_SIZE),
            full_cache: LruTextureCache::new(MAX_FULL_CACHE_SIZE),
            accent_cache: HashMap::new(),
            in_flight: HashSet::new(),
            missing: HashMap::new(),
            path_generations: HashMap::new(),
            clear_generation: 0,
            repaint_ctx_registered: false,
            cache_dir,
            allow_legacy_raw_cache,
            worker_state,
            workers,
            res_rx,
        }
    }

    /// Process completed decodings from background workers in bounded GPU-upload batches.
    pub fn update(&mut self, ctx: &Context) {
        if !self.repaint_ctx_registered {
            let (lock, _) = &*self.worker_state;
            if let Ok(mut shared) = lock.lock() {
                shared.repaint_ctx = Some(ctx.clone());
                self.repaint_ctx_registered = true;
            }
        }

        let mut uploaded = 0usize;
        let mut need_repaint = false;
        loop {
            if uploaded >= MAX_UPLOADS_PER_FRAME {
                need_repaint = true;
                break;
            }
            let Ok(res) = self.res_rx.try_recv() else {
                break;
            };
            let expected_gen = self.current_generation(&res.key.path);
            if res.generation != expected_gen {
                continue;
            }
            self.in_flight.remove(&res.key);
            if let Some(color_image) = res.image {
                self.missing.remove(&res.key);
                if let Some(accent) = res.accent {
                    if self.accent_cache.len() >= 512 && !self.accent_cache.contains_key(&res.key.path) {
                        self.accent_cache.clear();
                    }
                    self.accent_cache.insert(res.key.path.clone(), accent);
                }
                let prefix = match res.key.size {
                    ArtSize::Thumb => "thumb",
                    ArtSize::Card => "card_thumb",
                    ArtSize::ArtistProfile => "artist_profile",
                    ArtSize::Full => "cover",
                };
                let name = format!("{}_{}", prefix, res.key.path);
                let texture = ctx.load_texture(name, color_image, TextureOptions::LINEAR);
                match res.key.size {
                    ArtSize::Thumb => self.thumb_cache.insert(res.key.path, texture),
                    ArtSize::Card => self.card_cache.insert(res.key.path, texture),
                    ArtSize::ArtistProfile => {
                        self.artist_profile_cache.insert(res.key.path, texture)
                    }
                    ArtSize::Full => self.full_cache.insert(res.key.path, texture),
                }
                uploaded += 1;
                need_repaint = true;
            } else {
                self.missing.insert(res.key, res.fingerprint);
            }
        }

        if need_repaint {
            ctx.request_repaint();
        }
    }

    fn current_generation(&self, track_path: &str) -> u64 {
        self.path_generations
            .get(track_path)
            .copied()
            .unwrap_or(self.clear_generation)
    }

    fn current_fingerprint(track_path: &str) -> u64 {
        if is_remote_or_stream_key(track_path) {
            0
        } else {
            file_fingerprint(Path::new(track_path))
        }
    }

    fn queue_request(&mut self, ctx: &Context, track_path: &str, size: ArtSize) {
        let key = ArtKey {
            path: track_path.to_string(),
            size,
        };
        // Short-circuit before calling fs::metadata to avoid per-frame disk stat storms on missing art.
        if self.missing.contains_key(&key) {
            return;
        }
        let generation = self.current_generation(track_path);

        let (lock, cv) = &*self.worker_state;
        let mut wake = false;
        if let Ok(mut shared) = lock.lock() {
            if shared.repaint_ctx.is_none() {
                shared.repaint_ctx = Some(ctx.clone());
            }
            if self.in_flight.contains(&key) {
                shared.queue.bump_if_queued(&key);
            } else {
                let fingerprint = Self::current_fingerprint(track_path);
                self.in_flight.insert(key.clone());
                if let Some(evicted) = shared.queue.push(ArtRequest {
                    key,
                    fingerprint,
                    generation,
                }) {
                    self.in_flight.remove(&evicted);
                }
                wake = true;
            }
        }
        if wake {
            cv.notify_one();
        }
    }

    fn get_or_load_sized(
        &mut self,
        ctx: &Context,
        track_path: &str,
        size: ArtSize,
    ) -> Option<&TextureHandle> {
        self.update(ctx);

        let hit = match size {
            ArtSize::Thumb => self.thumb_cache.contains_key(track_path),
            ArtSize::Card => self.card_cache.contains_key(track_path),
            ArtSize::ArtistProfile => self.artist_profile_cache.contains_key(track_path),
            ArtSize::Full => self.full_cache.contains_key(track_path),
        };
        if hit {
            return match size {
                ArtSize::Thumb => self.thumb_cache.get_and_touch(track_path),
                ArtSize::Card => self.card_cache.get_and_touch(track_path),
                ArtSize::ArtistProfile => self.artist_profile_cache.get_and_touch(track_path),
                ArtSize::Full => self.full_cache.get_and_touch(track_path),
            };
        }

        self.queue_request(ctx, track_path, size);
        None
    }

    /// Retrieve or request a 512px texture for Now Playing, Fullscreen, Inspector, and hero headers.
    pub fn get_or_load(&mut self, ctx: &Context, track_path: &str) -> Option<&TextureHandle> {
        self.get_or_load_sized(ctx, track_path, ArtSize::Full)
    }

    /// Retrieve or request a tiered thumbnail texture (`Row` = 128px, `Card` = 384px CatmullRom).
    pub fn get_or_load_thumb_tier(
        &mut self,
        ctx: &Context,
        track_path: &str,
        tier: ThumbTier,
    ) -> Option<&TextureHandle> {
        self.get_or_load_sized(ctx, track_path, tier.as_art_size())
    }

    /// Retrieve or request a fast 128px thumbnail texture for lists, queues, and track rows.
    pub fn get_or_load_thumb(
        &mut self,
        ctx: &Context,
        track_path: &str,
    ) -> Option<&TextureHandle> {
        self.get_or_load_thumb_tier(ctx, track_path, ThumbTier::Row)
    }

    /// Prefetch a tiered thumbnail in the background without touching LRU order if already loaded.
    pub fn prefetch_thumb_tier(&mut self, ctx: &Context, track_path: &str, tier: ThumbTier) {
        let already_loaded = match tier {
            ThumbTier::Row => self.thumb_cache.contains_key(track_path),
            ThumbTier::Card => self.card_cache.contains_key(track_path),
        };
        if already_loaded {
            return;
        }
        self.queue_request(ctx, track_path, tier.as_art_size());
    }

    /// Prefetch a 128px thumbnail in the background without touching LRU order if already loaded.
    pub fn prefetch_thumb(&mut self, ctx: &Context, track_path: &str) {
        self.prefetch_thumb_tier(ctx, track_path, ThumbTier::Row);
    }

    /// Check if texture is already loaded in memory.
    pub fn get(&self, track_path: &str) -> Option<&TextureHandle> {
        self.full_cache
            .get(track_path)
            .or_else(|| self.card_cache.get(track_path))
            .or_else(|| self.artist_profile_cache.get(track_path))
            .or_else(|| self.thumb_cache.get(track_path))
    }

    /// Retrieve or request a verified artist profile portrait (never falls back to album/track cover art).
    pub fn get_or_load_artist_profile(
        &mut self,
        ctx: &Context,
        artist_name: &str,
    ) -> Option<&TextureHandle> {
        let key = artist_profile_key(artist_name);
        if key == ARTIST_PROFILE_KEY_PREFIX
            || key == format!("{ARTIST_PROFILE_KEY_PREFIX}unknown artist")
        {
            return None;
        }
        self.get_or_load_sized(ctx, &key, ArtSize::ArtistProfile)
    }

    /// Prefetch a verified artist profile portrait in the background.
    pub fn prefetch_artist_profile(&mut self, ctx: &Context, artist_name: &str) {
        let key = artist_profile_key(artist_name);
        if key == ARTIST_PROFILE_KEY_PREFIX
            || key == format!("{ARTIST_PROFILE_KEY_PREFIX}unknown artist")
        {
            return;
        }
        if self.artist_profile_cache.contains_key(&key) {
            return;
        }
        self.queue_request(ctx, &key, ArtSize::ArtistProfile);
    }

    pub fn artist_avatar_state(&self, artist_name: &str) -> ArtistAvatarState {
        let key = artist_profile_key(artist_name);
        if self.artist_profile_cache.contains_key(&key) {
            return ArtistAvatarState::Ready;
        }
        let art_key = ArtKey {
            path: key,
            size: ArtSize::ArtistProfile,
        };
        if self.missing.contains_key(&art_key) {
            ArtistAvatarState::Missing
        } else {
            ArtistAvatarState::Loading
        }
    }

    /// Returns the cached adaptive cover-art accent for `track_path` if a chromatic
    /// cover has finished decoding on the background worker thread.
    pub fn adaptive_accent(&self, track_path: &str) -> Option<egui::Color32> {
        self.accent_cache.get(track_path).copied()
    }

    /// Clear cached missing markers so a manual library rescan can discover newly added art.
    pub fn clear_missing(&mut self) {
        self.missing.clear();
    }

    /// Invalidate in-memory textures and on-disk artwork caches for a single modified track/image path.
    pub fn invalidate_path(&mut self, track_path: &str) {
        let next_gen = self.current_generation(track_path).wrapping_add(1);
        self.path_generations
            .insert(track_path.to_string(), next_gen);
        self.thumb_cache.remove(track_path);
        self.card_cache.remove(track_path);
        self.artist_profile_cache.remove(track_path);
        self.full_cache.remove(track_path);
        self.accent_cache.remove(track_path);

        for size in [
            ArtSize::Thumb,
            ArtSize::Card,
            ArtSize::Full,
            ArtSize::ArtistProfile,
        ] {
            let key = ArtKey {
                path: track_path.to_string(),
                size,
            };
            self.in_flight.remove(&key);
            self.missing.remove(&key);
        }

        let (lock, _) = &*self.worker_state;
        if let Ok(mut shared) = lock.lock() {
            shared.queue.remove_path(track_path);
        }

        let fp = Self::current_fingerprint(track_path);
        for tier in [ThumbTier::Row, ThumbTier::Card] {
            if self.cache_dir.join(tier.cache_subdir()).is_dir() {
                let fp_thumb = thumb_tier_cache_path(&self.cache_dir, track_path, fp, tier);
                let _ = std::fs::remove_file(fp_thumb);
                let zero_fp = thumb_tier_cache_path(&self.cache_dir, track_path, 0, tier);
                let _ = std::fs::remove_file(zero_fp);
            }
        }

        if self.allow_legacy_raw_cache && !is_remote_or_stream_key(track_path) {
            let raw_path = crate::library::scanner::art_cache_path(Path::new(track_path));
            let _ = std::fs::remove_file(raw_path);
        }
    }

    /// Clear all cached textures, pending markers, and queued background work.
    pub fn clear(&mut self) {
        self.clear_generation = self.clear_generation.wrapping_add(1);
        self.path_generations.clear();
        self.thumb_cache.clear();
        self.card_cache.clear();
        self.artist_profile_cache.clear();
        self.full_cache.clear();
        self.accent_cache.clear();
        self.in_flight.clear();
        self.missing.clear();
        let (lock, _) = &*self.worker_state;
        if let Ok(mut shared) = lock.lock() {
            shared.queue.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn make_solid_png(r: u8, g: u8, b: u8, dim: u32) -> Vec<u8> {
        use image::{ImageBuffer, Rgba};
        let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(dim, dim);
        for pixel in img.pixels_mut() {
            *pixel = Rgba([r, g, b, 255]);
        }
        let mut buffer = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buffer, image::ImageFormat::Png)
            .expect("Failed to encode png");
        buffer.into_inner()
    }

    fn poll_until_ready(mgr: &mut AlbumArtManager, ctx: &egui::Context, path: &str) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if mgr.get_or_load_thumb(ctx, path).is_some() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn test_art_manager_initialization() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let mut mgr = AlbumArtManager::with_cache_dir(dir.path().to_path_buf());
        assert!(mgr.thumb_cache.textures.is_empty());
        assert!(mgr.full_cache.textures.is_empty());
        assert!(mgr.missing.is_empty());

        let key = ArtKey {
            path: "dummy_path".to_string(),
            size: ArtSize::Thumb,
        };
        mgr.missing.insert(key.clone(), 0);
        assert!(mgr.missing.contains_key(&key));
        mgr.clear_missing();
        assert!(mgr.missing.is_empty());
        mgr.missing.insert(key, 0);
        mgr.clear();
        assert!(mgr.missing.is_empty());
    }

    #[test]
    fn test_art_manager_async_request() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let mut mgr = AlbumArtManager::with_cache_dir(dir.path().to_path_buf());
        let ctx = egui::Context::default();
        let res = mgr.get_or_load(&ctx, "non_existent_file.flac");
        assert!(res.is_none());
        let key = ArtKey {
            path: "non_existent_file.flac".to_string(),
            size: ArtSize::Full,
        };
        assert!(mgr.in_flight.contains(&key));
        let res2 = mgr.get_or_load(&ctx, "non_existent_file.flac");
        assert!(res2.is_none());
    }

    #[test]
    fn test_disk_thumb_cache_write_hit_and_mtime_invalidation() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let music_dir = tempfile::TempDir::new().expect("music dir");
        let track_path = music_dir.path().join("song.flac");
        let cover_path = music_dir.path().join("cover.jpg");
        std::fs::write(&track_path, b"audio-v1").unwrap();
        std::fs::write(&cover_path, make_solid_png(220, 40, 40, 256)).unwrap();

        let track_str = track_path.to_string_lossy().to_string();
        let ctx = egui::Context::default();

        // 1. Cold load decodes folder art, downscales <= 128px, and writes disk thumb cache
        let fp1 = file_fingerprint(&track_path);
        let expected_thumb1 = thumb_cache_path(cache_dir.path(), &track_str, fp1);
        {
            let mut mgr = AlbumArtManager::with_cache_dir(cache_dir.path().to_path_buf());
            assert!(poll_until_ready(&mut mgr, &ctx, &track_str));
            let tex = mgr.thumb_cache.get(&track_str).expect("thumb uploaded");
            assert!(tex.size()[0] <= 128 && tex.size()[1] <= 128);
            assert!(expected_thumb1.is_file(), "disk thumb must be persisted");
        }

        // 2. Delete original cover.jpg and create fresh manager -> must still hit disk thumb cache
        std::fs::remove_file(&cover_path).unwrap();
        {
            let mut mgr2 = AlbumArtManager::with_cache_dir(cache_dir.path().to_path_buf());
            assert!(poll_until_ready(&mut mgr2, &ctx, &track_str));
        }

        // 3. Change track file size/mtime + add green cover -> invalidates old cache key & writes new thumb
        std::fs::write(&track_path, b"audio-v2-longer-content").unwrap();
        std::fs::write(&cover_path, make_solid_png(40, 220, 40, 256)).unwrap();
        let fp2 = file_fingerprint(&track_path);
        assert_ne!(fp1, fp2);
        let expected_thumb2 = thumb_cache_path(cache_dir.path(), &track_str, fp2);
        let mut mgr3 = AlbumArtManager::with_cache_dir(cache_dir.path().to_path_buf());
        assert!(poll_until_ready(&mut mgr3, &ctx, &track_str));
        assert!(expected_thumb2.is_file(), "new fingerprint thumb must be written");
    }

    #[test]
    fn test_corrupt_and_missing_art_clears_in_flight_to_missing() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let music_dir = tempfile::TempDir::new().expect("music dir");
        let corrupt_track = music_dir.path().join("corrupt.flac");
        let cover_path = music_dir.path().join("cover.jpg");
        std::fs::write(&corrupt_track, b"audio-bytes").unwrap();
        std::fs::write(&cover_path, b"not_a_valid_image_at_all").unwrap();

        let corrupt_str = corrupt_track.to_string_lossy().to_string();
        let missing_str = music_dir.path().join("no_art.flac").to_string_lossy().to_string();

        let ctx = egui::Context::default();
        let mut mgr = AlbumArtManager::with_cache_dir(cache_dir.path().to_path_buf());
        assert!(mgr.get_or_load_thumb(&ctx, &corrupt_str).is_none());
        assert!(mgr.get_or_load_thumb(&ctx, &missing_str).is_none());

        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) && !mgr.in_flight.is_empty() {
            mgr.update(&ctx);
            thread::sleep(Duration::from_millis(10));
        }

        assert!(mgr.in_flight.is_empty(), "in_flight must drain completely");
        let corrupt_key = ArtKey {
            path: corrupt_str,
            size: ArtSize::Thumb,
        };
        let missing_key = ArtKey {
            path: missing_str,
            size: ArtSize::Thumb,
        };
        assert!(mgr.missing.contains_key(&corrupt_key));
        assert!(mgr.missing.contains_key(&missing_key));
    }

    #[test]
    fn test_lifo_priority_queue_orders_newest_first_and_bumps_re_requests() {
        let mut q = LifoArtQueue::new(6);
        let make_req = |i: usize| ArtRequest {
            key: ArtKey {
                path: format!("track_{i}.flac"),
                size: ArtSize::Thumb,
            },
            fingerprint: i as u64,
            generation: 0,
        };

        // Push stale 0..4, then newer 10..12 (exceeds cap 6 -> drops 0)
        for i in 0..4 {
            assert!(q.push(make_req(i)).is_none());
        }
        assert!(q.push(make_req(10)).is_none());
        assert!(q.push(make_req(11)).is_none());
        let evicted = q.push(make_req(12));
        assert_eq!(evicted.as_ref().map(|k| k.path.as_str()), Some("track_0.flac"));

        // Re-requesting track_1 bumps it ahead of 12
        q.bump_if_queued(&make_req(1).key);
        assert_eq!(q.pop().unwrap().key.path, "track_1.flac");
        assert_eq!(q.pop().unwrap().key.path, "track_12.flac");
        assert_eq!(q.pop().unwrap().key.path, "track_11.flac");
        assert_eq!(q.pop().unwrap().key.path, "track_10.flac");
    }

    #[test]
    fn test_synthetic_image_decoding() {
        let png_bytes = make_solid_png(180, 140, 255, 4);

        let decoded = image::load_from_memory(&png_bytes).expect("Failed to decode png");
        assert_eq!(decoded.width(), 4);
        assert_eq!(decoded.height(), 4);

        let color_img = decode_image_bytes(&png_bytes).expect("Failed to decode_image_bytes");
        assert_eq!(color_img.width(), 4);
        assert_eq!(color_img.height(), 4);
    }

    #[test]
    fn test_parse_spotify_track_id() {
        assert_eq!(
            parse_spotify_track_id("stream:spotify:4cOdK2wGLETKBW3PvgPWqT"),
            Some(("track", "4cOdK2wGLETKBW3PvgPWqT"))
        );
        assert_eq!(
            parse_spotify_track_id("stream:spotify:track:4cOdK2wGLETKBW3PvgPWqT"),
            Some(("track", "4cOdK2wGLETKBW3PvgPWqT"))
        );
        assert_eq!(
            parse_spotify_track_id("spotify:track:4cOdK2wGLETKBW3PvgPWqT"),
            Some(("track", "4cOdK2wGLETKBW3PvgPWqT"))
        );
        assert_eq!(
            parse_spotify_track_id("spotify:album:1A2B3C4D5E"),
            Some(("album", "1A2B3C4D5E"))
        );
        assert_eq!(
            parse_spotify_track_id("stream:spotify:playlist:1A2B3C4D5E"),
            Some(("playlist", "1A2B3C4D5E"))
        );
        assert_eq!(
            parse_spotify_track_id("stream:spotify:4cOdK2wGLETKBW3PvgPWqT?si=abc123xyz"),
            Some(("track", "4cOdK2wGLETKBW3PvgPWqT"))
        );
        assert_eq!(parse_spotify_track_id("stream:youtube:dQw4w9WgXcQ"), None);
        assert_eq!(parse_spotify_track_id("C:\\music\\song.flac"), None);
    }

    #[test]
    fn test_stream_art_cache_spotify() {
        let cache_dir = stream_art_cache_dir();
        assert!(cache_dir.exists());
        let test_id = "test_track_dummy_id_123";
        let cache_file = cache_dir.join(format!("spotify_{test_id}.img"));
        let _ = std::fs::write(&cache_file, b"test_image_bytes");
        let result = resolve_spotify_artwork(&format!("stream:spotify:{test_id}"));
        assert_eq!(result, Some(b"test_image_bytes".to_vec()));
        let _ = std::fs::remove_file(&cache_file);
    }

    #[test]
    fn test_card_thumb_tier_caches_384_distinct_from_row() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let music_dir = tempfile::TempDir::new().expect("music dir");
        let track_path = music_dir.path().join("album_track.flac");
        let cover_path = music_dir.path().join("cover.jpg");
        std::fs::write(&track_path, b"audio-hi-res-art").unwrap();
        std::fs::write(&cover_path, make_solid_png(120, 80, 240, 640)).unwrap();

        let track_str = track_path.to_string_lossy().to_string();
        let fp = file_fingerprint(&track_path);
        let row_path = thumb_tier_cache_path(cache_dir.path(), &track_str, fp, ThumbTier::Row);
        let card_path = thumb_tier_cache_path(cache_dir.path(), &track_str, fp, ThumbTier::Card);
        assert_ne!(row_path, card_path);

        let ctx = egui::Context::default();
        let mut mgr = AlbumArtManager::with_cache_dir(cache_dir.path().to_path_buf());
        let start = Instant::now();
        let mut row_ready = false;
        let mut card_ready = false;
        while start.elapsed() < Duration::from_secs(4) && !(row_ready && card_ready) {
            row_ready |= mgr
                .get_or_load_thumb_tier(&ctx, &track_str, ThumbTier::Row)
                .is_some();
            card_ready |= mgr
                .get_or_load_thumb_tier(&ctx, &track_str, ThumbTier::Card)
                .is_some();
            thread::sleep(Duration::from_millis(10));
        }

        assert!(row_ready, "row thumb should load");
        assert!(card_ready, "card thumb should load");
        let row_tex = mgr.thumb_cache.get(&track_str).expect("row texture cached");
        let card_tex = mgr.card_cache.get(&track_str).expect("card texture cached");
        assert_eq!(row_tex.size(), [128, 128]);
        assert_eq!(card_tex.size(), [384, 384]);
        assert!(row_path.is_file());
        assert!(card_path.is_file());

        // Invalidate deletes both row and card cached thumbnails cleanly
        mgr.invalidate_path(&track_str);
        assert!(!row_path.is_file());
        assert!(!card_path.is_file());
    }

    #[test]
    fn test_invalidate_path_purges_queue_and_bumps_generation() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let mut mgr = AlbumArtManager::with_cache_dir(dir.path().to_path_buf());
        let path = "C:/music/edited_track.flac";
        let g0 = mgr.current_generation(path);

        {
            let (lock, _) = &*mgr.worker_state;
            let mut shared = lock.lock().unwrap();
            shared.queue.push(ArtRequest {
                key: ArtKey {
                    path: path.to_string(),
                    size: ArtSize::Thumb,
                },
                fingerprint: 1,
                generation: g0,
            });
            assert_eq!(shared.queue.items.len(), 1);
        }

        mgr.invalidate_path(path);
        assert!(mgr.current_generation(path) > g0);
        {
            let (lock, _) = &*mgr.worker_state;
            let shared = lock.lock().unwrap();
            assert!(shared.queue.items.is_empty());
        }
    }

    #[test]
    fn test_artist_profile_cache_hit_and_negative_miss_marker() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let cached_path = artist_profile_cache_path(dir.path(), "Yorushika");
        std::fs::create_dir_all(cached_path.parent().unwrap()).unwrap();
        std::fs::write(&cached_path, make_solid_png(180, 120, 250, 200)).unwrap();

        let miss_path = artist_profile_miss_path(dir.path(), "UnknownIndieArtist");
        std::fs::write(&miss_path, b"miss").unwrap();
        assert!(is_fresh_miss_marker(&miss_path));

        let ctx = egui::Context::default();
        let mut mgr = AlbumArtManager::with_cache_dir(dir.path().to_path_buf());

        // Cached artist profile photo loads asynchronously from artist_profiles cache
        let start = Instant::now();
        let mut ready = false;
        while start.elapsed() < Duration::from_secs(3) {
            if mgr.get_or_load_artist_profile(&ctx, "  yorushika ").is_some() {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(ready, "cached artist profile must load via case-insensitive key");
        assert_eq!(mgr.artist_avatar_state("Yorushika"), ArtistAvatarState::Ready);

        // Artist with negative cache marker (or offline miss) settles cleanly to Missing
        assert!(mgr.get_or_load_artist_profile(&ctx, "UnknownIndieArtist").is_none());
        let wait_miss = Instant::now();
        while wait_miss.elapsed() < Duration::from_secs(3)
            && mgr.artist_avatar_state("UnknownIndieArtist") != ArtistAvatarState::Missing
        {
            mgr.update(&ctx);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            mgr.artist_avatar_state("UnknownIndieArtist"),
            ArtistAvatarState::Missing
        );
    }
}
