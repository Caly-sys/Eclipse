//! Shared smooth word-by-word synced lyrics renderer used by Now Playing and CLI Mode.

use crate::audio::PlayerController;
use crate::lyrics::lrclib::{sanitize_query, LrclibCandidate, MAX_PICKER_CANDIDATES};
use crate::lyrics::parser::{effective_time_ms, LyricLine, LyricWord, SyncedLyrics};
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::romaji;
use crate::ui::theme::{contrast_text_for, readable_accent_fg, Theme};
use egui::{
    pos2, vec2, Align, Color32, CursorIcon, FontFamily, FontId, Layout, Rect,
    RichText, Rounding, ScrollArea, Sense, Stroke, Ui,
};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Actions emitted by `render_lyrics_view`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsViewAction {
    /// User clicked a lyric line; seek playback to the given raw track position in ms.
    SeekMs(u64),
    /// User nudged per-track sync offset by delta ms (e.g., -250 or +250).
    AdjustOffsetMs(i64),
    /// User clicked Reset to clear per-track sync offset back to 0.
    ResetOffset,
}

/// Render options for adapting `render_lyrics_view` across Now Playing, CLI Mode, Fullscreen, and Inspector.
#[derive(Debug, Clone, Copy)]
pub struct LyricsViewConfig {
    pub font_size: f32,
    pub line_spacing: f32,
    pub autoscroll: bool,
    pub word_sync_estimate: bool,
    pub show_romaji: bool,
    pub alignment: Align,
    pub show_active_bar: bool,
    pub show_offset_controls: bool,
    pub global_offset_ms: i64,
    pub track_offset_ms: i64,
    pub max_width: Option<f32>,
    pub auto_hide_offset_controls: bool,
}

impl Default for LyricsViewConfig {
    fn default() -> Self {
        Self {
            font_size: 18.0,
            line_spacing: 12.0,
            autoscroll: true,
            word_sync_estimate: true,
            show_romaji: true,
            alignment: Align::LEFT,
            show_active_bar: false,
            show_offset_controls: true,
            global_offset_ms: 0,
            track_offset_ms: 0,
            max_width: None,
            auto_hide_offset_controls: false,
        }
    }
}

/// Strictly monotonic distance opacity fade curve so outer lines never brighten past closer ones.
pub fn lyric_distance_opacity(dist: usize) -> f32 {
    match dist {
        0 => 1.00,
        1 => 0.70,
        2 => 0.42,
        3 => 0.26,
        4 => 0.16,
        d => (0.12_f32 * 0.88_f32.powi((d - 5).min(12) as i32)).max(0.04),
    }
}

#[derive(Clone)]
struct CachedLegacySynced {
    hash: u64,
    synced: Arc<SyncedLyrics>,
}

fn resolve_player_synced_lyrics(
    ui: &mut Ui,
    cache_salt: &str,
    player: &PlayerController,
) -> Option<Arc<SyncedLyrics>> {
    if let Some(ref synced) = player.synced_lyrics {
        if !synced.is_empty() {
            return Some(Arc::new(synced.clone()));
        }
    }
    let legacy = player.lyrics.as_ref()?;
    if legacy.lines.is_empty() {
        return None;
    }

    let mut hasher = DefaultHasher::new();
    player.lyrics_generation.hash(&mut hasher);
    legacy.is_synced.hash(&mut hasher);
    legacy.source.hash(&mut hasher);
    legacy.lines.len().hash(&mut hasher);
    for line in &legacy.lines {
        line.timestamp_ms.hash(&mut hasher);
        line.text.hash(&mut hasher);
    }
    let hash = hasher.finish();

    let cache_id = egui::Id::new(cache_salt).with("legacy_synced_cache");
    if let Some(cached) = ui.data(|d| d.get_temp::<CachedLegacySynced>(cache_id)) {
        if cached.hash == hash {
            return Some(cached.synced);
        }
    }
    let built = Arc::new(SyncedLyrics::from_legacy(legacy));
    ui.data_mut(|d| {
        d.insert_temp(
            cache_id,
            CachedLegacySynced {
                hash,
                synced: built.clone(),
            },
        );
    });
    Some(built)
}

/// Returns `true` when the active track's lyrics contain Japanese characters needing Romaji sub-lines.
pub fn player_lyrics_has_romaji(ui: &mut Ui, cache_salt: &str, player: &PlayerController) -> bool {
    if let Some(ref synced) = player.synced_lyrics {
        if !synced.is_empty() {
            let hash = hash_lyrics(synced);
            return cached_romaji_lines(ui, cache_salt, hash, synced)
                .iter()
                .any(Option::is_some);
        }
    }
    let Some(synced) = resolve_player_synced_lyrics(ui, cache_salt, player) else {
        return false;
    };
    let hash = hash_lyrics(&synced);
    cached_romaji_lines(ui, cache_salt, hash, &synced)
        .iter()
        .any(Option::is_some)
}

/// Render active player lyrics (word-synced ELRC/LRC or plain fallback) via the shared engine.
/// Returns `None` if the player currently has no non-empty lyrics loaded.
pub fn render_player_lyrics(
    ui: &mut Ui,
    scroll_id: &str,
    player: &PlayerController,
    raw_position_ms: u64,
    is_playing: bool,
    theme: &Theme,
    cfg: LyricsViewConfig,
) -> Option<Result<LyricsViewAction, ()>> {
    if let Some(ref synced) = player.synced_lyrics {
        if !synced.is_empty() {
            return Some(
                render_lyrics_view(ui, scroll_id, synced, raw_position_ms, is_playing, theme, cfg)
                    .ok_or(()),
            );
        }
    }
    let synced = resolve_player_synced_lyrics(ui, scroll_id, player)?;
    Some(
        render_lyrics_view(ui, scroll_id, &synced, raw_position_ms, is_playing, theme, cfg)
            .ok_or(()),
    )
}

/// Interpolates coarse playback engine position updates (~100-200 ms steps) to smooth 60 FPS.
#[derive(Debug, Clone, Default)]
pub struct SmoothPlaybackClock {
    last_engine_ms: u64,
    last_sample_time: f64,
    track_key: u64,
}

impl SmoothPlaybackClock {
    pub fn sample(&mut self, engine_ms: u64, is_playing: bool, now_secs: f64, track_key: u64) -> u64 {
        if track_key != self.track_key || !is_playing || engine_ms != self.last_engine_ms {
            self.track_key = track_key;
            self.last_engine_ms = engine_ms;
            self.last_sample_time = now_secs;
            return engine_ms;
        }
        let elapsed_ms = ((now_secs - self.last_sample_time).clamp(0.0, 0.35) * 1000.0) as u64;
        engine_ms.saturating_add(elapsed_ms)
    }
}

#[derive(Clone, Default)]
struct LyricsViewState {
    clock: SmoothPlaybackClock,
    scroll_y: f32,
    manual_scroll_until: f64,
    last_track_key: u64,
    last_frame_time: f64,
    hovered_idx: Option<usize>,
    cached_heights_key: (u64, i32, bool, i32),
    cached_heights: Vec<f32>,
}

#[derive(Clone)]
struct CachedRomajiMap {
    hash: u64,
    lines: Arc<Vec<Option<String>>>,
}

pub fn render_lyrics_view(
    ui: &mut Ui,
    scroll_id: &str,
    lyrics: &SyncedLyrics,
    raw_position_ms: u64,
    is_playing: bool,
    theme: &Theme,
    cfg: LyricsViewConfig,
) -> Option<LyricsViewAction> {
    if lyrics.is_empty() {
        return None;
    }

    let track_key = hash_lyrics(lyrics);
    let now_secs = ui.input(|i| i.time);
    let state_id = egui::Id::new(scroll_id).with("eclipse_lyrics_view_state");
    let mut state: LyricsViewState = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();

    let dt = if state.last_frame_time > 0.0 {
        (now_secs - state.last_frame_time).clamp(0.0, 0.1) as f32
    } else {
        1.0 / 60.0
    };
    state.last_frame_time = now_secs;

    if state.last_track_key != track_key {
        state.last_track_key = track_key;
        state.scroll_y = 0.0;
        state.manual_scroll_until = 0.0;
        state.cached_heights_key = (0, 0, false, 0);
        state.cached_heights.clear();
    }

    let smooth_ms = state.clock.sample(raw_position_ms, is_playing, now_secs, track_key);
    let effective_ms = effective_time_ms(
        smooth_ms,
        cfg.global_offset_ms,
        cfg.track_offset_ms,
        lyrics.default_offset_ms,
    );
    let romaji_lines = cached_romaji_lines(ui, scroll_id, track_key, lyrics);

    if is_playing && lyrics.is_synced {
        // Cap continuous synced-lyrics repaint to ~60Hz so Win32 message pumping is never starved.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
    }

    let is_centered = cfg.alignment == Align::Center;
    let mut action: Option<LyricsViewAction> = None;

    if cfg.show_offset_controls && !cfg.auto_hide_offset_controls && lyrics.is_synced {
        let render_pill = |ui: &mut Ui, act: &mut Option<LyricsViewAction>| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if !is_centered {
                let source_label = if lyrics.has_word_sync {
                    format!("{} (Word)", lyrics.source.label())
                } else if cfg.word_sync_estimate {
                    format!("{} (Sweep)", lyrics.source.label())
                } else {
                    lyrics.source.label().to_string()
                };
                ui.label(
                    RichText::new(source_label)
                        .size(10.5)
                        .color(theme.text_muted),
                );
                ui.add_space(6.0);
            }
            if small_offset_button(ui, "-0.5s", "Later (-0.5s)", theme).clicked() {
                *act = Some(LyricsViewAction::AdjustOffsetMs(-500));
            }
            if small_offset_button(ui, "-0.1s", "Later (-0.1s)", theme).clicked() {
                *act = Some(LyricsViewAction::AdjustOffsetMs(-100));
            }
            let offset_secs = cfg.track_offset_ms as f32 / 1000.0;
            let net_ms = cfg.global_offset_ms + cfg.track_offset_ms;
            let readout = if cfg.global_offset_ms != 0 {
                format!("{:+.2}s (net {:+.2}s)", offset_secs, net_ms as f32 / 1000.0)
            } else {
                format!("{:+.2}s", offset_secs)
            };
            ui.label(
                RichText::new(readout)
                    .monospace()
                    .size(10.5)
                    .color(if cfg.track_offset_ms != 0 {
                        theme.accent
                    } else {
                        theme.text_muted
                    }),
            );
            if small_offset_button(ui, "+0.1s", "Earlier (+0.1s)", theme).clicked() {
                *act = Some(LyricsViewAction::AdjustOffsetMs(100));
            }
            if small_offset_button(ui, "+0.5s", "Earlier (+0.5s)", theme).clicked() {
                *act = Some(LyricsViewAction::AdjustOffsetMs(500));
            }
            if cfg.track_offset_ms != 0
                && small_offset_button(ui, "Reset", "Reset track offset to 0", theme).clicked()
            {
                *act = Some(LyricsViewAction::ResetOffset);
            }
        };

        if is_centered && ui.available_width() >= 360.0 {
            ui.horizontal(|ui| {
                let est_w = if cfg.track_offset_ms != 0 { 320.0 } else { 240.0 };
                let left_pad = ((ui.available_width() - est_w) * 0.5).max(0.0);
                ui.add_space(left_pad);
                render_pill(ui, &mut action);
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.add_space(4.0);
                render_pill(ui, &mut action);
            });
        }
        ui.add_space(2.0);
    }

    if !lyrics.is_synced {
        render_plain_lyrics(ui, scroll_id, lyrics, &romaji_lines, theme, cfg);
        ui.data_mut(|d| d.insert_temp(state_id, state));
        return action;
    }

    let active_idx = lyrics.active_index(effective_ms);
    let inst_gap = lyrics.instrumental_gap(effective_ms);
    let manual_paused = now_secs < state.manual_scroll_until;
    let viewport_rect = ui.available_rect_before_wrap();
    let viewport_h = viewport_rect.height().max(1.0);

    // Pause auto-scroll for 3 seconds when user wheels over the lyrics area
    let wheel_delta_y = ui.input(|i| i.smooth_scroll_delta.y);
    let pointer_in_vp = ui.input(|i| {
        i.pointer
            .hover_pos()
            .is_some_and(|p| viewport_rect.contains(p))
    });
    if pointer_in_vp && wheel_delta_y.abs() > 1.0 {
        state.manual_scroll_until = now_secs + 3.0;
    }

    let mut detected_target_y: Option<f32> = None;

    let prev_hovered_idx = state.hovered_idx;
    let mut next_hovered_idx: Option<usize> = None;

    let mut scroll_area = ScrollArea::vertical()
        .id_salt(scroll_id)
        .auto_shrink([false, false]);
    if is_centered {
        scroll_area = scroll_area
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    }
    if cfg.autoscroll && !manual_paused {
        scroll_area = scroll_area.vertical_scroll_offset(state.scroll_y);
    }
    let scroll_output = scroll_area
        .show(ui, |ui| {
            let content_origin_y = ui.cursor().top();
            let vp = ui.clip_rect();
            ui.add_space((viewport_h * 0.22).clamp(24.0, 96.0));
            ui.spacing_mut().item_spacing = vec2(0.0, cfg.line_spacing.max(4.0));

            // Render intro instrumental indicator before line 0
            if active_idx.is_none() {
                if let Some(gap) = inst_gap {
                    let y_center = render_instrumental_dots(
                        ui,
                        effective_ms,
                        gap.start_ms,
                        gap.end_ms,
                        theme,
                        is_centered,
                    );
                    detected_target_y = Some(((y_center - content_origin_y) - viewport_h * 0.42).max(0.0));
                }
            }

            let avail_w = ui.available_width().max(120.0);
            let col_w = cfg
                .max_width
                .map(|mw| avail_w.min(mw))
                .unwrap_or(avail_w)
                .max(120.0);
            let pad_h = if is_centered {
                ((avail_w - col_w) * 0.5).max(8.0)
            } else {
                8.0
            };

            let wrap_width = (col_w - 24.0).max(80.0);
            let heights_key = (
                track_key,
                wrap_width.round() as i32,
                cfg.show_romaji,
                (cfg.font_size * 10.0).round() as i32,
            );
            if state.cached_heights_key != heights_key
                || state.cached_heights.len() != lyrics.lines.len()
            {
                state.cached_heights_key = heights_key;
                state.cached_heights = vec![0.0; lyrics.lines.len()];
            }

            for (i, line) in lyrics.lines.iter().enumerate() {
                let is_current = active_idx == Some(i) && inst_gap.is_none();
                let is_hovered = prev_hovered_idx == Some(i);
                let dist = match active_idx {
                    Some(act) => i.abs_diff(act),
                    None => i + 1,
                };

                // Skip off-screen font shaping for distant inactive lines once their height is known
                let cursor_y = ui.cursor().top();
                if !is_current && !is_hovered && dist > 1 {
                    let cached_h = state.cached_heights[i];
                    if cached_h > 0.0
                        && (cursor_y + cached_h < vp.top() - 120.0 || cursor_y > vp.bottom() + 120.0)
                    {
                        let (full_rect, _) =
                            ui.allocate_exact_size(vec2(avail_w, cached_h), Sense::hover());
                        if active_idx == Some(i) && detected_target_y.is_none() {
                            let local_center_y = full_rect.center().y - content_origin_y;
                            detected_target_y = Some((local_center_y - viewport_h * 0.42).max(0.0));
                        }
                        continue;
                    }
                }

                let romaji = if cfg.show_romaji {
                    romaji_lines.get(i).and_then(|r| r.as_deref())
                } else {
                    None
                };

                let font_size = if is_current {
                    (cfg.font_size * 1.18).clamp(15.0, 34.0)
                } else if dist == 1 {
                    cfg.font_size
                } else {
                    (cfg.font_size * 0.92).max(13.0)
                };

                let job = build_line_layout_job(
                    line,
                    romaji,
                    effective_ms,
                    is_current,
                    is_hovered,
                    dist,
                    lyrics.has_word_sync || cfg.word_sync_estimate,
                    lyrics.has_word_sync,
                    font_size,
                    wrap_width,
                    theme,
                    cfg.alignment,
                );
                let galley = ui.fonts(|f| f.layout_job(job));
                let row_h = galley.size().y + 16.0;
                if !is_current && dist > 1 {
                    state.cached_heights[i] = row_h;
                }

                let (full_rect, resp) =
                    ui.allocate_exact_size(vec2(avail_w, row_h), Sense::click());
                let draw_rect = Rect::from_min_size(
                    pos2(full_rect.min.x + pad_h, full_rect.min.y),
                    vec2(col_w, row_h),
                );

                if (active_idx == Some(i) && inst_gap.is_none()) || (active_idx == Some(i) && detected_target_y.is_none()) {
                    let local_center_y = full_rect.center().y - content_origin_y;
                    detected_target_y = Some((local_center_y - viewport_h * 0.42).max(0.0));
                }

                // Subtle edge alpha fade near top/bottom of viewport
                let top_fade = ((full_rect.min.y - (vp.top() + 8.0)) / 52.0).clamp(0.0, 1.0);
                let bot_fade = (((vp.bottom() - 8.0) - full_rect.max.y) / 52.0).clamp(0.0, 1.0);
                let edge_alpha = top_fade.min(bot_fade).powf(1.2);

                if resp.hovered() {
                    next_hovered_idx = Some(i);
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }

                // Pure typographic rendering: optional hairline active indicator (left bar or subtle center glow pill).
                if edge_alpha > 0.01 {
                    if is_current && cfg.show_active_bar {
                        if is_centered {
                            let pill_w = (galley.size().x + 28.0).min(avail_w - 16.0).max(80.0);
                            let pill_h = (row_h - 6.0).max(24.0);
                            let pill_rect = Rect::from_center_size(
                                full_rect.center(),
                                vec2(pill_w, pill_h),
                            );
                            ui.painter().rect_filled(
                                pill_rect,
                                Rounding::same(10.0),
                                with_alpha_factor(theme.accent, 0.16 * edge_alpha),
                            );
                            ui.painter().rect_stroke(
                                pill_rect,
                                Rounding::same(10.0),
                                Stroke::new(
                                    1.0_f32,
                                    with_alpha_factor(theme.border_accent, 0.36 * edge_alpha),
                                ),
                            );
                        } else {
                            let bar_h = (row_h - 14.0).max(16.0);
                            let bar_rect = Rect::from_min_size(
                                pos2(draw_rect.min.x + 2.0, full_rect.center().y - bar_h * 0.5),
                                vec2(3.0, bar_h),
                            );
                            ui.painter().rect_filled(
                                bar_rect,
                                Rounding::same(1.5),
                                with_alpha_factor(theme.accent, edge_alpha),
                            );
                        }
                    }
                    let text_pos = if is_centered {
                        // LayoutJob with halign = Align::Center already centers the galley around x = 0.
                        pos2(full_rect.center().x, full_rect.min.y + 8.0)
                    } else {
                        pos2(draw_rect.min.x + 12.0, draw_rect.min.y + 8.0)
                    };
                    let tint = Color32::from_white_alpha((255.0 * edge_alpha) as u8);
                    ui.painter().galley(text_pos, galley, tint);
                }

                if resp.clicked() {
                    let target = (line.start_ms as i64
                        - cfg.global_offset_ms
                        - cfg.track_offset_ms
                        - lyrics.default_offset_ms)
                        .max(0) as u64;
                    action = Some(LyricsViewAction::SeekMs(target));
                }

                // Inter-line instrumental gap indicator right below the active line
                if active_idx == Some(i) {
                    if let Some(gap) = inst_gap {
                        let y_center = render_instrumental_dots(
                            ui,
                            effective_ms,
                            gap.start_ms,
                            gap.end_ms,
                            theme,
                            is_centered,
                        );
                        detected_target_y =
                            Some(((y_center - content_origin_y) - viewport_h * 0.42).max(0.0));
                    }
                }
            }

            ui.add_space((viewport_h * 0.35).clamp(48.0, 140.0));
        });

    // Hover-revealed borderless offset pill near bottom center (CLI / distraction-free mode)
    if cfg.show_offset_controls && cfg.auto_hide_offset_controls && lyrics.is_synced {
        let hover_w = if cfg.track_offset_ms != 0 {
            372.0_f32
        } else if cfg.global_offset_ms != 0 {
            320.0_f32
        } else {
            264.0_f32
        };
        let hover_rect = Rect::from_center_size(
            pos2(viewport_rect.center().x, viewport_rect.bottom() - 20.0),
            vec2(hover_w.min(viewport_rect.width()), 30.0),
        );
        let pointer_over = ui.input(|i| i.pointer.hover_pos().is_some_and(|p| hover_rect.contains(p)));
        if pointer_over {
            let pill_bg = Color32::from_rgba_unmultiplied(
                theme.bg_surface.r(),
                theme.bg_surface.g(),
                theme.bg_surface.b(),
                210,
            );
            ui.painter()
                .rect_filled(hover_rect, Rounding::same(theme.button_rounding.max(4.0)), pill_bg);
            ui.allocate_new_ui(
                egui::UiBuilder::new()
                    .max_rect(hover_rect.shrink2(vec2(8.0, 4.0)))
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let flat_btn = |ui: &mut Ui, label: &str, tip: &str| {
                        let b = egui::Button::new(
                            RichText::new(label).monospace().size(10.0).color(theme.text_secondary),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE);
                        let r = ui.add(b);
                        if r.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        r.on_hover_text(tip)
                    };
                    if flat_btn(ui, "-0.5s", "Later (-0.5s)").clicked() {
                        action = Some(LyricsViewAction::AdjustOffsetMs(-500));
                    }
                    if flat_btn(ui, "-0.1s", "Later (-0.1s)").clicked() {
                        action = Some(LyricsViewAction::AdjustOffsetMs(-100));
                    }
                    let offset_secs = cfg.track_offset_ms as f32 / 1000.0;
                    let net_ms = cfg.global_offset_ms + cfg.track_offset_ms;
                    let readout = if cfg.global_offset_ms != 0 {
                        format!("{:+.2}s ({:+.2}s)", offset_secs, net_ms as f32 / 1000.0)
                    } else {
                        format!("{:+.2}s", offset_secs)
                    };
                    ui.label(
                        RichText::new(readout)
                            .monospace()
                            .size(10.5)
                            .color(if cfg.track_offset_ms != 0 { theme.accent } else { theme.text_muted }),
                    );
                    if flat_btn(ui, "+0.1s", "Earlier (+0.1s)").clicked() {
                        action = Some(LyricsViewAction::AdjustOffsetMs(100));
                    }
                    if flat_btn(ui, "+0.5s", "Earlier (+0.5s)").clicked() {
                        action = Some(LyricsViewAction::AdjustOffsetMs(500));
                    }
                    if cfg.track_offset_ms != 0 && flat_btn(ui, "Reset", "Reset track offset to 0").clicked() {
                        action = Some(LyricsViewAction::ResetOffset);
                    }
                },
            );
        }
    }

    state.scroll_y = scroll_output.state.offset.y;
    if state.hovered_idx != next_hovered_idx {
        state.hovered_idx = next_hovered_idx;
        ui.ctx().request_repaint();
    }

    let mut manual_now = manual_paused;
    if pointer_in_vp && wheel_delta_y.abs() > 1.0 {
        manual_now = true;
    }

    if cfg.autoscroll && !manual_now {
        if let Some(target_y) = detected_target_y {
            let max_scroll = (scroll_output.content_size.y - viewport_h).max(0.0);
            let clamped = target_y.clamp(0.0, max_scroll);
            let diff = clamped - state.scroll_y;
            if diff.abs() > 0.6 {
                let factor = 1.0 - (-dt * 8.5).exp();
                state.scroll_y += diff * factor;
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
            } else {
                state.scroll_y = clamped;
            }
        }
    }

    // Show floating Re-sync button while manual scrolling has paused auto-scroll
    if cfg.autoscroll && now_secs < state.manual_scroll_until {
        let btn_rect = Rect::from_min_size(
            pos2(viewport_rect.right() - 82.0, viewport_rect.top() + 8.0),
            vec2(72.0, 24.0),
        );
        let btn_resp = ui.interact(
            btn_rect,
            egui::Id::new(scroll_id).with("resync_btn"),
            Sense::click(),
        );
        if btn_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let bg = if btn_resp.hovered() {
            theme.accent
        } else {
            theme.bg_surface
        };
        let fg = if btn_resp.hovered() {
            contrast_text_for(bg)
        } else {
            theme.text_primary
        };
        ui.painter().rect(
            btn_rect,
            Rounding::same(theme.button_rounding.max(4.0)),
            bg,
            Stroke::new(1.0_f32, theme.border_frame),
        );
        ui.painter().text(
            btn_rect.center(),
            egui::Align2::CENTER_CENTER,
            "Re-sync",
            FontId::proportional(11.0),
            fg,
        );
        if btn_resp.clicked() {
            state.manual_scroll_until = 0.0;
        }
    }

    ui.data_mut(|d| d.insert_temp(state_id, state));
    action
}

fn render_plain_lyrics(
    ui: &mut Ui,
    scroll_id: &str,
    lyrics: &SyncedLyrics,
    romaji_lines: &[Option<String>],
    theme: &Theme,
    cfg: LyricsViewConfig,
) {
    let plain_size = (cfg.font_size * 0.92).max(12.5);
    let mut seq_id = String::from(scroll_id);
    seq_id.push_str("_plain");

    ScrollArea::vertical()
        .id_salt(seq_id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
            for (i, line) in lyrics.lines.iter().enumerate() {
                if line.text.trim().is_empty() {
                    ui.add_space(10.0);
                    continue;
                }
                let rich = RichText::new(&line.text)
                    .color(theme.text_primary)
                    .size(plain_size)
                    .line_height(Some((plain_size * 1.45).round()));
                let is_centered = cfg.alignment == Align::Center;
                if is_centered {
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        ui.label(rich);
                    });
                } else {
                    ui.label(rich);
                }
                if cfg.show_romaji {
                    if let Some(Some(rom)) = romaji_lines.get(i) {
                        let rom_rich = RichText::new(rom)
                            .color(theme.text_secondary)
                            .size((plain_size * 0.72).max(10.5));
                        if is_centered {
                            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                                ui.label(rom_rich);
                            });
                        } else {
                            ui.label(rom_rich);
                        }
                    }
                }
            }
        });
}

fn render_instrumental_dots(
    ui: &mut Ui,
    effective_ms: u64,
    start_ms: u64,
    end_ms: u64,
    theme: &Theme,
    centered: bool,
) -> f32 {
    let avail_w = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(vec2(avail_w, 26.0), Sense::hover());
    let span = end_ms.saturating_sub(start_ms).max(1) as f32;
    let progress = (effective_ms.saturating_sub(start_ms) as f32 / span).clamp(0.0, 1.0);
    let phase = (effective_ms as f32 / 1000.0) * std::f32::consts::PI * 1.6;

    let origin_x = if centered {
        rect.center().x - 16.0
    } else {
        rect.min.x + 16.0
    };
    let y = rect.center().y;

    for idx in 0..3 {
        let wave = ((phase - idx as f32 * 0.85).sin() * 0.5 + 0.5).powf(1.4);
        let fill_progress = ((progress * 3.0) - idx as f32).clamp(0.0, 1.0);
        let weight = (0.32 + 0.40 * wave + 0.28 * fill_progress).clamp(0.25, 1.0);
        let col = lerp_color(theme.lyric_far, theme.lyric_active, weight);
        let radius = 3.0 + 1.1 * wave;
        ui.painter()
            .circle_filled(pos2(origin_x + idx as f32 * 16.0, y), radius, col);
    }

    y
}

#[allow(clippy::too_many_arguments)]
fn build_line_layout_job(
    line: &LyricLine,
    romaji: Option<&str>,
    effective_ms: u64,
    is_current: bool,
    is_hovered: bool,
    dist: usize,
    use_word_sweep: bool,
    has_word_sync: bool,
    font_size: f32,
    wrap_width: f32,
    theme: &Theme,
    alignment: Align,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    job.halign = alignment;

    let family = if theme.use_monospace_ui {
        FontFamily::Monospace
    } else {
        FontFamily::Proportional
    };
    let font_id = FontId::new(font_size, family);

    let line_alpha = if is_current {
        1.0_f32
    } else {
        lyric_distance_opacity(dist)
    };

    let inactive_base = if dist <= 1 {
        theme.lyric_near
    } else if dist == 2 {
        lerp_color(theme.lyric_near, theme.lyric_far, 0.50)
    } else {
        theme.lyric_far
    };
    let mut inactive_color = with_alpha_factor(inactive_base, line_alpha);
    if is_hovered && !is_current {
        inactive_color = lerp_color(inactive_color, theme.lyric_active, 0.35);
    }

    if is_current && use_word_sweep && !line.words.is_empty() {
        let upcoming_color = theme.lyric_upcoming.unwrap_or_else(|| {
            with_alpha_factor(lerp_color(theme.lyric_near, theme.lyric_active, 0.25), 0.62)
        });
        let active_glow = if has_word_sync {
            lerp_color(theme.lyric_active, theme.accent, 0.16)
        } else {
            theme.lyric_active
        };

        for word in &line.words {
            let color = compute_word_color(word, effective_ms, upcoming_color, theme.lyric_active, active_glow);
            job.append(
                &word.text,
                0.0,
                egui::TextFormat {
                    font_id: font_id.clone(),
                    color,
                    line_height: Some((font_size * 1.38).round()),
                    ..Default::default()
                },
            );
        }
    } else {
        let color = if is_current {
            theme.lyric_active
        } else {
            inactive_color
        };
        let display_text = if line.text.trim().is_empty() {
            "..."
        } else {
            line.text.as_str()
        };
        job.append(
            display_text,
            0.0,
            egui::TextFormat {
                font_id: font_id.clone(),
                color,
                line_height: Some((font_size * 1.38).round()),
                ..Default::default()
            },
        );
    }

    if let Some(rom) = romaji {
        let rom_size = (font_size * 0.64).max(10.0);
        let rom_color = with_alpha_factor(
            if is_current {
                theme.text_secondary
            } else {
                theme.text_muted
            },
            if is_current { 0.86 } else { line_alpha * 0.62 },
        );
        job.append(
            &format!("\n{rom}"),
            0.0,
            egui::TextFormat {
                font_id: FontId::new(rom_size, FontFamily::Proportional),
                color: rom_color,
                line_height: Some((rom_size * 1.24).round()),
                ..Default::default()
            },
        );
    }

    job
}

fn compute_word_color(
    word: &LyricWord,
    effective_ms: u64,
    upcoming: Color32,
    sung: Color32,
    active_glow: Color32,
) -> Color32 {
    if effective_ms < word.start_ms {
        upcoming
    } else if effective_ms >= word.end_ms {
        sung
    } else {
        let dur = word.end_ms.saturating_sub(word.start_ms).max(1) as f32;
        let ease_window = 110.0_f32.min(dur);
        let elapsed = effective_ms.saturating_sub(word.start_ms) as f32;
        let t = (elapsed / ease_window).clamp(0.0, 1.0);
        lerp_color(upcoming, active_glow, t)
    }
}

fn small_offset_button(ui: &mut Ui, label: &str, tooltip: &str, theme: &Theme) -> egui::Response {
    let btn = egui::Button::new(
        RichText::new(label)
            .monospace()
            .size(10.0)
            .color(theme.text_muted),
    )
    .fill(Color32::from_rgba_unmultiplied(
        theme.bg_surface.r(),
        theme.bg_surface.g(),
        theme.bg_surface.b(),
        120,
    ))
    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(
        theme.border_frame.r(),
        theme.border_frame.g(),
        theme.border_frame.b(),
        120,
    )))
    .rounding(Rounding::same(theme.button_rounding.max(3.0)))
    .min_size(vec2(34.0, 18.0));
    let resp = ui.add(btn);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

fn hash_lyrics(lyrics: &SyncedLyrics) -> u64 {
    let mut hasher = DefaultHasher::new();
    lyrics.lines.len().hash(&mut hasher);
    lyrics.is_synced.hash(&mut hasher);
    lyrics.has_word_sync.hash(&mut hasher);
    lyrics.source.label().hash(&mut hasher);
    for line in &lyrics.lines {
        line.start_ms.hash(&mut hasher);
        line.text.hash(&mut hasher);
    }
    hasher.finish()
}

fn cached_romaji_lines(
    ui: &mut Ui,
    scroll_id: &str,
    hash: u64,
    lyrics: &SyncedLyrics,
) -> Arc<Vec<Option<String>>> {
    let cache_id = egui::Id::new(scroll_id).with("romaji_cache");
    if let Some(cached) = ui.data(|d| d.get_temp::<CachedRomajiMap>(cache_id)) {
        if cached.hash == hash {
            return cached.lines;
        }
    }
    let computed: Arc<Vec<Option<String>>> = Arc::new(
        lyrics
            .lines
            .iter()
            .map(|l| romaji::to_romaji_if_japanese(&l.text))
            .collect(),
    );
    ui.data_mut(|d| {
        d.insert_temp(
            cache_id,
            CachedRomajiMap {
                hash,
                lines: computed.clone(),
            },
        );
    });
    computed
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
        (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
        (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
        (a.a() as f32 * inv + b.a() as f32 * t).round() as u8,
    )
}

fn with_alpha_factor(c: Color32, factor: f32) -> Color32 {
    let a = ((c.a() as f32) * factor.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

// ── Shared Manual Lyrics Candidate Picker Modal ───────────────────────────

const LYRICS_PICKER_STATE_ID: &str = "eclipse_lyrics_candidate_picker_state";

#[derive(Clone, Default)]
struct LyricsPickerModalState {
    open: bool,
    opened_frame: Option<u64>,
    query: String,
    track_key: String,
    focus_input_once: bool,
}

pub fn is_lyrics_picker_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<LyricsPickerModalState>(egui::Id::new(LYRICS_PICKER_STATE_ID)))
        .is_some_and(|s| s.open)
}

pub fn close_lyrics_picker(ctx: &egui::Context) {
    let id = egui::Id::new(LYRICS_PICKER_STATE_ID);
    let mut state: LyricsPickerModalState = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    state.open = false;
    state.opened_frame = None;
    state.focus_input_once = false;
    ctx.data_mut(|d| d.insert_temp(id, state));
}

pub fn open_lyrics_picker(ctx: &egui::Context, player: &PlayerController) {
    let id = egui::Id::new(LYRICS_PICKER_STATE_ID);
    let mut state: LyricsPickerModalState = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let (track_key, default_query) = player
        .active_lyrics_target()
        .map(|(_, key, artist, title, album, _)| {
            let clean = sanitize_query(&artist, &title, &album).default_picker_query();
            (key, clean)
        })
        .unwrap_or_default();

    if state.track_key != track_key || state.query.trim().is_empty() {
        state.track_key = track_key;
        state.query = default_query;
    }
    state.open = true;
    state.opened_frame = Some(ctx.cumulative_pass_nr());
    state.focus_input_once = true;
    ctx.data_mut(|d| d.insert_temp(id, state));
    ctx.request_repaint();
}

fn format_mmss(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "--:--".to_string();
    }
    let total = secs.round() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn format_delta_secs(candidate_dur: Option<f64>, target_dur: f64) -> Option<(String, i64)> {
    let dur = candidate_dur?;
    if !dur.is_finite() || !target_dur.is_finite() || target_dur <= 0.0 {
        return None;
    }
    let delta = (dur - target_dur).round() as i64;
    let label = if delta == 0 {
        "0s".to_string()
    } else if delta > 0 {
        format!("+{delta}s")
    } else {
        format!("{delta}s")
    };
    Some((label, delta))
}

/// Renders the restrained dark Liquid Glass manual lyrics candidate picker modal
/// on `Order::Foreground` so it works identically from both normal and fullscreen views.
pub fn render_lyrics_picker_modal(
    ctx: &egui::Context,
    player: &mut PlayerController,
    theme: &Theme,
) {
    let id = egui::Id::new(LYRICS_PICKER_STATE_ID);
    let mut state: LyricsPickerModalState = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if !state.open {
        return;
    }

    let allow_dismiss = state
        .opened_frame
        .is_none_or(|f| ctx.cumulative_pass_nr() > f);

    if allow_dismiss && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        state.open = false;
        state.opened_frame = None;
        state.focus_input_once = false;
        ctx.data_mut(|d| d.insert_temp(id, state));
        return;
    }

    let active_target = player.active_lyrics_target();
    let (active_key, active_artist, active_title, active_album, active_dur) = active_target
        .map(|(_, k, a, t, alb, d)| (k, a, t, alb, d))
        .unwrap_or_default();

    if state.track_key != active_key && !active_key.is_empty() {
        state.track_key = active_key;
        state.query = sanitize_query(&active_artist, &active_title, &active_album)
            .default_picker_query();
    }

    let screen_rect = ctx.screen_rect();
    let palette = theme.bento_palette();
    let mut close_modal = false;
    let mut trigger_search: Option<String> = None;
    let mut trigger_retry = false;
    let mut picked_candidate: Option<LrclibCandidate> = None;

    let display_candidates: &[LrclibCandidate] = player
        .manual_search_candidates
        .as_deref()
        .unwrap_or(&player.auto_lookup_candidates);
    let showing_manual = player.manual_search_candidates.is_some();

    egui::Area::new(egui::Id::new("eclipse_lyrics_picker_modal_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen_rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            let scrim_resp = ui.allocate_rect(screen_rect, Sense::click());
            ui.painter()
                .rect_filled(screen_rect, Rounding::ZERO, Color32::from_black_alpha(152));

            let card_w = 500.0_f32.min(screen_rect.width() - 32.0).max(320.0_f32);
            let card_max_h = 520.0_f32.min(screen_rect.height() - 48.0).max(280.0_f32);
            let card_x = screen_rect.min.x + (screen_rect.width() - card_w) * 0.5_f32;
            let card_y = screen_rect.min.y
                + ((screen_rect.height() - card_max_h) * 0.38_f32).max(20.0_f32);
            let card_rect = Rect::from_min_size(pos2(card_x, card_y), vec2(card_w, card_max_h));

            let card_bg = Color32::from_rgba_unmultiplied(
                palette.bg_card.r(),
                palette.bg_card.g(),
                palette.bg_card.b(),
                244,
            );
            let card_stroke = Stroke::new(1.0_f32, Color32::from_white_alpha(28));
            let card_shadow = egui::epaint::Shadow {
                offset: vec2(0.0, 12.0),
                blur: 28.0,
                spread: 0.0,
                color: Color32::from_black_alpha(150),
            };
            let card_frame = egui::Frame::none()
                .fill(card_bg)
                .rounding(Rounding::same(14.0))
                .stroke(card_stroke)
                .shadow(card_shadow)
                .inner_margin(egui::Margin::same(16.0));

            let mut actual_card_rect = card_rect;
            ui.allocate_new_ui(
                egui::UiBuilder::new()
                    .max_rect(card_rect)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    let frame_resp = card_frame.show(ui, |ui| {
                        ui.set_width(card_w - 32.0);
                        ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

                        // 1. Header
                        ui.horizontal(|ui| {
                            let (icon_box, _) =
                                ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            paint_icon(
                                ui.painter(),
                                Icon::Search,
                                icon_box,
                                readable_accent_fg(palette.accent, palette.bg_card),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Match Lyrics")
                                    .size(15.0)
                                    .color(palette.text_primary)
                                    .strong(),
                            );

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (close_rect, close_resp) =
                                    ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                                if close_resp.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    ui.painter().rect_filled(
                                        close_rect,
                                        Rounding::same(7.0),
                                        palette.bg_card_hover,
                                    );
                                }
                                paint_icon(
                                    ui.painter(),
                                    Icon::Close,
                                    Rect::from_center_size(close_rect.center(), vec2(13.0, 13.0)),
                                    if close_resp.hovered() {
                                        palette.text_primary
                                    } else {
                                        palette.text_secondary
                                    },
                                );
                                if close_resp.on_hover_text("Close (Esc)").clicked() {
                                    close_modal = true;
                                }
                            });
                        });

                        // Track context line
                        if !active_title.trim().is_empty() {
                            let track_meta = if !active_artist.trim().is_empty() {
                                format!(
                                    "{} \u{00B7} {} \u{00B7} {}",
                                    active_title.trim(),
                                    active_artist.trim(),
                                    format_mmss(active_dur)
                                )
                            } else {
                                format!("{} \u{00B7} {}", active_title.trim(), format_mmss(active_dur))
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(track_meta)
                                        .size(11.5)
                                        .color(palette.text_muted),
                                )
                                .truncate(),
                            );
                        }

                        // 2. Editable Search Input + Submit + Retry
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let search_btn_w = 72.0_f32;
                            let retry_btn_w = 30.0_f32;
                            let input_w = (ui.available_width() - search_btn_w - retry_btn_w - 16.0)
                                .max(120.0);

                            let mut enter_pressed = false;
                            let input_id = egui::Id::new("eclipse_lyrics_picker_query_input");
                            let is_focused = ui.memory(|m| m.has_focus(input_id));
                            let input_stroke = if is_focused {
                                Stroke::new(1.25_f32, palette.accent)
                            } else {
                                Stroke::new(1.0_f32, Color32::from_white_alpha(24))
                            };

                            egui::Frame::none()
                                .fill(palette.bg_sidebar)
                                .rounding(Rounding::same(8.0))
                                .stroke(input_stroke)
                                .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                                .show(ui, |ui| {
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut state.query)
                                            .id(input_id)
                                            .hint_text("Title or Artist (e.g. Kaikai Kitan)...")
                                            .desired_width(input_w - 20.0)
                                            .text_color(palette.text_primary)
                                            .frame(false),
                                    );
                                    if state.focus_input_once {
                                        resp.request_focus();
                                        state.focus_input_once = false;
                                    }
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        enter_pressed = true;
                                    }
                                });

                            let search_btn = egui::Button::new(
                                RichText::new("Search")
                                    .color(contrast_text_for(palette.accent))
                                    .size(12.5)
                                    .strong(),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(8.0))
                            .min_size(vec2(search_btn_w, 30.0));

                            let search_resp = ui.add_enabled(!player.is_searching_lyrics, search_btn);
                            if search_resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            if (search_resp.clicked() || enter_pressed)
                                && !state.query.trim().is_empty()
                            {
                                trigger_search = Some(state.query.trim().to_string());
                            }

                            let (retry_rect, retry_resp) = ui.allocate_exact_size(
                                vec2(retry_btn_w, 30.0),
                                Sense::click(),
                            );
                            if retry_resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            ui.painter().rect_filled(
                                retry_rect,
                                Rounding::same(8.0),
                                if retry_resp.hovered() {
                                    palette.bg_card_hover
                                } else {
                                    palette.bg_sidebar
                                },
                            );
                            ui.painter().rect_stroke(
                                retry_rect,
                                Rounding::same(8.0),
                                Stroke::new(1.0_f32, Color32::from_white_alpha(20)),
                            );
                            paint_icon(
                                ui.painter(),
                                Icon::Refresh,
                                Rect::from_center_size(retry_rect.center(), vec2(14.0, 14.0)),
                                if retry_resp.hovered() {
                                    palette.text_primary
                                } else {
                                    palette.text_secondary
                                },
                            );
                            if retry_resp
                                .on_hover_text("Retry automatic LRCLIB lookup")
                                .clicked()
                                && !player.is_loading_lyrics
                            {
                                trigger_retry = true;
                            }
                        });

                        // Subtle divider
                        let (div_rect, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 1.0),
                            Sense::hover(),
                        );
                        ui.painter()
                            .rect_filled(div_rect, Rounding::ZERO, Color32::from_white_alpha(18));

                        // 3. Body: Loading / Error / Candidate List
                        if player.is_searching_lyrics || player.is_applying_lyrics_candidate {
                            ui.add_space(28.0);
                            ui.vertical_centered(|ui| {
                                let (ic_rect, _) =
                                    ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                                paint_icon(
                                    ui.painter(),
                                    Icon::Refresh,
                                    ic_rect,
                                    readable_accent_fg(palette.accent, palette.bg_card),
                                );
                                ui.add_space(8.0);
                                let msg = if player.is_applying_lyrics_candidate {
                                    "Fetching selected lyrics..."
                                } else {
                                    "Searching LRCLIB..."
                                };
                                ui.label(
                                    RichText::new(msg).size(13.0).color(palette.text_secondary),
                                );
                            });
                            ui.add_space(28.0);
                        } else if let Some(ref err) =
                            player.manual_search_error.as_ref().or(player.lyrics_pick_error.as_ref())
                        {
                            ui.add_space(16.0);
                            ui.vertical_centered(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("Lookup failed: {err}"))
                                            .size(12.5)
                                            .color(Color32::from_rgb(248, 113, 113)),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Check your query or network connection and try again.")
                                        .size(11.5)
                                        .color(palette.text_muted),
                                );
                            });
                            ui.add_space(16.0);
                        } else if display_candidates.is_empty() {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                let heading = if showing_manual {
                                    "No matching lyrics found on LRCLIB."
                                } else {
                                    "No cached candidates for this track yet."
                                };
                                ui.label(
                                    RichText::new(heading)
                                        .size(13.0)
                                        .color(palette.text_secondary)
                                        .strong(),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "Try searching by a shorter title, romaji spelling, or artist name.",
                                    )
                                    .size(11.5)
                                    .color(palette.text_muted),
                                );
                                if !state.query.trim().is_empty() {
                                    ui.add_space(12.0);
                                    let btn = egui::Button::new(
                                        RichText::new("Search LRCLIB")
                                            .size(12.0)
                                            .color(palette.text_primary),
                                    )
                                    .fill(palette.bg_sidebar)
                                    .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(22)))
                                    .rounding(Rounding::same(8.0))
                                    .min_size(vec2(120.0, 28.0));
                                    if ui.add(btn).clicked() {
                                        trigger_search = Some(state.query.trim().to_string());
                                    }
                                }
                            });
                            ui.add_space(24.0);
                        } else {
                            let list_header = if showing_manual {
                                format!("{} search results", display_candidates.len().min(MAX_PICKER_CANDIDATES))
                            } else {
                                format!(
                                    "{} ranked matches from lookup",
                                    display_candidates.len().min(MAX_PICKER_CANDIDATES)
                                )
                            };
                            ui.label(
                                RichText::new(list_header)
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );

                            let scroll_max_h = (card_max_h - 190.0).max(140.0);
                            ScrollArea::vertical()
                                .id_salt("eclipse_lyrics_picker_candidates_scroll")
                                .max_height(scroll_max_h)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing = vec2(0.0, 6.0);

                                    for cand in display_candidates.iter().take(MAX_PICKER_CANDIDATES)
                                    {
                                        let row_resp = render_candidate_row(
                                            ui,
                                            cand,
                                            active_dur,
                                            &palette,
                                        );
                                        if row_resp.clicked() {
                                            picked_candidate = Some(cand.clone());
                                        }
                                    }
                                });
                        }
                    });
                    actual_card_rect = frame_resp.response.rect;
                },
            );

            if allow_dismiss
                && scrim_resp.clicked()
                && scrim_resp
                    .interact_pointer_pos()
                    .is_none_or(|p| !actual_card_rect.contains(p))
            {
                close_modal = true;
            }
        });

    if let Some(q) = trigger_search {
        player.search_lyrics_candidates(&q);
    }
    if trigger_retry {
        let _ = player.refetch_lyrics_for_current();
        close_modal = true;
    }
    if let Some(cand) = picked_candidate {
        player.select_lyrics_candidate(cand);
        close_modal = true;
    }

    if close_modal {
        state.open = false;
        state.opened_frame = None;
        state.focus_input_once = false;
    }
    ctx.data_mut(|d| d.insert_temp(id, state));
}

fn render_candidate_row(
    ui: &mut Ui,
    cand: &LrclibCandidate,
    target_duration: f64,
    palette: &crate::ui::BentoPalette,
) -> egui::Response {
    let row_w = ui.available_width();
    let row_h = 48.0_f32;
    let (rect, resp) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let parent_clip = ui.clip_rect();
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let bg = if hovered {
        palette.bg_card_hover
    } else {
        palette.bg_sidebar
    };
    let stroke = if hovered {
        Stroke::new(1.0_f32, palette.accent)
    } else {
        Stroke::new(1.0_f32, Color32::from_white_alpha(14))
    };
    ui.painter().rect_filled(rect, Rounding::same(8.0), bg);
    ui.painter().rect_stroke(rect, Rounding::same(8.0), stroke);

    // Right side: monochrome pill + duration & signed delta
    let (pill_label, pill_bg, pill_fg) = if cand.has_synced_lyrics {
        (
            "Synced",
            palette.accent_soft,
            readable_accent_fg(palette.accent, bg),
        )
    } else if cand.has_plain_lyrics {
        ("Plain", palette.bg_card, palette.text_secondary)
    } else if cand.instrumental {
        ("Instrumental", palette.bg_card, palette.text_muted)
    } else {
        ("Empty", palette.bg_card, palette.text_muted)
    };

    let pill_font = FontId::proportional(10.5);
    let pill_galley = ui
        .painter()
        .layout_no_wrap(pill_label.to_string(), pill_font, pill_fg);
    let pill_size = pill_galley.size() + vec2(12.0, 6.0);
    let pill_rect = Rect::from_min_size(
        pos2(
            rect.max.x - 10.0 - pill_size.x,
            rect.center().y - pill_size.y * 0.5,
        ),
        pill_size,
    );
    ui.painter()
        .rect_filled(pill_rect, Rounding::same(6.0), pill_bg);
    ui.painter().rect_stroke(
        pill_rect,
        Rounding::same(6.0),
        Stroke::new(1.0_f32, Color32::from_white_alpha(18)),
    );
    ui.painter().galley(
        pos2(
            pill_rect.center().x - pill_galley.size().x * 0.5,
            pill_rect.center().y - pill_galley.size().y * 0.5,
        ),
        pill_galley,
        pill_fg,
    );

    let dur_text = cand
        .duration
        .map(format_mmss)
        .unwrap_or_else(|| "--:--".to_string());
    let delta_opt = format_delta_secs(cand.duration, target_duration);
    let dur_font = FontId::monospace(11.0);
    let dur_galley = ui
        .painter()
        .layout_no_wrap(dur_text, dur_font.clone(), palette.text_secondary);

    let mut right_edge = pill_rect.min.x - 10.0;
    if let Some((delta_str, delta_secs)) = delta_opt {
        let delta_col = if delta_secs.abs() <= 5 {
            palette.text_secondary
        } else if delta_secs.abs() <= 30 {
            palette.text_muted
        } else {
            Color32::from_rgb(230, 178, 92)
        };
        let delta_galley = ui.painter().layout_no_wrap(delta_str, dur_font, delta_col);
        let meta_w = dur_galley.size().x.max(delta_galley.size().x);
        let dur_pos = pos2(
            right_edge - dur_galley.size().x,
            rect.min.y + 9.0,
        );
        let delta_pos = pos2(
            right_edge - delta_galley.size().x,
            rect.min.y + 25.0,
        );
        ui.painter().galley(dur_pos, dur_galley, palette.text_secondary);
        ui.painter().galley(delta_pos, delta_galley, delta_col);
        right_edge -= meta_w + 10.0;
    } else {
        let dur_w = dur_galley.size().x;
        ui.painter().galley(
            pos2(right_edge - dur_w, rect.center().y - dur_galley.size().y * 0.5),
            dur_galley,
            palette.text_secondary,
        );
        right_edge -= dur_w + 10.0;
    }

    // Left side: Title + Artist · Album (omitting empty album)
    let text_left = rect.min.x + 12.0;
    let text_max_w = (right_edge - text_left).max(60.0);
    let text_clip = parent_clip.intersect(Rect::from_min_max(
        pos2(text_left, rect.min.y),
        pos2(right_edge, rect.max.y),
    ));

    let title_str = cand.display_title();
    let sub_str = match cand
        .album_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(album) if !cand.artist_name.trim().is_empty() => {
            format!("{} \u{00B7} {}", cand.artist_name.trim(), album)
        }
        Some(album) => album.to_string(),
        None => cand.artist_name.trim().to_string(),
    };

    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                pos2(text_left, rect.min.y + 7.0),
                vec2(text_max_w, row_h - 12.0),
            ))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_clip_rect(text_clip);
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(title_str)
                        .size(13.0)
                        .color(palette.text_primary)
                        .strong(),
                )
                .truncate()
                .selectable(false),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(sub_str)
                        .size(11.0)
                        .color(palette.text_muted),
                )
                .truncate()
                .selectable(false),
            );
        },
    );

    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::parser::{parse_lyrics, LyricsSource};

    #[test]
    fn smooth_clock_interpolates_coarse_ticks_and_resets_on_track_change() {
        let mut clock = SmoothPlaybackClock::default();
        assert_eq!(clock.sample(1000, true, 10.0, 1), 1000);
        // Same engine tick 80ms later -> interpolated smoothly
        assert_eq!(clock.sample(1000, true, 10.08, 1), 1080);
        // Paused -> stops interpolating
        assert_eq!(clock.sample(1000, false, 10.20, 1), 1000);
        // Track change -> resets
        assert_eq!(clock.sample(0, true, 10.25, 2), 0);
    }

    #[test]
    fn word_color_eases_across_110ms_window() {
        let word = LyricWord {
            start_ms: 1_000,
            end_ms: 1_500,
            text: "glow ".to_string(),
        };
        let upcoming = Color32::from_rgba_unmultiplied(120, 120, 120, 150);
        let sung = Color32::from_rgb(255, 255, 255);
        let active = Color32::from_rgb(255, 220, 140);

        assert_eq!(compute_word_color(&word, 999, upcoming, sung, active), upcoming);
        let mid = compute_word_color(&word, 1_055, upcoming, sung, active);
        assert!(mid.r() > upcoming.r() && mid.r() < active.r());
        assert_eq!(compute_word_color(&word, 1_150, upcoming, sung, active), active);
        assert_eq!(compute_word_color(&word, 1_500, upcoming, sung, active), sung);
    }

    #[test]
    fn renders_word_synced_lyrics_without_panicking() {
        let raw = "[00:01.00] First line words\n[00:05.00] Second line";
        let synced = parse_lyrics(raw, LyricsSource::LocalLrc);
        let theme = Theme::from_name("Eclipse", None);
        let ctx = egui::Context::default();
        let mut out_action = None;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                out_action = render_lyrics_view(
                    ui,
                    "test_lyrics_view",
                    &synced,
                    1_500,
                    true,
                    &theme,
                    LyricsViewConfig {
                        alignment: Align::Center,
                        show_active_bar: true,
                        ..Default::default()
                    },
                );
            });
        });
        assert!(out_action.is_none());
    }

    #[test]
    fn test_lyric_distance_opacity_strictly_monotonic() {
        assert!((lyric_distance_opacity(0) - 1.0).abs() < f32::EPSILON);
        for d in 0..8 {
            let cur = lyric_distance_opacity(d);
            let next = lyric_distance_opacity(d + 1);
            assert!(
                cur > next,
                "Expected strictly monotonic fade: dist {d} ({cur}) > dist {} ({next})",
                d + 1
            );
        }
        assert!(lyric_distance_opacity(8) > 0.0);
    }

    #[test]
    fn picker_modal_clips_scrolled_candidate_text_inside_card() {
        let ctx = egui::Context::default();
        let cfg = crate::config::AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let theme = Theme::default();

        player.manual_search_candidates = Some(
            (1..=20)
                .map(|i| LrclibCandidate {
                    id: i,
                    track_name: format!("Candidate Track {i}"),
                    artist_name: "Coldplay".to_string(),
                    album_name: Some(format!("Album {i}")),
                    duration: Some(267.0),
                    instrumental: false,
                    has_word_sync: false,
                    has_plain_lyrics: true,
                    has_synced_lyrics: true,
                    has_lyricsfile: false,
                    full_record: None,
                })
                .collect(),
        );
        open_lyrics_picker(&ctx, &player);

        fn has_text_shape(shape: &egui::Shape) -> bool {
            match shape {
                egui::Shape::Text(_) => true,
                egui::Shape::Vec(items) => items.iter().any(has_text_shape),
                _ => false,
            }
        }

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            out = ctx.run(raw, |ctx| {
                render_lyrics_picker_modal(ctx, &mut player, &theme);
            });
        }

        let card_max_h = 520.0_f32;
        let card_y = (screen.height() - card_max_h) * 0.38_f32;
        let card_bottom = card_y + card_max_h;

        let mut checked_text_shapes = 0usize;
        for clipped in &out.shapes {
            if has_text_shape(&clipped.shape) {
                let visible = clipped
                    .shape
                    .visual_bounding_rect()
                    .intersect(clipped.clip_rect);
                if visible.is_positive() {
                    checked_text_shapes += 1;
                    assert!(
                        visible.min.y >= card_y - 1.0 && visible.max.y <= card_bottom + 1.0,
                        "Visible picker text rect {visible:?} escaped modal vertical bounds [{card_y}, {card_bottom}]",
                    );
                }
            }
        }
        assert!(checked_text_shapes > 0, "Expected picker modal to paint candidate text");
    }
}
