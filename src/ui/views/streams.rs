//! Stream & Explore Views for Eclipse (Deezer Charts + Search + Spotify Public Link Importer & YouTube Music).
//! Editorial dark layout driven by Eclipse's active BentoPalette tokens with zero white card washes.

use crate::audio::PlayerController;
use crate::library::db::{Database, RecentSearchRecord};
use crate::library::model::{Playlist, Track};
use crate::streams::controller::StreamController;
use crate::streams::deezer::{
    ChartBundle, DeezerAlbumDetail, DeezerAlbumSummary, DeezerArtistDetail, DeezerArtistSummary,
    DeezerPlaylist, DeezerPlaylistDetail, DeezerSearchBundle, GenreItem,
};
use crate::streams::spotify_public::SpotifyImportResult;
use crate::streams::{
    job_matches_stream_track, lookup_track_download_state, partition_batch_download_tracks,
    DownloadStatus, LibraryDownloadIndex, StreamTrack, StreamTrackStatus,
};
use crate::ui::art::{AlbumArtManager, ThumbTier};
use crate::ui::bento_theme::BentoPalette;
use crate::ui::components::{dark_pill_button, format_badge, pill_badge};
use crate::ui::icons::{paint_icon, render_icon, Icon};
use crate::ui::bento_sidebar::NavTab;
use crate::ui::theme::{contrast_text_for, readable_accent_fg, Theme};
use egui::{
    pos2, vec2, Align2, Color32, FontFamily, FontId, Layout, Rect, RichText, Rounding, ScrollArea,
    Sense, Stroke, TextEdit, Ui, UiBuilder,
};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExploreTab {
    #[default]
    Charts,
    Search,
    ImportUrl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArtistSubTab {
    #[default]
    TopTracks,
    AllSongs,
    Albums,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExploreDrilldown {
    Album(u64),
    Artist(u64),
    Playlist(u64),
}

#[derive(Debug, Clone, Default)]
pub struct StreamsViewState {
    pub spotify_url_input: String,
    pub status_msg: Option<(String, bool)>, // (message, is_error)
    pub selected_track_id: Option<String>,
    pub active_tab: ExploreTab,
    pub explore_search_input: String,
    pub active_genre_id: u64,
    pub drilldown: Option<ExploreDrilldown>,
    pub artist_subtab: ArtistSubTab,
    pub parent_artist_id: Option<u64>,
    pub genres_requested: bool,
    pub charts_requested: bool,
    pub tracks_expanded: bool,
    pub genres_expanded: bool,
    pub hero_index: usize,
    pub hero_last_advance: Option<Instant>,
    pub albums_scroll_offset: f32,
    pub albums_scroll_target: Option<f32>,
    pub download_index: LibraryDownloadIndex,
    pub search: ExploreSearchState,
}

/// Computes symmetric center-crop UVs so images never stretch inside `target_size`.
pub fn cover_uv_for_rect(tex_size: egui::Vec2, target_size: egui::Vec2) -> Rect {
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || target_size.x <= 0.0 || target_size.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let tex_aspect = tex_size.x / tex_size.y;
    let target_aspect = target_size.x / target_size.y;
    if (tex_aspect - target_aspect).abs() < 0.001 {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
    } else if tex_aspect > target_aspect {
        let keep_w = (target_aspect / tex_aspect).clamp(0.0, 1.0);
        let mx = (1.0 - keep_w) * 0.5;
        Rect::from_min_max(pos2(mx, 0.0), pos2(1.0 - mx, 1.0))
    } else {
        let keep_h = (tex_aspect / target_aspect).clamp(0.0, 1.0);
        let my = (1.0 - keep_h) * 0.5;
        Rect::from_min_max(pos2(0.0, my), pos2(1.0, 1.0 - my))
    }
}

/// Play a stream track slice from `idx` and lazily pre-match only `idx + 1`.
fn play_deezer_queue_and_prefetch(
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    context: String,
    tracks: &[StreamTrack],
    idx: usize,
) {
    player.play_stream_track_queue(Some(context), tracks, idx);
    if let Some(next_t) = tracks.get(idx + 1) {
        if !next_t.is_available_locally() {
            stream_controller.prefetch_next_track(next_t.clone());
        }
    }
}

fn format_fan_count(nb_fan: u64) -> String {
    if nb_fan >= 1_000_000 {
        format!("{:.1}M fans", nb_fan as f64 / 1_000_000.0)
    } else if nb_fan >= 1_000 {
        format!("{:.1}K fans", nb_fan as f64 / 1_000.0)
    } else {
        format!("{nb_fan} fans")
    }
}

#[inline]
fn blend_rgb(base: Color32, target: Color32, factor: f32) -> Color32 {
    let t = factor.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| -> u8 {
        ((a as f32 + (b as f32 - a as f32) * t).round() as i32).clamp(0, 255) as u8
    };
    Color32::from_rgb(mix(base.r(), target.r()), mix(base.g(), target.g()), mix(base.b(), target.b()))
}

#[allow(clippy::too_many_arguments)]
fn paint_cover_art_cropped(
    ui: &mut Ui,
    rect: Rect,
    url: Option<&str>,
    art_manager: &mut AlbumArtManager,
    high_res: bool,
    fallback_icon: Icon,
    rounding: Rounding,
    palette: &BentoPalette,
) {
    let mut painted = false;
    if ui.is_rect_visible(rect) {
        if let Some(u) = url {
            if !u.trim().is_empty() {
                let tex_opt = if high_res {
                    art_manager.get_or_load(ui.ctx(), u)
                } else {
                    art_manager.get_or_load_thumb_tier(ui.ctx(), u, ThumbTier::Card)
                };
                if let Some(tex) = tex_opt {
                    let uv = cover_uv_for_rect(tex.size_vec2(), rect.size());
                    egui::Image::new(tex)
                        .uv(uv)
                        .rounding(rounding)
                        .paint_at(ui, rect);
                    painted = true;
                }
            }
        }
    }
    if !painted {
        ui.painter().rect_filled(rect, rounding, palette.bg_card);
        let icon_r = Rect::from_center_size(rect.center(), rect.size() * 0.34);
        paint_icon(ui.painter(), fallback_icon, icon_r, palette.text_muted);
    }
    ui.painter().rect_stroke(
        rect,
        rounding,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
    );
}

/// Renders an overlay child inside an already-allocated `rect` without advancing or rewinding
/// the parent layout cursor, while strictly intersecting the active clip rect.
fn overlay_ui<R>(
    ui: &mut Ui,
    rect: Rect,
    layout: Layout,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    let clip = child.clip_rect().intersect(rect);
    child.set_clip_rect(clip);
    add_contents(&mut child)
}

fn accent_pill_button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    palette: &BentoPalette,
) -> egui::Response {
    let fg = contrast_text_for(palette.accent);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), fg);
    let icon_w = if icon.is_some() { 17.0 } else { 0.0 };
    let pad_left = if icon.is_some() { 13.0 } else { 15.0 };
    let pad_right = 15.0;
    let height = 31.0;
    let width = galley.size().x + icon_w + pad_left + pad_right;

    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let bg = if resp.is_pointer_button_down_on() {
        blend_rgb(palette.accent, Color32::BLACK, 0.16)
    } else if resp.hovered() {
        blend_rgb(palette.accent, palette.text_primary, 0.14)
    } else {
        palette.accent
    };
    ui.painter().rect_filled(rect, Rounding::same(15.5), bg);

    let mut cur_x = rect.min.x + pad_left;
    let cy = rect.center().y;
    if let Some(ic) = icon {
        let icon_rect = Rect::from_center_size(pos2(cur_x + 6.5, cy), vec2(13.0, 13.0));
        paint_icon(ui.painter(), ic, icon_rect, fg);
        cur_x += icon_w;
    }
    ui.painter()
        .galley(pos2(cur_x, cy - galley.size().y * 0.5), galley, fg);
    resp
}

fn ghost_pill_button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    palette: &BentoPalette,
) -> egui::Response {
    let fg = palette.text_primary;
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), fg);
    let icon_w = if icon.is_some() { 17.0 } else { 0.0 };
    let pad_left = if icon.is_some() { 13.0 } else { 15.0 };
    let pad_right = 15.0;
    let height = 31.0;
    let width = galley.size().x + icon_w + pad_left + pad_right;

    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let bg = if resp.is_pointer_button_down_on() || resp.hovered() {
        palette.bg_card_hover
    } else {
        palette.bg_card
    };
    ui.painter().rect_filled(rect, Rounding::same(15.5), bg);
    ui.painter()
        .rect_stroke(rect, Rounding::same(15.5), Stroke::new(1.0_f32, palette.seam));

    let mut cur_x = rect.min.x + pad_left;
    let cy = rect.center().y;
    if let Some(ic) = icon {
        let icon_rect = Rect::from_center_size(pos2(cur_x + 6.5, cy), vec2(13.0, 13.0));
        paint_icon(ui.painter(), ic, icon_rect, fg);
        cur_x += icon_w;
    }
    ui.painter()
        .galley(pos2(cur_x, cy - galley.size().y * 0.5), galley, fg);
    resp
}

fn inline_action_button(
    ui: &mut Ui,
    label: &str,
    icon: Icon,
    palette: &BentoPalette,
) -> egui::Response {
    let probe = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.0),
        palette.text_secondary,
    );
    let width = probe.size().x + 26.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(rect, Rounding::same(6.0), palette.bg_card_hover);
    }
    let fg = if resp.hovered() {
        palette.text_primary
    } else {
        palette.text_muted
    };
    let icon_rect = Rect::from_center_size(pos2(rect.min.x + 12.0, rect.center().y), vec2(12.0, 12.0));
    paint_icon(ui.painter(), icon, icon_rect, fg);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.0), fg);
    ui.painter().galley(
        pos2(rect.min.x + 22.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    resp
}

fn icon_circle_button(
    ui: &mut Ui,
    icon: Icon,
    palette: &BentoPalette,
    tip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if resp.hovered() {
        palette.bg_card_hover
    } else {
        palette.bg_card
    };
    let fg = if resp.hovered() {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    ui.painter().circle_filled(rect.center(), 14.0, fill);
    ui.painter()
        .circle_stroke(rect.center(), 14.0, Stroke::new(1.0_f32, palette.seam));
    let icon_r = Rect::from_center_size(rect.center(), vec2(13.0, 13.0));
    paint_icon(ui.painter(), icon, icon_r, fg);
    resp.on_hover_text(tip)
}

/// Paints a horizontal gradient quad mesh strictly clipped to `clip_rect.intersect(rect)`.
fn paint_horizontal_gradient(ui: &mut Ui, rect: Rect, stops: &[(f32, Color32)]) {
    if stops.len() < 2 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for (t, col) in stops {
        let x = rect.left() + rect.width() * t.clamp(0.0, 1.0);
        mesh.vertices.push(egui::epaint::Vertex {
            pos: pos2(x, rect.top()),
            uv: egui::epaint::WHITE_UV,
            color: *col,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: pos2(x, rect.bottom()),
            uv: egui::epaint::WHITE_UV,
            color: *col,
        });
    }
    for i in 0..(stops.len() - 1) {
        let tl = (i * 2) as u32;
        let bl = (i * 2 + 1) as u32;
        let tr = ((i + 1) * 2) as u32;
        let br = ((i + 1) * 2 + 1) as u32;
        mesh.add_triangle(tl, tr, bl);
        mesh.add_triangle(tr, br, bl);
    }
    let clip = ui.clip_rect().intersect(rect);
    ui.painter().with_clip_rect(clip).add(egui::Shape::mesh(mesh));
}

fn paint_vertical_gradient(ui: &mut Ui, rect: Rect, top_col: Color32, bottom_col: Color32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    mesh.vertices.push(egui::epaint::Vertex {
        pos: pos2(rect.left(), rect.top()),
        uv: egui::epaint::WHITE_UV,
        color: top_col,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: pos2(rect.right(), rect.top()),
        uv: egui::epaint::WHITE_UV,
        color: top_col,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: pos2(rect.left(), rect.bottom()),
        uv: egui::epaint::WHITE_UV,
        color: bottom_col,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: pos2(rect.right(), rect.bottom()),
        uv: egui::epaint::WHITE_UV,
        color: bottom_col,
    });
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    let clip = ui.clip_rect().intersect(rect);
    ui.painter().with_clip_rect(clip).add(egui::Shape::mesh(mesh));
}

/// Render the Explore Hub (Deezer Charts + Search + Drill-down + Preserved Spotify URL Importer).
#[allow(clippy::too_many_arguments)]
pub fn render_spotify_view(
    ui: &mut Ui,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
    on_navigate: &mut Option<NavTab>,
) {
    let palette = theme.bento_palette();
    let viewport_clip = ui.clip_rect().intersect(ui.max_rect());
    ui.set_clip_rect(viewport_clip);

    // Auto-fetch genres & All-genre charts once outside unit tests so tests stay strictly offline.
    if cfg!(not(test)) {
        if !state.genres_requested
            && stream_controller.deezer.genres.is_empty()
            && !stream_controller.deezer.genres_loading
        {
            state.genres_requested = true;
            stream_controller.load_deezer_genres();
        }
        if !state.charts_requested
            && stream_controller.deezer.charts.is_none()
            && !stream_controller.deezer.charts_loading
        {
            state.charts_requested = true;
            stream_controller.load_deezer_charts(state.active_genre_id);
        }
    }

    ScrollArea::vertical()
        .id_salt("explore_main_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let scroll_clip = ui.clip_rect().intersect(viewport_clip);
            ui.set_clip_rect(scroll_clip);

            egui::Frame::none()
                .inner_margin(egui::Margin {
                    left: 24.0,
                    right: 24.0,
                    top: 14.0,
                    bottom: 24.0,
                })
                .show(ui, |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(scroll_clip));
                    ui.spacing_mut().item_spacing = vec2(0.0, 18.0);

                    // 1. Minimal Integrated Top Bar (tabs + status; search unified into top titlebar)
                    render_explore_topbar(ui, stream_controller, theme, &palette, state);

                    // 2. Active Tab / Drill-Down Content
                    match state.active_tab {
                        ExploreTab::ImportUrl => {
                            render_spotify_import_section(
                                ui,
                                stream_controller,
                                player,
                                theme,
                                &palette,
                                state,
                                art_manager,
                                playlists,
                                on_navigate,
                            );
                        }
                        ExploreTab::Charts | ExploreTab::Search => {
                            if let Some(drilldown) = state.drilldown {
                                render_drilldown_view(
                                    ui,
                                    drilldown,
                                    stream_controller,
                                    player,
                                    theme,
                                    &palette,
                                    state,
                                    art_manager,
                                    playlists,
                                );
                            } else if state.active_tab == ExploreTab::Charts {
                                render_charts_tab(
                                    ui,
                                    stream_controller,
                                    player,
                                    theme,
                                    &palette,
                                    state,
                                    art_manager,
                                    playlists,
                                );
                            } else {
                                render_search_tab(
                                    ui,
                                    stream_controller,
                                    player,
                                    theme,
                                    &palette,
                                    state,
                                    art_manager,
                                    playlists,
                                );
                            }
                        }
                    }
                });
        });
}

fn render_explore_topbar(
    ui: &mut Ui,
    stream_controller: &mut StreamController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
) {
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

        let paint_tabs = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = vec2(20.0, 0.0);
            let tabs = [
                (ExploreTab::ImportUrl, "Import URL"),
                (ExploreTab::Search, "Search"),
                (ExploreTab::Charts, "Explore"),
            ];
            for (tab, label) in tabs {
                let is_active = state.active_tab == tab;
                let text_col = if is_active {
                    palette.text_primary
                } else {
                    palette.text_muted
                };
                let font = FontId::proportional(13.0);
                let galley = ui
                    .painter()
                    .layout_no_wrap(label.to_string(), font.clone(), text_col);
                let w = galley.size().x + 8.0;
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let fg = if is_active {
                    palette.text_primary
                } else if resp.hovered() {
                    palette.text_secondary
                } else {
                    palette.text_muted
                };
                let g = ui.painter().layout_no_wrap(label.to_string(), font, fg);
                ui.painter().galley(
                    pos2(
                        rect.center().x - g.size().x * 0.5,
                        rect.center().y - g.size().y * 0.5 - 1.0,
                    ),
                    g,
                    fg,
                );
                if is_active {
                    let line_rect = Rect::from_min_max(
                        pos2(rect.min.x + 2.0, rect.max.y - 2.0),
                        pos2(rect.max.x - 2.0, rect.max.y),
                    );
                    ui.painter()
                        .rect_filled(line_rect, Rounding::same(1.0), palette.accent);
                }
                if resp.clicked() {
                    state.active_tab = tab;
                    state.drilldown = None;
                    if tab == ExploreTab::Charts
                        && stream_controller.deezer.charts.is_none()
                        && !stream_controller.deezer.charts_loading
                        && cfg!(not(test))
                    {
                        state.charts_requested = true;
                        stream_controller.load_deezer_charts(state.active_genre_id);
                    }
                }
            }
        };

        if let Some(ref ap) = ascii_pal {
            crate::ui::ascii::paint_tab_header(
                ui,
                "STREAM",
                1,
                "Explore",
                None,
                ap,
                palette.text_primary,
                paint_tabs,
            );
        } else {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(egui::Align::Center), paint_tabs);
            });
        }

        if let Some((ref msg, is_err)) = state.status_msg {
            render_status_banner(ui, msg, is_err, theme);
        }
    });
}

// ---------------------------------------------------------------------------
// Explore search dropdown (recent searches + debounced live Deezer suggestions)
// ---------------------------------------------------------------------------

const EXPLORE_POPOVER_RECT_ID: &str = "eclipse_explore_search_popover_rect";
const EXPLORE_SUGGEST_DEBOUNCE_MS: u64 = 280;

/// Work the dropdown hands back to `EclipseApp` (database writes and playback live there).
#[derive(Debug, Clone)]
pub enum ExploreSearchAction {
    PlayTrack(StreamTrack),
    OpenAlbum(DeezerAlbumSummary),
    OpenArtist(DeezerArtistSummary),
    Replay(RecentSearchRecord),
    QueueNext(StreamTrack),
    RemoveRecent(i64),
    ClearRecents,
}

#[derive(Debug, Clone, Default)]
pub struct ExploreSearchState {
    pub open: bool,
    pub selected_row: Option<usize>,
    pub recents: Vec<RecentSearchRecord>,
    pub recents_loaded: bool,
    pub recents_dirty: bool,
    pub action: Option<ExploreSearchAction>,
    last_query: String,
    last_edit_at: Option<Instant>,
    last_dispatched: String,
}

impl ExploreSearchState {
    /// Load persisted Explore (Deezer) history from SQLite.
    pub fn reload_recents(&mut self, db: &Database) {
        let mut list = db.list_recent_searches(40).unwrap_or_default();
        list.retain(|r| r.source == "deezer");
        list.truncate(12);
        self.recents = list;
        self.recents_loaded = true;
        self.recents_dirty = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SuggestKind {
    Artist,
    Album,
    Playlist,
    Song,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
enum SuggestRow {
    Completion(String),
    Hit {
        kind: SuggestKind,
        title: String,
        subtitle: String,
        cover: Option<String>,
        action: ExploreSearchAction,
        queue: Option<StreamTrack>,
    },
    Recent(RecentSearchRecord),
}

/// Split `candidate` into `(typed_prefix, completion_tail)` on UTF-8 scalar boundaries.
pub fn format_query_completion(query: &str, candidate: &str) -> (String, String) {
    let q = query.trim();
    let cand = candidate.trim();
    if !q.is_empty() && cand.to_lowercase().starts_with(&q.to_lowercase()) {
        let n = q.chars().count();
        (cand.chars().take(n).collect(), cand.chars().skip(n).collect())
    } else {
        (q.to_string(), String::new())
    }
}

/// Live Deezer suggestions for `query`, keeping the query-completion row visible while loading.
fn explore_suggest_rows(query: &str, bundle: Option<&DeezerSearchBundle>) -> Vec<SuggestRow> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let Some(b) = bundle.filter(|b| b.query.eq_ignore_ascii_case(q)) else {
        return vec![SuggestRow::Completion(q.to_string())];
    };
    let mut hits: Vec<SuggestRow> = Vec::new();
    for t in b.tracks.iter().take(4) {
        hits.push(SuggestRow::Hit {
            kind: SuggestKind::Song,
            title: t.display_title().to_string(),
            subtitle: format!("Song · {}", t.display_artist()),
            cover: t.art_url.clone(),
            action: ExploreSearchAction::PlayTrack(t.clone()),
            queue: Some(t.clone()),
        });
    }
    for a in b.albums.iter().take(2) {
        hits.push(SuggestRow::Hit {
            kind: SuggestKind::Album,
            title: a.title.clone(),
            subtitle: format!("Album · {}", a.artist),
            cover: a.cover_url.clone(),
            action: ExploreSearchAction::OpenAlbum(a.clone()),
            queue: None,
        });
    }
    for a in b.artists.iter().take(2) {
        hits.push(SuggestRow::Hit {
            kind: SuggestKind::Artist,
            title: a.name.clone(),
            subtitle: "Artist".to_string(),
            cover: a.picture_url.clone(),
            action: ExploreSearchAction::OpenArtist(a.clone()),
            queue: None,
        });
    }
    let q_lower = q.to_lowercase();
    let completion = hits
        .iter()
        .find_map(|r| match r {
            SuggestRow::Hit { title, .. } if title.to_lowercase().starts_with(&q_lower) => {
                Some(title.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| q.to_string());
    let mut rows = vec![SuggestRow::Completion(completion)];
    rows.extend(hits);
    rows
}

fn paint_suggest_thumb(
    ui: &mut Ui,
    rect: Rect,
    kind: SuggestKind,
    cover: Option<&str>,
    hovered: bool,
    art_manager: &mut AlbumArtManager,
    palette: &BentoPalette,
) {
    let rounding = if kind == SuggestKind::Artist {
        Rounding::same(rect.width() * 0.5)
    } else {
        Rounding::same(6.0)
    };
    let icon = match kind {
        SuggestKind::Artist => Icon::Mic,
        SuggestKind::Album => Icon::Disc,
        SuggestKind::Playlist => Icon::Playlist,
        SuggestKind::Song => Icon::Music,
    };
    ui.painter().rect_filled(rect, rounding, palette.bg_card_hover);
    paint_cover_art_cropped(ui, rect, cover, art_manager, false, icon, rounding, palette);
    if hovered {
        ui.painter()
            .rect_filled(rect, rounding, Color32::from_rgba_unmultiplied(0, 0, 0, 130));
        let play = Rect::from_center_size(pos2(rect.center().x + 1.0, rect.center().y), vec2(15.0, 15.0));
        paint_icon(ui.painter(), Icon::Play, play, contrast_text_for(palette.bg_sidebar));
    }
}

pub struct ExploreSearchKeys {
    pub down: bool,
    pub up: bool,
    pub enter: bool,
}

/// Floating dropdown anchored under the titlebar search box when Explore is active.
/// Returns `Some(query)` when the user asks for the full search (Enter or completion row).
#[allow(clippy::too_many_arguments)]
pub fn render_explore_search_popover(
    ctx: &egui::Context,
    viewport: Rect,
    anchor: Rect,
    input_id: egui::Id,
    palette: &BentoPalette,
    st: &mut ExploreSearchState,
    query: &str,
    keys: ExploreSearchKeys,
    stream_controller: &mut StreamController,
    art_manager: &mut AlbumArtManager,
) -> Option<String> {
    let rect_id = egui::Id::new(EXPLORE_POPOVER_RECT_ID);
    let q = query.trim().to_string();

    if query != st.last_query {
        st.last_query = query.to_string();
        st.selected_row = None;
        st.last_edit_at = Some(Instant::now());
        if q.is_empty() {
            stream_controller.clear_explore_suggest();
            st.last_dispatched.clear();
        }
    }
    if !st.open {
        return (keys.enter && !q.is_empty()).then_some(q);
    }

    if cfg!(not(test)) && q.chars().count() >= 2 && q != st.last_dispatched {
        let wait = Duration::from_millis(EXPLORE_SUGGEST_DEBOUNCE_MS);
        let elapsed = st.last_edit_at.map_or(wait, |t| t.elapsed());
        if elapsed >= wait {
            st.last_dispatched = q.clone();
            stream_controller.suggest_explore_deezer(&q);
        } else {
            ctx.request_repaint_after(wait - elapsed);
        }
    }

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        st.open = false;
        st.selected_row = None;
        ctx.memory_mut(|m| m.surrender_focus(input_id));
        return None;
    }
    let last_pop: Option<Rect> = ctx.data(|d| d.get_temp(rect_id));
    let clicked_outside = ctx.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer.interact_pos().is_some_and(|p| {
                !anchor.expand(2.0).contains(p) && !last_pop.is_some_and(|r| r.contains(p))
            })
    });
    if clicked_outside {
        st.open = false;
        st.selected_row = None;
        return None;
    }

    let rows: Vec<SuggestRow> = if q.is_empty() {
        st.recents.iter().cloned().map(SuggestRow::Recent).collect()
    } else {
        explore_suggest_rows(&q, stream_controller.deezer.explore_suggest.as_ref())
    };
    let n = rows.len();
    if n == 0 {
        st.selected_row = None;
    } else if keys.down {
        st.selected_row = Some(st.selected_row.map_or(0, |i| (i + 1) % n));
    } else if keys.up {
        st.selected_row = match st.selected_row {
            None | Some(0) => None,
            Some(i) => Some(i - 1),
        };
    }

    if keys.enter {
        st.open = false;
        let picked = st.selected_row.take().and_then(|i| rows.get(i).cloned());
        match picked {
            Some(SuggestRow::Completion(text)) => return Some(text),
            Some(SuggestRow::Hit { action, .. }) => st.action = Some(action),
            Some(SuggestRow::Recent(rec)) => st.action = Some(ExploreSearchAction::Replay(rec)),
            None if !q.is_empty() => return Some(q),
            None => {}
        }
        return None;
    }

    let pop_w = anchor
        .width()
        .clamp(420.0, 540.0)
        .min((viewport.width() - 24.0).max(260.0));
    let pop_x = anchor
        .min
        .x
        .min(viewport.max.x - pop_w - 12.0)
        .max(viewport.min.x + 12.0);
    let popup_top_y = anchor.max.y + 6.0;
    let pos = pos2(pop_x, popup_top_y);
    let screen_rect = ctx.screen_rect();
    let max_popup_h = (screen_rect.bottom() - popup_top_y - 16.0).clamp(160.0, 420.0);
    let header_h = if q.is_empty() { 30.0 } else { 0.0 };
    let max_list_h = (max_popup_h - 20.0 - header_h).max(110.0);
    let desired_list_h = rows.iter().fold(0.0_f32, |acc, r| {
        let h = match r {
            SuggestRow::Completion(_) => 38.0,
            SuggestRow::Hit { .. } | SuggestRow::Recent(_) => 52.0,
        };
        if acc == 0.0 {
            h
        } else {
            acc + 2.0 + h
        }
    });
    let inner_w = pop_w - 20.0;
    let completion_pair = rows.first().and_then(|r| match r {
        SuggestRow::Completion(c) => Some(format_query_completion(&q, c)),
        _ => None,
    });

    let mut submit: Option<String> = None;
    let area = egui::Area::new(egui::Id::new("eclipse_explore_search_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .constrain_to(screen_rect)
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(palette.bg_card)
                .stroke(Stroke::new(1.0_f32, palette.seam))
                .rounding(Rounding::same(12.0))
                .inner_margin(egui::Margin::same(10.0))
                .show(ui, |ui| {
                    ui.set_width(inner_w);
                    if q.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Recent searches")
                                    .size(12.5)
                                    .color(palette.text_secondary)
                                    .strong(),
                            );
                            if !rows.is_empty() {
                                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                    let clear = ui.add(
                                        egui::Button::new(
                                            RichText::new("Clear").size(11.5).color(palette.text_muted),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE),
                                    );
                                    if clear.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if clear.clicked() {
                                        st.action = Some(ExploreSearchAction::ClearRecents);
                                    }
                                });
                            }
                        });
                        ui.add_space(6.0);
                        if rows.is_empty() {
                            ui.label(
                                RichText::new("Search tracks, albums, or artists.")
                                    .size(12.0)
                                    .color(palette.text_muted),
                            );
                            return;
                        }
                    }
                    let mut render_rows = |ui: &mut Ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                        for (idx, row) in rows.iter().enumerate() {
                                let kbd = st.selected_row == Some(idx);
                                match row {
                                    SuggestRow::Completion(text) => {
                                        let (r, resp) =
                                            ui.allocate_exact_size(vec2(inner_w, 38.0), Sense::click());
                                        if resp.hovered() {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if resp.hovered() || kbd {
                                            ui.painter().rect_filled(
                                                r,
                                                Rounding::same(8.0),
                                                palette.bg_card_hover,
                                            );
                                        }
                                        let ic = Rect::from_center_size(
                                            pos2(r.min.x + 20.0, r.center().y),
                                            vec2(14.0, 14.0),
                                        );
                                        paint_icon(ui.painter(), Icon::Search, ic, palette.accent);
                                        let (pre, tail) = completion_pair
                                            .clone()
                                            .unwrap_or_else(|| (text.clone(), String::new()));
                                        let tr = Rect::from_min_max(
                                            pos2(r.min.x + 40.0, r.min.y),
                                            pos2(r.max.x - 10.0, r.max.y),
                                        );
                                        overlay_ui(
                                            ui,
                                            tr,
                                            Layout::left_to_right(egui::Align::Center),
                                            |tui| {
                                                tui.spacing_mut().item_spacing.x = 0.0;
                                                tui.label(
                                                    RichText::new(pre)
                                                        .size(13.0)
                                                        .color(palette.text_primary)
                                                        .strong(),
                                                );
                                                if !tail.is_empty() {
                                                    tui.label(
                                                        RichText::new(tail)
                                                            .size(13.0)
                                                            .color(palette.text_muted),
                                                    );
                                                }
                                            },
                                        );
                                        if resp.clicked() {
                                            st.open = false;
                                            st.selected_row = None;
                                            submit = Some(text.clone());
                                        }
                                    }
                                    SuggestRow::Hit { kind, title, subtitle, cover, action, queue } => {
                                        let (r, resp) =
                                            ui.allocate_exact_size(vec2(inner_w, 52.0), Sense::click());
                                        let btn = Rect::from_center_size(
                                            pos2(r.max.x - 18.0, r.center().y),
                                            vec2(24.0, 24.0),
                                        );
                                        let btn_hover = queue.is_some()
                                            && ui.input(|i| i.pointer.hover_pos().is_some_and(|p| btn.contains(p)));
                                        let hot = (resp.hovered() && !btn_hover) || kbd;
                                        if resp.hovered() {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if hot || btn_hover {
                                            ui.painter().rect_filled(
                                                r,
                                                Rounding::same(8.0),
                                                palette.bg_card_hover,
                                            );
                                        }
                                        let thumb = Rect::from_min_size(
                                            pos2(r.min.x + 8.0, r.center().y - 20.0),
                                            egui::Vec2::splat(40.0),
                                        );
                                        paint_suggest_thumb(ui, thumb, *kind, cover.as_deref(), hot, art_manager, palette);
                                        let right = if queue.is_some() { 38.0 } else { 10.0 };
                                        suggest_text_block(
                                            ui,
                                            Rect::from_min_max(
                                                pos2(thumb.max.x + 10.0, r.min.y + 6.0),
                                                pos2(r.max.x - right, r.max.y - 6.0),
                                            ),
                                            title,
                                            subtitle,
                                            palette,
                                        );
                                        let mut plus_clicked = false;
                                        if let Some(trk) = queue {
                                            let pr = ui.interact(
                                                btn,
                                                ui.id().with(("explore_suggest_plus", idx)),
                                                Sense::click(),
                                            );
                                            if pr.hovered() {
                                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                                ui.painter().circle_filled(btn.center(), 12.0, palette.accent_soft);
                                            } else if hot {
                                                ui.painter().circle_filled(btn.center(), 12.0, palette.bg_sidebar);
                                            }
                                            let fg = if pr.hovered() {
                                                readable_accent_fg(palette.accent, palette.bg_card_hover)
                                            } else {
                                                palette.text_muted
                                            };
                                            paint_icon(
                                                ui.painter(),
                                                Icon::Plus,
                                                Rect::from_center_size(btn.center(), vec2(12.0, 12.0)),
                                                fg,
                                            );
                                            if pr.on_hover_text("Play next in queue").clicked() {
                                                plus_clicked = true;
                                                st.action = Some(ExploreSearchAction::QueueNext(trk.clone()));
                                            }
                                        }
                                        if resp.clicked() && !plus_clicked {
                                            st.action = Some(action.clone());
                                            st.open = false;
                                        }
                                    }
                                    SuggestRow::Recent(rec) => {
                                        let kind = match rec.kind.as_str() {
                                            "artist" => SuggestKind::Artist,
                                            "album" => SuggestKind::Album,
                                            "playlist" => SuggestKind::Playlist,
                                            _ => SuggestKind::Song,
                                        };
                                        let (r, resp) =
                                            ui.allocate_exact_size(vec2(inner_w, 52.0), Sense::click());
                                        let rm = Rect::from_center_size(
                                            pos2(r.max.x - 18.0, r.center().y),
                                            vec2(22.0, 22.0),
                                        );
                                        let rm_hover =
                                            ui.input(|i| i.pointer.hover_pos().is_some_and(|p| rm.contains(p)));
                                        let hot = (resp.hovered() && !rm_hover) || kbd;
                                        if resp.hovered() {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if hot || rm_hover {
                                            ui.painter().rect_filled(
                                                r,
                                                Rounding::same(8.0),
                                                palette.bg_card_hover,
                                            );
                                        }
                                        let thumb = Rect::from_min_size(
                                            pos2(r.min.x + 8.0, r.center().y - 20.0),
                                            egui::Vec2::splat(40.0),
                                        );
                                        paint_suggest_thumb(ui, thumb, kind, rec.cover_ref.as_deref(), hot, art_manager, palette);
                                        suggest_text_block(
                                            ui,
                                            Rect::from_min_max(
                                                pos2(thumb.max.x + 10.0, r.min.y + 6.0),
                                                pos2(r.max.x - 36.0, r.max.y - 6.0),
                                            ),
                                            &rec.title,
                                            &rec.subtitle,
                                            palette,
                                        );
                                        let rm_resp =
                                            ui.interact(rm, ui.id().with(("explore_recent_rm", rec.id)), Sense::click());
                                        if rm_resp.hovered() {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if hot || rm_hover {
                                            let fg = if rm_hover { palette.text_primary } else { palette.text_muted };
                                            paint_icon(
                                                ui.painter(),
                                                Icon::Close,
                                                Rect::from_center_size(rm.center(), vec2(11.0, 11.0)),
                                                fg,
                                            );
                                        }
                                        if rm_resp.clicked() {
                                            st.action = Some(ExploreSearchAction::RemoveRecent(rec.id));
                                        } else if resp.clicked() {
                                            st.action = Some(ExploreSearchAction::Replay(rec.clone()));
                                            st.open = false;
                                        }
                                    }
                                }
                            }
                        };
                    if desired_list_h > max_list_h {
                        ScrollArea::vertical()
                            .id_salt("eclipse_explore_search_scroll")
                            .max_height(max_list_h)
                            .min_scrolled_height(max_list_h)
                            .auto_shrink([false, false])
                            .show(ui, render_rows);
                    } else {
                        render_rows(ui);
                    }
                });
        });
    ctx.data_mut(|d| d.insert_temp(rect_id, area.response.rect));
    submit
}

fn suggest_text_block(ui: &mut Ui, rect: Rect, title: &str, subtitle: &str, palette: &BentoPalette) {
    overlay_ui(
        ui,
        rect,
        Layout::top_down(egui::Align::Min),
        |tui| {
            tui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            tui.add(
                egui::Label::new(
                    RichText::new(title).size(13.0).color(palette.text_primary).strong(),
                )
                .truncate(),
            );
            tui.add(
                egui::Label::new(RichText::new(subtitle).size(11.5).color(palette.text_muted))
                    .truncate(),
            );
        },
    );
}
#[allow(clippy::too_many_arguments)]
fn render_charts_tab(
    ui: &mut Ui,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let charts_loading = stream_controller.deezer.charts_loading;
    let charts_error = stream_controller.deezer.charts_error.clone();
    let charts_bundle = stream_controller.deezer.charts.clone();

    if charts_loading && charts_bundle.is_none() {
        render_explore_loading(ui, palette, "Loading charts...");
        return;
    }

    if let Some(ref err) = charts_error {
        if render_explore_error(ui, "Failed to load charts", err, palette) {
            state.charts_requested = true;
            stream_controller.load_deezer_charts(state.active_genre_id);
        }
    }

    let Some(ref bundle) = charts_bundle else {
        if charts_error.is_none()
            && !charts_loading
            && render_explore_empty(
                ui,
                palette,
                "No chart data loaded yet",
                "Click Refresh to load top tracks, albums, and artists.",
                Some("Refresh"),
            )
        {
            state.charts_requested = true;
            stream_controller.load_deezer_charts(state.active_genre_id);
        }
        return;
    };

    if bundle.tracks.is_empty()
        && bundle.albums.is_empty()
        && bundle.artists.is_empty()
        && bundle.playlists.is_empty()
        && bundle.new_releases.is_empty()
    {
        render_explore_empty(
            ui,
            palette,
            "No chart entries available for this genre",
            "Select another genre on the right to continue browsing.",
            None,
        );
        return;
    }

    let genre_label: Option<String> = stream_controller
        .deezer
        .genres
        .iter()
        .find(|g| g.id == bundle.genre_id && g.id != 0)
        .map(|g| g.name.clone());

    // 1. Full-Bleed Editorial Hero Banner
    if !bundle.tracks.is_empty() {
        render_hero_banner(
            ui,
            bundle,
            genre_label.as_deref(),
            stream_controller,
            player,
            palette,
            state,
            art_manager,
        );
    }

    // 2. Frameless Horizontal Cover Shelf (Top Albums)
    if !bundle.albums.is_empty() {
        render_top_albums_shelf(
            ui,
            &bundle.albums,
            theme,
            palette,
            art_manager,
            state,
            stream_controller,
        );
    }

    // 3. Responsive Two-Column Lower Split (>= 960 px & avail >= 680 px -> 56% / 44%, 24 px gutter)
    let screen_w = ui.ctx().screen_rect().width();
    let avail_w = ui.available_width();
    let is_two_col = screen_w >= 960.0 && avail_w >= 680.0;
    let genres = stream_controller.deezer.genres.clone();

    if is_two_col {
        let gutter = 24.0_f32;
        let left_w = ((avail_w - gutter) * 0.56).floor().max(260.0);
        let right_w = (avail_w - gutter - left_w).max(220.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(gutter, 0.0);

            ui.allocate_ui_with_layout(
                vec2(left_w, 0.0),
                Layout::top_down(egui::Align::Min),
                |ui| {
                    render_top_tracks_column(
                        ui,
                        bundle,
                        stream_controller,
                        player,
                        theme,
                        palette,
                        state,
                        art_manager,
                        playlists,
                    );
                },
            );

            ui.allocate_ui_with_layout(
                vec2(right_w, 0.0),
                Layout::top_down(egui::Align::Min),
                |ui| {
                    render_browse_right_column(
                        ui,
                        &genres,
                        &bundle.artists,
                        palette,
                        art_manager,
                        state,
                        stream_controller,
                    );
                },
            );
        });
    } else {
        render_top_tracks_column(
            ui,
            bundle,
            stream_controller,
            player,
            theme,
            palette,
            state,
            art_manager,
            playlists,
        );
        render_browse_right_column(
            ui,
            &genres,
            &bundle.artists,
            palette,
            art_manager,
            state,
            stream_controller,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_hero_banner(
    ui: &mut Ui,
    bundle: &ChartBundle,
    genre_label: Option<&str>,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
) {
    let hero_count = bundle.tracks.len().min(5);
    if hero_count == 0 {
        return;
    }
    state.hero_index %= hero_count;

    let hero_w = ui.available_width().max(260.0);
    let hero_h = 252.0_f32;
    let rounding = Rounding::same(12.0);
    let (hero_rect, _hero_hover_resp) = ui.allocate_exact_size(vec2(hero_w, hero_h), Sense::hover());
    let hero_clip = ui.clip_rect().intersect(hero_rect);

    // Gentle 7s carousel rotation outside tests, paused when pointer is anywhere over the hero card (including its buttons)
    if cfg!(not(test)) && hero_count > 1 && !ui.rect_contains_pointer(hero_rect) {
        let now = Instant::now();
        let elapsed = state
            .hero_last_advance
            .map(|t| now.saturating_duration_since(t))
            .unwrap_or_else(|| {
                state.hero_last_advance = Some(now);
                Duration::ZERO
            });
        if elapsed >= Duration::from_secs(7) {
            state.hero_index = (state.hero_index + 1) % hero_count;
            state.hero_last_advance = Some(now);
        }
    }

    let featured_idx = state.hero_index;
    let featured = &bundle.tracks[featured_idx];
    let context = format!("deezer:chart:{}", bundle.genre_id);

    // 1. Dark base fill
    ui.painter()
        .with_clip_rect(hero_clip)
        .rect_filled(hero_rect, rounding, palette.bg_sidebar);

    // 2. Right-side high-res cover backdrop cropped with aspect-preserving UVs
    let art_left = (hero_rect.max.x - hero_w * 0.64).max(hero_rect.min.x + 110.0);
    let art_rect = Rect::from_min_max(pos2(art_left, hero_rect.min.y), hero_rect.max);
    if ui.is_rect_visible(hero_rect) {
        if let Some(ref url) = featured.art_url {
            if !url.trim().is_empty() {
                if let Some(tex) = art_manager.get_or_load(ui.ctx(), url) {
                    let uv = cover_uv_for_rect(tex.size_vec2(), art_rect.size());
                    let img_ui = ui.painter().with_clip_rect(hero_clip);
                    let mut mesh = egui::Mesh::with_texture(tex.id());
                    mesh.add_rect_with_uv(art_rect, uv, Color32::from_rgb(255, 255, 255));
                    img_ui.add(egui::Shape::mesh(mesh));
                }
            }
        }
    }

    // 3. Multi-stop horizontal + vertical gradient scrims into palette.bg_sidebar
    let bg = palette.bg_sidebar;
    let rgba = |a: u8| Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), a);
    paint_horizontal_gradient(
        ui,
        hero_rect,
        &[
            (0.0, bg),
            (0.35, rgba(252)),
            (0.50, rgba(220)),
            (0.66, rgba(152)),
            (0.84, rgba(72)),
            (1.0, rgba(38)),
        ],
    );
    let bottom_scrim = Rect::from_min_max(
        pos2(hero_rect.left(), (hero_rect.bottom() - 96.0).max(hero_rect.top())),
        hero_rect.max,
    );
    paint_vertical_gradient(ui, bottom_scrim, rgba(0), rgba(224));

    // Mask corner pixels cleanly to 12px rounding
    ui.painter().with_clip_rect(hero_clip).rect_stroke(
        hero_rect.expand(1.5),
        rounding,
        Stroke::new(3.0_f32, palette.bg_center),
    );
    ui.painter()
        .with_clip_rect(hero_clip)
        .rect_stroke(hero_rect, rounding, Stroke::new(1.0_f32, palette.seam));

    // 4. Left Editorial Copy & Action Buttons
    let content_rect = Rect::from_min_max(
        pos2(hero_rect.min.x + 28.0, hero_rect.min.y + 26.0),
        pos2(
            (hero_rect.max.x - 52.0).min(hero_rect.min.x + hero_w * 0.64),
            hero_rect.max.y - 24.0,
        ),
    );
    overlay_ui(
        ui,
        content_rect,
        Layout::top_down(egui::Align::Min),
        |cui| {
            let overline = match genre_label {
                Some(g) => format!("FEATURED · {}", g.to_uppercase()),
                None => "FEATURED".to_string(),
            };
            cui.label(
                RichText::new(overline)
                    .size(10.5)
                    .color(palette.text_muted)
                    .strong(),
            );
            cui.add_space(6.0);

            // Title block bounded so long/CJK titles never push actions off-card
            let title_str = featured.display_title();
            let title_h = 74.0_f32.min((content_rect.max.y - 68.0 - cui.cursor().min.y).max(28.0));
            let title_box =
                Rect::from_min_size(cui.cursor().min, vec2(content_rect.width(), title_h));
            let (allocated_title, _) = cui.allocate_exact_size(title_box.size(), Sense::hover());
            overlay_ui(
                cui,
                allocated_title,
                Layout::top_down(egui::Align::Min),
                |tui| {
                    tui.add(
                        egui::Label::new(
                            RichText::new(title_str)
                                .size(27.0)
                                .color(palette.text_primary)
                                .strong(),
                        )
                        .wrap(),
                    )
                    .on_hover_text(title_str);
                },
            );

            cui.add_space(6.0);
            cui.add(
                egui::Label::new(
                    RichText::new(featured.display_artist())
                        .size(14.0)
                        .color(palette.text_secondary),
                )
                .truncate(),
            )
            .on_hover_text(featured.display_artist());

            let actions_rect = Rect::from_min_max(
                pos2(content_rect.min.x, (content_rect.max.y - 34.0).max(content_rect.min.y)),
                content_rect.max,
            );
            overlay_ui(
                cui,
                actions_rect,
                Layout::left_to_right(egui::Align::Center),
                |aui| {
                    aui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                    if accent_pill_button(aui, "Play", Some(Icon::Play), palette).clicked() {
                        play_deezer_queue_and_prefetch(
                            player,
                            stream_controller,
                            context.clone(),
                            &bundle.tracks,
                            featured_idx,
                        );
                    }
                    if ghost_pill_button(aui, "Queue", Some(Icon::Plus), palette).clicked() {
                        player.enqueue_track(featured.to_track(), true);
                        state.status_msg = Some((
                            format!("Queued '{}' next", featured.display_title()),
                            false,
                        ));
                    }
                },
            );
        },
    );

    // 5. Far-right Vertical Carousel Pagination Dots
    if hero_count > 1 {
        let dot_strip_h = hero_count as f32 * 14.0 + 14.0;
        let strip_top = hero_rect.center().y - dot_strip_h * 0.5;
        let strip_rect = Rect::from_min_max(
            pos2(hero_rect.max.x - 28.0, strip_top),
            pos2(hero_rect.max.x - 10.0, strip_top + dot_strip_h),
        );
        overlay_ui(
            ui,
            strip_rect,
            Layout::top_down(egui::Align::Center),
            |dui| {
                dui.spacing_mut().item_spacing = vec2(0.0, 6.0);
                for i in 0..hero_count {
                    let active = i == featured_idx;
                    let sz = if active { vec2(6.0, 18.0) } else { vec2(6.0, 6.0) };
                    let (r, resp) = dui.allocate_exact_size(vec2(14.0, sz.y + 4.0), Sense::click());
                    if resp.hovered() {
                        dui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let dot_r = Rect::from_center_size(r.center(), sz);
                    let dot_col = if active {
                        palette.accent
                    } else if resp.hovered() {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 190)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 95)
                    };
                    dui.painter().rect_filled(dot_r, Rounding::same(3.0), dot_col);
                    if resp.clicked() {
                        state.hero_index = i;
                        state.hero_last_advance = Some(Instant::now());
                    }
                }
            },
        );
    }
}

fn render_top_albums_shelf(
    ui: &mut Ui,
    albums: &[DeezerAlbumSummary],
    theme: &Theme,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    let avail_w = ui.available_width().max(180.0);
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_ascii_section_header(
                    ui,
                    "01",
                    "TOP ALBUMS",
                    13.0,
                    palette.text_primary,
                    ap,
                );
            } else {
                ui.label(
                    RichText::new("CHARTS")
                        .size(10.0)
                        .color(palette.text_muted)
                        .strong(),
                );
                ui.label(
                    RichText::new("Top Albums")
                        .size(18.0)
                        .color(palette.text_primary)
                        .strong(),
                );
            }
        });

        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            if icon_circle_button(ui, Icon::ChevronRight, palette, "Scroll right").clicked() {
                state.albums_scroll_target = Some(state.albums_scroll_offset + 328.0);
            }
            if icon_circle_button(ui, Icon::ChevronLeft, palette, "Scroll left").clicked() {
                state.albums_scroll_target = Some((state.albums_scroll_offset - 328.0).max(0.0));
            }
        });
    });

    let shelf_h = 200.0_f32;
    let shelf_bounds =
        Rect::from_min_size(ui.cursor().min, vec2(avail_w, shelf_h + 6.0)).intersect(ui.clip_rect());

    ui.allocate_ui_with_layout(
        vec2(avail_w, shelf_h),
        Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_clip_rect(shelf_bounds);
            let mut scroll = ScrollArea::horizontal()
                .id_salt("explore_top_albums_shelf")
                .max_width(avail_w)
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            if let Some(target) = state.albums_scroll_target.take() {
                scroll = scroll.horizontal_scroll_offset(target.max(0.0));
            }
            let out = scroll.show(ui, |ui| {
                ui.set_clip_rect(shelf_bounds);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(16.0, 0.0);
                    for alb in albums {
                        render_frameless_album_tile(
                            ui,
                            alb,
                            148.0,
                            palette,
                            art_manager,
                            state,
                            stream_controller,
                        );
                    }
                });
            });
            state.albums_scroll_offset = out.state.offset.x.max(0.0);
        },
    );
}

fn format_album_discog_subtitle(alb: &DeezerAlbumSummary) -> String {
    let year = alb
        .release_date
        .as_deref()
        .and_then(|d| d.split('-').next())
        .map(str::trim)
        .filter(|y| y.len() == 4);
    let kind = alb.record_type.as_deref().and_then(|rt| {
        let lower = rt.trim().to_lowercase();
        match lower.as_str() {
            "" => None,
            "album" => Some("Album".to_string()),
            "ep" => Some("EP".to_string()),
            "single" => Some("Single".to_string()),
            "compile" | "compilation" => Some("Compilation".to_string()),
            other => {
                let mut chars = other.chars();
                chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
            }
        }
    });
    match (year, kind) {
        (Some(y), Some(k)) => format!("{y} · {k}"),
        (Some(y), None) => y.to_string(),
        (None, Some(k)) => k,
        (None, None) => {
            if let Some(n) = alb.track_count {
                if n == 1 {
                    "1 track".to_string()
                } else {
                    format!("{n} tracks")
                }
            } else if !alb.artist.trim().is_empty() {
                alb.artist.clone()
            } else {
                "Release".to_string()
            }
        }
    }
}

fn render_frameless_album_tile(
    ui: &mut Ui,
    alb: &DeezerAlbumSummary,
    card_size: f32,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    render_frameless_album_tile_with_meta(
        ui,
        alb,
        card_size,
        None,
        None,
        palette,
        art_manager,
        state,
        stream_controller,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_frameless_album_tile_with_meta(
    ui: &mut Ui,
    alb: &DeezerAlbumSummary,
    card_size: f32,
    subtitle_override: Option<String>,
    parent_artist_id: Option<u64>,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    let title = if alb.title.trim().is_empty() {
        "Unknown Album"
    } else {
        &alb.title
    };
    let default_artist = if alb.artist.trim().is_empty() {
        "Unknown Artist"
    } else {
        &alb.artist
    };
    let subtitle_text = subtitle_override.unwrap_or_else(|| default_artist.to_string());

    let tile_h = card_size + 46.0;
    let mut hovered_art_rect: Option<Rect> = None;
    ui.allocate_ui_with_layout(
        vec2(card_size, tile_h),
        Layout::top_down(egui::Align::Min),
        |tui| {
            tui.set_clip_rect(tui.clip_rect().intersect(tui.max_rect()));
            tui.spacing_mut().item_spacing = vec2(0.0, 6.0);

            let (art_rect, resp) =
                tui.allocate_exact_size(egui::Vec2::splat(card_size), Sense::click());
            if resp.hovered() {
                tui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }

            let rounding = Rounding::same(8.0);
            paint_cover_art_cropped(
                tui,
                art_rect,
                alb.cover_url.as_deref(),
                art_manager,
                false,
                Icon::Disc,
                rounding,
                palette,
            );

            if resp.hovered() {
                tui.painter().rect_filled(
                    art_rect,
                    rounding,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 92),
                );
                let play_c = pos2(art_rect.max.x - 22.0, art_rect.max.y - 22.0);
                tui.painter().circle_filled(play_c, 16.0, palette.accent);
                let ic_rect = Rect::from_center_size(pos2(play_c.x + 1.0, play_c.y), vec2(13.0, 13.0));
                paint_icon(
                    tui.painter(),
                    Icon::Play,
                    ic_rect,
                    contrast_text_for(palette.accent),
                );
                hovered_art_rect = Some(art_rect);
            }

            tui.allocate_ui_with_layout(
                vec2(card_size, 36.0),
                Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(title)
                                .size(13.0)
                                .color(palette.text_primary)
                                .strong(),
                        )
                        .truncate(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&subtitle_text)
                                .size(12.0)
                                .color(palette.text_muted),
                        )
                        .truncate(),
                    );
                },
            );

            if resp
                .on_hover_text(format!("{title} — {subtitle_text}"))
                .clicked()
            {
                state.parent_artist_id = parent_artist_id;
                state.drilldown = Some(ExploreDrilldown::Album(alb.id));
                stream_controller.load_deezer_album(alb.id);
            }
        },
    );

    if let Some(art_rect) = hovered_art_rect {
        if crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle {
            let bracket_pal = crate::ui::ascii::AsciiPalette::from_bento_palette(palette);
            crate::ui::ascii::paint_corner_brackets_with_offset(
                ui.painter(),
                art_rect,
                &bracket_pal,
                4.0,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_top_tracks_column(
    ui: &mut Ui,
    bundle: &ChartBundle,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    const TOP_TRACKS_COLLAPSED: usize = 12;
    let context = format!("deezer:chart:{}", bundle.genre_id);

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 22.0);

        // 1. Top Tracks (12 visible by default + quiet inline toggle to 20)
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                if crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle {
                    let ap = crate::ui::ascii::AsciiPalette::from_theme(theme);
                    crate::ui::ascii::paint_ascii_section_header(
                        ui,
                        "02",
                        "TOP TRACKS",
                        13.0,
                        palette.text_primary,
                        &ap,
                    );
                } else {
                    ui.label(
                        RichText::new("Top Tracks")
                            .size(18.0)
                            .color(palette.text_primary)
                            .strong(),
                    );
                }

                if !bundle.tracks.is_empty() {
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                        if inline_action_button(ui, "Save", Icon::Playlist, palette).clicked() {
                            let genre_name = stream_controller
                                .deezer
                                .genres
                                .iter()
                                .find(|g| g.id == bundle.genre_id && g.id != 0)
                                .map(|g| g.name.as_str());
                            let pl_name = match genre_name {
                                Some(g) => format!("Deezer {g} Charts"),
                                None => "Deezer Top Charts".to_string(),
                            };
                            stream_controller
                                .save_imported_playlist(pl_name, bundle.tracks.clone());
                        }
                        if inline_action_button(ui, "Shuffle", Icon::Shuffle, palette).clicked() {
                            player.set_shuffle(true);
                            play_deezer_queue_and_prefetch(
                                player,
                                stream_controller,
                                context.clone(),
                                &bundle.tracks,
                                0,
                            );
                        }
                        if inline_action_button(ui, "Play All", Icon::Play, palette).clicked() {
                            play_deezer_queue_and_prefetch(
                                player,
                                stream_controller,
                                context.clone(),
                                &bundle.tracks,
                                0,
                            );
                        }
                        render_batch_download_action_inner(
                            ui,
                            &bundle.tracks,
                            &state.download_index,
                            stream_controller,
                            palette,
                            true,
                        );
                    });
                }
            });

            if bundle.tracks.is_empty() {
                ui.label(
                    RichText::new("No chart tracks returned.")
                        .size(12.5)
                        .color(palette.text_muted),
                );
            } else {
                let total_tracks = bundle.tracks.len();
                let show_count = if state.tracks_expanded {
                    total_tracks
                } else {
                    total_tracks.min(TOP_TRACKS_COLLAPSED)
                };
                render_stream_track_list(
                    ui,
                    &context,
                    &bundle.tracks[..show_count],
                    player,
                    stream_controller,
                    state,
                    theme,
                    palette,
                    art_manager,
                    playlists,
                );

                if total_tracks > TOP_TRACKS_COLLAPSED {
                    let toggle_label = if state.tracks_expanded {
                        "Show less".to_string()
                    } else {
                        format!("Show all ({total_tracks})")
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(&toggle_label)
                                    .size(12.0)
                                    .color(palette.text_muted),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE),
                        );
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            state.tracks_expanded = !state.tracks_expanded;
                        }
                    });
                }
            }
        });

        // 2. Curated Playlists (2-column grid of up to 6 horizontal mini-cards)
        if !bundle.playlists.is_empty() {
            render_curated_playlists_grid(
                ui,
                &bundle.playlists,
                palette,
                art_manager,
                state,
                stream_controller,
            );
        }

        // 3. New Releases (4-column frameless square cover row, when non-empty)
        if !bundle.new_releases.is_empty() {
            render_new_releases_row(
                ui,
                &bundle.new_releases,
                palette,
                art_manager,
                state,
                stream_controller,
            );
        }
    });
}

fn render_curated_playlists_grid(
    ui: &mut Ui,
    playlists: &[DeezerPlaylist],
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    let displayed = &playlists[..playlists.len().min(6)];
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 12.0);
        ui.label(
            RichText::new("Curated Playlists")
                .size(18.0)
                .color(palette.text_primary)
                .strong(),
        );

        let avail_w = ui.available_width().max(180.0);
        let spacing = 12.0_f32;
        let cols = if avail_w >= 360.0 { 2 } else { 1 };
        let card_w = ((avail_w - spacing * (cols as f32 - 1.0)) / cols as f32).max(160.0);
        let card_h = 68.0_f32;
        let cover_side = 56.0_f32;
        let pad = 6.0_f32;
        let rounding = Rounding::same(8.0);

        for chunk in displayed.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(spacing, 0.0);
                for pl in chunk {
                    let title = if pl.title.trim().is_empty() {
                        "Untitled Playlist"
                    } else {
                        pl.title.trim()
                    };
                    let subtitle = if pl.nb_tracks > 0 {
                        format!("{} tracks", pl.nb_tracks)
                    } else {
                        pl.creator_name
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("Curated mix")
                            .to_string()
                    };
                    let tooltip = match pl.creator_name.as_deref().filter(|s| !s.trim().is_empty())
                    {
                        Some(c) if pl.nb_tracks > 0 => {
                            format!("{title} — {c} ({} tracks)", pl.nb_tracks)
                        }
                        Some(c) => format!("{title} — {c}"),
                        None => format!("{title} ({subtitle})"),
                    };

                    let (rect, resp) = ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }

                    let fill = if resp.hovered() {
                        palette.bg_card_hover
                    } else {
                        palette.bg_card
                    };
                    let border = if resp.hovered() {
                        palette.accent
                    } else {
                        palette.seam
                    };
                    ui.painter().rect_filled(rect, rounding, fill);
                    ui.painter()
                        .rect_stroke(rect, rounding, Stroke::new(1.0_f32, border));

                    let inner = rect.shrink2(vec2(pad + 2.0, pad));
                    overlay_ui(
                        ui,
                        inner,
                        Layout::left_to_right(egui::Align::Center),
                        |cui| {
                            cui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                            let (cover_rect, _) = cui.allocate_exact_size(
                                egui::Vec2::splat(cover_side),
                                Sense::hover(),
                            );
                            paint_cover_art_cropped(
                                cui,
                                cover_rect,
                                pl.picture_url.as_deref(),
                                art_manager,
                                false,
                                Icon::Playlist,
                                Rounding::same(6.0),
                                palette,
                            );

                            let text_w = cui.available_width().max(40.0);
                            cui.allocate_ui_with_layout(
                                vec2(text_w, cover_side),
                                Layout::top_down(egui::Align::Min),
                                |tui| {
                                    tui.set_clip_rect(tui.clip_rect().intersect(tui.max_rect()));
                                    tui.spacing_mut().item_spacing = vec2(0.0, 3.0);
                                    tui.add_space(6.0);
                                    tui.add(
                                        egui::Label::new(
                                            RichText::new(title)
                                                .size(13.0)
                                                .color(palette.text_primary)
                                                .strong(),
                                        )
                                        .truncate(),
                                    );
                                    tui.add(
                                        egui::Label::new(
                                            RichText::new(&subtitle)
                                                .size(11.5)
                                                .color(palette.text_muted),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        },
                    );

                    if resp.on_hover_text(tooltip).clicked() {
                        state.drilldown = Some(ExploreDrilldown::Playlist(pl.id));
                        stream_controller.load_deezer_playlist(pl.id, Some(pl.clone()));
                    }
                }
            });
            ui.add_space(10.0);
        }
    });
}

fn render_new_releases_row(
    ui: &mut Ui,
    releases: &[DeezerAlbumSummary],
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    let displayed = &releases[..releases.len().min(4)];
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 12.0);
        ui.label(
            RichText::new("New Releases")
                .size(18.0)
                .color(palette.text_primary)
                .strong(),
        );

        let avail_w = ui.available_width().max(160.0);
        let spacing = 12.0_f32;
        let cols = if avail_w >= 320.0 { 4 } else { 2 };
        let card_size =
            ((avail_w - spacing * (cols as f32 - 1.0)) / cols as f32).clamp(68.0, 152.0);

        for chunk in displayed.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(spacing, 12.0);
                for alb in chunk {
                    render_frameless_album_tile(
                        ui,
                        alb,
                        card_size,
                        palette,
                        art_manager,
                        state,
                        stream_controller,
                    );
                }
            });
            ui.add_space(4.0);
        }
    });
}

fn render_browse_right_column(
    ui: &mut Ui,
    genres: &[GenreItem],
    artists: &[DeezerArtistSummary],
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 18.0);

        render_browse_genres_grid(ui, genres, palette, state, stream_controller);

        if !artists.is_empty() {
            render_artist_cards_section(
                ui,
                "Top Artists",
                artists,
                true,
                palette,
                art_manager,
                state,
                stream_controller,
            );
        }
    });
}

fn render_browse_genres_grid(
    ui: &mut Ui,
    genres: &[GenreItem],
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    // Muted dark-compatible gradient tones (blended subtly onto palette.bg_card)
    const GENRE_TONES: [Color32; 6] = [
        Color32::from_rgb(122, 82, 168),
        Color32::from_rgb(66, 108, 152),
        Color32::from_rgb(154, 72, 86),
        Color32::from_rgb(56, 128, 122),
        Color32::from_rgb(152, 110, 62),
        Color32::from_rgb(76, 122, 92),
    ];

    const GENRES_COLLAPSED: usize = 8;

    let all_genres: Vec<&GenreItem> = genres
        .iter()
        .filter(|g| g.id != 0 && !g.name.trim().is_empty())
        .collect();
    let total_genres = all_genres.len();
    let visible_count = if state.genres_expanded {
        total_genres
    } else {
        total_genres.min(GENRES_COLLAPSED)
    };
    let visible_genres = &all_genres[..visible_count];

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Browse Genres")
                    .size(18.0)
                    .color(palette.text_primary)
                    .strong(),
            );
            if total_genres > GENRES_COLLAPSED || state.active_genre_id != 0 {
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    if total_genres > GENRES_COLLAPSED {
                        let lbl = if state.genres_expanded {
                            "Less"
                        } else {
                            "All genres"
                        };
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(lbl).size(12.0).color(palette.text_muted),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE),
                        );
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            state.genres_expanded = !state.genres_expanded;
                        }
                    }
                    if state.active_genre_id != 0 {
                        let fg = readable_accent_fg(palette.accent, palette.bg_center);
                        let resp = ui.add(
                            egui::Button::new(RichText::new("All").size(12.0).color(fg).strong())
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE),
                        );
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            state.active_genre_id = 0;
                            state.hero_index = 0;
                            state.charts_requested = true;
                            stream_controller.load_deezer_charts(0);
                        }
                    }
                });
            }
        });

        if visible_genres.is_empty() {
            ui.label(
                RichText::new("Genres will appear here once loaded.")
                    .size(12.5)
                    .color(palette.text_muted),
            );
            return;
        }

        let avail_w = ui.available_width().max(160.0);
        let spacing = 10.0_f32;
        let cols = if avail_w >= 260.0 { 2 } else { 1 };
        let card_w = ((avail_w - spacing * (cols as f32 - 1.0)) / cols as f32).max(110.0);
        let card_h = 72.0_f32;
        let rounding = Rounding::same(10.0);

        let mut picked_genre: Option<u64> = None;
        for (row_idx, chunk) in visible_genres.chunks(cols).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(spacing, spacing);
                for (col_idx, genre) in chunk.iter().enumerate() {
                    let tone = GENRE_TONES[(row_idx * cols + col_idx) % GENRE_TONES.len()];
                    let is_active = state.active_genre_id == genre.id;
                    let (rect, resp) = ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }

                    let tint_strength = if is_active || resp.hovered() { 0.30 } else { 0.20 };
                    let left_col = blend_rgb(palette.bg_card, tone, tint_strength * 0.65);
                    let right_col = blend_rgb(palette.bg_card, tone, tint_strength);
                    ui.painter().rect_filled(rect, rounding, left_col);
                    paint_horizontal_gradient(ui, rect, &[(0.0, left_col), (1.0, right_col)]);
                    ui.painter().rect_stroke(
                        rect.expand(1.0),
                        rounding,
                        Stroke::new(2.0_f32, palette.bg_center),
                    );
                    ui.painter().rect_stroke(
                        rect,
                        rounding,
                        Stroke::new(
                            if is_active { 1.5_f32 } else { 1.0_f32 },
                            if is_active { palette.accent } else { palette.seam },
                        ),
                    );

                    if is_active {
                        ui.painter().circle_filled(
                            pos2(rect.max.x - 12.0, rect.min.y + 12.0),
                            3.5,
                            palette.accent,
                        );
                    }

                    let label_rect = Rect::from_min_max(
                        pos2(rect.min.x + 12.0, rect.max.y - 30.0),
                        pos2(rect.max.x - 10.0, rect.max.y - 10.0),
                    );
                    overlay_ui(
                        ui,
                        label_rect,
                        Layout::left_to_right(egui::Align::Max),
                        |lui| {
                            lui.add(
                                egui::Label::new(
                                    RichText::new(&genre.name)
                                        .size(13.0)
                                        .color(palette.text_primary)
                                        .strong(),
                                )
                                .truncate(),
                            );
                        },
                    );

                    if resp.on_hover_text(&genre.name).clicked() {
                        picked_genre = Some(if is_active { 0 } else { genre.id });
                    }
                }
            });
            ui.add_space(6.0);
        }

        if let Some(next_id) = picked_genre {
            state.active_genre_id = next_id;
            state.hero_index = 0;
            state.charts_requested = true;
            stream_controller.load_deezer_charts(next_id);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_search_tab(
    ui: &mut Ui,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let search_loading = stream_controller.deezer.search_loading;
    let search_error = stream_controller.deezer.search_error.clone();
    let search_bundle = stream_controller.deezer.search.clone();

    if search_loading {
        render_explore_loading(ui, palette, "Searching catalog...");
        return;
    }

    if let Some(ref err) = search_error {
        if render_explore_error(ui, "Search failed", err, palette) {
            let q = state.explore_search_input.trim().to_string();
            if !q.is_empty() {
                stream_controller.search_deezer(&q);
            }
        }
        return;
    }

    if let Some(ref bundle) = search_bundle {
        render_search_bundle_sections(
            ui,
            bundle,
            stream_controller,
            player,
            theme,
            palette,
            state,
            art_manager,
            playlists,
        );
    } else {
        render_explore_empty(
            ui,
            palette,
            "Search catalog",
            "Type an artist, album, or track above and press Enter.",
            None,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_search_bundle_sections(
    ui: &mut Ui,
    bundle: &DeezerSearchBundle,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    if bundle.tracks.is_empty() && bundle.albums.is_empty() && bundle.artists.is_empty() {
        render_explore_empty(
            ui,
            palette,
            &format!("No results for \"{}\"", truncate_str(&bundle.query, 40)),
            "Check your spelling or try a broader artist/song query.",
            None,
        );
        return;
    }

    if !bundle.tracks.is_empty() {
        let context = format!("deezer:search:{}", bundle.query);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 10.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Tracks matching \"{}\"", bundle.query))
                            .size(18.0)
                            .color(palette.text_primary)
                            .strong(),
                    )
                    .truncate(),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if inline_action_button(ui, "Play All", Icon::Play, palette).clicked() {
                        play_deezer_queue_and_prefetch(
                            player,
                            stream_controller,
                            context.clone(),
                            &bundle.tracks,
                            0,
                        );
                    }
                });
            });

            render_stream_track_list(
                ui,
                &context,
                &bundle.tracks,
                player,
                stream_controller,
                state,
                theme,
                palette,
                art_manager,
                playlists,
            );
        });
    }

    if !bundle.albums.is_empty() {
        render_album_cards_section(
            ui,
            "Albums",
            &bundle.albums,
            palette,
            art_manager,
            state,
            stream_controller,
        );
    }

    if !bundle.artists.is_empty() {
        render_artist_cards_section(
            ui,
            "Artists",
            &bundle.artists,
            false,
            palette,
            art_manager,
            state,
            stream_controller,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_drilldown_view(
    ui: &mut Ui,
    drilldown: ExploreDrilldown,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    ui.horizontal(|ui| {
        if ghost_pill_button(ui, "Back", Some(Icon::ChevronLeft), palette).clicked() {
            if matches!(drilldown, ExploreDrilldown::Album(_)) {
                if let Some(artist_id) = state.parent_artist_id.take() {
                    state.drilldown = Some(ExploreDrilldown::Artist(artist_id));
                    if stream_controller
                        .deezer
                        .artist_detail
                        .as_ref()
                        .is_none_or(|d| d.artist.id != artist_id)
                    {
                        stream_controller.load_deezer_artist(artist_id);
                    }
                    return;
                }
            }
            state.parent_artist_id = None;
            state.drilldown = None;
        }
    });

    if stream_controller.deezer.drilldown_loading {
        let msg = match drilldown {
            ExploreDrilldown::Album(_) => "Loading album tracklist...",
            ExploreDrilldown::Artist(_) => "Loading artist top tracks...",
            ExploreDrilldown::Playlist(_) => "Loading playlist tracks...",
        };
        render_explore_loading(ui, palette, msg);
        return;
    }

    if let Some(ref err) = stream_controller.deezer.drilldown_error.clone() {
        if render_explore_error(ui, "Failed to load details", err, palette) {
            match drilldown {
                ExploreDrilldown::Album(id) => stream_controller.load_deezer_album(id),
                ExploreDrilldown::Artist(id) => stream_controller.load_deezer_artist(id),
                ExploreDrilldown::Playlist(id) => {
                    let hint = stream_controller
                        .deezer
                        .charts
                        .as_ref()
                        .and_then(|c| c.playlists.iter().find(|p| p.id == id).cloned());
                    stream_controller.load_deezer_playlist(id, hint);
                }
            }
        }
        return;
    }

    match drilldown {
        ExploreDrilldown::Album(album_id) => {
            if let Some(ref detail) = stream_controller.deezer.album_detail.clone() {
                if detail.album.id == album_id {
                    render_album_detail(
                        ui,
                        detail,
                        stream_controller,
                        player,
                        theme,
                        palette,
                        state,
                        art_manager,
                        playlists,
                    );
                } else {
                    render_explore_loading(ui, palette, "Loading album...");
                }
            } else {
                render_explore_loading(ui, palette, "Loading album...");
            }
        }
        ExploreDrilldown::Artist(artist_id) => {
            if let Some(ref detail) = stream_controller.deezer.artist_detail.clone() {
                if detail.artist.id == artist_id {
                    render_artist_detail(
                        ui,
                        detail,
                        stream_controller,
                        player,
                        theme,
                        palette,
                        state,
                        art_manager,
                        playlists,
                    );
                } else {
                    render_explore_loading(ui, palette, "Loading artist...");
                }
            } else {
                render_explore_loading(ui, palette, "Loading artist...");
            }
        }
        ExploreDrilldown::Playlist(playlist_id) => {
            if let Some(ref detail) = stream_controller.deezer.playlist_detail.clone() {
                if detail.playlist.id == playlist_id {
                    render_playlist_detail(
                        ui,
                        detail,
                        stream_controller,
                        player,
                        theme,
                        palette,
                        state,
                        art_manager,
                        playlists,
                    );
                } else {
                    render_explore_loading(ui, palette, "Loading playlist...");
                }
            } else {
                render_explore_loading(ui, palette, "Loading playlist...");
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_collection_detail_view(
    ui: &mut Ui,
    context: &str,
    overline: &str,
    title_text: &str,
    subtitle: &str,
    cover_url: Option<&str>,
    fallback_icon: Icon,
    empty_heading: &str,
    empty_body: &str,
    tracks: &[StreamTrack],
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 14.0);
        if ascii_pal.is_some() {
            ui.add_space(4.0);
        }

        ui.horizontal(|ui| {
            if ascii_pal.is_some() {
                ui.add_space(4.0);
            }
            let (cover_rect, _) = ui.allocate_exact_size(egui::Vec2::splat(112.0), Sense::hover());
            paint_cover_art_cropped(
                ui,
                cover_rect,
                cover_url,
                art_manager,
                true,
                fallback_icon,
                Rounding::same(10.0),
                palette,
            );
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_corner_brackets(ui.painter(), cover_rect, ap);
            }
            ui.add_space(16.0);

            ui.vertical(|meta| {
                meta.spacing_mut().item_spacing = vec2(0.0, 4.0);
                if let Some(ref ap) = ascii_pal {
                    meta.label(
                        RichText::new(format!("{} // {} TRACKS", overline.to_uppercase(), tracks.len()))
                            .font(FontId::monospace(10.5))
                            .color(ap.index_prefix)
                            .strong(),
                    );
                } else {
                    meta.label(
                        RichText::new(overline)
                            .size(10.5)
                            .color(palette.text_muted)
                            .strong(),
                    );
                }
                meta.add(
                    egui::Label::new(
                        RichText::new(title_text)
                            .size(23.0)
                            .color(palette.text_primary)
                            .strong(),
                    )
                    .truncate(),
                )
                .on_hover_text(title_text);
                meta.add(
                    egui::Label::new(
                        RichText::new(subtitle)
                            .size(13.0)
                            .color(palette.text_secondary),
                    )
                    .truncate(),
                );

                meta.add_space(8.0);
                meta.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                    if accent_pill_button(ui, "Play All", Some(Icon::Play), palette).clicked()
                        && !tracks.is_empty()
                    {
                        play_deezer_queue_and_prefetch(
                            player,
                            stream_controller,
                            context.to_string(),
                            tracks,
                            0,
                        );
                    }
                    if ghost_pill_button(ui, "Shuffle", Some(Icon::Shuffle), palette).clicked()
                        && !tracks.is_empty()
                    {
                        player.set_shuffle(true);
                        play_deezer_queue_and_prefetch(
                            player,
                            stream_controller,
                            context.to_string(),
                            tracks,
                            0,
                        );
                    }
                    if ghost_pill_button(ui, "Save Playlist", Some(Icon::Playlist), palette)
                        .clicked()
                        && !tracks.is_empty()
                    {
                        stream_controller
                            .save_imported_playlist(title_text.to_string(), tracks.to_vec());
                    }
                    render_batch_download_action(
                        ui,
                        tracks,
                        &state.download_index,
                        stream_controller,
                        palette,
                    );
                });
            });
        });

        if ascii_pal.is_some() {
            crate::ui::ascii::paint_detail_seam_divider(ui, theme);
        }

        if tracks.is_empty() {
            render_explore_empty(ui, palette, empty_heading, empty_body, None);
        } else {
            render_stream_track_list(
                ui,
                context,
                tracks,
                player,
                stream_controller,
                state,
                theme,
                palette,
                art_manager,
                playlists,
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_album_detail(
    ui: &mut Ui,
    detail: &DeezerAlbumDetail,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let context = format!("deezer:album:{}", detail.album.id);
    let title_text = if detail.album.title.trim().is_empty() {
        "Unknown Album"
    } else {
        &detail.album.title
    };
    let artist_text = if detail.album.artist.trim().is_empty() {
        "Unknown Artist"
    } else {
        &detail.album.artist
    };
    let subtitle = format!("{artist_text} · {} tracks", detail.tracks.len());
    render_collection_detail_view(
        ui,
        &context,
        "ALBUM",
        title_text,
        &subtitle,
        detail.album.cover_url.as_deref(),
        Icon::Disc,
        "No tracks returned for this album",
        "Deezer returned an empty tracklist for this album.",
        &detail.tracks,
        stream_controller,
        player,
        theme,
        palette,
        state,
        art_manager,
        playlists,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_playlist_detail(
    ui: &mut Ui,
    detail: &DeezerPlaylistDetail,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let context = format!("deezer:playlist:{}", detail.playlist.id);
    let title_text = if detail.playlist.title.trim().is_empty() {
        "Untitled Playlist"
    } else {
        &detail.playlist.title
    };
    let subtitle = match detail
        .playlist
        .creator_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        Some(creator) => format!("{creator} · {} tracks", detail.tracks.len()),
        None => format!("{} tracks", detail.tracks.len()),
    };
    render_collection_detail_view(
        ui,
        &context,
        "CURATED PLAYLIST",
        title_text,
        &subtitle,
        detail.playlist.picture_url.as_deref(),
        Icon::Playlist,
        "No tracks returned for this playlist",
        "Deezer returned an empty tracklist for this playlist.",
        &detail.tracks,
        stream_controller,
        player,
        theme,
        palette,
        state,
        art_manager,
        playlists,
    );
}

fn format_loaded_count_label(loaded: usize, total: Option<u32>, noun: &str) -> String {
    match total {
        Some(tot) if (tot as usize) > loaded => format!("{loaded} of {tot} {noun}"),
        _ => format!("{loaded} {noun}"),
    }
}

fn render_pagination_footer_button(
    ui: &mut Ui,
    loading: bool,
    idle_label: &str,
    palette: &BentoPalette,
) -> bool {
    let mut clicked = false;
    ui.add_space(6.0);
    ui.vertical_centered(|ui| {
        if loading {
            let galley = ui.painter().layout_no_wrap(
                "Loading...".to_string(),
                FontId::proportional(12.5),
                palette.text_muted,
            );
            let desired = vec2(galley.size().x + 30.0, 31.0);
            let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
            ui.painter()
                .rect_filled(rect, Rounding::same(15.5), palette.bg_card);
            ui.painter().rect_stroke(
                rect,
                Rounding::same(15.5),
                Stroke::new(1.0_f32, palette.seam),
            );
            ui.painter().galley(
                pos2(rect.min.x + 15.0, rect.center().y - galley.size().y * 0.5),
                galley,
                palette.text_muted,
            );
        } else if ghost_pill_button(ui, idle_label, Some(Icon::ChevronDown), palette).clicked() {
            clicked = true;
        }
    });
    clicked
}

#[allow(clippy::too_many_arguments)]
fn render_artist_albums_grid(
    ui: &mut Ui,
    artist_id: u64,
    albums: &[DeezerAlbumSummary],
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    let clip_avail = if ui.clip_rect().max.x.is_finite() {
        (ui.clip_rect().max.x - ui.cursor().min.x - 10.0).max(160.0)
    } else {
        ui.available_width()
    };
    let avail_w = ui.available_width().min(clip_avail).max(160.0);
    let spacing = 16.0_f32;
    let card_w = 148.0_f32.min(avail_w);
    let cols = ((avail_w + spacing) / (card_w + spacing))
        .floor()
        .max(1.0) as usize;

    for chunk in albums.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(spacing, 16.0);
            for alb in chunk {
                let subtitle = format_album_discog_subtitle(alb);
                render_frameless_album_tile_with_meta(
                    ui,
                    alb,
                    card_w,
                    Some(subtitle),
                    Some(artist_id),
                    palette,
                    art_manager,
                    state,
                    stream_controller,
                );
            }
        });
        ui.add_space(4.0);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_artist_detail(
    ui: &mut Ui,
    detail: &DeezerArtistDetail,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let context = format!("deezer:artist:{}", detail.artist.id);
    let artist_name = if detail.artist.name.trim().is_empty() {
        "Unknown Artist"
    } else {
        &detail.artist.name
    };

    let avail_w = if ui.clip_rect().max.x.is_finite() {
        ui.available_width()
            .min((ui.clip_rect().max.x - ui.cursor().min.x - 10.0).max(240.0))
            .max(240.0)
    } else {
        ui.available_width().max(240.0)
    };

    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 14.0);

        ui.horizontal(|ui| {
            let (avatar_rect, _) = ui.allocate_exact_size(egui::Vec2::splat(112.0), Sense::hover());
            paint_cover_art_cropped(
                ui,
                avatar_rect,
                detail.artist.picture_url.as_deref(),
                art_manager,
                true,
                Icon::Mic,
                Rounding::same(56.0),
                palette,
            );
            if let Some(ref ap) = ascii_pal {
                crate::ui::ascii::paint_hover_ring(
                    ui.painter(),
                    avatar_rect.center(),
                    avatar_rect.width() * 0.5,
                    ap,
                );
            }
            ui.add_space(16.0);

            let meta_w = (avail_w - 112.0 - 16.0).max(160.0);
            ui.allocate_ui_with_layout(
                vec2(meta_w, 0.0),
                Layout::top_down(egui::Align::Min),
                |meta| {
                    meta.spacing_mut().item_spacing = vec2(0.0, 4.0);
                    if let Some(ref ap) = ascii_pal {
                        let total = detail.all_tracks.len().max(detail.top_tracks.len());
                        meta.label(
                            RichText::new(format!("ARTIST // {total} TRACKS"))
                                .font(FontId::monospace(10.5))
                                .color(ap.index_prefix)
                                .strong(),
                        );
                    } else {
                        meta.label(
                            RichText::new("ARTIST")
                                .size(10.5)
                                .color(palette.text_muted)
                                .strong(),
                        );
                    }
                    meta.add(
                        egui::Label::new(
                            RichText::new(artist_name)
                                .size(24.0)
                                .color(palette.text_primary)
                                .strong(),
                        )
                        .truncate(),
                    )
                    .on_hover_text(artist_name);

                    let active_tracks: &[StreamTrack] = if state.artist_subtab == ArtistSubTab::AllSongs
                        && !detail.all_tracks.is_empty()
                    {
                        &detail.all_tracks
                    } else {
                        &detail.top_tracks
                    };
                    let active_ctx = if state.artist_subtab == ArtistSubTab::AllSongs
                        && !detail.all_tracks.is_empty()
                    {
                        format!("deezer:artist:{}:all", detail.artist.id)
                    } else {
                        context.clone()
                    };
                    let count_label = match state.artist_subtab {
                        ArtistSubTab::AllSongs if detail.all_tracks_loaded => {
                            let n = detail.all_tracks.len();
                            if detail.all_tracks_next_index.is_some() {
                                format!("{n}+ songs")
                            } else if n == 1 {
                                "1 song".to_string()
                            } else {
                                format!("{n} songs")
                            }
                        }
                        ArtistSubTab::Albums => {
                            format_loaded_count_label(
                                detail.albums.len(),
                                detail.albums_total,
                                "albums",
                            )
                        }
                        _ => format_loaded_count_label(
                            detail.top_tracks.len(),
                            detail.tracks_total,
                            "tracks",
                        ),
                    };
                    let subtitle = match detail.artist.nb_fan {
                        Some(fans) => format!("{} · {count_label}", format_fan_count(fans)),
                        None => count_label,
                    };
                    meta.label(
                        RichText::new(subtitle)
                            .size(13.0)
                            .color(palette.text_secondary),
                    );

                    meta.add_space(8.0);
                    meta.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                        if accent_pill_button(ui, "Play All", Some(Icon::Play), palette).clicked()
                            && !active_tracks.is_empty()
                        {
                            play_deezer_queue_and_prefetch(
                                player,
                                stream_controller,
                                active_ctx.clone(),
                                active_tracks,
                                0,
                            );
                        }
                        if ghost_pill_button(ui, "Shuffle", Some(Icon::Shuffle), palette).clicked()
                            && !active_tracks.is_empty()
                        {
                            player.set_shuffle(true);
                            play_deezer_queue_and_prefetch(
                                player,
                                stream_controller,
                                active_ctx.clone(),
                                active_tracks,
                                0,
                            );
                        }
                        if ghost_pill_button(ui, "Save Playlist", Some(Icon::Playlist), palette)
                            .clicked()
                            && !active_tracks.is_empty()
                        {
                            let pl_title = if state.artist_subtab == ArtistSubTab::AllSongs {
                                format!("{artist_name} All Songs")
                            } else {
                                format!("{artist_name} Top Tracks")
                            };
                            stream_controller.save_imported_playlist(
                                pl_title,
                                active_tracks.to_vec(),
                            );
                        }
                        render_batch_download_action(
                            ui,
                            active_tracks,
                            &state.download_index,
                            stream_controller,
                            palette,
                        );
                    });
                },
            );
        });

        if ascii_pal.is_some() {
            crate::ui::ascii::paint_detail_seam_divider(ui, theme);
        }

        // Segmented sub-bar: Top Tracks | All Songs | Albums (N)
        let albums_count = detail
            .albums_total
            .map(|t| t.max(detail.albums.len() as u32))
            .unwrap_or(detail.albums.len() as u32);
        let albums_label = format!("Albums ({albums_count})");
        ui.vertical(|sub| {
            sub.spacing_mut().item_spacing = vec2(0.0, 0.0);
            sub.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(20.0, 0.0);
                for (tab, label) in [
                    (ArtistSubTab::TopTracks, "Top Tracks"),
                    (ArtistSubTab::AllSongs, "All Songs"),
                    (ArtistSubTab::Albums, albums_label.as_str()),
                ] {
                    let is_active = state.artist_subtab == tab;
                    let font = FontId::proportional(13.0);
                    let probe = ui.painter().layout_no_wrap(
                        label.to_string(),
                        font.clone(),
                        palette.text_primary,
                    );
                    let w = probe.size().x + 8.0;
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let fg = if is_active {
                        palette.text_primary
                    } else if resp.hovered() {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    };
                    let g = ui.painter().layout_no_wrap(label.to_string(), font, fg);
                    ui.painter().galley(
                        pos2(
                            rect.center().x - g.size().x * 0.5,
                            rect.center().y - g.size().y * 0.5 - 1.0,
                        ),
                        g,
                        fg,
                    );
                    if is_active {
                        let line_rect = Rect::from_min_max(
                            pos2(rect.min.x + 2.0, rect.max.y - 2.0),
                            pos2(rect.max.x - 2.0, rect.max.y),
                        );
                        ui.painter()
                            .rect_filled(line_rect, Rounding::same(1.0), palette.accent);
                    }
                    if resp.clicked() {
                        state.artist_subtab = tab;
                        if tab == ArtistSubTab::AllSongs
                            && !detail.all_tracks_loaded
                            && !stream_controller.deezer.artist_loading_all_tracks
                            && cfg!(not(test))
                        {
                            stream_controller.load_artist_all_tracks();
                        }
                    }
                }
            });
            let (line_r, _) = sub.allocate_exact_size(vec2(avail_w, 1.0), Sense::hover());
            sub.painter().line_segment(
                [line_r.left_center(), line_r.right_center()],
                Stroke::new(1.0_f32, palette.seam),
            );
        });

        match state.artist_subtab {
            ArtistSubTab::TopTracks => {
                if detail.top_tracks.is_empty() {
                    render_explore_empty(
                        ui,
                        palette,
                        "No top tracks found for this artist",
                        "Deezer returned an empty top tracklist for this artist.",
                        None,
                    );
                } else {
                    render_stream_track_list(
                        ui,
                        &context,
                        &detail.top_tracks,
                        player,
                        stream_controller,
                        state,
                        theme,
                        palette,
                        art_manager,
                        playlists,
                    );
                    if detail.tracks_next_index.is_some()
                        && render_pagination_footer_button(
                            ui,
                            stream_controller.deezer.artist_loading_more_tracks,
                            "Load more tracks",
                            palette,
                        )
                    {
                        stream_controller.load_more_artist_tracks();
                    }
                }
            }
            ArtistSubTab::AllSongs => {
                if !detail.all_tracks_loaded
                    && detail.all_tracks.is_empty()
                    && !stream_controller.deezer.artist_loading_all_tracks
                    && stream_controller.deezer.artist_all_tracks_error.is_none()
                    && cfg!(not(test))
                {
                    stream_controller.load_artist_all_tracks();
                }

                if stream_controller.deezer.artist_loading_all_tracks
                    && detail.all_tracks.is_empty()
                {
                    render_explore_loading(ui, palette, "Loading all songs...");
                } else if detail.all_tracks.is_empty() {
                    if let Some(ref err) = stream_controller.deezer.artist_all_tracks_error.clone() {
                        if render_explore_error(ui, "Failed to load catalog tracks", err, palette) {
                            stream_controller.load_artist_all_tracks();
                        }
                    } else {
                        render_explore_empty(
                            ui,
                            palette,
                            "No catalog songs found for this artist",
                            "Deezer returned no additional catalog tracks matching this artist.",
                            None,
                        );
                    }
                } else {
                    let all_ctx = format!("deezer:artist:{}:all", detail.artist.id);
                    render_stream_track_list(
                        ui,
                        &all_ctx,
                        &detail.all_tracks,
                        player,
                        stream_controller,
                        state,
                        theme,
                        palette,
                        art_manager,
                        playlists,
                    );
                    if detail.all_tracks_next_index.is_some()
                        && render_pagination_footer_button(
                            ui,
                            stream_controller.deezer.artist_loading_all_tracks,
                            "Load more songs",
                            palette,
                        )
                    {
                        stream_controller.load_more_artist_all_tracks();
                    }
                }
            }
            ArtistSubTab::Albums => {
                if detail.albums.is_empty() {
                    render_explore_empty(
                        ui,
                        palette,
                        "No albums found for this artist",
                        "Deezer returned an empty discography for this artist.",
                        None,
                    );
                } else {
                    render_artist_albums_grid(
                        ui,
                        detail.artist.id,
                        &detail.albums,
                        palette,
                        art_manager,
                        state,
                        stream_controller,
                    );
                    if detail.albums_next_index.is_some()
                        && render_pagination_footer_button(
                            ui,
                            stream_controller.deezer.artist_loading_more_albums,
                            "Load more albums",
                            palette,
                        )
                    {
                        stream_controller.load_more_artist_albums();
                    }
                }
            }
        }
    });
}

fn render_album_cards_section(
    ui: &mut Ui,
    heading: &str,
    albums: &[DeezerAlbumSummary],
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 12.0);
        if crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle {
            let ap = crate::ui::ascii::AsciiPalette::from_bento_palette(palette);
            crate::ui::ascii::paint_ascii_section_header(
                ui,
                "03",
                &heading.to_uppercase(),
                13.0,
                palette.text_primary,
                &ap,
            );
        } else {
            ui.label(
                RichText::new(heading)
                    .size(18.0)
                    .color(palette.text_primary)
                    .strong(),
            );
        }

        let avail_w = ui.available_width().max(160.0);
        let spacing = 16.0_f32;
        let card_w = 148.0_f32.min(avail_w);
        let cols = ((avail_w + spacing) / (card_w + spacing))
            .floor()
            .max(1.0) as usize;

        for chunk in albums.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(spacing, 16.0);
                for alb in chunk {
                    render_frameless_album_tile(
                        ui,
                        alb,
                        card_w,
                        palette,
                        art_manager,
                        state,
                        stream_controller,
                    );
                }
            });
            ui.add_space(4.0);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_artist_cards_section(
    ui: &mut Ui,
    heading: &str,
    artists: &[DeezerArtistSummary],
    cap_balanced_rows: bool,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 12.0);
        if crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle {
            let ap = crate::ui::ascii::AsciiPalette::from_bento_palette(palette);
            crate::ui::ascii::paint_ascii_section_header(
                ui,
                "03",
                &heading.to_uppercase(),
                13.0,
                palette.text_primary,
                &ap,
            );
        } else {
            ui.label(
                RichText::new(heading)
                    .size(18.0)
                    .color(palette.text_primary)
                    .strong(),
            );
        }

        let avail_w = ui.available_width().max(140.0);
        let spacing = 14.0_f32;
        let img_side = 92.0_f32;
        let col_w = 104.0_f32.min(avail_w);
        let cols = ((avail_w + spacing) / (col_w + spacing))
            .floor()
            .max(1.0) as usize;
        let cap = if cap_balanced_rows {
            if cols >= 3 {
                9
            } else if cols == 2 {
                6
            } else {
                4
            }
        } else {
            artists.len()
        };
        let displayed = &artists[..artists.len().min(cap)];

        for chunk in displayed.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(spacing, 14.0);
                for art in chunk {
                    let name = if art.name.trim().is_empty() {
                        "Unknown Artist"
                    } else {
                        &art.name
                    };

                    ui.allocate_ui_with_layout(
                        vec2(col_w, img_side + 42.0),
                        Layout::top_down(egui::Align::Center),
                        |aui| {
                            aui.set_clip_rect(aui.clip_rect().intersect(aui.max_rect()));
                            aui.spacing_mut().item_spacing = vec2(0.0, 6.0);

                            let (img_rect, resp) =
                                aui.allocate_exact_size(egui::Vec2::splat(img_side), Sense::click());
                            if resp.hovered() {
                                aui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }

                            let rounding = Rounding::same(img_side * 0.5);
                            paint_cover_art_cropped(
                                aui,
                                img_rect,
                                art.picture_url.as_deref(),
                                art_manager,
                                false,
                                Icon::Mic,
                                rounding,
                                palette,
                            );

                            if resp.hovered() {
                                if crate::ui::ascii::active_style(aui.ctx())
                                    == crate::config::AsciiStyle::Subtle
                                {
                                    let ring_pal =
                                        crate::ui::ascii::AsciiPalette::from_bento_palette(palette);
                                    crate::ui::ascii::paint_hover_ring(
                                        aui.painter(),
                                        img_rect.center(),
                                        img_side * 0.5,
                                        &ring_pal,
                                    );
                                }
                                aui.painter().circle_stroke(
                                    img_rect.center(),
                                    img_side * 0.5,
                                    Stroke::new(1.5_f32, palette.accent),
                                );
                            }

                            aui.allocate_ui_with_layout(
                                vec2(col_w, 34.0),
                                Layout::top_down(egui::Align::Center),
                                |tui| {
                                    tui.set_clip_rect(tui.clip_rect().intersect(tui.max_rect()));
                                    tui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                                    tui.add(
                                        egui::Label::new(
                                            RichText::new(name)
                                                .size(12.5)
                                                .color(palette.text_primary)
                                                .strong(),
                                        )
                                        .truncate(),
                                    );
                                    if let Some(fans) = art.nb_fan {
                                        tui.add(
                                            egui::Label::new(
                                                RichText::new(format_fan_count(fans))
                                                    .size(11.0)
                                                    .color(palette.text_muted),
                                            )
                                            .truncate(),
                                        );
                                    }
                                },
                            );

                            if resp.on_hover_text(name).clicked() {
                                state.parent_artist_id = None;
                                state.artist_subtab = ArtistSubTab::TopTracks;
                                state.drilldown = Some(ExploreDrilldown::Artist(art.id));
                                stream_controller.load_deezer_artist(art.id);
                            }
                        },
                    );
                }
            });
            ui.add_space(4.0);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_stream_track_list(
    ui: &mut Ui,
    playlist_ctx: &str,
    tracks: &[StreamTrack],
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    state: &mut StreamsViewState,
    theme: &Theme,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let clip_avail = if ui.clip_rect().max.x.is_finite() {
        (ui.clip_rect().max.x - ui.cursor().min.x - 10.0).max(240.0)
    } else {
        ui.available_width()
    };
    let total_width = ui.available_width().min(clip_avail).max(240.0);
    let show_album = total_width >= 520.0;
    let col_num_w = 28.0;
    let col_actions_w = 78.0;
    let col_time_w = 46.0;
    let fixed_w = col_num_w + col_actions_w + col_time_w + 18.0;
    let flex_w = (total_width - fixed_w).max(100.0);
    let (col_title_w, col_album_w) = if show_album {
        (flex_w * 0.60, flex_w * 0.40)
    } else {
        (flex_w, 0.0)
    };

    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

    for (idx, track) in tracks.iter().enumerate() {
        let is_same_context = player.active_playlist_id.as_deref() == Some(playlist_ctx);
        let is_current = if is_same_context {
            player.current_index == Some(idx)
        } else {
            player.playback_source.is_stream()
                && player.active_stream_track.as_ref().map(|t| &t.id) == Some(&track.id)
        };
        let is_selected = state.selected_track_id.as_deref() == Some(&track.id);

        let row_height = 48.0;
        let (row_rect, row_resp) =
            ui.allocate_exact_size(vec2(total_width, row_height), Sense::click());
        // Use rect_contains_pointer (not row_resp.hovered()) so hover-only child buttons
        // inside overlay_ui do not steal hover from the row and oscillate/unmount mid-click.
        let is_row_hovered = ui.rect_contains_pointer(row_rect);

        if is_current {
            ui.painter()
                .rect_filled(row_rect, Rounding::same(6.0), palette.accent_soft);
        } else if is_selected || is_row_hovered {
            let bg = Color32::from_rgba_unmultiplied(
                palette.bg_card_hover.r(),
                palette.bg_card_hover.g(),
                palette.bg_card_hover.b(),
                if is_selected { 210 } else { 145 },
            );
            ui.painter().rect_filled(row_rect, Rounding::same(6.0), bg);
        }

        if idx + 1 < tracks.len() {
            ui.painter().line_segment(
                [
                    pos2(row_rect.min.x + col_num_w + 8.0, row_rect.max.y),
                    pos2(row_rect.max.x - 4.0, row_rect.max.y),
                ],
                Stroke::new(1.0_f32, palette.seam),
            );
        }

        // Index / Play / Buffering indicator
        let idx_center = pos2(row_rect.min.x + col_num_w * 0.5, row_rect.center().y);
        let accent_fg = readable_accent_fg(palette.accent, palette.bg_center);
        if is_current {
            let icon_r = Rect::from_center_size(idx_center, vec2(13.0, 13.0));
            let icon = if player.is_buffering_stream {
                Icon::Hourglass
            } else if player.engine.is_playing()
                || (player.playback_source.is_stream()
                    && stream_controller
                        .active_state
                        .as_ref()
                        .map(|s| s.is_playing)
                        .unwrap_or(true))
            {
                Icon::Play
            } else {
                Icon::Pause
            };
            paint_icon(ui.painter(), icon, icon_r, accent_fg);
        } else if is_row_hovered {
            let icon_r = Rect::from_center_size(idx_center, vec2(12.0, 12.0));
            paint_icon(ui.painter(), Icon::Play, icon_r, palette.text_primary);
        } else {
            ui.painter().text(
                idx_center,
                Align2::CENTER_CENTER,
                format!("{}", idx + 1),
                FontId::new(11.5, FontFamily::Monospace),
                palette.text_muted,
            );
        }

        // 36x36 strict 1:1 rounded square cover
        let x_title = row_rect.min.x + col_num_w + 6.0;
        let thumb_rect = Rect::from_min_size(
            pos2(x_title, row_rect.center().y - 18.0),
            egui::Vec2::splat(36.0),
        );
        let mut painted_thumb = false;
        if ui.is_rect_visible(thumb_rect) {
            if let Some(ref art_url) = track.art_url {
                if let Some(tex) = art_manager.get_or_load_thumb(ui.ctx(), art_url) {
                    let uv = cover_uv_for_rect(tex.size_vec2(), thumb_rect.size());
                    egui::Image::new(tex)
                        .uv(uv)
                        .rounding(Rounding::same(6.0))
                        .paint_at(ui, thumb_rect);
                    painted_thumb = true;
                }
            }
        }
        if !painted_thumb {
            ui.painter()
                .rect_filled(thumb_rect, Rounding::same(6.0), palette.bg_card);
            let icon_r = Rect::from_center_size(thumb_rect.center(), vec2(15.0, 15.0));
            paint_icon(ui.painter(), Icon::Disc, icon_r, palette.text_muted);
        }

        // Title + Artist
        let text_start_x = x_title + 46.0;
        let lines_max_x = (x_title + col_title_w).max(text_start_x + 40.0);
        let lines_rect = Rect::from_min_max(
            pos2(text_start_x, row_rect.min.y + 6.0),
            pos2(lines_max_x, row_rect.max.y - 6.0),
        );
        overlay_ui(
            ui,
            lines_rect,
            Layout::top_down(egui::Align::Min),
            |lui| {
                lui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                let title_color = if is_current {
                    accent_fg
                } else {
                    palette.text_primary
                };
                lui.add(
                    egui::Label::new(
                        RichText::new(track.display_title())
                            .size(13.5)
                            .color(title_color)
                            .strong(),
                    )
                    .truncate(),
                );
                lui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(5.0, 0.0);
                    if is_current && player.is_buffering_stream {
                        pill_badge(ui, "BUFFERING", palette.accent_soft, accent_fg);
                    } else if track.is_available_locally() {
                        format_badge(ui, "LOCAL", true, theme);
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(track.display_artist())
                                .size(11.5)
                                .color(palette.text_muted),
                        )
                        .truncate(),
                    );
                });
            },
        );

        if show_album {
            let x_album = x_title + col_title_w + 8.0;
            let album_rect = Rect::from_min_max(
                pos2(x_album, row_rect.min.y),
                pos2((x_album + col_album_w - 8.0).max(x_album + 20.0), row_rect.max.y),
            );
            overlay_ui(
                ui,
                album_rect,
                Layout::left_to_right(egui::Align::Center),
                |aui| {
                    aui.add(
                        egui::Label::new(
                            RichText::new(track.display_album())
                                .size(12.0)
                                .color(palette.text_muted),
                        )
                        .truncate(),
                    );
                },
            );
        }

        // Right: Quiet hover-only Download / + Playlist buttons + tabular Duration
        let x_time_end = row_rect.max.x - 6.0;
        let x_actions_start = (x_time_end - col_time_w - col_actions_w).max(text_start_x + 36.0);
        let actions_rect = Rect::from_min_max(
            pos2(x_actions_start, row_rect.min.y),
            pos2(x_actions_start + col_actions_w, row_rect.max.y),
        );
        let plus_popup_id = ui.make_persistent_id(("explore_track_plus", playlist_ctx, idx, &track.id));
        let is_plus_open = ui.memory(|m| m.is_popup_open(plus_popup_id));
        let mut action_clicked = false;
        let mut plus_btn_rect: Option<Rect> = None;

        overlay_ui(
            ui,
            actions_rect,
            Layout::right_to_left(egui::Align::Center),
            |aui| {
                aui.spacing_mut().item_spacing = vec2(4.0, 0.0);

                aui.push_id(("explore_track_actions", playlist_ctx, idx, &track.id), |aui| {
                    if is_row_hovered || is_plus_open {
                        let (p_rect, p_resp) =
                            aui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                        plus_btn_rect = Some(p_rect);
                        if p_resp.hovered() {
                            aui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let fg = if p_resp.hovered() || is_plus_open {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        };
                        paint_icon(
                            aui.painter(),
                            Icon::Plus,
                            Rect::from_center_size(p_rect.center(), vec2(12.0, 12.0)),
                            fg,
                        );
                        if p_resp.on_hover_text("Queue / Add to Playlist").clicked() {
                            action_clicked = true;
                            aui.memory_mut(|m| m.toggle_popup(plus_popup_id));
                        }
                    }

                    if render_track_download_cell(
                        aui,
                        track,
                        &state.download_index,
                        stream_controller,
                        palette,
                        is_row_hovered,
                    ) {
                        action_clicked = true;
                    }
                });
            },
        );

        let time_rect = Rect::from_min_max(
            pos2(x_actions_start + col_actions_w, row_rect.min.y),
            pos2(x_time_end, row_rect.max.y),
        );
        overlay_ui(
            ui,
            time_rect,
            Layout::right_to_left(egui::Align::Center),
            |tui| {
                tui.label(
                    RichText::new(track.formatted_duration())
                        .font(FontId::new(12.0, FontFamily::Monospace))
                        .color(palette.text_muted),
                );
            },
        );

        if is_row_hovered && !action_clicked {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if !action_clicked && (row_resp.double_clicked() || row_resp.clicked()) {
            state.selected_track_id = Some(track.id.clone());
            play_deezer_queue_and_prefetch(
                player,
                stream_controller,
                playlist_ctx.to_string(),
                tracks,
                idx,
            );
        }

        attach_stream_track_context_menu(
            &row_resp,
            track,
            idx,
            tracks,
            playlist_ctx,
            player,
            stream_controller,
            playlists,
            palette,
            state,
        );

        if is_plus_open {
            let anchor = plus_btn_rect
                .map(|r| pos2((r.max.x - 190.0).max(8.0), r.max.y + 4.0))
                .unwrap_or_else(|| pos2(actions_rect.left(), row_rect.max.y));
            let area_resp = egui::Area::new(plus_popup_id.with("area"))
                .order(egui::Order::Foreground)
                .fixed_pos(anchor)
                .show(ui.ctx(), |pui| {
                    egui::Frame::none()
                        .fill(palette.bg_card)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(8.0))
                        .inner_margin(egui::Margin::same(8.0))
                        .show(pui, |ui| {
                            ui.set_min_width(176.0);
                            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                            if popup_menu_item(ui, "Queue Next", palette).clicked() {
                                player.enqueue_track(track.to_track(), true);
                                state.status_msg = Some((
                                    format!("Queued '{}' next", track.display_title()),
                                    false,
                                ));
                                ui.memory_mut(|m| m.close_popup());
                            }
                            ui.separator();
                            ui.label(
                                RichText::new("ADD TO PLAYLIST")
                                    .size(9.5)
                                    .color(palette.text_muted)
                                    .strong(),
                            );
                            if playlists.is_empty() {
                                ui.label(
                                    RichText::new("No playlists yet")
                                        .size(11.5)
                                        .color(palette.text_muted),
                                );
                            } else {
                                for pl in playlists {
                                    if popup_menu_item(ui, &truncate_str(&pl.name, 26), palette)
                                        .clicked()
                                    {
                                        stream_controller
                                            .add_stream_track_to_playlist(pl.id, track.clone());
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            }
                        });
                });
            if ui.input(|i| i.key_pressed(egui::Key::Escape))
                || (area_resp.response.clicked_elsewhere() && !action_clicked)
            {
                ui.memory_mut(|m| m.close_popup());
            }
        }
    }
}

fn popup_menu_item(ui: &mut Ui, label: &str, palette: &BentoPalette) -> egui::Response {
    let resp = ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(12.0)
                .color(palette.text_primary),
        )
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(5.0))
        .min_size(vec2(170.0, 24.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

#[allow(clippy::too_many_arguments)]
fn attach_stream_track_context_menu(
    resp: &egui::Response,
    track: &StreamTrack,
    idx: usize,
    tracks: &[StreamTrack],
    playlist_ctx: &str,
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    playlists: &[Playlist],
    palette: &BentoPalette,
    state: &mut StreamsViewState,
) {
    resp.context_menu(|ui| {
        if ui.button("Play").clicked() {
            state.selected_track_id = Some(track.id.clone());
            play_deezer_queue_and_prefetch(
                player,
                stream_controller,
                playlist_ctx.to_string(),
                tracks,
                idx,
            );
            ui.close_menu();
        }
        if ui.button("Queue Next").clicked() {
            player.enqueue_track(track.to_track(), true);
            state.status_msg = Some((
                format!("Queued '{}' next", track.display_title()),
                false,
            ));
            ui.close_menu();
        }
        ui.menu_button("Add to Playlist", |sub_ui| {
            if playlists.is_empty() {
                sub_ui.label(
                    RichText::new("No playlists yet")
                        .size(11.5)
                        .color(palette.text_muted),
                );
            } else {
                for pl in playlists {
                    if sub_ui.button(truncate_str(&pl.name, 28)).clicked() {
                        stream_controller.add_stream_track_to_playlist(pl.id, track.clone());
                        sub_ui.close_menu();
                    }
                }
            }
        });
        let status = lookup_track_download_state(
            track,
            &state.download_index,
            &stream_controller.download_jobs,
        );
        let fmt = stream_controller.selected_download_format.label();
        match status {
            StreamTrackStatus::Downloaded { .. } => {
                if ui.button(format!("Re-download ({fmt})")).clicked() {
                    stream_controller.download_track(track.clone());
                    ui.close_menu();
                }
            }
            StreamTrackStatus::InQueue => {
                ui.add_enabled(false, egui::Button::new("Queued for download"));
            }
            StreamTrackStatus::NotDownloaded => {
                if ui.button(format!("Download ({fmt})")).clicked() {
                    stream_controller.download_track(track.clone());
                    ui.close_menu();
                }
            }
        }
    });
}

fn render_saved_status_pill(ui: &mut Ui, palette: &BentoPalette, label: &str, tooltip: &str) {
    let icon_fg = Color32::from_rgb(74, 222, 128);
    let text_fg = palette.text_secondary;
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(9.5),
        text_fg,
    );
    let pad = vec2(5.5, 2.5);
    let icon_w = 11.0;
    let desired = vec2(
        galley.size().x + icon_w + pad.x * 2.0 + 3.0,
        galley.size().y.max(10.0) + pad.y * 2.0,
    );
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(6.0), palette.bg_card);
    ui.painter()
        .rect_stroke(rect, Rounding::same(6.0), Stroke::new(1.0_f32, palette.seam));
    let icon_rect = Rect::from_center_size(
        pos2(rect.min.x + pad.x + icon_w * 0.5, rect.center().y),
        vec2(9.5, 9.5),
    );
    paint_icon(ui.painter(), Icon::Check, icon_rect, icon_fg);
    ui.painter().galley(
        pos2(
            rect.min.x + pad.x + icon_w + 3.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_fg,
    );
    let _ = resp.on_hover_text(tooltip);
}

fn render_batch_download_action(
    ui: &mut Ui,
    tracks: &[StreamTrack],
    download_index: &LibraryDownloadIndex,
    stream_controller: &mut StreamController,
    palette: &BentoPalette,
) {
    render_batch_download_action_inner(ui, tracks, download_index, stream_controller, palette, false);
}

fn render_batch_download_action_inner(
    ui: &mut Ui,
    tracks: &[StreamTrack],
    download_index: &LibraryDownloadIndex,
    stream_controller: &mut StreamController,
    palette: &BentoPalette,
    compact: bool,
) {
    if tracks.is_empty() {
        return;
    }

    let part = partition_batch_download_tracks(tracks, download_index, &stream_controller.download_jobs);
    let total = tracks.len();
    let missing_count = part.missing.len();

    if missing_count == 0 && part.in_queue_count == 0 {
        let fg = palette.text_muted;
        let galley = ui.painter().layout_no_wrap(
            "All Saved".to_string(),
            FontId::proportional(if compact { 11.5 } else { 12.5 }),
            fg,
        );
        let height = if compact { 26.0 } else { 31.0 };
        let width = galley.size().x + 36.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter()
            .rect_filled(rect, Rounding::same(if compact { 6.0 } else { 15.5 }), palette.bg_card);
        if !compact {
            ui.painter().rect_stroke(
                rect,
                Rounding::same(15.5),
                Stroke::new(1.0_f32, palette.seam),
            );
        }
        let icon_rect = Rect::from_center_size(
            pos2(rect.min.x + 14.0, rect.center().y),
            vec2(12.0, 12.0),
        );
        paint_icon(ui.painter(), Icon::Check, icon_rect, Color32::from_rgb(74, 222, 128));
        ui.painter().galley(
            pos2(rect.min.x + 24.0, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
        let _ = resp.on_hover_text("All tracks in this list are already in your library");
        return;
    }

    if missing_count == 0 && part.in_queue_count > 0 {
        let completed_count = total.saturating_sub(part.in_queue_count);
        let label = format!("Downloading ({completed_count}/{total})...");
        if compact {
            let _ = inline_action_button(ui, &label, Icon::Download, palette);
        } else {
            let _ = ghost_pill_button(ui, &label, Some(Icon::Download), palette);
        }
        return;
    }

    let label = if missing_count == total {
        format!("Download All ({total})")
    } else {
        format!("Download Missing ({missing_count})")
    };

    let resp = if compact {
        inline_action_button(ui, &label, Icon::Download, palette)
    } else {
        ghost_pill_button(ui, &label, Some(Icon::Download), palette)
    };

    let resp = if missing_count < total && part.already_downloaded_count > 0 {
        resp.on_hover_text(format!("{} already in your library", part.already_downloaded_count))
    } else if missing_count < total && part.in_queue_count > 0 {
        resp.on_hover_text(format!("{} already queued", part.in_queue_count))
    } else {
        resp
    };

    if resp.clicked() {
        stream_controller.download_tracks_batch(part.missing);
    }
}

fn render_track_download_cell(
    ui: &mut Ui,
    track: &StreamTrack,
    download_index: &LibraryDownloadIndex,
    stream_controller: &mut StreamController,
    palette: &BentoPalette,
    is_row_hovered: bool,
) -> bool {
    let mut download_clicked = false;
    let status = lookup_track_download_state(track, download_index, &stream_controller.download_jobs);

    match status {
        StreamTrackStatus::InQueue => {
            let active_job = stream_controller
                .download_jobs
                .iter()
                .find(|j| j.is_active() && job_matches_stream_track(j, track));
            let badge_text = match active_job.map(|j| &j.status) {
                Some(DownloadStatus::Downloading(pct)) => format!("{:.0}%", pct * 100.0),
                Some(DownloadStatus::Resolving) => "DL".to_string(),
                Some(DownloadStatus::Tagging) => "TAG".to_string(),
                _ => "QUEUED".to_string(),
            };
            let accent_fg = readable_accent_fg(palette.accent, palette.bg_center);
            pill_badge(ui, &badge_text, palette.accent_soft, accent_fg);
        }
        StreamTrackStatus::Downloaded { .. } => {
            render_saved_status_pill(ui, palette, "SAVED", "Already in your library");
        }
        StreamTrackStatus::NotDownloaded => {
            if is_row_hovered {
                ui.push_id(("track_download_btn", &track.id), |ui| {
                    let (btn_rect, btn_resp) =
                        ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                    let btn_color = if btn_resp.hovered() {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    };
                    let icon_r = Rect::from_center_size(btn_rect.center(), vec2(12.0, 12.0));
                    paint_icon(ui.painter(), Icon::Download, icon_r, btn_color);

                    let current_fmt = stream_controller.selected_download_format.label();
                    let btn_resp = btn_resp.on_hover_text(format!("Download as {current_fmt}"));

                    if btn_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if btn_resp.clicked() {
                        download_clicked = true;
                        stream_controller.download_track(track.clone());
                    }
                });
            }
        }
    }

    download_clicked
}

fn render_explore_loading(ui: &mut Ui, palette: &BentoPalette, msg: &str) {
    egui::Frame::none()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0_f32, palette.seam))
        .rounding(Rounding::same(12.0))
        .inner_margin(egui::Margin::symmetric(16.0, 18.0))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                render_icon(ui, Icon::Hourglass, 20.0, palette.accent);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(msg)
                        .size(13.5)
                        .color(palette.text_primary)
                        .strong(),
                );
            });
        });
}

fn render_explore_error(
    ui: &mut Ui,
    heading: &str,
    err_msg: &str,
    palette: &BentoPalette,
) -> bool {
    let mut retry_clicked = false;
    let err_frame = egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 25))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 60)))
        .rounding(Rounding::same(12.0))
        .inner_margin(egui::Margin::symmetric(16.0, 12.0));

    err_frame.show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            render_icon(ui, Icon::Info, 18.0, Color32::from_rgb(252, 165, 165));
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(heading)
                        .size(13.5)
                        .color(Color32::from_rgb(254, 202, 202))
                        .strong(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(err_msg)
                            .size(12.0)
                            .color(Color32::from_rgb(252, 165, 165)),
                    )
                    .wrap(),
                );
            });

            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ghost_pill_button(ui, "Retry", Some(Icon::Refresh), palette).clicked() {
                    retry_clicked = true;
                }
            });
        });
    });
    retry_clicked
}

fn render_explore_empty(
    ui: &mut Ui,
    palette: &BentoPalette,
    heading: &str,
    body: &str,
    action_label: Option<&str>,
) -> bool {
    let mut clicked = false;
    egui::Frame::none()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0_f32, palette.seam))
        .rounding(Rounding::same(12.0))
        .inner_margin(egui::Margin::symmetric(16.0, 18.0))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                if crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle {
                    let ap = crate::ui::ascii::AsciiPalette::from_bento_palette(palette);
                    crate::ui::ascii::paint_ascii_empty_state(ui, &ap, "NO RESULTS");
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(body)
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                } else {
                    render_icon(ui, Icon::Disc, 22.0, palette.text_muted);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(heading)
                            .size(14.5)
                            .color(palette.text_primary)
                            .strong(),
                    );
                    ui.label(
                        RichText::new(body)
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                }
                if let Some(lbl) = action_label {
                    ui.add_space(8.0);
                    if ghost_pill_button(ui, lbl, Some(Icon::Refresh), palette).clicked() {
                        clicked = true;
                    }
                }
            });
        });
    clicked
}

/// Render the preserved Spotify public URL importer inside the Import URL tab.
#[allow(clippy::too_many_arguments)]
fn render_spotify_import_section(
    ui: &mut Ui,
    stream_controller: &mut StreamController,
    player: &mut PlayerController,
    theme: &Theme,
    palette: &BentoPalette,
    state: &mut StreamsViewState,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
    on_navigate: &mut Option<NavTab>,
) {
    let header_frame = theme.glass_frame(14.0);
    header_frame.show(ui, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 12.0);

            ui.horizontal(|ui| {
                let (card_rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                ui.painter()
                    .rect_filled(card_rect, Rounding::same(12.0), palette.bg_sidebar);
                ui.painter().rect_stroke(
                    card_rect,
                    Rounding::same(12.0),
                    Stroke::new(1.0_f32, palette.seam),
                );
                let icon_box = Rect::from_center_size(card_rect.center(), vec2(30.0, 30.0));
                paint_icon(
                    ui.painter(),
                    Icon::Spotify,
                    icon_box,
                    Color32::from_rgb(30, 215, 96),
                );

                ui.add_space(12.0);

                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                    ui.label(
                        RichText::new("Spotify Public Link Importer")
                            .size(18.0)
                            .color(palette.text_primary)
                            .strong(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Paste a public Spotify track, album or playlist link. Save it as a playlist, match locally, stream or download it.",
                            )
                            .size(12.0)
                            .color(palette.text_secondary),
                        )
                        .wrap(),
                    );
                });
            });

            let input_bar_frame = egui::Frame::none()
                .fill(palette.bg_card)
                .stroke(Stroke::new(1.0_f32, palette.seam))
                .rounding(Rounding::same(10.0))
                .inner_margin(egui::Margin::symmetric(14.0, 8.0));

            input_bar_frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    render_icon(ui, Icon::Search, 16.0, palette.text_muted);
                    ui.add_space(8.0);

                    let text_w = (ui.available_width() - 125.0).max(100.0);
                    let text_resp = ui.add(
                        TextEdit::singleline(&mut state.spotify_url_input)
                            .hint_text(
                                "Paste a Spotify link — playlist, album or track (open.spotify.com/...)",
                            )
                            .desired_width(text_w)
                            .frame(false)
                            .margin(egui::Margin::symmetric(0.0, 4.0))
                            .text_color(palette.text_primary),
                    );

                    ui.add_space(8.0);

                    let import_btn = accent_pill_button(ui, "Import", Some(Icon::Search), palette);
                    let enter_hit = (text_resp.has_focus() || text_resp.lost_focus())
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (import_btn.clicked() || enter_hit)
                        && !state.spotify_url_input.trim().is_empty()
                    {
                        let url = state.spotify_url_input.trim().to_string();
                        state.status_msg = None;
                        stream_controller.import_spotify_link(&url);
                    }
                });
            });
        });
    });

    if stream_controller.is_busy {
        render_loading_state(ui, theme);
    } else if let Some(ref import_res) = stream_controller.last_spotify_import.clone() {
        match import_res {
            Ok(import) => {
                if import.is_truncated {
                    let note = import.truncation_message.as_deref().unwrap_or(
                        "Showing first 100 tracks from public Spotify embed",
                    );
                    render_truncation_notice(ui, note, theme);
                }

                render_imported_header(
                    ui,
                    import,
                    player,
                    stream_controller,
                    state,
                    theme,
                    palette,
                    art_manager,
                    on_navigate,
                );

                render_imported_track_table(
                    ui,
                    &import.id,
                    &import.tracks,
                    player,
                    stream_controller,
                    state,
                    theme,
                    palette,
                    art_manager,
                    playlists,
                );
            }
            Err(err) => {
                render_error_card(ui, err, theme, state, stream_controller);
                render_empty_guide(ui, state, stream_controller, theme);
            }
        }
    } else {
        render_empty_guide(ui, state, stream_controller, theme);
    }
}

/// Render the Imported Results Header with Cover Art, Metadata, Badges, and Action Buttons
#[allow(clippy::too_many_arguments)]
fn render_imported_header(
    ui: &mut Ui,
    import: &SpotifyImportResult,
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    state: &mut StreamsViewState,
    theme: &Theme,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    on_navigate: &mut Option<NavTab>,
) {
    let header_frame = theme.card_frame(14.0);
    header_frame.show(ui, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 12.0);

            ui.horizontal(|ui| {
                let (cover_rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(104.0), Sense::hover());

                let cover_url = import
                    .cover_url
                    .as_deref()
                    .or_else(|| import.tracks.iter().find_map(|t| t.art_url.as_deref()));
                paint_cover_art_cropped(
                    ui,
                    cover_rect,
                    cover_url,
                    art_manager,
                    true,
                    Icon::Spotify,
                    Rounding::same(10.0),
                    palette,
                );

                ui.add_space(14.0);

                ui.vertical(|meta_ui| {
                    meta_ui.spacing_mut().item_spacing = vec2(0.0, 4.0);

                    meta_ui.horizontal(|ui| {
                        let sub_text = import
                            .subtitle
                            .as_deref()
                            .unwrap_or("Spotify Import")
                            .to_uppercase();
                        let sub_w = (ui.available_width() - 124.0).max(80.0);
                        ui.allocate_ui_with_layout(
                            vec2(sub_w, 22.0),
                            Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&sub_text)
                                            .size(10.5)
                                            .color(palette.text_muted)
                                            .strong(),
                                    )
                                    .truncate(),
                                );
                            },
                        );

                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            if ghost_pill_button(ui, "Clear Import", Some(Icon::Close), palette)
                                .clicked()
                            {
                                stream_controller.last_spotify_import = None;
                                state.spotify_url_input.clear();
                                state.status_msg = None;
                            }
                        });
                    });

                    meta_ui.add(
                        egui::Label::new(
                            RichText::new(&import.title)
                                .size(24.0)
                                .color(palette.text_primary)
                                .strong(),
                        )
                        .truncate(),
                    );

                    meta_ui.add_space(2.0);

                    let local_count = import
                        .tracks
                        .iter()
                        .filter(|t| t.is_available_locally())
                        .count();
                    let stream_count = import.tracks.len().saturating_sub(local_count);

                    meta_ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);

                        pill_badge(
                            ui,
                            &format!("{} TRACKS", import.tracks.len()),
                            palette.bg_sidebar,
                            palette.text_secondary,
                        );

                        pill_badge(
                            ui,
                            &format!("{local_count} LOCAL"),
                            Color32::from_rgba_unmultiplied(168, 85, 247, 30),
                            Color32::from_rgb(192, 132, 252),
                        );

                        pill_badge(
                            ui,
                            &format!("{stream_count} STREAM"),
                            Color32::from_rgba_unmultiplied(30, 215, 96, 25),
                            Color32::from_rgb(30, 215, 96),
                        );
                    });
                });
            });

            ui.separator();

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 6.0);

                if accent_pill_button(ui, "Play", Some(Icon::Play), palette).clicked()
                    && !import.tracks.is_empty()
                {
                    let tracks: Vec<Track> = import.tracks.iter().map(|st| st.to_track()).collect();
                    player.load_queue_with_context(Some(format!("spotify:{}", import.id)), tracks, 0);
                }

                if ghost_pill_button(ui, "Shuffle", Some(Icon::Shuffle), palette).clicked()
                    && !import.tracks.is_empty()
                {
                    let tracks: Vec<Track> = import.tracks.iter().map(|st| st.to_track()).collect();
                    player.set_shuffle(true);
                    player.load_queue_with_context(Some(format!("spotify:{}", import.id)), tracks, 0);
                }

                if ghost_pill_button(ui, "Save as Playlist", Some(Icon::Playlist), palette)
                    .clicked()
                    && !import.tracks.is_empty()
                {
                    stream_controller
                        .save_imported_playlist(import.title.clone(), import.tracks.clone());
                }

                if ghost_pill_button(ui, "Find in my library", Some(Icon::Search), palette)
                    .clicked()
                    && !import.tracks.is_empty()
                {
                    stream_controller.match_library(import.tracks.clone());
                }

                render_batch_download_action(
                    ui,
                    &import.tracks,
                    &state.download_index,
                    stream_controller,
                    palette,
                );

                let current_format = stream_controller.selected_download_format;
                let fmt_btn_text = format!("Format: {}", current_format.label());
                let fmt_btn = ghost_pill_button(ui, &fmt_btn_text, Some(Icon::Download), palette)
                    .on_hover_text(format!(
                        "Download audio format: {}\nClick to cycle (M4A -> MP3)\nRight-click for format menu",
                        current_format.label()
                    ));

                if fmt_btn.clicked() {
                    let all = crate::streams::DownloadFormat::ALL;
                    if let Some(idx) = all.iter().position(|&f| f == current_format) {
                        let next = all[(idx + 1) % all.len()];
                        stream_controller.set_download_format(next);
                    }
                }

                fmt_btn.context_menu(|ui| {
                    ui.label(
                        RichText::new("Choose Download Format")
                            .size(11.0)
                            .color(palette.text_muted)
                            .strong(),
                    );
                    ui.separator();
                    for fmt in crate::streams::DownloadFormat::ALL {
                        let is_sel = current_format == fmt;
                        let fill = if is_sel {
                            palette.accent
                        } else {
                            Color32::TRANSPARENT
                        };
                        let fg = if is_sel {
                            contrast_text_for(palette.accent)
                        } else {
                            palette.text_primary
                        };
                        let item = egui::Button::new(RichText::new(fmt.label()).color(fg).strong())
                            .fill(fill)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(palette.button_rounding.max(4.0)))
                            .min_size(vec2(140.0, 26.0));
                        if ui.add(item).clicked() {
                            stream_controller.set_download_format(fmt);
                            ui.close_menu();
                        }
                    }
                });

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    let recent_btn = ui.add(
                        egui::Button::new(
                            RichText::new("Recently streamed")
                                .size(12.5)
                                .color(palette.text_secondary)
                                .underline(),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE),
                    );
                    if recent_btn.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if recent_btn.clicked() {
                        *on_navigate = Some(NavTab::RecentlyPlayed);
                    }
                });
            });
        });
    });
}

/// Render the multi-column Track Table for Spotify URL imports
#[allow(clippy::too_many_arguments)]
fn render_imported_track_table(
    ui: &mut Ui,
    import_id: &str,
    tracks: &[StreamTrack],
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    state: &mut StreamsViewState,
    theme: &Theme,
    palette: &BentoPalette,
    art_manager: &mut AlbumArtManager,
    playlists: &[Playlist],
) {
    let right_padding = 12.0;
    let total_width = (ui.available_width() - right_padding).max(280.0);

    let col_num_w = 40.0;
    let col_added_w = 72.0;
    let col_plays_w = 70.0;
    let col_time_w = 68.0;
    let gap = 10.0;
    let total_gaps = gap * 5.0;
    let fixed_w = col_num_w + col_added_w + col_plays_w + col_time_w;
    let remaining_w = (total_width - fixed_w - total_gaps).max(100.0);

    let col_title_w = remaining_w * 0.625;
    let col_album_w = remaining_w * 0.375;

    let x1 = col_num_w + gap;
    let x2 = x1 + col_title_w + gap;
    let x3 = x2 + col_album_w + gap;
    let x4 = x3 + col_added_w + gap;
    let x5 = x4 + col_plays_w + gap;

    let (header_rect, _) = ui.allocate_exact_size(vec2(total_width, 28.0), Sense::hover());
    ui.painter().line_segment(
        [
            pos2(header_rect.min.x, header_rect.max.y),
            pos2(header_rect.max.x, header_rect.max.y),
        ],
        Stroke::new(1.0_f32, palette.seam),
    );

    for (pos_x, align, text) in [
        (header_rect.min.x + 20.0, Align2::CENTER_CENTER, "#"),
        (header_rect.min.x + x1 + 4.0, Align2::LEFT_CENTER, "TITLE"),
        (header_rect.min.x + x2, Align2::LEFT_CENTER, "ALBUM"),
        (header_rect.min.x + x3, Align2::LEFT_CENTER, "ADDED"),
        (header_rect.min.x + x4, Align2::LEFT_CENTER, "STATUS"),
        (header_rect.max.x - 4.0, Align2::RIGHT_CENTER, "TIME"),
    ] {
        ui.painter().text(
            pos2(pos_x, header_rect.center().y),
            align,
            text,
            FontId::proportional(11.0),
            palette.text_muted,
        );
    }

    ui.add_space(4.0);

    let playlist_ctx = format!("spotify:{import_id}");
    let accent_fg = readable_accent_fg(palette.accent, palette.bg_center);

    for (idx, track) in tracks.iter().enumerate() {
        let is_same_context = player.active_playlist_id.as_deref() == Some(&playlist_ctx);
        let is_current = if is_same_context {
            player.current_index == Some(idx)
        } else {
            player.playback_source.is_stream()
                && player.active_stream_track.as_ref().map(|t| &t.id) == Some(&track.id)
        };
        let is_selected = state.selected_track_id.as_deref() == Some(&track.id);

        let row_height = 48.0;
        let (row_rect, row_resp) =
            ui.allocate_exact_size(vec2(total_width, row_height), Sense::click());
        // Use rect_contains_pointer (not row_resp.hovered()) so hover-only child buttons
        // inside overlay_ui do not steal hover from the row and oscillate/unmount mid-click.
        let is_row_hovered = ui.rect_contains_pointer(row_rect);

        if is_current {
            ui.painter()
                .rect_filled(row_rect, Rounding::same(6.0), palette.accent_soft);
        } else if is_selected || is_row_hovered {
            let bg = Color32::from_rgba_unmultiplied(
                palette.bg_card_hover.r(),
                palette.bg_card_hover.g(),
                palette.bg_card_hover.b(),
                if is_selected { 210 } else { 145 },
            );
            ui.painter().rect_filled(row_rect, Rounding::same(6.0), bg);
        }

        if is_current {
            if player.is_buffering_stream {
                let icon_r =
                    Rect::from_center_size(pos2(row_rect.min.x + 20.0, row_rect.center().y), vec2(14.0, 14.0));
                paint_icon(ui.painter(), Icon::Hourglass, icon_r, accent_fg);
            } else {
                let is_playing = if player.playback_source.is_stream() {
                    if player.engine.is_playing() {
                        true
                    } else if player.engine.current_path().is_some() && player.engine.is_paused() {
                        false
                    } else {
                        stream_controller
                            .active_state
                            .as_ref()
                            .map(|s| s.is_playing)
                            .unwrap_or(true)
                    }
                } else {
                    player.engine.is_playing()
                };
                let play_icon = if is_playing { Icon::Play } else { Icon::Pause };
                let icon_r =
                    Rect::from_center_size(pos2(row_rect.min.x + 20.0, row_rect.center().y), vec2(14.0, 14.0));
                paint_icon(ui.painter(), play_icon, icon_r, accent_fg);
            }
        } else if is_row_hovered {
            let icon_r =
                Rect::from_center_size(pos2(row_rect.min.x + 20.0, row_rect.center().y), vec2(13.0, 13.0));
            paint_icon(ui.painter(), Icon::Play, icon_r, palette.text_primary);
        } else {
            ui.painter().text(
                pos2(row_rect.min.x + 20.0, row_rect.center().y),
                Align2::CENTER_CENTER,
                format!("{}", idx + 1),
                FontId::new(11.5, FontFamily::Monospace),
                palette.text_muted,
            );
        }

        let title_start_x = row_rect.min.x + x1;
        let thumb_rect = Rect::from_min_size(
            pos2(title_start_x, row_rect.center().y - 18.0),
            egui::Vec2::splat(36.0),
        );
        let mut painted_thumb = false;
        if ui.is_rect_visible(thumb_rect) {
            if let Some(ref art_url) = track.art_url {
                if let Some(tex) = art_manager.get_or_load_thumb(ui.ctx(), art_url) {
                    let uv = cover_uv_for_rect(tex.size_vec2(), thumb_rect.size());
                    egui::Image::new(tex)
                        .uv(uv)
                        .rounding(Rounding::same(6.0))
                        .paint_at(ui, thumb_rect);
                    painted_thumb = true;
                }
            }
        }
        if !painted_thumb {
            ui.painter()
                .rect_filled(thumb_rect, Rounding::same(6.0), palette.bg_card);
            let icon_r = Rect::from_center_size(thumb_rect.center(), vec2(15.0, 15.0));
            paint_icon(
                ui.painter(),
                Icon::Spotify,
                icon_r,
                Color32::from_rgb(30, 215, 96),
            );
        }

        let lines_rect = Rect::from_min_max(
            pos2(title_start_x + 46.0, row_rect.min.y + 5.0),
            pos2((title_start_x + col_title_w - 4.0).max(title_start_x + 48.0), row_rect.max.y - 5.0),
        );
        overlay_ui(
            ui,
            lines_rect,
            Layout::top_down(egui::Align::Min),
            |lines_ui| {
                lines_ui.spacing_mut().item_spacing = vec2(0.0, 3.0);

                let title_color = if is_current {
                    accent_fg
                } else {
                    palette.text_primary
                };
                lines_ui.add(
                    egui::Label::new(
                        RichText::new(track.display_title())
                            .size(13.5)
                            .color(title_color)
                            .strong(),
                    )
                    .truncate(),
                );

                lines_ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(5.0, 0.0);
                    if is_current && player.is_buffering_stream {
                        pill_badge(ui, "BUFFERING", palette.accent_soft, accent_fg);
                    } else if track.is_available_locally() {
                        format_badge(ui, "LOCAL", true, theme);
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(track.display_artist())
                                .size(11.5)
                                .color(palette.text_secondary),
                        )
                        .truncate(),
                    );
                });
            },
        );

        let album_rect = Rect::from_min_max(
            pos2(row_rect.min.x + x2, row_rect.min.y),
            pos2(row_rect.min.x + x2 + col_album_w, row_rect.max.y),
        );
        overlay_ui(
            ui,
            album_rect,
            Layout::left_to_right(egui::Align::Center),
            |album_ui| {
                album_ui.add(
                    egui::Label::new(
                        RichText::new(track.display_album())
                            .size(12.0)
                            .color(palette.text_muted),
                    )
                    .truncate(),
                );
            },
        );

        let added_rect = Rect::from_min_max(
            pos2(row_rect.min.x + x3, row_rect.min.y),
            pos2(row_rect.min.x + x3 + col_added_w, row_rect.max.y),
        );
        overlay_ui(
            ui,
            added_rect,
            Layout::left_to_right(egui::Align::Center),
            |added_ui| {
                added_ui.label(RichText::new("1 d").size(12.0).color(palette.text_muted));
            },
        );

        let mut download_clicked = false;
        let plays_rect = Rect::from_min_max(
            pos2(row_rect.min.x + x4, row_rect.min.y),
            pos2(row_rect.min.x + x4 + col_plays_w, row_rect.max.y),
        );
        overlay_ui(
            ui,
            plays_rect,
            Layout::left_to_right(egui::Align::Center),
            |plays_ui| {
                download_clicked = render_track_download_cell(
                    plays_ui,
                    track,
                    &state.download_index,
                    stream_controller,
                    palette,
                    is_row_hovered,
                );
            },
        );

        let time_rect = Rect::from_min_max(
            pos2(row_rect.min.x + x5, row_rect.min.y),
            pos2(row_rect.max.x - 4.0, row_rect.max.y),
        );
        overlay_ui(
            ui,
            time_rect,
            Layout::right_to_left(egui::Align::Center),
            |time_ui| {
                time_ui.label(
                    RichText::new(track.formatted_duration())
                        .font(FontId::new(12.0, FontFamily::Monospace))
                        .color(palette.text_muted),
                );
            },
        );

        if is_row_hovered && !download_clicked {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if !download_clicked && (row_resp.double_clicked() || row_resp.clicked()) {
            state.selected_track_id = Some(track.id.clone());

            let track_list: Vec<Track> = tracks.iter().map(|st| st.to_track()).collect();
            player.play_track_in_playlist(Some(format!("spotify:{import_id}")), track_list, idx);

            if let Some(next_t) = tracks.get(idx + 1) {
                if !next_t.is_available_locally() {
                    stream_controller.prefetch_next_track(next_t.clone());
                }
            }
        }

        attach_stream_track_context_menu(
            &row_resp,
            track,
            idx,
            tracks,
            &playlist_ctx,
            player,
            stream_controller,
            playlists,
            palette,
            state,
        );
    }
}

/// Render the Empty State Guide with clickable sample links
fn render_empty_guide(
    ui: &mut Ui,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
    theme: &Theme,
) {
    let guide_frame = theme.card_frame(14.0);
    guide_frame.show(ui, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

            ui.horizontal(|ui| {
                render_icon(ui, Icon::Sparkle, 18.0, theme.accent);
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Quick Import Guide — No Login Required")
                        .size(15.0)
                        .color(theme.text_primary)
                        .strong(),
                );
            });

            ui.label(
                RichText::new(
                    "Paste any public Spotify playlist, album, or track link into the bar above. \
                     Eclipse automatically parses the tracklist, links it to local library matches, \
                     and streams remote audio via official embedded playback with zero account sign-in.",
                )
                .size(12.5)
                .color(theme.text_secondary),
            );

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            ui.label(
                RichText::new("SAMPLE LINKS (CLICK TO TEST)")
                    .size(11.0)
                    .color(theme.text_muted)
                    .strong(),
            );

            let samples = [
                ("Today's Top Hits (Playlist)", "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"),
                ("Random Access Memories (Album)", "https://open.spotify.com/album/4m2880jivSbbyEGAKfITCa"),
                ("Never Gonna Give You Up (Track)", "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT"),
            ];

            for (label, sample_url) in samples {
                ui.horizontal(|ui| {
                    render_icon(ui, Icon::Music, 14.0, theme.text_muted);
                    ui.add_space(4.0);

                    let link_resp = ui.add(
                        egui::Button::new(
                            RichText::new(label)
                                .size(12.5)
                                .color(Color32::from_rgb(187, 247, 208))
                                .underline(),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE),
                    );

                    if link_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }

                    if link_resp.clicked() {
                        state.spotify_url_input = sample_url.to_string();
                        state.status_msg = None;
                        stream_controller.import_spotify_link(sample_url);
                    }

                    ui.label(
                        RichText::new(sample_url)
                            .size(11.5)
                            .color(theme.text_muted),
                    );
                });
            }
        });
    });
}

/// Render the Loading State Spinner Card
fn render_loading_state(ui: &mut Ui, theme: &Theme) {
    let load_frame = theme.card_frame(14.0);
    load_frame.show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(16.0);
            render_icon(ui, Icon::Hourglass, 24.0, theme.accent);
            ui.add_space(8.0);
            ui.label(
                RichText::new("Fetching Spotify metadata & resolving tracks...")
                    .size(14.5)
                    .color(theme.text_primary)
                    .strong(),
            );
            ui.label(
                RichText::new("Extracting public embed metadata off-thread without blocking the UI")
                    .size(12.0)
                    .color(theme.text_secondary),
            );
            ui.add_space(16.0);
        });
    });
}

/// Render Error Card with Retry Action
fn render_error_card(
    ui: &mut Ui,
    err_msg: &str,
    _theme: &Theme,
    state: &mut StreamsViewState,
    stream_controller: &mut StreamController,
) {
    let err_frame = egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 25))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 60)))
        .rounding(Rounding::same(12.0))
        .inner_margin(egui::Margin::symmetric(16.0, 12.0));

    err_frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            render_icon(ui, Icon::Info, 18.0, Color32::from_rgb(252, 165, 165));
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("Failed to import Spotify link")
                        .size(13.5)
                        .color(Color32::from_rgb(254, 202, 202))
                        .strong(),
                );
                ui.label(
                    RichText::new(err_msg)
                        .size(12.0)
                        .color(Color32::from_rgb(252, 165, 165)),
                );
            });

            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if dark_pill_button(ui, "Retry", Some(Icon::Refresh)).clicked() {
                    let url = state.spotify_url_input.trim().to_string();
                    if !url.is_empty() {
                        state.status_msg = None;
                        stream_controller.import_spotify_link(&url);
                    }
                }
            });
        });
    });
}

/// Render Truncation Notice Banner
fn render_truncation_notice(ui: &mut Ui, note: &str, _theme: &Theme) {
    let notice_frame = egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(234, 179, 8, 22))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(234, 179, 8, 50)))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::symmetric(14.0, 8.0));

    notice_frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            render_icon(ui, Icon::Info, 14.0, Color32::from_rgb(250, 204, 21));
            ui.add_space(6.0);
            ui.label(
                RichText::new(note)
                    .size(12.0)
                    .color(Color32::from_rgb(254, 240, 138)),
            );
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                pill_badge(
                    ui,
                    "PUBLIC EMBED LIMIT",
                    Color32::from_rgba_unmultiplied(234, 179, 8, 30),
                    Color32::from_rgb(250, 204, 21),
                );
            });
        });
    });
}

/// Render the YouTube Music search and playback view.
fn render_status_banner(ui: &mut Ui, message: &str, is_error: bool, _theme: &Theme) {
    let (bg, stroke, text_color, icon) = if is_error {
        (
            Color32::from_rgba_unmultiplied(239, 68, 68, 25),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 60)),
            Color32::from_rgb(252, 165, 165),
            Icon::Info,
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(34, 197, 94, 25),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(34, 197, 94, 60)),
            Color32::from_rgb(187, 247, 208),
            Icon::Sparkle,
        )
    };

    let frame = egui::Frame::none()
        .fill(bg)
        .stroke(stroke)
        .rounding(Rounding::same(8.0))
        .inner_margin(egui::Margin::symmetric(12.0, 8.0));

    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            render_icon(ui, icon, 14.0, text_color);
            ui.add_space(6.0);
            ui.label(RichText::new(message).size(12.0).color(text_color));
        });
    });
}

pub fn truncate_str(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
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

    #[test]
    fn test_truncate_str_boundary() {
        assert_eq!(truncate_str("Hello World", 5), "Hell…");
        assert_eq!(truncate_str("Hello", 10), "Hello");
        assert_eq!(truncate_str("", 5), "");
    }

    #[test]
    fn test_cover_uv_for_rect_preserves_aspect_ratio() {
        // Equal aspect -> identity UV
        let eq = cover_uv_for_rect(vec2(500.0, 500.0), vec2(148.0, 148.0));
        assert_eq!(eq, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));

        // Wide landscape texture inside square -> symmetric horizontal crop
        let wide = cover_uv_for_rect(vec2(200.0, 100.0), vec2(100.0, 100.0));
        assert!((wide.min.x - 0.25).abs() < 1e-4);
        assert!((wide.max.x - 0.75).abs() < 1e-4);
        assert_eq!(wide.min.y, 0.0);
        assert_eq!(wide.max.y, 1.0);

        // Tall portrait texture inside wide hero -> symmetric vertical crop
        let tall = cover_uv_for_rect(vec2(100.0, 200.0), vec2(100.0, 100.0));
        assert_eq!(tall.min.x, 0.0);
        assert_eq!(tall.max.x, 1.0);
        assert!((tall.min.y - 0.25).abs() < 1e-4);
        assert!((tall.max.y - 0.75).abs() < 1e-4);

        // Zero guard
        let zero = cover_uv_for_rect(vec2(0.0, 100.0), vec2(100.0, 0.0));
        assert_eq!(zero, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
    }

    #[test]
    fn test_streams_view_state_defaults() {
        let state = StreamsViewState::default();
        assert!(state.spotify_url_input.is_empty());
        assert!(state.status_msg.is_none());
        assert!(state.selected_track_id.is_none());
        assert_eq!(state.active_tab, ExploreTab::Charts);
        assert!(state.drilldown.is_none());
    }

    fn test_bundle(query: &str) -> DeezerSearchBundle {
        DeezerSearchBundle {
            query: query.to_string(),
            tracks: vec![StreamTrack::new(
                "1",
                "Yoru ni Kakeru",
                "YOASOBI",
                "",
                0.0,
                None,
                "1",
                "deezer",
            )],
            albums: vec![DeezerAlbumSummary {
                id: 5,
                title: "The Book".into(),
                artist: "YOASOBI".into(),
                ..Default::default()
            }],
            artists: vec![DeezerArtistSummary {
                id: 9,
                name: "Yorushika".into(),
                picture_url: None,
                nb_fan: None,
            }],
        }
    }

    #[test]
    fn test_explore_suggest_rows_and_unicode_completion() {
        let rows = explore_suggest_rows("yoru", Some(&test_bundle("YORU")));
        assert_eq!(rows.len(), 4);
        assert!(matches!(&rows[0], SuggestRow::Completion(c) if c == "Yoru ni Kakeru"));
        // A bundle for another query never leaks into the dropdown, but completion stays visible.
        let mismatch = explore_suggest_rows("zzz", Some(&test_bundle("yoru")));
        assert_eq!(mismatch.len(), 1);
        assert!(matches!(&mismatch[0], SuggestRow::Completion(c) if c == "zzz"));

        let pending = explore_suggest_rows("yoru", None);
        assert_eq!(pending.len(), 1);
        assert!(matches!(&pending[0], SuggestRow::Completion(c) if c == "yoru"));

        assert!(explore_suggest_rows("   ", Some(&test_bundle("yoru"))).is_empty());

        let (pre, tail) = format_query_completion("夜の", "夜の高速道路");
        assert_eq!((pre.as_str(), tail.as_str()), ("夜の", "高速道路"));
        let (p, t) = format_query_completion("Straße", "STRAßE");
        assert_eq!(format!("{p}{t}"), "STRAßE");
        assert_eq!(format_query_completion("xyz", "abc"), ("xyz".to_string(), String::new()));
    }

    #[test]
    fn test_explore_recents_load_only_deezer_entries() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db = Database::open_at(&dir.path().join("library.db")).expect("db");
        db.upsert_recent_search("artist", "local-a", "Local", "Artist", None, "local").unwrap();
        db.upsert_recent_search("artist", "9", "Yorushika", "Artist", None, "deezer").unwrap();
        let mut st = ExploreSearchState::default();
        st.reload_recents(&db);
        assert!(st.recents_loaded && !st.recents_dirty);
        assert_eq!(st.recents.len(), 1);
        assert_eq!(st.recents[0].title, "Yorushika");
    }

    #[test]
    fn test_explore_popover_renders_recents_and_live_rows_offline() {
        let ctx = egui::Context::default();
        let theme = Theme::from_name("Eclipse", None);
        let palette = theme.bento_palette();
        let mut ctrl = StreamController::new(vec![]);
        let mut art = AlbumArtManager::new();
        let mut st = ExploreSearchState {
            open: true,
            recents: vec![RecentSearchRecord {
                id: 1,
                kind: "artist".into(),
                item_key: "9".into(),
                title: "Yorushika".into(),
                subtitle: "Artist".into(),
                cover_ref: None,
                source: "deezer".into(),
                updated_at: 1,
            }],
            ..Default::default()
        };
        ctrl.deezer.explore_suggest = Some(test_bundle("yoru"));
        let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0));
        let anchor = Rect::from_min_size(pos2(24.0, 36.0), vec2(380.0, 28.0));
        let input_id = egui::Id::new("titlebar_search_input");
        let mut heights = Vec::new();
        for query in ["", "yoru"] {
            let input = egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                let keys = ExploreSearchKeys { down: false, up: false, enter: false };
                let submit = render_explore_search_popover(
                    ctx, viewport, anchor, input_id, &palette, &mut st, query, keys, &mut ctrl, &mut art,
                );
                assert!(submit.is_none());
            });
            let pop_rect: Rect = ctx
                .data(|d| d.get_temp(egui::Id::new(EXPLORE_POPOVER_RECT_ID)))
                .expect("popover rect recorded");
            heights.push(pop_rect.height());
        }
        assert!(
            heights[1] >= 200.0 && heights[1] > heights[0],
            "popover must expand for live results instead of staying stuck at 1-row height: {:?}",
            heights
        );
        // Overflow path: 10 recents activates ScrollArea at full max_list_h without collapsing.
        st.recents = (1..=10)
            .map(|id| RecentSearchRecord {
                id,
                kind: "artist".into(),
                item_key: id.to_string(),
                title: format!("Artist {id}"),
                subtitle: "Artist".into(),
                cover_ref: None,
                source: "deezer".into(),
                updated_at: id,
            })
            .collect();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ctx| {
                let keys = ExploreSearchKeys { down: false, up: false, enter: false };
                let submit = render_explore_search_popover(
                    ctx, viewport, anchor, input_id, &palette, &mut st, "", keys, &mut ctrl, &mut art,
                );
                assert!(submit.is_none());
            },
        );
        let overflow_rect: Rect = ctx
            .data(|d| d.get_temp(egui::Id::new(EXPLORE_POPOVER_RECT_ID)))
            .expect("overflow popover rect recorded");
        assert!(
            (360.0..=430.0).contains(&overflow_rect.height()),
            "overflow popover must hold full max height rather than collapsing: {}",
            overflow_rect.height()
        );
        // Enter on the typed query submits the full search and closes the dropdown.
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ctx| {
                let keys = ExploreSearchKeys { down: false, up: false, enter: true };
                let submit = render_explore_search_popover(
                    ctx, viewport, anchor, input_id, &palette, &mut st, "yoru", keys, &mut ctrl, &mut art,
                );
                assert_eq!(submit.as_deref(), Some("yoru"));
            },
        );
        assert!(!st.open);
    }

    #[test]
    fn test_render_spotify_view_smoke() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut ctrl = StreamController::new(vec![]);
                let cfg = crate::config::AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let theme = Theme::from_name("Eclipse", None);
                let mut state = StreamsViewState {
                    active_tab: ExploreTab::ImportUrl,
                    ..Default::default()
                };
                let mut art_manager = AlbumArtManager::new();
                let mut on_navigate = None;

                render_spotify_view(
                    ui,
                    &mut ctrl,
                    &mut player,
                    &theme,
                    &mut state,
                    &mut art_manager,
                    &[],
                    &mut on_navigate,
                );
            });
        });
    }

    #[test]
    fn test_render_spotify_view_with_imported_data() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut ctrl = StreamController::new(vec![]);
                let cfg = crate::config::AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let theme = Theme::from_name("Eclipse", None);
                let mut state = StreamsViewState {
                    active_tab: ExploreTab::ImportUrl,
                    ..Default::default()
                };
                let mut art_manager = AlbumArtManager::new();
                let mut on_navigate = None;

                let mut local_t = StreamTrack::new(
                    "track_1",
                    "Local Song",
                    "Local Artist",
                    "Local Album",
                    200.0,
                    None,
                    "spotify:track:track_1",
                    "spotify",
                );
                local_t.local_path = Some("C:\\music\\track1.flac".to_string());
                local_t.local_track_id = Some(42);

                let stream_t = StreamTrack::new(
                    "track_2",
                    "Stream Song",
                    "Stream Artist",
                    "Stream Album",
                    180.0,
                    None,
                    "spotify:track:track_2",
                    "spotify",
                );

                ctrl.last_spotify_import = Some(Ok(SpotifyImportResult {
                    resource_type: crate::streams::spotify_public::SpotifyResourceType::Playlist,
                    id: "test_pl_123".to_string(),
                    title: "Test Imported Playlist".to_string(),
                    subtitle: Some("By Tester".to_string()),
                    cover_url: Some("https://example.com/art.jpg".to_string()),
                    tracks: vec![local_t, stream_t],
                    total_tracks: 2,
                    is_truncated: false,
                    truncation_message: None,
                    original_url: "https://open.spotify.com/playlist/test_pl_123".to_string(),
                }));

                render_spotify_view(
                    ui,
                    &mut ctrl,
                    &mut player,
                    &theme,
                    &mut state,
                    &mut art_manager,
                    &[],
                    &mut on_navigate,
                );
            });
        });
    }

    #[test]
    fn test_render_spotify_view_truncated_and_error() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut ctrl = StreamController::new(vec![]);
                let cfg = crate::config::AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let theme = Theme::from_name("Eclipse", None);
                let mut state = StreamsViewState {
                    active_tab: ExploreTab::ImportUrl,
                    ..Default::default()
                };
                let mut art_manager = AlbumArtManager::new();
                let mut on_navigate = None;

                ctrl.last_spotify_import = Some(Ok(SpotifyImportResult {
                    resource_type: crate::streams::spotify_public::SpotifyResourceType::Playlist,
                    id: "test_truncated".to_string(),
                    title: "Large Playlist".to_string(),
                    subtitle: None,
                    cover_url: None,
                    tracks: vec![],
                    total_tracks: 250,
                    is_truncated: true,
                    truncation_message: Some("Limited to 100 tracks".to_string()),
                    original_url: "https://open.spotify.com/playlist/test_truncated".to_string(),
                }));

                render_spotify_view(
                    ui,
                    &mut ctrl,
                    &mut player,
                    &theme,
                    &mut state,
                    &mut art_manager,
                    &[],
                    &mut on_navigate,
                );

                ctrl.last_spotify_import = Some(Err("Network timeout fetching embed".to_string()));
                render_spotify_view(
                    ui,
                    &mut ctrl,
                    &mut player,
                    &theme,
                    &mut state,
                    &mut art_manager,
                    &[],
                    &mut on_navigate,
                );
            });
        });
    }

    #[test]
    fn test_render_spotify_view_download_all_states() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut ctrl = StreamController::new(vec![]);
                let cfg = crate::config::AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let theme = Theme::from_name("Eclipse", None);
                let mut state = StreamsViewState {
                    active_tab: ExploreTab::ImportUrl,
                    ..Default::default()
                };
                let mut art_manager = AlbumArtManager::new();
                let mut on_navigate = None;

                let stream_t1 = StreamTrack::new(
                    "t_dl_1",
                    "Download Me 1",
                    "Artist 1",
                    "Album 1",
                    180.0,
                    None,
                    "spotify:track:t_dl_1",
                    "spotify",
                );
                let stream_t2 = StreamTrack::new(
                    "t_dl_2",
                    "Download Me 2",
                    "Artist 2",
                    "Album 2",
                    210.0,
                    None,
                    "spotify:track:t_dl_2",
                    "spotify",
                );

                ctrl.last_spotify_import = Some(Ok(SpotifyImportResult {
                    resource_type: crate::streams::spotify_public::SpotifyResourceType::Playlist,
                    id: "pl_download_all".to_string(),
                    title: "Batch Download Playlist".to_string(),
                    subtitle: None,
                    cover_url: None,
                    tracks: vec![stream_t1.clone(), stream_t2.clone()],
                    total_tracks: 2,
                    is_truncated: false,
                    truncation_message: None,
                    original_url: "https://open.spotify.com/playlist/pl_download_all".to_string(),
                }));

                render_spotify_view(
                    ui,
                    &mut ctrl,
                    &mut player,
                    &theme,
                    &mut state,
                    &mut art_manager,
                    &[],
                    &mut on_navigate,
                );

                let queued = ctrl.download_tracks_batch(vec![stream_t1.clone(), stream_t2.clone()]);
                assert_eq!(queued, 2);
                assert_eq!(ctrl.active_downloads_count(), 2);

                render_spotify_view(
                    ui,
                    &mut ctrl,
                    &mut player,
                    &theme,
                    &mut state,
                    &mut art_manager,
                    &[],
                    &mut on_navigate,
                );

                if let Some(Ok(ref mut import)) = ctrl.last_spotify_import {
                    for trk in &mut import.tracks {
                        trk.local_track_id = Some(100);
                        trk.local_path = Some("C:\\music\\done.flac".to_string());
                    }
                }
                render_spotify_view(
                    ui,
                    &mut ctrl,
                    &mut player,
                    &theme,
                    &mut state,
                    &mut art_manager,
                    &[],
                    &mut on_navigate,
                );
            });
        });
    }

    #[test]
    fn test_render_explore_charts_search_drilldown_and_break_ui() {
        let long_cjk_title =
            "超長い日本語タイトルテスト_夜の高速道路を走り抜けるシンセウェーブサウンドトラック_Ver2.0";
        let long_artist = "極端に長いアーティスト名_Supercalifragilisticexpialidocious_Ensemble";

        let trk1 = StreamTrack::new(
            "deezer:3135556",
            long_cjk_title,
            long_artist,
            "超長いアルバムタイトル_Discovery_2001_Deluxe_Edition",
            320.0,
            None,
            "deezer:3135556",
            "deezer",
        );
        let trk_empty = StreamTrack::new(
            "deezer:999",
            "",
            "",
            "",
            0.0,
            None,
            "deezer:999",
            "deezer",
        );

        let playlists = vec![Playlist {
            id: 7,
            name: "VeryLongPlaylistNameInJapanese_東京深夜ドライブミックス2026".to_string(),
            created: 0.0,
            description: String::new(),
            track_count: 3,
            cover_path: None,
        }];

        for theme_name in ["Eclipse", "Crimson Terminal", "Obsidian Mono", "Gruvbox Warm"] {
            for screen_sz in [vec2(960.0, 640.0), vec2(1280.0, 800.0)] {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen_sz)),
                    ..Default::default()
                };
                let ctx = egui::Context::default();
                let theme = Theme::from_name(theme_name, None);

                let _ = ctx.run(raw, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut ctrl = StreamController::new(vec![]);
                        let cfg = crate::config::AppConfig::default();
                        let mut player = PlayerController::new(&cfg);
                        let mut art_manager = AlbumArtManager::new();
                        let mut on_navigate = None;

                        ctrl.deezer.genres = vec![
                            GenreItem {
                                id: 0,
                                name: "All".to_string(),
                                picture_url: None,
                            },
                            GenreItem {
                                id: 132,
                                name: "Pop".to_string(),
                                picture_url: None,
                            },
                            GenreItem {
                                id: 113,
                                name: "Dance & Electronic Music".to_string(),
                                picture_url: None,
                            },
                        ];
                        ctrl.deezer.charts = Some(ChartBundle {
                            genre_id: 0,
                            tracks: vec![trk1.clone(), trk_empty.clone()],
                            albums: vec![DeezerAlbumSummary {
                                id: 302127,
                                title: long_cjk_title.to_string(),
                                artist: long_artist.to_string(),
                                cover_url: None,
                                track_count: Some(14),
                                ..Default::default()
                            }],
                            artists: vec![DeezerArtistSummary {
                                id: 27,
                                name: long_artist.to_string(),
                                picture_url: None,
                                nb_fan: Some(9_450_000),
                            }],
                            playlists: vec![DeezerPlaylist {
                                id: 9102,
                                title: long_cjk_title.to_string(),
                                nb_tracks: 24,
                                picture_url: None,
                                creator_name: Some(long_artist.to_string()),
                            }],
                            new_releases: vec![DeezerAlbumSummary {
                                id: 8801,
                                title: long_cjk_title.to_string(),
                                artist: long_artist.to_string(),
                                cover_url: None,
                                track_count: Some(10),
                                ..Default::default()
                            }],
                        });

                        // 1. Explore / Charts tab
                        let mut state = StreamsViewState::default();
                        render_spotify_view(
                            ui,
                            &mut ctrl,
                            &mut player,
                            &theme,
                            &mut state,
                            &mut art_manager,
                            &playlists,
                            &mut on_navigate,
                        );

                        // 2. Search tab
                        state.active_tab = ExploreTab::Search;
                        ctrl.deezer.search = Some(DeezerSearchBundle {
                            query: long_cjk_title.to_string(),
                            tracks: vec![trk1.clone()],
                            albums: vec![DeezerAlbumSummary {
                                id: 302127,
                                title: long_cjk_title.to_string(),
                                artist: long_artist.to_string(),
                                cover_url: None,
                                track_count: Some(14),
                                ..Default::default()
                            }],
                            artists: vec![DeezerArtistSummary {
                                id: 27,
                                name: long_artist.to_string(),
                                picture_url: None,
                                nb_fan: Some(9_450_000),
                            }],
                        });
                        render_spotify_view(
                            ui,
                            &mut ctrl,
                            &mut player,
                            &theme,
                            &mut state,
                            &mut art_manager,
                            &playlists,
                            &mut on_navigate,
                        );

                        // 3. Album drill-down
                        ctrl.deezer.album_detail = Some(DeezerAlbumDetail {
                            album: DeezerAlbumSummary {
                                id: 302127,
                                title: long_cjk_title.to_string(),
                                artist: long_artist.to_string(),
                                cover_url: None,
                                track_count: Some(1),
                                ..Default::default()
                            },
                            tracks: vec![trk1.clone()],
                        });
                        state.drilldown = Some(ExploreDrilldown::Album(302127));
                        render_spotify_view(
                            ui,
                            &mut ctrl,
                            &mut player,
                            &theme,
                            &mut state,
                            &mut art_manager,
                            &playlists,
                            &mut on_navigate,
                        );

                        // 4. Artist drill-down
                        ctrl.deezer.artist_detail = Some(DeezerArtistDetail {
                            artist: DeezerArtistSummary {
                                id: 27,
                                name: long_artist.to_string(),
                                picture_url: None,
                                nb_fan: Some(9_450_000),
                            },
                            top_tracks: vec![trk1.clone()],
                            tracks_total: Some(75),
                            tracks_next_index: Some(1),
                            albums: vec![DeezerAlbumSummary {
                                id: 302127,
                                title: long_cjk_title.to_string(),
                                artist: long_artist.to_string(),
                                release_date: Some("2024-03-15".to_string()),
                                record_type: Some("album".to_string()),
                                ..Default::default()
                            }],
                            albums_total: Some(2),
                            albums_next_index: Some(1),
                            all_tracks: vec![trk1.clone()],
                            all_tracks_loaded: true,
                            all_tracks_total: Some(200),
                            all_tracks_next_index: Some(1),
                        });
                        state.drilldown = Some(ExploreDrilldown::Artist(27));
                        state.artist_subtab = ArtistSubTab::TopTracks;
                        render_spotify_view(
                            ui,
                            &mut ctrl,
                            &mut player,
                            &theme,
                            &mut state,
                            &mut art_manager,
                            &playlists,
                            &mut on_navigate,
                        );
                        state.artist_subtab = ArtistSubTab::AllSongs;
                        render_spotify_view(
                            ui,
                            &mut ctrl,
                            &mut player,
                            &theme,
                            &mut state,
                            &mut art_manager,
                            &playlists,
                            &mut on_navigate,
                        );
                        state.artist_subtab = ArtistSubTab::Albums;
                        render_spotify_view(
                            ui,
                            &mut ctrl,
                            &mut player,
                            &theme,
                            &mut state,
                            &mut art_manager,
                            &playlists,
                            &mut on_navigate,
                        );
                        state.artist_subtab = ArtistSubTab::TopTracks;

                        // 5. Playlist drill-down
                        ctrl.deezer.playlist_detail = Some(DeezerPlaylistDetail {
                            playlist: DeezerPlaylist {
                                id: 9102,
                                title: long_cjk_title.to_string(),
                                nb_tracks: 1,
                                picture_url: None,
                                creator_name: Some(long_artist.to_string()),
                            },
                            tracks: vec![trk1.clone()],
                        });
                        state.drilldown = Some(ExploreDrilldown::Playlist(9102));
                        render_spotify_view(
                            ui,
                            &mut ctrl,
                            &mut player,
                            &theme,
                            &mut state,
                            &mut art_manager,
                            &playlists,
                            &mut on_navigate,
                        );
                    });
                });
            }
        }
    }

    #[test]
    fn test_explore_hero_and_genre_layout_do_not_rewind_cursor() {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let palette = Theme::from_name("Eclipse", None).bento_palette();

        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut ctrl = StreamController::new(vec![]);
                let cfg = crate::config::AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let mut state = StreamsViewState::default();
                let mut art_manager = AlbumArtManager::new();

                let tracks: Vec<StreamTrack> = (1..=20)
                    .map(|i| {
                        StreamTrack::new(
                            format!("deezer:{i}"),
                            format!("Track {i}"),
                            "Featured Artist",
                            "Featured Album",
                            200.0,
                            None,
                            format!("deezer:{i}"),
                            "deezer",
                        )
                    })
                    .collect();
                let bundle = ChartBundle {
                    genre_id: 0,
                    tracks,
                    albums: vec![],
                    artists: (1..=10)
                        .map(|i| DeezerArtistSummary {
                            id: i,
                            name: format!("Artist {i}"),
                            picture_url: None,
                            nb_fan: Some(1000),
                        })
                        .collect(),
                    playlists: (1..=6)
                        .map(|i| DeezerPlaylist {
                            id: i,
                            title: format!("Playlist {i}"),
                            nb_tracks: 15,
                            picture_url: None,
                            creator_name: Some("Curator".to_string()),
                        })
                        .collect(),
                    new_releases: (1..=4)
                        .map(|i| DeezerAlbumSummary {
                            id: i,
                            title: format!("Release {i}"),
                            artist: "Artist".to_string(),
                            cover_url: None,
                            track_count: Some(8),
                            ..Default::default()
                        })
                        .collect(),
                };

                let hero_start_y = ui.cursor().min.y;
                render_hero_banner(
                    ui,
                    &bundle,
                    Some("Pop"),
                    &mut ctrl,
                    &mut player,
                    &palette,
                    &mut state,
                    &mut art_manager,
                );
                let hero_end_y = ui.cursor().min.y;
                assert!(
                    hero_end_y >= hero_start_y + 252.0,
                    "hero banner must advance cursor past full 252px height (start={hero_start_y}, end={hero_end_y})"
                );

                let left_start_y = ui.cursor().min.y;
                render_top_tracks_column(
                    ui,
                    &bundle,
                    &mut ctrl,
                    &mut player,
                    &Theme::from_name("Eclipse", None),
                    &palette,
                    &mut state,
                    &mut art_manager,
                    &[],
                );
                let left_end_y = ui.cursor().min.y;
                assert!(
                    left_end_y > left_start_y + 500.0,
                    "left column with 12 tracks + playlists + new releases must advance cursor cleanly"
                );

                let genres: Vec<GenreItem> = (1..=12)
                    .map(|i| GenreItem {
                        id: i,
                        name: format!("Genre {i}"),
                        picture_url: None,
                    })
                    .collect();
                let genre_start_y = ui.cursor().min.y;
                render_browse_genres_grid(ui, &genres, &palette, &mut state, &mut ctrl);
                let genre_end_y = ui.cursor().min.y;
                assert!(
                    genre_end_y > genre_start_y + 200.0,
                    "browse genres (8 cards = 4 rows @ 72px+) must advance cursor cleanly (start={genre_start_y}, end={genre_end_y})"
                );
            });
        });
    }

    #[test]
    fn test_artist_count_and_discog_meta_formatting() {
        assert_eq!(format_loaded_count_label(50, Some(120), "tracks"), "50 of 120 tracks");
        assert_eq!(format_loaded_count_label(50, Some(50), "tracks"), "50 tracks");
        assert_eq!(format_loaded_count_label(32, None, "tracks"), "32 tracks");

        let alb = DeezerAlbumSummary {
            id: 1,
            title: "Test".to_string(),
            artist: "Artist".to_string(),
            release_date: Some("2024-09-01".to_string()),
            record_type: Some("ep".to_string()),
            ..Default::default()
        };
        assert_eq!(format_album_discog_subtitle(&alb), "2024 · EP");
    }

    #[test]
    fn test_explore_row_download_button_stable_hover_and_click_without_cursor_flicker() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 400.0));
        let theme = Theme::from_name("Eclipse", None);
        let palette = theme.bento_palette();
        let cfg = crate::config::AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut ctrl = StreamController::default();
        let mut state = StreamsViewState::default();
        let mut art_manager = AlbumArtManager::default();

        let tracks = vec![
            StreamTrack::new(
                "dl_hover_1",
                "Track One",
                "Artist One",
                "Album One",
                195.0,
                None,
                "deezer:track:dl_hover_1",
                "deezer",
            ),
            StreamTrack::new(
                "dl_hover_2",
                "Track Two",
                "Artist Two",
                "Album Two",
                210.0,
                None,
                "deezer:track:dl_hover_2",
                "deezer",
            ),
        ];

        // Frame 0: measure row layout so we can target the exact Download button coordinates on row 0.
        let mut row0_rect = Rect::NOTHING;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top_left = ui.cursor().min;
                    let avail_w = ui.available_width();
                    render_stream_track_list(
                        ui,
                        "deezer:chart:0",
                        &tracks,
                        &mut player,
                        &mut ctrl,
                        &mut state,
                        &theme,
                        &palette,
                        &mut art_manager,
                        &[],
                    );
                    row0_rect = Rect::from_min_size(top_left, vec2(avail_w, 48.0));
                });
            },
        );

        // In render_stream_track_list:
        // x_time_end = row_rect.max.x - 6.0, col_time_w = 46.0, actions_rect ends at x_time_end - 46.0.
        // Right-to-left inside actions_rect: Plus button (24px) then 4px gap then Download button (24px).
        let dl_btn_pos = pos2(row0_rect.max.x - 6.0 - 46.0 - 24.0 - 4.0 - 12.0, row0_rect.center().y);

        // Hover over the Download button across 4 consecutive frames: cursor must stay PointingHand on EVERY frame (no oscillation).
        for frame_idx in 0..4 {
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(dl_btn_pos)],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        render_stream_track_list(
                            ui,
                            "deezer:chart:0",
                            &tracks,
                            &mut player,
                            &mut ctrl,
                            &mut state,
                            &theme,
                            &palette,
                            &mut art_manager,
                            &[],
                        );
                    });
                },
            );
            assert_eq!(
                out.platform_output.cursor_icon,
                egui::CursorIcon::PointingHand,
                "cursor flickered off PointingHand on hover frame {frame_idx}"
            );
        }

        // Click the Download button (press frame + release frame).
        for pressed in [true, false] {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![
                        egui::Event::PointerMoved(dl_btn_pos),
                        egui::Event::PointerButton {
                            pos: dl_btn_pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        render_stream_track_list(
                            ui,
                            "deezer:chart:0",
                            &tracks,
                            &mut player,
                            &mut ctrl,
                            &mut state,
                            &theme,
                            &palette,
                            &mut art_manager,
                            &[],
                        );
                    });
                },
            );
        }

        assert_eq!(
            ctrl.download_jobs.len(),
            1,
            "clicking the Explore Download button must enqueue the track"
        );
        assert_eq!(ctrl.download_jobs[0].id, "dl_hover_1");
        assert!(
            state.selected_track_id.is_none(),
            "clicking the Download button must not trigger row click playback"
        );
    }
}
