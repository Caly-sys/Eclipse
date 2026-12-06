use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AudioSettings {
    pub output_device: String,
    // shortcut: hidden from Settings UI until WASAPI exclusive output stream configuration is wired;
    // kept in config for backwards-compatible deserialization.
    pub exclusive_mode: bool,
    // shortcut: hidden from Settings UI until cpal BufferSize configuration is wired;
    // kept in config for backwards-compatible deserialization.
    pub buffer_ms: u32,
    pub gapless_playback: bool,
    pub crossfade_sec: f32,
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
            exclusive_mode: false,
            buffer_ms: 120,
            gapless_playback: true,
            crossfade_sec: 0.0,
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme: String,
    pub accent_color: [u8; 3],
    pub glass_opacity: f32,
    pub compact_sidebar: bool,
    pub show_spectrum_default: bool,
    pub close_to_tray: bool,
    pub overlay_enabled: bool,
    pub overlay_image_path: Option<PathBuf>,
    pub overlay_opacity: f32,
    pub overlay_scale: f32,
    pub overlay_anchor: OverlayAnchor,
    pub overlay_in_full_ui: bool,
    pub cli_wallpaper_enabled: bool,
    pub cli_wallpaper_path: Option<PathBuf>,
    pub cli_wallpaper_dim: f32,
    pub cli_wallpaper_fit: WallpaperFit,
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
            overlay_enabled: false,
            overlay_image_path: None,
            overlay_opacity: 0.95,
            overlay_scale: 1.0,
            overlay_anchor: OverlayAnchor::BottomRight,
            overlay_in_full_ui: false,
            cli_wallpaper_enabled: false,
            cli_wallpaper_path: None,
            cli_wallpaper_dim: 0.60,
            cli_wallpaper_fit: WallpaperFit::Cover,
            terminal_colors: TerminalColorOverrides::default(),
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
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            music_folders: default_music_folders(),
            scan_on_startup: true,
            ignore_short_clips: false,
            write_genre_tags_to_files: false,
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
    pub show_youtube_music: bool,
    pub enable_streaming: bool,
    pub preferred_download_format: String,
}

impl Default for StreamingSettings {
    fn default() -> Self {
        Self {
            show_spotify: true,
            show_youtube_music: true,
            enable_streaming: false,
            preferred_download_format: "M4A".to_string(),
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
    pub pip: PipSettings,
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
                ignore_short_clips: false,
                write_genre_tags_to_files: false,
            },
            lyrics: LyricsSettings::default(),
            streaming: StreamingSettings::default(),
            shortcuts: ShortcutsSettings::default(),
            pip: PipSettings::default(),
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

pub fn list_audio_devices() -> Vec<String> {
    let mut devices = vec!["System default".to_string()];
    let host = cpal::default_host();
    if let Ok(output_devices) = host.output_devices() {
        for device in output_devices {
            if let Ok(name) = device.name() {
                if !devices.contains(&name) {
                    devices.push(name);
                }
            }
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
        assert!(cfg.streaming.show_youtube_music);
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

        let json = r#"{"show_spotify":true,"show_youtube_music":true,"enable_streaming":false}"#;
        let streaming: StreamingSettings = serde_json::from_str(json).expect("deserialize legacy streaming settings");
        assert_eq!(streaming.preferred_download_format, "M4A");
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
        assert!(!legacy.overlay_in_full_ui);

        let mut cfg = AppConfig::default();
        cfg.appearance.overlay_enabled = true;
        cfg.appearance.overlay_image_path = Some(PathBuf::from("C:/art/overlay.png"));
        cfg.appearance.overlay_opacity = 0.75;
        cfg.appearance.overlay_scale = 1.25;
        cfg.appearance.overlay_anchor = OverlayAnchor::Center;
        cfg.appearance.overlay_in_full_ui = true;

        let json = serde_json::to_string(&cfg).expect("serialize overlay config");
        let decoded: AppConfig = serde_json::from_str(&json).expect("deserialize overlay config");
        assert!(decoded.appearance.overlay_enabled);
        assert_eq!(decoded.appearance.overlay_image_path, Some(PathBuf::from("C:/art/overlay.png")));
        assert!((decoded.appearance.overlay_opacity - 0.75).abs() < 1e-6);
        assert!((decoded.appearance.overlay_scale - 1.25).abs() < 1e-6);
        assert_eq!(decoded.appearance.overlay_anchor, OverlayAnchor::Center);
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
}
