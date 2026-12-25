//! Bento Sidebar for Eclipse.
//! Provides a responsive, collapsible sidebar with Bento-grid aesthetic:
//! - 64px width when collapsed (icon-only mode with tooltips)
//! - 220px width when expanded (full labels, counts, and category headers)
//! - Crisp accent purple pill badges and vertical indicator bar
//! - Zero panics, 100% vector icons, zero Unicode emojis.

use crate::library::model::Playlist;
use crate::ui::art::AlbumArtManager;
use crate::ui::bento_theme::BentoPalette;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::theme::Theme;
use egui::{pos2, vec2, Color32, FontId, Layout, Rect, RichText, Rounding, ScrollArea, Stroke, Ui};

/// Extension trait providing `theme.bento_palette()` dynamically.
pub trait ThemeBentoExt {
    fn bento_palette(&self) -> BentoPalette;
}

impl ThemeBentoExt for Theme {
    fn bento_palette(&self) -> BentoPalette {
        BentoPalette::from_theme(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    // Library
    Home,
    NowPlaying,
    Songs,
    Artists,
    Albums,
    Genres,
    Folders,
    // Smart Playlists
    RecentlyPlayed,
    MostPlayed,
    RecentlyAdded,
    Favorites,
    NeverPlayed,
    RandomDiscovery,
    // Stream
    Spotify,
    // Playlists
    Playlists,
    Playlist(i64),
    // Preferences & Info
    Settings,
    About,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BentoSidebarAction {
    pub new_tab: Option<NavTab>,
    pub toggle_collapse: bool,
    pub create_playlist: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn render_bento_sidebar(
    ui: &mut Ui,
    current_tab: NavTab,
    is_collapsed: bool,
    user_playlists: &[Playlist],
    theme: &Theme,
    total_tracks: usize,
    total_playlists: usize,
    show_spotify: bool,
    mut art_manager: Option<&mut AlbumArtManager>,
) -> BentoSidebarAction {
    let palette = theme.bento_palette();

    let width = if is_collapsed { 64.0 } else { 220.0 };
    ui.set_min_width(width);
    ui.set_max_width(width);

    let mut action = BentoSidebarAction::default();

    let sidebar_frame = egui::Frame::none()
        .fill(palette.bg_sidebar)
        .rounding(Rounding::ZERO)
        .stroke(Stroke::NONE)
        .inner_margin(egui::Margin::ZERO);

    let frame_resp = sidebar_frame.show(ui, |ui| {
        ui.vertical(|ui| {
            // Top Header Row
            render_sidebar_header(ui, is_collapsed, &palette, &mut action);

            ui.add_space(4.0);

            // Scrollable content area
            ScrollArea::vertical()
                .id_salt("bento_sidebar_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    ui.spacing_mut().item_spacing = vec2(0.0, 3.0);

                    // Section 1: LIBRARY
                    if !is_collapsed {
                        section_header(ui, "LIBRARY", Some(total_tracks), &palette);
                    } else {
                        collapsed_divider(ui, &palette);
                    }

                    render_nav_item(ui, current_tab, NavTab::Home, Icon::Home, "Home", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::NowPlaying, Icon::Disc, "Now Playing", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::Songs, Icon::Music, "Songs", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::Artists, Icon::Mic, "Artists", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::Albums, Icon::Disc, "Albums", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::Genres, Icon::Tag, "Genres", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::Folders, Icon::Folder, "Folders", is_collapsed, None, &palette, &mut action);

                    ui.add_space(6.0);

                    // Section 2: SMART PLAYLISTS
                    if !is_collapsed {
                        section_header(ui, "SMART", None, &palette);
                    } else {
                        collapsed_divider(ui, &palette);
                    }

                    render_nav_item(ui, current_tab, NavTab::RecentlyPlayed, Icon::Clock, "Recently Played", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::MostPlayed, Icon::Fire, "Most Played", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::RecentlyAdded, Icon::Sparkle, "Recently Added", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::Favorites, Icon::Heart, "Favorites", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::NeverPlayed, Icon::Hourglass, "Never Played", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::RandomDiscovery, Icon::Dices, "Random Discovery", is_collapsed, None, &palette, &mut action);

                    // Section 3: STREAM
                    if show_spotify {
                        ui.add_space(6.0);
                        if !is_collapsed {
                            section_header(ui, "STREAM", None, &palette);
                        } else {
                            collapsed_divider(ui, &palette);
                        }

                        render_nav_item(ui, current_tab, NavTab::Spotify, Icon::Disc, "Explore", is_collapsed, None, &palette, &mut action);
                    }

                    ui.add_space(6.0);

                    // Section 4: PLAYLISTS
                    if !is_collapsed {
                        render_playlists_header(ui, total_playlists, &palette, &mut action);
                    } else {
                        collapsed_divider(ui, &palette);
                        render_collapsed_create_playlist(ui, &palette, &mut action);
                    }

                    render_nav_item(ui, current_tab, NavTab::Playlists, Icon::Playlist, "All Playlists", is_collapsed, None, &palette, &mut action);

                    for pl in user_playlists {
                        let target = NavTab::Playlist(pl.id);
                        let custom_thumb = pl.cover_path.as_deref().and_then(|p| {
                            art_manager
                                .as_deref_mut()
                                .and_then(|am| am.get_or_load_thumb(ui.ctx(), p))
                        });
                        render_nav_item_with_art(
                            ui,
                            current_tab,
                            target,
                            Icon::Playlist,
                            custom_thumb,
                            &pl.name,
                            is_collapsed,
                            Some(pl.track_count),
                            &palette,
                            &mut action,
                        );
                    }

                    ui.add_space(6.0);

                    // Section 5: PREFERENCES & INFO
                    if !is_collapsed {
                        section_header(ui, "PREFERENCES", None, &palette);
                    } else {
                        collapsed_divider(ui, &palette);
                    }

                    render_nav_item(ui, current_tab, NavTab::Settings, Icon::Settings, "Settings", is_collapsed, None, &palette, &mut action);
                    render_nav_item(ui, current_tab, NavTab::About, Icon::Info, "About", is_collapsed, None, &palette, &mut action);

                    // Expanded stats card at bottom
                    if !is_collapsed {
                        ui.add_space(10.0);
                        render_stats_card(ui, total_tracks, total_playlists, &palette);
                        ui.add_space(8.0);
                    }
                });
        });
    });

    // Single 1.0px right border seam matching palette
    let r = frame_resp.response.rect;
    let right_seam = Rect::from_min_max(
        pos2(r.max.x - 1.0, r.min.y),
        pos2(r.max.x, r.max.y),
    );
    ui.painter().rect_filled(right_seam, Rounding::ZERO, palette.seam);

    action
}

/// Top header containing Eclipse wordmark and collapse/expand toggle button.
fn render_sidebar_header(
    ui: &mut Ui,
    is_collapsed: bool,
    palette: &BentoPalette,
    action: &mut BentoSidebarAction,
) {
    let header_h = 38.0;
    let full_w = ui.available_width();
    let (header_rect, _) = ui.allocate_exact_size(vec2(full_w, header_h), egui::Sense::hover());

    let mut header_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(header_rect)
            .layout(Layout::left_to_right(egui::Align::Center)),
    );
    header_ui.set_width(full_w);

    if is_collapsed {
        // Centered expand button
        let btn_size = vec2(34.0, 34.0);
        let center_x = header_rect.center().x;
        let btn_rect = Rect::from_center_size(pos2(center_x, header_rect.center().y), btn_size);
        let resp = header_ui.interact(btn_rect, header_ui.id().with("bento_sidebar_toggle"), egui::Sense::click());

        let is_hovered = resp.hovered();
        if is_hovered {
            header_ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            header_ui.painter().rect_filled(btn_rect, Rounding::same(8.0), palette.bg_card_hover);
        }

        let icon_color = if is_hovered { palette.text_primary } else { palette.text_secondary };
        let icon_rect = Rect::from_center_size(btn_rect.center(), vec2(16.0, 16.0));
        paint_icon(header_ui.painter(), Icon::ChevronRight, icon_rect, icon_color);

        let resp = resp.on_hover_text("Expand Sidebar");
        if resp.clicked() {
            action.toggle_collapse = true;
        }
    } else {
        // Left: Minimalist wordmark
        header_ui.add_space(10.0);
        header_ui.label(
            RichText::new("ECLIPSE")
                .size(13.0)
                .strong()
                .color(palette.text_primary),
        );

        // Right: Collapse toggle icon
        header_ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(6.0);
            let (btn_rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::click());
            let is_hovered = resp.hovered();

            if is_hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter().rect_filled(btn_rect, Rounding::same(6.0), palette.bg_card_hover);
            }

            let icon_color = if is_hovered { palette.text_primary } else { palette.text_muted };
            let icon_rect = Rect::from_center_size(btn_rect.center(), vec2(15.0, 15.0));
            paint_icon(ui.painter(), Icon::ChevronLeft, icon_rect, icon_color);

            let resp = resp.on_hover_text("Collapse Sidebar");
            if resp.clicked() {
                action.toggle_collapse = true;
            }
        });
    }
}

/// Upper-case muted section title with optional right-aligned count.
fn section_header(ui: &mut Ui, label: &str, count: Option<usize>, palette: &BentoPalette) {
    ui.add_space(4.0);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 16.0), egui::Sense::hover());
    let is_subtle = crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle;
    let label_font = if is_subtle {
        FontId::monospace(10.0)
    } else {
        FontId::proportional(10.5)
    };
    let display_label = if is_subtle {
        format!("// {label}")
    } else {
        label.to_string()
    };

    ui.painter().text(
        pos2(rect.min.x + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        display_label,
        label_font,
        palette.text_muted,
    );

    if let Some(c) = count {
        ui.painter().text(
            pos2(rect.max.x - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            c.to_string(),
            FontId::proportional(10.5),
            palette.text_muted,
        );
    }
    ui.add_space(2.0);
}

/// Subtle horizontal separator in collapsed rail.
fn collapsed_divider(ui: &mut Ui, palette: &BentoPalette) {
    ui.add_space(3.0);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), egui::Sense::hover());
    let line_rect = Rect::from_center_size(rect.center(), vec2(28.0, 1.0));
    ui.painter().rect_filled(line_rect, Rounding::ZERO, palette.seam);
    ui.add_space(3.0);
}

/// Single navigation item handling both expanded and collapsed modes.
#[allow(clippy::too_many_arguments)]
fn render_nav_item(
    ui: &mut Ui,
    current_tab: NavTab,
    target: NavTab,
    icon: Icon,
    label: &str,
    is_collapsed: bool,
    count: Option<usize>,
    palette: &BentoPalette,
    action: &mut BentoSidebarAction,
) {
    render_nav_item_with_art(
        ui,
        current_tab,
        target,
        icon,
        None,
        label,
        is_collapsed,
        count,
        palette,
        action,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_nav_item_with_art(
    ui: &mut Ui,
    current_tab: NavTab,
    target: NavTab,
    icon: Icon,
    custom_thumb: Option<&egui::TextureHandle>,
    label: &str,
    is_collapsed: bool,
    count: Option<usize>,
    palette: &BentoPalette,
    action: &mut BentoSidebarAction,
) {
    let is_selected = current_tab == target;

    if is_collapsed {
        render_nav_item_collapsed(
            ui,
            is_selected,
            target,
            icon,
            custom_thumb,
            label,
            count,
            palette,
            action,
        );
    } else {
        render_nav_item_expanded(
            ui,
            is_selected,
            target,
            icon,
            custom_thumb,
            label,
            count,
            palette,
            action,
        );
    }
}

/// Expanded navigation row with dynamic palette pill, indicator bar, vector icon, label, and count badge.
#[allow(clippy::too_many_arguments)]
fn render_nav_item_expanded(
    ui: &mut Ui,
    is_selected: bool,
    target: NavTab,
    icon: Icon,
    custom_thumb: Option<&egui::TextureHandle>,
    label: &str,
    count: Option<usize>,
    palette: &BentoPalette,
    action: &mut BentoSidebarAction,
) {
    let width = ui.available_width();
    let height = 34.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
    let is_hovered = resp.hovered();

    if is_hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // Active / Hover styling
    let (bg_fill, text_color, icon_color) = if is_selected {
        if palette.frame_border_width > 0.0 {
            (palette.chip_active_bg, palette.chip_active_fg, palette.chip_active_fg)
        } else {
            (palette.accent_soft, palette.text_primary, palette.accent)
        }
    } else if is_hovered {
        (palette.bg_card_hover, palette.text_primary, palette.text_primary)
    } else {
        (Color32::TRANSPARENT, palette.text_secondary, palette.text_secondary)
    };

    let item_rounding = Rounding::same(if palette.frame_border_width > 0.0 {
        palette.button_rounding
    } else {
        8.0
    });
    ui.painter().rect_filled(rect, item_rounding, bg_fill);

    // Left vertical thin 3.0px palette.accent indicator bar when active
    if is_selected && palette.frame_border_width <= 0.0 {
        let bar_rect = Rect::from_min_size(
            pos2(rect.min.x + 2.0, rect.center().y - 8.0),
            vec2(3.0, 16.0),
        );
        ui.painter().rect_filled(bar_rect, Rounding::same(1.5), palette.accent);
    }

    // Icon / Thumbnail (16x16)
    let icon_rect = Rect::from_center_size(
        pos2(rect.min.x + 18.0, rect.center().y),
        vec2(16.0, 16.0),
    );
    if let Some(tex) = custom_thumb {
        egui::Image::new(tex)
            .rounding(Rounding::same(3.0))
            .paint_at(ui, icon_rect);
    } else {
        paint_icon(ui.painter(), icon, icon_rect, icon_color);
    }

    // Optional count text on right
    let count_w = if let Some(c) = count {
        let c_str = c.to_string();
        let c_font = FontId::proportional(10.5);
        let w = ui.painter().layout_no_wrap(c_str.clone(), c_font.clone(), palette.text_muted).rect.width();
        ui.painter().text(
            pos2(rect.max.x - 10.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            c_str,
            c_font,
            palette.text_muted,
        );
        w + 14.0
    } else {
        0.0
    };

    // Label text with overflow truncation
    let text_left = rect.min.x + 36.0;
    let max_text_w = (rect.max.x - count_w - text_left - 4.0).max(20.0);
    let label_font = FontId::proportional(12.5);

    let display_label = truncate_label(ui, label, label_font.clone(), text_color, max_text_w);
    let label_rect = Rect::from_min_max(
        pos2(text_left, rect.min.y),
        pos2(rect.max.x - count_w - 4.0, rect.max.y),
    );
    let mut label_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(label_rect)
            .layout(Layout::left_to_right(egui::Align::Center)),
    );
    if is_selected {
        label_ui.add(
            egui::Label::new(
                RichText::new(display_label)
                    .size(12.5)
                    .strong()
                    .color(text_color),
            )
            .selectable(false),
        );
    } else {
        label_ui.add(
            egui::Label::new(
                RichText::new(display_label)
                    .size(12.5)
                    .color(text_color),
            )
            .selectable(false),
        );
    }

    if resp.clicked() {
        action.new_tab = Some(target);
    }
}

/// Collapsed rail navigation item with centered 16px icon and tooltip.
#[allow(clippy::too_many_arguments)]
fn render_nav_item_collapsed(
    ui: &mut Ui,
    is_selected: bool,
    target: NavTab,
    icon: Icon,
    custom_thumb: Option<&egui::TextureHandle>,
    label: &str,
    count: Option<usize>,
    palette: &BentoPalette,
    action: &mut BentoSidebarAction,
) {
    let width = ui.available_width();
    let height = 36.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
    let is_hovered = resp.hovered();

    if is_hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let pill_rect = rect.shrink2(vec2(8.0, 2.0));

    let active_fg = crate::ui::theme::readable_accent_fg(palette.accent, palette.bg_sidebar);
    let (bg_fill, icon_color) = if is_selected {
        (palette.accent_soft, active_fg)
    } else if is_hovered {
        (palette.bg_card_hover, palette.text_primary)
    } else {
        (Color32::TRANSPARENT, palette.text_secondary)
    };

    ui.painter().rect_filled(pill_rect, Rounding::same(8.0), bg_fill);

    // Left indicator bar when selected
    if is_selected {
        let bar_rect = Rect::from_min_size(
            pos2(pill_rect.min.x + 2.0, pill_rect.center().y - 8.0),
            vec2(3.0, 16.0),
        );
        ui.painter().rect_filled(bar_rect, Rounding::same(1.5), active_fg);
    }

    // Centered 16px icon / thumbnail
    let icon_rect = Rect::from_center_size(pill_rect.center(), vec2(16.0, 16.0));
    if let Some(tex) = custom_thumb {
        egui::Image::new(tex)
            .rounding(Rounding::same(3.0))
            .paint_at(ui, icon_rect);
    } else {
        paint_icon(ui.painter(), icon, icon_rect, icon_color);
    }

    // Tooltip showing label and count if any
    let tooltip_text = if let Some(c) = count {
        format!("{} ({} tracks)", label, c)
    } else {
        label.to_string()
    };
    let resp = resp.on_hover_text(tooltip_text);

    if resp.clicked() {
        action.new_tab = Some(target);
    }
}

/// Header row for playlists with label, count, and '+' create button.
fn render_playlists_header(
    ui: &mut Ui,
    total_playlists: usize,
    palette: &BentoPalette,
    action: &mut BentoSidebarAction,
) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let is_subtle =
            crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle;
        if is_subtle {
            ui.label(
                RichText::new("// PLAYLISTS")
                    .font(FontId::monospace(10.0))
                    .color(palette.text_muted)
                    .strong(),
            );
        } else {
            ui.label(
                RichText::new("PLAYLISTS")
                    .size(10.5)
                    .color(palette.text_muted)
                    .strong(),
            );
        }

        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(4.0);
            let (plus_rect, plus_resp) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::click());
            let is_hovered = plus_resp.hovered();

            let plus_bg = if is_hovered { palette.bg_card_hover } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(plus_rect, Rounding::same(4.0), plus_bg);

            let icon_color = if is_hovered { palette.text_primary } else { palette.text_muted };
            let icon_rect = Rect::from_center_size(plus_rect.center(), vec2(11.0, 11.0));
            paint_icon(ui.painter(), Icon::Plus, icon_rect, icon_color);

            if is_hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let plus_resp = plus_resp.on_hover_text("Create Playlist");
            if plus_resp.clicked() {
                action.create_playlist = true;
            }

            ui.add_space(4.0);
            ui.label(
                RichText::new(total_playlists.to_string())
                    .size(10.5)
                    .color(palette.text_muted),
            );
        });
    });
}

/// Centered '+' create playlist icon button in collapsed rail.
fn render_collapsed_create_playlist(ui: &mut Ui, palette: &BentoPalette, action: &mut BentoSidebarAction) {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 28.0), egui::Sense::click());
    let is_hovered = resp.hovered();

    let pill_rect = Rect::from_center_size(rect.center(), vec2(28.0, 24.0));
    let bg = if is_hovered { palette.bg_card_hover } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(pill_rect, Rounding::same(6.0), bg);

    let icon_color = if is_hovered { palette.text_primary } else { palette.text_muted };
    let icon_rect = Rect::from_center_size(pill_rect.center(), vec2(12.0, 12.0));
    paint_icon(ui.painter(), Icon::Plus, icon_rect, icon_color);

    if is_hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let resp = resp.on_hover_text("Create Playlist");
    if resp.clicked() {
        action.create_playlist = true;
    }
}

/// Library overview stats card at the bottom of the expanded sidebar.
fn render_stats_card(
    ui: &mut Ui,
    total_tracks: usize,
    total_playlists: usize,
    palette: &BentoPalette,
) {
    let mut stats_frame = egui::Frame::none();
    stats_frame.fill = palette.bg_card;
    stats_frame.rounding = Rounding::same(palette.card_rounding);
    stats_frame.stroke = if palette.frame_border_width > 0.0 {
        Stroke::new(palette.frame_border_width, palette.seam)
    } else {
        Stroke::NONE
    };
    stats_frame.inner_margin = egui::Margin::same(8.0);
    stats_frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
            let (icon_rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
            paint_icon(ui.painter(), Icon::Library, icon_rect, palette.text_muted);

            ui.vertical(|ui| {
                ui.label(
                    RichText::new(format!("{} Tracks", total_tracks))
                        .size(11.5)
                        .color(palette.text_primary)
                        .strong(),
                );
                ui.label(
                    RichText::new(format!("{} Playlists", total_playlists))
                        .size(10.0)
                        .color(palette.text_muted),
                );
            });
        });
    });
}

/// Truncate label safely with trailing ellipsis if it exceeds maximum width.
fn truncate_label(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) -> String {
    let clean = if text.trim().is_empty() { "Untitled" } else { text };
    let full_w = ui.painter().layout_no_wrap(clean.to_string(), font.clone(), color).rect.width();
    if full_w <= max_w {
        return clean.to_string();
    }

    let mut truncated = String::new();
    for c in clean.chars() {
        let candidate = format!("{}…", truncated);
        let w = ui.painter().layout_no_wrap(candidate, font.clone(), color).rect.width();
        if w > max_w {
            break;
        }
        truncated.push(c);
    }
    format!("{}…", truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bento_sidebar_action_default() {
        let action = BentoSidebarAction::default();
        assert_eq!(action.new_tab, None);
        assert!(!action.toggle_collapse);
        assert!(!action.create_playlist);
    }

    #[test]
    fn test_bento_sidebar_action_variants() {
        let action = BentoSidebarAction {
            new_tab: Some(NavTab::Albums),
            toggle_collapse: true,
            create_playlist: false,
        };
        assert_eq!(action.new_tab, Some(NavTab::Albums));
        assert!(action.toggle_collapse);
        assert!(!action.create_playlist);
    }

    #[test]
    fn test_bento_sidebar_now_playing_nav() {
        let action = BentoSidebarAction {
            new_tab: Some(NavTab::NowPlaying),
            toggle_collapse: false,
            create_playlist: false,
        };
        assert_eq!(action.new_tab, Some(NavTab::NowPlaying));
    }

    #[test]
    fn test_bento_sidebar_render_expanded_smoke() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Obsidian", None);
                let playlists = vec![
                    Playlist {
                        id: 1,
                        name: "Synthwave Chill".to_string(),
                        created: 0.0,
                        description: String::new(),
                        track_count: 42,
                        cover_path: None,
                    },
                ];

                let action = render_bento_sidebar(
                    ui,
                    NavTab::Home,
                    false, // expanded
                    &playlists,
                    &theme,
                    320,
                    1,
                    true,
                    None,
                );

                assert_eq!(action, BentoSidebarAction::default());
            });
        });
    }

    #[test]
    fn test_bento_sidebar_render_collapsed_smoke() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Obsidian", None);
                let playlists = vec![];

                let action = render_bento_sidebar(
                    ui,
                    NavTab::NowPlaying,
                    true, // collapsed
                    &playlists,
                    &theme,
                    150,
                    0,
                    false,
                    None,
                );

                assert_eq!(action, BentoSidebarAction::default());
            });
        });
    }

    #[test]
    fn test_truncate_label_logic() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let font = FontId::proportional(12.0);
                let short = truncate_label(ui, "Test", font.clone(), Color32::WHITE, 200.0);
                assert_eq!(short, "Test");

                let long_text = "A very long playlist title that should definitely be truncated";
                let truncated = truncate_label(ui, long_text, font, Color32::WHITE, 40.0);
                assert!(truncated.ends_with('…'));
            });
        });
    }

    #[test]
    fn test_nav_tab_variants_and_equality() {
        assert_eq!(NavTab::Home, NavTab::Home);
        assert_ne!(NavTab::Home, NavTab::Songs);
        assert_eq!(NavTab::Playlist(42), NavTab::Playlist(42));
        assert_ne!(NavTab::Playlist(1), NavTab::Playlist(2));
    }
}
