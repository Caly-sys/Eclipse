use crate::library::scanner::{extract_artwork_from_file, get_or_extract_cover_art, load_cached_album_art};
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

const THUMB_MAX_DIM: u32 = 128;
const FULL_MAX_DIM: u32 = 512;
const MAX_THUMB_CACHE_SIZE: usize = 400;
const MAX_FULL_CACHE_SIZE: usize = 48;
const MAX_UPLOADS_PER_FRAME: usize = 8;
const WORKER_COUNT: usize = 3;
const MAX_QUEUE_LEN: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtSize {
    Thumb,
    Full,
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
}

struct ArtResult {
    key: ArtKey,
    fingerprint: u64,
    image: Option<ColorImage>,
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

fn resize_for_display(dyn_img: image::DynamicImage, max_dim: u32) -> image::DynamicImage {
    if dyn_img.width() > max_dim || dyn_img.height() > max_dim {
        dyn_img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
    } else {
        dyn_img
    }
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
    key_path.starts_with("stream:")
        || key_path.starts_with("spotify:")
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

pub fn thumb_cache_path(cache_dir: &Path, key_path: &str, fingerprint: u64) -> PathBuf {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    normalize_key_for_hash(key_path).hash(&mut hasher);
    fingerprint.hash(&mut hasher);
    let hash = hasher.finish();
    cache_dir
        .join("thumbs")
        .join(format!("{:016x}_{}.jpg", hash, fingerprint))
}

fn write_thumb_cache(thumb_path: &Path, resized: &image::DynamicImage) {
    if let Some(parent) = thumb_path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let rgb = resized.to_rgb8();
    let mut buf = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 86);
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
            ArtSize::Thumb => extract_artwork_from_file(path).or_else(|| {
                if allow_legacy_raw_cache {
                    load_cached_album_art(path)
                } else {
                    None
                }
            }),
            ArtSize::Full => {
                if allow_legacy_raw_cache {
                    get_or_extract_cover_art(path)
                } else {
                    extract_artwork_from_file(path)
                }
            }
        }
    }
}

fn decode_art_request(
    req: &ArtRequest,
    cache_dir: &Path,
    allow_legacy_raw_cache: bool,
) -> Option<ColorImage> {
    let track_path = &req.key.path;
    match req.key.size {
        ArtSize::Thumb => {
            let thumb_path = thumb_cache_path(cache_dir, track_path, req.fingerprint);
            if thumb_path.is_file() {
                if let Ok(bytes) = std::fs::read(&thumb_path) {
                    if let Some(img) = decode_image_bytes_resized(&bytes, THUMB_MAX_DIM) {
                        return Some(img);
                    }
                }
                let _ = std::fs::remove_file(&thumb_path);
            }
            let raw = resolve_raw_art_bytes(track_path, ArtSize::Thumb, allow_legacy_raw_cache)?;
            let dyn_img = image::load_from_memory(&raw).ok()?;
            let resized = resize_for_display(dyn_img, THUMB_MAX_DIM);
            write_thumb_cache(&thumb_path, &resized);
            let rgba = resized.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
        }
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
    img_resp.into_reader().read_to_end(&mut bytes).ok()?;

    if !bytes.is_empty() {
        let _ = std::fs::write(&cache_file, &bytes);
        Some(bytes)
    } else {
        None
    }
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
    resp.into_reader().read_to_end(&mut bytes).ok()?;

    if !bytes.is_empty() {
        let _ = std::fs::write(&cache_file, &bytes);
        Some(bytes)
    } else {
        None
    }
}

pub struct AlbumArtManager {
    thumb_cache: LruTextureCache,
    full_cache: LruTextureCache,
    in_flight: HashSet<ArtKey>,
    missing: HashMap<ArtKey, u64>,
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
        Self::spawn_with_cache(crate::library::scanner::art_cache_dir(), true)
    }

    pub fn with_cache_dir(cache_dir: PathBuf) -> Self {
        Self::spawn_with_cache(cache_dir, false)
    }

    fn spawn_with_cache(cache_dir: PathBuf, allow_legacy_raw_cache: bool) -> Self {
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

                        let image = decode_art_request(&req, &dir, allow_legacy_raw_cache);
                        let _ = tx.send(ArtResult {
                            key: req.key,
                            fingerprint: req.fingerprint,
                            image,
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
            full_cache: LruTextureCache::new(MAX_FULL_CACHE_SIZE),
            in_flight: HashSet::new(),
            missing: HashMap::new(),
            cache_dir,
            allow_legacy_raw_cache,
            worker_state,
            workers,
            res_rx,
        }
    }

    /// Process completed decodings from background workers in bounded GPU-upload batches.
    pub fn update(&mut self, ctx: &Context) {
        {
            let (lock, _) = &*self.worker_state;
            if let Ok(mut shared) = lock.lock() {
                if shared.repaint_ctx.is_none() {
                    shared.repaint_ctx = Some(ctx.clone());
                }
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
            self.in_flight.remove(&res.key);
            if let Some(color_image) = res.image {
                self.missing.remove(&res.key);
                let prefix = match res.key.size {
                    ArtSize::Thumb => "thumb",
                    ArtSize::Full => "cover",
                };
                let name = format!("{}_{}", prefix, res.key.path);
                let texture = ctx.load_texture(name, color_image, TextureOptions::LINEAR);
                match res.key.size {
                    ArtSize::Thumb => self.thumb_cache.insert(res.key.path, texture),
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
        let fingerprint = Self::current_fingerprint(track_path);
        if let Some(&prev_fp) = self.missing.get(&key) {
            if prev_fp == fingerprint {
                return;
            }
            self.missing.remove(&key);
        }

        let (lock, cv) = &*self.worker_state;
        let mut wake = false;
        if let Ok(mut shared) = lock.lock() {
            if shared.repaint_ctx.is_none() {
                shared.repaint_ctx = Some(ctx.clone());
            }
            if self.in_flight.contains(&key) {
                shared.queue.bump_if_queued(&key);
            } else {
                self.in_flight.insert(key.clone());
                if let Some(evicted) = shared.queue.push(ArtRequest { key, fingerprint }) {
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
            ArtSize::Full => self.full_cache.contains_key(track_path),
        };
        if hit {
            return match size {
                ArtSize::Thumb => self.thumb_cache.get_and_touch(track_path),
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

    /// Retrieve or request a fast 128px thumbnail texture for lists, grids, and track rows.
    pub fn get_or_load_thumb(
        &mut self,
        ctx: &Context,
        track_path: &str,
    ) -> Option<&TextureHandle> {
        self.get_or_load_sized(ctx, track_path, ArtSize::Thumb)
    }

    /// Prefetch a 128px thumbnail in the background without touching LRU order if already loaded.
    pub fn prefetch_thumb(&mut self, ctx: &Context, track_path: &str) {
        if self.thumb_cache.contains_key(track_path) {
            return;
        }
        self.queue_request(ctx, track_path, ArtSize::Thumb);
    }

    /// Check if texture is already loaded in memory.
    pub fn get(&self, track_path: &str) -> Option<&TextureHandle> {
        self.full_cache
            .get(track_path)
            .or_else(|| self.thumb_cache.get(track_path))
    }

    /// Clear cached missing markers so a manual library rescan can discover newly added art.
    pub fn clear_missing(&mut self) {
        self.missing.clear();
    }

    /// Invalidate in-memory textures and on-disk artwork caches for a single modified track/image path.
    pub fn invalidate_path(&mut self, track_path: &str) {
        self.thumb_cache.remove(track_path);
        self.full_cache.remove(track_path);

        for size in [ArtSize::Thumb, ArtSize::Full] {
            let key = ArtKey {
                path: track_path.to_string(),
                size,
            };
            self.in_flight.remove(&key);
            self.missing.remove(&key);
        }

        let thumbs_dir = self.cache_dir.join("thumbs");
        if thumbs_dir.is_dir() {
            let fp = Self::current_fingerprint(track_path);
            let fp_thumb = thumb_cache_path(&self.cache_dir, track_path, fp);
            let _ = std::fs::remove_file(fp_thumb);
            let zero_fp = thumb_cache_path(&self.cache_dir, track_path, 0);
            let _ = std::fs::remove_file(zero_fp);
        }

        if self.allow_legacy_raw_cache && !is_remote_or_stream_key(track_path) {
            let raw_path = crate::library::scanner::art_cache_path(Path::new(track_path));
            let _ = std::fs::remove_file(raw_path);
        }
    }

    /// Clear all cached textures, pending markers, and queued background work.
    pub fn clear(&mut self) {
        self.thumb_cache.clear();
        self.full_cache.clear();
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
}
