use crate::ui::icons::{paint_icon, render_icon, Icon};
use crate::ui::theme::{contrast_text_for, readable_accent_fg, Theme};
use egui::{vec2, Color32, Layout, Rect, RichText, Rounding, Stroke, Ui, UiBuilder};

#[derive(Debug, Clone, Copy, Default)]
pub struct TitlebarSearchOutcome {
    pub submitted: bool,
    pub focused_or_edited: bool,
    pub cleared: bool,
    pub nav_down: bool,
    pub nav_up: bool,
    pub anchor_rect: Option<Rect>,
    pub input_id: Option<egui::Id>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_titlebar(
    ui: &mut Ui,
    theme: &Theme,
    search_query: &mut String,
    search_hint: &str,
    capture_vertical_arrows: bool,
    on_scan: &mut bool,
    focus_search: &mut bool,
    can_go_back: bool,
    can_go_forward: bool,
    on_back: &mut bool,
    on_forward: &mut bool,
    on_close: &mut bool,
    active_downloads: usize,
    show_downloads: &mut bool,
    update_badge: Option<&str>,
    on_open_update: &mut bool,
    cli_mode_active: bool,
    show_cli_back_button: bool,
    on_cli_back: &mut bool,
) -> TitlebarSearchOutcome {
    let palette = theme.bento_palette();
    let item_rounding = Rounding::same(palette.button_rounding);
    let border_stroke = if palette.frame_border_width > 0.0 {
        Stroke::new(palette.frame_border_width, palette.seam)
    } else {
        Stroke::NONE
    };
    let titlebar_height = 36.0;
    let titlebar_rect = {
        let mut r = ui.available_rect_before_wrap();
        r.max.y = r.min.y + titlebar_height;
        r
    };

    // Cache search box bounding rect to prevent search clicks from triggering window drag/double-click
    let search_rect_id = ui.id().with("titlebar_search_rect_cache");
    let last_search_rect: Option<egui::Rect> = ui.data(|d| d.get_temp(search_rect_id));
    let pointer_over_search = ui.input(|i| {
        if let (Some(pos), Some(sr)) = (i.pointer.hover_pos(), last_search_rect) {
            sr.expand(3.0).contains(pos)
        } else {
            false
        }
    });

    // 1. Draggable background hit-testing across titlebar, reserving top 8px & 14x14 corners for resize
    let screen_rect = ui.ctx().screen_rect();
    let reserve_resize = !super::resize::is_window_maximized_or_fullscreen(ui.ctx(), false);
    let drag_rect = super::resize::titlebar_drag_rect(titlebar_rect, screen_rect, reserve_resize);
    let pointer_in_resize = super::resize::pointer_in_resize_zone(ui.ctx(), screen_rect, false);

    let titlebar_id = ui.id().with("titlebar_drag_bg");
    let titlebar_resp = ui.interact(drag_rect, titlebar_id, egui::Sense::click_and_drag());

    if !pointer_over_search && !pointer_in_resize {
        if titlebar_resp.double_clicked() {
            let is_fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
            if is_fullscreen {
                super::resize::exit_fullscreen_to_windowed(ui.ctx());
            } else {
                let is_maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!is_maximized));
            }
        } else if titlebar_resp.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }

    // 2. Child widgets layout (rendered on top of the titlebar hit-test rect)
    // 3-Column space-between layout:
    // Left: Brand icon + wordmark + history navigation chevrons
    // Right: Quick Scan button + Window controls (Minimize, Maximize, Close)
    // Center: Centered pill search bar (max-width: 380px)

    // Left Column
    let left_w = if show_cli_back_button && !cli_mode_active {
        282.0_f32
    } else {
        210.0_f32
    };
    let left_rect = Rect::from_min_size(titlebar_rect.min, vec2(left_w, titlebar_height));
    ui.allocate_new_ui(UiBuilder::new().max_rect(left_rect), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

            // App Logo Icon Badge
            ui.add_space(2.0);
            let (logo_rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
            ui.painter().circle_filled(
                logo_rect.center(),
                11.0,
                palette.bg_card,
            );
            let logo_icon_rect = Rect::from_center_size(logo_rect.center(), vec2(13.0, 13.0));
            paint_icon(ui.painter(), Icon::Sparkle, logo_icon_rect, palette.text_primary);

            // Bold Uppercase Spaced Wordmark
            ui.label(
                RichText::new("E C L I P S E")
                    .color(palette.text_primary)
                    .size(13.5)
                    .strong(),
            );

            // History navigation buttons (ChevronLeft / ChevronRight)
            let history_btn = |ui: &mut Ui, icon: Icon, enabled: bool| -> bool {
                let (fill, icon_color, sense) = if enabled {
                    (
                        palette.bg_card,
                        palette.text_primary,
                        egui::Sense::click(),
                    )
                } else {
                    (
                        palette.bg_sidebar,
                        palette.text_muted,
                        egui::Sense::hover(),
                    )
                };

                let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), sense);
                let is_hovered = enabled && resp.hovered();
                if is_hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }

                let bg_fill = if is_hovered { palette.bg_card_hover } else { fill };
                let btn_r = Rounding::same(palette.button_rounding.min(6.0));
                ui.painter().rect_filled(rect, btn_r, bg_fill);
                if border_stroke != Stroke::NONE {
                    ui.painter().rect_stroke(rect, btn_r, border_stroke);
                }
                let icon_rect = Rect::from_center_size(rect.center(), vec2(11.0, 11.0));
                paint_icon(ui.painter(), icon, icon_rect, icon_color);

                enabled && resp.clicked()
            };

            if history_btn(ui, Icon::ChevronLeft, can_go_back) {
                *on_back = true;
            }
            if history_btn(ui, Icon::ChevronRight, can_go_forward) {
                *on_forward = true;
            }

            if show_cli_back_button && !cli_mode_active {
                let (back_rect, back_resp) = ui.allocate_exact_size(vec2(52.0, 22.0), egui::Sense::click());
                if back_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let back_bg = if back_resp.hovered() {
                    palette.accent
                } else {
                    palette.accent_muted
                };
                ui.painter().rect_filled(back_rect, item_rounding, back_bg);
                ui.painter().text(
                    back_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Back",
                    theme.ui_font(11.5),
                    contrast_text_for(back_bg),
                );
                if back_resp.on_hover_text("Return to CLI Mode (Esc)").clicked() {
                    *on_cli_back = true;
                }
            }
        });
    });

    // Right Column: Window controls & Quick Scan
    let mut right_left_edge = titlebar_rect.max.x;
    ui.allocate_new_ui(UiBuilder::new().max_rect(titlebar_rect), |ui| {
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(2.0);

            // Window controls: Close, Maximize/Restore, Minimize
            // 1. Close Button
            let (close_rect, close_resp) = ui.allocate_exact_size(vec2(32.0, 26.0), egui::Sense::click());
            let (close_bg, close_stroke, close_color) = if close_resp.hovered() {
                (
                    Color32::from_rgb(220, 38, 38),
                    Stroke::NONE,
                    Color32::WHITE,
                )
            } else {
                (
                    Color32::TRANSPARENT,
                    Stroke::NONE,
                    theme.text_secondary,
                )
            };
            ui.painter().rect_filled(close_rect, Rounding::same(6.0), close_bg);
            if close_stroke != Stroke::NONE {
                ui.painter().rect_stroke(close_rect, Rounding::same(6.0), close_stroke);
            }
            let close_icon_rect = Rect::from_center_size(close_rect.center(), vec2(11.0, 11.0));
            paint_icon(ui.painter(), Icon::Close, close_icon_rect, close_color);
            if close_resp.clicked() {
                *on_close = true;
            }

            // 2. Maximize / Restore Button
            let is_maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
            let is_fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
            let max_icon = if is_maximized || is_fullscreen {
                Icon::Restore
            } else {
                Icon::Maximize
            };
            let (max_rect, max_resp) = ui.allocate_exact_size(vec2(32.0, 26.0), egui::Sense::click());
            let (max_bg, max_color) = if max_resp.hovered() {
                (
                    palette.bg_card_hover,
                    palette.text_primary,
                )
            } else {
                (
                    Color32::TRANSPARENT,
                    palette.text_secondary,
                )
            };
            ui.painter().rect_filled(max_rect, Rounding::same(palette.button_rounding.min(6.0)), max_bg);
            let max_icon_rect = Rect::from_center_size(max_rect.center(), vec2(11.0, 11.0));
            paint_icon(ui.painter(), max_icon, max_icon_rect, max_color);
            if max_resp.clicked() {
                if is_fullscreen {
                    super::resize::exit_fullscreen_to_windowed(ui.ctx());
                } else {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!is_maximized));
                }
            }

            // 3. Minimize Button
            let (min_rect, min_resp) = ui.allocate_exact_size(vec2(32.0, 26.0), egui::Sense::click());
            let (min_bg, min_color) = if min_resp.hovered() {
                (
                    palette.bg_card_hover,
                    palette.text_primary,
                )
            } else {
                (
                    Color32::TRANSPARENT,
                    palette.text_secondary,
                )
            };
            ui.painter().rect_filled(min_rect, Rounding::same(palette.button_rounding.min(6.0)), min_bg);
            let min_icon_rect = Rect::from_center_size(min_rect.center(), vec2(11.0, 11.0));
            paint_icon(ui.painter(), Icon::Minimize, min_icon_rect, min_color);
            if min_resp.clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }

            if !cli_mode_active {
                ui.add_space(6.0);

                // Quick Scan Button
                let (scan_rect, scan_resp) = ui.allocate_exact_size(vec2(68.0, 24.0), egui::Sense::click());
                let scan_bg = if scan_resp.hovered() {
                    palette.bg_card_hover
                } else {
                    palette.bg_card
                };
                ui.painter().rect_filled(scan_rect, item_rounding, scan_bg);
                if border_stroke != Stroke::NONE {
                    ui.painter().rect_stroke(scan_rect, item_rounding, border_stroke);
                }

                let scan_icon_rect = Rect::from_center_size(
                    egui::pos2(scan_rect.min.x + 14.0, scan_rect.center().y),
                    vec2(12.0, 12.0),
                );
                let scan_color = if scan_resp.hovered() { palette.text_primary } else { palette.text_secondary };
                paint_icon(ui.painter(), Icon::Refresh, scan_icon_rect, scan_color);

                ui.painter().text(
                    egui::pos2(scan_rect.min.x + 28.0, scan_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Scan",
                    theme.ui_font(11.5),
                    scan_color,
                );

                if scan_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if scan_resp.clicked() {
                    *on_scan = true;
                }

                ui.add_space(6.0);

                // Downloads Pill Button (measure label width dynamically so active counts never overlap Scan)
                let dl_label = if active_downloads > 0 {
                    format!("Downloads ({})", active_downloads)
                } else {
                    "Downloads".to_string()
                };
                let dl_color = if *show_downloads || active_downloads > 0 {
                    readable_accent_fg(palette.accent, palette.bg_bar)
                } else {
                    palette.text_secondary
                };
                let dl_galley = ui
                    .painter()
                    .layout_no_wrap(dl_label, theme.ui_font(11.5), Color32::PLACEHOLDER);
                let dl_w = (dl_galley.size().x + 38.0).max(94.0);
                let (dl_rect, dl_resp) = ui.allocate_exact_size(vec2(dl_w, 24.0), egui::Sense::click());
                let dl_bg = if *show_downloads || active_downloads > 0 {
                    palette.accent_soft
                } else if dl_resp.hovered() {
                    palette.bg_card_hover
                } else {
                    palette.bg_card
                };
                ui.painter().rect_filled(dl_rect, item_rounding, dl_bg);
                if border_stroke != Stroke::NONE {
                    ui.painter().rect_stroke(dl_rect, item_rounding, border_stroke);
                }

                let dl_icon_rect = Rect::from_center_size(
                    egui::pos2(dl_rect.min.x + 14.0, dl_rect.center().y),
                    vec2(12.0, 12.0),
                );
                let dl_fg = if *show_downloads || active_downloads > 0 {
                    dl_color
                } else if dl_resp.hovered() {
                    palette.text_primary
                } else {
                    palette.text_secondary
                };
                paint_icon(ui.painter(), Icon::Download, dl_icon_rect, dl_fg);

                ui.painter().galley(
                    egui::pos2(dl_rect.min.x + 28.0, dl_rect.center().y - dl_galley.size().y / 2.0),
                    dl_galley,
                    dl_fg,
                );

                if dl_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if dl_resp.clicked() {
                    *show_downloads = !*show_downloads;
                }
            }

            if let Some(badge_text) = update_badge {
                ui.add_space(6.0);
                let upd_fg = readable_accent_fg(palette.accent, palette.bg_bar);
                let font_id = theme.ui_font(11.5);
                let galley = ui
                    .painter()
                    .layout_no_wrap(badge_text.to_string(), font_id, upd_fg);
                let pill_w = (galley.size().x + 36.0).max(96.0);
                let (upd_rect, upd_resp) = ui.allocate_exact_size(vec2(pill_w, 24.0), egui::Sense::click());
                let upd_bg = if upd_resp.hovered() {
                    palette.bg_card_hover
                } else {
                    palette.accent_soft
                };
                ui.painter().rect_filled(upd_rect, item_rounding, upd_bg);
                if border_stroke != Stroke::NONE {
                    ui.painter().rect_stroke(upd_rect, item_rounding, border_stroke);
                }

                let upd_icon_rect = Rect::from_center_size(
                    egui::pos2(upd_rect.min.x + 14.0, upd_rect.center().y),
                    vec2(12.0, 12.0),
                );
                paint_icon(ui.painter(), Icon::Download, upd_icon_rect, upd_fg);

                let text_pos = egui::pos2(
                    upd_rect.min.x + 26.0,
                    upd_rect.center().y - galley.size().y / 2.0,
                );
                ui.painter().galley(text_pos, galley, upd_fg);

                if upd_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if upd_resp.clicked() {
                    *on_open_update = true;
                }
            }
            right_left_edge = ui.min_rect().min.x;
        });
    });

    if cli_mode_active {
        ui.data_mut(|d| d.remove::<egui::Rect>(search_rect_id));
        return TitlebarSearchOutcome::default();
    }

    // Center Column: Pill Search Bar clamped strictly between left and right titlebar zones.
    let search_max_w = 380.0_f32;
    let left_end = titlebar_rect.min.x + left_w + 8.0;
    let right_start = (right_left_edge - 8.0).max(left_end + 80.0);
    let free_span = (right_start - left_end).max(80.0);
    let search_w = search_max_w.min(free_span);
    let min_center_x = left_end + search_w * 0.5;
    let max_center_x = (right_start - search_w * 0.5).max(min_center_x);
    let search_center_x = titlebar_rect.center().x.clamp(min_center_x, max_center_x);
    let search_rect = Rect::from_center_size(
        egui::pos2(search_center_x, titlebar_rect.center().y),
        vec2(search_w, 28.0),
    );
    ui.data_mut(|d| d.insert_temp(search_rect_id, search_rect));

    let mut outcome = TitlebarSearchOutcome {
        anchor_rect: Some(search_rect),
        ..Default::default()
    };
    let search_rounding = if palette.frame_border_width > 0.0 {
        Rounding::same(palette.button_rounding)
    } else {
        Rounding::same(14.0)
    };
    ui.allocate_new_ui(UiBuilder::new().max_rect(search_rect), |ui| {
        let search_frame = egui::Frame::none()
            .fill(palette.bg_card)
            .stroke(border_stroke)
            .rounding(search_rounding)
            .inner_margin(egui::Margin::symmetric(10.0, 4.0));

        search_frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                render_icon(ui, Icon::Search, 13.0, palette.text_muted);

                let edit_w = (search_w - 68.0).max(40.0);
                let search_id = ui.id().with("titlebar_search_input");
                outcome.input_id = Some(search_id);
                if capture_vertical_arrows && ui.ctx().memory(|m| m.has_focus(search_id)) {
                    ui.ctx().input_mut(|i| {
                        outcome.nav_down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                        outcome.nav_up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                    });
                }

                let edit = egui::TextEdit::singleline(search_query)
                    .id(search_id)
                    .hint_text(RichText::new(search_hint).color(palette.text_muted))
                    .text_color(palette.text_primary)
                    .frame(false)
                    .desired_width(edit_w);
                let edit_resp = ui.add(edit);

                if !pointer_in_resize
                    && (edit_resp.gained_focus() || edit_resp.clicked() || edit_resp.changed())
                {
                    outcome.focused_or_edited = true;
                }

                if (edit_resp.has_focus() || edit_resp.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    outcome.submitted = true;
                }

                if *focus_search {
                    edit_resp.request_focus();
                    outcome.focused_or_edited = true;
                    *focus_search = false;
                }

                if !search_query.is_empty() {
                    let (close_rect, close_resp) =
                        ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::click());
                    let close_color = if close_resp.hovered() {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    };
                    paint_icon(ui.painter(), Icon::Close, close_rect, close_color);
                    if close_resp.clicked() {
                        search_query.clear();
                        outcome.cleared = true;
                        edit_resp.request_focus();
                    }
                } else {
                    // Pill shortcut badge Ctrl K
                    let badge_frame = egui::Frame::none()
                        .fill(palette.bg_card_hover)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(palette.button_rounding.min(4.0)))
                        .inner_margin(egui::Margin::symmetric(5.0, 1.5));
                    badge_frame.show(ui, |ui| {
                        ui.label(RichText::new("Ctrl K").size(9.5).color(palette.text_secondary));
                    });
                }
            });
        });
    });

    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_titlebar_renders_without_panic() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let mut search_query = String::new();
                let mut on_scan = false;
                let mut focus_search = false;
                let mut on_back = false;
                let mut on_forward = false;
                let mut on_close = false;

                let mut show_downloads = false;
                let mut on_open_update = false;
                let mut on_cli_back = false;

                let _ = render_titlebar(
                    ui,
                    &theme,
                    &mut search_query,
                    "Search your library...",
                    false,
                    &mut on_scan,
                    &mut focus_search,
                    true,
                    false,
                    &mut on_back,
                    &mut on_forward,
                    &mut on_close,
                    0,
                    &mut show_downloads,
                    Some("Update v1.2.8"),
                    &mut on_open_update,
                    false,
                    true,
                    &mut on_cli_back,
                );
            });
        });
    }
}
