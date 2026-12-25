use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VisualizerStyle {
    Bars,
    Mirror,
    Radial,
    Scope,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AudioSettings {
    pub output_device: String,
    pub audio_output_device: Option<String>,
    pub exclusive_mode: bool,
    pub wasapi_exclusive: bool,
    // shortcut: hidden from Settings UI until cpal BufferSize configuration is wired;
    // kept in config for backwards-compatible deserialization.
    pub buffer_ms: u32,
    pub gapless_playback: bool,
    pub crossfade_sec: f32,
    #[serde(default = "default_true")]
    pub crossfade_skip_same_album: bool,
    pub fade_pause_resume_ms: u32,
    pub volume_leveling: String,
    // shortcut: hidden from Settings UI until runtime EBU R128 loudness measurement is implemented;
    // kept in config for backwards-compatible deserialization.
    pub smart_target_lufs: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            output_device: "System default".to_string(),
            audio_output_device: None,
            exclusive_mode: false,
            wasapi_exclusive: false,
            buffer_ms: 120,
            gapless_playback: true,
            crossfade_sec: 0.0,
            crossfade_skip_same_album: true,
            fade_pause_resume_ms: 180,
            volume_leveling: "off".to_string(),
            smart_target_lufs: -14.0,
        }
    }
}

impl AudioSettings {
    pub const BUFFER_MIN_MS: u32 = 20;
    pub const BUFFER_MAX_MS: u32 = 500;
    pub const CROSSFADE_MIN_SEC: f32 = 0.0;
    pub const CROSSFADE_MAX_SEC: f32 = 12.0;
    pub const FADE_PAUSE_RESUME_MIN_MS: u32 = 0;
    pub const FADE_PAUSE_RESUME_MAX_MS: u32 = 500;
    pub const SMART_LUFS_MIN: f32 = -24.0;
    pub const SMART_LUFS_MAX: f32 = -9.0;
    pub const VOLUME_LEVELING_MODES: [&'static str; 4] = ["off", "rg_track", "rg_album", "smart_lufs"];

    /// Returns the explicit output device name, or `None` when System Default is active.
    pub fn resolved_output_device(&self) -> Option<&str> {
        if let Some(ref dev) = self.audio_output_device {
            let trimmed = dev.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("System default") {
                return Some(trimmed);
            }
        }
        let legacy = self.output_device.trim();
        if legacy.is_empty() || legacy.eq_ignore_ascii_case("System default") {
            None
        } else {
            Some(legacy)
        }
    }

    /// Returns the legacy string representation ("System default" or explicit device name).
    pub fn display_output_device(&self) -> &str {
        self.resolved_output_device().unwrap_or("System default")
    }

    /// Updates both `audio_output_device` and legacy `output_device` in sync.
    pub fn set_output_device(&mut self, device: Option<String>) {
        let cleaned = device.and_then(|d| {
            let t = d.trim().to_string();
            if t.is_empty() || t.eq_ignore_ascii_case("System default") {
                None
            } else {
                Some(t)
            }
        });
        self.output_device = cleaned
            .clone()
            .unwrap_or_else(|| "System default".to_string());
        self.audio_output_device = cleaned;
    }

    pub fn is_exclusive_enabled(&self) -> bool {
        self.wasapi_exclusive || self.exclusive_mode
    }

    pub fn set_exclusive_enabled(&mut self, enabled: bool) {
        self.wasapi_exclusive = enabled;
        self.exclusive_mode = enabled;
    }

    /// Reconciles legacy (`output_device`, `exclusive_mode`) and new alias fields on load.
    pub fn sync_aliases(&mut self) {
        if self.audio_output_device.is_none() {
            let legacy = self.output_device.trim();
            if !legacy.is_empty() && !legacy.eq_ignore_ascii_case("System default") {
                self.audio_output_device = Some(legacy.to_string());
            }
        }
        self.output_device = self
            .audio_output_device
            .clone()
            .filter(|d| !d.trim().is_empty() && !d.trim().eq_ignore_ascii_case("System default"))
            .unwrap_or_else(|| "System default".to_string());
        if self.wasapi_exclusive != self.exclusive_mode {
            let combined = self.wasapi_exclusive || self.exclusive_mode;
            self.wasapi_exclusive = combined;
            self.exclusive_mode = combined;
        }
    }
}

// shortcut: Equalizer UI tab is hidden until an active 10-band biquad DSP filter graph
// is wired into AudioEngine; kept on AppConfig for backwards-compatible deserialization.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct EqualizerSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands: [f32; 10],
    pub preset: String,
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands: [0.0; 10],
            preset: "Flat".to_string(),
        }
    }
}

impl EqualizerSettings {
    pub const BAND_MIN_DB: f32 = -12.0;
    pub const BAND_MAX_DB: f32 = 12.0;
    pub const PREAMP_MIN_DB: f32 = -12.0;
    pub const PREAMP_MAX_DB: f32 = 12.0;
    pub const FREQUENCIES: [&'static str; 10] = [
        "32Hz", "64Hz", "125Hz", "250Hz", "500Hz", "1kHz", "2kHz", "4kHz", "8kHz", "16kHz",
    ];
    pub const PRESETS: [&'static str; 5] = ["Flat", "Bass Boost", "Vocal", "Harman", "V-Shape"];

    pub fn apply_preset(&mut self, preset_name: &str) {
        match preset_name {
            "Flat" => {
                self.bands = [0.0; 10];
                self.preamp_db = 0.0;
                self.preset = "Flat".to_string();
            }
            "Bass Boost" => {
                self.bands = [5.5, 4.5, 3.2, 1.8, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0];
                self.preamp_db = -2.5;
                self.preset = "Bass Boost".to_string();
            }
            "Vocal" => {
                self.bands = [-1.5, -1.0, 0.0, 1.5, 3.5, 4.0, 2.5, 1.0, 0.0, -1.0];
                self.preamp_db = 0.0;
                self.preset = "Vocal".to_string();
            }
            "Harman" => {
                self.bands = [4.5, 3.5, 2.0, 0.5, 0.0, 0.5, 1.5, 2.5, 2.0, 1.0];
                self.preamp_db = -1.5;
                self.preset = "Harman".to_string();
            }
            "V-Shape" => {
                self.bands = [5.0, 3.5, 1.0, -1.5, -2.5, -2.0, -0.5, 1.5, 3.5, 4.5];
                self.preamp_db = -2.0;
                self.preset = "V-Shape".to_string();
            }
            "Custom" => {
                self.preset = "Custom".to_string();
            }
            other => {
                self.preset = other.to_string();
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverlayAnchor {
    #[default]
    BottomRight,
    BottomLeft,
    Center,
}

impl OverlayAnchor {
    pub fn as_str(&self) -> &'static str {
        match self {
            OverlayAnchor::BottomRight => "BottomRight",
            OverlayAnchor::BottomLeft => "BottomLeft",
            OverlayAnchor::Center => "Center",
        }
    }

    pub fn from_str_value(val: &str) -> Self {
        match val {
            "BottomLeft" => OverlayAnchor::BottomLeft,
            "Center" => OverlayAnchor::Center,
            _ => OverlayAnchor::BottomRight,
        }
    }

    pub fn default_normalized_pos(self) -> (f32, f32) {
        match self {
            OverlayAnchor::BottomLeft => (0.0, 1.0),
            OverlayAnchor::Center => (0.5, 1.0),
            OverlayAnchor::BottomRight => (1.0, 1.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WallpaperFit {
    #[default]
    Cover,
    Contain,
}

impl WallpaperFit {
    pub fn as_str(&self) -> &'static str {
        match self {
            WallpaperFit::Cover => "Cover",
            WallpaperFit::Contain => "Contain",
        }
    }

    pub fn from_str_value(val: &str) -> Self {
        match val {
            "Contain" => WallpaperFit::Contain,
            _ => WallpaperFit::Cover,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct TerminalColorOverrides {
    pub canvas_bg: Option<[u8; 3]>,
    pub player_bar_bg: Option<[u8; 3]>,
    pub accent: Option<[u8; 3]>,
    pub border: Option<[u8; 3]>,
    pub text_primary: Option<[u8; 3]>,
}

impl TerminalColorOverrides {
    pub fn is_empty(&self) -> bool {
        self.canvas_bg.is_none()
            && self.player_bar_bg.is_none()
            && self.accent.is_none()
            && self.border.is_none()
            && self.text_primary.is_none()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct LyricsColorOverrides {
    pub active_color: Option<[u8; 3]>,
    pub upcoming_color: Option<[u8; 3]>,
    pub inactive_color: Option<[u8; 3]>,
}

impl LyricsColorOverrides {
    pub fn is_empty(&self) -> bool {
        self.active_color.is_none()
            && self.upcoming_color.is_none()
            && self.inactive_color.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AsciiStyle {
    #[default]
    Off,
    Subtle,
}

impl AsciiStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            AsciiStyle::Off => "off",
            AsciiStyle::Subtle => "subtle",
        }
    }

    pub fn from_str_value(val: &str) -> Self {
        match val.trim().to_ascii_lowercase().as_str() {
            "subtle" => AsciiStyle::Subtle,
            _ => AsciiStyle::Off,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme: String,
    pub accent_color: [u8; 3],
    pub glass_opacity: f32,
    pub compact_sidebar: bool,
    pub show_spectrum_default: bool,
    pub close_to_tray: bool,
    #[serde(default)]
    pub ascii_style: AsciiStyle,
    pub overlay_enabled: bool,
    pub overlay_image_path: Option<PathBuf>,
    pub overlay_opacity: f32,
    pub overlay_scale: f32,
    pub overlay_anchor: OverlayAnchor,
    pub overlay_pos_x: Option<f32>,
    pub overlay_pos_y: Option<f32>,
    pub overlay_in_full_ui: bool,
    pub cli_wallpaper_enabled: bool,
    pub cli_wallpaper_path: Option<PathBuf>,
    pub cli_wallpaper_dim: f32,
    pub cli_wallpaper_fit: WallpaperFit,
    pub cli_show_header_title: bool,
    pub terminal_colors: TerminalColorOverrides,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "Eclipse".to_string(),
            accent_color: [179, 136, 255],
            glass_opacity: 0.85,
            compact_sidebar: false,
            show_spectrum_default: true,
            close_to_tray: true,
            ascii_style: AsciiStyle::Off,
            overlay_enabled: false,
            overlay_image_path: None,
            overlay_opacity: 0.95,
            overlay_scale: 1.0,
            overlay_anchor: OverlayAnchor::BottomRight,
            overlay_pos_x: None,
            overlay_pos_y: None,
            overlay_in_full_ui: false,
            cli_wallpaper_enabled: false,
            cli_wallpaper_path: None,
            cli_wallpaper_dim: 0.60,
            cli_wallpaper_fit: WallpaperFit::Cover,
            cli_show_header_title: false,
            terminal_colors: TerminalColorOverrides::default(),
        }
    }
}

impl AppearanceSettings {
    pub fn resolved_overlay_pos(&self) -> (f32, f32) {
        let (def_x, def_y) = self.overlay_anchor.default_normalized_pos();
        (
            self.overlay_pos_x.unwrap_or(def_x),
            self.overlay_pos_y.unwrap_or(def_y),
        )
    }

    pub fn matched_overlay_snap(&self) -> Option<OverlayAnchor> {
        let (x, y) = self.resolved_overlay_pos();
        [
            OverlayAnchor::BottomLeft,
            OverlayAnchor::Center,
            OverlayAnchor::BottomRight,
        ]
        .into_iter()
        .find(|anchor| {
            let (ax, ay) = anchor.default_normalized_pos();
            (x - ax).abs() <= 0.015 && (y - ay).abs() <= 0.015
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlbumsFilter {
    #[default]
    Albums,
    Singles,
    All,
}

impl AlbumsFilter {
    pub const OPTIONS: [(&'static str, &'static str); 3] = [
        ("Albums", "Albums"),
        ("Singles", "Singles"),
        ("All", "All"),
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            AlbumsFilter::Albums => "Albums",
            AlbumsFilter::Singles => "Singles",
            AlbumsFilter::All => "All",
        }
    }

    pub fn from_str_value(val: &str) -> Self {
        match val {
            "Singles" => AlbumsFilter::Singles,
            "All" => AlbumsFilter::All,
            _ => AlbumsFilter::Albums,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlbumSort {
    #[default]
    MostTracks,
    TitleAz,
    ArtistAz,
    RecentlyAdded,
}

impl AlbumSort {
    pub const OPTIONS: [(&'static str, &'static str); 4] = [
        ("MostTracks", "Most Tracks"),
        ("TitleAz", "Title A-Z"),
        ("ArtistAz", "Artist A-Z"),
        ("RecentlyAdded", "Recently Added"),
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            AlbumSort::MostTracks => "MostTracks",
            AlbumSort::TitleAz => "TitleAz",
            AlbumSort::ArtistAz => "ArtistAz",
            AlbumSort::RecentlyAdded => "RecentlyAdded",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            AlbumSort::MostTracks => "Most Tracks",
            AlbumSort::TitleAz => "Title A-Z",
            AlbumSort::ArtistAz => "Artist A-Z",
            AlbumSort::RecentlyAdded => "Recently Added",
        }
    }

    pub fn from_str_value(val: &str) -> Self {
        match val {
            "TitleAz" => AlbumSort::TitleAz,
            "ArtistAz" => AlbumSort::ArtistAz,
            "RecentlyAdded" => AlbumSort::RecentlyAdded,
            _ => AlbumSort::MostTracks,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArtistsFilter {
    #[default]
    All,
    MultiTrack,
}

impl ArtistsFilter {
    pub const OPTIONS: [(&'static str, &'static str); 2] = [
        ("All", "All"),
        ("MultiTrack", "2+ Tracks"),
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ArtistsFilter::All => "All",
            ArtistsFilter::MultiTrack => "MultiTrack",
        }
    }

    pub fn from_str_value(val: &str) -> Self {
        match val {
            "MultiTrack" => ArtistsFilter::MultiTrack,
            _ => ArtistsFilter::All,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArtistSort {
    #[default]
    MostTracks,
    NameAz,
    RecentlyAdded,
}

impl ArtistSort {
    pub const OPTIONS: [(&'static str, &'static str); 3] = [
        ("MostTracks", "Most Tracks"),
        ("NameAz", "Name A-Z"),
        ("RecentlyAdded", "Recently Added"),
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ArtistSort::MostTracks => "MostTracks",
            ArtistSort::NameAz => "NameAz",
            ArtistSort::RecentlyAdded => "RecentlyAdded",
        }
    }

    pub fn from_str_value(val: &str) -> Self {
        match val {
            "NameAz" => ArtistSort::NameAz,
            "RecentlyAdded" => ArtistSort::RecentlyAdded,
            _ => ArtistSort::MostTracks,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct LibrarySettings {
    pub music_folders: Vec<String>,
    pub scan_on_startup: bool,
    pub ignore_short_clips: bool,
    pub write_genre_tags_to_files: bool,
    pub albums_filter: AlbumsFilter,
    pub albums_sort: AlbumSort,
    pub artists_filter: ArtistsFilter,
    pub artists_sort: ArtistSort,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            music_folders: default_music_folders(),
            scan_on_startup: true,
            ignore_short_clips: false,
            write_genre_tags_to_files: false,
            albums_filter: AlbumsFilter::default(),
            albums_sort: AlbumSort::default(),
            artists_filter: ArtistsFilter::default(),
            artists_sort: ArtistSort::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct LyricsSettings {
    pub auto_fetch_lrclib: bool,
    pub save_lrc_locally: bool,
    pub synced_autoscroll: bool,
    pub lyrics_font_size: f32,
    pub word_sync_estimate: bool,
    pub global_lyrics_offset_ms: i64,
    pub lyrics_colors: LyricsColorOverrides,
}

impl Default for LyricsSettings {
    fn default() -> Self {
        Self {
            auto_fetch_lrclib: true,
            save_lrc_locally: true,
            synced_autoscroll: true,
            lyrics_font_size: 18.0,
            word_sync_estimate: true,
            global_lyrics_offset_ms: 0,
            lyrics_colors: LyricsColorOverrides::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct StreamingSettings {
    pub show_spotify: bool,
    pub enable_streaming: bool,
    pub preferred_download_format: String,
    /// Optional path to a Netscape-format `cookies.txt` file passed to `yt-dlp --cookies`.
    #[serde(default)]
    pub ytdlp_cookies_path: Option<String>,
}

impl Default for StreamingSettings {
    fn default() -> Self {
        Self {
            show_spotify: true,
            enable_streaming: false,
            preferred_download_format: "M4A".to_string(),
            ytdlp_cookies_path: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ShortcutsSettings {
    pub play_pause: String,
    pub next_track: String,
    pub prev_track: String,
    pub volume_up: String,
    pub volume_down: String,
    pub mute: String,
    pub search: String,
    pub toggle_sidebar: String,
    pub toggle_fullscreen: String,
    pub toggle_lyrics: String,
}

impl Default for ShortcutsSettings {
    fn default() -> Self {
        Self {
            play_pause: "Space".to_string(),
            next_track: "Ctrl+Right".to_string(),
            prev_track: "Ctrl+Left".to_string(),
            volume_up: "Ctrl+Up".to_string(),
            volume_down: "Ctrl+Down".to_string(),
            mute: "M".to_string(),
            search: "Ctrl+F".to_string(),
            toggle_sidebar: "Ctrl+B".to_string(),
            toggle_fullscreen: "F11".to_string(),
            toggle_lyrics: "L".to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct PipSettings {
    pub enabled: bool,
    pub show_desktop_lyrics: bool,
    pub pos_x: Option<f32>,
    pub pos_y: Option<f32>,
    pub click_through: bool,
}

impl Default for PipSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            show_desktop_lyrics: true,
            pos_x: None,
            pos_y: None,
            click_through: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    // Top-level fields maintained for backwards compatibility
    pub theme: String,
    pub accent_color: [u8; 3],
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub music_folders: Vec<String>,
    pub visualizer_style: VisualizerStyle,
    pub visualizer_bands: usize,
    pub lyrics_offset_ms: i64,
    pub glass_opacity: f32,
    pub scan_on_startup: bool,
    pub check_for_updates_on_startup: bool,
    pub resume_session: bool,
    pub last_played_track_id: Option<i64>,
    pub last_played_position_secs: f64,
    // Playback and Queue State Persistence
    pub active_playlist_id: Option<String>,
    pub queue_current_index: Option<usize>,
    pub queue_is_shuffled: bool,
    pub queue_pos: usize,
    pub user_queue: Vec<usize>,

    // Modular settings sub-structs
    pub audio: AudioSettings,
    pub equalizer: EqualizerSettings,
    pub appearance: AppearanceSettings,
    pub library: LibrarySettings,
    pub lyrics: LyricsSettings,
    pub streaming: StreamingSettings,
    pub shortcuts: ShortcutsSettings,
    #[serde(default)]
    pub keybindings: KeybindingsConfig,
    pub pip: PipSettings,
    #[serde(default)]
    pub plugins: PluginSettings,
    #[serde(default)]
    pub fullscreen: FullscreenConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenBackground {
    #[default]
    BlurredCover,
    AmbientGradient,
    SolidDark,
}

impl FullscreenBackground {
    pub const ALL: [Self; 3] = [Self::BlurredCover, Self::AmbientGradient, Self::SolidDark];

    pub fn label(self) -> &'static str {
        match self {
            Self::BlurredCover => "Blurred Cover",
            Self::AmbientGradient => "Ambient Gradient",
            Self::SolidDark => "Solid Dark",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenAccentMode {
    #[default]
    AdaptiveCover,
    ThemeAccent,
    FrostedSlate,
}

impl FullscreenAccentMode {
    pub const ALL: [Self; 3] = [Self::AdaptiveCover, Self::ThemeAccent, Self::FrostedSlate];

    pub fn label(self) -> &'static str {
        match self {
            Self::AdaptiveCover => "Adaptive (Cover)",
            Self::ThemeAccent => "Theme Accent",
            Self::FrostedSlate => "Frosted Slate",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenClockPosition {
    Off,
    #[default]
    AboveCover,
    BottomRight,
}

impl FullscreenClockPosition {
    pub const ALL: [Self; 3] = [Self::Off, Self::AboveCover, Self::BottomRight];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::AboveCover => "Above Cover",
            Self::BottomRight => "Bottom Right",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenLyricsAlign {
    #[default]
    Left,
    Center,
}

impl FullscreenLyricsAlign {
    pub const ALL: [Self; 2] = [Self::Left, Self::Center];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenVolumeMode {
    Off,
    #[default]
    Always,
    Hover,
}

impl FullscreenVolumeMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Always, Self::Hover];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Always => "Always",
            Self::Hover => "Hover",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenBlurIntensity {
    Soft,
    #[default]
    Medium,
    Deep,
}

impl FullscreenBlurIntensity {
    pub const ALL: [Self; 3] = [Self::Soft, Self::Medium, Self::Deep];

    pub fn label(self) -> &'static str {
        match self {
            Self::Soft => "Soft",
            Self::Medium => "Medium",
            Self::Deep => "Deep",
        }
    }

    pub fn sigma(self) -> f32 {
        match self {
            Self::Soft => 3.2,
            Self::Medium => 6.0,
            Self::Deep => 11.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FullscreenConfig {
    pub background: FullscreenBackground,
    pub blur_intensity: FullscreenBlurIntensity,
    pub accent_mode: FullscreenAccentMode,
    pub show_lyrics: bool,
    pub show_next_song: bool,
    pub fade_animation: bool,
    pub auto_hide_top_controls: bool,
    pub clock_position: FullscreenClockPosition,
    pub lyrics_align: FullscreenLyricsAlign,
    pub enable_progress_bar: bool,
    pub enable_controller: bool,
    pub use_advanced_controller: bool,
    pub volume_controller: FullscreenVolumeMode,
}

impl Default for FullscreenConfig {
    fn default() -> Self {
        Self {
            background: FullscreenBackground::BlurredCover,
            blur_intensity: FullscreenBlurIntensity::Medium,
            accent_mode: FullscreenAccentMode::AdaptiveCover,
            show_lyrics: true,
            show_next_song: true,
            fade_animation: true,
            auto_hide_top_controls: true,
            clock_position: FullscreenClockPosition::AboveCover,
            lyrics_align: FullscreenLyricsAlign::Left,
            enable_progress_bar: true,
            enable_controller: true,
            use_advanced_controller: true,
            volume_controller: FullscreenVolumeMode::Always,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PluginSettings {
    pub disabled_plugin_ids: Vec<String>,
    pub active_theme_plugin_id: Option<String>,
    pub active_visualizer_plugin_id: Option<String>,
    pub active_dsp_plugin_ids: Vec<String>,
    pub trusted_native_plugin_ids: HashMap<String, String>,
    pub dsp_bypass_all: bool,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum ShortcutAction {
    PlayPause,
    NextTrack,
    PreviousTrack,
    SeekForward,
    SeekBackward,
    VolumeUp,
    VolumeDown,
    Mute,
    ToggleShuffle,
    CycleRepeat,
    FocusSearch,
    ToggleSidebar,
    ToggleFullscreen,
    ToggleLyrics,
    ToggleMiniPlayer,
    ToggleCliMode,
    QuitApp,
}

impl ShortcutAction {
    pub const ALL: [ShortcutAction; 17] = [
        ShortcutAction::PlayPause,
        ShortcutAction::NextTrack,
        ShortcutAction::PreviousTrack,
        ShortcutAction::SeekForward,
        ShortcutAction::SeekBackward,
        ShortcutAction::VolumeUp,
        ShortcutAction::VolumeDown,
        ShortcutAction::Mute,
        ShortcutAction::ToggleShuffle,
        ShortcutAction::CycleRepeat,
        ShortcutAction::FocusSearch,
        ShortcutAction::ToggleSidebar,
        ShortcutAction::ToggleFullscreen,
        ShortcutAction::ToggleLyrics,
        ShortcutAction::ToggleMiniPlayer,
        ShortcutAction::ToggleCliMode,
        ShortcutAction::QuitApp,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ShortcutAction::PlayPause => "Play / Pause",
            ShortcutAction::NextTrack => "Next Track",
            ShortcutAction::PreviousTrack => "Previous Track",
            ShortcutAction::SeekForward => "Seek Forward (+5s)",
            ShortcutAction::SeekBackward => "Seek Backward (-5s)",
            ShortcutAction::VolumeUp => "Volume Up",
            ShortcutAction::VolumeDown => "Volume Down",
            ShortcutAction::Mute => "Mute Audio",
            ShortcutAction::ToggleShuffle => "Toggle Shuffle",
            ShortcutAction::CycleRepeat => "Cycle Repeat",
            ShortcutAction::FocusSearch => "Focus Search",
            ShortcutAction::ToggleSidebar => "Toggle Sidebar",
            ShortcutAction::ToggleFullscreen => "Toggle Fullscreen",
            ShortcutAction::ToggleLyrics => "Toggle Lyrics",
            ShortcutAction::ToggleMiniPlayer => "Toggle Mini Player",
            ShortcutAction::ToggleCliMode => "Toggle Terminal Mode",
            ShortcutAction::QuitApp => "Quit Eclipse",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            ShortcutAction::PlayPause => "Toggle track playback or resume paused track",
            ShortcutAction::NextTrack => "Skip forward to next track in queue",
            ShortcutAction::PreviousTrack => "Return to previous track or track start",
            ShortcutAction::SeekForward => "Seek forward 5 seconds",
            ShortcutAction::SeekBackward => "Seek backward 5 seconds",
            ShortcutAction::VolumeUp => "Increase master output volume by 5%",
            ShortcutAction::VolumeDown => "Decrease master output volume by 5%",
            ShortcutAction::Mute => "Toggle master audio output mute",
            ShortcutAction::ToggleShuffle => "Randomize queue playback order",
            ShortcutAction::CycleRepeat => "Switch between Off, Repeat All, and Repeat One",
            ShortcutAction::FocusSearch => "Highlight top global search bar",
            ShortcutAction::ToggleSidebar => "Collapse or expand left navigation sidebar",
            ShortcutAction::ToggleFullscreen => "Enter or exit cinematic fullscreen view",
            ShortcutAction::ToggleLyrics => "Open or toggle lyrics visibility",
            ShortcutAction::ToggleMiniPlayer => "Open or close floating mini player",
            ShortcutAction::ToggleCliMode => "Switch between Terminal view and Full UI on terminal themes",
            ShortcutAction::QuitApp => "Save state and exit Eclipse",
        }
    }

    pub fn allow_when_typing(&self) -> bool {
        matches!(self, ShortcutAction::FocusSearch | ShortcutAction::QuitApp)
    }

    pub fn default_binding(&self) -> KeyBinding {
        match self {
            ShortcutAction::PlayPause => KeyBinding::new("Space", false, false, false),
            ShortcutAction::NextTrack => KeyBinding::new("Right", true, false, false),
            ShortcutAction::PreviousTrack => KeyBinding::new("Left", true, false, false),
            ShortcutAction::SeekForward => KeyBinding::new("Right", false, false, false),
            ShortcutAction::SeekBackward => KeyBinding::new("Left", false, false, false),
            ShortcutAction::VolumeUp => KeyBinding::new("Up", false, false, false),
            ShortcutAction::VolumeDown => KeyBinding::new("Down", false, false, false),
            ShortcutAction::Mute => KeyBinding::new("M", false, false, false),
            ShortcutAction::ToggleShuffle => KeyBinding::new("S", false, false, false),
            ShortcutAction::CycleRepeat => KeyBinding::new("R", false, false, false),
            ShortcutAction::FocusSearch => KeyBinding::new("K", true, false, false),
            ShortcutAction::ToggleSidebar => KeyBinding::new("B", true, false, false),
            ShortcutAction::ToggleFullscreen => KeyBinding::new("F11", false, false, false),
            ShortcutAction::ToggleLyrics => KeyBinding::new("L", false, false, false),
            ShortcutAction::ToggleMiniPlayer => KeyBinding::new("M", true, true, false),
            ShortcutAction::ToggleCliMode => KeyBinding::new("T", true, true, false),
            ShortcutAction::QuitApp => KeyBinding::new("Q", true, false, false),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct KeyBinding {
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyBinding {
    pub fn new(key: &str, ctrl: bool, shift: bool, alt: bool) -> Self {
        Self {
            key: key.to_string(),
            ctrl,
            shift,
            alt,
        }
    }

    pub fn unbound() -> Self {
        Self::default()
    }

    pub fn is_unbound(&self) -> bool {
        self.key.trim().is_empty()
    }

    pub fn modifier_count(&self) -> u8 {
        (self.ctrl as u8) + (self.shift as u8) + (self.alt as u8)
    }

    /// Formats the shortcut strictly with modifiers first (e.g. `Ctrl + Shift + M`, `Ctrl + Right`, `Space`).
    pub fn display_label(&self) -> String {
        if self.is_unbound() {
            return "Unbound".to_string();
        }
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(self.key.trim());
        parts.join(" + ")
    }

    pub fn matches_modifiers(&self, mods: egui::Modifiers) -> bool {
        let ctrl_down = mods.ctrl || mods.command;
        ctrl_down == self.ctrl && mods.shift == self.shift && mods.alt == self.alt
    }

    pub fn egui_key(&self) -> Option<egui::Key> {
        use egui::Key;
        match self.key.trim().to_ascii_lowercase().as_str() {
            "a" => Some(Key::A),
            "b" => Some(Key::B),
            "c" => Some(Key::C),
            "d" => Some(Key::D),
            "e" => Some(Key::E),
            "f" => Some(Key::F),
            "g" => Some(Key::G),
            "h" => Some(Key::H),
            "i" => Some(Key::I),
            "j" => Some(Key::J),
            "k" => Some(Key::K),
            "l" => Some(Key::L),
            "m" => Some(Key::M),
            "n" => Some(Key::N),
            "o" => Some(Key::O),
            "p" => Some(Key::P),
            "q" => Some(Key::Q),
            "r" => Some(Key::R),
            "s" => Some(Key::S),
            "t" => Some(Key::T),
            "u" => Some(Key::U),
            "v" => Some(Key::V),
            "w" => Some(Key::W),
            "x" => Some(Key::X),
            "y" => Some(Key::Y),
            "z" => Some(Key::Z),
            "0" => Some(Key::Num0),
            "1" => Some(Key::Num1),
            "2" => Some(Key::Num2),
            "3" => Some(Key::Num3),
            "4" => Some(Key::Num4),
            "5" => Some(Key::Num5),
            "6" => Some(Key::Num6),
            "7" => Some(Key::Num7),
            "8" => Some(Key::Num8),
            "9" => Some(Key::Num9),
            "f1" => Some(Key::F1),
            "f2" => Some(Key::F2),
            "f3" => Some(Key::F3),
            "f4" => Some(Key::F4),
            "f5" => Some(Key::F5),
            "f6" => Some(Key::F6),
            "f7" => Some(Key::F7),
            "f8" => Some(Key::F8),
            "f9" => Some(Key::F9),
            "f10" => Some(Key::F10),
            "f11" => Some(Key::F11),
            "f12" => Some(Key::F12),
            "space" => Some(Key::Space),
            "enter" => Some(Key::Enter),
            "tab" => Some(Key::Tab),
            "backspace" => Some(Key::Backspace),
            "delete" => Some(Key::Delete),
            "insert" => Some(Key::Insert),
            "home" => Some(Key::Home),
            "end" => Some(Key::End),
            "pageup" => Some(Key::PageUp),
            "pagedown" => Some(Key::PageDown),
            "up" | "arrowup" => Some(Key::ArrowUp),
            "down" | "arrowdown" => Some(Key::ArrowDown),
            "left" | "arrowleft" => Some(Key::ArrowLeft),
            "right" | "arrowright" => Some(Key::ArrowRight),
            "plus" | "=" => Some(Key::Plus),
            "minus" | "-" => Some(Key::Minus),
            "comma" | "," => Some(Key::Comma),
            "period" | "." => Some(Key::Period),
            "slash" | "/" => Some(Key::Slash),
            "backslash" | "\\" => Some(Key::Backslash),
            "[" => Some(Key::OpenBracket),
            "]" => Some(Key::CloseBracket),
            ";" => Some(Key::Semicolon),
            "'" => Some(Key::Quote),
            "`" => Some(Key::Backtick),
            _ => None,
        }
    }

    pub fn from_egui_key(key: egui::Key) -> Option<&'static str> {
        use egui::Key;
        match key {
            Key::A => Some("A"),
            Key::B => Some("B"),
            Key::C => Some("C"),
            Key::D => Some("D"),
            Key::E => Some("E"),
            Key::F => Some("F"),
            Key::G => Some("G"),
            Key::H => Some("H"),
            Key::I => Some("I"),
            Key::J => Some("J"),
            Key::K => Some("K"),
            Key::L => Some("L"),
            Key::M => Some("M"),
            Key::N => Some("N"),
            Key::O => Some("O"),
            Key::P => Some("P"),
            Key::Q => Some("Q"),
            Key::R => Some("R"),
            Key::S => Some("S"),
            Key::T => Some("T"),
            Key::U => Some("U"),
            Key::V => Some("V"),
            Key::W => Some("W"),
            Key::X => Some("X"),
            Key::Y => Some("Y"),
            Key::Z => Some("Z"),
            Key::Num0 => Some("0"),
            Key::Num1 => Some("1"),
            Key::Num2 => Some("2"),
            Key::Num3 => Some("3"),
            Key::Num4 => Some("4"),
            Key::Num5 => Some("5"),
            Key::Num6 => Some("6"),
            Key::Num7 => Some("7"),
            Key::Num8 => Some("8"),
            Key::Num9 => Some("9"),
            Key::F1 => Some("F1"),
            Key::F2 => Some("F2"),
            Key::F3 => Some("F3"),
            Key::F4 => Some("F4"),
            Key::F5 => Some("F5"),
            Key::F6 => Some("F6"),
            Key::F7 => Some("F7"),
            Key::F8 => Some("F8"),
            Key::F9 => Some("F9"),
            Key::F10 => Some("F10"),
            Key::F11 => Some("F11"),
            Key::F12 => Some("F12"),
            Key::Space => Some("Space"),
            Key::Enter => Some("Enter"),
            Key::Tab => Some("Tab"),
            Key::Backspace => Some("Backspace"),
            Key::Delete => Some("Delete"),
            Key::Insert => Some("Insert"),
            Key::Home => Some("Home"),
            Key::End => Some("End"),
            Key::PageUp => Some("PageUp"),
            Key::PageDown => Some("PageDown"),
            Key::ArrowUp => Some("Up"),
            Key::ArrowDown => Some("Down"),
            Key::ArrowLeft => Some("Left"),
            Key::ArrowRight => Some("Right"),
            Key::Plus => Some("="),
            Key::Minus => Some("-"),
            Key::Comma => Some(","),
            Key::Period => Some("."),
            Key::Slash => Some("/"),
            Key::Backslash => Some("\\"),
            Key::OpenBracket => Some("["),
            Key::CloseBracket => Some("]"),
            Key::Semicolon => Some(";"),
            Key::Quote => Some("'"),
            Key::Backtick => Some("`"),
            _ => None,
        }
    }

    pub fn from_event(key: egui::Key, mods: egui::Modifiers) -> Option<Self> {
        let name = Self::from_egui_key(key)?;
        Some(Self::new(name, mods.ctrl || mods.command, mods.shift, mods.alt))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct KeybindingsConfig {
    pub bindings: std::collections::BTreeMap<ShortcutAction, KeyBinding>,
}

impl KeybindingsConfig {
    pub fn get(&self, action: ShortcutAction) -> Option<KeyBinding> {
        match self.bindings.get(&action) {
            None => Some(action.default_binding()),
            Some(b) if b.is_unbound() => None,
            Some(b) => Some(b.clone()),
        }
    }

    pub fn set(&mut self, action: ShortcutAction, binding: Option<KeyBinding>) {
        match binding {
            None => {
                self.bindings.insert(action, KeyBinding::unbound());
            }
            Some(b) if b.is_unbound() => {
                self.bindings.insert(action, KeyBinding::unbound());
            }
            Some(b) if b == action.default_binding() => {
                self.bindings.remove(&action);
            }
            Some(b) => {
                self.bindings.insert(action, b);
            }
        }
    }

    pub fn reset(&mut self, action: ShortcutAction) {
        self.bindings.remove(&action);
    }

    pub fn reset_all(&mut self) {
        self.bindings.clear();
    }

    pub fn is_modified(&self, action: ShortcutAction) -> bool {
        self.bindings.contains_key(&action)
    }

    pub fn has_any_modified(&self) -> bool {
        !self.bindings.is_empty()
    }

    pub fn find_conflict(&self, action: ShortcutAction, candidate: &KeyBinding) -> Option<ShortcutAction> {
        if candidate.is_unbound() {
            return None;
        }
        let cand_key = candidate.egui_key()?;
        for other in ShortcutAction::ALL {
            if other == action {
                continue;
            }
            if let Some(other_b) = self.get(other) {
                if other_b.egui_key() == Some(cand_key)
                    && other_b.ctrl == candidate.ctrl
                    && other_b.shift == candidate.shift
                    && other_b.alt == candidate.alt
                {
                    return Some(other);
                }
            }
        }
        None
    }
}

pub type AppSettings = AppConfig;

pub fn default_music_folders() -> Vec<String> {
    let mut folders = Vec::new();
    if let Some(user_dirs) = dirs_home() {
        let music = user_dirs.join("Music");
        if music.exists() {
            folders.push(music.to_string_lossy().to_string());
        }
    }
    folders
}

impl Default for AppConfig {
    fn default() -> Self {
        let folders = default_music_folders();
        let theme = "Eclipse".to_string();
        let accent_color = [179, 136, 255]; // Radiant Neon Violet #b388ff (Purple Glass)
        let glass_opacity = 0.85;
        let scan_on_startup = true;

        Self {
            theme: theme.clone(),
            accent_color,
            volume: 0.8,
            muted: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            music_folders: folders.clone(),
            visualizer_style: VisualizerStyle::Bars,
            visualizer_bands: 48,
            lyrics_offset_ms: 0,
            glass_opacity,
            scan_on_startup,
            check_for_updates_on_startup: true,
            resume_session: true,
            last_played_track_id: None,
            last_played_position_secs: 0.0,
            active_playlist_id: None,
            queue_current_index: None,
            queue_is_shuffled: false,
            queue_pos: 0,
            user_queue: Vec::new(),

            audio: AudioSettings::default(),
            equalizer: EqualizerSettings::default(),
            appearance: AppearanceSettings {
                theme,
                accent_color,
                glass_opacity,
                ..AppearanceSettings::default()
            },
            library: LibrarySettings {
                music_folders: folders,
                scan_on_startup,
                ..LibrarySettings::default()
            },
            lyrics: LyricsSettings::default(),
            streaming: StreamingSettings::default(),
            shortcuts: ShortcutsSettings::default(),
            keybindings: KeybindingsConfig::default(),
            pip: PipSettings::default(),
            plugins: PluginSettings::default(),
            fullscreen: FullscreenConfig::default(),
        }
    }
}

#[cfg(test)]
pub struct TestTempDir(PathBuf);

#[cfg(test)]
impl TestTempDir {
    pub fn new(prefix: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "eclipse_{prefix}_{}_{}_{}",
            std::process::id(),
            id,
            nanos
        ));
        let _ = fs::create_dir_all(&dir);
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
pub fn app_data_dir() -> PathBuf {
    use std::sync::OnceLock;
    static TEST_APP_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = TEST_APP_DATA_DIR.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let d = std::env::temp_dir().join(format!(
            "eclipse_test_appdata_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::create_dir_all(&d);
        d
    });
    let _ = fs::create_dir_all(dir);
    dir.clone()
}

#[cfg(not(test))]
pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(dirs_home)
        .unwrap_or_else(|| PathBuf::from("."));
    let eclipse_dir = base.join("Eclipse");
    let umbra_dir = base.join("Umbra");

    // Seamless migration from legacy Umbra directory if Eclipse doesn't exist yet
    if !eclipse_dir.exists() && umbra_dir.exists() {
        let _ = fs::create_dir_all(&eclipse_dir);
        for item in ["settings.json", "config.json", "library.db"] {
            let src = umbra_dir.join(item);
            let dst = eclipse_dir.join(item);
            if src.is_file() && !dst.exists() {
                let _ = fs::copy(&src, &dst);
            }
        }
    } else {
        let _ = fs::create_dir_all(&eclipse_dir);
    }
    eclipse_dir
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
}

/// Enumerates active audio render devices cleanly without mutating playback state.
pub fn list_output_devices() -> Vec<AudioDeviceInfo> {
    let mut result: Vec<AudioDeviceInfo> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        if let Some(devs) = list_wasapi_render_devices() {
            return devs;
        }
    }

    let host = cpal::default_host();
    let default_name = host
        .default_output_device()
        .and_then(|d| d.name().ok());
    if let Ok(output_devices) = host.output_devices() {
        for device in output_devices {
            if let Ok(name) = device.name() {
                if !result.iter().any(|d| d.name == name) {
                    let is_default = default_name.as_deref() == Some(name.as_str());
                    result.push(AudioDeviceInfo { name, is_default });
                }
            }
        }
    }
    result
}

#[cfg(target_os = "windows")]
fn list_wasapi_render_devices() -> Option<Vec<AudioDeviceInfo>> {
    let _ = wasapi::initialize_mta();
    let enumerator = wasapi::DeviceEnumerator::new().ok()?;
    let default_id = enumerator
        .get_default_device(wasapi::Direction::Render)
        .ok()
        .and_then(|d| d.get_id().ok());
    let collection = enumerator
        .get_device_collection(wasapi::Direction::Render)
        .ok()?;

    let mut out = Vec::new();
    for dev in (&collection).into_iter().flatten() {
        if let Ok(name) = dev.get_friendlyname() {
            if name.trim().is_empty() {
                continue;
            }
            let id = dev.get_id().ok();
            let is_default = default_id.is_some() && id == default_id;
            if !out.iter().any(|existing: &AudioDeviceInfo| existing.name == name) {
                out.push(AudioDeviceInfo { name, is_default });
            }
        }
    }
    Some(out)
}

pub fn list_audio_devices() -> Vec<String> {
    let mut devices = vec!["System default".to_string()];
    for dev in list_output_devices() {
        if !devices.contains(&dev.name) {
            devices.push(dev.name);
        }
    }
    devices
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        app_data_dir().join("settings.json")
    }

    pub fn normalize(&mut self) {
        // If loading config with previous [255, 178, 92] default, normalize to [179, 136, 255]
        if self.accent_color == [255, 178, 92] || self.appearance.accent_color == [255, 178, 92] {
            self.accent_color = [179, 136, 255];
            self.appearance.accent_color = [179, 136, 255];
        }

        // Synchronize appearance
        if self.appearance.theme != "Eclipse" && self.theme == "Eclipse" {
            self.theme = self.appearance.theme.clone();
        } else {
            self.appearance.theme = self.theme.clone();
        }

        if self.appearance.accent_color != [179, 136, 255] && self.accent_color == [179, 136, 255] {
            self.accent_color = self.appearance.accent_color;
        } else {
            self.appearance.accent_color = self.accent_color;
        }

        if (self.appearance.glass_opacity - 0.85).abs() > 0.001 && (self.glass_opacity - 0.85).abs() <= 0.001 {
            self.glass_opacity = self.appearance.glass_opacity;
        } else {
            self.appearance.glass_opacity = self.glass_opacity;
        }

        // Synchronize library
        if !self.music_folders.is_empty() && self.library.music_folders.is_empty() {
            self.library.music_folders = self.music_folders.clone();
        } else if !self.library.music_folders.is_empty() && self.music_folders.is_empty() {
            self.music_folders = self.library.music_folders.clone();
        } else {
            self.library.music_folders = self.music_folders.clone();
        }
        self.library.scan_on_startup = self.scan_on_startup;
        self.audio.sync_aliases();
    }

    pub fn load() -> Self {
        Self::load_or_recover_from_path(&Self::config_path())
    }

    pub fn load_or_recover_from_path(path: &Path) -> Self {
        if path.exists() {
            match fs::read_to_string(path) {
                Ok(content) => match serde_json::from_str::<AppConfig>(&content) {
                    Ok(mut cfg) => {
                        let old_accent = cfg.accent_color;
                        cfg.normalize();
                        if old_accent == [255, 178, 92] {
                            let _ = cfg.save_to_path(path);
                        }
                        return cfg;
                    }
                    Err(e) => {
                        eprintln!(
                            "[WARN] Corrupt config at '{}': {}. Backing up before resetting to defaults.",
                            path.display(),
                            e
                        );
                        Self::backup_corrupt_file(path);
                    }
                },
                Err(e) => {
                    eprintln!(
                        "[WARN] Unreadable config at '{}': {}. Backing up before resetting to defaults.",
                        path.display(),
                        e
                    );
                    Self::backup_corrupt_file(path);
                }
            }
        }
        let default_cfg = Self::default();
        let _ = default_cfg.save_to_path(path);
        default_cfg
    }

    fn backup_corrupt_file(path: &Path) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "settings.json".to_string());
        let backup_path = path.with_file_name(format!("{file_name}.corrupt.{ts}.bak"));
        if fs::rename(path, &backup_path).is_err() {
            let _ = fs::copy(path, &backup_path);
        }
    }

    pub fn save(&self) -> Result<(), std::io::Error> {
        self.save_to_path(&Self::config_path())
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), std::io::Error> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut to_save = self.clone();
        to_save.normalize();
        let json = serde_json::to_string_pretty(&to_save)?;

        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "settings.json".to_string());
        let tmp_path = path.with_file_name(format!("{file_name}.tmp.{}.{seq}", std::process::id()));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_result
    }

    pub fn load_from_path(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let content = fs::read_to_string(path)?;
        let mut cfg: AppConfig = serde_json::from_str(&content)?;
        cfg.normalize();
        Ok(cfg)
    }

    pub fn set_theme(&mut self, theme: impl Into<String>) {
        let t = theme.into();
        self.theme = t.clone();
        self.appearance.theme = t;
        self.plugins.active_theme_plugin_id = None;
    }

    pub fn set_theme_plugin(&mut self, plugin_id: impl Into<String>) {
        self.plugins.active_theme_plugin_id = Some(plugin_id.into());
    }

    pub fn set_visualizer_plugin(&mut self, plugin_id: Option<String>) {
        self.plugins.active_visualizer_plugin_id = plugin_id;
    }

    pub fn is_dsp_plugin_active(&self, id: &str) -> bool {
        self.plugins
            .active_dsp_plugin_ids
            .iter()
            .any(|a| a.eq_ignore_ascii_case(id))
    }

    pub fn set_dsp_plugin_active(&mut self, id: &str, active: bool) {
        if active {
            if !self.is_dsp_plugin_active(id) {
                self.plugins.active_dsp_plugin_ids.push(id.to_string());
            }
        } else {
            self.plugins
                .active_dsp_plugin_ids
                .retain(|a| !a.eq_ignore_ascii_case(id));
        }
    }

    pub fn is_native_plugin_trusted(&self, id: &str, sha256_hex: &str) -> bool {
        let key = id.to_ascii_lowercase();
        self.plugins
            .trusted_native_plugin_ids
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == key)
            .is_some_and(|(_, saved)| saved.eq_ignore_ascii_case(sha256_hex.trim()))
    }

    pub fn trust_native_plugin(&mut self, id: &str, sha256_hex: impl Into<String>) {
        let key = id.to_ascii_lowercase();
        self.plugins
            .trusted_native_plugin_ids
            .retain(|k, _| k.to_ascii_lowercase() != key);
        self.plugins
            .trusted_native_plugin_ids
            .insert(key, sha256_hex.into().to_ascii_lowercase());
    }

    pub fn revoke_native_plugin_trust(&mut self, id: &str) {
        let key = id.to_ascii_lowercase();
        self.plugins
            .trusted_native_plugin_ids
            .retain(|k, _| k.to_ascii_lowercase() != key);
    }

    pub fn is_plugin_enabled(&self, id: &str) -> bool {
        !self
            .plugins
            .disabled_plugin_ids
            .iter()
            .any(|d| d.eq_ignore_ascii_case(id))
    }

    pub fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        if enabled {
            self.plugins
                .disabled_plugin_ids
                .retain(|d| !d.eq_ignore_ascii_case(id));
        } else {
            if !self
                .plugins
                .disabled_plugin_ids
                .iter()
                .any(|d| d.eq_ignore_ascii_case(id))
            {
                self.plugins.disabled_plugin_ids.push(id.to_string());
            }
            if self
                .plugins
                .active_theme_plugin_id
                .as_deref()
                .is_some_and(|active| active.eq_ignore_ascii_case(id))
            {
                self.plugins.active_theme_plugin_id = None;
            }
            if self
                .plugins
                .active_visualizer_plugin_id
                .as_deref()
                .is_some_and(|active| active.eq_ignore_ascii_case(id))
            {
                self.plugins.active_visualizer_plugin_id = None;
            }
            self.plugins
                .active_dsp_plugin_ids
                .retain(|active| !active.eq_ignore_ascii_case(id));
        }
    }

    pub fn set_accent_color(&mut self, rgb: [u8; 3]) {
        self.accent_color = rgb;
        self.appearance.accent_color = rgb;
    }

    pub fn set_glass_opacity(&mut self, opacity: f32) {
        self.glass_opacity = opacity;
        self.appearance.glass_opacity = opacity;
    }

    pub fn set_music_folders(&mut self, folders: Vec<String>) {
        self.music_folders = folders.clone();
        self.library.music_folders = folders;
    }

    pub fn set_close_to_tray(&mut self, enabled: bool) {
        self.appearance.close_to_tray = enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_app_config_values() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.theme, "Eclipse");
        assert_eq!(cfg.accent_color, [179, 136, 255]);
        assert_eq!(cfg.volume, 0.8);
        assert!(!cfg.muted);
        assert!(!cfg.shuffle);
        assert_eq!(cfg.repeat, RepeatMode::Off);
        assert_eq!(cfg.visualizer_style, VisualizerStyle::Bars);
        assert_eq!(cfg.visualizer_bands, 48);
        assert_eq!(cfg.lyrics_offset_ms, 0);
        assert!((cfg.glass_opacity - 0.85).abs() < 1e-6);
        assert!(cfg.scan_on_startup);
        assert!(cfg.check_for_updates_on_startup);
        assert!(cfg.resume_session);

        // Sub-structs
        assert_eq!(cfg.audio.output_device, "System default");
        assert!(!cfg.audio.exclusive_mode);
        assert_eq!(cfg.audio.buffer_ms, 120);
        assert!(cfg.audio.gapless_playback);
        assert!((cfg.audio.crossfade_sec - 0.0).abs() < 1e-6);
        assert_eq!(cfg.audio.fade_pause_resume_ms, 180);
        assert_eq!(cfg.audio.volume_leveling, "off");
        assert!((cfg.audio.smart_target_lufs - (-14.0)).abs() < 1e-6);

        assert!(!cfg.equalizer.enabled);
        assert!((cfg.equalizer.preamp_db - 0.0).abs() < 1e-6);
        assert_eq!(cfg.equalizer.bands, [0.0; 10]);
        assert_eq!(cfg.equalizer.preset, "Flat");

        assert_eq!(cfg.appearance.theme, "Eclipse");
        assert_eq!(cfg.appearance.accent_color, [179, 136, 255]);
        assert!((cfg.appearance.glass_opacity - 0.85).abs() < 1e-6);
        assert!(!cfg.appearance.compact_sidebar);
        assert!(cfg.appearance.show_spectrum_default);
        assert!(cfg.appearance.close_to_tray);
        assert!(!cfg.appearance.overlay_enabled);
        assert_eq!(cfg.appearance.overlay_image_path, None);
        assert!((cfg.appearance.overlay_opacity - 0.95).abs() < 1e-6);
        assert!((cfg.appearance.overlay_scale - 1.0).abs() < 1e-6);
        assert_eq!(cfg.appearance.overlay_anchor, OverlayAnchor::BottomRight);
        assert!(!cfg.appearance.overlay_in_full_ui);

        assert!(cfg.library.scan_on_startup);
        assert!(!cfg.library.ignore_short_clips);

        assert!(cfg.lyrics.auto_fetch_lrclib);
        assert!(cfg.lyrics.save_lrc_locally);
        assert!(cfg.lyrics.synced_autoscroll);
        assert!((cfg.lyrics.lyrics_font_size - 18.0).abs() < 1e-6);

        assert!(cfg.streaming.show_spotify);
        assert!(!cfg.streaming.enable_streaming);

        assert_eq!(cfg.shortcuts.play_pause, "Space");
        assert_eq!(cfg.shortcuts.next_track, "Ctrl+Right");
        assert_eq!(cfg.shortcuts.prev_track, "Ctrl+Left");
        assert_eq!(cfg.shortcuts.volume_up, "Ctrl+Up");
        assert_eq!(cfg.shortcuts.volume_down, "Ctrl+Down");
        assert_eq!(cfg.shortcuts.mute, "M");
        assert_eq!(cfg.shortcuts.search, "Ctrl+F");
        assert_eq!(cfg.shortcuts.toggle_sidebar, "Ctrl+B");
        assert_eq!(cfg.shortcuts.toggle_fullscreen, "F11");
        assert_eq!(cfg.shortcuts.toggle_lyrics, "L");

        assert!(!cfg.pip.enabled);
        assert!(cfg.pip.show_desktop_lyrics);
        assert_eq!(cfg.pip.pos_x, None);
        assert_eq!(cfg.pip.pos_y, None);
        assert!(!cfg.pip.click_through);
    }

    #[test]
    fn test_equalizer_presets() {
        let mut eq = EqualizerSettings::default();
        assert_eq!(eq.preset, "Flat");

        eq.apply_preset("Bass Boost");
        assert_eq!(eq.preset, "Bass Boost");
        assert!(eq.bands[0] > 4.0);
        assert!(eq.preamp_db < 0.0);

        eq.apply_preset("Vocal");
        assert_eq!(eq.preset, "Vocal");
        assert!(eq.bands[5] > 3.0);

        eq.apply_preset("Harman");
        assert_eq!(eq.preset, "Harman");
        assert!(eq.bands[0] > 3.0);

        eq.apply_preset("V-Shape");
        assert_eq!(eq.preset, "V-Shape");
        assert!(eq.bands[0] > 3.0);
        assert!(eq.bands[4] < 0.0);
        assert!(eq.bands[9] > 3.0);

        let bands_before = eq.bands;
        eq.apply_preset("Custom");
        assert_eq!(eq.preset, "Custom");
        assert_eq!(eq.bands, bands_before);

        eq.apply_preset("Flat");
        assert_eq!(eq.preset, "Flat");
        assert_eq!(eq.bands, [0.0; 10]);
        assert_eq!(eq.preamp_db, 0.0);
    }

    #[test]
    fn test_serialization_round_trip() {
        let mut cfg = AppConfig::default();
        cfg.audio.buffer_ms = 250;
        cfg.equalizer.enabled = true;
        cfg.equalizer.apply_preset("Harman");
        cfg.appearance.compact_sidebar = true;
        cfg.lyrics.lyrics_font_size = 20.0;
        cfg.streaming.enable_streaming = true;
        cfg.pip.enabled = true;
        cfg.pip.show_desktop_lyrics = false;
        cfg.pip.pos_x = Some(240.0);
        cfg.pip.pos_y = Some(180.0);
        cfg.pip.click_through = true;
        cfg.active_playlist_id = Some("playlist_42".to_string());
        cfg.queue_current_index = Some(3);
        cfg.queue_is_shuffled = true;
        cfg.queue_pos = 1;
        cfg.user_queue = vec![5, 8];

        let json = serde_json::to_string_pretty(&cfg).expect("Serialization failed");
        let decoded: AppConfig = serde_json::from_str(&json).expect("Deserialization failed");

        assert_eq!(decoded.audio.buffer_ms, 250);
        assert!(decoded.equalizer.enabled);
        assert_eq!(decoded.equalizer.preset, "Harman");
        assert!(decoded.appearance.compact_sidebar);
        assert!((decoded.lyrics.lyrics_font_size - 20.0).abs() < 1e-6);
        assert!(decoded.streaming.enable_streaming);
        assert!(decoded.pip.enabled);
        assert!(!decoded.pip.show_desktop_lyrics);
        assert_eq!(decoded.pip.pos_x, Some(240.0));
        assert_eq!(decoded.pip.pos_y, Some(180.0));
        assert!(decoded.pip.click_through);
        assert_eq!(decoded.active_playlist_id, Some("playlist_42".to_string()));
        assert_eq!(decoded.queue_current_index, Some(3));
        assert!(decoded.queue_is_shuffled);
        assert_eq!(decoded.queue_pos, 1);
        assert_eq!(decoded.user_queue, vec![5, 8]);
    }

    #[test]
    fn test_backward_compatibility_deserialization() {
        let legacy_json = r#"{
            "theme": "Obsidian",
            "accent_color": [100, 181, 246],
            "volume": 0.65,
            "muted": true,
            "shuffle": true,
            "repeat": "All",
            "music_folders": ["C:\\CustomMusic"],
            "visualizer_style": "Mirror",
            "visualizer_bands": 32,
            "lyrics_offset_ms": 150,
            "glass_opacity": 0.9,
            "scan_on_startup": false,
            "resume_session": false,
            "last_played_track_id": 42,
            "last_played_position_secs": 123.4
        }"#;

        let mut decoded: AppConfig = serde_json::from_str(legacy_json).expect("Legacy deserialization failed");
        decoded.normalize();

        assert_eq!(decoded.theme, "Obsidian");
        assert_eq!(decoded.accent_color, [100, 181, 246]);
        assert!((decoded.volume - 0.65).abs() < 1e-6);
        assert!(decoded.muted);
        assert!(decoded.shuffle);
        assert_eq!(decoded.repeat, RepeatMode::All);
        assert_eq!(decoded.music_folders, vec!["C:\\CustomMusic".to_string()]);
        assert_eq!(decoded.visualizer_style, VisualizerStyle::Mirror);
        assert_eq!(decoded.visualizer_bands, 32);

        // Verify sub-struct defaults and synced fields
        assert_eq!(decoded.appearance.theme, "Obsidian");
        assert_eq!(decoded.appearance.accent_color, [100, 181, 246]);
        assert!((decoded.appearance.glass_opacity - 0.9).abs() < 1e-6);
        assert_eq!(decoded.library.music_folders, vec!["C:\\CustomMusic".to_string()]);
        assert!(!decoded.library.scan_on_startup);
        assert_eq!(decoded.audio.output_device, "System default");
        assert_eq!(decoded.audio.buffer_ms, 120);
        assert!(!cfg_is_equalizer_enabled(&decoded));

        // Verify PipSettings defaults on legacy JSON
        assert!(!decoded.pip.enabled);
        assert!(decoded.pip.show_desktop_lyrics);
        assert_eq!(decoded.pip.pos_x, None);
        assert_eq!(decoded.pip.pos_y, None);
        assert!(!decoded.pip.click_through);

        // Verify queue state defaults on legacy JSON
        assert_eq!(decoded.active_playlist_id, None);
        assert_eq!(decoded.queue_current_index, None);
        assert!(!decoded.queue_is_shuffled);
        assert_eq!(decoded.queue_pos, 0);
        assert!(decoded.user_queue.is_empty());
        assert!(decoded.check_for_updates_on_startup);
    }

    #[test]
    fn test_pip_settings_serde() {
        let default_pip = PipSettings::default();
        assert!(!default_pip.enabled);
        assert!(default_pip.show_desktop_lyrics);
        assert_eq!(default_pip.pos_x, None);
        assert_eq!(default_pip.pos_y, None);
        assert!(!default_pip.click_through);

        let custom_pip = PipSettings {
            enabled: true,
            show_desktop_lyrics: false,
            pos_x: Some(350.0),
            pos_y: Some(520.0),
            click_through: true,
        };

        let json = serde_json::to_string(&custom_pip).expect("Failed to serialize PipSettings");
        let deserialized: PipSettings = serde_json::from_str(&json).expect("Failed to deserialize PipSettings");
        assert_eq!(deserialized, custom_pip);

        let empty_json = "{}";
        let from_empty: PipSettings = serde_json::from_str(empty_json).expect("Failed to deserialize empty JSON");
        assert_eq!(from_empty, default_pip);
    }

    fn cfg_is_equalizer_enabled(cfg: &AppConfig) -> bool {
        cfg.equalizer.enabled
    }

    #[test]
    fn test_list_audio_devices() {
        let devices = list_audio_devices();
        assert!(!devices.is_empty(), "Audio devices list must not be empty");
        assert_eq!(devices[0], "System default", "First device must be 'System default'");

        // Check for deduplication
        let mut seen = std::collections::HashSet::new();
        for dev in &devices {
            assert!(seen.insert(dev), "Duplicate device found: {}", dev);
        }
    }

    #[test]
    fn test_save_and_load_from_path() {
        let temp_dir = std::env::temp_dir().join("eclipse_test_config");
        let temp_file = temp_dir.join("test_settings.json");

        let mut cfg = AppConfig::default();
        cfg.set_theme("Nebula");
        cfg.set_accent_color([105, 240, 174]);
        cfg.audio.buffer_ms = 180;
        cfg.audio.exclusive_mode = true;
        cfg.equalizer.enabled = true;
        cfg.equalizer.apply_preset("Bass Boost");

        cfg.save_to_path(&temp_file).expect("Failed to save to temp path");
        assert!(temp_file.exists());

        let loaded = AppConfig::load_from_path(&temp_file).expect("Failed to load from temp path");
        assert_eq!(loaded.theme, "Nebula");
        assert_eq!(loaded.appearance.theme, "Nebula");
        assert_eq!(loaded.accent_color, [105, 240, 174]);
        assert_eq!(loaded.appearance.accent_color, [105, 240, 174]);
        assert_eq!(loaded.audio.buffer_ms, 180);
        assert!(loaded.audio.exclusive_mode);
        assert!(loaded.equalizer.enabled);
        assert_eq!(loaded.equalizer.preset, "Bass Boost");

        let _ = fs::remove_file(&temp_file);
        let _ = fs::remove_dir(&temp_dir);
    }

    #[test]
    fn test_app_settings_type_alias() {
        let settings: AppSettings = AppConfig::default();
        assert_eq!(settings.theme, "Eclipse");
    }

    #[test]
    fn test_streaming_settings_preferred_download_format() {
        let default_cfg = AppConfig::default();
        assert_eq!(default_cfg.streaming.preferred_download_format, "M4A");
        assert!(default_cfg.streaming.ytdlp_cookies_path.is_none());

        let json = r#"{"show_spotify":true,"show_youtube_music":true,"enable_streaming":false}"#;
        let streaming: StreamingSettings = serde_json::from_str(json).expect("deserialize legacy streaming settings");
        assert!(streaming.show_spotify);
        assert_eq!(streaming.preferred_download_format, "M4A");
        assert!(streaming.ytdlp_cookies_path.is_none());

        let with_cookies = StreamingSettings {
            ytdlp_cookies_path: Some("C:\\Users\\demo\\cookies.txt".to_string()),
            ..StreamingSettings::default()
        };
        let encoded = serde_json::to_string(&with_cookies).expect("serialize cookies setting");
        let decoded: StreamingSettings = serde_json::from_str(&encoded).expect("deserialize cookies setting");
        assert_eq!(
            decoded.ytdlp_cookies_path.as_deref(),
            Some("C:\\Users\\demo\\cookies.txt")
        );
    }

    #[test]
    fn test_atomic_save_and_corrupt_config_backup() {
        let temp = TestTempDir::new("config_safety");
        let cfg_path = temp.path().join("settings.json");

        let mut cfg = AppConfig::default();
        cfg.set_theme("Obsidian");
        cfg.save_to_path(&cfg_path).expect("atomic save");
        assert!(cfg_path.is_file());

        // Ensure no .tmp files linger in the same directory
        let tmp_count = fs::read_dir(temp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .count();
        assert_eq!(tmp_count, 0);

        // Corrupt the config file and verify load_or_recover_from_path backs it up
        let corrupt_payload = "{ invalid json :::";
        fs::write(&cfg_path, corrupt_payload).unwrap();

        let recovered = AppConfig::load_or_recover_from_path(&cfg_path);
        assert_eq!(recovered.theme, "Eclipse");

        let backups: Vec<PathBuf> = fs::read_dir(temp.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().contains(".corrupt.") && p.to_string_lossy().ends_with(".bak"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), corrupt_payload);
    }

    #[test]
    fn test_write_genre_tags_to_files_defaults_false_and_roundtrips() {
        let default_cfg = AppConfig::default();
        assert!(!default_cfg.library.write_genre_tags_to_files);

        let mut cfg = AppConfig::default();
        cfg.library.write_genre_tags_to_files = true;
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert!(parsed.library.write_genre_tags_to_files);
    }

    #[test]
    fn test_overlay_appearance_serde_roundtrip_and_defaults() {
        let legacy: AppearanceSettings = serde_json::from_str("{}").expect("legacy empty appearance");
        assert!(!legacy.overlay_enabled);
        assert_eq!(legacy.overlay_image_path, None);
        assert!((legacy.overlay_opacity - 0.95).abs() < 1e-6);
        assert!((legacy.overlay_scale - 1.0).abs() < 1e-6);
        assert_eq!(legacy.overlay_anchor, OverlayAnchor::BottomRight);
        assert_eq!(legacy.overlay_pos_x, None);
        assert_eq!(legacy.overlay_pos_y, None);
        assert_eq!(legacy.resolved_overlay_pos(), (1.0, 1.0));
        assert!(!legacy.overlay_in_full_ui);

        let legacy_center: AppearanceSettings =
            serde_json::from_str(r#"{"overlay_anchor":"Center"}"#).expect("legacy center");
        assert_eq!(legacy_center.overlay_pos_x, None);
        assert_eq!(legacy_center.overlay_pos_y, None);
        assert_eq!(legacy_center.resolved_overlay_pos(), (0.5, 1.0));
        assert_eq!(legacy_center.matched_overlay_snap(), Some(OverlayAnchor::Center));

        let legacy_left: AppearanceSettings =
            serde_json::from_str(r#"{"overlay_anchor":"BottomLeft"}"#).expect("legacy left");
        assert_eq!(legacy_left.resolved_overlay_pos(), (0.0, 1.0));

        let mut cfg = AppConfig::default();
        cfg.appearance.overlay_enabled = true;
        cfg.appearance.overlay_image_path = Some(PathBuf::from("C:/art/overlay.png"));
        cfg.appearance.overlay_opacity = 0.75;
        cfg.appearance.overlay_scale = 1.25;
        cfg.appearance.overlay_anchor = OverlayAnchor::Center;
        cfg.appearance.overlay_pos_x = Some(0.25);
        cfg.appearance.overlay_pos_y = Some(0.40);
        cfg.appearance.overlay_in_full_ui = true;

        let json = serde_json::to_string(&cfg).expect("serialize overlay config");
        let decoded: AppConfig = serde_json::from_str(&json).expect("deserialize overlay config");
        assert!(decoded.appearance.overlay_enabled);
        assert_eq!(decoded.appearance.overlay_image_path, Some(PathBuf::from("C:/art/overlay.png")));
        assert!((decoded.appearance.overlay_opacity - 0.75).abs() < 1e-6);
        assert!((decoded.appearance.overlay_scale - 1.25).abs() < 1e-6);
        assert_eq!(decoded.appearance.overlay_anchor, OverlayAnchor::Center);
        assert_eq!(decoded.appearance.overlay_pos_x, Some(0.25));
        assert_eq!(decoded.appearance.overlay_pos_y, Some(0.40));
        assert_eq!(decoded.appearance.matched_overlay_snap(), None);
        assert!(decoded.appearance.overlay_in_full_ui);
    }

    #[test]
    fn test_lyrics_word_sync_estimate_defaults_true_and_roundtrips() {
        let legacy: LyricsSettings = serde_json::from_str("{}").expect("legacy lyrics settings");
        assert!(legacy.word_sync_estimate);

        let mut cfg = AppConfig::default();
        cfg.lyrics.word_sync_estimate = false;
        let json = serde_json::to_string(&cfg).expect("serialize");
        let decoded: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert!(!decoded.lyrics.word_sync_estimate);
    }

    #[test]
    fn test_cli_wallpaper_appearance_serde_roundtrip_and_defaults() {
        let legacy: AppearanceSettings = serde_json::from_str("{}").expect("legacy appearance");
        assert!(!legacy.cli_wallpaper_enabled);
        assert_eq!(legacy.cli_wallpaper_path, None);
        assert!((legacy.cli_wallpaper_dim - 0.60).abs() < 1e-6);
        assert_eq!(legacy.cli_wallpaper_fit, WallpaperFit::Cover);

        let mut cfg = AppConfig::default();
        cfg.appearance.cli_wallpaper_enabled = true;
        cfg.appearance.cli_wallpaper_path = Some(PathBuf::from("C:/wallpapers/moon.jpg"));
        cfg.appearance.cli_wallpaper_dim = 0.70;
        cfg.appearance.cli_wallpaper_fit = WallpaperFit::Contain;

        let json = serde_json::to_string(&cfg).expect("serialize");
        let decoded: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert!(decoded.appearance.cli_wallpaper_enabled);
        assert_eq!(
            decoded.appearance.cli_wallpaper_path,
            Some(PathBuf::from("C:/wallpapers/moon.jpg"))
        );
        assert!((decoded.appearance.cli_wallpaper_dim - 0.70).abs() < 1e-6);
        assert_eq!(decoded.appearance.cli_wallpaper_fit, WallpaperFit::Contain);
    }

    #[test]
    fn test_color_overrides_and_global_offset_serde_roundtrip() {
        let legacy_app: AppearanceSettings = serde_json::from_str("{}").expect("legacy app");
        assert!(legacy_app.terminal_colors.is_empty());

        let legacy_lyr: LyricsSettings = serde_json::from_str("{}").expect("legacy lyrics");
        assert_eq!(legacy_lyr.global_lyrics_offset_ms, 0);
        assert!(legacy_lyr.lyrics_colors.is_empty());

        let mut cfg = AppConfig::default();
        cfg.appearance.terminal_colors.canvas_bg = Some([18, 8, 12]);
        cfg.appearance.terminal_colors.accent = Some([255, 190, 90]);
        cfg.lyrics.global_lyrics_offset_ms = 350;
        cfg.lyrics.lyrics_colors.active_color = Some([255, 255, 255]);
        cfg.lyrics.lyrics_colors.upcoming_color = Some([160, 140, 140]);

        let json = serde_json::to_string(&cfg).expect("serialize");
        let decoded: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.appearance.terminal_colors.canvas_bg, Some([18, 8, 12]));
        assert_eq!(decoded.appearance.terminal_colors.accent, Some([255, 190, 90]));
        assert_eq!(decoded.lyrics.global_lyrics_offset_ms, 350);
        assert_eq!(decoded.lyrics.lyrics_colors.active_color, Some([255, 255, 255]));
        assert_eq!(decoded.lyrics.lyrics_colors.upcoming_color, Some([160, 140, 140]));
    }

    #[test]
    fn test_keybindings_serde_defaults_unbound_and_unknown_key_safe() {
        // Legacy TOML without `[keybindings]` falls back cleanly to defaults
        let legacy: AppConfig = toml::from_str("theme = \"Eclipse\"\n").expect("legacy parse");
        assert_eq!(
            legacy.keybindings.get(ShortcutAction::PlayPause),
            Some(KeyBinding::new("Space", false, false, false))
        );

        // Unbound action + custom combo round-trip via TOML
        let mut cfg = AppConfig::default();
        cfg.keybindings.set(ShortcutAction::Mute, None);
        cfg.keybindings.set(
            ShortcutAction::PlayPause,
            Some(KeyBinding::new("P", true, true, false)),
        );
        let serialized = toml::to_string(&cfg).expect("toml serialize");
        let parsed: AppConfig = toml::from_str(&serialized).expect("toml parse");
        assert_eq!(parsed.keybindings.get(ShortcutAction::Mute), None);
        assert_eq!(
            parsed.keybindings.get(ShortcutAction::PlayPause),
            Some(KeyBinding::new("P", true, true, false))
        );

        // Unknown key string in config never panics
        let unknown = KeyBinding::new("MediaMagic99", false, false, false);
        assert!(unknown.egui_key().is_none());
    }

    #[test]
    fn test_keybinding_display_label_modifiers_first_and_conflicts() {
        assert_eq!(
            KeyBinding::new("Right", true, false, false).display_label(),
            "Ctrl + Right"
        );
        assert_eq!(
            KeyBinding::new("M", true, true, false).display_label(),
            "Ctrl + Shift + M"
        );
        assert_eq!(
            KeyBinding::new("Space", false, false, false).display_label(),
            "Space"
        );
        assert_eq!(KeyBinding::unbound().display_label(), "Unbound");

        let kb = KeybindingsConfig::default();
        // Default `Mute` is `M`; binding PlayPause to `M` collides with `Mute`
        assert_eq!(
            kb.find_conflict(ShortcutAction::PlayPause, &KeyBinding::new("M", false, false, false)),
            Some(ShortcutAction::Mute)
        );
        // `Ctrl + Right` collides with `NextTrack` (not `SeekForward`, which is bare `Right`)
        assert_eq!(
            kb.find_conflict(
                ShortcutAction::PlayPause,
                &KeyBinding::new("Right", true, false, false),
            ),
            Some(ShortcutAction::NextTrack)
        );
    }

    #[test]
    fn test_audio_output_device_and_wasapi_exclusive_serde_isolated() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("settings.json");

        // Legacy payload with `output_device` & `exclusive_mode` migrates cleanly on load
        let legacy_json = r#"{
            "audio": {
                "output_device": "USB DAC Audio",
                "exclusive_mode": true
            }
        }"#;
        fs::write(&path, legacy_json).expect("write legacy");
        let loaded = AppConfig::load_or_recover_from_path(&path);
        assert_eq!(loaded.audio.resolved_output_device(), Some("USB DAC Audio"));
        assert!(loaded.audio.is_exclusive_enabled());
        assert!(loaded.audio.wasapi_exclusive);

        // New setters synchronize both legacy & new fields across save/reload
        let mut updated = AppConfig::default();
        updated.audio.set_output_device(Some("Schiit Modi".to_string()));
        updated.audio.set_exclusive_enabled(true);
        updated.save_to_path(&path).expect("save");
        let reloaded = AppConfig::load_or_recover_from_path(&path);
        assert_eq!(reloaded.audio.audio_output_device.as_deref(), Some("Schiit Modi"));
        assert_eq!(reloaded.audio.output_device, "Schiit Modi");
        assert!(reloaded.audio.wasapi_exclusive);

        updated.audio.set_output_device(None);
        assert_eq!(updated.audio.display_output_device(), "System default");
        assert_eq!(updated.audio.resolved_output_device(), None);
    }

    #[test]
    fn test_albums_filter_and_sort_defaults_and_roundtrip_isolated() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("settings.json");

        let def = AppConfig::default();
        assert_eq!(def.library.albums_filter, AlbumsFilter::Albums);
        assert_eq!(def.library.albums_sort, AlbumSort::MostTracks);

        let mut cfg = AppConfig::default();
        cfg.library.albums_filter = AlbumsFilter::Singles;
        cfg.library.albums_sort = AlbumSort::ArtistAz;
        cfg.save_to_path(&path).expect("save");

        let reloaded = AppConfig::load_or_recover_from_path(&path);
        assert_eq!(reloaded.library.albums_filter, AlbumsFilter::Singles);
        assert_eq!(reloaded.library.albums_sort, AlbumSort::ArtistAz);
    }

    #[test]
    fn test_artists_filter_and_sort_defaults_and_roundtrip_isolated() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("settings.json");

        let def = AppConfig::default();
        assert_eq!(def.library.artists_filter, ArtistsFilter::All);
        assert_eq!(def.library.artists_sort, ArtistSort::MostTracks);

        let mut cfg = AppConfig::default();
        cfg.library.artists_filter = ArtistsFilter::MultiTrack;
        cfg.library.artists_sort = ArtistSort::NameAz;
        cfg.save_to_path(&path).expect("save");

        let reloaded = AppConfig::load_or_recover_from_path(&path);
        assert_eq!(reloaded.library.artists_filter, ArtistsFilter::MultiTrack);
        assert_eq!(reloaded.library.artists_sort, ArtistSort::NameAz);
    }

    #[test]
    fn test_fullscreen_config_backward_compatible_toml_and_defaults() {
        let empty: FullscreenConfig = toml::from_str("").expect("empty fullscreen toml");
        assert_eq!(empty, FullscreenConfig::default());
        assert_eq!(empty.background, FullscreenBackground::BlurredCover);
        assert_eq!(empty.blur_intensity, FullscreenBlurIntensity::Medium);
        assert_eq!(empty.accent_mode, FullscreenAccentMode::AdaptiveCover);
        assert!(empty.show_lyrics);
        assert!(empty.show_next_song);
        assert!(empty.fade_animation);
        assert!(empty.auto_hide_top_controls);
        assert_eq!(empty.clock_position, FullscreenClockPosition::AboveCover);
        assert_eq!(empty.lyrics_align, FullscreenLyricsAlign::Left);
        assert!(empty.enable_progress_bar);
        assert!(empty.enable_controller);
        assert!(empty.use_advanced_controller);
        assert_eq!(empty.volume_controller, FullscreenVolumeMode::Always);

        let partial: FullscreenConfig = toml::from_str(
            r#"
background = "ambient_gradient"
blur_intensity = "soft"
accent_mode = "frosted_slate"
show_lyrics = false
clock_position = "bottom_right"
lyrics_align = "center"
volume_controller = "hover"
"#,
        )
        .expect("partial fullscreen toml");
        assert_eq!(partial.background, FullscreenBackground::AmbientGradient);
        assert_eq!(partial.blur_intensity, FullscreenBlurIntensity::Soft);
        assert_eq!(partial.accent_mode, FullscreenAccentMode::FrostedSlate);
        assert!(!partial.show_lyrics);
        assert!(partial.show_next_song);
        assert!(partial.auto_hide_top_controls);
        assert_eq!(partial.clock_position, FullscreenClockPosition::BottomRight);
        assert_eq!(partial.lyrics_align, FullscreenLyricsAlign::Center);
        assert_eq!(partial.volume_controller, FullscreenVolumeMode::Hover);

        let disabled: FullscreenConfig = toml::from_str("auto_hide_top_controls = false")
            .expect("auto_hide_top_controls override");
        assert!(!disabled.auto_hide_top_controls);
        assert_eq!(disabled.background, FullscreenBackground::BlurredCover);
    }
}
