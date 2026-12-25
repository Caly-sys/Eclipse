use crate::audio::PlayerController;
use crate::library::model::{Playlist, Track};
use crate::streams::controller::StreamController;
use crate::streams::provider::StreamTrack;
use crate::ui::art::{AlbumArtManager, ThumbTier};
use crate::ui::bento_theme::BentoPalette;
use crate::ui::components::{dark_pill_button, glass_button, white_pill_button};
use crate::ui::context_menu::TrackContextMenuState;
use crate::ui::icons::{icon_button, paint_icon, Icon};
use crate::ui::theme::{contrast_text_for, Theme};
use crate::ui::views::streams::cover_uv_for_rect;
use egui::{
    pos2, vec2, Align2, Color32, FontFamily, FontId, Layout, Rect, RichText, Rounding, ScrollArea,
    Sense, Stroke, Ui, UiBuilder,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaylistSort {
    #[default]
    CustomOrder,
    Title,
    Artist,
    Album,
    Duration,
}

impl PlaylistSort {
    pub const ALL: [Self; 5] = [
        Self::CustomOrder,
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::Duration,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CustomOrder => "Custom order",
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::Duration => "Duration",
        }
    }
}

#[derive(Default, Clone)]
pub struct PlaylistsViewState {
    pub selected_playlist_id: Option<i64>,
    pub new_playlist_name: String,
    pub is_creating: bool,
    pub filter_query: String,
    pub show_filter_input: bool,
    pub sort: PlaylistSort,
    pub show_add_tracks: bool,
    pub add_tracks_query: String,
    pub selected_track_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaylistActionBarResult {
    pub showed_download_button: bool,
}

/// Returns how many tracks in a playlist are remote/undownloaded streams.
pub fn count_playlist_missing_downloads(tracks: &[Track]) -> usize {
    tracks.iter().filter(|t| t.is_stream()).count()
}

#[allow(clippy::too_many_arguments)]
pub fn render_playlists(
    ui: &mut Ui,
    playlists: &[Playlist],
    playlist_tracks: &[Track],
    library_tracks: &[Track],
    state: &mut PlaylistsViewState,
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    on_toggle_fav: &mut Option<i64>,
    on_create_playlist: &mut Option<String>,
    on_edit_playlist: &mut Option<i64>,
    on_add_track: &mut Option<(i64, i64)>,
    context_menu: &mut Option<TrackContextMenuState>,
) {
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    if playlists.is_empty() {
        if let Some(ref ap) = ascii_pal {
            egui::Frame::none()
                .inner_margin(egui::Margin {
                    left: 24.0,
                    right: 24.0,
                    top: 14.0,
                    bottom: 0.0,
                })
                .show(ui, |ui| {
                    crate::ui::ascii::paint_tab_header(
                        ui,
                        "PLAYLISTS",
                        1,
                        "All Playlists",
                        Some("0 PLAYLISTS"),
                        ap,
                        theme.text_primary,
                        |_| {},
                    );
                });
        }
        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_ascii_empty_state(ui, ap, "NO PLAYLISTS");
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Create custom playlists to organize your favorite tracks.")
                        .size(12.5)
                        .color(theme.text_muted),
                );
            } else {
                ui.add_space(12.0);
                let (icon_rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), egui::Sense::hover());
                paint_icon(ui.painter(), Icon::Playlist, icon_rect, theme.text_muted);
                ui.add_space(12.0);
                ui.label(RichText::new("No Playlists Yet").size(20.0).color(theme.text_primary).strong());
                ui.label(RichText::new("Create custom playlists to organize your favorite tracks.").size(13.0).color(theme.text_muted));
            }
            ui.add_space(16.0);

            if !state.is_creating {
                let create_btn = white_pill_button(ui, "Create Playlist", Some(Icon::Plus));
                if create_btn.clicked() {
                    state.is_creating = true;
                }
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Name:").color(theme.text_secondary));
                    ui.add(egui::TextEdit::singleline(&mut state.new_playlist_name).desired_width(200.0));
                    let save_btn = egui::Button::new(
                        RichText::new("Save")
                            .color(crate::ui::theme::contrast_text_for(theme.accent))
                            .strong(),
                    )
                        .fill(theme.accent)
                        .rounding(Rounding::same(6.0));
                    if ui.add(save_btn).clicked() {
                        let name = state.new_playlist_name.trim();
                        if !name.is_empty() {
                            *on_create_playlist = Some(name.to_string());
                            state.new_playlist_name.clear();
                            state.is_creating = false;
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        state.is_creating = false;
                    }
                });
            }
        });
        return;
    }

    // Ensure a playlist is selected
    if state.selected_playlist_id.is_none()
        || !playlists.iter().any(|p| Some(p.id) == state.selected_playlist_id)
    {
        state.selected_playlist_id = Some(playlists[0].id);
    }

    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

    // Top playlist switcher bar (padded inside flush view so header wash stays full-bleed)
    egui::Frame::none()
        .inner_margin(egui::Margin {
            left: 24.0,
            right: 24.0,
            top: 12.0,
            bottom: 8.0,
        })
        .show(ui, |ui| {
            if let Some(ref ap) = ascii_pal {
                let stat = format!("{} PLAYLISTS", playlists.len());
                crate::ui::ascii::paint_tab_header(
                    ui,
                    "PLAYLISTS",
                    1,
                    "All Playlists",
                    Some(&stat),
                    ap,
                    theme.text_primary,
                    |_| {},
                );
            }
            ui.horizontal(|ui| {
                let switcher_w = (ui.available_width() - 136.0).max(80.0);
                ScrollArea::horizontal()
                    .id_salt("playlists_top_switcher_scroll")
                    .max_width(switcher_w)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                        for pl in playlists {
                            let is_active = state.selected_playlist_id == Some(pl.id);
                            let short_name = if pl.name.chars().count() > 24 {
                                format!("{}...", pl.name.chars().take(21).collect::<String>())
                            } else {
                                pl.name.clone()
                            };
                            let label = format!("{} ({})", short_name, pl.track_count);
                            let pill_resp = glass_button(ui, &label, is_active, theme);
                            let pill_resp = if short_name != pl.name {
                                pill_resp.on_hover_text(&pl.name)
                            } else {
                                pill_resp
                            };
                            if pill_resp.clicked() {
                                state.selected_playlist_id = Some(pl.id);
                            }
                        }
                    });

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    let add_btn = dark_pill_button(ui, "New Playlist", Some(Icon::Plus));
                    if add_btn.clicked() {
                        state.is_creating = !state.is_creating;
                    }
                });
            });

            if state.is_creating {
                ui.add_space(6.0);
                let mut frame = theme.glass_frame(8.0);
                frame.inner_margin = egui::Margin::same(10.0);
                frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Name:").color(theme.text_secondary));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.new_playlist_name)
                                .desired_width(200.0),
                        );
                        let create_btn = egui::Button::new(
                            RichText::new("Create")
                                .color(crate::ui::theme::contrast_text_for(theme.accent))
                                .strong(),
                        )
                        .fill(theme.accent)
                        .rounding(Rounding::same(6.0));
                        if ui.add(create_btn).clicked() {
                            let name = state.new_playlist_name.trim();
                            if !name.is_empty() {
                                *on_create_playlist = Some(name.to_string());
                                state.new_playlist_name.clear();
                                state.is_creating = false;
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            state.is_creating = false;
                        }
                    });
                });
            }
        });

    let selected_pl = playlists
        .iter()
        .find(|p| Some(p.id) == state.selected_playlist_id)
        .unwrap_or(&playlists[0]);

    render_playlist_detail(
        ui,
        selected_pl,
        playlist_tracks,
        library_tracks,
        state,
        player,
        stream_controller,
        theme,
        art_manager,
        on_toggle_fav,
        on_edit_playlist,
        on_add_track,
        context_menu,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn render_playlist_detail(
    ui: &mut Ui,
    playlist: &Playlist,
    tracks: &[Track],
    library_tracks: &[Track],
    state: &mut PlaylistsViewState,
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    on_toggle_fav: &mut Option<i64>,
    on_edit_playlist: &mut Option<i64>,
    on_add_track: &mut Option<(i64, i64)>,
    context_menu: &mut Option<TrackContextMenuState>,
) {
    let palette = BentoPalette::from_theme(theme);

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

        // 1. Clean Spotify-Inspired Hero Header (full-bleed wash)
        render_playlist_hero_header(
            ui,
            playlist,
            tracks,
            theme,
            art_manager,
            on_edit_playlist,
        );

        egui::Frame::none()
            .inner_margin(egui::Margin {
                left: 24.0,
                right: 24.0,
                top: 12.0,
                bottom: 16.0,
            })
            .show(ui, |ui| {
                // 2. Primary Action Bar (circular Play, Shuffle, conditional Download | filter + sort)
                let _ = render_playlist_action_bar(
                    ui,
                    tracks,
                    state,
                    player,
                    stream_controller,
                    theme,
                    playlist.id,
                );

                ui.add_space(10.0);

                // 3. Secondary Action Row (+ Add | Name & details)
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                    if dark_theme_pill(ui, "Add", Some(Icon::Plus), state.show_add_tracks, &palette)
                        .clicked()
                    {
                        state.show_add_tracks = !state.show_add_tracks;
                    }
                    if dark_theme_pill(ui, "Name & details", Some(Icon::Edit), false, &palette)
                        .clicked()
                    {
                        *on_edit_playlist = Some(playlist.id);
                    }
                });

                if state.show_add_tracks {
                    ui.add_space(8.0);
                    render_add_tracks_drawer(
                        ui,
                        playlist.id,
                        tracks,
                        library_tracks,
                        state,
                        &palette,
                        on_add_track,
                    );
                }

                let detail_ascii = (crate::ui::ascii::active_style(ui.ctx())
                    == crate::config::AsciiStyle::Subtle)
                    .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));
                if detail_ascii.is_some() {
                    ui.add_space(6.0);
                    crate::ui::ascii::paint_detail_seam_divider(ui, theme);
                    ui.add_space(6.0);
                } else {
                    ui.add_space(10.0);
                }

                // 4. Tidy 4-Column Track Table (# | Title | Album | Duration)
                if tracks.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(36.0);
                        if let Some(ref ap) = detail_ascii {
                            crate::ui::ascii::paint_ascii_empty_state(ui, ap, "EMPTY PLAYLIST");
                        } else {
                            ui.add_space(12.0);
                            let (empty_icon_rect, _) =
                                ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                            paint_icon(
                                ui.painter(),
                                Icon::Music,
                                empty_icon_rect,
                                palette.text_muted,
                            );
                        }
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Playlist is Empty")
                                .size(16.0)
                                .color(palette.text_secondary)
                                .strong(),
                        );
                        ui.label(
                            RichText::new("Use + Add above to pick songs from your library.")
                                .size(12.0)
                                .color(palette.text_muted),
                        );
                    });
                } else {
                    let mut visible_tracks =
                        filter_and_sort_playlist_tracks(tracks, &state.filter_query, state.sort);

                    if visible_tracks.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space(40.0);
                            let (empty_icon_rect, _) =
                                ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                            paint_icon(
                                ui.painter(),
                                Icon::Search,
                                empty_icon_rect,
                                palette.text_muted,
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "No tracks matching \"{}\"",
                                    state.filter_query.trim()
                                ))
                                .size(15.0)
                                .color(palette.text_muted),
                            );
                        });
                    } else {
                        ui.push_id(("playlist_table", playlist.id), |ui| {
                            render_playlist_track_table(
                                ui,
                                &mut visible_tracks,
                                &mut state.selected_track_id,
                                player,
                                &palette,
                                art_manager,
                                on_toggle_fav,
                                context_menu,
                                playlist.id,
                            );
                        });
                    }
                }
            });
    });
}

fn filter_and_sort_playlist_tracks(tracks: &[Track], filter: &str, sort: PlaylistSort) -> Vec<Track> {
    let query = filter.trim().to_lowercase();
    let mut list: Vec<Track> = if query.is_empty() {
        tracks.to_vec()
    } else {
        tracks
            .iter()
            .filter(|t| {
                t.display_title().to_lowercase().contains(&query)
                    || t.display_artist().to_lowercase().contains(&query)
                    || t.display_album().to_lowercase().contains(&query)
            })
            .cloned()
            .collect()
    };

    match sort {
        PlaylistSort::CustomOrder => {}
        PlaylistSort::Title => {
            list.sort_by_cached_key(|t| t.display_title().to_lowercase());
        }
        PlaylistSort::Artist => {
            list.sort_by_cached_key(|t| t.display_artist().to_lowercase());
        }
        PlaylistSort::Album => {
            list.sort_by_cached_key(|t| t.display_album().to_lowercase());
        }
        PlaylistSort::Duration => {
            list.sort_by(|a, b| a.duration_secs.total_cmp(&b.duration_secs));
        }
    }
    list
}

fn blend_surface(base: Color32, tint: Color32, weight: f32) -> Color32 {
    let w = weight.clamp(0.0, 1.0);
    let inv = 1.0 - w;
    Color32::from_rgb(
        (base.r() as f32 * inv + tint.r() as f32 * w).round() as u8,
        (base.g() as f32 * inv + tint.g() as f32 * w).round() as u8,
        (base.b() as f32 * inv + tint.b() as f32 * w).round() as u8,
    )
}

pub fn render_playlist_hero_header(
    ui: &mut Ui,
    playlist: &Playlist,
    tracks: &[Track],
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    on_edit_playlist: &mut Option<i64>,
) {
    let palette = BentoPalette::from_theme(theme);
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));
    let header_height = 204.0;
    let avail_w = ui.available_width().max(260.0);
    let (header_rect, _) = ui.allocate_exact_size(vec2(avail_w, header_height), Sense::hover());

    // Seamless full-bleed top-to-bottom tinted wash fading into bg_center (translucent in Subtle ASCII so DotGrid shows)
    let (wash_top, wash_bottom) = if ascii_pal.is_some() {
        (
            Color32::from_rgba_unmultiplied(
                palette.accent.r(),
                palette.accent.g(),
                palette.accent.b(),
                42,
            ),
            Color32::TRANSPARENT,
        )
    } else {
        (
            blend_surface(palette.bg_center, palette.accent, 0.18),
            palette.bg_center,
        )
    };
    let mut mesh = egui::epaint::Mesh::default();
    let base_idx = mesh.vertices.len() as u32;
    mesh.colored_vertex(header_rect.left_top(), wash_top);
    mesh.colored_vertex(header_rect.right_top(), wash_top);
    mesh.colored_vertex(header_rect.right_bottom(), wash_bottom);
    mesh.colored_vertex(header_rect.left_bottom(), wash_bottom);
    mesh.add_triangle(base_idx, base_idx + 1, base_idx + 2);
    mesh.add_triangle(base_idx, base_idx + 2, base_idx + 3);
    ui.painter().add(egui::Shape::mesh(mesh));

    // Left: strict 1:1 160x160 rounded square cover (aligned with 24px content margin below)
    let cover_side = 160.0_f32;
    let cover_rect = Rect::from_min_size(
        pos2(header_rect.min.x + 24.0, header_rect.min.y + 22.0),
        vec2(cover_side, cover_side),
    );
    let cover_rounding = Rounding::same(8.0);
    // Soft dark drop shadow beneath cover
    ui.painter().rect_filled(
        cover_rect.translate(vec2(0.0, 4.0)),
        cover_rounding,
        Color32::from_rgba_unmultiplied(0, 0, 0, 85),
    );

    let cover_resp = ui.interact(
        cover_rect,
        ui.id().with(("playlist_hero_cover", playlist.id)),
        Sense::click(),
    );

    let mut painted_cover = false;
    if let Some(ref custom_cover) = playlist.cover_path {
        if let Some(tex) = art_manager.get_or_load_thumb_tier(ui.ctx(), custom_cover, ThumbTier::Card) {
            let uv = cover_uv_for_rect(tex.size_vec2(), cover_rect.size());
            egui::Image::new(tex)
                .uv(uv)
                .rounding(cover_rounding)
                .paint_at(ui, cover_rect);
            painted_cover = true;
        }
    }
    if !painted_cover {
        if let Some(first_track) = tracks.first() {
            if let Some(tex) =
                art_manager.get_or_load_thumb_tier(ui.ctx(), &first_track.path, ThumbTier::Card)
            {
                let uv = cover_uv_for_rect(tex.size_vec2(), cover_rect.size());
                egui::Image::new(tex)
                    .uv(uv)
                    .rounding(cover_rounding)
                    .paint_at(ui, cover_rect);
                painted_cover = true;
            }
        }
    }

    if !painted_cover {
        ui.painter()
            .rect_filled(cover_rect, cover_rounding, palette.bg_card);
        let icon_rect = Rect::from_center_size(cover_rect.center(), vec2(48.0, 48.0));
        paint_icon(ui.painter(), Icon::Playlist, icon_rect, palette.text_muted);
    }
    ui.painter()
        .rect_stroke(cover_rect, cover_rounding, Stroke::new(1.0_f32, palette.seam));
    if let Some(ref ap) = ascii_pal {
        crate::ui::ascii::paint_corner_brackets(ui.painter(), cover_rect, ap);
    }

    if cover_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(
            cover_rect,
            cover_rounding,
            Color32::from_black_alpha(135),
        );
        let edit_icon_r = Rect::from_center_size(
            pos2(cover_rect.center().x, cover_rect.center().y - 8.0),
            vec2(18.0, 18.0),
        );
        paint_icon(ui.painter(), Icon::Edit, edit_icon_r, Color32::WHITE);
        ui.painter().text(
            pos2(cover_rect.center().x, cover_rect.center().y + 14.0),
            Align2::CENTER_CENTER,
            "Edit cover",
            FontId::proportional(11.5),
            Color32::WHITE,
        );
    }
    if cover_resp.clicked() {
        *on_edit_playlist = Some(playlist.id);
    }

    // Right: large bold display title (38px) + subtle track count & duration summary
    let text_left = cover_rect.max.x + 22.0;
    let text_area = Rect::from_min_max(
        pos2(text_left, header_rect.min.y + 22.0),
        pos2((header_rect.max.x - 24.0).max(text_left + 80.0), cover_rect.max.y),
    );
    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(text_area)
            .layout(Layout::bottom_up(egui::Align::Min)),
        |text_ui| {
            text_ui.spacing_mut().item_spacing = vec2(0.0, 8.0);

            let total_duration = Playlist::formatted_total_duration(tracks);
            if let Some(ref ap) = ascii_pal {
                let spec = format!("PLAYLIST // {} TRACKS // {}", tracks.len(), total_duration);
                text_ui.label(
                    RichText::new(spec)
                        .font(FontId::monospace(11.5))
                        .color(ap.index_prefix),
                );
            } else {
                let count_str = if tracks.len() == 1 {
                    "1 track".to_string()
                } else {
                    format!("{} tracks", tracks.len())
                };
                let summary_text = format!("{count_str} · {total_duration}");
                text_ui.label(
                    RichText::new(summary_text)
                        .size(13.0)
                        .color(palette.text_muted),
                );
            }

            text_ui.add(
                egui::Label::new(
                    RichText::new(&playlist.name)
                        .size(38.0)
                        .color(palette.text_primary)
                        .strong(),
                )
                .truncate(),
            );
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub fn render_playlist_action_bar(
    ui: &mut Ui,
    tracks: &[Track],
    state: &mut PlaylistsViewState,
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    theme: &Theme,
    playlist_id: i64,
) -> PlaylistActionBarResult {
    let palette = BentoPalette::from_theme(theme);
    let mut outcome = PlaylistActionBarResult::default();

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 0.0);
        let is_this_playlist_active =
            player.active_playlist_id.as_deref() == Some(&playlist_id.to_string());
        let is_playing = player.engine.is_playing() && is_this_playlist_active;

        // 1. Large 44x44 circular accent Play/Pause button
        let (play_rect, play_resp) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
        if play_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let play_bg = if play_resp.hovered() {
            blend_surface(palette.accent, Color32::WHITE, 0.12)
        } else {
            palette.accent
        };
        let play_r = if play_resp.hovered() { 22.5 } else { 22.0 };
        ui.painter().circle_filled(play_rect.center(), play_r, play_bg);
        let play_fg = contrast_text_for(play_bg);
        let play_icon = if is_playing { Icon::Pause } else { Icon::Play };
        let icon_offset_x = if is_playing { 0.0 } else { 1.5 };
        paint_icon(
            ui.painter(),
            play_icon,
            Rect::from_center_size(
                pos2(play_rect.center().x + icon_offset_x, play_rect.center().y),
                vec2(17.0, 17.0),
            ),
            play_fg,
        );
        if play_resp
            .on_hover_text(if is_playing { "Pause" } else { "Play" })
            .clicked()
            && !tracks.is_empty()
        {
            if is_playing {
                player.pause();
            } else if is_this_playlist_active && player.engine.is_paused() {
                player.toggle_playback();
            } else {
                player.load_queue_with_context(Some(playlist_id.to_string()), tracks.to_vec(), 0);
            }
        }

        // 2. Clean Shuffle icon toggle button
        let (shuf_rect, shuf_resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
        if shuf_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui.painter()
                .circle_filled(shuf_rect.center(), 17.0, palette.bg_card_hover);
        } else if player.shuffle {
            ui.painter()
                .circle_filled(shuf_rect.center(), 17.0, palette.accent_soft);
        }
        let shuf_fg = if player.shuffle {
            palette.accent
        } else if shuf_resp.hovered() {
            palette.text_primary
        } else {
            palette.text_muted
        };
        paint_icon(
            ui.painter(),
            Icon::Shuffle,
            Rect::from_center_size(shuf_rect.center(), vec2(17.0, 17.0)),
            shuf_fg,
        );
        if shuf_resp
            .on_hover_text(if player.shuffle {
                "Shuffle on"
            } else {
                "Enable shuffle"
            })
            .clicked()
        {
            player.set_shuffle(!player.shuffle);
        }

        // 3. Conditional circular Download button (only when undownloaded/remote tracks remain)
        let missing_count = count_playlist_missing_downloads(tracks);
        if missing_count > 0 {
            outcome.showed_download_button = true;
            let (dl_rect, dl_resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
            if dl_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter()
                    .circle_filled(dl_rect.center(), 16.0, palette.bg_card_hover);
            }
            let dl_color = if dl_resp.hovered() {
                palette.text_primary
            } else {
                palette.text_muted
            };
            ui.painter().circle_stroke(
                dl_rect.center(),
                15.0,
                Stroke::new(1.5_f32, dl_color),
            );
            paint_icon(
                ui.painter(),
                Icon::Download,
                Rect::from_center_size(dl_rect.center(), vec2(14.0, 14.0)),
                dl_color,
            );
            if dl_resp
                .on_hover_text(format!("Download missing ({missing_count})"))
                .clicked()
            {
                let missing_stream_tracks: Vec<StreamTrack> = tracks
                    .iter()
                    .filter(|t| t.is_stream())
                    .map(|t| {
                        t.to_stream_track().unwrap_or_else(|| {
                            StreamTrack::new(
                                &t.path,
                                &t.title,
                                &t.artist,
                                &t.album,
                                t.duration_secs,
                               None,
                                t.path.clone(),
                                "deezer",
                            )
                        })
                    })
                    .collect();
                stream_controller.download_tracks_batch(missing_stream_tracks);
            }
        }

        // Right: sort dropdown + compact inline filter toggle
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

            // Sort dropdown popup
            let sort_popup_id = ui.make_persistent_id(("playlist_sort_popup", playlist_id));
            let sort_galley = ui.painter().layout_no_wrap(
                state.sort.label().to_string(),
                FontId::proportional(12.0),
                palette.text_secondary,
            );
            let sort_w = sort_galley.size().x + 28.0;
            let (sort_rect, sort_resp) = ui.allocate_exact_size(vec2(sort_w, 28.0), Sense::click());
            if sort_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter()
                    .rect_filled(sort_rect, Rounding::same(6.0), palette.bg_card_hover);
            }
            let sort_fg = if sort_resp.hovered() {
                palette.text_primary
            } else {
                palette.text_secondary
            };
            ui.painter().galley(
                pos2(sort_rect.min.x + 8.0, sort_rect.center().y - sort_galley.size().y * 0.5),
                sort_galley,
                sort_fg,
            );
            paint_icon(
                ui.painter(),
                Icon::ChevronDown,
                Rect::from_center_size(pos2(sort_rect.max.x - 11.0, sort_rect.center().y), vec2(11.0, 11.0)),
                sort_fg,
            );
            if sort_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(sort_popup_id));
            }

            if ui.memory(|m| m.is_popup_open(sort_popup_id)) {
                let anchor = pos2((sort_rect.max.x - 156.0).max(8.0), sort_rect.max.y + 4.0);
                let area_resp = egui::Area::new(sort_popup_id.with("area"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(anchor)
                    .show(ui.ctx(), |pui| {
                        egui::Frame::none()
                            .fill(palette.bg_card)
                            .stroke(Stroke::new(1.0_f32, palette.seam))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(egui::Margin::same(6.0))
                            .show(pui, |ui| {
                                ui.set_min_width(142.0);
                                ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                                for opt in PlaylistSort::ALL {
                                    let active = state.sort == opt;
                                    let fg = if active { palette.accent } else { palette.text_primary };
                                    let btn = ui.add(
                                        egui::Button::new(RichText::new(opt.label()).size(12.0).color(fg))
                                            .fill(if active { palette.accent_soft } else { Color32::TRANSPARENT })
                                            .stroke(Stroke::NONE)
                                            .rounding(Rounding::same(5.0))
                                            .min_size(vec2(140.0, 26.0)),
                                    );
                                    if btn.clicked() {
                                        state.sort = opt;
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            });
                    });
                if area_resp.response.clicked_elsewhere() && !sort_resp.clicked() {
                    ui.memory_mut(|m| m.close_popup());
                }
            }

            // Inline filter toggle + collapsible search box
            let filter_open = state.show_filter_input || !state.filter_query.is_empty();
            if filter_open {
                render_filter_input(ui, &mut state.filter_query, theme, &palette);
            }
            let (fbtn_rect, fbtn_resp) = ui.allocate_exact_size(vec2(30.0, 28.0), Sense::click());
            if fbtn_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter()
                    .rect_filled(fbtn_rect, Rounding::same(6.0), palette.bg_card_hover);
            } else if filter_open {
                ui.painter()
                    .rect_filled(fbtn_rect, Rounding::same(6.0), palette.bg_card);
            }
            paint_icon(
                ui.painter(),
                Icon::Search,
                Rect::from_center_size(fbtn_rect.center(), vec2(14.0, 14.0)),
                if filter_open {
                    palette.accent
                } else if fbtn_resp.hovered() {
                    palette.text_primary
                } else {
                    palette.text_muted
                },
            );
            if fbtn_resp.on_hover_text("Filter playlist tracks").clicked() {
                if state.show_filter_input {
                    state.show_filter_input = false;
                    state.filter_query.clear();
                } else {
                    state.show_filter_input = true;
                }
            }
        });
    });

    outcome
}

fn dark_theme_pill(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    active: bool,
    palette: &BentoPalette,
) -> egui::Response {
    let fg = palette.text_primary;
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.0), fg);
    let icon_w = if icon.is_some() { 16.0 } else { 0.0 };
    let pad_l = 12.0;
    let pad_r = 14.0;
    let height = 29.0;
    let width = galley.size().x + icon_w + pad_l + pad_r;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if active {
        palette.accent_soft
    } else if resp.hovered() {
        palette.bg_card_hover
    } else {
        palette.bg_card
    };
    let stroke_col = if active { palette.accent } else { palette.seam };
    ui.painter().rect_filled(rect, Rounding::same(14.5), fill);
    ui.painter()
        .rect_stroke(rect, Rounding::same(14.5), Stroke::new(1.0_f32, stroke_col));
    let mut cur_x = rect.min.x + pad_l;
    if let Some(ic) = icon {
        let icon_r = Rect::from_center_size(pos2(cur_x + 5.5, rect.center().y), vec2(11.5, 11.5));
        paint_icon(ui.painter(), ic, icon_r, fg);
        cur_x += icon_w;
    }
    ui.painter().galley(
        pos2(cur_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    resp
}

fn render_add_tracks_drawer(
    ui: &mut Ui,
    playlist_id: i64,
    playlist_tracks: &[Track],
    library_tracks: &[Track],
    state: &mut PlaylistsViewState,
    palette: &BentoPalette,
    on_add_track: &mut Option<(i64, i64)>,
) {
    let existing_ids: std::collections::HashSet<i64> =
        playlist_tracks.iter().map(|t| t.id).collect();
    egui::Frame::none()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0_f32, palette.seam))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 8.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Add tracks from your library")
                        .size(12.5)
                        .color(palette.text_primary)
                        .strong(),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, Icon::Close, 13.0, palette.text_muted).clicked() {
                        state.show_add_tracks = false;
                    }
                });
            });

            ui.add(
                egui::TextEdit::singleline(&mut state.add_tracks_query)
                    .hint_text(
                        RichText::new("Search local songs by title, artist, or album...")
                            .size(12.0)
                            .color(palette.text_muted),
                    )
                    .desired_width(ui.available_width().min(360.0))
                    .text_color(palette.text_primary),
            );

            let q = state.add_tracks_query.trim().to_lowercase();
            let candidates: Vec<&Track> = library_tracks
                .iter()
                .filter(|t| !existing_ids.contains(&t.id))
                .filter(|t| {
                    q.is_empty()
                        || t.display_title().to_lowercase().contains(&q)
                        || t.display_artist().to_lowercase().contains(&q)
                        || t.display_album().to_lowercase().contains(&q)
                })
                .take(8)
                .collect();

            if candidates.is_empty() {
                ui.label(
                    RichText::new("No matching library tracks available to add.")
                        .size(12.0)
                        .color(palette.text_muted),
                );
            } else {
                for trk in candidates {
                    ui.horizontal(|ui| {
                        let label = format!("{} — {}", trk.display_title(), trk.display_artist());
                        ui.add(
                            egui::Label::new(
                                RichText::new(&label).size(12.0).color(palette.text_secondary),
                            )
                            .truncate(),
                        );
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            if dark_theme_pill(ui, "Add", Some(Icon::Plus), false, palette)
                                .clicked()
                            {
                                *on_add_track = Some((playlist_id, trk.id));
                            }
                        });
                    });
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn render_playlist_track_table(
    ui: &mut Ui,
    tracks: &mut [Track],
    selected_track_id: &mut Option<i64>,
    player: &mut PlayerController,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    on_toggle_fav: &mut Option<i64>,
    context_menu: &mut Option<TrackContextMenuState>,
    playlist_id: i64,
) {
    let total_width = ui.available_width().max(260.0);
    let show_album = total_width >= 520.0;
    let col_num_w = 38.0;
    let col_time_w = 82.0;
    let gap = 10.0;
    let fixed_w = col_num_w + col_time_w + gap * 2.0 + if show_album { gap } else { 0.0 };
    let flex_w = (total_width - fixed_w).max(120.0);
    let (col_title_w, col_album_w) = if show_album {
        (flex_w * 0.60, flex_w * 0.40)
    } else {
        (flex_w, 0.0)
    };

    let x_title = col_num_w + gap;
    let x_album = x_title + col_title_w + gap;

    // 4-Column Header: # | Title | Album | Clock icon Duration (zero Added by / avatars)
    let (header_rect, _) = ui.allocate_exact_size(vec2(total_width, 28.0), Sense::hover());
    ui.painter().line_segment(
        [
            pos2(header_rect.min.x, header_rect.max.y),
            pos2(header_rect.max.x, header_rect.max.y),
        ],
        Stroke::new(1.0_f32, palette.seam),
    );
    ui.painter().text(
        pos2(header_rect.min.x + col_num_w * 0.5, header_rect.center().y),
        Align2::CENTER_CENTER,
        "#",
        FontId::proportional(11.0),
        palette.text_muted,
    );
    ui.painter().text(
        pos2(header_rect.min.x + x_title, header_rect.center().y),
        Align2::LEFT_CENTER,
        "Title",
        FontId::proportional(11.5),
        palette.text_muted,
    );
    if show_album {
        ui.painter().text(
            pos2(header_rect.min.x + x_album, header_rect.center().y),
            Align2::LEFT_CENTER,
            "Album",
            FontId::proportional(11.5),
            palette.text_muted,
        );
    }
    paint_icon(
        ui.painter(),
        Icon::Clock,
        Rect::from_center_size(pos2(header_rect.max.x - 16.0, header_rect.center().y), vec2(13.0, 13.0)),
        palette.text_muted,
    );

    ui.add_space(4.0);

    let row_height = 52.0;
    let total_rows = tracks.len() + 1;
    let pl_ctx = playlist_id.to_string();

    ScrollArea::vertical()
        .id_salt(("playlist_4col_scroll", playlist_id))
        .auto_shrink([false, false])
        .show_rows(ui, row_height, total_rows, |ui, row_range| {
            let row_w = ui.available_width().min(total_width).max(200.0);
            for idx in row_range {
                let Some(track) = tracks.get(idx) else {
                    let _ = ui.allocate_exact_size(vec2(row_w, row_height), Sense::hover());
                    continue;
                };

                let is_current = player.current_track().map(|t| t.id) == Some(track.id);
                let is_selected = *selected_track_id == Some(track.id);

                let (row_rect, row_resp) =
                    ui.allocate_exact_size(vec2(row_w, row_height), Sense::click());
                let is_row_hovered = ui.rect_contains_pointer(row_rect);

                if is_current || is_selected {
                    ui.painter()
                        .rect_filled(row_rect, Rounding::same(6.0), palette.accent_soft);
                } else if is_row_hovered {
                    ui.painter()
                        .rect_filled(row_rect, Rounding::same(6.0), palette.bg_card_hover);
                }

                // Col 1: # / Play icon on hover
                let idx_center = pos2(row_rect.min.x + col_num_w * 0.5, row_rect.center().y);
                if is_current {
                    let ic = if player.engine.is_playing() { Icon::Play } else { Icon::Pause };
                    paint_icon(
                        ui.painter(),
                        ic,
                        Rect::from_center_size(idx_center, vec2(13.0, 13.0)),
                        palette.accent,
                    );
                } else if is_row_hovered {
                    paint_icon(
                        ui.painter(),
                        Icon::Play,
                        Rect::from_center_size(idx_center, vec2(13.0, 13.0)),
                        palette.text_primary,
                    );
                } else {
                    ui.painter().text(
                        idx_center,
                        Align2::CENTER_CENTER,
                        format!("{}", idx + 1),
                        FontId::new(11.5, FontFamily::Monospace),
                        palette.text_muted,
                    );
                }

                // Col 2: 40x40 strict 1:1 rounded cover + stacked Title / Artist
                let title_x = row_rect.min.x + x_title;
                let thumb_rect =
                    Rect::from_min_size(pos2(title_x, row_rect.center().y - 20.0), vec2(40.0, 40.0));
                let mut painted_thumb = false;
                if let Some(tex) = art_manager.get_or_load_thumb(ui.ctx(), &track.path) {
                    let uv = cover_uv_for_rect(tex.size_vec2(), thumb_rect.size());
                    egui::Image::new(tex)
                        .uv(uv)
                        .rounding(Rounding::same(6.0))
                        .paint_at(ui, thumb_rect);
                    painted_thumb = true;
                }
                if !painted_thumb {
                    ui.painter()
                        .rect_filled(thumb_rect, Rounding::same(6.0), palette.bg_card);
                    paint_icon(
                        ui.painter(),
                        Icon::Music,
                        Rect::from_center_size(thumb_rect.center(), vec2(15.0, 15.0)),
                        palette.text_muted,
                    );
                }

                let lines_rect = Rect::from_min_max(
                    pos2(title_x + 50.0, row_rect.min.y + 7.0),
                    pos2((title_x + col_title_w - 4.0).max(title_x + 60.0), row_rect.max.y - 7.0),
                );
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(lines_rect)
                        .layout(Layout::top_down(egui::Align::Min)),
                    |lui| {
                        lui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                        let title_col = if is_current {
                            palette.accent
                        } else {
                            palette.text_primary
                        };
                        lui.add(
                            egui::Label::new(
                                RichText::new(track.display_title())
                                    .size(13.5)
                                    .color(title_col)
                                    .strong(),
                            )
                            .truncate(),
                        );
                        lui.add(
                            egui::Label::new(
                                RichText::new(track.display_artist())
                                    .size(12.0)
                                    .color(palette.text_muted),
                            )
                            .truncate(),
                        );
                    },
                );

                // Col 3: Album
                if show_album {
                    let album_x = row_rect.min.x + x_album;
                    let album_rect = Rect::from_min_max(
                        pos2(album_x, row_rect.min.y),
                        pos2((album_x + col_album_w - 4.0).max(album_x + 20.0), row_rect.max.y),
                    );
                    ui.allocate_new_ui(
                        UiBuilder::new()
                            .max_rect(album_rect)
                            .layout(Layout::left_to_right(egui::Align::Center)),
                        |aui| {
                            aui.add(
                                egui::Label::new(
                                    RichText::new(track.display_album())
                                        .size(12.5)
                                        .color(palette.text_muted),
                                )
                                .truncate(),
                            );
                        },
                    );
                }

                // Col 4: Duration (tabular monospace right-aligned) + quiet fav heart
                let time_rect = Rect::from_min_max(
                    pos2((row_rect.max.x - col_time_w).max(row_rect.min.x + x_title), row_rect.min.y),
                    pos2(row_rect.max.x - 6.0, row_rect.max.y),
                );
                let mut fav_clicked = false;
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(time_rect)
                        .layout(Layout::right_to_left(egui::Align::Center)),
                    |tui| {
                        tui.label(
                            RichText::new(track.formatted_duration())
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .color(palette.text_muted),
                        );
                        if track.favorite || is_row_hovered {
                            tui.add_space(10.0);
                            let (fav_icon, fav_col) = if track.favorite {
                                (Icon::Heart, Color32::from_rgb(239, 68, 68))
                            } else {
                                (Icon::HeartOutline, palette.text_muted)
                            };
                            if icon_button(tui, fav_icon, 13.0, fav_col).clicked() {
                                *on_toggle_fav = Some(track.id);
                                fav_clicked = true;
                            }
                        }
                    },
                );

                if row_resp.hovered() && !fav_clicked {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if row_resp.secondary_clicked() {
                    let click_pos = ui
                        .input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()).or(i.pointer.hover_pos()))
                        .unwrap_or(row_rect.center());
                    *context_menu = Some(TrackContextMenuState::new(
                        track.clone(),
                        click_pos,
                        Some(playlist_id),
                    ));
                } else if row_resp.double_clicked() && !fav_clicked {
                    player.play_track_in_playlist(Some(pl_ctx.clone()), tracks.to_vec(), idx);
                } else if row_resp.clicked() && !fav_clicked {
                    *selected_track_id = Some(track.id);
                }
            }
        });
}

pub fn render_filter_input(ui: &mut Ui, query: &mut String, theme: &Theme, palette: &BentoPalette) {
    let width = 172.0;
    let height = 28.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());

    ui.painter()
        .rect_filled(rect, Rounding::same(14.0), palette.bg_card);
    ui.painter()
        .rect_stroke(rect, Rounding::same(14.0), Stroke::new(1.0_f32, palette.seam));

    let icon_rect = Rect::from_center_size(pos2(rect.min.x + 14.0, rect.center().y), vec2(12.0, 12.0));
    paint_icon(ui.painter(), Icon::Search, icon_rect, palette.text_muted);

    let edit_rect = Rect::from_min_max(
        pos2(rect.min.x + 26.0, rect.min.y + 3.0),
        pos2(rect.max.x - 10.0, rect.max.y - 3.0),
    );
    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(edit_rect)
            .layout(Layout::left_to_right(egui::Align::Center)),
        |child_ui| {
            let _ = theme;
            let text_edit = egui::TextEdit::singleline(query)
                .hint_text(RichText::new("Filter...").size(12.0).color(palette.text_muted))
                .text_color(palette.text_primary)
                .frame(false)
                .desired_width(edit_rect.width());
            child_ui.add(text_edit);
        },
    );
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
            duration_secs: 245.0,
            bitrate_kbps: 920,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 25_000_000,
            play_count: 5,
            favorite: false,
            has_art: false,
            folder: "C:/music".to_string(),
            added_at: 0.0,
            ..Default::default()
        }
    }

    fn sample_playlist(id: i64, name: &str, count: usize) -> Playlist {
        Playlist {
            id,
            name: name.to_string(),
            created: 1700000000.0,
            description: "A sleek test playlist".to_string(),
            track_count: count,
            cover_path: None,
        }
    }

    #[test]
    fn test_playlist_empty_state() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut stream_controller = StreamController::default();
                let mut art_manager = AlbumArtManager::new();
                let mut state = PlaylistsViewState::default();
                let mut on_create = None;
                let mut on_edit = None;
                let mut on_add = None;
                let mut on_toggle_fav = None;

                render_playlists(
                    ui,
                    &[],
                    &[],
                    &[],
                    &mut state,
                    &mut player,
                    &mut stream_controller,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut on_create,
                    &mut on_edit,
                    &mut on_add,
                    &mut None,
                );
            });
        });
    }

    #[test]
    fn test_playlist_hero_header_rendering() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let mut art_manager = AlbumArtManager::new();
                let pl = sample_playlist(1, "Deep Focus", 2);
                let tracks = vec![
                    sample_track(1, "Neon Horizon", "Solaris", "Midnight Echoes"),
                    sample_track(2, "Velvet Sky", "Komorebi", "Aether"),
                ];
                let mut on_edit = None;

                render_playlist_hero_header(ui, &pl, &tracks, &theme, &mut art_manager, &mut on_edit);
            });
        });
    }

    #[test]
    fn test_playlist_detail_and_track_table_rendering() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut stream_controller = StreamController::default();
                let mut art_manager = AlbumArtManager::new();
                let mut state = PlaylistsViewState::default();
                let mut on_toggle_fav = None;
                let mut on_edit = None;
                let mut on_add = None;

                let pl = sample_playlist(1, "Lo-Fi Beats", 2);
                let tracks = vec![
                    sample_track(10, "Rainy Coffee", "Kitsune", "Raindrops"),
                    sample_track(11, "Evening Glow", "Murasaki", "Sundown"),
                ];

                render_playlist_detail(
                    ui,
                    &pl,
                    &tracks,
                    &[],
                    &mut state,
                    &mut player,
                    &mut stream_controller,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut on_edit,
                    &mut on_add,
                    &mut None,
                );
            });
        });
    }

    #[test]
    fn test_filter_tracks_in_playlist() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut stream_controller = StreamController::default();
                let mut art_manager = AlbumArtManager::new();
                let mut state = PlaylistsViewState {
                    filter_query: "Rainy".to_string(),
                    ..Default::default()
                };
                let mut on_toggle_fav = None;
                let mut on_edit = None;
                let mut on_add = None;

                let pl = sample_playlist(1, "Lo-Fi Beats", 2);
                let tracks = vec![
                    sample_track(10, "Rainy Coffee", "Kitsune", "Raindrops"),
                    sample_track(11, "Evening Glow", "Murasaki", "Sundown"),
                ];

                render_playlist_detail(
                    ui,
                    &pl,
                    &tracks,
                    &[],
                    &mut state,
                    &mut player,
                    &mut stream_controller,
                    &theme,
                    &mut art_manager,
                    &mut on_toggle_fav,
                    &mut on_edit,
                    &mut on_add,
                    &mut None,
                );
            });
        });
    }

    #[test]
    fn test_playlist_action_bar_play_pause_state() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut stream_controller = StreamController::default();
                let mut state = PlaylistsViewState::default();
                let tracks = vec![sample_track(1, "Track A", "Artist A", "Album A")];

                // When stopped or playlist not active, button is "Play"
                let res1 = render_playlist_action_bar(ui, &tracks, &mut state, &mut player, &mut stream_controller, &theme, 42);
                assert!(!res1.showed_download_button);

                // Set active playlist context
                player.active_playlist_id = Some("42".to_string());

                // Render with active playlist context
                let _ = render_playlist_action_bar(ui, &tracks, &mut state, &mut player, &mut stream_controller, &theme, 42);
            });
        });
    }

    #[test]
    fn test_playlist_action_bar_download_missing() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut stream_controller = StreamController::default();
                let mut state = PlaylistsViewState::default();

                let mut stream_trk1 = sample_track(1, "Track 1", "Artist 1", "Album 1");
                stream_trk1.format = "STREAM".to_string();
                stream_trk1.path = "spotify:track:stream1".to_string();

                let mut stream_trk2 = sample_track(2, "Track 2", "Artist 2", "Album 2");
                stream_trk2.format = "STREAM".to_string();
                stream_trk2.path = "spotify:track:stream2".to_string();

                let local_trk = sample_track(3, "Local Track", "Artist 3", "Album 3");

                // All-local playlist: circular download button is hidden
                let local_only = vec![local_trk.clone()];
                assert_eq!(count_playlist_missing_downloads(&local_only), 0);
                let local_res = render_playlist_action_bar(
                    ui,
                    &local_only,
                    &mut state,
                    &mut player,
                    &mut stream_controller,
                    &theme,
                    100,
                );
                assert!(!local_res.showed_download_button);

                let tracks = vec![stream_trk1, stream_trk2, local_trk];
                assert_eq!(count_playlist_missing_downloads(&tracks), 2);

                // Render action bar with missing tracks: circular download button is shown
                let mixed_res = render_playlist_action_bar(
                    ui,
                    &tracks,
                    &mut state,
                    &mut player,
                    &mut stream_controller,
                    &theme,
                    100,
                );
                assert!(mixed_res.showed_download_button);

                // Convert to stream tracks and batch download
                let missing_stream_tracks: Vec<StreamTrack> = tracks
                    .iter()
                    .filter(|t| t.is_stream())
                    .map(|t| t.to_stream_track().expect("must convert to stream track"))
                    .collect();
                assert_eq!(missing_stream_tracks.len(), 2);

                let count = stream_controller.download_tracks_batch(missing_stream_tracks);
                assert_eq!(count, 2);
                assert_eq!(stream_controller.download_jobs.len(), 2);
                assert_eq!(stream_controller.active_downloads_count(), 2);
            });
        });
    }
}
