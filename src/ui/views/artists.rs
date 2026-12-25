use crate::audio::PlayerController;
use crate::config::{ArtistSort, ArtistsFilter};
use crate::library::artist_parse::split_and_normalize_artists;
use crate::library::model::Track;
use crate::ui::art::AlbumArtManager;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::theme::{contrast_text_for, Theme};
use crate::ui::views::albums::format_track_count;
use crate::ui::views::settings::segmented_pill_group;
use egui::{pos2, vec2, Color32, Layout, Rect, RichText, Rounding, ScrollArea, Sense, Stroke, Ui};
use std::collections::HashMap;

pub const UNKNOWN_ARTIST_NAME: &str = "Unknown Artist";

#[derive(Debug, Clone)]
pub struct ArtistGroup {
    pub name: String,
    pub normalized_key: String,
    pub is_unknown: bool,
    pub track_indices: Vec<usize>,
    pub max_added_at: f64,
}

#[derive(Default)]
pub struct ArtistsViewState {
    pub selected_artist: Option<String>,
    cached_sig: Option<(u64, usize)>,
    cached_groups: Vec<ArtistGroup>,
}

impl ArtistsViewState {
    pub fn ensure_groups(&mut self, tracks: &[Track], tracks_rev: u64) {
        let sig = (tracks_rev, tracks.len());
        if self.cached_sig != Some(sig) {
            self.cached_groups = build_artist_groups(tracks);
            self.cached_sig = Some(sig);
        }
    }

    pub fn groups(&mut self, tracks: &[Track], tracks_rev: u64) -> &[ArtistGroup] {
        self.ensure_groups(tracks, tracks_rev);
        &self.cached_groups
    }
}

fn choose_canonical_name(counts: &HashMap<String, usize>) -> String {
    counts
        .iter()
        .max_by(|(name_a, count_a), (name_b, count_b)| {
            let mixed_a = name_a.as_str() != name_a.to_lowercase();
            let mixed_b = name_b.as_str() != name_b.to_lowercase();
            count_a
                .cmp(count_b)
                .then_with(|| mixed_a.cmp(&mixed_b))
                // Earlier alphabetical order wins final tie cleanly (reverse cmp on max_by)
                .then_with(|| name_b.cmp(name_a))
        })
        .map(|(name, _)| name.clone())
        .unwrap_or_else(|| UNKNOWN_ARTIST_NAME.to_string())
}

/// Group library tracks across collaboration credits using normalized lowercase keys,
/// choosing canonical display casing cleanly (without referencing track or album cover paths).
pub fn build_artist_groups(tracks: &[Track]) -> Vec<ArtistGroup> {
    struct Bucket {
        is_unknown: bool,
        variant_counts: HashMap<String, usize>,
        track_indices: Vec<usize>,
        max_added_at: f64,
    }

    let mut buckets: HashMap<String, Bucket> = HashMap::new();

    for (idx, track) in tracks.iter().enumerate() {
        let parsed = split_and_normalize_artists(&track.artist);
        let mut assigned_any = false;

        for name in parsed {
            let key = name.to_lowercase();
            if key == "unknown artist" {
                continue;
            }
            assigned_any = true;
            let bucket = buckets.entry(key).or_insert_with(|| Bucket {
                is_unknown: false,
                variant_counts: HashMap::new(),
                track_indices: Vec::new(),
                max_added_at: 0.0,
            });
            *bucket.variant_counts.entry(name).or_insert(0) += 1;
            if bucket.track_indices.last().copied() != Some(idx) {
                bucket.track_indices.push(idx);
            }
            if track.added_at > bucket.max_added_at {
                bucket.max_added_at = track.added_at;
            }
        }

        if !assigned_any {
            let bucket = buckets
                .entry(String::new())
                .or_insert_with(|| Bucket {
                    is_unknown: true,
                    variant_counts: HashMap::new(),
                    track_indices: Vec::new(),
                    max_added_at: 0.0,
                });
            bucket.track_indices.push(idx);
            if track.added_at > bucket.max_added_at {
                bucket.max_added_at = track.added_at;
            }
        }
    }

    let mut groups = Vec::with_capacity(buckets.len());
    for (normalized_key, bucket) in buckets {
        let name = if bucket.is_unknown {
            UNKNOWN_ARTIST_NAME.to_string()
        } else {
            choose_canonical_name(&bucket.variant_counts)
        };
        groups.push(ArtistGroup {
            name,
            normalized_key,
            is_unknown: bucket.is_unknown,
            track_indices: bucket.track_indices,
            max_added_at: bucket.max_added_at,
        });
    }

    groups
}

/// Filter artist groups (`All` vs `2+ Tracks`) and sort (`Most Tracks`, `Name A-Z`, `Recently Added`).
pub fn filter_and_sort_artists<'a>(
    groups: &'a [ArtistGroup],
    tracks: &[Track],
    filter: ArtistsFilter,
    sort: ArtistSort,
    search_query: &str,
) -> Vec<&'a ArtistGroup> {
    let query = search_query.trim().to_lowercase();
    let mut visible: Vec<&'a ArtistGroup> = groups
        .iter()
        .filter(|g| match filter {
            ArtistsFilter::All => true,
            ArtistsFilter::MultiTrack => !g.is_unknown && g.track_indices.len() >= 2,
        })
        .filter(|g| {
            if query.is_empty() {
                true
            } else {
                g.name.to_lowercase().contains(&query)
                    || g.track_indices.iter().any(|&i| {
                        let t = &tracks[i];
                        t.display_title().to_lowercase().contains(&query)
                            || t.display_album().to_lowercase().contains(&query)
                    })
            }
        })
        .collect();

    visible.sort_by(|a, b| match sort {
        ArtistSort::MostTracks => a
            .is_unknown
            .cmp(&b.is_unknown)
            .then_with(|| b.track_indices.len().cmp(&a.track_indices.len()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        ArtistSort::NameAz => a
            .is_unknown
            .cmp(&b.is_unknown)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        ArtistSort::RecentlyAdded => a
            .is_unknown
            .cmp(&b.is_unknown)
            .then_with(|| b.max_added_at.total_cmp(&a.max_added_at))
            .then_with(|| b.track_indices.len().cmp(&a.track_indices.len()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
    });

    visible
}

fn format_artist_count(count: usize, filter: ArtistsFilter) -> String {
    match filter {
        ArtistsFilter::All => {
            if count == 1 {
                "1 Artist".to_string()
            } else {
                format!("{count} Artists")
            }
        }
        ArtistsFilter::MultiTrack => {
            if count == 1 {
                "1 Artist".to_string()
            } else {
                format!("{count} Artists")
            }
        }
    }
}

fn find_selected_artist_group<'a>(groups: &'a [ArtistGroup], selected: &str) -> Option<&'a ArtistGroup> {
    let trimmed = selected.trim();
    let lower = trimmed.to_lowercase();
    if let Some(exact) = groups
        .iter()
        .find(|g| g.normalized_key == lower || g.name.eq_ignore_ascii_case(trimmed))
    {
        return Some(exact);
    }
    if lower == "unknown artist" {
        return groups.iter().find(|g| g.is_unknown);
    }
    if let Some(first) = split_and_normalize_artists(trimmed).first() {
        let first_lower = first.to_lowercase();
        return groups.iter().find(|g| g.normalized_key == first_lower);
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn render_artists(
    ui: &mut Ui,
    tracks: &[Track],
    tracks_rev: u64,
    search_query: &str,
    state: &mut ArtistsViewState,
    filter: &mut ArtistsFilter,
    sort: &mut ArtistSort,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
) -> bool {
    let mut cfg_changed = false;
    state.ensure_groups(tracks, tracks_rev);
    let groups_len = state.cached_groups.len();

    if let Some(selected) = state.selected_artist.clone() {
        if let Some(group) = find_selected_artist_group(&state.cached_groups, &selected).cloned() {
            let mut back_clicked = false;
            render_artist_detail(ui, &group, tracks, &mut back_clicked, player, theme, art_manager);
            if back_clicked {
                state.selected_artist = None;
            }
            return false;
        }
        state.selected_artist = None;
    }

    let artists = filter_and_sort_artists(&state.cached_groups, tracks, *filter, *sort, search_query);
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));
    let is_dark =
        (theme.bg_canvas.r() as u16 + theme.bg_canvas.g() as u16 + theme.bg_canvas.b() as u16) < 384;
    let image_outline = if is_dark {
        Color32::from_white_alpha(26)
    } else {
        Color32::from_black_alpha(26)
    };

    if let Some(ref ap) = ascii_pal {
        let stat = format!("{} ARTISTS", artists.len());
        crate::ui::ascii::paint_tab_header(
            ui,
            "LIBRARY",
            4,
            "Artists",
            Some(&stat),
            ap,
            theme.text_primary,
            |_| {},
        );
    }

    // Header bar: Filter pills (`All` | `2+ Tracks`) on left + Sort selector on right
    let mut filter_str = filter.as_str().to_string();
    let mut sort_str = sort.as_str().to_string();
    let count_text = format_artist_count(artists.len(), *filter);
    let compact_toolbar = ui.available_width() < 780.0;

    if compact_toolbar {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 8.0);
            ui.horizontal(|ui| {
                if segmented_pill_group(ui, &ArtistsFilter::OPTIONS, &mut filter_str, theme) {
                    *filter = ArtistsFilter::from_str_value(&filter_str);
                    cfg_changed = true;
                }
                ui.add_space(8.0);
                ui.label(RichText::new(&count_text).size(12.0).color(theme.text_muted));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sort").size(11.5).color(theme.text_muted));
                if segmented_pill_group(ui, &ArtistSort::OPTIONS, &mut sort_str, theme) {
                    *sort = ArtistSort::from_str_value(&sort_str);
                    cfg_changed = true;
                }
            });
        });
    } else {
        ui.horizontal(|ui| {
            if segmented_pill_group(ui, &ArtistsFilter::OPTIONS, &mut filter_str, theme) {
                *filter = ArtistsFilter::from_str_value(&filter_str);
                cfg_changed = true;
            }
            ui.add_space(10.0);
            ui.label(RichText::new(&count_text).size(12.0).color(theme.text_muted));

            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if segmented_pill_group(ui, &ArtistSort::OPTIONS, &mut sort_str, theme) {
                    *sort = ArtistSort::from_str_value(&sort_str);
                    cfg_changed = true;
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Sort").size(11.5).color(theme.text_muted));
            });
        });
    }

    ui.add_space(12.0);

    if artists.is_empty() {
        let (title, subtitle) = if !search_query.trim().is_empty() {
            (
                format!("No artists matching \"{}\"", search_query.trim()),
                "Try another search term or switch the filter back to All.",
            )
        } else {
            match *filter {
                ArtistsFilter::MultiTrack => (
                    "No Artists With 2+ Tracks".to_string(),
                    "Switch to All to see single-track artists and featured guests.",
                ),
                ArtistsFilter::All => (
                    "No Artists Yet".to_string(),
                    "Add music folders in Settings to populate your library.",
                ),
            }
        };

        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_ascii_empty_state(ui, ap, "NO ARTISTS FOUND");
                ui.add_space(6.0);
                ui.label(RichText::new(subtitle).size(12.0).color(theme.text_muted));
            } else {
                ui.add_space(16.0);
                let (icon_rect, _) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::hover());
                paint_icon(ui.painter(), Icon::Mic, icon_rect, theme.text_muted);
                ui.add_space(10.0);
                ui.label(RichText::new(title).size(16.0).color(theme.text_primary).strong());
                ui.add_space(4.0);
                ui.label(RichText::new(subtitle).size(12.0).color(theme.text_muted));
            }
            if *filter != ArtistsFilter::All && groups_len > 0 {
                ui.add_space(12.0);
                let show_all_btn = egui::Button::new(
                    RichText::new(format!("Show All ({groups_len})"))
                        .size(12.0)
                        .color(contrast_text_for(theme.accent))
                        .strong(),
                )
                .fill(theme.accent)
                .rounding(Rounding::same(theme.button_rounding));
                if ui.add(show_all_btn).clicked() {
                    *filter = ArtistsFilter::All;
                    cfg_changed = true;
                }
            }
        });
        return cfg_changed;
    }

    // Virtualized responsive grid of Artists (`show_rows` + verified artist profile portraits)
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
    let card_h = art_size + 52.0;
    let total_rows = artists.len().div_ceil(cols);

    let mut next_selected: Option<String> = None;

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(spacing, spacing);
        ScrollArea::vertical()
            .id_salt("artists_grid_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, card_h, total_rows, |ui, row_range| {
                // Prefetch ±1 row of artist profile photos BEFORE visible rows so visible cards keep LIFO priority
                let pre_row = row_range.start.saturating_sub(1);
                for r in pre_row..row_range.start {
                    let start = r * cols;
                    let end = (start + cols).min(artists.len());
                    for group in &artists[start..end] {
                        if !group.is_unknown {
                            art_manager.prefetch_artist_profile(ui.ctx(), &group.name);
                        }
                    }
                }
                let post_start = row_range.end.min(total_rows);
                let post_end = (row_range.end + 1).min(total_rows);
                for r in post_start..post_end {
                    let start = r * cols;
                    let end = (start + cols).min(artists.len());
                    for group in &artists[start..end] {
                        if !group.is_unknown {
                            art_manager.prefetch_artist_profile(ui.ctx(), &group.name);
                        }
                    }
                }

                for r in row_range {
                    let start = r * cols;
                    let end = (start + cols).min(artists.len());
                    if start >= end {
                        continue;
                    }
                    let chunk = &artists[start..end];
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(spacing, 0.0);

                        for group in chunk {
                            let art_round = Rounding::same(theme.card_rounding);
                            let top_round = Rounding {
                                nw: theme.card_rounding,
                                ne: theme.card_rounding,
                                sw: 0.0,
                                se: 0.0,
                            };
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
                                if !group.is_unknown {
                                    if let Some(tex) =
                                        art_manager.get_or_load_artist_profile(ui.ctx(), &group.name)
                                    {
                                        egui::Image::new(tex)
                                            .rounding(top_round)
                                            .paint_at(ui, art_rect);
                                        ui.painter().rect_stroke(
                                            art_rect.shrink(0.5),
                                            top_round,
                                            Stroke::new(1.0_f32, image_outline),
                                        );
                                        painted = true;
                                    }
                                }

                                if !painted {
                                    // Clean blank recessed surface with subtle bottom seam (no mic spam, no album art)
                                    ui.painter().rect_filled(art_rect, top_round, theme.surface);
                                    ui.painter().line_segment(
                                        [
                                            pos2(art_rect.min.x, art_rect.max.y),
                                            pos2(art_rect.max.x, art_rect.max.y),
                                        ],
                                        Stroke::new(1.0_f32, theme.border),
                                    );
                                }

                                let is_playing_artist = player
                                    .current_track()
                                    .is_some_and(|t| t.display_artist().eq_ignore_ascii_case(&group.name));
                                if resp.hovered() {
                                    ui.painter().rect_stroke(
                                        rect,
                                        art_round,
                                        Stroke::new(1.0_f32, theme.border_accent),
                                    );
                                }
                                if resp.hovered() || is_playing_artist {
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
                                                RichText::new(format_track_count(group.track_indices.len()))
                                                    .size(10.5)
                                                    .color(theme.text_muted),
                                            )
                                            .truncate()
                                            .selectable(false),
                                        );
                                    },
                                );

                                if resp.clicked() {
                                    next_selected = Some(group.name.clone());
                                }
                            });
                        }
                    });
                }
            });
    });

    if next_selected.is_some() {
        state.selected_artist = next_selected;
    }

    cfg_changed
}

fn render_artist_detail(
    ui: &mut Ui,
    group: &ArtistGroup,
    all_tracks: &[Track],
    back_clicked: &mut bool,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
) {
    ui.horizontal(|ui| {
        if ui
            .button(RichText::new("Back to Artists").color(theme.accent).size(13.0))
            .clicked()
        {
            *back_clicked = true;
        }
    });

    if *back_clicked {
        return;
    }

    ui.add_space(10.0);

    let artist_tracks: Vec<Track> = group
        .track_indices
        .iter()
        .filter_map(|&idx| all_tracks.get(idx).cloned())
        .collect();

    // Artist Header
    let mut header_frame = theme.glass_frame(12.0);
    header_frame.inner_margin = egui::Margin::same(16.0_f32);
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    header_frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(88.0, 88.0), Sense::hover());
            let mut painted = false;
            if !group.is_unknown {
                if let Some(tex) = art_manager.get_or_load_artist_profile(ui.ctx(), &group.name) {
                    egui::Image::new(tex)
                        .rounding(Rounding::same(44.0_f32))
                        .paint_at(ui, rect);
                    ui.painter().rect_stroke(
                        rect.shrink(0.5),
                        Rounding::same(44.0_f32),
                        Stroke::new(1.0_f32, theme.border_accent),
                    );
                    painted = true;
                }
            }
            if !painted {
                ui.painter().rect_filled(rect, Rounding::same(44.0_f32), theme.card);
                ui.painter().rect_stroke(
                    rect.shrink(0.5),
                    Rounding::same(44.0_f32),
                    Stroke::new(1.0_f32, theme.border),
                );
            }
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_hover_ring(
                    ui.painter(),
                    rect.center(),
                    rect.width() * 0.5,
                    ap,
                );
            }

            ui.add_space(14.0);

            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&group.name)
                            .size(22.0)
                            .color(theme.text_primary)
                            .strong(),
                    )
                    .truncate(),
                )
                .on_hover_text(&group.name);
                if let Some(ref ap) = ascii_pal {
                    let total_secs: f64 =
                        artist_tracks.iter().map(|t| t.duration_secs.max(0.0)).sum();
                    let mins = (total_secs / 60.0).floor() as u64;
                    let secs = (total_secs % 60.0).floor() as u64;
                    let dur = if mins >= 60 {
                        format!("{:02}:{:02}:{:02}", mins / 60, mins % 60, secs)
                    } else {
                        format!("{:02}:{:02}", mins, secs)
                    };
                    ui.label(
                        RichText::new(format!(
                            "ARTIST // {} TRACKS // {}",
                            artist_tracks.len(),
                            dur
                        ))
                        .font(egui::FontId::monospace(11.0))
                        .color(ap.index_prefix),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "{} in Library",
                            format_track_count(artist_tracks.len())
                        ))
                        .color(theme.text_muted)
                        .size(12.5),
                    );
                }

                ui.add_space(8.0);
                let play_btn = egui::Button::new(
                    RichText::new("Play All")
                        .color(contrast_text_for(theme.accent))
                        .strong(),
                )
                .fill(theme.accent)
                .rounding(Rounding::same(theme.button_rounding));
                if ui.add(play_btn).clicked() && !artist_tracks.is_empty() {
                    player.load_queue(artist_tracks.clone(), 0);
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
        .id_salt("artist_detail_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            for (i, t) in artist_tracks.iter().enumerate() {
                let row = egui::Frame::none()
                    .fill(theme.card)
                    .stroke(Stroke::new(1.0_f32, theme.border))
                    .rounding(Rounding::same(6.0_f32))
                    .inner_margin(egui::Margin::symmetric(12.0_f32, 8.0_f32));

                let resp = row.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}", i + 1)).size(12.0).color(theme.text_muted));
                        ui.add_space(8.0);
                        let title_w = (ui.available_width() - 64.0).max(80.0);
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
                                if !t.album.trim().is_empty() {
                                    ui.add_space(6.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("({})", t.display_album()))
                                                .size(11.5)
                                                .color(theme.text_muted),
                                        )
                                        .truncate(),
                                    );
                                }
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
                    player.load_queue(artist_tracks.clone(), i);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    fn make_track(
        id: i64,
        title: &str,
        artist: &str,
        album: &str,
        has_art: bool,
        play_count: u32,
        added_at: f64,
    ) -> Track {
        Track {
            id,
            path: format!("track_{id}.flac"),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            has_art,
            play_count,
            added_at,
            ..Default::default()
        }
    }

    #[test]
    fn test_collab_splitting_merges_artist_across_tracks_and_counts() {
        let tracks = vec![
            make_track(1, "Track 1", "揽佬SKAI ISYOURGOD, Artist A", "Collab EP", true, 5, 10.0),
            make_track(2, "Track 2", "揽佬SKAI ISYOURGOD, Artist B", "Single B", false, 1, 20.0),
        ];

        let groups = build_artist_groups(&tracks);
        assert_eq!(groups.len(), 3);

        let skai = groups
            .iter()
            .find(|g| g.name == "揽佬SKAI ISYOURGOD")
            .expect("merged primary artist");
        assert_eq!(skai.track_indices, vec![0, 1]);
        assert_eq!(format_track_count(skai.track_indices.len()), "2 Tracks");

        let artist_a = groups.iter().find(|g| g.name == "Artist A").unwrap();
        assert_eq!(artist_a.track_indices, vec![0]);

        let artist_b = groups.iter().find(|g| g.name == "Artist B").unwrap();
        assert_eq!(artist_b.track_indices, vec![1]);

        // Filter 2+ Tracks hides featured guests with 1 track
        let multi = filter_and_sort_artists(
            &groups,
            &tracks,
            ArtistsFilter::MultiTrack,
            ArtistSort::MostTracks,
            "",
        );
        assert_eq!(multi.len(), 1);
        assert_eq!(multi[0].name, "揽佬SKAI ISYOURGOD");

        // Context-menu GoToArtist lookup from raw collaboration string resolves primary artist
        let matched = find_selected_artist_group(&groups, "揽佬SKAI ISYOURGOD, Artist A").unwrap();
        assert_eq!(matched.track_indices, vec![0, 1]);
    }

    #[test]
    fn test_case_insensitive_dedup_canonical_casing_and_unknown_tail() {
        let tracks = vec![
            make_track(1, "S1", "kessoku band", "A1", false, 0, 1.0),
            make_track(2, "S2", "Kessoku Band", "A1", true, 12, 2.0),
            make_track(3, "S3", "", "", false, 0, 100.0),
        ];

        let groups = build_artist_groups(&tracks);
        let kb = groups
            .iter()
            .find(|g| g.normalized_key == "kessoku band")
            .expect("merged kessoku band");
        assert_eq!(kb.track_indices, vec![0, 1]);
        // Tie 1 vs 1 picks non-all-lowercase canonical casing
        assert_eq!(kb.name, "Kessoku Band");

        // Unknown Artist pushed to end even under MostTracks/RecentlyAdded/NameAz in All
        let all_sorted = filter_and_sort_artists(
            &groups,
            &tracks,
            ArtistsFilter::All,
            ArtistSort::RecentlyAdded,
            "",
        );
        assert_eq!(all_sorted.len(), 2);
        assert_eq!(all_sorted[0].name, "Kessoku Band");
        assert_eq!(all_sorted[1].name, "Unknown Artist");
    }

    #[test]
    fn test_comma_protected_names_stay_single_artist_and_grammar() {
        let tracks = vec![
            make_track(1, "Bug", "25時、ナイトコードで。", "S1", true, 3, 1.0),
            make_track(2, "See You Again", "Tyler, The Creator", "Flower Boy", true, 10, 2.0),
        ];
        let groups = build_artist_groups(&tracks);
        assert!(groups.iter().any(|g| g.name == "25時、ナイトコードで。"));
        assert!(groups.iter().any(|g| g.name == "Tyler, The Creator"));
        assert_eq!(groups.len(), 2);

        assert_eq!(format_track_count(0), "0 Tracks");
        assert_eq!(format_track_count(1), "1 Track");
        assert_eq!(format_track_count(8), "8 Tracks");
    }

    #[test]
    fn test_artists_view_card_art_rendering_in_tempdir() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let audio = dir.path().join("solo.flac");
        let cover = dir.path().join("cover.jpg");
        std::fs::write(&audio, b"fake-audio").unwrap();

        let mut img = image::RgbaImage::new(400, 400);
        for p in img.pixels_mut() {
            *p = image::Rgba([140, 90, 240, 255]);
        }
        let mut cur = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cur, image::ImageFormat::Png).unwrap();
        std::fs::write(&cover, cur.into_inner()).unwrap();

        let ctx = egui::Context::default();
        let theme = Theme::from_name("Eclipse", None);
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = AlbumArtManager::with_cache_dir(dir.path().to_path_buf());
        let mut state = ArtistsViewState::default();
        let mut filter = ArtistsFilter::All;
        let mut sort = ArtistSort::MostTracks;
        let tracks = vec![Track {
            id: 1,
            path: audio.to_string_lossy().to_string(),
            title: "Solo Track".into(),
            artist: "Solo Artist, Featured Guest".into(),
            has_art: true,
            ..Default::default()
        }];

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_artists(
                    ui,
                    &tracks,
                    1,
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

        assert_eq!(state.groups(&tracks, 1).len(), 2);
        // Must NEVER load the track's album cover into album art cache for artist cards
        assert!(art_manager.get(&tracks[0].path).is_none());
        assert!(!dir.path().join("thumbs_card").exists());
        assert!(!dir.path().join("thumbs").exists());
    }
}
