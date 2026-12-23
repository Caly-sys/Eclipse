pub mod dsp;
pub mod engine;
pub mod symphonia_decoder;
pub mod visualizer;
#[cfg(target_os = "windows")]
pub mod wasapi_exclusive;

pub use dsp::should_crossfade;
pub use engine::{AudioEngine, OutputStatus};

pub const MIN_AB_LOOP_SPAN_MS: u64 = 250;

/// Ephemeral per-track A-B section loop state (auto-cleared on track change).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AbLoopState {
    #[default]
    Off,
    PointA(u64),
    Active {
        a_ms: u64,
        b_ms: u64,
    },
}

impl AbLoopState {
    pub fn set_a(&mut self, pos_ms: u64) {
        match *self {
            Self::Active { b_ms, .. } if pos_ms != b_ms => {
                let (lo, hi) = if pos_ms < b_ms {
                    (pos_ms, b_ms)
                } else {
                    (b_ms, pos_ms)
                };
                if hi - lo >= MIN_AB_LOOP_SPAN_MS {
                    *self = Self::Active { a_ms: lo, b_ms: hi };
                } else {
                    *self = Self::PointA(pos_ms);
                }
            }
            _ => *self = Self::PointA(pos_ms),
        }
    }

    pub fn set_b(&mut self, pos_ms: u64) -> Result<(u64, u64), &'static str> {
        let a_base = match *self {
            Self::PointA(a) | Self::Active { a_ms: a, .. } => a,
            Self::Off => {
                if pos_ms < MIN_AB_LOOP_SPAN_MS {
                    return Err("Loop span must be at least 0.25 seconds.");
                }
                0
            }
        };
        let (a_ms, b_ms) = if pos_ms < a_base {
            (pos_ms, a_base)
        } else {
            (a_base, pos_ms)
        };
        if b_ms.saturating_sub(a_ms) < MIN_AB_LOOP_SPAN_MS {
            return Err("A-B loop span must be at least 0.25 seconds.");
        }
        *self = Self::Active { a_ms, b_ms };
        Ok((a_ms, b_ms))
    }

    pub fn clear(&mut self) {
        *self = Self::Off;
    }
}
pub use visualizer::{AudioTapBuffer, Visualizer};

use crate::config::{AppConfig, AudioSettings, RepeatMode};
use crate::library::db::Database;
use crate::library::model::Track;
use crate::lyrics::{parse_lyrics, LrclibCandidate, LrclibRecord, Lyrics, LyricsSource, SyncedLyrics};
use crate::streams::{PlaybackSource, StreamTrack};
use rand::seq::SliceRandom;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

/// Maximum number of entries retained in the backward navigation history stack.
const HISTORY_MAX: usize = 100;

pub struct PlayerController {
    pub engine: AudioEngine,
    pub visualizer: Visualizer,
    pub queue: Vec<Track>,
    pub current_index: Option<usize>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub playback_source: PlaybackSource,
    pub active_stream_track: Option<StreamTrack>,
    pub pending_stream_play: Option<(u64, StreamTrack)>,
    pub is_buffering_stream: bool,
    pub stream_req_id: u64,
    pub lyrics: Option<Lyrics>,
    pub synced_lyrics: Option<SyncedLyrics>,
    pub lyrics_generation: u64,
    pub is_loading_lyrics: bool,
    pub is_searching_lyrics: bool,
    pub is_applying_lyrics_candidate: bool,
    pub auto_lookup_candidates: Vec<LrclibCandidate>,
    pub manual_search_candidates: Option<Vec<LrclibCandidate>>,
    pub manual_search_results: Option<Vec<LrclibRecord>>,
    pub manual_search_error: Option<String>,
    pub lyrics_pick_error: Option<String>,
    pub lyrics_req_id: u64,
    manual_search_req_id: u64,
    attempted_online_lyrics: HashMap<String, Vec<LrclibCandidate>>,
    pub auto_fetch_lyrics: bool,
    pub save_lrc_locally: bool,
    pub synced_autoscroll: bool,
    pub word_sync_estimate: bool,
    pub lyrics_font_size: f32,
    pub lyrics_offset_ms: i64,
    pub global_lyrics_offset_ms: i64,
    pub show_spectrum: bool,
    lyrics_db: Option<Database>,
    plugin_lyrics_providers: Option<crate::plugins::PluginLyricsHandle>,
    lyrics_rx: Receiver<(u64, Option<Lyrics>)>,
    lyrics_tx: Sender<(u64, Option<Lyrics>)>,
    synced_lyrics_rx: Receiver<(u64, Option<SyncedLyrics>)>,
    synced_lyrics_tx: Sender<(u64, Option<SyncedLyrics>)>,
    auto_candidates_rx: Receiver<(u64, String, Vec<LrclibCandidate>)>,
    auto_candidates_tx: Sender<(u64, String, Vec<LrclibCandidate>)>,
    manual_candidates_rx: Receiver<(u64, Result<Vec<LrclibCandidate>, String>)>,
    manual_candidates_tx: Sender<(u64, Result<Vec<LrclibCandidate>, String>)>,
    candidate_pick_err_rx: Receiver<(u64, String)>,
    candidate_pick_err_tx: Sender<(u64, String)>,
    manual_search_rx: Receiver<(u64, Result<Vec<LrclibRecord>, String>)>,
    manual_search_tx: Sender<(u64, Result<Vec<LrclibRecord>, String>)>,
    /// Legacy field kept for backward compatibility; now mirrors `shuffle_order`.
    shuffled_indices: Vec<usize>,
    // ── Two-Tier Queue State ──────────────────────────────────────────
    /// Active playlist identifier (context tracking). None when playing un-scoped library.
    pub active_playlist_id: Option<String>,
    /// Tier 1: User-queued track indices (via "Add to Queue" / "Play Next").
    pub user_queue: VecDeque<usize>,
    /// Tier 2: Permutation shuffle order (or linear order when shuffle is off).
    pub shuffle_order: Vec<usize>,
    /// Position pointer inside `shuffle_order`.
    pub queue_pos: usize,
    /// Bounded backward navigation stack of previously played track indices.
    pub history: Vec<usize>,
    /// Ephemeral per-track A-B section loop state (cleared on track change).
    pub ab_loop: AbLoopState,
    /// Guard preventing repeated synchronous decode attempts on a missing/corrupt upcoming track.
    prequeue_failed_for_path: Option<std::path::PathBuf>,
}

impl PlayerController {
    pub fn new(cfg: &AppConfig) -> Self {
        let (tx, rx) = channel();
        let (stx, srx) = channel();
        let (ac_tx, ac_rx) = channel();
        let (mc_tx, mc_rx) = channel();
        let (pe_tx, pe_rx) = channel();
        let (ms_tx, ms_rx) = channel();
        let mut engine = AudioEngine::new();
        engine.set_volume(cfg.volume);
        engine.set_muted(cfg.muted);

        let visualizer = Visualizer::new(cfg.visualizer_style, cfg.visualizer_bands, engine.tap_buffer());

        let mut controller = Self {
            engine,
            visualizer,
            queue: Vec::new(),
            current_index: None,
            shuffle: cfg.shuffle,
            repeat: cfg.repeat,
            playback_source: PlaybackSource::Local,
            active_stream_track: None,
            pending_stream_play: None,
            is_buffering_stream: false,
            stream_req_id: 0,
            lyrics: None,
            synced_lyrics: None,
            lyrics_generation: 0,
            is_loading_lyrics: false,
            is_searching_lyrics: false,
            is_applying_lyrics_candidate: false,
            auto_lookup_candidates: Vec::new(),
            manual_search_candidates: None,
            manual_search_results: None,
            manual_search_error: None,
            lyrics_pick_error: None,
            lyrics_req_id: 0,
            manual_search_req_id: 0,
            attempted_online_lyrics: HashMap::new(),
            auto_fetch_lyrics: cfg.lyrics.auto_fetch_lrclib,
            save_lrc_locally: cfg.lyrics.save_lrc_locally,
            synced_autoscroll: cfg.lyrics.synced_autoscroll,
            word_sync_estimate: cfg.lyrics.word_sync_estimate,
            lyrics_font_size: cfg.lyrics.lyrics_font_size,
            lyrics_offset_ms: 0,
            global_lyrics_offset_ms: cfg.lyrics.global_lyrics_offset_ms.clamp(-5_000, 5_000),
            show_spectrum: cfg.appearance.show_spectrum_default,
            lyrics_db: None,
            plugin_lyrics_providers: None,
            lyrics_rx: rx,
            lyrics_tx: tx,
            synced_lyrics_rx: srx,
            synced_lyrics_tx: stx,
            auto_candidates_rx: ac_rx,
            auto_candidates_tx: ac_tx,
            manual_candidates_rx: mc_rx,
            manual_candidates_tx: mc_tx,
            candidate_pick_err_rx: pe_rx,
            candidate_pick_err_tx: pe_tx,
            manual_search_rx: ms_rx,
            manual_search_tx: ms_tx,
            shuffled_indices: Vec::new(),
            active_playlist_id: None,
            user_queue: VecDeque::new(),
            shuffle_order: Vec::new(),
            queue_pos: 0,
            history: Vec::new(),
            ab_loop: AbLoopState::Off,
            prequeue_failed_for_path: None,
        };

        controller.apply_audio_settings(&cfg.audio);
        controller
    }

    pub fn apply_audio_settings(&mut self, settings: &AudioSettings) {
        let dev_name = settings.display_output_device();
        let excl = settings.is_exclusive_enabled();
        self.engine.set_output_config(
            dev_name,
            settings.buffer_ms,
            excl,
        );
        self.engine.set_fade_pause_resume_ms(settings.fade_pause_resume_ms);
        self.engine.set_crossfade_sec(settings.crossfade_sec);
        self.engine
            .set_crossfade_skip_same_album(settings.crossfade_skip_same_album);
        self.engine.set_gapless(settings.gapless_playback);

        let (rg_track, rg_album) = if let Some(track) = self.current_track() {
            engine::read_replaygain_from_file(Path::new(&track.path))
        } else {
            (None, None)
        };

        self.engine.set_volume_leveling(
            &settings.volume_leveling,
            settings.smart_target_lufs,
            None,
            rg_track,
            rg_album,
        );
    }

    pub fn apply_lyrics_settings(&mut self, settings: &crate::config::LyricsSettings) {
        self.auto_fetch_lyrics = settings.auto_fetch_lrclib;
        self.save_lrc_locally = settings.save_lrc_locally;
        self.synced_autoscroll = settings.synced_autoscroll;
        self.word_sync_estimate = settings.word_sync_estimate;
        self.lyrics_font_size = settings.lyrics_font_size;
        self.global_lyrics_offset_ms = settings.global_lyrics_offset_ms.clamp(-5_000, 5_000);
    }

    pub fn set_lyrics_db(&mut self, db: Database) {
        self.lyrics_db = Some(db);
    }

    pub fn set_plugin_lyrics_providers(&mut self, handle: crate::plugins::PluginLyricsHandle) {
        self.plugin_lyrics_providers = Some(handle);
    }

    pub fn dsp_bridge(&self) -> std::sync::Arc<crate::plugins::PluginDspBridge> {
        self.engine.dsp_bridge()
    }

    pub fn current_lyrics_track_key(&self) -> Option<String> {
        if self.playback_source.is_stream() {
            self.active_stream_track
                .as_ref()
                .map(|t| format!("stream_{}_{}", t.artist, t.title))
        } else {
            self.current_track().map(|t| t.path.clone())
        }
    }

    pub fn set_lyrics_offset_ms(&mut self, offset_ms: i64) {
        let clamped = offset_ms.clamp(-10_000, 10_000);
        self.lyrics_offset_ms = clamped;
        if let Some(ref db) = self.lyrics_db {
            if let Some(track_key) = self.current_lyrics_track_key() {
                let _ = db.set_track_lyrics_offset(&track_key, clamped);
            }
        }
    }

    pub fn adjust_lyrics_offset_ms(&mut self, delta_ms: i64) {
        self.set_lyrics_offset_ms(self.lyrics_offset_ms.saturating_add(delta_ms));
    }

    pub fn play_pause(&mut self) {
        if self.playback_source.is_local()
            || self.engine.current_path().is_some()
            || self.engine.is_playing()
            || self.engine.is_paused()
        {
            self.engine.toggle_play_pause();
        }
    }

    pub fn toggle_playback(&mut self) {
        if self.playback_source.is_local()
            || self.engine.current_path().is_some()
            || self.engine.is_playing()
            || self.engine.is_paused()
        {
            self.engine.toggle_play_pause();
        }
    }

    pub fn pause(&mut self) {
        if self.playback_source.is_local()
            || self.engine.current_path().is_some()
            || self.engine.is_playing()
            || self.engine.is_paused()
        {
            self.engine.pause();
        }
    }

    pub fn play(&mut self) {
        if self.playback_source.is_local()
            || self.engine.current_path().is_some()
            || self.engine.is_playing()
            || self.engine.is_paused()
        {
            self.engine.play();
        }
    }

    pub fn is_stream_active(&self) -> bool {
        self.playback_source.is_stream()
    }

    pub fn stream_provider_id(&self) -> Option<&str> {
        self.playback_source.provider_id()
    }

    pub fn next_stream_req_id(&mut self) -> u64 {
        self.stream_req_id = self.stream_req_id.wrapping_add(1);
        self.stream_req_id
    }

    pub fn switch_to_stream(&mut self, provider_id: &str, track: Option<StreamTrack>) -> u64 {
        self.ab_loop.clear();
        let req_id = self.next_stream_req_id();
        self.engine.pause();
        self.playback_source = PlaybackSource::Stream(provider_id.to_string());
        if let Some(ref t) = track {
            self.load_lyrics_for_stream(&t.artist, &t.title, &t.album, t.duration_secs);
        }
        self.active_stream_track = track;
        req_id
    }

    /// Apply stream metadata once a matching `StreamPlaybackReady` event arrives
    /// without bumping `stream_req_id` or pausing the engine.
    pub fn mark_stream_ready(&mut self, provider_id: &str, track: StreamTrack) {
        self.is_buffering_stream = false;
        self.playback_source = PlaybackSource::Stream(provider_id.to_string());
        let track_changed = self
            .active_stream_track
            .as_ref()
            .is_none_or(|t| t.id != track.id);
        if track_changed {
            self.load_lyrics_for_stream(&track.artist, &track.title, &track.album, track.duration_secs);
        }
        self.active_stream_track = Some(track);
    }

    pub fn switch_to_local(&mut self) {
        let _ = self.next_stream_req_id();
        self.playback_source = PlaybackSource::Local;
        self.active_stream_track = None;
        self.pending_stream_play = None;
        self.is_buffering_stream = false;
    }

    pub fn take_pending_stream_play(&mut self) -> Option<(u64, StreamTrack)> {
        self.pending_stream_play.take()
    }

    pub fn set_active_stream_track(&mut self, track: Option<StreamTrack>) {
        if let Some(ref t) = track {
            self.load_lyrics_for_stream(&t.artist, &t.title, &t.album, t.duration_secs);
        }
        self.active_stream_track = track;
    }

    pub fn load_lyrics_for_stream(
        &mut self,
        artist: &str,
        title: &str,
        album: &str,
        duration_secs: f64,
    ) {
        let track_path = std::path::PathBuf::from(format!("stream_{}_{}.lrc", artist, title));
        let track_key = format!("stream_{}_{}", artist, title);
        self.load_lyrics_pipeline(
            track_path,
            track_key,
            artist.to_string(),
            title.to_string(),
            album.to_string(),
            duration_secs,
        );
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.current_index.and_then(|idx| self.queue.get(idx))
    }

    pub fn load_queue_with_context(
        &mut self,
        playlist_id: Option<String>,
        tracks: Vec<Track>,
        start_index: usize,
    ) {
        self.switch_to_local();
        self.user_queue.clear();
        self.history.clear();
        self.active_playlist_id = playlist_id;

        if tracks.is_empty() {
            self.queue.clear();
            self.current_index = None;
            self.shuffled_indices.clear();
            self.shuffle_order.clear();
            self.queue_pos = 0;
            self.engine.stop();
            return;
        }

        self.queue = tracks;
        let idx = start_index.min(self.queue.len() - 1);
        self.current_index = Some(idx);
        if self.shuffle {
            self.rebuild_shuffle();
        } else {
            self.rebuild_linear_order(idx);
        }
        self.play_index(idx);
    }

    pub fn load_queue(&mut self, tracks: Vec<Track>, start_index: usize) {
        self.load_queue_with_context(None, tracks, start_index);
    }

    /// Select and play a track within a playlist context.
    ///
    /// If the track belongs to a *different* playlist than `active_playlist_id`, the queue will:
    /// 1. Clear old context.
    /// 2. Adopt the new playlist ID.
    /// 3. Update `total_tracks` bounds to the new playlist length.
    /// 4. Rebuild the shuffle order using ONLY the new playlist context.
    ///
    /// If clicked within the *same* active playlist context, it seamlessly plays the track without re-shuffling.
    pub fn play_track_in_playlist(
        &mut self,
        playlist_id: Option<String>,
        tracks: Vec<Track>,
        track_index: usize,
    ) {
        if tracks.is_empty() {
            self.active_playlist_id = playlist_id;
            self.queue.clear();
            self.current_index = None;
            self.user_queue.clear();
            self.shuffle_order.clear();
            self.queue_pos = 0;
            self.engine.stop();
            return;
        }

        let idx = track_index.min(tracks.len() - 1);

        let same_context = self.active_playlist_id.is_some()
            && self.active_playlist_id == playlist_id
            && self.queue.len() == tracks.len();

        if same_context {
            self.play_index(idx);
        } else {
            self.load_queue_with_context(playlist_id, tracks, idx);
        }
    }

    /// Play a stream track queue cleanly while preserving `StreamTrack.art_url` and provider metadata.
    pub fn play_stream_track_queue(
        &mut self,
        playlist_context: Option<String>,
        stream_tracks: &[StreamTrack],
        start_index: usize,
    ) {
        if stream_tracks.is_empty() {
            return;
        }
        let idx = start_index.min(stream_tracks.len() - 1);
        let selected = stream_tracks[idx].clone();
        let track_list: Vec<Track> = stream_tracks.iter().map(|st| st.to_track()).collect();
        self.play_track_in_playlist(playlist_context, track_list, idx);

        if selected.is_available_locally() {
            return;
        }
        if let Some((_, ref mut pending)) = self.pending_stream_play {
            if pending.id == selected.id || pending.uri == selected.uri {
                pending.art_url = selected.art_url.clone();
            }
        }
        if let Some(ref mut active) = self.active_stream_track {
            if active.id == selected.id || active.uri == selected.uri {
                active.art_url = selected.art_url;
            }
        }
    }

    pub fn set_queue_paused_with_context(
        &mut self,
        playlist_id: Option<String>,
        tracks: Vec<Track>,
        start_index: usize,
        is_shuffled: bool,
        queue_pos: Option<usize>,
        user_queue: Option<VecDeque<usize>>,
    ) {
        self.ab_loop.clear();
        self.playback_source = PlaybackSource::Local;
        self.active_stream_track = None;
        self.is_buffering_stream = false;
        self.active_playlist_id = playlist_id;
        self.user_queue = user_queue.unwrap_or_default();
        self.history.clear();
        self.shuffle = is_shuffled;

        if tracks.is_empty() {
            self.queue.clear();
            self.current_index = None;
            self.shuffled_indices.clear();
            self.shuffle_order.clear();
            self.queue_pos = 0;
            return;
        }

        self.queue = tracks;
        let idx = start_index.min(self.queue.len() - 1);
        self.current_index = Some(idx);
        if self.shuffle {
            self.rebuild_shuffle();
        } else {
            self.rebuild_linear_order(idx);
        }

        if let Some(pos) = queue_pos {
            if pos < self.shuffle_order.len() {
                self.queue_pos = pos;
            }
        }

        let track = self.queue[idx].clone();
        let path = Path::new(&track.path);
        self.clear_prequeue_failure();
        let _ = self.engine.play_file(path, track.duration_secs);
        self.engine.pause();
        self.load_lyrics_for_track(&track);
    }

    pub fn set_queue_paused(&mut self, tracks: Vec<Track>, start_index: usize) {
        let shuffle = self.shuffle;
        self.set_queue_paused_with_context(None, tracks, start_index, shuffle, None, None);
    }

    pub fn play_index(&mut self, index: usize) {
        self.play_index_internal(index, true);
    }

    fn clear_prequeue_failure(&mut self) {
        self.prequeue_failed_for_path = None;
    }

    fn apply_local_track_setup(&mut self, track: &Track) {
        self.ab_loop.clear();
        self.clear_prequeue_failure();
        self.switch_to_local();

        let path = Path::new(&track.path);
        let (rg_track, rg_album) = engine::read_replaygain_from_file(path);
        let mode = self.engine.volume_leveling_mode().to_string();
        let target_lufs = self.engine.smart_target_lufs();
        self.engine.set_volume_leveling(
            &mode,
            target_lufs,
            None,
            rg_track,
            rg_album,
        );

        self.load_lyrics_for_track(track);
    }

    fn play_index_internal(&mut self, index: usize, sync_queue_pos: bool) {
        if index >= self.queue.len() {
            return;
        }

        self.clear_prequeue_failure();
        self.current_index = Some(index);

        // Sync queue_pos to current position in shuffle_order / linear order if requested
        if sync_queue_pos {
            if let Some(pos) = self.shuffle_order.iter().position(|&x| x == index) {
                self.queue_pos = pos;
            }
        }

        let track = self.queue[index].clone();

        if track.is_stream() {
            self.engine.stop();
            if let Some(mut stream_track) = track.to_stream_track() {
                if let Some(ref existing) = self.active_stream_track {
                    if (existing.id == stream_track.id || existing.uri == stream_track.uri)
                        && stream_track.art_url.is_none()
                    {
                        stream_track.art_url = existing.art_url.clone();
                    }
                }
                let prov = if stream_track.provider.trim().is_empty() {
                    "spotify".to_string()
                } else {
                    stream_track.provider.clone()
                };
                let req_id = self.switch_to_stream(&prov, Some(stream_track.clone()));
                self.pending_stream_play = Some((req_id, stream_track));
                self.is_buffering_stream = true;
            }
        } else {
            self.apply_local_track_setup(&track);

            let path = Path::new(&track.path);
            if let Err(e) = self.engine.play_file_with_meta(
                path,
                track.duration_secs,
                &track.album,
                track.trim_start_ms,
                track.trim_end_ms,
            ) {
                eprintln!("Playback error: {}", e);
            }
        }
    }

    pub fn load_lyrics_for_track(&mut self, track: &Track) {
        let track_path = Path::new(&track.path).to_path_buf();
        self.load_lyrics_pipeline(
            track_path,
            track.path.clone(),
            track.artist.clone(),
            track.title.clone(),
            track.album.clone(),
            track.duration_secs,
        );
    }

    fn load_lyrics_pipeline(
        &mut self,
        track_path: std::path::PathBuf,
        track_key: String,
        artist: String,
        title: String,
        album: String,
        duration_secs: f64,
    ) {
        self.lyrics = None;
        self.synced_lyrics = None;
        self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
        self.is_applying_lyrics_candidate = false;
        self.lyrics_pick_error = None;
        self.manual_search_candidates = None;
        self.manual_search_results = None;
        self.manual_search_error = None;
        self.is_searching_lyrics = false;
        self.manual_search_req_id = self.manual_search_req_id.wrapping_add(1);
        self.auto_lookup_candidates = self
            .attempted_online_lyrics
            .get(&track_key)
            .cloned()
            .unwrap_or_default();
        self.lyrics_offset_ms = self
            .lyrics_db
            .as_ref()
            .and_then(|db| db.get_track_lyrics_offset(&track_key).ok())
            .unwrap_or(0);
        self.is_loading_lyrics = true;
        self.lyrics_req_id = self.lyrics_req_id.wrapping_add(1);
        let req_id = self.lyrics_req_id;

        // 1. Local sidecar .elrc / .lrc or embedded tag
        if let Some((raw, source)) = Lyrics::load_local_raw(&track_path) {
            self.synced_lyrics = Some(parse_lyrics(&raw, source));
            self.lyrics = Some(Lyrics::parse(&raw, source.label()));
            self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
            self.is_loading_lyrics = false;
            return;
        }

        // 2. Database lyrics_cache or legacy file cache
        if let Some(ref db) = self.lyrics_db {
            if let Ok(Some((raw, source_label))) = db.get_cached_lyrics(&track_key) {
                self.synced_lyrics = Some(parse_lyrics(&raw, LyricsSource::DatabaseCache));
                self.lyrics = Some(Lyrics::parse(&raw, &source_label));
                self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
                self.is_loading_lyrics = false;
                return;
            }
        }
        if let Some(raw) = crate::lyrics::lrclib::load_from_cache(&track_path) {
            if !raw.trim().is_empty() {
                if let Some(ref db) = self.lyrics_db {
                    let _ = db.save_cached_lyrics(&track_key, &raw, "Lyrics Cache");
                }
                self.synced_lyrics = Some(parse_lyrics(&raw, LyricsSource::DatabaseCache));
                self.lyrics = Some(Lyrics::parse(&raw, "Lyrics Cache"));
                self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
                self.is_loading_lyrics = false;
                return;
            }
        }

        if !self.auto_fetch_lyrics {
            self.is_loading_lyrics = false;
            return;
        }

        // Loop guard: fetch each track automatically at most once until explicit Retry or manual search
        if self.attempted_online_lyrics.contains_key(&track_key) {
            self.is_loading_lyrics = false;
            return;
        }
        if self.attempted_online_lyrics.len() >= 256 {
            self.attempted_online_lyrics.clear();
        }
        self.attempted_online_lyrics
            .insert(track_key.clone(), Vec::new());

        // 3. Online fetch (LRCLIB), saving to DB cache + file cache + optional sidecar
        self.spawn_online_lyrics_fetch(
            req_id,
            track_path,
            track_key,
            artist,
            title,
            album,
            duration_secs,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_online_lyrics_fetch(
        &self,
        req_id: u64,
        track_path: std::path::PathBuf,
        track_key: String,
        artist: String,
        title: String,
        album: String,
        duration_secs: f64,
    ) {
        let tx = self.lyrics_tx.clone();
        let stx = self.synced_lyrics_tx.clone();
        let actx = self.auto_candidates_tx.clone();
        let db_opt = self.lyrics_db.clone();
        let plugin_lyrics = self.plugin_lyrics_providers.clone();
        let save_local = self.save_lrc_locally;

        thread::spawn(move || {
            let cascade = crate::lyrics::lrclib::fetch_online_cascade(
                &artist,
                &title,
                &album,
                duration_secs,
            );
            let _ = actx.send((req_id, track_key.clone(), cascade.candidates));

            match cascade.winner {
                Some(rec) => {
                    let raw = crate::lyrics::lrclib::record_raw_content(&rec);
                    let legacy = crate::lyrics::lrclib::apply_and_cache_record_with_policy(
                        &track_path,
                        &rec,
                        save_local,
                        false,
                    );
                    if let (Some(db), Some(raw_str)) = (&db_opt, raw.as_deref()) {
                        let _ = db.save_cached_lyrics(&track_key, raw_str, "LRCLIB");
                    }
                    let synced = raw.as_deref().map(|r| parse_lyrics(r, LyricsSource::Lrclib));
                    let _ = stx.send((req_id, synced));
                    let _ = tx.send((req_id, Some(legacy)));
                }
                None => {
                    let plugin_hit = plugin_lyrics.as_ref().and_then(|handle| {
                        let filename = track_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string();
                        let info = crate::plugins::PluginTrackInfo {
                            title: title.clone(),
                            artist: artist.clone(),
                            album: album.clone(),
                            duration_secs,
                            filename,
                        };
                        crate::plugins::manager::run_lyrics_plugins(handle, &info)
                    });
                    if let Some(res) = plugin_hit {
                        let raw_opt = res.synced_lrc.or(res.plain);
                        if let Some(raw_str) = raw_opt.filter(|s| !s.trim().is_empty()) {
                            let source_label = res
                                .source
                                .map(|s| format!("Plugin ({s})"))
                                .unwrap_or_else(|| "Plugin".to_string());
                            crate::lyrics::save_to_cache(&track_path, &raw_str);
                            if save_local {
                                if let Some(sidecar) =
                                    crate::lyrics::lrclib::sidecar_lrc_path(&track_path)
                                {
                                    let _ = crate::lyrics::lrclib::write_file_atomic(
                                        &sidecar, &raw_str,
                                    );
                                }
                            }
                            if let Some(ref db) = db_opt {
                                let _ = db.save_cached_lyrics(&track_key, &raw_str, &source_label);
                            }
                            let legacy = Lyrics::parse(&raw_str, &source_label);
                            let synced = parse_lyrics(&raw_str, LyricsSource::Plugin);
                            let _ = stx.send((req_id, Some(synced)));
                            let _ = tx.send((req_id, Some(legacy)));
                            return;
                        }
                    }
                    let _ = stx.send((req_id, None));
                    let _ = tx.send((req_id, None));
                }
            }
        });
    }

    /// Returns `(track_path, track_key, artist, title, album, duration_secs)` for the active local or stream track.
    pub fn active_lyrics_target(
        &self,
    ) -> Option<(std::path::PathBuf, String, String, String, String, f64)> {
        if let Some(track) = self.current_track() {
            Some((
                Path::new(&track.path).to_path_buf(),
                track.path.clone(),
                track.artist.clone(),
                track.title.clone(),
                track.album.clone(),
                track.duration_secs,
            ))
        } else {
            self.active_stream_track.as_ref().map(|stream| {
                (
                    std::path::PathBuf::from(format!("stream_{}_{}.lrc", stream.artist, stream.title)),
                    format!("stream_{}_{}", stream.artist, stream.title),
                    stream.artist.clone(),
                    stream.title.clone(),
                    stream.album.clone(),
                    stream.duration_secs,
                )
            })
        }
    }

    /// Force an online LRCLIB refetch for the currently playing track or stream, bypassing DB cache and loop guard.
    pub fn refetch_lyrics_for_current(&mut self) -> Result<String, String> {
        let Some((track_path, track_key, artist, title, album, duration_secs)) =
            self.active_lyrics_target()
        else {
            return Err("Nothing is currently playing.".to_string());
        };

        if let Some(ref db) = self.lyrics_db {
            let _ = db.delete_cached_lyrics(&track_key);
        }
        self.attempted_online_lyrics.remove(&track_key);
        self.attempted_online_lyrics
            .insert(track_key.clone(), Vec::new());
        self.lyrics = None;
        self.synced_lyrics = None;
        self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
        self.is_loading_lyrics = true;
        self.is_applying_lyrics_candidate = false;
        self.lyrics_pick_error = None;
        self.lyrics_req_id = self.lyrics_req_id.wrapping_add(1);
        let req_id = self.lyrics_req_id;
        let display_label = format!("{artist} - {title}");
        self.spawn_online_lyrics_fetch(
            req_id,
            track_path,
            track_key,
            artist,
            title,
            album,
            duration_secs,
        );
        Ok(format!("Refetching online lyrics for '{display_label}'..."))
    }

    /// Search LRCLIB by keyword query (`q`) on a background worker thread and return up to 20 ranked candidates.
    pub fn search_lyrics_candidates(&mut self, query: &str) {
        self.manual_search_req_id = self.manual_search_req_id.wrapping_add(1);
        let req_id = self.manual_search_req_id;
        self.is_searching_lyrics = true;
        self.manual_search_candidates = None;
        self.manual_search_error = None;
        self.lyrics_pick_error = None;

        let (track_title, track_artist, target_duration) = self
            .active_lyrics_target()
            .map(|(_, _, artist, title, _, dur)| (title, artist, dur))
            .unwrap_or_default();

        let tx = self.manual_candidates_tx.clone();
        let q = query.trim().to_string();

        thread::spawn(move || {
            let res = crate::lyrics::search_lrclib_candidates_manual(
                &q,
                &track_title,
                &track_artist,
                target_duration,
            );
            let _ = tx.send((req_id, res));
        });
    }

    /// Apply a user-selected candidate from the manual picker on a background worker thread
    /// (hydrating via `/api/get/{id}` if needed and writing cache / atomic `.lrc` sidecar off-thread).
    pub fn select_lyrics_candidate(&mut self, candidate: LrclibCandidate) {
        self.lyrics_req_id = self.lyrics_req_id.wrapping_add(1);
        let req_id = self.lyrics_req_id;
        self.lyrics_pick_error = None;

        let target = self.active_lyrics_target();
        let (track_path, track_key) = target
            .map(|(p, k, _, _, _, _)| (p, k))
            .unwrap_or_default();
        let save_local = self.save_lrc_locally;
        let db_opt = self.lyrics_db.clone();

        // If full payload is already hydrated (e.g. v1 fallback), update UI immediately while persisting off-thread.
        if let Some(rec) = candidate.full_record.clone() {
            let raw = crate::lyrics::lrclib::record_raw_content(&rec);
            self.synced_lyrics = raw.as_deref().map(|r| parse_lyrics(r, LyricsSource::Custom));
            self.lyrics = Some(rec.to_lyrics());
            self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
            self.is_loading_lyrics = false;
            self.is_applying_lyrics_candidate = false;

            thread::spawn(move || {
                if !track_key.is_empty() {
                    let _ = crate::lyrics::lrclib::apply_and_cache_record_with_policy(
                        &track_path,
                        &rec,
                        save_local,
                        true,
                    );
                    if let (Some(db), Some(raw_str)) = (&db_opt, raw.as_deref()) {
                        let _ = db.save_cached_lyrics(&track_key, raw_str, "Custom");
                    }
                }
            });
            return;
        }

        // Hydrate via GET /api/get/{id} and persist strictly on background worker thread.
        self.is_loading_lyrics = true;
        self.is_applying_lyrics_candidate = true;
        let tx = self.lyrics_tx.clone();
        let stx = self.synced_lyrics_tx.clone();
        let err_tx = self.candidate_pick_err_tx.clone();

        thread::spawn(move || match crate::lyrics::lrclib::hydrate_candidate(&candidate) {
            Ok(rec) => {
                let raw = crate::lyrics::lrclib::record_raw_content(&rec);
                let legacy = if !track_key.is_empty() {
                    crate::lyrics::lrclib::apply_and_cache_record_with_policy(
                        &track_path,
                        &rec,
                        save_local,
                        true,
                    )
                } else {
                    rec.to_lyrics()
                };
                if let (Some(db), Some(raw_str)) = (&db_opt, raw.as_deref()) {
                    if !track_key.is_empty() {
                        let _ = db.save_cached_lyrics(&track_key, raw_str, "Custom");
                    }
                }
                let synced = raw.as_deref().map(|r| parse_lyrics(r, LyricsSource::Custom));
                let _ = stx.send((req_id, synced));
                let _ = tx.send((req_id, Some(legacy)));
            }
            Err(err) => {
                let _ = err_tx.send((req_id, err));
            }
        });
    }

    pub fn search_lyrics_manual(
        &mut self,
        query: &str,
        track_name: Option<&str>,
        artist_name: Option<&str>,
    ) {
        self.manual_search_req_id = self.manual_search_req_id.wrapping_add(1);
        let req_id = self.manual_search_req_id;
        self.is_searching_lyrics = true;
        self.manual_search_results = None;
        self.manual_search_error = None;

        let tx = self.manual_search_tx.clone();
        let q = query.to_string();
        let t = track_name.map(|s| s.to_string());
        let a = artist_name.map(|s| s.to_string());

        thread::spawn(move || {
            let res = crate::lyrics::search_lrclib_manual(&q, t.as_deref(), a.as_deref());
            let _ = tx.send((req_id, res));
        });
    }

    pub fn apply_custom_lyrics(&mut self, record: &LrclibRecord) {
        self.lyrics_req_id = self.lyrics_req_id.wrapping_add(1);
        self.is_loading_lyrics = false;
        self.is_applying_lyrics_candidate = false;
        self.lyrics_pick_error = None;
        let raw = crate::lyrics::lrclib::record_raw_content(record);
        self.synced_lyrics = raw.as_deref().map(|r| parse_lyrics(r, LyricsSource::Custom));
        self.lyrics = Some(record.to_lyrics());
        self.lyrics_generation = self.lyrics_generation.wrapping_add(1);

        if let Some(track) = self.current_track() {
            let track_key = track.path.clone();
            let track_path = Path::new(&track.path).to_path_buf();
            let save_local = self.save_lrc_locally;
            let db_opt = self.lyrics_db.clone();
            let rec_clone = record.clone();
            thread::spawn(move || {
                let _ = crate::lyrics::lrclib::apply_and_cache_record_with_policy(
                    &track_path,
                    &rec_clone,
                    save_local,
                    true,
                );
                if let (Some(db), Some(raw_str)) = (&db_opt, raw.as_deref()) {
                    let _ = db.save_cached_lyrics(&track_key, raw_str, "Custom");
                }
            });
        }
    }

    pub fn clear_manual_search(&mut self) {
        self.manual_search_req_id = self.manual_search_req_id.wrapping_add(1);
        self.is_searching_lyrics = false;
        self.manual_search_candidates = None;
        self.manual_search_results = None;
        self.manual_search_error = None;
        self.lyrics_pick_error = None;
    }

    pub fn next(&mut self) {
        if self.queue.is_empty() {
            return;
        }

        // Push outgoing track to history
        if let Some(curr) = self.current_index {
            self.history.push(curr);
            if self.history.len() > HISTORY_MAX {
                self.history.remove(0);
            }
        }

        // Priority 1: User queue (Tier 1 — "Next in Queue")
        if let Some(queued_idx) = self.user_queue.pop_front() {
            if queued_idx < self.queue.len() {
                self.play_index_internal(queued_idx, false);
                return;
            }
            // Invalid index was in user_queue, skip it and fall through
        }

        // Priority 2: Playlist queue (Tier 2 — shuffle_order / linear)
        if self.shuffle_order.is_empty() {
            if self.shuffle {
                self.rebuild_shuffle();
            } else if let Some(curr) = self.current_index {
                self.rebuild_linear_order(curr);
            } else {
                self.rebuild_linear_order(0);
            }
        }

        if self.queue_pos + 1 < self.shuffle_order.len() {
            self.queue_pos += 1;
            let next_idx = self.shuffle_order[self.queue_pos];
            self.play_index(next_idx);
        } else if self.repeat == RepeatMode::All {
            if self.shuffle {
                let last_idx = self.current_index;
                self.rebuild_shuffle();
                // Ensure the last song doesn't immediately repeat
                if self.queue.len() > 1 {
                    if let Some(last) = last_idx {
                        if self.shuffle_order.first().copied() == Some(last)
                            && self.shuffle_order.len() > 1
                        {
                            self.shuffle_order.swap(0, 1);
                        }
                    }
                }
            }
            self.queue_pos = 0;
            if let Some(&first) = self.shuffle_order.first() {
                self.play_index(first);
            }
        } else {
            self.engine.stop();
        }
    }

    pub fn prev(&mut self) {
        if self.queue.is_empty() {
            return;
        }

        // If played more than 3 seconds, restart current track
        if self.engine.position().as_secs() >= 3 {
            self.engine.seek(Duration::ZERO);
            return;
        }

        // Priority 1: Pop from backward navigation history
        if let Some(prev_idx) = self.history.pop() {
            if prev_idx < self.queue.len() {
                // Sync queue_pos to the history target
                if let Some(pos) = self.shuffle_order.iter().position(|&x| x == prev_idx) {
                    self.queue_pos = pos;
                }
                self.play_index(prev_idx);
                return;
            }
        }

        // Priority 2: Step backward in shuffle_order / linear order
        if self.shuffle_order.is_empty() {
            if self.shuffle {
                self.rebuild_shuffle();
            } else if let Some(curr) = self.current_index {
                self.rebuild_linear_order(curr);
            } else {
                self.rebuild_linear_order(0);
            }
        }

        if self.queue_pos > 0 {
            self.queue_pos -= 1;
            let prev_idx = self.shuffle_order[self.queue_pos];
            self.play_index(prev_idx);
        } else if self.repeat == RepeatMode::All && !self.shuffle_order.is_empty() {
            self.queue_pos = self.shuffle_order.len() - 1;
            let last_idx = self.shuffle_order[self.queue_pos];
            self.play_index(last_idx);
        } else {
            self.engine.seek(Duration::ZERO);
        }
    }

    pub fn toggle_shuffle(&mut self) {
        self.set_shuffle(!self.shuffle);
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        self.shuffle = shuffle;
        self.clear_prequeue_failure();
        if self.shuffle {
            self.rebuild_shuffle();
        } else {
            // Seamless linear resume: sync queue_pos to current_index
            if let Some(curr) = self.current_index {
                self.rebuild_linear_order(curr);
            } else {
                self.shuffle_order = (0..self.queue.len()).collect();
                self.shuffled_indices = self.shuffle_order.clone();
                self.queue_pos = 0;
            }
        }
    }

    pub fn cycle_repeat(&mut self) {
        self.clear_prequeue_failure();
        self.repeat = match self.repeat {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
    }

    fn rebuild_shuffle(&mut self) {
        let count = self.queue.len();
        if count == 0 {
            self.shuffled_indices.clear();
            self.shuffle_order.clear();
            self.queue_pos = 0;
            return;
        }
        let mut indices: Vec<usize> = (0..count).collect();
        let mut rng = rand::thread_rng();
        indices.shuffle(&mut rng);

        // Pin the currently playing track at position 0
        if let Some(curr) = self.current_index {
            if let Some(pos) = indices.iter().position(|&x| x == curr) {
                indices.remove(pos);
                indices.insert(0, curr);
            }
        }

        // Smart Artist Spread: avoid back-to-back tracks by the same artist
        if indices.len() > 2 {
            for i in 1..indices.len() - 1 {
                let artist_i = self.queue.get(indices[i]).map(|t| t.artist.as_str()).unwrap_or("");
                if artist_i.is_empty() {
                    continue;
                }
                let artist_prev = self.queue.get(indices[i - 1]).map(|t| t.artist.as_str()).unwrap_or("");
                if artist_i == artist_prev {
                    // Find the next index with a different artist to swap with
                    let swap_target = indices.iter().enumerate().skip(i + 1).find_map(|(j, &idx)| {
                        let artist_j = self.queue.get(idx).map(|t| t.artist.as_str()).unwrap_or("");
                        if artist_j != artist_i {
                            Some(j)
                        } else {
                            None
                        }
                    });
                    if let Some(j) = swap_target {
                        indices.swap(i, j);
                    }
                }
            }
        }

        self.shuffle_order = indices.clone();
        self.shuffled_indices = indices;
        self.queue_pos = 0;
    }

    /// Build a linear (non-shuffled) play order starting from the given index.
    fn rebuild_linear_order(&mut self, start_idx: usize) {
        let count = self.queue.len();
        if count == 0 {
            self.shuffle_order.clear();
            self.shuffled_indices.clear();
            self.queue_pos = 0;
            return;
        }
        self.shuffle_order = (0..count).collect();
        self.shuffled_indices = self.shuffle_order.clone();
        self.queue_pos = start_idx.min(count.saturating_sub(1));
    }

    pub fn peek_next_index(&self) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }

        // Priority 1: User queue
        if let Some(&queued_idx) = self.user_queue.front() {
            if queued_idx < self.queue.len() {
                return Some(queued_idx);
            }
        }

        // Priority 2: Playlist queue (shuffle_order / linear)
        if self.shuffle_order.is_empty() {
            return None;
        }

        if self.queue_pos + 1 < self.shuffle_order.len() {
            return Some(self.shuffle_order[self.queue_pos + 1]);
        } else if self.repeat == RepeatMode::All {
            return self.shuffle_order.first().copied();
        }

        None
    }

    /// Look ahead up to `count` upcoming tracks in exact playback sequence.
    /// Strictly read-only; does not mutate queue, shuffle order, or playback positions.
    pub fn peek_upcoming_tracks(&self, count: usize) -> Vec<Track> {
        if count == 0 {
            return Vec::new();
        }

        let mut upcoming = Vec::with_capacity(count);

        // a) Collect up to `count` tracks from `user_queue` (FIFO order).
        for &queued_idx in &self.user_queue {
            if upcoming.len() >= count {
                break;
            }
            if queued_idx < self.queue.len() {
                if let Some(track) = self.queue.get(queued_idx) {
                    upcoming.push(track.clone());
                }
            }
        }

        // b) If fewer than `count` tracks were collected and `self.queue` is non-empty:
        if upcoming.len() < count && !self.queue.is_empty() {
            let linear_fallback: Vec<usize>;
            let order: &[usize] = if !self.shuffle_order.is_empty() {
                &self.shuffle_order
            } else {
                linear_fallback = (0..self.queue.len()).collect();
                &linear_fallback
            };

            if !order.is_empty() {
                let mut visited = vec![false; order.len()];

                // Advance through order starting from self.queue_pos + 1
                let start_pos = self.queue_pos.saturating_add(1);
                for pos in start_pos..order.len() {
                    if upcoming.len() >= count {
                        break;
                    }
                    visited[pos] = true;
                    let track_idx = order[pos];
                    if let Some(track) = self.queue.get(track_idx) {
                        upcoming.push(track.clone());
                    }
                }

                // Wrap around to index 0 if RepeatMode::All
                // Safety check for wrap-around: do not enter an infinite loop if self.queue.len() <= 1 or if already visited.
                if self.repeat == RepeatMode::All && self.queue.len() > 1 && upcoming.len() < count {
                    for pos in 0..order.len() {
                        if upcoming.len() >= count || visited[pos] {
                            break;
                        }
                        visited[pos] = true;
                        let track_idx = order[pos];
                        if let Some(track) = self.queue.get(track_idx) {
                            upcoming.push(track.clone());
                        }
                    }
                }
            }
        }

        upcoming
    }

    /// Jump directly to a 1-based upcoming track slot returned by `peek_upcoming_tracks`.
    /// Returns the jumped track's display title on success, or `None` if out of bounds.
    pub fn jump_to_upcoming(&mut self, upcoming_1_based: usize) -> Option<String> {
        if upcoming_1_based == 0 {
            return None;
        }
        let target_0 = upcoming_1_based - 1;

        // Tier 1: user_queue FIFO
        let mut valid_seen = 0usize;
        let mut user_raw_pos: Option<usize> = None;
        for (raw_i, &queued_idx) in self.user_queue.iter().enumerate() {
            if queued_idx < self.queue.len() {
                if valid_seen == target_0 {
                    user_raw_pos = Some(raw_i);
                    break;
                }
                valid_seen += 1;
            }
        }
        if let Some(raw_i) = user_raw_pos {
            for _ in 0..raw_i {
                let _ = self.user_queue.pop_front();
            }
            if let Some(idx) = self.user_queue.pop_front() {
                if let Some(curr) = self.current_index {
                    self.history.push(curr);
                    if self.history.len() > HISTORY_MAX {
                        self.history.remove(0);
                    }
                }
                let title = self.queue.get(idx).map(|t| t.display_title().to_string());
                self.play_index_internal(idx, false);
                return title;
            }
        }

        // Tier 2: shuffle_order (or linear) after current queue_pos
        if self.queue.is_empty() {
            return None;
        }
        let tier2_target = target_0.saturating_sub(valid_seen);
        let linear_fallback: Vec<usize>;
        let order: &[usize] = if !self.shuffle_order.is_empty() {
            &self.shuffle_order
        } else {
            linear_fallback = (0..self.queue.len()).collect();
            &linear_fallback
        };
        if order.is_empty() {
            return None;
        }

        let mut visited = vec![false; order.len()];
        let mut tier2_candidates: Vec<usize> = Vec::new();
        let start_pos = self.queue_pos.saturating_add(1);
        for (pos, _) in order.iter().enumerate().skip(start_pos) {
            visited[pos] = true;
            if order[pos] < self.queue.len() {
                tier2_candidates.push(pos);
            }
        }
        if self.repeat == RepeatMode::All && self.queue.len() > 1 {
            for (pos, _) in order.iter().enumerate() {
                if visited[pos] {
                    break;
                }
                visited[pos] = true;
                if order[pos] < self.queue.len() {
                    tier2_candidates.push(pos);
                }
            }
        }

        let target_pos = *tier2_candidates.get(tier2_target)?;
        let target_track_idx = order[target_pos];
        let title = self.queue.get(target_track_idx).map(|t| t.display_title().to_string())?;
        self.user_queue.clear();
        if let Some(curr) = self.current_index {
            self.history.push(curr);
            if self.history.len() > HISTORY_MAX {
                self.history.remove(0);
            }
        }
        self.queue_pos = target_pos;
        self.play_index(target_track_idx);
        Some(title)
    }

    /// Returns true if gapless / auto-crossfade pre-queuing is eligible for the current playback state.
    pub fn should_prequeue_gapless(&self) -> bool {
        if self.repeat == RepeatMode::One
            || self.engine.has_prequeued()
            || matches!(self.ab_loop, AbLoopState::Active { .. })
        {
            return false;
        }
        let crossfade_active = self.engine.crossfade_sec() > 0.01;
        if !self.engine.is_gapless() && !crossfade_active {
            return false;
        }
        self.peek_next_index()
            .and_then(|idx| self.queue.get(idx))
            .is_some_and(|t| !t.is_stream())
    }

    /// Consumes a synchronous mixer deck promotion (gapless splice or natural crossfade)
    /// and advances queue state, metadata, lyrics, and ReplayGain cleanly.
    fn advance_queue_on_mixer_promotion(&mut self) {
        let Some(next_idx) = self.peek_next_index() else {
            return;
        };
        let Some(next_track) = self.queue.get(next_idx).cloned() else {
            return;
        };
        if let Some(curr) = self.current_index {
            self.history.push(curr);
            if self.history.len() > HISTORY_MAX {
                self.history.remove(0);
            }
        }
        let from_user_queue = !self.user_queue.is_empty();
        if from_user_queue {
            self.user_queue.pop_front();
        } else if self.queue_pos + 1 < self.shuffle_order.len() {
            self.queue_pos += 1;
        }
        self.current_index = Some(next_idx);
        if !from_user_queue {
            if let Some(pos) = self.shuffle_order.iter().position(|&x| x == next_idx) {
                self.queue_pos = pos;
            }
        }
        self.apply_local_track_setup(&next_track);
    }

    pub fn update(&mut self) {
        // Poll background lyrics (safely discard stale responses from fast skips)
        while let Ok((req_id, track_key, candidates)) = self.auto_candidates_rx.try_recv() {
            if self.attempted_online_lyrics.contains_key(&track_key) {
                self.attempted_online_lyrics
                    .insert(track_key, candidates.clone());
            }
            if req_id == self.lyrics_req_id {
                self.auto_lookup_candidates = candidates;
            }
        }
        while let Ok((req_id, res)) = self.synced_lyrics_rx.try_recv() {
            if req_id == self.lyrics_req_id {
                self.synced_lyrics = res;
                self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
            }
        }
        while let Ok((req_id, res)) = self.lyrics_rx.try_recv() {
            if req_id == self.lyrics_req_id {
                self.lyrics = res;
                self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
                self.is_loading_lyrics = false;
                self.is_applying_lyrics_candidate = false;
                self.lyrics_pick_error = None;
            }
        }
        while let Ok((req_id, err)) = self.candidate_pick_err_rx.try_recv() {
            if req_id == self.lyrics_req_id {
                self.is_loading_lyrics = false;
                self.is_applying_lyrics_candidate = false;
                self.lyrics_pick_error = Some(err);
            }
        }

        // Poll manual candidate search (ignore stale out-of-order responses)
        while let Ok((req_id, res)) = self.manual_candidates_rx.try_recv() {
            if req_id != self.manual_search_req_id {
                continue;
            }
            self.is_searching_lyrics = false;
            match res {
                Ok(candidates) => {
                    self.manual_search_candidates = Some(candidates);
                    self.manual_search_error = None;
                }
                Err(err) => {
                    self.manual_search_candidates = None;
                    self.manual_search_error = Some(err);
                }
            }
        }

        // Poll legacy manual lyrics search (ignore stale out-of-order responses)
        while let Ok((req_id, res)) = self.manual_search_rx.try_recv() {
            if req_id != self.manual_search_req_id {
                continue;
            }
            self.is_searching_lyrics = false;
            match res {
                Ok(records) => {
                    self.manual_search_results = Some(records);
                    self.manual_search_error = None;
                }
                Err(err) => {
                    self.manual_search_results = None;
                    self.manual_search_error = Some(err);
                }
            }
        }

        // Advance crossfade / output disconnect state and poll exact sample-boundary deck promotions
        self.engine.update_crossfade();
        if self.repeat != RepeatMode::One
            && !matches!(self.ab_loop, AbLoopState::Active { .. })
            && self.engine.take_deck_advanced().is_some()
        {
            self.advance_queue_on_mixer_promotion();
        }

        // Ephemeral A-B loop jump with ~8 ms anti-click fade (suppresses EOF skip while looping)
        if let AbLoopState::Active { a_ms, b_ms } = self.ab_loop {
            if self.engine.has_prequeued() {
                self.engine.flush_prequeue();
            }
            if self.engine.is_playing() {
                let pos_ms = self.engine.position().as_millis() as u64;
                if pos_ms >= b_ms {
                    self.engine.seek_with_fade(Duration::from_millis(a_ms), 8);
                    return;
                }
            } else if self.engine.is_finished() && !self.engine.is_paused() {
                self.engine.seek_with_fade(Duration::from_millis(a_ms), 8);
                return;
            }
        }

        // Pre-buffer Deck B ahead of EOF / crossfade point so splice has zero disk latency.
        // Guard failed paths so a missing/corrupt next track is only attempted once.
        let prequeue_window_ms = ((self.engine.crossfade_sec() * 1000.0) as u64).saturating_add(1500);
        if self.should_prequeue_gapless()
            && self.engine.is_approaching_eof(Duration::from_millis(prequeue_window_ms))
        {
            self.try_prequeue_upcoming_track();
        }

        let is_playing = self.engine.is_playing();
        let pos_secs = self.engine.position().as_secs_f64();
        self.visualizer.update(is_playing, pos_secs);

        // If Repeat One was toggled after a track was already prequeued, drop Deck B immediately
        if self.repeat == RepeatMode::One && self.engine.has_prequeued() {
            self.engine.flush_prequeue();
        }

        // Fallback gapless check (e.g. if Exclusive track switched sample rate or sink reported end)
        if self.repeat != RepeatMode::One
            && self.engine.has_prequeued()
            && self.engine.has_track_reached_end()
        {
            if let Some(next_idx) = self.peek_next_index() {
                if let Some(next_track) = self.queue.get(next_idx).cloned() {
                    let next_path = Path::new(&next_track.path);
                    self.engine.transition_to_prequeued(next_path, next_track.duration_secs);
                    self.advance_queue_on_mixer_promotion();
                    return;
                }
            }
        }

        // Check if track ended (EOF)
        if self.current_index.is_some() && self.engine.is_finished() && !self.engine.is_paused() {
            if self.repeat == RepeatMode::One {
                if let Some(curr) = self.current_index {
                    self.play_index(curr);
                }
            } else {
                self.next();
            }
        }
    }

    // ── Additive Queue Operations ────────────────────────────────────

    /// Attempts to pre-buffer the upcoming local track once, suppressing per-frame retries on failure.
    fn try_prequeue_upcoming_track(&mut self) -> bool {
        let Some(next_idx) = self.peek_next_index() else {
            return false;
        };
        let Some(next_track) = self.queue.get(next_idx).cloned() else {
            return false;
        };
        let next_path = std::path::PathBuf::from(&next_track.path);
        if self.prequeue_failed_for_path.as_ref() == Some(&next_path) {
            return false;
        }
        self.prequeue_failed_for_path = None;
        match self.engine.prequeue_file_with_meta(
            &next_path,
            next_track.duration_secs,
            &next_track.album,
            next_track.trim_start_ms,
            next_track.trim_end_ms,
        ) {
            Ok(()) => true,
            Err(_) => {
                self.prequeue_failed_for_path = Some(next_path);
                false
            }
        }
    }

    /// Push a track index to the back of the user queue (Tier 1).
    pub fn add_to_queue(&mut self, track_index: usize) {
        if track_index < self.queue.len() {
            self.user_queue.push_back(track_index);
            self.clear_prequeue_failure();
        }
    }

    /// Push a track index to the front of the user queue ("Play Next").
    pub fn play_next(&mut self, track_index: usize) {
        if track_index < self.queue.len() {
            self.user_queue.push_front(track_index);
            self.clear_prequeue_failure();
        }
    }

    /// Enqueue a track into the user queue (Tier 1). If the track is not already in the
    /// playback queue, it is appended to `self.queue` first.
    pub fn enqueue_track(&mut self, track: Track, play_next: bool) {
        let idx = if let Some(pos) = self.queue.iter().position(|t| {
            if track.id != 0 {
                t.id == track.id
            } else {
                !track.path.is_empty() && t.path == track.path
            }
        }) {
            pos
        } else {
            let new_pos = self.queue.len();
            self.queue.push(track);
            self.shuffle_order.push(new_pos);
            self.shuffled_indices.push(new_pos);
            new_pos
        };
        if play_next {
            self.play_next(idx);
        } else {
            self.add_to_queue(idx);
        }
    }

    /// Remove a single item from the user queue by its position in `user_queue`.
    pub fn remove_from_user_queue(&mut self, queue_idx: usize) -> Option<usize> {
        if queue_idx < self.user_queue.len() {
            self.clear_prequeue_failure();
            self.user_queue.remove(queue_idx)
        } else {
            None
        }
    }

    /// Clear the entire user queue.
    pub fn clear_user_queue(&mut self) {
        self.user_queue.clear();
        self.clear_prequeue_failure();
    }

    /// Remove all tracks matching `should_remove` from the queue while keeping
    /// `current_index`, `shuffle_order`, `user_queue`, `history`, and `queue_pos` consistent.
    /// Stops or advances playback if the active track was removed.
    pub fn remove_tracks_where<F: Fn(&Track) -> bool>(&mut self, should_remove: F) -> bool {
        let mut new_index_map: Vec<Option<usize>> = Vec::with_capacity(self.queue.len());
        let mut next_idx = 0usize;
        let mut any_removed = false;

        for track in &self.queue {
            if should_remove(track) {
                new_index_map.push(None);
                any_removed = true;
            } else {
                new_index_map.push(Some(next_idx));
                next_idx += 1;
            }
        }

        if !any_removed {
            return false;
        }
        self.clear_prequeue_failure();

        // Check whether the active track is removed BEFORE mutating the queue
        let removed_active = self
            .current_index
            .is_some_and(|i| new_index_map.get(i).copied().flatten().is_none());

        // Filter queue entries
        let mut map_iter = new_index_map.iter();
        self.queue.retain(|_| map_iter.next().is_some_and(|m| m.is_some()));

        // Remap Tier 1 user queue and history
        self.user_queue = self
            .user_queue
            .iter()
            .filter_map(|&i| new_index_map.get(i).copied().flatten())
            .collect();
        self.history = self
            .history
            .iter()
            .filter_map(|&i| new_index_map.get(i).copied().flatten())
            .collect();

        // Remap Tier 2 shuffle/linear order and preserve relative cursor position
        let surviving_before_pos = self
            .shuffle_order
            .iter()
            .take(self.queue_pos)
            .filter(|&&i| new_index_map.get(i).copied().flatten().is_some())
            .count();

        self.shuffle_order = self
            .shuffle_order
            .iter()
            .filter_map(|&i| new_index_map.get(i).copied().flatten())
            .collect();
        self.shuffled_indices = self.shuffle_order.clone();

        if !removed_active {
            self.current_index = self
                .current_index
                .and_then(|i| new_index_map.get(i).copied().flatten());
            if let Some(curr) = self.current_index {
                self.queue_pos = self
                    .shuffle_order
                    .iter()
                    .position(|&x| x == curr)
                    .unwrap_or_else(|| {
                        surviving_before_pos.min(self.shuffle_order.len().saturating_sub(1))
                    });
            } else {
                self.queue_pos = 0;
            }
        } else {
            self.engine.stop();
            self.switch_to_local();

            if self.queue.is_empty() {
                self.current_index = None;
                self.queue_pos = 0;
            } else if let Some(next_user_idx) = self.user_queue.pop_front() {
                self.queue_pos = surviving_before_pos.min(self.shuffle_order.len().saturating_sub(1));
                self.play_index_internal(next_user_idx, false);
            } else if surviving_before_pos < self.shuffle_order.len() {
                self.queue_pos = surviving_before_pos;
                let next_play = self.shuffle_order[self.queue_pos];
                self.play_index_internal(next_play, false);
            } else if self.repeat == RepeatMode::All && !self.shuffle_order.is_empty() {
                self.queue_pos = 0;
                let next_play = self.shuffle_order[0];
                self.play_index_internal(next_play, false);
            } else {
                self.current_index = None;
                self.queue_pos = 0;
            }
        }

        true
    }

    pub fn remove_track_by_id(&mut self, track_id: i64) -> bool {
        self.remove_tracks_where(|t| t.id == track_id)
    }

    pub fn update_track_metadata_in_queue(
        &mut self,
        track_id: i64,
        title: &str,
        artist: &str,
        album: &str,
        has_art: bool,
    ) {
        for q in &mut self.queue {
            if q.id == track_id {
                q.title = title.to_string();
                q.artist = artist.to_string();
                q.album = album.to_string();
                q.has_art = has_art;
            }
        }
    }

    /// Returns a snapshot of the current queue state for UI display.
    pub fn get_queue_view(&self) -> QueueView<'_> {
        let now_playing = self.current_index.and_then(|idx| self.queue.get(idx));

        let next_in_queue: Vec<&Track> = self
            .user_queue
            .iter()
            .filter_map(|&idx| self.queue.get(idx))
            .collect();

        let next_from_playlist: Vec<&Track> = if self.shuffle_order.is_empty() {
            Vec::new()
        } else {
            let start = (self.queue_pos + 1).min(self.shuffle_order.len());
            self.shuffle_order[start..]
                .iter()
                .filter_map(|&idx| self.queue.get(idx))
                .collect()
        };

        QueueView {
            now_playing,
            next_in_queue,
            next_from_playlist,
        }
    }

    /// Returns a reference to the user queue for UI inspection.
    pub fn user_queue_indices(&self) -> &VecDeque<usize> {
        &self.user_queue
    }

    /// Returns the backward navigation history for UI inspection.
    pub fn playback_history(&self) -> &[usize] {
        &self.history
    }
}

/// Snapshot of the current playback queue state for UI display.
pub struct QueueView<'a> {
    pub now_playing: Option<&'a Track>,
    pub next_in_queue: Vec<&'a Track>,
    pub next_from_playlist: Vec<&'a Track>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_track(id: i64, title: &str) -> Track {
        Track {
            id,
            path: format!("C:/music/{}.flac", title),
            title: title.to_string(),
            artist: "Test Artist".to_string(),
            album: "Test Album".to_string(),
            album_artist: "Test Artist".to_string(),
            genre: "Ambient".to_string(),
            year: 2024,
            track_number: id as u32,
            duration_secs: 180.0,
            bitrate_kbps: 1411,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 10_000_000,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:/music".to_string(),
            added_at: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_load_queue_and_progression() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::Off;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];

        player.load_queue(tracks, 0);
        assert_eq!(player.queue.len(), 3);
        assert_eq!(player.current_index, Some(0));
        assert_eq!(player.current_track().unwrap().title, "Track 1");

        // Next advances to Track 2
        player.next();
        assert_eq!(player.current_index, Some(1));
        assert_eq!(player.current_track().unwrap().title, "Track 2");

        // Next advances to Track 3
        player.next();
        assert_eq!(player.current_index, Some(2));
        assert_eq!(player.current_track().unwrap().title, "Track 3");

        // Next at end with Repeat Off stops
        player.next();
        assert!(!player.engine.is_playing());

        // Previous from Track 3 goes back to Track 2 (via history)
        player.current_index = Some(2);
        player.queue_pos = 2;
        // Seed history so prev() can pop from it
        player.history.push(1);
        player.prev();
        assert_eq!(player.current_index, Some(1));
        assert_eq!(player.current_track().unwrap().title, "Track 2");
    }

    #[test]
    fn test_repeat_all_loops_queue() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::All;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
        ];

        player.load_queue(tracks, 1);
        assert_eq!(player.current_index, Some(1));

        // Next at end wraps to 0 (Repeat All)
        player.next();
        assert_eq!(player.current_index, Some(0));

        // Prev at 0 goes back to 1 via history (next() pushed 1 to history)
        player.prev();
        assert_eq!(player.current_index, Some(1));
    }

    #[test]
    fn test_shuffle_toggle_and_progression() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let tracks = vec![
            dummy_track(1, "A"),
            dummy_track(2, "B"),
            dummy_track(3, "C"),
            dummy_track(4, "D"),
        ];

        player.load_queue(tracks, 0);
        player.toggle_shuffle();
        assert!(player.shuffle);
        assert_eq!(player.shuffled_indices.len(), 4);
        assert_eq!(player.shuffled_indices[0], 0); // Active track kept at start of shuffle

        player.next();
        assert!(player.current_index.is_some());
        assert_ne!(player.current_index, Some(0));
    }

    #[test]
    fn test_cycle_repeat_modes() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.repeat = RepeatMode::Off;

        player.cycle_repeat();
        assert_eq!(player.repeat, RepeatMode::All);

        player.cycle_repeat();
        assert_eq!(player.repeat, RepeatMode::One);

        player.cycle_repeat();
        assert_eq!(player.repeat, RepeatMode::Off);
    }

    #[test]
    fn test_apply_custom_lyrics() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let tracks = vec![dummy_track(1, "Test Song")];
        player.load_queue(tracks, 0);

        let record = LrclibRecord {
            id: 999,
            name: None,
            track_name: "Test Song".to_string(),
            artist_name: "Test Artist".to_string(),
            album_name: None,
            duration: Some(180.0),
            instrumental: false,
            plain_lyrics: None,
            synced_lyrics: Some("[00:15.00] Custom lyrics test".to_string()),
        };

        player.apply_custom_lyrics(&record);
        assert!(player.lyrics.is_some());
        let lyrics = player.lyrics.as_ref().unwrap();
        assert!(lyrics.is_synced);
        assert_eq!(lyrics.lines[0].text, "Custom lyrics test");
        assert_eq!(lyrics.lines[0].timestamp_ms, 15000);
    }

    #[test]
    fn test_lyrics_stale_response_discarded_on_track_skip() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.lyrics_req_id = 1;
        player.is_loading_lyrics = true;

        // Simulate a stale background response arriving for request 1
        let stale_lyrics = crate::lyrics::lrc::Lyrics {
            lines: vec![crate::lyrics::lrc::LyricLine {
                timestamp_ms: 1000,
                text: "Stale song lyrics".to_string(),
            }],
            is_synced: true,
            source: "Test".to_string(),
        };
        let _ = player.lyrics_tx.send((1, Some(stale_lyrics)));

        // User rapidly skipped to track 2 (req_id bumped to 2)
        player.lyrics_req_id = 2;
        player.lyrics = None;

        // Process frame update
        player.update();

        // Stale lyrics from req 1 must be discarded and NOT overwrite current lyrics
        assert!(player.lyrics.is_none());

        // Now fresh response arrives for request 2
        let fresh_lyrics = crate::lyrics::lrc::Lyrics {
            lines: vec![crate::lyrics::lrc::LyricLine {
                timestamp_ms: 2000,
                text: "Fresh song lyrics".to_string(),
            }],
            is_synced: true,
            source: "Test".to_string(),
        };
        let _ = player.lyrics_tx.send((2, Some(fresh_lyrics)));
        player.update();

        // Fresh lyrics matching req_id 2 are accepted
        assert!(player.lyrics.is_some());
        assert_eq!(player.lyrics.as_ref().unwrap().lines[0].text, "Fresh song lyrics");
        assert!(!player.is_loading_lyrics);
    }

    #[test]
    fn test_auto_lyrics_loop_guard_prevents_repeated_fetch() {
        let mut cfg = AppConfig::default();
        cfg.lyrics.auto_fetch_lrclib = true;
        let mut player = PlayerController::new(&cfg);

        let track = dummy_track(7, "No Match Track");
        let cached_cand = LrclibCandidate {
            id: 777,
            track_name: "No Match Track".to_string(),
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

        // Pre-mark the track as already attempted (e.g. previous lookup found no auto-selectable match)
        player
            .attempted_online_lyrics
            .insert(track.path.clone(), vec![cached_cand]);

        let gen_before = player.lyrics_generation;
        player.load_lyrics_for_track(&track);

        // Must NOT spawn another online fetch automatically, and must restore cached picker candidates
        assert!(
            !player.is_loading_lyrics,
            "loop guard must prevent repeated automatic fetches for the same track"
        );
        assert_eq!(player.auto_lookup_candidates.len(), 1);
        assert_eq!(player.auto_lookup_candidates[0].id, 777);
        assert!(player.lyrics_generation > gen_before);
    }

    #[test]
    fn test_apply_audio_settings() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let settings = AudioSettings {
            output_device: "System default".to_string(),
            buffer_ms: 240,
            exclusive_mode: true,
            fade_pause_resume_ms: 300,
            crossfade_sec: 4.0,
            gapless_playback: false,
            volume_leveling: "smart_lufs".to_string(),
            smart_target_lufs: -16.0,
            ..Default::default()
        };

        player.apply_audio_settings(&settings);

        assert_eq!(player.engine.buffer_ms(), 240);
        assert!(player.engine.exclusive_mode());
        assert_eq!(player.engine.fade_pause_resume_ms(), 300);
        assert_eq!(player.engine.crossfade_sec(), 4.0);
        assert!(!player.engine.is_gapless());
        assert_eq!(player.engine.volume_leveling_mode(), "smart_lufs");
        assert_eq!(player.engine.smart_target_lufs(), -16.0);
    }

    #[test]
    fn test_player_play_pause_and_toggle_playback() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        assert!(!player.engine.is_paused());
        player.toggle_playback();
        player.play_pause();
    }

    #[test]
    fn test_peek_next_index_progression() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::Off;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];
        player.load_queue(tracks, 0);

        assert_eq!(player.peek_next_index(), Some(1));

        player.current_index = Some(1);
        player.queue_pos = 1;
        assert_eq!(player.peek_next_index(), Some(2));

        player.current_index = Some(2);
        player.queue_pos = 2;
        assert_eq!(player.peek_next_index(), None);

        player.repeat = RepeatMode::All;
        assert_eq!(player.peek_next_index(), Some(0));
    }

    #[test]
    fn test_player_controller_stream_routing_and_switching() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        // Initially local
        assert!(player.playback_source.is_local());
        assert!(!player.is_stream_active());
        assert_eq!(player.stream_provider_id(), None);
        assert!(player.active_stream_track.is_none());

        // Switch to stream
        let stream_track = StreamTrack::new(
            "stream_1",
            "Midnight City",
            "M83",
            "Hurry Up, We're Dreaming",
            243.0,
            None,
            "spotify:track:stream_1",
            "spotify",
        );
        player.switch_to_stream("spotify", Some(stream_track.clone()));
        assert!(!player.playback_source.is_local());
        assert!(player.is_stream_active());
        assert_eq!(player.stream_provider_id(), Some("spotify"));
        assert_eq!(player.active_stream_track.as_ref().unwrap().title, "Midnight City");

        // Switching back to local via switch_to_local
        player.switch_to_local();
        assert!(player.playback_source.is_local());
        assert!(!player.is_stream_active());
        assert!(player.active_stream_track.is_none());

        // Switch to stream again, then load_queue
        player.switch_to_stream("youtube", None);
        assert!(player.is_stream_active());

        let tracks = vec![dummy_track(1, "Local Track 1")];
        player.load_queue(tracks, 0);
        // Loading local queue automatically resets playback source to Local
        assert!(player.playback_source.is_local());
        assert!(!player.is_stream_active());
        assert!(player.active_stream_track.is_none());
    }

    #[test]
    fn test_player_controller_pending_stream_play_resolution() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        // Prepare hybrid queue: Track 0 is streaming, Track 1 is local
        let mut stream_track = dummy_track(0, "Spotify Stream Song");
        stream_track.path = "spotify:track:4cOdK2wGLETKBW3PvgPWqT".to_string();
        stream_track.format = "STREAM".to_string();
        stream_track.artist = "Rick Astley".to_string();

        let local_track = dummy_track(1, "Local Song");

        player.queue = vec![stream_track, local_track];
        player.shuffle_order = vec![0, 1];

        // Play streaming track (index 0)
        player.play_index(0);

        assert!(player.is_stream_active());
        assert_eq!(player.stream_provider_id(), Some("spotify"));
        assert!(player.active_stream_track.is_some());
        assert!(player.is_buffering_stream);
        assert_eq!(
            player.active_stream_track.as_ref().map(|t| t.title.as_str()),
            Some("Spotify Stream Song")
        );

        // Verify pending_stream_play is set and taken correctly
        assert!(player.pending_stream_play.is_some());
        let pending = player.take_pending_stream_play();
        assert!(pending.is_some());
        let (req_id, p) = pending.unwrap();
        assert!(req_id > 0);
        assert_eq!(p.id, "4cOdK2wGLETKBW3PvgPWqT");
        assert_eq!(p.title, "Spotify Stream Song");
        assert!(player.pending_stream_play.is_none());

        // Play local track (index 1)
        player.play_index(1);
        assert!(player.playback_source.is_local());
        assert!(!player.is_stream_active());
        assert!(player.active_stream_track.is_none());
        assert!(!player.is_buffering_stream);
        assert!(player.take_pending_stream_play().is_none());
    }

    fn dummy_track_with_artist(id: i64, title: &str, artist: &str) -> Track {
        let mut t = dummy_track(id, title);
        t.artist = artist.to_string();
        t
    }

    #[test]
    fn test_user_queue_add_and_play_next() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::Off;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
            dummy_track(4, "Track 4"),
        ];
        player.load_queue(tracks, 0);

        // Add Track 4 to queue (back of user queue)
        player.add_to_queue(3);
        // Play Next Track 3 (front of user queue)
        player.play_next(2);

        assert_eq!(player.user_queue_indices().len(), 2);
        assert_eq!(player.user_queue_indices()[0], 2);
        assert_eq!(player.user_queue_indices()[1], 3);

        // First next() should drain user queue front: Track 3 (index 2)
        player.next();
        assert_eq!(player.current_index, Some(2));
        assert_eq!(player.current_track().unwrap().title, "Track 3");
        assert_eq!(player.user_queue_indices().len(), 1);

        // Second next() should drain user queue: Track 4 (index 3)
        player.next();
        assert_eq!(player.current_index, Some(3));
        assert_eq!(player.current_track().unwrap().title, "Track 4");
        assert_eq!(player.user_queue_indices().len(), 0);

        // Third next() should resume playlist progression from queue_pos (which was 0 -> now 1)
        player.next();
        assert_eq!(player.current_index, Some(1));
        assert_eq!(player.current_track().unwrap().title, "Track 2");
    }

    #[test]
    fn test_user_queue_does_not_advance_queue_pos() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::Off;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];
        player.load_queue(tracks, 0);
        assert_eq!(player.queue_pos, 0);

        player.add_to_queue(2);
        player.next(); // Plays index 2 from user queue
        assert_eq!(player.current_index, Some(2));
        // queue_pos should still be 0 because it was a user queue item
        assert_eq!(player.queue_pos, 0);

        // Next item should be from shuffle_order / linear at queue_pos + 1 = 1
        player.next();
        assert_eq!(player.current_index, Some(1));
        assert_eq!(player.queue_pos, 1);
    }

    #[test]
    fn test_history_stack_and_prev() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::Off;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];
        player.load_queue(tracks, 0);

        // Advance to 1, then to 2
        player.next();
        assert_eq!(player.playback_history(), &[0]);
        player.next();
        assert_eq!(player.playback_history(), &[0, 1]);

        // Prev should pop 1 from history
        player.prev();
        assert_eq!(player.current_index, Some(1));
        assert_eq!(player.playback_history(), &[0]);

        // Prev should pop 0 from history
        player.prev();
        assert_eq!(player.current_index, Some(0));
        assert!(player.playback_history().is_empty());
    }

    #[test]
    fn test_history_bounded_at_100() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::All;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
        ];
        player.load_queue(tracks, 0);

        for _ in 0..150 {
            player.next();
        }

        assert_eq!(player.playback_history().len(), 100);
    }

    #[test]
    fn test_shuffle_artist_spread() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let tracks = vec![
            dummy_track_with_artist(1, "Song 1", "Artist A"),
            dummy_track_with_artist(2, "Song 2", "Artist A"),
            dummy_track_with_artist(3, "Song 3", "Artist B"),
            dummy_track_with_artist(4, "Song 4", "Artist A"),
            dummy_track_with_artist(5, "Song 5", "Artist C"),
        ];
        player.load_queue(tracks, 0);
        player.toggle_shuffle();

        assert!(player.shuffle);
        assert_eq!(player.shuffle_order.len(), 5);
        // Active track pinned at index 0
        assert_eq!(player.shuffle_order[0], 0);

        // Verify that not all Artist A tracks ended up clustered adjacent
        let mut adjacent_same_artist_count = 0;
        for i in 0..player.shuffle_order.len() - 1 {
            let a1 = &player.queue[player.shuffle_order[i]].artist;
            let a2 = &player.queue[player.shuffle_order[i + 1]].artist;
            if a1 == a2 {
                adjacent_same_artist_count += 1;
            }
        }
        // With 3 Artist A, 1 B, 1 C, smart spread should prevent clustering
        assert!(adjacent_same_artist_count <= 1);
    }

    #[test]
    fn test_shuffle_off_resumes_linear() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
            dummy_track(4, "Track 4"),
        ];
        player.load_queue(tracks, 0);
        player.toggle_shuffle();
        assert!(player.shuffle);

        // Force current to track 2
        player.play_index(2);
        assert_eq!(player.current_index, Some(2));

        // Toggle shuffle off
        player.toggle_shuffle();
        assert!(!player.shuffle);

        // Linear order should be 0..4, queue_pos should be 2
        assert_eq!(player.shuffle_order, vec![0, 1, 2, 3]);
        assert_eq!(player.queue_pos, 2);

        // Next should play index 3
        player.next();
        assert_eq!(player.current_index, Some(3));
    }

    #[test]
    fn test_play_index_syncs_queue_pos() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];
        player.load_queue(tracks, 0);

        player.play_index(2);
        assert_eq!(player.current_index, Some(2));
        assert_eq!(player.queue_pos, 2);
    }

    #[test]
    fn test_get_queue_view() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
            dummy_track(4, "Track 4"),
        ];
        player.load_queue(tracks, 0);

        player.add_to_queue(3);

        let view = player.get_queue_view();
        assert_eq!(view.now_playing.map(|t| t.title.as_str()), Some("Track 1"));
        assert_eq!(view.next_in_queue.len(), 1);
        assert_eq!(view.next_in_queue[0].title, "Track 4");
        // next_from_playlist should contain tracks 2 and 3 (indices 1 and 2, plus 3)
        assert_eq!(view.next_from_playlist.len(), 3);
        assert_eq!(view.next_from_playlist[0].title, "Track 2");
    }

    #[test]
    fn test_clear_and_remove_user_queue() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];
        player.load_queue(tracks, 0);

        player.add_to_queue(1);
        player.add_to_queue(2);
        assert_eq!(player.user_queue_indices().len(), 2);

        // Remove item at index 0
        let removed = player.remove_from_user_queue(0);
        assert_eq!(removed, Some(1));
        assert_eq!(player.user_queue_indices().len(), 1);
        assert_eq!(player.user_queue_indices()[0], 2);

        // Out of bounds remove
        assert_eq!(player.remove_from_user_queue(5), None);

        // Clear
        player.clear_user_queue();
        assert!(player.user_queue_indices().is_empty());
    }

    #[test]
    fn test_enqueue_track_existing_and_new() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
        ];
        player.load_queue(tracks, 0);

        // Enqueue existing track (track 2, index 1)
        player.enqueue_track(dummy_track(2, "Track 2"), false);
        assert_eq!(player.user_queue_indices().len(), 1);
        assert_eq!(player.user_queue_indices()[0], 1);
        assert_eq!(player.queue.len(), 2);

        // Enqueue brand new track (track 3)
        player.enqueue_track(dummy_track(3, "Track 3"), true);
        assert_eq!(player.queue.len(), 3);
        assert_eq!(player.user_queue_indices().len(), 2);
        // Play Next puts it at front
        assert_eq!(player.user_queue_indices()[0], 2);
        assert_eq!(player.user_queue_indices()[1], 1);
    }

    #[test]
    fn test_scoped_shuffle_to_active_playlist() {
        let cfg = AppConfig {
            shuffle: true,
            ..Default::default()
        };
        let mut player = PlayerController::new(&cfg);

        let pl_tracks = vec![
            dummy_track(10, "PL Track 1"),
            dummy_track(20, "PL Track 2"),
            dummy_track(30, "PL Track 3"),
            dummy_track(40, "PL Track 4"),
            dummy_track(50, "PL Track 5"),
        ];

        player.load_queue_with_context(Some("pl_ambient".to_string()), pl_tracks, 0);

        assert_eq!(player.active_playlist_id, Some("pl_ambient".to_string()));
        assert!(player.shuffle);
        assert_eq!(player.queue.len(), 5);
        assert_eq!(player.shuffle_order.len(), 5);
        assert_eq!(player.shuffle_order[0], 0);

        for &idx in &player.shuffle_order {
            assert!(idx < 5, "Index {} must be within playlist bounds 0..5", idx);
        }

        // Advance through all tracks; ensure none pull from outside the playlist
        for _ in 0..4 {
            player.next();
            let curr = player.current_index.expect("Must have active track");
            assert!(curr < 5);
        }
    }

    #[test]
    fn test_context_switching_different_playlist() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let pl1 = vec![dummy_track(1, "Track A"), dummy_track(2, "Track B")];
        player.load_queue_with_context(Some("pl_1".to_string()), pl1, 0);
        player.add_to_queue(1);
        assert_eq!(player.active_playlist_id, Some("pl_1".to_string()));
        assert_eq!(player.user_queue_indices().len(), 1);

        // Switch to playlist 2 with 4 tracks
        let pl2 = vec![
            dummy_track(10, "Track C"),
            dummy_track(20, "Track D"),
            dummy_track(30, "Track E"),
            dummy_track(40, "Track F"),
        ];
        player.play_track_in_playlist(Some("pl_2".to_string()), pl2, 1);

        assert_eq!(player.active_playlist_id, Some("pl_2".to_string()));
        assert_eq!(player.queue.len(), 4);
        assert_eq!(player.current_index, Some(1));
        assert_eq!(player.current_track().unwrap().title, "Track D");
        // Old user_queue must be cleared
        assert!(player.user_queue_indices().is_empty());
        assert_eq!(player.shuffle_order.len(), 4);
    }

    #[test]
    fn test_context_switching_same_playlist() {
        let cfg = AppConfig {
            shuffle: true,
            ..Default::default()
        };
        let mut player = PlayerController::new(&cfg);

        let pl1 = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
            dummy_track(4, "Track 4"),
        ];
        player.load_queue_with_context(Some("pl_lofi".to_string()), pl1.clone(), 0);
        let original_order = player.shuffle_order.clone();

        // Clicking track 2 in the same active playlist keeps the shuffle order intact
        player.play_track_in_playlist(Some("pl_lofi".to_string()), pl1, 2);

        assert_eq!(player.active_playlist_id, Some("pl_lofi".to_string()));
        assert_eq!(player.current_index, Some(2));
        assert_eq!(player.shuffle_order, original_order);
        // queue_pos should be synced to position of 2 in original_order
        let pos = player.shuffle_order.iter().position(|&x| x == 2).unwrap();
        assert_eq!(player.queue_pos, pos);
    }

    #[test]
    fn test_set_queue_paused_with_context_and_graceful_degradation() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let pl_tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];

        let mut user_q = VecDeque::new();
        user_q.push_back(1);

        // Out-of-bounds start_index (99) safely clamped to 2
        player.set_queue_paused_with_context(
            Some("pl_saved".to_string()),
            pl_tracks,
            99,
            true,
            Some(1),
            Some(user_q),
        );

        assert_eq!(player.active_playlist_id, Some("pl_saved".to_string()));
        assert_eq!(player.queue.len(), 3);
        assert_eq!(player.current_index, Some(2));
        assert!(player.shuffle);
        assert_eq!(player.user_queue_indices().len(), 1);
        assert_eq!(player.user_queue_indices()[0], 1);
        assert!(!player.engine.is_playing());

        // Empty tracks list gracefully degrades without panic
        player.set_queue_paused_with_context(Some("pl_deleted".to_string()), vec![], 0, false, None, None);
        assert_eq!(player.active_playlist_id, Some("pl_deleted".to_string()));
        assert!(player.queue.is_empty());
        assert_eq!(player.current_index, None);
    }

    #[test]
    fn test_peek_upcoming_tracks_user_queue_priority_fifo() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::Off;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
            dummy_track(4, "Track 4"),
            dummy_track(5, "Track 5"),
        ];
        player.load_queue(tracks, 0); // Currently at Track 1 (queue_pos = 0)

        // Add Track 5, then Track 3 to user_queue
        player.add_to_queue(4); // index 4 = Track 5
        player.add_to_queue(2); // index 2 = Track 3

        // Request 4 upcoming tracks:
        // FIFO order: Track 5, Track 3, then regular order from queue_pos + 1: Track 2, Track 3
        let peeked = player.peek_upcoming_tracks(4);
        assert_eq!(peeked.len(), 4);
        assert_eq!(peeked[0].title, "Track 5");
        assert_eq!(peeked[1].title, "Track 3");
        assert_eq!(peeked[2].title, "Track 2");
        assert_eq!(peeked[3].title, "Track 3");

        // Verify read-only: player state is not mutated
        assert_eq!(player.user_queue.len(), 2);
        assert_eq!(player.current_index, Some(0));
        assert_eq!(player.queue_pos, 0);

        // Count smaller than user_queue: only returns first count user_queue items
        let peeked_subset = player.peek_upcoming_tracks(1);
        assert_eq!(peeked_subset.len(), 1);
        assert_eq!(peeked_subset[0].title, "Track 5");

        // Safely skips invalid/out-of-bounds index in user_queue
        player.clear_user_queue();
        player.user_queue.push_back(999);
        player.user_queue.push_back(1);
        let peeked_invalid = player.peek_upcoming_tracks(2);
        assert_eq!(peeked_invalid.len(), 2);
        assert_eq!(peeked_invalid[0].title, "Track 2"); // index 1 from user_queue
        assert_eq!(peeked_invalid[1].title, "Track 2"); // queue_pos + 1 from regular order
    }

    #[test]
    fn test_peek_upcoming_tracks_shuffle_order() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = true;
        player.repeat = RepeatMode::Off;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
            dummy_track(4, "Track 4"),
        ];
        player.load_queue(tracks, 0);

        // Explicitly set a known shuffle order: [0, 3, 1, 2] (Track 1, Track 4, Track 2, Track 3)
        player.shuffle_order = vec![0, 3, 1, 2];
        player.queue_pos = 0; // At Track 1 (pos 0 in shuffle_order)

        let peeked = player.peek_upcoming_tracks(3);
        assert_eq!(peeked.len(), 3);
        assert_eq!(peeked[0].title, "Track 4"); // pos 1
        assert_eq!(peeked[1].title, "Track 2"); // pos 2
        assert_eq!(peeked[2].title, "Track 3"); // pos 3

        // Advance queue_pos to 1 (Track 4)
        player.queue_pos = 1;
        let peeked_mid = player.peek_upcoming_tracks(2);
        assert_eq!(peeked_mid.len(), 2);
        assert_eq!(peeked_mid[0].title, "Track 2");
        assert_eq!(peeked_mid[1].title, "Track 3");

        // At last pos (pos 3), with Repeat Off, upcoming should be empty
        player.queue_pos = 3;
        let peeked_end = player.peek_upcoming_tracks(2);
        assert!(peeked_end.is_empty());
    }

    #[test]
    fn test_peek_upcoming_tracks_repeat_all_wrap_around() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        player.repeat = RepeatMode::All;

        let tracks = vec![
            dummy_track(1, "Track 1"),
            dummy_track(2, "Track 2"),
            dummy_track(3, "Track 3"),
        ];
        player.load_queue(tracks, 1); // queue_pos = 1 (Track 2)

        // Request 4 tracks:
        // Starting from queue_pos + 1 = 2: Track 3
        // End reached, wraps around to pos 0: Track 1, then pos 1: Track 2
        // Total collected: 3 tracks (pos 2 already visited, prevents infinite loop)
        let peeked = player.peek_upcoming_tracks(4);
        assert_eq!(peeked.len(), 3);
        assert_eq!(peeked[0].title, "Track 3");
        assert_eq!(peeked[1].title, "Track 1");
        assert_eq!(peeked[2].title, "Track 2");

        // When queue_pos is at end (pos 2 = Track 3)
        player.queue_pos = 2;
        let peeked_end = player.peek_upcoming_tracks(3);
        assert_eq!(peeked_end.len(), 3);
        assert_eq!(peeked_end[0].title, "Track 1");
        assert_eq!(peeked_end[1].title, "Track 2");
        assert_eq!(peeked_end[2].title, "Track 3");

        // With RepeatMode::Off, at end returns empty
        player.repeat = RepeatMode::Off;
        let peeked_off = player.peek_upcoming_tracks(3);
        assert!(peeked_off.is_empty());
    }

    #[test]
    fn test_peek_upcoming_tracks_empty_and_single_track() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        // Case 1: Empty queue with Repeat All (must not crash or loop)
        player.repeat = RepeatMode::All;
        player.queue.clear();
        player.shuffle_order.clear();
        let peeked_empty = player.peek_upcoming_tracks(10);
        assert!(peeked_empty.is_empty());

        // Case 2: Count 0 on non-empty queue
        let tracks = vec![dummy_track(1, "Track 1")];
        player.load_queue(tracks, 0);
        let peeked_zero = player.peek_upcoming_tracks(0);
        assert!(peeked_zero.is_empty());

        // Case 3: Single track with Repeat All (must not infinite loop or panic)
        player.repeat = RepeatMode::All;
        let peeked_single = player.peek_upcoming_tracks(10);
        assert!(peeked_single.is_empty());

        // Case 4: Single track with user_queue entry (valid user_queue still honored)
        player.add_to_queue(0);
        let peeked_with_user_q = player.peek_upcoming_tracks(5);
        assert_eq!(peeked_with_user_q.len(), 1);
        assert_eq!(peeked_with_user_q[0].title, "Track 1");

        // Case 5: Single track with invalid user_queue index
        player.clear_user_queue();
        player.user_queue.push_back(50);
        let peeked_invalid_idx = player.peek_upcoming_tracks(5);
        assert!(peeked_invalid_idx.is_empty());
    }

    #[test]
    fn test_repeat_one_blocks_gapless_prequeue() {
        let mut cfg = AppConfig::default();
        cfg.audio.gapless_playback = true;
        cfg.audio.crossfade_sec = 0.0;
        let mut player = PlayerController::new(&cfg);

        let tracks = vec![dummy_track(1, "Track 1"), dummy_track(2, "Track 2")];
        player.load_queue(tracks, 0);

        player.repeat = RepeatMode::Off;
        assert!(player.should_prequeue_gapless());

        player.repeat = RepeatMode::All;
        assert!(player.should_prequeue_gapless());

        player.repeat = RepeatMode::One;
        assert!(!player.should_prequeue_gapless());
    }

    #[test]
    fn test_local_track_setup_resets_stream_state() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let stream_track = StreamTrack::new(
            "stream_1",
            "Stream Song",
            "Stream Artist",
            "Stream Album",
            180.0,
            None,
            "spotify:track:stream_1",
            "spotify",
        );
        player.switch_to_stream("spotify", Some(stream_track));
        player.is_buffering_stream = true;
        assert!(player.is_stream_active());

        let local = dummy_track(10, "Local Song");
        player.apply_local_track_setup(&local);

        assert!(player.playback_source.is_local());
        assert!(!player.is_stream_active());
        assert!(player.active_stream_track.is_none());
        assert!(!player.is_buffering_stream);
        assert!(player.pending_stream_play.is_none());
    }

    #[test]
    fn test_remove_track_before_at_and_after_current_index() {
        let cfg = AppConfig::default();

        // 1. Remove track BEFORE current_index (linear)
        let mut player = PlayerController::new(&cfg);
        player.shuffle = false;
        let tracks = vec![
            dummy_track(10, "T0"),
            dummy_track(20, "T1"),
            dummy_track(30, "T2"),
            dummy_track(40, "T3"),
        ];
        player.load_queue(tracks.clone(), 2); // current = index 2 (id 30)
        player.user_queue = VecDeque::from(vec![3, 0]);
        player.history = vec![0, 1];

        assert!(player.remove_track_by_id(10)); // removes index 0
        assert_eq!(player.queue.len(), 3);
        assert_eq!(player.current_index, Some(1)); // shifted 2 -> 1 (still id 30)
        assert_eq!(player.current_track().unwrap().id, 30);
        assert_eq!(player.queue_pos, 1);
        assert_eq!(player.shuffle_order, vec![0, 1, 2]);
        assert_eq!(player.user_queue, VecDeque::from(vec![2]));
        assert_eq!(player.history, vec![0]);

        // 2. Remove track AFTER current_index (shuffled)
        let mut player2 = PlayerController::new(&cfg);
        player2.load_queue(tracks.clone(), 1); // current = index 1 (id 20)
        player2.shuffle = true;
        player2.shuffle_order = vec![1, 3, 0, 2];
        player2.queue_pos = 0;
        player2.user_queue = VecDeque::from(vec![2, 3]);

        assert!(player2.remove_track_by_id(40)); // removes index 3
        assert_eq!(player2.current_index, Some(1));
        assert_eq!(player2.current_track().unwrap().id, 20);
        assert_eq!(player2.shuffle_order, vec![1, 0, 2]);
        assert_eq!(player2.queue_pos, 0);
        assert_eq!(player2.user_queue, VecDeque::from(vec![2]));

        // 3. Remove AT current_index -> advances cleanly to next track
        let mut player3 = PlayerController::new(&cfg);
        player3.shuffle = false;
        player3.load_queue(tracks, 1); // current = index 1 (id 20)
        assert!(player3.remove_track_by_id(20));
        assert_eq!(player3.queue.len(), 3);
        assert_eq!(player3.current_index, Some(1)); // old index 2 (id 30) shifted to 1
        assert_eq!(player3.current_track().unwrap().id, 30);
        assert_eq!(player3.queue_pos, 1);

        // Removing the last remaining current track stops playback cleanly
        assert!(player3.remove_track_by_id(30));
        assert_eq!(player3.current_track().unwrap().id, 40);
        assert!(player3.remove_track_by_id(40));
        // Only index 0 (id 10) remains after queue_pos; with Repeat Off, stops cleanly
        assert_eq!(player3.current_index, None);
    }

    #[test]
    fn test_ab_loop_state_transitions_swap_and_track_autoclear() {
        let mut loop_state = AbLoopState::default();
        assert_eq!(loop_state, AbLoopState::Off);

        loop_state.set_a(10_000);
        assert_eq!(loop_state, AbLoopState::PointA(10_000));

        // Rejects span < 250 ms
        assert!(loop_state.set_b(10_100).is_err());
        assert_eq!(loop_state, AbLoopState::PointA(10_000));

        // Swaps cleanly when B < A
        assert_eq!(loop_state.set_b(4_000), Ok((4_000, 10_000)));
        assert_eq!(
            loop_state,
            AbLoopState::Active {
                a_ms: 4_000,
                b_ms: 10_000
            }
        );

        loop_state.clear();
        assert_eq!(loop_state, AbLoopState::Off);

        // Verify track switch on PlayerController auto-clears ab_loop & blocks gapless prequeue
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let tracks = vec![dummy_track(1, "One"), dummy_track(2, "Two")];
        player.load_queue(tracks, 0);
        player.ab_loop.set_a(2_000);
        assert!(player.ab_loop.set_b(8_000).is_ok());
        assert!(!player.should_prequeue_gapless());

        player.play_index(1);
        assert_eq!(player.ab_loop, AbLoopState::Off);
    }

    #[test]
    fn test_prequeue_failure_guard_prevents_repeated_retries_and_clears_on_change() {
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut t1 = dummy_track(1, "Current");
        t1.path = "nonexistent_current_track_for_guard_test.flac".to_string();
        let mut t2 = dummy_track(2, "Missing Next");
        t2.path = "nonexistent_next_track_for_guard_test.flac".to_string();
        let mut t3 = dummy_track(3, "Another Next");
        t3.path = "nonexistent_third_track_for_guard_test.flac".to_string();

        player.load_queue(vec![t1, t2.clone(), t3.clone()], 0);
        assert!(player.prequeue_failed_for_path.is_none());

        // First attempt on missing next track fails and records the path guard
        assert!(!player.try_prequeue_upcoming_track());
        assert_eq!(
            player.prequeue_failed_for_path.as_deref(),
            Some(Path::new(&t2.path))
        );

        // Subsequent attempt on the same missing upcoming track is skipped immediately
        assert!(!player.try_prequeue_upcoming_track());
        assert_eq!(
            player.prequeue_failed_for_path.as_deref(),
            Some(Path::new(&t2.path))
        );

        // Queueing a different track next clears the stale failure guard
        player.play_next(2);
        assert!(player.prequeue_failed_for_path.is_none());

        // Failing on the new upcoming track updates the guard to the new path
        assert!(!player.try_prequeue_upcoming_track());
        assert_eq!(
            player.prequeue_failed_for_path.as_deref(),
            Some(Path::new(&t3.path))
        );

        // Changing repeat/shuffle/track clears the guard
        player.cycle_repeat();
        assert!(player.prequeue_failed_for_path.is_none());
    }
}
