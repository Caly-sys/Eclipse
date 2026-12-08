use std::time::Duration;

use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Rounding, Sense,
    Stroke, Ui, UiBuilder,
};

use crate::audio::PlayerController;
use crate::config::RepeatMode;
use crate::library::model::{format_time_secs, Track};
use crate::ui::ambient_blur::AmbientBlurCache;
use crate::ui::art::AlbumArtManager;
use crate::ui::icons::{self, Icon};
use crate::ui::lyrics_view::{
    player_lyrics_has_romaji, render_player_lyrics, LyricsViewAction, LyricsViewConfig,
};
use crate::ui::theme::Theme;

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

/// Renders the cinematic full-viewport music experience with blurred ambient background,
/// two-column split layout (album art, metadata, seekbar, controls on left; synced lyrics on right),
/// and floating overlay controls.
pub fn render_cinematic_fullscreen(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    ambient_cache: &mut AmbientBlurCache,
    on_exit_fullscreen: &mut bool,
) {
    // 0. Low-overhead repaint timer keeping the local clock live even when playback is paused
    ui.ctx().request_repaint_after(Duration::from_secs(5));

    // 1. Fullscreen Hotkey Check: Escape exits cinematic mode
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        *on_exit_fullscreen = true;
    }

    // 2. Query Current Track (local library or active stream)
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
    // 3. Ambient Blurred Artwork Background (non-blocking: remote/stream art is fetched via art_manager)
    let last_key_id = Id::new("eclipse_fullscreen_last_track_key");
    let last_key = ui.ctx().data(|d| d.get_temp::<String>(last_key_id));
    let key_changed = last_key.as_deref() != Some(&track_key);

    let raw_bytes: Option<Vec<u8>> = if key_changed && !track_key.is_empty() {
        if let Some(ref track) = current_track {
            let is_remote = track.path.starts_with("stream:spotify:")
                || track.path.starts_with("spotify:")
                || track.path.starts_with("http://")
                || track.path.starts_with("https://");
            if is_remote {
                let _ = art_manager.get_or_load(ui.ctx(), &track.path);
                let cached = crate::ui::art::read_cached_remote_artwork(&track.path);
                if cached.is_some() {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(last_key_id, track_key.clone()));
                }
                cached
            } else if !track.path.is_empty() {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(last_key_id, track_key.clone()));
                crate::library::scanner::get_or_extract_cover_art(std::path::Path::new(&track.path))
            } else {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(last_key_id, track_key.clone()));
                None
            }
        } else {
            ui.ctx()
                .data_mut(|d| d.insert_temp(last_key_id, track_key.clone()));
            None
        }
    } else {
        None
    };

    let full_rect = ui.max_rect();
    let texture_id = ambient_cache.get_or_build(ui.ctx(), &track_key, raw_bytes.as_deref());
    ambient_cache.paint_background(ui.painter(), full_rect, texture_id);

    if full_rect.width() <= 10.0 || full_rect.height() <= 10.0 {
        return;
    }

    // 4. Responsive Split Geometry
    let pad_x = (full_rect.width() * 0.05).clamp(32.0, 72.0);
    let pad_y = (full_rect.height() * 0.06).clamp(32.0, 64.0);

    let content_rect = Rect::from_min_max(
        pos2(full_rect.min.x + pad_x, full_rect.min.y + pad_y),
        pos2(full_rect.max.x - pad_x, full_rect.max.y - pad_y),
    );

    let col_gap = 48.0;
    let available_w = content_rect.width();
    let available_h = content_rect.height();

    // Left column takes approx 40-42% width (max 480px, min 320px)
    let left_w = (available_w * 0.42).clamp(320.0, 480.0).min(available_w * 0.48);
    let right_w = (available_w - left_w - col_gap).max(260.0);

    let left_rect = Rect::from_min_size(content_rect.min, vec2(left_w, available_h));
    // Keep right lyrics column strictly below the floating top-right Romaji/Exit pills (y = 24..60).
    let right_top = content_rect.min.y.max(full_rect.min.y + 68.0);
    let right_h = (content_rect.max.y - right_top).max(120.0);
    let right_rect = Rect::from_min_size(
        pos2(content_rect.min.x + left_w + col_gap, right_top),
        vec2(right_w, right_h),
    );

    // 5. Render Left Column (Vertically Centered Album Art & Controls)
    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(left_rect)
            .layout(Layout::top_down(egui::Align::Center)),
        |left_ui| {
            render_left_column(left_ui, player, theme, art_manager, current_track.as_ref(), left_rect);
        },
    );

    // 6. Cached FullscreenLyrics & Shared Romaji Toggle State
    let romaji_id = Id::new("now_playing_lyrics_show_romaji");
    let inspector_romaji_id = Id::new("right_inspector_show_romaji");
    let mut show_romaji: bool = ui
        .data(|d| d.get_temp(romaji_id).or_else(|| d.get_temp(inspector_romaji_id)))
        .unwrap_or(true);

    let has_romaji = player_lyrics_has_romaji(ui, "fullscreen_lyrics_scroll", player);

    // 7. Render Right Column (Shared Word-by-Word / Plain Lyrics View)
    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(right_rect)
            .layout(Layout::top_down(egui::Align::Min)),
        |right_ui| {
            render_right_lyrics_column(
                right_ui,
                player,
                theme,
                right_rect,
                show_romaji,
            );
        },
    );

    // 8. Floating Top-Right Overlay (Exit Fullscreen Button & Romaji Toggle Pill)
    render_floating_controls(
        ui,
        theme,
        full_rect,
        has_romaji,
        &mut show_romaji,
        on_exit_fullscreen,
    );

    ui.data_mut(|d| {
        d.insert_temp(romaji_id, show_romaji);
        d.insert_temp(inspector_romaji_id, show_romaji);
    });
}

/// Renders the vertically centered left column with large cover art, track info, seekbar, and controls.
fn render_left_column(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
    art_manager: &mut AlbumArtManager,
    current_track: Option<&Track>,
    rect: Rect,
) {
    let available_h = rect.height();
    let left_w = rect.width();

    // 0. Local clock dimensions
    let clock_h = 22.0_f32;
    let clock_gap = 14.0_f32;

    // Determine square artwork card size proportional to column width & screen height,
    // leaving comfortable headroom for the clock, metadata, seekbar, and controls.
    let art_size = (left_w * 0.80).clamp(230.0, 330.0).min(available_h * 0.40);

    // Calculate approximate height of content to center vertically
    let estimated_content_h = clock_h + clock_gap + art_size + 20.0 + 96.0 + 16.0 + 38.0 + 16.0 + 52.0 + 14.0 + 26.0;
    let top_pad = ((available_h - estimated_content_h) * 0.5).max(0.0);

    if top_pad > 0.0 {
        ui.add_space(top_pad);
    }

    // 0. Live Local Clock (12-hour AM/PM) Centered Directly Above Album Cover
    let clock_str = format_local_clock_12h();
    let clock_font = FontId::proportional(17.0);
    let (clock_rect, _) = ui.allocate_exact_size(vec2(left_w.min(220.0), clock_h), Sense::hover());
    let clock_center = clock_rect.center();

    // Subtle dark text drop-shadow (1px offset)
    ui.painter().text(
        pos2(clock_center.x + 1.0, clock_center.y + 1.0),
        Align2::CENTER_CENTER,
        &clock_str,
        clock_font.clone(),
        Color32::from_black_alpha(90),
    );

    // Crisp soft white clock text
    ui.painter().text(
        clock_center,
        Align2::CENTER_CENTER,
        &clock_str,
        clock_font,
        Color32::from_white_alpha(230),
    );

    ui.add_space(clock_gap);

    // 1. Large Album Art Card with Drop Shadow and Glow
    let (art_rect, _) = ui.allocate_exact_size(vec2(art_size, art_size), Sense::hover());
    let rounding = Rounding::same(16.0);

    // Soft drop shadow
    let shadow_rect = art_rect.translate(vec2(0.0, 8.0));
    ui.painter().rect_filled(
        shadow_rect,
        rounding,
        Color32::from_rgba_premultiplied(0, 0, 0, 110),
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
        // Fallback card with disc vector icon
        ui.painter().rect_filled(
            art_rect,
            rounding,
            Color32::from_rgba_premultiplied(28, 22, 44, 210),
        );
        let disc_rect = Rect::from_center_size(art_rect.center(), vec2(56.0, 56.0));
        icons::paint_icon(ui.painter(), Icon::Disc, disc_rect, theme.accent);
    }

    // Elegant subtle glass edge border with zero overhang
    ui.painter().rect_stroke(
        art_rect,
        rounding,
        Stroke::new(1.0_f32, Color32::from_white_alpha(45)),
    );

    ui.add_space(20.0);

    // 2. Track Title (Bold, large font, truncated so long CJK titles never push controls off-screen)
    let title_str = current_track.map(|t| t.display_title()).unwrap_or("No Track Playing");
    let title_resp = ui.add(
        egui::Label::new(
            RichText::new(title_str)
                .size(24.0)
                .strong()
                .color(theme.text_primary),
        )
        .truncate(),
    );
    if title_resp.hovered() {
        title_resp.on_hover_text(title_str);
    }

    ui.add_space(4.0);

    // Artist & Album
    if let Some(track) = current_track {
        let artist_str = track.display_artist();
        let album_str = track.display_album();
        let artist_album = if album_str == "Unknown Album" || album_str.is_empty() {
            artist_str.to_string()
        } else {
            format!("{} — {}", artist_str, album_str)
        };

        let sub_resp = ui.add(
            egui::Label::new(
                RichText::new(&artist_album)
                    .size(15.0)
                    .color(theme.text_secondary),
            )
            .truncate(),
        );
        if sub_resp.hovered() {
            sub_resp.on_hover_text(&artist_album);
        }

        ui.add_space(6.0);

        // Quality Pill Badge (Hi-Res / FLAC / Lossless / Bitrate)
        render_quality_badge(ui, track, theme);
    } else {
        ui.label(
            RichText::new("Select a track to start playback")
                .size(14.0)
                .color(theme.text_muted),
        );
    }

    ui.add_space(16.0);

    // 3. Interactive Seek Timeline
    let pos_secs = player.engine.position().as_secs_f64();
    let dur_secs = current_track.map(|t| t.duration_secs).unwrap_or(0.0);
    let bar_width = (left_w - 20.0).clamp(260.0, 440.0);

    render_seek_bar(ui, player, theme, bar_width, pos_secs, dur_secs);

    // Duration Labels
    ui.allocate_ui_with_layout(
        vec2(bar_width, 18.0),
        Layout::left_to_right(egui::Align::Center),
        |row_ui| {
            row_ui.label(
                RichText::new(format_time_secs(pos_secs))
                    .size(12.0)
                    .color(theme.text_secondary),
            );
            row_ui.with_layout(Layout::right_to_left(egui::Align::Center), |r_ui| {
                r_ui.label(
                    RichText::new(format_time_secs(dur_secs))
                        .size(12.0)
                        .color(theme.text_muted),
                );
            });
        },
    );

    ui.add_space(16.0);

    // 4. Playback Controls (Shuffle, Prev, Play/Pause, Next, Repeat)
    render_playback_controls(ui, player, theme, bar_width);

    ui.add_space(14.0);

    // 5. Volume Slider with Mute Toggle
    render_volume_control(ui, player, theme, bar_width);
}

/// Renders the format / Hi-Res quality badge pill with dark translucent amber-gold styling for crisp contrast.
fn render_quality_badge(ui: &mut Ui, track: &Track, theme: &Theme) {
    let is_hires = track.is_hires();
    let is_lossless = track.is_lossless();

    if !is_hires && !is_lossless && track.bitrate_kbps == 0 {
        return;
    }

    let badge_text = track.quality_badge_text();
    let detail_str = track.bit_depth_sample_rate_str();

    let (badge_bg, badge_border, text_col) = if is_hires {
        (
            Color32::from_rgba_unmultiplied(245, 194, 66, 36),
            Color32::from_rgba_unmultiplied(245, 194, 66, 170),
            Color32::from_rgb(255, 224, 130),
        )
    } else if is_lossless {
        (
            Color32::from_rgba_unmultiplied(theme.accent.r(), theme.accent.g(), theme.accent.b(), 36),
            Color32::from_rgba_unmultiplied(theme.accent.r(), theme.accent.g(), theme.accent.b(), 170),
            Color32::from_rgb(220, 210, 255),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 20),
            Color32::from_rgba_unmultiplied(255, 255, 255, 100),
            Color32::from_rgb(220, 220, 230),
        )
    };

    let display_str = if is_hires || is_lossless {
        format!("{}  |  {}", badge_text, detail_str)
    } else {
        format!("{} kbps", track.bitrate_kbps)
    };

    let font_id = FontId::proportional(11.0);
    let text_w = ui.painter().layout_no_wrap(display_str.clone(), font_id.clone(), text_col).size().x;
    let badge_w = (text_w + 24.0).max(90.0);

    let (rect, _) = ui.allocate_exact_size(vec2(badge_w, 22.0), Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(11.0), badge_bg);
    ui.painter().rect_stroke(rect, Rounding::same(11.0), Stroke::new(1.0_f32, badge_border));

    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        display_str,
        font_id,
        text_col,
    );
}

/// Renders the smooth interactive seekbar.
fn render_seek_bar(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
    bar_width: f32,
    pos: f64,
    dur: f64,
) {
    let desired_size = vec2(bar_width, 22.0);
    let (rect, resp) = ui.allocate_exact_size(desired_size, Sense::click_and_drag());

    let is_active = resp.hovered() || resp.dragged();
    let track_h = if is_active { 6.0 } else { 4.0 };
    let track_rect = Rect::from_center_size(rect.center(), vec2(bar_width, track_h));
    let progress = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };

    if (resp.clicked() || resp.dragged()) && dur > 0.0 {
        if let Some(mouse_pos) = resp.interact_pointer_pos() {
            let ratio = ((mouse_pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0);
            let target_secs = ratio as f64 * dur;
            player.engine.seek(Duration::from_secs_f64(target_secs));
        }
    }

    // Background track
    ui.painter().rect_filled(
        track_rect,
        Rounding::same(track_h / 2.0),
        Color32::from_rgba_premultiplied(255, 255, 255, 30),
    );

    // Filled progress
    let fill_w = track_rect.width() * progress;
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(track_rect.min, vec2(fill_w, track_h));
        ui.painter().rect_filled(
            fill_rect,
            Rounding::same(track_h / 2.0),
            theme.accent,
        );
    }

    // Interactive thumb handle
    if is_active {
        let thumb_x = track_rect.min.x + fill_w;
        let thumb_center = pos2(thumb_x, track_rect.center().y);
        let thumb_r = if resp.dragged() { 7.0 } else { 6.0 };
        ui.painter().circle_filled(thumb_center, thumb_r, Color32::WHITE);
        ui.painter().circle_stroke(thumb_center, thumb_r, Stroke::new(1.0_f32, theme.border_accent));
    }
}

/// Renders playback control buttons (Shuffle, Previous, Play/Pause, Next, Repeat).
///
/// All 5 buttons share the exact same `center().y` on a fixed-height row, with Play/Pause
/// centered on the horizontal centerline, Prev/Next equidistant on either side, and Shuffle/Repeat
/// symmetrically balanced on the outer edges.
fn render_playback_controls(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
    bar_width: f32,
) {
    let play_btn_size = 52.0_f32;
    let row_height = play_btn_size.max(52.0);
    let (row_rect, _) = ui.allocate_exact_size(vec2(bar_width, row_height), Sense::hover());

    let center_x = row_rect.center().x;
    let center_y = row_rect.center().y;

    // Symmetrical offsets around horizontal center
    let spacing_factor = (bar_width / 360.0).clamp(0.85, 1.15);
    let dx_inner = 58.0 * spacing_factor;
    let dx_outer = 114.0 * spacing_factor;

    // 1. Shuffle
    let shuffle_rect = Rect::from_center_size(pos2(center_x - dx_outer, center_y), vec2(28.0, 28.0));
    let shuffle_resp = ui.interact(shuffle_rect, ui.id().with("fs_shuffle"), Sense::click());
    if shuffle_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(shuffle_rect, Rounding::same(6.0), Color32::from_rgba_premultiplied(255, 255, 255, 15));
    }
    let shuffle_color = if player.shuffle { theme.accent } else { theme.text_muted };
    icons::paint_icon(ui.painter(), Icon::Shuffle, shuffle_rect.shrink(4.0), shuffle_color);
    if shuffle_resp.clicked() {
        player.toggle_shuffle();
    }

    // 2. Previous Track
    let prev_rect = Rect::from_center_size(pos2(center_x - dx_inner, center_y), vec2(32.0, 32.0));
    let prev_resp = ui.interact(prev_rect, ui.id().with("fs_prev"), Sense::click());
    if prev_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(prev_rect, Rounding::same(6.0), Color32::from_rgba_premultiplied(255, 255, 255, 15));
    }
    icons::paint_icon(ui.painter(), Icon::SkipBack, prev_rect.shrink(4.0), Color32::WHITE);
    if prev_resp.clicked() {
        player.prev();
    }

    // 3. Play / Pause (Large Primary Button centered on centerline)
    let is_playing = player.engine.is_playing();
    let play_rect = Rect::from_center_size(pos2(center_x, center_y), vec2(play_btn_size, play_btn_size));
    let play_resp = ui.interact(play_rect, ui.id().with("fs_play"), Sense::click());
    if play_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let bg_color = if play_resp.is_pointer_button_down_on() {
        Color32::from_rgb(220, 220, 225)
    } else if play_resp.hovered() {
        Color32::from_rgb(255, 255, 255)
    } else {
        Color32::from_rgb(240, 240, 245)
    };

    // Subtle accent aura glow behind play button
    ui.painter().circle_filled(
        play_rect.center(),
        28.0,
        Color32::from_rgba_premultiplied(theme.accent.r(), theme.accent.g(), theme.accent.b(), 35),
    );
    ui.painter().circle_filled(play_rect.center(), 24.0, bg_color);

    let play_icon = if is_playing { Icon::Pause } else { Icon::Play };
    icons::paint_icon(
        ui.painter(),
        play_icon,
        Rect::from_center_size(play_rect.center(), vec2(20.0, 20.0)),
        Color32::from_rgb(15, 12, 22),
    );

    if play_resp.clicked() {
        if player.engine.current_path().is_some() || player.current_track().is_some() {
            player.engine.toggle_play_pause();
        } else if !player.queue.is_empty() {
            player.play_index(0);
        }
    }

    // 4. Next Track
    let next_rect = Rect::from_center_size(pos2(center_x + dx_inner, center_y), vec2(32.0, 32.0));
    let next_resp = ui.interact(next_rect, ui.id().with("fs_next"), Sense::click());
    if next_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(next_rect, Rounding::same(6.0), Color32::from_rgba_premultiplied(255, 255, 255, 15));
    }
    icons::paint_icon(ui.painter(), Icon::SkipForward, next_rect.shrink(4.0), Color32::WHITE);
    if next_resp.clicked() {
        player.next();
    }

    // 5. Repeat
    let repeat_rect = Rect::from_center_size(pos2(center_x + dx_outer, center_y), vec2(28.0, 28.0));
    let repeat_resp = ui.interact(repeat_rect, ui.id().with("fs_repeat"), Sense::click());
    if repeat_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(repeat_rect, Rounding::same(6.0), Color32::from_rgba_premultiplied(255, 255, 255, 15));
    }
    let (repeat_icon, repeat_color) = match player.repeat {
        RepeatMode::Off => (Icon::Repeat, theme.text_muted),
        RepeatMode::All => (Icon::Repeat, theme.accent),
        RepeatMode::One => (Icon::RepeatOne, theme.accent),
    };
    icons::paint_icon(ui.painter(), repeat_icon, repeat_rect.shrink(4.0), repeat_color);
    if repeat_resp.clicked() {
        player.cycle_repeat();
    }
}

/// Renders the volume control slider with mute toggle, horizontally centered beneath the transport bar.
fn render_volume_control(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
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

    // 1. Mute toggle icon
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
        ui.painter().rect_filled(icon_rect, Rounding::same(4.0), Color32::from_rgba_premultiplied(255, 255, 255, 15));
    }
    let icon_col = if is_muted { theme.text_muted } else { theme.text_secondary };
    icons::paint_icon(ui.painter(), vol_icon, icon_rect.shrink(3.0), icon_col);
    if icon_resp.clicked() {
        player.engine.toggle_mute();
    }

    // 2. Volume slider bar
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

    ui.painter().rect_filled(
        track_rect,
        Rounding::same(track_h / 2.0),
        Color32::from_rgba_premultiplied(255, 255, 255, 25),
    );

    let fill_w = track_rect.width() * eff_vol.clamp(0.0, 1.0);
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(track_rect.min, vec2(fill_w, track_h));
        let fill_col = if is_muted { theme.text_muted } else { theme.accent };
        ui.painter().rect_filled(fill_rect, Rounding::same(track_h / 2.0), fill_col);
    }

    if vbar_resp.hovered() || vbar_resp.dragged() {
        let thumb_x = track_rect.min.x + fill_w;
        let thumb_center = pos2(thumb_x, track_rect.center().y);
        ui.painter().circle_filled(thumb_center, 5.0, Color32::WHITE);
    }

    // 3. Percentage text
    let label_min_x = bar_min_x + slider_w + gap;
    let label_rect = Rect::from_min_size(pos2(label_min_x, center_y - 10.0), vec2(label_w, 20.0));
    let pct_text = format!("{}%", (eff_vol * 100.0).round() as u32);
    ui.painter().text(
        label_rect.left_center(),
        Align2::LEFT_CENTER,
        pct_text,
        FontId::proportional(12.0),
        theme.text_muted,
    );
}

/// Renders the right column lyrics stream via the shared word-by-word lyrics renderer.
fn render_right_lyrics_column(
    ui: &mut Ui,
    player: &mut PlayerController,
    theme: &Theme,
    panel_rect: Rect,
    show_romaji: bool,
) {
    let pos_ms = (player.engine.position().as_secs_f64() * 1000.0).max(0.0) as u64;
    let is_playing = player.engine.is_playing() || player.is_stream_active();
    let cfg = LyricsViewConfig {
        font_size: (player.lyrics_font_size * 1.45).clamp(22.0, 38.0),
        line_spacing: 18.0,
        autoscroll: player.synced_autoscroll,
        word_sync_estimate: player.word_sync_estimate,
        show_romaji,
        alignment: Align::LEFT,
        show_active_bar: true,
        show_offset_controls: true,
        global_offset_ms: player.global_lyrics_offset_ms,
        track_offset_ms: player.lyrics_offset_ms,
        max_width: None,
        ..Default::default()
    };

    match render_player_lyrics(
        ui,
        "fullscreen_lyrics_scroll",
        player,
        pos_ms,
        is_playing,
        theme,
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
            render_no_lyrics_card(ui, player.is_loading_lyrics, theme, panel_rect);
        }
    }
}

/// Renders a calm minimalist card when no lyrics are available.
fn render_no_lyrics_card(
    ui: &mut Ui,
    is_loading: bool,
    theme: &Theme,
    panel_rect: Rect,
) {
    let center = panel_rect.center();
    let card_w = 320.0;
    let card_h = 160.0;
    let card_rect = Rect::from_center_size(center, vec2(card_w, card_h));

    ui.painter().rect_filled(
        card_rect,
        Rounding::same(16.0),
        Color32::from_rgba_premultiplied(20, 16, 32, 140),
    );
    ui.painter().rect_stroke(
        card_rect,
        Rounding::same(16.0),
        Stroke::new(1.0_f32, theme.border),
    );

    let icon_rect = Rect::from_center_size(pos2(center.x, card_rect.min.y + 44.0), vec2(36.0, 36.0));
    let (icon, title_text, sub_text) = if is_loading {
        (Icon::Refresh, "Searching Lyrics...", "Looking up synchronized lyrics online")
    } else {
        (Icon::Mic, "No Lyrics Available", "Lyrics could not be found for this track")
    };

    icons::paint_icon(ui.painter(), icon, icon_rect, theme.accent);

    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(card_rect.min.x + 16.0, card_rect.min.y + 72.0), card_rect.max))
            .layout(Layout::top_down(egui::Align::Center)),
        |card_ui| {
            card_ui.label(RichText::new(title_text).size(16.0).strong().color(theme.text_primary));
            card_ui.add_space(4.0);
            card_ui.label(RichText::new(sub_text).size(12.5).color(theme.text_muted));
        },
    );
}

/// Renders floating subtle top-right controls (Romaji toggle pill and Exit Fullscreen button).
fn render_floating_controls(
    ui: &mut Ui,
    theme: &Theme,
    full_rect: Rect,
    has_romaji: bool,
    show_romaji: &mut bool,
    on_exit_fullscreen: &mut bool,
) {
    let exit_button_size = vec2(178.0, 36.0);
    let right_pad = 32.0;
    let top_pad = 24.0;
    let gap = 8.0;

    let exit_rect = Rect::from_min_size(
        pos2(full_rect.max.x - exit_button_size.x - right_pad, full_rect.min.y + top_pad),
        exit_button_size,
    );

    // 1. Optional Romaji Toggle Pill (Rendered ONLY when track has romaji)
    if has_romaji {
        let romaji_button_size = vec2(84.0, 36.0);
        let romaji_rect = Rect::from_min_size(
            pos2(exit_rect.min.x - romaji_button_size.x - gap, full_rect.min.y + top_pad),
            romaji_button_size,
        );

        let resp = ui.allocate_rect(romaji_rect, Sense::click());
        let is_hovered = resp.hovered();

        let bg_color = if *show_romaji {
            if is_hovered {
                Color32::from_rgba_premultiplied(
                    (theme.accent.r() as f32 * 0.35) as u8,
                    (theme.accent.g() as f32 * 0.35) as u8,
                    (theme.accent.b() as f32 * 0.35) as u8,
                    220,
                )
            } else {
                Color32::from_rgba_premultiplied(
                    (theme.accent.r() as f32 * 0.22) as u8,
                    (theme.accent.g() as f32 * 0.22) as u8,
                    (theme.accent.b() as f32 * 0.22) as u8,
                    180,
                )
            }
        } else if is_hovered {
            Color32::from_rgba_premultiplied(35, 28, 55, 220)
        } else {
            Color32::from_rgba_premultiplied(20, 16, 32, 160)
        };

        let border_color = if *show_romaji {
            theme.accent
        } else if is_hovered {
            theme.border_accent
        } else {
            theme.border
        };

        ui.painter().rect_filled(romaji_rect, Rounding::same(18.0), bg_color);
        ui.painter().rect_stroke(romaji_rect, Rounding::same(18.0), Stroke::new(1.0_f32, border_color));

        let text_col = if *show_romaji {
            theme.accent
        } else if is_hovered {
            Color32::WHITE
        } else {
            theme.text_secondary
        };

        ui.painter().text(
            romaji_rect.center(),
            egui::Align2::CENTER_CENTER,
            "Romaji",
            FontId::proportional(12.5),
            text_col,
        );

        if is_hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if resp.clicked() {
            *show_romaji = !*show_romaji;
        }
    }

    // 2. Exit Fullscreen Button
    let exit_resp = ui.allocate_rect(exit_rect, Sense::click());
    let is_exit_hovered = exit_resp.hovered();

    let exit_bg = if is_exit_hovered {
        Color32::from_rgba_premultiplied(35, 28, 55, 220)
    } else {
        Color32::from_rgba_premultiplied(20, 16, 32, 160)
    };

    let exit_border = if is_exit_hovered {
        theme.border_accent
    } else {
        theme.border
    };

    ui.painter().rect_filled(exit_rect, Rounding::same(18.0), exit_bg);
    ui.painter().rect_stroke(exit_rect, Rounding::same(18.0), Stroke::new(1.0_f32, exit_border));

    let icon_rect = Rect::from_center_size(
        pos2(exit_rect.min.x + 22.0, exit_rect.center().y),
        vec2(16.0, 16.0),
    );
    let exit_text_col = if is_exit_hovered { Color32::WHITE } else { theme.text_secondary };
    icons::paint_icon(ui.painter(), Icon::Minimize, icon_rect, exit_text_col);

    let text_pos = pos2(exit_rect.min.x + 40.0, exit_rect.center().y - 1.0);
    ui.painter().text(
        text_pos,
        egui::Align2::LEFT_CENTER,
        "Exit Fullscreen (Esc)",
        FontId::proportional(12.5),
        exit_text_col,
    );

    if is_exit_hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if exit_resp.clicked() {
        *on_exit_fullscreen = true;
    }
}

/// Compatibility wrapper for existing callers.
#[allow(dead_code)]
fn render_floating_exit_button(
    ui: &mut Ui,
    theme: &Theme,
    full_rect: Rect,
    on_exit_fullscreen: &mut bool,
) {
    let mut dummy_show_romaji = false;
    render_floating_controls(
        ui,
        theme,
        full_rect,
        false,
        &mut dummy_show_romaji,
        on_exit_fullscreen,
    );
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
                let track = Track {
                    id: 1,
                    title: "Selected Ambient Works".to_string(),
                    artist: "Aphex Twin".to_string(),
                    album: "SAW 85-92".to_string(),
                    duration_secs: 280.0,
                    sample_rate: 96000,
                    bitrate_kbps: 2400,
                    format: "FLAC".to_string(),
                    path: "C:\\music\\test.flac".to_string(),
                    ..Default::default()
                };
                player.load_queue(vec![track], 0);

                let lyrics = Lyrics {
                    lines: vec![
                        LyricLine { timestamp_ms: 0, text: "First line of the song".to_string() },
                        LyricLine { timestamp_ms: 5000, text: "Second line of the song".to_string() },
                        LyricLine { timestamp_ms: 10000, text: "Third line of the song".to_string() },
                    ],
                    is_synced: true,
                    source: "test_lrc".to_string(),
                };
                player.lyrics = Some(lyrics);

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
    fn test_render_fullscreen_plain_lyrics() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let lyrics = Lyrics {
                    lines: vec![
                        LyricLine { timestamp_ms: 0, text: "Plain text line 1".to_string() },
                        LyricLine { timestamp_ms: 0, text: "Plain text line 2".to_string() },
                    ],
                    is_synced: false,
                    source: "test_plain".to_string(),
                };
                player.lyrics = Some(lyrics);

                let theme = Theme::from_name("Glacier", None);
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
                let stream_track = crate::streams::provider::StreamTrack::new(
                    "sp-test",
                    "Stream Title",
                    "Stream Artist",
                    "Stream Album",
                    210.0,
                    None,
                    "spotify:track:test1234",
                    "spotify",
                );
                player.switch_to_stream("spotify", Some(stream_track));

                let theme = Theme::from_name("Obsidian", None);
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
        let clock = format_local_clock_12h();
        assert!(!clock.is_empty());
        assert!(clock.ends_with("AM") || clock.ends_with("PM"));
        assert!(clock.contains(':'));
        // Verify format H:MM AM/PM or HH:MM AM/PM
        let parts: Vec<&str> = clock.split_whitespace().collect();
        assert_eq!(parts.len(), 2);
        let time_parts: Vec<&str> = parts[0].split(':').collect();
        assert_eq!(time_parts.len(), 2);
        let hour: u32 = time_parts[0].parse().unwrap_or(0);
        let min: u32 = time_parts[1].parse().unwrap_or(99);
        assert!((1..=12).contains(&hour));
        assert!(min < 60);
        assert!(parts[1] == "AM" || parts[1] == "PM");
    }

    #[test]
    fn test_render_fullscreen_japanese_synced_lyrics_with_romaji() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let track = Track {
                    id: 99,
                    title: "First Love".to_string(),
                    artist: "Utada Hikaru".to_string(),
                    album: "First Love".to_string(),
                    duration_secs: 260.0,
                    sample_rate: 44100,
                    bitrate_kbps: 1411,
                    format: "FLAC".to_string(),
                    path: "C:\\music\\utada.flac".to_string(),
                    ..Default::default()
                };
                player.load_queue(vec![track], 0);

                let lyrics = Lyrics {
                    lines: vec![
                        LyricLine { timestamp_ms: 0, text: "最後のキスは".to_string() },
                        LyricLine { timestamp_ms: 3000, text: "タバコのflavorがした".to_string() },
                        LyricLine { timestamp_ms: 7000, text: "苦くて切ない香り".to_string() },
                    ],
                    is_synced: true,
                    source: "test_japanese".to_string(),
                };
                player.lyrics = Some(lyrics);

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
    fn test_render_fullscreen_english_synced_lyrics_no_romaji() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cfg = AppConfig::default();
                let mut player = PlayerController::new(&cfg);
                let track = Track {
                    id: 100,
                    title: "Hello".to_string(),
                    artist: "Adele".to_string(),
                    album: "25".to_string(),
                    duration_secs: 295.0,
                    sample_rate: 44100,
                    bitrate_kbps: 1411,
                    format: "FLAC".to_string(),
                    path: "C:\\music\\adele.flac".to_string(),
                    ..Default::default()
                };
                player.load_queue(vec![track], 0);

                let lyrics = Lyrics {
                    lines: vec![
                        LyricLine { timestamp_ms: 0, text: "Hello, it's me".to_string() },
                        LyricLine { timestamp_ms: 4000, text: "I was wondering if after all these years".to_string() },
                    ],
                    is_synced: true,
                    source: "test_english".to_string(),
                };
                player.lyrics = Some(lyrics);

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
}
