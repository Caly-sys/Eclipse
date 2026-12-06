use crate::audio::PlayerController;
use crate::config::{AppearanceSettings, LyricsSettings, OverlayAnchor, RepeatMode, WallpaperFit};
use crate::library::model::{Playlist, Track};
use crate::streams::controller::StreamController;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::lyrics_view::{render_player_lyrics, LyricsViewAction, LyricsViewConfig};
use crate::ui::playerbar::current_playback_time;
use crate::ui::theme::Theme;
use egui::epaint::{Mesh, Vertex};
use egui::{
    pos2, vec2, Align, Color32, ColorImage, Context, CursorIcon, FontId, Key, Layout, Rect,
    RichText, Rounding, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Ui, UiBuilder,
};
use std::path::{Path, PathBuf};

/// Shared cached image texture loader used by both foreground overlay art and CLI background wallpaper.
#[derive(Default)]
struct CachedImageTexture {
    loaded_path: Option<PathBuf>,
    texture: Option<TextureHandle>,
    size: egui::Vec2,
    max_dim: u32,
    key_prefix: &'static str,
}

impl CachedImageTexture {
    fn new(max_dim: u32, key_prefix: &'static str) -> Self {
        Self {
            loaded_path: None,
            texture: None,
            size: egui::Vec2::ZERO,
            max_dim,
            key_prefix,
        }
    }

    fn sync(&mut self, ctx: &Context, path: Option<&Path>) {
        let desired = path.map(Path::to_path_buf);
        if self.loaded_path == desired {
            return;
        }
        self.loaded_path = desired.clone();
        self.texture = None;
        self.size = egui::Vec2::ZERO;

        let Some(img_path) = desired else {
            return;
        };
        if !img_path.is_file() {
            return;
        }
        let Ok(dyn_img) = image::open(&img_path) else {
            eprintln!(
                "[WARN] Failed to decode CLI image '{}'",
                img_path.display()
            );
            return;
        };
        let resized = if dyn_img.width() > self.max_dim || dyn_img.height() > self.max_dim {
            dyn_img.thumbnail(self.max_dim, self.max_dim)
        } else {
            dyn_img
        };
        let rgba = resized.to_rgba8();
        let w = rgba.width() as usize;
        let h = rgba.height() as usize;
        if w == 0 || h == 0 {
            return;
        }
        let color_img = ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw());
        let handle = ctx.load_texture(
            format!("{}_{}", self.key_prefix, img_path.display()),
            color_img,
            TextureOptions::LINEAR,
        );
        self.size = vec2(w as f32, h as f32);
        self.texture = Some(handle);
    }
}

/// Cached foreground overlay texture loaded only when the configured path changes.
pub struct OverlayArtState {
    inner: CachedImageTexture,
}

impl Default for OverlayArtState {
    fn default() -> Self {
        Self {
            inner: CachedImageTexture::new(1024, "eclipse_custom_overlay"),
        }
    }
}

impl OverlayArtState {
    pub fn sync(&mut self, ctx: &Context, path: Option<&Path>) {
        self.inner.sync(ctx, path);
    }

    pub fn paint(&self, ui: &Ui, canvas_rect: Rect, appearance: &AppearanceSettings) {
        if !appearance.overlay_enabled {
            return;
        }
        let Some(ref tex) = self.inner.texture else {
            return;
        };
        let size = self.inner.size;
        if size.x <= 0.0 || size.y <= 0.0 || canvas_rect.width() <= 0.0 || canvas_rect.height() <= 0.0
        {
            return;
        }

        let scale = appearance.overlay_scale.clamp(0.1, 3.0);
        let mut draw_size = size * scale;
        let max_w = (canvas_rect.width() * 0.65).max(32.0);
        let max_h = (canvas_rect.height() * 0.75).max(32.0);
        let fit_ratio = (max_w / draw_size.x).min(max_h / draw_size.y).min(1.0);
        draw_size *= fit_ratio;

        let margin = 16.0_f32;
        let dest_min = match appearance.overlay_anchor {
            OverlayAnchor::BottomRight => pos2(
                canvas_rect.max.x - draw_size.x - margin,
                canvas_rect.max.y - draw_size.y - margin,
            ),
            OverlayAnchor::BottomLeft => pos2(
                canvas_rect.min.x + margin,
                canvas_rect.max.y - draw_size.y - margin,
            ),
            OverlayAnchor::Center => pos2(
                canvas_rect.center().x - draw_size.x * 0.5,
                canvas_rect.center().y - draw_size.y * 0.5,
            ),
        };
        let dest_rect = Rect::from_min_size(dest_min, draw_size);
        let alpha = (appearance.overlay_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let tint = Color32::from_white_alpha(alpha);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter_at(canvas_rect).image(tex.id(), dest_rect, uv, tint);
    }
}

/// Cached background wallpaper texture for CLI Mode loaded only on path change.
pub struct WallpaperState {
    inner: CachedImageTexture,
}

impl Default for WallpaperState {
    fn default() -> Self {
        Self {
            inner: CachedImageTexture::new(2560, "eclipse_cli_wallpaper"),
        }
    }
}

/// Compute centered `Cover` UV crop rectangle in `[0.0, 1.0]` so the image fills
/// `target_rect` 100% edge-to-edge without stretching.
pub fn compute_cover_uv(img_size: egui::Vec2, target_rect: Rect) -> Rect {
    let cw = target_rect.width().max(1.0);
    let ch = target_rect.height().max(1.0);
    if img_size.x <= 0.0 || img_size.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let canvas_ar = cw / ch;
    let img_ar = img_size.x / img_size.y;
    if img_ar > canvas_ar {
        let u_span = (canvas_ar / img_ar).clamp(0.01, 1.0);
        let margin = (1.0 - u_span) * 0.5;
        Rect::from_min_max(pos2(margin, 0.0), pos2(1.0 - margin, 1.0))
    } else {
        let v_span = (img_ar / canvas_ar).clamp(0.01, 1.0);
        let margin = (1.0 - v_span) * 0.5;
        Rect::from_min_max(pos2(0.0, margin), pos2(1.0, 1.0 - margin))
    }
}

/// Compute aspect-preserving `Contain` destination rect centered inside `target_rect`.
pub fn compute_contain_rect(img_size: egui::Vec2, target_rect: Rect) -> Rect {
    if img_size.x <= 0.0 || img_size.y <= 0.0 {
        return target_rect;
    }
    let scale = (target_rect.width().max(1.0) / img_size.x)
        .min(target_rect.height().max(1.0) / img_size.y);
    Rect::from_center_size(target_rect.center(), img_size * scale)
}

impl WallpaperState {
    pub fn sync(&mut self, ctx: &Context, path: Option<&Path>) {
        self.inner.sync(ctx, path);
    }

    pub fn paint(
        &self,
        ui: &Ui,
        canvas_rect: Rect,
        appearance: &AppearanceSettings,
        theme: &Theme,
    ) {
        if !appearance.cli_wallpaper_enabled {
            return;
        }
        let Some(ref tex) = self.inner.texture else {
            return;
        };
        let img_size = self.inner.size;
        let cw = canvas_rect.width();
        let ch = canvas_rect.height();
        if img_size.x <= 0.0 || img_size.y <= 0.0 || cw <= 0.0 || ch <= 0.0 {
            return;
        }

        let painter = ui.painter_at(canvas_rect);
        match appearance.cli_wallpaper_fit {
            WallpaperFit::Cover => {
                let uv = compute_cover_uv(img_size, canvas_rect);
                painter.image(tex.id(), canvas_rect, uv, Color32::WHITE);
            }
            WallpaperFit::Contain => {
                let dest_rect = compute_contain_rect(img_size, canvas_rect);
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                painter.image(tex.id(), dest_rect, uv, Color32::WHITE);
            }
        }

        // Adjustable dark scrim keeps centered lyrics readable over bright photography.
        let scrim_alpha = (appearance.cli_wallpaper_dim.clamp(0.0, 0.90) * 255.0).round() as u8;
        painter.rect_filled(canvas_rect, Rounding::ZERO, Color32::from_black_alpha(scrim_alpha));

        let vignette_rect = Rect::from_min_size(
            canvas_rect.min,
            vec2(cw, (ch * 0.28).clamp(56.0, 120.0)),
        );
        let top_vig = Color32::from_rgba_unmultiplied(
            theme.bg_vignette_top.r(),
            theme.bg_vignette_top.g(),
            theme.bg_vignette_top.b(),
            175,
        );
        paint_vertical_gradient(
            &painter,
            vignette_rect,
            top_vig,
            Color32::from_rgba_unmultiplied(0, 0, 0, 60),
            Color32::TRANSPARENT,
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Empty,
    Clear,
    Help,
    Play,
    PlaySong(String),
    ListPlaylists,
    PlayPlaylist(String),
    ShowQueue,
    QueueAdd(String),
    QueueJump(usize),
    QueueClear,
    WallpaperOff,
    WallpaperDim(u8),
    OffsetShow,
    OffsetTrack(i64),
    OffsetGlobal(i64),
    ColorAccent([u8; 3]),
    ColorBg([u8; 3]),
    ColorLyrics([u8; 3]),
    ColorReset,
    Pause,
    Next,
    Prev,
    Shuffle,
    Repeat,
    Lyrics,
    ExitCli,
    Theme(String),
    Search(String),
    Volume(u8),
    Unknown(String),
}

/// Forgiving quote-aware tokenizer supporting double quotes, single quotes, and escaped quotes.
pub fn tokenize_cli_args(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == '\\' {
                if let Some(&next_ch) = chars.peek() {
                    if next_ch == q || next_ch == '\\' {
                        current.push(chars.next().unwrap());
                        continue;
                    }
                }
                current.push(ch);
            } else if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            in_token = true;
        } else if ch.is_whitespace() {
            if in_token {
                tokens.push(std::mem::take(&mut current));
                in_token = false;
            }
        } else {
            current.push(ch);
            in_token = true;
        }
    }

    if in_token || !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Parse `±ms` or `±Ns` offset literal (e.g., `+500`, `-250`, `+1.2s`, `0`, `-0.5s`) into ms.
pub fn parse_offset_value_ms(raw: &str) -> Option<i64> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(secs_str) = s.strip_suffix("ms") {
        secs_str.trim().parse::<i64>().ok()
    } else if let Some(secs_str) = s.strip_suffix('s') {
        let secs = secs_str.trim().parse::<f64>().ok()?;
        if !secs.is_finite() {
            return None;
        }
        Some((secs * 1000.0).round() as i64)
    } else {
        s.parse::<i64>().ok()
    }
}

pub fn parse_cli_command(input: &str) -> CliCommand {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return CliCommand::Empty;
    }
    let tokens = tokenize_cli_args(trimmed);
    if tokens.is_empty() {
        return CliCommand::Empty;
    }

    let cmd = tokens[0].to_ascii_lowercase();
    let rest = &tokens[1..];
    let rest_joined = rest.join(" ");

    match cmd.as_str() {
        "help" | "?" => CliCommand::Help,
        "clear" | "cls" => CliCommand::Clear,
        "play" => {
            if rest.is_empty() {
                CliCommand::Play
            } else {
                let sub = rest[0].to_ascii_lowercase();
                if sub == "playlist" {
                    let arg = rest[1..].join(" ");
                    if arg.trim().is_empty() {
                        CliCommand::ListPlaylists
                    } else {
                        CliCommand::PlayPlaylist(arg)
                    }
                } else if sub == "song" {
                    let arg = rest[1..].join(" ");
                    if arg.trim().is_empty() {
                        CliCommand::Unknown("Usage: play song <name>".to_string())
                    } else {
                        CliCommand::PlaySong(arg)
                    }
                } else {
                    CliCommand::PlaySong(rest_joined)
                }
            }
        }
        "playlist" | "playlists" => {
            if rest.is_empty() {
                CliCommand::ListPlaylists
            } else {
                CliCommand::PlayPlaylist(rest_joined)
            }
        }
        "queue" | "q" => {
            if rest.is_empty() {
                CliCommand::ShowQueue
            } else {
                let sub = rest[0].to_ascii_lowercase();
                match sub.as_str() {
                    "add" => {
                        let arg = rest[1..].join(" ");
                        if arg.trim().is_empty() {
                            CliCommand::Unknown("Usage: queue add <song>".to_string())
                        } else {
                            CliCommand::QueueAdd(arg)
                        }
                    }
                    "clear" => CliCommand::QueueClear,
                    "jump" => {
                        if let Some(num) = rest.get(1).and_then(|s| s.parse::<usize>().ok()) {
                            if num >= 1 {
                                CliCommand::QueueJump(num)
                            } else {
                                CliCommand::Unknown("Queue index must start at 1".to_string())
                            }
                        } else {
                            CliCommand::Unknown("Usage: q jump <number>".to_string())
                        }
                    }
                    _ if rest.len() == 1 => {
                        if let Ok(num) = rest[0].parse::<usize>() {
                            if num >= 1 {
                                CliCommand::QueueJump(num)
                            } else {
                                CliCommand::Unknown("Queue index must start at 1".to_string())
                            }
                        } else {
                            CliCommand::Unknown(
                                "Usage: queue [add <song> | <num> | jump <num> | clear]".to_string(),
                            )
                        }
                    }
                    _ => CliCommand::Unknown(
                        "Usage: queue [add <song> | <num> | jump <num> | clear]".to_string(),
                    ),
                }
            }
        }
        "wallpaper" => match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("off") => CliCommand::WallpaperOff,
            Some("dim") => {
                let raw_val = rest
                    .get(1)
                    .map(|s| s.trim_end_matches('%'))
                    .and_then(|s| s.parse::<i32>().ok());
                match raw_val {
                    Some(v) => CliCommand::WallpaperDim(v.clamp(0, 90) as u8),
                    None => CliCommand::Unknown("Usage: wallpaper dim <0-90>".to_string()),
                }
            }
            _ => CliCommand::Unknown("Usage: wallpaper off | wallpaper dim <0-90>".to_string()),
        },
        "offset" => {
            if rest.is_empty() {
                CliCommand::OffsetShow
            } else if rest[0].eq_ignore_ascii_case("global") {
                match rest.get(1).and_then(|v| parse_offset_value_ms(v)) {
                    Some(ms) => CliCommand::OffsetGlobal(ms.clamp(-5_000, 5_000)),
                    None => CliCommand::Unknown("Usage: offset global <±ms|±Ns>".to_string()),
                }
            } else if rest.len() == 1 {
                match parse_offset_value_ms(&rest[0]) {
                    Some(ms) => CliCommand::OffsetTrack(ms.clamp(-10_000, 10_000)),
                    None => CliCommand::Unknown("Usage: offset [global] <±ms|±Ns>".to_string()),
                }
            } else {
                CliCommand::Unknown("Usage: offset [global] <±ms|±Ns>".to_string())
            }
        }
        "color" => {
            let sub = rest.first().map(|s| s.to_ascii_lowercase());
            match sub.as_deref() {
                Some("reset") => CliCommand::ColorReset,
                Some("accent") => match rest.get(1).and_then(|h| Theme::parse_hex_rgb(h).ok()) {
                    Some(rgb) => CliCommand::ColorAccent(rgb),
                    None => CliCommand::Unknown("Usage: color accent #RRGGBB".to_string()),
                },
                Some("bg") => match rest.get(1).and_then(|h| Theme::parse_hex_rgb(h).ok()) {
                    Some(rgb) => CliCommand::ColorBg(rgb),
                    None => CliCommand::Unknown("Usage: color bg #RRGGBB".to_string()),
                },
                Some("lyrics") => match rest.get(1).and_then(|h| Theme::parse_hex_rgb(h).ok()) {
                    Some(rgb) => CliCommand::ColorLyrics(rgb),
                    None => CliCommand::Unknown("Usage: color lyrics #RRGGBB".to_string()),
                },
                _ => CliCommand::Unknown(
                    "Usage: color <accent|bg|lyrics #RRGGBB | reset>".to_string(),
                ),
            }
        }
        "pause" => CliCommand::Pause,
        "next" | "skip" => CliCommand::Next,
        "prev" | "previous" | "back" => CliCommand::Prev,
        "shuffle" => CliCommand::Shuffle,
        "repeat" => CliCommand::Repeat,
        "lyrics" => CliCommand::Lyrics,
        "library" | "ui" | "eclipse" => CliCommand::ExitCli,
        "theme" => {
            if rest_joined.is_empty() {
                CliCommand::Unknown("Usage: theme <name>".to_string())
            } else {
                CliCommand::Theme(rest_joined)
            }
        }
        "search" => {
            if rest_joined.is_empty() {
                CliCommand::Unknown("Usage: search <query>".to_string())
            } else {
                CliCommand::Search(rest_joined)
            }
        }
        "vol" | "volume" => match rest.first().and_then(|s| s.parse::<i32>().ok()) {
            Some(v) => CliCommand::Volume(v.clamp(0, 100) as u8),
            None => CliCommand::Unknown("Usage: vol <0-100>".to_string()),
        },
        _ => CliCommand::Unknown(trimmed.to_string()),
    }
}

/// Interactive row shown in the dismissible CLI output panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliOutputRowKind {
    Text,
    Playlist { index_1_based: usize },
    QueueTrack { upcoming_1_based: Option<usize> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutputRow {
    pub label: String,
    pub kind: CliOutputRowKind,
}

#[derive(Debug, Clone)]
pub struct CliModeState {
    pub command_input: String,
    pub output_message: Option<String>,
    pub output_rows: Vec<CliOutputRow>,
    pub show_lyrics: bool,
    pub show_quick_settings: bool,
    pub history: Vec<String>,
    pub history_cursor: Option<usize>,
}

impl Default for CliModeState {
    fn default() -> Self {
        Self {
            command_input: String::new(),
            output_message: None,
            output_rows: Vec::new(),
            show_lyrics: true,
            show_quick_settings: false,
            history: Vec::new(),
            history_cursor: None,
        }
    }
}

impl CliModeState {
    pub fn clear_output(&mut self) {
        self.output_message = None;
        self.output_rows.clear();
    }

    pub fn set_output_text(&mut self, msg: impl Into<String>) {
        self.output_message = Some(msg.into());
        self.output_rows.clear();
    }

    pub fn set_output_panel(&mut self, header: impl Into<String>, rows: Vec<CliOutputRow>) {
        self.output_message = Some(header.into());
        self.output_rows = rows;
    }

    fn push_history(&mut self, cmd: &str) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(trimmed) {
            self.history.push(trimmed.to_string());
            if self.history.len() > 50 {
                self.history.remove(0);
            }
        }
        self.history_cursor = None;
    }

    fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_cursor {
            Some(i) => i.saturating_sub(1),
            None => self.history.len() - 1,
        };
        self.history_cursor = Some(next_idx);
        self.command_input = self.history[next_idx].clone();
    }

    fn history_down(&mut self) {
        let Some(cur) = self.history_cursor else {
            return;
        };
        if cur + 1 < self.history.len() {
            let next_idx = cur + 1;
            self.history_cursor = Some(next_idx);
            self.command_input = self.history[next_idx].clone();
        } else {
            self.history_cursor = None;
            self.command_input.clear();
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct CliModeAction {
    pub exit_cli: bool,
    pub open_theme_settings: bool,
    pub switch_theme: Option<String>,
    pub search_query: Option<String>,
    pub seek_to_secs: Option<f64>,
    pub status_message: Option<String>,
    pub play_song_query: Option<String>,
    pub list_playlists: bool,
    pub play_playlist_arg: Option<String>,
    pub show_queue: bool,
    pub queue_add_query: Option<String>,
    pub queue_jump: Option<usize>,
    pub queue_clear: bool,
    pub wallpaper_off: bool,
    pub wallpaper_dim: Option<f32>,
    pub offset_show: bool,
    pub offset_track_ms: Option<i64>,
    pub offset_global_ms: Option<i64>,
    pub colors_changed: bool,
    pub config_changed: bool,
    pub color_accent: Option<[u8; 3]>,
    pub color_bg: Option<[u8; 3]>,
    pub color_lyrics: Option<[u8; 3]>,
    pub color_reset: bool,
}

/// Synchronizes `cli_mode_active` whenever the active theme changes.
pub fn sync_cli_mode_on_theme_change(cli_mode_active: &mut bool, theme: &Theme) {
    *cli_mode_active = theme.supports_cli_mode;
}

/// Find the best matching local track using exact title > prefix > title substring > artist+title score.
pub fn find_best_track_match<'a>(tracks: &'a [Track], query: &str) -> Option<&'a Track> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() || tracks.is_empty() {
        return None;
    }
    let words: Vec<&str> = q.split_whitespace().collect();

    tracks
        .iter()
        .filter_map(|track| {
            let title = track.display_title().to_ascii_lowercase();
            let artist = track.display_artist().to_ascii_lowercase();
            let combined = format!("{artist} {title} {}", track.album.to_ascii_lowercase());

            let score = if title == q {
                400_i32
            } else if title.starts_with(&q) {
                300
            } else if title.contains(&q) {
                200
            } else if combined.contains(&q) {
                150
            } else if words.len() > 1 && words.iter().all(|w| combined.contains(w)) {
                100
            } else {
                return None;
            };

            // Break ties toward shorter titles so exact matches beat longer remixes.
            let title_penalty = title.len().min(200) as i32;
            Some(((score * 1000) - title_penalty, track))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, t)| t)
}

/// Find a matching playlist by 1-based list index or case-insensitive exact/prefix/substring name.
pub fn find_best_playlist_match<'a>(
    playlists: &'a [Playlist],
    arg: &str,
) -> Option<(usize, &'a Playlist)> {
    let trimmed = arg.trim();
    if trimmed.is_empty() || playlists.is_empty() {
        return None;
    }
    if let Ok(num) = trimmed.parse::<usize>() {
        if num >= 1 && num <= playlists.len() {
            return Some((num - 1, &playlists[num - 1]));
        }
    }

    let q = trimmed.to_ascii_lowercase();
    playlists
        .iter()
        .enumerate()
        .filter_map(|(idx, pl)| {
            let name = pl.name.to_ascii_lowercase();
            let score = if name == q {
                300_i32
            } else if name.starts_with(&q) {
                200
            } else if name.contains(&q) {
                100
            } else {
                return None;
            };
            Some((score * 1000 - name.len().min(200) as i32, idx, pl))
        })
        .max_by_key(|(rank, _, _)| *rank)
        .map(|(_, idx, pl)| (idx, pl))
}

fn paint_vertical_gradient(
    painter: &egui::Painter,
    rect: Rect,
    top: Color32,
    mid: Color32,
    bottom: Color32,
) {
    let mut mesh = Mesh::default();
    let mid_y = rect.min.y + rect.height() * 0.48;
    let uv = pos2(0.0, 0.0);
    mesh.vertices = vec![
        Vertex { pos: rect.left_top(), uv, color: top },
        Vertex { pos: rect.right_top(), uv, color: top },
        Vertex { pos: pos2(rect.min.x, mid_y), uv, color: mid },
        Vertex { pos: pos2(rect.max.x, mid_y), uv, color: mid },
        Vertex { pos: rect.left_bottom(), uv, color: bottom },
        Vertex { pos: rect.right_bottom(), uv, color: bottom },
    ];
    mesh.indices = vec![0, 1, 2, 1, 3, 2, 2, 3, 4, 3, 5, 4];
    painter.add(mesh);
}

#[allow(clippy::too_many_arguments)]
pub fn render_cli_mode(
    ui: &mut Ui,
    player: &mut PlayerController,
    stream_controller: Option<&StreamController>,
    theme: &Theme,
    appearance: &mut AppearanceSettings,
    lyrics_cfg: &mut LyricsSettings,
    wallpaper: &WallpaperState,
    overlay_art: &OverlayArtState,
    state: &mut CliModeState,
) -> CliModeAction {
    let mut action = CliModeAction::default();
    let full_rect = ui.max_rect();
    let _ = ui.allocate_rect(full_rect, Sense::hover());

    // 1. Background gradient base
    let bottom_color = Color32::from_rgb(
        theme.bg_cli_canvas.r().saturating_sub(15),
        theme.bg_cli_canvas.g().saturating_sub(7),
        theme.bg_cli_canvas.b().saturating_sub(7),
    );
    paint_vertical_gradient(
        ui.painter(),
        full_rect,
        theme.bg_vignette_top,
        theme.bg_cli_canvas,
        bottom_color,
    );

    // 2. Background wallpaper + scrim behind foreground overlay art
    wallpaper.paint(ui, full_rect, appearance, theme);
    overlay_art.paint(ui, full_rect, appearance);

    // Dismiss open output panel with Esc
    let has_output = state.output_message.is_some() || !state.output_rows.is_empty();
    if has_output && ui.input(|i| i.key_pressed(Key::Escape)) {
        state.clear_output();
    }

    let output_panel_h = if !state.output_rows.is_empty() {
        (state.output_rows.len() as f32 * 24.0 + 44.0).clamp(96.0, 210.0)
    } else if state.output_message.is_some() {
        42.0
    } else {
        0.0
    };
    let bottom_strip_h = 46.0 + output_panel_h;
    let header_h = 54.0;
    let body_top = full_rect.min.y + header_h;
    let body_bottom = (full_rect.max.y - bottom_strip_h).max(body_top + 60.0);

    // Top Center Header: Song Title + Artist only (no app banner)
    let header_rect = Rect::from_min_max(full_rect.min, pos2(full_rect.max.x, body_top));
    ui.allocate_new_ui(UiBuilder::new().max_rect(header_rect), |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(12.0);
            if let Some(track) = player.current_track() {
                ui.label(
                    RichText::new(track.display_title())
                        .font(FontId::monospace(14.5))
                        .strong()
                        .color(theme.lyric_active),
                );
                ui.label(
                    RichText::new(track.display_artist())
                        .font(FontId::monospace(11.5))
                        .color(theme.text_secondary),
                );
            } else if let Some(ref stream) = player.active_stream_track {
                ui.label(
                    RichText::new(stream.display_title())
                        .font(FontId::monospace(14.5))
                        .strong()
                        .color(theme.lyric_active),
                );
                ui.label(
                    RichText::new(stream.display_artist())
                        .font(FontId::monospace(11.5))
                        .color(theme.text_secondary),
                );
            } else {
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Nothing playing")
                        .font(FontId::monospace(13.0))
                        .color(theme.text_muted),
                );
            }
        });
    });

    // Center Lyrics / Track Fallback spanning 100% viewport width so 50% center aligns under song title.
    let center_rect = Rect::from_min_max(
        pos2(full_rect.min.x, body_top + 4.0),
        pos2(full_rect.max.x, body_bottom - 6.0),
    );
    ui.allocate_new_ui(UiBuilder::new().max_rect(center_rect), |ui| {
        ui.set_clip_rect(center_rect);
        render_cli_center(
            ui,
            player,
            stream_controller,
            theme,
            state.show_lyrics,
            center_rect,
            &mut action,
        );
    });

    // Bottom Strip above player bar (scrollable output panel + command bar + right buttons)
    let bottom_rect = Rect::from_min_max(
        pos2(full_rect.min.x + 16.0, body_bottom),
        pos2(full_rect.max.x - 16.0, full_rect.max.y - 8.0),
    );
    ui.allocate_new_ui(UiBuilder::new().max_rect(bottom_rect), |ui| {
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 6.0);

            // Command prompt + Right-side action buttons row
            ui.horizontal(|ui| {
                let right_reserve = 260.0_f32;
                let prompt_w = (ui.available_width() - right_reserve).max(160.0);

                ui.allocate_ui_with_layout(
                    vec2(prompt_w, 30.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(">")
                                .font(FontId::monospace(13.0))
                                .strong()
                                .color(theme.accent),
                        );
                        ui.add_space(6.0);
                        let edit = egui::TextEdit::singleline(&mut state.command_input)
                            .id(ui.id().with("cli_command_input"))
                            .font(FontId::monospace(12.5))
                            .text_color(theme.text_primary)
                            .hint_text(
                                RichText::new("Type help for a list of commands")
                                    .font(FontId::monospace(12.0))
                                    .color(theme.text_muted),
                            )
                            .frame(false)
                            .desired_width((prompt_w - 24.0).max(100.0));
                        let resp = ui.add(edit);

                        if resp.has_focus() {
                            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                                state.history_up();
                            } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                                state.history_down();
                            }
                        }

                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            let submitted = std::mem::take(&mut state.command_input);
                            state.push_history(&submitted);
                            execute_cli_command(
                                &submitted,
                                player,
                                stream_controller,
                                state,
                                &mut action,
                            );
                            resp.request_focus();
                        }
                    },
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

                    let (theme_rect, theme_resp) =
                        ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
                    let theme_bg = if theme_resp.hovered() {
                        theme.accent
                    } else {
                        theme.accent_muted
                    };
                    ui.painter().rect_filled(
                        theme_rect,
                        Rounding::same(theme.button_rounding),
                        theme_bg,
                    );
                    paint_icon(
                        ui.painter(),
                        Icon::Palette,
                        Rect::from_center_size(theme_rect.center(), vec2(14.0, 14.0)),
                        theme.accent_text,
                    );
                    if theme_resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if theme_resp
                        .on_hover_text("Quick Appearance, Wallpaper & Colors")
                        .clicked()
                    {
                        state.show_quick_settings = !state.show_quick_settings;
                    }

                    if flat_ochre_button(ui, "Enable Eclipse", theme, false).clicked() {
                        action.exit_cli = true;
                    }

                    if flat_ochre_button(ui, "Lyrics", theme, !state.show_lyrics).clicked() {
                        state.show_lyrics = !state.show_lyrics;
                    }
                });
            });

            // Scrollable dismissible command output / playlist / queue panel
            if state.output_message.is_some() || !state.output_rows.is_empty() {
                render_cli_output_panel(ui, theme, state, &mut action);
            }
        });
    });

    if state.show_quick_settings {
        render_cli_quick_settings_popover(
            ui,
            full_rect,
            theme,
            appearance,
            lyrics_cfg,
            state,
            &mut action,
        );
    }

    action
}

fn color_override_row(
    ui: &mut Ui,
    label: &str,
    slot: &mut Option<[u8; 3]>,
    fallback: Color32,
    theme: &Theme,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .font(FontId::monospace(11.0))
                .color(theme.text_secondary),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut rgb = slot.unwrap_or([fallback.r(), fallback.g(), fallback.b()]);
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                *slot = Some(rgb);
                changed = true;
            }
            if slot.is_some()
                && ui
                    .add(
                        egui::Button::new(
                            RichText::new("x")
                                .font(FontId::monospace(10.0))
                                .color(theme.text_muted),
                        )
                        .frame(false),
                    )
                    .on_hover_text("Reset color")
                    .clicked()
            {
                *slot = None;
                changed = true;
            }
        });
    });
    changed
}

fn render_cli_quick_settings_popover(
    ui: &mut Ui,
    canvas_rect: Rect,
    theme: &Theme,
    appearance: &mut AppearanceSettings,
    lyrics_cfg: &mut LyricsSettings,
    state: &mut CliModeState,
    action: &mut CliModeAction,
) {
    let width = 300.0_f32.min((canvas_rect.width() - 24.0).max(200.0));
    let height = 540.0_f32.min((canvas_rect.height() - 64.0).max(200.0));
    let pop_rect = Rect::from_min_size(
        pos2(canvas_rect.max.x - width - 16.0, canvas_rect.max.y - height - 48.0),
        vec2(width, height),
    );
    let _ = ui.allocate_rect(pop_rect, Sense::click());

    let bg = Color32::from_rgba_unmultiplied(
        theme.bg_surface.r(),
        theme.bg_surface.g(),
        theme.bg_surface.b(),
        242,
    );
    ui.painter().rect(
        pop_rect,
        Rounding::same(theme.card_rounding.max(4.0)),
        bg,
        Stroke::new(1.0_f32, theme.border_frame),
    );

    let inner = pop_rect.shrink(10.0);
    ui.allocate_new_ui(UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("QUICK STYLE & WALLPAPER")
                    .font(FontId::monospace(11.0))
                    .strong()
                    .color(theme.text_primary),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("x")
                                .font(FontId::monospace(11.5))
                                .color(theme.text_muted),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    state.show_quick_settings = false;
                }
            });
        });
        ui.add_space(4.0);

        ScrollArea::vertical()
            .id_salt("cli_quick_settings_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 5.0);

                ui.label(
                    RichText::new("BACKGROUND WALLPAPER (FULL-SCREEN)")
                        .font(FontId::monospace(10.0))
                        .color(theme.accent),
                );
                if ui
                    .checkbox(&mut appearance.cli_wallpaper_enabled, "Enable wallpaper")
                    .changed()
                {
                    action.config_changed = true;
                }
                ui.horizontal(|ui| {
                    if ui.small_button("Choose...").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                            .pick_file()
                        {
                            appearance.cli_wallpaper_path = Some(p);
                            appearance.cli_wallpaper_enabled = true;
                            action.config_changed = true;
                        }
                    }
                    if appearance.cli_wallpaper_path.is_some() && ui.small_button("Clear").clicked()
                    {
                        appearance.cli_wallpaper_path = None;
                        action.config_changed = true;
                    }
                    let fit_label = appearance.cli_wallpaper_fit.as_str();
                    if ui.small_button(format!("Fit: {fit_label}")).clicked() {
                        appearance.cli_wallpaper_fit = match appearance.cli_wallpaper_fit {
                            WallpaperFit::Cover => WallpaperFit::Contain,
                            WallpaperFit::Contain => WallpaperFit::Cover,
                        };
                        action.config_changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Dim").font(FontId::monospace(10.5)).color(theme.text_secondary));
                    if ui
                        .add(
                            egui::Slider::new(&mut appearance.cli_wallpaper_dim, 0.0..=0.90)
                                .step_by(0.05)
                                .show_value(false),
                        )
                        .changed()
                    {
                        action.config_changed = true;
                    }
                    ui.label(
                        RichText::new(format!("{:.0}%", appearance.cli_wallpaper_dim * 100.0))
                            .font(FontId::monospace(10.5))
                            .color(theme.text_primary),
                    );
                });

                ui.separator();
                ui.label(
                    RichText::new("CHARACTER OVERLAY (CORNER PNG)")
                        .font(FontId::monospace(10.0))
                        .color(theme.accent),
                );
                if ui
                    .checkbox(&mut appearance.overlay_enabled, "Enable overlay PNG")
                    .changed()
                {
                    action.config_changed = true;
                }
                ui.horizontal(|ui| {
                    if ui.small_button("Choose PNG...").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Images", &["png", "webp", "jpg", "jpeg"])
                            .pick_file()
                        {
                            appearance.overlay_image_path = Some(p);
                            appearance.overlay_enabled = true;
                            action.config_changed = true;
                        }
                    }
                    if appearance.overlay_image_path.is_some() && ui.small_button("Clear").clicked()
                    {
                        appearance.overlay_image_path = None;
                        action.config_changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Opacity").font(FontId::monospace(10.5)).color(theme.text_secondary));
                    if ui
                        .add(
                            egui::Slider::new(&mut appearance.overlay_opacity, 0.10..=1.0)
                                .step_by(0.05)
                                .show_value(false),
                        )
                        .changed()
                    {
                        action.config_changed = true;
                    }
                    ui.label(
                        RichText::new(format!("{:.0}%", appearance.overlay_opacity * 100.0))
                            .font(FontId::monospace(10.5))
                            .color(theme.text_primary),
                    );
                });

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("TERMINAL COLORS")
                            .font(FontId::monospace(10.0))
                            .color(theme.accent),
                    );
                    if !appearance.terminal_colors.is_empty() && ui.small_button("Reset").clicked() {
                        appearance.terminal_colors = Default::default();
                        action.colors_changed = true;
                    }
                });
                action.colors_changed |= color_override_row(ui, "Canvas", &mut appearance.terminal_colors.canvas_bg, theme.bg_cli_canvas, theme);
                action.colors_changed |= color_override_row(ui, "Player bar", &mut appearance.terminal_colors.player_bar_bg, theme.bg_player_bar, theme);
                action.colors_changed |= color_override_row(ui, "Accent", &mut appearance.terminal_colors.accent, theme.accent, theme);
                action.colors_changed |= color_override_row(ui, "Border", &mut appearance.terminal_colors.border, theme.border_frame, theme);
                action.colors_changed |= color_override_row(ui, "Text", &mut appearance.terminal_colors.text_primary, theme.text_primary, theme);

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("LYRICS COLORS")
                            .font(FontId::monospace(10.0))
                            .color(theme.accent),
                    );
                    if !lyrics_cfg.lyrics_colors.is_empty() && ui.small_button("Reset").clicked() {
                        lyrics_cfg.lyrics_colors = Default::default();
                        action.colors_changed = true;
                    }
                });
                action.colors_changed |= color_override_row(ui, "Active", &mut lyrics_cfg.lyrics_colors.active_color, theme.lyric_active, theme);
                let default_up = theme.lyric_upcoming.unwrap_or(theme.lyric_near);
                action.colors_changed |= color_override_row(ui, "Upcoming", &mut lyrics_cfg.lyrics_colors.upcoming_color, default_up, theme);
                action.colors_changed |= color_override_row(ui, "Inactive", &mut lyrics_cfg.lyrics_colors.inactive_color, theme.lyric_near, theme);

                ui.add_space(4.0);
                if ui.button("Full Settings...").clicked() {
                    state.show_quick_settings = false;
                    action.open_theme_settings = true;
                }
            });
    });
}

fn render_cli_output_panel(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut CliModeState,
    action: &mut CliModeAction,
) {
    let mut should_dismiss = false;
    let panel_bg = Color32::from_rgba_unmultiplied(
        theme.bg_surface.r(),
        theme.bg_surface.g(),
        theme.bg_surface.b(),
        215,
    );
    egui::Frame::none()
        .fill(panel_bg)
        .stroke(Stroke::new(1.0_f32, theme.border_frame))
        .rounding(Rounding::same(theme.card_rounding.max(4.0)))
        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
        .show(ui, |ui| {
            // Override Layout::bottom_up inherited from bottom_rect so header + rows flow top-down.
            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
            ui.horizontal(|ui| {
                if let Some(ref msg) = state.output_message {
                    ui.label(
                        RichText::new(msg)
                            .font(FontId::monospace(11.5))
                            .color(theme.text_primary),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close_resp = ui.add(
                        egui::Button::new(
                            RichText::new("x")
                                .font(FontId::monospace(11.5))
                                .color(theme.text_muted),
                        )
                        .frame(false),
                    );
                    if close_resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if close_resp.on_hover_text("Dismiss (Esc or clear)").clicked() {
                        should_dismiss = true;
                    }
                });
            });

            if !state.output_rows.is_empty() {
                ui.add_space(4.0);
                ScrollArea::vertical()
                    .id_salt("cli_output_panel_scroll")
                    .max_height(145.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                        for row in &state.output_rows {
                            match &row.kind {
                                CliOutputRowKind::Text => {
                                    ui.label(
                                        RichText::new(&row.label)
                                            .font(FontId::monospace(11.5))
                                            .color(theme.text_secondary),
                                    );
                                }
                                CliOutputRowKind::Playlist { index_1_based } => {
                                    let btn = ui.add(
                                        egui::Button::new(
                                            RichText::new(&row.label)
                                                .font(FontId::monospace(11.5))
                                                .color(theme.text_primary),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE),
                                    );
                                    if btn.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    if btn.clicked() {
                                        action.play_playlist_arg =
                                            Some(index_1_based.to_string());
                                    }
                                }
                                CliOutputRowKind::QueueTrack { upcoming_1_based } => {
                                    if let Some(idx) = upcoming_1_based {
                                        let btn = ui.add(
                                            egui::Button::new(
                                                RichText::new(&row.label)
                                                    .font(FontId::monospace(11.5))
                                                    .color(theme.text_secondary),
                                            )
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                        );
                                        if btn.hovered() {
                                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                        }
                                        if btn.clicked() {
                                            action.queue_jump = Some(*idx);
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new(&row.label)
                                                .font(FontId::monospace(11.5))
                                                .strong()
                                                .color(theme.accent),
                                        );
                                    }
                                }
                            }
                        }
                    });
            }
            });
        });
    if should_dismiss {
        state.clear_output();
    }
}

fn flat_ochre_button(
    ui: &mut Ui,
    label: &str,
    theme: &Theme,
    muted_outline: bool,
) -> egui::Response {
    let font = FontId::monospace(12.0);
    let (fill, text_col, stroke) = if muted_outline {
        (
            Color32::from_rgba_unmultiplied(
                theme.bg_surface.r(),
                theme.bg_surface.g(),
                theme.bg_surface.b(),
                180,
            ),
            theme.text_primary,
            Stroke::new(1.0_f32, theme.border_frame),
        )
    } else {
        (theme.accent_muted, theme.accent_text, Stroke::NONE)
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, text_col);
    let size = vec2(galley.size().x + 20.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());

    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let bg = if resp.hovered() && !muted_outline {
        theme.accent
    } else if resp.hovered() {
        theme.surface_hover
    } else {
        fill
    };
    let rounding = Rounding::same(theme.button_rounding);
    ui.painter().rect_filled(rect, rounding, bg);
    if stroke != Stroke::NONE {
        ui.painter().rect_stroke(rect, rounding, stroke);
    }
    let text_pos = pos2(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, text_col);
    resp
}

fn render_cli_center(
    ui: &mut Ui,
    player: &mut PlayerController,
    stream_controller: Option<&StreamController>,
    theme: &Theme,
    show_lyrics: bool,
    rect: Rect,
    action: &mut CliModeAction,
) {
    if show_lyrics {
        let (pos_secs, _) = current_playback_time(player, stream_controller);
        let pos_ms = (pos_secs * 1000.0).max(0.0) as u64;
        let is_playing = player.engine.is_playing() || player.is_stream_active();
        let view_cfg = LyricsViewConfig {
            font_size: player.lyrics_font_size,
            line_spacing: 12.0,
            autoscroll: player.synced_autoscroll,
            word_sync_estimate: player.word_sync_estimate,
            show_romaji: true,
            alignment: Align::Center,
            show_active_bar: false,
            show_offset_controls: true,
            global_offset_ms: player.global_lyrics_offset_ms,
            track_offset_ms: player.lyrics_offset_ms,
            max_width: Some(700.0),
        };
        if let Some(res) = render_player_lyrics(
            ui,
            "cli_mode_synced_lyrics",
            player,
            pos_ms,
            is_playing,
            theme,
            view_cfg,
        ) {
            if let Ok(act) = res {
                match act {
                    LyricsViewAction::SeekMs(ms) => {
                        action.seek_to_secs = Some(ms as f64 / 1000.0);
                    }
                    LyricsViewAction::AdjustOffsetMs(delta) => {
                        player.adjust_lyrics_offset_ms(delta);
                    }
                    LyricsViewAction::ResetOffset => {
                        player.set_lyrics_offset_ms(0);
                    }
                }
            }
            return;
        }
    }

    // Graceful centered Track / Artist / Album fallback when lyrics are hidden or unavailable
    let (title, artist, album) = if let Some(track) = player.current_track() {
        (
            track.display_title().to_string(),
            track.display_artist().to_string(),
            if track.album.trim().is_empty() {
                "Unknown Album".to_string()
            } else {
                track.album.clone()
            },
        )
    } else if let Some(ref stream) = player.active_stream_track {
        (
            stream.display_title().to_string(),
            stream.display_artist().to_string(),
            stream.album.clone(),
        )
    } else {
        (
            "No Track Playing".to_string(),
            "Run 'play song <name>' or click Enable Eclipse to browse".to_string(),
            String::new(),
        )
    };

    let top_pad = ((rect.height() - 80.0) * 0.42).max(0.0);
    ui.vertical_centered(|ui| {
        ui.add_space(top_pad);
        ui.label(
            RichText::new(title)
                .font(FontId::monospace(18.0))
                .strong()
                .color(theme.lyric_active),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new(artist)
                .font(FontId::monospace(13.0))
                .color(theme.text_secondary),
        );
        if !album.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(album)
                    .font(FontId::monospace(11.5))
                    .color(theme.text_muted),
            );
        }
    });
}

fn execute_cli_command(
    raw: &str,
    player: &mut PlayerController,
    stream_controller: Option<&StreamController>,
    state: &mut CliModeState,
    action: &mut CliModeAction,
) {
    match parse_cli_command(raw) {
        CliCommand::Empty => {
            state.clear_output();
        }
        CliCommand::Clear => {
            state.clear_output();
        }
        CliCommand::Help => {
            state.set_output_panel(
                "CLI Commands (Esc or clear to dismiss)",
                vec![
                    CliOutputRow {
                        label: "play | play song <name> | pause | next | prev".to_string(),
                        kind: CliOutputRowKind::Text,
                    },
                    CliOutputRow {
                        label: "playlist | playlist <num|name> | play playlist <name>".to_string(),
                        kind: CliOutputRowKind::Text,
                    },
                    CliOutputRow {
                        label: "queue | queue add <song> | queue <num> | q jump <num> | queue clear".to_string(),
                        kind: CliOutputRowKind::Text,
                    },
                    CliOutputRow {
                        label: "vol <0-100> | shuffle | repeat | lyrics | search <q> | theme <name>".to_string(),
                        kind: CliOutputRowKind::Text,
                    },
                    CliOutputRow {
                        label: "offset [global] <±ms|±Ns> | color <accent|bg|lyrics #RRGGBB | reset>"
                            .to_string(),
                        kind: CliOutputRowKind::Text,
                    },
                    CliOutputRow {
                        label: "wallpaper off | wallpaper dim <0-90> | ui | clear".to_string(),
                        kind: CliOutputRowKind::Text,
                    },
                ],
            );
        }
        CliCommand::Play => {
            if player.playback_source.is_stream() && player.engine.current_path().is_none() {
                if let Some(sc) = stream_controller {
                    sc.resume(player.stream_provider_id().unwrap_or("spotify"));
                }
            } else if player.current_track().is_some() {
                player.engine.play();
            } else if !player.queue.is_empty() {
                player.play_index(0);
            }
            state.set_output_text("Playback resumed");
        }
        CliCommand::PlaySong(query) => {
            action.play_song_query = Some(query);
        }
        CliCommand::ListPlaylists => {
            action.list_playlists = true;
        }
        CliCommand::PlayPlaylist(arg) => {
            action.play_playlist_arg = Some(arg);
        }
        CliCommand::ShowQueue => {
            action.show_queue = true;
        }
        CliCommand::QueueAdd(query) => {
            action.queue_add_query = Some(query);
        }
        CliCommand::QueueJump(num) => {
            action.queue_jump = Some(num);
        }
        CliCommand::QueueClear => {
            action.queue_clear = true;
        }
        CliCommand::WallpaperOff => {
            action.wallpaper_off = true;
        }
        CliCommand::WallpaperDim(pct) => {
            action.wallpaper_dim = Some((pct as f32) / 100.0);
        }
        CliCommand::OffsetShow => {
            action.offset_show = true;
        }
        CliCommand::OffsetTrack(ms) => {
            action.offset_track_ms = Some(ms);
        }
        CliCommand::OffsetGlobal(ms) => {
            action.offset_global_ms = Some(ms);
        }
        CliCommand::ColorAccent(rgb) => {
            action.color_accent = Some(rgb);
        }
        CliCommand::ColorBg(rgb) => {
            action.color_bg = Some(rgb);
        }
        CliCommand::ColorLyrics(rgb) => {
            action.color_lyrics = Some(rgb);
        }
        CliCommand::ColorReset => {
            action.color_reset = true;
        }
        CliCommand::Pause => {
            if player.playback_source.is_stream() && player.engine.current_path().is_none() {
                if let Some(sc) = stream_controller {
                    sc.pause(player.stream_provider_id().unwrap_or("spotify"));
                }
            } else {
                player.engine.pause();
            }
            state.set_output_text("Playback paused");
        }
        CliCommand::Next => {
            player.next();
            state.set_output_text("Skipped to next track");
        }
        CliCommand::Prev => {
            player.prev();
            state.set_output_text("Returned to previous track");
        }
        CliCommand::Shuffle => {
            player.toggle_shuffle();
            state.set_output_text(if player.shuffle {
                "Shuffle: ON"
            } else {
                "Shuffle: OFF"
            });
        }
        CliCommand::Repeat => {
            player.cycle_repeat();
            let label = match player.repeat {
                RepeatMode::Off => "Repeat: OFF",
                RepeatMode::All => "Repeat: ALL",
                RepeatMode::One => "Repeat: ONE",
            };
            state.set_output_text(label);
        }
        CliCommand::Lyrics => {
            state.show_lyrics = !state.show_lyrics;
            state.set_output_text(if state.show_lyrics {
                "Lyrics display: ON"
            } else {
                "Lyrics display: OFF"
            });
        }
        CliCommand::ExitCli => {
            state.clear_output();
            action.exit_cli = true;
        }
        CliCommand::Theme(name) => {
            state.set_output_text(format!("Switching theme to '{name}'..."));
            action.switch_theme = Some(name);
        }
        CliCommand::Search(query) => {
            state.clear_output();
            action.search_query = Some(query);
            action.exit_cli = true;
        }
        CliCommand::Volume(pct) => {
            let vol = (pct as f32) / 100.0;
            if player.engine.is_muted() && pct > 0 {
                player.engine.set_muted(false);
            }
            player.engine.set_volume(vol);
            state.set_output_text(format!("Volume set to {pct}%"));
        }
        CliCommand::Unknown(cmd) => {
            state.set_output_text(format!("Unknown command '{cmd}'. Type 'help' for commands."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: i64, title: &str, artist: &str) -> Track {
        Track {
            id,
            path: format!("C:\\Music\\{id}.flac"),
            title: title.to_string(),
            artist: artist.to_string(),
            album: "Test Album".to_string(),
            album_artist: artist.to_string(),
            duration_secs: 180.0,
            ..Track::default()
        }
    }

    #[test]
    fn test_quote_aware_tokenizer() {
        assert_eq!(
            tokenize_cli_args("play song \"Midnight City\""),
            vec!["play", "song", "Midnight City"]
        );
        assert_eq!(
            tokenize_cli_args("playlist 'Late Night'"),
            vec!["playlist", "Late Night"]
        );
        assert_eq!(
            tokenize_cli_args("play   daft   punk"),
            vec!["play", "daft", "punk"]
        );
    }

    #[test]
    fn test_parse_cli_commands_and_expanded_syntax() {
        assert_eq!(parse_cli_command("  help "), CliCommand::Help);
        assert_eq!(parse_cli_command("PLAY"), CliCommand::Play);
        assert_eq!(
            parse_cli_command("play song \"Daft Punk\""),
            CliCommand::PlaySong("Daft Punk".to_string())
        );
        assert_eq!(
            parse_cli_command("play midnight city"),
            CliCommand::PlaySong("midnight city".to_string())
        );
        assert_eq!(parse_cli_command("playlist"), CliCommand::ListPlaylists);
        assert_eq!(
            parse_cli_command("playlist 2"),
            CliCommand::PlayPlaylist("2".to_string())
        );
        assert_eq!(
            parse_cli_command("play playlist \"Night Drive\""),
            CliCommand::PlayPlaylist("Night Drive".to_string())
        );
        assert_eq!(parse_cli_command("queue"), CliCommand::ShowQueue);
        assert_eq!(parse_cli_command("q"), CliCommand::ShowQueue);
        assert_eq!(
            parse_cli_command("queue add Starboy"),
            CliCommand::QueueAdd("Starboy".to_string())
        );
        assert_eq!(parse_cli_command("queue 3"), CliCommand::QueueJump(3));
        assert_eq!(parse_cli_command("q jump 2"), CliCommand::QueueJump(2));
        assert_eq!(parse_cli_command("queue clear"), CliCommand::QueueClear);
        assert_eq!(parse_cli_command("wallpaper off"), CliCommand::WallpaperOff);
        assert_eq!(parse_cli_command("wallpaper dim 70"), CliCommand::WallpaperDim(70));
        assert_eq!(parse_cli_command("wallpaper dim 120"), CliCommand::WallpaperDim(90));
        assert_eq!(parse_cli_command("offset"), CliCommand::OffsetShow);
        assert_eq!(parse_cli_command("offset +500"), CliCommand::OffsetTrack(500));
        assert_eq!(parse_cli_command("offset -250"), CliCommand::OffsetTrack(-250));
        assert_eq!(parse_cli_command("offset +1.5s"), CliCommand::OffsetTrack(1500));
        assert_eq!(parse_cli_command("offset 0"), CliCommand::OffsetTrack(0));
        assert_eq!(parse_cli_command("offset global +200"), CliCommand::OffsetGlobal(200));
        assert_eq!(
            parse_cli_command("color accent #FFAA33"),
            CliCommand::ColorAccent([255, 170, 51])
        );
        assert_eq!(
            parse_cli_command("color bg #120809"),
            CliCommand::ColorBg([18, 8, 9])
        );
        assert_eq!(
            parse_cli_command("color lyrics #EAEAEA"),
            CliCommand::ColorLyrics([234, 234, 234])
        );
        assert_eq!(parse_cli_command("color reset"), CliCommand::ColorReset);
        assert!(matches!(parse_cli_command("color accent badhex"), CliCommand::Unknown(_)));
        assert_eq!(parse_cli_command("clear"), CliCommand::Clear);
        assert_eq!(parse_cli_command("pause"), CliCommand::Pause);
        assert_eq!(parse_cli_command("next"), CliCommand::Next);
        assert_eq!(parse_cli_command("prev"), CliCommand::Prev);
        assert_eq!(parse_cli_command("shuffle"), CliCommand::Shuffle);
        assert_eq!(parse_cli_command("repeat"), CliCommand::Repeat);
        assert_eq!(parse_cli_command("lyrics"), CliCommand::Lyrics);
        assert_eq!(parse_cli_command("library"), CliCommand::ExitCli);
        assert_eq!(parse_cli_command("ui"), CliCommand::ExitCli);
        assert_eq!(
            parse_cli_command("theme crimson"),
            CliCommand::Theme("crimson".to_string())
        );
        assert_eq!(parse_cli_command("vol 75"), CliCommand::Volume(75));
        assert_eq!(parse_cli_command("vol 150"), CliCommand::Volume(100));
        assert_eq!(
            parse_cli_command("search daft punk"),
            CliCommand::Search("daft punk".to_string())
        );
        assert!(matches!(parse_cli_command("bogus"), CliCommand::Unknown(_)));
    }

    #[test]
    fn test_find_best_track_and_playlist_match() {
        let tracks = vec![
            sample_track(1, "Time in a Bottle", "Jim Croce"),
            sample_track(2, "Time", "Pink Floyd"),
            sample_track(3, "Midnight City", "M83"),
        ];
        assert_eq!(find_best_track_match(&tracks, "time").unwrap().id, 2);
        assert_eq!(find_best_track_match(&tracks, "m83 midnight").unwrap().id, 3);
        assert!(find_best_track_match(&tracks, "nonexistent").is_none());

        let playlists = vec![
            Playlist {
                id: 10,
                name: "Chillwave".to_string(),
                description: String::new(),
                created: 0.0,
                track_count: 5,
            },
            Playlist {
                id: 11,
                name: "Night Drive".to_string(),
                description: String::new(),
                created: 0.0,
                track_count: 8,
            },
        ];
        assert_eq!(find_best_playlist_match(&playlists, "2").unwrap().1.id, 11);
        assert_eq!(find_best_playlist_match(&playlists, "chill").unwrap().1.id, 10);
    }

    #[test]
    fn test_cli_mode_toggle_and_theme_transitions() {
        let crimson = Theme::crimson_terminal();
        let eclipse_dark = Theme::eclipse_dark(None);

        let mut cli_mode_active = false;
        sync_cli_mode_on_theme_change(&mut cli_mode_active, &crimson);
        assert!(cli_mode_active);

        cli_mode_active = false;
        assert!(!cli_mode_active);

        if crimson.supports_cli_mode {
            cli_mode_active = true;
        }
        assert!(cli_mode_active);

        sync_cli_mode_on_theme_change(&mut cli_mode_active, &eclipse_dark);
        assert!(!cli_mode_active);
    }

    #[test]
    fn test_overlay_and_wallpaper_sync_handles_valid_and_clear() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let img_path = dir.path().join("overlay.png");
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 128]));
        img.save(&img_path).expect("save png");

        let ctx = Context::default();
        let mut overlay = OverlayArtState::default();
        overlay.sync(&ctx, Some(&img_path));
        assert!(overlay.inner.texture.is_some());
        assert_eq!(overlay.inner.size, vec2(4.0, 4.0));
        overlay.sync(&ctx, None);
        assert!(overlay.inner.texture.is_none());

        let mut wall = WallpaperState::default();
        wall.sync(&ctx, Some(&img_path));
        assert!(wall.inner.texture.is_some());
        wall.sync(&ctx, None);
        assert!(wall.inner.texture.is_none());
    }

    #[test]
    fn test_cover_uv_crop_math_across_aspect_ratios() {
        let wide_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(2560.0, 1080.0));
        let tall_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1080.0));

        // 1. Landscape 16:9 image on 21:9 ultrawide -> crops vertically cleanly
        let uv1 = compute_cover_uv(vec2(1920.0, 1080.0), wide_rect);
        assert!(uv1.min.x >= 0.0 && uv1.max.x <= 1.0);
        assert!(uv1.min.y > 0.0 && uv1.max.y < 1.0);
        assert!((uv1.min.y - (1.0 - uv1.max.y)).abs() < 1e-5);

        // 2. Portrait image on 16:9 -> crops vertically, U span = 1.0
        let uv2 = compute_cover_uv(vec2(1080.0, 1920.0), tall_rect);
        assert_eq!(uv2.min.x, 0.0);
        assert_eq!(uv2.max.x, 1.0);
        assert!(uv2.min.y > 0.2 && uv2.max.y < 0.8);

        // 3. Square image on 16:9 -> crops vertically
        let uv3 = compute_cover_uv(vec2(1000.0, 1000.0), tall_rect);
        assert_eq!(uv3.min.x, 0.0);
        assert_eq!(uv3.max.x, 1.0);
        assert!((uv3.height() - (9.0 / 16.0)).abs() < 1e-4);

        // 4. Ultrawide image on 16:9 -> crops horizontally cleanly
        let uv4 = compute_cover_uv(vec2(3440.0, 1440.0), tall_rect);
        assert_eq!(uv4.min.y, 0.0);
        assert_eq!(uv4.max.y, 1.0);
        assert!(uv4.min.x > 0.0 && uv4.max.x < 1.0);
    }

    #[test]
    fn test_cli_output_panel_renders_top_down_inside_bottom_up_parent() {
        let ctx = egui::Context::default();
        let theme = Theme::crimson_terminal();
        let mut state = CliModeState {
            output_message: Some("Playlists (3)".to_string()),
            output_rows: vec![
                CliOutputRow { label: "1. First".to_string(), kind: CliOutputRowKind::Text },
                CliOutputRow { label: "2. Second".to_string(), kind: CliOutputRowKind::Text },
                CliOutputRow { label: "3. Third".to_string(), kind: CliOutputRowKind::Text },
            ],
            ..Default::default()
        };
        let mut action = CliModeAction::default();

        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    render_cli_output_panel(ui, &theme, &mut state, &mut action);
                });
            });
        });

        let find_y = |needle: &str| -> Option<f32> {
            fn walk(shape: &egui::epaint::Shape, needle: &str) -> Option<f32> {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().contains(needle) => Some(t.pos.y),
                    egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| walk(s, needle)),
                    _ => None,
                }
            }
            out.shapes.iter().find_map(|cs| walk(&cs.shape, needle))
        };

        let y_hdr = find_y("Playlists (3)").expect("header rendered");
        let y_1 = find_y("1. First").expect("row 1 rendered");
        let y_2 = find_y("2. Second").expect("row 2 rendered");
        let y_3 = find_y("3. Third").expect("row 3 rendered");
        assert!(y_hdr < y_1 && y_1 < y_2 && y_2 < y_3, "expected top-down order: hdr={y_hdr}, 1={y_1}, 2={y_2}, 3={y_3}");
    }
}
