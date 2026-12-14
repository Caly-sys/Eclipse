use crate::audio::PlayerController;
use crate::config::{
    AppearanceSettings, LyricsSettings, OverlayAnchor, RepeatMode, TerminalColorOverrides,
    WallpaperFit,
};
use crate::library::model::{Playlist, Track};
use crate::streams::controller::StreamController;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::lyrics_view::{render_player_lyrics, LyricsViewAction, LyricsViewConfig};
use crate::ui::bento_player_bar::current_playback_time;
use crate::ui::theme::{contrast_text_for, Theme};
use crate::ui::views::settings::pill_toggle_switch;
use egui::{
    pos2, vec2, Align, Color32, ColorImage, Context, CursorIcon, FontId, Key, Layout, Margin, Rect,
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

pub const OVERLAY_POS_MIN: f32 = -0.15;
pub const OVERLAY_POS_MAX: f32 = 1.15;

fn compute_overlay_draw_size(canvas: Rect, img_size: egui::Vec2, scale: f32) -> egui::Vec2 {
    let scale = scale.clamp(0.1, 3.0);
    let mut draw_size = img_size * scale;
    let max_w = (canvas.width() * 0.65).max(32.0);
    let max_h = (canvas.height() * 0.75).max(32.0);
    let fit_ratio = (max_w / draw_size.x.max(1.0))
        .min(max_h / draw_size.y.max(1.0))
        .min(1.0);
    draw_size *= fit_ratio;
    draw_size
}

fn overlay_visible_min_bounds(canvas: Rect, draw_size: egui::Vec2) -> (f32, f32, f32, f32) {
    let min_vis_x = (draw_size.x * 0.25)
        .max(24.0)
        .min(draw_size.x)
        .min(canvas.width());
    let min_vis_y = (draw_size.y * 0.25)
        .max(24.0)
        .min(draw_size.y)
        .min(canvas.height());
    (
        canvas.min.x - (draw_size.x - min_vis_x),
        canvas.max.x - min_vis_x,
        canvas.min.y - (draw_size.y - min_vis_y),
        canvas.max.y - min_vis_y,
    )
}

/// Maps normalized `(pos_x, pos_y)` to a canvas-relative overlay rectangle while
/// guaranteeing at least 25% of the image remains visible and grabbable inside `canvas`.
pub fn compute_overlay_rect(
    canvas: Rect,
    img_size: egui::Vec2,
    scale: f32,
    pos_x: f32,
    pos_y: f32,
) -> Rect {
    let draw_size = compute_overlay_draw_size(canvas, img_size, scale);
    let travel_x = (canvas.width() - draw_size.x).max(0.0);
    let travel_y = (canvas.height() - draw_size.y).max(0.0);
    let px = pos_x.clamp(OVERLAY_POS_MIN, OVERLAY_POS_MAX);
    let py = pos_y.clamp(OVERLAY_POS_MIN, OVERLAY_POS_MAX);
    let (min_x, max_x, min_y, max_y) = overlay_visible_min_bounds(canvas, draw_size);
    let x = (canvas.min.x + px * travel_x).clamp(min_x, max_x);
    let y = (canvas.min.y + py * travel_y).clamp(min_y, max_y);
    Rect::from_min_size(pos2(x, y), draw_size)
}

/// Applies a pixel drag delta and returns clamped normalized `(pos_x, pos_y)` coordinates.
pub fn apply_overlay_drag_delta(
    canvas: Rect,
    img_size: egui::Vec2,
    scale: f32,
    pos: (f32, f32),
    delta: egui::Vec2,
) -> (f32, f32) {
    let rect = compute_overlay_rect(canvas, img_size, scale, pos.0, pos.1);
    let draw_size = rect.size();
    let (min_x, max_x, min_y, max_y) = overlay_visible_min_bounds(canvas, draw_size);
    let next_x = (rect.min.x + delta.x).clamp(min_x, max_x);
    let next_y = (rect.min.y + delta.y).clamp(min_y, max_y);
    let travel_x = (canvas.width() - draw_size.x).max(0.0);
    let travel_y = (canvas.height() - draw_size.y).max(0.0);
    let norm_x = if travel_x > 1.0 {
        ((next_x - canvas.min.x) / travel_x).clamp(OVERLAY_POS_MIN, OVERLAY_POS_MAX)
    } else {
        pos.0
    };
    let norm_y = if travel_y > 1.0 {
        ((next_y - canvas.min.y) / travel_y).clamp(OVERLAY_POS_MIN, OVERLAY_POS_MAX)
    } else {
        pos.1
    };
    (norm_x, norm_y)
}

fn paint_dashed_rect(painter: &egui::Painter, rect: Rect, stroke: Stroke) {
    let corners = [
        (rect.left_top(), rect.right_top()),
        (rect.right_top(), rect.right_bottom()),
        (rect.right_bottom(), rect.left_bottom()),
        (rect.left_bottom(), rect.left_top()),
    ];
    let dash = 6.0_f32;
    let gap = 4.0_f32;
    for (start, end) in corners {
        let delta = end - start;
        let len = delta.length();
        if len <= f32::EPSILON {
            continue;
        }
        let dir = delta / len;
        let mut t = 0.0_f32;
        while t < len {
            let t_end = (t + dash).min(len);
            painter.line_segment([start + dir * t, start + dir * t_end], stroke);
            t += dash + gap;
        }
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

    pub fn size(&self) -> Option<egui::Vec2> {
        let size = self.inner.size;
        (self.inner.texture.is_some() && size.x > 0.0 && size.y > 0.0).then_some(size)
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

        let (pos_x, pos_y) = appearance.resolved_overlay_pos();
        let dest_rect = compute_overlay_rect(
            canvas_rect,
            size,
            appearance.overlay_scale,
            pos_x,
            pos_y,
        );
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
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpCategory {
    All,
    Library,
    Audio,
    Visuals,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SeekTarget {
    AbsoluteSecs(f64),
    RelativeSecs(f64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueNextTarget {
    Index(usize),
    Query(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliTrimAction {
    Show,
    SetStart,
    SetEnd,
    Clear,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CliCommand {
    Empty,
    Clear,
    Help(HelpCategory),
    Play,
    PlayPause,
    Pick(usize),
    PlaySong(String),
    FindTracks(String),
    ListPlaylists,
    PlayPlaylist(String),
    PlaylistAdd(String),
    ListAlbums,
    PlayAlbum(String),
    ListArtists,
    PlayArtist(String),
    ShowQueue,
    QueueAdd(String),
    QueueNext(QueueNextTarget),
    QueueJump(usize),
    QueueRemove(usize),
    QueueClear,
    ToggleFavorite,
    ListFavorites,
    RandomMix(Option<usize>),
    Seek(SeekTarget),
    ListDevices,
    SelectDevice(String),
    Exclusive(Option<bool>),
    CrossfadeShow,
    Crossfade(f32),
    Trim(CliTrimAction),
    TrackInfo,
    WallpaperOff,
    WallpaperDim(u8),
    OverlayStatus,
    OverlayEnabled(bool),
    OverlayScale(f32),
    OverlayReset,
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
    Lyrics(Option<bool>),
    LyricsRefetch,
    Romaji(Option<bool>),
    ExitCli,
    Theme(String),
    Search(String),
    VolumeShow,
    Volume(u8),
    Speed(f32),
    PitchLock(bool),
    LoopA,
    LoopB,
    LoopClear,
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
                if let Some(next_ch) = chars.next_if(|&c| c == q || c == '\\') {
                    current.push(next_ch);
                    continue;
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

/// Parse `seek` argument (`+15`, `-10`, `+1.5s`, `90`, `90s`, `1:42`, `0:05.5`).
pub fn parse_seek_target(raw: &str) -> Option<SeekTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('+') || trimmed.starts_with('-') {
        let num_str = trimmed.strip_suffix('s').unwrap_or(trimmed).trim();
        let delta: f64 = num_str.parse().ok()?;
        if !delta.is_finite() {
            return None;
        }
        return Some(SeekTarget::RelativeSecs(delta));
    }
    let no_unit = trimmed.strip_suffix('s').unwrap_or(trimmed).trim();
    if no_unit.contains(':') {
        let ms = crate::library::model::parse_timecode_ms(no_unit).ok()??;
        return Some(SeekTarget::AbsoluteSecs(ms as f64 / 1000.0));
    }
    let abs: f64 = no_unit.parse().ok()?;
    if abs.is_finite() && abs >= 0.0 {
        Some(SeekTarget::AbsoluteSecs(abs))
    } else {
        None
    }
}

fn parse_optional_bool_flag(rest: &[String]) -> Result<Option<bool>, ()> {
    if rest.is_empty() {
        return Ok(None);
    }
    if rest.len() > 1 {
        return Err(());
    }
    match rest[0].to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok(Some(true)),
        "off" | "false" | "0" => Ok(Some(false)),
        _ => Err(()),
    }
}

pub fn parse_cli_command(input: &str) -> CliCommand {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return CliCommand::Empty;
    }
    if let Some(after_slash) = trimmed.strip_prefix('/') {
        let q = after_slash.trim();
        let unquoted = if (q.starts_with('"') && q.ends_with('"') && q.len() >= 2)
            || (q.starts_with('\'') && q.ends_with('\'') && q.len() >= 2)
        {
            q[1..q.len() - 1].trim()
        } else {
            q
        };
        return if unquoted.is_empty() {
            CliCommand::Unknown("Usage: /<query>".to_string())
        } else {
            CliCommand::FindTracks(unquoted.to_string())
        };
    }

    let tokens = tokenize_cli_args(trimmed);
    if tokens.is_empty() {
        return CliCommand::Empty;
    }

    let cmd = tokens[0].to_ascii_lowercase();
    let rest = &tokens[1..];
    let rest_joined = rest.join(" ");

    match cmd.as_str() {
        "help" | "?" => match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            None | Some("all") => CliCommand::Help(HelpCategory::All),
            Some("library" | "lib") => CliCommand::Help(HelpCategory::Library),
            Some("audio" | "playback" | "sound") => CliCommand::Help(HelpCategory::Audio),
            Some("visuals" | "visual" | "lyrics" | "style") => CliCommand::Help(HelpCategory::Visuals),
            Some(_) => CliCommand::Unknown("Usage: help [library|audio|visuals]".to_string()),
        },
        "clear" | "cls" => CliCommand::Clear,
        "p" => CliCommand::PlayPause,
        "pick" => match rest.first().and_then(|s| s.parse::<usize>().ok()) {
            Some(num) if rest.len() == 1 && num >= 1 => CliCommand::Pick(num),
            _ => CliCommand::Unknown("Usage: pick <number>".to_string()),
        },
        "play" => {
            if rest.is_empty() {
                CliCommand::Play
            } else if rest.len() == 1 && rest[0].chars().all(|c| c.is_ascii_digit()) {
                match rest[0].parse::<usize>() {
                    Ok(num) if num >= 1 => CliCommand::Pick(num),
                    _ => CliCommand::Unknown("List index must start at 1".to_string()),
                }
            } else {
                let sub = rest[0].to_ascii_lowercase();
                if sub == "playlist" || sub == "pl" {
                    let arg = rest[1..].join(" ");
                    if arg.trim().is_empty() {
                        CliCommand::ListPlaylists
                    } else {
                        CliCommand::PlayPlaylist(arg)
                    }
                } else if sub == "album" || sub == "albums" {
                    let arg = rest[1..].join(" ");
                    if arg.trim().is_empty() {
                        CliCommand::ListAlbums
                    } else {
                        CliCommand::PlayAlbum(arg)
                    }
                } else if sub == "artist" || sub == "artists" {
                    let arg = rest[1..].join(" ");
                    if arg.trim().is_empty() {
                        CliCommand::ListArtists
                    } else {
                        CliCommand::PlayArtist(arg)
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
        "find" => {
            if rest_joined.trim().is_empty() {
                CliCommand::Unknown("Usage: find <query> (or /<query>)".to_string())
            } else {
                CliCommand::FindTracks(rest_joined)
            }
        }
        "playlist" | "playlists" | "pl" => {
            if rest.is_empty() {
                CliCommand::ListPlaylists
            } else if rest[0].eq_ignore_ascii_case("add") {
                let target = rest[1..].join(" ");
                if target.trim().is_empty() {
                    CliCommand::Unknown("Usage: pl add <playlist>".to_string())
                } else {
                    CliCommand::PlaylistAdd(target)
                }
            } else {
                CliCommand::PlayPlaylist(rest_joined)
            }
        }
        "album" | "albums" => {
            if rest.is_empty() {
                CliCommand::ListAlbums
            } else {
                CliCommand::PlayAlbum(rest_joined)
            }
        }
        "artist" | "artists" => {
            if rest.is_empty() {
                CliCommand::ListArtists
            } else {
                CliCommand::PlayArtist(rest_joined)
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
                            CliCommand::Unknown("Usage: q add <song>".to_string())
                        } else {
                            CliCommand::QueueAdd(arg)
                        }
                    }
                    "next" => {
                        let arg = rest[1..].join(" ");
                        let trimmed_arg = arg.trim();
                        if trimmed_arg.is_empty() {
                            CliCommand::Unknown("Usage: q next <num|song>".to_string())
                        } else if rest.len() == 2 && trimmed_arg.chars().all(|c| c.is_ascii_digit()) {
                            match trimmed_arg.parse::<usize>() {
                                Ok(num) if num >= 1 => {
                                    CliCommand::QueueNext(QueueNextTarget::Index(num))
                                }
                                _ => CliCommand::Unknown("List index must start at 1".to_string()),
                            }
                        } else {
                            CliCommand::QueueNext(QueueNextTarget::Query(trimmed_arg.to_string()))
                        }
                    }
                    "rm" | "del" | "remove" => {
                        if let Some(num) = rest.get(1).and_then(|s| s.parse::<usize>().ok()) {
                            if num >= 1 && rest.len() == 2 {
                                CliCommand::QueueRemove(num)
                            } else {
                                CliCommand::Unknown("Queue index must start at 1".to_string())
                            }
                        } else {
                            CliCommand::Unknown("Usage: q rm <number>".to_string())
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
                                "Usage: q [add <song> | next <num|song> | rm <num> | <num> | clear]"
                                    .to_string(),
                            )
                        }
                    }
                    _ => CliCommand::Unknown(
                        "Usage: q [add <song> | next <num|song> | rm <num> | <num> | clear]"
                            .to_string(),
                    ),
                }
            }
        }
        "fav" => CliCommand::ToggleFavorite,
        "favs" | "favorites" => CliCommand::ListFavorites,
        "random" | "rand" => {
            if rest.is_empty() {
                CliCommand::RandomMix(None)
            } else if rest.len() == 1 {
                match rest[0].parse::<usize>() {
                    Ok(n) if n >= 1 => CliCommand::RandomMix(Some(n.min(500))),
                    _ => CliCommand::Unknown("Usage: random [count]".to_string()),
                }
            } else {
                CliCommand::Unknown("Usage: random [count]".to_string())
            }
        }
        "seek" => {
            if rest.len() == 1 {
                match parse_seek_target(&rest[0]) {
                    Some(target) => CliCommand::Seek(target),
                    None => CliCommand::Unknown("Usage: seek <mm:ss | secs | ±secs>".to_string()),
                }
            } else {
                CliCommand::Unknown("Usage: seek <mm:ss | secs | ±secs>".to_string())
            }
        }
        "device" | "devices" => {
            if rest.is_empty() || (rest.len() == 1 && rest[0].eq_ignore_ascii_case("list")) {
                CliCommand::ListDevices
            } else {
                CliCommand::SelectDevice(rest_joined)
            }
        }
        "exclusive" => match parse_optional_bool_flag(rest) {
            Ok(flag) => CliCommand::Exclusive(flag),
            Err(()) => CliCommand::Unknown("Usage: exclusive [on|off]".to_string()),
        },
        "crossfade" | "xfade" => {
            if rest.is_empty() {
                CliCommand::CrossfadeShow
            } else if rest.len() == 1 {
                let arg = rest[0].to_ascii_lowercase();
                if arg == "off" || arg == "0" {
                    CliCommand::Crossfade(0.0)
                } else {
                    let num_str = arg.strip_suffix('s').unwrap_or(&arg);
                    match num_str.parse::<f32>() {
                        Ok(secs)
                            if secs.is_finite()
                                && (crate::config::AudioSettings::CROSSFADE_MIN_SEC
                                    ..=crate::config::AudioSettings::CROSSFADE_MAX_SEC)
                                    .contains(&secs) =>
                        {
                            CliCommand::Crossfade(secs)
                        }
                        _ => CliCommand::Unknown("Usage: crossfade [0..12 | off]".to_string()),
                    }
                }
            } else {
                CliCommand::Unknown("Usage: crossfade [0..12 | off]".to_string())
            }
        }
        "trim" => match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            None if rest.is_empty() => CliCommand::Trim(CliTrimAction::Show),
            Some("start") if rest.len() == 1 => CliCommand::Trim(CliTrimAction::SetStart),
            Some("end") if rest.len() == 1 => CliCommand::Trim(CliTrimAction::SetEnd),
            Some("clear" | "reset") if rest.len() == 1 => CliCommand::Trim(CliTrimAction::Clear),
            _ => CliCommand::Unknown("Usage: trim [start|end|clear]".to_string()),
        },
        "info" => CliCommand::TrackInfo,
        "dim" => match rest
            .first()
            .filter(|_| rest.len() == 1)
            .map(|s| s.trim_end_matches('%'))
            .and_then(|s| s.parse::<i32>().ok())
        {
            Some(v) => CliCommand::WallpaperDim(v.clamp(0, 100) as u8),
            None => CliCommand::Unknown("Usage: dim <0-100>".to_string()),
        },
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
        "overlay" => match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            None => CliCommand::OverlayStatus,
            Some("on") if rest.len() == 1 => CliCommand::OverlayEnabled(true),
            Some("off") if rest.len() == 1 => CliCommand::OverlayEnabled(false),
            Some("scale") => {
                let parsed = rest.get(1).filter(|_| rest.len() == 2).and_then(|s| s.parse::<f32>().ok());
                match parsed {
                    Some(v) if v.is_finite() => CliCommand::OverlayScale(v.clamp(0.25, 2.0)),
                    _ => CliCommand::Unknown("Usage: overlay scale <0.25..2.0>".to_string()),
                }
            }
            Some("reset") if rest.len() == 1 => CliCommand::OverlayReset,
            _ => CliCommand::Unknown("Usage: overlay <on|off|scale <0.25..2.0>|reset>".to_string()),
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
        "next" | "n" | "skip" => CliCommand::Next,
        "prev" | "b" | "previous" | "back" => CliCommand::Prev,
        "shuffle" => CliCommand::Shuffle,
        "repeat" => CliCommand::Repeat,
        "lyrics" => match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            None => CliCommand::Lyrics(None),
            Some("on") if rest.len() == 1 => CliCommand::Lyrics(Some(true)),
            Some("off") if rest.len() == 1 => CliCommand::Lyrics(Some(false)),
            Some("refetch") if rest.len() == 1 => CliCommand::LyricsRefetch,
            _ => CliCommand::Unknown("Usage: lyrics [on|off|refetch]".to_string()),
        },
        "romaji" => match parse_optional_bool_flag(rest) {
            Ok(flag) => CliCommand::Romaji(flag),
            Err(()) => CliCommand::Unknown("Usage: romaji [on|off]".to_string()),
        },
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
        "vol" | "volume" | "v" => {
            if rest.is_empty() {
                CliCommand::VolumeShow
            } else {
                match rest.first().filter(|_| rest.len() == 1).and_then(|s| s.parse::<i32>().ok()) {
                    Some(v) => CliCommand::Volume(v.clamp(0, 100) as u8),
                    None => CliCommand::Unknown("Usage: v [0-100]".to_string()),
                }
            }
        }
        "speed" => match rest.first().map(|s| s.to_ascii_lowercase()) {
            Some(arg) if arg == "reset" || arg == "1" || arg == "1.0" || arg == "1.0x" => {
                CliCommand::Speed(1.0)
            }
            Some(arg) => {
                let num_str = arg.strip_suffix('x').unwrap_or(&arg);
                match num_str.parse::<f32>() {
                    Ok(v) if v.is_finite()
                        && (crate::audio::dsp::SPEED_MIN..=crate::audio::dsp::SPEED_MAX)
                            .contains(&v) =>
                    {
                        CliCommand::Speed(v)
                    }
                    _ => CliCommand::Unknown(
                        "Usage: speed <0.5..2.0 | reset>".to_string(),
                    ),
                }
            }
            None => CliCommand::Unknown("Usage: speed <0.5..2.0 | reset>".to_string()),
        },
        "pitchlock" => match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("on" | "true" | "1") => CliCommand::PitchLock(true),
            Some("off" | "false" | "0") => CliCommand::PitchLock(false),
            _ => CliCommand::Unknown("Usage: pitchlock <on|off>".to_string()),
        },
        "loop" => match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("a") => CliCommand::LoopA,
            Some("b") => CliCommand::LoopB,
            Some("clear" | "off") => CliCommand::LoopClear,
            _ => CliCommand::Unknown("Usage: loop <a|b|clear>".to_string()),
        },
        _ => CliCommand::Unknown(trimmed.to_string()),
    }
}

/// Interactive row shown in the dismissible CLI output panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliOutputRowKind {
    Text,
    Track { track_id: i64 },
    Playlist { index_1_based: usize },
    Album { index_1_based: usize },
    Artist { index_1_based: usize },
    Device { index_1_based: usize },
    QueueTrack { upcoming_1_based: Option<usize> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutputRow {
    pub label: String,
    pub kind: CliOutputRowKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickStyleTab {
    #[default]
    Backdrop,
    Palette,
    Layout,
}

/// Stateful record of the most recent numbered CLI output list (`find`, `/`, `albums`, `artists`, `pl`, `favs`, `device`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LastCliList {
    #[default]
    None,
    Tracks(Vec<i64>),
    Albums(Vec<String>),
    Artists(Vec<String>),
    Playlists(Vec<i64>),
    Devices(Vec<String>),
}

impl LastCliList {
    pub fn len(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Tracks(v) => v.len(),
            Self::Albums(v) => v.len(),
            Self::Artists(v) => v.len(),
            Self::Playlists(v) => v.len(),
            Self::Devices(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Resolved 1-based selection from the most recent numbered CLI output list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliListSelection {
    TrackId(i64),
    AlbumName(String),
    ArtistName(String),
    PlaylistId(i64),
    DeviceName(String),
}

/// Resolve a 1-based item index against `LastCliList`, validating non-empty lists and bounds.
pub fn resolve_last_list_pick(
    list: &LastCliList,
    index_1_based: usize,
) -> Result<CliListSelection, String> {
    if list.is_empty() {
        return Err(
            "No numbered list active. Run 'find', 'albums', 'artists', 'pl', 'favs', or 'device' first."
                .to_string(),
        );
    }
    if index_1_based == 0 {
        return Err("List index must start at 1.".to_string());
    }
    let idx = index_1_based - 1;
    let len = list.len();
    if idx >= len {
        return Err(format!("List item #{index_1_based} is out of range (1..={len})."));
    }
    Ok(match list {
        LastCliList::None => unreachable!(),
        LastCliList::Tracks(v) => CliListSelection::TrackId(v[idx]),
        LastCliList::Albums(v) => CliListSelection::AlbumName(v[idx].clone()),
        LastCliList::Artists(v) => CliListSelection::ArtistName(v[idx].clone()),
        LastCliList::Playlists(v) => CliListSelection::PlaylistId(v[idx]),
        LastCliList::Devices(v) => CliListSelection::DeviceName(v[idx].clone()),
    })
}

/// Single autocomplete suggestion entry generated from in-memory caches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSuggestion {
    /// Human-readable display label shown in pills & ghost text.
    pub label: String,
    /// Full command buffer string if this suggestion is accepted.
    pub full_line: String,
    /// Tag such as `cmd`, `album`, `artist`, `pl`, `song`, `dev`, `opt`.
    pub kind_tag: &'static str,
}

/// Borrowed in-memory snapshot used by `complete_cli_input` without DB or WASAPI I/O.
#[derive(Debug, Clone, Copy, Default)]
pub struct CliCompletionSources<'a> {
    pub track_titles: &'a [String],
    pub albums: &'a [String],
    pub artists: &'a [String],
    pub playlist_names: &'a [String],
    pub devices: &'a [String],
}

#[derive(Debug, Clone)]
pub struct CliModeState {
    pub command_input: String,
    pub output_message: Option<String>,
    pub output_rows: Vec<CliOutputRow>,
    pub output_generation: u64,
    pub show_lyrics: bool,
    pub show_quick_settings: bool,
    pub quick_style_tab: QuickStyleTab,
    pub history: Vec<String>,
    pub history_cursor: Option<usize>,
    pub history_draft: String,
    pub last_list: LastCliList,
    pub cached_track_titles: Vec<String>,
    pub cached_albums: Vec<String>,
    pub cached_artists: Vec<String>,
    pub cached_playlist_names: Vec<String>,
    pub cached_devices: Vec<String>,
    completion_cache_rev: u64,
    completion_cache_playlists_len: usize,
    pub active_suggestions: Vec<CliSuggestion>,
    pub suggestion_idx: Option<usize>,
    pub suggestions_dismissed: bool,
    pub tab_cycle_candidates: Option<Vec<CliSuggestion>>,
    pub last_synced_input: String,
}

impl Default for CliModeState {
    fn default() -> Self {
        Self {
            command_input: String::new(),
            output_message: None,
            output_rows: Vec::new(),
            output_generation: 0,
            show_lyrics: true,
            show_quick_settings: false,
            quick_style_tab: QuickStyleTab::default(),
            history: Vec::new(),
            history_cursor: None,
            history_draft: String::new(),
            last_list: LastCliList::None,
            cached_track_titles: Vec::new(),
            cached_albums: Vec::new(),
            cached_artists: Vec::new(),
            cached_playlist_names: Vec::new(),
            cached_devices: Vec::new(),
            completion_cache_rev: u64::MAX,
            completion_cache_playlists_len: usize::MAX,
            active_suggestions: Vec::new(),
            suggestion_idx: None,
            suggestions_dismissed: false,
            tab_cycle_candidates: None,
            last_synced_input: String::new(),
        }
    }
}

impl CliModeState {
    pub fn clear_output(&mut self) {
        self.output_message = None;
        self.output_rows.clear();
        self.output_generation = self.output_generation.wrapping_add(1);
    }

    pub fn set_output_text(&mut self, msg: impl Into<String>) {
        self.output_message = Some(msg.into());
        self.output_rows.clear();
        self.output_generation = self.output_generation.wrapping_add(1);
    }

    pub fn set_output_panel(&mut self, header: impl Into<String>, rows: Vec<CliOutputRow>) {
        self.output_message = Some(header.into());
        self.output_rows = rows;
        self.output_generation = self.output_generation.wrapping_add(1);
    }

    /// Refresh in-memory track/album/artist/playlist name caches only when track revision or playlist count changes.
    pub fn sync_completion_sources(
        &mut self,
        tracks_rev: u64,
        tracks: &[Track],
        playlists: &[Playlist],
    ) {
        if self.completion_cache_rev == tracks_rev
            && self.completion_cache_playlists_len == playlists.len()
        {
            return;
        }
        self.completion_cache_rev = tracks_rev;
        self.completion_cache_playlists_len = playlists.len();
        self.cached_track_titles = tracks
            .iter()
            .filter(|t| !t.is_stream())
            .map(|t| t.display_title().to_string())
            .collect();
        self.cached_albums = collect_downloaded_albums(tracks, playlists)
            .into_iter()
            .map(|a| a.name)
            .collect();
        self.cached_artists = crate::ui::views::artists::build_artist_groups(tracks)
            .into_iter()
            .map(|g| g.name)
            .collect();
        self.cached_playlist_names = playlists.iter().map(|p| p.name.clone()).collect();
    }

    pub fn completion_sources(&self) -> CliCompletionSources<'_> {
        CliCompletionSources {
            track_titles: &self.cached_track_titles,
            albums: &self.cached_albums,
            artists: &self.cached_artists,
            playlist_names: &self.cached_playlist_names,
            devices: &self.cached_devices,
        }
    }

    pub fn refresh_live_suggestions(&mut self) {
        if self.command_input == self.last_synced_input {
            return;
        }
        self.last_synced_input = self.command_input.clone();
        self.tab_cycle_candidates = None;
        self.suggestion_idx = None;
        self.suggestions_dismissed = false;
        if self.command_input.trim().is_empty() {
            self.active_suggestions.clear();
        } else {
            self.active_suggestions =
                complete_cli_input(&self.command_input, self.completion_sources());
            if !self.active_suggestions.is_empty() {
                self.suggestion_idx = Some(0);
            }
        }
    }

    pub fn reset_completion_ui(&mut self) {
        self.tab_cycle_candidates = None;
        self.suggestion_idx = None;
        self.active_suggestions.clear();
        self.suggestions_dismissed = false;
        self.last_synced_input = self.command_input.clone();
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
        self.history_draft.clear();
    }

    fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_cursor {
            Some(i) => i.saturating_sub(1),
            None => {
                self.history_draft = self.command_input.clone();
                self.history.len() - 1
            }
        };
        self.history_cursor = Some(next_idx);
        self.command_input = self.history[next_idx].clone();
        self.tab_cycle_candidates = None;
        self.active_suggestions.clear();
        self.suggestion_idx = None;
        self.suggestions_dismissed = true;
        self.last_synced_input = self.command_input.clone();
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
            self.command_input = std::mem::take(&mut self.history_draft);
        }
        self.tab_cycle_candidates = None;
        self.active_suggestions.clear();
        self.suggestion_idx = None;
        self.suggestions_dismissed = true;
        self.last_synced_input = self.command_input.clone();
    }

    /// Cycle through completion matches using `Tab` (`reverse = false`) or `Shift+Tab` (`reverse = true`).
    pub fn apply_tab_completion(&mut self, reverse: bool) -> bool {
        if let Some(ref candidates) = self.tab_cycle_candidates {
            if !candidates.is_empty() {
                let len = candidates.len();
                let next_idx = match self.suggestion_idx {
                    Some(cur) if reverse => (cur + len - 1) % len,
                    Some(cur) => (cur + 1) % len,
                    None if reverse => len - 1,
                    None => 0,
                };
                self.suggestion_idx = Some(next_idx);
                self.command_input = candidates[next_idx].full_line.clone();
                self.last_synced_input = self.command_input.clone();
                self.suggestions_dismissed = false;
                return true;
            }
        }

        let candidates = complete_cli_input(&self.command_input, self.completion_sources());
        if candidates.is_empty() {
            return false;
        }
        let start_idx = if candidates.len() > 1
            && candidates[0].full_line.eq_ignore_ascii_case(self.command_input.trim())
        {
            if reverse {
                candidates.len() - 1
            } else {
                1
            }
        } else if reverse {
            candidates.len() - 1
        } else {
            0
        };
        self.command_input = candidates[start_idx].full_line.clone();
        self.last_synced_input = self.command_input.clone();
        self.active_suggestions = candidates.clone();
        self.tab_cycle_candidates = Some(candidates);
        self.suggestion_idx = Some(start_idx);
        self.suggestions_dismissed = false;
        self.history_cursor = None;
        true
    }

    /// Accept the highlighted / first suggestion into the prompt (e.g. via `Right` arrow or pill click).
    pub fn accept_active_suggestion(&mut self, explicit_idx: Option<usize>) -> bool {
        let idx = explicit_idx.or(self.suggestion_idx).unwrap_or(0);
        let Some(sug) = self.active_suggestions.get(idx).cloned() else {
            return false;
        };
        self.command_input = sug.full_line;
        self.tab_cycle_candidates = None;
        self.suggestions_dismissed = false;
        self.history_cursor = None;
        self.last_synced_input = String::new();
        self.refresh_live_suggestions();
        true
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct CliModeAction {
    pub exit_cli: bool,
    pub open_theme_settings: bool,
    pub switch_theme: Option<String>,
    pub search_query: Option<String>,
    pub seek_to_secs: Option<f64>,
    pub seek_relative_secs: Option<f64>,
    pub status_message: Option<String>,
    pub play_pause_toggle: bool,
    pub pick_list_index: Option<usize>,
    pub play_song_query: Option<String>,
    pub play_track_id: Option<i64>,
    pub find_tracks_query: Option<String>,
    pub list_playlists: bool,
    pub play_playlist_arg: Option<String>,
    pub playlist_add_arg: Option<String>,
    pub list_albums: bool,
    pub play_album_arg: Option<String>,
    pub list_artists: bool,
    pub play_artist_arg: Option<String>,
    pub show_queue: bool,
    pub queue_add_query: Option<String>,
    pub queue_next_target: Option<QueueNextTarget>,
    pub queue_jump: Option<usize>,
    pub queue_remove: Option<usize>,
    pub queue_clear: bool,
    pub toggle_favorite: bool,
    pub list_favorites: bool,
    pub random_mix: Option<Option<usize>>,
    pub list_devices: bool,
    pub select_device_arg: Option<String>,
    pub exclusive_mode: Option<Option<bool>>,
    pub crossfade_show: bool,
    pub crossfade_secs: Option<f32>,
    pub trim_action: Option<CliTrimAction>,
    pub show_info: bool,
    pub lyrics_refetch: bool,
    pub romaji_mode: Option<Option<bool>>,
    pub wallpaper_off: bool,
    pub wallpaper_dim: Option<f32>,
    pub overlay_status: bool,
    pub overlay_enabled: Option<bool>,
    pub overlay_scale: Option<f32>,
    pub overlay_reset: bool,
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

/// Canonical command catalog used by both `parse_cli_command` autocomplete and `help`.
const CLI_COMMAND_CATALOG: &[&str] = &[
    "album",
    "albums",
    "artist",
    "artists",
    "clear",
    "cls",
    "color",
    "crossfade",
    "device",
    "dim",
    "eclipse",
    "exclusive",
    "fav",
    "favs",
    "find",
    "help",
    "info",
    "library",
    "loop",
    "lyrics",
    "n",
    "next",
    "offset",
    "overlay",
    "p",
    "pause",
    "pick",
    "pitchlock",
    "pl",
    "play",
    "playlist",
    "playlists",
    "prev",
    "q",
    "queue",
    "random",
    "repeat",
    "romaji",
    "search",
    "seek",
    "shuffle",
    "speed",
    "theme",
    "trim",
    "ui",
    "v",
    "vol",
    "volume",
    "wallpaper",
];

/// Double-quote CLI arguments when containing spaces, quotes, or non-ASCII / CJK characters.
pub fn quote_cli_arg_if_needed(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let needs_quotes = value
        .chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\'' || !c.is_ascii());
    if !needs_quotes {
        return value.to_string();
    }
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Extract `(prefix_up_to_token, active_unquoted_partial, completed_prev_tokens)` for autocomplete.
fn split_cli_completion_state(input: &str) -> (&str, String, Vec<String>) {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut token_start = None;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
        } else if b == b'"' || b == b'\'' {
            if token_start.is_none() {
                token_start = Some(i);
            }
            quote = Some(b);
            i += 1;
        } else if b.is_ascii_whitespace() {
            token_start = None;
            i += 1;
        } else {
            if token_start.is_none() {
                token_start = Some(i);
            }
            i += 1;
        }
    }

    match token_start {
        Some(start) => {
            let prefix = &input[..start];
            let raw_active = &input[start..];
            let partial = raw_active
                .strip_prefix('"')
                .or_else(|| raw_active.strip_prefix('\''))
                .unwrap_or(raw_active)
                .to_string();
            (prefix, partial, tokenize_cli_args(prefix))
        }
        None => (input, String::new(), tokenize_cli_args(input)),
    }
}

fn byte_offset_after_token_count(input: &str, token_count: usize) -> Option<usize> {
    if token_count == 0 {
        return Some(0);
    }
    let mut chars = input.char_indices().peekable();
    let mut seen = 0usize;
    let mut quote: Option<char> = None;
    let mut in_token = false;

    while let Some((idx, ch)) = chars.next() {
        if let Some(q) = quote {
            if ch == '\\' {
                let _ = chars.next();
                continue;
            }
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            in_token = true;
        } else if ch.is_whitespace() {
            if in_token {
                seen += 1;
                in_token = false;
                if seen == token_count {
                    while let Some(&(next_idx, next_ch)) = chars.peek() {
                        if !next_ch.is_whitespace() {
                            return Some(next_idx);
                        }
                        chars.next();
                    }
                    return Some(input.len());
                }
            }
        } else {
            in_token = true;
        }
        let _ = idx;
    }
    None
}

fn rank_text_candidates<I>(
    items: I,
    query: &str,
    prefix: &str,
    quote_value: bool,
    kind_tag: &'static str,
) -> Vec<CliSuggestion>
where
    I: IntoIterator<Item = String>,
{
    let q = query.trim().to_ascii_lowercase();
    let mut scored: Vec<(i32, usize, String, CliSuggestion)> = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let score = if q.is_empty() {
            50
        } else if lower == q {
            400
        } else if lower.starts_with(&q) {
            300
        } else if lower.contains(&q) {
            150
        } else {
            continue;
        };
        let formatted = if quote_value {
            quote_cli_arg_if_needed(trimmed)
        } else {
            trimmed.to_string()
        };
        let full_line = format!("{prefix}{formatted}");
        scored.push((
            score,
            trimmed.len(),
            lower,
            CliSuggestion {
                label: trimmed.to_string(),
                full_line,
                kind_tag,
            },
        ));
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let mut seen_labels = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (_, _, _, sug) in scored {
        if seen_labels.insert(sug.label.to_ascii_lowercase()) {
            out.push(sug);
            if out.len() >= 12 {
                break;
            }
        }
    }
    out
}

/// Pure, allocation-light autocomplete engine reading strictly from `CliCompletionSources`.
pub fn complete_cli_input(
    input: &str,
    sources: CliCompletionSources<'_>,
) -> Vec<CliSuggestion> {
    let trimmed_start = input.trim_start();
    if trimmed_start.is_empty() {
        return Vec::new();
    }

    // Fast `/<query>` track search autocomplete without requiring quotes
    if let Some(slash_rest) = trimmed_start.strip_prefix('/') {
        let lead_ws_len = input.len() - trimmed_start.len();
        let prefix = format!("{}/", &input[..lead_ws_len]);
        return rank_text_candidates(
            sources.track_titles.iter().cloned(),
            slash_rest.trim(),
            &prefix,
            false,
            "song",
        );
    }

    let (tok_prefix, partial, prev_tokens) = split_cli_completion_state(input);
    if prev_tokens.is_empty() {
        return rank_text_candidates(
            CLI_COMMAND_CATALOG.iter().map(|s| (*s).to_string()),
            &partial,
            tok_prefix,
            false,
            "cmd",
        );
    }

    let cmd = prev_tokens[0].to_ascii_lowercase();
    let multi_arg_range = |after_tokens: usize| -> (String, String) {
        if let Some(split_idx) = byte_offset_after_token_count(input, after_tokens) {
            let pfx = &input[..split_idx];
            let raw = input[split_idx..].trim_start();
            let unquoted = raw
                .strip_prefix('"')
                .or_else(|| raw.strip_prefix('\''))
                .map(|s| s.trim_end_matches('"').trim_end_matches('\''))
                .unwrap_or(raw)
                .to_string();
            (pfx.to_string(), unquoted)
        } else {
            (tok_prefix.to_string(), partial.clone())
        }
    };

    let track_titles = || sources.track_titles.iter().cloned();
    let theme_names = || {
        Theme::builtin_presets()
            .into_iter()
            .map(|t| t.name)
    };

    match cmd.as_str() {
        "album" | "albums" => {
            let (pfx, q) = multi_arg_range(1);
            rank_text_candidates(sources.albums.iter().cloned(), &q, &pfx, true, "album")
        }
        "artist" | "artists" => {
            let (pfx, q) = multi_arg_range(1);
            rank_text_candidates(sources.artists.iter().cloned(), &q, &pfx, true, "artist")
        }
        "playlist" | "playlists" | "pl" => {
            if prev_tokens.len() == 1 {
                let mut combined = rank_text_candidates(
                    ["add".to_string()],
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                );
                let pl_sugs = rank_text_candidates(
                    sources.playlist_names.iter().cloned(),
                    &partial,
                    tok_prefix,
                    true,
                    "pl",
                );
                combined.extend(pl_sugs);
                combined.truncate(12);
                combined
            } else if prev_tokens[1].eq_ignore_ascii_case("add") {
                let (pfx, q) = multi_arg_range(2);
                rank_text_candidates(sources.playlist_names.iter().cloned(), &q, &pfx, true, "pl")
            } else {
                let (pfx, q) = multi_arg_range(1);
                rank_text_candidates(sources.playlist_names.iter().cloned(), &q, &pfx, true, "pl")
            }
        }
        "play" => {
            if prev_tokens.len() == 1 {
                let mut out = rank_text_candidates(
                    ["song", "album", "artist", "playlist"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                );
                if !partial.is_empty() {
                    out.extend(rank_text_candidates(
                        track_titles(),
                        &partial,
                        tok_prefix,
                        true,
                        "song",
                    ));
                }
                out.truncate(12);
                out
            } else {
                match prev_tokens[1].to_ascii_lowercase().as_str() {
                    "song" => {
                        let (pfx, q) = multi_arg_range(2);
                        rank_text_candidates(track_titles(), &q, &pfx, true, "song")
                    }
                    "album" | "albums" => {
                        let (pfx, q) = multi_arg_range(2);
                        rank_text_candidates(sources.albums.iter().cloned(), &q, &pfx, true, "album")
                    }
                    "artist" | "artists" => {
                        let (pfx, q) = multi_arg_range(2);
                        rank_text_candidates(sources.artists.iter().cloned(), &q, &pfx, true, "artist")
                    }
                    "playlist" | "pl" => {
                        let (pfx, q) = multi_arg_range(2);
                        rank_text_candidates(
                            sources.playlist_names.iter().cloned(),
                            &q,
                            &pfx,
                            true,
                            "pl",
                        )
                    }
                    _ => {
                        let (pfx, q) = multi_arg_range(1);
                        rank_text_candidates(track_titles(), &q, &pfx, true, "song")
                    }
                }
            }
        }
        "find" | "search" => {
            let (pfx, q) = multi_arg_range(1);
            rank_text_candidates(track_titles(), &q, &pfx, true, "song")
        }
        "queue" | "q" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["add", "next", "rm", "jump", "clear"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else if matches!(prev_tokens[1].to_ascii_lowercase().as_str(), "add" | "next") {
                let (pfx, q) = multi_arg_range(2);
                rank_text_candidates(track_titles(), &q, &pfx, true, "song")
            } else {
                Vec::new()
            }
        }
        "device" | "devices" => {
            if prev_tokens.len() == 1 {
                let mut out = rank_text_candidates(
                    ["list".to_string()],
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                );
                let mut dev_list = vec!["System default".to_string()];
                for d in sources.devices {
                    if !d.eq_ignore_ascii_case("System default") {
                        dev_list.push(d.clone());
                    }
                }
                out.extend(rank_text_candidates(
                    dev_list,
                    &partial,
                    tok_prefix,
                    true,
                    "dev",
                ));
                out.truncate(12);
                out
            } else if !prev_tokens[1].eq_ignore_ascii_case("list") {
                let (pfx, q) = multi_arg_range(1);
                rank_text_candidates(sources.devices.iter().cloned(), &q, &pfx, true, "dev")
            } else {
                Vec::new()
            }
        }
        "exclusive" | "pitchlock" | "romaji" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["on", "off"].into_iter().map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "lyrics" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["on", "off", "refetch"].into_iter().map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "crossfade" | "xfade" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["off", "3", "5", "8", "12"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "trim" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["start", "end", "clear"].into_iter().map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "loop" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["a", "b", "clear"].into_iter().map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "speed" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["0.75", "1.0", "1.25", "1.5", "reset"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "color" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["accent", "bg", "lyrics", "reset"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "overlay" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["on", "off", "scale", "reset"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "wallpaper" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["off", "dim"].into_iter().map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "offset" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["global", "0", "+250", "-250"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "help" | "?" => {
            if prev_tokens.len() == 1 {
                rank_text_candidates(
                    ["library", "audio", "visuals", "all"]
                        .into_iter()
                        .map(str::to_string),
                    &partial,
                    tok_prefix,
                    false,
                    "opt",
                )
            } else {
                Vec::new()
            }
        }
        "theme" => {
            let (pfx, q) = multi_arg_range(1);
            rank_text_candidates(theme_names(), &q, &pfx, true, "opt")
        }
        _ => Vec::new(),
    }
}

/// Synchronizes `cli_mode_active` whenever the active theme changes.
pub fn sync_cli_mode_on_theme_change(cli_mode_active: &mut bool, theme: &Theme) {
    *cli_mode_active = theme.supports_cli_mode;
}

/// Return the top ranked matching local tracks for `find` / `/<query>`.
pub fn find_matching_tracks<'a>(
    tracks: &'a [Track],
    query: &str,
    limit: usize,
) -> Vec<&'a Track> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() || tracks.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = q.split_whitespace().collect();

    let mut ranked: Vec<(i32, &'a Track)> = tracks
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

            let title_penalty = title.len().min(200) as i32;
            Some(((score * 1000) - title_penalty, track))
        })
        .collect();

    ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
    ranked.truncate(limit);
    ranked.into_iter().map(|(_, t)| t).collect()
}

/// Find the best matching local track using exact title > prefix > title substring > artist+title score.
pub fn find_best_track_match<'a>(tracks: &'a [Track], query: &str) -> Option<&'a Track> {
    find_matching_tracks(tracks, query, 1).into_iter().next()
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

/// Downloaded local album summary surfaced by the CLI `album` command.
#[derive(Debug, Clone)]
pub struct DownloadedAlbum {
    pub name: String,
    pub artist: String,
    pub tracks: Vec<Track>,
}

/// Collect downloaded (non-stream) albums cleanly using the shared album grouping rules.
pub fn collect_downloaded_albums(tracks: &[Track], playlists: &[Playlist]) -> Vec<DownloadedAlbum> {
    let local_tracks: Vec<Track> = tracks.iter().filter(|t| !t.is_stream()).cloned().collect();
    let mut groups = crate::ui::views::albums::build_album_groups(&local_tracks, playlists);
    groups.retain(|g| !g.is_unknown && !g.is_playlist_dump);
    groups.sort_by(|a, b| {
        b.tracks
            .len()
            .cmp(&a.tracks.len())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    groups
        .into_iter()
        .map(|g| DownloadedAlbum {
            name: g.name,
            artist: g.display_artist,
            tracks: g.tracks.into_iter().cloned().collect(),
        })
        .collect()
}

/// Find a matching downloaded album by 1-based list index or case-insensitive exact/prefix/substring name.
pub fn find_best_album_match<'a>(
    albums: &'a [DownloadedAlbum],
    arg: &str,
) -> Option<(usize, &'a DownloadedAlbum)> {
    let trimmed = arg.trim();
    if trimmed.is_empty() || albums.is_empty() {
        return None;
    }
    if let Ok(num) = trimmed.parse::<usize>() {
        if num >= 1 && num <= albums.len() {
            return Some((num - 1, &albums[num - 1]));
        }
    }

    let q = trimmed.to_ascii_lowercase();
    albums
        .iter()
        .enumerate()
        .filter_map(|(idx, al)| {
            let name = al.name.to_ascii_lowercase();
            let combined = format!("{} {name}", al.artist.to_ascii_lowercase());
            let score = if name == q {
                400_i32
            } else if name.starts_with(&q) {
                300
            } else if name.contains(&q) {
                200
            } else if combined.contains(&q) {
                120
            } else {
                return None;
            };
            Some((score * 1000 - name.len().min(200) as i32, idx, al))
        })
        .max_by_key(|(rank, _, _)| *rank)
        .map(|(_, idx, al)| (idx, al))
}

fn move_cli_cursor_to_eol(ctx: &Context, id: egui::Id, text: &str) {
    if let Some(mut text_state) = egui::TextEdit::load_state(ctx, id) {
        let char_count = text.chars().count();
        text_state.cursor.set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(char_count),
        )));
        text_state.store(ctx, id);
    }
}

fn is_cli_cursor_at_eol(ctx: &Context, id: egui::Id, text: &str) -> bool {
    let char_count = text.chars().count();
    egui::TextEdit::load_state(ctx, id)
        .and_then(|s| s.cursor.char_range())
        .is_some_and(|r| r.primary.index == char_count && r.secondary.index == char_count)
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

    // 1. Flat background base
    ui.painter().rect_filled(full_rect, Rounding::ZERO, theme.bg_cli_canvas);

    // 2. Background wallpaper + scrim behind foreground overlay art
    wallpaper.paint(ui, full_rect, appearance);
    overlay_art.paint(ui, full_rect, appearance);

    // Refresh in-memory autocomplete list only when typed text actually changes
    state.refresh_live_suggestions();

    // Dismiss quick-style popover -> suggestion strip -> output panel on Esc (without exiting CLI)
    let has_output = state.output_message.is_some() || !state.output_rows.is_empty();
    let has_suggestions = !state.suggestions_dismissed
        && !state.active_suggestions.is_empty()
        && !state.command_input.trim().is_empty();
    if !ui.memory(|m| m.any_popup_open()) && ui.input(|i| i.key_pressed(Key::Escape)) {
        if state.show_quick_settings {
            state.show_quick_settings = false;
        } else if has_suggestions {
            state.suggestions_dismissed = true;
            state.tab_cycle_candidates = None;
        } else if has_output {
            state.clear_output();
        }
    }

    let has_suggestions = !state.suggestions_dismissed
        && !state.active_suggestions.is_empty()
        && !state.command_input.trim().is_empty();
    let suggest_h = if has_suggestions { 30.0 } else { 0.0 };
    let header_h = if appearance.cli_show_header_title { 54.0 } else { 8.0 };
    let body_top = full_rect.min.y + header_h;
    let cmd_bottom = (full_rect.max.y - 7.0).max(body_top + 34.0);
    let cmd_top = (cmd_bottom - 30.0).max(body_top);
    let prompt_line_y = (full_rect.max.y - 44.0).max(body_top + 4.0);
    let suggest_top = cmd_top - suggest_h;
    let out_bottom = if has_suggestions {
        (suggest_top - 8.0).max(body_top + 48.0)
    } else {
        (prompt_line_y - 6.0).max(body_top + 48.0)
    };
    let max_output_panel_h = (out_bottom - body_top).max(48.0);
    let output_panel_h = if !state.output_rows.is_empty() {
        (state.output_rows.len() as f32 * 24.0 + 48.0).clamp(96.0, max_output_panel_h)
    } else if state.output_message.is_some() {
        42.0_f32.min(max_output_panel_h)
    } else {
        0.0
    };
    let out_top = (out_bottom - output_panel_h).max(body_top);
    let body_bottom = if has_output {
        out_top
    } else {
        (prompt_line_y - 4.0).max(body_top)
    };

    // Optional Top Center Header: Song Title + Artist only (hidden by default for clean canvas)
    if appearance.cli_show_header_title {
        let header_rect = Rect::from_min_max(full_rect.min, pos2(full_rect.max.x, body_top));
        ui.allocate_new_ui(UiBuilder::new().max_rect(header_rect), |ui| {
            ui.set_clip_rect(header_rect);
            ui.vertical_centered(|ui| {
                ui.add_space(12.0);
                if let Some(track) = player.current_track() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(track.display_title())
                                .font(FontId::monospace(14.5))
                                .strong()
                                .color(theme.lyric_active),
                        )
                        .truncate(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(track.display_artist())
                                .font(FontId::monospace(11.5))
                                .color(theme.text_secondary),
                        )
                        .truncate(),
                    );
                } else if let Some(ref stream) = player.active_stream_track {
                    ui.add(
                        egui::Label::new(
                            RichText::new(stream.display_title())
                                .font(FontId::monospace(14.5))
                                .strong()
                                .color(theme.lyric_active),
                        )
                        .truncate(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(stream.display_artist())
                                .font(FontId::monospace(11.5))
                                .color(theme.text_secondary),
                        )
                        .truncate(),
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
    }

    // Center Lyrics / Track Fallback spanning 100% viewport width so 50% center aligns under song title.
    if body_bottom - (body_top + 4.0) >= 32.0 {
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
    }

    if state.show_quick_settings
        && state.quick_style_tab == QuickStyleTab::Backdrop
        && appearance.overlay_enabled
    {
        render_overlay_edit_handles(ui, full_rect, theme, appearance, overlay_art, &mut action);
    }

    // Subtle low-opacity 1px hairline above bottom command prompt strip
    let prompt_sep = Color32::from_rgba_unmultiplied(
        theme.border_frame.r(),
        theme.border_frame.g(),
        theme.border_frame.b(),
        120,
    );
    ui.painter().line_segment(
        [
            pos2(full_rect.min.x + 16.0, prompt_line_y),
            pos2(full_rect.max.x - 16.0, prompt_line_y),
        ],
        Stroke::new(1.0_f32, prompt_sep),
    );

    // Bottom command prompt strip (fixed 30px height inside full_rect so dock sits flush with zero gap)
    let cmd_rect = Rect::from_min_max(
        pos2(full_rect.min.x + 16.0, cmd_top),
        pos2(full_rect.max.x - 16.0, cmd_bottom),
    );
    let input_id = ui.id().with("cli_command_input");
    let tab_event = ui.input(|i| {
        if i.key_pressed(Key::Tab) {
            Some(i.modifiers.shift)
        } else {
            None
        }
    });
    let had_focus_before = ui.memory(|m| m.has_focus(input_id));

    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(cmd_rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.set_clip_rect(cmd_rect);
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
                    let desired_w = (prompt_w - 24.0).max(100.0);
                    let edit = egui::TextEdit::singleline(&mut state.command_input)
                        .id(input_id)
                        .font(FontId::monospace(12.5))
                        .text_color(theme.text_primary)
                        .hint_text(
                            RichText::new("Type help for a list of commands (Tab to complete)")
                                .font(FontId::monospace(12.0))
                                .color(theme.text_muted),
                        )
                        .frame(false)
                        .desired_width(desired_w);
                    let resp = ui.add(edit);

                    // Paint inline faded ghost suffix right after typed text when cursor is at EOL
                    if has_suggestions && resp.has_focus() && is_cli_cursor_at_eol(ui.ctx(), input_id, &state.command_input) {
                        let sug_idx = state.suggestion_idx.unwrap_or(0);
                        if let Some(sug) = state.active_suggestions.get(sug_idx) {
                            let typed = &state.command_input;
                            if sug.full_line.len() > typed.len()
                                && sug
                                    .full_line
                                    .to_ascii_lowercase()
                                    .starts_with(&typed.to_ascii_lowercase())
                            {
                                let ghost = &sug.full_line[typed.len()..];
                                let mono = FontId::monospace(12.5);
                                let typed_w = ui
                                    .painter()
                                    .layout_no_wrap(typed.clone(), mono.clone(), theme.text_primary)
                                    .size()
                                    .x;
                                let ghost_col = Color32::from_rgba_unmultiplied(
                                    theme.text_muted.r(),
                                    theme.text_muted.g(),
                                    theme.text_muted.b(),
                                    135,
                                );
                                let text_left = resp.rect.min.x + 2.0 + typed_w;
                                if text_left + 12.0 < resp.rect.max.x {
                                    let ghost_clip = Rect::from_min_max(
                                        pos2(text_left, resp.rect.min.y),
                                        resp.rect.max,
                                    );
                                    ui.painter().with_clip_rect(ghost_clip).text(
                                        pos2(text_left, resp.rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        ghost,
                                        mono,
                                        ghost_col,
                                    );
                                }
                            }
                        }
                    }

                    // Lock Tab & Up/Down focus on CLI input so Tab completes text instead of jumping widgets
                    if resp.has_focus() {
                        ui.memory_mut(|m| {
                            m.set_focus_lock_filter(
                                input_id,
                                egui::EventFilter {
                                    tab: true,
                                    vertical_arrows: true,
                                    horizontal_arrows: false,
                                    escape: false,
                                },
                            );
                        });
                    }

                    if let Some(reverse) = tab_event {
                        if had_focus_before || resp.has_focus() || resp.lost_focus() {
                            if state.apply_tab_completion(reverse) {
                                move_cli_cursor_to_eol(ui.ctx(), input_id, &state.command_input);
                            }
                            resp.request_focus();
                            ui.ctx().request_repaint();
                        }
                    } else if resp.has_focus() {
                        if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                            state.history_up();
                            move_cli_cursor_to_eol(ui.ctx(), input_id, &state.command_input);
                            ui.ctx().request_repaint();
                        } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                            state.history_down();
                            move_cli_cursor_to_eol(ui.ctx(), input_id, &state.command_input);
                            ui.ctx().request_repaint();
                        } else if has_suggestions
                            && ui.input(|i| i.key_pressed(Key::ArrowRight))
                            && is_cli_cursor_at_eol(ui.ctx(), input_id, &state.command_input)
                            && state.accept_active_suggestion(None)
                        {
                            move_cli_cursor_to_eol(ui.ctx(), input_id, &state.command_input);
                            ui.ctx().request_repaint();
                        }
                    }

                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let submitted = std::mem::take(&mut state.command_input);
                        state.push_history(&submitted);
                        state.reset_completion_ui();
                        execute_cli_command(
                            &submitted,
                            player,
                            stream_controller,
                            state,
                            &mut action,
                        );
                        resp.request_focus();
                        ui.ctx().request_repaint();
                    }
                },
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

                let (theme_rect, theme_resp) =
                    ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
                let theme_bg = if state.show_quick_settings || theme_resp.hovered() {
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
                    Icon::Sliders,
                    Rect::from_center_size(theme_rect.center(), vec2(14.0, 14.0)),
                    contrast_text_for(theme_bg),
                );
                if theme_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if theme_resp.on_hover_text("Style & Backdrop").clicked() {
                    state.show_quick_settings = !state.show_quick_settings;
                }

                if flat_ochre_button(ui, "Enable Eclipse", theme, false).clicked() {
                    action.exit_cli = true;
                }

                if flat_ochre_button(ui, "Lyrics", theme, !state.show_lyrics).clicked() {
                    state.show_lyrics = !state.show_lyrics;
                }
            });
        },
    );

    // Sleek 5-item autocomplete pill strip directly above the command hairline (never overflows cmd_rect)
    if has_suggestions {
        let strip_rect = Rect::from_min_max(
            pos2(full_rect.min.x + 16.0, suggest_top.max(body_bottom)),
            pos2(full_rect.max.x - 16.0, (cmd_top - 4.0).max(body_bottom + 18.0)),
        );
        let mut clicked_sug_idx: Option<usize> = None;
        let selected_idx = state.suggestion_idx.unwrap_or(0);
        let total = state.active_suggestions.len();
        let window_start = if selected_idx >= 5 {
            selected_idx.saturating_sub(4).min(total.saturating_sub(5))
        } else {
            0
        };
        let visible_slice = &state.active_suggestions[window_start..(window_start + 5).min(total)];

        ui.allocate_new_ui(
            UiBuilder::new()
                .max_rect(strip_rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(strip_rect);
                ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                for (offset, sug) in visible_slice.iter().enumerate() {
                    let abs_idx = window_start + offset;
                    let is_sel = abs_idx == selected_idx;
                    let pill_fill = if is_sel {
                        theme.accent_muted
                    } else {
                        Color32::from_rgba_unmultiplied(
                            theme.bg_surface.r(),
                            theme.bg_surface.g(),
                            theme.bg_surface.b(),
                            215,
                        )
                    };
                    let text_col = if is_sel {
                        contrast_text_for(pill_fill)
                    } else {
                        theme.text_secondary
                    };
                    let pill_text = format!("[{}] {}", sug.kind_tag, sug.label);
                    let btn = egui::Button::new(
                        RichText::new(pill_text)
                            .font(FontId::monospace(11.0))
                            .color(text_col),
                    )
                    .fill(pill_fill)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if is_sel { theme.accent } else { theme.border_frame },
                    ))
                    .rounding(Rounding::same(theme.button_rounding));
                    let resp = ui.add(btn);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        clicked_sug_idx = Some(abs_idx);
                    }
                }
            },
        );
        if let Some(idx) = clicked_sug_idx {
            if state.accept_active_suggestion(Some(idx)) {
                move_cli_cursor_to_eol(ui.ctx(), input_id, &state.command_input);
                ui.memory_mut(|m| m.request_focus(input_id));
            }
        }
    }

    // Scrollable dismissible command output / playlist / queue panel above the command & suggestion strip
    if has_output {
        let out_rect = Rect::from_min_max(
            pos2(full_rect.min.x + 16.0, out_top),
            pos2(full_rect.max.x - 16.0, out_bottom),
        );
        ui.allocate_new_ui(
            UiBuilder::new()
                .max_rect(out_rect)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_clip_rect(out_rect);
                render_cli_output_panel(ui, theme, state, &mut action);
            },
        );
    }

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

struct QuickPalettePreset {
    name: &'static str,
    swatch: Color32,
    theme_name: Option<&'static str>,
    overrides: Option<TerminalColorOverrides>,
}

const QUICK_PALETTE_PRESETS: [QuickPalettePreset; 5] = [
    QuickPalettePreset {
        name: "Crimson",
        swatch: Color32::from_rgb(176, 52, 56),
        theme_name: Some("Crimson Terminal"),
        overrides: None,
    },
    QuickPalettePreset {
        name: "Slate Blue",
        swatch: Color32::from_rgb(78, 122, 168),
        theme_name: Some("Slate Blue Terminal"),
        overrides: None,
    },
    QuickPalettePreset {
        name: "Amber",
        swatch: Color32::from_rgb(212, 152, 62),
        theme_name: None,
        overrides: Some(TerminalColorOverrides {
            canvas_bg: Some([34, 26, 16]),
            player_bar_bg: Some([28, 21, 13]),
            accent: Some([212, 152, 62]),
            border: Some([92, 68, 36]),
            text_primary: Some([245, 236, 222]),
        }),
    },
    QuickPalettePreset {
        name: "Obsidian",
        swatch: Color32::from_rgb(156, 163, 175),
        theme_name: None,
        overrides: Some(TerminalColorOverrides {
            canvas_bg: Some([12, 13, 16]),
            player_bar_bg: Some([16, 17, 21]),
            accent: Some([156, 163, 175]),
            border: Some([46, 49, 58]),
            text_primary: Some([238, 240, 244]),
        }),
    },
    QuickPalettePreset {
        name: "Emerald",
        swatch: Color32::from_rgb(52, 168, 118),
        theme_name: None,
        overrides: Some(TerminalColorOverrides {
            canvas_bg: Some([16, 30, 24]),
            player_bar_bg: Some([13, 25, 20]),
            accent: Some([52, 168, 118]),
            border: Some([38, 78, 60]),
            text_primary: Some([228, 245, 236]),
        }),
    },
];

fn apply_quick_palette_preset(
    preset: &QuickPalettePreset,
    appearance: &mut AppearanceSettings,
    action: &mut CliModeAction,
) {
    if let Some(theme_name) = preset.theme_name {
        appearance.terminal_colors = TerminalColorOverrides::default();
        action.switch_theme = Some(theme_name.to_string());
        action.colors_changed = true;
    } else if let Some(ref ovr) = preset.overrides {
        appearance.terminal_colors = ovr.clone();
        action.colors_changed = true;
    }
}

fn is_quick_palette_preset_active(
    preset: &QuickPalettePreset,
    theme: &Theme,
    appearance: &AppearanceSettings,
) -> bool {
    if let Some(theme_name) = preset.theme_name {
        theme.name == theme_name && appearance.terminal_colors.is_empty()
    } else if let Some(ref ovr) = preset.overrides {
        &appearance.terminal_colors == ovr
    } else {
        false
    }
}

fn popover_surface_color(theme: &Theme) -> Color32 {
    Color32::from_rgba_unmultiplied(
        theme.bg_surface.r().clamp(14, 24),
        theme.bg_surface.g().clamp(14, 24),
        theme.bg_surface.b().clamp(16, 28),
        244,
    )
}

fn recessed_card(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 9))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)))
        .rounding(Rounding::same(3.0))
        .inner_margin(Margin::same(10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

fn render_overlay_edit_handles(
    ui: &mut Ui,
    canvas_rect: Rect,
    theme: &Theme,
    appearance: &mut AppearanceSettings,
    overlay_art: &OverlayArtState,
    action: &mut CliModeAction,
) {
    let Some(img_size) = overlay_art.size() else {
        return;
    };
    let (pos_x, pos_y) = appearance.resolved_overlay_pos();
    let overlay_rect = compute_overlay_rect(
        canvas_rect,
        img_size,
        appearance.overlay_scale,
        pos_x,
        pos_y,
    );

    let move_resp = ui.interact(
        overlay_rect,
        ui.id().with("cli_overlay_move"),
        Sense::click_and_drag(),
    );
    let grip_hit_rect = Rect::from_min_size(
        pos2(
            (overlay_rect.max.x - 16.0).max(overlay_rect.min.x),
            overlay_rect.min.y,
        ),
        vec2(
            16.0_f32.min(overlay_rect.width()),
            16.0_f32.min(overlay_rect.height()),
        ),
    );
    let resize_resp = ui.interact(
        grip_hit_rect,
        ui.id().with("cli_overlay_resize"),
        Sense::click_and_drag(),
    );

    if resize_resp.dragged() {
        let delta = resize_resp.drag_delta();
        let denom = (canvas_rect.height().max(300.0) * 0.55).max(1.0);
        appearance.overlay_scale =
            (appearance.overlay_scale + (delta.x - delta.y) / denom).clamp(0.25, 2.0);
        ui.ctx().set_cursor_icon(CursorIcon::ResizeNeSw);
        ui.ctx().request_repaint();
    } else if move_resp.dragged() {
        let (nx, ny) = apply_overlay_drag_delta(
            canvas_rect,
            img_size,
            appearance.overlay_scale,
            (pos_x, pos_y),
            move_resp.drag_delta(),
        );
        appearance.overlay_pos_x = Some(nx);
        appearance.overlay_pos_y = Some(ny);
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        ui.ctx().request_repaint();
    } else if resize_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeNeSw);
    } else if move_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }

    if move_resp.drag_stopped() || resize_resp.drag_stopped() {
        action.config_changed = true;
    }

    let (cur_x, cur_y) = appearance.resolved_overlay_pos();
    let draw_rect = compute_overlay_rect(
        canvas_rect,
        img_size,
        appearance.overlay_scale,
        cur_x,
        cur_y,
    );
    let painter = ui.painter_at(canvas_rect);
    let frame_color = if move_resp.dragged() || resize_resp.dragged() {
        theme.accent
    } else {
        Color32::from_rgba_unmultiplied(theme.accent.r(), theme.accent.g(), theme.accent.b(), 190)
    };
    paint_dashed_rect(&painter, draw_rect, Stroke::new(1.0_f32, frame_color));

    let grip_visual = Rect::from_min_size(
        pos2(
            (draw_rect.max.x - 10.0).max(draw_rect.min.x),
            draw_rect.min.y + 2.0,
        ),
        vec2(8.0, 8.0),
    );
    let grip_bg = if resize_resp.hovered() || resize_resp.dragged() {
        theme.accent
    } else {
        Color32::from_rgb(244, 244, 246)
    };
    painter.rect(
        grip_visual,
        Rounding::same(2.0),
        grip_bg,
        Stroke::new(1.0_f32, Color32::from_rgb(14, 14, 18)),
    );
}

fn compact_segmented_opt<T: Copy + PartialEq>(
    ui: &mut Ui,
    options: &[(&str, T)],
    current: Option<T>,
    total_width: f32,
    theme: &Theme,
) -> Option<T> {
    let mut picked = None;
    egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)))
        .rounding(Rounding::same(3.0))
        .inner_margin(Margin::same(2.0))
        .show(ui, |ui| {
            ui.set_width((total_width - 6.0).max(60.0));
            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
            let count = options.len().max(1) as f32;
            let seg_w = ((ui.available_width() - 2.0 * (count - 1.0)) / count).max(24.0);
            ui.horizontal(|ui| {
                for (label, val) in options {
                    let selected = current == Some(*val);
                    let (rect, resp) = ui.allocate_exact_size(vec2(seg_w, 22.0), Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let bg = if selected {
                        theme.accent_muted
                    } else if resp.hovered() {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                    } else {
                        Color32::TRANSPARENT
                    };
                    if bg != Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, Rounding::same(2.0), bg);
                    }
                    let fg = if selected {
                        contrast_text_for(bg)
                    } else if resp.hovered() {
                        Color32::from_rgb(244, 244, 246)
                    } else {
                        Color32::from_rgb(168, 170, 178)
                    };
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(11.0),
                        fg,
                    );
                    if resp.clicked() && !selected {
                        picked = Some(*val);
                    }
                }
            });
        });
    picked
}

fn compact_segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    options: &[(&str, T)],
    current: &mut T,
    total_width: f32,
    theme: &Theme,
) -> bool {
    if let Some(next) = compact_segmented_opt(ui, options, Some(*current), total_width, theme) {
        *current = next;
        true
    } else {
        false
    }
}

fn thin_slider(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    width: f32,
    theme: &Theme,
) -> bool {
    let mut changed = false;
    let min_v = *range.start();
    let max_v = *range.end();
    let span = (max_v - min_v).max(f32::EPSILON);

    let (rect, resp) = ui.allocate_exact_size(vec2(width.max(40.0), 18.0), Sense::click_and_drag());
    let hovered = resp.hovered();
    let dragged = resp.dragged();
    if hovered || dragged {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if dragged || resp.clicked() {
        if let Some(pointer) = resp.interact_pointer_pos() {
            let ratio = ((pointer.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
            let mut next = min_v + ratio * span;
            if step > 0.0 {
                next = (next / step).round() * step;
            }
            next = next.clamp(min_v, max_v);
            if (next - *value).abs() > 1e-4 {
                *value = next;
                changed = true;
            }
        }
    }

    let bar_h = if hovered || dragged { 4.0 } else { 3.0 };
    let bar_rect = Rect::from_center_size(rect.center(), vec2(rect.width(), bar_h));
    let rounding = Rounding::same(bar_h * 0.5);
    let progress = ((*value - min_v) / span).clamp(0.0, 1.0);
    let fill_w = bar_rect.width() * progress;

    ui.painter().rect_filled(
        bar_rect,
        rounding,
        Color32::from_rgba_unmultiplied(255, 255, 255, 28),
    );
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(bar_rect.min, vec2(fill_w, bar_h));
        ui.painter().rect_filled(fill_rect, rounding, theme.accent);
    }

    let knob_pos = pos2(bar_rect.min.x + fill_w, bar_rect.center().y);
    let knob_r = if dragged { 5.5 } else { 4.5 };
    ui.painter()
        .circle_filled(knob_pos, knob_r, Color32::from_rgb(244, 244, 246));
    ui.painter()
        .circle_stroke(knob_pos, knob_r, Stroke::new(1.0_f32, Color32::from_rgb(14, 14, 18)));

    changed
}

fn compact_action_button(
    ui: &mut Ui,
    label: &str,
    filled: bool,
    theme: &Theme,
) -> egui::Response {
    let font = FontId::proportional(11.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE);
    let size = vec2(galley.size().x + 14.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let bg = if filled {
        if resp.hovered() {
            theme.accent
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 24)
        }
    } else if resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
    } else {
        Color32::TRANSPARENT
    };
    let fg = if filled && resp.hovered() {
        contrast_text_for(bg)
    } else if filled || resp.hovered() {
        Color32::from_rgb(240, 240, 244)
    } else {
        Color32::from_rgb(165, 168, 176)
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, Rounding::same(3.0), bg);
    }
    if filled && !resp.hovered() {
        ui.painter().rect_stroke(
            rect,
            Rounding::same(3.0),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 26)),
        );
    }
    ui.painter()
        .text(rect.center(), egui::Align2::CENTER_CENTER, label, font, fg);
    resp
}

fn file_picker_row(
    ui: &mut Ui,
    path: &mut Option<PathBuf>,
    enabled: &mut bool,
    filter_exts: &[&str],
    theme: &Theme,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
        let btn_reserve = if path.is_some() { 104.0 } else { 58.0 };
        let label_w = (ui.available_width() - btn_reserve).max(70.0);
        let (display_name, is_set) = match path.as_ref() {
            Some(p) => (
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| p.display().to_string()),
                true,
            ),
            None => ("No image selected".to_string(), false),
        };
        ui.allocate_ui_with_layout(
            vec2(label_w, 22.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let lbl = ui.add(
                    egui::Label::new(
                        RichText::new(&display_name)
                            .font(FontId::monospace(10.5))
                            .color(if is_set {
                                Color32::from_rgb(225, 227, 234)
                            } else {
                                Color32::from_rgb(138, 142, 152)
                            }),
                    )
                    .truncate(),
                );
                if let Some(p) = path.as_ref() {
                    lbl.on_hover_text(p.display().to_string());
                }
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if path.is_some() && compact_action_button(ui, "Clear", false, theme).clicked() {
                *path = None;
                changed = true;
            }
            if compact_action_button(ui, "Browse", true, theme).clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("Images", filter_exts)
                    .pick_file()
                {
                    *path = Some(p);
                    *enabled = true;
                    changed = true;
                }
            }
        });
    });
    changed
}

fn color_swatch_tile(
    ui: &mut Ui,
    id_salt: &str,
    label: &str,
    slot: &mut Option<[u8; 3]>,
    fallback: Color32,
    width: f32,
    theme: &Theme,
) -> bool {
    let mut changed = false;
    let rgb = slot.unwrap_or([fallback.r(), fallback.g(), fallback.b()]);
    let chip_color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let popup_id = ui.make_persistent_id(id_salt);
    let is_open = ui.memory(|m| m.is_popup_open(popup_id));
    let tile_bg = if is_open || resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 6)
    };
    let tile_stroke = if is_open {
        Stroke::new(1.0_f32, theme.accent)
    } else {
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18))
    };
    ui.painter().rect(rect, Rounding::same(3.0), tile_bg, tile_stroke);

    let chip_rect = Rect::from_min_size(
        pos2(rect.min.x + 6.0, rect.center().y - 9.0),
        vec2(18.0, 18.0),
    );
    ui.painter().rect_filled(chip_rect, Rounding::same(3.0), chip_color);
    ui.painter().rect_stroke(
        chip_rect,
        Rounding::same(3.0),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 65)),
    );

    let text_color = if slot.is_some() {
        Color32::from_rgb(244, 244, 246)
    } else {
        Color32::from_rgb(196, 198, 206)
    };
    ui.painter().text(
        pos2(chip_rect.max.x + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.0),
        text_color,
    );

    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    if resp.secondary_clicked() && slot.is_some() {
        *slot = None;
        changed = true;
    }

    let tip = if slot.is_some() {
        format!(
            "{label}: #{:02X}{:02X}{:02X} (right-click to reset)",
            rgb[0], rgb[1], rgb[2]
        )
    } else {
        format!("{label}: theme default")
    };
    let resp = resp.on_hover_text(tip);

    if ui.memory(|m| m.is_popup_open(popup_id)) {
        let screen = ui.ctx().screen_rect();
        let est_w = 216.0_f32;
        let est_h = 286.0_f32;
        let desired_x = if resp.rect.min.x + est_w <= screen.max.x - 8.0 {
            resp.rect.min.x
        } else {
            (resp.rect.max.x - est_w).max(screen.min.x + 8.0)
        };
        let desired_y = if resp.rect.max.y + 4.0 + est_h <= screen.max.y - 8.0 {
            resp.rect.max.y + 4.0
        } else {
            (resp.rect.min.y - est_h - 4.0).max(screen.min.y + 8.0)
        };
        let area_resp = egui::Area::new(popup_id)
            .order(egui::Order::Foreground)
            .interactable(true)
            .fixed_pos(pos2(desired_x, desired_y))
            .constrain_to(screen.shrink(8.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(196.0);
                    let mut col = chip_color;
                    if egui::color_picker::color_picker_color32(
                        ui,
                        &mut col,
                        egui::color_picker::Alpha::Opaque,
                    ) {
                        *slot = Some([col.r(), col.g(), col.b()]);
                        changed = true;
                    }
                });
            });
        let clicked_outside = !resp.clicked()
            && ui.input(|i| {
                i.key_pressed(Key::Escape)
                    || (i.pointer.any_pressed()
                        && i.pointer.interact_pos().is_some_and(|p| {
                            !area_resp.response.rect.contains(p) && !resp.rect.contains(p)
                        }))
            });
        if clicked_outside {
            ui.memory_mut(|m| m.close_popup());
        }
    }

    changed
}

#[derive(Clone, Copy)]
enum SliderUnit {
    Percent,
    Scale,
    Points,
}

fn slider_row(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    unit: SliderUnit,
    theme: &Theme,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
        ui.allocate_ui_with_layout(
            vec2(52.0, 18.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(
                    RichText::new(label)
                        .font(FontId::proportional(11.5))
                        .color(Color32::from_rgb(186, 188, 198)),
                );
            },
        );
        let slider_w = (ui.available_width() - 46.0).max(60.0);
        if thin_slider(ui, value, range, step, slider_w, theme) {
            changed = true;
        }
        let val_text = match unit {
            SliderUnit::Percent => format!("{:.0}%", *value * 100.0),
            SliderUnit::Scale => format!("{:.2}x", *value),
            SliderUnit::Points => format!("{:.0} pt", *value),
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(val_text)
                    .font(FontId::monospace(10.5))
                    .color(Color32::from_rgb(232, 234, 240)),
            );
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
    let pop_w = 312.0_f32.min((canvas_rect.width() - 24.0).max(240.0));
    let max_pop_h = (canvas_rect.height() - 72.0).max(180.0);
    let anchor_pos = pos2(canvas_rect.max.x - 16.0, canvas_rect.max.y - 52.0);
    let surface_bg = popover_surface_color(theme);

    egui::Area::new(egui::Id::new("cli_quick_settings_popover"))
        .order(egui::Order::Middle)
        .interactable(true)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(anchor_pos)
        .show(ui.ctx(), |ui| {
            let frame = egui::Frame::none()
                .fill(surface_bg)
                .stroke(Stroke::new(
                    1.0_f32,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                ))
                .rounding(Rounding::same(3.0))
                .inner_margin(Margin::same(14.0))
                .shadow(egui::epaint::Shadow {
                    offset: vec2(0.0, 6.0),
                    blur: 20.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(150),
                });
            frame.show(ui, |ui| {
                ui.set_width(pop_w);
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);

                // Clean Header: Title left, Full Settings ghost link + vector Close right
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Style")
                            .font(FontId::proportional(13.0))
                            .strong()
                            .color(Color32::from_rgb(244, 244, 246)),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                        let (close_rect, close_resp) =
                            ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                        if close_resp.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            ui.painter().rect_filled(
                                close_rect,
                                Rounding::same(3.0),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                            );
                        }
                        paint_icon(
                            ui.painter(),
                            Icon::Close,
                            Rect::from_center_size(close_rect.center(), vec2(12.0, 12.0)),
                            if close_resp.hovered() {
                                Color32::from_rgb(244, 244, 246)
                            } else {
                                Color32::from_rgb(160, 164, 174)
                            },
                        );
                        if close_resp.clicked() {
                            state.show_quick_settings = false;
                        }

                        if compact_action_button(ui, "Full Settings", false, theme).clicked() {
                            state.show_quick_settings = false;
                            action.open_theme_settings = true;
                        }
                    });
                });

                // 1px Hairline Divider
                let (div_rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(
                    div_rect,
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                );
                ui.add_space(2.0);

                // 3-Tab Segmented Bar
                compact_segmented(
                    ui,
                    &[
                        ("Backdrop", QuickStyleTab::Backdrop),
                        ("Palette", QuickStyleTab::Palette),
                        ("Layout", QuickStyleTab::Layout),
                    ],
                    &mut state.quick_style_tab,
                    pop_w,
                    theme,
                );
                ui.add_space(4.0);

                ScrollArea::vertical()
                    .id_salt("cli_quick_settings_scroll")
                    .max_height((max_pop_h - 92.0).max(120.0))
                    .auto_shrink([false, true])
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(ui, |ui| {
                        ui.set_width(pop_w);
                        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);

                        match state.quick_style_tab {
                            QuickStyleTab::Backdrop => {
                                render_quick_tab_backdrop(ui, appearance, theme, action);
                            }
                            QuickStyleTab::Palette => {
                                render_quick_tab_palette(
                                    ui,
                                    theme,
                                    appearance,
                                    lyrics_cfg,
                                    action,
                                );
                            }
                            QuickStyleTab::Layout => {
                                render_quick_tab_layout(ui, theme, appearance, lyrics_cfg, state, action);
                            }
                        }
                    });
            });
        });
}

fn render_quick_tab_backdrop(
    ui: &mut Ui,
    appearance: &mut AppearanceSettings,
    theme: &Theme,
    action: &mut CliModeAction,
) {
    recessed_card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Wallpaper")
                    .font(FontId::proportional(12.0))
                    .strong()
                    .color(Color32::from_rgb(240, 240, 244)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pill_toggle_switch(ui, &mut appearance.cli_wallpaper_enabled, theme).changed() {
                    action.config_changed = true;
                }
            });
        });

        if appearance.cli_wallpaper_enabled {
            if file_picker_row(
                ui,
                &mut appearance.cli_wallpaper_path,
                &mut appearance.cli_wallpaper_enabled,
                &["png", "jpg", "jpeg", "webp"],
                theme,
            ) {
                action.config_changed = true;
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Fit")
                        .font(FontId::proportional(11.5))
                        .color(Color32::from_rgb(186, 188, 198)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let seg_w = (ui.available_width() - 8.0).clamp(110.0, 176.0);
                    if compact_segmented(
                        ui,
                        &[
                            ("Cover", WallpaperFit::Cover),
                            ("Contain", WallpaperFit::Contain),
                        ],
                        &mut appearance.cli_wallpaper_fit,
                        seg_w,
                        theme,
                    ) {
                        action.config_changed = true;
                    }
                });
            });
            if slider_row(
                ui,
                "Dim",
                &mut appearance.cli_wallpaper_dim,
                0.0..=0.90,
                0.05,
                SliderUnit::Percent,
                theme,
            ) {
                action.config_changed = true;
            }
        }
    });

    recessed_card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Overlay PNG")
                    .font(FontId::proportional(12.0))
                    .strong()
                    .color(Color32::from_rgb(240, 240, 244)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pill_toggle_switch(ui, &mut appearance.overlay_enabled, theme).changed() {
                    action.config_changed = true;
                }
            });
        });

        if appearance.overlay_enabled {
            if file_picker_row(
                ui,
                &mut appearance.overlay_image_path,
                &mut appearance.overlay_enabled,
                &["png", "webp", "jpg", "jpeg"],
                theme,
            ) {
                action.config_changed = true;
            }
            if slider_row(
                ui,
                "Opacity",
                &mut appearance.overlay_opacity,
                0.10..=1.0,
                0.05,
                SliderUnit::Percent,
                theme,
            ) {
                action.config_changed = true;
            }
            if slider_row(
                ui,
                "Scale",
                &mut appearance.overlay_scale,
                0.25..=2.0,
                0.05,
                SliderUnit::Scale,
                theme,
            ) {
                action.config_changed = true;
            }
            let matched_snap = appearance.matched_overlay_snap();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Anchor")
                        .font(FontId::proportional(11.5))
                        .color(Color32::from_rgb(186, 188, 198)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let seg_w = (ui.available_width() - 8.0).clamp(150.0, 196.0);
                    if let Some(snapped) = compact_segmented_opt(
                        ui,
                        &[
                            ("Left", OverlayAnchor::BottomLeft),
                            ("Center", OverlayAnchor::Center),
                            ("Right", OverlayAnchor::BottomRight),
                        ],
                        matched_snap,
                        seg_w,
                        theme,
                    ) {
                        let (sx, sy) = snapped.default_normalized_pos();
                        appearance.overlay_anchor = snapped;
                        appearance.overlay_pos_x = Some(sx);
                        appearance.overlay_pos_y = Some(sy);
                        action.config_changed = true;
                    }
                });
            });
            let hint_text = if matched_snap.is_none() {
                "Custom position · drag image to move · corner to resize"
            } else {
                "Drag image on canvas to move · corner to resize"
            };
            ui.label(
                RichText::new(hint_text)
                    .font(FontId::proportional(10.5))
                    .color(Color32::from_rgb(142, 145, 158)),
            );
        }
    });
}

fn render_quick_tab_palette(
    ui: &mut Ui,
    theme: &Theme,
    appearance: &mut AppearanceSettings,
    lyrics_cfg: &mut LyricsSettings,
    action: &mut CliModeAction,
) {
    recessed_card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.label(
            RichText::new("PRESETS")
                .font(FontId::proportional(10.0))
                .strong()
                .color(Color32::from_rgb(154, 158, 168)),
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
            for preset in &QUICK_PALETTE_PRESETS {
                let is_active = is_quick_palette_preset_active(preset, theme, appearance);
                let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if is_active {
                    ui.painter().rect_stroke(
                        rect,
                        Rounding::same(4.0),
                        Stroke::new(1.5_f32, Color32::from_rgb(244, 244, 246)),
                    );
                } else if resp.hovered() {
                    ui.painter().rect_stroke(
                        rect,
                        Rounding::same(4.0),
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 90)),
                    );
                }
                let chip = rect.shrink(3.0);
                ui.painter().rect_filled(chip, Rounding::same(3.0), preset.swatch);
                if resp.on_hover_text(preset.name).clicked() {
                    apply_quick_palette_preset(preset, appearance, action);
                }
            }
        });
    });

    recessed_card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("TERMINAL")
                    .font(FontId::proportional(10.0))
                    .strong()
                    .color(Color32::from_rgb(154, 158, 168)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !appearance.terminal_colors.is_empty()
                    && compact_action_button(ui, "Reset", false, theme).clicked()
                {
                    appearance.terminal_colors = Default::default();
                    action.colors_changed = true;
                }
            });
        });

        let col_w = ((ui.available_width() - 6.0) * 0.5).max(80.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_canvas",
                "Canvas",
                &mut appearance.terminal_colors.canvas_bg,
                theme.bg_cli_canvas,
                col_w,
                theme,
            );
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_bar",
                "Bar",
                &mut appearance.terminal_colors.player_bar_bg,
                theme.bg_player_bar,
                col_w,
                theme,
            );
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_accent",
                "Accent",
                &mut appearance.terminal_colors.accent,
                theme.accent,
                col_w,
                theme,
            );
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_border",
                "Border",
                &mut appearance.terminal_colors.border,
                theme.border_frame,
                col_w,
                theme,
            );
        });
        ui.horizontal(|ui| {
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_text",
                "Text",
                &mut appearance.terminal_colors.text_primary,
                theme.text_primary,
                col_w,
                theme,
            );
        });
    });

    recessed_card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("LYRICS")
                    .font(FontId::proportional(10.0))
                    .strong()
                    .color(Color32::from_rgb(154, 158, 168)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !lyrics_cfg.lyrics_colors.is_empty()
                    && compact_action_button(ui, "Reset", false, theme).clicked()
                {
                    lyrics_cfg.lyrics_colors = Default::default();
                    action.colors_changed = true;
                }
            });
        });

        let col_w = ((ui.available_width() - 12.0) / 3.0).max(60.0);
        let default_up = theme.lyric_upcoming.unwrap_or(theme.lyric_near);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_lyr_active",
                "Active",
                &mut lyrics_cfg.lyrics_colors.active_color,
                theme.lyric_active,
                col_w,
                theme,
            );
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_lyr_up",
                "Upcoming",
                &mut lyrics_cfg.lyrics_colors.upcoming_color,
                default_up,
                col_w,
                theme,
            );
            action.colors_changed |= color_swatch_tile(
                ui,
                "cli_swatch_lyr_inactive",
                "Dimmed",
                &mut lyrics_cfg.lyrics_colors.inactive_color,
                theme.lyric_near,
                col_w,
                theme,
            );
        });
    });
}

fn render_quick_tab_layout(
    ui: &mut Ui,
    theme: &Theme,
    appearance: &mut AppearanceSettings,
    lyrics_cfg: &mut LyricsSettings,
    state: &mut CliModeState,
    action: &mut CliModeAction,
) {
    recessed_card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.label(
            RichText::new("DISPLAY")
                .font(FontId::proportional(10.0))
                .strong()
                .color(Color32::from_rgb(154, 158, 168)),
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Show song header")
                    .font(FontId::proportional(11.5))
                    .color(Color32::from_rgb(225, 227, 234)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pill_toggle_switch(ui, &mut appearance.cli_show_header_title, theme).changed() {
                    action.config_changed = true;
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Show lyrics")
                    .font(FontId::proportional(11.5))
                    .color(Color32::from_rgb(225, 227, 234)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let _ = pill_toggle_switch(ui, &mut state.show_lyrics, theme);
            });
        });
    });

    recessed_card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.label(
            RichText::new("LYRICS")
                .font(FontId::proportional(10.0))
                .strong()
                .color(Color32::from_rgb(154, 158, 168)),
        );
        if slider_row(
            ui,
            "Size",
            &mut lyrics_cfg.lyrics_font_size,
            14.0..=28.0,
            1.0,
            SliderUnit::Points,
            theme,
        ) {
            action.config_changed = true;
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Word highlight")
                    .font(FontId::proportional(11.5))
                    .color(Color32::from_rgb(225, 227, 234)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pill_toggle_switch(ui, &mut lyrics_cfg.word_sync_estimate, theme).changed() {
                    action.config_changed = true;
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Auto-scroll")
                    .font(FontId::proportional(11.5))
                    .color(Color32::from_rgb(225, 227, 234)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pill_toggle_switch(ui, &mut lyrics_cfg.synced_autoscroll, theme).changed() {
                    action.config_changed = true;
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Global offset")
                    .font(FontId::proportional(11.5))
                    .color(Color32::from_rgb(225, 227, 234)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                if compact_action_button(ui, "+0.1s", true, theme)
                    .on_hover_text("Earlier (+100ms)")
                    .clicked()
                {
                    lyrics_cfg.global_lyrics_offset_ms =
                        (lyrics_cfg.global_lyrics_offset_ms + 100).clamp(-5_000, 5_000);
                    action.config_changed = true;
                }
                let offset_secs = lyrics_cfg.global_lyrics_offset_ms as f64 / 1000.0;
                if compact_action_button(ui, &format!("{offset_secs:+.2}s"), false, theme)
                    .on_hover_text("Click to reset global offset to 0")
                    .clicked()
                    && lyrics_cfg.global_lyrics_offset_ms != 0
                {
                    lyrics_cfg.global_lyrics_offset_ms = 0;
                    action.config_changed = true;
                }
                if compact_action_button(ui, "-0.1s", true, theme)
                    .on_hover_text("Later (-100ms)")
                    .clicked()
                {
                    lyrics_cfg.global_lyrics_offset_ms =
                        (lyrics_cfg.global_lyrics_offset_ms - 100).clamp(-5_000, 5_000);
                    action.config_changed = true;
                }
            });
        });
    });
}

fn cli_clickable_row(ui: &mut Ui, label: &str, color: Color32) -> bool {
    let btn = ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(FontId::monospace(11.5))
                .color(color),
        )
        .truncate()
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE),
    );
    if btn.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    btn.clicked()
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
                        let msg_w = (ui.available_width() - 28.0).max(80.0);
                        ui.allocate_ui_with_layout(
                            vec2(msg_w, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(msg)
                                            .font(FontId::monospace(11.5))
                                            .color(theme.text_primary),
                                    )
                                    .truncate(),
                                );
                            },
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
                    let scroll_max_h = (ui.available_height() - 4.0).max(48.0);
                    ScrollArea::vertical()
                        .id_salt(("cli_output_panel_scroll", state.output_generation))
                        .max_height(scroll_max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                            ui.spacing_mut().button_padding = vec2(4.0, 2.0);
                            for row in &state.output_rows {
                                match &row.kind {
                                    CliOutputRowKind::Text => {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&row.label)
                                                    .font(FontId::monospace(11.5))
                                                    .color(theme.text_secondary),
                                            )
                                            .truncate(),
                                        );
                                    }
                                    CliOutputRowKind::Track { track_id } => {
                                        if cli_clickable_row(ui, &row.label, theme.text_primary) {
                                            action.play_track_id = Some(*track_id);
                                        }
                                    }
                                    CliOutputRowKind::Playlist { index_1_based } => {
                                        if cli_clickable_row(ui, &row.label, theme.text_primary) {
                                            action.play_playlist_arg =
                                                Some(index_1_based.to_string());
                                        }
                                    }
                                    CliOutputRowKind::Album { index_1_based } => {
                                        if cli_clickable_row(ui, &row.label, theme.text_primary) {
                                            action.play_album_arg = Some(index_1_based.to_string());
                                        }
                                    }
                                    CliOutputRowKind::Artist { index_1_based } => {
                                        if cli_clickable_row(ui, &row.label, theme.text_primary) {
                                            action.play_artist_arg = Some(index_1_based.to_string());
                                        }
                                    }
                                    CliOutputRowKind::Device { index_1_based } => {
                                        if cli_clickable_row(ui, &row.label, theme.text_primary) {
                                            action.select_device_arg = Some(index_1_based.to_string());
                                        }
                                    }
                                    CliOutputRowKind::QueueTrack { upcoming_1_based } => {
                                        if let Some(idx) = upcoming_1_based {
                                            if cli_clickable_row(ui, &row.label, theme.text_secondary)
                                            {
                                                action.queue_jump = Some(*idx);
                                            }
                                        } else {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&row.label)
                                                        .font(FontId::monospace(11.5))
                                                        .strong()
                                                        .color(theme.accent),
                                                )
                                                .truncate(),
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
    let (fill, stroke) = if muted_outline {
        (
            Color32::from_rgba_unmultiplied(
                theme.bg_surface.r(),
                theme.bg_surface.g(),
                theme.bg_surface.b(),
                180,
            ),
            Stroke::new(1.0_f32, theme.border_frame),
        )
    } else {
        (theme.accent_muted, Stroke::NONE)
    };
    let text_col = if muted_outline {
        if theme.supports_cli_mode {
            contrast_text_for(theme.bg_surface)
        } else {
            theme.text_primary
        }
    } else {
        contrast_text_for(fill)
    };
    let measure = ui.painter().layout_no_wrap(label.to_string(), font.clone(), text_col);
    let size = vec2(measure.size().x + 20.0, 26.0);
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
    let final_text_col = if muted_outline {
        text_col
    } else {
        contrast_text_for(bg)
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, final_text_col);
    let rounding = Rounding::same(theme.button_rounding);
    ui.painter().rect_filled(rect, rounding, bg);
    if stroke != Stroke::NONE {
        ui.painter().rect_stroke(rect, rounding, stroke);
    }
    let text_pos = pos2(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, final_text_col);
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
        let romaji_id = egui::Id::new("now_playing_lyrics_show_romaji");
        let inspector_romaji_id = egui::Id::new("right_inspector_show_romaji");
        let show_romaji: bool = ui
            .data(|d| d.get_temp(romaji_id).or_else(|| d.get_temp(inspector_romaji_id)))
            .unwrap_or(true);
        let view_cfg = LyricsViewConfig {
            font_size: player.lyrics_font_size,
            line_spacing: 16.0,
            autoscroll: player.synced_autoscroll,
            word_sync_estimate: player.word_sync_estimate,
            show_romaji,
            alignment: Align::Center,
            show_active_bar: false,
            show_offset_controls: true,
            global_offset_ms: player.global_lyrics_offset_ms,
            track_offset_ms: player.lyrics_offset_ms,
            max_width: Some(700.0),
            auto_hide_offset_controls: true,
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
    let text_row = |label: &str| CliOutputRow {
        label: label.to_string(),
        kind: CliOutputRowKind::Text,
    };
    match parse_cli_command(raw) {
        CliCommand::Empty => {
            state.clear_output();
        }
        CliCommand::Clear => {
            state.clear_output();
        }
        CliCommand::Help(category) => {
            let (header, rows) = match category {
                HelpCategory::All => (
                    "CLI Help ('help library | audio | visuals', Tab to autocomplete)",
                    vec![
                        text_row("Playback: p | play | pause | n | b | seek <t|±s> | pick <N> | random [N] | info"),
                        text_row("Library:  find <q> | /<q> | albums | artists | pl [add <name>] | fav | favs"),
                        text_row("Queue:    q | q add <song> | q next <N|song> | q rm <N> | q jump <N> | q clear"),
                        text_row("Audio:    v [0-100] | speed <0.5..2.0|reset> | pitchlock <on|off> | crossfade [s|off]"),
                        text_row("Device:   device [list|N|name] | exclusive [on|off] | loop <a|b|clear> | trim [start|end|clear]"),
                        text_row("Visuals:  lyrics [on|off|refetch] | romaji [on|off] | offset [global] <±ms|±Ns>"),
                        text_row("Style:    theme <name> | color <accent|bg|lyrics #hex|reset> | dim <0-100> | overlay | ui | cls"),
                    ],
                ),
                HelpCategory::Library => (
                    "Library & Queue Commands (use 'play <N>', 'pick <N>', or 'q next <N>' on numbered results)",
                    vec![
                        text_row("find <query> | /<query>   List top matching local tracks"),
                        text_row("albums | album <N|name>   List or play downloaded albums"),
                        text_row("artists | artist <N|name> List or play grouped artists"),
                        text_row("pl [N|name] | pl add <pl> List/play playlists or add active track"),
                        text_row("fav | favs                Toggle active favorite or list favorites"),
                        text_row("random [count]            Shuffle-play random local tracks"),
                        text_row("q | q add | q next | q rm Manage Up Next queue"),
                    ],
                ),
                HelpCategory::Audio => (
                    "Audio & DSP Commands",
                    vec![
                        text_row("p | play | pause | n | b  Toggle, resume, pause, next, prev"),
                        text_row("seek <1:42 | 90 | +15 | -10> Seek absolute or relative position"),
                        text_row("v [0-100] | shuffle | repeat Show/set volume & queue modes"),
                        text_row("device [list | N | name]  List or hot-switch output device"),
                        text_row("exclusive [on|off]        Toggle or set WASAPI Exclusive mode"),
                        text_row("crossfade [0..12 | off]   Show or set crossfade duration"),
                        text_row("speed <0.5..2.0|reset> | pitchlock <on|off> | loop <a|b|clear> | trim [start|end|clear] | info"),
                    ],
                ),
                HelpCategory::Visuals => (
                    "Lyrics, Theme & Backdrop Commands",
                    vec![
                        text_row("lyrics [on|off|refetch]   Toggle synced lyrics or refetch LRCLIB"),
                        text_row("romaji [on|off]           Toggle Romaji sub-lines"),
                        text_row("offset [global] <±ms|±Ns> Inspect or set lyrics sync offset"),
                        text_row("theme <name>              Switch theme preset"),
                        text_row("color <accent|bg|lyrics #RRGGBB | reset> Customize terminal colors"),
                        text_row("dim <0-100> | wallpaper off Backdrop dim or disable"),
                        text_row("overlay <on|off|scale N|reset> Foreground art controls"),
                    ],
                ),
            };
            state.set_output_panel(header, rows);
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
        CliCommand::PlayPause => {
            action.play_pause_toggle = true;
        }
        CliCommand::Pick(num) => {
            action.pick_list_index = Some(num);
        }
        CliCommand::PlaySong(query) => {
            action.play_song_query = Some(query);
        }
        CliCommand::FindTracks(query) => {
            action.find_tracks_query = Some(query);
        }
        CliCommand::ListPlaylists => {
            action.list_playlists = true;
        }
        CliCommand::PlayPlaylist(arg) => {
            action.play_playlist_arg = Some(arg);
        }
        CliCommand::PlaylistAdd(arg) => {
            action.playlist_add_arg = Some(arg);
        }
        CliCommand::ListAlbums => {
            action.list_albums = true;
        }
        CliCommand::PlayAlbum(arg) => {
            action.play_album_arg = Some(arg);
        }
        CliCommand::ListArtists => {
            action.list_artists = true;
        }
        CliCommand::PlayArtist(arg) => {
            action.play_artist_arg = Some(arg);
        }
        CliCommand::ShowQueue => {
            action.show_queue = true;
        }
        CliCommand::QueueAdd(query) => {
            action.queue_add_query = Some(query);
        }
        CliCommand::QueueNext(target) => {
            action.queue_next_target = Some(target);
        }
        CliCommand::QueueJump(num) => {
            action.queue_jump = Some(num);
        }
        CliCommand::QueueRemove(num) => {
            action.queue_remove = Some(num);
        }
        CliCommand::QueueClear => {
            action.queue_clear = true;
        }
        CliCommand::ToggleFavorite => {
            action.toggle_favorite = true;
        }
        CliCommand::ListFavorites => {
            action.list_favorites = true;
        }
        CliCommand::RandomMix(count) => {
            action.random_mix = Some(count);
        }
        CliCommand::Seek(target) => match target {
            SeekTarget::AbsoluteSecs(secs) => {
                action.seek_to_secs = Some(secs);
            }
            SeekTarget::RelativeSecs(delta) => {
                action.seek_relative_secs = Some(delta);
            }
        },
        CliCommand::ListDevices => {
            action.list_devices = true;
        }
        CliCommand::SelectDevice(arg) => {
            action.select_device_arg = Some(arg);
        }
        CliCommand::Exclusive(opt) => {
            action.exclusive_mode = Some(opt);
        }
        CliCommand::CrossfadeShow => {
            action.crossfade_show = true;
        }
        CliCommand::Crossfade(secs) => {
            action.crossfade_secs = Some(secs);
        }
        CliCommand::Trim(trim_act) => {
            action.trim_action = Some(trim_act);
        }
        CliCommand::TrackInfo => {
            action.show_info = true;
        }
        CliCommand::WallpaperOff => {
            action.wallpaper_off = true;
        }
        CliCommand::WallpaperDim(pct) => {
            action.wallpaper_dim = Some((pct as f32) / 100.0);
        }
        CliCommand::OverlayStatus => {
            action.overlay_status = true;
        }
        CliCommand::OverlayEnabled(enabled) => {
            action.overlay_enabled = Some(enabled);
        }
        CliCommand::OverlayScale(scale) => {
            action.overlay_scale = Some(scale);
        }
        CliCommand::OverlayReset => {
            action.overlay_reset = true;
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
        CliCommand::Lyrics(opt) => {
            state.show_lyrics = opt.unwrap_or(!state.show_lyrics);
            state.set_output_text(if state.show_lyrics {
                "Lyrics display: ON"
            } else {
                "Lyrics display: OFF"
            });
        }
        CliCommand::LyricsRefetch => {
            action.lyrics_refetch = true;
        }
        CliCommand::Romaji(opt) => {
            action.romaji_mode = Some(opt);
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
        CliCommand::VolumeShow => {
            let pct = (player.engine.volume() * 100.0).round() as u8;
            let muted = if player.engine.is_muted() { " (muted)" } else { "" };
            state.set_output_text(format!("Volume: {pct}%{muted}"));
        }
        CliCommand::Volume(pct) => {
            let vol = (pct as f32) / 100.0;
            if player.engine.is_muted() && pct > 0 {
                player.engine.set_muted(false);
            }
            player.engine.set_volume(vol);
            state.set_output_text(format!("Volume set to {pct}%"));
        }
        CliCommand::Speed(speed) => {
            player.engine.set_speed(speed);
            let lock_str = if player.engine.pitch_lock() { "ON" } else { "OFF" };
            state.set_output_text(format!(
                "Playback speed set to {:.2}x (Pitch Lock: {lock_str})",
                player.engine.speed()
            ));
        }
        CliCommand::PitchLock(enabled) => {
            player.engine.set_pitch_lock(enabled);
            let status = if enabled { "ON" } else { "OFF" };
            state.set_output_text(format!("Pitch Lock: {status}"));
        }
        CliCommand::LoopA => {
            let pos_ms = player.engine.position().as_millis() as u64;
            player.ab_loop.set_a(pos_ms);
            state.set_output_text(format!(
                "A-B loop point A set to {}",
                crate::library::model::format_timecode_ms(pos_ms)
            ));
        }
        CliCommand::LoopB => {
            let pos_ms = player.engine.position().as_millis() as u64;
            match player.ab_loop.set_b(pos_ms) {
                Ok((a, b)) => state.set_output_text(format!(
                    "A-B loop active: {} -> {}",
                    crate::library::model::format_timecode_ms(a),
                    crate::library::model::format_timecode_ms(b)
                )),
                Err(err) => state.set_output_text(err),
            }
        }
        CliCommand::LoopClear => {
            player.ab_loop.clear();
            state.set_output_text("A-B loop cleared");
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
        assert_eq!(parse_cli_command("  help "), CliCommand::Help(HelpCategory::All));
        assert_eq!(
            parse_cli_command("help library"),
            CliCommand::Help(HelpCategory::Library)
        );
        assert_eq!(
            parse_cli_command("help audio"),
            CliCommand::Help(HelpCategory::Audio)
        );
        assert_eq!(
            parse_cli_command("help visuals"),
            CliCommand::Help(HelpCategory::Visuals)
        );
        assert_eq!(parse_cli_command("p"), CliCommand::PlayPause);
        assert_eq!(parse_cli_command("n"), CliCommand::Next);
        assert_eq!(parse_cli_command("b"), CliCommand::Prev);
        assert_eq!(parse_cli_command("v"), CliCommand::VolumeShow);
        assert_eq!(parse_cli_command("v 42"), CliCommand::Volume(42));
        assert_eq!(parse_cli_command("cls"), CliCommand::Clear);
        assert_eq!(parse_cli_command("PLAY"), CliCommand::Play);
        assert_eq!(parse_cli_command("play 2"), CliCommand::Pick(2));
        assert_eq!(parse_cli_command("pick 3"), CliCommand::Pick(3));
        assert_eq!(
            parse_cli_command("/Night Dancer"),
            CliCommand::FindTracks("Night Dancer".to_string())
        );
        assert_eq!(
            parse_cli_command("find \"Starboy\""),
            CliCommand::FindTracks("Starboy".to_string())
        );
        assert_eq!(parse_cli_command("artists"), CliCommand::ListArtists);
        assert_eq!(
            parse_cli_command("artist Daft Punk"),
            CliCommand::PlayArtist("Daft Punk".to_string())
        );
        assert_eq!(
            parse_cli_command("pl add Chillwave"),
            CliCommand::PlaylistAdd("Chillwave".to_string())
        );
        assert_eq!(
            parse_cli_command("q next 1"),
            CliCommand::QueueNext(QueueNextTarget::Index(1))
        );
        assert_eq!(
            parse_cli_command("q next Starboy"),
            CliCommand::QueueNext(QueueNextTarget::Query("Starboy".to_string()))
        );
        assert_eq!(parse_cli_command("q rm 2"), CliCommand::QueueRemove(2));
        assert_eq!(parse_cli_command("fav"), CliCommand::ToggleFavorite);
        assert_eq!(parse_cli_command("favs"), CliCommand::ListFavorites);
        assert_eq!(parse_cli_command("random"), CliCommand::RandomMix(None));
        assert_eq!(parse_cli_command("random 15"), CliCommand::RandomMix(Some(15)));
        assert_eq!(
            parse_cli_command("seek +15"),
            CliCommand::Seek(SeekTarget::RelativeSecs(15.0))
        );
        assert_eq!(
            parse_cli_command("seek -10"),
            CliCommand::Seek(SeekTarget::RelativeSecs(-10.0))
        );
        assert_eq!(
            parse_cli_command("seek 1:42"),
            CliCommand::Seek(SeekTarget::AbsoluteSecs(102.0))
        );
        assert_eq!(parse_cli_command("device"), CliCommand::ListDevices);
        assert_eq!(
            parse_cli_command("device DAC"),
            CliCommand::SelectDevice("DAC".to_string())
        );
        assert_eq!(parse_cli_command("exclusive"), CliCommand::Exclusive(None));
        assert_eq!(parse_cli_command("exclusive on"), CliCommand::Exclusive(Some(true)));
        assert_eq!(parse_cli_command("crossfade"), CliCommand::CrossfadeShow);
        assert_eq!(parse_cli_command("crossfade 4.5"), CliCommand::Crossfade(4.5));
        assert_eq!(parse_cli_command("crossfade off"), CliCommand::Crossfade(0.0));
        assert_eq!(parse_cli_command("trim"), CliCommand::Trim(CliTrimAction::Show));
        assert_eq!(parse_cli_command("trim start"), CliCommand::Trim(CliTrimAction::SetStart));
        assert_eq!(parse_cli_command("trim end"), CliCommand::Trim(CliTrimAction::SetEnd));
        assert_eq!(parse_cli_command("trim clear"), CliCommand::Trim(CliTrimAction::Clear));
        assert_eq!(parse_cli_command("info"), CliCommand::TrackInfo);
        assert_eq!(parse_cli_command("romaji"), CliCommand::Romaji(None));
        assert_eq!(parse_cli_command("romaji off"), CliCommand::Romaji(Some(false)));
        assert_eq!(parse_cli_command("lyrics refetch"), CliCommand::LyricsRefetch);
        assert_eq!(parse_cli_command("dim 65"), CliCommand::WallpaperDim(65));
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
        assert_eq!(parse_cli_command("album"), CliCommand::ListAlbums);
        assert_eq!(parse_cli_command("albums"), CliCommand::ListAlbums);
        assert_eq!(
            parse_cli_command("album 2"),
            CliCommand::PlayAlbum("2".to_string())
        );
        assert_eq!(
            parse_cli_command("play album \"Discovery\""),
            CliCommand::PlayAlbum("Discovery".to_string())
        );
        assert_eq!(parse_cli_command("play album"), CliCommand::ListAlbums);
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
        assert_eq!(parse_cli_command("lyrics"), CliCommand::Lyrics(None));
        assert_eq!(parse_cli_command("lyrics on"), CliCommand::Lyrics(Some(true)));
        assert_eq!(parse_cli_command("lyrics off"), CliCommand::Lyrics(Some(false)));
        assert_eq!(parse_cli_command("library"), CliCommand::ExitCli);
        assert_eq!(parse_cli_command("ui"), CliCommand::ExitCli);
        assert_eq!(
            parse_cli_command("theme crimson"),
            CliCommand::Theme("crimson".to_string())
        );
        assert_eq!(parse_cli_command("vol 75"), CliCommand::Volume(75));
        assert_eq!(parse_cli_command("vol 150"), CliCommand::Volume(100));
        assert_eq!(parse_cli_command("speed 1.25"), CliCommand::Speed(1.25));
        assert_eq!(parse_cli_command("speed reset"), CliCommand::Speed(1.0));
        assert!(matches!(parse_cli_command("speed 9.0"), CliCommand::Unknown(_)));
        assert_eq!(parse_cli_command("pitchlock on"), CliCommand::PitchLock(true));
        assert_eq!(parse_cli_command("pitchlock off"), CliCommand::PitchLock(false));
        assert_eq!(parse_cli_command("loop a"), CliCommand::LoopA);
        assert_eq!(parse_cli_command("loop b"), CliCommand::LoopB);
        assert_eq!(parse_cli_command("loop clear"), CliCommand::LoopClear);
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
                cover_path: None,
            },
            Playlist {
                id: 11,
                name: "Night Drive".to_string(),
                description: String::new(),
                created: 0.0,
                track_count: 8,
                cover_path: None,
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

    #[test]
    fn test_quick_settings_popover_renders_all_tabs_without_panic() {
        let ctx = egui::Context::default();
        let theme = Theme::crimson_terminal();
        let canvas_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 720.0));

        for (tab, enabled) in [
            (QuickStyleTab::Backdrop, false),
            (QuickStyleTab::Backdrop, true),
            (QuickStyleTab::Palette, true),
            (QuickStyleTab::Layout, true),
        ] {
            let mut appearance = AppearanceSettings {
                cli_wallpaper_enabled: enabled,
                cli_wallpaper_path: enabled.then(|| PathBuf::from("wallpaper.png")),
                overlay_enabled: enabled,
                overlay_image_path: enabled.then(|| PathBuf::from("char.png")),
                ..Default::default()
            };
            let mut lyrics_cfg = LyricsSettings::default();
            let mut state = CliModeState {
                show_quick_settings: true,
                quick_style_tab: tab,
                ..Default::default()
            };
            let mut action = CliModeAction::default();

            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    render_cli_quick_settings_popover(
                        ui,
                        canvas_rect,
                        &theme,
                        &mut appearance,
                        &mut lyrics_cfg,
                        &mut state,
                        &mut action,
                    );
                });
            });
        }
    }

    #[test]
    fn test_quick_palette_presets_apply_and_detect_active() {
        let crimson = Theme::crimson_terminal();
        let slate = Theme::slate_blue_terminal();
        let mut appearance = AppearanceSettings::default();
        let mut action = CliModeAction::default();

        // Crimson preset is active on default Crimson Terminal with no overrides
        assert!(is_quick_palette_preset_active(
            &QUICK_PALETTE_PRESETS[0],
            &crimson,
            &appearance
        ));
        assert!(!is_quick_palette_preset_active(
            &QUICK_PALETTE_PRESETS[1],
            &crimson,
            &appearance
        ));

        // Applying Amber mood sets terminal_colors overrides and flags colors_changed
        apply_quick_palette_preset(&QUICK_PALETTE_PRESETS[2], &mut appearance, &mut action);
        assert!(action.colors_changed);
        assert!(action.switch_theme.is_none());
        assert!(!appearance.terminal_colors.is_empty());
        assert!(is_quick_palette_preset_active(
            &QUICK_PALETTE_PRESETS[2],
            &crimson,
            &appearance
        ));
        assert!(!is_quick_palette_preset_active(
            &QUICK_PALETTE_PRESETS[0],
            &crimson,
            &appearance
        ));

        // Switching to Slate Blue preset clears overrides and emits switch_theme
        let mut action2 = CliModeAction::default();
        apply_quick_palette_preset(&QUICK_PALETTE_PRESETS[1], &mut appearance, &mut action2);
        assert_eq!(action2.switch_theme.as_deref(), Some("Slate Blue Terminal"));
        assert!(action2.colors_changed);
        assert!(appearance.terminal_colors.is_empty());
        assert!(is_quick_palette_preset_active(
            &QUICK_PALETTE_PRESETS[1],
            &slate,
            &appearance
        ));
    }

    #[test]
    fn test_compute_overlay_rect_normalized_positions() {
        let img = vec2(200.0, 200.0);
        for (cw, ch) in [(1280.0_f32, 720.0_f32), (1920.0_f32, 1080.0_f32)] {
            let canvas = Rect::from_min_size(pos2(10.0, 20.0), vec2(cw, ch));

            let top_left = compute_overlay_rect(canvas, img, 1.0, 0.0, 0.0);
            assert!((top_left.min.x - canvas.min.x).abs() < 1e-3);
            assert!((top_left.min.y - canvas.min.y).abs() < 1e-3);

            let centered = compute_overlay_rect(canvas, img, 1.0, 0.5, 0.5);
            assert!((centered.center().x - canvas.center().x).abs() < 1e-3);
            assert!((centered.center().y - canvas.center().y).abs() < 1e-3);

            let bottom_right = compute_overlay_rect(canvas, img, 1.0, 1.0, 1.0);
            assert!((bottom_right.max.x - canvas.max.x).abs() < 1e-3);
            assert!((bottom_right.max.y - canvas.max.y).abs() < 1e-3);
        }
    }

    #[test]
    fn test_apply_overlay_drag_delta_clamps_visible_region() {
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 720.0));
        let img = vec2(240.0, 320.0);

        for delta in [vec2(-5000.0, -5000.0), vec2(5000.0, 5000.0)] {
            let (nx, ny) = apply_overlay_drag_delta(canvas, img, 1.0, (0.5, 0.5), delta);
            assert!((OVERLAY_POS_MIN..=OVERLAY_POS_MAX).contains(&nx));
            assert!((OVERLAY_POS_MIN..=OVERLAY_POS_MAX).contains(&ny));

            let rect = compute_overlay_rect(canvas, img, 1.0, nx, ny);
            let visible = rect.intersect(canvas);
            assert!(visible.width() >= rect.width() * 0.25 - 1e-3);
            assert!(visible.height() >= rect.height() * 0.25 - 1e-3);
        }
    }

    #[test]
    fn test_parse_overlay_reset_command() {
        assert_eq!(parse_cli_command("overlay reset"), CliCommand::OverlayReset);
        assert_eq!(parse_cli_command("OVERLAY RESET"), CliCommand::OverlayReset);
        assert_eq!(parse_cli_command("overlay"), CliCommand::OverlayStatus);
        assert_eq!(parse_cli_command("overlay on"), CliCommand::OverlayEnabled(true));
        assert_eq!(parse_cli_command("overlay off"), CliCommand::OverlayEnabled(false));
        assert_eq!(parse_cli_command("overlay scale 1.25"), CliCommand::OverlayScale(1.25));
        assert!(matches!(
            parse_cli_command("overlay foo"),
            CliCommand::Unknown(_)
        ));
    }

    #[test]
    fn test_collect_downloaded_albums_and_match() {
        let playlists = vec![Playlist {
            id: 1,
            name: "Mixed Vibes".to_string(),
            created: 0.0,
            description: String::new(),
            track_count: 2,
            cover_path: None,
        }];
        let tracks = vec![
            Track {
                id: 1,
                path: "C:\\Music\\d1.flac".into(),
                title: "One More Time".into(),
                artist: "Daft Punk".into(),
                album: "Discovery".into(),
                track_number: 1,
                ..Default::default()
            },
            Track {
                id: 2,
                path: "C:\\Music\\d2.flac".into(),
                title: "Aerodynamic".into(),
                artist: "Daft Punk".into(),
                album: "Discovery".into(),
                track_number: 2,
                ..Default::default()
            },
            Track {
                id: 3,
                path: "spotify:track:stream_only".into(),
                title: "Stream Album Track".into(),
                artist: "Remote Artist".into(),
                album: "Stream Only Album".into(),
                format: "STREAM".into(),
                ..Default::default()
            },
            Track {
                id: 4,
                path: "C:\\Music\\loose.flac".into(),
                title: "Loose Track".into(),
                artist: "Solo".into(),
                album: "".into(),
                ..Default::default()
            },
            Track {
                id: 5,
                path: "C:\\Music\\pl1.flac".into(),
                title: "Mix A".into(),
                artist: "Artist X".into(),
                album: "Mixed Vibes".into(),
                ..Default::default()
            },
            Track {
                id: 6,
                path: "C:\\Music\\pl2.flac".into(),
                title: "Mix B".into(),
                artist: "Artist Y".into(),
                album: "Mixed Vibes".into(),
                ..Default::default()
            },
        ];

        let albums = collect_downloaded_albums(&tracks, &playlists);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].name, "Discovery");
        assert_eq!(albums[0].artist, "Daft Punk");
        assert_eq!(albums[0].tracks.len(), 2);

        let by_idx = find_best_album_match(&albums, "1").expect("match by 1-based index");
        assert_eq!(by_idx.1.name, "Discovery");

        let by_prefix = find_best_album_match(&albums, "disc").expect("match by prefix");
        assert_eq!(by_prefix.1.name, "Discovery");

        assert!(find_best_album_match(&albums, "nonexistent").is_none());
    }

    #[test]
    fn test_last_cli_list_resolution_and_bounds() {
        assert!(resolve_last_list_pick(&LastCliList::None, 1).is_err());

        let track_list = LastCliList::Tracks(vec![101, 202, 303]);
        assert_eq!(
            resolve_last_list_pick(&track_list, 1).unwrap(),
            CliListSelection::TrackId(101)
        );
        assert_eq!(
            resolve_last_list_pick(&track_list, 2).unwrap(),
            CliListSelection::TrackId(202)
        );
        let err_zero = resolve_last_list_pick(&track_list, 0).unwrap_err();
        assert!(err_zero.contains("start at 1"));
        let err_oob = resolve_last_list_pick(&track_list, 9).unwrap_err();
        assert!(err_oob.contains("1..=3"));

        let album_list = LastCliList::Albums(vec!["Discovery".into(), "Homework".into()]);
        assert_eq!(
            resolve_last_list_pick(&album_list, 2).unwrap(),
            CliListSelection::AlbumName("Homework".into())
        );

        let artist_list = LastCliList::Artists(vec!["Eve".into()]);
        assert_eq!(
            resolve_last_list_pick(&artist_list, 1).unwrap(),
            CliListSelection::ArtistName("Eve".into())
        );

        let dev_list = LastCliList::Devices(vec!["System default".into(), "FiiO K7".into()]);
        assert_eq!(
            resolve_last_list_pick(&dev_list, 2).unwrap(),
            CliListSelection::DeviceName("FiiO K7".into())
        );
    }

    #[test]
    fn test_cli_completer_commands_subcommands_and_cjk_quoting() {
        let track_titles = vec![
            "Midnight City".to_string(),
            "夜間飛行".to_string(),
            "Ado Mix".to_string(),
        ];
        let albums = vec![
            "Discovery".to_string(),
            "Random Access Memories".to_string(),
            "狂言".to_string(),
        ];
        let artists = vec!["Daft Punk".to_string(), "Eve".to_string()];
        let playlists = vec!["Night Drive".to_string(), "Focus".to_string()];
        let devices = vec!["Speakers (Realtek)".to_string(), "FiiO_DAC".to_string()];

        let sources = CliCompletionSources {
            track_titles: &track_titles,
            albums: &albums,
            artists: &artists,
            playlist_names: &playlists,
            devices: &devices,
        };

        // 1. Token 0 command prefix matching
        let cmd_sugs = complete_cli_input("excl", sources);
        assert_eq!(cmd_sugs[0].full_line, "exclusive");

        // 2. Subcommand completion
        let excl_sugs = complete_cli_input("exclusive ", sources);
        assert_eq!(
            excl_sugs.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(),
            vec!["on", "off"]
        );

        // 3. Space & CJK auto-quoting round-trip
        let mem_sugs = complete_cli_input("album Ran", sources);
        assert_eq!(mem_sugs[0].full_line, "album \"Random Access Memories\"");
        assert_eq!(
            parse_cli_command(&mem_sugs[0].full_line),
            CliCommand::PlayAlbum("Random Access Memories".to_string())
        );

        let cjk_sugs = complete_cli_input("album 狂", sources);
        assert_eq!(cjk_sugs[0].full_line, "album \"狂言\"");
        assert_eq!(
            parse_cli_command(&cjk_sugs[0].full_line),
            CliCommand::PlayAlbum("狂言".to_string())
        );

        // 4. Multi-stage command cycling via CliModeState Tab / Shift+Tab
        let mut state = CliModeState {
            cached_albums: albums,
            cached_artists: artists,
            cached_playlist_names: playlists,
            cached_track_titles: track_titles,
            cached_devices: devices,
            command_input: "al".to_string(),
            ..Default::default()
        };

        assert!(state.apply_tab_completion(false));
        assert_eq!(state.command_input, "album");
        assert!(state.apply_tab_completion(false));
        assert_eq!(state.command_input, "albums");
        assert!(state.apply_tab_completion(true));
        assert_eq!(state.command_input, "album");

        // 5. No-match safety returns empty without panic
        state.command_input = "zzzzzz_nonexistent".to_string();
        state.reset_completion_ui();
        assert!(!state.apply_tab_completion(false));
    }

    #[test]
    fn test_cli_history_and_unsent_draft_preservation() {
        let mut state = CliModeState::default();
        state.push_history("help");
        state.push_history("albums");
        state.push_history("albums"); // consecutive duplicate collapsed
        assert_eq!(state.history, vec!["help", "albums"]);

        // Typing an unsent draft and browsing history restores draft on Down
        state.command_input = "find night".to_string();
        state.history_up();
        assert_eq!(state.command_input, "albums");
        state.history_up();
        assert_eq!(state.command_input, "help");
        state.history_down();
        assert_eq!(state.command_input, "albums");
        state.history_down();
        assert_eq!(state.command_input, "find night");
        assert_eq!(state.history_cursor, None);
    }

    #[test]
    fn test_cli_queue_output_fills_viewport_without_slicing_rows() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1150.0, 610.0));
        let theme = Theme::crimson_terminal();
        let mut cfg = crate::config::AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let wallpaper = WallpaperState::default();
        let overlay = OverlayArtState::default();

        let mut rows = vec![CliOutputRow {
            label: "NOW: Current Song - Artist".to_string(),
            kind: CliOutputRowKind::QueueTrack {
                upcoming_1_based: None,
            },
        }];
        for idx in 1..=10 {
            rows.push(CliOutputRow {
                label: format!("{idx}. Track {idx} - Artist {idx}"),
                kind: CliOutputRowKind::QueueTrack {
                    upcoming_1_based: Some(idx),
                },
            });
        }

        let mut state = CliModeState::default();
        let gen_before = state.output_generation;
        state.set_output_panel("Queue (click or type 'q <num>' / 'q rm <num>')", rows);
        assert_eq!(state.output_generation, gen_before.wrapping_add(1));

        let raw_input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| {
                    ui.allocate_ui_with_layout(
                        vec2(1150.0, 610.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            render_cli_mode(
                                ui,
                                &mut player,
                                None,
                                &theme,
                                &mut cfg.appearance,
                                &mut cfg.lyrics,
                                &wallpaper,
                                &overlay,
                                &mut state,
                            );
                        },
                    );
                });
        });

        fn find_text_y_and_bounds(
            shapes: &[egui::epaint::ClippedShape],
            needle: &str,
        ) -> Option<(f32, f32, f32, f32, f32)> {
            fn walk(
                shape: &egui::epaint::Shape,
                clip: Rect,
                needle: &str,
            ) -> Option<(f32, f32, f32, f32, f32)> {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().contains(needle) => {
                        let min_y = t.pos.y;
                        let max_y = t.pos.y + t.galley.rect.height();
                        Some((min_y, max_y, clip.min.y, clip.max.y, t.pos.x))
                    }
                    egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| walk(s, clip, needle)),
                    _ => None,
                }
            }
            shapes
                .iter()
                .find_map(|cs| walk(&cs.shape, cs.clip_rect, needle))
        }

        let (hdr_min, _, _, _, _) =
            find_text_y_and_bounds(&out.shapes, "Queue (click or type").expect("header rendered");
        let (now_min, now_max, now_cmin, now_cmax, _) =
            find_text_y_and_bounds(&out.shapes, "NOW: Current Song").expect("NOW row rendered");
        assert!(hdr_min < now_min);
        assert!(now_min >= now_cmin - 0.5 && now_max <= now_cmax + 0.5);

        let mut prev_y = now_min;
        for idx in 1..=10 {
            let needle = format!("{idx}. Track {idx}");
            let (min_y, max_y, cmin, cmax, _) = find_text_y_and_bounds(&out.shapes, &needle)
                .unwrap_or_else(|| panic!("row {needle} must be rendered without clipping"));
            assert!(
                min_y > prev_y,
                "row {idx} out of vertical order: prev={prev_y}, min_y={min_y}"
            );
            assert!(
                min_y >= cmin - 0.5 && max_y <= cmax + 0.5,
                "row {idx} sliced vertically: text=[{min_y}, {max_y}] vs clip=[{cmin}, {cmax}]"
            );
            prev_y = min_y;
        }
    }
}
