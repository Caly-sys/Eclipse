use crate::audio::PlayerController;
use crate::library::model::Track;
use crate::ui::art::AlbumArtManager;
use crate::ui::bento_theme::BentoPalette;
use crate::ui::components::{dark_pill_button, format_badge, white_pill_button};
use crate::ui::context_menu::TrackContextMenuState;
use crate::ui::icons::{icon_button, paint_icon, Icon};
use crate::ui::theme::Theme;
use egui::{
    pos2, vec2, Align2, Color32, FontId, Layout, Rect, RichText, Rounding, ScrollArea, Stroke, Ui,
    UiBuilder,
};
use rand::seq::SliceRandom;

#[derive(Default, Clone)]
pub struct SongsViewState {
    pub selected_track_id: Option<i64>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_songs(
    ui: &mut Ui,
    tracks: &[Track],
    search_query: &str,
    state: &mut SongsViewState,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    on_toggle_fav: &mut Option<i64>,
    context_menu: &mut Option<TrackContextMenuState>,
) {
    render_songs_view(
        ui,
        "All Songs",
        "Your full local music library",
        Icon::Music,
        tracks,
        search_query,
        state,
        player,
        theme,
        art_manager,
        on_toggle_fav,
        context_menu,
    );
}

/// Maps a `render_songs_view` title to its Subtle ASCII `(group, index, display_title, rule_chip, empty_label)`.
fn songs_ascii_meta(title: &str) -> (&'static str, u8, &'static str, Option<&'static str>, &'static str) {
    match title {
        "Recently Played" => ("SMART", 1, "Recently Played", Some("SORT // RECENT_PLAYED"), "NO RECENT TRACKS"),
        "Most Played" => ("SMART", 2, "Most Played", Some("SORT // MOST_PLAYED"), "NO PLAYED TRACKS"),
        "Recently Added" => ("SMART", 3, "Recently Added", Some("SORT // DATE_ADDED"), "NO RECENT ADDITIONS"),
        "Favorites" => ("SMART", 4, "Favorites", Some("RULE // FAVORITE == TRUE"), "NO FAVORITES"),
        "Never Played" => ("SMART", 5, "Never Played", Some("RULE // PLAYS == 0"), "ALL TRACKS PLAYED"),
        "Random Discovery" => ("SMART", 6, "Random Discovery", Some("MODE // SHUFFLE // LIMIT 50"), "NO TRACKS"),
        _ => ("LIBRARY", 3, "Songs", None, "NO TRACKS"),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_songs_view(
    ui: &mut Ui,
    title: &str,
    description: &str,
    icon: Icon,
    tracks: &[Track],
    search_query: &str,
    state: &mut SongsViewState,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    on_toggle_fav: &mut Option<i64>,
    context_menu: &mut Option<TrackContextMenuState>,
) {
    let query = search_query.trim().to_lowercase();
    let filtered_tracks: std::borrow::Cow<'_, [Track]> = if query.is_empty() {
        std::borrow::Cow::Borrowed(tracks)
    } else {
        std::borrow::Cow::Owned(
            tracks
                .iter()
                .filter(|t| {
                    t.title.to_lowercase().contains(&query)
                        || t.artist.to_lowercase().contains(&query)
                        || t.album.to_lowercase().contains(&query)
                        || t.genre.to_lowercase().contains(&query)
                })
                .cloned()
                .collect(),
        )
    };

    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    ui.vertical(|ui| {
        if let Some(ref ap) = ascii_pal {
            let (group, index, display_title, rule_chip, _) = songs_ascii_meta(title);
            let stat = if !query.is_empty() {
                format!("{} / {} TRACKS", filtered_tracks.len(), tracks.len())
            } else {
                format!("{} TRACKS", tracks.len())
            };
            crate::ui::ascii::paint_tab_header(
                ui,
                group,
                index,
                display_title,
                Some(&stat),
                ap,
                theme.text_primary,
                |ui| {
                    if !filtered_tracks.is_empty() {
                        let shuf_resp = dark_pill_button(ui, "Shuffle", Some(Icon::Shuffle));
                        if shuf_resp.clicked() {
                            let mut list = filtered_tracks.to_vec();
                            let mut rng = rand::thread_rng();
                            list.shuffle(&mut rng);
                            player.load_queue(list, 0);
                        }
                        let play_resp = white_pill_button(ui, "Play All", Some(Icon::Play));
                        if play_resp.clicked() {
                            player.load_queue(filtered_tracks.to_vec(), 0);
                        }
                    }
                },
            );
            if rule_chip.is_some() || !query.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                    if let Some(chip) = rule_chip {
                        crate::ui::ascii::paint_rule_chip(ui, ap, chip);
                    }
                    let subtitle = if !query.is_empty() {
                        format!("{description} // filter: \"{query}\"")
                    } else {
                        description.to_string()
                    };
                    ui.label(RichText::new(subtitle).size(11.5).color(theme.text_muted));
                });
                ui.add_space(6.0);
            }
        } else {
            // Section header banner
            let mut header_banner = theme.glass_frame(10.0);
            header_banner.inner_margin = egui::Margin::symmetric(14.0, 10.0);

            header_banner.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (icon_rect, _) = ui.allocate_exact_size(vec2(38.0, 38.0), egui::Sense::hover());
                    ui.painter().rect_filled(icon_rect, Rounding::same(10.0), theme.card);
                    ui.painter().rect_stroke(icon_rect, Rounding::same(10.0), Stroke::new(1.0_f32, theme.border));
                    let vector_rect = Rect::from_center_size(icon_rect.center(), vec2(20.0, 20.0));
                    paint_icon(ui.painter(), icon, vector_rect, theme.accent);

                    ui.add_space(10.0);

                    let text_reserve = if !filtered_tracks.is_empty() { 210.0 } else { 8.0 };
                    let header_text_w = (ui.available_width() - text_reserve).max(120.0);
                    ui.allocate_ui_with_layout(
                        vec2(header_text_w, 38.0),
                        Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_clip_rect(ui.max_rect());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(title)
                                        .size(17.0)
                                        .color(theme.text_primary)
                                        .strong(),
                                )
                                .truncate(),
                            );
                            let desc_text = if !query.is_empty() {
                                format!(
                                    "{} · {} of {} tracks match \"{}\"",
                                    description,
                                    filtered_tracks.len(),
                                    tracks.len(),
                                    query
                                )
                            } else {
                                format!("{} · {} tracks", description, tracks.len())
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&desc_text).size(11.5).color(theme.text_muted),
                                )
                                .truncate(),
                            )
                            .on_hover_text(desc_text);
                        },
                    );

                    if !filtered_tracks.is_empty() {
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            let shuf_resp = dark_pill_button(ui, "Shuffle", Some(Icon::Shuffle));
                            if shuf_resp.clicked() {
                                let mut list = filtered_tracks.to_vec();
                                let mut rng = rand::thread_rng();
                                list.shuffle(&mut rng);
                                player.load_queue(list, 0);
                            }

                            ui.add_space(8.0);

                            let play_resp = white_pill_button(ui, "Play All", Some(Icon::Play));
                            if play_resp.clicked() {
                                player.load_queue(filtered_tracks.to_vec(), 0);
                            }
                        });
                    }
                });
            });

            ui.add_space(8.0);
        }

        if filtered_tracks.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                if let Some(ref ap) = ascii_pal {
                    let (_, _, _, _, default_empty) = songs_ascii_meta(title);
                    let label = if !query.is_empty() {
                        "NO MATCHES"
                    } else {
                        default_empty
                    };
                    crate::ui::ascii::paint_ascii_empty_state(ui, ap, label);
                    ui.add_space(6.0);
                    let hint = if !query.is_empty() {
                        format!("No results for \"{query}\"")
                    } else if title == "All Songs" {
                        "Add music folders in Settings to begin.".to_string()
                    } else {
                        "No tracks match this view yet.".to_string()
                    };
                    ui.label(RichText::new(hint).size(12.0).color(theme.text_muted));
                } else {
                    let (empty_icon_rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), egui::Sense::hover());
                    paint_icon(ui.painter(), Icon::Music, empty_icon_rect, theme.text_muted);
                    ui.add_space(6.0);
                    if query.is_empty() {
                        ui.label(RichText::new("No Tracks Found").size(16.0).color(theme.text_muted));
                        let hint = if title == "All Songs" {
                            "Add music folders in Settings to begin."
                        } else {
                            "No tracks match this view yet."
                        };
                        ui.label(RichText::new(hint).size(12.0).color(theme.text_muted));
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("No results for \"{}\"", query))
                                    .size(16.0)
                                    .color(theme.text_muted),
                            )
                            .wrap(),
                        );
                    }
                }
            });
        } else {
            ui.push_id(title, |ui| {
                render_track_table(
                    ui,
                    &filtered_tracks,
                    Some(tracks),
                    &mut state.selected_track_id,
                    player,
                    theme,
                    art_manager,
                    on_toggle_fav,
                    context_menu,
                    None,
                );
            });
        }
    });
}

/// Clean Multi-Column Track Table:
/// Columns:
/// - `#` (40px)
/// - `TITLE` (minmax 260px, 2.5fr) with 40x40 thumbnail and 2 stacked lines
/// - `ALBUM` (minmax 180px, 1.5fr, muted text #a1a1aa, properly separated column)
/// - `ADDED` (90px, relative date e.g. "2 d")
/// - `PLAYS` (70px, play count)
/// - `TIME` (75px, right-aligned duration e.g. "5:06" + heart toggle + more options)
#[allow(clippy::too_many_arguments)]
pub fn render_track_table(
    ui: &mut Ui,
    tracks: &[Track],
    queue_tracks: Option<&[Track]>,
    selected_track_id: &mut Option<i64>,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    on_toggle_fav: &mut Option<i64>,
    context_menu: &mut Option<TrackContextMenuState>,
    from_playlist_id: Option<i64>,
) {
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));
    let right_padding = 24.0;
    let total_width = (ui.available_width() - right_padding).max(280.0);
    let col_num_w = if ascii_pal.is_some() && tracks.len() >= 1000 {
        46.0
    } else {
        40.0
    };
    let col_added_w = 80.0;
    let col_plays_w = 60.0;
    let col_time_w = 95.0;
    let gap = 10.0;
    let total_gaps = gap * 5.0;
    let fixed_w = col_num_w + col_added_w + col_plays_w + col_time_w;
    let remaining_w = (total_width - fixed_w - total_gaps).max(100.0);

    let total_fr = 4.0;
    let col_title_w = remaining_w * 2.5 / total_fr;
    let col_album_w = remaining_w * 1.5 / total_fr;

    let x1 = col_num_w + gap;
    let x2 = x1 + col_title_w + gap;
    let x3 = x2 + col_album_w + gap;
    let x4 = x3 + col_added_w + gap;
    let x5 = x4 + col_plays_w + gap;

    let palette = BentoPalette::from_theme(theme);

    // Multi-Column Table Header
    let (header_rect, _) = ui.allocate_exact_size(vec2(total_width, 28.0), egui::Sense::hover());
    ui.painter().line_segment(
        [
            pos2(header_rect.min.x, header_rect.max.y),
            pos2(header_rect.max.x, header_rect.max.y),
        ],
        Stroke::new(1.0_f32, palette.seam),
    );

    ui.painter().text(
        pos2(header_rect.min.x + 20.0, header_rect.center().y),
        Align2::CENTER_CENTER,
        "#",
        FontId::proportional(11.0),
        palette.text_muted,
    );
    ui.painter().text(
        pos2(header_rect.min.x + x1 + 4.0, header_rect.center().y),
        Align2::LEFT_CENTER,
        "TITLE",
        FontId::proportional(11.0),
        palette.text_muted,
    );
    ui.painter().text(
        pos2(header_rect.min.x + x2, header_rect.center().y),
        Align2::LEFT_CENTER,
        "ALBUM",
        FontId::proportional(11.0),
        palette.text_muted,
    );
    ui.painter().text(
        pos2(header_rect.min.x + x3, header_rect.center().y),
        Align2::LEFT_CENTER,
        "ADDED",
        FontId::proportional(11.0),
        palette.text_muted,
    );
    ui.painter().text(
        if ascii_pal.is_some() {
            pos2(header_rect.min.x + x4 + col_plays_w - 4.0, header_rect.center().y)
        } else {
            pos2(header_rect.min.x + x4, header_rect.center().y)
        },
        if ascii_pal.is_some() {
            Align2::RIGHT_CENTER
        } else {
            Align2::LEFT_CENTER
        },
        "PLAYS",
        FontId::proportional(11.0),
        palette.text_muted,
    );
    ui.painter().text(
        pos2(header_rect.max.x - 4.0, header_rect.center().y),
        Align2::RIGHT_CENTER,
        "TIME",
        FontId::proportional(11.0),
        palette.text_muted,
    );

    ui.add_space(4.0);

    // Track Rows in ScrollArea (virtualized via show_rows; independent playlist_scroll ID salt)
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
        ScrollArea::vertical()
            .id_salt("playlist_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, 48.0, tracks.len() + 2, |ui, row_range| {
                // Prevent label text selection from intercepting row clicks and right-click menus
                ui.style_mut().interaction.selectable_labels = false;

                // Prefetch ±3 rows BEFORE rendering visible rows so visible rows stay on top of LIFO queue
                let pre_start = row_range.start.saturating_sub(3);
                for idx in pre_start..row_range.start {
                    if let Some(t) = tracks.get(idx) {
                        art_manager.prefetch_thumb(ui.ctx(), &t.path);
                    }
                }
                let post_start = row_range.end.min(tracks.len());
                let post_end = (row_range.end + 3).min(tracks.len());
                for idx in post_start..post_end {
                    if let Some(t) = tracks.get(idx) {
                        art_manager.prefetch_thumb(ui.ctx(), &t.path);
                    }
                }

                for idx in row_range {
                    let Some(track) = tracks.get(idx) else {
                        // Trailing 2 spacer rows = 96px scroll breathing room
                        let _ = ui.allocate_exact_size(vec2(total_width, 48.0), egui::Sense::hover());
                        continue;
                    };
                let is_current = player.current_track().map(|t| t.id) == Some(track.id);
                let is_selected = *selected_track_id == Some(track.id);

                let row_height = 48.0;
                let (row_rect, row_resp) = ui.allocate_exact_size(vec2(total_width, row_height), egui::Sense::click());
                let is_row_hovered = ui.rect_contains_pointer(row_rect);

                let row_bg = if is_current || is_selected {
                    palette.accent_soft
                } else if is_row_hovered {
                    palette.bg_card_hover
                } else {
                    Color32::TRANSPARENT
                };

                if row_bg != Color32::TRANSPARENT {
                    ui.painter().rect_filled(row_rect, Rounding::same(6.0), row_bg);
                }

                // Crisp 3.0px wide vertical indicator bar on left edge for active or selected row
                if is_selected || is_current {
                    let indicator_rect = Rect::from_min_max(
                        pos2(row_rect.min.x + 2.0, row_rect.min.y + 6.0),
                        pos2(row_rect.min.x + 5.0, row_rect.max.y - 6.0),
                    );
                    ui.painter().rect_filled(indicator_rect, Rounding::same(1.5), palette.accent);
                }

                // Col 0: # (40-46px; active row swaps to 3-column mini equalizer in Subtle ASCII)
                let index_rect = Rect::from_min_max(
                    pos2(row_rect.min.x + 6.0, row_rect.min.y + 8.0),
                    pos2(row_rect.min.x + col_num_w - 4.0, row_rect.max.y - 8.0),
                );
                if is_current {
                    if let Some(ref ap) = ascii_pal {
                        if is_row_hovered {
                            let play_state_icon = if player.engine.is_playing() {
                                Icon::Play
                            } else {
                                Icon::Pause
                            };
                            let icon_r = Rect::from_center_size(index_rect.center(), vec2(14.0, 14.0));
                            paint_icon(ui.painter(), play_state_icon, icon_r, palette.accent);
                        } else {
                            let cover_accent = art_manager.adaptive_accent(&track.path);
                            let meter_pal = ap.with_cover_accent(cover_accent, theme);
                            crate::ui::ascii::paint_mini_row_meter_in_ui(
                                ui,
                                index_rect,
                                &player.visualizer.band_values,
                                player.engine.is_playing(),
                                &meter_pal,
                            );
                        }
                    } else {
                        let play_state_icon = if player.engine.is_playing() { Icon::Play } else { Icon::Pause };
                        let icon_r = Rect::from_center_size(pos2(row_rect.min.x + 20.0, row_rect.center().y), vec2(14.0, 14.0));
                        paint_icon(ui.painter(), play_state_icon, icon_r, palette.accent);
                    }
                } else if let Some(ref ap) = ascii_pal {
                    let num_color = if is_selected {
                        palette.text_primary
                    } else if is_row_hovered {
                        palette.text_secondary
                    } else {
                        ap.index_prefix
                    };
                    let idx_str = crate::ui::ascii::format_track_index(idx + 1, tracks.len());
                    ui.painter().text(
                        pos2(index_rect.max.x, row_rect.center().y),
                        Align2::RIGHT_CENTER,
                        idx_str,
                        FontId::monospace(11.0),
                        num_color,
                    );
                } else {
                    let num_color = if is_selected || is_current {
                        palette.text_primary
                    } else if is_row_hovered {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    };
                    ui.painter().text(
                        pos2(row_rect.min.x + 20.0, row_rect.center().y),
                        Align2::CENTER_CENTER,
                        format!("{}", idx + 1),
                        FontId::proportional(12.0),
                        num_color,
                    );
                }

                // Col 1: TITLE (Square 40x40 thumbnail + 2 stacked lines)
                let title_start_x = row_rect.min.x + x1;
                let thumb_rect = Rect::from_min_size(
                    pos2(title_start_x, row_rect.center().y - 20.0),
                    vec2(40.0, 40.0),
                );

                let mut painted_thumb = false;
                if let Some(tex) = art_manager.get_or_load_thumb(ui.ctx(), &track.path) {
                    let img = egui::Image::new(tex).rounding(Rounding::same(6.0));
                    img.paint_at(ui, thumb_rect);
                    painted_thumb = true;
                }
                if !painted_thumb {
                    ui.painter().rect_filled(thumb_rect, Rounding::same(6.0), Color32::from_rgb(26, 26, 30));
                    let icon_r = Rect::from_center_size(thumb_rect.center(), vec2(16.0, 16.0));
                    paint_icon(ui.painter(), Icon::Music, icon_r, palette.text_muted);
                }

                // 2 stacked lines for title and artist/format badge
                let lines_rect = Rect::from_min_max(
                    pos2(title_start_x + 48.0, row_rect.min.y + 5.0),
                    pos2((title_start_x + col_title_w - 4.0).max(title_start_x + 50.0), row_rect.max.y - 5.0),
                );
                ui.allocate_new_ui(UiBuilder::new().max_rect(lines_rect).layout(Layout::top_down(egui::Align::Min)), |lines_ui| {
                    lines_ui.spacing_mut().item_spacing = vec2(0.0, 3.0);

                    let title_color = palette.text_primary;
                    lines_ui.add(egui::Label::new(RichText::new(track.display_title()).size(13.5).color(title_color).strong()).truncate());

                    lines_ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                        format_badge(ui, &track.format, track.is_lossless(), theme);
                        let artist_color = if is_selected || is_current {
                            palette.text_primary
                        } else if is_row_hovered {
                            palette.text_secondary
                        } else {
                            palette.text_muted
                        };
                        ui.add(egui::Label::new(RichText::new(track.display_artist()).size(11.5).color(artist_color)).truncate());
                    });
                });

                // Col 2: ALBUM (properly separated column, high contrast on hover/select)
                let album_rect = Rect::from_min_max(
                    pos2(row_rect.min.x + x2, row_rect.min.y),
                    pos2(row_rect.min.x + x2 + col_album_w, row_rect.max.y),
                );
                ui.allocate_new_ui(UiBuilder::new().max_rect(album_rect).layout(Layout::left_to_right(egui::Align::Center)), |album_ui| {
                    let album_color = if is_selected || is_current {
                        palette.text_primary
                    } else if is_row_hovered {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    };
                    album_ui.add(egui::Label::new(RichText::new(track.display_album()).size(12.0).color(album_color)).truncate());
                });

                // Col 3: ADDED (80px)
                let added_rect = Rect::from_min_max(
                    pos2(row_rect.min.x + x3, row_rect.min.y),
                    pos2(row_rect.min.x + x3 + col_added_w, row_rect.max.y),
                );
                ui.allocate_new_ui(UiBuilder::new().max_rect(added_rect).layout(Layout::left_to_right(egui::Align::Center)), |added_ui| {
                    let added_color = if is_selected || is_current {
                        palette.text_primary
                    } else if is_row_hovered {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    };
                    let mut txt = RichText::new(track.relative_added_str()).color(added_color);
                    txt = if ascii_pal.is_some() {
                        txt.font(FontId::monospace(11.0))
                    } else {
                        txt.size(12.0)
                    };
                    added_ui.label(txt);
                });

                // Col 4: PLAYS (60px, right-aligned monospace in Subtle ASCII)
                let plays_rect = Rect::from_min_max(
                    pos2(row_rect.min.x + x4, row_rect.min.y),
                    pos2(row_rect.min.x + x4 + col_plays_w - if ascii_pal.is_some() { 4.0 } else { 0.0 }, row_rect.max.y),
                );
                let plays_layout = if ascii_pal.is_some() {
                    Layout::right_to_left(egui::Align::Center)
                } else {
                    Layout::left_to_right(egui::Align::Center)
                };
                ui.allocate_new_ui(UiBuilder::new().max_rect(plays_rect).layout(plays_layout), |plays_ui| {
                    let plays_color = if is_selected || is_current {
                        palette.text_primary
                    } else if is_row_hovered {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    };
                    let mut txt = RichText::new(format!("{}", track.play_count)).color(plays_color);
                    txt = if ascii_pal.is_some() {
                        txt.font(FontId::monospace(11.0))
                    } else {
                        txt.size(12.0)
                    };
                    plays_ui.label(txt);
                });

                // Col 5: TIME (right-aligned duration + favorite button, fits cleanly inside total_width)
                let time_rect = Rect::from_min_max(
                    pos2(row_rect.min.x + x5, row_rect.min.y),
                    pos2(row_rect.max.x - 4.0, row_rect.max.y),
                );
                let mut fav_clicked = false;
                let mut more_clicked = false;
                ui.allocate_new_ui(UiBuilder::new().max_rect(time_rect).layout(Layout::right_to_left(egui::Align::Center)), |time_ui| {
                    let time_color = if is_selected || is_current {
                        palette.text_primary
                    } else if is_row_hovered {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    };
                    let mut dur_txt = RichText::new(track.formatted_duration()).color(time_color);
                    dur_txt = if ascii_pal.is_some() {
                        dur_txt.font(FontId::monospace(11.0))
                    } else {
                        dur_txt.size(12.0)
                    };
                    time_ui.label(dur_txt);

                    time_ui.add_space(8.0);

                    let (fav_icon, fav_color) = if track.favorite {
                        (Icon::Heart, Color32::from_rgb(239, 68, 68))
                    } else {
                        (Icon::HeartOutline, palette.text_muted)
                    };
                    let fav_resp = icon_button(time_ui, fav_icon, 13.0, fav_color);
                    if fav_resp.clicked() {
                        *on_toggle_fav = Some(track.id);
                        fav_clicked = true;
                    }

                    // Optional More actions trigger ("•••") on hover or if context menu is open for this track
                    let is_menu_open_for_this = context_menu.as_ref().is_some_and(|cm| cm.track.id == track.id);
                    if is_row_hovered || is_menu_open_for_this {
                        time_ui.add_space(4.0);
                        let more_color = if is_menu_open_for_this { palette.accent } else { palette.text_muted };
                        let more_resp = icon_button(time_ui, Icon::MoreHorizontal, 13.0, more_color);
                        if more_resp.clicked() {
                            more_clicked = true;
                            if is_menu_open_for_this {
                                *context_menu = None;
                            } else {
                                let anchor = pos2(more_resp.rect.right(), more_resp.rect.bottom() + 4.0);
                                *context_menu = Some(TrackContextMenuState::new(track.clone(), anchor, from_playlist_id));
                            }
                        }
                    }
                });

                if row_resp.hovered() && !fav_clicked && !more_clicked {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }

                if row_resp.secondary_clicked() {
                    let click_pos = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()).or(i.pointer.hover_pos())).unwrap_or(row_rect.center());
                    *context_menu = Some(TrackContextMenuState::new(track.clone(), click_pos, from_playlist_id));
                } else if row_resp.double_clicked() && !fav_clicked && !more_clicked {
                    let q = queue_tracks.unwrap_or(tracks);
                    let q_idx = q.iter().position(|t| t.id == track.id).unwrap_or(idx);
                    let pl_ctx = from_playlist_id.map(|id| id.to_string());
                    player.play_track_in_playlist(pl_ctx, q.to_vec(), q_idx);
                } else if row_resp.clicked() && !fav_clicked && !more_clicked {
                    *selected_track_id = Some(track.id);
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    fn sample_track(id: i64, title: &str, artist: &str, album: &str) -> Track {
        Track {
            id,
            path: format!("C:/music/{}.flac", title),
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            album_artist: artist.to_string(),
            genre: "Electronic".to_string(),
            year: 2024,
            track_number: id as u32,
            duration_secs: 215.0,
            bitrate_kbps: 920,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 25_000_000,
            play_count: 12,
            favorite: false,
            has_art: false,
            folder: "C:/music".to_string(),
            added_at: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_songs_view_rendering_empty() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut art_manager = AlbumArtManager::new();
                let mut state = SongsViewState::default();
                let mut on_toggle_fav = None;

                render_songs(
                    ui,
                    &[],
                    "",
                    &mut state,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut None,
                );
            });
        });
    }

    #[test]
    fn test_track_table_renders_with_tracks() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut art_manager = AlbumArtManager::new();
                let mut selected_id = None;
                let mut on_toggle_fav = None;
                let mut context_menu = None;

                let tracks = vec![
                    sample_track(1, "Neon Horizon", "Solaris", "Midnight Echoes"),
                    sample_track(2, "Velvet Sky", "Komorebi", "Aether"),
                ];

                render_track_table(
                    ui,
                    &tracks,
                    None,
                    &mut selected_id,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut context_menu,
                    None,
                );
            });
        });
    }

    #[test]
    fn test_clicking_more_button_opens_context_menu() {
        let ctx = egui::Context::default();
        let theme = Theme::from_name("dark", None);
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::new();
        let mut selected_id = None;
        let mut on_toggle_fav = None;
        let mut context_menu = None;

        let tracks = vec![
            sample_track(1, "Neon Horizon", "Solaris", "Midnight Echoes"),
        ];

        // Track 0 is at row_rect y in [28.0, 76.0] (28px header + 48px row)
        // With total_width = 1000.0, time column is at the right end.
        // Let's first move pointer over the row to see where the more button is allocated!
        let mut in0 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0))),
            time: Some(0.0),
            ..Default::default()
        };
        in0.events.push(egui::Event::PointerMoved(pos2(950.0, 50.0)));
        let _ = ctx.run(in0, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_track_table(
                    ui,
                    &tracks,
                    None,
                    &mut selected_id,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut context_menu,
                    None,
                );
            });
        });

        // Frame 1: Pointer pressed on more button
        let pt = pos2(892.0, 67.0);
        let mut in1 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0))),
            time: Some(0.1),
            ..Default::default()
        };
        in1.events.push(egui::Event::PointerButton {
            pos: pt,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let _ = ctx.run(in1, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_track_table(
                    ui,
                    &tracks,
                    None,
                    &mut selected_id,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut context_menu,
                    None,
                );
            });
        });

        // Frame 2: Pointer released on more button
        let mut in2 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0))),
            time: Some(0.15),
            ..Default::default()
        };
        in2.events.push(egui::Event::PointerButton {
            pos: pt,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        let _ = ctx.run(in2, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_track_table(
                    ui,
                    &tracks,
                    None,
                    &mut selected_id,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut context_menu,
                    None,
                );
            });
        });

        println!("After click context_menu: {:?}", context_menu);
        assert!(context_menu.is_some(), "Context menu must be opened after clicking the more button!");
    }

    #[test]
    fn test_track_table_selected_and_active_row_styling() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut art_manager = AlbumArtManager::new();
                let mut selected_id = Some(1);
                let mut on_toggle_fav = None;
                let mut context_menu = None;

                let tracks = vec![
                    sample_track(1, "Neon Horizon", "Solaris", "Midnight Echoes"),
                    sample_track(2, "Velvet Sky", "Komorebi", "Aether"),
                ];

                // Load queue and play track 2 as currently active track
                player.load_queue(tracks.clone(), 1);

                render_track_table(
                    ui,
                    &tracks,
                    None,
                    &mut selected_id,
                    &mut player,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut context_menu,
                    None,
                );
            });
        });
    }

    #[test]
    fn test_rapid_scroll_virtualizes_and_loads_visible_thumbs() {
        use image::{ImageBuffer, Rgba};
        use std::time::{Duration, Instant};

        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let music_dir = tempfile::TempDir::new().expect("music dir");

        let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(16, 16);
        for p in img.pixels_mut() {
            *p = Rgba([90, 180, 255, 255]);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let png = buf.into_inner();

        let tracks: Vec<Track> = (0..200)
            .map(|i| {
                let sub = music_dir.path().join(format!("alb_{i}"));
                std::fs::create_dir_all(&sub).unwrap();
                let track_file = sub.join(format!("track_{i}.flac"));
                std::fs::write(&track_file, format!("audio-{i}")).unwrap();
                std::fs::write(sub.join("cover.jpg"), &png).unwrap();
                let mut t = sample_track(i as i64 + 1, &format!("Track {i}"), "Artist", "Album");
                t.path = track_file.to_string_lossy().to_string();
                t
            })
            .collect();

        let ctx = egui::Context::default();
        let theme = Theme::from_name("Eclipse", None);
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::with_cache_dir(cache_dir.path().to_path_buf());
        let mut selected_id = None;
        let mut on_toggle_fav = None;
        let mut context_menu = None;

        let mut render_frame = |wheel_dy: f32, time: f64, art_mgr: &mut AlbumArtManager| {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 500.0))),
                time: Some(time),
                ..Default::default()
            };
            input.events.push(egui::Event::PointerMoved(pos2(400.0, 260.0)));
            if wheel_dy != 0.0 {
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, wheel_dy),
                    modifiers: Default::default(),
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    render_track_table(
                        ui,
                        &tracks,
                        None,
                        &mut selected_id,
                        &mut player,
                        &theme,
                        art_mgr,
                        &mut on_toggle_fav,
                        &mut context_menu,
                        None,
                    );
                });
            });
        };

        // Frame 0: scroll rapidly down ~4500px (~row 90) so deep rows become visible without loading row 50
        render_frame(-4500.0, 0.0, &mut art_manager);
        let start = Instant::now();
        let mut t = 0.016;
        while start.elapsed() < Duration::from_secs(2) {
            render_frame(0.0, t, &mut art_manager);
            t += 0.016;
            if (90..98).all(|i| art_manager.get(&tracks[i].path).is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        // Visible rows ~90..98 must have loaded thumbnails quickly, while unvisited row 185 was never requested
        for (i, t) in tracks.iter().enumerate().take(98).skip(90) {
            assert!(
                art_manager.get(&t.path).is_some(),
                "visible track {i} should have loaded thumbnail"
            );
        }
        assert!(
            art_manager.get(&tracks[185].path).is_none(),
            "off-screen row 185 should not have been requested or cached"
        );
    }
}
