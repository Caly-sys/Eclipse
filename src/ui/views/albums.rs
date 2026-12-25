use crate::audio::PlayerController;
use crate::config::{AlbumSort, AlbumsFilter};
use crate::library::model::{Playlist, Track};
use crate::ui::art::{AlbumArtManager, ThumbTier};
use crate::ui::components::pill_badge;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::theme::{contrast_text_for, Theme};
use crate::ui::views::settings::segmented_pill_group;
use egui::{pos2, vec2, Color32, Layout, Rect, RichText, Rounding, ScrollArea, Sense, Stroke, Ui};
use std::collections::BTreeMap;

pub const UNKNOWN_ALBUM_NAME: &str = "Unknown Album";
pub const VARIOUS_ARTISTS_NAME: &str = "Various Artists";

#[derive(Default)]
pub struct AlbumsViewState {
    pub selected_album: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AlbumGroup<'a> {
    pub name: String,
    pub tracks: Vec<&'a Track>,
    pub display_artist: String,
    pub year: u32,
    pub is_unknown: bool,
    pub is_playlist_dump: bool,
    pub max_added_at: f64,
    pub cover_path: Option<String>,
}

/// Format singular/plural track counts consistently (`1 Track`, `0 Tracks`, `13 Tracks`).
pub fn format_track_count(count: usize) -> String {
    if count == 1 {
        "1 Track".to_string()
    } else {
        format!("{count} Tracks")
    }
}

fn format_collection_count(count: usize, filter: AlbumsFilter) -> String {
    let singular = match filter {
        AlbumsFilter::Albums => "Album",
        AlbumsFilter::Singles => "Single",
        AlbumsFilter::All => "Release",
    };
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {singular}s")
    }
}

fn push_unique_ci(list: &mut Vec<String>, candidate: &str) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Unknown Artist") {
        return;
    }
    if !list.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
        list.push(trimmed.to_string());
    }
}

/// Group library tracks into clean album collections, resolving `album_artist`,
/// `Various Artists` for multi-artist groups, `Unknown Album`, and playlist-named dumps.
pub fn build_album_groups<'a>(tracks: &'a [Track], playlists: &[Playlist]) -> Vec<AlbumGroup<'a>> {
    struct Bucket<'a> {
        display_name: String,
        is_unknown: bool,
        tracks: Vec<&'a Track>,
    }

    let mut buckets: BTreeMap<String, Bucket<'a>> = BTreeMap::new();
    for track in tracks {
        let trimmed = track.album.trim();
        let is_unknown = trimmed.is_empty() || trimmed.eq_ignore_ascii_case(UNKNOWN_ALBUM_NAME);
        let key = if is_unknown {
            String::new()
        } else {
            trimmed.to_lowercase()
        };
        let entry = buckets.entry(key).or_insert_with(|| Bucket {
            display_name: if is_unknown {
                UNKNOWN_ALBUM_NAME.to_string()
            } else {
                trimmed.to_string()
            },
            is_unknown,
            tracks: Vec::new(),
        });
        entry.tracks.push(track);
    }

    let mut groups = Vec::with_capacity(buckets.len());
    for (_, mut bucket) in buckets {
        bucket.tracks.sort_by(|a, b| {
            let na = if a.track_number == 0 { u32::MAX } else { a.track_number };
            let nb = if b.track_number == 0 { u32::MAX } else { b.track_number };
            na.cmp(&nb)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });

        let mut distinct_album_artists: Vec<String> = Vec::new();
        let mut distinct_artists: Vec<String> = Vec::new();
        let mut year = 0u32;
        let mut max_added_at = 0.0_f64;
        let mut first_art: Option<String> = None;

        for t in &bucket.tracks {
            push_unique_ci(&mut distinct_album_artists, &t.album_artist);
            push_unique_ci(&mut distinct_artists, &t.artist);
            if t.year > year {
                year = t.year;
            }
            if t.added_at > max_added_at {
                max_added_at = t.added_at;
            }
            if first_art.is_none() && t.has_art {
                first_art = Some(t.path.clone());
            }
        }
        if first_art.is_none() {
            first_art = bucket.tracks.first().map(|t| t.path.clone());
        }

        let display_artist = if distinct_album_artists.len() == 1 {
            distinct_album_artists[0].clone()
        } else if distinct_artists.len() > 1 || distinct_album_artists.len() > 1 {
            VARIOUS_ARTISTS_NAME.to_string()
        } else if distinct_artists.len() == 1 {
            distinct_artists[0].clone()
        } else {
            "Unknown Artist".to_string()
        };

        let matches_playlist = !bucket.is_unknown
            && playlists.iter().any(|p| {
                let pname = p.name.trim();
                !pname.is_empty() && pname.eq_ignore_ascii_case(&bucket.display_name)
            });
        let has_consistent_single_album_artist = distinct_album_artists.len() == 1
            && !distinct_album_artists[0].eq_ignore_ascii_case(VARIOUS_ARTISTS_NAME);
        let is_playlist_dump = matches_playlist
            && distinct_artists.len() > 1
            && !has_consistent_single_album_artist;

        groups.push(AlbumGroup {
            name: bucket.display_name,
            tracks: bucket.tracks,
            display_artist,
            year,
            is_unknown: bucket.is_unknown,
            is_playlist_dump,
            max_added_at,
            cover_path: first_art,
        });
    }

    groups
}

/// Filter album groups by active view filter and search query, then sort according to `AlbumSort`.
pub fn filter_and_sort_albums<'a, 'b>(
    groups: &'b [AlbumGroup<'a>],
    filter: AlbumsFilter,
    sort: AlbumSort,
    search_query: &str,
) -> Vec<&'b AlbumGroup<'a>> {
    let query = search_query.trim().to_lowercase();
    let mut visible: Vec<&'b AlbumGroup<'a>> = groups
        .iter()
        .filter(|g| match filter {
            AlbumsFilter::Albums => !g.is_unknown && !g.is_playlist_dump && g.tracks.len() >= 2,
            AlbumsFilter::Singles => !g.is_unknown && !g.is_playlist_dump && g.tracks.len() == 1,
            AlbumsFilter::All => true,
        })
        .filter(|g| {
            if query.is_empty() {
                true
            } else {
                g.name.to_lowercase().contains(&query)
                    || g.display_artist.to_lowercase().contains(&query)
                    || g.tracks.iter().any(|t| {
                        t.display_artist().to_lowercase().contains(&query)
                            || t.display_title().to_lowercase().contains(&query)
                    })
            }
        })
        .collect();

    visible.sort_by(|a, b| match sort {
        AlbumSort::MostTracks => b
            .tracks
            .len()
            .cmp(&a.tracks.len())
            .then_with(|| a.is_unknown.cmp(&b.is_unknown))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        AlbumSort::TitleAz => a
            .is_unknown
            .cmp(&b.is_unknown)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        AlbumSort::ArtistAz => a
            .is_unknown
            .cmp(&b.is_unknown)
            .then_with(|| {
                a.display_artist
                    .to_lowercase()
                    .cmp(&b.display_artist.to_lowercase())
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        AlbumSort::RecentlyAdded => b
            .max_added_at
            .total_cmp(&a.max_added_at)
            .then_with(|| a.is_unknown.cmp(&b.is_unknown))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
    });

    visible
}

#[allow(clippy::too_many_arguments)]
pub fn render_albums(
    ui: &mut Ui,
    tracks: &[Track],
    playlists: &[Playlist],
    search_query: &str,
    state: &mut AlbumsViewState,
    filter: &mut AlbumsFilter,
    sort: &mut AlbumSort,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
) -> bool {
    let mut cfg_changed = false;
    let groups = build_album_groups(tracks, playlists);

    // Detail View (resolved across all groups so navigation from search/Home/All always works)
    if let Some(selected_name) = state.selected_album.clone() {
        if let Some(group) = groups
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(&selected_name))
        {
            render_album_detail(ui, group, state, player, theme, art_manager);
            return false;
        }
        state.selected_album = None;
    }

    let albums = filter_and_sort_albums(&groups, *filter, *sort, search_query);
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));
    let is_dark = (theme.bg_canvas.r() as u16 + theme.bg_canvas.g() as u16 + theme.bg_canvas.b() as u16) < 384;
    let image_outline = if is_dark {
        Color32::from_white_alpha(26)
    } else {
        Color32::from_black_alpha(26)
    };

    if let Some(ref ap) = ascii_pal {
        let stat = format!("{} ALBUMS", albums.len());
        crate::ui::ascii::paint_tab_header(
            ui,
            "LIBRARY",
            5,
            "Albums",
            Some(&stat),
            ap,
            theme.text_primary,
            |_| {},
        );
    }

    // Header Bar: Filter pills on left + Sort selector on right (wraps cleanly on narrow windows)
    let mut filter_str = filter.as_str().to_string();
    let mut sort_str = sort.as_str().to_string();
    let count_text = format_collection_count(albums.len(), *filter);
    let compact_toolbar = ui.available_width() < 860.0;

    if compact_toolbar {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 8.0);
            ui.horizontal(|ui| {
                if segmented_pill_group(ui, &AlbumsFilter::OPTIONS, &mut filter_str, theme) {
                    *filter = AlbumsFilter::from_str_value(&filter_str);
                    cfg_changed = true;
                }
                ui.add_space(8.0);
                ui.label(RichText::new(&count_text).size(12.0).color(theme.text_muted));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sort").size(11.5).color(theme.text_muted));
                if segmented_pill_group(ui, &AlbumSort::OPTIONS, &mut sort_str, theme) {
                    *sort = AlbumSort::from_str_value(&sort_str);
                    cfg_changed = true;
                }
            });
        });
    } else {
        ui.horizontal(|ui| {
            if segmented_pill_group(ui, &AlbumsFilter::OPTIONS, &mut filter_str, theme) {
                *filter = AlbumsFilter::from_str_value(&filter_str);
                cfg_changed = true;
            }
            ui.add_space(10.0);
            ui.label(RichText::new(&count_text).size(12.0).color(theme.text_muted));

            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if segmented_pill_group(ui, &AlbumSort::OPTIONS, &mut sort_str, theme) {
                    *sort = AlbumSort::from_str_value(&sort_str);
                    cfg_changed = true;
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Sort").size(11.5).color(theme.text_muted));
            });
        });
    }

    ui.add_space(12.0);

    if albums.is_empty() {
        let (title, subtitle) = if !search_query.trim().is_empty() {
            (
                format!("No matches for \"{}\"", search_query.trim()),
                "Try another search term or switch the filter to All.",
            )
        } else {
            match *filter {
                AlbumsFilter::Albums => (
                    "No Multi-Track Albums".to_string(),
                    "Real albums with 2 or more tracks appear here. Singles and untagged tracks stay under Singles or All.",
                ),
                AlbumsFilter::Singles => (
                    "No Singles Found".to_string(),
                    "Single-track releases appear here.",
                ),
                AlbumsFilter::All => (
                    "No Albums Yet".to_string(),
                    "Add music folders in Settings to populate your library.",
                ),
            }
        };

        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_ascii_empty_state(ui, ap, "NO ALBUMS FOUND");
                ui.add_space(6.0);
                ui.label(RichText::new(subtitle).size(12.0).color(theme.text_muted));
            } else {
                ui.add_space(16.0);
                let (icon_rect, _) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::hover());
                paint_icon(ui.painter(), Icon::Disc, icon_rect, theme.text_muted);
                ui.add_space(10.0);
                ui.label(RichText::new(title).size(16.0).color(theme.text_primary).strong());
                ui.add_space(4.0);
                ui.label(RichText::new(subtitle).size(12.0).color(theme.text_muted));
            }
            if *filter != AlbumsFilter::All && !groups.is_empty() {
                ui.add_space(12.0);
                let show_all_btn = egui::Button::new(
                    RichText::new(format!("Show All ({})", groups.len()))
                        .size(12.0)
                        .color(contrast_text_for(theme.accent))
                        .strong(),
                )
                .fill(theme.accent)
                .rounding(Rounding::same(theme.button_rounding));
                if ui.add(show_all_btn).clicked() {
                    *filter = AlbumsFilter::All;
                    cfg_changed = true;
                }
            }
        });
        return cfg_changed;
    }

    // Auto-wrapping responsive grid of Albums (virtualized via show_rows + ThumbTier::Card)
    let spacing = 14.0_f32;
    let min_card_w = 172.0_f32;
    let scroll_bar_pad = ui.style().spacing.scroll.bar_width
        + ui.style().spacing.scroll.bar_outer_margin
        + ui.style().spacing.scroll.bar_inner_margin;
    let available_w = (ui.available_width() - scroll_bar_pad).max(160.0);
    let cols = ((available_w + spacing) / (min_card_w + spacing)).floor().max(1.0) as usize;
    let card_w = ((available_w - (cols.saturating_sub(1) as f32 * spacing)) / cols as f32)
        .max(min_card_w * 0.75);
    let art_size = card_w;
    let card_h = art_size + 64.0;
    let total_rows = albums.len().div_ceil(cols);

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(spacing, spacing);
        ScrollArea::vertical()
            .id_salt("albums_grid_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, card_h, total_rows, |ui, row_range| {
                // Prefetch ±1 row at Card tier BEFORE rendering visible rows so visible cards keep LIFO priority
                let pre_row = row_range.start.saturating_sub(1);
                for r in pre_row..row_range.start {
                    let start = r * cols;
                    let end = (start + cols).min(albums.len());
                    for group in &albums[start..end] {
                        if let Some(ref cover_path) = group.cover_path {
                            art_manager.prefetch_thumb_tier(ui.ctx(), cover_path, ThumbTier::Card);
                        }
                    }
                }
                let post_start = row_range.end.min(total_rows);
                let post_end = (row_range.end + 1).min(total_rows);
                for r in post_start..post_end {
                    let start = r * cols;
                    let end = (start + cols).min(albums.len());
                    for group in &albums[start..end] {
                        if let Some(ref cover_path) = group.cover_path {
                            art_manager.prefetch_thumb_tier(ui.ctx(), cover_path, ThumbTier::Card);
                        }
                    }
                }

                for r in row_range {
                    let start = r * cols;
                    let end = (start + cols).min(albums.len());
                    if start >= end {
                        continue;
                    }
                    let chunk = &albums[start..end];
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(spacing, 0.0);

                        for group in chunk {
                            let art_round = Rounding::same(theme.card_rounding);
                            let mut card = theme.card_frame(theme.card_rounding);
                            card.inner_margin = egui::Margin::same(0.0);

                            card.show(ui, |ui| {
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }

                                let art_rect = Rect::from_min_size(rect.min, vec2(card_w, art_size));
                                let mut painted = false;
                                if let Some(ref cover_path) = group.cover_path {
                                    if let Some(tex) = art_manager.get_or_load_thumb_tier(
                                        ui.ctx(),
                                        cover_path,
                                        ThumbTier::Card,
                                    ) {
                                        egui::Image::new(tex)
                                            .rounding(Rounding {
                                                nw: theme.card_rounding,
                                                ne: theme.card_rounding,
                                                sw: 0.0,
                                                se: 0.0,
                                            })
                                            .paint_at(ui, art_rect);
                                        ui.painter().rect_stroke(
                                            art_rect.shrink(0.5),
                                            Rounding {
                                                nw: theme.card_rounding,
                                                ne: theme.card_rounding,
                                                sw: 0.0,
                                                se: 0.0,
                                            },
                                            Stroke::new(1.0_f32, image_outline),
                                        );
                                        painted = true;
                                    }
                                }

                                if !painted {
                                    ui.painter().rect_filled(art_rect, art_round, theme.surface);
                                    ui.painter().rect_stroke(
                                        art_rect.shrink(0.5),
                                        art_round,
                                        Stroke::new(1.0_f32, theme.border),
                                    );
                                    let icon_box = Rect::from_center_size(
                                        art_rect.center(),
                                        vec2(art_size * 0.34, art_size * 0.34),
                                    );
                                    paint_icon(ui.painter(), Icon::Disc, icon_box, theme.text_muted);
                                }

                                let is_playing_album = player
                                    .current_track()
                                    .is_some_and(|t| t.album.eq_ignore_ascii_case(&group.name));
                                if resp.hovered() {
                                    ui.painter().rect_stroke(
                                        rect,
                                        art_round,
                                        Stroke::new(1.0_f32, theme.border_accent),
                                    );
                                }
                                if (resp.hovered() || is_playing_album)
                                    && ascii_pal.is_some()
                                {
                                    if let Some(ref ap) = ascii_pal {
                                        crate::ui::ascii::paint_corner_brackets_with_offset(
                                            ui.painter(),
                                            art_rect,
                                            ap,
                                            4.0,
                                        );
                                    }
                                }

                                let text_rect = Rect::from_min_max(
                                    pos2(rect.min.x + 10.0, art_rect.max.y + 7.0),
                                    pos2(rect.max.x - 10.0, rect.max.y - 5.0),
                                );
                                let track_meta = if group.year > 0 {
                                    format!("{} · {}", group.year, format_track_count(group.tracks.len()))
                                } else {
                                    format_track_count(group.tracks.len())
                                };

                                ui.allocate_new_ui(
                                    egui::UiBuilder::new()
                                        .max_rect(text_rect)
                                        .layout(Layout::top_down(egui::Align::LEFT)),
                                    |ui| {
                                        ui.set_clip_rect(text_rect);
                                        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&group.name)
                                                    .size(12.5)
                                                    .color(theme.text_primary)
                                                    .strong(),
                                            )
                                            .truncate()
                                            .selectable(false),
                                        )
                                        .on_hover_text(&group.name);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&group.display_artist)
                                                    .size(11.0)
                                                    .color(if group.display_artist == VARIOUS_ARTISTS_NAME {
                                                        theme.text_muted
                                                    } else {
                                                        theme.text_secondary
                                                    }),
                                            )
                                            .truncate()
                                            .selectable(false),
                                        )
                                        .on_hover_text(&group.display_artist);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(track_meta)
                                                    .size(10.0)
                                                    .color(theme.text_muted),
                                            )
                                            .truncate()
                                            .selectable(false),
                                        );
                                    },
                                );

                                if resp.clicked() {
                                    state.selected_album = Some(group.name.clone());
                                }
                            });
                        }
                    });
                }
            });
    });

    cfg_changed
}

fn render_album_detail(
    ui: &mut Ui,
    group: &AlbumGroup<'_>,
    state: &mut AlbumsViewState,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
) {
    let mut back_clicked = false;
    ui.horizontal(|ui| {
        if ui
            .button(RichText::new("Back to Albums").color(theme.accent).size(13.0))
            .clicked()
        {
            back_clicked = true;
        }
    });

    if back_clicked {
        state.selected_album = None;
        return;
    }

    ui.add_space(10.0);

    let mut header_frame = theme.glass_frame(12.0);
    header_frame.inner_margin = egui::Margin::same(16.0_f32);
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    header_frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(108.0, 108.0), Sense::hover());
            let mut painted = false;
            if let Some(ref cover_path) = group.cover_path {
                if let Some(tex) = art_manager.get_or_load(ui.ctx(), cover_path) {
                    egui::Image::new(tex)
                        .rounding(Rounding::same(10.0_f32))
                        .paint_at(ui, rect);
                    ui.painter().rect_stroke(
                        rect.shrink(0.5),
                        Rounding::same(10.0_f32),
                        Stroke::new(1.0_f32, theme.border_accent),
                    );
                    painted = true;
                }
            }

            if !painted {
                ui.painter().rect_filled(rect, Rounding::same(10.0_f32), theme.card);
                ui.painter().rect_stroke(
                    rect.shrink(0.5),
                    Rounding::same(10.0_f32),
                    Stroke::new(1.0_f32, theme.border),
                );
                let icon_box = Rect::from_center_size(rect.center(), vec2(42.0, 42.0));
                paint_icon(ui.painter(), Icon::Disc, icon_box, theme.accent);
            }
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_corner_brackets(ui.painter(), rect, ap);
            }

            ui.add_space(14.0);

            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&group.name)
                                .size(20.0)
                                .color(theme.text_primary)
                                .strong(),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&group.name);
                    if group.is_playlist_dump {
                        ui.add_space(6.0);
                        pill_badge(ui, "Playlist Collection", theme.card, theme.text_secondary);
                    }
                });

                ui.add(
                    egui::Label::new(
                        RichText::new(&group.display_artist)
                            .size(14.0)
                            .color(theme.text_secondary),
                    )
                    .truncate(),
                )
                .on_hover_text(&group.display_artist);

                if let Some(ref ap) = ascii_pal {
                    let total_secs: f64 = group.tracks.iter().map(|t| t.duration_secs.max(0.0)).sum();
                    let mins = (total_secs / 60.0).floor() as u64;
                    let secs = (total_secs % 60.0).floor() as u64;
                    let dur = if mins >= 60 {
                        format!("{:02}:{:02}:{:02}", mins / 60, mins % 60, secs)
                    } else {
                        format!("{:02}:{:02}", mins, secs)
                    };
                    let spec = if group.year > 0 {
                        format!("ALBUM // {} TRACKS // {} // {}", group.tracks.len(), group.year, dur)
                    } else {
                        format!("ALBUM // {} TRACKS // {}", group.tracks.len(), dur)
                    };
                    ui.label(
                        RichText::new(spec)
                            .font(egui::FontId::monospace(11.0))
                            .color(ap.index_prefix),
                    );
                } else {
                    let count_label = format_track_count(group.tracks.len());
                    let summary = if group.year > 0 {
                        format!("{} · {}", group.year, count_label)
                    } else {
                        count_label
                    };
                    ui.label(RichText::new(summary).color(theme.text_muted).size(12.0));
                }

                ui.add_space(8.0);
                let play_btn = egui::Button::new(
                    RichText::new("Play Album")
                        .color(contrast_text_for(theme.accent))
                        .strong(),
                )
                .fill(theme.accent)
                .rounding(Rounding::same(theme.button_rounding));
                if ui.add(play_btn).clicked() {
                    let list: Vec<Track> = group.tracks.iter().map(|&t| t.clone()).collect();
                    player.load_queue(list, 0);
                }
            });
        });
    });

    if ascii_pal.is_some() {
        ui.add_space(6.0);
        crate::ui::ascii::paint_detail_seam_divider(ui, theme);
        ui.add_space(6.0);
    } else {
        ui.add_space(12.0);
    }

    ScrollArea::vertical()
        .id_salt("album_detail_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            for (i, t) in group.tracks.iter().enumerate() {
                let row = egui::Frame::none()
                    .fill(theme.card)
                    .stroke(Stroke::new(1.0_f32, theme.border))
                    .rounding(Rounding::same(6.0_f32))
                    .inner_margin(egui::Margin::symmetric(12.0_f32, 8.0_f32));

                let resp = row.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let num = if t.track_number > 0 {
                            t.track_number.to_string()
                        } else {
                            (i + 1).to_string()
                        };
                        ui.label(RichText::new(num).size(12.0).color(theme.text_muted));
                        ui.add_space(8.0);
                        let title_w = (ui.available_width() - 56.0).max(80.0);
                        ui.allocate_ui_with_layout(
                            vec2(title_w, 18.0),
                            Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(t.display_title())
                                            .size(13.0)
                                            .color(theme.text_primary)
                                            .strong(),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(t.formatted_duration())
                                    .size(12.0)
                                    .color(theme.text_muted),
                            );
                        });
                    });
                });

                if resp.response.interact(Sense::click()).clicked() {
                    let list: Vec<Track> = group.tracks.iter().map(|&track| track.clone()).collect();
                    player.load_queue(list, i);
                }
            }
        });
}

#[cfg(test)]
fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() > max_chars {
        let truncated: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{truncated}…")
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    fn make_track(id: i64, title: &str, artist: &str, album_artist: &str, album: &str, added_at: f64) -> Track {
        Track {
            id,
            path: format!("track_{id}.flac"),
            title: title.into(),
            artist: artist.into(),
            album_artist: album_artist.into(),
            album: album.into(),
            added_at,
            ..Default::default()
        }
    }

    fn make_playlist(id: i64, name: &str) -> Playlist {
        Playlist {
            id,
            name: name.into(),
            created: 0.0,
            description: String::new(),
            track_count: 0,
            cover_path: None,
        }
    }

    #[test]
    fn test_truncate_str() {
        assert_eq!(truncate_str("Short", 10), "Short");
        assert_eq!(truncate_str("A very long title that exceeds", 10), "A very lo…");
    }

    #[test]
    fn test_format_track_count() {
        assert_eq!(format_track_count(0), "0 Tracks");
        assert_eq!(format_track_count(1), "1 Track");
        assert_eq!(format_track_count(13), "13 Tracks");
    }

    #[test]
    fn test_album_grouping_various_artists_playlist_dump_singles_and_unknown() {
        let playlists = vec![make_playlist(1, "femboy music")];
        let tracks = vec![
            // 1. Multi-artist real compilation without album_artist -> Various Artists, visible in Albums
            make_track(1, "Song 1", "Aimyon", "", "Studio Ghibli Tribute", 10.0),
            make_track(2, "Song 2", "A k i n a", "", "Studio Ghibli Tribute", 20.0),
            // 2. Multi-artist real album WITH unified album_artist -> displays album_artist
            make_track(3, "Intro", "Artist X feat. Y", "Gorillaz", "Plastic Beach", 30.0),
            make_track(4, "Outro", "Artist Z", "Gorillaz", "Plastic Beach", 31.0),
            // 3. Playlist-named multi-artist dump without matching album_artist -> excluded from Albums & Singles, visible in All
            make_track(5, "Track A", "Aimyon", "", "Femboy Music", 50.0),
            make_track(6, "Track B", "A k i n a", "", "Femboy Music", 51.0),
            // 4. Single-track release -> Singles only
            make_track(7, "Standalone", "YOASOBI", "", "Idol", 40.0),
            // 5. Untagged tracks -> Unknown Album, excluded from Albums & Singles, visible in All
            make_track(8, "Loose 1", "Kenshi", "", "", 60.0),
            make_track(9, "Loose 2", "Ado", "", "", 61.0),
        ];

        let groups = build_album_groups(&tracks, &playlists);

        let ghibli = groups.iter().find(|g| g.name == "Studio Ghibli Tribute").unwrap();
        assert_eq!(ghibli.display_artist, "Various Artists");
        assert!(!ghibli.is_playlist_dump);

        let plastic = groups.iter().find(|g| g.name == "Plastic Beach").unwrap();
        assert_eq!(plastic.display_artist, "Gorillaz");
        assert!(!plastic.is_playlist_dump);

        let pl_dump = groups.iter().find(|g| g.name == "Femboy Music").unwrap();
        assert_eq!(pl_dump.display_artist, "Various Artists");
        assert!(pl_dump.is_playlist_dump);

        // Albums filter excludes Unknown Album, Singles (1 track), and playlist dumps
        let albums_tab: Vec<&str> = filter_and_sort_albums(&groups, AlbumsFilter::Albums, AlbumSort::TitleAz, "")
            .into_iter()
            .map(|g| g.name.as_str())
            .collect();
        assert_eq!(albums_tab, vec!["Plastic Beach", "Studio Ghibli Tribute"]);

        // Singles filter shows 1-track releases only (no Unknown Album)
        let singles_tab: Vec<&str> = filter_and_sort_albums(&groups, AlbumsFilter::Singles, AlbumSort::TitleAz, "")
            .into_iter()
            .map(|g| g.name.as_str())
            .collect();
        assert_eq!(singles_tab, vec!["Idol"]);

        // All filter includes everything and pushes Unknown Album after alphabetical titles
        let all_tab: Vec<&str> = filter_and_sort_albums(&groups, AlbumsFilter::All, AlbumSort::TitleAz, "")
            .into_iter()
            .map(|g| g.name.as_str())
            .collect();
        assert_eq!(
            all_tab,
            vec![
                "Femboy Music",
                "Idol",
                "Plastic Beach",
                "Studio Ghibli Tribute",
                "Unknown Album"
            ]
        );
    }

    #[test]
    fn test_albums_view_rendering() {
        let ctx = egui::Context::default();
        let dir = tempfile::TempDir::new().expect("tempdir");
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut art_manager = AlbumArtManager::with_cache_dir(dir.path().to_path_buf());
                let mut state = AlbumsViewState::default();
                let mut filter = AlbumsFilter::Albums;
                let mut sort = AlbumSort::MostTracks;
                let tracks = vec![
                    Track {
                        id: 1,
                        path: "test1.flac".into(),
                        title: "Song One".into(),
                        artist: "Artist A".into(),
                        album: "Album X".into(),
                        genre: "Electronic".into(),
                        year: 2024,
                        track_number: 1,
                        duration_secs: 180.0,
                        format: "FLAC".into(),
                        bitrate_kbps: 1000,
                        sample_rate: 44100,
                        channels: 2,
                        favorite: false,
                        has_art: false,
                        folder: "".into(),
                        album_artist: "".into(),
                        play_count: 5,
                        file_size: 1024,
                        added_at: 0.0,
                        ..Default::default()
                    },
                    Track {
                        id: 2,
                        path: "test2.flac".into(),
                        title: "Song Two".into(),
                        artist: "Artist A".into(),
                        album: "Album X".into(),
                        track_number: 2,
                        ..Default::default()
                    },
                ];

                render_albums(
                    ui,
                    &tracks,
                    &[],
                    "",
                    &mut state,
                    &mut filter,
                    &mut sort,
                    &mut player,
                    &theme,
                    &mut art_manager,
                );
            });
        });
    }
}
