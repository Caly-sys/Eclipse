//! Persistent Right-Hand Inspector Panel for Eclipse.
//!
//! Provides a dedicated dark-glass inspector panel displaying the currently
//! playing track card, segmented tab switcher (Queue, Lyrics, Details), and
//! rich interactive bodies for upcoming queue tracks, synchronized lyrics,
//! and complete audio stream/file technical metadata.
//!
//! 100% pure vector graphics - ZERO Unicode emojis.
//! Zero-panic guarantee - NO unwrap() or expect() calls.

use crate::audio::PlayerController;
use crate::library::format_time_secs;
use crate::streams::controller::StreamController;
use crate::ui::art::AlbumArtManager;
use crate::ui::bento_theme::BentoPalette;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::lyrics_view::{
    player_lyrics_has_romaji, render_player_lyrics, LyricsViewAction, LyricsViewConfig,
};
use crate::ui::bento_player_bar::current_playback_time;
use crate::ui::theme::Theme;
use egui::{pos2, vec2, Color32, Rect, RichText, Rounding, ScrollArea, Stroke};

// ============================================================================
// Feishin Matte-Slate Design Tokens
// ============================================================================

/// Matte-slate bar background (#12151A)
pub const BG_BAR: Color32 = Color32::from_rgb(18, 21, 26);

/// Matte-slate sidebar & inspector background (#161A20)
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(22, 26, 32);

/// Central content area background (#1D2129)
pub const BG_CENTER: Color32 = Color32::from_rgb(29, 33, 41);

/// Elevated card sub-surface (#252A34)
pub const BG_CARD: Color32 = Color32::from_rgb(37, 42, 52);

/// Interactive hover highlight (#2F3542)
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(47, 53, 66);

/// Seam & panel divider dark line (#262B35)
pub const SEAM_DARK: Color32 = Color32::from_rgb(38, 43, 53);

/// Primary vibrant brand accent (#9C6CFF)
pub const ACCENT_PRIMARY: Color32 = Color32::from_rgb(156, 108, 255);

/// Soft accent pill tint for active tabs and selections (rgba: 156, 108, 255, 34)
pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(59, 39, 102, 34);

/// High-contrast crisp primary text (#F0F2F6)
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(240, 242, 246);

/// Secondary text for subtitles and metadata (#A8AEBC)
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(168, 174, 188);

/// Muted secondary text for artists, album names, and keys (#767C8A)
pub const TEXT_MUTED: Color32 = Color32::from_rgb(118, 124, 138);

/// Faint text and subtle details (#565C69)
pub const TEXT_FAINT: Color32 = Color32::from_rgb(86, 92, 105);

// Lyric-specific color tokens
/// Active lyric row background tint (rgba: 156, 108, 255, 26)
pub const LYRIC_ACTIVE_BG: Color32 = Color32::from_rgba_premultiplied(52, 33, 90, 26);

/// Inactive upcoming lyrics (#B0B6C4)
pub const LYRIC_UPCOMING: Color32 = Color32::from_rgb(176, 182, 196);

/// Inactive past lyrics (#707684)
pub const LYRIC_PAST: Color32 = Color32::from_rgb(112, 118, 132);

// Backward-compatibility aliases
pub const BG_PANEL: Color32 = BG_SIDEBAR;
pub const ACCENT_PURPLE: Color32 = ACCENT_PRIMARY;
pub const ACCENT_PURPLE_SOFT: Color32 = ACCENT_SOFT;
pub const BORDER_HAIRLINE: Color32 = Color32::TRANSPARENT;

// Hi-Res Badge Tokens (Dark Amber-Gold Glass)
pub const BADGE_HIRES_BG: Color32 = Color32::from_rgba_premultiplied(101, 78, 21, 36);
pub const BADGE_HIRES_BORDER: Color32 = Color32::from_rgba_premultiplied(205, 162, 54, 170);
pub const BADGE_HIRES_TEXT: Color32 = Color32::from_rgb(255, 224, 130);

// Standard Lossless Badge Tokens (Purple Glass)
pub const BADGE_LOSSLESS_BG: Color32 = Color32::from_rgba_premultiplied(59, 39, 102, 34);
pub const BADGE_LOSSLESS_BORDER: Color32 = Color32::from_rgba_premultiplied(118, 81, 196, 140);
pub const BADGE_LOSSLESS_TEXT: Color32 = Color32::from_rgb(220, 200, 255);

// Spacing & Corner Radii
pub const BENTO_RADIUS: f32 = 12.0_f32;
pub const CARD_RADIUS: f32 = 8.0_f32;
pub const ART_RADIUS: f32 = 8.0_f32;
pub const RIGHT_INSPECTOR_WIDTH: f32 = 310.0_f32;

/// Active tab in the inspector panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Queue,
    Lyrics,
    Details,
}

/// Action dispatched by interactive elements inside the right inspector.
#[derive(Debug, Clone, PartialEq)]
pub enum InspectorAction {
    None,
    SeekTo(f64),
    PlayUpcomingIndex(usize),
    ToggleFavorite(i64),
    OpenFullscreen,
    SearchLyricsOnline,
}

/// Context borrowing necessary player, streaming, artwork, and theme subsystems.
pub struct InspectorContext<'a> {
    pub player: &'a mut PlayerController,
    pub stream_controller: Option<&'a StreamController>,
    pub art_manager: &'a mut AlbumArtManager,
    pub theme: &'a Theme,
    pub active_tab: InspectorTab,
    pub ascii_style: crate::config::AsciiStyle,
}

/// Truncate string to `max_chars` with ASCII ellipsis if longer.
#[cfg(test)]
fn truncate_str(s: &str, max_chars: usize) -> String {
    if max_chars <= 3 {
        return s.chars().take(max_chars).collect();
    }
    if s.chars().count() > max_chars {
        let truncated: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{truncated}...")
    } else {
        s.to_string()
    }
}

/// Truncate string cleanly using actual painted pixel width (safe for wide CJK/emoji glyphs).
fn truncate_to_width(ui: &egui::Ui, s: &str, font_id: &egui::FontId, max_w: f32) -> String {
    let color = Color32::WHITE;
    if ui.painter().layout_no_wrap(s.to_string(), font_id.clone(), color).size().x <= max_w {
        return s.to_string();
    }
    let ellipsis = "...";
    let ell_w = ui.painter().layout_no_wrap(ellipsis.to_string(), font_id.clone(), color).size().x;
    let budget = (max_w - ell_w).max(0.0);
    let mut out = String::new();
    for ch in s.chars() {
        out.push(ch);
        if ui.painter().layout_no_wrap(out.clone(), font_id.clone(), color).size().x > budget {
            out.pop();
            break;
        }
    }
    if out.is_empty() {
        ellipsis.to_string()
    } else {
        format!("{out}{ellipsis}")
    }
}

/// Format raw byte count into human-readable memory size.
fn format_file_size(bytes: u64) -> String {
    if bytes == 0 {
        return "-".to_string();
    }
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;

    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

/// Render a compact audio quality badge (Amber-Gold for Hi-Res, Soft Purple for Lossless, dark for Lossy).
#[allow(dead_code)]
fn render_quality_badge(
    ui: &mut egui::Ui,
    label: &str,
    is_hires: bool,
    is_lossless: bool,
) {
    let (bg, border_color, text_color) = if is_hires {
        (BADGE_HIRES_BG, Some(BADGE_HIRES_BORDER), BADGE_HIRES_TEXT)
    } else if is_lossless {
        (BADGE_LOSSLESS_BG, Some(BADGE_LOSSLESS_BORDER), BADGE_LOSSLESS_TEXT)
    } else {
        (
            BG_CARD,
            None,
            TEXT_MUTED,
        )
    };

    ui.scope(|ui| {
        let padding = vec2(6.0_f32, 2.0_f32);
        let font_id = egui::FontId::proportional(10.0_f32);
        let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, text_color);
        let desired_size = galley.size() + padding * 2.0_f32;
        let (rect, _) = ui.allocate_exact_size(desired_size, egui::Sense::hover());

        ui.painter().rect_filled(rect, Rounding::same(5.0_f32), bg);
        if let Some(border) = border_color {
            ui.painter().rect_stroke(rect, Rounding::same(5.0_f32), Stroke::new(1.0_f32, border));
        }
        ui.painter().galley(rect.min + padding, galley, text_color);
    });
}

/// Render a single scannable key-value row in the details view.
fn render_details_row(ui: &mut egui::Ui, key: &str, val: &str, bg_tint: bool, palette: &BentoPalette) {
    let row_height = 24.0_f32;
    let avail_w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, row_height), egui::Sense::hover());

    if bg_tint {
        ui.painter().rect_filled(
            rect,
            Rounding::same(4.0_f32),
            Color32::from_rgba_unmultiplied(palette.bg_card.r(), palette.bg_card.g(), palette.bg_card.b(), 90),
        );
    }
    if resp.hovered() {
        ui.painter().rect_filled(
            rect,
            Rounding::same(4.0_f32),
            palette.bg_card_hover,
        );
    }

    let key_w = 90.0_f32;
    let text_pad_y = (row_height - 14.0_f32) * 0.5_f32;

    // Key label (palette.text_muted, 11.5px)
    let key_galley = ui.painter().layout_no_wrap(
        key.to_string(),
        egui::FontId::proportional(11.5_f32),
        palette.text_muted,
    );
    ui.painter().galley(pos2(rect.min.x + 6.0_f32, rect.min.y + text_pad_y), key_galley, palette.text_muted);

    // Value label (palette.text_primary, 12.0px)
    let val_x = rect.min.x + key_w + 4.0_f32;
    let val_max_w = (rect.max.x - val_x - 6.0_f32).max(10.0_f32);
    let val_font = egui::FontId::proportional(12.0_f32);
    let val_truncated = truncate_to_width(ui, val, &val_font, val_max_w);
    let val_galley = ui.painter().layout_no_wrap(
        val_truncated.clone(),
        val_font,
        palette.text_primary,
    );
    ui.painter().galley(pos2(val_x, rect.min.y + text_pad_y), val_galley, palette.text_primary);

    if val_truncated != val {
        resp.on_hover_text(val);
    }
}

/// Render the Top Section: Now Playing Card with clipped square artwork, titles, and quality badge.
fn render_now_playing_card(
    ui: &mut egui::Ui,
    ctx: &mut InspectorContext,
    palette: &BentoPalette,
) -> InspectorAction {
    let mut action = InspectorAction::None;
    let avail_w = ui.available_width();

    let current_local = ctx.player.current_track().cloned();
    let current_stream = ctx.player.active_stream_track.clone();

    // 1. Cover Art (Large Square)
    let art_size = (avail_w - 16.0_f32).clamp(160.0_f32, 260.0_f32);
    let pad_x = ((avail_w - art_size) * 0.5_f32).max(0.0_f32);

    ui.horizontal(|ui| {
        ui.add_space(pad_x);
        let (art_rect, art_resp) = ui.allocate_exact_size(vec2(art_size, art_size), egui::Sense::click());

        // Artwork path: local track path or stream art_url/uri
        let art_path = current_local
            .as_ref()
            .map(|t| t.path.as_str())
            .or_else(|| {
                current_stream
                    .as_ref()
                    .and_then(|s| s.art_url.as_deref().or(Some(s.uri.as_str())))
            });

        let tex = art_path.and_then(|p| ctx.art_manager.get_or_load(ui.ctx(), p));

        // ALBUM ART CLIPPING RULE: Always render album art using
        // egui::Image::new(egui::load::SizedTexture::new(tex.id(), rect.size())).rounding(Rounding::same(ART_RADIUS))
        // painted at rect. Never paint raw unrounded images behind borders!
        let art_rounding = Rounding::same(ART_RADIUS);
        let mut painted_cover = false;
        if let Some(texture) = tex {
            let img = egui::Image::new(egui::load::SizedTexture::new(texture.id(), art_rect.size()))
                .rounding(art_rounding);
            img.paint_at(ui, art_rect);
            painted_cover = true;
        }

        if !painted_cover {
            ui.painter().rect_filled(art_rect, art_rounding, palette.bg_card);
            let disc_size = (art_size * 0.4_f32).max(24.0_f32);
            let disc_rect = Rect::from_center_size(art_rect.center(), vec2(disc_size, disc_size));
            paint_icon(ui.painter(), Icon::Disc, disc_rect, palette.text_muted);
        }

        // Hover overlay: darken slightly and show vector Expand icon (Stroke::NONE)
        if art_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(
                art_rect,
                art_rounding,
                Color32::from_rgba_premultiplied(0, 0, 0, 80),
            );
            let exp_size = (art_size * 0.16_f32).clamp(20.0_f32, 32.0_f32);
            let exp_rect = Rect::from_center_size(art_rect.center(), vec2(exp_size, exp_size));
            paint_icon(
                ui.painter(),
                Icon::Expand,
                exp_rect,
                Color32::from_rgba_premultiplied(255, 255, 255, 220),
            );
        }

        if art_resp.clicked() {
            action = InspectorAction::OpenFullscreen;
        }
        if ctx.ascii_style == crate::config::AsciiStyle::Subtle {
            let ascii_pal = crate::ui::ascii::AsciiPalette::from_theme(ctx.theme);
            crate::ui::ascii::paint_corner_brackets(ui.painter(), art_rect, &ascii_pal);
        }
        art_resp.on_hover_text("Click to enter Fullscreen mode");
    });

    ui.add_space(if ctx.ascii_style == crate::config::AsciiStyle::Subtle {
        11.0_f32
    } else {
        8.0_f32
    });

    // 2. Track Title, Artist, Album, and Quality Details
    let (title, artist, album, is_hires, _is_lossless, badge_label, fav_info) = if let Some(ref track) = current_local {
        (
            track.display_title().to_string(),
            track.display_artist().to_string(),
            track.display_album().to_string(),
            track.is_hires(),
            track.is_lossless(),
            track.quality_badge_text().to_string(),
            Some((track.id, track.favorite)),
        )
    } else if let Some(ref st) = current_stream {
        (
            st.title.clone(),
            st.artist.clone(),
            st.album.clone(),
            false,
            false,
            st.provider.to_uppercase(),
            st.local_track_id.map(|id| (id, false)),
        )
    } else {
        (
            "Nothing Playing".to_string(),
            "Select a track to play".to_string(),
            "-".to_string(),
            false,
            false,
            "IDLE".to_string(),
            None,
        )
    };

    // Title Row with Heart button (strictly width-bounded so wide CJK titles cannot widen panel)
    let heart_reserve = if fav_info.is_some() { 26.0_f32 } else { 0.0_f32 };
    let title_max_w = (avail_w - heart_reserve).max(60.0_f32);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(title_max_w, 20.0_f32),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_clip_rect(ui.max_rect());
                let title_label = ui.add(
                    egui::Label::new(
                        RichText::new(&title)
                            .size(14.5_f32)
                            .strong()
                            .color(palette.text_primary),
                    )
                    .truncate()
                    .selectable(false),
                );
                if title_label.hovered() {
                    title_label.on_hover_text(&title);
                }
            },
        );

        if let Some((track_id, is_fav)) = fav_info {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (heart_rect, heart_resp) = ui.allocate_exact_size(vec2(18.0_f32, 18.0_f32), egui::Sense::click());
                if heart_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if is_fav {
                    paint_icon(ui.painter(), Icon::Heart, heart_rect, palette.accent);
                } else {
                    paint_icon(
                        ui.painter(),
                        Icon::HeartOutline,
                        heart_rect,
                        if heart_resp.hovered() { palette.text_primary } else { palette.text_muted },
                    );
                }
                if heart_resp.clicked() {
                    action = InspectorAction::ToggleFavorite(track_id);
                }
            });
        }
    });

    ui.add_space(2.0_f32);

    // Artist and Album subtitle
    let artist_album = if album == "-" || album.is_empty() {
        artist.clone()
    } else {
        format!("{} • {}", artist, album)
    };
    ui.allocate_ui_with_layout(
        vec2(avail_w.max(60.0_f32), 16.0_f32),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_clip_rect(ui.max_rect());
            let sub_label = ui.add(
                egui::Label::new(
                    RichText::new(&artist_album)
                        .size(12.0_f32)
                        .color(palette.text_secondary),
                )
                .truncate()
                .selectable(false),
            );
            if sub_label.hovered() {
                sub_label.on_hover_text(&artist_album);
            }
        },
    );

    ui.add_space(6.0_f32);

    // Audio Quality Badge
    crate::ui::bento_theme::quality_badge_pill_on(ui, &badge_label, is_hires, palette, palette.bg_sidebar);

    action
}

/// Render the Middle Section: Segmented 3-Tab Switcher (Queue, Lyrics, Details).
fn render_tab_switcher(ui: &mut egui::Ui, active_tab: InspectorTab, palette: &BentoPalette) -> InspectorTab {
    let mut selected = active_tab;
    let track_height = 32.0_f32;
    let track_width = ui.available_width();
    let (track_rect, _) = ui.allocate_exact_size(vec2(track_width, track_height), egui::Sense::hover());

    let track_rounding = Rounding::same(CARD_RADIUS);
    // Borderless palette.bg_card pill track (Stroke::NONE)
    ui.painter().rect_filled(track_rect, track_rounding, palette.bg_card);

    let tabs = [
        (InspectorTab::Queue, "Queue"),
        (InspectorTab::Lyrics, "Lyrics"),
        (InspectorTab::Details, "Details"),
    ];

    let pad = 2.0_f32;
    let inner_rect = track_rect.shrink(pad);
    let tab_width = inner_rect.width() / 3.0_f32;

    for (i, (tab, label)) in tabs.iter().enumerate() {
        let seg_rect = Rect::from_min_size(
            pos2(inner_rect.min.x + i as f32 * tab_width, inner_rect.min.y),
            vec2(tab_width, inner_rect.height()),
        );
        let seg_resp = ui.interact(seg_rect, ui.id().with(("inspector_tab", i)), egui::Sense::click());
        let is_active = *tab == active_tab;
        let is_hovered = seg_resp.hovered();

        if seg_resp.clicked() {
            selected = *tab;
        }

        let seg_rounding = Rounding::same(6.0_f32);

        if is_active {
            // Active tab: palette.accent_soft with Stroke::NONE
            ui.painter().rect_filled(seg_rect, seg_rounding, palette.accent_soft);
        } else if is_hovered {
            // Hovered tab: palette.bg_card_hover with Stroke::NONE
            ui.painter().rect_filled(seg_rect, seg_rounding, palette.bg_card_hover);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let text_color = if is_active || is_hovered {
            palette.text_primary
        } else {
            palette.text_secondary
        };

        let font_id = if is_active {
            egui::FontId::proportional(12.0_f32)
        } else {
            egui::FontId::proportional(11.5_f32)
        };

        let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, text_color);
        let text_pos = pos2(
            seg_rect.center().x - galley.size().x * 0.5_f32,
            seg_rect.center().y - galley.size().y * 0.5_f32,
        );
        ui.painter().galley(text_pos, galley, text_color);
    }

    selected
}

/// Render the Queue tab content: "Up Next" header and compact upcoming track rows.
fn render_queue_tab(ui: &mut egui::Ui, ctx: &mut InspectorContext, palette: &BentoPalette) -> InspectorAction {
    let mut action = InspectorAction::None;
    let upcoming = ctx.player.peek_upcoming_tracks(20);

    // Header
    ui.horizontal(|ui| {
        ui.label(RichText::new("Up Next").size(13.5_f32).strong().color(palette.text_primary));
        ui.add_space(4.0_f32);

        let count_str = format!("{}", upcoming.len());
        let font_id = egui::FontId::proportional(10.5_f32);
        let galley = ui.painter().layout_no_wrap(count_str, font_id, palette.accent);
        let badge_size = galley.size() + vec2(10.0_f32, 3.0_f32);
        let (b_rect, _) = ui.allocate_exact_size(badge_size, egui::Sense::hover());
        ui.painter().rect_filled(b_rect, Rounding::same(10.0_f32), palette.accent_soft);
        ui.painter().galley(b_rect.min + vec2(5.0_f32, 1.5_f32), galley, palette.accent);
    });

    ui.add_space(6.0_f32);

    if upcoming.is_empty() {
        ui.add_space(30.0_f32);
        ui.vertical_centered(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(vec2(36.0_f32, 36.0_f32), egui::Sense::hover());
            paint_icon(ui.painter(), Icon::Disc, icon_rect, Color32::from_white_alpha(35));
            ui.add_space(10.0_f32);
            ui.label(
                RichText::new("Queue is empty. Add songs from your library.")
                    .size(12.5_f32)
                    .color(palette.text_muted),
            );
        });
        return action;
    }

    ui.spacing_mut().item_spacing = vec2(0.0_f32, 4.0_f32);

    for (idx, track) in upcoming.iter().enumerate() {
        let row_height = 42.0_f32;
        let row_w = ui.available_width();
        let (row_rect, row_resp) = ui.allocate_exact_size(
            vec2(row_w, row_height),
            egui::Sense::click(),
        );

        let is_hovered = row_resp.hovered();
        if is_hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            // Borderless row hover (Stroke::NONE)
            ui.painter().rect_filled(row_rect, Rounding::same(6.0_f32), palette.bg_card_hover);
        }

        if row_resp.clicked() {
            action = InspectorAction::PlayUpcomingIndex(idx);
        }

        // 1. Index # (1..N)
        let idx_str = format!("{}", idx + 1);
        let idx_galley = ui.painter().layout_no_wrap(
            idx_str,
            egui::FontId::proportional(11.0_f32),
            palette.text_muted,
        );
        let idx_pos = pos2(
            row_rect.min.x + 6.0_f32,
            row_rect.min.y + (row_height - idx_galley.size().y) * 0.5_f32,
        );
        ui.painter().galley(idx_pos, idx_galley, palette.text_muted);

        // 2. Mini Album Art (28x28)
        let mini_x = row_rect.min.x + 24.0_f32;
        let mini_art_rect = Rect::from_min_size(
            pos2(mini_x, row_rect.min.y + (row_height - 28.0_f32) * 0.5_f32),
            vec2(28.0_f32, 28.0_f32),
        );
        let mini_rounding = Rounding::same(5.0_f32);
        let mut painted_mini = false;
        if let Some(tex) = ctx.art_manager.get_or_load(ui.ctx(), &track.path) {
            let img = egui::Image::new(egui::load::SizedTexture::new(tex.id(), mini_art_rect.size()))
                .rounding(mini_rounding);
            img.paint_at(ui, mini_art_rect);
            painted_mini = true;
        }
        if !painted_mini {
            ui.painter().rect_filled(mini_art_rect, mini_rounding, palette.bg_card);
            let disc_r = mini_art_rect.shrink(6.0_f32);
            paint_icon(ui.painter(), Icon::Music, disc_r, Color32::from_white_alpha(40));
        }

        // 3. Duration on right
        let dur_str = format_time_secs(track.duration_secs);
        let dur_galley = ui.painter().layout_no_wrap(
            dur_str,
            egui::FontId::proportional(11.0_f32),
            palette.text_muted,
        );
        let dur_w = dur_galley.size().x;
        let dur_pos = pos2(
            row_rect.max.x - dur_w - 8.0_f32,
            row_rect.min.y + (row_height - dur_galley.size().y) * 0.5_f32,
        );
        ui.painter().galley(dur_pos, dur_galley, palette.text_muted);

        // 4. Title and Artist column
        let text_start_x = mini_x + 34.0_f32;
        let text_max_w = (row_rect.max.x - dur_w - text_start_x - 14.0_f32).max(20.0_f32);

        let title_font = egui::FontId::proportional(12.0_f32);
        let artist_font = egui::FontId::proportional(10.5_f32);
        let title_trunc = truncate_to_width(ui, track.display_title(), &title_font, text_max_w);
        let artist_trunc = truncate_to_width(ui, track.display_artist(), &artist_font, text_max_w);

        let title_galley = ui.painter().layout_no_wrap(
            title_trunc,
            title_font,
            palette.text_primary,
        );
        let artist_galley = ui.painter().layout_no_wrap(
            artist_trunc,
            artist_font,
            palette.text_muted,
        );

        let title_y = row_rect.min.y + 6.0_f32;
        let artist_y = row_rect.min.y + 22.0_f32;

        ui.painter().galley(pos2(text_start_x, title_y), title_galley, palette.text_primary);
        ui.painter().galley(pos2(text_start_x, artist_y), artist_galley, palette.text_muted);
    }

    action
}

/// Render the Lyrics tab content: Shared word-by-word lyrics viewer, Search LRCLIB button, and interactive seek-to.
fn render_lyrics_tab(ui: &mut egui::Ui, ctx: &mut InspectorContext, palette: &BentoPalette) -> InspectorAction {
    let mut action = InspectorAction::None;
    let has_romaji = player_lyrics_has_romaji(ui, "right_inspector_lyrics_scroll", ctx.player);

    // Header bar with compact Search LRCLIB pill button and optional quiet Feishin matte source badge
    ui.horizontal(|ui| {
        // Small Feishin matte source badge if lyrics are present
        if let Some(ref lrc) = ctx.player.lyrics {
            let source_text = if !lrc.source.trim().is_empty() {
                lrc.source.trim()
            } else if lrc.is_synced {
                "LRCLIB"
            } else {
                "Plain"
            };
            let badge_font = egui::FontId::proportional(11.0_f32);
            let badge_galley = ui.painter().layout_no_wrap(source_text.to_string(), badge_font, palette.text_secondary);
            let badge_size = badge_galley.size() + vec2(10.0_f32, 4.0_f32);
            let (b_rect, _) = ui.allocate_exact_size(badge_size, egui::Sense::hover());
            ui.painter().rect_filled(b_rect, Rounding::same(6.0_f32), palette.bg_card);
            ui.painter().rect_stroke(b_rect, Rounding::same(6.0_f32), Stroke::new(1.0_f32, palette.seam));
            ui.painter().galley(b_rect.min + vec2(5.0_f32, 2.0_f32), badge_galley, palette.text_secondary);
        } else if let Some(ref synced) = ctx.player.synced_lyrics {
            let source_text = synced.source.label();
            let badge_font = egui::FontId::proportional(11.0_f32);
            let badge_galley = ui.painter().layout_no_wrap(source_text.to_string(), badge_font, palette.text_secondary);
            let badge_size = badge_galley.size() + vec2(10.0_f32, 4.0_f32);
            let (b_rect, _) = ui.allocate_exact_size(badge_size, egui::Sense::hover());
            ui.painter().rect_filled(b_rect, Rounding::same(6.0_f32), palette.bg_card);
            ui.painter().rect_stroke(b_rect, Rounding::same(6.0_f32), Stroke::new(1.0_f32, palette.seam));
            ui.painter().galley(b_rect.min + vec2(5.0_f32, 2.0_f32), badge_galley, palette.text_secondary);
        }

        let has_synced = ctx
            .player
            .synced_lyrics
            .as_ref()
            .is_some_and(|s| s.is_synced && !s.is_empty())
            || ctx
                .player
                .lyrics
                .as_ref()
                .is_some_and(|l| l.is_synced && !l.lines.is_empty());

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let btn_text = if ctx.player.is_searching_lyrics {
                "Searching..."
            } else if has_synced {
                "Switch"
            } else {
                "Match Lyrics"
            };
            let btn_fg = crate::ui::theme::readable_accent_fg(palette.accent, palette.bg_sidebar);
            let font_id = egui::FontId::proportional(11.5_f32);
            let galley = ui.painter().layout_no_wrap(btn_text.to_string(), font_id, btn_fg);
            let btn_size = galley.size() + vec2(14.0_f32, 6.0_f32);
            let (btn_rect, btn_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
            let is_hovered = btn_resp.hovered();
            if is_hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let fill = if is_hovered {
                palette.bg_card_hover
            } else {
                palette.accent_soft
            };
            ui.painter().rect_filled(btn_rect, Rounding::same(10.0_f32), fill);
            let text_pos = pos2(
                btn_rect.center().x - galley.size().x * 0.5_f32,
                btn_rect.center().y - galley.size().y * 0.5_f32,
            );
            ui.painter().galley(text_pos, galley, if is_hovered { palette.text_primary } else { btn_fg });

            let btn_resp = btn_resp.on_hover_text("Match or switch LRCLIB lyrics");
            if btn_resp.clicked() && !ctx.player.is_searching_lyrics {
                action = InspectorAction::SearchLyricsOnline;
            }

            // Compact Romaji pill toggle button - ONLY rendered when track has Romaji lines
            let romaji_id = egui::Id::new("right_inspector_show_romaji");
            let mut show_romaji: bool = ui.data(|d| d.get_temp(romaji_id)).unwrap_or(true);

            if has_romaji {
                ui.add_space(4.0_f32);
                let r_font = egui::FontId::proportional(11.0_f32);
                let r_text = "Romaji";
                let r_color = if show_romaji { palette.accent } else { palette.text_muted };
                let r_galley = ui.painter().layout_no_wrap(r_text.to_string(), r_font, r_color);
                let r_size = r_galley.size() + vec2(12.0_f32, 6.0_f32);
                let (r_rect, r_resp) = ui.allocate_exact_size(r_size, egui::Sense::click());
                let r_hovered = r_resp.hovered();
                if r_hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let (r_fill, r_stroke) = if show_romaji {
                    (
                        Color32::from_rgba_premultiplied(palette.accent.r(), palette.accent.g(), palette.accent.b(), 35),
                        Stroke::new(1.0_f32, Color32::from_rgba_premultiplied(palette.accent.r(), palette.accent.g(), palette.accent.b(), 70)),
                    )
                } else {
                    (
                        if r_hovered { palette.bg_card_hover } else { palette.bg_card },
                        Stroke::new(1.0_f32, palette.seam),
                    )
                };
                ui.painter().rect_filled(r_rect, Rounding::same(6.0_f32), r_fill);
                ui.painter().rect_stroke(r_rect, Rounding::same(6.0_f32), r_stroke);
                let r_pos = pos2(
                    r_rect.center().x - r_galley.size().x * 0.5_f32,
                    r_rect.center().y - r_galley.size().y * 0.5_f32,
                );
                ui.painter().galley(r_pos, r_galley, r_color);
                let r_resp = r_resp.on_hover_text(if show_romaji { "Romaji sub-lines: ON (Click to hide)" } else { "Romaji sub-lines: OFF (Click to show)" });
                if r_resp.clicked() {
                    show_romaji = !show_romaji;
                    ui.data_mut(|d| d.insert_temp(romaji_id, show_romaji));
                }
            }
        });
    });

    ui.add_space(4.0_f32);
    let is_plain_only = ctx
        .player
        .lyrics
        .as_ref()
        .is_some_and(|l| !l.is_synced && !l.lines.is_empty() && !l.source.contains("Instrumental"));
    if is_plain_only {
        egui::Frame::none()
            .fill(palette.bg_card)
            .rounding(Rounding::same(8.0_f32))
            .stroke(Stroke::new(1.0_f32, palette.seam))
            .inner_margin(egui::Margin::symmetric(8.0_f32, 5.0_f32))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Plain lyrics").size(11.0_f32).color(palette.text_muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = egui::Button::new(
                            RichText::new("Match Synced")
                                .size(11.0_f32)
                                .color(crate::ui::theme::readable_accent_fg(palette.accent, palette.bg_card)),
                        )
                        .fill(palette.accent_soft)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(6.0_f32));
                        if ui.add(btn).clicked() {
                            action = InspectorAction::SearchLyricsOnline;
                        }
                    });
                });
            });
        ui.add_space(4.0_f32);
    }

    let romaji_id = egui::Id::new("right_inspector_show_romaji");
    let show_romaji: bool = ui.data(|d| d.get_temp(romaji_id)).unwrap_or(true);
    let (pos_secs, _) = current_playback_time(ctx.player, ctx.stream_controller);
    let pos_ms = (pos_secs * 1000.0).max(0.0) as u64;
    let is_playing = ctx.player.engine.is_playing() || ctx.player.is_stream_active();
    let view_cfg = LyricsViewConfig {
        font_size: (ctx.player.lyrics_font_size * 0.82).clamp(13.0, 20.0),
        line_spacing: 8.0,
        autoscroll: ctx.player.synced_autoscroll,
        word_sync_estimate: ctx.player.word_sync_estimate,
        show_romaji,
        alignment: egui::Align::LEFT,
        show_active_bar: true,
        show_offset_controls: true,
        global_offset_ms: ctx.player.global_lyrics_offset_ms,
        track_offset_ms: ctx.player.lyrics_offset_ms,
        max_width: None,
        ..Default::default()
    };

    match render_player_lyrics(
        ui,
        "right_inspector_lyrics_scroll",
        ctx.player,
        pos_ms,
        is_playing,
        ctx.theme,
        view_cfg,
    ) {
        Some(Ok(LyricsViewAction::SeekMs(ms))) => {
            action = InspectorAction::SeekTo(ms as f64 / 1000.0);
        }
        Some(Ok(LyricsViewAction::AdjustOffsetMs(delta))) => {
            ctx.player.adjust_lyrics_offset_ms(delta);
        }
        Some(Ok(LyricsViewAction::ResetOffset)) => {
            ctx.player.set_lyrics_offset_ms(0);
        }
        Some(Err(())) => {}
        None => {
            ui.add_space(30.0_f32);
            ui.vertical_centered(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(vec2(36.0_f32, 36.0_f32), egui::Sense::hover());
                paint_icon(ui.painter(), Icon::Mic, icon_rect, Color32::from_white_alpha(35));
                ui.add_space(10.0_f32);
                ui.label(RichText::new("No lyrics found").size(13.0_f32).strong().color(palette.text_muted));
                ui.add_space(4.0_f32);
                ui.label(RichText::new("Search LRCLIB manually to pick synced lyrics").size(11.0_f32).color(palette.text_muted));
                ui.add_space(12.0_f32);
                let match_btn = egui::Button::new(
                    RichText::new("Match Lyrics")
                        .size(12.0_f32)
                        .color(crate::ui::theme::contrast_text_for(palette.accent))
                        .strong(),
                )
                .fill(palette.accent)
                .stroke(Stroke::NONE)
                .rounding(Rounding::same(8.0_f32))
                .min_size(vec2(116.0_f32, 28.0_f32));
                if ui.add(match_btn).clicked() {
                    action = InspectorAction::SearchLyricsOnline;
                }
            });
        }
    }

    action
}

/// Render the Details tab content: Scannable key-value properties table.
fn render_details_tab(ui: &mut egui::Ui, ctx: &mut InspectorContext, palette: &BentoPalette) {
    let current_local = ctx.player.current_track();
    let current_stream = ctx.player.active_stream_track.as_ref();

    if current_local.is_none() && current_stream.is_none() {
        ui.add_space(30.0_f32);
        ui.vertical_centered(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(vec2(36.0_f32, 36.0_f32), egui::Sense::hover());
            paint_icon(ui.painter(), Icon::Info, icon_rect, Color32::from_white_alpha(35));
            ui.add_space(10.0_f32);
            ui.label(RichText::new("No track currently playing").size(13.0_f32).strong().color(palette.text_muted));
            ui.add_space(4.0_f32);
            ui.label(RichText::new("Track details and technical specs will appear here").size(11.0_f32).color(palette.text_muted));
        });
        return;
    }

    let items: Vec<(&str, String)> = if let Some(track) = current_local {
        vec![
            ("Title", track.display_title().to_string()),
            ("Artist", track.display_artist().to_string()),
            ("Album", track.display_album().to_string()),
            ("Genre", if track.genre.trim().is_empty() { "-".to_string() } else { track.genre.clone() }),
            ("Year", if track.year == 0 { "-".to_string() } else { format!("{}", track.year) }),
            ("Track #", if track.track_number == 0 { "-".to_string() } else { format!("{}", track.track_number) }),
            ("File Format", if track.format.trim().is_empty() { "AUDIO".to_string() } else { track.format.to_uppercase() }),
            ("Codec", if track.format.trim().is_empty() { "Unknown".to_string() } else { track.format.to_uppercase() }),
            ("Bitrate", if track.bitrate_kbps > 0 { format!("{} kbps", track.bitrate_kbps) } else { "-".to_string() }),
            ("Sample Rate", if track.sample_rate > 0 { format!("{} Hz ({:.1} kHz)", track.sample_rate, track.sample_rate as f64 / 1000.0) } else { "-".to_string() }),
            ("Channels", match track.channels {
                1 => "Mono (1 ch)".to_string(),
                2 => "Stereo (2 ch)".to_string(),
                ch if ch > 2 => format!("{} channels", ch),
                _ => "-".to_string(),
            }),
            ("Play Count", format!("{} plays", track.play_count)),
            ("File Size", format_file_size(track.file_size)),
        ]
    } else if let Some(st) = current_stream {
        vec![
            ("Title", st.title.clone()),
            ("Artist", st.artist.clone()),
            ("Album", st.album.clone()),
            ("Genre", "Streaming".to_string()),
            ("Year", "-".to_string()),
            ("Track #", "-".to_string()),
            ("File Format", "Remote Stream".to_string()),
            ("Codec", st.provider.to_uppercase()),
            ("Bitrate", "Variable (High)".to_string()),
            ("Sample Rate", "44100 Hz (44.1 kHz)".to_string()),
            ("Channels", "Stereo (2 ch)".to_string()),
            ("Play Count", "-".to_string()),
            ("File Size", "-".to_string()),
        ]
    } else {
        Vec::new()
    };

    ui.add_space(4.0_f32);
    for (i, (key, val)) in items.iter().enumerate() {
        render_details_row(ui, key, val, i % 2 == 1, palette);
    }
}

/// Main entry point for the Right-Hand Inspector component.
///
/// Returns the updated `InspectorTab` and any dispatched `InspectorAction`.
pub fn render_right_inspector(
    ui: &mut egui::Ui,
    ctx: &mut InspectorContext,
) -> (InspectorTab, InspectorAction) {
    let palette = ctx.theme.bento_palette();

    let panel_w = ui.available_width().clamp(180.0_f32, 320.0_f32);
    ui.set_min_width(panel_w);
    ui.set_max_width(panel_w);
    ui.set_clip_rect(ui.max_rect());

    let mut action = InspectorAction::None;

    let outer_frame = egui::Frame::none()
        .fill(palette.bg_sidebar)
        .rounding(Rounding::same(BENTO_RADIUS))
        .inner_margin(egui::Margin::same(10.0_f32))
        .stroke(Stroke::NONE);

    outer_frame.show(ui, |ui| {
        ui.vertical(|ui| {
            // 1. Top Section - Now Playing Card
            let np_action = render_now_playing_card(ui, ctx, &palette);
            if np_action != InspectorAction::None {
                action = np_action;
            }

            ui.add_space(10.0_f32);

            // 2. Middle Section - Segmented 3-Tab Switcher
            let new_tab = render_tab_switcher(ui, ctx.active_tab, &palette);
            ctx.active_tab = new_tab;

            ui.add_space(10.0_f32);

            // 3. Body Section — Lyrics owns its own vertical ScrollArea; Queue & Details share the inspector scroll.
            if ctx.active_tab == InspectorTab::Lyrics {
                let l_action = render_lyrics_tab(ui, ctx, &palette);
                if l_action != InspectorAction::None {
                    action = l_action;
                }
            } else {
                ScrollArea::vertical()
                    .id_salt("eclipse_right_inspector_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| match ctx.active_tab {
                        InspectorTab::Queue => {
                            let q_action = render_queue_tab(ui, ctx, &palette);
                            if q_action != InspectorAction::None {
                                action = q_action;
                            }
                        }
                        InspectorTab::Details => {
                            render_details_tab(ui, ctx, &palette);
                        }
                        InspectorTab::Lyrics => {}
                    });
            }
        });
    });

    (ctx.active_tab, action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::library::model::Track;

    fn sample_test_track(id: i64, title: &str, artist: &str, format: &str) -> Track {
        Track {
            id,
            path: format!("test_track_{}.flac", id),
            title: title.to_string(),
            artist: artist.to_string(),
            album: "Test Album".to_string(),
            album_artist: "".to_string(),
            genre: "Electronic".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 215.0,
            bitrate_kbps: 1411,
            sample_rate: 44100,
            channels: 2,
            format: format.to_string(),
            file_size: 28_400_000,
            play_count: 7,
            favorite: false,
            has_art: false,
            folder: "".to_string(),
            added_at: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_default_inspector_tab_and_action_equality() {
        assert_eq!(InspectorTab::default(), InspectorTab::Queue);
        assert_ne!(InspectorTab::Queue, InspectorTab::Lyrics);
        assert_ne!(InspectorTab::Lyrics, InspectorTab::Details);
        assert_ne!(InspectorTab::Details, InspectorTab::Queue);

        assert_eq!(InspectorAction::None, InspectorAction::None);
        assert_eq!(InspectorAction::SeekTo(15.5), InspectorAction::SeekTo(15.5));
        assert_ne!(InspectorAction::SeekTo(10.0), InspectorAction::SeekTo(20.0));
        assert_eq!(InspectorAction::PlayUpcomingIndex(3), InspectorAction::PlayUpcomingIndex(3));
        assert_ne!(InspectorAction::PlayUpcomingIndex(1), InspectorAction::PlayUpcomingIndex(2));
        assert_eq!(InspectorAction::ToggleFavorite(42), InspectorAction::ToggleFavorite(42));
        assert_ne!(InspectorAction::ToggleFavorite(10), InspectorAction::ToggleFavorite(20));
        assert_eq!(InspectorAction::OpenFullscreen, InspectorAction::OpenFullscreen);
        assert_ne!(InspectorAction::OpenFullscreen, InspectorAction::None);
        assert_eq!(InspectorAction::SearchLyricsOnline, InspectorAction::SearchLyricsOnline);
        assert_ne!(InspectorAction::SearchLyricsOnline, InspectorAction::None);
    }

    #[test]
    fn test_empty_state_rendering_no_panic() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let theme = Theme::from_name("Eclipse", None);

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                // Test Queue tab on empty player
                let mut insp_ctx_queue = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Queue,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab_q, act_q) = render_right_inspector(ui, &mut insp_ctx_queue);
                assert_eq!(tab_q, InspectorTab::Queue);
                assert_eq!(act_q, InspectorAction::None);

                // Test Lyrics tab on empty player
                let mut insp_ctx_lyrics = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Lyrics,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab_l, act_l) = render_right_inspector(ui, &mut insp_ctx_lyrics);
                assert_eq!(tab_l, InspectorTab::Lyrics);
                assert_eq!(act_l, InspectorAction::None);

                // Test Details tab on empty player
                let mut insp_ctx_details = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Details,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab_d, act_d) = render_right_inspector(ui, &mut insp_ctx_details);
                assert_eq!(tab_d, InspectorTab::Details);
                assert_eq!(act_d, InspectorAction::None);
            });
        });
    }

    #[test]
    fn test_queue_rendering_and_interaction() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let theme = Theme::from_name("Eclipse", None);

        let tracks = vec![
            sample_test_track(1, "Track One", "Artist Alpha", "FLAC"),
            sample_test_track(2, "Track Two", "Artist Beta", "FLAC"),
            sample_test_track(3, "Track Three", "Artist Gamma", "MP3"),
        ];
        player.load_queue(tracks, 0);

        let upcoming = player.peek_upcoming_tracks(20);
        assert_eq!(upcoming.len(), 2);
        assert_eq!(upcoming[0].title, "Track Two");
        assert_eq!(upcoming[1].title, "Track Three");

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut insp_ctx = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Queue,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab, action) = render_right_inspector(ui, &mut insp_ctx);
                assert_eq!(tab, InspectorTab::Queue);
                assert_eq!(action, InspectorAction::None);
            });
        });
    }

    #[test]
    fn test_synced_lyrics_rendering_no_panic() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let theme = Theme::from_name("Eclipse", None);

        let lrc_content = "[00:01.00] First test lyric line\n[00:05.00] Second test lyric line\n[00:10.00] ...\n[00:15.00] Final chorus line";
        player.lyrics = Some(crate::lyrics::lrc::Lyrics::parse(lrc_content, "test"));

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut insp_ctx = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Lyrics,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab, action) = render_right_inspector(ui, &mut insp_ctx);
                assert_eq!(tab, InspectorTab::Lyrics);
                assert_eq!(action, InspectorAction::None);
            });
        });
    }

    #[test]
    fn test_details_tab_rendering_local_and_stream() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let theme = Theme::from_name("Eclipse", None);

        // 1. Local track loaded
        let local_track = sample_test_track(99, "Lossless Demo", "Audiophile Artist", "FLAC");
        player.load_queue(vec![local_track], 0);

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut insp_ctx = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Details,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab, _) = render_right_inspector(ui, &mut insp_ctx);
                assert_eq!(tab, InspectorTab::Details);
            });
        });

        // 2. Stream track loaded
        let stream_track = crate::streams::provider::StreamTrack::new(
            "stream-999",
            "Streaming Masterpiece",
            "Streamer Artist",
            "Stream Album",
            240.0,
            None,
            "spotify:track:stream-999",
            "spotify",
        );
        player.switch_to_stream("spotify", Some(stream_track));

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut insp_ctx = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Details,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab, _) = render_right_inspector(ui, &mut insp_ctx);
                assert_eq!(tab, InspectorTab::Details);
            });
        });
    }

    #[test]
    fn test_quality_badge_and_format_file_size() {
        assert_eq!(format_file_size(0), "-");
        assert_eq!(format_file_size(500), "500 B");
        assert_eq!(format_file_size(2048), "2.0 KB");
        assert_eq!(format_file_size(15 * 1024 * 1024), "15.0 MB");
        assert_eq!(format_file_size(2 * 1024 * 1024 * 1024), "2.00 GB");

        assert_eq!(truncate_str("Hello", 10), "Hello");
        assert_eq!(truncate_str("Long Track Name Exceeding", 12), "Long Trac...");
    }

    #[test]
    fn test_feishin_matte_slate_tokens_and_radii() {
        assert_eq!(BG_SIDEBAR, Color32::from_rgb(22, 26, 32));
        assert_eq!(BG_CARD, Color32::from_rgb(37, 42, 52));
        assert_eq!(BG_CARD_HOVER, Color32::from_rgb(47, 53, 66));
        assert_eq!(ACCENT_PRIMARY, Color32::from_rgb(156, 108, 255));
        let expected_soft = Color32::from_rgba_unmultiplied(156, 108, 255, 34);
        let expected_active = Color32::from_rgba_unmultiplied(156, 108, 255, 26);
        assert_eq!(ACCENT_SOFT, expected_soft, "ACCENT_SOFT should match Color32::from_rgba_unmultiplied(156, 108, 255, 34)");
        assert_eq!(LYRIC_ACTIVE_BG, expected_active, "LYRIC_ACTIVE_BG should match Color32::from_rgba_unmultiplied(156, 108, 255, 26)");
        assert_eq!(LYRIC_UPCOMING, Color32::from_rgb(176, 182, 196));
        assert_eq!(LYRIC_PAST, Color32::from_rgb(112, 118, 132));

        assert_eq!(ART_RADIUS, 8.0_f32);
        assert_eq!(CARD_RADIUS, 8.0_f32);
        assert_eq!(BENTO_RADIUS, 12.0_f32);
    }

    #[test]
    fn test_cjk_lyrics_rendering_no_panic() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let theme = Theme::from_name("Eclipse", None);

        // Japanese & CJK lyric lines (Aimyon, Yorushika, Kenshi Yonezu)
        let lrc_cjk = "[00:01.00] 君はロックを聴かない\n[00:05.00] ただ君に晴れ\n[00:10.00] 晩餐歌\n[00:15.00] 星座になれたら";
        player.lyrics = Some(crate::lyrics::lrc::Lyrics::parse(lrc_cjk, "cjk_test"));

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut insp_ctx = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Lyrics,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab, action) = render_right_inspector(ui, &mut insp_ctx);
                assert_eq!(tab, InspectorTab::Lyrics);
                assert_eq!(action, InspectorAction::None);
            });
        });
    }

    #[test]
    fn test_lyrics_active_past_upcoming_hierarchy() {
        let lrc_text = "[00:02.00] Past or upcoming 1\n[00:05.00] Current active line\n[00:10.00] Upcoming line 2";
        let synced = crate::lyrics::parse_lyrics(lrc_text, crate::lyrics::LyricsSource::Lrclib);

        // Position 1.0s: before any line
        assert_eq!(synced.active_index(1_000), None);

        // Position 5.5s: line 1 is active (index 1)
        let act_mid = synced.active_index(5_500);
        assert_eq!(act_mid, Some(1));

        if let Some(active) = act_mid {
            assert!(0 < active, "line 0 should be past");
            assert_eq!(active, 1, "line 1 should be active");
            assert!(2 > active, "line 2 should be upcoming");
        }
    }

    #[test]
    fn test_right_inspector_english_lyrics_no_romaji() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let theme = Theme::from_name("Eclipse", None);

        let lrc_en = "[00:01.00] Just a simple English line\n[00:05.00] Another line in English";
        player.lyrics = Some(crate::lyrics::lrc::Lyrics::parse(lrc_en, "en_test"));

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut insp_ctx = InspectorContext {
                    player: &mut player,
                    stream_controller: None,
                    art_manager: &mut art_manager,
                    theme: &theme,
                    active_tab: InspectorTab::Lyrics,
                    ascii_style: crate::config::AsciiStyle::Off,
                };
                let (tab, action) = render_right_inspector(ui, &mut insp_ctx);
                assert_eq!(tab, InspectorTab::Lyrics);
                assert_eq!(action, InspectorAction::None);
            });
        });
    }

    #[test]
    fn test_right_inspector_wide_cjk_title_respects_width_constraint() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let theme = Theme::crimson_terminal();

        let track = sample_test_track(
            42,
            "ビターチョコデコレーション (feat. 宵崎奏&朝比奈まふゆ&東雲絵名&暁山瑞希)",
            "25時、ナイトコードで。",
            "FLAC",
        );
        player.load_queue(vec![track], 0);

        let mut rendered_w = 0.0_f32;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let slot = Rect::from_min_size(pos2(0.0, 0.0), vec2(310.0, 800.0));
                let resp = ui.allocate_new_ui(egui::UiBuilder::new().max_rect(slot), |ui| {
                    let mut insp_ctx = InspectorContext {
                        player: &mut player,
                        stream_controller: None,
                        art_manager: &mut art_manager,
                        theme: &theme,
                        active_tab: InspectorTab::Details,
                        ascii_style: crate::config::AsciiStyle::Off,
                    };
                    let _ = render_right_inspector(ui, &mut insp_ctx);
                });
                rendered_w = resp.response.rect.width();
            });
        });

        assert!(
            rendered_w <= 311.0,
            "Wide CJK title expanded inspector to {}px (> 310px)",
            rendered_w
        );
    }
}
