use std::time::Duration;

use egui::{
    pos2, vec2, Align, Align2, Color32, Context, FontId, Frame, Id, Layout, Margin, Rect,
    RichText, Rounding, Sense, Stroke, Ui, UiBuilder,
};

use crate::audio::PlayerController;
use crate::config::{
    FullscreenAccentMode, FullscreenBackground, FullscreenBlurIntensity, FullscreenClockPosition,
    FullscreenConfig, FullscreenLyricsAlign, FullscreenVolumeMode, RepeatMode,
};
use crate::library::model::{format_time_secs, Track};
use crate::ui::ambient_blur::{AmbientBlurCache, FROSTED_ICE_SLATE};
use crate::ui::art::AlbumArtManager;
use crate::ui::icons::{self, Icon};
use crate::ui::lyrics_view::{
    player_lyrics_has_romaji, render_player_lyrics, LyricsViewAction, LyricsViewConfig,
};
use crate::ui::theme::{contrast_text_for, Theme};

const CONFIG_POPOVER_ID: &str = "eclipse_fullscreen_config_open";
const ROMAJI_TOGGLE_ID: &str = "eclipse_fullscreen_show_romaji";
const TOP_CONTROLS_HOVER_ID: &str = "eclipse_fullscreen_top_controls_hover";
const TOP_CONTROLS_GRACE_SECS: f64 = 1.5;
const TOP_CONTROLS_LINGER_SECS: f64 = 0.35;
const TOP_CONTROLS_SHOW_SECS: f32 = 0.20;
const TOP_CONTROLS_HIDE_SECS: f32 = 0.28;
const TOP_CONTROLS_MIN_ZONE_W: f32 = 360.0;
const TOP_CONTROLS_ZONE_H: f32 = 96.0;
const TOP_CONTROLS_INTERACTIVE_ALPHA: f32 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullscreenPalette {
    pub fs_accent: Color32,
    pub fs_accent_fill_soft: Color32,
    pub fs_accent_border: Color32,
    pub rail_bg: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
}

/// Resolves the adaptive Fullscreen palette without touching regular windowed app theme colors.
pub fn resolve_fullscreen_palette(
    mode: FullscreenAccentMode,
    adaptive: Color32,
    theme_accent: Color32,
) -> FullscreenPalette {
    let fs_accent = match mode {
        FullscreenAccentMode::AdaptiveCover => adaptive,
        FullscreenAccentMode::ThemeAccent => theme_accent,
        FullscreenAccentMode::FrostedSlate => FROSTED_ICE_SLATE,
    };
    let [r, g, b, _] = fs_accent.to_array();
    FullscreenPalette {
        fs_accent,
        fs_accent_fill_soft: Color32::from_rgba_unmultiplied(r, g, b, 52),
        fs_accent_border: Color32::from_rgba_unmultiplied(r, g, b, 140),
        rail_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 51),
        text_primary: Color32::WHITE,
        text_secondary: Color32::from_rgba_unmultiplied(216, 224, 236, 225),
        text_muted: Color32::from_rgba_unmultiplied(186, 198, 214, 178),
    }
}

pub fn is_config_popover_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new(CONFIG_POPOVER_ID)))
        .unwrap_or(false)
}

pub fn set_config_popover_open(ctx: &Context, open: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::new(CONFIG_POPOVER_ID), open));
}

pub fn is_romaji_enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new(ROMAJI_TOGGLE_ID)))
        .unwrap_or(true)
}

pub fn set_romaji_enabled(ctx: &Context, enabled: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::new(ROMAJI_TOGGLE_ID), enabled));
}

/// Clears transient corner-hover timer state so re-entering Fullscreen shows controls for the initial grace window.
pub fn reset_top_controls_hover_state(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<TopControlsHoverState>(Id::new(TOP_CONTROLS_HOVER_ID)));
}

pub fn top_controls_trigger_zone(full_rect: Rect, pills_total_width: f32) -> Rect {
    let zone_w = (pills_total_width + 48.0)
        .max(TOP_CONTROLS_MIN_ZONE_W)
        .min(full_rect.width());
    let zone_h = TOP_CONTROLS_ZONE_H.min(full_rect.height());
    Rect::from_min_size(pos2(full_rect.max.x - zone_w, full_rect.min.y), vec2(zone_w, zone_h))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopControlsHoverStep {
    pub alpha: f32,
    pub slide_offset: f32,
    pub interactive: bool,
    pub repaint_after: Option<Duration>,
    pub request_repaint_now: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct TopControlsHoverState {
    pub entered_at: Option<f64>,
    pub last_active_at: Option<f64>,
    pub last_time: Option<f64>,
    pub last_want_visible: bool,
    pub progress: f32,
}

impl Default for TopControlsHoverState {
    fn default() -> Self {
        Self {
            entered_at: None,
            last_active_at: None,
            last_time: None,
            last_want_visible: true,
            progress: 1.0,
        }
    }
}

impl TopControlsHoverState {
    pub fn step(
        &mut self,
        now: f64,
        auto_hide: bool,
        pointer_in_zone: bool,
        config_open: bool,
    ) -> TopControlsHoverStep {
        if !auto_hide {
            self.entered_at.get_or_insert(now);
            self.last_time = Some(now);
            self.last_want_visible = true;
            self.progress = 1.0;
            return TopControlsHoverStep {
                alpha: 1.0,
                slide_offset: 0.0,
                interactive: true,
                repaint_after: None,
                request_repaint_now: false,
            };
        }

        let entered_at = *self.entered_at.get_or_insert(now);
        let active_now = pointer_in_zone || config_open;
        if active_now {
            self.last_active_at = Some(now);
        }

        let grace_remaining = TOP_CONTROLS_GRACE_SECS - (now - entered_at).max(0.0);
        let in_grace = grace_remaining > 0.0;
        let linger_remaining = if !active_now {
            self.last_active_at
                .map(|t| TOP_CONTROLS_LINGER_SECS - (now - t).max(0.0))
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let in_linger = !active_now && linger_remaining > 0.0;
        let want_visible = active_now || in_grace || in_linger;

        let raw_dt = self
            .last_time
            .map(|prev| (now - prev).max(0.0) as f32)
            .unwrap_or(0.0);
        // After an idle jump from grace/linger expiry, start the fade with one frame step instead of snapping to 0.
        let dt = if want_visible != self.last_want_visible && raw_dt > 0.05 {
            0.016
        } else {
            raw_dt
        };
        self.last_time = Some(now);
        self.last_want_visible = want_visible;

        if want_visible {
            self.progress = (self.progress + dt / TOP_CONTROLS_SHOW_SECS).min(1.0);
        } else {
            self.progress = (self.progress - dt / TOP_CONTROLS_HIDE_SECS).max(0.0);
        }

        let alpha = (1.0 - (1.0 - self.progress).powi(3)).clamp(0.0, 1.0);
        let slide_offset = -6.0 * (1.0 - alpha);
        let interactive = alpha >= TOP_CONTROLS_INTERACTIVE_ALPHA;
        let transitioning = self.progress > 0.0 && self.progress < 1.0;
        let request_repaint_now = transitioning;
        let repaint_after = if transitioning {
            None
        } else if !active_now && (in_grace || in_linger) {
            let wait = grace_remaining.max(linger_remaining).max(0.01);
            Some(Duration::from_secs_f64(wait))
        } else {
            None
        };

        TopControlsHoverStep {
            alpha,
            slide_offset,
            interactive,
            repaint_after,
            request_repaint_now,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FullscreenShortcutOutcome {
    pub exit_fullscreen: bool,
    pub toggled_config: bool,
    pub toggled_romaji: bool,
}

fn consume_bare_key_press(ctx: &Context, target: egui::Key) -> bool {
    let matched = ctx.input(|i| {
        i.events.iter().any(|ev| {
            matches!(
                ev,
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if *key == target
                    && !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.command
                    && !modifiers.shift
            )
        })
    });
    if matched {
        ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, target);
        });
    }
    matched
}

/// Handles `Esc`, `C`, and `R` inside Fullscreen mode even when top-right pills are hidden.
pub fn handle_fullscreen_shortcuts(
    ctx: &Context,
    show_lyrics: bool,
) -> FullscreenShortcutOutcome {
    if crate::ui::lyrics_view::is_lyrics_picker_open(ctx) {
        if consume_bare_key_press(ctx, egui::Key::Escape) {
            crate::ui::lyrics_view::close_lyrics_picker(ctx);
        }
        return FullscreenShortcutOutcome::default();
    }
    if ctx.wants_keyboard_input() {
        return FullscreenShortcutOutcome::default();
    }
    let mut out = FullscreenShortcutOutcome::default();
    if consume_bare_key_press(ctx, egui::Key::Escape) {
        if is_config_popover_open(ctx) {
            set_config_popover_open(ctx, false);
        } else {
            out.exit_fullscreen = true;
        }
    }
    if consume_bare_key_press(ctx, egui::Key::C) {
        let next = !is_config_popover_open(ctx);
        set_config_popover_open(ctx, next);
        out.toggled_config = true;
    }
    if show_lyrics && consume_bare_key_press(ctx, egui::Key::R) {
        let next = !is_romaji_enabled(ctx);
        set_romaji_enabled(ctx, next);
        out.toggled_romaji = true;
    }
    out
}

/// Returns `true` only when `show_next_song` is enabled, a next track exists,
/// and playback is near the end (`<= 20.0 s` remaining or `>= 88%` progress for tracks `>= 25 s`).
pub fn should_reveal_up_next(
    show_next_song: bool,
    has_next_track: bool,
    position_secs: f64,
    duration_secs: f64,
) -> bool {
    if !show_next_song
        || !has_next_track
        || !position_secs.is_finite()
        || !duration_secs.is_finite()
        || duration_secs <= 0.0
    {
        return false;
    }
    let pos = position_secs.clamp(0.0, duration_secs);
    let remaining = (duration_secs - pos).max(0.0);
    let progress = (pos / duration_secs).clamp(0.0, 1.0);
    remaining <= 20.0 || (duration_secs >= 25.0 && progress >= 0.88)
}

#[derive(Clone, Copy, Default)]
struct UpNextAnimState {
    progress: f32,
    last_time: f64,
}

fn step_up_next_animation(ctx: &Context, revealed: bool) -> (f32, f32) {
    let anim_id = Id::new("eclipse_fullscreen_up_next_anim");
    let now = ctx.input(|i| i.time);
    let mut state: UpNextAnimState = ctx.data(|d| d.get_temp(anim_id)).unwrap_or_default();
    let dt = if state.last_time > 0.0 {
        (now - state.last_time).clamp(0.0, 0.1) as f32
    } else {
        0.016
    };
    state.last_time = now;

    let step = dt / 0.32_f32;
    let target = if revealed { 1.0 } else { 0.0 };
    if (state.progress - target).abs() <= step {
        state.progress = target;
    } else if state.progress < target {
        state.progress = (state.progress + step).min(1.0);
    } else {
        state.progress = (state.progress - step).max(0.0);
    }

    if state.progress > 0.0 && state.progress < 1.0 {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(anim_id, state));

    let eased = 1.0 - (1.0 - state.progress).powi(3);
    let slide_x = (1.0 - eased) * 16.0;
    (eased, slide_x)
}

#[inline]
fn scale_alpha(color: Color32, scale: f32) -> Color32 {
    let [r, g, b, a] = color.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, ((a as f32) * scale.clamp(0.0, 1.0)).round() as u8)
}

fn paint_liquid_glass_pill(
    painter: &egui::Painter,
    rect: Rect,
    rounding: Rounding,
    hovered: bool,
    active_accent: Option<Color32>,
    alpha_scale: f32,
) {
    let dark_base = scale_alpha(Color32::from_rgba_unmultiplied(12, 16, 22, 128), alpha_scale);
    painter.rect_filled(rect, rounding, dark_base);

    let (glass_fill, rim_color) = if let Some(accent) = active_accent {
        let [ar, ag, ab, _] = accent.to_array();
        let fill_a = if hovered { 87 } else { 61 }; // ~34% hovered, ~24% resting
        let rim_r = ((ar as f32 * 0.65) + 255.0 * 0.35).round() as u8;
        let rim_g = ((ag as f32 * 0.65) + 255.0 * 0.35).round() as u8;
        let rim_b = ((ab as f32 * 0.65) + 255.0 * 0.35).round() as u8;
        (
            scale_alpha(Color32::from_rgba_unmultiplied(ar, ag, ab, fill_a), alpha_scale),
            scale_alpha(Color32::from_rgba_unmultiplied(rim_r, rim_g, rim_b, 148), alpha_scale),
        )
    } else {
        let fill_a = if hovered { 36 } else { 20 }; // ~14% hovered, ~8% resting
        let rim_a = if hovered { 92 } else { 56 }; // ~36% hovered, ~22% resting
        (
            scale_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, fill_a), alpha_scale),
            scale_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, rim_a), alpha_scale),
        )
    };

    painter.rect_filled(rect, rounding, glass_fill);
    painter.rect_stroke(rect, rounding, Stroke::new(1.0_f32, rim_color));

    // Subtle 1px top-edge specular inner highlight
    let inset_x = (rect.height() * 0.32).clamp(6.0, 14.0).min(rect.width() * 0.25);
    if rect.width() > inset_x * 2.0 + 4.0 {
        let y = rect.min.y + 1.0;
        painter.line_segment(
            [pos2(rect.min.x + inset_x, y), pos2(rect.max.x - inset_x, y)],
            Stroke::new(
                1.0_f32,
                scale_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 41), alpha_scale),
            ),
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FullscreenLayoutRects {
    pub left_rect: Rect,
    pub right_rect: Option<Rect>,
    pub top_bar_max_y: f32,
}

/// Computes split (lyrics visible) vs centered single-column (`show_lyrics == false`) layout rects.
pub fn compute_fullscreen_layout(full_rect: Rect, show_lyrics: bool) -> FullscreenLayoutRects {
    let pad_x = (full_rect.width() * 0.05).clamp(32.0, 72.0);
    let pad_y = (full_rect.height() * 0.055).clamp(28.0, 56.0);
    let top_bar_max_y = full_rect.min.y + 68.0;

    let content_rect = Rect::from_min_max(
        pos2(full_rect.min.x + pad_x, (full_rect.min.y + pad_y).max(top_bar_max_y)),
        pos2(full_rect.max.x - pad_x, full_rect.max.y - pad_y),
    );
    let available_w = content_rect.width().max(260.0);
    let available_h = content_rect.height().max(200.0);

    if !show_lyrics {
        let centered_w = available_w.min(440.0);
        let centered_x = full_rect.center().x - centered_w * 0.5;
        let left_rect = Rect::from_min_size(pos2(centered_x, content_rect.min.y), vec2(centered_w, available_h));
        return FullscreenLayoutRects {
            left_rect,
            right_rect: None,
            top_bar_max_y,
        };
    }

    let col_gap = 48.0;
    let left_w = (available_w * 0.41).clamp(320.0, 460.0).min(available_w * 0.47);
    let right_w = (available_w - left_w - col_gap).max(260.0);
    let left_rect = Rect::from_min_size(content_rect.min, vec2(left_w, available_h));
    let right_rect = Rect::from_min_size(
        pos2(content_rect.min.x + left_w + col_gap, content_rect.min.y),
        vec2(right_w, available_h),
    );
    FullscreenLayoutRects {
        left_rect,
        right_rect: Some(right_rect),
        top_bar_max_y,
    }
}

/// Formats the user's current local system time into a clean 12-hour clock string (e.g. "9:03 PM", "12:45 AM").
#[cfg(windows)]
pub fn format_local_clock_12h() -> String {
    #[allow(clippy::upper_case_acronyms)]
    #[repr(C)]
    struct SYSTEMTIME {
        w_year: u16,
        w_month: u16,
        w_day_of_week: u16,
        w_day: u16,
        w_hour: u16,
        w_minute: u16,
        w_second: u16,
        w_milliseconds: u16,
    }
    extern "system" {
        fn GetLocalTime(lp_system_time: *mut SYSTEMTIME);
    }
    let mut st = SYSTEMTIME {
        w_year: 0,
        w_month: 0,
        w_day_of_week: 0,
        w_day: 0,
        w_hour: 0,
        w_minute: 0,
        w_second: 0,
        w_milliseconds: 0,
    };
    unsafe {
        GetLocalTime(&mut st);
    }
    let h24 = st.w_hour as u32;
    let min = st.w_minute as u32;
    let is_pm = h24 >= 12;
    let h12 = match h24 % 12 {
        0 => 12,
        h => h,
    };
    let am_pm = if is_pm { "PM" } else { "AM" };
    format!("{}:{:02} {}", h12, min, am_pm)
}

#[cfg(not(windows))]
pub fn format_local_clock_12h() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let total_mins = secs / 60;
    let min = (total_mins % 60) as u32;
    let h24 = ((total_mins / 60) % 24) as u32;
    let is_pm = h24 >= 12;
    let h12 = match h24 % 12 {
        0 => 12,
        h => h,
    };
    let am_pm = if is_pm { "PM" } else { "AM" };
    format!("{}:{:02} {}", h12, min, am_pm)
}

/// Compatibility entry point using default Fullscreen preferences (preserved for tests & external callers).
pub fn render_cinematic_fullscreen(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    ambient_cache: &mut AmbientBlurCache,
    on_exit_fullscreen: &mut bool,
) {
    let mut cfg = FullscreenConfig::default();
    render_cinematic_fullscreen_with_config(
        ui,
        player,
        theme,
        art_manager,
        ambient_cache,
        &mut cfg,
        on_exit_fullscreen,
    );
}

const REMOTE_ART_PROBE_INTERVAL_SECS: f64 = 0.5;
const REMOTE_ART_MAX_PROBES: u8 = 10;

#[derive(Clone, Default)]
struct FullscreenArtProbeState {
    track_key: String,
    settled: bool,
    last_probe_time: f64,
    attempts: u8,
}

impl FullscreenArtProbeState {
    /// Decides whether this frame should probe artwork bytes and whether a track-change fade should start.
    /// Guarantees permanently missing remote artwork stops probing after `REMOTE_ART_MAX_PROBES`
    /// and never resets the track-change fade timer or spins `request_repaint()` every frame.
    fn step(&mut self, track_key: &str, now_t: f64) -> (bool, bool) {
        if self.track_key != track_key {
            self.track_key.clear();
            self.track_key.push_str(track_key);
            self.settled = track_key.is_empty();
            self.last_probe_time = now_t;
            self.attempts = if track_key.is_empty() { 0 } else { 1 };
            return (!track_key.is_empty(), true);
        }

        if self.settled {
            return (false, false);
        }

        if self.attempts >= REMOTE_ART_MAX_PROBES {
            self.settled = true;
            return (false, false);
        }

        if now_t - self.last_probe_time >= REMOTE_ART_PROBE_INTERVAL_SECS {
            self.last_probe_time = now_t;
            self.attempts = self.attempts.saturating_add(1);
            return (true, false);
        }

        (false, false)
    }

    fn mark_settled(&mut self) {
        self.settled = true;
    }
}

/// Renders the adaptive-accent cinematic Fullscreen view with persisted configuration & frosted `Config` popover.
pub fn render_cinematic_fullscreen_with_config(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    ambient_cache: &mut AmbientBlurCache,
    fs_cfg: &mut FullscreenConfig,
    on_exit_fullscreen: &mut bool,
) {
    // Low-overhead repaint timer keeping the local clock live even when playback is paused
    ui.ctx().request_repaint_after(Duration::from_secs(5));

    // Keyboard shortcuts (Esc closes Config popover or exits, C toggles Config, R toggles Romaji)
    let fs_keys = handle_fullscreen_shortcuts(ui.ctx(), fs_cfg.show_lyrics);
    if fs_keys.exit_fullscreen {
        *on_exit_fullscreen = true;
    }
    let mut config_open = is_config_popover_open(ui.ctx());
    let prev_config_open = config_open;

    // Current track (local library or active stream)
    let current_track: Option<Track> = player.current_track().cloned().or_else(|| {
        player.active_stream_track.as_ref().map(|st| Track {
            title: st.title.clone(),
            artist: st.artist.clone(),
            album: st.album.clone(),
            duration_secs: st.duration_secs,
            path: st.uri.clone(),
            format: "STREAM".to_string(),
            ..Default::default()
        })
    });

    let track_key = current_track
        .as_ref()
        .map(|t| format!("{}_{}", t.artist, t.title))
        .unwrap_or_default();

    // Ambient Blurred Artwork & Adaptive Color Extraction (cached once per track change;
    // throttled and bounded for remote tracks so missing cover art never loops fs::is_file/repaint)
    let probe_state_id = Id::new("eclipse_fullscreen_art_probe_state");
    let fade_start_id = Id::new("eclipse_fullscreen_fade_start_time");
    let now_t = ui.input(|i| i.time);
    let mut probe_state: FullscreenArtProbeState = ui
        .ctx()
        .data(|d| d.get_temp(probe_state_id))
        .unwrap_or_default();
    let (should_probe, track_changed) = probe_state.step(&track_key, now_t);

    if track_changed {
        ui.ctx().data_mut(|d| d.insert_temp(fade_start_id, now_t));
    }

    let raw_bytes: Option<Vec<u8>> = if should_probe {
        if let Some(ref track) = current_track {
            let is_remote = track.path.starts_with("stream:spotify:")
                || track.path.starts_with("spotify:")
                || track.path.starts_with("http://")
                || track.path.starts_with("https://");
            if is_remote {
                let _ = art_manager.get_or_load(ui.ctx(), &track.path);
                let cached = crate::ui::art::read_cached_remote_artwork(&track.path);
                if cached.is_some() {
                    probe_state.mark_settled();
                }
                cached
            } else if !track.path.is_empty() {
                probe_state.mark_settled();
                crate::library::scanner::get_or_extract_cover_art(std::path::Path::new(&track.path))
            } else {
                probe_state.mark_settled();
                None
            }
        } else {
            probe_state.mark_settled();
            None
        }
    } else {
        None
    };
    ui.ctx()
        .data_mut(|d| d.insert_temp(probe_state_id, probe_state));

    let full_rect = ui.max_rect();
    let texture_id = ambient_cache.get_or_build_with_blur(
        ui.ctx(),
        &track_key,
        raw_bytes.as_deref(),
        fs_cfg.blur_intensity,
    );
    let adaptive = ambient_cache.adaptive_accent();
    let pal = resolve_fullscreen_palette(fs_cfg.accent_mode, adaptive, theme.accent);

    let fade_alpha = if fs_cfg.fade_animation {
        let started = ui
            .ctx()
            .data(|d| d.get_temp::<f64>(fade_start_id))
            .unwrap_or(0.0);
        let elapsed = (ui.input(|i| i.time) - started).max(0.0);
        let t = (elapsed / 0.45).clamp(0.0, 1.0) as f32;
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        t
    } else {
        1.0
    };

    ambient_cache.paint_background_with_mode(
        ui.painter(),
        full_rect,
        texture_id,
        fs_cfg.background,
        pal.fs_accent,
        fade_alpha,
    );

    if full_rect.width() <= 10.0 || full_rect.height() <= 10.0 {
        return;
    }

    // Decoupled Fullscreen Theme copy for shared lyrics renderer (never touches windowed theme or CLI colors)
    let mut fs_theme = theme.clone();
    fs_theme.use_monospace_ui = false;
    fs_theme.accent = pal.fs_accent;
    fs_theme.accent_muted = pal.fs_accent_fill_soft;
    fs_theme.border_accent = pal.fs_accent_border;
    fs_theme.text_primary = pal.text_primary;
    fs_theme.text_secondary = pal.text_secondary;
    fs_theme.text_muted = pal.text_muted;
    fs_theme.lyric_active = Color32::WHITE;
    fs_theme.lyric_near = Color32::from_rgba_unmultiplied(232, 238, 248, 225);
    fs_theme.lyric_far = Color32::from_rgba_unmultiplied(190, 202, 218, 170);
    fs_theme.lyric_upcoming = None;

    let layout = compute_fullscreen_layout(full_rect, fs_cfg.show_lyrics);

    // 1. Music Column (left when lyrics shown, centered when show_lyrics == false)
    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(layout.left_rect)
            .layout(Layout::top_down(egui::Align::Center)),
        |left_ui| {
            render_music_column(
                left_ui,
                player,
                &pal,
                &fs_theme,
                art_manager,
                current_track.as_ref(),
                layout.left_rect,
                fs_cfg,
            );
        },
    );

    // 2. Isolated Fullscreen Romaji Toggle & Right Lyrics Column (when show_lyrics == true)
    let mut show_romaji = is_romaji_enabled(ui.ctx());
    let has_romaji = player_lyrics_has_romaji(ui, "fullscreen_lyrics_scroll", player);

    if let Some(right_rect) = layout.right_rect {
        ui.allocate_new_ui(
            UiBuilder::new()
                .max_rect(right_rect)
                .layout(Layout::top_down(egui::Align::Min)),
            |right_ui| {
                render_right_lyrics_column(
                    right_ui,
                    player,
                    &fs_theme,
                    &pal,
                    right_rect,
                    show_romaji,
                    fs_cfg.lyrics_align,
                );
            },
        );
    }

    // 3. Optional Bottom-Right Clock
    if fs_cfg.clock_position == FullscreenClockPosition::BottomRight {
        let clock_pos = pos2(full_rect.max.x - 32.0, full_rect.max.y - 22.0);
        ui.painter().text(
            clock_pos,
            Align2::RIGHT_BOTTOM,
            format_local_clock_12h(),
            FontId::monospace(14.0),
            pal.text_muted,
        );
    }

    // 4. Clean Top-Right Bar (End-of-Track Up Next + Romaji + Config + Exit Fullscreen)
    let next_track_candidate = player.peek_upcoming_tracks(1).into_iter().next();
    let pos_secs = player.engine.position().as_secs_f64();
    let dur_secs = current_track.as_ref().map(|t| t.duration_secs).unwrap_or(0.0);
    let reveal_now = should_reveal_up_next(
        fs_cfg.show_next_song,
        next_track_candidate.is_some(),
        pos_secs,
        dur_secs,
    );
    let (up_next_alpha, up_next_slide_x) = step_up_next_animation(ui.ctx(), reveal_now);
    let visible_next_track = if up_next_alpha > 0.005 {
        next_track_candidate.as_ref()
    } else {
        None
    };

    let show_romaji_btn = fs_cfg.show_lyrics && has_romaji;
    let show_match_btn = fs_cfg.show_lyrics;
    let has_synced_lyrics = player
        .synced_lyrics
        .as_ref()
        .is_some_and(|s| s.is_synced && !s.is_empty())
        || player
            .lyrics
            .as_ref()
            .is_some_and(|l| l.is_synced && !l.lines.is_empty());
    let pills_total_width = 174.0
        + 8.0
        + 90.0
        + 32.0
        + if show_romaji_btn { 8.0 + 80.0 } else { 0.0 }
        + if show_match_btn { 8.0 + 96.0 } else { 0.0 };
    let trigger_zone = top_controls_trigger_zone(full_rect, pills_total_width);
    let pointer_in_zone = ui
        .ctx()
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|pos| trigger_zone.contains(pos));

    let hover_id = Id::new(TOP_CONTROLS_HOVER_ID);
    let mut hover_state: TopControlsHoverState =
        ui.ctx().data(|d| d.get_temp(hover_id)).unwrap_or_default();
    let now_t = ui.input(|i| i.time);
    let hover_step = hover_state.step(
        now_t,
        fs_cfg.auto_hide_top_controls,
        pointer_in_zone,
        config_open,
    );
    ui.ctx().data_mut(|d| d.insert_temp(hover_id, hover_state));
    if hover_step.request_repaint_now {
        ui.ctx().request_repaint();
    } else if let Some(delay) = hover_step.repaint_after {
        ui.ctx().request_repaint_after(delay);
    }

    let mut open_lyrics_picker = false;
    let config_btn_rect = render_floating_controls(
        ui,
        &pal,
        art_manager,
        full_rect,
        visible_next_track,
        up_next_alpha,
        up_next_slide_x,
        show_romaji_btn,
        &mut show_romaji,
        show_match_btn,
        has_synced_lyrics,
        &mut open_lyrics_picker,
        &mut config_open,
        on_exit_fullscreen,
        hover_step.alpha,
        hover_step.slide_offset,
        hover_step.interactive,
    );
    if open_lyrics_picker {
        crate::ui::lyrics_view::open_lyrics_picker(ui.ctx(), player);
    }

    if config_open {
        render_config_popover(
            ui.ctx(),
            full_rect,
            config_btn_rect,
            player,
            fs_cfg,
            &pal,
            &mut config_open,
        );
    }
    if config_open != prev_config_open {
        ui.ctx().request_repaint();
    }

    set_config_popover_open(ui.ctx(), config_open);
    set_romaji_enabled(ui.ctx(), show_romaji);
}

#[allow(clippy::too_many_arguments)]
fn render_music_column(
    ui: &mut Ui,
    player: &mut PlayerController,
    pal: &FullscreenPalette,
    fs_theme: &Theme,
    art_manager: &mut AlbumArtManager,
    current_track: Option<&Track>,
    rect: Rect,
    fs_cfg: &FullscreenConfig,
) {
    let available_h = rect.height();
    let left_w = rect.width();

    let show_above_clock = fs_cfg.clock_position == FullscreenClockPosition::AboveCover;
    let clock_h = if show_above_clock { 22.0_f32 } else { 0.0_f32 };
    let clock_gap = if show_above_clock { 12.0_f32 } else { 0.0_f32 };

    // Strict 1:1 rounded square cover art (260-300 px preferred, scaled cleanly for shorter screens)
    let art_size = (left_w * 0.78).clamp(220.0, 300.0).min(available_h * 0.42);

    let timeline_h = if fs_cfg.enable_progress_bar { 56.0 } else { 0.0 };
    let ctrl_h = if fs_cfg.enable_controller { 68.0 } else { 0.0 };
    let vol_h = if fs_cfg.volume_controller != FullscreenVolumeMode::Off {
        36.0
    } else {
        0.0
    };
    let estimated_content_h = clock_h + clock_gap + art_size + 20.0 + 84.0 + timeline_h + ctrl_h + vol_h;
    let top_pad = ((available_h - estimated_content_h) * 0.5).max(0.0);

    if top_pad > 0.0 {
        ui.add_space(top_pad);
    }

    if show_above_clock {
        let clock_str = format_local_clock_12h();
        let clock_font = FontId::proportional(16.0);
        let (clock_rect, _) = ui.allocate_exact_size(vec2(left_w.min(220.0), clock_h), Sense::hover());
        let clock_center = clock_rect.center();
        ui.painter().text(
            pos2(clock_center.x + 1.0, clock_center.y + 1.0),
            Align2::CENTER_CENTER,
            &clock_str,
            clock_font.clone(),
            Color32::from_black_alpha(90),
        );
        ui.painter().text(
            clock_center,
            Align2::CENTER_CENTER,
            &clock_str,
            clock_font,
            Color32::from_white_alpha(225),
        );
        ui.add_space(clock_gap);
    }

    // Strict 1:1 Album Art Card
    let (art_rect, _) = ui.allocate_exact_size(vec2(art_size, art_size), Sense::hover());
    let rounding = Rounding::same(12.0);
    let shadow_rect = art_rect.translate(vec2(0.0, 10.0));
    ui.painter().rect_filled(
        shadow_rect,
        rounding,
        Color32::from_rgba_unmultiplied(0, 0, 0, 115),
    );

    let mut painted_texture = false;
    if let Some(track) = current_track {
        if let Some(texture) = art_manager.get_or_load(ui.ctx(), &track.path) {
            let img = egui::Image::new(egui::load::SizedTexture::new(texture.id(), art_rect.size()))
                .rounding(rounding);
            img.paint_at(ui, art_rect);
            painted_texture = true;
        }
    }

    if !painted_texture {
        ui.painter().rect_filled(
            art_rect,
            rounding,
            Color32::from_rgba_unmultiplied(20, 24, 32, 220),
        );
        let disc_rect = Rect::from_center_size(art_rect.center(), vec2(56.0, 56.0));
        icons::paint_icon(ui.painter(), Icon::Disc, disc_rect, pal.fs_accent);
    }

    ui.painter().rect_stroke(
        art_rect,
        rounding,
        Stroke::new(1.0_f32, Color32::from_white_alpha(40)),
    );

    ui.add_space(20.0);

    // Track Title & Subtitle
    let title_str = current_track.map(|t| t.display_title()).unwrap_or("No Track Playing");
    let title_resp = ui.add(
        egui::Label::new(
            RichText::new(title_str)
                .size(25.0)
                .strong()
                .color(pal.text_primary),
        )
        .truncate(),
    );
    if title_resp.hovered() {
        title_resp.on_hover_text(title_str);
    }

    ui.add_space(4.0);

    if let Some(track) = current_track {
        let artist_str = track.display_artist();
        let album_str = track.display_album();
        let artist_album = if album_str == "Unknown Album" || album_str.is_empty() {
            artist_str.to_string()
        } else {
            format!("{} - {}", artist_str, album_str)
        };

        let sub_resp = ui.add(
            egui::Label::new(
                RichText::new(&artist_album)
                    .size(14.5)
                    .color(pal.text_secondary),
            )
            .truncate(),
        );
        if sub_resp.hovered() {
            sub_resp.on_hover_text(&artist_album);
        }

        ui.add_space(8.0);
        render_quality_badge(ui, track, pal);
    } else {
        ui.label(
            RichText::new("Select a track to start playback")
                .size(14.0)
                .color(pal.text_muted),
        );
    }

    let bar_width = (left_w - 20.0).clamp(260.0, 420.0);

    // Interactive Seek Timeline
    if fs_cfg.enable_progress_bar {
        ui.add_space(16.0);
        let pos_secs = player.engine.position().as_secs_f64();
        let dur_secs = current_track.map(|t| t.duration_secs).unwrap_or(0.0);

        render_seek_bar(ui, player, pal, fs_theme, bar_width, pos_secs, dur_secs);

        ui.allocate_ui_with_layout(
            vec2(bar_width, 18.0),
            Layout::left_to_right(egui::Align::Center),
            |row_ui| {
                row_ui.label(
                    RichText::new(format_time_secs(pos_secs))
                        .monospace()
                        .size(11.5)
                        .color(pal.text_secondary),
                );
                row_ui.with_layout(Layout::right_to_left(egui::Align::Center), |r_ui| {
                    r_ui.label(
                        RichText::new(format_time_secs(dur_secs))
                            .monospace()
                            .size(11.5)
                            .color(pal.text_muted),
                    );
                });
            },
        );
    }

    // Playback Transport Controls
    if fs_cfg.enable_controller {
        ui.add_space(14.0);
        render_playback_controls(ui, player, pal, bar_width);
    }

    // Volume Slider
    let column_hovered = ui.input(|i| {
        i.pointer
            .hover_pos()
            .is_some_and(|p| rect.contains(p))
    });
    let show_volume = match fs_cfg.volume_controller {
        FullscreenVolumeMode::Off => false,
        FullscreenVolumeMode::Always => true,
        FullscreenVolumeMode::Hover => column_hovered,
    };
    if show_volume {
        ui.add_space(12.0);
        render_volume_control(ui, player, pal, bar_width);
    }
}

fn render_quality_badge(ui: &mut Ui, track: &Track, pal: &FullscreenPalette) {
    let is_hires = track.is_hires();
    let is_lossless = track.is_lossless();

    if !is_hires && !is_lossless && track.bitrate_kbps == 0 {
        return;
    }

    let badge_text = track.quality_badge_text();
    let display_str = if is_hires || is_lossless {
        let detail = track.bit_depth_sample_rate_str();
        if detail.is_empty() {
            badge_text.to_string()
        } else if track.bitrate_kbps > 0 {
            format!("{} kbps {}", track.bitrate_kbps, badge_text)
        } else {
            format!("{} | {}", badge_text, detail)
        }
    } else {
        format!("{} kbps", track.bitrate_kbps)
    };

    let font_id = FontId::proportional(11.0);
    let text_w = ui
        .painter()
        .layout_no_wrap(display_str.clone(), font_id.clone(), pal.text_secondary)
        .size()
        .x;
    let badge_w = text_w + 18.0;

    let (rect, _) = ui.allocate_exact_size(vec2(badge_w, 22.0), Sense::hover());
    paint_liquid_glass_pill(ui.painter(), rect, Rounding::same(11.0), false, None, 1.0);

    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, display_str, font_id, pal.text_secondary);
}

fn render_seek_bar(
    ui: &mut Ui,
    player: &mut PlayerController,
    pal: &FullscreenPalette,
    fs_theme: &Theme,
    bar_width: f32,
    pos: f64,
    dur: f64,
) {
    let desired_size = vec2(bar_width, 22.0);
    let (rect, resp) = ui.allocate_exact_size(desired_size, Sense::click_and_drag());

    let is_active = resp.hovered() || resp.dragged();
    let track_h = if is_active { 6.0 } else { 4.0 };
    let track_rect = Rect::from_center_size(rect.center(), vec2(bar_width, track_h));
    let progress = if dur > 0.0 {
        (pos / dur).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    if is_active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if (resp.clicked() || resp.dragged()) && dur > 0.0 {
        if let Some(mouse_pos) = resp.interact_pointer_pos() {
            let ratio = ((mouse_pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0);
            let target_secs = ratio as f64 * dur;
            player.engine.seek(Duration::from_secs_f64(target_secs));
        }
    }

    ui.painter()
        .rect_filled(track_rect, Rounding::same(track_h / 2.0), pal.rail_bg);

    let fill_w = track_rect.width() * progress;
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(track_rect.min, vec2(fill_w, track_h));
        ui.painter()
            .rect_filled(fill_rect, Rounding::same(track_h / 2.0), pal.fs_accent);
    }

    let thumb_x = track_rect.min.x + fill_w;
    let thumb_center = pos2(thumb_x, track_rect.center().y);
    let thumb_r = if resp.dragged() {
        6.5
    } else if resp.hovered() {
        5.5
    } else {
        4.5
    };
    ui.painter().circle_filled(thumb_center, thumb_r, Color32::WHITE);
    ui.painter().circle_stroke(
        thumb_center,
        thumb_r,
        Stroke::new(1.5_f32, fs_theme.border_accent),
    );
}

fn render_playback_controls(
    ui: &mut Ui,
    player: &mut PlayerController,
    pal: &FullscreenPalette,
    bar_width: f32,
) {
    let play_btn_size = 52.0_f32;
    let (row_rect, _) = ui.allocate_exact_size(vec2(bar_width, play_btn_size), Sense::hover());

    let center_x = row_rect.center().x;
    let center_y = row_rect.center().y;
    let spacing_factor = (bar_width / 360.0).clamp(0.85, 1.15);
    let dx_inner = 58.0 * spacing_factor;
    let dx_outer = 114.0 * spacing_factor;

    // Shuffle
    let shuffle_rect = Rect::from_center_size(pos2(center_x - dx_outer, center_y), vec2(28.0, 28.0));
    let shuffle_resp = ui.interact(shuffle_rect, ui.id().with("fs_shuffle"), Sense::click());
    if shuffle_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(shuffle_rect, Rounding::same(6.0), Color32::from_white_alpha(20));
    }
    let shuffle_color = if player.shuffle {
        pal.fs_accent
    } else {
        pal.text_muted
    };
    icons::paint_icon(ui.painter(), Icon::Shuffle, shuffle_rect.shrink(4.0), shuffle_color);
    if shuffle_resp.clicked() {
        player.toggle_shuffle();
    }

    // Previous Track
    let prev_rect = Rect::from_center_size(pos2(center_x - dx_inner, center_y), vec2(32.0, 32.0));
    let prev_resp = ui.interact(prev_rect, ui.id().with("fs_prev"), Sense::click());
    if prev_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(prev_rect, Rounding::same(6.0), Color32::from_white_alpha(20));
    }
    icons::paint_icon(ui.painter(), Icon::SkipBack, prev_rect.shrink(4.0), Color32::WHITE);
    if prev_resp.clicked() {
        player.prev();
    }

    // Play / Pause (Adaptive ring + soft tinted glass core)
    let is_playing = player.engine.is_playing();
    let play_rect = Rect::from_center_size(pos2(center_x, center_y), vec2(play_btn_size, play_btn_size));
    let play_resp = ui.interact(play_rect, ui.id().with("fs_play"), Sense::click());
    if play_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let [ar, ag, ab, _] = pal.fs_accent.to_array();
    let hovered_play = play_resp.hovered() || play_resp.is_pointer_button_down_on();
    ui.painter().circle_filled(
        play_rect.center(),
        28.0,
        Color32::from_rgba_unmultiplied(ar, ag, ab, if hovered_play { 42 } else { 26 }),
    );
    ui.painter().circle_filled(
        play_rect.center(),
        24.0,
        Color32::from_rgba_unmultiplied(12, 16, 22, 130),
    );
    let inner_fill = Color32::from_rgba_unmultiplied(ar, ag, ab, if hovered_play { 87 } else { 61 });
    let rim_col = Color32::from_rgba_unmultiplied(
        ((ar as f32 * 0.65) + 255.0 * 0.35).round() as u8,
        ((ag as f32 * 0.65) + 255.0 * 0.35).round() as u8,
        ((ab as f32 * 0.65) + 255.0 * 0.35).round() as u8,
        148,
    );
    ui.painter().circle_filled(play_rect.center(), 24.0, inner_fill);
    ui.painter().circle_stroke(
        play_rect.center(),
        24.0,
        Stroke::new(1.5_f32, rim_col),
    );

    let play_icon = if is_playing { Icon::Pause } else { Icon::Play };
    icons::paint_icon(
        ui.painter(),
        play_icon,
        Rect::from_center_size(play_rect.center(), vec2(20.0, 20.0)),
        Color32::WHITE,
    );

    if play_resp.clicked() {
        if player.engine.current_path().is_some() || player.current_track().is_some() {
            player.engine.toggle_play_pause();
        } else if !player.queue.is_empty() {
            player.play_index(0);
        }
    }

    // Next Track
    let next_rect = Rect::from_center_size(pos2(center_x + dx_inner, center_y), vec2(32.0, 32.0));
    let next_resp = ui.interact(next_rect, ui.id().with("fs_next"), Sense::click());
    if next_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(next_rect, Rounding::same(6.0), Color32::from_white_alpha(20));
    }
    icons::paint_icon(ui.painter(), Icon::SkipForward, next_rect.shrink(4.0), Color32::WHITE);
    if next_resp.clicked() {
        player.next();
    }

    // Repeat
    let repeat_rect = Rect::from_center_size(pos2(center_x + dx_outer, center_y), vec2(28.0, 28.0));
    let repeat_resp = ui.interact(repeat_rect, ui.id().with("fs_repeat"), Sense::click());
    if repeat_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(repeat_rect, Rounding::same(6.0), Color32::from_white_alpha(20));
    }
    let (repeat_icon, repeat_color) = match player.repeat {
        RepeatMode::Off => (Icon::Repeat, pal.text_muted),
        RepeatMode::All => (Icon::Repeat, pal.fs_accent),
        RepeatMode::One => (Icon::RepeatOne, pal.fs_accent),
    };
    icons::paint_icon(ui.painter(), repeat_icon, repeat_rect.shrink(4.0), repeat_color);
    if repeat_resp.clicked() {
        player.cycle_repeat();
    }
}

fn render_volume_control(
    ui: &mut Ui,
    player: &mut PlayerController,
    pal: &FullscreenPalette,
    bar_width: f32,
) {
    let vol = player.engine.volume();
    let is_muted = player.engine.is_muted();
    let eff_vol = if is_muted { 0.0 } else { vol };

    let row_height = 24.0_f32;
    let (row_rect, _) = ui.allocate_exact_size(vec2(bar_width, row_height), Sense::hover());
    let center_x = row_rect.center().x;
    let center_y = row_rect.center().y;

    let icon_w = 24.0_f32;
    let slider_w = (bar_width * 0.42).clamp(100.0, 160.0);
    let label_w = 38.0_f32;
    let gap = 10.0_f32;
    let total_w = icon_w + gap + slider_w + gap + label_w;
    let start_x = center_x - total_w * 0.5;

    let vol_icon = if is_muted || eff_vol <= 0.001 {
        Icon::VolumeMute
    } else if eff_vol < 0.33 {
        Icon::VolumeLow
    } else if eff_vol < 0.66 {
        Icon::VolumeMed
    } else {
        Icon::VolumeHigh
    };

    let icon_rect = Rect::from_min_size(pos2(start_x, center_y - icon_w * 0.5), vec2(icon_w, icon_w));
    let icon_resp = ui.interact(icon_rect, ui.id().with("fs_vol_icon"), Sense::click());
    if icon_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(icon_rect, Rounding::same(4.0), Color32::from_white_alpha(18));
    }
    let icon_col = if is_muted { pal.text_muted } else { pal.text_secondary };
    icons::paint_icon(ui.painter(), vol_icon, icon_rect.shrink(3.0), icon_col);
    if icon_resp.clicked() {
        player.engine.toggle_mute();
    }

    let bar_min_x = start_x + icon_w + gap;
    let vbar_rect = Rect::from_min_size(pos2(bar_min_x, center_y - 10.0), vec2(slider_w, 20.0));
    let vbar_resp = ui.interact(vbar_rect, ui.id().with("fs_vol_bar"), Sense::click_and_drag());
    if vbar_resp.hovered() || vbar_resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let track_h = if vbar_resp.hovered() || vbar_resp.dragged() { 5.0 } else { 3.5 };
    let track_rect = Rect::from_center_size(vbar_rect.center(), vec2(slider_w, track_h));

    if vbar_resp.clicked() || vbar_resp.dragged() {
        if let Some(mouse_pos) = vbar_resp.interact_pointer_pos() {
            let ratio = ((mouse_pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0);
            if is_muted && ratio > 0.0 {
                player.engine.set_muted(false);
            }
            player.engine.set_volume(ratio);
        }
    }

    ui.painter()
        .rect_filled(track_rect, Rounding::same(track_h / 2.0), pal.rail_bg);

    let fill_w = track_rect.width() * eff_vol.clamp(0.0, 1.0);
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(track_rect.min, vec2(fill_w, track_h));
        let fill_col = if is_muted { pal.text_muted } else { pal.fs_accent };
        ui.painter()
            .rect_filled(fill_rect, Rounding::same(track_h / 2.0), fill_col);
    }

    if vbar_resp.hovered() || vbar_resp.dragged() {
        let thumb_x = track_rect.min.x + fill_w;
        let thumb_center = pos2(thumb_x, track_rect.center().y);
        ui.painter().circle_filled(thumb_center, 5.0, Color32::WHITE);
    }

    let label_min_x = bar_min_x + slider_w + gap;
    let label_rect = Rect::from_min_size(pos2(label_min_x, center_y - 10.0), vec2(label_w, 20.0));
    let pct_text = format!("{}%", (eff_vol * 100.0).round() as u32);
    ui.painter().text(
        label_rect.left_center(),
        Align2::LEFT_CENTER,
        pct_text,
        FontId::monospace(11.5),
        pal.text_muted,
    );
}

fn render_lyrics_timing_controls_in_config(
    ui: &mut Ui,
    player: &mut PlayerController,
    pal: &FullscreenPalette,
) {
    let synced_src = player
        .synced_lyrics
        .as_ref()
        .filter(|s| !s.is_empty() && s.is_synced)
        .map(|s| format!("{} (Sync)", s.source.label()))
        .or_else(|| {
            player
                .lyrics
                .as_ref()
                .filter(|l| l.is_synced && !l.lines.is_empty())
                .map(|l| format!("{} (Sync)", l.source))
        })
        .or_else(|| {
            player
                .lyrics
                .as_ref()
                .filter(|l| !l.lines.is_empty())
                .map(|l| l.source.clone())
        });

    let src_label = synced_src.as_deref().unwrap_or("No lyrics");
    ui.horizontal(|ui| {
        ui.label(RichText::new("Source").size(11.5).color(pal.text_muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(src_label).size(11.5).color(pal.text_secondary));
        });
    });

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        for (label, delta_ms) in [("-0.5s", -500_i64), ("-0.1s", -100)] {
            if liquid_nudge_pill(ui, label, false, pal).clicked() {
                player.adjust_lyrics_offset_ms(delta_ms);
            }
        }

        let offset_secs = player.lyrics_offset_ms as f32 / 1000.0;
        let readout = format!("{:+.2}s", offset_secs);
        if liquid_nudge_pill(ui, &readout, player.lyrics_offset_ms != 0, pal)
            .on_hover_text("Click to reset track sync offset to +0.00s")
            .clicked()
        {
            player.set_lyrics_offset_ms(0);
        }

        for (label, delta_ms) in [("+0.1s", 100_i64), ("+0.5s", 500)] {
            if liquid_nudge_pill(ui, label, false, pal).clicked() {
                player.adjust_lyrics_offset_ms(delta_ms);
            }
        }
    });
}

fn liquid_nudge_pill(
    ui: &mut Ui,
    label: &str,
    active: bool,
    pal: &FullscreenPalette,
) -> egui::Response {
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::monospace(10.0), Color32::WHITE)
        .size()
        .x;
    let size = vec2((text_w + 10.0).max(40.0), 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered() || resp.is_pointer_button_down_on();

    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    paint_liquid_glass_pill(
        ui.painter(),
        rect,
        Rounding::same(6.0),
        hovered,
        if active { Some(pal.fs_accent) } else { None },
        1.0,
    );
    let fg = if active || hovered {
        pal.fs_accent
    } else {
        pal.text_secondary
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(10.0),
        fg,
    );
    resp
}

fn render_right_lyrics_column(
    ui: &mut Ui,
    player: &mut PlayerController,
    fs_theme: &Theme,
    pal: &FullscreenPalette,
    panel_rect: Rect,
    show_romaji: bool,
    lyrics_align: FullscreenLyricsAlign,
) {
    let pos_ms = (player.engine.position().as_secs_f64() * 1000.0).max(0.0) as u64;
    let is_playing = player.engine.is_playing() || player.is_stream_active();
    let cfg = LyricsViewConfig {
        font_size: 24.5,
        line_spacing: 18.0,
        autoscroll: player.synced_autoscroll,
        word_sync_estimate: player.word_sync_estimate,
        show_romaji,
        alignment: match lyrics_align {
            FullscreenLyricsAlign::Left => Align::LEFT,
            FullscreenLyricsAlign::Center => Align::Center,
        },
        show_active_bar: true,
        show_offset_controls: false,
        global_offset_ms: player.global_lyrics_offset_ms,
        track_offset_ms: player.lyrics_offset_ms,
        max_width: None,
        auto_hide_offset_controls: true,
    };

    let is_plain_only = player
        .lyrics
        .as_ref()
        .is_some_and(|l| !l.is_synced && !l.lines.is_empty() && !l.source.contains("Instrumental"));
    if is_plain_only {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Plain lyrics")
                    .size(12.0)
                    .color(pal.text_muted),
            );
            ui.add_space(8.0);
            let pill_size = vec2(114.0, 26.0);
            let (btn_rect, btn_resp) = ui.allocate_exact_size(pill_size, Sense::click());
            let hov = btn_resp.hovered();
            if hov {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            paint_liquid_glass_pill(
                ui.painter(),
                btn_rect,
                Rounding::same(13.0),
                hov,
                Some(pal.fs_accent),
                1.0,
            );
            let fg = if hov { Color32::WHITE } else { pal.text_primary };
            icons::paint_icon(
                ui.painter(),
                Icon::Search,
                Rect::from_center_size(pos2(btn_rect.min.x + 15.0, btn_rect.center().y), vec2(12.0, 12.0)),
                fg,
            );
            ui.painter().text(
                pos2(btn_rect.min.x + 26.0, btn_rect.center().y),
                Align2::LEFT_CENTER,
                "Match Synced",
                FontId::proportional(11.5),
                fg,
            );
            if btn_resp.clicked() {
                crate::ui::lyrics_view::open_lyrics_picker(ui.ctx(), player);
            }
        });
        ui.add_space(8.0);
    }

    match render_player_lyrics(
        ui,
        "fullscreen_lyrics_scroll",
        player,
        pos_ms,
        is_playing,
        fs_theme,
        cfg,
    ) {
        Some(Ok(LyricsViewAction::SeekMs(ms))) => {
            player.engine.seek(Duration::from_millis(ms));
        }
        Some(Ok(LyricsViewAction::AdjustOffsetMs(delta))) => {
            player.adjust_lyrics_offset_ms(delta);
        }
        Some(Ok(LyricsViewAction::ResetOffset)) => {
            player.set_lyrics_offset_ms(0);
        }
        Some(Err(())) => {}
        None => {
            render_no_lyrics_card(ui, player, pal, panel_rect);
        }
    }
}

fn render_no_lyrics_card(
    ui: &mut Ui,
    player: &mut PlayerController,
    pal: &FullscreenPalette,
    panel_rect: Rect,
) {
    let is_loading = player.is_loading_lyrics;
    let center = panel_rect.center();
    let card_h = if is_loading { 160.0 } else { 196.0 };
    let card_rect = Rect::from_center_size(center, vec2(332.0, card_h));

    ui.painter().rect_filled(
        card_rect,
        Rounding::same(16.0),
        Color32::from_rgba_unmultiplied(16, 20, 26, 175),
    );
    ui.painter().rect_stroke(
        card_rect,
        Rounding::same(16.0),
        Stroke::new(1.0_f32, Color32::from_white_alpha(32)),
    );

    let icon_rect = Rect::from_center_size(pos2(center.x, card_rect.min.y + 42.0), vec2(32.0, 32.0));
    let (icon, title_text, sub_text) = if is_loading {
        (Icon::Refresh, "Searching Lyrics...", "Looking up synchronized lyrics online")
    } else {
        (Icon::Mic, "No Lyrics Available", "Match manually from LRCLIB candidates")
    };

    icons::paint_icon(ui.painter(), icon, icon_rect, pal.fs_accent);

    let mut open_picker = false;
    let mut trigger_retry = false;
    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(card_rect.min.x + 16.0, card_rect.min.y + 68.0), card_rect.max))
            .layout(Layout::top_down(egui::Align::Center)),
        |card_ui| {
            card_ui.label(RichText::new(title_text).size(16.0).strong().color(pal.text_primary));
            card_ui.add_space(4.0);
            card_ui.label(RichText::new(sub_text).size(12.5).color(pal.text_muted));

            if !is_loading {
                card_ui.add_space(16.0);
                card_ui.horizontal(|row_ui| {
                    let total_w = 128.0 + 8.0 + 72.0;
                    let lead = ((row_ui.available_width() - total_w) * 0.5).max(0.0);
                    row_ui.add_space(lead);

                    let (match_rect, match_resp) =
                        row_ui.allocate_exact_size(vec2(128.0, 32.0), Sense::click());
                    let m_hov = match_resp.hovered();
                    if m_hov {
                        row_ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    paint_liquid_glass_pill(
                        row_ui.painter(),
                        match_rect,
                        Rounding::same(16.0),
                        m_hov,
                        Some(pal.fs_accent),
                        1.0,
                    );
                    let m_fg = if m_hov { Color32::WHITE } else { pal.text_primary };
                    icons::paint_icon(
                        row_ui.painter(),
                        Icon::Search,
                        Rect::from_center_size(pos2(match_rect.min.x + 18.0, match_rect.center().y), vec2(13.0, 13.0)),
                        m_fg,
                    );
                    row_ui.painter().text(
                        pos2(match_rect.min.x + 32.0, match_rect.center().y),
                        Align2::LEFT_CENTER,
                        "Match Lyrics",
                        FontId::proportional(12.5),
                        m_fg,
                    );
                    if match_resp.clicked() {
                        open_picker = true;
                    }

                    row_ui.add_space(8.0);

                    let (retry_rect, retry_resp) =
                        row_ui.allocate_exact_size(vec2(72.0, 32.0), Sense::click());
                    let r_hov = retry_resp.hovered();
                    if r_hov {
                        row_ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    paint_liquid_glass_pill(
                        row_ui.painter(),
                        retry_rect,
                        Rounding::same(16.0),
                        r_hov,
                        None,
                        1.0,
                    );
                    row_ui.painter().text(
                        retry_rect.center(),
                        Align2::CENTER_CENTER,
                        "Retry",
                        FontId::proportional(12.0),
                        if r_hov { Color32::WHITE } else { pal.text_secondary },
                    );
                    if retry_resp.clicked() {
                        trigger_retry = true;
                    }
                });
            }
        },
    );

    if open_picker {
        crate::ui::lyrics_view::open_lyrics_picker(ui.ctx(), player);
    }
    if trigger_retry {
        let _ = player.refetch_lyrics_for_current();
    }
}

#[allow(clippy::too_many_arguments)]
fn render_floating_controls(
    ui: &mut Ui,
    pal: &FullscreenPalette,
    art_manager: &mut AlbumArtManager,
    full_rect: Rect,
    next_track: Option<&Track>,
    up_next_alpha: f32,
    up_next_slide_x: f32,
    show_romaji_btn: bool,
    show_romaji: &mut bool,
    show_match_btn: bool,
    has_synced_lyrics: bool,
    on_open_lyrics_picker: &mut bool,
    config_open: &mut bool,
    on_exit_fullscreen: &mut bool,
    top_controls_alpha: f32,
    top_controls_slide_offset: f32,
    top_controls_interactive: bool,
) -> Rect {
    let right_pad = 32.0;
    let top_pad = 22.0;
    let gap = 8.0;
    let pills_y = full_rect.min.y + top_pad + top_controls_slide_offset;

    let exit_size = vec2(174.0, 36.0);
    let anchor_exit_rect = Rect::from_min_size(
        pos2(full_rect.max.x - exit_size.x - right_pad, full_rect.min.y + top_pad),
        exit_size,
    );
    let cfg_size = vec2(90.0, 36.0);
    let anchor_cfg_rect = Rect::from_min_size(
        pos2(anchor_exit_rect.min.x - cfg_size.x - gap, full_rect.min.y + top_pad),
        cfg_size,
    );
    let romaji_size = vec2(80.0, 36.0);
    let match_size = vec2(92.0, 36.0);
    let mut pills_left_cursor = anchor_cfg_rect.min.x - gap;
    let anchor_romaji_rect = if show_romaji_btn {
        let r = Rect::from_min_size(
            pos2(pills_left_cursor - romaji_size.x, full_rect.min.y + top_pad),
            romaji_size,
        );
        pills_left_cursor = r.min.x - gap;
        Some(r)
    } else {
        None
    };
    let anchor_match_rect = if show_match_btn {
        let r = Rect::from_min_size(
            pos2(pills_left_cursor - match_size.x, full_rect.min.y + top_pad),
            match_size,
        );
        pills_left_cursor = r.min.x - 14.0;
        Some(r)
    } else {
        pills_left_cursor -= 6.0;
        None
    };

    if top_controls_interactive {
        let pill_alpha = top_controls_alpha.clamp(0.0, 1.0);

        // 1. Exit Fullscreen pill (Liquid Glass)
        let exit_rect = Rect::from_min_size(pos2(anchor_exit_rect.min.x, pills_y), exit_size);
        let exit_resp = ui.allocate_rect(exit_rect, Sense::click());
        let exit_hov = exit_resp.hovered();
        paint_liquid_glass_pill(
            ui.painter(),
            exit_rect,
            Rounding::same(18.0),
            exit_hov,
            None,
            pill_alpha,
        );
        let exit_col = scale_alpha(
            if exit_hov { Color32::WHITE } else { pal.text_secondary },
            pill_alpha,
        );
        icons::paint_icon(
            ui.painter(),
            Icon::Minimize,
            Rect::from_center_size(pos2(exit_rect.min.x + 21.0, exit_rect.center().y), vec2(15.0, 15.0)),
            exit_col,
        );
        ui.painter().text(
            pos2(exit_rect.min.x + 38.0, exit_rect.center().y),
            Align2::LEFT_CENTER,
            "Exit Fullscreen (Esc)",
            FontId::proportional(12.5),
            exit_col,
        );
        if exit_hov {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if exit_resp.clicked() {
            *on_exit_fullscreen = true;
        }

        // 2. Config Popover Toggle pill (Liquid Glass)
        let cfg_rect = Rect::from_min_size(pos2(anchor_cfg_rect.min.x, pills_y), cfg_size);
        let cfg_resp = ui.allocate_rect(cfg_rect, Sense::click());
        let cfg_hov = cfg_resp.hovered();
        paint_liquid_glass_pill(
            ui.painter(),
            cfg_rect,
            Rounding::same(18.0),
            cfg_hov,
            if *config_open { Some(pal.fs_accent) } else { None },
            pill_alpha,
        );
        let cfg_col = scale_alpha(
            if *config_open {
                pal.fs_accent
            } else if cfg_hov {
                Color32::WHITE
            } else {
                pal.text_secondary
            },
            pill_alpha,
        );
        icons::paint_icon(
            ui.painter(),
            Icon::Sliders,
            Rect::from_center_size(pos2(cfg_rect.min.x + 19.0, cfg_rect.center().y), vec2(14.0, 14.0)),
            cfg_col,
        );
        ui.painter().text(
            pos2(cfg_rect.min.x + 33.0, cfg_rect.center().y),
            Align2::LEFT_CENTER,
            "Config",
            FontId::proportional(12.5),
            cfg_col,
        );
        if cfg_hov {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if cfg_resp.clicked() {
            *config_open = !*config_open;
        }

        // 3. Optional Romaji Toggle Pill (Liquid Glass)
        if let Some(anchor_romaji) = anchor_romaji_rect {
            let romaji_rect = Rect::from_min_size(pos2(anchor_romaji.min.x, pills_y), romaji_size);
            let resp = ui.allocate_rect(romaji_rect, Sense::click());
            let hovered = resp.hovered();
            paint_liquid_glass_pill(
                ui.painter(),
                romaji_rect,
                Rounding::same(18.0),
                hovered,
                if *show_romaji { Some(pal.fs_accent) } else { None },
                pill_alpha,
            );
            let text_col = scale_alpha(
                if *show_romaji || hovered {
                    Color32::WHITE
                } else {
                    pal.text_secondary
                },
                pill_alpha,
            );
            ui.painter().text(
                romaji_rect.center(),
                Align2::CENTER_CENTER,
                "Romaji",
                FontId::proportional(12.5),
                text_col,
            );
            if hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                *show_romaji = !*show_romaji;
            }
        }

        // 3b. Match / Switch Lyrics Pill (Liquid Glass)
        if let Some(anchor_match) = anchor_match_rect {
            let match_rect = Rect::from_min_size(pos2(anchor_match.min.x, pills_y), match_size);
            let resp = ui.allocate_rect(match_rect, Sense::click());
            let hovered = resp.hovered();
            paint_liquid_glass_pill(
                ui.painter(),
                match_rect,
                Rounding::same(18.0),
                hovered,
                if !has_synced_lyrics { Some(pal.fs_accent) } else { None },
                pill_alpha,
            );
            let col = scale_alpha(
                if hovered || !has_synced_lyrics {
                    Color32::WHITE
                } else {
                    pal.text_secondary
                },
                pill_alpha,
            );
            icons::paint_icon(
                ui.painter(),
                Icon::Search,
                Rect::from_center_size(
                    pos2(match_rect.min.x + 19.0, match_rect.center().y),
                    vec2(13.5, 13.5),
                ),
                col,
            );
            let label = if has_synced_lyrics { "Switch" } else { "Match" };
            ui.painter().text(
                pos2(match_rect.min.x + 33.0, match_rect.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(12.5),
                col,
            );
            if hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                *on_open_lyrics_picker = true;
            }
        }
    }

    let right_edge = full_rect.max.x - right_pad;
    let pills_reserved_w = (right_edge - pills_left_cursor).max(0.0);
    let up_next_right_x = right_edge - pills_reserved_w * top_controls_alpha.clamp(0.0, 1.0);

    // 4. End-of-Track Up Next Liquid Glass Card (with ~320ms fade + 16px slide-in, independent of corner hover)
    if let Some(next) = next_track {
        let line = format!("{} - {}", next.display_title(), next.display_artist());
        let truncated = truncate_preview_text(&line, 30);
        let line_w = ui
            .painter()
            .layout_no_wrap(truncated.clone(), FontId::proportional(12.0), Color32::WHITE)
            .size()
            .x;
        let thumb_size = 36.0_f32;
        let card_w = (thumb_size + line_w.max(60.0) + 34.0).clamp(160.0, 310.0);
        let card_h = 48.0_f32;
        let max_avail = up_next_right_x - (full_rect.min.x + 24.0);
        if max_avail >= card_w {
            let card_rect = Rect::from_min_size(
                pos2(up_next_right_x - card_w + up_next_slide_x, full_rect.min.y + top_pad - 6.0),
                vec2(card_w, card_h),
            );
            paint_liquid_glass_pill(
                ui.painter(),
                card_rect,
                Rounding::same(12.0),
                false,
                None,
                up_next_alpha,
            );

            let thumb_rect = Rect::from_min_size(
                pos2(card_rect.max.x - thumb_size - 7.0, card_rect.min.y + 6.0),
                vec2(thumb_size, thumb_size),
            );
            let text_right_x = thumb_rect.min.x - 10.0;

            ui.painter().text(
                pos2(text_right_x, thumb_rect.min.y + 9.0),
                Align2::RIGHT_CENTER,
                "Up next",
                FontId::proportional(10.5),
                scale_alpha(pal.text_muted, up_next_alpha),
            );
            ui.painter().text(
                pos2(text_right_x, thumb_rect.min.y + 25.0),
                Align2::RIGHT_CENTER,
                truncated,
                FontId::proportional(12.0),
                scale_alpha(pal.text_secondary, up_next_alpha),
            );

            let rounding = Rounding::same(6.0);
            if let Some(tex) = art_manager.get_or_load(ui.ctx(), &next.path) {
                let tint = scale_alpha(Color32::WHITE, up_next_alpha);
                egui::Image::new(egui::load::SizedTexture::new(tex.id(), thumb_rect.size()))
                    .rounding(rounding)
                    .tint(tint)
                    .paint_at(ui, thumb_rect);
            } else {
                ui.painter().rect_filled(
                    thumb_rect,
                    rounding,
                    scale_alpha(Color32::from_rgba_unmultiplied(24, 28, 36, 220), up_next_alpha),
                );
                icons::paint_icon(
                    ui.painter(),
                    Icon::Disc,
                    thumb_rect.shrink(8.0),
                    scale_alpha(pal.fs_accent, up_next_alpha),
                );
            }
            ui.painter().rect_stroke(
                thumb_rect,
                rounding,
                Stroke::new(1.0_f32, scale_alpha(Color32::from_white_alpha(45), up_next_alpha)),
            );
        }
    }

    anchor_cfg_rect
}

fn truncate_preview_text(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

fn render_config_popover(
    ctx: &Context,
    full_rect: Rect,
    anchor_rect: Rect,
    player: &mut PlayerController,
    fs_cfg: &mut FullscreenConfig,
    pal: &FullscreenPalette,
    config_open: &mut bool,
) {
    let pop_w = 294.0_f32;
    let pop_x = (anchor_rect.max.x - pop_w)
        .max(full_rect.min.x + 16.0)
        .min(full_rect.max.x - pop_w - 24.0);
    let pop_y = anchor_rect.max.y + 10.0;

    egui::Area::new(Id::new("eclipse_fullscreen_config_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(pop_x, pop_y))
        .show(ctx, |ui| {
            apply_dark_frosted_visuals(ui, pal);

            let frame_resp = Frame::none()
                .fill(Color32::from_rgba_unmultiplied(14, 18, 24, 189))
                .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(46)))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::same(16.0))
                .show(ui, |ui| {
                    ui.set_width(pop_w - 32.0);
                    ui.spacing_mut().item_spacing = vec2(8.0, 7.0);

                    // Header
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Config").size(15.0).strong().color(Color32::WHITE));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (c_rect, c_resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            if c_resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                ui.painter().rect_filled(
                                    c_rect,
                                    Rounding::same(6.0),
                                    Color32::from_white_alpha(24),
                                );
                            }
                            icons::paint_icon(
                                ui.painter(),
                                Icon::Close,
                                c_rect.shrink(4.0),
                                pal.text_secondary,
                            );
                            if c_resp.clicked() {
                                *config_open = false;
                            }
                        });
                    });

                    ui.add_space(4.0);
                    ui.label(RichText::new("UI").size(12.5).strong().color(Color32::WHITE));

                    config_combo_row(
                        ui,
                        "fs_cfg_bg",
                        "Background",
                        fs_cfg.background.label(),
                        None,
                        pal,
                        |ui| {
                            for opt in FullscreenBackground::ALL {
                                if ui
                                    .selectable_label(fs_cfg.background == opt, opt.label())
                                    .clicked()
                                {
                                    fs_cfg.background = opt;
                                }
                            }
                        },
                    );

                    config_combo_row(
                        ui,
                        "fs_cfg_blur",
                        "Blur",
                        fs_cfg.blur_intensity.label(),
                        None,
                        pal,
                        |ui| {
                            for opt in FullscreenBlurIntensity::ALL {
                                if ui
                                    .selectable_label(fs_cfg.blur_intensity == opt, opt.label())
                                    .clicked()
                                {
                                    fs_cfg.blur_intensity = opt;
                                }
                            }
                        },
                    );

                    config_combo_row(
                        ui,
                        "fs_cfg_accent",
                        "Accent Color",
                        fs_cfg.accent_mode.label(),
                        Some(pal.fs_accent),
                        pal,
                        |ui| {
                            for opt in FullscreenAccentMode::ALL {
                                if ui
                                    .selectable_label(fs_cfg.accent_mode == opt, opt.label())
                                    .clicked()
                                {
                                    fs_cfg.accent_mode = opt;
                                }
                            }
                        },
                    );

                    config_combo_row(
                        ui,
                        "fs_cfg_clock",
                        "Clock",
                        fs_cfg.clock_position.label(),
                        None,
                        pal,
                        |ui| {
                            for opt in FullscreenClockPosition::ALL {
                                if ui
                                    .selectable_label(fs_cfg.clock_position == opt, opt.label())
                                    .clicked()
                                {
                                    fs_cfg.clock_position = opt;
                                }
                            }
                        },
                    );

                    frosted_checkbox(ui, &mut fs_cfg.show_lyrics, "Show lyrics", pal);
                    frosted_checkbox(ui, &mut fs_cfg.show_next_song, "Show next song", pal);
                    frosted_checkbox(ui, &mut fs_cfg.fade_animation, "Fade animation", pal);
                    frosted_checkbox(
                        ui,
                        &mut fs_cfg.auto_hide_top_controls,
                        "Auto-hide top buttons",
                        pal,
                    );

                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Music viewer")
                            .size(12.5)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    config_combo_row(
                        ui,
                        "fs_cfg_align",
                        "Lyrics align",
                        fs_cfg.lyrics_align.label(),
                        None,
                        pal,
                        |ui| {
                            for opt in FullscreenLyricsAlign::ALL {
                                if ui
                                    .selectable_label(fs_cfg.lyrics_align == opt, opt.label())
                                    .clicked()
                                {
                                    fs_cfg.lyrics_align = opt;
                                }
                            }
                        },
                    );
                    render_lyrics_timing_controls_in_config(ui, player, pal);

                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Controllers")
                            .size(12.5)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    frosted_checkbox(
                        ui,
                        &mut fs_cfg.enable_progress_bar,
                        "Enable progress bar",
                        pal,
                    );
                    frosted_checkbox(ui, &mut fs_cfg.enable_controller, "Enable controller", pal);
                    config_combo_row(
                        ui,
                        "fs_cfg_volume",
                        "Volume slider",
                        fs_cfg.volume_controller.label(),
                        None,
                        pal,
                        |ui| {
                            for opt in FullscreenVolumeMode::ALL {
                                if ui
                                    .selectable_label(fs_cfg.volume_controller == opt, opt.label())
                                    .clicked()
                                {
                                    fs_cfg.volume_controller = opt;
                                }
                            }
                        },
                    );
                });

            // Top specular rim inside the Config glass drawer
            let r = frame_resp.response.rect;
            ui.painter().line_segment(
                [pos2(r.min.x + 14.0, r.min.y + 1.0), pos2(r.max.x - 14.0, r.min.y + 1.0)],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 41)),
            );
        });
}

fn apply_dark_frosted_visuals(ui: &mut Ui, pal: &FullscreenPalette) {
    let v = ui.style_mut();
    v.visuals.window_fill = Color32::from_rgb(18, 22, 29);
    v.visuals.window_stroke = Stroke::new(1.0_f32, Color32::from_white_alpha(34));
    v.visuals.panel_fill = Color32::from_rgb(18, 22, 29);
    v.visuals.extreme_bg_color = Color32::from_rgb(14, 18, 24);
    v.visuals.selection.bg_fill = pal.fs_accent_fill_soft;
    v.visuals.selection.stroke = Stroke::new(1.0_f32, pal.fs_accent_border);
    v.visuals.widgets.inactive.bg_fill = Color32::from_rgba_unmultiplied(28, 34, 44, 210);
    v.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgba_unmultiplied(28, 34, 44, 210);
    v.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_white_alpha(28));
    v.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.visuals.widgets.hovered.bg_fill = Color32::from_rgba_unmultiplied(38, 46, 58, 230);
    v.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgba_unmultiplied(38, 46, 58, 230);
    v.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.fs_accent_border);
    v.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.visuals.widgets.active.bg_fill = pal.fs_accent_fill_soft;
    v.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.fs_accent);
    v.visuals.widgets.open.bg_fill = Color32::from_rgba_unmultiplied(34, 42, 54, 235);
    v.visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, pal.fs_accent_border);
}

fn config_combo_row(
    ui: &mut Ui,
    id_salt: &str,
    label: &str,
    selected_text: &str,
    swatch: Option<Color32>,
    pal: &FullscreenPalette,
    add_contents: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.0).color(pal.text_secondary));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            egui::ComboBox::from_id_salt(id_salt)
                .width(136.0)
                .selected_text(RichText::new(selected_text).size(11.5).color(Color32::WHITE))
                .show_ui(ui, |ui| {
                    apply_dark_frosted_visuals(ui, pal);
                    add_contents(ui);
                });
            if let Some(color) = swatch {
                let (sw_rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter()
                    .rect_filled(sw_rect, Rounding::same(3.0), color);
                ui.painter().rect_stroke(
                    sw_rect,
                    Rounding::same(3.0),
                    Stroke::new(1.0_f32, Color32::from_white_alpha(60)),
                );
            }
        });
    });
}

fn frosted_checkbox(
    ui: &mut Ui,
    checked: &mut bool,
    label: &str,
    pal: &FullscreenPalette,
) {
    ui.horizontal(|ui| {
        let (box_rect, box_resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
        let bg = if *checked {
            pal.fs_accent
        } else {
            Color32::from_rgba_unmultiplied(28, 34, 44, 210)
        };
        let border = if *checked || box_resp.hovered() {
            pal.fs_accent_border
        } else {
            Color32::from_white_alpha(48)
        };
        ui.painter().rect_filled(box_rect, Rounding::same(4.0), bg);
        ui.painter()
            .rect_stroke(box_rect, Rounding::same(4.0), Stroke::new(1.0_f32, border));
        if *checked {
            icons::paint_icon(
                ui.painter(),
                Icon::Check,
                box_rect.shrink(3.0),
                contrast_text_for(pal.fs_accent),
            );
        }
        let lbl_resp = ui.add(
            egui::Label::new(RichText::new(label).size(12.0).color(pal.text_secondary))
                .sense(Sense::click()),
        );
        if box_resp.hovered() || lbl_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if box_resp.clicked() || lbl_resp.clicked() {
            *checked = !*checked;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::lyrics::{LyricLine, Lyrics};

    #[test]
    fn test_track_key_formatting() {
        let track = Track {
            artist: "Aphex Twin".to_string(),
            title: "Xtal".to_string(),
            ..Default::default()
        };
        let key = format!("{}_{}", track.artist, track.title);
        assert_eq!(key, "Aphex Twin_Xtal");
    }

    #[test]
    fn test_synced_lyrics_indexing() {
        let lines = vec![
            LyricLine { timestamp_ms: 0, text: "Line 0".to_string() },
            LyricLine { timestamp_ms: 2000, text: "Line 1".to_string() },
            LyricLine { timestamp_ms: 5000, text: "Line 2".to_string() },
        ];
        let lyrics = Lyrics {
            lines,
            is_synced: true,
            source: "test".to_string(),
        };

        assert_eq!(lyrics.current_index(1000), Some(0));
        assert_eq!(lyrics.current_index(3000), Some(1));
        assert_eq!(lyrics.current_index(6000), Some(2));
    }

    #[test]
    fn test_exit_fullscreen_flag_trigger() {
        let mut exit_flag = false;
        let on_exit = &mut exit_flag;
        *on_exit = true;
        assert!(exit_flag);
    }

    #[test]
    fn test_render_cinematic_fullscreen_smoke() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let theme = Theme::from_name("Nebula", None);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                let mut on_exit = false;

                render_cinematic_fullscreen(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut on_exit,
                );

                assert!(!on_exit);
            });
        });
    }

    #[test]
    fn test_render_fullscreen_with_playing_track_and_lyrics() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                player.queue.push(Track {
                    title: "Midnight City".to_string(),
                    artist: "M83".to_string(),
                    album: "Hurry Up, We're Dreaming".to_string(),
                    duration_secs: 243.0,
                    bitrate_kbps: 1411,
                    format: "FLAC".to_string(),
                    ..Default::default()
                });
                player.current_index = Some(0);
                player.lyrics = Some(Lyrics {
                    lines: vec![
                        LyricLine { timestamp_ms: 0, text: "Waiting in a car".to_string() },
                        LyricLine { timestamp_ms: 4000, text: "Waiting for a ride in the dark".to_string() },
                    ],
                    is_synced: true,
                    source: "LRCLib".to_string(),
                });

                let theme = Theme::from_name("Eclipse", None);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                let mut on_exit = false;

                render_cinematic_fullscreen(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut on_exit,
                );

                assert!(!on_exit);
            });
        });
    }

    #[test]
    fn test_render_fullscreen_plain_lyrics() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                player.lyrics = Some(Lyrics {
                    lines: vec![
                        LyricLine { timestamp_ms: 0, text: "Unsynced verse one".to_string() },
                        LyricLine { timestamp_ms: 0, text: "Unsynced verse two".to_string() },
                    ],
                    is_synced: false,
                    source: "Embedded".to_string(),
                });

                let theme = Theme::from_name("Midnight", None);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                let mut on_exit = false;

                render_cinematic_fullscreen(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut on_exit,
                );

                assert!(!on_exit);
            });
        });
    }

    #[test]
    fn test_render_fullscreen_stream_track() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                player.playback_source =
                    crate::streams::PlaybackSource::Stream("test_track_1".to_string());
                player.active_stream_track = Some(crate::streams::provider::StreamTrack::new(
                    "test_track_1",
                    "Stream Ballad",
                    "Cloud Artist",
                    "Digital Album",
                    210.0,
                    None,
                    "stream:test_track_1",
                    "youtube",
                ));

                let theme = Theme::from_name("Nebula", None);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                let mut on_exit = false;

                render_cinematic_fullscreen(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut on_exit,
                );

                assert!(!on_exit);
            });
        });
    }

    #[test]
    fn test_format_local_clock_12h() {
        let formatted = format_local_clock_12h();
        assert!(formatted.contains(" AM") || formatted.contains(" PM"));
        assert!(formatted.contains(':'));
        assert!(formatted.len() >= 7 && formatted.len() <= 8);
    }

    #[test]
    fn test_render_fullscreen_japanese_synced_lyrics_with_romaji() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                player.queue.push(Track {
                    title: "Nonsense Philosophy".to_string(),
                    artist: "Eve".to_string(),
                    album: "Blue".to_string(),
                    duration_secs: 205.0,
                    bitrate_kbps: 417,
                    format: "FLAC".to_string(),
                    ..Default::default()
                });
                player.current_index = Some(0);
                player.synced_lyrics = Some(crate::lyrics::parse_lyrics(
                    "[00:01.00] 嘘になってしまわぬように",
                    crate::lyrics::LyricsSource::LocalLrc,
                ));

                let theme = Theme::from_name("Eclipse", None);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                let mut on_exit = false;

                render_cinematic_fullscreen(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut on_exit,
                );

                assert!(!on_exit);
            });
        });
    }

    #[test]
    fn test_render_fullscreen_english_synced_lyrics_no_romaji() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                player.synced_lyrics = Some(crate::lyrics::parse_lyrics(
                    "[00:01.00] Just an English lyric line",
                    crate::lyrics::LyricsSource::Lrclib,
                ));

                let theme = Theme::from_name("Eclipse", None);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                let mut on_exit = false;

                render_cinematic_fullscreen(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut on_exit,
                );

                assert!(!on_exit);
            });
        });
    }

    #[test]
    fn test_render_fullscreen_elrc_word_synced_with_color_overrides() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut cfg = AppConfig::default();
                cfg.lyrics.global_lyrics_offset_ms = 250;
                cfg.lyrics.lyrics_colors.active_color = Some([255, 220, 120]);
                cfg.lyrics.lyrics_colors.upcoming_color = Some([140, 140, 160]);
                let mut player = PlayerController::new(&cfg);
                player.synced_lyrics = Some(crate::lyrics::parse_lyrics(
                    "[00:01.00] <00:01.00> Hello <00:01.50> word <00:02.00> sync",
                    crate::lyrics::LyricsSource::LocalElrc,
                ));

                let mut theme = Theme::from_name("Eclipse", None);
                theme.apply_color_overrides(&cfg.appearance.terminal_colors, &cfg.lyrics.lyrics_colors);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                let mut on_exit = false;

                render_cinematic_fullscreen(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut on_exit,
                );
                assert!(!on_exit);
            });
        });
    }

    #[test]
    fn test_fullscreen_layout_visibility_config_and_esc_popover_priority() {
        let vp = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 800.0));
        let split = compute_fullscreen_layout(vp, true);
        assert!(split.right_rect.is_some());
        assert!(split.left_rect.center().x < vp.center().x);

        let centered = compute_fullscreen_layout(vp, false);
        assert!(centered.right_rect.is_none());
        assert!((centered.left_rect.center().x - vp.center().x).abs() < 1.0);

        // Adaptive palette resolves FROSTED_ICE_SLATE cleanly (never static red)
        let pal_slate = resolve_fullscreen_palette(
            FullscreenAccentMode::FrostedSlate,
            Color32::from_rgb(80, 170, 230),
            Color32::from_rgb(220, 50, 50),
        );
        assert_eq!(pal_slate.fs_accent, FROSTED_ICE_SLATE);

        // Smoke-render with Config popover open and visibility flags toggled off
        let ctx = egui::Context::default();
        set_config_popover_open(&ctx, true);
        assert!(is_config_popover_open(&ctx));

        let mut raw_input = egui::RawInput::default();
        raw_input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });

        let mut fs_cfg = FullscreenConfig {
            show_lyrics: false,
            show_next_song: false,
            enable_progress_bar: false,
            enable_controller: false,
            volume_controller: FullscreenVolumeMode::Off,
            clock_position: FullscreenClockPosition::BottomRight,
            ..Default::default()
        };
        let mut on_exit = false;

        let _ = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let theme = Theme::from_name("Eclipse", None);
                let mut art_manager = AlbumArtManager::new();
                let mut ambient_cache = AmbientBlurCache::new();
                render_cinematic_fullscreen_with_config(
                    ui,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut ambient_cache,
                    &mut fs_cfg,
                    &mut on_exit,
                );
            });
        });

        // Esc closed the Config popover first without exiting Fullscreen
        assert!(!is_config_popover_open(&ctx));
        assert!(!on_exit);
    }

    #[test]
    fn test_up_next_end_of_track_reveal_threshold_and_backward_seek() {
        // Hidden at start / middle of track (e.g., 00:26 / 03:54 = 26s / 234s)
        assert!(!should_reveal_up_next(true, true, 26.0, 234.0));
        assert!(!should_reveal_up_next(true, true, 120.0, 234.0));

        // Reveals within <= 20s remaining or >= 88% progress on >= 25s tracks
        assert!(should_reveal_up_next(true, true, 214.5, 234.0)); // 19.5s left
        assert!(should_reveal_up_next(true, true, 206.0, 234.0)); // 88.03% progress

        // Seeking backward hides again immediately
        assert!(!should_reveal_up_next(true, true, 60.0, 234.0));

        // Disabled flag or missing next track always hides
        assert!(!should_reveal_up_next(false, true, 220.0, 234.0));
        assert!(!should_reveal_up_next(true, false, 220.0, 234.0));
    }

    #[test]
    fn test_top_controls_corner_hover_state_machine() {
        let vp = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 800.0));
        let zone = top_controls_trigger_zone(vp, 280.0);
        assert_eq!(zone.width(), 360.0);
        assert_eq!(zone.height(), 96.0);
        assert_eq!(zone.max.x, vp.max.x);
        assert_eq!(zone.min.y, vp.min.y);

        let wide_zone = top_controls_trigger_zone(vp, 384.0);
        assert_eq!(wide_zone.width(), 432.0);

        let mut st = TopControlsHoverState::default();
        // Inside initial 1.5s grace window -> visible even with pointer outside zone
        let s0 = st.step(0.0, true, false, false);
        assert_eq!(s0.alpha, 1.0);
        assert!(s0.interactive);
        assert!(s0.repaint_after.is_some());

        let s_grace = st.step(1.0, true, false, false);
        assert_eq!(s_grace.alpha, 1.0);
        assert!(s_grace.interactive);

        // After 1.5s grace expires -> fades out smoothly over ~280ms to 0.0, non-interactive, 0-FPS idle
        let mut t = 1.51;
        let mut settled = st.step(t, true, false, false);
        while settled.alpha > 0.0 {
            t += 0.05;
            settled = st.step(t, true, false, false);
        }
        assert_eq!(settled.alpha, 0.0);
        assert!(!settled.interactive);
        assert!(!settled.request_repaint_now);
        assert!(settled.repaint_after.is_none());

        // Hovering top-right zone fades back in (~200ms)
        t += 0.05;
        let _ = st.step(t, true, true, false);
        for _ in 0..10 {
            t += 0.03;
            settled = st.step(t, true, true, false);
        }
        assert_eq!(settled.alpha, 1.0);
        assert!(settled.interactive);
        assert!(!settled.request_repaint_now);
        assert!(settled.repaint_after.is_none());

        // Leaving zone lingers visible for 350ms before fading out
        let leave_at = t;
        let during_linger = st.step(leave_at + 0.25, true, false, false);
        assert_eq!(during_linger.alpha, 1.0);
        assert!(during_linger.interactive);
        assert!(during_linger.repaint_after.is_some());

        let mut after_linger_t = leave_at + 0.36;
        let mut hidden_again = st.step(after_linger_t, true, false, false);
        while hidden_again.alpha > 0.0 {
            after_linger_t += 0.05;
            hidden_again = st.step(after_linger_t, true, false, false);
        }
        assert_eq!(hidden_again.alpha, 0.0);
        assert!(!hidden_again.interactive);

        // Opening Config pins controls visible even outside corner zone
        let mut pin_t = after_linger_t + 0.05;
        let mut pinned = st.step(pin_t, true, false, true);
        for _ in 0..10 {
            pin_t += 0.03;
            pinned = st.step(pin_t, true, false, true);
        }
        assert_eq!(pinned.alpha, 1.0);
        assert!(pinned.interactive);

        // auto_hide == false always stays pinned at 1.0 with zero scheduled repaints
        let always_on = st.step(pin_t + 5.0, false, false, false);
        assert_eq!(always_on.alpha, 1.0);
        assert_eq!(always_on.slide_offset, 0.0);
        assert!(always_on.interactive);
        assert!(!always_on.request_repaint_now);
        assert!(always_on.repaint_after.is_none());
    }

    #[test]
    fn test_fullscreen_shortcuts_c_r_esc_and_repeat_suppression() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        assert_eq!(player.repeat, RepeatMode::Off);
        assert!(!is_config_popover_open(&ctx));
        assert!(is_romaji_enabled(&ctx));

        let send_key = |key: egui::Key| {
            let mut raw = egui::RawInput::default();
            raw.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            raw.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            raw
        };

        // 'C' opens Config popover even when pills are hidden
        let _ = ctx.run(send_key(egui::Key::C), |ctx| {
            let out = handle_fullscreen_shortcuts(ctx, true);
            assert!(out.toggled_config);
            assert!(!out.exit_fullscreen);
        });
        assert!(is_config_popover_open(&ctx));

        // First 'Esc' closes Config without exiting Fullscreen
        let _ = ctx.run(send_key(egui::Key::Escape), |ctx| {
            let out = handle_fullscreen_shortcuts(ctx, true);
            assert!(!out.exit_fullscreen);
        });
        assert!(!is_config_popover_open(&ctx));

        // Second 'Esc' triggers exit_fullscreen
        let _ = ctx.run(send_key(egui::Key::Escape), |ctx| {
            let out = handle_fullscreen_shortcuts(ctx, true);
            assert!(out.exit_fullscreen);
        });

        // 'R' when show_lyrics == true toggles Romaji and suppresses CycleRepeat
        let _ = ctx.run(send_key(egui::Key::R), |ctx| {
            let out = handle_fullscreen_shortcuts(ctx, true);
            assert!(out.toggled_romaji);
            let global = crate::ui::shortcuts::handle_shortcuts(
                ctx,
                &mut player,
                None,
                &cfg.keybindings,
                false,
            );
            assert!(global.status_message.is_none());
        });
        assert!(!is_romaji_enabled(&ctx));
        assert_eq!(player.repeat, RepeatMode::Off);

        // 'R' when show_lyrics == false leaves Key::R available for CycleRepeat
        let _ = ctx.run(send_key(egui::Key::R), |ctx| {
            let out = handle_fullscreen_shortcuts(ctx, false);
            assert!(!out.toggled_romaji);
            let _ = crate::ui::shortcuts::handle_shortcuts(
                ctx,
                &mut player,
                None,
                &cfg.keybindings,
                false,
            );
        });
        assert!(!is_romaji_enabled(&ctx));
        assert_eq!(player.repeat, RepeatMode::All);
    }

    #[test]
    fn test_fullscreen_missing_remote_art_stops_reprobing_and_never_resets_fade() {
        let mut state = FullscreenArtProbeState::default();

        // First frame for a new remote track starts fade and probes once
        let (probe, changed) = state.step("Artist_MissingRemote", 10.0);
        assert!(probe);
        assert!(changed);
        assert!(!state.settled);

        // Next frame 16ms later must NOT re-probe or reset fade
        let (probe2, changed2) = state.step("Artist_MissingRemote", 10.016);
        assert!(!probe2);
        assert!(!changed2);

        // Even across many seconds of missing remote art, probes stay bounded and settle
        let mut total_probes = 1u32;
        for step_idx in 1..=40 {
            let t = 10.0 + step_idx as f64 * 0.5;
            let (p, ch) = state.step("Artist_MissingRemote", t);
            assert!(!ch, "same track must never re-trigger fade animation");
            if p {
                total_probes += 1;
            }
        }
        assert!(state.settled, "permanently missing remote art must settle");
        assert_eq!(total_probes, REMOTE_ART_MAX_PROBES as u32);

        // Switching to a new track cleanly resets the probe state
        let (probe_next, changed_next) = state.step("Artist_NextTrack", 40.0);
        assert!(probe_next);
        assert!(changed_next);
    }
}
