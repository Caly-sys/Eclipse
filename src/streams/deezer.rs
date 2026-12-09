use crate::streams::provider::StreamTrack;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEEZER_API_BASE: &str = "https://api.deezer.com";
pub const CHART_CACHE_TTL_SECS: u64 = 1200; // 20 minutes
pub const DETAIL_CACHE_TTL_SECS: u64 = 300; // 5 minutes
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(5);
const RATE_LIMIT_MAX_REQUESTS: usize = 40;
const SEARCH_LIMIT: usize = 25;
pub const CHART_TRACK_LIMIT: usize = 20;
const MAX_CACHE_ENTRIES: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenreItem {
    pub id: u64,
    pub name: String,
    pub picture_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeezerAlbumSummary {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub cover_url: Option<String>,
    pub track_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeezerArtistSummary {
    pub id: u64,
    pub name: String,
    pub picture_url: Option<String>,
    pub nb_fan: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeezerPlaylist {
    pub id: u64,
    pub title: String,
    pub nb_tracks: usize,
    pub picture_url: Option<String>,
    pub creator_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeezerPlaylistDetail {
    pub playlist: DeezerPlaylist,
    pub tracks: Vec<StreamTrack>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartBundle {
    pub genre_id: u64,
    pub tracks: Vec<StreamTrack>,
    pub albums: Vec<DeezerAlbumSummary>,
    pub artists: Vec<DeezerArtistSummary>,
    #[serde(default)]
    pub playlists: Vec<DeezerPlaylist>,
    #[serde(default)]
    pub new_releases: Vec<DeezerAlbumSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeezerAlbumDetail {
    pub album: DeezerAlbumSummary,
    pub tracks: Vec<StreamTrack>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeezerArtistDetail {
    pub artist: DeezerArtistSummary,
    pub top_tracks: Vec<StreamTrack>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeezerSearchBundle {
    pub query: String,
    pub tracks: Vec<StreamTrack>,
    pub albums: Vec<DeezerAlbumSummary>,
    pub artists: Vec<DeezerArtistSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeezerError {
    QuotaExceeded(String),
    Network(String),
    Parse(String),
    Api { code: i64, message: String },
}

impl fmt::Display for DeezerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeezerError::QuotaExceeded(msg) => write!(f, "Deezer quota exceeded: {msg}"),
            DeezerError::Network(msg) => write!(f, "Deezer network error: {msg}"),
            DeezerError::Parse(msg) => write!(f, "Deezer parse error: {msg}"),
            DeezerError::Api { code, message } => {
                write!(f, "Deezer API error ({code}): {message}")
            }
        }
    }
}

impl std::error::Error for DeezerError {}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn pick_non_empty(candidates: &[Option<&str>]) -> Option<String> {
    candidates
        .iter()
        .flatten()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Deserialize)]
struct RawErrorEnvelope {
    error: Option<RawApiError>,
}

#[derive(Debug, Deserialize)]
struct RawApiError {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    code: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    message: String,
    #[serde(default, rename = "type", deserialize_with = "deserialize_null_default")]
    error_type: String,
}

#[derive(Debug, Deserialize)]
struct RawList<T> {
    #[serde(
        default,
        bound(deserialize = "T: Deserialize<'de>"),
        deserialize_with = "deserialize_null_default"
    )]
    data: Vec<Option<T>>,
}

impl<T> Default for RawList<T> {
    fn default() -> Self {
        Self { data: Vec::new() }
    }
}

#[derive(Debug, Default, Deserialize)]
struct RawGenre {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    id: u64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    picture_medium: Option<String>,
    #[serde(default)]
    picture_big: Option<String>,
    #[serde(default)]
    picture_xl: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawArtist {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    id: u64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    picture_medium: Option<String>,
    #[serde(default)]
    picture_big: Option<String>,
    #[serde(default)]
    picture_xl: Option<String>,
    #[serde(default)]
    nb_fan: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct RawAlbum {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    id: u64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    title: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    cover_medium: Option<String>,
    #[serde(default)]
    cover_big: Option<String>,
    #[serde(default)]
    cover_xl: Option<String>,
    #[serde(default)]
    nb_tracks: Option<usize>,
    #[serde(default)]
    artist: Option<RawArtist>,
    #[serde(default)]
    tracks: Option<RawList<RawTrack>>,
}

#[derive(Debug, Default, Deserialize)]
struct RawTrack {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    id: u64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    title: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    title_short: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    duration: u64,
    #[serde(default)]
    artist: Option<RawArtist>,
    #[serde(default)]
    album: Option<RawAlbum>,
}

#[derive(Debug, Default, Deserialize)]
struct RawPlaylistCreator {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct RawPlaylist {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    id: u64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    title: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    nb_tracks: usize,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    picture_medium: Option<String>,
    #[serde(default)]
    picture_big: Option<String>,
    #[serde(default)]
    picture_xl: Option<String>,
    #[serde(default)]
    user: Option<RawPlaylistCreator>,
    #[serde(default)]
    creator: Option<RawPlaylistCreator>,
    #[serde(default)]
    tracks: Option<RawList<RawTrack>>,
}

#[derive(Debug, Default, Deserialize)]
struct RawChartResponse {
    #[serde(default)]
    tracks: Option<RawList<RawTrack>>,
    #[serde(default)]
    albums: Option<RawList<RawAlbum>>,
    #[serde(default)]
    artists: Option<RawList<RawArtist>>,
    #[serde(default)]
    playlists: Option<RawList<RawPlaylist>>,
}

fn map_api_error(err: RawApiError) -> DeezerError {
    let message = if !err.message.trim().is_empty() {
        err.message.trim().to_string()
    } else if !err.error_type.trim().is_empty() {
        err.error_type.trim().to_string()
    } else {
        "Deezer API error".to_string()
    };

    if err.code == 4 {
        DeezerError::QuotaExceeded(message)
    } else {
        DeezerError::Api {
            code: err.code,
            message,
        }
    }
}

fn check_api_error(json: &str) -> Option<DeezerError> {
    serde_json::from_str::<RawErrorEnvelope>(json)
        .ok()
        .and_then(|env| env.error)
        .map(map_api_error)
}

fn parse_deezer_payload<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, DeezerError> {
    if let Some(api_err) = check_api_error(json) {
        return Err(api_err);
    }
    serde_json::from_str::<T>(json).map_err(|e| DeezerError::Parse(e.to_string()))
}

fn normalize_track(
    raw: RawTrack,
    fallback_artist: Option<&str>,
    fallback_album: Option<&str>,
    fallback_art: Option<&str>,
) -> Option<StreamTrack> {
    let title = if !raw.title.trim().is_empty() {
        raw.title.trim().to_string()
    } else {
        raw.title_short.trim().to_string()
    };
    if raw.id == 0 && title.is_empty() {
        return None;
    }

    let artist = raw
        .artist
        .as_ref()
        .map(|a| a.name.trim())
        .filter(|s| !s.is_empty())
        .or(fallback_artist.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or_default()
        .to_string();

    let album_title = raw
        .album
        .as_ref()
        .map(|al| al.title.trim())
        .filter(|s| !s.is_empty())
        .or(fallback_album.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or_default()
        .to_string();

    let art_url = raw
        .album
        .as_ref()
        .and_then(|al| {
            pick_non_empty(&[
                al.cover_xl.as_deref(),
                al.cover_big.as_deref(),
                al.cover_medium.as_deref(),
            ])
        })
        .or_else(|| fallback_art.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string));

    let id_str = format!("deezer:{}", raw.id);
    Some(StreamTrack::new(
        id_str.clone(),
        title,
        artist,
        album_title,
        raw.duration as f64,
        art_url,
        id_str,
        "deezer",
    ))
}

fn normalize_album(raw: RawAlbum) -> Option<DeezerAlbumSummary> {
    let title = raw.title.trim().to_string();
    if raw.id == 0 && title.is_empty() {
        return None;
    }
    let artist = raw
        .artist
        .as_ref()
        .map(|a| a.name.trim().to_string())
        .unwrap_or_default();
    let cover_url = pick_non_empty(&[
        raw.cover_xl.as_deref(),
        raw.cover_big.as_deref(),
        raw.cover_medium.as_deref(),
        raw.cover.as_deref(),
    ]);
    Some(DeezerAlbumSummary {
        id: raw.id,
        title,
        artist,
        cover_url,
        track_count: raw.nb_tracks,
    })
}

fn normalize_artist(raw: RawArtist) -> Option<DeezerArtistSummary> {
    let name = raw.name.trim().to_string();
    if raw.id == 0 && name.is_empty() {
        return None;
    }
    let picture_url = pick_non_empty(&[
        raw.picture_xl.as_deref(),
        raw.picture_big.as_deref(),
        raw.picture_medium.as_deref(),
        raw.picture.as_deref(),
    ]);
    Some(DeezerArtistSummary {
        id: raw.id,
        name,
        picture_url,
        nb_fan: raw.nb_fan,
    })
}

fn normalize_playlist(raw: RawPlaylist) -> Option<DeezerPlaylist> {
    let title = raw.title.trim().to_string();
    if raw.id == 0 && title.is_empty() {
        return None;
    }
    let picture_url = pick_non_empty(&[
        raw.picture_big.as_deref(),
        raw.picture_xl.as_deref(),
        raw.picture_medium.as_deref(),
        raw.picture.as_deref(),
    ]);
    let creator_name = raw
        .user
        .as_ref()
        .or(raw.creator.as_ref())
        .map(|c| c.name.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(DeezerPlaylist {
        id: raw.id,
        title,
        nb_tracks: raw.nb_tracks,
        picture_url,
        creator_name,
    })
}

fn normalize_track_list(list: Option<RawList<RawTrack>>) -> Vec<StreamTrack> {
    list.unwrap_or_default()
        .data
        .into_iter()
        .flatten()
        .filter_map(|t| normalize_track(t, None, None, None))
        .collect()
}

fn normalize_album_list(list: RawList<RawAlbum>) -> Vec<DeezerAlbumSummary> {
    list.data
        .into_iter()
        .flatten()
        .filter_map(normalize_album)
        .collect()
}

fn normalize_playlist_list(list: RawList<RawPlaylist>) -> Vec<DeezerPlaylist> {
    list.data
        .into_iter()
        .flatten()
        .filter_map(normalize_playlist)
        .collect()
}

pub fn parse_chart_json(json: &str) -> Result<ChartBundle, DeezerError> {
    let raw: RawChartResponse = parse_deezer_payload(json)?;
    let tracks = normalize_track_list(raw.tracks);
    let albums = normalize_album_list(raw.albums.unwrap_or_default());
    let artists = raw
        .artists
        .unwrap_or_default()
        .data
        .into_iter()
        .flatten()
        .filter_map(normalize_artist)
        .collect();
    let playlists = normalize_playlist_list(raw.playlists.unwrap_or_default());
    Ok(ChartBundle {
        genre_id: 0,
        tracks,
        albums,
        artists,
        playlists,
        new_releases: Vec::new(),
    })
}

pub fn parse_chart_playlists_json(json: &str) -> Result<Vec<DeezerPlaylist>, DeezerError> {
    let raw: RawList<RawPlaylist> = parse_deezer_payload(json)?;
    Ok(normalize_playlist_list(raw))
}

pub fn parse_editorial_releases_json(
    json: &str,
) -> Result<Vec<DeezerAlbumSummary>, DeezerError> {
    let raw: RawList<RawAlbum> = parse_deezer_payload(json)?;
    Ok(normalize_album_list(raw))
}

pub fn parse_playlist_tracks_json(json: &str) -> Result<Vec<StreamTrack>, DeezerError> {
    let raw: RawList<RawTrack> = parse_deezer_payload(json)?;
    Ok(normalize_track_list(Some(raw)))
}

pub fn parse_playlist_detail_json(json: &str) -> Result<DeezerPlaylistDetail, DeezerError> {
    let mut raw: RawPlaylist = parse_deezer_payload(json)?;
    let raw_tracks = raw.tracks.take();
    let mut playlist = normalize_playlist(raw).ok_or_else(|| {
        DeezerError::Parse("Playlist payload missing both id and title".to_string())
    })?;
    let tracks = normalize_track_list(raw_tracks);
    if playlist.nb_tracks == 0 && !tracks.is_empty() {
        playlist.nb_tracks = tracks.len();
    }
    Ok(DeezerPlaylistDetail { playlist, tracks })
}

pub fn parse_genres_json(json: &str) -> Result<Vec<GenreItem>, DeezerError> {
    let raw: RawList<RawGenre> = parse_deezer_payload(json)?;
    Ok(raw
        .data
        .into_iter()
        .flatten()
        .filter_map(|g| {
            let name = g.name.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let picture_url = pick_non_empty(&[
                g.picture_xl.as_deref(),
                g.picture_big.as_deref(),
                g.picture_medium.as_deref(),
                g.picture.as_deref(),
            ]);
            Some(GenreItem {
                id: g.id,
                name,
                picture_url,
            })
        })
        .collect())
}

pub fn parse_genre_tracks_json(json: &str) -> Result<Vec<StreamTrack>, DeezerError> {
    let raw: RawList<RawTrack> = parse_deezer_payload(json)?;
    Ok(normalize_track_list(Some(raw)))
}

pub fn parse_search_tracks_json(json: &str) -> Result<Vec<StreamTrack>, DeezerError> {
    let raw: RawList<RawTrack> = parse_deezer_payload(json)?;
    Ok(normalize_track_list(Some(raw)))
}

pub fn parse_search_albums_json(json: &str) -> Result<Vec<DeezerAlbumSummary>, DeezerError> {
    let raw: RawList<RawAlbum> = parse_deezer_payload(json)?;
    Ok(normalize_album_list(raw))
}

pub fn parse_search_artists_json(json: &str) -> Result<Vec<DeezerArtistSummary>, DeezerError> {
    let raw: RawList<RawArtist> = parse_deezer_payload(json)?;
    Ok(raw
        .data
        .into_iter()
        .flatten()
        .filter_map(normalize_artist)
        .collect())
}

pub fn parse_album_detail_json(json: &str) -> Result<DeezerAlbumDetail, DeezerError> {
    let mut raw: RawAlbum = parse_deezer_payload(json)?;
    let raw_tracks = raw.tracks.take();

    let mut album = normalize_album(raw).ok_or_else(|| {
        DeezerError::Parse("Album payload missing both id and title".to_string())
    })?;

    let fallback_artist = (!album.artist.is_empty()).then_some(album.artist.as_str());
    let fallback_album = (!album.title.is_empty()).then_some(album.title.as_str());
    let fallback_art = album.cover_url.as_deref();

    let tracks: Vec<StreamTrack> = raw_tracks
        .unwrap_or_default()
        .data
        .into_iter()
        .flatten()
        .filter_map(|t| normalize_track(t, fallback_artist, fallback_album, fallback_art))
        .collect();

    if album.track_count.is_none() && !tracks.is_empty() {
        album.track_count = Some(tracks.len());
    }

    Ok(DeezerAlbumDetail { album, tracks })
}

pub fn parse_artist_top_json(json: &str) -> Result<Vec<StreamTrack>, DeezerError> {
    let raw: RawList<RawTrack> = parse_deezer_payload(json)?;
    Ok(normalize_track_list(Some(raw)))
}

fn parse_artist_summary_json(json: &str) -> Result<DeezerArtistSummary, DeezerError> {
    let raw: RawArtist = parse_deezer_payload(json)?;
    normalize_artist(raw)
        .ok_or_else(|| DeezerError::Parse("Artist payload missing both id and name".to_string()))
}

#[derive(Debug, Clone)]
struct CacheEntry {
    body: String,
    expires_at: Instant,
}

#[derive(Debug, Default)]
struct TtlCache {
    entries: HashMap<String, CacheEntry>,
}

impl TtlCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    fn get_at(&mut self, key: &str, now: Instant) -> Option<String> {
        if let Some(entry) = self.entries.get(key) {
            if now < entry.expires_at {
                return Some(entry.body.clone());
            }
        }
        self.entries.remove(key);
        None
    }

    fn insert_at(&mut self, key: String, body: String, ttl: Duration, now: Instant) {
        if self.entries.len() >= MAX_CACHE_ENTRIES {
            self.entries.retain(|_, v| now < v.expires_at);
            if self.entries.len() >= MAX_CACHE_ENTRIES {
                if let Some(earliest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.expires_at)
                    .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&earliest_key);
                }
            }
        }
        self.entries.insert(
            key,
            CacheEntry {
                body,
                expires_at: now + ttl,
            },
        );
    }
}

#[derive(Debug)]
struct RollingRateLimiter {
    window: Duration,
    max_requests: usize,
    timestamps: VecDeque<Instant>,
}

impl RollingRateLimiter {
    fn new(window: Duration, max_requests: usize) -> Self {
        Self {
            window,
            max_requests,
            timestamps: VecDeque::with_capacity(max_requests),
        }
    }

    fn try_acquire_at(&mut self, now: Instant) -> Result<(), Duration> {
        while let Some(&front) = self.timestamps.front() {
            if now.saturating_duration_since(front) >= self.window {
                self.timestamps.pop_front();
            } else {
                break;
            }
        }
        if self.timestamps.len() >= self.max_requests {
            let oldest = *self.timestamps.front().expect("non-empty window");
            let wait = self
                .window
                .saturating_sub(now.saturating_duration_since(oldest));
            return Err(wait.max(Duration::from_millis(1)));
        }
        self.timestamps.push_back(now);
        Ok(())
    }
}

pub struct DeezerClient {
    agent: ureq::Agent,
    cache: Mutex<TtlCache>,
    rate_limiter: Mutex<RollingRateLimiter>,
    clock: Arc<dyn Fn() -> Instant + Send + Sync>,
}

impl Default for DeezerClient {
    fn default() -> Self {
        Self::new()
    }
}

impl DeezerClient {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(Instant::now))
    }

    pub fn with_clock(clock: Arc<dyn Fn() -> Instant + Send + Sync>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(6))
            .timeout_read(Duration::from_secs(10))
            .user_agent("Eclipse/1.4.0")
            .build();
        Self {
            agent,
            cache: Mutex::new(TtlCache::new()),
            rate_limiter: Mutex::new(RollingRateLimiter::new(
                RATE_LIMIT_WINDOW,
                RATE_LIMIT_MAX_REQUESTS,
            )),
            clock,
        }
    }

    fn now(&self) -> Instant {
        (self.clock)()
    }

    fn acquire_rate_slot(&self) {
        loop {
            let wait = {
                let mut limiter = self
                    .rate_limiter
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                match limiter.try_acquire_at(self.now()) {
                    Ok(()) => return,
                    Err(wait) => wait,
                }
            };
            std::thread::sleep(wait);
        }
    }

    fn http_get(&self, url: &str) -> Result<String, DeezerError> {
        self.acquire_rate_slot();
        match self.agent.get(url).call() {
            Ok(resp) => resp
                .into_string()
                .map_err(|e| DeezerError::Parse(e.to_string())),
            Err(ureq::Error::Status(code, resp)) => {
                if let Ok(body) = resp.into_string() {
                    if let Some(api_err) = check_api_error(&body) {
                        return Err(api_err);
                    }
                }
                Err(DeezerError::Network(format!("HTTP {code}")))
            }
            Err(ureq::Error::Transport(err)) => Err(DeezerError::Network(err.to_string())),
        }
    }

    fn fetch_and_parse<T, F>(
        &self,
        cache_key: &str,
        url: &str,
        ttl: Duration,
        parser: F,
    ) -> Result<T, DeezerError>
    where
        F: Fn(&str) -> Result<T, DeezerError>,
    {
        let cached_body = {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.get_at(cache_key, self.now())
        };

        if let Some(body) = cached_body {
            return parser(&body);
        }

        let body = self.http_get(url)?;
        let parsed = parser(&body)?;

        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert_at(cache_key.to_string(), body, ttl, self.now());
        Ok(parsed)
    }

    pub fn fetch_top_chart(&self) -> Result<ChartBundle, DeezerError> {
        self.fetch_genre_chart(0)
    }

    pub fn fetch_genres(&self) -> Result<Vec<GenreItem>, DeezerError> {
        let url = format!("{DEEZER_API_BASE}/genre");
        self.fetch_and_parse(
            "genres",
            &url,
            Duration::from_secs(CHART_CACHE_TTL_SECS),
            parse_genres_json,
        )
    }

    pub fn fetch_editorial_releases(
        &self,
        genre_id: u64,
    ) -> Result<Vec<DeezerAlbumSummary>, DeezerError> {
        let url = format!("{DEEZER_API_BASE}/editorial/{genre_id}/releases?limit=8");
        let key = format!("editorial:{genre_id}:releases");
        match self.fetch_and_parse(
            &key,
            &url,
            Duration::from_secs(CHART_CACHE_TTL_SECS),
            parse_editorial_releases_json,
        ) {
            Ok(releases) => Ok(releases),
            Err(DeezerError::Api { code: 800, .. }) => Ok(Vec::new()),
            Err(DeezerError::Network(msg)) if msg == "HTTP 404" => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub fn fetch_genre_chart(&self, genre_id: u64) -> Result<ChartBundle, DeezerError> {
        let url = format!("{DEEZER_API_BASE}/chart/{genre_id}?limit={CHART_TRACK_LIMIT}");
        let key = format!("chart:{genre_id}");
        let mut bundle = self.fetch_and_parse(
            &key,
            &url,
            Duration::from_secs(CHART_CACHE_TTL_SECS),
            parse_chart_json,
        )?;
        bundle.genre_id = genre_id;
        if bundle.playlists.is_empty() {
            let pl_url = format!("{DEEZER_API_BASE}/chart/0/playlists?limit=12");
            bundle.playlists = self
                .fetch_and_parse(
                    "chart:0:playlists",
                    &pl_url,
                    Duration::from_secs(CHART_CACHE_TTL_SECS),
                    parse_chart_playlists_json,
                )
                .unwrap_or_default();
        }
        bundle.new_releases = self.fetch_editorial_releases(genre_id).unwrap_or_default();
        Ok(bundle)
    }

    pub fn search(&self, query: &str) -> Result<DeezerSearchBundle, DeezerError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(DeezerSearchBundle {
                query: String::new(),
                tracks: Vec::new(),
                albums: Vec::new(),
                artists: Vec::new(),
            });
        }

        let encoded: String = url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect();
        let ttl = Duration::from_secs(DETAIL_CACHE_TTL_SECS);

        let tracks_url = format!("{DEEZER_API_BASE}/search/track?q={encoded}&limit={SEARCH_LIMIT}");
        let tracks = self.fetch_and_parse(
            &format!("search:track:{trimmed}"),
            &tracks_url,
            ttl,
            parse_search_tracks_json,
        )?;

        let albums_url = format!("{DEEZER_API_BASE}/search/album?q={encoded}&limit={SEARCH_LIMIT}");
        let albums = self.fetch_and_parse(
            &format!("search:album:{trimmed}"),
            &albums_url,
            ttl,
            parse_search_albums_json,
        )?;

        let artists_url =
            format!("{DEEZER_API_BASE}/search/artist?q={encoded}&limit={SEARCH_LIMIT}");
        let artists = self.fetch_and_parse(
            &format!("search:artist:{trimmed}"),
            &artists_url,
            ttl,
            parse_search_artists_json,
        )?;

        Ok(DeezerSearchBundle {
            query: trimmed.to_string(),
            tracks,
            albums,
            artists,
        })
    }

    pub fn fetch_album(&self, album_id: u64) -> Result<DeezerAlbumDetail, DeezerError> {
        let url = format!("{DEEZER_API_BASE}/album/{album_id}");
        let key = format!("album:{album_id}");
        self.fetch_and_parse(
            &key,
            &url,
            Duration::from_secs(DETAIL_CACHE_TTL_SECS),
            parse_album_detail_json,
        )
    }

    pub fn fetch_playlist_tracks(&self, playlist_id: u64) -> Result<Vec<StreamTrack>, DeezerError> {
        let url = format!("{DEEZER_API_BASE}/playlist/{playlist_id}/tracks?limit=50");
        let key = format!("playlist:{playlist_id}:tracks");
        self.fetch_and_parse(
            &key,
            &url,
            Duration::from_secs(DETAIL_CACHE_TTL_SECS),
            parse_playlist_tracks_json,
        )
    }

    pub fn fetch_playlist(
        &self,
        playlist_id: u64,
        summary_hint: Option<DeezerPlaylist>,
    ) -> Result<DeezerPlaylistDetail, DeezerError> {
        let tracks = self.fetch_playlist_tracks(playlist_id)?;
        let mut playlist = match summary_hint {
            Some(pl) => pl,
            None => {
                let meta_url = format!("{DEEZER_API_BASE}/playlist/{playlist_id}");
                let meta_key = format!("playlist:{playlist_id}");
                self.fetch_and_parse(
                    &meta_key,
                    &meta_url,
                    Duration::from_secs(DETAIL_CACHE_TTL_SECS),
                    parse_playlist_detail_json,
                )
                .map(|d| d.playlist)
                .unwrap_or_else(|_| DeezerPlaylist {
                    id: playlist_id,
                    title: format!("Playlist #{playlist_id}"),
                    nb_tracks: tracks.len(),
                    picture_url: tracks.first().and_then(|t| t.art_url.clone()),
                    creator_name: None,
                })
            }
        };
        if playlist.nb_tracks == 0 && !tracks.is_empty() {
            playlist.nb_tracks = tracks.len();
        }
        Ok(DeezerPlaylistDetail { playlist, tracks })
    }

    pub fn fetch_artist_top(&self, artist_id: u64) -> Result<DeezerArtistDetail, DeezerError> {
        let ttl = Duration::from_secs(DETAIL_CACHE_TTL_SECS);
        let artist_url = format!("{DEEZER_API_BASE}/artist/{artist_id}");
        let artist = self.fetch_and_parse(
            &format!("artist:{artist_id}"),
            &artist_url,
            ttl,
            parse_artist_summary_json,
        )?;

        let top_url = format!("{DEEZER_API_BASE}/artist/{artist_id}/top?limit={SEARCH_LIMIT}");
        let top_tracks = self.fetch_and_parse(
            &format!("artist_top:{artist_id}"),
            &top_url,
            ttl,
            parse_artist_top_json,
        )?;

        Ok(DeezerArtistDetail { artist, top_tracks })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn test_parse_chart_json_with_missing_and_null_fields() {
        let json = r#"{
            "tracks": {
                "data": [
                    null,
                    {
                        "id": 3135553,
                        "title": "One More Time",
                        "duration": 320,
                        "artist": { "id": 27, "name": "Daft Punk" },
                        "album": {
                            "id": 302127,
                            "title": "Discovery",
                            "cover_medium": "https://cdn.example/m.jpg",
                            "cover_big": "https://cdn.example/b.jpg",
                            "cover_xl": null
                        }
                    },
                    {
                        "id": 999,
                        "title": null,
                        "title_short": "Fallback Short",
                        "duration": null,
                        "artist": null,
                        "album": null
                    }
                ]
            },
            "albums": {
                "data": [
                    {
                        "id": 302127,
                        "title": "Discovery",
                        "cover_xl": "https://cdn.example/xl.jpg",
                        "nb_tracks": null,
                        "artist": { "id": 27, "name": "Daft Punk" }
                    }
                ]
            },
            "artists": {
                "data": [
                    {
                        "id": 27,
                        "name": "Daft Punk",
                        "picture_big": "https://cdn.example/artist_big.jpg",
                        "nb_fan": null
                    }
                ]
            }
        }"#;

        let bundle = parse_chart_json(json).expect("chart parse");
        assert_eq!(bundle.genre_id, 0);
        assert_eq!(bundle.tracks.len(), 2);

        let t0 = &bundle.tracks[0];
        assert_eq!(t0.id, "deezer:3135553");
        assert_eq!(t0.uri, "deezer:3135553");
        assert_eq!(t0.provider, "deezer");
        assert_eq!(t0.title, "One More Time");
        assert_eq!(t0.artist, "Daft Punk");
        assert_eq!(t0.album, "Discovery");
        assert_eq!(t0.duration_secs, 320.0);
        assert_eq!(t0.art_url.as_deref(), Some("https://cdn.example/b.jpg"));

        let t1 = &bundle.tracks[1];
        assert_eq!(t1.id, "deezer:999");
        assert_eq!(t1.title, "Fallback Short");
        assert_eq!(t1.artist, "");
        assert_eq!(t1.album, "");
        assert_eq!(t1.duration_secs, 0.0);
        assert_eq!(t1.art_url, None);

        assert_eq!(bundle.albums.len(), 1);
        assert_eq!(bundle.albums[0].title, "Discovery");
        assert_eq!(bundle.albums[0].track_count, None);

        assert_eq!(bundle.artists.len(), 1);
        assert_eq!(bundle.artists[0].name, "Daft Punk");
        assert_eq!(bundle.artists[0].nb_fan, None);
    }

    #[test]
    fn test_parse_cjk_search_tracks_albums_artists_and_genres() {
        let tracks_json = r#"{
            "data": [
                {
                    "id": 12345678,
                    "title": "夜間飛行",
                    "duration": 215,
                    "artist": { "id": 88, "name": "YOASOBI" },
                    "album": {
                        "id": 77,
                        "title": "THE BOOK",
                        "cover_xl": "https://cdn.example/yoasobi_xl.jpg",
                        "cover_big": "https://cdn.example/yoasobi_big.jpg",
                        "cover_medium": "https://cdn.example/yoasobi_med.jpg"
                    }
                }
            ]
        }"#;
        let tracks = parse_search_tracks_json(tracks_json).expect("cjk track search");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "夜間飛行");
        assert_eq!(tracks[0].artist, "YOASOBI");
        assert_eq!(tracks[0].album, "THE BOOK");
        assert_eq!(tracks[0].id, "deezer:12345678");
        assert_eq!(tracks[0].duration_secs, 215.0);
        assert_eq!(
            tracks[0].art_url.as_deref(),
            Some("https://cdn.example/yoasobi_xl.jpg")
        );

        let genre_tracks = parse_genre_tracks_json(tracks_json).expect("genre tracks");
        assert_eq!(genre_tracks, tracks);

        let albums_json = r#"{
            "data": [
                {
                    "id": 77,
                    "title": "THE BOOK",
                    "cover_medium": "https://cdn.example/book_m.jpg",
                    "nb_tracks": 9,
                    "artist": { "id": 88, "name": "YOASOBI" }
                }
            ]
        }"#;
        let albums = parse_search_albums_json(albums_json).expect("albums");
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].artist, "YOASOBI");
        assert_eq!(albums[0].track_count, Some(9));

        let artists_json = r#"{
            "data": [
                {
                    "id": 88,
                    "name": "YOASOBI",
                    "picture_xl": "https://cdn.example/y_xl.jpg",
                    "nb_fan": 500000
                }
            ]
        }"#;
        let artists = parse_search_artists_json(artists_json).expect("artists");
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].nb_fan, Some(500000));

        let genres_json = r#"{
            "data": [
                { "id": 0, "name": "All", "picture_medium": "https://cdn.example/all.jpg" },
                { "id": 132, "name": "Pop", "picture_xl": null, "picture_big": "https://cdn.example/pop.jpg" }
            ]
        }"#;
        let genres = parse_genres_json(genres_json).expect("genres");
        assert_eq!(genres.len(), 2);
        assert_eq!(genres[1].id, 132);
        assert_eq!(
            genres[1].picture_url.as_deref(),
            Some("https://cdn.example/pop.jpg")
        );
    }

    #[test]
    fn test_quota_and_api_error_json() {
        let quota_json = r#"{"error":{"type":"Exception","message":"Quota limit exceeded","code":4}}"#;
        assert_eq!(
            parse_chart_json(quota_json),
            Err(DeezerError::QuotaExceeded("Quota limit exceeded".to_string()))
        );
        assert_eq!(
            parse_genres_json(quota_json),
            Err(DeezerError::QuotaExceeded("Quota limit exceeded".to_string()))
        );
        assert_eq!(
            parse_album_detail_json(quota_json),
            Err(DeezerError::QuotaExceeded("Quota limit exceeded".to_string()))
        );
        assert_eq!(
            parse_artist_top_json(quota_json),
            Err(DeezerError::QuotaExceeded("Quota limit exceeded".to_string()))
        );

        let other_err_json = r#"{"error":{"type":"DataException","message":"no data","code":800}}"#;
        assert_eq!(
            parse_search_tracks_json(other_err_json),
            Err(DeezerError::Api {
                code: 800,
                message: "no data".to_string()
            })
        );
    }

    #[test]
    fn test_parse_album_detail_and_artist_top_json() {
        let album_json = r#"{
            "id": 302127,
            "title": "Discovery",
            "cover_xl": "https://cdn.example/discovery_xl.jpg",
            "nb_tracks": 2,
            "artist": { "id": 27, "name": "Daft Punk" },
            "tracks": {
                "data": [
                    {
                        "id": 3135553,
                        "title": "One More Time",
                        "duration": 320,
                        "artist": { "id": 27, "name": "Daft Punk" }
                    },
                    {
                        "id": 3135554,
                        "title": "Aerodynamic",
                        "duration": 212
                    }
                ]
            }
        }"#;

        let detail = parse_album_detail_json(album_json).expect("album detail");
        assert_eq!(detail.album.id, 302127);
        assert_eq!(detail.album.title, "Discovery");
        assert_eq!(detail.album.artist, "Daft Punk");
        assert_eq!(detail.album.track_count, Some(2));
        assert_eq!(detail.tracks.len(), 2);
        assert_eq!(detail.tracks[0].album, "Discovery");
        assert_eq!(
            detail.tracks[0].art_url.as_deref(),
            Some("https://cdn.example/discovery_xl.jpg")
        );
        assert_eq!(detail.tracks[1].artist, "Daft Punk");
        assert_eq!(detail.tracks[1].album, "Discovery");

        let artist_top_json = r#"{
            "data": [
                {
                    "id": 3135556,
                    "title": "Harder, Better, Faster, Stronger",
                    "duration": 224,
                    "artist": { "id": 27, "name": "Daft Punk" },
                    "album": {
                        "id": 302127,
                        "title": "Discovery",
                        "cover_medium": "https://cdn.example/disc_med.jpg"
                    }
                }
            ],
            "total": 1
        }"#;
        let top = parse_artist_top_json(artist_top_json).expect("artist top");
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].id, "deezer:3135556");
        assert_eq!(top[0].duration_secs, 224.0);
        assert_eq!(top[0].album, "Discovery");
        assert_eq!(
            top[0].art_url.as_deref(),
            Some("https://cdn.example/disc_med.jpg")
        );
    }

    #[test]
    fn test_ttl_cache_hit_miss_and_expiry_with_injected_clock() {
        let base = Instant::now();
        let offset_secs = Arc::new(AtomicU64::new(0));
        let offset_clone = Arc::clone(&offset_secs);

        let client = DeezerClient::with_clock(Arc::new(move || {
            base + Duration::from_secs(offset_clone.load(Ordering::SeqCst))
        }));

        // Seed a valid chart JSON payload + editorial releases at t=0 with 20m (1200s) TTL
        let fixture = r#"{
            "tracks": { "data": [{ "id": 42, "title": "夜間飛行", "duration": 180, "artist": { "name": "YOASOBI" }, "album": { "title": "THE BOOK" } }] },
            "albums": { "data": [] },
            "artists": { "data": [] },
            "playlists": { "data": [{ "id": 77, "title": "Tokyo Night", "nb_tracks": 25, "picture_big": "https://cdn.example/pl_big.jpg", "user": { "name": "Deezer" } }] }
        }"#;
        let releases_fixture = r#"{
            "data": [{ "id": 501, "title": "Fresh EP", "cover_big": "https://cdn.example/ep.jpg", "artist": { "name": "YOASOBI" } }]
        }"#;
        {
            let mut cache = client.cache.lock().unwrap();
            assert_eq!(cache.get_at("chart:0", client.now()), None);
            cache.insert_at(
                "chart:0".to_string(),
                fixture.to_string(),
                Duration::from_secs(CHART_CACHE_TTL_SECS),
                client.now(),
            );
            cache.insert_at(
                "editorial:0:releases".to_string(),
                releases_fixture.to_string(),
                Duration::from_secs(CHART_CACHE_TTL_SECS),
                client.now(),
            );
        }

        // At t = 1199s: cache hit returns parsed ChartBundle without touching network
        offset_secs.store(1199, Ordering::SeqCst);
        let hit = client.fetch_top_chart().expect("cache hit at 1199s");
        assert_eq!(hit.tracks.len(), 1);
        assert_eq!(hit.tracks[0].title, "夜間飛行");
        assert_eq!(hit.playlists.len(), 1);
        assert_eq!(hit.playlists[0].title, "Tokyo Night");
        assert_eq!(hit.new_releases.len(), 1);
        assert_eq!(hit.new_releases[0].title, "Fresh EP");

        // At t = 1200s: TTL expired -> cache miss
        offset_secs.store(1200, Ordering::SeqCst);
        {
            let mut cache = client.cache.lock().unwrap();
            assert_eq!(cache.get_at("chart:0", client.now()), None);
            assert_eq!(cache.get_at("editorial:0:releases", client.now()), None);
        }

        // Test 5m (300s) TTL for detail/search entries (album + playlist tracks)
        {
            let mut cache = client.cache.lock().unwrap();
            cache.insert_at(
                "album:10".to_string(),
                r#"{"id":10,"title":"Test","artist":{"name":"A"},"tracks":{"data":[]}}"#
                    .to_string(),
                Duration::from_secs(DETAIL_CACHE_TTL_SECS),
                client.now(),
            );
            cache.insert_at(
                "playlist:77:tracks".to_string(),
                r#"{"data":[{"id":9001,"title":"Night Drive","duration":200,"artist":{"name":"Miki"}}]}"#
                    .to_string(),
                Duration::from_secs(DETAIL_CACHE_TTL_SECS),
                client.now(),
            );
        }
        offset_secs.store(1200 + 299, Ordering::SeqCst);
        let album_hit = client.fetch_album(10).expect("detail cache hit at 299s");
        assert_eq!(album_hit.album.title, "Test");
        let pl_tracks_hit = client
            .fetch_playlist_tracks(77)
            .expect("playlist tracks cache hit at 299s");
        assert_eq!(pl_tracks_hit.len(), 1);
        assert_eq!(pl_tracks_hit[0].title, "Night Drive");

        offset_secs.store(1200 + 300, Ordering::SeqCst);
        {
            let mut cache = client.cache.lock().unwrap();
            assert_eq!(cache.get_at("album:10", client.now()), None);
            assert_eq!(cache.get_at("playlist:77:tracks", client.now()), None);
        }
    }

    #[test]
    fn test_parse_chart_playlists_playlist_tracks_and_editorial_releases() {
        let chart_with_playlists = r#"{
            "tracks": { "data": [] },
            "albums": { "data": [] },
            "artists": { "data": [] },
            "playlists": {
                "data": [
                    null,
                    {
                        "id": 9102,
                        "title": "深夜ドライブ・ベスト",
                        "nb_tracks": 30,
                        "picture_medium": "https://cdn.example/pl_med.jpg",
                        "picture_big": "https://cdn.example/pl_big.jpg",
                        "user": { "name": "Eclipse Picks" }
                    },
                    {
                        "id": 9103,
                        "title": "Minimal Mix",
                        "nb_tracks": null,
                        "picture": "https://cdn.example/pl_sm.jpg",
                        "creator": { "name": "Curator" }
                    }
                ]
            }
        }"#;
        let bundle = parse_chart_json(chart_with_playlists).expect("chart with playlists");
        assert_eq!(bundle.playlists.len(), 2);
        assert_eq!(bundle.playlists[0].id, 9102);
        assert_eq!(bundle.playlists[0].title, "深夜ドライブ・ベスト");
        assert_eq!(bundle.playlists[0].nb_tracks, 30);
        assert_eq!(
            bundle.playlists[0].picture_url.as_deref(),
            Some("https://cdn.example/pl_big.jpg")
        );
        assert_eq!(
            bundle.playlists[0].creator_name.as_deref(),
            Some("Eclipse Picks")
        );
        assert_eq!(bundle.playlists[1].nb_tracks, 0);
        assert_eq!(
            bundle.playlists[1].creator_name.as_deref(),
            Some("Curator")
        );

        let pl_tracks_json = r#"{
            "data": [
                {
                    "id": 55001,
                    "title": "星が降る夜に",
                    "duration": 244,
                    "artist": { "id": 12, "name": "Aimer" },
                    "album": { "id": 44, "title": "Sun Dance", "cover_xl": "https://cdn.example/sd.jpg" }
                }
            ]
        }"#;
        let pl_tracks = parse_playlist_tracks_json(pl_tracks_json).expect("playlist tracks");
        assert_eq!(pl_tracks.len(), 1);
        assert_eq!(pl_tracks[0].id, "deezer:55001");
        assert_eq!(pl_tracks[0].title, "星が降る夜に");
        assert_eq!(pl_tracks[0].artist, "Aimer");

        let releases_json = r#"{
            "data": [
                {
                    "id": 8801,
                    "title": "残夢",
                    "cover_xl": "https://cdn.example/zanmu_xl.jpg",
                    "nb_tracks": 16,
                    "artist": { "id": 7, "name": "Ado" }
                }
            ]
        }"#;
        let releases = parse_editorial_releases_json(releases_json).expect("editorial releases");
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].id, 8801);
        assert_eq!(releases[0].title, "残夢");
        assert_eq!(releases[0].artist, "Ado");
        assert_eq!(releases[0].track_count, Some(16));

        let empty_releases = parse_editorial_releases_json(r#"{"data": []}"#).expect("empty");
        assert!(empty_releases.is_empty());

        let quota = r#"{"error":{"type":"Exception","message":"Quota limit exceeded","code":4}}"#;
        assert_eq!(
            parse_playlist_tracks_json(quota),
            Err(DeezerError::QuotaExceeded("Quota limit exceeded".to_string()))
        );
        assert_eq!(
            parse_editorial_releases_json(quota),
            Err(DeezerError::QuotaExceeded("Quota limit exceeded".to_string()))
        );
    }

    #[test]
    fn test_rate_limiter_rolling_window() {
        let base = Instant::now();
        let mut limiter = RollingRateLimiter::new(Duration::from_secs(5), 40);

        for i in 0..40 {
            let t = base + Duration::from_millis(i * 50);
            assert!(limiter.try_acquire_at(t).is_ok());
        }

        // 41st request within 5s window is throttled
        let throttled_at = base + Duration::from_millis(2000);
        let wait = limiter
            .try_acquire_at(throttled_at)
            .expect_err("41st request must wait");
        assert_eq!(wait, Duration::from_millis(3000));

        // Once oldest request ages out (>= 5s), slot opens again
        let unblocked_at = base + Duration::from_secs(5);
        assert!(limiter.try_acquire_at(unblocked_at).is_ok());
    }
}
