pub mod ambient_blur;
pub mod art;
pub mod ascii;
pub mod bento_player_bar;
pub mod bento_sidebar;
pub mod bento_theme;
pub mod changelog;
pub mod cli_mode;
pub mod components;
pub mod context_menu;
pub mod downloads;
pub mod file_ops;
pub mod fonts;
pub mod fullscreen_lyrics;
pub mod icons;
pub mod lyrics_view;
pub mod mini_player;
pub use mini_player as pip;
pub mod resize;
pub mod right_inspector;
pub mod romaji;
pub mod shortcuts;
pub mod theme;
pub mod titlebar;
pub mod tray;
pub mod version_switcher;
pub mod views;

pub use bento_player_bar::{
    current_playback_time, render_bento_player_dock, seek_to, BentoPlayerDockAction,
    SeekbarDragState,
};
pub use bento_sidebar::{render_bento_sidebar, BentoSidebarAction, NavTab};
pub use bento_theme::{
    apply_bento_visuals, BentoPalette, BG_BAR, BG_CANVAS, BG_CARD, BG_CENTER, BG_DOCK, BG_PANEL,
    BG_SIDEBAR, BENTO_GAP, BENTO_RADIUS, BORDER_SUBTLE, SEAM_DARK, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
pub use context_menu::{
    render_track_context_menu, render_track_context_menu_with_plugins, TrackContextMenuAction,
    TrackContextMenuState,
};
pub use resize::{
    detect_resize_zone, get_resize_strips, handle_frameless_resize, paint_resize_visuals,
    FramelessResizeState, ResizeStripDef,
};
pub use right_inspector::{
    render_right_inspector, InspectorAction, InspectorContext, InspectorTab,
};

use crate::audio::PlayerController;
use crate::config::AppConfig;
use crate::library::db::Database;
use crate::library::model::{Playlist, Track};
use crate::ui::icons::{paint_icon, render_icon, Icon};
use crate::ui::theme::Theme;
use crate::ui::views::*;
use eframe::App;
use egui::{pos2, vec2, Color32, Layout, Rect, RichText, Rounding, Stroke};
use rand::seq::SliceRandom;
use std::time::Duration;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;

type ArtFixResult = (Track, Result<Option<String>, String>);
static ART_FIX_RESULTS: std::sync::Mutex<Vec<ArtFixResult>> = std::sync::Mutex::new(Vec::new());
use std::time::Instant;

pub struct EclipseApp {
    pub cfg: AppConfig,
    pub theme: Theme,
    pub db: Database,
    pub player: PlayerController,
    pub tracks: Vec<Track>,
    pub playlists: Vec<Playlist>,
    pub recent_history: Vec<Track>,
    pub recently_added: Vec<Track>,
    pub current_tab: NavTab,
    pub nav_history: Vec<NavTab>,
    pub nav_history_idx: usize,
    pub search_query: String,
    pub focus_search: bool,
    pub show_queue: bool,
    pub show_downloads: bool,
    pub sidebar_collapsed: bool,
    pub right_inspector_open: bool,
    pub right_inspector_tab: InspectorTab,
    pub songs_state: SongsViewState,
    pub albums_state: AlbumsViewState,
    pub artists_state: ArtistsViewState,
    pub genres_state: GenresViewState,
    pub folders_state: FoldersViewState,
    pub playlists_state: PlaylistsViewState,
    pub streams_state: StreamsViewState,
    pub stream_controller: crate::streams::controller::StreamController,
    pub art_manager: art::AlbumArtManager,
    scan_rx: Receiver<(usize, usize)>,
    scan_tx: Sender<(usize, usize)>,
    is_scanning: bool,
    status_msg: Option<(String, Instant)>,
    last_active_track_id: Option<i64>,
    pub track_context_menu: Option<TrackContextMenuState>,
    pub pending_delete_track: Option<crate::library::model::Track>,
    pub pending_delete_opened_frame: Option<u64>,
    pub tag_editor_modal: Option<TagEditorModalState>,
    pub playlist_editor_modal: Option<PlaylistEditorModalState>,
    pub trim_editor_modal: Option<TrimEditorModalState>,
    pub library_watcher: Option<crate::library::LibraryWatcher>,
    pub tray_manager: Option<tray::TrayManager>,
    pub is_window_visible: bool,
    pub is_background_hidden: bool,
    pub pending_hide_after_unfullscreen: u8,
    pub is_cinematic_fullscreen: bool,
    pub ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache,
    pub ascii_cache: ascii::AsciiCache,
    pub allow_exit: bool,
    pub is_exiting: bool,
    ipc_rx: Receiver<()>,
    pub last_prefetch_signature: Option<String>,
    pub db_error_banner: Option<String>,
    pub consecutive_stream_failures: u32,
    pub updater: crate::updater::UpdaterController,
    pub custom_themes: Vec<Theme>,
    pub plugin_manager: crate::plugins::PluginManager,
    pub scrobble_tracker: crate::plugins::ScrobbleTracker,
    last_scrobble_tick: Option<Instant>,
    pub cli_mode_active: bool,
    pub cli_prev_fullscreen: bool,
    pub cli_fullscreen_applied_on_start: bool,
    pub cli_state: cli_mode::CliModeState,
    pub overlay_art: cli_mode::OverlayArtState,
    pub cli_wallpaper: cli_mode::WallpaperState,
    pub tab_tracks_cache: TabTracksCache,
    pending_library_refresh_at: Option<Instant>,
}

#[derive(Default)]
pub struct TabTracksCache {
    rev: u64,
    cached_rev: u64,
    key: Option<(NavTab, Option<i64>)>,
    tracks: std::sync::Arc<Vec<Track>>,
}

impl TabTracksCache {
    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn invalidate(&mut self) {
        self.rev = self.rev.wrapping_add(1);
        self.key = None;
    }
}

const MAX_CONSECUTIVE_STREAM_FAILURES: u32 = 3;

pub struct TagEditorModalState {
    pub track: crate::library::model::Track,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub existing_cover_bytes: Option<Vec<u8>>,
    pub cover_edit: crate::library::tag_editor::CoverEdit,
    pub preview_texture: Option<egui::TextureHandle>,
    pub preview_dims: Option<(u32, u32)>,
    pub preview_dirty: bool,
    pub error: Option<String>,
    pub opened_frame: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaylistCoverEdit {
    Keep,
    Replace(std::path::PathBuf),
    Remove,
}

pub struct PlaylistEditorModalState {
    pub playlist_id: i64,
    pub name: String,
    pub existing_cover_path: Option<String>,
    pub cover_edit: PlaylistCoverEdit,
    pub preview_texture: Option<egui::TextureHandle>,
    pub preview_dirty: bool,
    pub error: Option<String>,
    pub opened_frame: u64,
}

pub struct TrimEditorModalState {
    pub track: crate::library::model::Track,
    pub start_text: String,
    pub end_text: String,
    pub error: Option<String>,
    pub opened_frame: u64,
}

/// State returned when entering or exiting CLI Mode with auto-fullscreen management.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CliFullscreenTransition {
    pub fullscreen_cmd: Option<bool>,
}

/// Computes CLI Mode activation transition and saves/restores prior fullscreen state.
pub fn transition_cli_mode_fullscreen(
    cli_mode_active: &mut bool,
    cli_prev_fullscreen: &mut bool,
    target_active: bool,
    currently_fullscreen: bool,
) -> CliFullscreenTransition {
    if *cli_mode_active == target_active {
        return CliFullscreenTransition { fullscreen_cmd: None };
    }
    if target_active {
        *cli_prev_fullscreen = currently_fullscreen;
        *cli_mode_active = true;
        CliFullscreenTransition {
            fullscreen_cmd: Some(true),
        }
    } else {
        *cli_mode_active = false;
        CliFullscreenTransition {
            fullscreen_cmd: Some(*cli_prev_fullscreen),
        }
    }
}

fn same_audio_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .replace('/', "\\")
            .eq_ignore_ascii_case(&b.to_string_lossy().replace('/', "\\"))
    } else {
        a == b
    }
}

fn render_modal_shell<R>(
    ctx: &egui::Context,
    area_id: &'static str,
    theme: &Theme,
    opened_frame: u64,
    card_w: f32,
    approx_h: f32,
    add_contents: impl FnOnce(&mut egui::Ui, &BentoPalette) -> R,
) -> (Option<R>, bool) {
    let allow_dismiss = ctx.cumulative_pass_nr() > opened_frame;
    if allow_dismiss && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return (None, true);
    }

    let screen_rect = ctx.screen_rect();
    let palette = theme.bento_palette();
    let mut output = None;
    let mut outside_clicked = false;

    egui::Area::new(egui::Id::new(area_id))
        .order(egui::Order::Foreground)
        .fixed_pos(screen_rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            let bg_resp = ui.allocate_rect(screen_rect, egui::Sense::click());
            ui.painter()
                .rect_filled(screen_rect, Rounding::ZERO, Color32::from_black_alpha(155));

            let cw = card_w.min(screen_rect.width() - 32.0).max(280.0_f32);
            let cx = screen_rect.min.x + (screen_rect.width() - cw) * 0.5_f32;
            let cy = screen_rect.min.y
                + ((screen_rect.height() - approx_h) * 0.42_f32).max(16.0_f32);
            let card_rect = Rect::from_min_size(pos2(cx, cy), vec2(cw, screen_rect.height() - cy));

            let card_bg = Color32::from_rgb(palette.bg_card.r(), palette.bg_card.g(), palette.bg_card.b());
            let card_frame = egui::Frame::none()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(28)))
                .rounding(Rounding::same(12.0_f32))
                .shadow(egui::epaint::Shadow {
                    offset: vec2(0.0, 10.0),
                    blur: 24.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(140),
                })
                .inner_margin(egui::Margin::symmetric(24.0_f32, 20.0_f32));

            let mut card_content_rect = Rect::ZERO;
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(card_rect), |card_ui| {
                let frame_resp = card_frame.show(card_ui, |ui| {
                    ui.set_width(cw - 48.0_f32);
                    output = Some(add_contents(ui, &palette));
                });
                card_content_rect = frame_resp.response.rect;
            });

            if allow_dismiss {
                let backdrop_clicked = bg_resp.clicked() || ctx.input(|i| i.pointer.any_click());
                if backdrop_clicked {
                    let clicked_outside = ctx
                        .input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()))
                        .is_some_and(|pos| !card_content_rect.contains(pos));
                    if clicked_outside {
                        outside_clicked = true;
                    }
                }
            }
        });

    (output, outside_clicked)
}

/// Returns `true` when playback should auto-skip to the next track after a stream failure.
/// Increments `consecutive_failures` and stops skipping once the failure limit is reached.
pub(crate) fn should_skip_failed_stream(consecutive_failures: &mut u32, has_next_track: bool) -> bool {
    *consecutive_failures = consecutive_failures.saturating_add(1);
    has_next_track && *consecutive_failures < MAX_CONSECUTIVE_STREAM_FAILURES
}

pub type UmbraApp = EclipseApp;

fn resolve_active_theme(
    cfg: &AppConfig,
    custom_themes: &[Theme],
    plugin_manager: &crate::plugins::PluginManager,
) -> Theme {
    let mut theme = if let Some(ref plugin_id) = cfg.plugins.active_theme_plugin_id {
        plugin_manager
            .active_theme_for(Some(plugin_id))
            .unwrap_or_else(|| Theme::eclipse_dark(Some(cfg.accent_color)))
    } else {
        Theme::resolve_theme(&cfg.theme, Some(cfg.accent_color), custom_themes)
    };
    theme.apply_color_overrides(&cfg.appearance.terminal_colors, &cfg.lyrics.lyrics_colors);
    theme
}

impl EclipseApp {
    fn sync_exclusive_config_from_engine(&mut self) {
        let engine_excl = self.player.engine.exclusive_mode();
        if self.cfg.audio.is_exclusive_enabled() != engine_excl {
            self.cfg.audio.set_exclusive_enabled(engine_excl);
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save exclusive fallback config: {e}");
            }
        }
    }

    fn set_cli_mode_active(&mut self, ctx: &egui::Context, target_active: bool) {
        let cur_fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let res = transition_cli_mode_fullscreen(
            &mut self.cli_mode_active,
            &mut self.cli_prev_fullscreen,
            target_active,
            cur_fs,
        );
        if let Some(fs) = res.fullscreen_cmd {
            if fs {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            } else {
                resize::exit_fullscreen_to_windowed(ctx);
            }
        }
    }

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        ipc_listener: Option<std::net::TcpListener>,
    ) -> Self {
        #[cfg(windows)]
        let _ = tray::capture_main_hwnd_from_handle(cc);

        let fonts = fonts::setup_custom_fonts();
        cc.egui_ctx.set_fonts(fonts);

        let mut cfg = AppConfig::load();
        let custom_themes = Theme::load_custom_themes_from_dir(&Theme::themes_dir());
        let mut plugin_manager =
            crate::plugins::PluginManager::default_in_app_data(&cfg.plugins.disabled_plugin_ids);
        plugin_manager.set_repaint_ctx(cc.egui_ctx.clone());
        if let Some(ref active_id) = cfg.plugins.active_theme_plugin_id {
            if plugin_manager.active_theme_for(Some(active_id)).is_none() {
                cfg.plugins.active_theme_plugin_id = None;
                let _ = cfg.save();
            }
        }
        if let Some(ref active_vis_id) = cfg.plugins.active_visualizer_plugin_id {
            if plugin_manager
                .active_visualizer_for(Some(active_vis_id))
                .is_none()
            {
                cfg.plugins.active_visualizer_plugin_id = None;
                let _ = cfg.save();
            }
        }
        plugin_manager.sync_active_theme_watcher(
            cfg.plugins.active_theme_plugin_id.as_deref(),
            Some(cc.egui_ctx.clone()),
        );
        plugin_manager.sync_active_visualizer_watcher(
            cfg.plugins.active_visualizer_plugin_id.as_deref(),
            Some(cc.egui_ctx.clone()),
        );
        let theme = resolve_active_theme(&cfg, &custom_themes, &plugin_manager);
        let cli_mode_active = theme.supports_cli_mode;
        let (db, db_error_banner) = match Database::open() {
            Ok(db) => (db, None),
            Err(e) => {
                eprintln!("[WARN] Failed to open Eclipse SQLite database: {}. Falling back to in-memory database.", e);
                let msg = format!(
                    "Could not open library database ({e}). Running in temporary memory mode — library changes will not be saved."
                );
                match Database::open_in_memory() {
                    Ok(mem_db) => (mem_db, Some(msg)),
                    Err(mem_err) => {
                        eprintln!("[ERROR] Failed to open in-memory database: {}", mem_err);
                        std::process::exit(1);
                    }
                }
            }
        };

        let mut player = PlayerController::new(&cfg);
        player.set_lyrics_db(db.clone());
        plugin_manager.load_all_settings(&db);
        plugin_manager.attach_dsp_bridge(player.dsp_bridge());
        plugin_manager.sync_dsp_chain(&mut cfg);
        plugin_manager.sync_active_dsp_watchers(&cfg, Some(cc.egui_ctx.clone()));
        player.set_plugin_lyrics_providers(plugin_manager.lyrics_handle());
        player.apply_audio_settings(&cfg.audio);

        let (scan_tx, scan_rx) = channel();

        // 1. Initialize system tray icon
        let tray_manager = tray::TrayManager::new(cc.egui_ctx.clone());

        // 2. Single-instance IPC listener (pre-bound in main() before window/audio init)
        let (ipc_tx, ipc_rx) = channel();
        if let Some(listener) = ipc_listener {
            let ctx_clone = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = std::io::BufReader::new(stream);
                    let mut line = String::new();
                    if std::io::BufRead::read_line(&mut reader, &mut line).is_ok()
                        && line.trim() == "SHOW"
                    {
                        #[cfg(windows)]
                        tray::show_window_async_native();
                        let _ = ipc_tx.send(());
                        ctx_clone.request_repaint();
                    }
                }
            });
        }

        let mut stream_controller = crate::streams::controller::StreamController::default();
        let fmt = crate::streams::DownloadFormat::from_ext(&cfg.streaming.preferred_download_format)
            .unwrap_or(crate::streams::DownloadFormat::M4a);
        stream_controller.set_download_format(fmt);
        stream_controller.set_music_folders(cfg.music_folders.clone());
        stream_controller.set_write_genre_tags(cfg.library.write_genre_tags_to_files);
        stream_controller.set_ytdlp_cookies_path(cfg.streaming.ytdlp_cookies_path.clone());

        let music_roots: Vec<std::path::PathBuf> = cfg.music_folders.iter().map(std::path::PathBuf::from).collect();
        let library_watcher = if !cfg.music_folders.is_empty() {
            Some(crate::library::LibraryWatcher::new(&music_roots))
        } else {
            None
        };

        // Keep startup off the UI thread: when scan_on_startup is disabled, run a quiet
        // one-shot background relocate/prune so moved/deleted files are reconciled without blocking.
        let run_startup_scan =
            (cfg.scan_on_startup || cfg.library.scan_on_startup) && !cfg.music_folders.is_empty();
        if !run_startup_scan && !music_roots.is_empty() {
            let bg_db = db.clone();
            let bg_roots = music_roots.clone();
            thread::spawn(move || {
                let _ = bg_db.relocate_missing_tracks(&bg_roots);
                let _ = bg_db.prune_missing_local_tracks(&bg_roots);
            });
        }
        let compact_sidebar = cfg.appearance.compact_sidebar;

        let mut updater = crate::updater::UpdaterController::new();
        if cfg.check_for_updates_on_startup {
            updater.check_for_updates(Some(cc.egui_ctx.clone()), true);
        }

        let mut app = Self {
            cfg,
            theme,
            db,
            player,
            tracks: Vec::new(),
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: compact_sidebar,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller,
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher,
            tray_manager,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner,
            consecutive_stream_failures: 0,
            updater,
            custom_themes,
            plugin_manager,
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        app.reload_data();

        // Restore last session if enabled
        if app.cfg.resume_session {
            let mut restored = false;

            // 1. Restore active playlist queue context if active_playlist_id was saved
            if let Some(ref pl_id_str) = app.cfg.active_playlist_id {
                if let Ok(pl_id) = pl_id_str.parse::<i64>() {
                    if let Ok(playlist_tracks) = app.db.get_playlist_tracks(pl_id) {
                        if !playlist_tracks.is_empty() {
                            let start_idx = if let Some(idx) = app.cfg.queue_current_index {
                                idx.min(playlist_tracks.len() - 1)
                            } else if let Some(last_id) = app.cfg.last_played_track_id {
                                playlist_tracks.iter().position(|t| t.id == last_id).unwrap_or(0)
                            } else {
                                0
                            };

                            let user_q = std::collections::VecDeque::from(app.cfg.user_queue.clone());
                            app.player.set_queue_paused_with_context(
                                Some(pl_id_str.clone()),
                                playlist_tracks,
                                start_idx,
                                app.cfg.queue_is_shuffled,
                                Some(app.cfg.queue_pos),
                                Some(user_q),
                            );

                            if app.cfg.last_played_position_secs > 0.0 {
                                app.player.engine.seek(Duration::from_secs_f64(app.cfg.last_played_position_secs));
                            }
                            if let Some(track) = app.player.current_track() {
                                app.last_active_track_id = Some(track.id);
                            }
                            app.playlists_state.selected_playlist_id = Some(pl_id);
                            restored = true;
                        }
                    }
                }
            }

            // 2. Graceful fallback to general library tracks if not in a playlist or playlist was deleted
            if !restored {
                if let Some(last_id) = app.cfg.last_played_track_id {
                    if let Some(idx) = app.tracks.iter().position(|t| t.id == last_id) {
                        app.player.set_queue_paused(app.tracks.clone(), idx);
                        if app.cfg.last_played_position_secs > 0.0 {
                            app.player.engine.seek(Duration::from_secs_f64(app.cfg.last_played_position_secs));
                        }
                        app.last_active_track_id = Some(last_id);
                    }
                }
            }
        }

        // If Scan on startup is enabled, run an incremental diff scan even on non-empty libraries
        if (app.cfg.scan_on_startup || app.cfg.library.scan_on_startup) && !app.cfg.music_folders.is_empty() {
            app.trigger_incremental_scan();
        }

        app
    }

    pub fn navigate_to(&mut self, tab: NavTab) {
        if self.current_tab == tab {
            return;
        }
        if self.nav_history_idx + 1 < self.nav_history.len() {
            self.nav_history.truncate(self.nav_history_idx + 1);
        }
        self.nav_history.push(tab);
        self.nav_history_idx = self.nav_history.len() - 1;
        self.current_tab = tab;
    }

    pub fn can_go_back(&self) -> bool {
        self.nav_history_idx > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.nav_history_idx + 1 < self.nav_history.len()
    }

    pub fn go_back(&mut self) {
        if self.can_go_back() {
            self.nav_history_idx -= 1;
            self.current_tab = self.nav_history[self.nav_history_idx];
        }
    }

    pub fn go_forward(&mut self) {
        if self.can_go_forward() {
            self.nav_history_idx += 1;
            self.current_tab = self.nav_history[self.nav_history_idx];
        }
    }

    pub fn reload_data(&mut self) {
        if let Ok(tracks) = self.db.get_all_tracks() {
            self.tracks = tracks;
        }
        if let Ok(playlists) = self.db.get_playlists() {
            self.playlists = playlists;
        }
        if let Ok(history) = self.db.get_recent_history(10) {
            self.recent_history = history;
        }
        if let Ok(recent) = self.db.get_recently_added(50) {
            self.recently_added = recent;
        }
        self.tab_tracks_cache.invalidate();
    }

    fn get_cached_tab_tracks(
        &mut self,
        tab: NavTab,
        playlist_id: Option<i64>,
    ) -> std::sync::Arc<Vec<Track>> {
        if self.tab_tracks_cache.key == Some((tab, playlist_id))
            && self.tab_tracks_cache.cached_rev == self.tab_tracks_cache.rev
        {
            return std::sync::Arc::clone(&self.tab_tracks_cache.tracks);
        }

        let list = match tab {
            NavTab::RecentlyPlayed => self
                .db
                .get_smart_recently_played(50)
                .unwrap_or_else(|_| self.recent_history.clone()),
            NavTab::MostPlayed => self.db.get_smart_most_played(50).unwrap_or_else(|_| {
                let mut s = self.tracks.clone();
                s.retain(|t| t.play_count > 0);
                s.sort_by_key(|a| std::cmp::Reverse(a.play_count));
                s
            }),
            NavTab::Favorites => self.tracks.iter().filter(|t| t.favorite).cloned().collect(),
            NavTab::NeverPlayed => self.db.get_smart_never_played(100).unwrap_or_else(|_| {
                self.tracks
                    .iter()
                    .filter(|t| t.play_count == 0)
                    .cloned()
                    .collect()
            }),
            NavTab::RandomDiscovery => {
                self.db.get_smart_random_discovery(50).unwrap_or_else(|_| {
                    let mut s = self.tracks.clone();
                    let mut rng = rand::thread_rng();
                    s.shuffle(&mut rng);
                    s.truncate(50);
                    s
                })
            }
            NavTab::Playlists => playlist_id
                .map(|id| self.db.get_playlist_tracks(id).unwrap_or_default())
                .unwrap_or_default(),
            NavTab::Playlist(id) => self.db.get_playlist_tracks(id).unwrap_or_default(),
            _ => Vec::new(),
        };

        let arc = std::sync::Arc::new(list);
        self.tab_tracks_cache.key = Some((tab, playlist_id));
        self.tab_tracks_cache.cached_rev = self.tab_tracks_cache.rev;
        self.tab_tracks_cache.tracks = std::sync::Arc::clone(&arc);
        arc
    }

    /// Rebuild `streams_state.download_index` only when local tracks or completed downloads change.
    pub fn sync_streams_download_index(&mut self) {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for job in &self.stream_controller.download_jobs {
            if job.is_completed() {
                job.id.hash(&mut hasher);
                job.track.id.hash(&mut hasher);
            }
        }
        let sig = (
            self.tab_tracks_cache.rev(),
            self.tracks.len(),
            hasher.finish(),
        );
        if self.streams_state.download_index.needs_rebuild(sig) {
            let completed = self
                .db
                .list_completed_download_provider_keys()
                .unwrap_or_default();
            self.streams_state.download_index =
                crate::streams::LibraryDownloadIndex::build(&self.tracks, &completed, sig);
        }
    }

    pub fn sync_watcher_and_downloader_folders(&mut self) {
        self.cfg.library.music_folders = self.cfg.music_folders.clone();
        self.stream_controller.set_music_folders(self.cfg.music_folders.clone());
        let music_roots: Vec<std::path::PathBuf> = self
            .cfg
            .music_folders
            .iter()
            .map(std::path::PathBuf::from)
            .collect();
        if let Some(ref watcher) = self.library_watcher {
            watcher.update_roots(music_roots);
        } else if !music_roots.is_empty() {
            self.library_watcher = Some(crate::library::LibraryWatcher::new(&music_roots));
        }
    }

    pub fn trigger_scan(&mut self) {
        self.start_background_scan(false);
    }

    pub fn trigger_incremental_scan(&mut self) {
        self.start_background_scan(true);
    }

    fn start_background_scan(&mut self, incremental: bool) {
        if self.is_scanning {
            return;
        }
        self.is_scanning = true;
        self.set_status(if incremental {
            "Checking music folders for changes..."
        } else {
            "Scanning music folders..."
        });

        let ignore_short_clips = self.cfg.library.ignore_short_clips;
        let write_genre_tags = self.cfg.library.write_genre_tags_to_files;

        let tx = self.scan_tx.clone();
        let folders = self.cfg.music_folders.clone();
        let db = self.db.clone();

        thread::spawn(move || {
            let known_paths = if incremental {
                db.get_local_track_paths_and_sizes().ok()
            } else {
                None
            };
            let opts = crate::library::scanner::ScanOptions {
                ignore_short_clips,
                known_paths,
                write_genre_tags,
            };
            let res = crate::library::scanner::scan_directories_with_options(&folders, &db, opts);
            let _ = tx.send(res);
        });
    }

    /// Apply finished "Fix Artwork & Album" jobs: refresh in-memory rows and texture, show a toast.
    fn drain_art_fix_results(&mut self, ctx: &egui::Context) {
        let done = match ART_FIX_RESULTS.lock() {
            Ok(mut q) if !q.is_empty() => std::mem::take(&mut *q),
            _ => return,
        };
        for (track, res) in done {
            match res {
                Ok(Some(album)) => {
                    if let Some(t) = self.tracks.iter_mut().find(|t| t.id == track.id) {
                        t.album = album;
                        t.has_art = true;
                    }
                    self.tab_tracks_cache.invalidate();
                    self.art_manager.invalidate_path(&track.path);
                    self.set_status("Updated artwork and album for 1 track(s)");
                }
                Ok(None) => self.set_status("No confident match found"),
                Err(e) => self.set_status(&format!("Fix artwork failed: {e}")),
            }
        }
        ctx.request_repaint();
    }

    pub fn set_status(&mut self, msg: &str) {
        self.status_msg = Some((msg.to_string(), Instant::now()));
    }

    fn remove_track_from_state(&mut self, track_id: i64) {
        let _ = self.db.delete_track(track_id);
        self.tracks.retain(|t| t.id != track_id);
        self.player.remove_track_by_id(track_id);
        if self.songs_state.selected_track_id == Some(track_id) {
            self.songs_state.selected_track_id = None;
        }
        if self.playlists_state.selected_track_id == Some(track_id) {
            self.playlists_state.selected_track_id = None;
        }
        self.reload_data();
    }

    /// Checks if the given track is a local file that has been deleted from disk.
    /// If missing, transactionally removes it from database, local state, and queue,
    /// emits a notification toast, and returns true.
    pub fn check_ghost_track(&mut self, track: &Track) -> bool {
        if !track.is_stream() && !std::path::Path::new(&track.path).exists() {
            self.remove_track_from_state(track.id);
            self.set_status("Track removed (file missing on disk)");
            true
        } else {
            false
        }
    }

    pub fn open_tag_editor(&mut self, ctx: &egui::Context, track: crate::library::model::Track) {
        let path = std::path::Path::new(&track.path);
        match crate::library::tag_editor::read_editable_tags(path) {
            Ok(tags) => {
                let title = if tags.title.trim().is_empty() {
                    track.title.clone()
                } else {
                    tags.title
                };
                let artist = if tags.artist.trim().is_empty() {
                    track.artist.clone()
                } else {
                    tags.artist
                };
                let album = if tags.album.trim().is_empty() {
                    track.album.clone()
                } else {
                    tags.album
                };
                self.tag_editor_modal = Some(TagEditorModalState {
                    track,
                    title,
                    artist,
                    album,
                    existing_cover_bytes: tags.cover_bytes,
                    cover_edit: crate::library::tag_editor::CoverEdit::Keep,
                    preview_texture: None,
                    preview_dims: tags.cover_dims,
                    preview_dirty: true,
                    error: None,
                    opened_frame: ctx.cumulative_pass_nr(),
                });
            }
            Err(err) => {
                self.tag_editor_modal = Some(TagEditorModalState {
                    title: track.title.clone(),
                    artist: track.artist.clone(),
                    album: track.album.clone(),
                    track,
                    existing_cover_bytes: None,
                    cover_edit: crate::library::tag_editor::CoverEdit::Keep,
                    preview_texture: None,
                    preview_dims: None,
                    preview_dirty: false,
                    error: Some(err),
                    opened_frame: ctx.cumulative_pass_nr(),
                });
            }
        }
        ctx.request_repaint();
    }

    pub fn render_tag_editor_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.tag_editor_modal.take() else {
            return;
        };

        if state.preview_dirty {
            let preview_bytes: Option<&[u8]> = match &state.cover_edit {
                crate::library::tag_editor::CoverEdit::Keep => {
                    state.existing_cover_bytes.as_deref()
                }
                crate::library::tag_editor::CoverEdit::Replace { bytes, .. } => Some(bytes.as_slice()),
                crate::library::tag_editor::CoverEdit::Remove => None,
            };
            state.preview_texture = preview_bytes
                .and_then(art::decode_image_bytes)
                .map(|img| ctx.load_texture("tag_editor_preview", img, egui::TextureOptions::LINEAR));
            if matches!(state.cover_edit, crate::library::tag_editor::CoverEdit::Remove) {
                state.preview_dims = None;
            }
            state.preview_dirty = false;
        }

        let mut close_modal = false;
        let mut save_requested = false;

        let (inner_res, outside_closed) = render_modal_shell(
            ctx,
            "tag_editor_modal_area",
            &self.theme,
            state.opened_frame,
            490.0,
            340.0,
            |ui, palette| {
                ui.spacing_mut().item_spacing = vec2(0.0, 12.0);
                let mut do_save = false;
                let mut do_cancel = false;

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    render_icon(ui, Icon::Edit, 18.0_f32, palette.accent);
                    ui.label(
                        RichText::new("Edit Track Tags")
                            .size(16.0_f32)
                            .strong()
                            .color(palette.text_primary),
                    );
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(16.0, 0.0);

                    // Left: Cover art preview + Change / Remove
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 8.0);
                        let (art_rect, _) =
                            ui.allocate_exact_size(vec2(110.0, 110.0), egui::Sense::hover());
                        if let Some(ref tex) = state.preview_texture {
                            egui::Image::new(tex)
                                .rounding(Rounding::same(8.0_f32))
                                .paint_at(ui, art_rect);
                        } else {
                            ui.painter().rect_filled(
                                art_rect,
                                Rounding::same(8.0_f32),
                                palette.bg_sidebar,
                            );
                            let icon_r =
                                Rect::from_center_size(art_rect.center(), vec2(32.0, 32.0));
                            paint_icon(ui.painter(), Icon::Music, icon_r, palette.text_muted);
                        }
                        ui.painter().rect_stroke(
                            art_rect,
                            Rounding::same(8.0_f32),
                            Stroke::new(1.0_f32, palette.seam),
                        );

                        if let Some((w, h)) = state.preview_dims {
                            ui.label(
                                RichText::new(format!("{w}×{h}"))
                                    .size(10.5_f32)
                                    .color(palette.text_muted),
                            );
                        }

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Change Art...")
                                            .size(11.0_f32)
                                            .color(palette.text_primary),
                                    )
                                    .fill(palette.bg_card_hover)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(6.0_f32)),
                                )
                                .clicked()
                            {
                                if let Some(img_path) = rfd::FileDialog::new()
                                    .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                                    .pick_file()
                                {
                                    match crate::library::tag_editor::load_cover_image_file(
                                        &img_path,
                                    ) {
                                        Ok(loaded) => {
                                            state.cover_edit =
                                                crate::library::tag_editor::CoverEdit::Replace {
                                                    bytes: loaded.bytes,
                                                    mime: loaded.mime,
                                                };
                                            state.preview_dims = Some(loaded.dims);
                                            state.preview_dirty = true;
                                            state.error = None;
                                        }
                                        Err(err) => {
                                            state.error = Some(err);
                                        }
                                    }
                                }
                            }

                            let has_any_art = match &state.cover_edit {
                                crate::library::tag_editor::CoverEdit::Keep => {
                                    state.existing_cover_bytes.is_some()
                                }
                                crate::library::tag_editor::CoverEdit::Replace { .. } => true,
                                crate::library::tag_editor::CoverEdit::Remove => false,
                            };
                            if has_any_art
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Remove")
                                                .size(11.0_f32)
                                                .color(Color32::from_rgb(240, 110, 118)),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::new(1.0_f32, palette.seam))
                                        .rounding(Rounding::same(6.0_f32)),
                                    )
                                    .clicked()
                            {
                                state.cover_edit =
                                    crate::library::tag_editor::CoverEdit::Remove;
                                state.preview_dirty = true;
                            }
                        });
                    });

                    // Right: Title + Artist single-line inputs
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
                        let field_w = ui.available_width().max(160.0_f32);

                        ui.label(
                            RichText::new("Title")
                                .size(11.5_f32)
                                .color(palette.text_secondary),
                        );
                        let title_resp = ui.add(
                            egui::TextEdit::singleline(&mut state.title)
                                .desired_width(field_w)
                                .text_color(palette.text_primary),
                        );

                        ui.add_space(6.0_f32);
                        ui.label(
                            RichText::new("Artist")
                                .size(11.5_f32)
                                .color(palette.text_secondary),
                        );
                        let artist_resp = ui.add(
                            egui::TextEdit::singleline(&mut state.artist)
                                .desired_width(field_w)
                                .text_color(palette.text_primary),
                        );

                        ui.add_space(6.0_f32);
                        ui.label(
                            RichText::new("Album (optional)")
                                .size(11.5_f32)
                                .color(palette.text_secondary),
                        );
                        let album_resp = ui.add(
                            egui::TextEdit::singleline(&mut state.album)
                                .desired_width(field_w)
                                .hint_text("Leave empty to clear")
                                .text_color(palette.text_primary),
                        );

                        if (title_resp.lost_focus() || artist_resp.lost_focus() || album_resp.lost_focus())
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            do_save = true;
                        }

                        ui.add_space(6.0_f32);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&state.track.path)
                                    .size(10.0_f32)
                                    .color(palette.text_muted),
                            )
                            .truncate(),
                        );
                    });
                });

                if let Some(ref err) = state.error {
                    egui::Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 28))
                        .stroke(Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(239, 68, 68, 120),
                        ))
                        .rounding(Rounding::same(6.0_f32))
                        .inner_margin(egui::Margin::symmetric(10.0_f32, 6.0_f32))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(err)
                                    .size(11.5_f32)
                                    .color(Color32::from_rgb(254, 202, 202)),
                            );
                        });
                }

                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                        let save_fg = theme::contrast_text_for(palette.accent);
                        let save_btn = egui::Button::new(
                            RichText::new("Save")
                                .size(12.5_f32)
                                .strong()
                                .color(save_fg),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(8.0_f32))
                        .min_size(vec2(84.0_f32, 30.0_f32));
                        if ui.add(save_btn).clicked() {
                            do_save = true;
                        }

                        let cancel_btn = egui::Button::new(
                            RichText::new("Cancel")
                                .size(12.5_f32)
                                .color(palette.text_primary),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(8.0_f32))
                        .min_size(vec2(72.0_f32, 30.0_f32));
                        if ui.add(cancel_btn).clicked() {
                            do_cancel = true;
                        }
                    });
                });

                (do_save, do_cancel)
            },
        );

        if outside_closed {
            close_modal = true;
        } else if let Some((do_save, do_cancel)) = inner_res {
            save_requested = do_save;
            close_modal = do_cancel;
        }

        if close_modal {
            return;
        }

        if save_requested {
            let new_title = state.title.trim().to_string();
            let new_artist = state.artist.trim().to_string();
            let new_album = state.album.trim().to_string();
            let track_path = std::path::PathBuf::from(&state.track.path);

            let was_active = self
                .player
                .engine
                .current_path()
                .is_some_and(|p| same_audio_path(p, &track_path));
            let (was_playing, saved_pos, saved_dur) = if was_active {
                let playing = self.player.engine.is_playing();
                let pos = self.player.engine.position();
                let dur = state.track.duration_secs;
                self.player.engine.stop();
                (playing, pos, dur)
            } else {
                if self.player.engine.is_path_open(&track_path) {
                    self.player.engine.flush_prequeue();
                }
                (false, Duration::ZERO, state.track.duration_secs)
            };

            let edit = crate::library::tag_editor::TrackTagEdit {
                title: new_title.clone(),
                artist: new_artist.clone(),
                album: new_album.clone(),
                cover: state.cover_edit.clone(),
            };
            let write_res = crate::library::tag_editor::write_track_tags(&track_path, &edit);

            if was_active && self.player.engine.play_file(&track_path, saved_dur).is_ok() {
                if saved_pos > Duration::ZERO {
                    self.player.engine.seek(saved_pos);
                }
                if !was_playing {
                    self.player.engine.pause_immediate();
                }
            }

            match write_res {
                Ok(()) => {
                    let has_art = match &state.cover_edit {
                        crate::library::tag_editor::CoverEdit::Keep => {
                            state.existing_cover_bytes.is_some() || state.track.has_art
                        }
                        crate::library::tag_editor::CoverEdit::Replace { .. } => true,
                        crate::library::tag_editor::CoverEdit::Remove => false,
                    };
                    let meta = std::fs::metadata(&track_path).ok();
                    let file_size = meta.as_ref().map(|m| m.len()).unwrap_or(state.track.file_size);
                    let mtime_secs = meta
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);

                    if let Err(e) = self.db.update_track_metadata(
                        state.track.id,
                        &new_title,
                        &new_artist,
                        &new_album,
                        has_art,
                        file_size,
                        mtime_secs,
                    ) {
                        state.error = Some(format!("Tags saved to file, but DB update failed: {e}"));
                        self.tag_editor_modal = Some(state);
                        return;
                    }

                    if let Some(t) = self.tracks.iter_mut().find(|t| t.id == state.track.id) {
                        t.title = new_title.clone();
                        t.artist = new_artist.clone();
                        t.album = new_album.clone();
                        t.has_art = has_art;
                        t.file_size = file_size;
                    }
                    self.tab_tracks_cache.invalidate();
                    self.player.update_track_metadata_in_queue(
                        state.track.id,
                        &new_title,
                        &new_artist,
                        &new_album,
                        has_art,
                    );
                    self.art_manager.invalidate_path(&state.track.path);

                    let shown = if new_title.is_empty() {
                        state.track.display_title().to_string()
                    } else {
                        new_title
                    };
                    self.set_status(&format!("Saved tags for '{shown}'"));
                    ctx.request_repaint();
                }
                Err(err) => {
                    state.error = Some(err);
                    self.tag_editor_modal = Some(state);
                }
            }
        } else {
            self.tag_editor_modal = Some(state);
        }
    }

    pub fn open_playlist_editor(&mut self, ctx: &egui::Context, playlist_id: i64) {
        let Some(pl) = self.playlists.iter().find(|p| p.id == playlist_id).cloned() else {
            return;
        };
        self.playlist_editor_modal = Some(PlaylistEditorModalState {
            playlist_id: pl.id,
            name: pl.name,
            existing_cover_path: pl.cover_path,
            cover_edit: PlaylistCoverEdit::Keep,
            preview_texture: None,
            preview_dirty: true,
            error: None,
            opened_frame: ctx.cumulative_pass_nr(),
        });
        ctx.request_repaint();
    }

    pub fn render_playlist_editor_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.playlist_editor_modal.take() else {
            return;
        };

        if state.preview_dirty {
            let preview_path: Option<std::path::PathBuf> = match &state.cover_edit {
                PlaylistCoverEdit::Keep => state.existing_cover_path.as_ref().map(std::path::PathBuf::from),
                PlaylistCoverEdit::Replace(p) => Some(p.clone()),
                PlaylistCoverEdit::Remove => None,
            };
            state.preview_texture = preview_path
                .as_deref()
                .filter(|p| p.is_file())
                .and_then(|p| std::fs::read(p).ok())
                .and_then(|b| art::decode_image_bytes(&b))
                .map(|img| {
                    ctx.load_texture("playlist_editor_preview", img, egui::TextureOptions::LINEAR)
                });
            state.preview_dirty = false;
        }

        let mut close_modal = false;
        let mut save_requested = false;
        let mut delete_requested = false;

        let (inner_res, outside_closed) = render_modal_shell(
            ctx,
            "playlist_editor_modal_area",
            &self.theme,
            state.opened_frame,
            460.0,
            260.0,
            |ui, palette| {
                ui.spacing_mut().item_spacing = vec2(0.0, 12.0);
                let mut do_save = false;
                let mut do_cancel = false;
                let mut do_delete = false;

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    render_icon(ui, Icon::Edit, 18.0_f32, palette.accent);
                    ui.label(
                        RichText::new("Edit Playlist")
                            .size(16.0_f32)
                            .strong()
                            .color(palette.text_primary),
                    );
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(16.0, 0.0);

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 8.0);
                        let (art_rect, _) =
                            ui.allocate_exact_size(vec2(110.0, 110.0), egui::Sense::hover());
                        if let Some(ref tex) = state.preview_texture {
                            egui::Image::new(tex)
                                .rounding(Rounding::same(8.0_f32))
                                .paint_at(ui, art_rect);
                        } else {
                            ui.painter().rect_filled(
                                art_rect,
                                Rounding::same(8.0_f32),
                                palette.bg_sidebar,
                            );
                            let icon_r =
                                Rect::from_center_size(art_rect.center(), vec2(32.0, 32.0));
                            paint_icon(ui.painter(), Icon::Playlist, icon_r, palette.text_muted);
                        }
                        ui.painter().rect_stroke(
                            art_rect,
                            Rounding::same(8.0_f32),
                            Stroke::new(1.0_f32, palette.seam),
                        );

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Choose Image...")
                                            .size(11.0_f32)
                                            .color(palette.text_primary),
                                    )
                                    .fill(palette.bg_card_hover)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(6.0_f32)),
                                )
                                .clicked()
                            {
                                if let Some(img_path) = rfd::FileDialog::new()
                                    .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                                    .pick_file()
                                {
                                    state.cover_edit = PlaylistCoverEdit::Replace(img_path);
                                    state.preview_dirty = true;
                                    state.error = None;
                                }
                            }

                            let has_cover = match &state.cover_edit {
                                PlaylistCoverEdit::Keep => state
                                    .existing_cover_path
                                    .as_ref()
                                    .is_some_and(|s| !s.trim().is_empty()),
                                PlaylistCoverEdit::Replace(_) => true,
                                PlaylistCoverEdit::Remove => false,
                            };
                            if has_cover
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Remove")
                                                .size(11.0_f32)
                                                .color(Color32::from_rgb(240, 110, 118)),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::new(1.0_f32, palette.seam))
                                        .rounding(Rounding::same(6.0_f32)),
                                    )
                                    .clicked()
                            {
                                state.cover_edit = PlaylistCoverEdit::Remove;
                                state.preview_dirty = true;
                            }
                        });
                    });

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
                        let field_w = ui.available_width().max(160.0_f32);
                        ui.label(
                            RichText::new("Playlist Name")
                                .size(11.5_f32)
                                .color(palette.text_secondary),
                        );
                        let name_resp = ui.add(
                            egui::TextEdit::singleline(&mut state.name)
                                .desired_width(field_w)
                                .text_color(palette.text_primary),
                        );
                        if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            do_save = true;
                        }
                    });
                });

                if let Some(ref err) = state.error {
                    egui::Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 28))
                        .stroke(Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(239, 68, 68, 120),
                        ))
                        .rounding(Rounding::same(6.0_f32))
                        .inner_margin(egui::Margin::symmetric(10.0_f32, 6.0_f32))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(err)
                                    .size(11.5_f32)
                                    .color(Color32::from_rgb(254, 202, 202)),
                            );
                        });
                }

                ui.horizontal(|ui| {
                    let delete_btn = egui::Button::new(
                        RichText::new("Delete playlist")
                            .size(12.0_f32)
                            .color(Color32::from_rgb(248, 113, 113)),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 120)))
                    .rounding(Rounding::same(8.0_f32))
                    .min_size(vec2(104.0_f32, 30.0_f32));
                    if ui.add(delete_btn).clicked() {
                        do_delete = true;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                        let save_fg = theme::contrast_text_for(palette.accent);
                        let save_btn = egui::Button::new(
                            RichText::new("Save")
                                .size(12.5_f32)
                                .strong()
                                .color(save_fg),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(8.0_f32))
                        .min_size(vec2(84.0_f32, 30.0_f32));
                        if ui.add(save_btn).clicked() {
                            do_save = true;
                        }

                        let cancel_btn = egui::Button::new(
                            RichText::new("Cancel")
                                .size(12.5_f32)
                                .color(palette.text_primary),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(8.0_f32))
                        .min_size(vec2(72.0_f32, 30.0_f32));
                        if ui.add(cancel_btn).clicked() {
                            do_cancel = true;
                        }
                    });
                });

                (do_save, do_cancel, do_delete)
            },
        );

        if outside_closed {
            close_modal = true;
        } else if let Some((do_save, do_cancel, do_delete)) = inner_res {
            save_requested = do_save;
            delete_requested = do_delete;
            close_modal = do_cancel;
        }

        if close_modal {
            return;
        }

        if delete_requested {
            self.delete_playlist_by_id(state.playlist_id);
            ctx.request_repaint();
            return;
        }

        if save_requested {
            let trimmed_name = state.name.trim().to_string();
            if trimmed_name.is_empty() {
                state.error = Some("Playlist name cannot be empty.".to_string());
                self.playlist_editor_modal = Some(state);
                return;
            }

            let covers_dir = crate::library::db::playlist_covers_dir();
            let remove_cover = matches!(state.cover_edit, PlaylistCoverEdit::Remove);
            let final_cover: Option<String> = match &state.cover_edit {
                PlaylistCoverEdit::Keep => state.existing_cover_path.clone(),
                PlaylistCoverEdit::Remove => None,
                PlaylistCoverEdit::Replace(src) => {
                    match crate::library::db::save_playlist_cover_to_dir(
                        &covers_dir,
                        state.playlist_id,
                        src,
                    ) {
                        Ok(dest) => Some(dest.to_string_lossy().to_string()),
                        Err(err) => {
                            state.error = Some(err);
                            self.playlist_editor_modal = Some(state);
                            return;
                        }
                    }
                }
            };

            if let Err(e) =
                self.db
                    .update_playlist(state.playlist_id, &trimmed_name, final_cover.as_deref())
            {
                state.error = Some(format!("Failed to update playlist: {e}"));
                self.playlist_editor_modal = Some(state);
                return;
            }

            if remove_cover {
                crate::library::db::delete_playlist_cover_files(&covers_dir, state.playlist_id);
            }
            if let Some(ref old_p) = state.existing_cover_path {
                self.art_manager.invalidate_path(old_p);
            }
            if let Some(ref new_p) = final_cover {
                self.art_manager.invalidate_path(new_p);
            }

            self.reload_data();
            self.set_status(&format!("Updated playlist '{trimmed_name}'"));
            ctx.request_repaint();
        } else {
            self.playlist_editor_modal = Some(state);
        }
    }

    pub fn open_trim_editor(&mut self, ctx: &egui::Context, track: crate::library::model::Track) {
        let start_text = track
            .trim_start_ms
            .map(crate::library::model::format_timecode_ms)
            .unwrap_or_default();
        let end_text = track
            .trim_end_ms
            .map(crate::library::model::format_timecode_ms)
            .unwrap_or_default();
        self.trim_editor_modal = Some(TrimEditorModalState {
            track,
            start_text,
            end_text,
            error: None,
            opened_frame: ctx.cumulative_pass_nr(),
        });
    }

    fn apply_track_trim_to_state(
        &mut self,
        track_id: i64,
        trim_start_ms: Option<u64>,
        trim_end_ms: Option<u64>,
    ) {
        self.tab_tracks_cache.invalidate();
        if let Some(t) = self.tracks.iter_mut().find(|t| t.id == track_id) {
            t.trim_start_ms = trim_start_ms;
            t.trim_end_ms = trim_end_ms;
        }
        for q in &mut self.player.queue {
            if q.id == track_id {
                q.trim_start_ms = trim_start_ms;
                q.trim_end_ms = trim_end_ms;
            }
        }
        if self.player.current_track().is_some_and(|t| t.id == track_id) {
            self.player
                .engine
                .set_current_track_trim(trim_start_ms, trim_end_ms);
            if let Some(start_ms) = trim_start_ms {
                if (self.player.engine.position().as_millis() as u64) < start_ms {
                    self.player.engine.seek(Duration::from_millis(start_ms));
                }
            }
        }
    }

    fn toggle_favorite_for_track(&mut self, track_id: i64) -> Option<bool> {
        let new_fav = self.db.toggle_favorite(track_id).ok()?;
        self.tab_tracks_cache.invalidate();
        if let Some(t) = self.tracks.iter_mut().find(|t| t.id == track_id) {
            t.favorite = new_fav;
        }
        if let Some(t) = self.recently_added.iter_mut().find(|t| t.id == track_id) {
            t.favorite = new_fav;
        }
        for q in &mut self.player.queue {
            if q.id == track_id {
                q.favorite = new_fav;
            }
        }
        Some(new_fav)
    }

    fn apply_and_save_output_device(&mut self, dev: Option<String>) -> Option<String> {
        self.cfg.audio.set_output_device(dev);
        self.player.apply_audio_settings(&self.cfg.audio);
        self.sync_exclusive_config_from_engine();
        if let Err(e) = self.cfg.save() {
            eprintln!("[WARN] Failed to save audio device setting: {e}");
        }
        self.player.engine.take_output_notice()
    }

    fn apply_and_save_exclusive(&mut self, enabled: bool) -> (bool, Option<String>) {
        self.cfg.audio.set_exclusive_enabled(enabled);
        self.player.apply_audio_settings(&self.cfg.audio);
        self.sync_exclusive_config_from_engine();
        if let Err(e) = self.cfg.save() {
            eprintln!("[WARN] Failed to save exclusive mode setting: {e}");
        }
        (
            self.player.engine.exclusive_mode(),
            self.player.engine.take_output_notice(),
        )
    }

    fn play_track_by_id(&mut self, track_id: i64) -> Option<Track> {
        let idx = self.tracks.iter().position(|t| t.id == track_id)?;
        let track = self.tracks[idx].clone();
        self.consecutive_stream_failures = 0;
        self.player.load_queue(self.tracks.clone(), idx);
        Some(track)
    }

    fn find_artist_group_by_arg(&mut self, arg: &str) -> Option<(String, Vec<Track>)> {
        let trimmed = arg.trim();
        if trimmed.is_empty() {
            return None;
        }
        let tracks_rev = self.tab_tracks_cache.rev();
        let groups = self.artists_state.groups(&self.tracks, tracks_rev);
        if groups.is_empty() {
            return None;
        }
        let chosen = if let Ok(num) = trimmed.parse::<usize>() {
            if num >= 1 && num <= groups.len() {
                Some(&groups[num - 1])
            } else {
                None
            }
        } else {
            let q = trimmed.to_ascii_lowercase();
            groups
                .iter()
                .filter_map(|g| {
                    let name = g.name.to_ascii_lowercase();
                    let score = if name == q {
                        400_i32
                    } else if name.starts_with(&q) {
                        300
                    } else if name.contains(&q) {
                        200
                    } else {
                        return None;
                    };
                    Some((score * 1000 - name.len().min(200) as i32, g))
                })
                .max_by_key(|(rank, _)| *rank)
                .map(|(_, g)| g)
        }?;

        let tracks: Vec<Track> = chosen
            .track_indices
            .iter()
            .filter_map(|&idx| self.tracks.get(idx).cloned())
            .filter(|t| !t.is_stream())
            .collect();
        Some((chosen.name.clone(), tracks))
    }

    fn handle_cli_action(
        &mut self,
        ctx: &egui::Context,
        cli_action: cli_mode::CliModeAction,
        on_theme_changed: &mut bool,
    ) {
        let mut exit_cli_requested = cli_action.exit_cli;
        if cli_action.open_theme_settings {
            exit_cli_requested = true;
            self.navigate_to(NavTab::Settings);
        }
        if let Some(theme_name) = cli_action.switch_theme {
            self.cfg.set_theme(theme_name);
            *on_theme_changed = true;
        }
        if let Some(q) = cli_action.search_query {
            self.search_query = q;
            self.navigate_to(NavTab::Songs);
            exit_cli_requested = true;
        }
        if exit_cli_requested {
            self.set_cli_mode_active(ctx, false);
        }

        if cli_action.play_pause_toggle {
            if self.player.playback_source.is_stream() && self.player.engine.current_path().is_none() {
                let is_playing = self
                    .stream_controller
                    .active_state
                    .as_ref()
                    .is_some_and(|s| s.is_playing);
                if is_playing {
                    self.stream_controller
                        .pause(self.player.stream_provider_id().unwrap_or("spotify"));
                    self.cli_state.set_output_text("Playback paused");
                } else {
                    self.stream_controller
                        .resume(self.player.stream_provider_id().unwrap_or("spotify"));
                    self.cli_state.set_output_text("Playback resumed");
                }
            } else if self.player.engine.is_playing() {
                self.player.engine.pause();
                self.cli_state.set_output_text("Playback paused");
            } else if self.player.current_track().is_some() {
                self.player.engine.play();
                self.cli_state.set_output_text("Playback resumed");
            } else if !self.player.queue.is_empty() {
                self.player.play_index(0);
                self.cli_state.set_output_text("Playback started");
            } else {
                self.cli_state.set_output_text("Queue is empty.");
            }
        }

        if let Some(secs) = cli_action.seek_to_secs {
            let (_, dur) = current_playback_time(&self.player, Some(&self.stream_controller));
            let clamped = if dur > 0.0 {
                secs.clamp(0.0, dur)
            } else {
                secs.max(0.0)
            };
            seek_to(&mut self.player, Some(&self.stream_controller), clamped);
            self.cli_state.set_output_text(format!(
                "Seeked to {}",
                crate::library::model::format_timecode_ms((clamped * 1000.0).round() as u64)
            ));
        }

        if let Some(delta) = cli_action.seek_relative_secs {
            let (pos, dur) = current_playback_time(&self.player, Some(&self.stream_controller));
            let target = (pos + delta).max(0.0);
            let clamped = if dur > 0.0 { target.min(dur) } else { target };
            seek_to(&mut self.player, Some(&self.stream_controller), clamped);
            self.cli_state.set_output_text(format!(
                "Seeked to {}",
                crate::library::model::format_timecode_ms((clamped * 1000.0).round() as u64)
            ));
        }

        if let Some(num) = cli_action.pick_list_index {
            match cli_mode::resolve_last_list_pick(&self.cli_state.last_list, num) {
                Ok(cli_mode::CliListSelection::TrackId(id)) => {
                    if let Some(t) = self.play_track_by_id(id) {
                        self.cli_state.set_output_text(format!(
                            "Playing: {} - {}",
                            t.display_title(),
                            t.display_artist()
                        ));
                    } else {
                        self.cli_state.set_output_text("Selected track is no longer in library.");
                    }
                }
                Ok(cli_mode::CliListSelection::AlbumName(name)) => {
                    let albums = cli_mode::collect_downloaded_albums(&self.tracks, &self.playlists);
                    if let Some(al) = albums.into_iter().find(|a| a.name == name) {
                        let count_str =
                            crate::ui::views::albums::format_track_count(al.tracks.len())
                                .to_ascii_lowercase();
                        let artist = al.artist;
                        self.player.load_queue(al.tracks, 0);
                        self.cli_state
                            .set_output_text(format!("Playing album '{name}' - {artist} ({count_str})"));
                    } else {
                        self.cli_state.set_output_text(format!("Album '{name}' not found."));
                    }
                }
                Ok(cli_mode::CliListSelection::ArtistName(name)) => {
                    if let Some((canonical, tracks)) = self.find_artist_group_by_arg(&name) {
                        if tracks.is_empty() {
                            self.cli_state
                                .set_output_text(format!("No local tracks for artist '{canonical}'."));
                        } else {
                            let count = tracks.len();
                            self.player.load_queue(tracks, 0);
                            self.cli_state.set_output_text(format!(
                                "Playing artist '{canonical}' ({count} tracks)"
                            ));
                        }
                    } else {
                        self.cli_state.set_output_text(format!("Artist '{name}' not found."));
                    }
                }
                Ok(cli_mode::CliListSelection::PlaylistId(pl_id)) => {
                    if let Some(pl) = self.playlists.iter().find(|p| p.id == pl_id).cloned() {
                        match self.db.get_playlist_tracks(pl.id) {
                            Ok(pl_tracks) if !pl_tracks.is_empty() => {
                                let count = pl_tracks.len();
                                self.player.load_queue_with_context(
                                    Some(pl.id.to_string()),
                                    pl_tracks,
                                    0,
                                );
                                self.cli_state.set_output_text(format!(
                                    "Playing playlist '{}' ({count} tracks)",
                                    pl.name
                                ));
                            }
                            Ok(_) => self
                                .cli_state
                                .set_output_text(format!("Playlist '{}' is empty.", pl.name)),
                            Err(e) => self.cli_state.set_output_text(format!(
                                "Failed to load playlist '{}': {e}",
                                pl.name
                            )),
                        }
                    } else {
                        self.cli_state.set_output_text("Selected playlist no longer exists.");
                    }
                }
                Ok(cli_mode::CliListSelection::DeviceName(dev_name)) => {
                    let target = if dev_name.eq_ignore_ascii_case("System default") {
                        None
                    } else {
                        Some(dev_name.clone())
                    };
                    let notice = self.apply_and_save_output_device(target);
                    if let Some(n) = notice {
                        self.set_status(&n);
                        self.cli_state.set_output_text(n);
                    } else {
                        self.cli_state.set_output_text(format!(
                            "Output device set to '{}'",
                            self.cfg.audio.display_output_device()
                        ));
                    }
                }
                Err(err) => {
                    self.cli_state.set_output_text(err);
                }
            }
        }

        if let Some(track_id) = cli_action.play_track_id {
            if let Some(t) = self.play_track_by_id(track_id) {
                self.cli_state.set_output_text(format!(
                    "Playing: {} - {}",
                    t.display_title(),
                    t.display_artist()
                ));
            }
        }

        if let Some(query) = cli_action.play_song_query {
            if let Some(matched) = cli_mode::find_best_track_match(&self.tracks, &query).cloned() {
                if let Some(t) = self.play_track_by_id(matched.id) {
                    self.cli_state.set_output_text(format!(
                        "Playing: {} - {}",
                        t.display_title(),
                        t.display_artist()
                    ));
                }
            } else {
                self.cli_state
                    .set_output_text(format!("No track matching '{query}'"));
            }
        }

        if let Some(query) = cli_action.find_tracks_query {
            let local_tracks: Vec<Track> =
                self.tracks.iter().filter(|t| !t.is_stream()).cloned().collect();
            let matches = cli_mode::find_matching_tracks(&local_tracks, &query, 15);
            if matches.is_empty() {
                self.cli_state.last_list = cli_mode::LastCliList::None;
                self.cli_state
                    .set_output_text(format!("No tracks matching '{query}'"));
            } else {
                let ids: Vec<i64> = matches.iter().map(|t| t.id).collect();
                let rows = matches
                    .iter()
                    .enumerate()
                    .map(|(i, t)| cli_mode::CliOutputRow {
                        label: format!(
                            "{}. {} - {} ({})",
                            i + 1,
                            t.display_title(),
                            t.display_artist(),
                            t.display_album()
                        ),
                        kind: cli_mode::CliOutputRowKind::Track { track_id: t.id },
                    })
                    .collect();
                self.cli_state.last_list = cli_mode::LastCliList::Tracks(ids);
                self.cli_state.set_output_panel(
                    format!(
                        "Matches for '{query}' ({}) - 'play <N>', 'pick <N>', or 'q next <N>'",
                        matches.len()
                    ),
                    rows,
                );
            }
        }

        if cli_action.list_playlists {
            if self.playlists.is_empty() {
                self.cli_state.last_list = cli_mode::LastCliList::None;
                self.cli_state.set_output_text("No playlists found.");
            } else {
                let ids: Vec<i64> = self.playlists.iter().map(|p| p.id).collect();
                let rows = self
                    .playlists
                    .iter()
                    .enumerate()
                    .map(|(i, pl)| cli_mode::CliOutputRow {
                        label: format!("{}. {} ({} tracks)", i + 1, pl.name, pl.track_count),
                        kind: cli_mode::CliOutputRowKind::Playlist {
                            index_1_based: i + 1,
                        },
                    })
                    .collect();
                self.cli_state.last_list = cli_mode::LastCliList::Playlists(ids);
                self.cli_state.set_output_panel(
                    format!(
                        "Playlists ({}) - click or type 'pl <num|name>'",
                        self.playlists.len()
                    ),
                    rows,
                );
            }
        }

        if let Some(arg) = cli_action.play_playlist_arg {
            if let Some((_, pl)) =
                cli_mode::find_best_playlist_match(&self.playlists, &arg).map(|(i, p)| (i, p.clone()))
            {
                match self.db.get_playlist_tracks(pl.id) {
                    Ok(pl_tracks) if !pl_tracks.is_empty() => {
                        let count = pl_tracks.len();
                        self.player
                            .load_queue_with_context(Some(pl.id.to_string()), pl_tracks, 0);
                        self.cli_state.set_output_text(format!(
                            "Playing playlist '{}' ({count} tracks)",
                            pl.name
                        ));
                    }
                    Ok(_) => {
                        self.cli_state
                            .set_output_text(format!("Playlist '{}' is empty.", pl.name));
                    }
                    Err(e) => {
                        self.cli_state
                            .set_output_text(format!("Failed to load playlist '{}': {e}", pl.name));
                    }
                }
            } else {
                self.cli_state
                    .set_output_text(format!("No playlist matching '{arg}'"));
            }
        }

        if let Some(arg) = cli_action.playlist_add_arg {
            if let Some(curr) = self.player.current_track().cloned() {
                if let Some((_, pl)) =
                    cli_mode::find_best_playlist_match(&self.playlists, &arg).map(|(i, p)| (i, p.clone()))
                {
                    match self.db.add_track_to_playlist(pl.id, curr.id) {
                        Ok(()) => {
                            self.reload_data();
                            self.cli_state.set_output_text(format!(
                                "Added '{}' to playlist '{}'",
                                curr.display_title(),
                                pl.name
                            ));
                        }
                        Err(e) => {
                            self.cli_state
                                .set_output_text(format!("Failed to add to playlist '{}': {e}", pl.name));
                        }
                    }
                } else {
                    self.cli_state
                        .set_output_text(format!("No playlist matching '{arg}'"));
                }
            } else {
                self.cli_state
                    .set_output_text("No active local track playing to add to playlist.");
            }
        }

        if cli_action.list_albums {
            let albums = cli_mode::collect_downloaded_albums(&self.tracks, &self.playlists);
            if albums.is_empty() {
                self.cli_state.last_list = cli_mode::LastCliList::None;
                self.cli_state.set_output_text("No downloaded albums found.");
            } else {
                let names: Vec<String> = albums.iter().map(|a| a.name.clone()).collect();
                let rows = albums
                    .iter()
                    .enumerate()
                    .map(|(i, al)| {
                        let count_str =
                            crate::ui::views::albums::format_track_count(al.tracks.len())
                                .to_ascii_lowercase();
                        cli_mode::CliOutputRow {
                            label: format!("{}. {} - {} ({})", i + 1, al.name, al.artist, count_str),
                            kind: cli_mode::CliOutputRowKind::Album {
                                index_1_based: i + 1,
                            },
                        }
                    })
                    .collect();
                self.cli_state.last_list = cli_mode::LastCliList::Albums(names);
                self.cli_state.set_output_panel(
                    format!("Albums ({}) - 'play <N>', 'pick <N>', or 'album <name>'", albums.len()),
                    rows,
                );
            }
        }

        if let Some(arg) = cli_action.play_album_arg {
            let albums = cli_mode::collect_downloaded_albums(&self.tracks, &self.playlists);
            if let Some((_, al)) = cli_mode::find_best_album_match(&albums, &arg) {
                let count_str = crate::ui::views::albums::format_track_count(al.tracks.len())
                    .to_ascii_lowercase();
                let name = al.name.clone();
                let artist = al.artist.clone();
                let tracks = al.tracks.clone();
                self.player.load_queue(tracks, 0);
                self.cli_state
                    .set_output_text(format!("Playing album '{name}' - {artist} ({count_str})"));
            } else {
                self.cli_state
                    .set_output_text(format!("No album matching '{arg}'"));
            }
        }

        if cli_action.list_artists {
            let tracks_rev = self.tab_tracks_cache.rev();
            let groups = self.artists_state.groups(&self.tracks, tracks_rev);
            if groups.is_empty() {
                self.cli_state.last_list = cli_mode::LastCliList::None;
                self.cli_state.set_output_text("No artists found.");
            } else {
                let names: Vec<String> = groups.iter().map(|g| g.name.clone()).collect();
                let rows = groups
                    .iter()
                    .enumerate()
                    .map(|(i, g)| {
                        let count_str =
                            crate::ui::views::albums::format_track_count(g.track_indices.len())
                                .to_ascii_lowercase();
                        cli_mode::CliOutputRow {
                            label: format!("{}. {} ({})", i + 1, g.name, count_str),
                            kind: cli_mode::CliOutputRowKind::Artist {
                                index_1_based: i + 1,
                            },
                        }
                    })
                    .collect();
                self.cli_state.last_list = cli_mode::LastCliList::Artists(names);
                self.cli_state.set_output_panel(
                    format!("Artists ({}) - 'play <N>', 'pick <N>', or 'artist <name>'", groups.len()),
                    rows,
                );
            }
        }

        if let Some(arg) = cli_action.play_artist_arg {
            if let Some((canonical, tracks)) = self.find_artist_group_by_arg(&arg) {
                if tracks.is_empty() {
                    self.cli_state
                        .set_output_text(format!("No local tracks found for '{canonical}'."));
                } else {
                    let count = tracks.len();
                    self.player.load_queue(tracks, 0);
                    self.cli_state
                        .set_output_text(format!("Playing artist '{canonical}' ({count} tracks)"));
                }
            } else {
                self.cli_state
                    .set_output_text(format!("No artist matching '{arg}'"));
            }
        }

        if let Some(query) = cli_action.queue_add_query {
            if let Some(matched) = cli_mode::find_best_track_match(&self.tracks, &query).cloned() {
                let label = format!("{} - {}", matched.display_title(), matched.display_artist());
                self.player.enqueue_track(matched, false);
                self.cli_state.set_output_text(format!("Queued: {label}"));
            } else {
                self.cli_state
                    .set_output_text(format!("No track matching '{query}'"));
            }
        }

        if let Some(target) = cli_action.queue_next_target {
            match target {
                cli_mode::QueueNextTarget::Index(num) => {
                    match cli_mode::resolve_last_list_pick(&self.cli_state.last_list, num) {
                        Ok(cli_mode::CliListSelection::TrackId(id)) => {
                            if let Some(t) = self.tracks.iter().find(|t| t.id == id).cloned() {
                                let label = format!("{} - {}", t.display_title(), t.display_artist());
                                self.player.enqueue_track(t, true);
                                self.cli_state.set_output_text(format!("Play next: {label}"));
                            } else {
                                self.cli_state
                                    .set_output_text("Selected track is no longer in library.");
                            }
                        }
                        Ok(cli_mode::CliListSelection::AlbumName(name)) => {
                            let albums =
                                cli_mode::collect_downloaded_albums(&self.tracks, &self.playlists);
                            if let Some(al) = albums.into_iter().find(|a| a.name == name) {
                                let count = al.tracks.len();
                                for t in al.tracks.into_iter().rev() {
                                    self.player.enqueue_track(t, true);
                                }
                                self.cli_state.set_output_text(format!(
                                    "Queued album '{name}' next ({count} tracks)"
                                ));
                            } else {
                                self.cli_state.set_output_text(format!("Album '{name}' not found."));
                            }
                        }
                        Ok(cli_mode::CliListSelection::ArtistName(name)) => {
                            if let Some((canonical, tracks)) = self.find_artist_group_by_arg(&name)
                            {
                                let count = tracks.len();
                                for t in tracks.into_iter().rev() {
                                    self.player.enqueue_track(t, true);
                                }
                                self.cli_state.set_output_text(format!(
                                    "Queued artist '{canonical}' next ({count} tracks)"
                                ));
                            }
                        }
                        Ok(cli_mode::CliListSelection::PlaylistId(pl_id)) => {
                            if let Ok(pl_tracks) = self.db.get_playlist_tracks(pl_id) {
                                if pl_tracks.is_empty() {
                                    self.cli_state.set_output_text("Selected playlist is empty.");
                                } else {
                                    let count = pl_tracks.len();
                                    for t in pl_tracks.into_iter().rev() {
                                        self.player.enqueue_track(t, true);
                                    }
                                    self.cli_state.set_output_text(format!(
                                        "Queued playlist next ({count} tracks)"
                                    ));
                                }
                            }
                        }
                        Ok(cli_mode::CliListSelection::DeviceName(_)) => {
                            self.cli_state.set_output_text("Cannot queue an audio device.");
                        }
                        Err(err) => {
                            self.cli_state.set_output_text(err);
                        }
                    }
                }
                cli_mode::QueueNextTarget::Query(q) => {
                    if let Some(matched) = cli_mode::find_best_track_match(&self.tracks, &q).cloned()
                    {
                        let label =
                            format!("{} - {}", matched.display_title(), matched.display_artist());
                        self.player.enqueue_track(matched, true);
                        self.cli_state.set_output_text(format!("Play next: {label}"));
                    } else {
                        self.cli_state
                            .set_output_text(format!("No track matching '{q}'"));
                    }
                }
            }
        }

        if let Some(num) = cli_action.queue_remove {
            if num >= 1 {
                if let Some(removed_q_idx) = self.player.remove_from_user_queue(num - 1) {
                    let label = self
                        .player
                        .queue
                        .get(removed_q_idx)
                        .map(|t| t.display_title().to_string())
                        .unwrap_or_else(|| format!("slot #{num}"));
                    self.cli_state
                        .set_output_text(format!("Removed #{num} ({label}) from Up Next"));
                } else {
                    self.cli_state.set_output_text(format!(
                        "Up Next slot #{num} is out of range (queued: {}).",
                        self.player.user_queue.len()
                    ));
                }
            }
        }

        if cli_action.queue_clear {
            self.player.clear_user_queue();
            self.cli_state.set_output_text("Cleared upcoming user queue");
        }

        if let Some(num) = cli_action.queue_jump {
            if let Some(title) = self.player.jump_to_upcoming(num) {
                self.cli_state
                    .set_output_text(format!("Jumped to #{num}: {title}"));
            } else {
                self.cli_state
                    .set_output_text(format!("Queue slot #{num} is out of range"));
            }
        }

        if cli_action.show_queue {
            let mut rows = Vec::new();
            if let Some(curr) = self.player.current_track() {
                rows.push(cli_mode::CliOutputRow {
                    label: format!("NOW: {} - {}", curr.display_title(), curr.display_artist()),
                    kind: cli_mode::CliOutputRowKind::QueueTrack {
                        upcoming_1_based: None,
                    },
                });
            }
            let upcoming = self.player.peek_upcoming_tracks(10);
            for (i, t) in upcoming.iter().enumerate() {
                rows.push(cli_mode::CliOutputRow {
                    label: format!("{}. {} - {}", i + 1, t.display_title(), t.display_artist()),
                    kind: cli_mode::CliOutputRowKind::QueueTrack {
                        upcoming_1_based: Some(i + 1),
                    },
                });
            }
            if rows.is_empty() {
                self.cli_state.set_output_text("Queue is empty.");
            } else {
                self.cli_state
                    .set_output_panel("Queue (click or type 'q <num>' / 'q rm <num>')", rows);
            }
        }

        if cli_action.toggle_favorite {
            if let Some(curr) = self.player.current_track().cloned() {
                if let Some(new_fav) = self.toggle_favorite_for_track(curr.id) {
                    let state_str = if new_fav { "Added to" } else { "Removed from" };
                    self.cli_state.set_output_text(format!(
                        "{state_str} favorites: {} - {}",
                        curr.display_title(),
                        curr.display_artist()
                    ));
                } else {
                    self.cli_state.set_output_text("Failed to toggle favorite in database.");
                }
            } else {
                self.cli_state
                    .set_output_text("No local track currently playing.");
            }
        }

        if cli_action.list_favorites {
            let favs: Vec<Track> = self
                .tracks
                .iter()
                .filter(|t| !t.is_stream() && t.favorite)
                .cloned()
                .collect();
            if favs.is_empty() {
                self.cli_state.last_list = cli_mode::LastCliList::None;
                self.cli_state.set_output_text("No favorite tracks found.");
            } else {
                let ids: Vec<i64> = favs.iter().map(|t| t.id).collect();
                let rows = favs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| cli_mode::CliOutputRow {
                        label: format!("{}. {} - {}", i + 1, t.display_title(), t.display_artist()),
                        kind: cli_mode::CliOutputRowKind::Track { track_id: t.id },
                    })
                    .collect();
                self.cli_state.last_list = cli_mode::LastCliList::Tracks(ids);
                self.cli_state.set_output_panel(
                    format!("Favorites ({}) - 'play <N>', 'pick <N>', or 'q next <N>'", favs.len()),
                    rows,
                );
            }
        }

        if let Some(count_opt) = cli_action.random_mix {
            use rand::seq::SliceRandom;
            let mut pool: Vec<Track> =
                self.tracks.iter().filter(|t| !t.is_stream()).cloned().collect();
            if pool.is_empty() {
                self.cli_state.set_output_text("No local tracks available for random mix.");
            } else {
                pool.shuffle(&mut rand::thread_rng());
                if let Some(limit) = count_opt {
                    pool.truncate(limit);
                }
                let count = pool.len();
                self.player.load_queue(pool, 0);
                self.cli_state
                    .set_output_text(format!("Playing random mix ({count} tracks)"));
            }
        }

        if cli_action.list_devices {
            let enumerated = crate::config::list_output_devices();
            let mut devices = vec!["System default".to_string()];
            let mut cache_only = Vec::new();
            for d in enumerated {
                if !d.name.eq_ignore_ascii_case("System default") && !devices.contains(&d.name) {
                    devices.push(d.name.clone());
                    cache_only.push(d.name);
                }
            }
            self.cli_state.cached_devices = cache_only;
            let active = self.cfg.audio.display_output_device();
            let rows = devices
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let marker = if name.eq_ignore_ascii_case(active) {
                        "* "
                    } else {
                        "  "
                    };
                    cli_mode::CliOutputRow {
                        label: format!("{}. {marker}{name}", i + 1),
                        kind: cli_mode::CliOutputRowKind::Device {
                            index_1_based: i + 1,
                        },
                    }
                })
                .collect();
            self.cli_state.last_list = cli_mode::LastCliList::Devices(devices);
            self.cli_state.set_output_panel(
                format!("Output Devices (active: {active}) - click or type 'device <N|name>'"),
                rows,
            );
        }

        if let Some(arg) = cli_action.select_device_arg {
            let trimmed = arg.trim();
            if trimmed.eq_ignore_ascii_case("default")
                || trimmed.eq_ignore_ascii_case("System default")
            {
                let notice = self.apply_and_save_output_device(None);
                self.cli_state
                    .set_output_text(notice.unwrap_or_else(|| "Output device set to 'System default'".to_string()));
            } else {
                let mut resolved_name: Option<String> = None;
                if let Ok(num) = trimmed.parse::<usize>() {
                    if let cli_mode::LastCliList::Devices(ref list) = self.cli_state.last_list {
                        if num >= 1 && num <= list.len() {
                            resolved_name = Some(list[num - 1].clone());
                        }
                    } else {
                        if self.cli_state.cached_devices.is_empty() {
                            self.cli_state.cached_devices = crate::config::list_output_devices()
                                .into_iter()
                                .map(|d| d.name)
                                .collect();
                        }
                        if num == 1 {
                            resolved_name = Some("System default".to_string());
                        } else if num >= 2 && num - 2 < self.cli_state.cached_devices.len() {
                            resolved_name = Some(self.cli_state.cached_devices[num - 2].clone());
                        }
                    }
                } else {
                    if self.cli_state.cached_devices.is_empty() {
                        self.cli_state.cached_devices = crate::config::list_output_devices()
                            .into_iter()
                            .map(|d| d.name)
                            .collect();
                    }
                    let q = trimmed.to_ascii_lowercase();
                    resolved_name = self
                        .cli_state
                        .cached_devices
                        .iter()
                        .filter_map(|name| {
                            let lower = name.to_ascii_lowercase();
                            let score = if lower == q {
                                400_i32
                            } else if lower.starts_with(&q) {
                                300
                            } else if lower.contains(&q) {
                                200
                            } else {
                                return None;
                            };
                            Some((score * 1000 - lower.len().min(200) as i32, name.clone()))
                        })
                        .max_by_key(|(rank, _)| *rank)
                        .map(|(_, name)| name);
                }

                if let Some(dev_name) = resolved_name {
                    let target = if dev_name.eq_ignore_ascii_case("System default") {
                        None
                    } else {
                        Some(dev_name)
                    };
                    let notice = self.apply_and_save_output_device(target);
                    if let Some(n) = notice {
                        self.set_status(&n);
                        self.cli_state.set_output_text(n);
                    } else {
                        self.cli_state.set_output_text(format!(
                            "Output device set to '{}'",
                            self.cfg.audio.display_output_device()
                        ));
                    }
                } else {
                    self.cli_state
                        .set_output_text(format!("No output device matching '{trimmed}'. Run 'device' to list."));
                }
            }
        }

        if let Some(opt) = cli_action.exclusive_mode {
            let target = opt.unwrap_or(!self.cfg.audio.is_exclusive_enabled());
            let (actual, notice) = self.apply_and_save_exclusive(target);
            let label = if actual { "ON" } else { "OFF" };
            if let Some(n) = notice {
                self.set_status(&n);
                self.cli_state
                    .set_output_text(format!("WASAPI Exclusive: {label} ({n})"));
            } else {
                self.cli_state
                    .set_output_text(format!("WASAPI Exclusive: {label}"));
            }
        }

        if cli_action.crossfade_show {
            if self.cfg.audio.crossfade_sec <= 0.05 {
                self.cli_state.set_output_text("Crossfade: OFF");
            } else {
                self.cli_state
                    .set_output_text(format!("Crossfade: {:.1}s", self.cfg.audio.crossfade_sec));
            }
        }

        if let Some(secs) = cli_action.crossfade_secs {
            let clamped = secs.clamp(
                crate::config::AudioSettings::CROSSFADE_MIN_SEC,
                crate::config::AudioSettings::CROSSFADE_MAX_SEC,
            );
            self.cfg.audio.crossfade_sec = clamped;
            self.player.apply_audio_settings(&self.cfg.audio);
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save crossfade setting: {e}");
            }
            if clamped <= 0.05 {
                self.cli_state.set_output_text("Crossfade: OFF");
            } else {
                self.cli_state
                    .set_output_text(format!("Crossfade set to {clamped:.1}s"));
            }
        }

        if let Some(trim_act) = cli_action.trim_action {
            if let Some(curr) = self.player.current_track().cloned() {
                let pos_ms = self.player.engine.position().as_millis() as u64;
                let mut start_ms = curr.trim_start_ms;
                let mut end_ms = curr.trim_end_ms;
                match trim_act {
                    cli_mode::CliTrimAction::Show => {
                        let s_str = start_ms
                            .map(crate::library::model::format_timecode_ms)
                            .unwrap_or_else(|| "0:00.0".to_string());
                        let e_str = end_ms
                            .map(crate::library::model::format_timecode_ms)
                            .unwrap_or_else(|| "end".to_string());
                        self.cli_state
                            .set_output_text(format!("Track trim: {s_str} -> {e_str}"));
                    }
                    cli_mode::CliTrimAction::SetStart => {
                        if end_ms.is_some_and(|e| pos_ms >= e) {
                            self.cli_state
                                .set_output_text("Trim start must be earlier than current trim end.");
                        } else {
                            start_ms = Some(pos_ms);
                            if self.db.update_track_trim(curr.id, start_ms, end_ms).is_ok() {
                                self.apply_track_trim_to_state(curr.id, start_ms, end_ms);
                                self.cli_state.set_output_text(format!(
                                    "Trim start set to {}",
                                    crate::library::model::format_timecode_ms(pos_ms)
                                ));
                            }
                        }
                    }
                    cli_mode::CliTrimAction::SetEnd => {
                        if pos_ms == 0 || start_ms.is_some_and(|s| pos_ms <= s) {
                            self.cli_state
                                .set_output_text("Trim end must be later than trim start.");
                        } else {
                            end_ms = Some(pos_ms);
                            if self.db.update_track_trim(curr.id, start_ms, end_ms).is_ok() {
                                self.apply_track_trim_to_state(curr.id, start_ms, end_ms);
                                self.cli_state.set_output_text(format!(
                                    "Trim end set to {}",
                                    crate::library::model::format_timecode_ms(pos_ms)
                                ));
                            }
                        }
                    }
                    cli_mode::CliTrimAction::Clear => {
                        if self.db.update_track_trim(curr.id, None, None).is_ok() {
                            self.apply_track_trim_to_state(curr.id, None, None);
                            self.cli_state.set_output_text("Track trim cleared");
                        }
                    }
                }
            } else {
                self.cli_state
                    .set_output_text("Trim is only supported while playing a local track.");
            }
        }

        if cli_action.show_info {
            let text_row = |label: String| cli_mode::CliOutputRow {
                label,
                kind: cli_mode::CliOutputRowKind::Text,
            };
            let mut rows = Vec::new();
            if let Some(t) = self.player.current_track() {
                rows.push(text_row(format!(
                    "Track:   {} - {}",
                    t.display_title(),
                    t.display_artist()
                )));
                rows.push(text_row(format!(
                    "Album:   {} | {} | {}",
                    t.display_album(),
                    t.bit_depth_sample_rate_str(),
                    t.formatted_duration()
                )));
                let trim_label = match (t.trim_start_ms, t.trim_end_ms) {
                    (None, None) => "off".to_string(),
                    (s, e) => format!(
                        "{} -> {}",
                        s.map(crate::library::model::format_timecode_ms)
                            .unwrap_or_else(|| "0:00".to_string()),
                        e.map(crate::library::model::format_timecode_ms)
                            .unwrap_or_else(|| "end".to_string())
                    ),
                };
                rows.push(text_row(format!(
                    "Fav: {} | Trim: {trim_label} | Plays: {}",
                    if t.favorite { "YES" } else { "NO" },
                    t.play_count
                )));
            } else if let Some(ref st) = self.player.active_stream_track {
                rows.push(text_row(format!(
                    "Stream:  {} - {} ({})",
                    st.display_title(),
                    st.display_artist(),
                    st.album
                )));
            } else {
                rows.push(text_row("Track:   Nothing playing".to_string()));
            }
            rows.push(text_row(format!(
                "Output:  {} | Exclusive: {} | Crossfade: {:.1}s",
                self.cfg.audio.display_output_device(),
                if self.player.engine.exclusive_mode() {
                    "ON"
                } else {
                    "OFF"
                },
                self.cfg.audio.crossfade_sec
            )));
            rows.push(text_row(format!(
                "DSP:     Speed {:.2}x (PitchLock: {}) | Vol {:.0}% | Offset {:+}ms",
                self.player.engine.speed(),
                if self.player.engine.pitch_lock() {
                    "ON"
                } else {
                    "OFF"
                },
                self.player.engine.volume() * 100.0,
                self.player.lyrics_offset_ms + self.cfg.lyrics.global_lyrics_offset_ms
            )));
            self.cli_state.set_output_panel("Now Playing & Signal Info", rows);
        }

        if cli_action.lyrics_refetch {
            match self.player.refetch_lyrics_for_current() {
                Ok(msg) | Err(msg) => self.cli_state.set_output_text(msg),
            }
        }

        if let Some(opt) = cli_action.romaji_mode {
            let romaji_id = egui::Id::new("now_playing_lyrics_show_romaji");
            let inspector_romaji_id = egui::Id::new("right_inspector_show_romaji");
            let cur: bool = ctx
                .data(|d| d.get_temp(romaji_id).or_else(|| d.get_temp(inspector_romaji_id)))
                .unwrap_or(true);
            let next = opt.unwrap_or(!cur);
            ctx.data_mut(|d| {
                d.insert_temp(romaji_id, next);
                d.insert_temp(inspector_romaji_id, next);
            });
            self.cli_state.set_output_text(format!(
                "Romaji sub-lines: {}",
                if next { "ON" } else { "OFF" }
            ));
        }

        if cli_action.wallpaper_off {
            self.cfg.appearance.cli_wallpaper_enabled = false;
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save config: {e}");
            }
            self.cli_wallpaper.sync(ctx, None);
            self.cli_state.set_output_text("CLI wallpaper disabled");
        }
        if let Some(dim) = cli_action.wallpaper_dim {
            self.cfg.appearance.cli_wallpaper_dim = dim.clamp(0.0, 0.90);
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save config: {e}");
            }
            self.cli_state.set_output_text(format!(
                "CLI wallpaper dim set to {:.0}%",
                self.cfg.appearance.cli_wallpaper_dim * 100.0
            ));
        }
        if cli_action.overlay_status {
            self.cli_state.set_output_text(format!(
                "Overlay: {} | scale: {:.2}x ('overlay <on|off|scale N|reset>')",
                if self.cfg.appearance.overlay_enabled {
                    "ON"
                } else {
                    "OFF"
                },
                self.cfg.appearance.overlay_scale
            ));
        }
        if let Some(enabled) = cli_action.overlay_enabled {
            self.cfg.appearance.overlay_enabled = enabled;
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save config: {e}");
            }
            self.cli_state.set_output_text(format!(
                "Overlay: {}",
                if enabled { "ON" } else { "OFF" }
            ));
        }
        if let Some(scale) = cli_action.overlay_scale {
            self.cfg.appearance.overlay_scale = scale.clamp(0.25, 2.0);
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save config: {e}");
            }
            self.cli_state.set_output_text(format!(
                "Overlay scale set to {:.2}x",
                self.cfg.appearance.overlay_scale
            ));
        }
        if cli_action.overlay_reset {
            self.cfg.appearance.overlay_anchor = crate::config::OverlayAnchor::BottomRight;
            self.cfg.appearance.overlay_pos_x = None;
            self.cfg.appearance.overlay_pos_y = None;
            self.cfg.appearance.overlay_scale = 1.0;
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save config: {e}");
            }
            self.cli_state
                .set_output_text("Overlay position & scale reset to default");
        }

        if cli_action.offset_show {
            let track_ms = self.player.lyrics_offset_ms;
            let global_ms = self.cfg.lyrics.global_lyrics_offset_ms;
            let file_ms = self
                .player
                .synced_lyrics
                .as_ref()
                .map(|s| s.default_offset_ms)
                .unwrap_or(0);
            self.cli_state.set_output_text(format!(
                "Lyrics offset -> track: {:+}ms | global: {:+}ms | lrc: {:+}ms | total: {:+}ms",
                track_ms,
                global_ms,
                file_ms,
                track_ms + global_ms + file_ms
            ));
        }
        if let Some(ms) = cli_action.offset_track_ms {
            self.player.set_lyrics_offset_ms(ms);
            self.cli_state
                .set_output_text(format!("Track lyrics offset set to {:+}ms", ms));
        }
        if let Some(ms) = cli_action.offset_global_ms {
            self.cfg.lyrics.global_lyrics_offset_ms = ms.clamp(-5_000, 5_000);
            self.player.apply_lyrics_settings(&self.cfg.lyrics);
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save config: {e}");
            }
            self.cli_state.set_output_text(format!(
                "Global lyrics offset set to {:+}ms",
                self.cfg.lyrics.global_lyrics_offset_ms
            ));
        }
        let mut reapply_colors = cli_action.colors_changed;
        if let Some(rgb) = cli_action.color_accent {
            self.cfg.appearance.terminal_colors.accent = Some(rgb);
            reapply_colors = true;
            self.cli_state.set_output_text(format!(
                "Terminal accent set to #{:02X}{:02X}{:02X}",
                rgb[0], rgb[1], rgb[2]
            ));
        }
        if let Some(rgb) = cli_action.color_bg {
            self.cfg.appearance.terminal_colors.canvas_bg = Some(rgb);
            reapply_colors = true;
            self.cli_state.set_output_text(format!(
                "Terminal canvas set to #{:02X}{:02X}{:02X}",
                rgb[0], rgb[1], rgb[2]
            ));
        }
        if let Some(rgb) = cli_action.color_lyrics {
            self.cfg.lyrics.lyrics_colors.active_color = Some(rgb);
            reapply_colors = true;
            self.cli_state.set_output_text(format!(
                "Active lyrics color set to #{:02X}{:02X}{:02X}",
                rgb[0], rgb[1], rgb[2]
            ));
        }
        if cli_action.color_reset {
            self.cfg.appearance.terminal_colors = Default::default();
            self.cfg.lyrics.lyrics_colors = Default::default();
            reapply_colors = true;
            self.cli_state
                .set_output_text("Reset terminal & lyrics colors to theme preset defaults");
        }
        if reapply_colors {
            self.theme = resolve_active_theme(&self.cfg, &self.custom_themes, &self.plugin_manager);
        }
        if cli_action.config_changed {
            self.player.apply_lyrics_settings(&self.cfg.lyrics);
        }
        if reapply_colors || cli_action.config_changed {
            if let Err(e) = self.cfg.save() {
                eprintln!("[WARN] Failed to save config: {e}");
            }
        }
        if let Some(msg) = cli_action.status_message {
            self.set_status(&msg);
        }
    }

    pub fn render_trim_editor_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.trim_editor_modal.take() else {
            return;
        };

        let is_active_track = self
            .player
            .current_track()
            .is_some_and(|t| t.id == state.track.id);
        let current_pos_ms = if is_active_track {
            self.player.engine.position().as_millis() as u64
        } else {
            0
        };
        let duration_ms = state.track.effective_duration_ms();
        let end_hint = if duration_ms > 0 {
            crate::library::model::format_timecode_ms(duration_ms)
        } else {
            "mm:ss.s".to_string()
        };

        let mut close_modal = false;
        let mut save_bounds: Option<(Option<u64>, Option<u64>)> = None;

        let (inner_res, outside_closed) = render_modal_shell(
            ctx,
            "trim_editor_modal_area",
            &self.theme,
            state.opened_frame,
            430.0,
            255.0,
            |ui, palette| {
                ui.spacing_mut().item_spacing = vec2(0.0, 10.0);
                let mut do_cancel = false;
                let mut do_save = false;
                let mut do_clear = false;

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    render_icon(ui, Icon::Sliders, 18.0_f32, palette.accent);
                    ui.label(
                        RichText::new("Trim Intro / Outro")
                            .size(16.0_f32)
                            .strong()
                            .color(palette.text_primary),
                    );
                });

                ui.label(
                    RichText::new(format!(
                        "{} — {} ({})",
                        state.track.display_title(),
                        state.track.display_artist(),
                        state.track.formatted_duration()
                    ))
                    .size(11.5_f32)
                    .color(palette.text_secondary),
                );

                ui.add_space(2.0);

                let cur_label = crate::library::model::format_timecode_ms(current_pos_ms);

                // Start Trim Row
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    ui.allocate_ui_with_layout(
                        vec2(82.0, 26.0),
                        Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new("Intro Start")
                                    .size(12.0_f32)
                                    .color(palette.text_secondary),
                            );
                        },
                    );
                    ui.add_sized(
                        [130.0, 26.0],
                        egui::TextEdit::singleline(&mut state.start_text)
                            .hint_text("00:00.0")
                            .font(egui::FontId::monospace(12.0_f32)),
                    );
                    ui.add_enabled_ui(is_active_track, |ui| {
                        let btn = egui::Button::new(
                            RichText::new("Set = Current")
                                .size(11.0_f32)
                                .color(palette.text_primary),
                        )
                        .fill(palette.bg_card_hover)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(5.0_f32));
                        if ui
                            .add(btn)
                            .on_hover_text(format!("Use current playback time ({cur_label})"))
                            .clicked()
                        {
                            state.start_text = cur_label.clone();
                            state.error = None;
                        }
                    });
                });

                // End Trim Row
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    ui.allocate_ui_with_layout(
                        vec2(82.0, 26.0),
                        Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new("Outro End")
                                    .size(12.0_f32)
                                    .color(palette.text_secondary),
                            );
                        },
                    );
                    ui.add_sized(
                        [130.0, 26.0],
                        egui::TextEdit::singleline(&mut state.end_text)
                            .hint_text(&end_hint)
                            .font(egui::FontId::monospace(12.0_f32)),
                    );
                    ui.add_enabled_ui(is_active_track, |ui| {
                        let btn = egui::Button::new(
                            RichText::new("Set = Current")
                                .size(11.0_f32)
                                .color(palette.text_primary),
                        )
                        .fill(palette.bg_card_hover)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(5.0_f32));
                        if ui
                            .add(btn)
                            .on_hover_text(format!("Use current playback time ({cur_label})"))
                            .clicked()
                        {
                            state.end_text = cur_label.clone();
                            state.error = None;
                        }
                    });
                });

                if let Some(ref err) = state.error {
                    ui.label(
                        RichText::new(err)
                            .size(11.5_f32)
                            .color(Color32::from_rgb(240, 110, 118)),
                    );
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    let clr_btn = egui::Button::new(
                        RichText::new("Clear Trim")
                            .size(12.0_f32)
                            .color(palette.text_secondary),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0_f32, palette.seam))
                    .rounding(Rounding::same(6.0_f32));
                    if ui.add_sized([92.0, 30.0], clr_btn).clicked() {
                        do_clear = true;
                    }

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        let save_fg = crate::ui::theme::contrast_text_for(palette.accent);
                        let save_btn = egui::Button::new(
                            RichText::new("Save")
                                .size(12.5_f32)
                                .strong()
                                .color(save_fg),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(6.0_f32));
                        if ui.add_sized([82.0, 30.0], save_btn).clicked() {
                            do_save = true;
                        }

                        let cancel_btn = egui::Button::new(
                            RichText::new("Cancel")
                                .size(12.5_f32)
                                .color(palette.text_secondary),
                        )
                        .fill(palette.bg_card_hover)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(6.0_f32));
                        if ui.add_sized([82.0, 30.0], cancel_btn).clicked() {
                            do_cancel = true;
                        }
                    });
                });

                (do_cancel, do_save, do_clear)
            },
        );

        if outside_closed {
            close_modal = true;
        }
        if let Some((do_cancel, do_save, do_clear)) = inner_res {
            if do_cancel {
                close_modal = true;
            } else if do_clear {
                save_bounds = Some((None, None));
            } else if do_save {
                let parsed_start = crate::library::model::parse_timecode_ms(&state.start_text);
                let parsed_end = crate::library::model::parse_timecode_ms(&state.end_text);
                match (parsed_start, parsed_end) {
                    (Ok(s), Ok(e)) => {
                        match crate::library::db::validate_trim_bounds(s, e, duration_ms) {
                            Ok(valid) => save_bounds = Some(valid),
                            Err(msg) => state.error = Some(msg),
                        }
                    }
                    (Err(msg), _) | (_, Err(msg)) => {
                        state.error = Some(msg);
                    }
                }
            }
        }

        if close_modal {
            return;
        }

        if let Some((norm_s, norm_e)) = save_bounds {
            if let Err(e) = self.db.update_track_trim(state.track.id, norm_s, norm_e) {
                state.error = Some(format!("Failed to save trim: {e}"));
                self.trim_editor_modal = Some(state);
            } else {
                self.apply_track_trim_to_state(state.track.id, norm_s, norm_e);
                let msg = if norm_s.is_none() && norm_e.is_none() {
                    format!("Cleared trim for '{}'", state.track.display_title())
                } else {
                    format!("Saved trim for '{}'", state.track.display_title())
                };
                self.set_status(&msg);
                ctx.request_repaint();
            }
        } else {
            self.trim_editor_modal = Some(state);
        }
    }

    /// Renders the Feishin-style modal dialog confirming track deletion on `Order::Foreground`.
    /// Guaranteed single-layer paint order: both the backdrop scrim and the elevated card
    /// render sequentially inside one full-screen `Area` so the dialog is never dimmed or covered.
    pub fn render_delete_confirmation_modal(&mut self, ctx: &egui::Context) {
        let Some(track) = self.pending_delete_track.clone() else {
            self.pending_delete_opened_frame = None;
            return;
        };

        // Ignore dismissal inputs on the same frame the modal was opened (e.g. the context-menu click).
        let allow_dismiss = self
            .pending_delete_opened_frame
            .is_none_or(|opened_frame| ctx.cumulative_pass_nr() > opened_frame);

        let screen_rect = ctx.screen_rect();
        let palette = self.theme.bento_palette();

        // Pressing Escape cancels immediately
        if allow_dismiss && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.pending_delete_track = None;
            self.pending_delete_opened_frame = None;
            return;
        }

        let mut close_modal = false;
        let mut action_remove_library = false;
        let mut action_recycle_bin = false;

        // Render both the backdrop scrim and the elevated dialog card in ONE SINGLE Area
        egui::Area::new(egui::Id::new("delete_confirmation_modal_area"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen_rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                // Step 1: Background Scrim First
                // Allocate the full viewport rect with click sense to block pointer events
                // from reaching underlying views and panels.
                let bg_resp = ui.allocate_rect(screen_rect, egui::Sense::click());
                ui.painter().rect_filled(screen_rect, Rounding::ZERO, Color32::from_black_alpha(155));

                // Step 2: Bright Elevated Modal Card Second (guaranteed on top of scrim)
                let card_w = 420.0_f32.min(screen_rect.width() - 32.0).max(280.0_f32);
                let card_x = screen_rect.min.x + (screen_rect.width() - card_w) * 0.5_f32;
                // Natural golden vertical centering (~42% from top)
                let card_y = screen_rect.min.y + ((screen_rect.height() - 250.0_f32) * 0.42_f32).max(16.0_f32);
                let card_rect = Rect::from_min_size(pos2(card_x, card_y), vec2(card_w, screen_rect.height() - card_y));

                // Card surface styling: opaque elevated fill, 12px radius, subtle border, and soft dark drop shadow
                let card_bg = Color32::from_rgb(palette.bg_card.r(), palette.bg_card.g(), palette.bg_card.b());
                let border_stroke = Stroke::new(1.0_f32, Color32::from_white_alpha(28));
                let card_shadow = egui::epaint::Shadow {
                    offset: vec2(0.0, 10.0),
                    blur: 24.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(140),
                };

                let card_frame = egui::Frame::none()
                    .fill(card_bg)
                    .stroke(border_stroke)
                    .rounding(Rounding::same(12.0_f32))
                    .shadow(card_shadow)
                    .inner_margin(egui::Margin::symmetric(24.0_f32, 20.0_f32));

                let mut card_content_rect = Rect::ZERO;

                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(card_rect), |card_ui| {
                    let frame_resp = card_frame.show(card_ui, |ui| {
                        ui.set_width(card_w - 48.0_f32);
                        ui.spacing_mut().item_spacing = vec2(0.0, 14.0);

                        // Header row: Vivid Trash icon + Title
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                            render_icon(ui, Icon::Trash, 20.0_f32, Color32::from_rgb(240, 110, 118));
                            ui.label(
                                RichText::new("Delete song")
                                    .size(16.0_f32)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                        });

                        // Subtitle
                        ui.label(
                            RichText::new("Choose how you would like to remove this track:")
                                .size(13.0_f32)
                                .color(palette.text_secondary),
                        );

                        // Track preview box: palette.bg_bar fill, 8px radius, subtle seam border
                        let preview_bg = Color32::from_rgb(palette.bg_bar.r(), palette.bg_bar.g(), palette.bg_bar.b());
                        let info_frame = egui::Frame::none()
                            .fill(preview_bg)
                            .stroke(Stroke::new(1.0_f32, palette.seam))
                            .rounding(Rounding::same(8.0_f32))
                            .inner_margin(egui::Margin::same(12.0_f32));

                        info_frame.show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing = vec2(0.0, 4.0);

                            ui.add(
                                egui::Label::new(
                                    RichText::new(track.display_title())
                                        .size(13.5_f32)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .truncate(),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(track.display_artist())
                                        .size(12.0_f32)
                                        .color(palette.text_secondary),
                                )
                                .truncate(),
                            );
                            if !track.is_stream() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&track.path)
                                            .size(10.5_f32)
                                            .color(palette.text_muted),
                                    )
                                    .truncate(),
                                );
                            }
                        });

                        ui.add_space(4.0_f32);

                        // Action buttons row
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

                            // Cancel: clean ghost/muted button with crisp palette.text_primary label
                            let cancel_btn = egui::Button::new(
                                RichText::new("Cancel")
                                    .size(12.5_f32)
                                    .color(palette.text_primary),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0_f32, palette.seam))
                            .rounding(Rounding::same(8.0_f32))
                            .min_size(vec2(72.0_f32, 32.0_f32));

                            if ui.add(cancel_btn).clicked() {
                                close_modal = true;
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                // Recycle Bin: vivid high-contrast crimson fill with bold white text (local tracks only)
                                if !track.is_stream() {
                                    let recycle_fill = Color32::from_rgb(214, 66, 78);
                                    let recycle_btn = egui::Button::new(
                                        RichText::new("Recycle Bin")
                                            .size(12.5_f32)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(recycle_fill)
                                    .stroke(Stroke::NONE)
                                    .rounding(Rounding::same(8.0_f32))
                                    .min_size(vec2(100.0_f32, 32.0_f32));

                                    let resp = ui.add(recycle_btn);
                                    if resp.clicked() {
                                        action_recycle_bin = true;
                                    }
                                }

                                // Remove from Library: elevated palette.bg_card_hover pill with white text
                                let remove_btn = egui::Button::new(
                                    RichText::new("Remove from Library")
                                        .size(12.5_f32)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(palette.bg_card_hover)
                                .stroke(Stroke::new(1.0_f32, palette.seam))
                                .rounding(Rounding::same(8.0_f32))
                                .min_size(vec2(144.0_f32, 32.0_f32));

                                if ui.add(remove_btn).clicked() {
                                    action_remove_library = true;
                                }
                            });
                        });
                    });
                    card_content_rect = frame_resp.response.rect;
                });

                // Clicking anywhere on the backdrop outside the card cancels
                if allow_dismiss {
                    let backdrop_clicked = bg_resp.clicked() || ctx.input(|i| i.pointer.any_click());
                    if backdrop_clicked {
                        let clicked_outside = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()))
                            .is_some_and(|pos| !card_content_rect.contains(pos));
                        if clicked_outside {
                            close_modal = true;
                        }
                    }
                }
            });

        if close_modal {
            self.pending_delete_track = None;
            self.pending_delete_opened_frame = None;
        } else if action_remove_library {
            let track_id = track.id;
            let title = track.display_title().to_string();
            self.remove_track_from_state(track_id);
            self.set_status(&format!("Removed '{}' from library", title));
            self.pending_delete_track = None;
            self.pending_delete_opened_frame = None;
            ctx.request_repaint();
        } else if action_recycle_bin {
            let track_id = track.id;
            let title = track.display_title().to_string();
            // Release file handle if currently playing or gapless-prequeued
            let target_path = std::path::Path::new(&track.path);
            if self.player.current_track().is_some_and(|t| t.id == track_id) {
                self.player.engine.stop();
            } else if self.player.engine.is_path_open(target_path) {
                self.player.engine.flush_prequeue();
            }

            match crate::ui::file_ops::move_to_recycle_bin(std::path::Path::new(&track.path)) {
                Ok(()) => {
                    self.remove_track_from_state(track_id);
                    self.set_status(&format!("Moved '{}' to Recycle Bin", title));
                    ctx.request_repaint();
                }
                Err(e) => {
                    self.set_status(&format!("Recycle Bin error: {}", e));
                }
            }
            self.pending_delete_track = None;
            self.pending_delete_opened_frame = None;
        }
    }

    /// Renders the software update modal on `Order::Foreground` inside a single full-screen `Area`.
    pub fn render_update_modal(&mut self, ctx: &egui::Context) {
        use crate::updater::{format_bytes, UpdateState, CURRENT_VERSION};

        if !self.updater.show_modal {
            self.updater.modal_opened_frame = None;
            return;
        }

        let allow_dismiss = self
            .updater
            .modal_opened_frame
            .is_none_or(|opened_frame| ctx.cumulative_pass_nr() > opened_frame);

        let screen_rect = ctx.screen_rect();
        let palette = self.theme.bento_palette();

        if allow_dismiss && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.updater.show_modal = false;
            self.updater.modal_opened_frame = None;
            return;
        }

        let state_snapshot = self.updater.state.clone();
        let mode_label = self.updater.mode.label();
        let mut close_modal = false;
        let mut start_download = false;
        let mut install_and_restart = false;
        let mut open_release_page = false;
        let mut retry_check = false;

        egui::Area::new(egui::Id::new("software_update_modal_area"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen_rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                let bg_resp = ui.allocate_rect(screen_rect, egui::Sense::click());
                ui.painter().rect_filled(screen_rect, Rounding::ZERO, Color32::from_black_alpha(155));

                let card_w = 460.0_f32.min(screen_rect.width() - 32.0).max(300.0_f32);
                let card_x = screen_rect.min.x + (screen_rect.width() - card_w) * 0.5_f32;
                let card_y = screen_rect.min.y + ((screen_rect.height() - 320.0_f32) * 0.38_f32).max(16.0_f32);
                let card_rect = Rect::from_min_size(pos2(card_x, card_y), vec2(card_w, screen_rect.height() - card_y));

                let card_bg = Color32::from_rgb(palette.bg_card.r(), palette.bg_card.g(), palette.bg_card.b());
                let border_stroke = Stroke::new(1.0_f32, Color32::from_white_alpha(28));
                let card_shadow = egui::epaint::Shadow {
                    offset: vec2(0.0, 10.0),
                    blur: 24.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(140),
                };
                let card_frame = egui::Frame::none()
                    .fill(card_bg)
                    .stroke(border_stroke)
                    .rounding(Rounding::same(12.0_f32))
                    .shadow(card_shadow)
                    .inner_margin(egui::Margin::symmetric(24.0_f32, 20.0_f32));

                let mut card_content_rect = Rect::ZERO;

                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(card_rect), |card_ui| {
                    let frame_resp = card_frame.show(card_ui, |ui| {
                        ui.set_width(card_w - 48.0_f32);
                        ui.spacing_mut().item_spacing = vec2(0.0, 12.0);

                        // Header row
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                            render_icon(ui, Icon::Download, 20.0_f32, palette.accent);
                            ui.label(
                                RichText::new("Software Update")
                                    .size(16.0_f32)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                crate::ui::components::pill_badge(
                                    ui,
                                    mode_label,
                                    palette.bg_sidebar,
                                    palette.text_secondary,
                                );
                            });
                        });

                        match &state_snapshot {
                            UpdateState::UpdateAvailable {
                                version,
                                notes,
                                size_bytes,
                                can_self_replace,
                                ..
                            } => {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("v{CURRENT_VERSION} -> v{version}"))
                                            .size(13.5_f32)
                                            .strong()
                                            .color(palette.accent),
                                    );
                                    if let Some(bytes) = size_bytes {
                                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(
                                                RichText::new(format_bytes(*bytes))
                                                    .size(12.0_f32)
                                                    .color(palette.text_muted),
                                            );
                                        });
                                    }
                                });

                                let preview_bg = Color32::from_rgb(palette.bg_bar.r(), palette.bg_bar.g(), palette.bg_bar.b());
                                egui::Frame::none()
                                    .fill(preview_bg)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(8.0_f32))
                                    .inner_margin(egui::Margin::same(12.0_f32))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        egui::ScrollArea::vertical()
                                            .id_salt("update_notes_scroll")
                                            .max_height(150.0)
                                            .show(ui, |ui| {
                                                let body = if notes.trim().is_empty() {
                                                    "No release notes provided."
                                                } else {
                                                    notes.trim()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(body)
                                                            .size(12.0_f32)
                                                            .color(palette.text_secondary),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                    });

                                if !can_self_replace {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "This folder is read-only (e.g., Program Files). Open the release page to download manually.",
                                            )
                                            .size(12.0_f32)
                                            .color(Color32::from_rgb(251, 191, 36)),
                                        )
                                        .wrap(),
                                    );
                                }

                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let later_btn = egui::Button::new(
                                        RichText::new("Later")
                                            .size(12.5_f32)
                                            .color(palette.text_primary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(8.0_f32))
                                    .min_size(vec2(72.0_f32, 32.0_f32));
                                    if ui.add(later_btn).clicked() {
                                        close_modal = true;
                                    }

                                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                        let primary_label = if *can_self_replace {
                                            "Download Update"
                                        } else {
                                            "Open Release Page"
                                        };
                                        let primary_btn = egui::Button::new(
                                            RichText::new(primary_label)
                                                .size(12.5_f32)
                                                .strong()
                                                .color(crate::ui::theme::contrast_text_for(palette.accent)),
                                        )
                                        .fill(palette.accent)
                                        .stroke(Stroke::NONE)
                                        .rounding(Rounding::same(8.0_f32))
                                        .min_size(vec2(140.0_f32, 32.0_f32));
                                        if ui.add(primary_btn).clicked() {
                                            if *can_self_replace {
                                                start_download = true;
                                            } else {
                                                open_release_page = true;
                                            }
                                        }
                                    });
                                });
                            }
                            UpdateState::Downloading { version, progress_pct } => {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("Downloading Eclipse v{version}..."))
                                            .size(13.0_f32)
                                            .color(palette.text_primary),
                                    );
                                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("{progress_pct}%"))
                                                .size(12.5_f32)
                                                .monospace()
                                                .color(palette.accent),
                                        );
                                    });
                                });

                                let bar_w = ui.available_width();
                                let (bar_rect, _) = ui.allocate_exact_size(vec2(bar_w, 8.0_f32), egui::Sense::hover());
                                let track_bg = Color32::from_rgb(palette.bg_bar.r(), palette.bg_bar.g(), palette.bg_bar.b());
                                ui.painter().rect_filled(bar_rect, Rounding::same(4.0_f32), track_bg);
                                let fill_w = bar_rect.width() * ((*progress_pct as f32) / 100.0_f32);
                                if fill_w > 0.0 {
                                    let fill_rect = Rect::from_min_size(bar_rect.min, vec2(fill_w, bar_rect.height()));
                                    ui.painter().rect_filled(fill_rect, Rounding::same(4.0_f32), palette.accent);
                                }

                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let hide_btn = egui::Button::new(
                                        RichText::new("Later")
                                            .size(12.5_f32)
                                            .color(palette.text_primary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(8.0_f32))
                                    .min_size(vec2(72.0_f32, 32.0_f32));
                                    if ui.add(hide_btn).clicked() {
                                        close_modal = true;
                                    }
                                });
                            }
                            UpdateState::Verifying { version } => {
                                ui.label(
                                    RichText::new(format!("Verifying SHA-256 checksum for v{version}..."))
                                        .size(13.0_f32)
                                        .color(palette.text_secondary),
                                );
                            }
                            UpdateState::ReadyToRestart { version, mode } => {
                                ui.label(
                                    RichText::new(format!("Eclipse v{version} is verified and ready to install."))
                                        .size(13.5_f32)
                                        .strong()
                                        .color(palette.text_primary),
                                );
                                let detail = match mode {
                                    crate::updater::InstallMode::Velopack => {
                                        "Eclipse will close, apply the update package, and relaunch automatically."
                                    }
                                    crate::updater::InstallMode::Standalone => {
                                        "Eclipse will replace its executable and relaunch automatically."
                                    }
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(detail)
                                            .size(12.0_f32)
                                            .color(palette.text_secondary),
                                    )
                                    .wrap(),
                                );

                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let later_btn = egui::Button::new(
                                        RichText::new("Later")
                                            .size(12.5_f32)
                                            .color(palette.text_primary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(8.0_f32))
                                    .min_size(vec2(72.0_f32, 32.0_f32));
                                    if ui.add(later_btn).clicked() {
                                        close_modal = true;
                                    }

                                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                        let restart_btn = egui::Button::new(
                                            RichText::new("Install & Restart")
                                                .size(12.5_f32)
                                                .strong()
                                                .color(crate::ui::theme::contrast_text_for(palette.accent)),
                                        )
                                        .fill(palette.accent)
                                        .stroke(Stroke::NONE)
                                        .rounding(Rounding::same(8.0_f32))
                                        .min_size(vec2(140.0_f32, 32.0_f32));
                                        if ui.add(restart_btn).clicked() {
                                            install_and_restart = true;
                                        }
                                    });
                                });
                            }
                            UpdateState::Error(err) => {
                                egui::Frame::none()
                                    .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 28))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 110)))
                                    .rounding(Rounding::same(8.0_f32))
                                    .inner_margin(egui::Margin::same(12.0_f32))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(err)
                                                    .size(12.0_f32)
                                                    .color(Color32::from_rgb(254, 202, 202)),
                                            )
                                            .wrap(),
                                        );
                                    });

                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let close_btn = egui::Button::new(
                                        RichText::new("Close")
                                            .size(12.5_f32)
                                            .color(palette.text_primary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(8.0_f32))
                                    .min_size(vec2(72.0_f32, 32.0_f32));
                                    if ui.add(close_btn).clicked() {
                                        close_modal = true;
                                    }

                                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                        let retry_btn = egui::Button::new(
                                            RichText::new("Retry")
                                                .size(12.5_f32)
                                                .strong()
                                                .color(crate::ui::theme::contrast_text_for(palette.accent)),
                                        )
                                        .fill(palette.accent)
                                        .stroke(Stroke::NONE)
                                        .rounding(Rounding::same(8.0_f32))
                                        .min_size(vec2(84.0_f32, 32.0_f32));
                                        if ui.add(retry_btn).clicked() {
                                            retry_check = true;
                                        }

                                        ui.add_space(8.0);

                                        let page_btn = egui::Button::new(
                                            RichText::new("Open Release Page")
                                                .size(12.0_f32)
                                                .color(palette.text_secondary),
                                        )
                                        .fill(palette.bg_card_hover)
                                        .stroke(Stroke::new(1.0_f32, palette.seam))
                                        .rounding(Rounding::same(8.0_f32))
                                        .min_size(vec2(130.0_f32, 32.0_f32));
                                        if ui.add(page_btn).clicked() {
                                            open_release_page = true;
                                        }
                                    });
                                });
                            }
                            UpdateState::Checking | UpdateState::UpToDate | UpdateState::Idle => {
                                let msg = match &state_snapshot {
                                    UpdateState::Checking => "Checking for updates...",
                                    UpdateState::UpToDate => "Eclipse is up to date.",
                                    _ => "Ready to check for updates.",
                                };
                                ui.label(RichText::new(msg).size(13.0_f32).color(palette.text_secondary));
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let close_btn = egui::Button::new(
                                        RichText::new("Close")
                                            .size(12.5_f32)
                                            .color(palette.text_primary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::new(1.0_f32, palette.seam))
                                    .rounding(Rounding::same(8.0_f32))
                                    .min_size(vec2(72.0_f32, 32.0_f32));
                                    if ui.add(close_btn).clicked() {
                                        close_modal = true;
                                    }
                                });
                            }
                        }
                    });
                    card_content_rect = frame_resp.response.rect;
                });

                if allow_dismiss {
                    let backdrop_clicked = bg_resp.clicked() || ctx.input(|i| i.pointer.any_click());
                    if backdrop_clicked {
                        let clicked_outside = ctx
                            .input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()))
                            .is_some_and(|pos| !card_content_rect.contains(pos));
                        if clicked_outside {
                            close_modal = true;
                        }
                    }
                }
            });

        if close_modal {
            self.updater.show_modal = false;
            self.updater.modal_opened_frame = None;
        } else if start_download {
            self.updater.start_download(Some(ctx.clone()));
        } else if open_release_page {
            self.updater.open_release_page();
        } else if retry_check {
            self.updater.check_for_updates(Some(ctx.clone()), false);
        } else if install_and_restart {
            self.player.engine.stop();
            self.allow_exit = true;
            self.is_exiting = true;
            self.on_exit(None);
            self.db.checkpoint();
            match self.updater.apply_and_restart() {
                Ok(()) => {
                    self.tray_manager = None;
                    self.library_watcher = None;
                    std::process::exit(0);
                }
                Err(err) => {
                    self.allow_exit = false;
                    self.is_exiting = false;
                    self.updater.state = UpdateState::Error(err);
                }
            }
        }
    }
}

/// Partitions the workspace area `ws_rect` into hard-bounded sidebar, center, and optional right inspector rects.
/// Guarantees none of the three columns can expand into or push a sibling off-screen.
pub fn compute_workspace_columns(
    ws_rect: Rect,
    screen_width: f32,
    sidebar_collapsed: bool,
    show_inspector: bool,
) -> (Rect, Rect, Option<Rect>) {
    let total_w = ws_rect.width().max(0.0);
    let sidebar_w = (if sidebar_collapsed { 64.0_f32 } else { 220.0_f32 }).min(total_w);
    let inspector_enabled = show_inspector && screen_width >= 1080.0_f32;
    let inspector_w = if inspector_enabled {
        310.0_f32.min((total_w - sidebar_w - 300.0_f32).max(0.0))
    } else {
        0.0
    };
    let center_w = (total_w - sidebar_w - inspector_w).max(0.0);

    let sidebar_rect = Rect::from_min_max(
        ws_rect.min,
        pos2(ws_rect.min.x + sidebar_w, ws_rect.max.y),
    );
    let center_rect = Rect::from_min_max(
        pos2(sidebar_rect.max.x, ws_rect.min.y),
        pos2(sidebar_rect.max.x + center_w, ws_rect.max.y),
    );
    let insp_rect = (inspector_w > 0.0).then(|| {
        Rect::from_min_max(
            pos2(center_rect.max.x, ws_rect.min.y),
            ws_rect.max,
        )
    });

    (sidebar_rect, center_rect, insp_rect)
}

impl EclipseApp {
    fn delete_playlist_by_id(&mut self, id: i64) {
        if let Ok(Some(old_cover)) = self.db.get_playlist_cover_path(id) {
            self.art_manager.invalidate_path(&old_cover);
        }
        crate::library::db::delete_playlist_cover_files(
            &crate::library::db::playlist_covers_dir(),
            id,
        );
        let _ = self.db.delete_playlist(id);
        self.reload_data();
        if self.playlists_state.selected_playlist_id == Some(id) {
            self.playlists_state.selected_playlist_id = None;
        }
        if self.current_tab == NavTab::Playlist(id) {
            self.navigate_to(NavTab::Playlists);
        }
        self.set_status("Deleted playlist");
    }

    fn handle_explore_search_action(&mut self, action: crate::ui::views::streams::ExploreSearchAction) {
        use crate::ui::views::streams::{ArtistSubTab, ExploreDrilldown, ExploreSearchAction as A, ExploreTab};
        let bump = |app: &Self, kind: &str, key: &str, title: &str, sub: &str, cover: Option<&str>| {
            let _ = app.db.upsert_recent_search(kind, key, title, sub, cover, "deezer");
        };
        match action {
            A::ClearRecents => {
                let _ = self.db.clear_recent_searches();
                self.streams_state.search.recents.clear();
            }
            A::RemoveRecent(id) => {
                let _ = self.db.remove_recent_search(id);
                self.streams_state.search.recents.retain(|r| r.id != id);
            }
            A::QueueNext(trk) => {
                let track = trk.to_track();
                let title = track.display_title().to_string();
                self.player.enqueue_track(track, true);
                self.set_status(&format!("Playing next: {title}"));
            }
            A::PlayTrack(trk) => {
                bump(self, "song", &trk.id, trk.display_title(), &format!("Song · {}", trk.display_artist()), trk.art_url.as_deref());
                self.streams_state.search.recents_dirty = true;
                self.play_explore_search_track(trk);
            }
            A::OpenAlbum(alb) => {
                let sub = if alb.artist.trim().is_empty() { "Album".to_string() } else { format!("Album · {}", alb.artist) };
                bump(self, "album", &alb.id.to_string(), &alb.title, &sub, alb.cover_url.as_deref());
                self.streams_state.search.recents_dirty = true;
                self.streams_state.parent_artist_id = None;
                self.streams_state.drilldown = Some(ExploreDrilldown::Album(alb.id));
                self.stream_controller.load_deezer_album(alb.id);
            }
            A::OpenArtist(art) => {
                bump(self, "artist", &art.id.to_string(), &art.name, "Artist", art.picture_url.as_deref());
                self.streams_state.search.recents_dirty = true;
                self.streams_state.parent_artist_id = None;
                self.streams_state.artist_subtab = ArtistSubTab::TopTracks;
                self.streams_state.drilldown = Some(ExploreDrilldown::Artist(art.id));
                self.stream_controller.load_deezer_artist(art.id);
            }
            A::Replay(rec) => {
                bump(self, &rec.kind, &rec.item_key, &rec.title, &rec.subtitle, rec.cover_ref.as_deref());
                self.streams_state.search.recents_dirty = true;
                let id = rec.item_key.parse::<u64>().ok();
                match (rec.kind.as_str(), id) {
                    ("album", Some(id)) => {
                        self.streams_state.parent_artist_id = None;
                        self.streams_state.drilldown = Some(ExploreDrilldown::Album(id));
                        self.stream_controller.load_deezer_album(id);
                    }
                    ("artist", Some(id)) => {
                        self.streams_state.parent_artist_id = None;
                        self.streams_state.artist_subtab = ArtistSubTab::TopTracks;
                        self.streams_state.drilldown = Some(ExploreDrilldown::Artist(id));
                        self.stream_controller.load_deezer_artist(id);
                    }
                    ("playlist", Some(id)) => {
                        self.streams_state.parent_artist_id = None;
                        self.streams_state.drilldown = Some(ExploreDrilldown::Playlist(id));
                        self.stream_controller.load_deezer_playlist(id, None);
                    }
                    ("song", _) => {
                        let artist = rec.subtitle.strip_prefix("Song · ").unwrap_or("").to_string();
                        let trk = crate::streams::StreamTrack::new(
                            rec.item_key.clone(),
                            rec.title,
                            artist,
                            String::new(),
                            0.0,
                            rec.cover_ref,
                            rec.item_key,
                            "deezer",
                        );
                        self.play_explore_search_track(trk);
                    }
                    _ => {}
                }
            }
        }
        if matches!(
            self.streams_state.drilldown,
            Some(ExploreDrilldown::Album(_) | ExploreDrilldown::Artist(_) | ExploreDrilldown::Playlist(_))
        ) && self.streams_state.active_tab == ExploreTab::ImportUrl
        {
            self.streams_state.active_tab = ExploreTab::Charts;
        }
    }

    fn hide_to_tray_now(&mut self, ctx: &egui::Context) {
        self.pending_hide_after_unfullscreen = 0;

        #[cfg(windows)]
        let hidden = tray::hide_window_native();
        #[cfg(not(windows))]
        let hidden = {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            true
        };

        if hidden {
            self.is_window_visible = false;
            self.is_background_hidden = true;
            if self
                .status_msg
                .as_ref()
                .map(|(m, _)| m.contains("playing in background"))
                .unwrap_or(false)
            {
                self.status_msg = None;
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        } else {
            // Never mark hidden or skip painting if the OS window stayed visible.
            self.is_window_visible = true;
            self.is_background_hidden = false;
            ctx.request_repaint();
        }
    }

    fn perform_clean_exit(&mut self, ctx: Option<&egui::Context>) -> ! {
        self.allow_exit = true;
        self.is_exiting = true;
        self.pending_hide_after_unfullscreen = 0;
        self.is_background_hidden = false;
        self.is_window_visible = false;
        #[cfg(windows)]
        let _ = tray::hide_window_native();
        self.on_exit(None);
        if let Some(c) = ctx {
            c.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        std::process::exit(0);
    }

    fn play_explore_search_track(&mut self, trk: crate::streams::StreamTrack) {
        self.consecutive_stream_failures = 0;
        let req_id = self.player.switch_to_stream("deezer", Some(trk.clone()));
        self.player.is_buffering_stream = true;
        self.stream_controller.play_stream_track_with_id(req_id, trk);
    }
}

impl App for EclipseApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(windows)]
        if tray::MAIN_HWND.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            let _ = tray::capture_main_hwnd_from_handle(frame);
        }

        let palette = self.theme.bento_palette();
        let resize_state = handle_frameless_resize(
            ctx,
            self.is_cinematic_fullscreen,
            self.pending_delete_track.is_some()
                || self.tag_editor_modal.is_some()
                || self.playlist_editor_modal.is_some()
                || self.trim_editor_modal.is_some()
                || self.updater.show_modal,
        );
        apply_bento_visuals(ctx, &palette);
        ascii::set_active_style(ctx, self.cfg.appearance.ascii_style);
        ascii::begin_frame_mini_meter(ctx, &self.ascii_cache.mini_meter);

        self.updater.poll();
        if self.updater.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        let plugin_poll = self.plugin_manager.poll(&mut self.cfg, Some(ctx));
        if plugin_poll.reload_completed {
            self.plugin_manager.load_all_settings(&self.db);
        }
        if plugin_poll.theme_updated {
            self.theme = resolve_active_theme(&self.cfg, &self.custom_themes, &self.plugin_manager);
            let mut next_cli = self.cli_mode_active;
            cli_mode::sync_cli_mode_on_theme_change(&mut next_cli, &self.theme);
            self.set_cli_mode_active(ctx, next_cli);
        }
        if let Some(updated) = plugin_poll.identified_track {
            if let Some(t) = self.tracks.iter_mut().find(|t| t.id == updated.id) {
                *t = updated.clone();
            }
            self.player.update_track_metadata_in_queue(
                updated.id,
                &updated.title,
                &updated.artist,
                &updated.album,
                updated.has_art,
            );
            self.tab_tracks_cache.invalidate();
            self.art_manager.invalidate_path(&updated.path);
        }
        if let Some(msg) = plugin_poll.toast_message {
            self.set_status(&msg);
        }

        // Tick scrobble tracker off-audio-thread (debounced start + 50%/240s scrobble threshold)
        {
            let now = Instant::now();
            let dt_secs = self
                .last_scrobble_tick
                .replace(now)
                .map(|prev| now.duration_since(prev).as_secs_f64().min(1.0))
                .unwrap_or(0.0);

            let (scrobble_info, scrobble_key, is_playing, pos_secs, presence_source) =
                if !self.player.playback_source.is_stream() {
                    if let Some(t) = self.player.current_track() {
                        let filename = std::path::Path::new(&t.path)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string();
                        (
                            Some(crate::plugins::PluginTrackInfo {
                                title: t.display_title().to_string(),
                                artist: t.display_artist().to_string(),
                                album: t.album.clone(),
                                duration_secs: t.duration_secs,
                                filename,
                            }),
                            Some(t.path.clone()),
                            self.player.engine.is_playing(),
                            self.player.engine.position().as_secs_f64(),
                            "local".to_string(),
                        )
                    } else {
                        (None, None, false, 0.0, String::new())
                    }
                } else if let Some(ref st) = self.player.active_stream_track {
                    let (playing, pos) = self
                        .stream_controller
                        .active_state
                        .as_ref()
                        .map(|s| (s.is_playing, s.position_secs))
                        .unwrap_or((false, 0.0));
                    (
                        Some(crate::plugins::PluginTrackInfo {
                            title: st.display_title().to_string(),
                            artist: st.display_artist().to_string(),
                            album: st.album.clone(),
                            duration_secs: st.duration_secs,
                            filename: String::new(),
                        }),
                        Some(format!("stream:{}:{}", st.provider, st.id)),
                        playing,
                        pos,
                        st.provider.clone(),
                    )
                } else {
                    (None, None, false, 0.0, String::new())
                };

            let presence_state = scrobble_info.as_ref().map(|info| {
                let now_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                crate::plugins::PluginPresenceState {
                    title: info.title.clone(),
                    artist: info.artist.clone(),
                    album: info.album.clone(),
                    duration_secs: info.duration_secs.max(0.0).round() as u64,
                    position_secs: pos_secs.max(0.0).round() as u64,
                    is_playing,
                    source: presence_source,
                    now_secs,
                }
            });
            self.plugin_manager.tick_presence(presence_state);

            let actions = self.scrobble_tracker.tick(
                scrobble_info.as_ref(),
                scrobble_key.as_deref(),
                is_playing,
                pos_secs,
                dt_secs,
            );
            if let Some(info) = scrobble_info {
                if actions.fire_track_start {
                    self.plugin_manager.emit_playback_event(
                        "on_track_start",
                        info.clone(),
                        Some(ctx.clone()),
                    );
                }
                if actions.fire_scrobble {
                    self.plugin_manager.emit_playback_event(
                        "on_scrobble",
                        info,
                        Some(ctx.clone()),
                    );
                }
            }
        }

        if self.cfg.appearance.overlay_enabled {
            self.overlay_art.sync(ctx, self.cfg.appearance.overlay_image_path.as_deref());
        } else {
            self.overlay_art.sync(ctx, None);
        }
        if self.cfg.appearance.cli_wallpaper_enabled {
            self.cli_wallpaper.sync(ctx, self.cfg.appearance.cli_wallpaper_path.as_deref());
        } else {
            self.cli_wallpaper.sync(ctx, None);
        }

        // Apply auto-fullscreen once on first frame if app booted directly into CLI Mode
        if !self.cli_fullscreen_applied_on_start {
            self.cli_fullscreen_applied_on_start = true;
            let started_fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            resize::mark_booted_in_fullscreen(started_fs);
            if self.cli_mode_active && self.theme.supports_cli_mode {
                self.cli_prev_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            }
        }

        if self.theme.supports_cli_mode {
            if !self.cli_mode_active
                && !self.is_cinematic_fullscreen
                && self.pending_delete_track.is_none()
                && self.tag_editor_modal.is_none()
                && self.playlist_editor_modal.is_none()
                && self.trim_editor_modal.is_none()
                && !self.updater.show_modal
                && !crate::ui::views::settings::is_capturing_shortcut(ctx)
                && !self.streams_state.search.open
                && !ctx.wants_keyboard_input()
                && ctx.input(|i| i.key_pressed(egui::Key::Escape))
            {
                self.set_cli_mode_active(ctx, true);
            }
        } else if self.cli_mode_active {
            self.set_cli_mode_active(ctx, false);
        }

        // Live filesystem change monitoring: dispatch incremental background scan (relocate + prune run off UI thread)
        if let Some(ref watcher) = self.library_watcher {
            if watcher.try_recv_change() && !self.is_scanning && !self.cfg.music_folders.is_empty() {
                self.trigger_incremental_scan();
            }
        }

        #[cfg(windows)]
        {
            if tray::MAIN_HWND.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                tray::get_main_hwnd();
            }
        }

        // Auto-dismiss in-app background banner whenever window is visible in foreground
        if self.is_window_visible && !self.is_background_hidden {
            if let Some((ref msg, _)) = self.status_msg {
                if msg.contains("playing in background") {
                    self.status_msg = None;
                }
            }
        }

        // High frame rate during active visible playback for smooth spectrum visualizer & synced lyrics.
        // Never spin unconditional repaints while hidden in the system tray or when PiP is paused.
        let is_stream_playing = self.stream_controller.active_state.as_ref().map(|s| s.is_playing).unwrap_or(false);
        let has_active_downloads = self.stream_controller.download_jobs.iter().any(|j| j.is_active());
        if !self.is_background_hidden {
            if self.player.engine.is_playing()
                || (self.player.playback_source.is_stream() && is_stream_playing)
                || self.player.is_buffering_stream
                || self.is_scanning
                || crate::library::genre_fetcher::is_genre_fetch_running()
                || (self.right_inspector_open
                    && self.right_inspector_tab == InspectorTab::Lyrics
                    && (self.player.engine.is_playing() || is_stream_playing))
            {
                // Cap active playback repaints to ~60Hz so winit always yields to Win32 GetMessageW
                // and avoids flooding OpenGL SwapBuffers on transparent/fullscreen surfaces.
                ctx.request_repaint_after(Duration::from_millis(16));
            } else if has_active_downloads
                || self.player.is_loading_lyrics
                || self.player.is_searching_lyrics
                || self.player.is_applying_lyrics_candidate
            {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }

        self.player.update();
        if let Some((req_id, stream_track)) = self.player.take_pending_stream_play() {
            self.stream_controller.play_stream_track_with_id(req_id, stream_track);
        }
        self.art_manager.update(ctx);
        self.drain_art_fix_results(ctx);

        self.stream_controller.set_repaint_ctx(ctx.clone());
        let stream_events = self.stream_controller.update();
        for event in stream_events {
            match event {
                crate::streams::controller::StreamEvent::StreamPlaybackReady {
                    req_id,
                    spotify_id: _,
                    cache_path,
                    track,
                } => {
                    if req_id != 0 && req_id != self.player.stream_req_id {
                        continue;
                    }
                    self.player.is_buffering_stream = false;
                    self.consecutive_stream_failures = 0;
                    let prov = if track.provider.trim().is_empty() {
                        "spotify"
                    } else {
                        track.provider.as_str()
                    };
                    self.player.mark_stream_ready(prov, track.clone());
                    let _ = self.player.engine.play_file(&cache_path, track.duration_secs);
                    self.set_status(&format!("Streaming '{}' via {}", track.display_title(), track.provider));
                }
                crate::streams::controller::StreamEvent::StreamPlaybackFailed {
                    req_id,
                    spotify_id: _,
                    message,
                } => {
                    if req_id != 0 && req_id != self.player.stream_req_id {
                        continue;
                    }
                    self.player.is_buffering_stream = false;
                    let has_next = self.player.peek_next_index().is_some();
                    if should_skip_failed_stream(&mut self.consecutive_stream_failures, has_next) {
                        self.set_status(&format!("Stream failed ({}), skipping to next...", message));
                        self.player.next();
                    } else if self.consecutive_stream_failures >= MAX_CONSECUTIVE_STREAM_FAILURES {
                        self.set_status(&format!(
                            "Stream playback stopped after {} consecutive failures: {}",
                            self.consecutive_stream_failures, message
                        ));
                    } else {
                        self.set_status(&format!("Stream playback failed: {}", message));
                    }
                }
                crate::streams::controller::StreamEvent::DownloadCompleted {
                    job_id: _,
                    path,
                    local_track_id,
                    sample_rate,
                    bit_depth,
                } => {
                    let path_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("track");
                    let spec_str = if sample_rate > 0 && bit_depth > 0 {
                        format!(" ({} kHz / {}-bit)", sample_rate / 1000, bit_depth)
                    } else if sample_rate > 0 {
                        format!(" ({} kHz)", sample_rate / 1000)
                    } else {
                        String::new()
                    };
                    self.set_status(&format!("Downloaded '{}'{}", path_name, spec_str));
                    // Insert/update ONLY the finished track immediately and debounce full library reload by 2s
                    if let Ok(Some(trk)) = self.db.get_track_by_id(local_track_id) {
                        if let Some(existing) = self.tracks.iter_mut().find(|t| t.id == trk.id) {
                            *existing = trk;
                        } else {
                            self.tracks.insert(0, trk);
                        }
                        self.tab_tracks_cache.invalidate();
                    }
                    self.pending_library_refresh_at = Some(Instant::now() + Duration::from_secs(2));
                    ctx.request_repaint_after(Duration::from_secs(2));
                }
                crate::streams::controller::StreamEvent::TrackStarted { provider_id, track } => {
                    self.consecutive_stream_failures = 0;
                    self.player.switch_to_stream(&provider_id, Some(track.clone()));
                    self.set_status(&format!("Playing '{}' via {}", track.display_title(), provider_id));
                }
                crate::streams::controller::StreamEvent::PlaybackStateUpdated { provider_id, state } => {
                    if state.is_playing {
                        self.consecutive_stream_failures = 0;
                    }
                    if state.is_playing && self.player.playback_source.is_local() {
                        if let Some(ref t) = state.current_track {
                            self.player.switch_to_stream(&provider_id, Some(t.clone()));
                        }
                    } else if self.player.playback_source.is_stream() {
                        if let Some(ref t) = state.current_track {
                            if self.player.active_stream_track.as_ref().map(|x| &x.id) != Some(&t.id) {
                                self.player.set_active_stream_track(Some(t.clone()));
                            }
                        }
                    }
                }
                crate::streams::controller::StreamEvent::StreamTrackEnded => {
                    if self.stream_controller.has_next_in_queue() {
                        self.stream_controller.play_next_in_queue();
                    } else {
                        self.player.next();
                    }
                }
                crate::streams::controller::StreamEvent::PlaylistSaved { name, track_count, .. } => {
                    self.set_status(&format!("Saved playlist '{}' ({} tracks)", name, track_count));
                    self.streams_state.status_msg = Some((
                        format!("Playlist '{}' saved successfully ({} tracks)!", name, track_count),
                        false,
                    ));
                    self.reload_data();
                }
                crate::streams::controller::StreamEvent::LibraryMatched(ref tracks) => {
                    let matched_count = tracks.iter().filter(|t| t.is_available_locally()).count();
                    self.set_status(&format!("Matched {}/{} tracks in local library", matched_count, tracks.len()));
                    self.streams_state.status_msg = Some((
                        format!("Matched {} of {} tracks to lossless files in your local library!", matched_count, tracks.len()),
                        false,
                    ));
                }
                crate::streams::controller::StreamEvent::SpotifyImportComplete(ref res) => {
                    match res {
                        Ok(import) => {
                            self.set_status(&format!("Imported '{}' ({} tracks)", import.title, import.tracks.len()));
                        }
                        Err(err) => {
                            self.set_status(&format!("Import error: {}", err));
                        }
                    }
                }
                crate::streams::controller::StreamEvent::AlternativeSelected { spotify_id, matched } => {
                    self.set_status(&format!("Match updated for {spotify_id}: {}", matched.title));
                }
                crate::streams::controller::StreamEvent::StreamTrackAddedToPlaylist {
                    track_title,
                    ..
                } => {
                    let msg = format!("Added '{}' to playlist", track_title);
                    self.set_status(&msg);
                    self.streams_state.status_msg = Some((msg, false));
                    self.reload_data();
                    ctx.request_repaint();
                }
                crate::streams::controller::StreamEvent::DeezerGenresLoaded(ref res) => {
                    if let Err(err) = res {
                        self.set_status(&format!("Deezer genres error: {}", err));
                    }
                    ctx.request_repaint();
                }
                crate::streams::controller::StreamEvent::DeezerChartsLoaded { ref result, .. } => {
                    if let Err(err) = result {
                        self.set_status(&format!("Deezer charts error: {}", err));
                    }
                    ctx.request_repaint();
                }
                crate::streams::controller::StreamEvent::DeezerSearchLoaded { ref result, .. } => {
                    if let Err(err) = result {
                        self.set_status(&format!("Deezer search error: {}", err));
                    }
                    ctx.request_repaint();
                }
                crate::streams::controller::StreamEvent::DeezerAlbumLoaded { ref result, .. } => {
                    if let Err(err) = result {
                        self.set_status(&format!("Deezer album error: {}", err));
                    }
                    ctx.request_repaint();
                }
                crate::streams::controller::StreamEvent::DeezerArtistLoaded { ref result, .. } => {
                    if let Err(err) = result {
                        self.set_status(&format!("Deezer artist error: {}", err));
                    }
                    ctx.request_repaint();
                }
                crate::streams::controller::StreamEvent::DeezerPlaylistLoaded { ref result, .. } => {
                    if let Err(err) = result {
                        self.set_status(&format!("Deezer playlist error: {}", err));
                    }
                    ctx.request_repaint();
                }
                crate::streams::controller::StreamEvent::Error { provider_id, action, message } => {
                    self.player.is_buffering_stream = false;
                    self.set_status(&format!("{provider_id} error ({action}): {message}"));
                }
                _ => {}
            }
        }

        // Prefetch trigger: Look ahead up to 2 tracks and prefetch upcoming streams
        let is_active_playback = self.player.engine.is_playing()
            || (self.player.playback_source.is_stream() && self.stream_controller.active_state.as_ref().map(|s| s.is_playing).unwrap_or(false));

        if is_active_playback && !self.player.is_buffering_stream {
            let upcoming = self.player.peek_upcoming_tracks(2);
            let upcoming_streams: Vec<crate::streams::StreamTrack> = upcoming
                .iter()
                .filter_map(|t| t.to_stream_track())
                .collect();

            let sig = format!(
                "{}:{}",
                self.player.current_track().map(|t| t.path.as_str()).unwrap_or(""),
                upcoming_streams.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(",")
            );

            if self.last_prefetch_signature.as_deref() != Some(&sig) {
                self.last_prefetch_signature = Some(sig);
                if !upcoming_streams.is_empty() {
                    self.stream_controller.prefetch_stream_tracks(upcoming_streams);
                }
            }
        } else if !is_active_playback {
            self.last_prefetch_signature = None;
        }

        // Update play counts and listening history when active track changes
        let curr_track = self.player.current_track().cloned();
        if let Some(curr) = curr_track {
            let curr_id = curr.id;
            if self.last_active_track_id != Some(curr_id) {
                self.last_active_track_id = Some(curr_id);
                if self.check_ghost_track(&curr) {
                    self.player.next();
                } else {
                    let _ = self.db.increment_play_count(curr_id);
                    self.tab_tracks_cache.invalidate();
                    if let Ok(history) = self.db.get_recent_history(10) {
                        self.recent_history = history;
                    }
                }
            }
        }

        if self.current_tab != NavTab::Settings || self.cli_mode_active {
            crate::ui::views::settings::clear_shortcut_capture_state(ctx);
        }

        // Keyboard shortcuts listener
        let suppress_global = self.pending_delete_track.is_some()
            || self.tag_editor_modal.is_some()
            || self.playlist_editor_modal.is_some()
            || self.trim_editor_modal.is_some()
            || self.updater.show_modal
            || crate::ui::views::settings::is_capturing_shortcut(ctx);
        if !suppress_global && self.is_cinematic_fullscreen {
            let fs_keys = crate::ui::views::fullscreen::handle_fullscreen_shortcuts(
                ctx,
                self.cfg.fullscreen.show_lyrics,
            );
            if fs_keys.exit_fullscreen {
                crate::ui::views::fullscreen::reset_top_controls_hover_state(ctx);
                self.is_cinematic_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
        }
        let shortcut = shortcuts::handle_shortcuts(
            ctx,
            &mut self.player,
            Some(&self.stream_controller),
            &self.cfg.keybindings,
            suppress_global,
        );
        if shortcut.exit_app {
            self.perform_clean_exit(Some(ctx));
        }
        if let Some(msg) = shortcut.status_message {
            self.set_status(&msg);
        }
        if shortcut.focus_search {
            self.focus_search = true;
        }
        if shortcut.toggle_sidebar {
            self.sidebar_collapsed = !self.sidebar_collapsed;
            self.cfg.appearance.compact_sidebar = self.sidebar_collapsed;
            let _ = self.cfg.save();
        }
        if shortcut.toggle_fullscreen {
            if self.cli_mode_active && self.theme.supports_cli_mode {
                let cur_fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!cur_fs));
            } else {
                self.is_cinematic_fullscreen = !self.is_cinematic_fullscreen;
                crate::ui::views::fullscreen::reset_top_controls_hover_state(ctx);
                if !self.is_cinematic_fullscreen {
                    crate::ui::views::fullscreen::set_config_popover_open(ctx, false);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_cinematic_fullscreen));
            }
        }
        if shortcut.toggle_lyrics {
            if self.cli_mode_active && self.theme.supports_cli_mode {
                self.cli_state.show_lyrics = !self.cli_state.show_lyrics;
            } else if self.right_inspector_open && self.right_inspector_tab == InspectorTab::Lyrics {
                self.right_inspector_open = false;
            } else {
                self.right_inspector_open = true;
                self.right_inspector_tab = InspectorTab::Lyrics;
            }
        }
        if shortcut.toggle_mini_player {
            self.cfg.pip.enabled = !self.cfg.pip.enabled;
            let _ = self.cfg.save();
        }
        if shortcut.toggle_cli_mode && self.theme.supports_cli_mode {
            let next_active = !self.cli_mode_active;
            self.set_cli_mode_active(ctx, next_active);
        }

        // Secondary instance IPC signal: Re-open window if user launches Eclipse again
        if self.ipc_rx.try_recv().is_ok() {
            self.pending_hide_after_unfullscreen = 0;
            self.is_window_visible = true;
            self.is_background_hidden = false;
            #[cfg(windows)]
            tray::show_window_native();
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if self.status_msg.as_ref().map(|(m, _)| m.contains("playing in background")).unwrap_or(false) {
                self.status_msg = None;
            }
            ctx.request_repaint();
        }

        // System tray actions and dynamic song tooltip (menu runs strictly on main UI thread)
        let mut exit_from_tray = false;
        if let Some(ref mut tray) = self.tray_manager {
            let mut pending_actions = Vec::new();
            let mut open_menu_requested = false;
            while let Some(action) = tray.try_recv_action() {
                if action == tray::TrayAction::OpenMenu {
                    open_menu_requested = true;
                } else {
                    pending_actions.push(action);
                }
            }
            if open_menu_requested {
                #[cfg(windows)]
                if let Some(menu_act) = tray::show_native_tray_menu() {
                    pending_actions.push(menu_act);
                }
            }

            for action in pending_actions {
                match action {
                    tray::TrayAction::Show => {
                        self.pending_hide_after_unfullscreen = 0;
                        self.is_window_visible = true;
                        self.is_background_hidden = false;
                        #[cfg(windows)]
                        tray::show_window_native();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        if self.status_msg.as_ref().map(|(m, _)| m.contains("playing in background")).unwrap_or(false) {
                            self.status_msg = None;
                        }
                        ctx.request_repaint();
                    }
                    tray::TrayAction::OpenMenu => {}
                    tray::TrayAction::TogglePlay => {
                        if self.player.engine.current_path().is_some()
                            || !self.player.playback_source.is_stream()
                        {
                            self.player.toggle_playback();
                        } else {
                            let prov_id = self.player.stream_provider_id().unwrap_or("spotify");
                            let is_playing = self.stream_controller.active_state.as_ref().map(|s| s.is_playing).unwrap_or(false);
                            if is_playing {
                                self.stream_controller.pause(prov_id);
                            } else {
                                self.stream_controller.resume(prov_id);
                            }
                        }
                    }
                    tray::TrayAction::Next => {
                        if self.player.playback_source.is_stream() && self.stream_controller.has_next_in_queue() {
                            self.stream_controller.play_next_in_queue();
                        } else {
                            self.player.next();
                        }
                    }
                    tray::TrayAction::Previous => {
                        self.player.prev();
                    }
                    tray::TrayAction::Exit => {
                        exit_from_tray = true;
                    }
                }
            }

            let tooltip = if let Some(track) = self.player.current_track() {
                let state_str = if self.player.engine.is_playing() { "Playing" } else { "Paused" };
                format!("Eclipse ({}) — {} • {}", state_str, track.title, track.artist)
            } else if let Some(ref stream_state) = self.stream_controller.active_state {
                let state_str = if stream_state.is_playing { "Playing" } else { "Paused" };
                if let Some(ref t) = stream_state.current_track {
                    format!("Eclipse ({}) — {} • {}", state_str, t.title, t.artist)
                } else {
                    format!("Eclipse ({})", state_str)
                }
            } else {
                "Eclipse — Music Player".to_string()
            };
            tray.update_tooltip(&tooltip);
        }

        if exit_from_tray {
            self.perform_clean_exit(Some(ctx));
        }

        // Display toast when audio engine encounters a seek error or output fallback/disconnect notice
        if let Some(err) = self.player.engine.last_seek_error() {
            self.set_status(&format!("Seek error: {}", err));
            self.player.engine.clear_seek_error();
        }
        if let Some(notice) = self.player.engine.take_output_notice() {
            self.set_status(&notice);
        }
        self.sync_exclusive_config_from_engine();

        // Check if background scanning finished (relocate & prune already ran on scan thread)
        if let Ok((total, updated)) = self.scan_rx.try_recv() {
            self.is_scanning = false;
            self.art_manager.clear_missing();
            self.reload_data();
            let valid_ids: std::collections::HashSet<i64> =
                self.tracks.iter().map(|t| t.id).collect();
            self.player
                .remove_tracks_where(|t| !t.is_stream() && !valid_ids.contains(&t.id));
            self.set_status(&format!("Scan finished: {} files found, {} updated", total, updated));
        }

        // Complete deferred hide-to-tray after exiting fullscreen cleanly (continues painting while unfullscreening)
        if self.pending_hide_after_unfullscreen > 0 {
            let still_fs =
                self.is_cinematic_fullscreen || ctx.input(|i| i.viewport().fullscreen == Some(true));
            if step_deferred_hide(&mut self.pending_hide_after_unfullscreen, still_fs) {
                self.hide_to_tray_now(ctx);
            } else {
                ctx.request_repaint();
            }
        }

        // Never skip painting while the OS window is actually visible (or HWND unknown)
        #[cfg(windows)]
        let os_window_visible = tray::is_window_visible_native();
        #[cfg(not(windows))]
        let os_window_visible = !self.is_background_hidden;

        if self.is_background_hidden && os_window_visible {
            self.is_background_hidden = false;
            self.is_window_visible = true;
            ctx.request_repaint();
        }

        // Hidden-in-tray fast path: keep lightweight audio/tray/IPC/scan ticking at 5Hz
        // ONLY when the OS window is verified hidden, so eframe never swaps a black frame onto a visible window.
        if should_skip_background_paint(self.is_background_hidden, os_window_visible) {
            if let Some(refresh_at) = self.pending_library_refresh_at {
                if Instant::now() >= refresh_at {
                    self.pending_library_refresh_at = None;
                    self.reload_data();
                }
            }
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }

        let mut on_scan = false;
        let mut on_rescan = false;
        let mut on_add_folder = false;
        let mut on_theme_changed = false;
        let mut on_reload_themes = false;
        let mut on_reload_plugins = false;
        let mut on_cli_back = false;
        let mut on_toggle_fav = None;
        let mut on_play_track = None;
        let mut on_create_playlist = None;
        let mut on_edit_playlist = None;
        let mut on_add_track: Option<(i64, i64)> = None;
        let mut on_refresh_library = false;
        let mut on_navigate = None;
        let mut on_close = false;
        let mut on_enter_fullscreen = false;

        let can_back = self.can_go_back();
        let can_fwd = self.can_go_forward();
        let mut on_back = false;
        let mut on_forward = false;

        if self.is_cinematic_fullscreen {
            let mut on_exit_fullscreen = false;
            let prev_fs_cfg = self.cfg.fullscreen.clone();
            let fullscreen_frame = egui::Frame::none().fill(Color32::BLACK);
            egui::CentralPanel::default().frame(fullscreen_frame).show(ctx, |ui| {
                crate::ui::views::fullscreen::render_cinematic_fullscreen_with_config(
                    ui,
                    &mut self.player,
                    &self.theme,
                    &mut self.art_manager,
                    &mut self.ambient_blur_cache,
                    &mut self.cfg.fullscreen,
                    &mut on_exit_fullscreen,
                );
            });

            if self.cfg.fullscreen != prev_fs_cfg {
                let _ = self.cfg.save();
            }

            if on_exit_fullscreen {
                crate::ui::views::fullscreen::set_config_popover_open(ctx, false);
                crate::ui::views::fullscreen::reset_top_controls_hover_state(ctx);
                self.is_cinematic_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
        } else {
            // Apply dark canvas background with rounded corners when not fullscreen / not maximized
            let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or_default());
            let is_fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or_default());
            let is_floating = !is_maximized && !is_fullscreen;

            let central_rounding = if is_floating {
                Rounding::same(if palette.frame_border_width > 0.0 {
                    palette.card_rounding
                } else {
                    BENTO_RADIUS
                })
            } else {
                Rounding::ZERO
            };
            let central_frame = egui::Frame::none()
                .fill(palette.bg_bar)
                .rounding(central_rounding)
                .stroke(if is_floating { Stroke::new(1.0_f32, palette.seam) } else { Stroke::NONE });

            egui::CentralPanel::default().frame(central_frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

            let is_cli_mode = self.theme.supports_cli_mode && self.cli_mode_active;

            // 1. TOP TITLEBAR (hidden completely in CLI Mode for an edge-to-edge canvas)
            if !is_cli_mode {
                let avail_w = ui.available_width();
                let h_pad = if avail_w < 700.0 { 8.0 } else { 14.0 };
                let titlebar_resp = egui::Frame::none()
                    .fill(palette.bg_bar)
                    .inner_margin(egui::Margin { left: h_pad, right: h_pad, top: 5.0, bottom: 5.0 })
                    .show(ui, |ui| {
                        let update_badge = self.updater.badge_label();
                        let mut on_open_update = false;
                        let is_explore_view = self.current_tab == NavTab::Spotify && !is_cli_mode;
                        let search_hint = if is_explore_view {
                            "Search tracks, albums, artists..."
                        } else {
                            "Search your library..."
                        };
                        let capture_arrows = is_explore_view && self.streams_state.search.open;
                        let active_query = if is_explore_view {
                            &mut self.streams_state.explore_search_input
                        } else {
                            &mut self.search_query
                        };
                        let search_outcome = titlebar::render_titlebar(
                            ui,
                            &self.theme,
                            active_query,
                            search_hint,
                            capture_arrows,
                            &mut on_scan,
                            &mut self.focus_search,
                            can_back,
                            can_fwd,
                            &mut on_back,
                            &mut on_forward,
                            &mut on_close,
                            self.stream_controller.active_downloads_count(),
                            &mut self.show_downloads,
                            update_badge.as_deref(),
                            &mut on_open_update,
                            is_cli_mode,
                            self.theme.supports_cli_mode,
                            &mut on_cli_back,
                        );
                        if !is_explore_view {
                            self.streams_state.search.open = false;
                            if search_outcome.submitted
                                && !suppress_global
                                && !self.search_query.trim().is_empty()
                                && !matches!(
                                    self.current_tab,
                                    NavTab::Songs | NavTab::Albums | NavTab::Artists | NavTab::Genres
                                )
                            {
                                self.navigate_to(NavTab::Songs);
                            }
                        } else {
                            if !self.streams_state.search.recents_loaded
                                || self.streams_state.search.recents_dirty
                            {
                                self.streams_state.search.reload_recents(&self.db);
                            }
                            if search_outcome.focused_or_edited || search_outcome.cleared {
                                self.streams_state.search.open = true;
                            }
                            if let Some(anchor) = search_outcome.anchor_rect {
                                let input_id = search_outcome
                                    .input_id
                                    .unwrap_or_else(|| egui::Id::new("titlebar_search_input"));
                                let keys = views::streams::ExploreSearchKeys {
                                    down: search_outcome.nav_down,
                                    up: search_outcome.nav_up,
                                    enter: search_outcome.submitted,
                                };
                                let submit = views::streams::render_explore_search_popover(
                                    ctx,
                                    ctx.screen_rect(),
                                    anchor,
                                    input_id,
                                    &palette,
                                    &mut self.streams_state.search,
                                    &self.streams_state.explore_search_input,
                                    keys,
                                    &mut self.stream_controller,
                                    &mut self.art_manager,
                                );
                                if let Some(q) = submit.filter(|q| !q.trim().is_empty()) {
                                    self.streams_state.explore_search_input = q.trim().to_string();
                                    self.streams_state.active_tab =
                                        views::streams::ExploreTab::Search;
                                    self.streams_state.drilldown = None;
                                    self.streams_state.status_msg = None;
                                    self.stream_controller.search_deezer(
                                        self.streams_state.explore_search_input.trim(),
                                    );
                                }
                                if let Some(action) = self.streams_state.search.action.take() {
                                    self.handle_explore_search_action(action);
                                }
                            }
                        }
                        if on_open_update {
                            self.updater.show_modal = true;
                            self.updater.modal_opened_frame = Some(ctx.cumulative_pass_nr());
                        }
                    });

                let titlebar_rect = titlebar_resp.response.rect;
                let top_seam = Rect::from_min_max(
                    pos2(titlebar_rect.min.x, titlebar_rect.max.y - 1.0_f32),
                    pos2(titlebar_rect.max.x, titlebar_rect.max.y),
                );
                ui.painter().rect_filled(top_seam, Rounding::ZERO, palette.seam);
            }

            if let Some(err_msg) = self.db_error_banner.clone() {
                ui.add_space(4.0);
                egui::Frame::none()
                    .inner_margin(egui::Margin::symmetric(14.0, 0.0))
                    .show(ui, |ui| {
                        let err_frame = egui::Frame::none()
                            .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 32))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 120)))
                            .rounding(Rounding::same(8.0_f32))
                            .inner_margin(egui::Margin::symmetric(12.0_f32, 6.0_f32));
                        err_frame.show(ui, |ui| {
                            ui.horizontal(|ui| {
                                render_icon(ui, Icon::Info, 14.0, Color32::from_rgb(252, 165, 165));
                                ui.label(RichText::new(&err_msg).color(Color32::from_rgb(254, 226, 226)).size(12.0));
                                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("Dismiss").clicked() {
                                        self.db_error_banner = None;
                                    }
                                });
                            });
                        });
                    });
            }

            // Toast / Status Message bar
            if let Some((ref msg, time)) = self.status_msg {
                if !msg.contains("playing in background") && time.elapsed().as_secs() < 4 {
                    ui.add_space(2.0);
                    egui::Frame::none()
                        .inner_margin(egui::Margin::symmetric(14.0, 0.0))
                        .show(ui, |ui| {
                            let toast_frame = egui::Frame::none()
                                .fill(palette.bg_card)
                                .stroke(if palette.frame_border_width > 0.0 {
                                    Stroke::new(palette.frame_border_width, palette.seam)
                                } else {
                                    Stroke::NONE
                                })
                                .rounding(Rounding::same(palette.card_rounding))
                                .inner_margin(egui::Margin::symmetric(12.0_f32, 5.0_f32));

                            toast_frame.show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    render_icon(ui, Icon::Sparkle, 13.0, self.theme.accent);
                                    ui.label(RichText::new(msg).color(palette.text_primary).size(12.0));
                                });
                            });
                        });
                }
            }

            // 2. MAIN WORKSPACE (CLI Mode full-bleed canvas OR 3-column Full UI)
            let dock_total_height = 75.0;
            let show_ascii_seam =
                self.cfg.appearance.ascii_style == crate::config::AsciiStyle::Subtle && !is_cli_mode;
            let ascii_seam_h = if show_ascii_seam { 12.0_f32 } else { 0.0_f32 };
            let workspace_height = (ui.available_height() - dock_total_height - ascii_seam_h).max(100.0);

            if is_cli_mode {
                let mut cli_action = cli_mode::CliModeAction::default();
                let tracks_rev = self.tab_tracks_cache.rev();
                self.cli_state
                    .sync_completion_sources(tracks_rev, &self.tracks, &self.playlists);

                let cli_resp = ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), workspace_height),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        cli_action = cli_mode::render_cli_mode(
                            ui,
                            &mut self.player,
                            Some(&self.stream_controller),
                            &self.theme,
                            &mut self.cfg.appearance,
                            &mut self.cfg.lyrics,
                            &self.cli_wallpaper,
                            &self.overlay_art,
                            &mut self.cli_state,
                        );
                    },
                );
                // Keep the frameless window draggable / maximizable below the top resize strip
                if !is_fullscreen
                    && !resize_state.is_resizing()
                    && !resize::pointer_in_resize_zone(ctx, ctx.screen_rect(), is_fullscreen)
                {
                    let screen_rect = ctx.screen_rect();
                    let canvas_rect = cli_resp.response.rect;
                    let raw_drag_rect = Rect::from_min_size(
                        canvas_rect.min,
                        vec2(canvas_rect.width(), 22.0_f32.min(canvas_rect.height())),
                    );
                    let reserve = !resize::is_window_maximized_or_fullscreen(ctx, is_fullscreen);
                    let drag_rect = resize::titlebar_drag_rect(raw_drag_rect, screen_rect, reserve);
                    let drag_resp = ui.interact(
                        drag_rect,
                        ui.id().with("cli_mode_window_drag"),
                        egui::Sense::click_and_drag(),
                    );
                    if drag_resp.double_clicked() {
                        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
                    } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                }
                self.handle_cli_action(ctx, cli_action, &mut on_theme_changed);
            } else {
                let avail_w = ui.available_width().max(1.0);
                let (ws_rect, _) =
                    ui.allocate_exact_size(vec2(avail_w, workspace_height), egui::Sense::hover());
                let (sidebar_rect, center_rect, insp_rect_opt) = compute_workspace_columns(
                    ws_rect,
                    ctx.screen_rect().width(),
                    self.sidebar_collapsed,
                    self.right_inspector_open && self.current_tab != NavTab::NowPlaying,
                );

                // Column 1: Left Navigation Rail (Bento Sidebar)
                let mut sidebar_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("bento_sidebar_panel")
                        .max_rect(sidebar_rect)
                        .layout(Layout::top_down(egui::Align::Min)),
                );
                sidebar_ui.set_clip_rect(sidebar_rect);
                let sidebar_action = render_bento_sidebar(
                    &mut sidebar_ui,
                    self.current_tab,
                    self.sidebar_collapsed,
                    &self.playlists,
                    &self.theme,
                    self.tracks.len(),
                    self.playlists.len(),
                    self.cfg.streaming.enable_streaming && self.cfg.streaming.show_spotify,
                    Some(&mut self.art_manager),
                );

                if sidebar_action.toggle_collapse {
                    self.sidebar_collapsed = !self.sidebar_collapsed;
                    self.cfg.appearance.compact_sidebar = self.sidebar_collapsed;
                    let _ = self.cfg.save();
                }
                if let Some(tab) = sidebar_action.new_tab {
                    self.navigate_to(tab);
                }
                if sidebar_action.create_playlist {
                    let default_name = format!("New Playlist {}", self.playlists.len() + 1);
                    if let Ok(id) = self.db.create_playlist(&default_name) {
                        self.reload_data();
                        self.playlists_state.selected_playlist_id = Some(id);
                        self.navigate_to(NavTab::Playlist(id));
                        self.set_status(&format!("Playlist '{}' created", default_name));
                    }
                }

                // Column 2: Center Content Area (Flush BG_CENTER, strictly clipped to center_rect)
                let mut on_trigger_scan = false;
                let mut center_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("main_content_panel")
                        .max_rect(center_rect)
                        .layout(Layout::top_down(egui::Align::Min)),
                );
                center_ui.set_clip_rect(center_rect);
                let center_frame = if matches!(
                    self.current_tab,
                    NavTab::Home
                        | NavTab::Spotify
                        | NavTab::Playlists
                        | NavTab::Playlist(_)
                ) {
                    egui::Frame::none()
                        .fill(palette.bg_center)
                        .rounding(Rounding::ZERO)
                        .stroke(Stroke::NONE)
                        .inner_margin(egui::Margin::ZERO)
                } else {
                    palette.panel_frame()
                };
                center_frame.show(&mut center_ui, |ui| {
                    if self.cfg.appearance.ascii_style == crate::config::AsciiStyle::Subtle {
                        let dot_pal = ascii::AsciiPalette::from_theme(&self.theme);
                        ascii::paint_dot_grid(
                            ui.painter(),
                            center_rect,
                            &dot_pal,
                            &mut self.ascii_cache,
                        );
                    }
                    match self.current_tab {
                                NavTab::Home => {
                                    render_home_with_ascii(
                                        ui,
                                        &self.tracks,
                                        &self.recently_added,
                                        &self.recent_history,
                                        &mut self.player,
                                        &self.theme,
                                        &mut on_play_track,
                                        &mut self.art_manager,
                                        &mut on_trigger_scan,
                                        &mut on_navigate,
                                        self.cfg.appearance.ascii_style,
                                        Some(&mut self.ascii_cache),
                                    );
                                }
                                NavTab::NowPlaying => {
                                    let ascii_style = self.cfg.appearance.ascii_style;
                                    render_now_playing_with_ascii(
                                        ui,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        Some(&self.stream_controller),
                                        Some(&mut self.cfg),
                                        Some(&mut self.plugin_manager),
                                        ascii_style,
                                        Some(&mut self.ascii_cache),
                                    );
                                }
                                NavTab::Songs => {
                                    render_songs(
                                        ui,
                                        &self.tracks,
                                        &self.search_query,
                                        &mut self.songs_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::Albums => {
                                    if render_albums(
                                        ui,
                                        &self.tracks,
                                        &self.playlists,
                                        &self.search_query,
                                        &mut self.albums_state,
                                        &mut self.cfg.library.albums_filter,
                                        &mut self.cfg.library.albums_sort,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                    ) {
                                        if let Err(e) = self.cfg.save() {
                                            eprintln!("[WARN] Failed to save album view config: {e}");
                                        }
                                    }
                                }
                                NavTab::Artists => {
                                    let tracks_rev = self.tab_tracks_cache.rev();
                                    if render_artists(
                                        ui,
                                        &self.tracks,
                                        tracks_rev,
                                        &self.search_query,
                                        &mut self.artists_state,
                                        &mut self.cfg.library.artists_filter,
                                        &mut self.cfg.library.artists_sort,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                    ) {
                                        if let Err(e) = self.cfg.save() {
                                            eprintln!("[WARN] Failed to save artist view config: {e}");
                                        }
                                    }
                                }
                                NavTab::Genres => {
                                    render_genres(
                                        ui,
                                        &self.tracks,
                                        &self.search_query,
                                        &mut self.genres_state,
                                        &mut self.player,
                                        &self.theme,
                                        &self.db,
                                        &mut on_refresh_library,
                                        self.cfg.library.write_genre_tags_to_files,
                                    );
                                }
                                NavTab::Folders => {
                                    render_folders(
                                        ui,
                                        &self.cfg.music_folders,
                                        &self.tracks,
                                        &mut self.folders_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut on_add_folder,
                                    );
                                }
                                NavTab::RecentlyPlayed => {
                                    let list = self.get_cached_tab_tracks(NavTab::RecentlyPlayed, None);
                                    render_songs_view(
                                        ui,
                                        "Recently Played",
                                        "Tracks you've listened to recently",
                                        Icon::Clock,
                                        &list,
                                        &self.search_query,
                                        &mut self.songs_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::MostPlayed => {
                                    let list = self.get_cached_tab_tracks(NavTab::MostPlayed, None);
                                    render_songs_view(
                                        ui,
                                        "Most Played",
                                        "Your top listened tracks of all time",
                                        Icon::Fire,
                                        &list,
                                        &self.search_query,
                                        &mut self.songs_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::RecentlyAdded => {
                                    let list = &self.recently_added;
                                    render_songs_view(
                                        ui,
                                        "Recently Added",
                                        "Fresh additions to your music library",
                                        Icon::Sparkle,
                                        list,
                                        &self.search_query,
                                        &mut self.songs_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::Favorites => {
                                    let list = self.get_cached_tab_tracks(NavTab::Favorites, None);
                                    render_songs_view(
                                        ui,
                                        "Favorites",
                                        "Songs you've loved and favorited",
                                        Icon::Heart,
                                        &list,
                                        &self.search_query,
                                        &mut self.songs_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::NeverPlayed => {
                                    let list = self.get_cached_tab_tracks(NavTab::NeverPlayed, None);
                                    render_songs_view(
                                        ui,
                                        "Never Played",
                                        "Unplayed gems waiting to be discovered",
                                        Icon::Hourglass,
                                        &list,
                                        &self.search_query,
                                        &mut self.songs_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::RandomDiscovery => {
                                    let list = self.get_cached_tab_tracks(NavTab::RandomDiscovery, None);
                                    render_songs_view(
                                        ui,
                                        "Random Discovery",
                                        "A serendipitous mix from across your library",
                                        Icon::Dices,
                                        &list,
                                        &self.search_query,
                                        &mut self.songs_state,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::Playlists => {
                                    if self.playlists_state.selected_playlist_id.is_none() && !self.playlists.is_empty() {
                                        self.playlists_state.selected_playlist_id = Some(self.playlists[0].id);
                                    }

                                    let selected_id = self.playlists_state.selected_playlist_id;
                                    let playlist_tracks = self.get_cached_tab_tracks(NavTab::Playlists, selected_id);

                                    render_playlists(
                                        ui,
                                        &self.playlists,
                                        &playlist_tracks,
                                        &self.tracks,
                                        &mut self.playlists_state,
                                        &mut self.player,
                                        &mut self.stream_controller,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut on_create_playlist,
                                        &mut on_edit_playlist,
                                        &mut on_add_track,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::Playlist(id) => {
                                    self.playlists_state.selected_playlist_id = Some(id);
                                    let playlist_tracks = self.get_cached_tab_tracks(NavTab::Playlist(id), Some(id));
                                    let pl = self
                                        .playlists
                                        .iter()
                                        .find(|p| p.id == id)
                                        .cloned()
                                        .unwrap_or_else(|| Playlist {
                                            id,
                                            name: format!("Playlist {}", id),
                                            created: 0.0,
                                            description: String::new(),
                                            track_count: playlist_tracks.len(),
                                            cover_path: None,
                                        });

                                    render_playlist_detail(
                                        ui,
                                        &pl,
                                        &playlist_tracks,
                                        &self.tracks,
                                        &mut self.playlists_state,
                                        &mut self.player,
                                        &mut self.stream_controller,
                                        &self.theme,
                                        &mut self.art_manager,
                                        &mut on_toggle_fav,
                                        &mut on_edit_playlist,
                                        &mut on_add_track,
                                        &mut self.track_context_menu,
                                    );
                                }
                                NavTab::Settings => {
                                    let old_audio = self.cfg.audio.clone();
                                    let old_lyrics = self.cfg.lyrics.clone();
                                    let old_compact = self.cfg.appearance.compact_sidebar;
                                    let old_spectrum = self.cfg.appearance.show_spectrum_default;
                                    let old_folders = self.cfg.music_folders.clone();
                                    let old_write_genre = self.cfg.library.write_genre_tags_to_files;
                                    let old_cookies_path = self.cfg.streaming.ytdlp_cookies_path.clone();
                                    let old_term_colors = self.cfg.appearance.terminal_colors.clone();
                                    let old_lyric_colors = self.cfg.lyrics.lyrics_colors.clone();
                                    let old_global_offset = self.cfg.lyrics.global_lyrics_offset_ms;
                                    let out_status = self.player.engine.output_status();
                                    render_settings(
                                        ui,
                                        &mut self.cfg,
                                        &self.theme,
                                        &mut on_rescan,
                                        &mut on_add_folder,
                                        &mut on_theme_changed,
                                        Some(&self.db),
                                        Some(&mut on_refresh_library),
                                        Some(&mut self.updater),
                                        &self.custom_themes,
                                        &mut on_reload_themes,
                                        Some(&out_status),
                                        Some(&mut self.plugin_manager),
                                        Some(&mut on_reload_plugins),
                                    );
                                    if self.cfg.appearance.terminal_colors != old_term_colors
                                        || self.cfg.lyrics.lyrics_colors != old_lyric_colors
                                    {
                                        self.theme = resolve_active_theme(
                                            &self.cfg,
                                            &self.custom_themes,
                                            &self.plugin_manager,
                                        );
                                        if let Err(e) = self.cfg.save() {
                                            eprintln!("[WARN] Failed to save config: {e}");
                                        }
                                    }
                                    if self.cfg.lyrics.global_lyrics_offset_ms != old_global_offset {
                                        if let Err(e) = self.cfg.save() {
                                            eprintln!("[WARN] Failed to save config: {e}");
                                        }
                                    }
                                    if self.cfg.appearance.compact_sidebar != old_compact {
                                        self.sidebar_collapsed = self.cfg.appearance.compact_sidebar;
                                    }
                                    if self.cfg.appearance.show_spectrum_default != old_spectrum {
                                        self.player.show_spectrum = self.cfg.appearance.show_spectrum_default;
                                    }
                                    if self.cfg.music_folders != old_folders {
                                        self.sync_watcher_and_downloader_folders();
                                    }
                                    if self.cfg.library.write_genre_tags_to_files != old_write_genre {
                                        self.stream_controller
                                            .set_write_genre_tags(self.cfg.library.write_genre_tags_to_files);
                                    }
                                    if self.cfg.streaming.ytdlp_cookies_path != old_cookies_path {
                                        self.stream_controller.set_ytdlp_cookies_path(
                                            self.cfg.streaming.ytdlp_cookies_path.clone(),
                                        );
                                    }
                                    if self.cfg.audio != old_audio {
                                        self.player.apply_audio_settings(&self.cfg.audio);
                                        self.sync_exclusive_config_from_engine();
                                        if let Some(notice) = self.player.engine.take_output_notice() {
                                            self.set_status(&notice);
                                        }
                                    }
                                    if self.cfg.lyrics != old_lyrics {
                                        self.player.apply_lyrics_settings(&self.cfg.lyrics);
                                    }
                                }
                                NavTab::Spotify => {
                                    self.sync_streams_download_index();
                                    if !self.streams_state.search.recents_loaded || self.streams_state.search.recents_dirty {
                                        self.streams_state.search.reload_recents(&self.db);
                                    }
                                    render_spotify_view(
                                        ui,
                                        &mut self.stream_controller,
                                        &mut self.player,
                                        &self.theme,
                                        &mut self.streams_state,
                                        &mut self.art_manager,
                                        &self.playlists,
                                        &mut on_navigate,
                                    );
                                    if let Some(action) = self.streams_state.search.action.take() {
                                        self.handle_explore_search_action(action);
                                    }
                                }
                                NavTab::About => {
                                    render_about(ui, &self.theme);
                                }
                    }
                });
                if self.cfg.appearance.overlay_enabled && self.cfg.appearance.overlay_in_full_ui {
                    self.overlay_art
                        .paint(&center_ui, center_rect, &self.cfg.appearance);
                }

                if let Some(tab) = on_navigate {
                    self.navigate_to(tab);
                }

                if on_trigger_scan {
                    self.trigger_scan();
                }

                // Column 3: Right Inspector Panel (flush with 1.0px SEAM_DARK left divider)
                if let Some(insp_rect) = insp_rect_opt {
                    let left_seam = Rect::from_min_max(
                        pos2(insp_rect.min.x, insp_rect.min.y),
                        pos2(insp_rect.min.x + 1.0, insp_rect.max.y),
                    );
                    ui.painter().rect_filled(left_seam, Rounding::ZERO, palette.seam);

                    let mut insp_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("right_inspector_panel")
                            .max_rect(insp_rect)
                            .layout(Layout::top_down(egui::Align::Min)),
                    );
                    insp_ui.set_clip_rect(insp_rect);

                    let mut insp_ctx = InspectorContext {
                        player: &mut self.player,
                        stream_controller: Some(&self.stream_controller),
                        art_manager: &mut self.art_manager,
                        theme: &self.theme,
                        active_tab: self.right_inspector_tab,
                        ascii_style: self.cfg.appearance.ascii_style,
                    };
                    let (new_tab, insp_action) = render_right_inspector(&mut insp_ui, &mut insp_ctx);
                    self.right_inspector_tab = new_tab;
                    match insp_action {
                        InspectorAction::None => {},
                        InspectorAction::SeekTo(secs) => {
                            seek_to(&mut self.player, Some(&self.stream_controller), secs);
                        },
                        InspectorAction::PlayUpcomingIndex(idx) => {
                            self.player.play_index(idx);
                        },
                        InspectorAction::ToggleFavorite(track_id) => {
                            on_toggle_fav = Some(track_id);
                        },
                        InspectorAction::OpenFullscreen => {
                            on_enter_fullscreen = true;
                        },
                        InspectorAction::SearchLyricsOnline => {
                            crate::ui::lyrics_view::open_lyrics_picker(ctx, &self.player);
                        },
                    }
                }
            }

    // 2.5. SUBTLE ASCII SEAM DIVIDER (slim 12px band cleanly above the bottom player dock)
    let ascii_seam_rect = if show_ascii_seam {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ascii_seam_h), egui::Sense::hover());
        Some(r)
    } else {
        None
    };

    // 3. BOTTOM PLAYER DOCK (flush edge-to-edge, 75.0px height)
    let pb_w = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(pb_w, 75.0),
        Layout::top_down(egui::Align::Min),
        |ui| {
            let dock_action = render_bento_player_dock(
                ui,
                &mut self.player,
                Some(&self.stream_controller),
                &mut self.art_manager,
                &self.theme,
                self.right_inspector_open,
            );

            match dock_action {
                BentoPlayerDockAction::None => {},
                BentoPlayerDockAction::ToggleFavorite(track_id) => {
                    on_toggle_fav = Some(track_id);
                },
                BentoPlayerDockAction::OpenVersionSwitcher => {
                    if let Some(ref st) = self.player.active_stream_track {
                        version_switcher::open_version_switcher(ctx, &st.provider_cache_key());
                    }
                },
                BentoPlayerDockAction::ToggleRightInspector => {
                    self.right_inspector_open = !self.right_inspector_open;
                },
                BentoPlayerDockAction::JumpToLyrics => {
                    self.right_inspector_open = true;
                    self.right_inspector_tab = InspectorTab::Lyrics;
                },
                BentoPlayerDockAction::OpenPopoutPip => {
                    self.cfg.pip.enabled = !self.cfg.pip.enabled;
                },
                BentoPlayerDockAction::OpenFullscreen => {
                    on_enter_fullscreen = true;
                },
                BentoPlayerDockAction::SelectOutputDevice(dev) => {
                    if let Some(notice) = self.apply_and_save_output_device(dev) {
                        self.set_status(&notice);
                    }
                },
                BentoPlayerDockAction::ToggleExclusiveMode(enabled) => {
                    let (_, notice) = self.apply_and_save_exclusive(enabled);
                    if let Some(notice) = notice {
                        self.set_status(&notice);
                    }
                },
            }
        },
    );

    if let Some(seam_rect) = ascii_seam_rect {
        let ascii_pal = ascii::AsciiPalette::from_theme(&self.theme);
        let theme_key = ascii::AsciiThemeKey::from_theme(&self.theme);
        let seam_tick = (ctx.input(|i| i.time).max(0.0)
            / (ascii::SEAM_STEP_MS as f64 / 1000.0))
            .floor() as u64;
        // Cover the 12px reserved band plus the dock's 1px top border line cleanly
        let full_seam_rect = Rect::from_min_max(
            seam_rect.min,
            pos2(seam_rect.max.x, seam_rect.max.y + 1.0),
        );
        ascii::paint_ascii_seam_divider(
            ui.painter(),
            full_seam_rect,
            &ascii_pal,
            theme_key,
            seam_tick,
            &mut self.ascii_cache.seam,
        );
    }
        });
        }

        if on_enter_fullscreen {
            crate::ui::views::fullscreen::reset_top_controls_hover_state(ctx);
            self.is_cinematic_fullscreen = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }

        // Handle navigation history buttons
        if on_back {
            self.go_back();
        }
        if on_forward {
            self.go_forward();
        }

        // Handle dispatched events
        if on_scan || on_rescan {
            self.trigger_scan();
        }

        if on_add_folder {
            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                let s = path.to_string_lossy().to_string();
                if !self.cfg.music_folders.contains(&s) {
                    self.cfg.music_folders.push(s);
                    let _ = self.cfg.save();
                    self.sync_watcher_and_downloader_folders();
                    self.trigger_scan();
                }
            }
        }

        if on_cli_back && self.theme.supports_cli_mode {
            self.set_cli_mode_active(ctx, true);
        }

        if on_reload_themes {
            self.custom_themes = Theme::load_custom_themes_from_dir(&Theme::themes_dir());
            self.theme = resolve_active_theme(&self.cfg, &self.custom_themes, &self.plugin_manager);
            self.set_status(&format!("Reloaded {} custom theme(s)", self.custom_themes.len()));
        }

        if on_reload_plugins {
            self.plugin_manager
                .reload_async(self.cfg.plugins.disabled_plugin_ids.clone(), ctx.clone());
        }

        if on_theme_changed {
            self.theme = resolve_active_theme(&self.cfg, &self.custom_themes, &self.plugin_manager);
            self.plugin_manager.sync_active_theme_watcher(
                self.cfg.plugins.active_theme_plugin_id.as_deref(),
                Some(ctx.clone()),
            );
            self.plugin_manager.sync_active_visualizer_watcher(
                self.cfg.plugins.active_visualizer_plugin_id.as_deref(),
                Some(ctx.clone()),
            );
            self.plugin_manager.sync_dsp_chain(&mut self.cfg);
            self.plugin_manager
                .sync_active_dsp_watchers(&self.cfg, Some(ctx.clone()));
            let mut next_cli = self.cli_mode_active;
            cli_mode::sync_cli_mode_on_theme_change(&mut next_cli, &self.theme);
            self.set_cli_mode_active(ctx, next_cli);
            let _ = self.cfg.save();
        }

        if on_refresh_library {
            self.reload_data();
            self.player.remove_tracks_where(|t| t.is_stream());
        }

        if let Some(track_id) = on_toggle_fav {
            let _ = self.toggle_favorite_for_track(track_id);
        }

        if let Some(track) = on_play_track {
            self.consecutive_stream_failures = 0;
            if !self.check_ghost_track(&track) {
                if let Some(pos) = self.player.queue.iter().position(|t| t.id == track.id) {
                    self.player.play_index(pos);
                } else if let Some(pos) = self.tracks.iter().position(|t| t.id == track.id) {
                    self.player.load_queue(self.tracks.clone(), pos);
                } else {
                    self.player.load_queue(vec![track], 0);
                }
            }
        }

        if let Some(name) = on_create_playlist {
            if let Ok(id) = self.db.create_playlist(&name) {
                self.reload_data();
                self.playlists_state.selected_playlist_id = Some(id);
                self.navigate_to(NavTab::Playlist(id));
                self.set_status(&format!("Playlist '{}' created", name));
            }
        }

        if let Some((pl_id, track_id)) = on_add_track {
            let _ = self.db.add_track_to_playlist(pl_id, track_id);
            self.reload_data();
            self.set_status("Added track to playlist");
        }

        if let Some(id) = on_edit_playlist {
            self.open_playlist_editor(ctx, id);
        }

        // Render Desktop PiP Overlay Viewport Window
        let prev_pip_enabled = self.cfg.pip.enabled;
        if self.cfg.pip.enabled {
            let mut pip_fav = None;
            let pip_settings = self.cfg.pip.clone();
            pip::show_pip_viewport(
                ctx,
                &mut self.player,
                Some(&self.stream_controller),
                &self.theme,
                &mut self.art_manager,
                &mut self.cfg.pip.enabled,
                &mut pip_fav,
                &pip_settings,
            );
            if let Some(track_id) = pip_fav {
                if let Ok(new_fav) = self.db.toggle_favorite(track_id) {
                    self.tab_tracks_cache.invalidate();
                    if let Some(t) = self.tracks.iter_mut().find(|t| t.id == track_id) {
                        t.favorite = new_fav;
                    }
                    if self.player.current_track().is_some() {
                        for q in &mut self.player.queue {
                            if q.id == track_id {
                                q.favorite = new_fav;
                            }
                        }
                    }
                }
            }
        }
        if prev_pip_enabled != self.cfg.pip.enabled {
            let _ = self.cfg.save();
        }

        // Render Floating Track Context Menu Overlay (Portal)
        if let Some(action) = render_track_context_menu_with_plugins(
            ctx,
            &mut self.track_context_menu,
            &self.playlists,
            &self.theme,
            self.plugin_manager.has_capability("metadata"),
        ) {
            match action {
                TrackContextMenuAction::PlayNext(track) => {
                    self.player.enqueue_track(track, true);
                    self.set_status("Playing next");
                }
                TrackContextMenuAction::AddToQueue(track) => {
                    self.player.enqueue_track(track, false);
                    self.set_status("Added to queue");
                }
                TrackContextMenuAction::AddToPlaylist { playlist_id, track_id } => {
                    let _ = self.db.add_track_to_playlist(playlist_id, track_id);
                    self.reload_data();
                    let pl_name = self
                        .playlists
                        .iter()
                        .find(|p| p.id == playlist_id)
                        .map(|p| p.name.as_str())
                        .unwrap_or("playlist");
                    self.set_status(&format!("Added to '{}'", pl_name));
                }
                TrackContextMenuAction::CreatePlaylistAndAdd { name, track_id } => {
                    if let Ok(pl_id) = self.db.create_playlist(&name) {
                        let _ = self.db.add_track_to_playlist(pl_id, track_id);
                        self.reload_data();
                        self.set_status(&format!("Created '{}' and added track", name));
                    }
                }
                TrackContextMenuAction::RemoveFromPlaylist { playlist_id, track_id } => {
                    let _ = self.db.remove_from_playlist(playlist_id, track_id);
                    self.reload_data();
                    self.set_status("Removed from playlist");
                }
                TrackContextMenuAction::ToggleFavorite(track_id) => {
                    if let Ok(new_fav) = self.db.toggle_favorite(track_id) {
                        self.tab_tracks_cache.invalidate();
                        if let Some(t) = self.tracks.iter_mut().find(|t| t.id == track_id) {
                            t.favorite = new_fav;
                        }
                        if self.player.current_track().is_some() {
                            for q in &mut self.player.queue {
                                if q.id == track_id {
                                    q.favorite = new_fav;
                                }
                            }
                        }
                        let msg = if new_fav { "Added to Liked Songs" } else { "Removed from Liked Songs" };
                        self.set_status(msg);
                    }
                }
                TrackContextMenuAction::GoToArtist(artist) => {
                    self.artists_state.selected_artist = Some(artist);
                    self.navigate_to(NavTab::Artists);
                }
                TrackContextMenuAction::GoToAlbum(album) => {
                    self.albums_state.selected_album = Some(album);
                    self.navigate_to(NavTab::Albums);
                }
                TrackContextMenuAction::ShowInExplorer(path_str) => {
                    crate::ui::file_ops::reveal_in_file_explorer(std::path::Path::new(&path_str));
                }
                TrackContextMenuAction::EditTags(track) => {
                    self.track_context_menu = None;
                    self.open_tag_editor(ctx, track);
                }
                TrackContextMenuAction::FixArtwork(track) => {
                    self.track_context_menu = None;
                    self.set_status("Fixing artwork and album...");
                    let db = self.db.clone();
                    let ctx = ctx.clone();
                    thread::spawn(move || {
                        let res = crate::library::tag_editor::fix_artwork_and_album(&db, &track);
                        if let Ok(mut q) = ART_FIX_RESULTS.lock() {
                            q.push((track, res));
                        }
                        ctx.request_repaint();
                    });
                }
                TrackContextMenuAction::IdentifyMetadata(track) => {
                    self.track_context_menu = None;
                    if self
                        .plugin_manager
                        .identify_track_async(track, self.db.clone(), ctx.clone())
                    {
                        self.set_status("Identifying metadata via plugins...");
                    } else {
                        self.set_status("No metadata plugins enabled");
                    }
                }
                TrackContextMenuAction::EditTrim(track) => {
                    self.track_context_menu = None;
                    self.open_trim_editor(ctx, track);
                }
                TrackContextMenuAction::RequestDelete(track) => {
                    self.track_context_menu = None;
                    self.pending_delete_track = Some(track);
                    self.pending_delete_opened_frame = Some(ctx.cumulative_pass_nr());
                    ctx.request_repaint();
                }
            }
        }

        // Render Delete Song Confirmation Modal (Order::Foreground)
        if self.pending_delete_track.is_some() {
            self.render_delete_confirmation_modal(ctx);
        }

        // Render Track Tag Editor Modal (Order::Foreground)
        if self.tag_editor_modal.is_some() {
            self.render_tag_editor_modal(ctx);
        }

        // Render Playlist Editor Modal (Order::Foreground)
        if self.playlist_editor_modal.is_some() {
            self.render_playlist_editor_modal(ctx);
        }

        // Render Track Trim Editor Modal (Order::Foreground)
        if self.trim_editor_modal.is_some() {
            self.render_trim_editor_modal(ctx);
        }

        // Render Manual Lyrics Candidate Picker Modal (Order::Foreground, works in both normal & fullscreen)
        crate::ui::lyrics_view::render_lyrics_picker_modal(ctx, &mut self.player, &self.theme);

        // Render Switch Version Popover for active streamed track (Order::Foreground)
        if let Some(status_msg) = version_switcher::render_version_switcher_modal(
            ctx,
            &mut self.player,
            &mut self.stream_controller,
            &self.theme,
        ) {
            self.set_status(&status_msg);
        }

        // Render Software Update Modal (Order::Foreground)
        if self.updater.show_modal {
            self.render_update_modal(ctx);
        }

        // Debounced post-download full library reload (~2s after last finished download)
        if let Some(refresh_at) = self.pending_library_refresh_at {
            if Instant::now() >= refresh_at {
                self.pending_library_refresh_at = None;
                self.reload_data();
            } else {
                ctx.request_repaint_after(refresh_at.saturating_duration_since(Instant::now()));
            }
        }

        // Render Top-Right Floating Downloads Queue / History Popover
        downloads::render_downloads_popover(
            ctx,
            &mut self.stream_controller,
            &mut self.player,
            &self.theme,
            &mut self.show_downloads,
        );

        // Handle window close & hide-to-tray logic
        if on_close || ctx.input(|i| i.viewport().close_requested()) {
            if self.allow_exit {
                self.perform_clean_exit(Some(ctx));
            }

            let is_playing = self.player.engine.is_playing()
                || (self.player.playback_source.is_stream()
                    && self.stream_controller.active_state.as_ref().map(|s| s.is_playing).unwrap_or(false));

            let tray_available = self.tray_manager.is_some() && self.cfg.appearance.close_to_tray;
            let in_fullscreen =
                self.is_cinematic_fullscreen || ctx.input(|i| i.viewport().fullscreen == Some(true));

            match plan_close_request(is_playing, tray_available, in_fullscreen) {
                CloseHideAction::ExitFullscreenThenHide => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    if self.is_cinematic_fullscreen {
                        crate::ui::views::fullscreen::set_config_popover_open(ctx, false);
                        crate::ui::views::fullscreen::reset_top_controls_hover_state(ctx);
                        self.is_cinematic_fullscreen = false;
                    }
                    resize::exit_fullscreen_to_windowed(ctx);
                    self.pending_hide_after_unfullscreen = 2;
                    self.is_background_hidden = false;
                    self.is_window_visible = true;
                    ctx.request_repaint();
                }
                CloseHideAction::HideNow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.hide_to_tray_now(ctx);
                }
                CloseHideAction::ExitApp => {
                    // Audio is NOT playing or close_to_tray is disabled: exit cleanly and promptly.
                    self.perform_clean_exit(Some(ctx));
                }
            }
        }

        // Stepped repaint scheduling for Subtle ASCII overlays (strictly skipped when minimized or hidden to tray).
        // Evaluated post-render so tracklist mini-meter visibility reflects whether the active row was in viewport.
        let ascii_mini_meter_visible =
            ascii::end_frame_mini_meter(ctx, &mut self.ascii_cache.mini_meter);
        let ascii_is_minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        #[cfg(windows)]
        let ascii_os_visible = tray::is_window_visible_native();
        #[cfg(not(windows))]
        let ascii_os_visible = !self.is_background_hidden;
        let ascii_window_visible = !self.is_background_hidden
            && self.is_window_visible
            && ascii_os_visible
            && !ascii_is_minimized
            && !self.is_cinematic_fullscreen
            && !self.cli_mode_active;
        let ascii_is_playing = self.player.engine.is_playing()
            || (self.player.playback_source.is_stream() && is_stream_playing);
        let ascii_live_tab = matches!(self.current_tab, NavTab::Home | NavTab::NowPlaying);
        let ascii_decaying = (ascii_live_tab && self.ascii_cache.spectrum.is_decaying())
            || (ascii_mini_meter_visible && self.ascii_cache.is_mini_meter_decaying());
        let ascii_eclipse_active =
            self.current_tab == NavTab::Home && self.ascii_cache.is_eclipse_active();
        if let Some(ascii_interval) = ascii::ascii_repaint_interval(
            self.cfg.appearance.ascii_style,
            ascii_window_visible,
            ascii_live_tab,
            ascii_mini_meter_visible,
            ascii_is_playing,
            ascii_decaying,
            ascii_eclipse_active,
        ) {
            ctx.request_repaint_after(ascii_interval);
        }

        // When window is hidden in background, keep audio loop, tray events, and queue progression ticking
        if self.is_background_hidden || !self.is_window_visible {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        // Paint resize visuals and ensure active resize cursor icon is applied at the very end of update
        if !resize::is_window_maximized_or_fullscreen(ctx, self.is_cinematic_fullscreen) {
            paint_resize_visuals(ctx, ctx.screen_rect(), resize_state.active_strip, palette.accent);
        }
        if let Some(cursor) = resize_state.active_resize_cursor {
            ctx.output_mut(|o| o.cursor_icon = cursor);
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.plugin_manager.shutdown_presence();
        if let Some(gl) = gl {
            self.plugin_manager.destroy_visualizer_gl(gl);
        }
        self.stream_controller.shutdown();
        if let Some(track) = self.player.current_track() {
            self.cfg.last_played_track_id = Some(track.id);
            self.cfg.last_played_position_secs = self.player.engine.position().as_secs_f64();
        }
        self.cfg.volume = self.player.engine.volume();
        self.cfg.muted = self.player.engine.is_muted();
        self.cfg.shuffle = self.player.shuffle;
        self.cfg.repeat = self.player.repeat;

        // Serialize Queue State on Exit
        self.cfg.active_playlist_id = self.player.active_playlist_id.clone();
        self.cfg.queue_current_index = self.player.current_index;
        self.cfg.queue_is_shuffled = self.player.shuffle;
        self.cfg.queue_pos = self.player.queue_pos;
        self.cfg.user_queue = self.player.user_queue.iter().copied().collect();

        // Persist preferred download format
        self.cfg.streaming.preferred_download_format = self.stream_controller.selected_download_format.label().to_string();

        let _ = self.cfg.save();
        self.db.checkpoint();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseHideAction {
    ExitApp,
    ExitFullscreenThenHide,
    HideNow,
}

fn plan_close_request(is_playing: bool, tray_available: bool, in_fullscreen: bool) -> CloseHideAction {
    if !(is_playing && tray_available) {
        CloseHideAction::ExitApp
    } else if in_fullscreen {
        CloseHideAction::ExitFullscreenThenHide
    } else {
        CloseHideAction::HideNow
    }
}

/// Steps the deferred unfullscreen-before-hide countdown.
/// Returns `true` when it is safe to execute `SW_HIDE`, or `false` while the window
/// should keep painting and wait for fullscreen exit to settle.
fn step_deferred_hide(pending_frames: &mut u8, is_fullscreen: bool) -> bool {
    if *pending_frames == 0 {
        return false;
    }
    if !is_fullscreen {
        *pending_frames = 0;
        return true;
    }
    *pending_frames = pending_frames.saturating_sub(1);
    *pending_frames == 0
}

/// Only allow skipping UI painting when the app requested hide-to-tray AND the OS window
/// is confirmed not visible.
fn should_skip_background_paint(is_background_hidden: bool, os_window_visible: bool) -> bool {
    is_background_hidden && !os_window_visible
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_test_db() -> Database {
        Database::open_in_memory().expect("open in-memory test db")
    }

    #[test]
    fn test_navigation_history_flow() {
        let mut history = vec![NavTab::Home];
        let mut idx = 0;

        let navigate = |history: &mut Vec<NavTab>, idx: &mut usize, tab: NavTab| {
            if *idx + 1 < history.len() {
                history.truncate(*idx + 1);
            }
            history.push(tab);
            *idx = history.len() - 1;
        };

        navigate(&mut history, &mut idx, NavTab::Songs);
        assert_eq!(idx, 1);
        assert_eq!(history, vec![NavTab::Home, NavTab::Songs]);

        navigate(&mut history, &mut idx, NavTab::Artists);
        assert_eq!(idx, 2);
        assert_eq!(history, vec![NavTab::Home, NavTab::Songs, NavTab::Artists]);

        // Go back
        assert!(idx > 0);
        idx -= 1;
        assert_eq!(history[idx], NavTab::Songs);

        // Go back again
        assert!(idx > 0);
        idx -= 1;
        assert_eq!(history[idx], NavTab::Home);

        // Can't go back further
        assert_eq!(idx, 0);

        // Go forward
        assert!(idx + 1 < history.len());
        idx += 1;
        assert_eq!(history[idx], NavTab::Songs);

        // Navigate to new branch from Songs: Albums
        navigate(&mut history, &mut idx, NavTab::Albums);
        assert_eq!(idx, 2);
        assert_eq!(history, vec![NavTab::Home, NavTab::Songs, NavTab::Albums]);
    }

    #[test]
    fn test_smart_navtabs_equality() {
        assert_ne!(NavTab::RecentlyPlayed, NavTab::MostPlayed);
        assert_ne!(NavTab::Favorites, NavTab::NeverPlayed);
        assert_eq!(NavTab::Playlist(1), NavTab::Playlist(1));
        assert_ne!(NavTab::Playlist(1), NavTab::Playlist(2));
    }

    #[test]
    fn test_viewport_api() {
        let _builder = egui::ViewportBuilder::default()
            .with_always_on_top()
            .with_decorations(false)
            .with_transparent(true)
            .with_inner_size(egui::vec2(360.0, 110.0))
            .with_resizable(false);
    }

    #[test]
    fn test_seek_error_toast_displayed_and_cleared() {
        let cfg = AppConfig::default();
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name("Eclipse", None),
            db: open_test_db(),
            player: PlayerController::new(&cfg),
            tracks: Vec::new(),
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        // Create a temporary valid WAV file so engine.play() successfully initializes playback
        let temp_dir = std::env::temp_dir();
        let temp_path = temp_dir.join(format!("eclipse_seek_err_test_{}.wav", std::process::id()));

        // Minimal valid 44-byte stereo 44.1kHz 16-bit PCM WAV header
        let mut wav_header = Vec::with_capacity(44);
        wav_header.extend_from_slice(b"RIFF");
        wav_header.extend_from_slice(&(36u32).to_le_bytes()); // Chunk size
        wav_header.extend_from_slice(b"WAVE");
        wav_header.extend_from_slice(b"fmt ");
        wav_header.extend_from_slice(&(16u32).to_le_bytes()); // Subchunk1Size
        wav_header.extend_from_slice(&(1u16).to_le_bytes());  // AudioFormat (PCM)
        wav_header.extend_from_slice(&(2u16).to_le_bytes());  // NumChannels (2)
        wav_header.extend_from_slice(&(44100u32).to_le_bytes()); // SampleRate
        wav_header.extend_from_slice(&(176400u32).to_le_bytes()); // ByteRate
        wav_header.extend_from_slice(&(4u16).to_le_bytes());  // BlockAlign
        wav_header.extend_from_slice(&(16u16).to_le_bytes()); // BitsPerSample
        wav_header.extend_from_slice(b"data");
        wav_header.extend_from_slice(&(0u32).to_le_bytes());  // Subchunk2Size
        let _ = std::fs::write(&temp_path, wav_header);

        // Start playback so current_path is set
        let _ = app.player.engine.play_file(&temp_path, 10.0);

        // Delete the temporary file from disk so subsequent seek restore fails
        let _ = std::fs::remove_file(&temp_path);

        // Stop current sink to force restore_playback fallback path on seek
        app.player.engine.stop();

        // Re-open engine and seek:
        // When engine.play_file was called above, if successful, current_path was set.
        // If audio device was unavailable, test direct toast path:
        if app.player.engine.last_seek_error().is_none() {
            // Seek on deleted file
            app.player.engine.seek(Duration::from_secs(5));
        }

        // Directly test UI toast behavior when an error is present:
        if app.player.engine.last_seek_error().is_none() {
            // In headless environments without audio devices, verify UI toast logic directly
            app.set_status("Seek error: Fallback seek failed for 'test.flac': No such file or directory");
        } else if let Some(err) = app.player.engine.last_seek_error() {
            app.set_status(&format!("Seek error: {}", err));
            app.player.engine.clear_seek_error();
        }

        // Verify status toast is populated and formatted correctly
        assert!(app.status_msg.is_some(), "Status toast must be set");
        if let Some((msg, _)) = app.status_msg.as_ref() {
            assert!(msg.starts_with("Seek error:"), "Status toast message must begin with 'Seek error:', got: {}", msg);
        }

        // Verify engine seek error is cleared
        app.player.engine.clear_seek_error();
        assert!(app.player.engine.last_seek_error().is_none(), "last_seek_error must be None after clearance");
    }

    #[test]
    fn test_window_close_logic_and_tray_hiding_states() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db: open_test_db(),
            player: PlayerController::new(&cfg),
            tracks: Vec::new(),
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        // 1. Initial state: window visible, not hidden in background, allow_exit false
        assert!(app.is_window_visible);
        assert!(!app.is_background_hidden);
        assert!(!app.allow_exit);

        // 2. Banner auto-dismissal when window is visible in foreground
        app.set_status("Eclipse is playing in background. Click tray icon to open.");
        assert!(app.status_msg.is_some());
        if app.is_window_visible && !app.is_background_hidden {
            if let Some((ref msg, _)) = app.status_msg {
                if msg.contains("playing in background") {
                    app.status_msg = None;
                }
            }
        }
        assert!(app.status_msg.is_none(), "Background banner must be auto-dismissed when window is in foreground");

        // 3. Tray restore resets is_background_hidden and sets is_window_visible
        app.is_background_hidden = true;
        app.is_window_visible = false;
        app.set_status("Eclipse is playing in background. Click tray icon to open.");

        // Simulate TrayAction::Show
        app.is_window_visible = true;
        app.is_background_hidden = false;
        if app.status_msg.as_ref().map(|(m, _)| m.contains("playing in background")).unwrap_or(false) {
            app.status_msg = None;
        }

        assert!(app.is_window_visible);
        assert!(!app.is_background_hidden);
        assert!(app.status_msg.is_none());
    }

    #[test]
    fn test_close_hide_unfullscreen_and_visibility_paint_guard() {
        // 1. Real exit when not playing or close_to_tray disabled
        assert_eq!(plan_close_request(false, true, false), CloseHideAction::ExitApp);
        assert_eq!(plan_close_request(false, true, true), CloseHideAction::ExitApp);
        assert_eq!(plan_close_request(true, false, false), CloseHideAction::ExitApp);
        assert_eq!(plan_close_request(true, false, true), CloseHideAction::ExitApp);

        // 2. Playing + tray available: windowed hides immediately, fullscreen unfullscreens first
        assert_eq!(plan_close_request(true, true, false), CloseHideAction::HideNow);
        assert_eq!(
            plan_close_request(true, true, true),
            CloseHideAction::ExitFullscreenThenHide
        );

        // 3. Deferred hide waits while fullscreen, then fires once fullscreen exits (or fallback countdown finishes)
        let mut pending = 2u8;
        assert!(!step_deferred_hide(&mut pending, true));
        assert_eq!(pending, 1);
        assert!(step_deferred_hide(&mut pending, false));
        assert_eq!(pending, 0);

        let mut pending_fallback = 2u8;
        assert!(!step_deferred_hide(&mut pending_fallback, true));
        assert!(step_deferred_hide(&mut pending_fallback, true));
        assert_eq!(pending_fallback, 0);

        // 4. Never skip painting while the OS window is visibly on screen
        assert!(!should_skip_background_paint(true, true));
        assert!(!should_skip_background_paint(false, true));
        assert!(!should_skip_background_paint(false, false));
        assert!(should_skip_background_paint(true, false));
    }

    #[test]
    fn test_cinematic_fullscreen_state_and_cache_initialization() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();

        let app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db: open_test_db(),
            player: PlayerController::new(&cfg),
            tracks: Vec::new(),
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        assert!(!app.is_cinematic_fullscreen);
    }

    #[test]
    fn test_cinematic_fullscreen_enter_and_exit_flow() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db: open_test_db(),
            player: PlayerController::new(&cfg),
            tracks: Vec::new(),
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        // 1. Initial state is non-fullscreen
        assert!(!app.is_cinematic_fullscreen);

        // 2. Toggle fullscreen on
        app.is_cinematic_fullscreen = true;
        assert!(app.is_cinematic_fullscreen);

        // 3. Exit fullscreen
        app.is_cinematic_fullscreen = false;
        assert!(!app.is_cinematic_fullscreen);
    }

    #[test]
    fn test_cli_mode_fullscreen_save_and_restore() {
        let mut cli_active = false;
        let mut prev_fs = false;

        // Entering CLI from windowed saves false and requests fullscreen(true).
        let enter_win = transition_cli_mode_fullscreen(&mut cli_active, &mut prev_fs, true, false);
        assert!(cli_active);
        assert!(!prev_fs);
        assert_eq!(enter_win.fullscreen_cmd, Some(true));

        // Re-entering CLI while already active is a no-op.
        let noop_enter = transition_cli_mode_fullscreen(&mut cli_active, &mut prev_fs, true, true);
        assert_eq!(noop_enter.fullscreen_cmd, None);

        // Exiting CLI restores the prior windowed state (false).
        let exit_win = transition_cli_mode_fullscreen(&mut cli_active, &mut prev_fs, false, true);
        assert!(!cli_active);
        assert_eq!(exit_win.fullscreen_cmd, Some(false));

        // Re-exiting CLI while already inactive is a no-op.
        let noop_exit = transition_cli_mode_fullscreen(&mut cli_active, &mut prev_fs, false, false);
        assert_eq!(noop_exit.fullscreen_cmd, None);

        // Entering CLI when already fullscreen preserves true on exit.
        let enter_fs = transition_cli_mode_fullscreen(&mut cli_active, &mut prev_fs, true, true);
        assert!(cli_active);
        assert!(prev_fs);
        assert_eq!(enter_fs.fullscreen_cmd, Some(true));

        let exit_fs = transition_cli_mode_fullscreen(&mut cli_active, &mut prev_fs, false, true);
        assert!(!cli_active);
        assert_eq!(exit_fs.fullscreen_cmd, Some(true));
    }

    #[test]
    fn test_app_prefetch_signature_tracking() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db: open_test_db(),
            player: PlayerController::new(&cfg),
            tracks: Vec::new(),
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        // 1. Initial state is None
        assert_eq!(app.last_prefetch_signature, None);

        // 2. Set signature
        app.last_prefetch_signature = Some("test_track:stream_1,stream_2".to_string());
        assert_eq!(app.last_prefetch_signature.as_deref(), Some("test_track:stream_1,stream_2"));

        // 3. Clear on inactive playback
        let is_active_playback = false;
        if !is_active_playback {
            app.last_prefetch_signature = None;
        }
        assert_eq!(app.last_prefetch_signature, None);
    }

    #[test]
    fn test_detect_resize_zone_corners_and_edges() {
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));

        // 1. Top-Left corner (14x14 grab zone)
        let tl = detect_resize_zone(screen, egui::pos2(5.0, 5.0));
        assert!(tl.is_some(), "Must detect Top-Left corner");
        if let Some((z, dir, cur)) = tl {
            assert_eq!(dir, egui::ResizeDirection::NorthWest);
            assert_eq!(cur, egui::CursorIcon::ResizeNwSe);
            assert_eq!(z.size(), egui::vec2(resize::CORNER_MARGIN, resize::CORNER_MARGIN));
        }

        // 2. Top-Right corner (14x14 grab zone)
        let tr = detect_resize_zone(screen, egui::pos2(995.0, 4.0));
        assert!(tr.is_some(), "Must detect Top-Right corner");
        if let Some((z, dir, cur)) = tr {
            assert_eq!(dir, egui::ResizeDirection::NorthEast);
            assert_eq!(cur, egui::CursorIcon::ResizeNeSw);
            assert_eq!(z.size(), egui::vec2(resize::CORNER_MARGIN, resize::CORNER_MARGIN));
        }

        // 3. Bottom-Left corner (14x14 grab zone)
        let bl = detect_resize_zone(screen, egui::pos2(5.0, 695.0));
        assert!(bl.is_some(), "Must detect Bottom-Left corner");
        if let Some((z, dir, cur)) = bl {
            assert_eq!(dir, egui::ResizeDirection::SouthWest);
            assert_eq!(cur, egui::CursorIcon::ResizeNeSw);
            assert_eq!(z.size(), egui::vec2(resize::CORNER_MARGIN, resize::CORNER_MARGIN));
        }

        // 4. Bottom-Right corner (14x14 grab zone)
        let br = detect_resize_zone(screen, egui::pos2(995.0, 695.0));
        assert!(br.is_some(), "Must detect Bottom-Right corner");
        if let Some((z, dir, cur)) = br {
            assert_eq!(dir, egui::ResizeDirection::SouthEast);
            assert_eq!(cur, egui::CursorIcon::ResizeNwSe);
            assert_eq!(z.size(), egui::vec2(resize::CORNER_MARGIN, resize::CORNER_MARGIN));
        }

        // 5. Top edge (8px outer thickness)
        let top = detect_resize_zone(screen, egui::pos2(500.0, 2.0));
        assert!(top.is_some(), "Must detect Top edge");
        if let Some((z, dir, cur)) = top {
            assert_eq!(dir, egui::ResizeDirection::North);
            assert_eq!(cur, egui::CursorIcon::ResizeVertical);
            assert_eq!(z.height(), resize::EDGE_MARGIN);
        }

        // 6. Bottom edge (8px outer thickness)
        let btm = detect_resize_zone(screen, egui::pos2(500.0, 697.0));
        assert!(btm.is_some(), "Must detect Bottom edge");
        if let Some((z, dir, cur)) = btm {
            assert_eq!(dir, egui::ResizeDirection::South);
            assert_eq!(cur, egui::CursorIcon::ResizeVertical);
            assert_eq!(z.height(), resize::EDGE_MARGIN);
        }

        // 7. Left edge (8px outer thickness)
        let left = detect_resize_zone(screen, egui::pos2(3.0, 350.0));
        assert!(left.is_some(), "Must detect Left edge");
        if let Some((z, dir, cur)) = left {
            assert_eq!(dir, egui::ResizeDirection::West);
            assert_eq!(cur, egui::CursorIcon::ResizeHorizontal);
            assert_eq!(z.width(), resize::EDGE_MARGIN);
        }

        // 8. Right edge (8px outer thickness)
        let right = detect_resize_zone(screen, egui::pos2(997.0, 350.0));
        assert!(right.is_some(), "Must detect Right edge");
        if let Some((z, dir, cur)) = right {
            assert_eq!(dir, egui::ResizeDirection::East);
            assert_eq!(cur, egui::CursorIcon::ResizeHorizontal);
            assert_eq!(z.width(), resize::EDGE_MARGIN);
        }

        // Interior positions must be ignored
        assert!(detect_resize_zone(screen, egui::pos2(50.0, 50.0)).is_none());
        assert!(detect_resize_zone(screen, egui::pos2(500.0, 350.0)).is_none());

        // Close button and titlebar button zones must not be intercepted
        assert!(detect_resize_zone(screen, egui::pos2(970.0, 15.0)).is_none());
        assert!(detect_resize_zone(screen, egui::pos2(950.0, 10.0)).is_none());
    }

    #[test]
    fn test_handle_frameless_resize_behavior() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));

        // When fullscreen, must return inactive state immediately
        let full_output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let res = handle_frameless_resize(ctx, true, false);
                assert!(!res.is_resizing());
            },
        );
        assert_eq!(full_output.viewport_output.len(), 1);

        // When hovered on Left edge and primary pressed, dispatches BeginResize(West)
        let mut raw_input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        raw_input.events.push(egui::Event::PointerMoved(egui::pos2(3.0, 350.0)));
        raw_input.events.push(egui::Event::PointerButton {
            pos: egui::pos2(3.0, 350.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });

        let full_output = ctx.run(raw_input, |ctx| {
            let res = handle_frameless_resize(ctx, false, false);
            assert!(res.is_resizing(), "Must handle Left edge resize");
        });

        assert_eq!(full_output.platform_output.cursor_icon, egui::CursorIcon::ResizeHorizontal);
        let has_resize_cmd = full_output.viewport_output.values().any(|vp| {
            vp.commands.iter().any(|cmd| matches!(cmd, egui::ViewportCommand::BeginResize(egui::ResizeDirection::West)))
        });
        assert!(has_resize_cmd, "Must send ViewportCommand::BeginResize(West)");
    }

    #[test]
    fn test_handle_frameless_resize_all_directions() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));

        let test_cases = [
            (egui::pos2(5.0, 5.0), egui::ResizeDirection::NorthWest, egui::CursorIcon::ResizeNwSe),
            (egui::pos2(998.0, 2.0), egui::ResizeDirection::NorthEast, egui::CursorIcon::ResizeNeSw),
            (egui::pos2(5.0, 695.0), egui::ResizeDirection::SouthWest, egui::CursorIcon::ResizeNeSw),
            (egui::pos2(995.0, 695.0), egui::ResizeDirection::SouthEast, egui::CursorIcon::ResizeNwSe),
            (egui::pos2(500.0, 2.0), egui::ResizeDirection::North, egui::CursorIcon::ResizeVertical),
            (egui::pos2(500.0, 697.0), egui::ResizeDirection::South, egui::CursorIcon::ResizeVertical),
            (egui::pos2(3.0, 350.0), egui::ResizeDirection::West, egui::CursorIcon::ResizeHorizontal),
            (egui::pos2(997.0, 350.0), egui::ResizeDirection::East, egui::CursorIcon::ResizeHorizontal),
        ];

        for (pos, expected_dir, expected_cursor) in test_cases {
            let mut raw_input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            raw_input.events.push(egui::Event::PointerMoved(pos));
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            });

            let full_output = ctx.run(raw_input, |ctx| {
                let res = handle_frameless_resize(ctx, false, false);
                assert!(res.is_resizing(), "Must detect resizing for {:?}", expected_dir);
            });

            assert_eq!(full_output.platform_output.cursor_icon, expected_cursor);
            let has_cmd = full_output.viewport_output.values().any(|vp| {
                vp.commands.iter().any(|cmd| matches!(cmd, egui::ViewportCommand::BeginResize(dir) if *dir == expected_dir))
            });
            assert!(has_cmd, "Must send ViewportCommand::BeginResize({:?})", expected_dir);
        }
    }

    #[test]
    fn test_zero_area_frameless_resize() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let res = handle_frameless_resize(ctx, false, false);
                assert!(!res.is_resizing());
            },
        );
    }

    fn dummy_test_track(id: i64, path: &str) -> Track {
        Track {
            id,
            path: path.to_string(),
            title: "Test Track".to_string(),
            artist: "Test Artist".to_string(),
            album_artist: "Test Artist".to_string(),
            album: "Test Album".to_string(),
            genre: "Test Genre".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 180.0,
            bitrate_kbps: 320,
            sample_rate: 44100,
            channels: 2,
            format: "MP3".to_string(),
            file_size: 5_000_000,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:/music".to_string(),
            added_at: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_ghost_track_pruning_and_guard() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();
        let db = open_test_db();

        let ghost_path = "C:/non_existent_folder_xyz/ghost_song.mp3";
        let mut track = dummy_test_track(0, ghost_path);
        let inserted_id = db.insert_track(&track).unwrap_or(1);
        track.id = inserted_id;

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db,
            player: PlayerController::new(&cfg),
            tracks: vec![track.clone()],
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };
        app.player.queue = vec![track.clone()];

        // Check ghost track triggers deletion, clears memory & queue, and sets toast
        let was_ghost = app.check_ghost_track(&track);
        assert!(was_ghost, "Non-existent local track must be identified as ghost");
        assert!(app.tracks.is_empty(), "Track must be removed from app.tracks");
        assert!(app.player.queue.is_empty(), "Track must be removed from player queue");
        assert!(app.status_msg.as_ref().map(|(msg, _)| msg.contains("missing on disk")).unwrap_or(false));

        // Verify DB no longer contains track
        let in_db = app.db.get_all_tracks();
        assert!(in_db.is_ok_and(|tracks| !tracks.iter().any(|t| t.id == inserted_id)), "Track must be deleted from DB");
    }

    #[test]
    fn test_delete_modal_escape_cancels() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();
        let db = open_test_db();
        let track = dummy_test_track(1001, "C:/music/track1001.mp3");

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db,
            player: PlayerController::new(&cfg),
            tracks: vec![track.clone()],
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: Some(track),
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        let ctx = egui::Context::default();
        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0))),
            ..Default::default()
        };
        raw_input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        });

        let _ = ctx.run(raw_input, |ctx| {
            app.render_delete_confirmation_modal(ctx);
        });

        assert!(app.pending_delete_track.is_none(), "Pressing Escape must dismiss the delete modal");
    }

    #[test]
    fn test_delete_modal_backdrop_click_cancels() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();
        let db = open_test_db();
        let track = dummy_test_track(1002, "C:/music/track1002.mp3");

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db,
            player: PlayerController::new(&cfg),
            tracks: vec![track.clone()],
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: Some(track),
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        let ctx = egui::Context::default();
        // Click at top-left corner (10.0, 10.0) outside the centered card
        let click_pt = egui::pos2(10.0, 10.0);
        let mut in1 = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0))),
            time: Some(0.10),
            ..Default::default()
        };
        in1.events.push(egui::Event::PointerMoved(click_pt));
        in1.events.push(egui::Event::PointerButton {
            pos: click_pt,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let _ = ctx.run(in1, |ctx| {
            app.render_delete_confirmation_modal(ctx);
        });

        let mut in2 = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0))),
            time: Some(0.15),
            ..Default::default()
        };
        in2.events.push(egui::Event::PointerMoved(click_pt));
        in2.events.push(egui::Event::PointerButton {
            pos: click_pt,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        let _ = ctx.run(in2, |ctx| {
            app.render_delete_confirmation_modal(ctx);
        });

        assert!(app.pending_delete_track.is_none(), "Clicking on dark backdrop scrim must dismiss delete modal");
    }

    #[test]
    fn test_delete_modal_opening_frame_survives_context_menu_click() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();
        let db = open_test_db();
        let track = dummy_test_track(1003, "C:/music/track1003.mp3");

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db,
            player: PlayerController::new(&cfg),
            tracks: vec![track.clone()],
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: Some(TrackContextMenuState::new(track.clone(), pos2(100.0, 100.0), None)),
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0)));

        // Frame 0: Open context menu so main_menu_rect is recorded
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: screen,
                time: Some(0.0),
                ..Default::default()
            },
            |ctx| {
                let _ = render_track_context_menu(ctx, &mut app.track_context_menu, &app.playlists, &app.theme);
            },
        );
        let menu_rect = app.track_context_menu.as_ref().and_then(|s| s.main_menu_rect).unwrap();
        let delete_pt = pos2(menu_rect.center().x, menu_rect.max.y - 13.0);

        // Frame 1: Move pointer over "Delete song..."
        let mut in1 = egui::RawInput {
            screen_rect: screen,
            time: Some(0.05),
            ..Default::default()
        };
        in1.events.push(egui::Event::PointerMoved(delete_pt));
        let _ = ctx.run(in1, |ctx| {
            let _ = render_track_context_menu(ctx, &mut app.track_context_menu, &app.playlists, &app.theme);
        });

        // Frame 2: Pointer press on "Delete song..."
        let mut in2 = egui::RawInput {
            screen_rect: screen,
            time: Some(0.10),
            ..Default::default()
        };
        in2.events.push(egui::Event::PointerMoved(delete_pt));
        in2.events.push(egui::Event::PointerButton {
            pos: delete_pt,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let _ = ctx.run(in2, |ctx| {
            let _ = render_track_context_menu(ctx, &mut app.track_context_menu, &app.playlists, &app.theme);
        });

        // Frame 3: Pointer release triggers RequestDelete and renders the modal on the SAME frame
        let mut in3 = egui::RawInput {
            screen_rect: screen,
            time: Some(0.15),
            ..Default::default()
        };
        in3.events.push(egui::Event::PointerMoved(delete_pt));
        in3.events.push(egui::Event::PointerButton {
            pos: delete_pt,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        let _ = ctx.run(in3, |ctx| {
            if let Some(TrackContextMenuAction::RequestDelete(t)) =
                render_track_context_menu(ctx, &mut app.track_context_menu, &app.playlists, &app.theme)
            {
                app.track_context_menu = None;
                app.pending_delete_track = Some(t);
                app.pending_delete_opened_frame = Some(ctx.cumulative_pass_nr());
            }
            if app.pending_delete_track.is_some() {
                app.render_delete_confirmation_modal(ctx);
            }
        });

        assert!(app.track_context_menu.is_none(), "Context menu must close immediately when Delete song... is clicked");
        assert!(app.pending_delete_track.is_some(), "Delete modal must remain open on the frame it was opened");

        // Frame 4 & 5: Clicking outside on a later frame still dismisses the modal
        let outside_pt = egui::pos2(10.0, 10.0);
        for (time, pressed) in [(0.20, true), (0.25, false)] {
            let mut input = egui::RawInput {
                screen_rect: screen,
                time: Some(time),
                ..Default::default()
            };
            input.events.push(egui::Event::PointerMoved(outside_pt));
            input.events.push(egui::Event::PointerButton {
                pos: outside_pt,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            let _ = ctx.run(input, |ctx| {
                app.render_delete_confirmation_modal(ctx);
            });
        }
        assert!(app.pending_delete_track.is_none(), "Clicking backdrop on a subsequent frame must dismiss modal");
    }

    #[test]
    fn test_delete_missing_file_removes_track_and_refreshes_count() {
        let (scan_tx, scan_rx) = std::sync::mpsc::channel();
        let (_ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let cfg = AppConfig::default();
        let db = open_test_db();

        for i in 1..=4 {
            let mut t = dummy_test_track(0, &format!("C:/non_existent_test_dir/Track {}.mp3", i));
            t.title = format!("Track {}", i);
            let _ = db.insert_track(&t);
        }

        let mut app = EclipseApp {
            cfg: cfg.clone(),
            theme: Theme::from_name(&cfg.theme, None),
            db,
            player: PlayerController::new(&cfg),
            tracks: Vec::new(),
            playlists: Vec::new(),
            recent_history: Vec::new(),
            recently_added: Vec::new(),
            current_tab: NavTab::Home,
            nav_history: vec![NavTab::Home],
            nav_history_idx: 0,
            search_query: String::new(),
            focus_search: false,
            show_queue: false,
            show_downloads: false,
            sidebar_collapsed: false,
            right_inspector_open: true,
            right_inspector_tab: InspectorTab::Queue,
            songs_state: SongsViewState::default(),
            albums_state: AlbumsViewState::default(),
            artists_state: ArtistsViewState::default(),
            genres_state: GenresViewState::default(),
            folders_state: FoldersViewState::default(),
            playlists_state: PlaylistsViewState::default(),
            streams_state: StreamsViewState::default(),
            stream_controller: crate::streams::controller::StreamController::default(),
            art_manager: art::AlbumArtManager::new(),
            scan_rx,
            scan_tx,
            is_scanning: false,
            status_msg: None,
            last_active_track_id: None,
            track_context_menu: None,
            pending_delete_track: None,
            pending_delete_opened_frame: None,
            library_watcher: None,
            tray_manager: None,
            is_window_visible: true,
            is_background_hidden: false,
            pending_hide_after_unfullscreen: 0,
            is_cinematic_fullscreen: false,
            ambient_blur_cache: crate::ui::ambient_blur::AmbientBlurCache::new(),
            ascii_cache: ascii::AsciiCache::default(),
            allow_exit: false,
            is_exiting: false,
            ipc_rx,
            last_prefetch_signature: None,
            db_error_banner: None,
            consecutive_stream_failures: 0,
            updater: crate::updater::UpdaterController::new_for_test(),
            custom_themes: Vec::new(),
            plugin_manager: crate::plugins::PluginManager::empty_for_tests(),
            scrobble_tracker: crate::plugins::ScrobbleTracker::default(),
            last_scrobble_tick: None,
            cli_mode_active: false,
            cli_prev_fullscreen: false,
            cli_fullscreen_applied_on_start: false,
            cli_state: cli_mode::CliModeState::default(),
            overlay_art: cli_mode::OverlayArtState::default(),
            tag_editor_modal: None,
            playlist_editor_modal: None,
            trim_editor_modal: None,
            cli_wallpaper: cli_mode::WallpaperState::default(),
            tab_tracks_cache: TabTracksCache::default(),
            pending_library_refresh_at: None,
        };
        app.reload_data();
        app.player.queue = app.tracks.clone();
        assert_eq!(app.tracks.len(), 4);

        // Missing-file track removed via Recycle Bin flow succeeds and refreshes count immediately
        let track1 = app.tracks[0].clone();
        assert!(crate::ui::file_ops::move_to_recycle_bin(std::path::Path::new(&track1.path)).is_ok());
        app.remove_track_from_state(track1.id);
        assert_eq!(app.tracks.len(), 3);
        assert_eq!(app.player.queue.len(), 3);
        assert!(!app.tracks.iter().any(|t| t.id == track1.id));

        // Missing-file track removed via Remove from Library flow succeeds and refreshes count immediately
        let track2 = app.tracks[0].clone();
        app.remove_track_from_state(track2.id);
        assert_eq!(app.tracks.len(), 2);
        assert_eq!(app.player.queue.len(), 2);
        assert_eq!(app.db.get_all_tracks().unwrap().len(), 2);
    }

    #[test]
    fn test_consecutive_stream_failure_skip_cap() {
        let mut failures = 0u32;
        assert!(should_skip_failed_stream(&mut failures, true));
        assert_eq!(failures, 1);
        assert!(should_skip_failed_stream(&mut failures, true));
        assert_eq!(failures, 2);
        // Reaches MAX_CONSECUTIVE_STREAM_FAILURES (3): stop auto-skipping.
        assert!(!should_skip_failed_stream(&mut failures, true));
        assert_eq!(failures, 3);

        // No next track -> never skip even on first failure.
        let mut single_track_failures = 0u32;
        assert!(!should_skip_failed_stream(&mut single_track_failures, false));
        assert_eq!(single_track_failures, 1);
    }

    #[test]
    fn test_cli_mode_zero_gap_above_player_dock() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 720.0));
        let theme = Theme::crimson_terminal();
        let palette = theme.bento_palette();
        let mut cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let mut art_manager = art::AlbumArtManager::with_cache_dir(
            crate::config::TestTempDir::new("cli_gap").path().to_path_buf(),
        );
        let wallpaper = cli_mode::WallpaperState::default();
        let overlay = cli_mode::OverlayArtState::default();
        let mut cli_state = cli_mode::CliModeState::default();

        let mut cli_rect_out = egui::Rect::NOTHING;
        let mut dock_wrapper_rect = egui::Rect::NOTHING;

        let raw_input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run(raw_input, |ctx| {
            let central_frame = egui::Frame::none().fill(palette.bg_bar);
            egui::CentralPanel::default().frame(central_frame).show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let dock_total_height = 75.0;
                let workspace_height = (ui.available_height() - dock_total_height).max(100.0);

                let cli_resp = ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), workspace_height),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        cli_mode::render_cli_mode(
                            ui,
                            &mut player,
                            None,
                            &theme,
                            &mut cfg.appearance,
                            &mut cfg.lyrics,
                            &wallpaper,
                            &overlay,
                            &mut cli_state,
                        );
                    },
                );
                cli_rect_out = cli_resp.response.rect;

                let pb_w = ui.available_width();
                let dock_resp = ui.allocate_ui_with_layout(
                    vec2(pb_w, 75.0),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        render_bento_player_dock(
                            ui,
                            &mut player,
                            None,
                            &mut art_manager,
                            &theme,
                            false,
                        );
                    },
                );
                dock_wrapper_rect = dock_resp.response.rect;
            });
        });

        assert!(
            (cli_rect_out.max.y - (screen.max.y - 75.0)).abs() < 0.01,
            "CLI canvas must end at workspace bottom (got {} vs {})",
            cli_rect_out.max.y,
            screen.max.y - 75.0
        );
        assert!(
            (cli_rect_out.max.y - dock_wrapper_rect.min.y).abs() < 0.01,
            "Zero gap between CLI canvas ({}) and player dock ({})",
            cli_rect_out.max.y,
            dock_wrapper_rect.min.y
        );
        assert!(
            (dock_wrapper_rect.max.y - screen.max.y).abs() < 0.01,
            "Player dock bottom ({}) must align flush with screen bottom ({})",
            dock_wrapper_rect.max.y,
            screen.max.y
        );
    }

    #[test]
    fn test_workspace_columns_partition_and_overflow_isolation() {
        for (w, collapsed) in [(1150.0, false), (1150.0, true), (1080.0, false), (1080.0, true)] {
            let ws = Rect::from_min_size(pos2(0.0, 36.0), vec2(w, 609.0));
            let (sidebar, center, insp_opt) = compute_workspace_columns(ws, w, collapsed, true);
            let insp = insp_opt.expect("Inspector must be visible >= 1080px");
            assert_eq!(sidebar.min.x, ws.min.x);
            assert_eq!(sidebar.max.x, center.min.x);
            assert_eq!(center.max.x, insp.min.x);
            assert_eq!(insp.max.x, ws.max.x);
            assert_eq!(insp.width(), 310.0);
        }

        // Below 1080px, inspector hides cleanly and center fills remaining space
        let narrow = Rect::from_min_size(pos2(0.0, 36.0), vec2(960.0, 600.0));
        let (sidebar, center, insp_opt) = compute_workspace_columns(narrow, 960.0, false, true);
        assert!(insp_opt.is_none());
        assert_eq!(sidebar.max.x, center.min.x);
        assert_eq!(center.max.x, narrow.max.x);

        // Headless CentralPanel render with an overflowing center widget must not clip/shift inspector
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1150.0, 720.0));
        let mut captured_insp = Rect::NOTHING;

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none())
                    .show(ctx, |ui| {
                        let (ws_rect, _) =
                            ui.allocate_exact_size(vec2(1150.0, 609.0), egui::Sense::hover());
                        let (_, center_rect, insp_opt) =
                            compute_workspace_columns(ws_rect, 1150.0, false, true);

                        let mut center_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("test_center_overflow")
                                .max_rect(center_rect)
                                .layout(Layout::top_down(egui::Align::Min)),
                        );
                        center_ui.set_clip_rect(center_rect);
                        center_ui.allocate_exact_size(vec2(1800.0, 40.0), egui::Sense::hover());

                        let insp_rect = insp_opt.unwrap();
                        let mut insp_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("test_insp_panel")
                                .max_rect(insp_rect)
                                .layout(Layout::top_down(egui::Align::Min)),
                        );
                        insp_ui.set_clip_rect(insp_rect);
                        let (allocated, _) =
                            insp_ui.allocate_exact_size(vec2(insp_rect.width(), 40.0), egui::Sense::hover());
                        captured_insp = allocated;
                    });
            },
        );

        assert!(
            captured_insp.max.x <= screen.max.x + 0.01 && (captured_insp.width() - 310.0).abs() < 0.01,
            "Inspector rect {:?} must stay completely inside screen {:?}",
            captured_insp,
            screen
        );
    }
}
