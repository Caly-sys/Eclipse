//! Compact dark Liquid Glass `Switch Version` popover for resolved/streamed tracks.
//!
//! Displays cached studio-version candidates (or triggers a one-shot background fetch if the
//! in-memory cache is empty), lets the user switch to an alternative YouTube source (persisted in
//! `stream_version_overrides`), and offers `Reset to Auto` when a manual override is active.

use crate::audio::PlayerController;
use crate::streams::controller::StreamController;
use crate::streams::playback::YouTubeAlternativeMatch;
use crate::streams::version::{
    format_duration_delta, format_duration_mmss, ScoredVersionCandidate,
};
use crate::ui::bento_theme::BentoPalette;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::theme::{readable_accent_fg, Theme};
use egui::{
    pos2, vec2, Align, Color32, CursorIcon, Layout, Rect, RichText, Rounding, ScrollArea, Sense,
    Stroke, Ui,
};

const VERSION_SWITCHER_STATE_ID: &str = "eclipse_version_switcher_modal_state";

#[derive(Debug, Clone, Default)]
struct VersionSwitcherModalState {
    open: bool,
    opened_frame: Option<u64>,
    track_key: String,
    fetched_for_key: Option<String>,
}

/// Open the `Switch Version` popover for the given streamed `track_key`.
pub fn open_version_switcher(ctx: &egui::Context, track_key: &str) {
    let id = egui::Id::new(VERSION_SWITCHER_STATE_ID);
    let mut state: VersionSwitcherModalState = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if state.track_key != track_key {
        state.fetched_for_key = None;
    }
    state.open = true;
    state.opened_frame = Some(ctx.cumulative_pass_nr());
    state.track_key = track_key.to_string();
    ctx.data_mut(|d| d.insert_temp(id, state));
}

/// Close the `Switch Version` popover if open.
pub fn close_version_switcher(ctx: &egui::Context) {
    let id = egui::Id::new(VERSION_SWITCHER_STATE_ID);
    let mut state: VersionSwitcherModalState = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    state.open = false;
    state.opened_frame = None;
    ctx.data_mut(|d| d.insert_temp(id, state));
}

/// Render the `Switch Version` Liquid Glass popover when open.
/// Returns an optional short status line when the user triggers a switch or reset.
pub fn render_version_switcher_modal(
    ctx: &egui::Context,
    player: &mut PlayerController,
    stream_controller: &mut StreamController,
    theme: &Theme,
) -> Option<String> {
    let id = egui::Id::new(VERSION_SWITCHER_STATE_ID);
    let mut state: VersionSwitcherModalState = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if !state.open {
        return None;
    }

    let Some(active_track) = player
        .playback_source
        .is_stream()
        .then(|| player.active_stream_track.clone())
        .flatten()
    else {
        state.open = false;
        state.opened_frame = None;
        ctx.data_mut(|d| d.insert_temp(id, state));
        return None;
    };

    let allow_dismiss = state
        .opened_frame
        .is_none_or(|f| ctx.cumulative_pass_nr() > f);

    if allow_dismiss && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        state.open = false;
        state.opened_frame = None;
        ctx.data_mut(|d| d.insert_temp(id, state));
        return None;
    }

    let track_key = active_track.provider_cache_key();
    if state.track_key != track_key {
        state.track_key = track_key.clone();
        state.fetched_for_key = None;
    }

    let has_cached = stream_controller
        .version_cache
        .get_candidates(&track_key)
        .is_some();
    let is_loading = stream_controller.version_cache.is_loading(&track_key);
    let error_msg = stream_controller
        .version_cache
        .error_by_track
        .get(&track_key)
        .cloned();

    // One-shot background fetch when cache is empty (never retries every frame)
    if !has_cached
        && !is_loading
        && error_msg.is_none()
        && state.fetched_for_key.as_deref() != Some(track_key.as_str())
    {
        state.fetched_for_key = Some(track_key.clone());
        stream_controller.fetch_version_candidates(active_track.clone());
    }

    let is_loading = stream_controller.version_cache.is_loading(&track_key);
    let is_override = stream_controller.version_cache.is_override(&track_key);
    let active_source_id = stream_controller
        .version_cache
        .active_source_id(&track_key)
        .map(str::to_string);
    let candidates: Vec<ScoredVersionCandidate> = stream_controller
        .version_cache
        .get_candidates(&track_key)
        .map(|s| s.to_vec())
        .unwrap_or_default();

    let screen_rect = ctx.screen_rect();
    let palette = theme.bento_palette();
    let mut close_modal = false;
    let mut trigger_retry = false;
    let mut trigger_reset = false;
    let mut picked_candidate: Option<YouTubeAlternativeMatch> = None;

    egui::Area::new(egui::Id::new("eclipse_version_switcher_modal_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen_rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            let scrim_resp = ui.allocate_rect(screen_rect, Sense::click());
            ui.painter()
                .rect_filled(screen_rect, Rounding::ZERO, Color32::from_black_alpha(152));

            let card_w = 468.0_f32.min(screen_rect.width() - 32.0).max(300.0_f32);
            let card_max_h = 460.0_f32.min(screen_rect.height() - 48.0).max(260.0_f32);
            let card_x = screen_rect.min.x + (screen_rect.width() - card_w) * 0.5_f32;
            let card_y = screen_rect.min.y
                + ((screen_rect.height() - card_max_h) * 0.40_f32).max(20.0_f32);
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
                        let inner_w = card_w - 32.0;
                        ui.set_width(inner_w);
                        ui.spacing_mut().item_spacing = vec2(0.0, 8.0);

                        // Header: Title + Reset to Auto (when override active) + Close
                        ui.horizontal(|ui| {
                            let (icon_box, _) =
                                ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
                            paint_icon(
                                ui.painter(),
                                Icon::Sliders,
                                icon_box,
                                readable_accent_fg(palette.accent, palette.bg_card),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Switch Version")
                                    .size(15.0)
                                    .color(palette.text_primary)
                                    .strong(),
                            );

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (close_rect, close_resp) =
                                    ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                                if close_resp.hovered() || close_resp.has_focus() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    ui.painter().rect_filled(
                                        close_rect,
                                        Rounding::same(6.0),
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
                                if close_resp.clicked() {
                                    close_modal = true;
                                }

                                if is_override {
                                    ui.add_space(6.0);
                                    let reset_btn = egui::Button::new(
                                        RichText::new("Reset to Auto")
                                            .size(11.5)
                                            .color(palette.text_secondary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(24)))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(vec2(0.0, 24.0));
                                    let reset_resp = ui.add(reset_btn);
                                    if reset_resp.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    if reset_resp.clicked() {
                                        trigger_reset = true;
                                        close_modal = true;
                                    }
                                }
                            });
                        });

                        // Target track summary line
                        ui.horizontal(|ui| {
                            let target_summary = format!(
                                "{} - {}",
                                active_track.display_artist(),
                                active_track.display_title()
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(target_summary)
                                        .size(11.5)
                                        .color(palette.text_muted),
                                )
                                .truncate(),
                            );
                            if active_track.duration_secs > 0.0 {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format_duration_mmss(
                                            active_track.duration_secs,
                                        ))
                                        .size(11.0)
                                        .color(palette.text_muted),
                                    );
                                });
                            }
                        });

                        // Subtle 1px divider
                        let (div_rect, _) =
                            ui.allocate_exact_size(vec2(inner_w, 1.0), Sense::hover());
                        ui.painter().rect_filled(
                            div_rect,
                            Rounding::ZERO,
                            Color32::from_white_alpha(18),
                        );

                        // Body: loading / error / empty / scrollable candidate list
                        if is_loading {
                            render_centered_state(
                                ui,
                                Icon::Refresh,
                                "Finding versions...",
                                None,
                                false,
                                &palette,
                                &mut trigger_retry,
                            );
                        } else if let Some(ref err) = error_msg {
                            render_centered_state(
                                ui,
                                Icon::Info,
                                "Could not load versions",
                                Some(err.as_str()),
                                true,
                                &palette,
                                &mut trigger_retry,
                            );
                        } else if candidates.is_empty() {
                            render_centered_state(
                                ui,
                                Icon::Music,
                                "No alternative versions found",
                                None,
                                true,
                                &palette,
                                &mut trigger_retry,
                            );
                        } else {
                            let list_max_h = (card_max_h - 116.0).max(150.0);
                            ScrollArea::vertical()
                                .id_salt("eclipse_version_switcher_scroll")
                                .max_height(list_max_h)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.set_width(inner_w);
                                    ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
                                    for item in &candidates {
                                        let is_active = active_source_id.as_deref()
                                            == Some(item.candidate.video_id.as_str());
                                        if render_version_row(ui, item, is_active, &palette) {
                                            picked_candidate = Some(item.candidate.clone());
                                            close_modal = true;
                                        }
                                    }
                                });
                        }
                    });
                    actual_card_rect = frame_resp.response.rect;
                },
            );

            if allow_dismiss && scrim_resp.clicked() {
                let clicked_outside = ctx
                    .pointer_interact_pos()
                    .is_none_or(|pos| !actual_card_rect.contains(pos));
                if clicked_outside {
                    close_modal = true;
                }
            }
        });

    let mut status_msg = None;

    if trigger_retry {
        state.fetched_for_key = Some(track_key.clone());
        stream_controller.fetch_version_candidates(active_track.clone());
    } else if trigger_reset {
        let req_id = player.next_stream_req_id();
        player.is_buffering_stream = true;
        stream_controller.reset_stream_version(req_id, active_track);
        status_msg = Some("Resetting stream version to auto...".to_string());
    } else if let Some(chosen) = picked_candidate {
        let req_id = player.next_stream_req_id();
        player.is_buffering_stream = true;
        let title = chosen.title.clone();
        stream_controller.switch_stream_version(req_id, active_track, chosen);
        status_msg = Some(format!("Switching version to '{title}'..."));
    }

    if close_modal {
        state.open = false;
        state.opened_frame = None;
    }

    ctx.data_mut(|d| d.insert_temp(id, state));
    status_msg
}

fn render_centered_state(
    ui: &mut Ui,
    icon: Icon,
    heading: &str,
    detail: Option<&str>,
    show_retry: bool,
    palette: &BentoPalette,
    trigger_retry: &mut bool,
) {
    ui.add_space(18.0);
    ui.vertical_centered(|ui| {
        let (icon_rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        paint_icon(ui.painter(), icon, icon_rect, palette.text_muted);
        ui.add_space(8.0);
        ui.label(
            RichText::new(heading)
                .size(13.0)
                .color(palette.text_secondary),
        );
        if let Some(msg) = detail {
            ui.add_space(4.0);
            ui.label(
                RichText::new(msg)
                    .size(11.5)
                    .color(palette.text_muted),
            );
        }
        if show_retry {
            ui.add_space(10.0);
            let btn = egui::Button::new(
                RichText::new("Retry")
                    .size(12.0)
                    .color(palette.text_primary),
            )
            .fill(palette.bg_center)
            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(24)))
            .rounding(Rounding::same(7.0))
            .min_size(vec2(84.0, 28.0));
            let resp = ui.add(btn);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                *trigger_retry = true;
            }
        }
    });
    ui.add_space(18.0);
}

fn render_version_row(
    ui: &mut Ui,
    scored: &ScoredVersionCandidate,
    is_active: bool,
    palette: &BentoPalette,
) -> bool {
    let row_w = ui.available_width();
    let row_h = 52.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::click());

    if resp.hovered() || resp.has_focus() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let bg = if is_active {
        Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            26,
        )
    } else if resp.hovered() || resp.has_focus() {
        palette.bg_card_hover
    } else {
        Color32::from_white_alpha(6)
    };

    let border = if is_active {
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(
                palette.accent.r(),
                palette.accent.g(),
                palette.accent.b(),
                120,
            ),
        )
    } else if resp.has_focus() {
        Stroke::new(1.0_f32, Color32::from_white_alpha(80))
    } else {
        Stroke::new(1.0_f32, Color32::from_white_alpha(12))
    };

    ui.painter().rect_filled(rect, Rounding::same(8.0), bg);
    ui.painter().rect_stroke(rect, Rounding::same(8.0), border);

    let inner = rect.shrink2(vec2(10.0, 7.0));
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_clip_rect(inner.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing = vec2(6.0, 3.0);

            // Top row: Candidate title (left) + Duration & signed delta (right)
            ui.horizontal(|ui| {
                let dur_text = format_duration_mmss(scored.candidate.duration_secs);
                let delta_text = scored.duration_delta_secs.map(format_duration_delta);
                let right_label = match delta_text {
                    Some(ref d) => format!("{dur_text} ({d})"),
                    None => dur_text,
                };
                let right_reserve = (right_label.len() as f32 * 6.5).max(48.0);
                let title_w = (inner.width() - right_reserve - 8.0).max(80.0);

                ui.allocate_ui_with_layout(
                    vec2(title_w, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let mut rt = RichText::new(&scored.candidate.title)
                            .size(12.5)
                            .color(palette.text_primary);
                        if is_active {
                            rt = rt.strong();
                        }
                        ui.add(egui::Label::new(rt).truncate());
                    },
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(right_label)
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                });
            });

            // Bottom row: Channel name (left) + crisp monochrome badge pills (right)
            ui.horizontal(|ui| {
                let mut pills: Vec<(&str, bool)> = Vec::with_capacity(3);
                if is_active {
                    pills.push(("Active", true));
                }
                for b in scored.badges.iter().take(2) {
                    pills.push((b.as_str(), false));
                }

                let pills_est_w: f32 = pills
                    .iter()
                    .map(|(lbl, _)| lbl.len() as f32 * 6.0 + 18.0)
                    .sum();
                let chan_w = (inner.width() - pills_est_w - 8.0).max(60.0);

                ui.allocate_ui_with_layout(
                    vec2(chan_w, 16.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&scored.candidate.channel_title)
                                    .size(11.0)
                                    .color(palette.text_muted),
                            )
                            .truncate(),
                        );
                    },
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                    for (label, accent_pill) in pills.into_iter().rev() {
                        render_monochrome_pill(ui, label, accent_pill, palette);
                    }
                });
            });
        },
    );

    resp.clicked()
}

fn render_monochrome_pill(ui: &mut Ui, label: &str, is_active_pill: bool, palette: &BentoPalette) {
    let (bg, fg, stroke) = if is_active_pill {
        (
            Color32::from_rgba_unmultiplied(
                palette.accent.r(),
                palette.accent.g(),
                palette.accent.b(),
                42,
            ),
            readable_accent_fg(palette.accent, palette.bg_card),
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(
                    palette.accent.r(),
                    palette.accent.g(),
                    palette.accent.b(),
                    110,
                ),
            ),
        )
    } else {
        (
            Color32::from_white_alpha(14),
            palette.text_secondary,
            Stroke::new(1.0_f32, Color32::from_white_alpha(22)),
        )
    };

    egui::Frame::none()
        .fill(bg)
        .stroke(stroke)
        .rounding(Rounding::same(4.0))
        .inner_margin(egui::Margin::symmetric(5.0, 1.0))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(10.0).color(fg));
        });
}
